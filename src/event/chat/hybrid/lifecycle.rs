//! Hybrid 外部 ACP Agent 生命周期分发与存活句柄操作（`send` / `interrupt` / `close` / `list`）。
//!
//! 异步子进程启动与 `session/load` 恢复位于 [`super::spawn_resume`]；
//! 流式事件与全路径回收位于 [`super::stream`]。

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};

use crate::app::state::{AppState, RequestKey};
use crate::chat::agent_loop::HostError;
use crate::chat::hybrid::{
    AcpClient, AcpEvent, ERR_BUSY, ERR_LIMIT_REACHED, ERR_NOT_ACTIVE, ERR_NOT_FOUND,
    ERR_NOT_INSTALLED, ERR_UNAVAILABLE, ERR_UNKNOWN_PROVIDER, ExternalAgentCatalogEntry,
    ExternalAgentItemView, ExternalAgentSpec, ExternalAgentStatus, ExternalTranscriptItem,
    HybridOp, HybridOutcome, MAX_CONCURRENT_EXTERNAL_AGENTS, find_spec, truncate_report,
};
use crate::db::service::Persistence;
use crate::event::AppEvent;
use crate::tiling::PaneId;

use super::super::ChatStreams;
use super::{
    HybridAcpEvent, elicitation, model, permission, resolve_catalog, resolve_db_workspace,
    spawn_resume, stream, wait,
};

pub(crate) use spawn_resume::{handle_resume_ready, handle_spawn_ready};
pub(crate) use stream::{
    handle_cancel_external_agents, handle_load_external_agents, handle_stop_external_agents,
    handle_stream_event, handle_turn_finished,
};

/// 分派 `hybrid_agent` 全部 7 个生命周期动作。
pub(crate) fn handle_op(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: RequestKey,
    call_id: &str,
    op: HybridOp,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    match op {
        HybridOp::Spawn {
            provider,
            title,
            task,
            model,
            cwd,
        } => {
            spawn_resume::spawn(
                state,
                streams,
                persistence,
                key,
                call_id,
                provider,
                title,
                task,
                model,
                cwd,
                reply,
            );
            false
        }
        HybridOp::Send {
            target,
            message,
            interrupt,
        } => send(
            state,
            streams,
            persistence,
            &key,
            &target,
            message,
            interrupt,
            reply,
        ),
        HybridOp::Steer { target, message } => {
            steer(state, streams, persistence, &key, &target, message, reply)
        }
        HybridOp::Wait {
            targets,
            mode,
            timeout_ms,
        } => wait::wait(
            state,
            streams,
            persistence,
            key,
            targets,
            mode,
            timeout_ms,
            reply,
        ),
        HybridOp::Interrupt { target } => {
            interrupt(state, streams, persistence, &key, &target, reply)
        }
        HybridOp::Resume { target } => {
            spawn_resume::resume(state, streams, persistence, key, &target, reply);
            false
        }
        HybridOp::Close { target } => close(state, streams, persistence, &key, &target, reply),
        HybridOp::SetModel { target, model } => {
            model::handle_set_model_op(state, streams, persistence, &key, &target, &model, reply)
        }
        HybridOp::List => {
            list(state, streams, persistence, &key, reply);
            false
        }
    }
}

/// 单外部实例运行中待发送追问队列上限。
const MAX_QUEUED_EXTERNAL_MESSAGES: usize = 16;

/// 向存活外部实例发送后续提示：
/// - `Idle`：立即进入 `Running` 启动新轮 `session/prompt`；
/// - `Running` 且 `interrupt == false`：入队等待当前轮结束后自动续跑；
/// - `Running` 且 `interrupt == true`：先发送 `session/cancel` 打断当前轮、保留半程输出并立即改向新提示。
// 格式化外部 ACP 工具边界软切换的附加提示词（全英文，提示外部代理在既有进度上继续）。
pub(super) fn format_steer_prompt(messages: &[String]) -> String {
    let body = messages.join("\n\n");
    format!(
        "Additional instruction for your current task:\n{body}\n\n\
         Continue from your progress so far and apply this instruction."
    )
}

/// `hybrid_agent(action="send", delivery="steer")`：
/// - 目标 `Idle` 时直接启动新轮；
/// - 目标 `Running` 且有在途工具调用时暂存至 `handle.pending_steers`，等工具完成边界触发软切换；
/// - 目标 `Running` 且无在途工具时立刻 `session/cancel` + 续发（保留 `queued_messages`）。
fn steer(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
    message: String,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let workspace = resolve_db_workspace(state, streams, key);
    let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) else {
        let code = missing_target_code(persistence, workspace.as_deref(), &key.session, target);
        let _ = reply.send(Err(HostError::Failed {
            code: code.to_string(),
        }));
        return false;
    };
    let Some((status, has_active_tools, provider)) = streams.hybrid.runs.get(&agent_id).map(|h| {
        (
            h.status,
            !h.active_tool_calls.is_empty(),
            h.provider.clone(),
        )
    }) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_FOUND.to_string(),
        }));
        return false;
    };
    if status == ExternalAgentStatus::Running {
        if has_active_tools {
            let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) else {
                return false;
            };
            if handle.pending_steers.len() >= MAX_QUEUED_EXTERNAL_MESSAGES {
                let _ = reply.send(Err(HostError::Failed {
                    code: ERR_BUSY.to_string(),
                }));
                return false;
            }
            handle.pending_steers.push_back(message);
            let _ = reply.send(Ok(HybridOutcome::InputSent {
                agent_id,
                provider,
                status: "steer_pending".to_string(),
            }));
            return false;
        }
        // 无在途工具：走两阶段串行软切换——只发 `session/cancel` 并把新提示词挂入
        // `pending_cancel_replacement`，等旧 `session/prompt` 在 `handle_turn_finished` 返回后再发新 prompt，
        // 彻底避免 ACP 服务端报 `-32603 Session already has an active ACP prompt`。
        let (client, acp_session_id, parent_pane) = {
            let Some(handle) = streams.hybrid.runs.get(&agent_id) else {
                return false;
            };
            (
                Arc::clone(&handle.client),
                handle.acp_session_id.clone(),
                handle.parent_pane,
            )
        };
        let already_cancelling = streams
            .hybrid
            .runs
            .get(&agent_id)
            .is_some_and(|h| h.pending_cancel_replacement.is_some());
        if let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) {
            if let Some(existing) = handle.pending_cancel_replacement.as_mut() {
                existing.push_str("\n\n");
                existing.push_str(&message);
            } else {
                handle.pending_cancel_replacement =
                    Some(format_steer_prompt(std::slice::from_ref(&message)));
                handle.transcript.push(ExternalTranscriptItem::Notice {
                    text: "Cancelling current turn to apply mid-turn instruction".to_string(),
                });
            }
        }
        if !already_cancelling {
            let _ = client.session_cancel(&acp_session_id);
            permission::cancel_approvals_for_agent(state, streams, parent_pane, &agent_id);
            elicitation::cancel_elicitations_for_agent(state, streams, parent_pane, &agent_id);
        }
        let _ = reply.send(Ok(HybridOutcome::InputSent {
            agent_id,
            provider,
            status: "steered".to_string(),
        }));
        return true;
    }
    send(
        state,
        streams,
        persistence,
        key,
        target,
        message,
        false,
        reply,
    )
}

#[allow(clippy::too_many_arguments)]
fn send(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
    message: String,
    interrupt: bool,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let Some(app_sender) = streams.event_sender.clone() else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_UNAVAILABLE.to_string(),
        }));
        return false;
    };
    let workspace = resolve_db_workspace(state, streams, key);

    let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) else {
        let code = missing_target_code(persistence, workspace.as_deref(), &key.session, target);
        let _ = reply.send(Err(HostError::Failed {
            code: code.to_string(),
        }));
        return false;
    };

    let Some(current_status) = streams.hybrid.runs.get(&agent_id).map(|h| h.status) else {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_FOUND.to_string(),
        }));
        return false;
    };

    if current_status == ExternalAgentStatus::Running {
        if !interrupt {
            let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) else {
                return false;
            };
            if handle.queued_messages.len() >= MAX_QUEUED_EXTERNAL_MESSAGES {
                let _ = reply.send(Err(HostError::Failed {
                    code: ERR_BUSY.to_string(),
                }));
                return false;
            }
            handle.queued_messages.push_back(message);
            let provider = handle.provider.clone();
            let _ = reply.send(Ok(HybridOutcome::InputSent {
                agent_id,
                provider,
                status: "queued".to_string(),
            }));
            return false;
        }
        // `interrupt == true`：两阶段串行切换——先发 `session/cancel` 取消当前轮次并挂起新提示词，
        // 等旧 `session/prompt` 返回释放单 prompt 锁后，再由 `handle_turn_finished` 发起新轮次。
        let (client, acp_session_id, parent_pane, provider) = {
            let Some(handle) = streams.hybrid.runs.get(&agent_id) else {
                return false;
            };
            (
                Arc::clone(&handle.client),
                handle.acp_session_id.clone(),
                handle.parent_pane,
                handle.provider.clone(),
            )
        };
        let already_cancelling = streams
            .hybrid
            .runs
            .get(&agent_id)
            .is_some_and(|h| h.pending_cancel_replacement.is_some());
        if let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) {
            handle.queued_messages.clear();
            handle.pending_steers.clear();
            handle.pending_cancel_replacement = Some(message);
            if !already_cancelling {
                handle.transcript.push(ExternalTranscriptItem::Notice {
                    text: "Turn interrupted for new instruction".to_string(),
                });
            }
        }
        if !already_cancelling {
            let _ = client.session_cancel(&acp_session_id);
            permission::cancel_approvals_for_agent(state, streams, parent_pane, &agent_id);
            elicitation::cancel_elicitations_for_agent(state, streams, parent_pane, &agent_id);
        }
        let _ = reply.send(Ok(HybridOutcome::InputSent {
            agent_id,
            provider,
            status: ExternalAgentStatus::Running.as_str().to_string(),
        }));
        return true;
    } else if !current_status.is_active() {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_ACTIVE.to_string(),
        }));
        return false;
    } else if active_running_count(streams, &key.session) >= MAX_CONCURRENT_EXTERNAL_AGENTS {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_LIMIT_REACHED.to_string(),
        }));
        return false;
    }

    let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) else {
        return false;
    };
    handle.transcript.push(ExternalTranscriptItem::User {
        text: message.clone(),
    });
    handle.current_turn_text.clear();
    handle.last_report = None;
    handle.error_message = None;
    handle.completed_at_ms = None;
    handle.retry_count = 0;
    handle.interrupted_by_user = false;
    handle.wait_result_delivered = false;
    handle.live_activity = Some("Running...".to_string());
    handle.status = ExternalAgentStatus::Running;
    handle.idle_since = None;
    handle.last_active_at_ms = crate::db::now_ms();
    handle.waiting_interaction = None;
    let _ = handle.interaction_paused.send_replace(false);
    handle.turn_id = handle.turn_id.saturating_add(1);
    let _ = handle.done.send_replace(false);

    let turn_id = handle.turn_id;
    let client = Arc::clone(&handle.client);
    let turn_flush_tx = handle.turn_flush_tx.clone();
    let acp_session_id = handle.acp_session_id.clone();
    let provider = handle.provider.clone();
    let pane = handle.parent_pane;
    let parent_session = handle.parent_session.clone();
    let db_ws = handle.workspace.clone();
    let transcript_json =
        serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
    let view = handle.to_run_view();
    streams.hybrid.undelivered_terminal_runs.remove(&agent_id);

    if let Some(database) = persistence.database()
        && let Err(err) = database.update_external_run_state(
            &db_ws,
            &agent_id,
            "running",
            None,
            None,
            Some(&transcript_json),
            None,
        )
    {
        tracing::warn!(target: "lx::hybrid", agent_id = %agent_id, error = %err, "failed to persist external send state");
    }

    let _ = app_sender;
    launch_prompt_turn(turn_id, client, acp_session_id, message, turn_flush_tx);

    crate::app::update::apply_external_run_update(state, pane, &parent_session, view);
    crate::app::update::request_external_cards_refresh(state, pane);

    let _ = reply.send(Ok(HybridOutcome::InputSent {
        agent_id,
        provider,
        status: ExternalAgentStatus::Running.as_str().to_string(),
    }));
    true
}

/// 打断进行中的外部 Agent 轮次：发 `session/cancel`、清理审批、转 `Idle`、保留半程输出并唤醒等待者。
fn interrupt(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let workspace = resolve_db_workspace(state, streams, key);
    let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) else {
        let code = missing_target_code(persistence, workspace.as_deref(), &key.session, target);
        let _ = reply.send(Err(HostError::Failed {
            code: code.to_string(),
        }));
        return false;
    };

    let Some((previous_status, pane, acp_session_id, client)) =
        streams.hybrid.runs.get(&agent_id).map(|h| {
            (
                h.status,
                h.parent_pane,
                h.acp_session_id.clone(),
                Arc::clone(&h.client),
            )
        })
    else {
        return false;
    };

    if !previous_status.is_active() {
        let _ = reply.send(Err(HostError::Failed {
            code: ERR_NOT_ACTIVE.to_string(),
        }));
        return false;
    }

    if previous_status == ExternalAgentStatus::Running {
        let _ = client.session_cancel(&acp_session_id);
        permission::cancel_approvals_for_agent(state, streams, pane, &agent_id);
        elicitation::cancel_elicitations_for_agent(state, streams, pane, &agent_id);
    }

    let idle_seq = streams.hybrid.alloc_seq();
    let Some(handle) = streams.hybrid.runs.get_mut(&agent_id) else {
        return false;
    };
    handle.interrupted_by_user = true;
    handle.queued_messages.clear();
    handle.pending_steers.clear();
    handle.active_tool_calls.clear();
    handle.pending_cancel_replacement = None;
    if previous_status == ExternalAgentStatus::Running {
        handle.wait_result_delivered = false;
    }
    handle.retry_count = 0;
    handle.turn_id = handle.turn_id.saturating_add(1);
    handle.status = ExternalAgentStatus::Idle;
    handle.idle_since = Some(std::time::Instant::now());
    handle.idle_seq = idle_seq;
    handle.last_active_at_ms = crate::db::now_ms();
    handle.live_activity = None;
    handle.completed_at_ms = None;
    handle.waiting_interaction = None;
    let _ = handle.interaction_paused.send_replace(false);
    if !handle.current_turn_text.trim().is_empty() {
        handle.last_report = Some(truncate_report(&handle.current_turn_text));
    }
    if previous_status == ExternalAgentStatus::Running {
        handle.transcript.push(ExternalTranscriptItem::Notice {
            text: "Turn interrupted; external agent is idle".to_string(),
        });
    }
    let _ = handle.done.send_replace(true);

    let provider = handle.provider.clone();
    let parent_session = handle.parent_session.clone();
    let db_ws = handle.workspace.clone();
    let report = handle.last_report.clone();
    let transcript_json =
        serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
    let view = handle.to_run_view();

    if let Some(database) = persistence.database()
        && let Err(err) = database.update_external_run_state(
            &db_ws,
            &agent_id,
            "idle",
            report.as_deref(),
            None,
            Some(&transcript_json),
            None,
        )
    {
        tracing::warn!(target: "lx::hybrid", agent_id = %agent_id, error = %err, "failed to persist external interrupt state");
    }

    stream::broadcast_external_run_update(state, pane, &parent_session, view);
    stream::enforce_idle_cap(state, streams, persistence, Some(&agent_id));

    let _ = reply.send(Ok(HybridOutcome::Interrupted {
        agent_id,
        provider,
        previous_status: previous_status.as_str().to_string(),
        status: ExternalAgentStatus::Idle.as_str().to_string(),
    }));
    true
}

/// 关闭外部实例：摘除句柄、取消审批、异步关闭进程组、DB 记 `cancelled`、唤醒等待者。
fn close(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    target: &str,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) -> bool {
    let workspace = resolve_db_workspace(state, streams, key);
    let Some(agent_id) = resolve_live_handle_id(streams, &key.session, target) else {
        let code = missing_target_code(persistence, workspace.as_deref(), &key.session, target);
        let _ = reply.send(Err(HostError::Failed {
            code: code.to_string(),
        }));
        return false;
    };

    let Some(handle) = streams.hybrid.runs.remove(&agent_id) else {
        return false;
    };
    streams.hybrid.undelivered_terminal_runs.remove(&agent_id);
    let previous_status = handle.status.as_str().to_string();
    let provider = handle.provider.clone();
    let (view_pane, view_session, view) = stream::finalize_removed_handle(
        state,
        streams,
        persistence,
        handle,
        ExternalAgentStatus::Cancelled,
        None,
    );
    crate::app::update::apply_external_run_update(state, view_pane, &view_session, view);
    crate::app::update::request_external_cards_refresh(state, view_pane);

    let _ = reply.send(Ok(HybridOutcome::Closed {
        agent_id,
        provider,
        previous_status,
    }));
    true
}

/// 列出当前会话所有外部 Agent 实例（内存存活态合并 DB 历史记录）。
fn list(
    state: &AppState,
    streams: &ChatStreams,
    persistence: &Persistence,
    key: &RequestKey,
    reply: oneshot::Sender<Result<HybridOutcome, HostError>>,
) {
    let workspace = resolve_db_workspace(state, streams, key);
    let mut items_by_id: HashMap<String, (i64, ExternalAgentItemView)> = HashMap::new();

    if let Some((db, ws)) = persistence.database().zip(workspace.as_deref())
        && let Ok(records) = db.list_external_runs(ws, &key.session)
    {
        for record in records {
            let created = record.created_at_ms;
            let id = record.agent_id.clone();
            let stopped_by_user = streams.hybrid.user_stopped.contains(&id);
            let status = wait::normalized_db_fallback_status(streams, &record);
            items_by_id.insert(
                id,
                (
                    created,
                    wait::item_view_from_record_with_status(&record, stopped_by_user, Some(status)),
                ),
            );
        }
    }

    for handle in streams.hybrid.runs.values() {
        if handle.parent_session == key.session {
            let stopped_by_user = streams.hybrid.user_stopped.contains(&handle.agent_id);
            items_by_id.insert(
                handle.agent_id.clone(),
                (handle.started_at_ms, handle.to_item_view(stopped_by_user)),
            );
        }
    }

    let mut ordered: Vec<(i64, ExternalAgentItemView)> = items_by_id.into_values().collect();
    ordered.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.agent_id.cmp(&b.1.agent_id)));
    let agents = ordered.into_iter().map(|(_, item)| item).collect();
    let _ = reply.send(Ok(HybridOutcome::Listed { agents }));
}

pub(super) fn spawn_stream_forwarder(
    pane: PaneId,
    parent_session: String,
    agent_id: String,
    mut event_rx: mpsc::UnboundedReceiver<AcpEvent>,
    app_sender: mpsc::UnboundedSender<AppEvent>,
) -> mpsc::UnboundedSender<(u64, Result<String, String>)> {
    let (turn_tx, mut turn_rx) = mpsc::unbounded_channel::<(u64, Result<String, String>)>();
    tokio::spawn(async move {
        let send_stream = |event: AcpEvent| -> bool {
            app_sender
                .send(AppEvent::HybridAcp(HybridAcpEvent::StreamEvent {
                    pane,
                    parent_session: parent_session.clone(),
                    agent_id: agent_id.clone(),
                    event,
                }))
                .is_ok()
        };
        loop {
            tokio::select! {
                biased;
                maybe_ev = event_rx.recv() => {
                    let Some(event) = maybe_ev else {
                        while let Ok((turn_id, result)) = turn_rx.try_recv() {
                            if app_sender
                                .send(AppEvent::HybridAcp(HybridAcpEvent::TurnFinished {
                                    pane,
                                    parent_session: parent_session.clone(),
                                    agent_id: agent_id.clone(),
                                    turn_id,
                                    result,
                                }))
                                .is_err()
                            {
                                break;
                            }
                        }
                        break;
                    };
                    if !send_stream(event) {
                        break;
                    }
                }
                maybe_done = turn_rx.recv() => {
                    let Some((turn_id, result)) = maybe_done else {
                        continue;
                    };
                    // 同一单任务中先排空已入队的流事件，保证 `StreamEvent` 绝对早于 `TurnFinished` 到达事件循环。
                    while let Ok(event) = event_rx.try_recv() {
                        if !send_stream(event) {
                            return;
                        }
                    }
                    if app_sender
                        .send(AppEvent::HybridAcp(HybridAcpEvent::TurnFinished {
                            pane,
                            parent_session: parent_session.clone(),
                            agent_id: agent_id.clone(),
                            turn_id,
                            result,
                        }))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
    turn_tx
}

pub(super) fn launch_prompt_turn(
    turn_id: u64,
    client: Arc<AcpClient>,
    acp_session_id: String,
    prompt_text: String,
    turn_flush_tx: mpsc::UnboundedSender<(u64, Result<String, String>)>,
) {
    tokio::spawn(async move {
        let result = client.session_prompt(&acp_session_id, &prompt_text).await;
        let _ = turn_flush_tx.send((turn_id, result));
    });
}

pub(super) fn active_running_count(streams: &ChatStreams, parent_session: &str) -> usize {
    let running_handles = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.parent_session == parent_session && h.status == ExternalAgentStatus::Running)
        .count();
    let pending_spawns = streams
        .hybrid
        .pending_spawns
        .values()
        .filter(|(_, s)| s.as_str() == parent_session)
        .count();
    running_handles + pending_spawns
}

pub(super) fn resolve_provider_launch(
    streams: &ChatStreams,
    provider: &str,
) -> Result<(&'static ExternalAgentSpec, OsString), String> {
    let spec = find_spec(provider).ok_or_else(|| ERR_UNKNOWN_PROVIDER.to_string())?;
    let catalog: Vec<ExternalAgentCatalogEntry> = resolve_catalog(streams);
    let entry = catalog
        .into_iter()
        .find(|item| item.id.eq_ignore_ascii_case(spec.id))
        .ok_or_else(|| ERR_NOT_INSTALLED.to_string())?;
    if !entry.installed {
        if entry.cli_installed && entry.requires_adapter {
            let pkg = spec.adapter_package.unwrap_or("ACP adapter");
            return Err(format!(
                "{ERR_NOT_INSTALLED}: {} ACP adapter ({pkg}) is not installed; install it in Settings -> Agents",
                spec.display_name
            ));
        }
        return Err(ERR_NOT_INSTALLED.to_string());
    }
    let program = entry
        .binary_path
        .map(|p| p.into_os_string())
        .or_else(|| entry.command.map(OsString::from))
        .ok_or_else(|| ERR_NOT_INSTALLED.to_string())?;
    Ok((spec, program))
}

pub(super) fn resolve_spawn_cwd(base_cwd: &Path, raw: Option<&str>) -> Result<PathBuf, String> {
    let resolved = match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => base_cwd.to_path_buf(),
        Some(custom) => {
            let p = Path::new(custom);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                base_cwd.join(p)
            }
        }
    };
    if !resolved.is_dir() {
        return Err(format!(
            "working directory does not exist: {}",
            resolved.display()
        ));
    }
    Ok(resolved)
}

pub(super) fn resolve_live_handle_id(
    streams: &ChatStreams,
    parent_session: &str,
    target: &str,
) -> Option<String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(exact) = streams
        .hybrid
        .runs
        .get(trimmed)
        .filter(|h| h.parent_session == parent_session)
    {
        return Some(exact.agent_id.clone());
    }
    let mut matches = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.parent_session == parent_session && h.agent_id.starts_with(trimmed));
    let first = matches.next()?;
    matches.next().is_none().then(|| first.agent_id.clone())
}

pub(super) fn missing_target_code(
    persistence: &Persistence,
    workspace: Option<&Path>,
    parent_session: &str,
    target: &str,
) -> &'static str {
    let exists_in_db = persistence
        .database()
        .zip(workspace)
        .and_then(|(db, ws)| {
            db.get_external_run(ws, parent_session, target)
                .ok()
                .flatten()
        })
        .is_some();
    if exists_in_db {
        ERR_NOT_ACTIVE
    } else {
        ERR_NOT_FOUND
    }
}
