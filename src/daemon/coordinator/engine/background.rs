//! Daemon 无头引擎的后台任务控制、进程快照查询与后台唤醒投影。

use std::collections::HashMap;

use tokio::sync::mpsc;

use crate::app::state::{AppState, AssistantStepView, ToolCallView, ToolStatus};
use crate::daemon::coordinator::SessionCoordinator;
use crate::daemon::protocol::{
    BackgroundControlRequest, DaemonProcessEntry, LiveToolSnapshot, SessionProcessesResponse,
};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::event::chat::{self, ChatStreams};
use crate::tiling::PaneId;

/// 处理来自外部终端的后台任务控制指令（停止外部代理/子代理/后台进程、`Ctrl+B` 后台化）。
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_background_control(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &HashMap<String, PaneId>,
    root_pane: PaneId,
    session_id: String,
    req: BackgroundControlRequest,
) {
    let bound_pane = session_panes.get(&session_id).copied();
    match req {
        BackgroundControlRequest::StopExternal { agent_id } => {
            let notify_id = agent_id.clone().unwrap_or_default();
            let pane = bound_pane.unwrap_or(root_pane);
            let prev_standalone = state
                .pane_anywhere(pane)
                .filter(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()))
                .and_then(|p| p.lx.chat.standalone_context_injections.last())
                .cloned();
            state
                .effects
                .push(crate::app::effects::Effect::StopExternalAgents {
                    pane,
                    session_id: session_id.clone(),
                    agent_id,
                });
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            persistence.pump(state);
            let after_standalone = state
                .pane_anywhere(pane)
                .filter(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()))
                .and_then(|p| p.lx.chat.standalone_context_injections.last())
                .cloned();
            if let Some(latest) = after_standalone
                && Some(&latest) != prev_standalone.as_ref()
            {
                coordinator.emit_standalone_context_injection(
                    &session_id,
                    latest.id,
                    latest.sequence,
                    latest.content,
                );
            }
            coordinator.emit_external_agent_updated(&session_id, &notify_id);
        }
        BackgroundControlRequest::CancelExternal { agent_id } => {
            let notify_id = agent_id.clone().unwrap_or_default();
            state
                .effects
                .push(crate::app::effects::Effect::CancelExternalAgents {
                    pane: bound_pane,
                    session_id: session_id.clone(),
                    agent_id,
                });
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            persistence.pump(state);
            coordinator.emit_external_agent_updated(&session_id, &notify_id);
        }
        BackgroundControlRequest::StopSubagents { agent_id } => {
            let pane = bound_pane.unwrap_or(root_pane);
            let prev_standalone = state
                .pane_anywhere(pane)
                .filter(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()))
                .and_then(|p| p.lx.chat.standalone_context_injections.last())
                .cloned();
            state
                .effects
                .push(crate::app::effects::Effect::StopSubagentsByUser {
                    session_id: session_id.clone(),
                    agent_id,
                });
            let _ = chat::apply_subagent_effects(state, streams, persistence);
            chat::pump_chat_streams(state, streams, ev_tx, persistence);
            persistence.pump(state);
            let after_standalone = state
                .pane_anywhere(pane)
                .filter(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()))
                .and_then(|p| p.lx.chat.standalone_context_injections.last())
                .cloned();
            if let Some(latest) = after_standalone
                && Some(&latest) != prev_standalone.as_ref()
            {
                coordinator.emit_standalone_context_injection(
                    &session_id,
                    latest.id,
                    latest.sequence,
                    latest.content,
                );
            }
            coordinator.emit_subagent_updated(&session_id, "");
        }
        BackgroundControlRequest::StopProcess { process_session_id } => {
            if let Some(rt) = streams.runtimes.get(&session_id) {
                let manager = rt.manager().clone();
                tokio::spawn(async move {
                    manager.stop_many(vec![process_session_id]).await;
                });
            }
        }
        BackgroundControlRequest::StopAllProcesses => {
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
        BackgroundControlRequest::BackgroundRunningShell => {
            if let Some(rt) = streams.runtimes.get(&session_id) {
                let _ = rt.manager().background_foreground_processes();
            }
        }
    }
}

/// 查询某会话在 Daemon 侧运行中的后台 Shell 进程快照及选中进程输出尾部。
pub(super) fn list_session_processes(
    streams: &ChatStreams,
    session_id: &str,
    active_process_id: Option<u64>,
) -> SessionProcessesResponse {
    let Some(runtime) = streams.runtimes.get(session_id) else {
        return SessionProcessesResponse {
            session_id: session_id.to_string(),
            processes: Vec::new(),
            output_lines: Vec::new(),
        };
    };
    let manager = runtime.manager();
    let snapshots: Vec<_> = manager
        .snapshots()
        .into_iter()
        .filter(|s| !s.state.is_terminal() || s.background_alive)
        .collect();
    let target_id = active_process_id
        .filter(|id| snapshots.iter().any(|s| s.session_id == *id))
        .or_else(|| snapshots.first().map(|s| s.session_id));
    let output_lines = target_id
        .and_then(|id| snapshots.iter().find(|s| s.session_id == id))
        .map(|s| s.tail.lines().map(str::to_string).collect())
        .unwrap_or_default();
    let processes = snapshots
        .into_iter()
        .map(|s| DaemonProcessEntry {
            session_id: s.session_id,
            command: s.command,
            cwd: s.cwd,
            tty: s.tty,
            started_at_ms: s.started_at_ms,
        })
        .collect();
    SessionProcessesResponse {
        session_id: session_id.to_string(),
        processes,
        output_lines,
    }
}

/// 周期同步各会话的后台运行中 Shell 进程数，数量变化时广播 `SessionProcessesUpdated`。
pub(super) fn sync_session_process_counts(
    streams: &ChatStreams,
    coordinator: &SessionCoordinator,
    last_counts: &mut HashMap<String, usize>,
) -> usize {
    let mut total = 0usize;
    let mut current: HashMap<String, usize> = HashMap::new();
    for sid in streams.runtimes.sessions() {
        let count = streams
            .runtimes
            .get(&sid)
            .map(|rt| rt.manager().running_count())
            .unwrap_or(0);
        total = total.saturating_add(count);
        if count > 0 {
            current.insert(sid, count);
        }
    }
    for (sid, &count) in &current {
        if last_counts.get(sid).copied().unwrap_or(0) != count {
            coordinator.emit_session_processes_updated(sid, count);
        }
    }
    for (sid, &prev) in last_counts.iter() {
        if prev > 0 && !current.contains_key(sid) {
            coordinator.emit_session_processes_updated(sid, 0);
        }
    }
    *last_counts = current;
    total
}

/// 当子代理或外部代理汇报自动唤醒了某个无头会话时，将其登记进 `SessionCoordinator` 以便广播 SSE。
pub(super) fn mirror_background_started_runs(
    state: &AppState,
    coordinator: &SessionCoordinator,
    session_panes: &HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<
        String,
        mpsc::UnboundedReceiver<crate::daemon::coordinator::SteerCommand>,
    >,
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
        let cwd = state
            .session_cwd_for_pane(pane)
            .unwrap_or_else(|| workspace.clone());
        let env = crate::daemon::protocol::ClientTurnEnv {
            workspace: workspace.clone(),
            cwd,
            entry_mode: if p.lx.entry.is_hybrid() {
                "hybrid".into()
            } else {
                "native".into()
            },
            sandbox_mode: "default".into(),
            sandbox_allow_all: p.lx.sandbox_allow_all,
            work_mode: p.lx.work_mode,
            ..Default::default()
        };
        let model =
            p.lx.chat
                .effective_selection(&state.models)
                .or_else(|| p.lx.chat.selection.clone())
                .or_else(|| state.models.default_selection());
        let initial_work_mode = crate::daemon::LiveWorkModeSnapshot {
            work_mode: p.lx.work_mode,
            work_mode_epoch: p.lx.work_mode_epoch,
            plan_bound_docs: p.lx.plan_bound_docs.clone(),
            pending_build_review: p.lx.pending_build_review.clone(),
        };
        if let Ok((_, _cancel_rx, steer_rx)) = coordinator.begin_run_with_reports(
            sid.clone(),
            workspace.to_string_lossy().into_owned(),
            title,
            user_id,
            user_text,
            Vec::new(),
            subagent_report_json,
            None,
            None,
            assistant_id.clone(),
            asst_seq,
            model,
            p.lx.chat
                .turn_started_at_ms
                .unwrap_or_else(crate::db::now_ms),
            env,
            initial_work_mode,
            false,
        ) {
            steer_rxs.insert(sid.clone(), steer_rx);
        }
    }
}

/// 在 `update::on_stream_delta` 更新无头 `AppState` 后，按真实 `position` 镜像增量与工具到 Daemon SSE。
pub(super) fn mirror_deltas_after_state_update(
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
                    let ctx_usage = pane
                        .lx
                        .chat
                        .context_usage
                        .context_tokens()
                        .map(|_| pane.lx.chat.context_usage);
                    coordinator.emit_context_usage(&key.session, ctx_tokens, ctx_usage);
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

pub(super) fn mirror_all_tools_of_active_message(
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

/// 进程输出/退出事件更新无头状态后，立即同步流式会话的活跃工具卡片与各会话运行中进程计数。
pub(super) fn mirror_streaming_tools_after_process_events(
    state: &AppState,
    streams: &ChatStreams,
    coordinator: &SessionCoordinator,
    session_panes: &HashMap<String, PaneId>,
    last_proc_counts: &mut HashMap<String, usize>,
) {
    for &pane in session_panes.values() {
        if let Some(target) = state.pane_anywhere(pane)
            && let crate::app::state::RequestState::Streaming { key, .. } = &target.lx.chat.request
        {
            mirror_all_tools_of_active_message(state, key, coordinator);
        }
    }
    let _ = sync_session_process_counts(streams, coordinator, last_proc_counts);
}
