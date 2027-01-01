//! Daemon 无头 Native/Hybrid 执行引擎桥接：在独立线程内复用既有 `ChatStreams` + `Persistence`。
//!
//! 设计原则：
//! - 零复制既有 LLM 流/工具/Subagent/BTW/Hooks/MCP/Hybrid 执行逻辑；
//! - 启动与每轮开始前加载最新模型/沙箱/子 Agent 配置，续轮前从 SQLite 加载完整历史；
//! - 每个活跃 `session_id` 在无头 `AppState` 中分配独立虚拟 `PaneId`，互不阻塞；
//! - 捕获全部 `ChatNet` / `AgentHost` 变化并镜像发布到 [`SessionCoordinator`] 与 `EventFeed`，
//!   包括真实 `position` 的正文/思考增量、工具状态卡片以及 `ApproveSandbox`/`AskUser` 对等仲裁。

mod background;
mod hybrid_attention;
mod pane_lifecycle;

use self::background::{
    handle_background_control, list_session_processes, mirror_all_tools_of_active_message,
    mirror_background_started_runs, mirror_deltas_after_state_update,
    mirror_streaming_tools_after_process_events, sync_session_process_counts,
};
use self::pane_lifecycle::{allocate_virtual_pane, drain_daemon_background_reports};

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use crate::app::state::{AppState, LxEntry};
use crate::app::update;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, AgentHostEvent, ChatNetEvent, ChatStreams};
use crate::tiling::PaneId;

use super::{CoordinatorError, SessionCoordinator};
use crate::daemon::protocol::{
    AttentionPrompt, AttentionReply, StartTurnRequest, StartTurnResponse,
};

/// 发往无头执行引擎线程的控制指令。
pub enum EngineCommand {
    StartTurn {
        session_id: Option<String>,
        req: Box<StartTurnRequest>,
        reply: oneshot::Sender<Result<StartTurnResponse, CoordinatorError>>,
    },
    Cancel {
        session_id: String,
        expected_assistant_message_id: Option<String>,
    },
    BackgroundControl {
        session_id: String,
        req: crate::daemon::protocol::BackgroundControlRequest,
    },
    ListProcesses {
        session_id: String,
        active_process_id: Option<u64>,
        reply: oneshot::Sender<crate::daemon::protocol::SessionProcessesResponse>,
    },
    AnswerAsyncAsk {
        session_id: String,
        call_id: String,
        questions: Vec<crate::chat::tools::ask::AskQuestion>,
        submission: crate::chat::tools::ask::AskSubmission,
        reply: oneshot::Sender<Result<(), CoordinatorError>>,
    },
    DismissAsyncAsk {
        session_id: String,
        call_id: String,
        reply: oneshot::Sender<Result<(), CoordinatorError>>,
    },
    Shutdown,
}

/// 无头执行引擎运行句柄：持有指令发送端与后台 OS 线程 `JoinHandle`，便于优雅停机等待。
pub struct EngineHandle {
    pub tx: mpsc::UnboundedSender<EngineCommand>,
    pub join: std::thread::JoinHandle<()>,
}

/// 在专用线程启动无头执行引擎并返回控制与线程句柄。
pub fn spawn_headless_engine(
    db_path: PathBuf,
    coordinator: SessionCoordinator,
) -> Result<EngineHandle, String> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<EngineCommand>();
    let join = std::thread::Builder::new()
        .name("lx-daemon-engine".into())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                tracing::error!("failed to build tokio runtime for daemon engine");
                return;
            };
            rt.block_on(run_engine_loop(db_path, coordinator, cmd_rx));
        })
        .map_err(|e| format!("failed to spawn daemon engine thread: {e}"))?;
    Ok(EngineHandle { tx: cmd_tx, join })
}

async fn run_engine_loop(
    db_path: PathBuf,
    coordinator: SessionCoordinator,
    mut cmd_rx: mpsc::UnboundedReceiver<EngineCommand>,
) {
    let db = match Database::open(&db_path) {
        Ok(db) => db,
        Err(err) => {
            tracing::error!(%err, path = %db_path.display(), "daemon engine failed to open db");
            return;
        }
    };
    let mut persistence = Persistence::with_database_at(db, db_path);
    let mut state = AppState::standalone_lx();
    reload_engine_configs(&mut state).await;

    // 启动恢复上次异常退出残留的 streaming 消息、旁路状态与外部代理记录（按文件锁过滤，不触碰活跃会话）。
    if let Some(database) = persistence.database() {
        chat::rewind::recover_startup(database);
        chat::btw::recover_startup(database);
        let _ = database.recover_all_stale_external_runs();
    }

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<AppEvent>();
    let (proc_tx, mut proc_rx) = mpsc::unbounded_channel::<crate::chat::process::ProcessUiEvent>();
    let mut streams = ChatStreams::default();
    streams.set_process_sender(proc_tx);
    streams.set_event_sender(ev_tx.clone());
    streams.hooks.update_models(&state.models);

    let root_pane = state.active_tab().layout.focus();
    let mut session_panes: HashMap<String, PaneId> = HashMap::new();
    let mut steer_rxs: HashMap<String, mpsc::UnboundedReceiver<super::SteerCommand>> =
        HashMap::new();
    let mut last_proc_counts: HashMap<String, usize> = HashMap::new();
    let steer_notify = coordinator.steer_notify();
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    loop {
        tokio::select! {
            _ = steer_notify.notified() => {
                if drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, None) {
                    persistence.pump(&mut state);
                }
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(EngineCommand::Shutdown) | None => break,
                    Some(EngineCommand::Cancel {
                        session_id,
                        expected_assistant_message_id,
                    }) => {
                        if let Some(&pane) = session_panes.get(&session_id) {
                            let allow_cancel = match expected_assistant_message_id.as_deref() {
                                None => true,
                                Some(expected_aid) => state.pane_anywhere(pane).is_some_and(|t| {
                                    let active_matches = matches!(
                                        &t.lx.chat.request,
                                        crate::app::state::RequestState::Streaming { assistant_id, .. }
                                            if assistant_id == expected_aid
                                    );
                                    let unanswered = t
                                        .lx
                                        .chat
                                        .messages
                                        .iter()
                                        .rev()
                                        .find(|m| m.id == expected_aid && m.role == "assistant")
                                        .is_some_and(|m| {
                                            !m.text_parts().any(|p| !p.content.trim().is_empty())
                                                && m.tools().next().is_none()
                                        });
                                    active_matches && unanswered
                                }),
                            };
                            if allow_cancel {
                                update::stop_stream(&mut state, pane);
                                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                            }
                        }
                    }
                    Some(EngineCommand::StartTurn { session_id, req, reply }) => {
                        let res = handle_start_turn(
                            &mut state,
                            &mut streams,
                            &mut persistence,
                            &ev_tx,
                            &coordinator,
                            &mut session_panes,
                            &mut steer_rxs,
                            session_id,
                            *req,
                        )
                        .await;
                        let _ = reply.send(res);
                    }
                    Some(EngineCommand::BackgroundControl { session_id, req }) => {
                        handle_background_control(
                            &mut state,
                            &mut streams,
                            &mut persistence,
                            &ev_tx,
                            &coordinator,
                            &session_panes,
                            root_pane,
                            session_id,
                            req,
                        );
                    }
                    Some(EngineCommand::ListProcesses {
                        session_id,
                        active_process_id,
                        reply,
                    }) => {
                        let resp = list_session_processes(&streams, &session_id, active_process_id);
                        let _ = reply.send(resp);
                    }
                    Some(EngineCommand::AnswerAsyncAsk {
                        session_id,
                        call_id,
                        questions,
                        submission,
                        reply,
                    }) => {
                        // 幂等去重：多终端并发提交同一 call_id 时先到先胜，已消解项直接返回 Ok 不重复注入。
                        if !coordinator.has_pending_async_ask(&session_id, &call_id) {
                            let _ = reply.send(Ok(()));
                            continue;
                        }
                        let resolved_pane = if let Some(&pane) = session_panes.get(&session_id) {
                            // 若 TUI 刚执行过 `/rewind` 等直接改库操作，空闲虚拟窗格需先重载最新 DB 历史。
                            let stale_idle = state.pane_anywhere(pane).is_some_and(|p| {
                                matches!(p.lx.chat.request, crate::app::state::RequestState::Idle)
                                    && persistence
                                        .with_db(|db| db.session_revision(&session_id))
                                        .and_then(|rev| u64::try_from(rev).ok())
                                        .is_some_and(|db_rev| db_rev != p.lx.chat.revision)
                            });
                            if stale_idle
                                && let Some(ws) = state
                                    .chat_session_key_for_pane(pane)
                                    .or_else(|| {
                                        persistence
                                            .with_db(|db| db.session_workspace(&session_id))
                                            .flatten()
                                    })
                            {
                                let _ = persistence.load_chat_session_into_pane(
                                    &mut state,
                                    pane,
                                    &ws,
                                    &session_id,
                                );
                            }
                            Ok(pane)
                        } else if let Some(ws) = persistence
                            .with_db(|db| db.session_workspace(&session_id))
                            .flatten()
                        {
                            // `/rewind` 撤销 `◆ Async answer` 后原虚拟窗格可能已被回收：按 DB 工作区惰性重建并装载。
                            reload_engine_configs(&mut state).await;
                            let synth_req = StartTurnRequest {
                                prompt: String::new(),
                                model: None,
                                env: crate::daemon::protocol::ClientTurnEnv {
                                    workspace: ws.clone(),
                                    cwd: ws.clone(),
                                    entry_mode: "native".into(),
                                    ..Default::default()
                                },
                                attachments: Vec::new(),
                                subagent_report_json: None,
                                superseded_build_review_title: None,
                                is_prompt_turn: Some(false),
                                cd_project_cwd: None,
                            };
                            match allocate_virtual_pane(
                                &mut state,
                                &mut session_panes,
                                Some(&session_id),
                                &synth_req,
                            ) {
                                Ok(pane) => {
                                    let _ = persistence.ensure_workspace_for_daemon(&ws);
                                    if persistence.load_chat_session_into_pane(
                                        &mut state,
                                        pane,
                                        &ws,
                                        &session_id,
                                    ) {
                                        session_panes.insert(session_id.clone(), pane);
                                        Ok(pane)
                                    } else {
                                        pane_lifecycle::remove_virtual_pane(
                                            &mut state, pane, root_pane,
                                        );
                                        Err(CoordinatorError::NotFound(
                                            "failed to load session into daemon engine".into(),
                                        ))
                                    }
                                }
                                Err(err) => Err(err),
                            }
                        } else {
                            Err(CoordinatorError::NotFound(
                                "session has no active engine context".into(),
                            ))
                        };
                        let res = match resolved_pane {
                            Ok(pane) => {
                                let ok = chat::ask_async::answer(
                                    &mut state,
                                    &mut streams,
                                    &persistence,
                                    pane,
                                    &call_id,
                                    &questions,
                                    &submission,
                                );
                                if ok {
                                    persistence.pump(&mut state);
                                    chat::pump_chat_streams(
                                        &mut state,
                                        &mut streams,
                                        &ev_tx,
                                        &persistence,
                                    );
                                    mirror_background_started_runs(
                                        &state,
                                        &coordinator,
                                        &session_panes,
                                        &mut steer_rxs,
                                    );
                                    coordinator.resolve_async_ask_state(
                                        &session_id,
                                        &call_id,
                                        Some(submission),
                                    );
                                    Ok(())
                                } else {
                                    Err(CoordinatorError::BadRequest(
                                        "async answer could not be delivered".into(),
                                    ))
                                }
                            }
                            Err(err) => Err(err),
                        };
                        let _ = reply.send(res);
                    }
                    Some(EngineCommand::DismissAsyncAsk {
                        session_id,
                        call_id,
                        reply,
                    }) => {
                        if let Some(&pane) = session_panes.get(&session_id) {
                            let _ = chat::ask_async::dismiss(&mut state, pane, &call_id);
                        }
                        coordinator.resolve_async_ask_state(&session_id, &call_id, None);
                        pane_lifecycle::cleanup_idle_virtual_panes(
                            &mut state,
                            &streams,
                            &persistence,
                            &coordinator,
                            &mut session_panes,
                            root_pane,
                        );
                        let _ = reply.send(Ok(()));
                    }
                }
            }
            ev = ev_rx.recv() => {
                let Some(event) = ev else { break };
                handle_engine_event(
                    &mut state,
                    &mut streams,
                    &mut persistence,
                    &ev_tx,
                    &coordinator,
                    &mut session_panes,
                    &mut steer_rxs,
                    root_pane,
                    event,
                );
            }
            proc_ev = proc_rx.recv() => {
                if let Some(ev) = proc_ev {
                    chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
                    while let Ok(ev) = proc_rx.try_recv() {
                        chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
                    }
                    persistence.pump(&mut state);
                    mirror_streaming_tools_after_process_events(
                        &state,
                        &streams,
                        &coordinator,
                        &session_panes,
                        &mut last_proc_counts,
                    );
                    drain_daemon_background_reports(
                        &mut state,
                        &mut streams,
                        &mut persistence,
                        &ev_tx,
                        &coordinator,
                        &mut session_panes,
                        &mut steer_rxs,
                        root_pane,
                    );
                }
            }
            _ = tick.tick() => {
                // 消费外部终端经 `/api/sessions/:sid/steer` 注入或撤回的引导消息。
                let pumped_steer =
                    drain_steer_commands(&mut state, &session_panes, &mut steer_rxs, None);
                if pumped_steer {
                    persistence.pump(&mut state);
                }
                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                chat::apply_title_effects(&mut state, &ev_tx);
                if state.effects.iter().any(|e| {
                    matches!(e, crate::app::effects::Effect::DrainSubagentReports { .. })
                }) {
                    drain_daemon_background_reports(
                        &mut state,
                        &mut streams,
                        &mut persistence,
                        &ev_tx,
                        &coordinator,
                        &mut session_panes,
                        &mut steer_rxs,
                        root_pane,
                    );
                }
                // 回收连续空闲超过 `EXTERNAL_IDLE_TTL` 的外部 ACP 实例，落库 `completed` 并通知所有终端刷新。
                let idle_before: Vec<(String, String)> = streams
                    .hybrid
                    .runs
                    .values()
                    .filter(|h| h.status == crate::chat::hybrid::ExternalAgentStatus::Idle)
                    .map(|h| (h.parent_session.clone(), h.agent_id.clone()))
                    .collect();
                if !idle_before.is_empty()
                    && chat::hybrid::reap_idle_external_agents(
                        &mut state,
                        &mut streams,
                        &persistence,
                        std::time::Instant::now(),
                    )
                {
                    persistence.pump(&mut state);
                    for (parent_sid, agent_id) in idle_before {
                        if !streams.hybrid.runs.contains_key(&agent_id) {
                            coordinator.emit_external_agent_updated(&parent_sid, &agent_id);
                        }
                    }
                }
                let alive_procs =
                    sync_session_process_counts(&streams, &coordinator, &mut last_proc_counts);
                let alive_subs = streams.subagents.len()
                    + streams
                        .hybrid
                        .runs
                        .values()
                        .filter(|h| h.status == crate::chat::hybrid::ExternalAgentStatus::Running)
                        .count();
                coordinator.update_background_counts(alive_procs, alive_subs);
            }
        }
    }

    crate::event::cleanup::shutdown_headless_engine(&mut state, &mut streams, &mut persistence)
        .await;
}

/// 排空已到达的 `SteerCommand`（Push / Cancel），支持按 `target_session` 仅排空单会话；
/// 严格校验目标窗格处于 `Streaming` 并维护 `daemon_steer_ids.len() == pending_steers.len()` 1:1 不变量。
fn drain_steer_commands(
    state: &mut AppState,
    session_panes: &HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::SteerCommand>>,
    target_session: Option<&str>,
) -> bool {
    let mut pumped_steer = false;
    for (sid, rx) in steer_rxs.iter_mut() {
        if let Some(only) = target_session
            && sid.as_str() != only
        {
            continue;
        }
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                super::SteerCommand::Push { steer_id, text } => {
                    if let Some(&pane) = session_panes.get(sid)
                        && let Some(target) = state.pane_mut_anywhere(pane)
                        && matches!(
                            target.lx.chat.request,
                            crate::app::state::RequestState::Streaming { .. }
                        )
                    {
                        let before = target.lx.chat.pending_steers.len();
                        target.lx.clear();
                        target.lx.insert_str(&text);
                        update::try_send(state, pane);
                        if let Some(target) = state.pane_mut_anywhere(pane)
                            && target.lx.chat.pending_steers.len() > before
                        {
                            // `update::try_send` 内部的 `steer::try_submit` 已把 `daemon_steer_ids`
                            // 推进了一格（headless 下为 `None`），此处必须原地覆写末槽而绝不再 `push`。
                            let expected_len = target.lx.chat.pending_steers.len();
                            target.lx.chat.daemon_steer_ids.resize(expected_len, None);
                            if let Some(last) = target.lx.chat.daemon_steer_ids.last_mut() {
                                *last = steer_id;
                            }
                            debug_assert_eq!(
                                target.lx.chat.daemon_steer_ids.len(),
                                target.lx.chat.pending_steers.len()
                            );
                            pumped_steer = true;
                        }
                    }
                }
                super::SteerCommand::Cancel { steer_id, reply } => {
                    let cancelled = session_panes
                        .get(sid)
                        .copied()
                        .and_then(|pane| state.pane_mut_anywhere(pane))
                        .is_some_and(|target| {
                            if let Some(idx) = target
                                .lx
                                .chat
                                .daemon_steer_ids
                                .iter()
                                .rposition(|id| id.as_deref() == Some(steer_id.as_str()))
                                && idx < target.lx.chat.pending_steers.len()
                            {
                                target.lx.chat.pending_steers.remove(idx);
                                target.lx.chat.daemon_steer_ids.remove(idx);
                                debug_assert_eq!(
                                    target.lx.chat.daemon_steer_ids.len(),
                                    target.lx.chat.pending_steers.len()
                                );
                                true
                            } else {
                                false
                            }
                        });
                    let _ = reply.send(cancelled);
                }
            }
        }
    }
    pumped_steer
}

async fn reload_engine_configs(state: &mut AppState) {
    chat::connect::load_models_snapshot(state).await;
    state.connect_env = crate::config::ai::collect_preset_env_snapshot();
    state.subagents_config = crate::config::subagents::load_subagents_or_default();
    state.sandbox = crate::config::sandbox::load_sandbox_or_default();
    if let Ok(path) = crate::config::plan_mode::plan_mode_config_path()
        && let Ok(cfg) = crate::config::plan_mode::load_plan_mode_or_default(&path)
    {
        state.plan_mode_config = cfg;
    }
}

#[allow(clippy::too_many_arguments)]
async fn handle_start_turn(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::SteerCommand>>,
    session_id: Option<String>,
    req: StartTurnRequest,
) -> Result<StartTurnResponse, CoordinatorError> {
    if req.prompt.trim().is_empty() && req.attachments.is_empty() {
        return Err(CoordinatorError::BadRequest("prompt is empty".into()));
    }
    if let Some(sid) = session_id.as_deref()
        && coordinator.session_snapshot(sid).live.is_some()
    {
        return Err(CoordinatorError::Busy("Session busy".into()));
    }
    // 每次发起轮次前刷新磁盘配置，确保新配置的 API Key / OAuth 凭证立即生效。
    reload_engine_configs(state).await;
    streams.hooks.update_models(&state.models);

    let pane = allocate_virtual_pane(state, session_panes, session_id.as_deref(), &req)?;
    let _ = persistence.ensure_workspace_for_daemon(&req.env.workspace);

    // 续轮时先从 SQLite 加载完整历史与检查点，确保 `start_stream` 上下文完整；
    // 若会话通过 `/move` 迁移了工作区或外部更新了目录切换记录，也强制重新装载最新历史。
    if let Some(sid) = session_id.as_deref()
        && state.pane_anywhere(pane).is_none_or(|p| {
            let db_switches_len = persistence
                .with_db(|db| db.cwd_switches(&req.env.workspace, sid))
                .map_or(0, |v| v.len());
            p.lx.chat.session_id.as_deref() != Some(sid)
                || p.lx
                    .chat
                    .project_root
                    .as_deref()
                    .is_some_and(|root| root != req.env.workspace)
                || p.lx.cwd_switch.switches.len() != db_switches_len
        })
    {
        persistence.load_chat_session_into_pane(state, pane, &req.env.workspace, sid);
    }

    // 既有会话每次启动新轮次都必须以 DB 权威工作模式为准（例如客户端刚刚通过审批切回 Build 或 `/plan` 切入 Plan）；
    // 读库失败或未知枚举必须 Fail-Closed 拒绝启动，绝不回退默认 Build；仅新会话按客户端传入的 `req.env.work_mode` 初始化。
    let db_work_mode = match session_id.as_deref() {
        Some(sid) => match persistence.db_result(|db| db.session_work_mode(sid)) {
            Ok(wm) => {
                // 既有会话上客户端提交时冻结了期望模式；若与 DB 权威模式冲突，
                // 同步最新模式给客户端并取消本次发送（保留草稿，避免旧 Plan 追问转成 Build 执行）。
                if req.subagent_report_json.is_none() && req.env.work_mode != wm.mode {
                    let _ = coordinator.sync_work_mode_from_db(sid);
                    return Err(CoordinatorError::Busy(format!(
                        "Session work mode changed to {}; refresh and resend.",
                        wm.mode.as_str()
                    )));
                }
                Some(wm)
            }
            Err(err) => {
                return Err(CoordinatorError::Internal(format!(
                    "failed to load authoritative work_mode for session {sid}: {err}"
                )));
            }
        },
        None => None,
    };
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.entry = if req.env.entry_mode.eq_ignore_ascii_case("hybrid") {
            LxEntry::Hybrid
        } else {
            LxEntry::Native
        };
        target.lx.set_project_root(Some(req.env.workspace.clone()));
        target.lx.cwd_switch.active_cwd =
            if !req.env.cwd.as_os_str().is_empty() && req.env.cwd != req.env.workspace {
                Some(req.env.cwd.clone())
            } else {
                None
            };
        target.lx.sandbox_allow_all = req.env.sandbox_allow_all;
        if let Some(wm) = db_work_mode {
            target.lx.work_mode = wm.mode;
            target.lx.work_mode_epoch = wm.epoch;
            target.lx.plan_bound_docs = wm.bound_docs;
            target.lx.pending_build_review = wm.pending_review;
            target.lx.plan_doc_review_started = wm.plan_doc_review_started;
        } else {
            target.lx.work_mode = req.env.work_mode;
            target.lx.work_mode_epoch = 0;
            target.lx.plan_bound_docs.clear();
            target.lx.pending_build_review = None;
            target.lx.plan_doc_review_started = false;
        }
        target.lx.superseded_build_review_title = req.superseded_build_review_title.clone();
        if session_id.is_none()
            && let Some(project) = req
                .cd_project_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            target.lx.cwd_switch.cd_project_cwd = Some(std::path::PathBuf::from(project));
        }
        if let Some(sid) = session_id.clone() {
            target.lx.chat.session_id = Some(sid);
        }
        if let Some(sel) = req.model.clone() {
            target.lx.chat.selection = Some(sel);
        }
        target.lx.input = req.prompt.clone();
        target.lx.cursor = target.lx.input.len();
    }
    // v4 协议严格校验发送来源：带子 agent 报告强制为合成轮；否则缺失 is_prompt_turn 拒绝开轮，绝不默认 true。
    let effective_is_prompt = if req.subagent_report_json.is_some() {
        false
    } else {
        match req.is_prompt_turn {
            Some(flag) => flag,
            None => {
                return Err(CoordinatorError::BadRequest(
                    "missing required is_prompt_turn field in StartTurnRequest".into(),
                ));
            }
        }
    };
    let submitted = if !effective_is_prompt {
        if req.attachments.is_empty() {
            update::try_send_synthetic(state, pane)
        } else {
            update::try_send_synthetic_with_prebuilt_attachments(
                state,
                pane,
                req.attachments.clone(),
            )
        }
    } else if req.attachments.is_empty() {
        update::try_send(state, pane)
    } else {
        update::try_send_with_prebuilt_attachments(state, pane, req.attachments.clone())
    };
    if !submitted {
        return Err(CoordinatorError::BadRequest(
            "failed to submit turn (check model selection or session state)".into(),
        ));
    }
    chat::guard_begin_turns(state, streams, persistence);
    persistence.pump(state);
    chat::pump_chat_streams(state, streams, ev_tx, persistence);
    chat::apply_title_effects(state, ev_tx);

    let (
        bound_sid,
        user_msg_id,
        user_attachments,
        turn_context,
        model_switch,
        assistant_id,
        assistant_seq,
        started_at,
        title,
    ) = state
        .pane_anywhere(pane)
        .and_then(|p| {
            let sid = p.lx.chat.session_id.clone()?;
            let asst_id = match &p.lx.chat.request {
                crate::app::state::RequestState::Streaming { assistant_id, .. } => {
                    assistant_id.clone()
                }
                _ => return None,
            };
            let user_msg = p.lx.chat.messages.iter().rev().find(|m| m.role == "user");
            let user_id = user_msg.map(|m| m.id.clone()).unwrap_or_default();
            let user_attachments = user_msg.map(|m| m.attachments.clone()).unwrap_or_default();
            let turn_context = user_msg.and_then(|m| m.turn_context.clone());
            let model_switch = user_msg.and_then(|u| {
                p.lx.model_switch
                    .switches
                    .iter()
                    .find(|sw| sw.after_user_sequence == Some(u.sequence))
                    .map(crate::app::state::ModelSwitchNoticeView::to_record)
            });
            let asst_seq =
                p.lx.chat
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.id == asst_id)
                    .map(|m| m.sequence)
                    .unwrap_or(0);
            let title =
                p.lx.chat
                    .session_title
                    .clone()
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| req.prompt.lines().next().unwrap_or("Session").to_string());
            Some((
                sid,
                user_id,
                user_attachments,
                turn_context,
                model_switch,
                asst_id,
                asst_seq,
                p.lx.chat
                    .turn_started_at_ms
                    .unwrap_or_else(crate::db::now_ms),
                title,
            ))
        })
        .ok_or_else(|| CoordinatorError::Internal("turn did not enter streaming state".into()))?;

    session_panes.insert(bound_sid.clone(), pane);
    let initial_work_mode = state
        .pane_anywhere(pane)
        .map(|p| crate::daemon::LiveWorkModeSnapshot {
            work_mode: p.lx.work_mode,
            work_mode_epoch: p.lx.work_mode_epoch,
            plan_bound_docs: p.lx.plan_bound_docs.clone(),
            pending_build_review: p.lx.pending_build_review.clone(),
        })
        .unwrap_or_else(|| crate::daemon::LiveWorkModeSnapshot {
            work_mode: req.env.work_mode,
            ..Default::default()
        });
    let (resp, _cancel_rx, steer_rx) = coordinator.begin_run_with_reports(
        bound_sid.clone(),
        req.env.workspace.to_string_lossy().into_owned(),
        title,
        user_msg_id,
        req.prompt,
        user_attachments,
        req.subagent_report_json,
        turn_context,
        model_switch,
        assistant_id,
        assistant_seq,
        req.model,
        started_at,
        req.env,
        initial_work_mode,
        false,
    )?;
    steer_rxs.insert(bound_sid, steer_rx);
    Ok(resp)
}

#[allow(clippy::too_many_arguments)]
fn handle_engine_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::SteerCommand>>,
    root_pane: PaneId,
    event: AppEvent,
) {
    match event {
        AppEvent::ChatNet(net) => {
            if let ChatNetEvent::Delta { key, .. } | ChatNetEvent::Finished { key, .. } = &net
                && (streams.btw.runs.contains_key(key)
                    || streams.btw.sessions.contains(&key.session))
            {
                chat::btw::handle_net_event(state, streams, persistence, net);
                persistence.pump(state);
                chat::pump_chat_streams(state, streams, ev_tx, persistence);
                return;
            }
            if let ChatNetEvent::Delta { key, .. } | ChatNetEvent::Finished { key, .. } = &net
                && let Some((parent_sid, root_sid)) = streams
                    .subagents
                    .get(&key.session)
                    .map(|h| (h.parent.session.clone(), h.root_session.clone()))
            {
                let child_sid = key.session.clone();
                let is_finished = matches!(&net, ChatNetEvent::Finished { .. });
                chat::handle_subagent_net_event(state, streams, net);
                let has_checkpoint = state
                    .effects
                    .iter()
                    .any(|e| matches!(e, crate::app::effects::Effect::CheckpointChatTurn { .. }));
                persistence.pump(state);
                chat::pump_chat_streams(state, streams, ev_tx, persistence);
                if has_checkpoint || is_finished {
                    coordinator.emit_subagent_updated(&root_sid, &child_sid);
                    if parent_sid != root_sid {
                        coordinator.emit_subagent_updated(&parent_sid, &child_sid);
                    }
                }
                return;
            }
            match net {
                ChatNetEvent::Delta { key, deltas } => {
                    update::on_stream_delta(state, &key, &deltas);
                    mirror_deltas_after_state_update(state, &key, &deltas, coordinator);
                }
                ChatNetEvent::Finished {
                    key,
                    reason,
                    interrupt_reason,
                    usage,
                    billing,
                    throughput,
                    ..
                } => {
                    // 清空无头窗格尚未消费的 pending_steers：由客户端在收到 SessionExecutionSettled 后
                    // 统一决定升格为下一轮，防止 Daemon 与客户端重复执行同一条竞态 steer。
                    if let Some(target) = state.pane_mut_anywhere(key.pane) {
                        target.lx.chat.pending_steers.clear();
                        target.lx.chat.daemon_steer_ids.clear();
                        target.lx.chat.daemon_accepted_steers = 0;
                    }
                    update::on_stream_finished_with_interrupt_reason(
                        state,
                        &key,
                        &reason,
                        interrupt_reason.clone(),
                        usage,
                        billing,
                        throughput,
                    );
                    persistence.pump(state);
                    let (rev, cache_read_tokens, duration_ms) = state
                        .pane_anywhere(key.pane)
                        .map(|p| {
                            let rev = i64::try_from(p.lx.chat.revision).unwrap_or(0);
                            let asst =
                                p.lx.chat
                                    .messages
                                    .iter()
                                    .rev()
                                    .find(|m| m.role == "assistant");
                            (
                                rev,
                                asst.and_then(|m| m.cache_read_tokens).or(usage.cache_read),
                                asst.and_then(|m| m.duration_ms),
                            )
                        })
                        .unwrap_or((0, usage.cache_read, None));
                    let completed = matches!(reason, crate::chat::events::StopReason::Complete);
                    let (status, stop_reason, error_code) = match reason {
                        crate::chat::events::StopReason::Complete => {
                            ("complete".into(), Some("complete".into()), None)
                        }
                        crate::chat::events::StopReason::Cancelled => (
                            "interrupted".into(),
                            Some("cancelled".into()),
                            interrupt_reason,
                        ),
                        crate::chat::events::StopReason::Failed { code } => {
                            ("failed".into(), None, Some(code))
                        }
                    };
                    // 先释放本轮流与执行权，再广播 SessionExecutionSettled，
                    // 确保客户端收到终态并触发快速撤回/后续操作时不会与尚未释放的 stream 抢锁。
                    streams.finish(&key);
                    coordinator.settle_run_with_stats(
                        &key.session,
                        status,
                        stop_reason,
                        error_code,
                        usage.input,
                        usage.output,
                        cache_read_tokens,
                        duration_ms,
                        None,
                        rev,
                    );
                    if let Some(rec) = chat::flush_post_turn_standalone_injection(
                        state,
                        streams,
                        persistence,
                        key.pane,
                        &key.session,
                    ) {
                        coordinator.emit_standalone_context_injection(
                            &key.session,
                            rec.id,
                            rec.sequence,
                            rec.content,
                        );
                    }
                    steer_rxs.remove(&key.session);
                    if completed && chat::ask_async::drain_if_idle(state, persistence, key.pane) {
                        persistence.pump(state);
                        chat::pump_chat_streams(state, streams, ev_tx, persistence);
                        mirror_background_started_runs(
                            state,
                            coordinator,
                            session_panes,
                            steer_rxs,
                        );
                    }
                    drain_daemon_background_reports(
                        state,
                        streams,
                        persistence,
                        ev_tx,
                        coordinator,
                        session_panes,
                        steer_rxs,
                        root_pane,
                    );
                }
                ChatNetEvent::SessionCost { .. } => {
                    // 费用同步统一由 `UsageCommitted` 提交后快照驱动。
                }
                ChatNetEvent::UsageCommitted { session_id } => {
                    let affected = persistence
                        .database()
                        .and_then(|db| db.affected_root_sessions_for_usage(&session_id).ok())
                        .unwrap_or_else(|| vec![session_id.clone()]);
                    for root_sid in affected {
                        if let Some(breakdown) = persistence
                            .database()
                            .and_then(|db| db.session_family_cost_breakdown(&root_sid).ok())
                        {
                            update::set_session_cost_breakdown_for_session(
                                state, &root_sid, breakdown,
                            );
                        }
                        coordinator.emit_session_cost_changed(&root_sid);
                    }
                }
                ChatNetEvent::StepStarted {
                    key,
                    step,
                    estimate,
                } => {
                    chat::handle_net_event(
                        state,
                        streams,
                        persistence,
                        ChatNetEvent::StepStarted {
                            key,
                            step,
                            estimate,
                        },
                    );
                }
            }
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
        }
        AppEvent::AgentHost(host_ev) => match host_ev {
            AgentHostEvent::ApproveSandbox {
                key,
                call_id,
                request,
                reply,
            } => {
                let target_sid = streams
                    .subagents
                    .get(&key.session)
                    .map(|h| h.root_session.as_str())
                    .unwrap_or(&key.session);
                let prompt = AttentionPrompt::SandboxApproval {
                    command_preview: request.command.clone(),
                    reason: request.justification.clone(),
                    cwd: request.cwd.clone(),
                };
                if let Some(rx) = coordinator.raise_attention(target_sid, call_id, prompt) {
                    tokio::spawn(async move {
                        let decision = match rx.await {
                            Ok(AttentionReply::SandboxApproval { decision }) => {
                                match decision.as_str() {
                                    "allow_once" => {
                                        crate::chat::sandbox::SandboxApprovalDecision::Once
                                    }
                                    "allow_session" => {
                                        crate::chat::sandbox::SandboxApprovalDecision::ForSession
                                    }
                                    _ => crate::chat::sandbox::SandboxApprovalDecision::Denied,
                                }
                            }
                            _ => crate::chat::sandbox::SandboxApprovalDecision::Denied,
                        };
                        let _ = reply.send(Ok(decision));
                    });
                } else {
                    let _ = reply.send(Err(crate::chat::agent_loop::HostError::Cancelled));
                }
            }
            AgentHostEvent::AskUser {
                key,
                call_id,
                questions,
                reply,
            } => {
                let target_sid = streams
                    .subagents
                    .get(&key.session)
                    .map(|h| h.root_session.as_str())
                    .unwrap_or(&key.session);
                let first = questions.first();
                let required = vec![true; questions.len()];
                let prompt = AttentionPrompt::AskUser {
                    question: first.map(|q| q.question.clone()).unwrap_or_default(),
                    options: first
                        .map(|q| q.options.iter().map(|o| o.label.clone()).collect())
                        .unwrap_or_default(),
                    allow_custom: true,
                    questions: questions.clone(),
                    required,
                    source: None,
                };
                let first_id = first.map(|q| q.id.clone()).unwrap_or_else(|| "q1".into());
                if let Some(rx) = coordinator.raise_attention(target_sid, call_id, prompt) {
                    tokio::spawn(async move {
                        match rx.await {
                            Ok(AttentionReply::AskUser {
                                answers,
                                answer,
                                notes,
                                overall_note,
                                cancelled: false,
                            }) => {
                                let map = if !answers.is_empty() {
                                    answers
                                } else if let Some(ans) = answer {
                                    let mut fallback = std::collections::BTreeMap::new();
                                    fallback.insert(first_id, vec![ans]);
                                    fallback
                                } else {
                                    std::collections::BTreeMap::new()
                                };
                                if map.is_empty() {
                                    let _ = reply
                                        .send(Err(crate::chat::agent_loop::HostError::Cancelled));
                                } else {
                                    let _ = reply.send(Ok(crate::chat::tools::AskSubmission {
                                        answers: map,
                                        notes,
                                        overall_note,
                                    }));
                                }
                            }
                            _ => {
                                let _ =
                                    reply.send(Err(crate::chat::agent_loop::HostError::Cancelled));
                            }
                        }
                    });
                } else {
                    let _ = reply.send(Err(crate::chat::agent_loop::HostError::Cancelled));
                }
            }
            AgentHostEvent::AskUserAsync {
                key,
                call_id,
                questions,
                reply,
            } => {
                let recorded = chat::ask::request_async(
                    state,
                    streams,
                    key.clone(),
                    call_id.clone(),
                    questions.clone(),
                    reply,
                );
                if recorded && !streams.subagents.contains_key(&key.session) {
                    coordinator.record_async_ask(&key.session, key.generation, call_id, questions);
                }
            }
            other => {
                let tool_meta = match &other {
                    AgentHostEvent::BeginTool { key, call, .. } => {
                        Some((key.clone(), Some(call.name.clone())))
                    }
                    AgentHostEvent::FinishTool { key, .. } => Some((key.clone(), None)),
                    _ => None,
                };
                let hybrid_op_notify = match &other {
                    AgentHostEvent::HybridAgent { key, op, .. } => match op {
                        crate::chat::hybrid::HybridOp::Send { target, .. }
                        | crate::chat::hybrid::HybridOp::Steer { target, .. }
                        | crate::chat::hybrid::HybridOp::Interrupt { target }
                        | crate::chat::hybrid::HybridOp::Close { target }
                        | crate::chat::hybrid::HybridOp::Resume { target, .. }
                        | crate::chat::hybrid::HybridOp::SetModel { target, .. } => {
                            Some((key.session.clone(), target.clone()))
                        }
                        crate::chat::hybrid::HybridOp::Spawn { .. } => {
                            Some((key.session.clone(), String::new()))
                        }
                        crate::chat::hybrid::HybridOp::List
                        | crate::chat::hybrid::HybridOp::Wait { .. } => None,
                    },
                    _ => None,
                };
                // 在 agent_loop 探测或取走 pending steer 前，仅同步排空该会话已到达的 Push / Cancel，
                // 彻底消除 step boundary 与用户按 Esc 撤销之间的竞态窗口且不干扰其他会话。
                let steer_session_id = match &other {
                    AgentHostEvent::HasPendingSteers { key, .. }
                    | AgentHostEvent::SteerInputs { key, .. } => Some(key.session.as_str()),
                    _ => None,
                };
                if let Some(sid) = steer_session_id
                    && drain_steer_commands(state, session_panes, steer_rxs, Some(sid))
                {
                    persistence.pump(state);
                }
                let steer_probe = match &other {
                    AgentHostEvent::SteerInputs { key, .. } => {
                        let prev_asst = coordinator.active_assistant_id(&key.session);
                        let (prev_pending, prev_steer_ids) = state
                            .pane_anywhere(key.pane)
                            .map(|p| {
                                (
                                    p.lx.chat.pending_steers.len(),
                                    p.lx.chat.daemon_steer_ids.clone(),
                                )
                            })
                            .unwrap_or_default();
                        Some((key.clone(), prev_asst, prev_pending, prev_steer_ids))
                    }
                    _ => None,
                };
                let injection_probe = match &other {
                    AgentHostEvent::RuntimeStateUpdates { key, .. } => {
                        let prev_count = state
                            .pane_anywhere(key.pane)
                            .and_then(|p| match &p.lx.chat.request {
                                crate::app::state::RequestState::Streaming {
                                    assistant_id, ..
                                } => p
                                    .lx
                                    .chat
                                    .messages
                                    .iter()
                                    .rev()
                                    .find(|m| m.id == *assistant_id)
                                    .map(|m| {
                                        m.steps
                                            .iter()
                                            .filter(|step| {
                                                matches!(
                                                    step,
                                                    crate::app::state::AssistantStepView::ContextInjection { .. }
                                                )
                                            })
                                            .count()
                                    }),
                                _ => None,
                            })
                            .unwrap_or(0);
                        Some((key.clone(), prev_count))
                    }
                    _ => None,
                };
                let work_mode_probe = match &other {
                    AgentHostEvent::EnterPlan { key, .. } => {
                        let prev = state.pane_anywhere(key.pane).map(|p| {
                            (
                                p.lx.work_mode,
                                p.lx.work_mode_epoch,
                                p.lx.plan_bound_docs.clone(),
                                p.lx.pending_build_review
                                    .as_ref()
                                    .map(|r| r.request_id.clone()),
                            )
                        });
                        Some((key.clone(), false, prev))
                    }
                    AgentHostEvent::RequestBuild { key, .. } => {
                        let prev = state.pane_anywhere(key.pane).map(|p| {
                            (
                                p.lx.work_mode,
                                p.lx.work_mode_epoch,
                                p.lx.plan_bound_docs.clone(),
                                p.lx.pending_build_review
                                    .as_ref()
                                    .map(|r| r.request_id.clone()),
                            )
                        });
                        Some((key.clone(), true, prev))
                    }
                    _ => None,
                };
                let trim_probe = match &other {
                    AgentHostEvent::MarkToolsContextCleared { key, batch_id, .. }
                        if !streams.subagents.contains_key(&key.session) =>
                    {
                        Some((key.pane, key.session.clone(), batch_id.clone()))
                    }
                    _ => None,
                };
                let prev_subagent_count = streams.subagents.len();
                let ui_changed = chat::handle_agent_host_event(state, streams, persistence, other);
                persistence.pump(state);
                if ui_changed
                    && let Some((pane_id, sid, batch_id)) = trim_probe
                    && let Some(p) = state.pane_anywhere(pane_id)
                    && let Some(card) =
                        p.lx.compact
                            .checkpoints
                            .iter()
                            .find(|c| c.id == batch_id)
                            .cloned()
                {
                    coordinator.emit_compact_notice_updated(&sid, card, None, false);
                }
                if let Some((key, is_request_build, prev)) = work_mode_probe
                    && let Some(p) = state.pane_anywhere(key.pane)
                {
                    let cur_review_id =
                        p.lx.pending_build_review
                            .as_ref()
                            .map(|r| r.request_id.clone());
                    let changed = prev.is_none_or(|(pm, pe, pdocs, prev_rev)| {
                        pm != p.lx.work_mode
                            || pe != p.lx.work_mode_epoch
                            || pdocs != p.lx.plan_bound_docs
                            || prev_rev != cur_review_id
                    });
                    if changed {
                        let open_review = is_request_build && p.lx.pending_build_review.is_some();
                        coordinator.emit_work_mode_updated(
                            &key.session,
                            p.lx.work_mode,
                            p.lx.work_mode_epoch,
                            p.lx.plan_bound_docs.clone(),
                            p.lx.pending_build_review.clone(),
                            open_review,
                        );
                    }
                }
                if let Some((key, prev_count)) = injection_probe
                    && let Some(p) = state.pane_anywhere(key.pane)
                    && let crate::app::state::RequestState::Streaming { assistant_id, .. } =
                        &p.lx.chat.request
                    && let Some(msg) =
                        p.lx.chat
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.id == *assistant_id)
                {
                    let new_items: Vec<(i64, String, String)> = msg
                        .steps
                        .iter()
                        .filter_map(|step| match step {
                            crate::app::state::AssistantStepView::ContextInjection {
                                position,
                                id,
                                content,
                            } => Some((*position, id.clone(), content.clone())),
                            _ => None,
                        })
                        .skip(prev_count)
                        .collect();
                    for (position, id, content) in new_items {
                        coordinator.apply_context_injection(&key.session, id, position, content);
                    }
                }
                if let Some((key, Some(prev_asst_id), prev_pending, prev_steer_ids)) = steer_probe
                    && let Some(p) = state.pane_anywhere(key.pane)
                    && let crate::app::state::RequestState::Streaming {
                        assistant_id: new_asst_id,
                        ..
                    } = &p.lx.chat.request
                    && *new_asst_id != prev_asst_id
                {
                    let user_msg = p.lx.chat.messages.iter().rev().find(|m| m.role == "user");
                    let user_id = user_msg.map(|m| m.id.clone()).unwrap_or_default();
                    let user_text = user_msg
                        .map(|m| {
                            m.text_parts()
                                .map(|part| part.content.as_str())
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    let user_attachments =
                        user_msg.map(|m| m.attachments.clone()).unwrap_or_default();
                    let subagent_report_json = user_msg
                        .filter(|m| !m.reports.is_empty())
                        .map(|m| crate::chat::agent::reports_to_json(&m.reports));
                    let asst_seq =
                        p.lx.chat
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.id == *new_asst_id)
                            .map(|m| m.sequence)
                            .unwrap_or(0);
                    let sealed_stats =
                        p.lx.chat
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.id == prev_asst_id)
                            .map(|m| super::SealedSegmentStats {
                                input_tokens: m.input_tokens,
                                output_tokens: m.output_tokens,
                                cache_read_tokens: m.cache_read_tokens,
                                turn_output_tokens: m.turn_output_tokens,
                                decode_ms: m.decode_ms,
                            })
                            .unwrap_or_default();
                    let consumed_steers =
                        prev_pending.saturating_sub(p.lx.chat.pending_steers.len());
                    let consumed_steer_ids: Vec<String> = prev_steer_ids
                        .into_iter()
                        .take(consumed_steers)
                        .flatten()
                        .collect();
                    let is_steered = consumed_steers > 0 && subagent_report_json.is_none();
                    coordinator.begin_turn_segment(
                        &key.session,
                        prev_asst_id,
                        user_id,
                        user_text,
                        user_attachments,
                        subagent_report_json,
                        is_steered,
                        new_asst_id.clone(),
                        asst_seq,
                        None,
                        consumed_steers,
                        consumed_steer_ids,
                        sealed_stats,
                    );
                }
                // 无头引擎没有绘制帧，立即放行 pending begin 让工具进入执行态。
                let _ = chat::flush_pending_tool_begins(state, streams, persistence);
                if let Some((parent_sid, agent_id)) = hybrid_op_notify {
                    coordinator.emit_external_agent_updated(&parent_sid, &agent_id);
                }
                if let Some((key, tool_name)) = tool_meta {
                    if let Some(handle) = streams.subagents.get(&key.session) {
                        coordinator.emit_subagent_updated(&handle.root_session, &key.session);
                        if handle.parent.session != handle.root_session {
                            coordinator.emit_subagent_updated(&handle.parent.session, &key.session);
                        }
                    } else {
                        mirror_all_tools_of_active_message(state, &key, coordinator);
                        if streams.subagents.len() != prev_subagent_count
                            || tool_name.as_deref().is_some_and(|n| {
                                crate::chat::tools::SUBAGENT_TOOL_NAMES.contains(&n)
                            })
                        {
                            coordinator.emit_subagent_updated(&key.session, "");
                        }
                    }
                }
                chat::pump_chat_streams(state, streams, ev_tx, persistence);
            }
        },
        AppEvent::SubagentFinished {
            key,
            reason,
            budget_exceeded,
            partial_reason,
            usage,
            billing,
            throughput,
        } => {
            let meta = streams
                .subagents
                .get(&key.session)
                .map(|h| (h.parent.clone(), h.root_session.clone()));
            chat::finish_subagent_with_billing(
                state,
                streams,
                persistence,
                key.clone(),
                reason,
                budget_exceeded,
                partial_reason,
                usage,
                billing,
                throughput,
            );
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            drain_daemon_background_reports(
                state,
                streams,
                persistence,
                ev_tx,
                coordinator,
                session_panes,
                steer_rxs,
                root_pane,
            );
            if let Some((parent_key, root_sid)) = meta {
                mirror_all_tools_of_active_message(state, &parent_key, coordinator);
                coordinator.emit_subagent_updated(&root_sid, &key.session);
                if parent_key.session != root_sid {
                    coordinator.emit_subagent_updated(&parent_key.session, &key.session);
                }
            }
        }
        AppEvent::SubagentAutoCompact { key, notice, reply } => {
            let is_main = !streams.subagents.contains_key(&key.session);
            let prev_ids: std::collections::HashSet<String> = state
                .pane_anywhere(key.pane)
                .map(|p| {
                    p.lx.compact
                        .checkpoints
                        .iter()
                        .map(|c| c.id.clone())
                        .collect()
                })
                .unwrap_or_default();
            let outcome = chat::handle_subagent_auto_compact(
                state,
                streams,
                persistence,
                &key,
                &notice,
                reply,
            );
            if is_main {
                if outcome.should_clear_async_asks {
                    coordinator.clear_async_asks(&key.session);
                }
                if (outcome.persisted || outcome.ui_changed)
                    && let Some(p) = state.pane_anywhere(key.pane)
                    && let Some(card) =
                        p.lx.compact
                            .checkpoints
                            .iter()
                            .rev()
                            .find(|c| !prev_ids.contains(&c.id))
                            .cloned()
                {
                    coordinator.emit_compact_notice_updated(
                        &key.session,
                        card,
                        Some(p.lx.chat.revision),
                        true,
                    );
                }
            }
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
        }
        AppEvent::SubagentWaitReady {
            key,
            targets,
            timed_out,
            all,
            mode,
            timeout_ms,
            auto_continue,
            reply,
        } => {
            chat::handle_subagent_wait_ready(
                state,
                streams,
                persistence,
                key,
                targets,
                timed_out,
                all,
                mode,
                timeout_ms,
                auto_continue,
                reply,
            );
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            mirror_background_started_runs(state, coordinator, session_panes, steer_rxs);
        }
        AppEvent::HybridAcp(event) => {
            let Some(event) = hybrid_attention::intercept_daemon_interaction(
                state,
                streams,
                persistence,
                coordinator,
                event,
            ) else {
                persistence.pump(state);
                return;
            };
            let ext_notify = match &event {
                chat::hybrid::HybridAcpEvent::StreamEvent {
                    parent_session,
                    agent_id,
                    event: acp_ev,
                    ..
                } => Some((
                    parent_session.clone(),
                    agent_id.clone(),
                    matches!(acp_ev, crate::chat::hybrid::AcpEvent::ProcessExited { .. }),
                )),
                chat::hybrid::HybridAcpEvent::TurnFinished {
                    parent_session,
                    agent_id,
                    ..
                }
                | chat::hybrid::HybridAcpEvent::SetModelReady {
                    parent_session,
                    agent_id,
                    ..
                } => Some((parent_session.clone(), agent_id.clone(), true)),
                chat::hybrid::HybridAcpEvent::SpawnReady(payload) => Some((
                    payload.parent_session.clone(),
                    payload.agent_id.clone(),
                    true,
                )),
                chat::hybrid::HybridAcpEvent::ResumeReady(payload) => Some((
                    payload.parent_session.clone(),
                    payload.record.agent_id.clone(),
                    true,
                )),
                chat::hybrid::HybridAcpEvent::WaitReady { .. }
                | chat::hybrid::HybridAcpEvent::CatalogProbed(_) => None,
            };
            let prev_flush = ext_notify
                .as_ref()
                .and_then(|(_, id, _)| streams.hybrid.last_transcript_flush.get(id).copied());
            chat::hybrid::handle_acp_event(state, streams, persistence, event);
            if let Some((parent_sid, agent_id, always_emit)) = ext_notify {
                let flushed =
                    streams.hybrid.last_transcript_flush.get(&agent_id).copied() != prev_flush;
                if always_emit || flushed {
                    coordinator.emit_external_agent_updated(&parent_sid, &agent_id);
                }
            }
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            drain_daemon_background_reports(
                state,
                streams,
                persistence,
                ev_tx,
                coordinator,
                session_panes,
                steer_rxs,
                root_pane,
            );
        }
        AppEvent::TitleGenerated(event) => {
            match event {
                chat::TitleGeneratedEvent::Session {
                    workspace,
                    session_id,
                    initial_title,
                    title,
                } => {
                    let (_, persisted_title) = chat::handle_session_title_generated_persisted(
                        state,
                        persistence,
                        &workspace,
                        &session_id,
                        &initial_title,
                        title.as_deref(),
                    );
                    if let Some(new_title) = persisted_title {
                        coordinator.notify_session_title_updated(
                            &workspace,
                            &session_id,
                            &new_title,
                        );
                    }
                }
                other => {
                    chat::handle_title_generated(state, persistence, other);
                }
            }
            persistence.pump(state);
        }
        AppEvent::ProcessesReaped {
            workspace,
            epoch,
            snapshots,
        } => {
            chat::persist_terminal_snapshots(persistence, &workspace, &epoch, &snapshots);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
