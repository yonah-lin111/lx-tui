//! 本地共享 Daemon SSE 事件到 `AppState` 的纯状态扇出更新。
//!
//! 职责：
//! - 维护全局 `state.daemon.active_sessions`（驱动 `/resume` 列表实时 loading 与 `!`/`?`）；
//! - 按 `session_id` 将流式增量、工具更新、审批/提问与终态扇出到所有挂载该会话的窗格；
//! - 工作模式发生真实切换时向对应绑定 `lx` 窗格派发一次窗格内英文提示，等待类交互不弹 toast。

mod projection;
pub use projection::attach_live_turn_snapshot;
pub(super) use projection::resolve_turn_attachments;
pub(crate) use projection::sync_open_history_live_statuses;
use projection::{
    close_prior_open_reasoning, ensure_streaming_assistant_message, ensure_turn_messages_ordered,
    live_tool_to_view, merge_model_switch_projection, panes_bound_to_session,
    project_async_ask_to_pane, project_attention_to_pane, show_active_lx_notice,
    sync_pending_async_asks_to_pane,
};

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, AssistantStepView, ChatPartView, RequestKey, RequestState, SlashPanel,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::events::PartKind;
use crate::daemon::{
    AttentionPrompt, DaemonClientEvent, DaemonEvent, EventEnvelope, SessionActivitySummary,
    SessionRunStatus,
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
                let is_native = !super::web::is_ai_web_session(&sid)
                    && !crate::app::state::is_openclaw_session(&sid);
                let mut queued_full_load = false;
                if state.daemon.active_sessions.contains_key(&sid) {
                    state.effects.push(Effect::RequestDaemonSessionSnapshot {
                        pane: Some(pane),
                        session_id: sid.clone(),
                    });
                } else if is_native {
                    if locally_streaming {
                        let mut expected_generation = 0;
                        if let Some(target) = state.pane_mut_anywhere(pane) {
                            target.lx.chat.request = RequestState::Idle;
                            target.lx.chat.committing_spans.clear();
                            target.lx.chat.status.streaming = false;
                            target.lx.chat.clear_turn_loading_state();
                            target.lx.approvals.clear();
                            target.lx.clear_sync_asks();
                            expected_generation = target.lx.chat.generation_counter;
                        }
                        state.effects.push(Effect::LoadChatSession {
                            pane,
                            session_id: sid.clone(),
                            intent: crate::app::effects::LoadChatIntent::Reconcile {
                                expected_generation,
                                min_revision: None,
                            },
                        });
                        queued_full_load = true;
                        crate::app::update::mark_pane_layout_dirty(state, pane);
                        super::refresh_lx_status(state, pane);
                    }
                    state.effects.push(Effect::RequestDaemonSessionSnapshot {
                        pane: Some(pane),
                        session_id: sid.clone(),
                    });
                }
                // 断线窗口内可能发生子代理/BTW/压缩/标题/取消末笔入账：重连后对未做完整重载的原生会话补刷费用。
                if is_native && !queued_full_load {
                    let already_queued = state.effects.iter().any(|effect| {
                        matches!(
                            effect,
                            Effect::RefreshSessionCost { session_id: queued } if queued == &sid
                        )
                    });
                    if !already_queued {
                        state
                            .effects
                            .push(Effect::RefreshSessionCost { session_id: sid });
                    }
                }
            }
            true
        }
        DaemonClientEvent::Disconnected { .. } => {
            let mut changed = state.daemon.connected;
            state.daemon.connected = false;
            for pane in state.all_pane_ids() {
                let selected_was_daemon = state
                    .pane_anywhere(pane)
                    .and_then(|p| p.lx.task.as_ref())
                    .is_some_and(|t| {
                        t.selected_belongs_to(crate::app::state::ProcessListSource::Daemon)
                    });
                changed |= super::task_page::on_process_listed_for(
                    state,
                    pane,
                    crate::app::state::ProcessListSource::Daemon,
                    Vec::new(),
                );
                if selected_was_daemon {
                    changed |= super::task_page::on_task_output(state, pane, Vec::new());
                    state.effects.push(Effect::ListSessionProcesses { pane });
                } else {
                    changed |= super::task_page::on_task_output_for(
                        state,
                        pane,
                        crate::app::state::ProcessListSource::Daemon,
                        Vec::new(),
                    );
                }
            }
            changed
        }
        DaemonClientEvent::SessionSnapshot { pane, snapshot } => {
            // 注意：绝不用单会话 `snapshot_seq` 覆盖全局 `state.daemon.last_seq`，
            // 否则跨会话并发时会静默丢弃其他会话在 `[old_seq, snapshot_seq]` 之间的 SSE 事件。
            let targets: Vec<PaneId> = match pane {
                Some(p) => vec![p],
                None => panes_bound_to_session(state, &snapshot.session_id),
            };
            let mut changed = false;
            if let Some(live) = snapshot.live {
                for &p in &targets {
                    changed |= attach_live_turn_snapshot(state, p, &live);
                }
            }
            for &p in &targets {
                changed |= sync_pending_async_asks_to_pane(
                    state,
                    p,
                    &snapshot.session_id,
                    &snapshot.pending_async_asks,
                );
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
            user_attachments,
            assistant_message_id,
            assistant_sequence,
            title,
            record_history,
            turn_context,
            model_switch,
        } => {
            let models = state.models.clone();
            // 严格校验请求态，防止 SSE `SessionExecutionSettled` 先行将窗格置回 `Idle`
            // 或用户期间执行 `/new` 后，迟到的 HTTP `TurnSubmitted` 反向把窗格卡死在 `Streaming`。
            let Some((was_committing, frozen_draft, frozen_spans, allow_history)) =
                state.pane_anywhere(pane).and_then(|t| {
                    let same_sid =
                        t.lx.chat
                            .session_id
                            .as_deref()
                            .is_none_or(|s| s == session_id);
                    if !same_sid {
                        return None;
                    }
                    match &t.lx.chat.request {
                        RequestState::Committing {
                            generation,
                            draft,
                            record_history: local_allow,
                        } if *generation == local_generation => Some((
                            true,
                            draft.clone(),
                            t.lx.chat.committing_spans.clone(),
                            *local_allow && record_history,
                        )),
                        RequestState::Streaming { key, assistant_id }
                            if key.session == session_id
                                && *assistant_id == assistant_message_id =>
                        {
                            Some((
                                false,
                                user_text.clone(),
                                t.lx.chat.committing_spans.clone(),
                                record_history,
                            ))
                        }
                        _ => None,
                    }
                })
            else {
                return false;
            };
            // 新轮开始：取消在途 recap（与本地 `on_turn_committed` 对齐）。
            let _ = super::recap::cancel_pending_recap(state, pane);
            if allow_history && !super::has_non_inline_attachment(&user_attachments) {
                crate::app::update::pane::record_main_history(state, &frozen_draft, &frozen_spans);
            }
            let Some(target) = state.pane_mut_anywhere(pane) else {
                return false;
            };
            target.lx.chat.committing_spans.clear();
            let was_unbound = target.lx.chat.session_id.is_none();
            target.lx.chat.session_id = Some(session_id.clone());
            if was_unbound {
                // 首次绑定新建会话时对齐 DB 初始 epoch=0，防止发首轮前的本地模式切换
                // 令本地 epoch 超过 Daemon 权威 epoch 从而误丢 `WorkModeUpdated`。
                target.lx.work_mode_epoch = 0;
            }
            target.lx.chat.pending_lazy_load = false;
            if let Some(candidate) = target.lx.chat.direct_turn_candidate.as_mut()
                && candidate.local_generation == local_generation
            {
                candidate.session_id = Some(session_id.clone());
                candidate.daemon_generation = Some(daemon_generation);
                candidate.user_message_id = Some(user_message_id.clone());
                candidate.assistant_message_id = Some(assistant_message_id.clone());
            }
            let mut deferred_cancel_target = None;
            if let Some(tb) = target.lx.chat.pending_take_back.as_mut()
                && tb.local_generation == local_generation
            {
                tb.session_id = Some(session_id.clone());
                tb.daemon_generation = Some(daemon_generation);
                tb.user_message_id = Some(user_message_id.clone());
                tb.assistant_message_id = Some(assistant_message_id.clone());
                tb.cancel_acked = false;
                deferred_cancel_target = Some((
                    session_id.clone(),
                    daemon_generation,
                    assistant_message_id.clone(),
                ));
            }
            if was_committing {
                target.lx.chat.turn_elapsed_ms = None;
                target.lx.chat.reset_loading_display();
                target.lx.chat.main_stopped = false;
                target.lx.chat.clear_retry();
                target.lx.chat.request = RequestState::Streaming {
                    key: RequestKey {
                        pane,
                        session: session_id.clone(),
                        generation: daemon_generation,
                    },
                    assistant_id: assistant_message_id.clone(),
                };
                target.lx.chat.status.streaming = true;
            }
            if target.lx.chat.session_title.is_none() && !title.trim().is_empty() {
                target.lx.chat.session_title = Some(title);
            }
            let model_label = target
                .lx
                .chat
                .effective_selection(&models)
                .map(|sel| models.model_display_name(&sel.provider, &sel.model));
            if target.lx.chat.turn_started_at_ms.is_none() {
                target.lx.chat.turn_started_at_ms = Some(crate::db::now_ms());
            }
            if target.lx.chat.promoting_steers > 0 {
                // pending steer 提升为普通下一轮：消费已提交的队首批次，不误清用户在收尾期间新写的草稿。
                let take = target
                    .lx
                    .chat
                    .promoting_steers
                    .min(target.lx.chat.pending_steers.len());
                target.lx.chat.pending_steers.drain(..take);
                let id_take = take.min(target.lx.chat.daemon_steer_ids.len());
                target.lx.chat.daemon_steer_ids.drain(..id_take);
                target.lx.chat.daemon_accepted_steers = target
                    .lx
                    .chat
                    .daemon_accepted_steers
                    .saturating_sub(take)
                    .min(target.lx.chat.pending_steers.len());
                target.lx.chat.promoting_steers = 0;
            } else {
                // 主动发送：仅当输入仍为冻结草稿时清空（保护提交期间新编辑草稿）并退浏览态。
                // 主动发送已在提交时贴底一次；若用户在等待 ACK 期间上翻阅读，ACK 不得抢回视口。
                if target.lx.input.trim() == frozen_draft.trim() {
                    target.lx.clear();
                }
                target.lx.end_history_browse();
            }
            let _ = ensure_turn_messages_ordered(
                &mut target.lx.chat.messages,
                &user_message_id,
                &user_text,
                &user_attachments,
                None,
                turn_context.as_deref(),
                &assistant_message_id,
                assistant_sequence,
                model_label,
            );
            merge_model_switch_projection(target, model_switch.as_deref());
            // 拉一次权威快照补齐在 `session_id` 绑定前到达的早期增量（仅当从 Committing 迁移时）。
            if was_committing {
                state.effects.push(Effect::RequestDaemonSessionSnapshot {
                    pane: Some(pane),
                    session_id,
                });
            }
            if let Some((sid, gen_id, aid)) = deferred_cancel_target {
                state.effects.push(Effect::CancelDaemonTurnForTakeBack {
                    pane,
                    session_id: sid,
                    expected_generation: gen_id,
                    expected_assistant_message_id: aid,
                });
            }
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
        DaemonClientEvent::TakeBackCancelAck {
            pane,
            session_id,
            expected_generation,
            accepted,
        } => super::stop::on_daemon_take_back_cancel_ack(
            state,
            pane,
            &session_id,
            expected_generation,
            accepted,
        ),
        DaemonClientEvent::SteerSubmitFailed {
            pane,
            session_id,
            steer_id,
        } => {
            let can_promote = state.pane_anywhere(pane).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                    && matches!(target.lx.chat.request, RequestState::Idle)
                    && !target.lx.chat.has_running_shell()
                    && !target.lx.chat.pending_steers.is_empty()
            });
            if can_promote {
                super::steer::promote_after_finish(state, pane)
            } else if let Some(target) = state.pane_mut_anywhere(pane)
                && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                && let Some(slot) = target
                    .lx
                    .chat
                    .daemon_steer_ids
                    .iter_mut()
                    .find(|slot| slot.as_deref() == Some(steer_id.as_str()))
            {
                // 流式期转发 daemon 失败：将对应槽位降级为 None，避免后续按 Esc 误发 DELETE 触发 409 清空回显。
                *slot = None;
                true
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
        DaemonClientEvent::SteerCancelFailed {
            pane,
            session_id,
            error,
            ..
        } => {
            let matches_session = state
                .pane_anywhere(pane)
                .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()));
            if !matches_session {
                return false;
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    format!("Failed to cancel queued steer on daemon: {error}"),
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
        DaemonClientEvent::SessionProcessesLoaded {
            pane,
            session_id,
            response,
        } => {
            let matches_session = state
                .pane_anywhere(pane)
                .is_some_and(|p| p.lx.chat.session_id.as_deref() == Some(session_id.as_str()));
            if !matches_session {
                return false;
            }
            let daemon_count = response.processes.len();
            if daemon_count > 0 {
                state
                    .daemon
                    .session_process_counts
                    .insert(session_id.clone(), daemon_count);
            } else {
                state.daemon.session_process_counts.remove(&session_id);
            }
            let daemon_entries: Vec<crate::app::state::ProcessEntry> = response
                .processes
                .into_iter()
                .map(|dp| crate::app::state::ProcessEntry {
                    session_id: dp.session_id,
                    command: dp.command,
                    cwd: dp.cwd,
                    tty: dp.tty,
                    started_at_ms: dp.started_at_ms,
                })
                .collect();
            let listed = super::task_page::on_process_listed_for(
                state,
                pane,
                crate::app::state::ProcessListSource::Daemon,
                daemon_entries,
            );
            let shown = super::task_page::on_task_output_for(
                state,
                pane,
                crate::app::state::ProcessListSource::Daemon,
                response.output_lines,
            );
            listed || shown
        }
        DaemonClientEvent::AsyncAskAnswerFailed {
            pane,
            session_id,
            call_id,
            questions,
        } => {
            let matched = state.pane_anywhere(pane).is_some_and(|target| {
                target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
            });
            if !matched {
                return false;
            }
            if let Some(target) = state.pane_mut_anywhere(pane) {
                let key = RequestKey {
                    pane,
                    session: session_id,
                    generation: 0,
                };
                let mut ask = crate::app::state::AskState::new_async(key, call_id, questions);
                let editor_width = target
                    .lx
                    .input_width()
                    .saturating_add(crate::tiling::LX_INPUT_PREFIX)
                    .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
                    .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
                    .max(1);
                ask.resize_editor(editor_width, crate::tiling::LX_ASK_EDITOR_ROWS);
                target.lx.push_async_ask_front(ask);
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            crate::app::update::show_lx_toast(
                state,
                pane,
                Toast::new(
                    ToastKind::Warning,
                    text::agent::ASK_ASYNC_DELIVERY_FAILED,
                    Some(pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

fn apply_daemon_envelope(state: &mut AppState, env: EventEnvelope) -> bool {
    if let DaemonEvent::ServerConnected {
        daemon_pid,
        current_seq,
        ..
    } = &env.event
    {
        if state
            .daemon
            .daemon_pid
            .is_some_and(|old| old != *daemon_pid)
        {
            // Daemon 重启后内存总线 seq 从 1 重新递增：重置 last_seq，防止丢弃新 Daemon 全部事件。
            state.daemon.last_seq = *current_seq;
        }
        state.daemon.daemon_pid = Some(*daemon_pid);
        return false;
    }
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
            user_attachments,
            subagent_report_json,
            turn_context,
            model_switch,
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
                        &user_attachments,
                        subagent_report_json.as_deref(),
                        turn_context.as_deref(),
                        &assistant_message_id,
                        assistant_sequence,
                        model_label.clone(),
                    );
                    merge_model_switch_projection(target, model_switch.as_deref());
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
                    target.lx.chat.turn_elapsed_ms = None;
                    target.lx.chat.reset_loading_display();
                    target.lx.chat.main_stopped = false;
                    target.lx.chat.clear_retry();
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::StandaloneContextInjectionUpserted {
            session_id,
            id,
            sequence,
            content,
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    changed |= target.lx.chat.upsert_standalone_context_injection(
                        crate::app::state::lx::chat::StandaloneContextInjectionView {
                            id: id.clone(),
                            sequence,
                            content: content.clone(),
                        },
                    );
                }
            }
            changed
        }
        DaemonEvent::ContextInjectionAppended {
            session_id,
            assistant_message_id,
            id,
            position,
            content,
            ..
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && let Some(msg) = target
                        .lx
                        .chat
                        .messages
                        .iter_mut()
                        .rev()
                        .find(|m| m.id == assistant_message_id)
                {
                    changed |= msg.upsert_context_injection(position, id.clone(), content.clone());
                }
            }
            changed
        }
        DaemonEvent::TurnSegmentStarted {
            session_id,
            generation,
            sealed_assistant_id,
            user_message_id,
            user_text,
            user_attachments,
            subagent_report_json,
            is_steered,
            assistant_message_id,
            assistant_sequence,
            model,
            consumed_steers,
            consumed_steer_ids,
            sealed_input_tokens,
            sealed_output_tokens,
            sealed_cache_read_tokens,
            sealed_turn_output_tokens,
            sealed_decode_ms,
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
                        if sealed_input_tokens.is_some() {
                            old_asst.input_tokens = sealed_input_tokens;
                        }
                        if sealed_output_tokens.is_some() {
                            old_asst.output_tokens = sealed_output_tokens;
                        }
                        if sealed_cache_read_tokens.is_some() {
                            old_asst.cache_read_tokens = sealed_cache_read_tokens;
                        }
                        if sealed_turn_output_tokens.is_some() {
                            old_asst.turn_output_tokens = sealed_turn_output_tokens;
                        }
                        if sealed_decode_ms.is_some() {
                            old_asst.decode_ms = sealed_decode_ms;
                        }
                        old_asst.duration_ms = None;
                    }
                    let _ = ensure_turn_messages_ordered(
                        &mut target.lx.chat.messages,
                        &user_message_id,
                        &user_text,
                        &user_attachments,
                        subagent_report_json.as_deref(),
                        None,
                        &assistant_message_id,
                        assistant_sequence,
                        model_label.clone(),
                    );
                    if is_steered && !user_message_id.is_empty() {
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
                    if !consumed_steer_ids.is_empty() {
                        // 优先按精确 `consumed_steer_ids` 移除对应槽位，防止旧 steer 已本地撤回后误删新排队的 steer。
                        let mut removed = 0usize;
                        for consumed_id in &consumed_steer_ids {
                            if let Some(idx) = target
                                .lx
                                .chat
                                .daemon_steer_ids
                                .iter()
                                .position(|id| id.as_deref() == Some(consumed_id.as_str()))
                                && idx < target.lx.chat.pending_steers.len()
                            {
                                target.lx.chat.pending_steers.remove(idx);
                                target.lx.chat.daemon_steer_ids.remove(idx);
                                removed += 1;
                            }
                        }
                        target
                            .lx
                            .chat
                            .daemon_steer_ids
                            .resize(target.lx.chat.pending_steers.len(), None);
                        target.lx.chat.daemon_accepted_steers = target
                            .lx
                            .chat
                            .daemon_accepted_steers
                            .saturating_sub(removed)
                            .min(target.lx.chat.pending_steers.len());
                    } else if consumed_steers > 0 {
                        // 无 `consumed_steer_ids`（旧协议 daemon 或外部无 ID steer）：
                        // 仅消耗无 ID（`None`）槽位或正文与 `user_text` 匹配的槽位，绝不误删无关的本地带 ID steer。
                        let mut removed = 0usize;
                        let mut idx = 0usize;
                        while removed < consumed_steers && idx < target.lx.chat.pending_steers.len()
                        {
                            let is_untagged = target
                                .lx
                                .chat
                                .daemon_steer_ids
                                .get(idx)
                                .is_none_or(Option::is_none);
                            let text_matches = !target.lx.chat.pending_steers[idx].text.is_empty()
                                && user_text
                                    .contains(target.lx.chat.pending_steers[idx].text.as_str());
                            if is_untagged || text_matches {
                                target.lx.chat.pending_steers.remove(idx);
                                if idx < target.lx.chat.daemon_steer_ids.len() {
                                    target.lx.chat.daemon_steer_ids.remove(idx);
                                }
                                removed += 1;
                            } else {
                                idx += 1;
                            }
                        }
                        target
                            .lx
                            .chat
                            .daemon_steer_ids
                            .resize(target.lx.chat.pending_steers.len(), None);
                        target.lx.chat.daemon_accepted_steers = target
                            .lx
                            .chat
                            .daemon_accepted_steers
                            .saturating_sub(removed)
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
            generation,
            context_tokens,
            context_usage,
        } => {
            if state
                .daemon
                .active_sessions
                .get(&session_id)
                .is_some_and(|summary| generation > 0 && summary.generation > generation)
            {
                return false;
            }
            let mut changed = false;
            let next_usage = context_usage.unwrap_or(crate::db::chat::ContextUsageView {
                input: Some(context_tokens),
                output: None,
                estimate: None,
            });
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && (target.lx.chat.context_tokens != Some(context_tokens)
                        || target.lx.chat.context_usage != next_usage
                        || target.lx.chat.context_is_estimated)
                {
                    target.lx.chat.context_tokens = Some(context_tokens);
                    target.lx.chat.context_usage = next_usage;
                    target.lx.chat.context_is_estimated = false;
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            changed
        }
        DaemonEvent::SessionCostChanged { session_id } => {
            if panes_bound_to_session(state, &session_id).is_empty() {
                return false;
            }
            let already_queued = state.effects.iter().any(|effect| {
                matches!(
                    effect,
                    Effect::RefreshSessionCost { session_id: queued } if queued == &session_id
                )
            });
            if !already_queued {
                state
                    .effects
                    .push(Effect::RefreshSessionCost { session_id });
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

            // 投影到已打开该会话的所有窗格，让用户可在任意挂载终端交互审批/作答。
            let active_gen = state
                .daemon
                .active_sessions
                .get(&session_id)
                .map(|s| s.generation)
                .unwrap_or(0);
            let target_panes = panes_bound_to_session(state, &session_id);
            for pane in target_panes {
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

            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::AttentionResolved {
            session_id,
            request_id,
        } => {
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
        DaemonEvent::AsyncAskAdded {
            session_id,
            generation,
            call_id,
            questions,
        } => {
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && project_async_ask_to_pane(
                        target,
                        pane,
                        &session_id,
                        generation,
                        &call_id,
                        &questions,
                    )
                {
                    changed = true;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            changed
        }
        DaemonEvent::AsyncAskResolved {
            session_id,
            call_id,
            answers,
            notes,
            overall_note,
        } => {
            let submission = answers.map(|answers| crate::chat::tools::AskSubmission {
                answers,
                notes,
                overall_note,
            });
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    changed |= crate::event::chat::ask_async::apply_resolved_to_pane(
                        target,
                        &call_id,
                        submission.as_ref(),
                    );
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                super::refresh_lx_status(state, pane);
            }
            changed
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
            generation,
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
            let active_is_newer = state
                .daemon
                .active_sessions
                .get(&session_id)
                .is_some_and(|summary| generation > 0 && summary.generation > generation);
            let bound_panes = panes_bound_to_session(state, &session_id);
            let any_pane_on_newer_turn = bound_panes.iter().any(|pane| {
                state
                    .pane_anywhere(*pane)
                    .is_some_and(|target| match &target.lx.chat.request {
                        RequestState::Committing { .. } => true,
                        RequestState::Streaming { assistant_id, .. } => {
                            assistant_id != &assistant_message_id
                        }
                        RequestState::Idle | RequestState::Finishing { .. } => false,
                    })
            });
            if !active_is_newer && !any_pane_on_newer_turn {
                state.daemon.active_sessions.remove(&session_id);
            }
            for pane in bound_panes {
                let pane_on_newer_turn =
                    state
                        .pane_anywhere(pane)
                        .is_some_and(|target| match &target.lx.chat.request {
                            RequestState::Committing { .. } => true,
                            RequestState::Streaming { assistant_id, .. } => {
                                assistant_id != &assistant_message_id
                            }
                            RequestState::Idle | RequestState::Finishing { .. } => false,
                        });
                if active_is_newer || pane_on_newer_turn {
                    // 迟到的旧终态：至多补齐已结束旧消息的元数据，绝不结算/清理新轮次。
                    if let Some(target) = state.pane_mut_anywhere(pane)
                        && let Some(msg) = target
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
                        target.lx.chat.recompute_context_tokens(&target.lx.compact);
                        crate::app::update::mark_pane_layout_dirty(state, pane);
                    }
                    continue;
                }
                let mut expected_generation = 0;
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
                    target.lx.clear_sync_asks();
                    target.lx.chat.request = RequestState::Idle;
                    target.lx.chat.status.streaming = false;
                    target.lx.chat.clear_turn_loading_state();
                    // 仅由 `TurnSegmentStarted` 的 `consumed_steers` 扣减已被 Daemon 消费的 steer；
                    // 结算时仍残留的 `pending_steers` 说明竞态未被消费，由下方 `promote_after_finish` 升格。
                    target.lx.chat.daemon_accepted_steers = 0;
                    if revision > 0 {
                        target.lx.chat.revision = u64::try_from(revision).unwrap_or(0);
                    }
                    if status == "interrupted"
                        && let Some(tb) = target.lx.chat.pending_take_back.as_mut()
                        && tb.session_id.as_deref() == Some(session_id.as_str())
                        && (tb.daemon_generation == Some(generation)
                            || tb.local_generation == generation)
                    {
                        tb.settled_interrupted = true;
                        if revision > 0 {
                            tb.expected_revision = Some(u64::try_from(revision).unwrap_or(0));
                        }
                    } else {
                        target.lx.chat.clear_take_back_tracking();
                    }
                    target.lx.chat.recompute_context_tokens(&target.lx.compact);
                    expected_generation = target.lx.chat.generation_counter;
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                let take_back_dispatched = super::stop::maybe_dispatch_take_back(state, pane);
                let take_back_waiting = state
                    .pane_anywhere(pane)
                    .is_some_and(|t| t.lx.chat.pending_take_back.is_some());
                if !take_back_dispatched && !take_back_waiting {
                    super::pending_actions::flush_pending_actions(state, pane);
                }
                let blocked_by_shell = state
                    .pane_anywhere(pane)
                    .is_some_and(|target| target.lx.chat.has_running_shell());
                let promoted = if !take_back_dispatched
                    && !take_back_waiting
                    && status == "complete"
                    && !blocked_by_shell
                {
                    super::steer::promote_after_finish(state, pane)
                } else {
                    if status != "complete" && !take_back_dispatched && !take_back_waiting {
                        super::steer::restore_pending_to_input(state, pane);
                    }
                    false
                };
                super::refresh_lx_status(state, pane);
                // 轮次落库完成后静默对账一次完整 DB 历史，确保多终端富工具卡片/文件 diff/用量完全一致，
                // 同时保留用户当前的阅读位置、展开态、选区与草稿队列。
                if !promoted && !take_back_dispatched && !take_back_waiting {
                    let min_revision = (revision > 0).then(|| u64::try_from(revision).unwrap_or(0));
                    state.effects.push(Effect::LoadChatSession {
                        pane,
                        session_id: session_id.clone(),
                        intent: crate::app::effects::LoadChatIntent::Reconcile {
                            expected_generation,
                            min_revision,
                        },
                    });
                }
            }
            sync_open_history_live_statuses(state);
            true
        }
        DaemonEvent::CompactNoticeUpdated {
            session_id,
            notice,
            revision,
            clear_context_tokens,
        } => {
            let mut changed = false;
            for pane in state.all_lx_pane_ids() {
                let mut touched = false;
                if let Some(target) = state.pane_mut_anywhere(pane)
                    && target.lx.chat.session_id.as_deref() == Some(session_id.as_str())
                {
                    let revision_ok = revision.is_none_or(|rev| rev >= target.lx.chat.revision);
                    if let Some(rev) = revision {
                        target.lx.chat.revision = target.lx.chat.revision.max(rev);
                    }
                    if revision_ok {
                        if clear_context_tokens {
                            target.lx.chat.context_tokens = None;
                        }
                        target.lx.compact.upsert_in_order(notice.clone());
                        touched = true;
                    }
                }
                if touched {
                    crate::app::update::mark_pane_layout_dirty(state, pane);
                    super::refresh_lx_status(state, pane);
                    changed = true;
                }
            }
            changed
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
        DaemonEvent::SessionProcessesUpdated {
            session_id,
            running_count,
        } => {
            if running_count > 0 {
                state
                    .daemon
                    .session_process_counts
                    .insert(session_id.clone(), running_count);
            } else {
                state.daemon.session_process_counts.remove(&session_id);
            }
            let mut changed = false;
            for pane in panes_bound_to_session(state, &session_id) {
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    if target.lx.background_tasks != running_count {
                        target.lx.background_tasks = running_count;
                        changed = true;
                    }
                    if target
                        .lx
                        .task
                        .as_ref()
                        .is_some_and(|p| p.tab == crate::app::state::TaskTab::Processes)
                    {
                        state.effects.push(Effect::ListSessionProcesses { pane });
                        changed = true;
                    }
                }
            }
            changed
        }
        DaemonEvent::WorkModeUpdated {
            session_id,
            work_mode,
            work_mode_epoch,
            bound_docs,
            pending_build_review,
            open_review_panel,
            authoritative,
        } => {
            let mut changed = false;
            let bound_panes = panes_bound_to_session(state, &session_id);
            let focused_pane = state.active_tab().layout.focus();
            let toast_target = if bound_panes.contains(&focused_pane) {
                Some(focused_pane)
            } else {
                bound_panes.first().copied()
            };
            let mut toasted = false;
            let mut needs_sync = false;
            for pane in bound_panes {
                let (stale, prev_epoch, prev_mode, loading) = state
                    .pane_anywhere(pane)
                    .map(|t| {
                        (
                            work_mode_epoch < t.lx.work_mode_epoch,
                            t.lx.work_mode_epoch,
                            t.lx.work_mode,
                            t.lx.chat.loading_session,
                        )
                    })
                    .unwrap_or((true, 0, crate::chat::work_mode::WorkMode::Build, true));
                if stale {
                    continue;
                }
                // 同 epoch 但模式冲突时，非权威广播不按到达顺序盲目覆盖：触发权威 DB 重读；
                // 收到 Daemon 经 SQLite 读取回发的 `authoritative = true` 回执时直接收敛，避免无限回环。
                if work_mode_epoch == prev_epoch
                    && prev_mode != work_mode
                    && !loading
                    && !authoritative
                {
                    needs_sync = true;
                    continue;
                }
                let mut mode_changed = false;
                let mut should_open_panel = false;
                if let Some(target) = state.pane_mut_anywhere(pane) {
                    mode_changed = target.lx.work_mode != work_mode;
                    target.lx.work_mode = work_mode;
                    target.lx.work_mode_epoch = work_mode_epoch;
                    target.lx.plan_bound_docs = bound_docs.clone();
                    target.lx.pending_build_review = pending_build_review.clone();
                    if work_mode == crate::chat::work_mode::WorkMode::Build {
                        target.lx.plan_doc_review_started = false;
                        target.lx.pending_build_panel_open_id = None;
                        if let Some(pending) = target.lx.pending_build_after_compact.take() {
                            pending.restore_draft_if_unchanged(&mut target.lx);
                        }
                        target.lx.superseded_build_review_title = None;
                    } else if pending_build_review.as_ref().is_some_and(|r| {
                        matches!(r.body, crate::chat::work_mode::ReviewBody::Documents { .. })
                    }) {
                        target.lx.plan_doc_review_started = true;
                    } else if mode_changed && work_mode_epoch > prev_epoch {
                        target.lx.plan_doc_review_started = false;
                    }
                    if let Some(crate::app::state::SlashPanel::BuildReview(panel)) =
                        target.lx.slash.as_ref()
                    {
                        let close_panel = work_mode != crate::chat::work_mode::WorkMode::Plan
                            || (pending_build_review.is_none()
                                && (panel.request.is_some() || work_mode_epoch > prev_epoch))
                            || matches!(
                                (panel.request.as_ref(), pending_build_review.as_ref()),
                                (Some(old), Some(new)) if old.request_id != new.request_id
                            );
                        if close_panel {
                            target.lx.slash = None;
                        }
                    }
                    let already_open_same_req = matches!(
                        target.lx.slash.as_ref(),
                        Some(crate::app::state::SlashPanel::BuildReview(panel))
                            if panel.request.as_ref().map(|r| r.request_id.as_str())
                                == pending_build_review.as_ref().map(|r| r.request_id.as_str())
                    );
                    if open_review_panel
                        && !already_open_same_req
                        && let Some(req) = pending_build_review.as_ref()
                        && target.lx.dismissed_build_review_id.as_deref()
                            != Some(req.request_id.as_str())
                    {
                        should_open_panel = true;
                    }
                }
                // 仅在 epoch 严格递增、窗格已水合且模式真实变化时，对单一目标窗格提示一次。
                if mode_changed
                    && work_mode_epoch > prev_epoch
                    && !loading
                    && !toasted
                    && toast_target == Some(pane)
                {
                    let msg = match work_mode {
                        crate::chat::work_mode::WorkMode::Plan => {
                            text::work_mode::LX_WORK_MODE_ENTERED_PLAN
                        }
                        crate::chat::work_mode::WorkMode::Build => {
                            text::work_mode::LX_WORK_MODE_RETURNED_BUILD_EMPTY
                        }
                    };
                    crate::app::update::show_lx_toast(
                        state,
                        pane,
                        Toast::new(ToastKind::Default, msg, Some(pane), Instant::now()),
                    );
                    toasted = true;
                }
                if should_open_panel && let Some(req) = pending_build_review.as_ref() {
                    super::work_mode::open_build_review_panel(state, pane, req.clone());
                }
                crate::app::update::mark_pane_layout_dirty(state, pane);
                changed = true;
            }
            if needs_sync {
                state
                    .effects
                    .push(Effect::NotifyDaemonWorkModeSync { session_id });
                changed = true;
            }
            changed
        }
    }
}
