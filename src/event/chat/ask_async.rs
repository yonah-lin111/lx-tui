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
use crate::chat::tools::ask::{AskAnswers, AskQuestion, answered_result};
use crate::chat::tools::{ToolExecutionResult, format_for_model, to_result_json};
use crate::db::service::Persistence;
use crate::tiling::PaneId;
use crate::ui::text::agent as a;

use super::ChatStreams;

/// 构造结构化问答卡片的注入文本（模型可读，不进入 `prompt_history`）。
pub(crate) fn format_answer_injection(
    call_id: &str,
    questions: &[AskQuestion],
    answers: &AskAnswers,
) -> String {
    let result: ToolExecutionResult = answered_result(questions, answers);
    let payload = to_result_json(&result).unwrap_or_else(|| format_for_model(&result));
    format!("<user_answer call_id=\"{call_id}\">{payload}</user_answer>")
}

/// 判断当前窗格主会话是否空闲（可直接开启合成 turn 注入答案）。
fn session_idle(state: &AppState, pane: PaneId) -> bool {
    state
        .pane_anywhere(pane)
        .is_some_and(|target| matches!(target.lx.chat.request, RequestState::Idle))
}

/// 记录已作答的 `call_id`：移除对应待答异步题并把答案回填到历史卡片。
fn resolve_answered_ask(
    state: &mut AppState,
    pane: PaneId,
    call_id: &str,
    answers: &AskAnswers,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let mut changed = target.lx.remove_async_ask(call_id);
    for message in &mut target.lx.chat.messages {
        for step in &mut message.steps {
            if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                && call.call_id == call_id
                && let Some(detail) = call.detail.as_deref_mut()
                && let crate::app::state::ToolDetailView::Ask(view) = detail
            {
                changed |= view.apply_answers(answers);
            }
        }
    }
    changed
}

/// 处理 `Effect::AnswerAsyncAsk`：注入答案并消解已作答的异步题。
pub(crate) fn answer(
    state: &mut AppState,
    _streams: &mut ChatStreams,
    persistence: &Persistence,
    pane: PaneId,
    call_id: &str,
    questions: &[AskQuestion],
    answers: &AskAnswers,
) -> bool {
    if answers.values().any(Vec::is_empty) {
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
    let text = format_answer_injection(call_id, questions, answers);
    let Some(selection) = target
        .lx
        .chat
        .effective_selection(&state.models)
        .or_else(|| state.models.default_selection())
    else {
        return false;
    };
    let model = crate::db::chat::ModelSnapshot {
        provider: selection.provider,
        model: selection.model,
        variant: selection.variant,
    };
    if session_idle(state, pane) {
        let Some(workspace) = state.chat_session_key_for_pane(pane) else {
            return false;
        };
        let Some(database) = persistence.database() else {
            return false;
        };
        let Ok(committed) = database.begin_report_batch_with_ids(
            &workspace,
            &session_id,
            &text,
            "[]",
            &[],
            &[],
            &model,
        ) else {
            return false;
        };
        let changed = crate::app::update::on_async_answer_committed(state, pane, &committed, text);
        if changed {
            resolve_answered_ask(state, pane, call_id, answers);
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
                answers: answers.clone(),
                model,
            },
        );
        changed = true;
    }
    changed
}

/// 消费 `pending_async_answers`，返回给 loop 的合成 steer 输入批次。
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
        resolved.push((item.call_id, item.answers));
        inputs.push(crate::chat::agent_loop::SteerInput {
            text: item.text,
            images: Vec::new(),
            skill_blocks: Vec::new(),
        });
    }
    for (call_id, answers) in resolved {
        resolve_answered_ask(state, pane, call_id.as_str(), &answers);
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
    let removed = target.lx.remove_async_ask(call_id);
    if removed {
        for message in &mut target.lx.chat.messages {
            for step in &mut message.steps {
                if let crate::app::state::AssistantStepView::Tool { call, .. } = step
                    && call.name == crate::chat::tools::ask::ASK_ASYNC_TOOL
                    && call.call_id == call_id
                    && let Some(detail) = call.detail.as_deref_mut()
                    && let crate::app::state::ToolDetailView::Ask(view) = detail
                {
                    view.pending = false;
                }
            }
        }
        crate::app::update::mark_pane_layout_dirty(state, pane);
    }
    removed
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
