//! `ask_async` 答案的上下文注入与消解（纯事件层编排）。
//!
//! 交付分两路：
//! - 主会话忙碌：答案先进入 `pane.lx.chat.pending_async_answers`，在下一 step 边界由
//!   `HasPendingSteers` / `SteerInputs` 与 `pending_steers` 合并注入；
//! - 主会话空闲：复用 `background_reports::drain_if_idle` 的合成轮路径，把答案作为
//!   `<user_answer call_id="...">` 注入，不覆盖 `Lx.input` 草稿、不写入 `prompt_history`。
//!
//! 只有投递成功（pending 被消费 / 新轮已提交）才从 `pane.lx.async_asks` 移除并更新
//! 历史卡片；投递失败保留待答并在窗格内提示。

use crate::app::state::{AppState, RequestKey, RequestState};
use crate::app::update::mark_pane_layout_dirty;
use crate::chat::tools::ask::{AskQuestion, AskSubmission, answered_result};
use crate::chat::tools::{ToolExecutionResult, format_for_model, to_result_json};
use crate::db::service::Persistence;
use crate::tiling::PaneId;
use crate::ui::text::agent as a;

use super::ChatStreams;

/// 构造结构化问答卡片的注入文本（模型可读，不进入 `prompt_history`）。
pub(crate) fn format_answer_injection(
    call_id: &str,
    questions: &[AskQuestion],
    submission: &AskSubmission,
) -> String {
    let result: ToolExecutionResult = answered_result(questions, submission);
    let payload = to_result_json(&result).unwrap_or_else(|| format_for_model(&result));
    format!("<user_answer call_id=\"{call_id}\">{payload}</user_answer>")
}

/// 判断当前窗格主会话是否空闲（可直接开启合成 turn 注入答案；compact 与待生效动作期间不得抢跑）。
fn session_idle(state: &AppState, pane: PaneId) -> bool {
    state.pane_anywhere(pane).is_some_and(|target| {
        matches!(target.lx.chat.request, RequestState::Idle)
            && !target.lx.compact.is_running()
            && target.lx.pending_build_after_compact.is_none()
            && crate::app::update::compact_owner_pane(state, pane).is_none()
            && !target.lx.chat.has_running_shell()
            && target.lx.pending_actions.is_empty()
    })
}

/// 将已消解的异步提问状态（已作答或已取消）同步回填到窗格的待答队列与历史卡片。
pub(crate) fn apply_resolved_to_pane(
    target: &mut crate::app::state::Pane,
    call_id: &str,
    submission: Option<&AskSubmission>,
) -> bool {
    let mut changed = target.lx.remove_async_ask(call_id);
    for message in &mut target.lx.chat.messages {
        for step in &mut message.steps {
            if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                && call.call_id == call_id
                && let Some(detail) = call.detail.as_deref_mut()
                && let crate::app::state::ToolDetailView::Ask(view) = detail
            {
                match submission {
                    Some(submission) => changed |= view.apply_submission(submission),
                    None => {
                        if view.pending {
                            view.pending = false;
                            changed = true;
                        }
                    }
                }
            }
        }
    }
    changed
}

/// 压缩（手动 `/compact` 或轮内 `auto_compact`）后取出窗格内全部待答异步提问，
/// 并把历史中尚未作答的 `■ Ask · async` 卡片标为关闭态，返回被取出的 `AskState` 列表。
pub(crate) fn take_for_compact_in_pane(
    target: &mut crate::app::state::Pane,
) -> Vec<crate::app::state::AskState> {
    let removed = target.lx.take_async_asks();
    for message in &mut target.lx.chat.messages {
        for step in &mut message.steps {
            if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                && let Some(detail) = call.detail.as_deref_mut()
                && let crate::app::state::ToolDetailView::Ask(view) = detail
                && view.pending
            {
                view.pending = false;
            }
        }
    }
    removed
}

/// 压缩（手动 `/compact` 或轮内 `auto_compact`）后清空窗格内全部待答异步提问，
/// 并把历史中尚未作答的 `■ Ask · async` 卡片标为关闭态，返回被清空的 `call_id` 列表。
pub(crate) fn clear_for_compact_in_pane(target: &mut crate::app::state::Pane) -> Vec<String> {
    take_for_compact_in_pane(target)
        .into_iter()
        .map(|ask| ask.call_id)
        .collect()
}

/// 将因 `/compact` 暂存的未答异步提问恢复回该会话所有绑定窗格并同步 Daemon `RequeueAsyncAsk`。
pub(crate) fn restore_asks_to_session(
    state: &mut AppState,
    origin_pane: PaneId,
    session_id: &str,
    asks: Vec<crate::app::state::AskState>,
) {
    for ask in asks {
        let call_id = ask.call_id.clone();
        let questions = ask.questions.clone();
        let mut requeued_any = false;
        for target_pane in state.all_pane_ids() {
            let Some(target) = state.pane_mut_anywhere(target_pane) else {
                continue;
            };
            if target.lx.chat.session_id.as_deref() != Some(session_id) {
                continue;
            }
            let already_present = target
                .lx
                .ask
                .as_ref()
                .is_some_and(|a| a.async_mode && a.call_id == call_id)
                || target.lx.async_asks.iter().any(|a| a.call_id == call_id);
            let mut should_mark_pending = already_present;
            if !already_present {
                let mut cloned = crate::app::state::AskState::new_async(
                    RequestKey {
                        pane: target_pane,
                        session: session_id.to_string(),
                        generation: ask.key.generation,
                    },
                    call_id.clone(),
                    questions.clone(),
                );
                let width = target
                    .lx
                    .input_width()
                    .saturating_add(crate::tiling::LX_INPUT_PREFIX)
                    .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
                    .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
                    .max(1);
                cloned.resize_editor(width, crate::tiling::LX_ASK_EDITOR_ROWS);
                if target.lx.push_async_ask(cloned).is_ok() {
                    requeued_any = true;
                    should_mark_pending = true;
                }
            }
            if should_mark_pending {
                for message in &mut target.lx.chat.messages {
                    for step in &mut message.steps {
                        if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                            && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                            && call.call_id == call_id
                            && let Some(detail) = call.detail.as_deref_mut()
                            && let crate::app::state::ToolDetailView::Ask(view) = detail
                        {
                            view.pending = true;
                        }
                    }
                }
            }
            mark_pane_layout_dirty(state, target_pane);
            crate::app::update::refresh_lx_status(state, target_pane);
        }
        if requeued_any {
            state
                .effects
                .push(crate::app::effects::Effect::RequeueAsyncAsk {
                    pane: origin_pane,
                    session_id: session_id.to_string(),
                    call_id,
                    questions,
                });
        }
    }
}

/// 记录已作答的 `call_id`：移除对应待答异步题并把答案回填到历史卡片。
fn resolve_answered_ask(
    state: &mut AppState,
    pane: PaneId,
    call_id: &str,
    submission: &AskSubmission,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    apply_resolved_to_pane(target, call_id, Some(submission))
}

/// 本地投递失败兜底：把已弹出的异步题放回队首并在窗格内提示，避免静默丢题。
fn restore_failed_delivery(
    state: &mut AppState,
    pane: PaneId,
    session_id: &str,
    call_id: &str,
    questions: &[AskQuestion],
) {
    if let Some(target) = state.pane_mut_anywhere(pane)
        && target.lx.chat.session_id.as_deref() == Some(session_id)
    {
        let mut ask = crate::app::state::AskState::new_async(
            RequestKey {
                pane,
                session: session_id.to_string(),
                generation: 0,
            },
            call_id.to_string(),
            questions.to_vec(),
        );
        let editor_width = target
            .lx
            .input_width()
            .saturating_add(crate::tiling::LX_INPUT_PREFIX)
            .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
            .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
            .max(1);
        ask.resize_editor(editor_width, crate::tiling::LX_ASK_EDITOR_ROWS);
        target.lx.push_async_ask_front(ask);
        mark_pane_layout_dirty(state, pane);
        crate::app::update::refresh_lx_status(state, pane);
    }
    crate::app::update::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Warning,
            a::ASK_ASYNC_DELIVERY_FAILED,
            Some(pane),
            std::time::Instant::now(),
        ),
    );
}

/// 处理 `Effect::AnswerAsyncAsk`：注入答案并消解已作答的异步题。
pub(crate) fn answer(
    state: &mut AppState,
    _streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    call_id: &str,
    questions: &[AskQuestion],
    submission: &AskSubmission,
) -> bool {
    if submission.answers.values().any(Vec::is_empty) {
        tracing::warn!(target: "lx::chat", pane = pane.raw(), call_id, "empty async ask answer dropped");
        return false;
    }
    let Some(target) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(session_id) = target.lx.chat.session_id.clone() else {
        // 没有绑定会话：保留待答并提示，不静默丢弃答案。
        crate::app::update::show_lx_toast(
            state,
            pane,
            crate::app::toast::Toast::new(
                crate::app::toast::ToastKind::Warning,
                a::ASK_ASYNC_DELIVERY_FAILED,
                Some(pane),
                std::time::Instant::now(),
            ),
        );
        return false;
    };
    let text = format_answer_injection(call_id, questions, submission);
    let Some(selection) = target
        .lx
        .chat
        .effective_selection(&state.models)
        .or_else(|| state.models.default_selection())
    else {
        tracing::warn!(target: "lx::chat", pane = pane.raw(), call_id, "async ask delivery failed: no model selection");
        restore_failed_delivery(state, pane, &session_id, call_id, questions);
        return false;
    };
    let model = crate::db::chat::ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    if session_idle(state, pane) {
        let Some(workspace) = state.chat_session_key_for_pane(pane) else {
            tracing::warn!(target: "lx::chat", pane = pane.raw(), call_id, "async ask delivery failed: missing workspace");
            restore_failed_delivery(state, pane, &session_id, call_id, questions);
            return false;
        };
        let Some(database) = persistence.database() else {
            tracing::warn!(target: "lx::chat", pane = pane.raw(), call_id, "async ask delivery failed: database unavailable");
            restore_failed_delivery(state, pane, &session_id, call_id, questions);
            return false;
        };
        let committed = match database.begin_report_batch_with_ids(
            &workspace,
            &session_id,
            &text,
            "[]",
            &[],
            &[],
            &model,
        ) {
            Ok(committed) => committed,
            Err(error) => {
                tracing::warn!(target: "lx::chat", pane = pane.raw(), call_id, code = error.code(), "async ask db commit failed");
                restore_failed_delivery(state, pane, &session_id, call_id, questions);
                return false;
            }
        };
        let changed = crate::app::update::on_async_answer_committed(state, pane, &committed, text);
        if changed {
            resolve_answered_ask(state, pane, call_id, submission);
            mark_pane_layout_dirty(state, pane);
        }
        return changed;
    }
    let mut changed = false;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.chat.pending_async_answers.push_back(
            crate::app::state::lx::chat::PendingAsyncAnswer {
                call_id: call_id.to_string(),
                text,
                submission: submission.clone(),
                model,
            },
        );
        changed = true;
    }
    changed
}

/// 消费 `pending_async_answers`，返回给 loop 的合成 steer 输入批次。
#[cfg(test)]
pub(crate) fn take_pending_for_loop(
    state: &mut AppState,
    pane: PaneId,
) -> Vec<crate::chat::agent_loop::SteerInput> {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return Vec::new();
    };
    let pending = std::mem::take(&mut target.lx.chat.pending_async_answers);
    if pending.is_empty() {
        return Vec::new();
    }
    let mut resolved = Vec::new();
    let mut inputs = Vec::new();
    for item in pending {
        resolved.push((item.call_id, item.submission));
        inputs.push(crate::chat::agent_loop::SteerInput {
            text: item.text,
            images: Vec::new(),
            skill_blocks: Vec::new(),
        });
    }
    for (call_id, submission) in resolved {
        resolve_answered_ask(state, pane, call_id.as_str(), &submission);
    }
    inputs
}

/// 步边界上下文提醒：仍有未答异步题时返回英文提示（不重复堆叠，由消费方按需挂接）。
pub(crate) fn pending_reminder(state: &AppState, pane: PaneId) -> Option<String> {
    let count = state
        .pane_anywhere(pane)
        .map(|target| target.lx.async_ask_count())?;
    (count > 0).then(|| a::ask_async_pending_reminder(count))
}

/// `Effect::DismissAsyncAsk`：显式取消题只移除并把历史卡片标记 dismissed，不打断主轮。
pub(crate) fn dismiss(state: &mut AppState, pane: PaneId, call_id: &str) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let before_answers = target.lx.chat.pending_async_answers.len();
    target
        .lx
        .chat
        .pending_async_answers
        .retain(|item| item.call_id != call_id);
    let dropped_answer = target.lx.chat.pending_async_answers.len() != before_answers;
    let changed = apply_resolved_to_pane(target, call_id, None) || dropped_answer;
    if changed {
        crate::app::update::mark_pane_layout_dirty(state, pane);
    }
    changed
}

/// 若会话当前已空闲且仍有忙期入队未消费的异步答案，合并起一轮合成 turn 投递。
pub(crate) fn drain_if_idle(state: &mut AppState, persistence: &Persistence, pane: PaneId) -> bool {
    if !session_idle(state, pane) {
        return false;
    }
    let Some((session_id, model, has_pending)) = state.pane_anywhere(pane).and_then(|target| {
        if target.lx.chat.has_running_shell() || !target.lx.pending_actions.is_empty() {
            return None;
        }
        let sid = target.lx.chat.session_id.clone()?;
        let model = target
            .lx
            .chat
            .pending_async_answers
            .front()
            .map(|item| item.model.clone())?;
        Some((sid, model, !target.lx.chat.pending_async_answers.is_empty()))
    }) else {
        return false;
    };
    if !has_pending {
        return false;
    }
    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
        return false;
    };
    let Some(database) = persistence.database() else {
        return false;
    };
    let pending = state
        .pane_mut_anywhere(pane)
        .map(|target| std::mem::take(&mut target.lx.chat.pending_async_answers))
        .unwrap_or_default();
    if pending.is_empty() {
        return false;
    }
    let combined = pending
        .iter()
        .map(|item| item.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let Ok(committed) = database.begin_report_batch_with_ids(
        &workspace,
        &session_id,
        &combined,
        "[]",
        &[],
        &[],
        &model,
    ) else {
        // 落库失败恢复队列，避免丢答案。
        if let Some(target) = state.pane_mut_anywhere(pane) {
            for item in pending.into_iter().rev() {
                target.lx.chat.pending_async_answers.push_front(item);
            }
        }
        return false;
    };
    let changed = crate::app::update::on_async_answer_committed(state, pane, &committed, combined);
    if changed {
        for item in &pending {
            resolve_answered_ask(state, pane, &item.call_id, &item.submission);
        }
        mark_pane_layout_dirty(state, pane);
    }
    changed
}

/// 只读探测：当前 key 对应的主会话是否有待注入的异步答案。
pub(crate) fn has_pending(state: &AppState, key: &RequestKey) -> bool {
    state.pane_anywhere(key.pane).is_some_and(|target| {
        target
            .lx
            .chat
            .session_id
            .as_deref()
            .is_some_and(|sid| sid == key.session)
            && !target.lx.chat.pending_async_answers.is_empty()
    })
}

#[cfg(test)]
mod tests;
