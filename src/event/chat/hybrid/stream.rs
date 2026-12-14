//! Hybrid 外部 ACP Agent 流式事件、轮次结算与句柄终态回收。

use std::time::Instant;

use crate::app::state::{AppState, ExternalAgentRunView};
use crate::chat::hybrid::{AcpEvent, ExternalAgentStatus, ExternalTranscriptItem, truncate_report};
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::super::ChatStreams;
pub(crate) use super::sync::{
    enforce_idle_cap, handle_cancel_external_agents, handle_load_external_agents,
    handle_stop_external_agents, reap_idle_external_agents_with_ttl,
};
use super::{ExternalRunHandle, elicitation, permission};

/// 连续重试告警触发阈值（达到时在日志与活动摘要突出提醒）。
const RETRY_WARN_THRESHOLD: u32 = 3;
/// 活动摘要最大字符数（单行）。
const MAX_ACTIVITY_CHARS: usize = 120;

/// 若尾部仍在思考且只有单块（`ended <= started`），在下一事件到达时封口耗时。
pub(super) fn close_trailing_thought(transcript: &mut [ExternalTranscriptItem], ts: i64) {
    if let Some(ExternalTranscriptItem::Thought {
        started_at_ms: Some(started),
        ended_at_ms,
        ..
    }) = transcript.last_mut()
        && ended_at_ms.is_none_or(|ended| ended <= *started)
    {
        *ended_at_ms = Some(ts);
    }
}

/// 处理来自 ACP 子进程 stdout 的异步流式事件与进程退出。
pub(crate) fn handle_stream_event(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    event: AcpEvent,
) -> bool {
    if let AcpEvent::PermissionAsked { request, reply } = event {
        return permission::handle_permission_asked(state, streams, pane, agent_id, request, reply);
    }
    if let AcpEvent::ElicitationAsked { request, reply } = event {
        return elicitation::handle_elicitation_asked(
            state, streams, pane, agent_id, request, reply,
        );
    }
    if let AcpEvent::ElicitationCompleted { elicitation_id } = event {
        return elicitation::handle_elicitation_completed(
            state,
            streams,
            pane,
            agent_id,
            &elicitation_id,
        );
    }

    if let AcpEvent::ProcessExited {
        exit_code,
        stderr_tail,
    } = event
    {
        let Some(mut handle) = streams.hybrid.runs.remove(agent_id) else {
            return false;
        };
        if handle.status == ExternalAgentStatus::Running {
            close_trailing_thought(&mut handle.transcript, now_ms());
            if !handle.current_turn_text.trim().is_empty() {
                handle.last_report = Some(truncate_report(&handle.current_turn_text));
            }
        }
        let (final_status, error_msg) =
            if handle.status == ExternalAgentStatus::Idle && exit_code == Some(0) {
                (ExternalAgentStatus::Completed, None)
            } else if handle.status == ExternalAgentStatus::Running && handle.interrupted_by_user {
                (ExternalAgentStatus::Interrupted, None)
            } else {
                (
                    ExternalAgentStatus::Failed,
                    Some(format_process_exit_error(exit_code, stderr_tail.as_deref())),
                )
            };
        let (view_pane, view_session, view) =
            finalize_removed_handle(state, streams, persistence, handle, final_status, error_msg);
        broadcast_external_run_update(state, view_pane, &view_session, view);
        // 外部进程意外退出后立即尝试唤醒空闲父会话，避免汇报滞留在 `undelivered_terminal_runs`。
        super::settle::drain_external_reports(state, streams, persistence, view_pane);
        return true;
    }

    let Some(handle) = streams.hybrid.runs.get_mut(agent_id) else {
        return false;
    };
    if handle.parent_session != parent_session {
        return false;
    }

    match event {
        AcpEvent::ThoughtChunk { text, .. } => {
            handle.retry_count = 0;
            let ts = now_ms();
            if let Some(ExternalTranscriptItem::Thought {
                text: prev,
                started_at_ms,
                ended_at_ms,
            }) = handle.transcript.last_mut()
            {
                prev.push_str(&text);
                if started_at_ms.is_none() {
                    *started_at_ms = Some(ts);
                }
                *ended_at_ms = Some(ts);
            } else {
                handle.transcript.push(ExternalTranscriptItem::Thought {
                    text,
                    started_at_ms: Some(ts),
                    ended_at_ms: Some(ts),
                });
            }
            handle.live_activity = Some("Thinking...".to_string());
        }
        AcpEvent::TextChunk { text, .. } => {
            handle.retry_count = 0;
            close_trailing_thought(&mut handle.transcript, now_ms());
            handle.current_turn_text.push_str(&text);
            if let Some(ExternalTranscriptItem::Text { text: prev }) = handle.transcript.last_mut()
            {
                prev.push_str(&text);
            } else {
                handle
                    .transcript
                    .push(ExternalTranscriptItem::Text { text });
            }
            handle.live_activity = Some("Responding...".to_string());
        }
        AcpEvent::ToolCallStart {
            tool_call_id,
            title,
            kind,
            status,
            ..
        } => {
            handle.retry_count = 0;
            if !is_terminal_tool_status(&status) {
                handle.active_tool_calls.insert(tool_call_id.clone());
            }
            close_trailing_thought(&mut handle.transcript, now_ms());
            handle.live_activity = Some(clip_activity(&format!("{title} · {status}")));
            handle.transcript.push(ExternalTranscriptItem::ToolCall {
                tool_call_id,
                title,
                kind,
                status,
                output: None,
            });
        }
        AcpEvent::ToolCallUpdate {
            tool_call_id,
            title,
            kind,
            status,
            output,
            ..
        } => {
            handle.retry_count = 0;
            let tool_finished = status.as_deref().is_some_and(is_terminal_tool_status);
            if tool_finished {
                handle.active_tool_calls.remove(&tool_call_id);
            } else if status.is_some() {
                handle.active_tool_calls.insert(tool_call_id.clone());
            }
            close_trailing_thought(&mut handle.transcript, now_ms());
            if let Some(ExternalTranscriptItem::ToolCall {
                title: cur_title,
                kind: cur_kind,
                status: cur_status,
                output: cur_output,
                ..
            }) = handle.transcript.iter_mut().rev().find(|item| {
                matches!(
                    item,
                    ExternalTranscriptItem::ToolCall { tool_call_id: id, .. } if id == &tool_call_id
                )
            }) {
                if let Some(t) = title {
                    *cur_title = t;
                }
                if let Some(k) = kind {
                    *cur_kind = Some(k);
                }
                if let Some(s) = status {
                    *cur_status = s;
                }
                if let Some(out) = output {
                    *cur_output = Some(out);
                }
                handle.live_activity = Some(clip_activity(&format!("{cur_title} · {cur_status}")));
            } else {
                let fallback_title = title.unwrap_or_else(|| "Tool".to_string());
                let fallback_status = status.unwrap_or_else(|| "running".to_string());
                handle.live_activity = Some(clip_activity(&format!(
                    "{fallback_title} · {fallback_status}"
                )));
                handle.transcript.push(ExternalTranscriptItem::ToolCall {
                    tool_call_id,
                    title: fallback_title,
                    kind,
                    status: fallback_status,
                    output,
                });
            }
            // 工具完成边界：若所有在途工具均已结算且存在待注入 steer，进入两阶段串行软切换：
            // 只发 `session/cancel` 并挂入 `pending_cancel_replacement`，等旧 `session/prompt`
            // 返回释放 ACP 单 prompt 锁后再由 `handle_turn_finished` 发起新轮（避免 `-32603`）。
            if tool_finished
                && handle.active_tool_calls.is_empty()
                && !handle.pending_steers.is_empty()
            {
                let steered: Vec<String> = handle.pending_steers.drain(..).collect();
                let steer_raw = steered.join("\n\n");
                let already_cancelling = handle.pending_cancel_replacement.is_some();
                if let Some((existing, is_steer)) = handle.pending_cancel_replacement.as_mut() {
                    existing.push_str("\n\n");
                    existing.push_str(&steer_raw);
                    *is_steer = true;
                } else {
                    handle.pending_cancel_replacement = Some((steer_raw, true));
                    handle.transcript.push(ExternalTranscriptItem::Notice {
                        text: "Applying mid-turn instruction after tool boundary".to_string(),
                    });
                }
                if !already_cancelling {
                    let _ = handle.client.session_cancel(&handle.acp_session_id);
                }
            }
        }
        AcpEvent::RetryNotice {
            message,
            attempt,
            next_ms,
            ..
        } => {
            handle.retry_count = handle.retry_count.saturating_add(1);
            let display_attempt = attempt.unwrap_or(handle.retry_count);
            let prefix = if handle.retry_count >= RETRY_WARN_THRESHOLD {
                tracing::warn!(
                    target: "lx::hybrid",
                    agent_id = %handle.agent_id,
                    retry_count = handle.retry_count,
                    attempt = display_attempt,
                    message = %message,
                    "external ACP agent experiencing repeated retries"
                );
                format!("Repeated retry (#{display_attempt}): ")
            } else {
                format!("Retry #{display_attempt}: ")
            };
            let delay = next_ms
                .map(|ms| format!(" (next in {ms}ms)"))
                .unwrap_or_default();
            let text = format!("{prefix}{message}{delay}");
            handle.live_activity = Some(clip_activity(&text));
            handle
                .transcript
                .push(ExternalTranscriptItem::Notice { text });
        }
        AcpEvent::ModelConfigUpdated { config, .. } => {
            if !config.is_empty() {
                handle.available_models = config.options;
            }
            let next = config.current.filter(|value| !value.trim().is_empty());
            if let Some(next) = next
                && handle.model.as_deref() != Some(next.as_str())
            {
                handle.model = Some(next.clone());
                if let Some(database) = persistence.database()
                    && let Err(err) = database.update_external_run_model(
                        &handle.workspace,
                        &handle.agent_id,
                        &next,
                    )
                {
                    tracing::warn!(
                        target: "lx::hybrid",
                        agent_id = %handle.agent_id,
                        error = %err,
                        "failed to persist external model update"
                    );
                }
            }
        }
        AcpEvent::PermissionAsked { .. }
        | AcpEvent::ElicitationAsked { .. }
        | AcpEvent::ElicitationCompleted { .. }
        | AcpEvent::ProcessExited { .. } => {}
    }

    let view = handle.to_run_view();
    let target_pane = handle.parent_pane;
    let target_session = handle.parent_session.clone();
    let _ = super::settle::maybe_flush_live_transcript(streams, persistence, agent_id, false);
    crate::app::update::apply_external_run_update(state, target_pane, &target_session, view);
    crate::app::update::request_external_cards_refresh(state, target_pane);
    true
}

/// 判断 ACP 工具状态字符串是否已进入终态（用于判定安全软切换边界）。
fn is_terminal_tool_status(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "completed" | "failed" | "error" | "cancelled" | "canceled" | "done"
    )
}

/// 处理 `session/prompt` 轮次结束事件。
#[allow(clippy::too_many_arguments)]
pub(crate) fn handle_turn_finished(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    _pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    turn_id: u64,
    result: Result<String, String>,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get(agent_id) else {
        return false;
    };
    if handle.parent_session != parent_session
        || handle.turn_id != turn_id
        || handle.status != ExternalAgentStatus::Running
    {
        return false;
    }

    // 两阶段串行软切换：无论旧 `session/prompt` 是返回 `Ok("cancelled")` 还是 `Err("cancelled")`，
    // 只要存在 `pending_cancel_replacement`，说明旧轮已彻底退出并释放 ACP 单 prompt 锁，
    // 此时安全发起新提示词，绝不误判为 `Failed`。
    let replacement_pending = handle.pending_cancel_replacement.is_some();
    let effective_result = if replacement_pending {
        Ok("replaced".to_string())
    } else {
        result
    };

    match effective_result {
        Ok(_stop_reason) => {
            let pane_id = handle.parent_pane;
            if handle.waiting_interaction.is_some() {
                permission::cancel_approvals_for_agent(state, streams, pane_id, agent_id);
                elicitation::cancel_elicitations_for_agent(state, streams, pane_id, agent_id);
            }
            let idle_seq = streams.hybrid.alloc_seq();
            let Some(handle) = streams.hybrid.runs.get_mut(agent_id) else {
                return false;
            };
            let finished_at = now_ms();
            handle.active_tool_calls.clear();
            close_trailing_thought(&mut handle.transcript, finished_at);
            // 优先消费两阶段软切换挂起的新提示词，其次未触发软切换的 steer，最后 FIFO 排队追问。
            let next_message =
                if let Some((replacement, is_steer)) = handle.pending_cancel_replacement.take() {
                    let mut steered = vec![replacement];
                    steered.extend(handle.pending_steers.drain(..));
                    if is_steer || steered.len() > 1 {
                        Some(super::lifecycle::format_steer_prompt(&steered))
                    } else {
                        steered.into_iter().next()
                    }
                } else if !handle.pending_steers.is_empty() {
                    let steered: Vec<String> = handle.pending_steers.drain(..).collect();
                    Some(super::lifecycle::format_steer_prompt(&steered))
                } else {
                    handle.queued_messages.pop_front()
                };
            if let Some(next_message) = next_message {
                handle.transcript.push(ExternalTranscriptItem::User {
                    text: next_message.clone(),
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
                handle.last_active_at_ms = finished_at;
                handle.waiting_interaction = None;
                let _ = handle.interaction_paused.send_replace(false);
                handle.turn_id = handle.turn_id.saturating_add(1);
                let _ = handle.done.send_replace(false);

                let next_turn_id = handle.turn_id;
                let client = std::sync::Arc::clone(&handle.client);
                let turn_flush_tx = handle.turn_flush_tx.clone();
                let acp_session_id = handle.acp_session_id.clone();
                let db_ws = handle.workspace.clone();
                let transcript_json =
                    serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
                let view_pane = handle.parent_pane;
                let view_session = handle.parent_session.clone();
                let view = handle.to_run_view();

                if let Some(database) = persistence.database()
                    && let Err(err) = database.update_external_run_state(
                        &db_ws,
                        agent_id,
                        "running",
                        None,
                        None,
                        Some(&transcript_json),
                        None,
                    )
                {
                    tracing::warn!(target: "lx::hybrid", agent_id = %agent_id, error = %err, "failed to persist queued external turn");
                }
                super::lifecycle::launch_prompt_turn(
                    next_turn_id,
                    client,
                    acp_session_id,
                    next_message,
                    turn_flush_tx,
                );
                broadcast_external_run_update(state, view_pane, &view_session, view);
                return true;
            }
            handle.status = ExternalAgentStatus::Idle;
            handle.idle_since = Some(Instant::now());
            handle.idle_seq = idle_seq;
            handle.last_active_at_ms = finished_at;
            handle.live_activity = None;
            handle.retry_count = 0;
            handle.completed_at_ms = None;
            handle.error_message = None;
            handle.waiting_interaction = None;
            let _ = handle.interaction_paused.send_replace(false);
            if !handle.current_turn_text.trim().is_empty() {
                handle.last_report = Some(truncate_report(&handle.current_turn_text));
            }
            let _ = handle.done.send_replace(true);

            let db_ws = handle.workspace.clone();
            let report = handle.last_report.clone();
            let transcript_json =
                serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
            let view_pane = handle.parent_pane;
            let view_session = handle.parent_session.clone();
            let view = handle.to_run_view();

            if let Some(database) = persistence.database()
                && let Err(err) = database.update_external_run_state(
                    &db_ws,
                    agent_id,
                    "idle",
                    report.as_deref(),
                    None,
                    Some(&transcript_json),
                    None,
                )
            {
                tracing::warn!(target: "lx::hybrid", agent_id = %agent_id, error = %err, "failed to persist external turn completion");
            }
            streams.hybrid.last_transcript_flush.remove(agent_id);

            broadcast_external_run_update(state, view_pane, &view_session, view);
            enforce_idle_cap(state, streams, persistence, Some(agent_id));
            super::settle::drain_external_reports(state, streams, persistence, view_pane);
            true
        }
        Err(err) => {
            let Some(mut handle) = streams.hybrid.runs.remove(agent_id) else {
                return false;
            };
            if !handle.queued_messages.is_empty() {
                let dropped = handle.queued_messages.len();
                handle.queued_messages.clear();
                handle.transcript.push(ExternalTranscriptItem::Notice {
                    text: format!(
                        "Turn failed; {dropped} queued follow-up message(s) were discarded"
                    ),
                });
            }
            if !handle.current_turn_text.trim().is_empty() {
                handle.last_report = Some(truncate_report(&handle.current_turn_text));
            }
            let (view_pane, view_session, view) = finalize_removed_handle(
                state,
                streams,
                persistence,
                handle,
                ExternalAgentStatus::Failed,
                Some(err),
            );
            broadcast_external_run_update(state, view_pane, &view_session, view);
            super::settle::drain_external_reports(state, streams, persistence, view_pane);
            true
        }
    }
}

/// 将外部实例状态更新与卡片脏标记广播到共享同一父会话的全部窗格（至少覆盖 `primary_pane`）。
pub(super) fn broadcast_external_run_update(
    state: &mut AppState,
    primary_pane: PaneId,
    session_id: &str,
    view: ExternalAgentRunView,
) {
    let mut target_panes: Vec<PaneId> = state
        .all_pane_ids()
        .into_iter()
        .filter(|pane_id| {
            state
                .pane_anywhere(*pane_id)
                .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id))
        })
        .collect();
    if !target_panes.contains(&primary_pane) {
        target_panes.push(primary_pane);
    }
    for pane_id in target_panes {
        crate::app::update::apply_external_run_update(state, pane_id, session_id, view.clone());
        crate::app::update::request_external_cards_refresh(state, pane_id);
    }
}

/// 结算并回收已摘除的外部运行句柄：取消审批、唤醒等待器、落库终态、后台关进程组。
pub(crate) fn finalize_removed_handle(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    handle: ExternalRunHandle,
    final_status: ExternalAgentStatus,
    error_message: Option<String>,
) -> (PaneId, String, ExternalAgentRunView) {
    finalize_removed_handle_at(
        state,
        streams,
        persistence,
        handle,
        final_status,
        error_message,
        now_ms(),
    )
}

/// 结算并回收已摘除的外部运行句柄，允许显式指定 `completed_at`（空闲回收时冻结在最后活跃时间）。
pub(crate) fn finalize_removed_handle_at(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    mut handle: ExternalRunHandle,
    final_status: ExternalAgentStatus,
    error_message: Option<String>,
    completed_at: i64,
) -> (PaneId, String, ExternalAgentRunView) {
    permission::cancel_approvals_for_agent(state, streams, handle.parent_pane, &handle.agent_id);
    elicitation::cancel_elicitations_for_agent(
        state,
        streams,
        handle.parent_pane,
        &handle.agent_id,
    );
    handle.status = final_status;
    handle.idle_since = None;
    handle.live_activity = None;
    handle.completed_at_ms = Some(completed_at);
    handle.error_message = error_message.clone();
    handle.waiting_interaction = None;
    handle.queued_messages.clear();
    streams
        .hybrid
        .last_transcript_flush
        .remove(&handle.agent_id);
    let keep_undelivered = match final_status {
        ExternalAgentStatus::Cancelled => false,
        ExternalAgentStatus::Completed | ExternalAgentStatus::Interrupted => {
            !handle.wait_result_delivered
        }
        _ => true,
    };
    if keep_undelivered {
        handle.wait_result_delivered = false;
        streams
            .hybrid
            .undelivered_terminal_runs
            .insert(handle.agent_id.clone(), handle.parent_session.clone());
    } else {
        handle.wait_result_delivered = true;
        streams
            .hybrid
            .undelivered_terminal_runs
            .remove(&handle.agent_id);
    }
    let _ = handle.interaction_paused.send_replace(false);
    let _ = handle.done.send_replace(true);
    if final_status == ExternalAgentStatus::Failed {
        streams.hybrid.notify_failed(&handle.agent_id);
    }

    let transcript_json =
        serde_json::to_string(&handle.transcript).unwrap_or_else(|_| "[]".to_string());
    if let Some(database) = persistence.database() {
        let _ = database.update_external_run_state(
            &handle.workspace,
            &handle.agent_id,
            final_status.as_str(),
            handle.last_report.as_deref(),
            error_message.as_deref(),
            Some(&transcript_json),
            Some(completed_at),
        );
    }

    let view = handle.to_run_view();
    let pane = handle.parent_pane;
    let parent_session = handle.parent_session;
    let provider = handle.provider;
    let pool_cwd = handle.pool_cwd;
    let client = handle.client;
    let acp_session_id = handle.acp_session_id;
    let pool = streams.hybrid.client_pool.clone();
    tokio::spawn(async move {
        pool.release_session(&provider, &pool_cwd, client, Some(&acp_session_id))
            .await;
    });

    (pane, parent_session, view)
}

fn format_process_exit_error(exit_code: Option<i32>, stderr_tail: Option<&str>) -> String {
    let code_text = exit_code
        .map(|c| format!("exited with status {c}"))
        .unwrap_or_else(|| "terminated unexpectedly".to_string());
    match stderr_tail.map(str::trim).filter(|s| !s.is_empty()) {
        Some(tail) => format!("external ACP process {code_text}: {tail}"),
        None => format!("external ACP process {code_text}"),
    }
}

fn clip_activity(text: &str) -> String {
    let line = text.lines().next().unwrap_or(text).trim();
    if line.chars().count() <= MAX_ACTIVITY_CHARS {
        return line.to_string();
    }
    let clipped: String = line.chars().take(MAX_ACTIVITY_CHARS).collect();
    format!("{clipped}...")
}
