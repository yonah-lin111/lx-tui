//! 右侧 `Preview` Tab 纯状态更新逻辑。
//!
//! 所有编辑动作严格受 `round.is_pending()` 门控：已提交（`Submitted`）或已取消（`Cancelled`）
//! 的轮次只允许折叠/展开查阅，严禁二次编辑或重复提交。

use crate::app::effects::Effect;
use crate::app::state::{AppState, PaneView, RightTab};
use crate::chat::tools::preview::{
    GrillMeAnswer, MAX_ANSWER_CHARS, PreviewPayload, PreviewSubmission,
};
use crate::db::preview::PreviewStatus;
use crate::tiling::PaneId;

/// 取得当前激活 `lx` 窗格的 `PaneId`；非 `Lx` 窗格返回 `None`。
pub fn active_lx_pane_id(state: &AppState) -> Option<PaneId> {
    let pane_id = state.active_tab().layout.focus();
    let pane = state.active_pane()?;
    (pane.view == PaneView::Lx).then_some(pane_id)
}

/// 切换指定轮次的折叠/展开状态（只读查阅同样允许）。
pub fn toggle_round_collapsed(state: &mut AppState, round_idx: usize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.rounds.get_mut(round_idx) else {
        return false;
    };
    round.collapsed = !round.collapsed;
    true
}

/// 在当前 `Pending` 轮次中聚焦指定题目下标。
pub fn focus_question(state: &mut AppState, q_idx: usize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || q_idx >= round.drafts.len() {
        return false;
    }
    if round.focused_question == q_idx {
        return false;
    }
    round.focused_question = q_idx;
    true
}

/// 上下切换聚焦题（`delta`: -1 或 +1）。
pub fn step_question(state: &mut AppState, delta: isize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || round.drafts.is_empty() {
        return false;
    }
    let len = round.drafts.len() as isize;
    let next = (round.focused_question as isize + delta).rem_euclid(len) as usize;
    if next == round.focused_question {
        return false;
    }
    round.focused_question = next;
    true
}

/// 对当前聚焦题一键采纳推荐答案（仅 `Pending` 态有效），并自动跳向下一道未答题。
pub fn accept_recommended_current(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let idx = round.focused_question;
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    draft.accepted_recommended = true;
    draft.input.clear();
    if let Some(next_unanswered) = round.first_unanswered() {
        round.focused_question = next_unanswered;
    }
    true
}

/// 对当前聚焦题点选预设选项（填入自定义答案并取消 `accepted_recommended`）。
pub fn select_option_current(state: &mut AppState, option_text: &str) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let idx = round.focused_question;
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    draft.accepted_recommended = false;
    draft.input = crate::app::overlay::TextInput::new(option_text);
    true
}

/// 一键将当前 `Pending` 轮次中所有未作答题设为采纳推荐答案。
pub fn accept_all_recommended(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let mut changed = false;
    for draft in &mut round.drafts {
        if !draft.is_answered() {
            draft.accepted_recommended = true;
            changed = true;
        }
    }
    changed
}

/// 向当前聚焦题的输入框插入字符（仅 `Pending` 态有效；输入自定义内容会自动取消 `accepted_recommended`）。
pub fn insert_char(state: &mut AppState, ch: char) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let idx = round.focused_question;
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    if draft.input.text().chars().count() >= MAX_ANSWER_CHARS {
        return false;
    }
    draft.accepted_recommended = false;
    draft.input.insert_char(ch);
    true
}

/// 删除当前聚焦题输入框光标前一个字符。
pub fn backspace(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let idx = round.focused_question;
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    if draft.accepted_recommended {
        draft.accepted_recommended = false;
        return true;
    }
    let before = draft.input.text().len();
    draft.input.backspace();
    draft.input.text().len() != before
}

/// 校验并提交当前 `Pending` 轮次：
/// - 若存在未答题：跳转聚焦到首道未答题，返回 `Err("Answer all questions before submitting")`；
/// - 若全部已作答：置 `submitting = true` 防重入，产出 `Effect::SubmitPreview`。
pub fn submit_current_round(state: &mut AppState) -> Result<Option<Effect>, &'static str> {
    let pane_id = state.active_tab().layout.focus();
    let Some(pane) = state.active_pane_mut() else {
        return Ok(None);
    };
    if pane.view != PaneView::Lx {
        return Ok(None);
    }
    let session_id = pane.lx.chat.session_id.clone().unwrap_or_default();
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return Ok(None);
    };
    if !round.is_pending() {
        return Ok(None);
    }
    if let Some(missing) = round.first_unanswered() {
        round.focused_question = missing;
        return Err("Answer all questions before submitting");
    }

    let answers: Vec<GrillMeAnswer> = match &round.payload {
        PreviewPayload::GrillMe(grill) => grill
            .questions
            .iter()
            .zip(round.drafts.iter())
            .map(|(q, draft)| draft.to_answer(&q.recommended))
            .collect(),
    };
    let submission = PreviewSubmission {
        format: round.payload.format_name().to_string(),
        round_index: round.round_index,
        answers,
    };
    let call_id = round.call_id.clone();
    round.submitting = true;
    Ok(Some(Effect::SubmitPreview {
        pane: pane_id,
        session_id,
        call_id,
        submission,
    }))
}

/// 取消当前 `Pending` 轮次（触发 `Effect::CancelPreview`）。
pub fn cancel_current_round(state: &mut AppState) -> Option<Effect> {
    let pane_id = state.active_tab().layout.focus();
    let pane = state.active_pane_mut()?;
    if pane.view != PaneView::Lx {
        return None;
    }
    let round = pane.lx.preview.active_pending_mut()?;
    if round.status != PreviewStatus::Pending {
        return None;
    }
    let call_id = round.call_id.clone();
    round.mark_cancelled();
    Some(Effect::CancelPreview {
        pane: pane_id,
        call_id,
    })
}

/// 从主窗格工具卡片一键展开右栏并切到 `Preview` Tab。
pub fn open_preview_tab(state: &mut AppState) -> bool {
    let mut changed = false;
    if state.prompt_collapsed {
        state.prompt_collapsed = false;
        changed = true;
    }
    changed |= super::select_right_tab(state, RightTab::Preview);
    changed
}

/// 滚轮滚动 Preview 内容区。
pub fn scroll_preview(state: &mut AppState, delta: isize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if pane.view != PaneView::Lx {
        return false;
    }
    let prev = pane.lx.preview.scroll;
    let next = if delta < 0 {
        prev.saturating_sub(delta.unsigned_abs())
    } else {
        prev.saturating_add(delta as usize)
    };
    if next == prev {
        return false;
    }
    pane.lx.preview.scroll = next;
    true
}

#[cfg(test)]
mod tests;
