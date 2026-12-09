//! Hybrid 外部 ACP Agent 流式事件、轮次结算与全路径停机/加载清理。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::app::state::{AppState, ExternalAgentRunView};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hybrid::{AcpEvent, ExternalAgentStatus, ExternalTranscriptItem, truncate_report};
use crate::db::now_ms;
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::super::ChatStreams;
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

    match result {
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
            close_trailing_thought(&mut handle.transcript, finished_at);
            // 若运行中收到排队追问，立即弹出队头续跑下一轮，不提前落回 Idle 也不触发过早唤醒。
            if let Some(next_message) = handle.queued_messages.pop_front() {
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

            broadcast_external_run_update(state, view_pane, &view_session, view);
            enforce_idle_cap(state, streams, persistence, Some(agent_id));
            super::settle::drain_external_reports(state, streams, persistence, view_pane);
            true
        }
        Err(err) => {
            let Some(mut handle) = streams.hybrid.runs.remove(agent_id) else {
                return false;
            };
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

/// 加载并同步某会话全部外部实例记录（DB 持久化记录 + 内存存活状态）到窗格。
pub(crate) fn handle_load_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
) -> bool {
    let matches_session = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id));
    if !matches_session {
        return false;
    }

    let workspace = state
        .chat_session_key_for_pane(pane)
        .or_else(|| state.workspace_cwd_for_pane(pane));
    let mut by_id: HashMap<String, ExternalAgentRunView> = HashMap::new();

    if let Some((db, ws)) = persistence.database().zip(workspace.as_deref()) {
        // 仅在内存不存在该会话任何活跃或在途实例时批量清理遗留 `running`/`idle` 行，避免误伤活进程。
        let has_live_active = streams
            .hybrid
            .runs
            .values()
            .any(|h| h.parent_session == session_id && h.status.is_active())
            || streams
                .hybrid
                .pending_spawns
                .values()
                .any(|(_, s)| s == session_id)
            || streams
                .hybrid
                .pending_resumes
                .values()
                .any(|(_, s)| s == session_id);
        // 客户端已连接后台 Daemon 时，外部 ACP 活进程由 Daemon 独占管理，客户端本地 `runs` 为空属正常，
        // 严禁把 Daemon 正在运行的 external 记录误判为崩溃残留并改写为 `interrupted`/`completed`。
        let managed_by_remote_daemon = state.daemon.connected;
        if !managed_by_remote_daemon && !has_live_active {
            let _ = db.recover_stale_external_runs(ws, session_id);
        }
        if let Ok(records) = db.list_external_runs(ws, session_id) {
            for record in records {
                let mut view = ExternalAgentRunView::from_record(&record);
                view.wait_pending_delivery = streams
                    .hybrid
                    .undelivered_terminal_runs
                    .contains_key(&record.agent_id);
                let is_live_or_pending = streams.hybrid.runs.contains_key(&view.agent_id)
                    || streams.hybrid.pending_spawns.contains_key(&view.agent_id)
                    || streams.hybrid.pending_resumes.contains_key(&view.agent_id);
                if !managed_by_remote_daemon
                    && matches!(
                        view.status,
                        ExternalAgentStatus::Running | ExternalAgentStatus::Idle
                    )
                    && !is_live_or_pending
                {
                    let recovered_status = if view.status == ExternalAgentStatus::Running {
                        ExternalAgentStatus::Interrupted
                    } else {
                        ExternalAgentStatus::Completed
                    };
                    let completed_at = if record.updated_at_ms >= record.created_at_ms {
                        record.updated_at_ms
                    } else {
                        now_ms()
                    };
                    let _ = db.update_external_run_state(
                        ws,
                        &view.agent_id,
                        recovered_status.as_str(),
                        None,
                        None,
                        None,
                        Some(completed_at),
                    );
                    view.status = recovered_status;
                    view.completed_at_ms = Some(completed_at);
                }
                by_id.insert(view.agent_id.clone(), view);
            }
        }
    }

    for handle in streams.hybrid.runs.values() {
        if handle.parent_session == session_id {
            by_id.insert(handle.agent_id.clone(), handle.to_run_view());
        }
    }

    let mut runs: Vec<ExternalAgentRunView> = by_id.into_values().collect();
    runs.sort_by(|a, b| {
        a.started_at_ms
            .cmp(&b.started_at_ms)
            .then_with(|| a.agent_id.cmp(&b.agent_id))
    });
    crate::app::update::apply_external_runs_loaded(state, pane, session_id, runs)
}

/// 用户主动停止外部 ACP 实例（停止面板或 `TaskTab::External` 按 `x`）。
pub(crate) fn handle_stop_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    let target_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && match agent_id {
                    Some(id) => h.agent_id == id,
                    None => h.status == ExternalAgentStatus::Running,
                }
        })
        .map(|h| h.agent_id.clone())
        .collect();

    let mut stopped = 0usize;
    // 同步拦截在途 `spawn`/`resume`；仅已落库的实例（`runs` 与 `pending_resumes`）写入 `user_stopped`，
    // 未落库的 `pending_spawns` 摘除占位即可，避免泄漏幽灵 ID。
    let pending_spawn_ids: Vec<String> = streams
        .hybrid
        .pending_spawns
        .iter()
        .filter(|(id, (_, s))| {
            s == session_id && agent_id.is_none_or(|target| target == id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in pending_spawn_ids {
        streams.hybrid.pending_spawns.remove(&id);
        stopped += 1;
    }
    let pending_resume_ids: Vec<String> = streams
        .hybrid
        .pending_resumes
        .iter()
        .filter(|(id, (_, s))| {
            s == session_id && agent_id.is_none_or(|target| target == id.as_str())
        })
        .map(|(id, _)| id.clone())
        .collect();
    for id in pending_resume_ids {
        streams.hybrid.pending_resumes.remove(&id);
        streams.hybrid.user_stopped.insert(id.clone());
        streams.notify_user_stop(&id);
        stopped += 1;
    }

    for id in target_ids {
        let Some(mut handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        handle.interrupted_by_user = true;
        streams.hybrid.user_stopped.insert(id.clone());
        let (view_pane, view_session, view) = finalize_removed_handle(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Interrupted,
            None,
        );
        crate::app::update::apply_external_run_update(state, view_pane, &view_session, view);
        crate::app::update::request_external_cards_refresh(state, view_pane);
        stopped += 1;
    }

    if agent_id.is_none() && stopped > 0 {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(
                ToastKind::Default,
                format!("Stopped {stopped} external agent(s)"),
                Some(pane),
                std::time::Instant::now(),
            ),
        );
    }

    stopped > 0
}

/// 会话/窗格生命周期清理：回收全部匹配的存活实例并同步取消在途 `spawn`/`resume`。
pub(crate) fn handle_cancel_external_agents(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: Option<PaneId>,
    session_id: &str,
    agent_id: Option<&str>,
) -> bool {
    let mut changed = false;

    if agent_id.is_none() {
        let before_spawns = streams.hybrid.pending_spawns.len();
        streams.hybrid.pending_spawns.retain(|_, (entry_pane, s)| {
            !(s == session_id && pane.is_none_or(|p| p == *entry_pane))
        });
        let before_resumes = streams.hybrid.pending_resumes.len();
        streams.hybrid.pending_resumes.retain(|_, (entry_pane, s)| {
            !(s == session_id && pane.is_none_or(|p| p == *entry_pane))
        });
        changed |= streams.hybrid.pending_spawns.len() != before_spawns
            || streams.hybrid.pending_resumes.len() != before_resumes;
    } else if let Some(id) = agent_id {
        if streams
            .hybrid
            .pending_spawns
            .get(id)
            .is_some_and(|(entry_pane, s)| s == session_id && pane.is_none_or(|p| p == *entry_pane))
        {
            changed |= streams.hybrid.pending_spawns.remove(id).is_some();
        }
        if streams
            .hybrid
            .pending_resumes
            .get(id)
            .is_some_and(|(entry_pane, s)| s == session_id && pane.is_none_or(|p| p == *entry_pane))
        {
            changed |= streams.hybrid.pending_resumes.remove(id).is_some();
        }
    }

    let target_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.parent_session == session_id
                && pane.is_none_or(|p| h.parent_pane == p)
                && agent_id.is_none_or(|id| h.agent_id == id)
        })
        .map(|h| h.agent_id.clone())
        .collect();

    for id in target_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let (view_pane, view_session, view) = finalize_removed_handle(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Cancelled,
            None,
        );
        crate::app::update::apply_external_run_update(state, view_pane, &view_session, view);
        crate::app::update::request_external_cards_refresh(state, view_pane);
        changed = true;
    }

    // 同步清理已脱离 `runs` 的终态未交付记录与用户停止标记，避免会话删除/全窗格关闭后泄漏或重开串味。
    if let Some(id) = agent_id {
        if streams
            .hybrid
            .undelivered_terminal_runs
            .remove(id)
            .is_some()
        {
            changed = true;
        }
        streams.hybrid.user_stopped.remove(id);
    } else if pane.is_none() {
        let mut removed_ids = Vec::new();
        streams
            .hybrid
            .undelivered_terminal_runs
            .retain(|id, parent| {
                if parent == session_id {
                    removed_ids.push(id.clone());
                    false
                } else {
                    true
                }
            });
        for id in &removed_ids {
            streams.hybrid.user_stopped.remove(id);
        }
        if !removed_ids.is_empty() {
            changed = true;
        }
    }

    changed
}

/// 全局 `Idle` 实例数上限兜底（LRU 淘汰）：当全进程空闲外部实例超过 [`super::MAX_IDLE_EXTERNAL_AGENTS`] 时，
/// 自动关闭最久未用的空闲实例并落库 `completed`（冻结在最后活跃时间，后续可 `resume` 恢复）。
///
/// `protect_id` 为刚转入 `Idle` 的句柄 ID；当上限 >= 1 时绝不自淘汰该句柄。
pub(crate) fn enforce_idle_cap(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    protect_id: Option<&str>,
) -> bool {
    enforce_idle_cap_with_limit(
        state,
        streams,
        persistence,
        super::MAX_IDLE_EXTERNAL_AGENTS,
        protect_id,
    )
}

/// 可指定上限的全局 `Idle` LRU 淘汰（便于单测确定性验证）。
pub(crate) fn enforce_idle_cap_with_limit(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    max_idle: usize,
    protect_id: Option<&str>,
) -> bool {
    let mut idle_candidates: Vec<(Option<Instant>, u64, String)> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| h.status == ExternalAgentStatus::Idle && h.waiting_interaction.is_none())
        .map(|h| (h.idle_since, h.idle_seq, h.agent_id.clone()))
        .collect();

    if idle_candidates.len() <= max_idle {
        return false;
    }

    idle_candidates.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let evict_count = idle_candidates.len().saturating_sub(max_idle);
    let evicted_ids: Vec<String> = idle_candidates
        .into_iter()
        .filter(|(_, _, id)| !(max_idle >= 1 && protect_id == Some(id.as_str())))
        .take(evict_count)
        .map(|(_, _, id)| id)
        .collect();
    if evicted_ids.is_empty() {
        return false;
    }

    for id in evicted_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let completed_at = handle.last_active_at_ms.max(handle.started_at_ms);
        tracing::info!(
            target: "lx::hybrid",
            agent_id = %id,
            provider = %handle.provider,
            max_idle,
            "evicted oldest idle external ACP agent due to global idle cap"
        );
        let (view_pane, view_session, view) = finalize_removed_handle_at(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Completed,
            None,
            completed_at,
        );
        broadcast_external_run_update(state, view_pane, &view_session, view);
    }

    true
}

/// 回收连续空闲超过 `ttl` 且无挂起人工交互的外部 ACP 实例：
/// 落库 `completed`（`completed_at_ms` 冻结在最后活跃时间）并后台优雅关闭子进程。
pub(crate) fn reap_idle_external_agents_with_ttl(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    now: Instant,
    ttl: Duration,
) -> bool {
    let expired_ids: Vec<String> = streams
        .hybrid
        .runs
        .values()
        .filter(|h| {
            h.status == ExternalAgentStatus::Idle
                && h.waiting_interaction.is_none()
                && h.idle_since
                    .is_some_and(|since| now.saturating_duration_since(since) >= ttl)
        })
        .map(|h| h.agent_id.clone())
        .collect();

    if expired_ids.is_empty() {
        return false;
    }

    for id in expired_ids {
        let Some(handle) = streams.hybrid.runs.remove(&id) else {
            continue;
        };
        let completed_at = handle.last_active_at_ms.max(handle.started_at_ms);
        tracing::info!(
            target: "lx::hybrid",
            agent_id = %id,
            provider = %handle.provider,
            idle_ttl_secs = ttl.as_secs(),
            "auto-closing idle external ACP agent after TTL"
        );
        let (view_pane, view_session, view) = finalize_removed_handle_at(
            state,
            streams,
            persistence,
            handle,
            ExternalAgentStatus::Completed,
            None,
            completed_at,
        );
        broadcast_external_run_update(state, view_pane, &view_session, view);
    }

    true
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
    let keep_undelivered = match final_status {
        ExternalAgentStatus::Cancelled => false,
        ExternalAgentStatus::Completed => !handle.wait_result_delivered,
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
