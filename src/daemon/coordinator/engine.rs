//! Daemon 无头 Native/Hybrid 执行引擎桥接：在独立线程内复用既有 `ChatStreams` + `Persistence`。
//!
//! 设计原则：
//! - 零复制既有 LLM 流/工具/Subagent/BTW/Hooks/MCP/Hybrid 执行逻辑；
//! - 每个活跃 `session_id` 在无头 `AppState` 中分配独立虚拟 `PaneId`，互不阻塞；
//! - 捕获全部 `AppEvent::ChatNet` / `AgentHost` 状态变化并镜像发布到 [`SessionCoordinator`] 与 `EventFeed`。

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};

use crate::app::state::AppState;
use crate::app::update;
use crate::db::Database;
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, ChatNetEvent, ChatStreams};
use crate::tiling::PaneId;

use super::{CoordinatorError, SessionCoordinator};
use crate::daemon::protocol::{LiveToolSnapshot, StartTurnRequest, StartTurnResponse};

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
    // 启动恢复上次异常退出残留的 streaming 消息与旁路状态（按文件锁过滤，不触碰活跃会话）。
    if let Some(database) = persistence.database() {
        chat::rewind::recover_startup(database);
        chat::btw::recover_startup(database);
    }

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<AppEvent>();
    let (proc_tx, mut proc_rx) = mpsc::unbounded_channel::<crate::chat::process::ProcessUiEvent>();
    let mut streams = ChatStreams::default();
    streams.set_process_sender(proc_tx);
    streams.set_event_sender(ev_tx.clone());

    let mut session_panes: HashMap<String, PaneId> = HashMap::new();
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
                            session_id,
                            *req,
                        );
                        let _ = reply.send(res);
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
                    event,
                );
            }
            proc_ev = proc_rx.recv() => {
                if let Some(ev) = proc_ev {
                    chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
                }
            }
            _ = tick.tick() => {
                chat::pump_chat_streams(&mut state, &mut streams, &ev_tx, &persistence);
                let alive_subs = streams.subagents.len();
                coordinator.update_background_counts(0, alive_subs);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_start_turn(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    session_id: Option<String>,
    req: StartTurnRequest,
) -> Result<StartTurnResponse, CoordinatorError> {
    if req.prompt.trim().is_empty() {
        return Err(CoordinatorError::BadRequest("prompt is empty".into()));
    }
    if let Some(sid) = session_id.as_deref()
        && coordinator.session_snapshot(sid).live.is_some()
    {
        return Err(CoordinatorError::Busy("Session busy".into()));
    }
    let pane = allocate_virtual_pane(state, session_panes, session_id.as_deref(), &req);
    let _ = persistence.ensure_workspace_for_daemon(&req.env.workspace);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.session_id = session_id.clone();
        if let Some(sel) = req.model.clone() {
            target.lx.chat.selection = Some(sel);
        }
        target.lx.input = req.prompt.clone();
        target.lx.cursor = target.lx.input.len();
    }
    if !update::try_send(state, pane) {
        return Err(CoordinatorError::BadRequest(
            "failed to submit turn (check model selection or session state)".into(),
        ));
    }
    chat::guard_begin_turns(state, streams, persistence);
    persistence.pump(state);
    chat::pump_chat_streams(state, streams, ev_tx, persistence);

    let (bound_sid, assistant_id, started_at) = state
        .pane_anywhere(pane)
        .and_then(|p| {
            let sid = p.lx.chat.session_id.clone()?;
            let asst = match &p.lx.chat.request {
                crate::app::state::RequestState::Streaming { assistant_id, .. } => {
                    assistant_id.clone()
                }
                _ => return None,
            };
            Some((
                sid,
                asst,
                p.lx.chat
                    .turn_started_at_ms
                    .unwrap_or_else(crate::db::now_ms),
            ))
        })
        .ok_or_else(|| CoordinatorError::Internal("turn did not enter streaming state".into()))?;

    session_panes.insert(bound_sid.clone(), pane);
    let (resp, _cancel_rx, _steer_rx) = coordinator.begin_run(
        bound_sid,
        req.env.workspace.to_string_lossy().into_owned(),
        req.prompt.lines().next().unwrap_or("Session").to_string(),
        String::new(),
        req.prompt,
        assistant_id,
        0,
        req.model,
        started_at,
        req.env,
        false,
    )?;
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
    {
        return existing;
    }
    let root = state.active_tab().layout.focus();
    let pane = state
        .active_tab_mut()
        .split_pane(root, ratatui::layout::Direction::Vertical)
        .unwrap_or(root);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = crate::app::state::PaneView::Lx;
        target.lx.set_project_root(Some(req.env.workspace.clone()));
    }
    pane
}

fn handle_engine_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    event: AppEvent,
) {
    match event {
        AppEvent::ChatNet(net) => {
            mirror_chat_net_to_coordinator(&net, coordinator);
            match net {
                ChatNetEvent::Delta { key, deltas } => {
                    update::on_stream_delta(state, &key, &deltas);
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
                    let rev = state
                        .pane_anywhere(key.pane)
                        .map(|p| i64::try_from(p.lx.chat.revision).unwrap_or(0))
                        .unwrap_or(0);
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
                    coordinator.settle_run(
                        &key.session,
                        status,
                        stop_reason,
                        error_code,
                        usage.input,
                        usage.output,
                        None,
                        rev,
                    );
                    streams.finish(&key);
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
        AppEvent::AgentHost(host_ev) => {
            chat::handle_agent_host_event(state, streams, persistence, host_ev);
            persistence.pump(state);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
        }
        _ => {}
    }
}

fn mirror_chat_net_to_coordinator(net: &ChatNetEvent, coordinator: &SessionCoordinator) {
    if let ChatNetEvent::Delta { key, deltas } = net {
        for delta in deltas {
            match delta {
                crate::chat::events::ChatDelta::Part(part) => {
                    coordinator.apply_part_delta(
                        &key.session,
                        0,
                        part.kind.as_str(),
                        part.text.clone(),
                        None,
                    );
                }
                crate::chat::events::ChatDelta::ToolInputStarted {
                    call_id,
                    name,
                    ordinal,
                } => {
                    coordinator.apply_tool_update(
                        &key.session,
                        LiveToolSnapshot {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            position: i64::try_from(*ordinal).unwrap_or(0),
                            arguments_json: String::new(),
                            status: "input_streaming".into(),
                            summary_json: None,
                            error: None,
                            result_json: None,
                        },
                    );
                }
                _ => {}
            }
        }
    }
}
