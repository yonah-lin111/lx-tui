//! 本地共享 Daemon SSE 事件到 `AppState` 的纯状态扇出更新。
//!
//! 职责：
//! - 维护全局 `state.daemon.active_sessions`（驱动 `/resume` 列表实时 loading 与 `!`/`?`）；
//! - 按 `session_id` 将流式增量、工具更新、审批/提问与终态扇出到所有挂载该会话的窗格；
//! - 后台会话遇到 `AttentionRaised` 且当前聚焦窗格未展示该会话时，向活跃 `lx` 窗格派发
//!   去重后的非侵入式英文窗格内 toast（遵循 lx toast 归属规范）。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, ChatPartView, RequestKey, RequestState,
    SlashPanel, ToolCallView, ToolStatus,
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
            // 为已绑定到活跃会话的所有窗格触发一次实时投影快照拉取，确保中途挂载/断线重连零丢帧。
            for pane in state.all_lx_pane_ids() {
                if let Some(sid) = state
                    .pane_anywhere(pane)
                    .and_then(|p| p.lx.chat.session_id.clone())
                    && state.daemon.active_sessions.contains_key(&sid)
                {
                    state.effects.push(Effect::RequestDaemonSessionSnapshot {
                        pane: Some(pane),
                        session_id: sid,
                    });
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
            state.daemon.last_seq = state.daemon.last_seq.max(snapshot.snapshot_seq);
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
            local_generation: _,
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
    }
}

/// 将 Daemon 返回的 [`LiveTurnSnapshot`] 挂载到指定窗格（用于 `/resume` 切入运行中会话或重连水合）。
pub fn attach_live_turn_snapshot(
    state: &mut AppState,
    pane: PaneId,
    live: &LiveTurnSnapshot,
) -> bool {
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
    if target.lx.chat.session_title.is_none() && !live.title.trim().is_empty() {
        target.lx.chat.session_title = Some(live.title.clone());
    }

    let msg = ensure_turn_messages_ordered(
        &mut target.lx.chat.messages,
        &live.user_message_id,
        &live.user_text,
        &live.assistant_message_id,
        live.assistant_sequence,
        live.model.as_ref().map(|m| m.model.clone()),
    );
    msg.steps.clear();
    for part in &live.parts {
        let kind = if part.kind == "reasoning" {
            PartKind::Reasoning
        } else {
            PartKind::Text
        };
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
    for tool in &live.tools {
        msg.steps.push(AssistantStepView::Tool {
            position: tool.position,
            call: live_tool_to_view(tool),
        });
    }
    msg.steps.sort_by_key(AssistantStepView::position);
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
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if target.lx.chat.session_title.is_none() && !title.trim().is_empty() {
                        target.lx.chat.session_title = Some(title.clone());
                    }
                    let _ = ensure_turn_messages_ordered(
                        &mut target.lx.chat.messages,
                        &user_message_id,
                        &user_text,
                        &assistant_message_id,
                        assistant_sequence,
                        model.as_ref().map(|m| m.model.clone()),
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
                    target.lx.approvals.clear();
                    target.lx.clear_all_asks();
                }
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::SteerAccepted { .. } => true,
        DaemonEvent::SessionExecutionSettled {
            session_id,
            assistant_message_id,
            status,
            error_code,
            input_tokens,
            output_tokens,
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
                        msg.status = status.clone();
                        msg.error_code = error_code.clone();
                        if input_tokens.is_some() {
                            msg.input_tokens = input_tokens;
                        }
                        if output_tokens.is_some() {
                            msg.output_tokens = output_tokens;
                        }
                    }
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                    target.lx.chat.clear_turn_loading_state();
                    if revision > 0 {
                        target.lx.chat.revision = u64::try_from(revision).unwrap_or(0);
                    }
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
                // 轮次落库完成后静默重载一次完整 DB 历史，确保多终端富工具卡片/文件 diff/用量完全一致。
                state.effects.push(Effect::LoadChatSession {
                    pane,
                    session_id: session_id.clone(),
                });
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
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if let Some(new_title) = title.as_deref()
                        && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                    {
                        target.lx.chat.session_title = Some(new_title.to_string());
                    }
                    if let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut() {
                        if let Some(entry) = panel
                            .entries
                            .iter_mut()
                            .find(|e| e.session_id == session_id)
                        {
                            if let Some(new_title) = title.as_deref() {
                                entry.title = new_title.to_string();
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
                        }
                    }
                }
            }
            true
        }
        DaemonEvent::SessionDeleted { session_id, .. } => {
            state.daemon.active_sessions.remove(&session_id);
            for pane in state.all_lx_pane_ids() {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(SlashPanel::History(panel)) = target.lx.slash.as_mut()
                {
                    let before = panel.entries.len();
                    panel.entries.retain(|e| e.session_id != session_id);
                    if panel.entries.len() != before {
                        let q = panel.filter.clone();
                        panel.refilter(&q);
                    }
                }
            }
            true
        }
        DaemonEvent::SubagentUpdated { .. } => true,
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

/// 确保本轮 `user` 与 `assistant` 消息严格按时间线顺序排列（`user` 恒在 `assistant` 之前），
/// 防止 `TurnSubmitted` / `PartDelta` 先于快照到达时把用户消息追加到助手消息下方。
fn ensure_turn_messages_ordered<'a>(
    messages: &'a mut Vec<ChatMessageView>,
    user_message_id: &str,
    user_text: &str,
    assistant_id: &str,
    assistant_sequence: i64,
    model_label: Option<String>,
) -> &'a mut ChatMessageView {
    let asst_seq = if assistant_sequence > 0 {
        assistant_sequence
    } else {
        messages
            .iter()
            .filter(|m| m.id != assistant_id && m.id != user_message_id)
            .map(|m| m.sequence)
            .max()
            .map(|s| s + 2)
            .unwrap_or(1)
    };
    let user_seq = asst_seq.saturating_sub(1);

    if !user_message_id.is_empty() {
        if let Some(existing_user) = messages.iter_mut().find(|m| m.id == user_message_id) {
            existing_user.sequence = user_seq;
        } else {
            let user_msg =
                user_message_view(user_message_id.to_string(), user_seq, user_text.to_string());
            // 若 assistant 消息已先占位，直接插在其前面，绝不 push 到末尾。
            if let Some(asst_idx) = messages.iter().position(|m| m.id == assistant_id) {
                messages.insert(asst_idx, user_msg);
            } else {
                messages.push(user_msg);
            }
        }
    }

    if let Some(existing_asst) = messages.iter_mut().find(|m| m.id == assistant_id) {
        existing_asst.sequence = asst_seq;
        if existing_asst.model_label.is_none() && model_label.is_some() {
            existing_asst.model_label = model_label;
        }
    } else {
        let turn_index = messages.last().map(|m| m.turn_index).unwrap_or(0);
        messages.push(ChatMessageView {
            id: assistant_id.to_string(),
            sequence: asst_seq,
            kind: "chat".into(),
            role: "assistant".into(),
            status: "streaming".into(),
            turn_index,
            shell: None,
            steps: Vec::new(),
            model_label,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: None,
        });
    }

    messages.sort_by_key(|m| (m.sequence, if m.role == "user" { 0u8 } else { 1u8 }));
    let idx = messages
        .iter()
        .position(|m| m.id == assistant_id)
        .unwrap_or_else(|| messages.len().saturating_sub(1));
    &mut messages[idx]
}

/// 当后续正文或工具步骤开始时，自动封闭其前面尚未标记完成时刻的思考块（避免 `○ Thinking` 永久空心）。
fn close_prior_open_reasoning(steps: &mut [AssistantStepView], before_position: i64, now_ms: i64) {
    for step in steps.iter_mut() {
        if let AssistantStepView::Part { position, part } = step
            && *position < before_position
            && part.kind == PartKind::Reasoning
            && part.completed_at_ms.is_none()
        {
            part.completed_at_ms = Some(part.ended_at_ms.unwrap_or(now_ms));
        }
    }
}

fn ensure_streaming_assistant_message<'a>(
    messages: &'a mut Vec<ChatMessageView>,
    assistant_id: &str,
    sequence: i64,
    model_label: Option<String>,
) -> &'a mut ChatMessageView {
    if let Some(pos) = messages.iter().position(|m| m.id == assistant_id) {
        return &mut messages[pos];
    }
    let next_seq = messages
        .last()
        .map(|m| m.sequence + 1)
        .unwrap_or(sequence.max(0));
    let turn_index = messages.last().map(|m| m.turn_index).unwrap_or(0);
    messages.push(ChatMessageView {
        id: assistant_id.to_string(),
        sequence: next_seq,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "streaming".into(),
        turn_index,
        shell: None,
        steps: Vec::new(),
        model_label,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    });
    let idx = messages.len().saturating_sub(1);
    &mut messages[idx]
}

fn user_message_view(id: String, sequence: i64, text: String) -> ChatMessageView {
    ChatMessageView {
        id,
        sequence: sequence.max(0),
        kind: "chat".into(),
        role: "user".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: text,
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

fn live_tool_to_view(tool: &crate::daemon::LiveToolSnapshot) -> ToolCallView {
    let status = match tool.status.as_str() {
        "input_streaming" => ToolStatus::InputStreaming,
        other => ToolStatus::from_stored(other).unwrap_or(ToolStatus::Running),
    };
    let summary = (!tool.arguments_json.is_empty() || tool.result_json.is_some()).then(|| {
        Box::new(
            crate::app::state::ToolSummary::from_arguments(&tool.arguments_json)
                .absorb_result_json(tool.result_json.as_deref()),
        )
    });
    ToolCallView {
        call_id: tool.call_id.clone(),
        name: tool.name.clone(),
        position: tool.position,
        arguments_json: tool.arguments_json.clone(),
        status,
        summary,
        error: tool.error.clone(),
        result_json: tool.result_json.clone(),
        detail: None,
        model_output: None,
    }
}
