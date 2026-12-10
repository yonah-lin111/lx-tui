//! Daemon 无头 Native/Hybrid 执行引擎桥接：在独立线程内复用既有 `ChatStreams` + `Persistence`。
//!
//! 设计原则：
//! - 零复制既有 LLM 流/工具/Subagent/BTW/Hooks/MCP/Hybrid 执行逻辑；
//! - 启动与每轮开始前加载最新模型/沙箱/子 Agent 配置，续轮前从 SQLite 加载完整历史；
//! - 每个活跃 `session_id` 在无头 `AppState` 中分配独立虚拟 `PaneId`，互不阻塞；
//! - 捕获全部 `ChatNet` / `AgentHost` 变化并镜像发布到 [`SessionCoordinator`] 与 `EventFeed`，
//!   包括真实 `position` 的正文/思考增量、工具状态卡片以及 `ApproveSandbox`/`AskUser` 对等仲裁。

mod hybrid_attention;
mod pane_lifecycle;

use self::pane_lifecycle::cleanup_idle_virtual_panes;

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use crate::app::state::{AppState, AssistantStepView, LxEntry, ToolCallView, ToolStatus};
use crate::app::update;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, AgentHostEvent, ChatNetEvent, ChatStreams};
use crate::tiling::PaneId;

use super::{CoordinatorError, SessionCoordinator};
use crate::daemon::protocol::{
    AttentionPrompt, AttentionReply, LiveToolSnapshot, StartTurnRequest, StartTurnResponse,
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
    },
    BackgroundControl {
        session_id: String,
        req: crate::daemon::protocol::BackgroundControlRequest,
    },
    Shutdown,
}

/// 在专用线程启动无头执行引擎并返回指令发送端。
pub fn spawn_headless_engine(
    db_path: PathBuf,
    coordinator: SessionCoordinator,
) -> Result<mpsc::UnboundedSender<EngineCommand>, String> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<EngineCommand>();
    std::thread::Builder::new()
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
    Ok(cmd_tx)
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
    let mut tick = tokio::time::interval(Duration::from_millis(50));

    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(EngineCommand::Shutdown) | None => break,
                    Some(EngineCommand::Cancel { session_id }) => {
                        if let Some(&pane) = session_panes.get(&session_id) {
                            update::stop_stream(&mut state, pane);
                            chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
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
                        let pane = session_panes.get(&session_id).copied().unwrap_or(root_pane);
                        match req {
                            crate::daemon::protocol::BackgroundControlRequest::StopExternal {
                                agent_id,
                            } => {
                                let notify_id = agent_id.clone().unwrap_or_default();
                                state.effects.push(
                                    crate::app::effects::Effect::StopExternalAgents {
                                        pane,
                                        session_id: session_id.clone(),
                                        agent_id,
                                    },
                                );
                                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                                persistence.pump(&mut state);
                                coordinator.emit_external_agent_updated(&session_id, &notify_id);
                            }
                            crate::daemon::protocol::BackgroundControlRequest::CancelExternal {
                                agent_id,
                            } => {
                                let notify_id = agent_id.clone().unwrap_or_default();
                                state.effects.push(
                                    crate::app::effects::Effect::CancelExternalAgents {
                                        pane: Some(pane),
                                        session_id: session_id.clone(),
                                        agent_id,
                                    },
                                );
                                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                                persistence.pump(&mut state);
                                coordinator.emit_external_agent_updated(&session_id, &notify_id);
                            }
                            crate::daemon::protocol::BackgroundControlRequest::StopSubagents {
                                agent_id,
                            } => {
                                state.effects.push(
                                    crate::app::effects::Effect::StopSubagentsByUser {
                                        session_id: session_id.clone(),
                                        agent_id,
                                    },
                                );
                                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                                persistence.pump(&mut state);
                                coordinator.emit_subagent_updated(&session_id, "");
                            }
                            crate::daemon::protocol::BackgroundControlRequest::StopProcess {
                                process_session_id,
                            } => {
                                if let Some(rt) = streams.runtimes.get(&session_id) {
                                    let manager = rt.manager().clone();
                                    tokio::spawn(async move {
                                        manager.stop_many(vec![process_session_id]).await;
                                    });
                                }
                            }
                            crate::daemon::protocol::BackgroundControlRequest::StopAllProcesses => {
                                if let Some(rt) = streams.runtimes.get(&session_id) {
                                    let manager = rt.manager().clone();
                                    let ids: Vec<u64> = manager
                                        .snapshots()
                                        .into_iter()
                                        .filter(|s| !s.state.is_terminal() || s.background_alive)
                                        .map(|s| s.session_id)
                                        .collect();
                                    if !ids.is_empty() {
                                        tokio::spawn(async move {
                                            manager.stop_many(ids).await;
                                        });
                                    }
                                }
                            }
                            crate::daemon::protocol::BackgroundControlRequest::BackgroundRunningShell => {
                                if let Some(rt) = streams.runtimes.get(&session_id) {
                                    let _ = rt.manager().background_foreground_processes();
                                }
                            }
                        }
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
                }
            }
            _ = tick.tick() => {
                // 消费外部终端经 `/api/sessions/:sid/steer` 注入或撤回的引导消息。
                let mut pumped_steer = false;
                for (sid, rx) in steer_rxs.iter_mut() {
                    while let Ok(cmd) = rx.try_recv() {
                        match cmd {
                            super::SteerCommand::Push { steer_id, text } => {
                                if let Some(&pane) = session_panes.get(sid)
                                    && let Some(target) = state.pane_mut_anywhere(pane)
                                {
                                    let before = target.lx.chat.pending_steers.len();
                                    target.lx.clear();
                                    target.lx.insert_str(&text);
                                    update::try_send(&mut state, pane);
                                    if let Some(target) = state.pane_mut_anywhere(pane)
                                        && target.lx.chat.pending_steers.len() > before
                                    {
                                        while target.lx.chat.daemon_steer_ids.len() + 1
                                            < target.lx.chat.pending_steers.len()
                                        {
                                            target.lx.chat.daemon_steer_ids.push(None);
                                        }
                                        target.lx.chat.daemon_steer_ids.push(steer_id);
                                    }
                                    pumped_steer = true;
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
                if pumped_steer {
                    persistence.pump(&mut state);
                }
                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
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
                let alive_procs: usize = streams
                    .runtimes
                    .sessions()
                    .iter()
                    .filter_map(|sid| streams.runtimes.get(sid))
                    .map(|rt| rt.manager().running_count())
                    .sum();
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
}

async fn reload_engine_configs(state: &mut AppState) {
    chat::connect::load_models_snapshot(state).await;
    state.connect_env = crate::config::ai::collect_preset_env_snapshot();
    state.subagents_config = crate::config::subagents::load_subagents_or_default();
    state.sandbox = crate::config::sandbox::load_sandbox_or_default();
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

    let pane = allocate_virtual_pane(state, session_panes, session_id.as_deref(), &req);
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
        if let Some(sid) = session_id.clone() {
            target.lx.chat.session_id = Some(sid);
        }
        if let Some(sel) = req.model.clone() {
            target.lx.chat.selection = Some(sel);
        }
        target.lx.input = req.prompt.clone();
        target.lx.cursor = target.lx.input.len();
    }
    let submitted = if req.attachments.is_empty() {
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

    let (bound_sid, user_msg_id, assistant_id, assistant_seq, started_at, title) = state
        .pane_anywhere(pane)
        .and_then(|p| {
            let sid = p.lx.chat.session_id.clone()?;
            let asst_id = match &p.lx.chat.request {
                crate::app::state::RequestState::Streaming { assistant_id, .. } => {
                    assistant_id.clone()
                }
                _ => return None,
            };
            let user_id =
                p.lx.chat
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .map(|m| m.id.clone())
                    .unwrap_or_default();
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
    let (resp, _cancel_rx, steer_rx) = coordinator.begin_run(
        bound_sid.clone(),
        req.env.workspace.to_string_lossy().into_owned(),
        title,
        user_msg_id,
        req.prompt,
        assistant_id,
        assistant_seq,
        req.model,
        started_at,
        req.env,
        false,
    )?;
    steer_rxs.insert(bound_sid, steer_rx);
    Ok(resp)
}

fn allocate_virtual_pane(
    state: &mut AppState,
    session_panes: &mut HashMap<String, PaneId>,
    session_id: Option<&str>,
    req: &StartTurnRequest,
) -> PaneId {
    if let Some(sid) = session_id
        && let Some(&existing) = session_panes.get(sid)
        && state.pane_anywhere(existing).is_some()
        && state.workspace_cwd_for_pane(existing).as_deref() == Some(req.env.workspace.as_path())
    {
        return existing;
    }
    // 按 `req.env.workspace` 分配独立 Workspace，避免不同工作区并发共享同一 Daemon 时
    // 互相覆写 `Workspace.cwd` 造成会话/工具/数据库键串扰。
    let ws_idx = if let Some(idx) = state
        .workspaces
        .iter()
        .position(|ws| ws.cwd.as_deref() == Some(req.env.workspace.as_path()))
    {
        idx
    } else {
        let name = req
            .env
            .workspace
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace")
            .to_string();
        state
            .workspaces
            .push(crate::app::state::Workspace::single_terminal(
                name,
                Some(req.env.workspace.clone()),
            ));
        state.workspaces.len() - 1
    };
    let tab_idx = state.workspaces[ws_idx].active_tab;
    let tab = &mut state.workspaces[ws_idx].tabs[tab_idx];
    let root = tab.layout.focus();
    let pane = tab
        .split_pane(root, ratatui::layout::Direction::Vertical)
        .unwrap_or(root);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = crate::app::state::PaneView::Lx;
        target.lx.set_project_root(Some(req.env.workspace.clone()));
    }
    pane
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
                    usage,
                    billing,
                    throughput,
                    ..
                } => {
                    update::on_stream_finished(state, &key, &reason, usage, billing, throughput);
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
                    let (status, stop_reason, error_code) = match reason {
                        crate::chat::events::StopReason::Complete => {
                            ("complete".into(), Some("complete".into()), None)
                        }
                        crate::chat::events::StopReason::Cancelled => {
                            ("interrupted".into(), Some("cancelled".into()), None)
                        }
                        crate::chat::events::StopReason::Failed { code } => {
                            ("failed".into(), None, Some(code))
                        }
                    };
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
                    streams.finish(&key);
                    steer_rxs.remove(&key.session);
                    cleanup_idle_virtual_panes(
                        state,
                        streams,
                        coordinator,
                        session_panes,
                        root_pane,
                    );
                }
                ChatNetEvent::SessionCost {
                    session_id,
                    cost_usd,
                } => {
                    update::add_session_cost_usd_for_session(state, &session_id, cost_usd);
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
                let prompt = AttentionPrompt::AskUser {
                    question: first.map(|q| q.question.clone()).unwrap_or_default(),
                    options: first
                        .map(|q| q.options.iter().map(|o| o.label.clone()).collect())
                        .unwrap_or_default(),
                    allow_custom: true,
                };
                let first_id = first.map(|q| q.id.clone()).unwrap_or_else(|| "q1".into());
                if let Some(rx) = coordinator.raise_attention(target_sid, call_id, prompt) {
                    tokio::spawn(async move {
                        match rx.await {
                            Ok(AttentionReply::AskUser {
                                answer: Some(ans),
                                cancelled: false,
                            }) => {
                                let mut map = std::collections::BTreeMap::new();
                                map.insert(first_id, vec![ans]);
                                let _ = reply.send(Ok(map));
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
                let steer_probe = match &other {
                    AgentHostEvent::SteerInputs { key, .. } => {
                        let prev_asst = coordinator.active_assistant_id(&key.session);
                        let prev_pending = state
                            .pane_anywhere(key.pane)
                            .map(|p| p.lx.chat.pending_steers.len())
                            .unwrap_or(0);
                        Some((key.clone(), prev_asst, prev_pending))
                    }
                    _ => None,
                };
                let prev_subagent_count = streams.subagents.len();
                chat::handle_agent_host_event(state, streams, persistence, other);
                persistence.pump(state);
                if let Some((key, Some(prev_asst_id), prev_pending)) = steer_probe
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
                    let consumed_steers =
                        prev_pending.saturating_sub(p.lx.chat.pending_steers.len());
                    coordinator.begin_turn_segment(
                        &key.session,
                        prev_asst_id,
                        user_id,
                        user_text,
                        subagent_report_json,
                        new_asst_id.clone(),
                        asst_seq,
                        None,
                        consumed_steers,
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
                usage,
                billing,
                throughput,
            );
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            mirror_background_started_runs(state, coordinator, session_panes, steer_rxs);
            cleanup_idle_virtual_panes(state, streams, coordinator, session_panes, root_pane);
            if let Some((parent_key, root_sid)) = meta {
                mirror_all_tools_of_active_message(state, &parent_key, coordinator);
                coordinator.emit_subagent_updated(&root_sid, &key.session);
                if parent_key.session != root_sid {
                    coordinator.emit_subagent_updated(&parent_key.session, &key.session);
                }
            }
        }
        AppEvent::SubagentAutoCompact { key, notice, reply } => {
            chat::handle_subagent_auto_compact(state, streams, persistence, &key, &notice, reply);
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
            mirror_background_started_runs(state, coordinator, session_panes, steer_rxs);
            cleanup_idle_virtual_panes(state, streams, coordinator, session_panes, root_pane);
        }
        AppEvent::TitleGenerated(event) => {
            chat::handle_title_generated(state, persistence, event);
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

/// 在 `update::on_stream_delta` 更新无头 `AppState` 后，按真实 `position` 镜像增量与工具到 Daemon SSE。
fn mirror_deltas_after_state_update(
    state: &AppState,
    key: &crate::app::state::RequestKey,
    deltas: &[crate::chat::events::ChatDelta],
    coordinator: &SessionCoordinator,
) {
    let Some(pane) = state.pane_anywhere(key.pane) else {
        return;
    };
    let asst = pane
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant");
    for delta in deltas {
        match delta {
            crate::chat::events::ChatDelta::Part(part) => {
                // 正文开始时 `on_stream_delta` 会隐式关闭前面的开放思考块：同步补发完成时刻，
                // 避免另一终端的 `○ Thinking` 一直停在空心运行态。
                if part.kind == crate::chat::events::PartKind::Text
                    && let Some(m) = asst
                {
                    mirror_closed_reasoning_parts(&key.session, m, coordinator);
                }
                let pos = asst
                    .and_then(|m| {
                        m.steps.iter().rev().find_map(|s| match s {
                            AssistantStepView::Part { position, part: p }
                                if p.kind == part.kind =>
                            {
                                Some(*position)
                            }
                            _ => None,
                        })
                    })
                    .unwrap_or(0);
                coordinator.apply_part_delta(
                    &key.session,
                    pos,
                    part.kind.as_str(),
                    part.text.clone(),
                    None,
                );
            }
            crate::chat::events::ChatDelta::ReasoningEnded { .. } => {
                if let Some(m) = asst {
                    mirror_closed_reasoning_parts(&key.session, m, coordinator);
                }
            }
            crate::chat::events::ChatDelta::ToolInputStarted { .. }
            | crate::chat::events::ChatDelta::ToolInputEnded { .. } => {
                if let Some(m) = asst {
                    mirror_closed_reasoning_parts(&key.session, m, coordinator);
                }
                mirror_all_tools_of_active_message(state, key, coordinator);
            }
            crate::chat::events::ChatDelta::Usage(usage) => {
                if let Some(ctx_tokens) = pane.lx.chat.context_tokens {
                    coordinator.emit_context_usage(&key.session, ctx_tokens);
                }
                if let Some(out) = usage.output.and_then(|v| u64::try_from(v).ok()) {
                    coordinator.apply_phase(
                        &key.session,
                        crate::ui::text::chat::LOADING_LABEL.to_string(),
                        out,
                    );
                }
            }
            _ => {}
        }
    }
}

fn mirror_closed_reasoning_parts(
    session_id: &str,
    asst: &crate::app::state::ChatMessageView,
    coordinator: &SessionCoordinator,
) {
    let existing = coordinator.session_snapshot(session_id).live;
    for step in &asst.steps {
        if let AssistantStepView::Part { position, part } = step
            && part.kind == crate::chat::events::PartKind::Reasoning
            && let Some(completed_at) = part.completed_at_ms
        {
            let already_closed = existing.as_ref().is_some_and(|live| {
                live.parts.iter().any(|p| {
                    p.position == *position && p.kind == "reasoning" && p.completed_at_ms.is_some()
                })
            });
            if !already_closed {
                coordinator.apply_part_delta(
                    session_id,
                    *position,
                    "reasoning",
                    String::new(),
                    Some(completed_at),
                );
            }
        }
    }
}

fn mirror_all_tools_of_active_message(
    state: &AppState,
    key: &crate::app::state::RequestKey,
    coordinator: &SessionCoordinator,
) {
    let Some(pane) = state.pane_anywhere(key.pane) else {
        return;
    };
    let Some(asst) = pane
        .lx
        .chat
        .messages
        .iter()
        .rev()
        .find(|m| m.role == "assistant")
    else {
        return;
    };
    for step in &asst.steps {
        if let AssistantStepView::Tool { call, .. } = step {
            coordinator.apply_tool_update(&key.session, tool_view_to_live(call));
        }
    }
}

fn tool_view_to_live(call: &ToolCallView) -> LiveToolSnapshot {
    let status = match call.status {
        ToolStatus::InputStreaming => "input_streaming",
        ToolStatus::Pending => "pending",
        ToolStatus::Running => "running",
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Cancelled => "cancelled",
        ToolStatus::Interrupted => "interrupted",
    };
    LiveToolSnapshot {
        call_id: call.call_id.clone(),
        name: call.name.clone(),
        position: call.position,
        arguments_json: call.arguments_json.clone(),
        status: status.to_string(),
        summary_json: None,
        error: call.error.clone(),
        result_json: call.result_json.clone(),
    }
}

/// 当子代理或外部代理汇报自动唤醒了某个无头会话时，将其登记进 `SessionCoordinator` 以便广播 SSE。
fn mirror_background_started_runs(
    state: &AppState,
    coordinator: &SessionCoordinator,
    session_panes: &HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::SteerCommand>>,
) {
    for (sid, &pane) in session_panes {
        if coordinator.has_active_run(sid) {
            continue;
        }
        let Some(p) = state.pane_anywhere(pane) else {
            continue;
        };
        let crate::app::state::RequestState::Streaming { assistant_id, .. } = &p.lx.chat.request
        else {
            continue;
        };
        let user_msg = p.lx.chat.messages.iter().rev().find(|m| m.role == "user");
        let user_id = user_msg.map(|m| m.id.clone()).unwrap_or_default();
        let user_text = user_msg
            .map(|m| {
                m.text_parts()
                    .map(|part| part.content.as_str())
                    .collect::<String>()
            })
            .unwrap_or_default();
        let subagent_report_json = user_msg
            .filter(|m| !m.reports.is_empty())
            .map(|m| crate::chat::agent::reports_to_json(&m.reports));
        let asst_seq =
            p.lx.chat
                .messages
                .iter()
                .rev()
                .find(|m| m.id == *assistant_id)
                .map(|m| m.sequence)
                .unwrap_or(0);
        let title =
            p.lx.chat
                .session_title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "Session".to_string());
        let workspace = state
            .workspace_cwd_for_pane(pane)
            .or_else(|| p.lx.chat.project_root.clone())
            .unwrap_or_default();
        let env = crate::daemon::protocol::ClientTurnEnv {
            workspace: workspace.clone(),
            cwd: workspace.clone(),
            ..Default::default()
        };
        let model = state.models.settings.default_model.clone();
        if let Ok((_, _cancel_rx, steer_rx)) = coordinator.begin_run_with_reports(
            sid.clone(),
            workspace.to_string_lossy().into_owned(),
            title,
            user_id,
            user_text,
            subagent_report_json,
            assistant_id.clone(),
            asst_seq,
            model,
            p.lx.chat
                .turn_started_at_ms
                .unwrap_or_else(crate::db::now_ms),
            env,
            false,
        ) {
            steer_rxs.insert(sid.clone(), steer_rx);
        }
    }
}

#[cfg(test)]
mod tests;
