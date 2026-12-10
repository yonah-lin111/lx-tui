//! 本地共享 Daemon SSE 事件到 `AppState` 的纯状态扇出更新。
//!
//! 职责：
//! - 维护全局 `state.daemon.active_sessions`（驱动 `/resume` 列表实时 loading 与 `!`/`?`）；
//! - 按 `session_id` 将流式增量、工具更新、审批/提问与终态扇出到所有挂载该会话的窗格；
//! - 后台会话遇到 `AttentionRaised` 且当前聚焦窗格未展示该会话时，向活跃 `lx` 窗格派发
//!   去重后的非侵入式英文窗格内 toast（遵循 lx toast 归属规范）。

mod projection;
use projection::{
    close_prior_open_reasoning, ensure_streaming_assistant_message, ensure_turn_messages_ordered,
    live_tool_to_view, project_attention_to_pane,
};

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatPartView, RequestKey, RequestState, SlashPanel,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::events::PartKind;
use crate::daemon::{
    AttentionPrompt, DaemonClientEvent, DaemonEvent, EventEnvelope, LiveTurnSnapshot,
    SessionActivitySummary, SessionRunStatus,
};
use crate::tiling::PaneId;
use crate::ui::text;

/// 消费一条来自后台 SSE / 快照拉取的 [`DaemonClientEvent`]；返回是否需要重绘。
pub fn on_daemon_client_event(state: &mut AppState, event: DaemonClientEvent) -> bool {
    match event {
        DaemonClientEvent::Connected {
            version_drift,
            active,
        } => {
            state.daemon.connected = true;
            state.daemon.version_drift = version_drift;
            state.daemon.replace_active(active.seq, active.sessions);
            sync_open_history_live_statuses(state);
            if version_drift && !state.daemon.drift_notified {
                state.daemon.drift_notified = true;
                show_active_lx_notice(
                    state,
                    ToastKind::Warning,
                    text::chat::LX_DAEMON_VERSION_DRIFT_TOAST.to_string(),
                );
            }
            // 为已绑定到活跃会话的所有窗格触发一次实时投影快照拉取，确保中途挂载/断线重连零丢帧；
            // 若某窗格本地仍处于 Streaming 但服务端已无该活跃会话（断线期间已结算），则复位并重载 DB 终态。
            for pane in state.all_lx_pane_ids() {
                let Some((sid, locally_streaming)) = state.pane_anywhere(pane).and_then(|p| {
                    let sid = p.lx.chat.session_id.clone()?;
                    let streaming = matches!(p.lx.chat.request, RequestState::Streaming { .. });
                    Some((sid, streaming))
                }) else {
                    continue;
                };
                if state.daemon.active_sessions.contains_key(&sid) {
                    state.effects.push(Effect::RequestDaemonSessionSnapshot {
                        pane: Some(pane),
                        session_id: sid,
                    });
                } else if locally_streaming
                    && !super::web::is_ai_web_session(&sid)
                    && !crate::app::state::is_openclaw_session(&sid)
                {
                    if let Some(target) = state.pane_mut_anywhere(pane) {
                        target.lx.chat.request = RequestState::Idle;
                        target.lx.chat.status.streaming = false;
                        target.lx.chat.clear_turn_loading_state();
                        target.lx.approvals.clear();
                        target.lx.clear_all_asks();
                    }
                    state.effects.push(Effect::LoadChatSession {
                        pane,
                        session_id: sid,
                    });
                    crate::app::update::mark_pane_layout_dirty(state, pane);
                    super::refresh_lx_status(state, pane);
                }
            }
            true
        }
        DaemonClientEvent::Disconnected { .. } => {
            let changed = state.daemon.connected;
            state.daemon.connected = false;
            changed
        }
        DaemonClientEvent::SessionSnapshot { pane, snapshot } => {
            // 注意：绝不用单会话 `snapshot_seq` 覆盖全局 `state.daemon.last_seq`，
            // 否则跨会话并发时会静默丢弃其他会话在 `[old_seq, snapshot_seq]` 之间的 SSE 事件。
            let Some(live) = snapshot.live else {
                return false;
            };
            let targets: Vec<PaneId> = match pane {
                Some(p) => vec![p],
                None => panes_bound_to_session(state, &snapshot.session_id),
            };
            let mut changed = false;
            for p in targets {
                changed |= attach_live_turn_snapshot(state, p, &live);
            }
            changed
        }
        DaemonClientEvent::Events(envelopes) => {
            let mut changed = false;
            for env in envelopes {
                changed |= apply_daemon_envelope(state, env);
            }
            changed
        }
        DaemonClientEvent::TurnSubmitted {
            pane,
            local_generation,
            session_id,
            daemon_generation,
            user_message_id,
            user_text,
            assistant_message_id,
            assistant_sequence,
            title,
        } => {
            let Some(target) = state.pane_mut_anywhere(pane) else {
                return false;
            };
            // 防竞态：若窗格已切到其他会话或已推进到更新的提交代际，忽略迟到的 TurnSubmitted。
            if let RequestState::Committing { generation, .. } = target.lx.chat.request
                && generation != local_generation
            {
                return false;
            }
            if target
                .lx
                .chat
                .session_id
                .as_deref()
                .is_some_and(|existing| existing != session_id.as_str())
            {
                return false;
            }
            target.lx.chat.session_id = Some(session_id.clone());
            if target.lx.chat.session_title.is_none() && !title.trim().is_empty() {
                target.lx.chat.session_title = Some(title);
            }
            target.lx.chat.request = RequestState::Streaming {
                key: RequestKey {
                    pane,
                    session: session_id.clone(),
                    generation: daemon_generation,
                },
                assistant_id: assistant_message_id.clone(),
            };
            target.lx.chat.status.streaming = true;
            if target.lx.chat.turn_started_at_ms.is_none() {
                target.lx.chat.turn_started_at_ms = Some(crate::db::now_ms());
            }
            // 清空草稿（与本地 `on_turn_committed` 保持一致）。
            target.lx.clear();
            let _ = ensure_turn_messages_ordered(
                &mut target.lx.chat.messages,
                &user_message_id,
                &user_text,
                None,
                &assistant_message_id,
                assistant_sequence,
                None,
            );
            // 拉一次权威快照补齐在 `session_id` 绑定前到达的早期增量。
            state.effects.push(Effect::RequestDaemonSessionSnapshot {
                pane: Some(pane),
                session_id,
            });
            crate::app::update::mark_pane_layout_dirty(state, pane);
            super::refresh_lx_status(state, pane);
            true
        }
        DaemonClientEvent::TurnSubmitFailed {
            pane,
            local_generation,
            error,
        } => {
            super::on_turn_failed(state, pane, local_generation);
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(ToastKind::Danger, error, Some(pane), Instant::now()),
            );
            true
        }
        DaemonClientEvent::SteerSubmitFailed { pane, session_id } => {
            let can_promote = state.pane_anywhere(pane).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                    && matches!(target.lx.chat.request, RequestState::Idle)
                    && !target.lx.chat.has_running_shell()
                    && !target.lx.chat.pending_steers.is_empty()
            });
            if can_promote {
                super::steer::promote_after_finish(state, pane)
            } else {
                false
            }
        }
        DaemonClientEvent::SteerCancelRejected {
            pane,
            session_id,
            recalled_text,
        } => {
            if let Some(target) = state.pane_mut_anywhere(pane)
                && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                && target.lx.input == recalled_text
            {
                target.lx.clear();
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    "Steer was already delivered",
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

/// 将 Daemon 返回的 [`LiveTurnSnapshot`] 挂载到指定窗格（用于 `/resume` 切入运行中会话或重连水合）。
pub fn attach_live_turn_snapshot(
    state: &mut AppState,
    pane: PaneId,
    live: &LiveTurnSnapshot,
) -> bool {
    let model_label = live
        .model
        .as_ref()
        .map(|m| state.models.model_display_name(&m.provider, &m.model));
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    if target.lx.chat.session_id.as_deref() != Some(live.session_id.as_str()) {
        return false;
    }
    let key = RequestKey {
        pane,
        session: live.session_id.clone(),
        generation: live.generation,
    };
    target.lx.chat.request = RequestState::Streaming {
        key,
        assistant_id: live.assistant_message_id.clone(),
    };
    target.lx.chat.status.streaming = true;
    target.lx.chat.turn_started_at_ms = Some(live.started_at_ms);
    if let Some(context_tokens) = live.context_tokens {
        target.lx.chat.context_tokens = Some(context_tokens);
    }
    if target.lx.chat.session_title.is_none() && !live.title.trim().is_empty() {
        target.lx.chat.session_title = Some(live.title.clone());
    }

    let msg = ensure_turn_messages_ordered(
        &mut target.lx.chat.messages,
        &live.user_message_id,
        &live.user_text,
        live.subagent_report_json.as_deref(),
        &live.assistant_message_id,
        live.assistant_sequence,
        model_label,
    );
    // 合并而非清空：保护本地已通过 SSE 收到的更长增量，防止迟到旧快照回滚正文/工具。
    for part in &live.parts {
        let kind = if part.kind == "reasoning" {
            PartKind::Reasoning
        } else {
            PartKind::Text
        };
        if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::Part { position, part: p }
                if *position == part.position && p.kind == kind =>
            {
                Some(p)
            }
            _ => None,
        }) {
            if part.content.len() >= existing.content.len() {
                existing.content = part.content.clone();
            }
            if existing.started_at_ms.is_none() {
                existing.started_at_ms = part.started_at_ms;
            }
            if part.ended_at_ms.is_some() {
                existing.ended_at_ms = part.ended_at_ms;
            }
            if part.completed_at_ms.is_some() {
                existing.completed_at_ms = part.completed_at_ms;
            }
        } else {
            msg.steps.push(AssistantStepView::Part {
                position: part.position,
                part: ChatPartView {
                    kind,
                    content: part.content.clone(),
                    provider_metadata_json: None,
                    started_at_ms: part.started_at_ms,
                    ended_at_ms: part.ended_at_ms,
                    completed_at_ms: part.completed_at_ms,
                },
            });
        }
    }
    for tool in &live.tools {
        let view = live_tool_to_view(tool);
        if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
            AssistantStepView::Tool { call, .. } if call.call_id == tool.call_id => Some(call),
            _ => None,
        }) {
            *existing = view;
        } else {
            msg.steps.push(AssistantStepView::Tool {
                position: tool.position,
                call: view,
            });
        }
    }
    msg.steps.sort_by_key(AssistantStepView::position);
    // 投影在途待决审批/提问到当前窗格，确保中途接入的终端可直接协同放行。
    for (request_id, prompt) in &live.pending_attentions {
        project_attention_to_pane(
            target,
            pane,
            &live.session_id,
            live.generation,
            request_id,
            prompt,
        );
    }
    crate::app::update::mark_pane_layout_dirty(state, pane);
    super::refresh_lx_status(state, pane);
    true
}

fn apply_daemon_envelope(state: &mut AppState, env: EventEnvelope) -> bool {
    if env.seq > 0 && env.seq <= state.daemon.last_seq {
        return false;
    }
    state.daemon.last_seq = state.daemon.last_seq.max(env.seq);
    match env.event {
        DaemonEvent::ServerConnected { .. } => false,
        DaemonEvent::SessionExecutionStarted {
            session_id,
            workspace,
            title,
            generation,
            user_message_id,
            user_text,
            subagent_report_json,
            assistant_message_id,
            assistant_sequence,
            model,
            started_at_ms,
        } => {
            state.daemon.active_sessions.insert(
                session_id.clone(),
                SessionActivitySummary {
                    session_id: session_id.clone(),
                    workspace,
                    title: title.clone(),
                    status: SessionRunStatus::Running,
                    generation,
                    started_at_ms,
                    phase_label: text::chat::LOADING_LABEL.to_string(),
                },
            );
            let model_label = model
                .as_ref()
                .map(|m| state.models.model_display_name(&m.provider, &m.model));
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if target.lx.chat.session_title.is_none() && !title.trim().is_empty() {
                        target.lx.chat.session_title = Some(title.clone());
                    }
                    let _ = ensure_turn_messages_ordered(
                        &mut target.lx.chat.messages,
                        &user_message_id,
                        &user_text,
                        subagent_report_json.as_deref(),
                        &assistant_message_id,
                        assistant_sequence,
                        model_label.clone(),
                    );
                    target.lx.chat.request = RequestState::Streaming {
                        key: RequestKey {
                            pane,
                            session: session_id.clone(),
                            generation,
                        },
                        assistant_id: assistant_message_id.clone(),
                    };
                    target.lx.chat.status.streaming = true;
                    target.lx.chat.turn_started_at_ms = Some(started_at_ms);
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::TurnSegmentStarted {
            session_id,
            generation,
            sealed_assistant_id,
            user_message_id,
            user_text,
            subagent_report_json,
            assistant_message_id,
            assistant_sequence,
            model,
            consumed_steers,
        } => {
            let model_label = model
                .as_ref()
                .map(|m| state.models.model_display_name(&m.provider, &m.model));
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if let Some(old_asst) = target
                        .lx
                        .chat
                        .messages
                        .iter_mut()
                        .find(|m| m.id == sealed_assistant_id)
                    {
                        close_prior_open_reasoning(&mut old_asst.steps, i64::MAX, env.timestamp_ms);
                        old_asst.status = "complete".into();
                        old_asst.error_code = None;
                    }
                    let _ = ensure_turn_messages_ordered(
                        &mut target.lx.chat.messages,
                        &user_message_id,
                        &user_text,
                        subagent_report_json.as_deref(),
                        &assistant_message_id,
                        assistant_sequence,
                        model_label.clone(),
                    );
                    if subagent_report_json.is_none() && !user_message_id.is_empty() {
                        target.lx.chat.mark_steered_user_message(&user_message_id);
                    }
                    target.lx.chat.request = RequestState::Streaming {
                        key: RequestKey {
                            pane,
                            session: session_id.clone(),
                            generation,
                        },
                        assistant_id: assistant_message_id.clone(),
                    };
                    target.lx.chat.status.streaming = true;
                    if consumed_steers > 0 {
                        let take = consumed_steers.min(target.lx.chat.pending_steers.len());
                        target.lx.chat.pending_steers.drain(..take);
                        let id_take = take.min(target.lx.chat.daemon_steer_ids.len());
                        target.lx.chat.daemon_steer_ids.drain(..id_take);
                        target.lx.chat.daemon_accepted_steers = target
                            .lx
                            .chat
                            .daemon_accepted_steers
                            .saturating_sub(take)
                            .min(target.lx.chat.pending_steers.len());
                    }
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            changed
        }
        DaemonEvent::PartDelta {
            session_id,
            generation,
            assistant_message_id,
            position,
            kind,
            delta,
            completed_at_ms,
        } => {
            let part_kind = if kind == "reasoning" {
                PartKind::Reasoning
            } else {
                PartKind::Text
            };
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    let msg = ensure_streaming_assistant_message(
                        &mut target.lx.chat.messages,
                        &assistant_message_id,
                        0,
                        None,
                    );
                    if part_kind == PartKind::Text {
                        close_prior_open_reasoning(&mut msg.steps, position, env.timestamp_ms);
                    }
                    if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
                        AssistantStepView::Part { position: p, part }
                            if *p == position && part.kind == part_kind =>
                        {
                            Some(part)
                        }
                        _ => None,
                    }) {
                        existing.content.push_str(&delta);
                        existing.ended_at_ms = Some(env.timestamp_ms);
                        if completed_at_ms.is_some() {
                            existing.completed_at_ms = completed_at_ms;
                        }
                    } else {
                        msg.steps.push(AssistantStepView::Part {
                            position,
                            part: ChatPartView {
                                kind: part_kind,
                                content: delta.clone(),
                                provider_metadata_json: None,
                                started_at_ms: Some(env.timestamp_ms),
                                ended_at_ms: Some(env.timestamp_ms),
                                completed_at_ms,
                            },
                        });
                        msg.steps.sort_by_key(AssistantStepView::position);
                    }
                    if matches!(target.lx.chat.request, RequestState::Idle) {
                        target.lx.chat.request = RequestState::Streaming {
                            key: RequestKey {
                                pane,
                                session: session_id.clone(),
                                generation,
                            },
                            assistant_id: assistant_message_id.clone(),
                        };
                        target.lx.chat.status.streaming = true;
                    }
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
            }
            changed
        }
        DaemonEvent::ToolUpdated {
            session_id,
            assistant_message_id,
            tool,
            ..
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    let msg = ensure_streaming_assistant_message(
                        &mut target.lx.chat.messages,
                        &assistant_message_id,
                        0,
                        None,
                    );
                    close_prior_open_reasoning(&mut msg.steps, tool.position, env.timestamp_ms);
                    let view = live_tool_to_view(&tool);
                    if let Some(existing) = msg.steps.iter_mut().find_map(|step| match step {
                        AssistantStepView::Tool { call, .. } if call.call_id == view.call_id => {
                            Some(call)
                        }
                        _ => None,
                    }) {
                        *existing = view;
                    } else {
                        msg.steps.push(AssistantStepView::Tool {
                            position: tool.position,
                            call: view,
                        });
                        msg.steps.sort_by_key(AssistantStepView::position);
                    }
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
            }
            changed
        }
        DaemonEvent::LoadingPhaseUpdated {
            session_id,
            phase_label,
            ..
        } => {
            if let Some(summary) = state.daemon.active_sessions.get_mut(&session_id) {
                summary.phase_label = phase_label;
                true
            } else {
                false
            }
        }
        DaemonEvent::ContextUsageUpdated {
            session_id,
            context_tokens,
            ..
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.chat.context_tokens != Some(context_tokens)
                {
                    target.lx.chat.context_tokens = Some(context_tokens);
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            changed
        }
        DaemonEvent::AttentionRaised {
            session_id,
            workspace,
            title,
            request_id,
            prompt,
        } => {
            let next_status = match &prompt {
                AttentionPrompt::SandboxApproval { .. } => SessionRunStatus::NeedsApproval,
                AttentionPrompt::AskUser { .. } => SessionRunStatus::NeedsInput,
            };
            state
                .daemon
                .active_sessions
                .entry(session_id.clone())
                .and_modify(|s| {
                    if next_status.priority() >= s.status.priority() {
                        s.status = next_status;
                    }
                })
                .or_insert_with(|| SessionActivitySummary {
                    session_id: session_id.clone(),
                    workspace,
                    title: title.clone(),
                    status: next_status,
                    generation: 0,
                    started_at_ms: env.timestamp_ms,
                    phase_label: text::chat::LOADING_LABEL.to_string(),
                });

            // 投影到已打开该会话的所有窗格，让用户可在任意挂载终端交互审批/作答。
            let active_gen = state
                .daemon
                .active_sessions
                .get(&session_id)
                .map(|s| s.generation)
                .unwrap_or(0);
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    project_attention_to_pane(
                        target,
                        pane,
                        &session_id,
                        active_gen,
                        &request_id,
                        &prompt,
                    );
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
            }

            // 后台会话阻塞提醒：仅当当前聚焦窗格未展示该会话且本 request_id 未提示过时弹出非侵入式英文 toast。
            let focused_shows_session = state.active_pane().is_some_and(|p| {
                p.view == crate::app::state::PaneView::Lx
                    && p.lx.chat.session_id.as_deref() == Some(session_id.as_str())
            });
            if !focused_shows_session && state.daemon.claim_notification(&request_id) {
                let msg = match prompt {
                    AttentionPrompt::SandboxApproval { .. } => {
                        text::chat::daemon_attention_approval_toast(&title)
                    }
                    AttentionPrompt::AskUser { .. } => {
                        text::chat::daemon_attention_input_toast(&title)
                    }
                };
                show_active_lx_notice(state, ToastKind::Warning, msg);
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::AttentionResolved {
            session_id,
            request_id,
        } => {
            state.daemon.notified_requests.remove(&request_id);
            if let Some(summary) = state.daemon.active_sessions.get_mut(&session_id) {
                summary.status = SessionRunStatus::Running;
            }
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.approvals.retain(|a| a.call_id != request_id);
                    if target
                        .lx
                        .ask
                        .as_ref()
                        .is_some_and(|a| a.call_id == request_id)
                    {
                        let _ = target.lx.pop_active_ask();
                    }
                    target.lx.ask_queue.retain(|a| a.call_id != request_id);
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::SteerAccepted { session_id, .. } => {
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    target.lx.chat.daemon_accepted_steers = target
                        .lx
                        .chat
                        .daemon_accepted_steers
                        .saturating_add(1)
                        .min(target.lx.chat.pending_steers.len());
                }
            }
            true
        }
        DaemonEvent::SessionExecutionSettled {
            session_id,
            assistant_message_id,
            status,
            error_code,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            duration_ms,
            revision,
            ..
        } => {
            state.daemon.active_sessions.remove(&session_id);
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if let Some(msg) = target
                        .lx
                        .chat
                        .messages
                        .iter_mut()
                        .find(|m| m.id == assistant_message_id)
                    {
                        close_prior_open_reasoning(&mut msg.steps, i64::MAX, env.timestamp_ms);
                        msg.status = status.clone();
                        msg.error_code = error_code.clone();
                        if input_tokens.is_some() {
                            msg.input_tokens = input_tokens;
                        }
                        if output_tokens.is_some() {
                            msg.output_tokens = output_tokens;
                        }
                        if cache_read_tokens.is_some() {
                            msg.cache_read_tokens = cache_read_tokens;
                        }
                        if duration_ms.is_some() {
                            msg.duration_ms = duration_ms;
                        }
                    }
                    target.lx.approvals.clear();
                    target.lx.clear_all_asks();
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                    target.lx.chat.clear_turn_loading_state();
                    // 清理已由 Daemon 确认接收并在本轮/后续轮次消费的 steer；未送达 Daemon 的条目在下方升格或回显。
                    let accepted = target
                        .lx
                        .chat
                        .daemon_accepted_steers
                        .min(target.lx.chat.pending_steers.len());
                    if accepted > 0 {
                        target.lx.chat.pending_steers.drain(..accepted);
                        let id_drain = accepted.min(target.lx.chat.daemon_steer_ids.len());
                        target.lx.chat.daemon_steer_ids.drain(..id_drain);
                    }
                    target.lx.chat.daemon_accepted_steers = 0;
                    if revision > 0 {
                        target.lx.chat.revision = u64::try_from(revision).unwrap_or(0);
                    }
                    target.lx.chat.recompute_context_tokens(&target.lx.compact);
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                let blocked_by_shell = state
                    .pane_anywhere(pane)
                    .is_some_and(|target| target.lx.chat.has_running_shell());
                let promoted = if status == "complete" && !blocked_by_shell {
                    super::steer::promote_after_finish(state, pane)
                } else {
                    if status != "complete" {
                        super::steer::restore_pending_to_input(state, pane);
                    }
                    false
                };
                super::refresh_lx_status(state, pane);
                // 轮次落库完成后静默重载一次完整 DB 历史，确保多终端富工具卡片/文件 diff/用量完全一致。
                if !promoted {
                    state.effects.push(Effect::LoadChatSession {
                        pane,
                        session_id: session_id.clone(),
                    });
                }
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::SessionMetadataChanged {
            session_id,
            title,
            is_favorite,
            favorited_at_ms,
            updated_at_ms,
            ..
        } => {
            if let Some(new_title) = title.as_deref()
                && let Some(summary) = state.daemon.active_sessions.get_mut(&session_id)
            {
                summary.title = new_title.to_string();
            }
            for pane in state.all_lx_pane_ids() {
                let mut layout_dirty = false;
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if let Some(new_title) = title.as_deref()
                        && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                    {
                        target.lx.chat.session_title = Some(new_title.to_string());
                        layout_dirty = true;
                    }
                    if let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() {
                        let mut title_updated = false;
                        if let Some(entry) = panel
                            .entries
                            .iter_mut()
                            .find(|e| e.session_id == session_id)
                        {
                            if let Some(new_title) = title.as_deref() {
                                entry.title = new_title.to_string();
                                title_updated = true;
                            }
                            if let Some(ts) = updated_at_ms {
                                entry.updated_at_ms = ts;
                            }
                        }
                        if let Some(fav) = is_favorite {
                            panel.apply_favorite_update(
                                &session_id,
                                fav,
                                favorited_at_ms.flatten(),
                            );
                        } else if title_updated && !panel.filter.is_empty() {
                            let q = panel.filter.clone();
                            panel.refilter(&q);
                        }
                    }
                }
                if layout_dirty {
                    crate::app::update::mark_pane_layout_dirty(state, pane);
                }
            }
            true
        }
        DaemonEvent::SessionDeleted { session_id, .. } => {
            state.daemon.active_sessions.remove(&session_id);
            for pane in panes_bound_to_session(state, &session_id) {
                super::on_session_deleted(state, pane, &session_id);
            }
            for pane in state.all_lx_pane_ids() {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
                    && let Some(pos) = panel
                        .entries
                        .iter()
                        .position(|e| e.session_id == session_id)
                {
                    panel.entries.remove(pos);
                    panel.current = match panel.current {
                        Some(cur) if cur == pos => None,
                        Some(cur) if cur > pos => Some(cur - 1),
                        other => other,
                    };
                    let q = panel.filter.clone();
                    panel.refilter(&q);
                }
            }
            true
        }
        DaemonEvent::SubagentUpdated {
            parent_session_id,
            child_session_id,
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &parent_session_id) {
                let mut reload_agent: Option<String> = None;
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && !child_session_id.is_empty()
                    && let Some(run) = target
                        .lx
                        .agents
                        .runs
                        .iter_mut()
                        .find(|r| r.child_session_id == child_session_id)
                    && run.loaded
                {
                    run.loaded = false;
                    reload_agent = Some(run.agent_id.clone());
                }
                // 即使停留在 Chat 标签页且首次派发 subagent（`runs` 为空），也要刷新列表以点亮底部 `1 subagent`。
                let already_queued = state.effects.iter().any(|eff| {
                    matches!(
                        eff,
                        Effect::ListSubagents { pane: p, parent_session }
                            if *p == pane && parent_session == &parent_session_id
                    )
                });
                if !already_queued {
                    state.effects.push(Effect::ListSubagents {
                        pane,
                        parent_session: parent_session_id.clone(),
                    });
                    changed = true;
                }
                if let Some(agent_id) = reload_agent {
                    state.effects.push(Effect::LoadSubagentSession {
                        pane,
                        agent_id,
                        child_session: child_session_id.clone(),
                    });
                    changed = true;
                }
            }
            changed
        }
        DaemonEvent::ExternalAgentUpdated {
            parent_session_id, ..
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &parent_session_id) {
                let already_queued = state.effects.iter().any(|eff| {
                    matches!(
                        eff,
                        Effect::LoadExternalAgents { pane: p, session_id }
                            if *p == pane && session_id == &parent_session_id
                    )
                });
                if !already_queued {
                    state.effects.push(Effect::LoadExternalAgents {
                        pane,
                        session_id: parent_session_id.clone(),
                    });
                    changed = true;
                }
                super::hybrid::request_external_cards_refresh(state, pane);
            }
            changed
        }
    }
}

/// 同步全局 Daemon 活跃态与本进程流中窗格到所有已打开的 `/resume` 历史面板。
pub(crate) fn sync_open_history_live_statuses(state: &mut AppState) -> bool {
    let local_busy = super::session::collect_local_busy_sessions(state);
    let daemon_active = state.daemon.active_sessions.clone();
    let mut changed = false;
    for pane in state.all_lx_pane_ids() {
        if let Some(target) = state.pane_mut_anywhere(pane)
            && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
        {
            changed |= panel.sync_live_statuses(&daemon_active, &local_busy);
        }
    }
    changed
}

fn panes_bound_to_session(state: &AppState, session_id: &str) -> Vec<PaneId> {
    state
        .all_lx_pane_ids()
        .into_iter()
        .filter(|pane| {
            state
                .pane_anywhere(*pane)
                .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id))
        })
        .collect()
}

/// 将非侵入式提醒路由到当前活跃 `lx` 窗格的窗格内 toast（遵循 lx toast 归属规范）。
fn show_active_lx_notice(state: &mut AppState, kind: ToastKind, message: String) {
    let focused_id = state.active_tab().layout.focus();
    let target_lx = state
        .pane_anywhere(focused_id)
        .filter(|p| p.view == crate::app::state::PaneView::Lx)
        .map(|_| focused_id)
        .or_else(|| {
            state.active_tab().layout.pane_ids().into_iter().find(|id| {
                state
                    .pane_anywhere(*id)
                    .is_some_and(|p| p.view == crate::app::state::PaneView::Lx)
            })
        });
    if let Some(pane) = target_lx {
        crate::app::update::show_lx_toast(
            state,
            pane,
            Toast::new(kind, message, Some(pane), Instant::now()),
        );
    } else {
        let anchor = Some(focused_id);
        crate::app::update::show_toast_at(
            state,
            anchor,
            Toast::new(kind, message, anchor, Instant::now()),
        );
    }
}

/// 解析本轮用户消息附件：Daemon 透传已准备附件时跳过草稿重解析（允许空文本+附件直接发送），
/// 本地发送路径则按草稿与 `@` 区间执行准备与模型图片能力校验。
pub(super) fn resolve_turn_attachments(
    state: &mut AppState,
    pane: PaneId,
    workspace: &std::path::Path,
    draft: &str,
    mention_ranges: &[std::ops::Range<usize>],
    frozen: &crate::app::state::FrozenModel,
    prebuilt_attachments: Option<Vec<crate::db::chat::MessageAttachmentInput>>,
) -> Option<Vec<crate::db::chat::MessageAttachmentInput>> {
    if let Some(prebuilt) = prebuilt_attachments {
        let has_image = prebuilt
            .iter()
            .any(|att| att.kind == crate::db::chat::MessageAttachmentKind::Image);
        if has_image && !frozen.supports_image_input {
            let msg = crate::ui::text::chat::image_error_message(
                &crate::platform::ImagePrepareError::ImageUnsupportedByModel,
            );
            super::show_lx_hint(state, pane, crate::app::state::InputHintLevel::Warning, msg);
            return None;
        }
        return Some(prebuilt);
    }

    let fallback_root = state.workspace_cwd_for_pane(pane);
    let reference_root = crate::app::update::lx_mention_root_for_pane(state, pane)
        .or_else(|| fallback_root.clone())
        .unwrap_or_else(|| workspace.to_path_buf());
    let prepared = match crate::chat::prepare::prepare_user_message_with_fallback_and_spans(
        &reference_root,
        fallback_root.as_deref().or(Some(workspace)),
        draft,
        &[],
        mention_ranges,
    ) {
        Ok(prepared) => prepared,
        Err(err) => {
            let msg = crate::ui::text::chat::image_error_message(&err);
            super::show_lx_hint(state, pane, crate::app::state::InputHintLevel::Warning, msg);
            return None;
        }
    };
    if !prepared.model_images.is_empty() && !frozen.supports_image_input {
        let msg = crate::ui::text::chat::image_error_message(
            &crate::platform::ImagePrepareError::ImageUnsupportedByModel,
        );
        super::show_lx_hint(state, pane, crate::app::state::InputHintLevel::Warning, msg);
        return None;
    }
    if let Some(notice) = prepared.skill_notices.first() {
        let message = match notice {
            crate::chat::prepare::SkillNotice::Truncated { name } => {
                crate::ui::text::skills::truncated(name)
            }
            crate::chat::prepare::SkillNotice::LoadFailed { name, reason } => {
                crate::ui::text::skills::read_failed(name, reason)
            }
        };
        super::show_lx_hint(
            state,
            pane,
            crate::app::state::InputHintLevel::Warning,
            message,
        );
    }
    Some(prepared.attachments)
}
