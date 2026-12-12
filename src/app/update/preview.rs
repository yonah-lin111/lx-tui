//! 右侧 `Preview` Tab 纯状态更新逻辑。
//!
//! 所有编辑动作严格受 `round.is_pending()` 门控：已提交（`Submitted`）或已取消（`Cancelled`）
//! 的轮次只允许折叠/展开查阅，严禁二次编辑或重复提交。

use crate::app::effects::Effect;
use crate::app::state::{AppState, RightTab};
use crate::chat::tools::preview::{
    GrillMeAnswer, MAX_ANSWER_CHARS, PreviewPayload, PreviewSubmission,
};
use crate::db::preview::PreviewStatus;
use crate::tiling::PaneId;

/// 取得当前激活 `lx` 窗格的 `PaneId`；非 `lx` 托管窗格返回 `None`。
pub fn active_lx_pane_id(state: &AppState) -> Option<PaneId> {
    let pane_id = state.active_tab().layout.focus();
    let pane = state.active_pane()?;
    pane.is_lx_host().then_some(pane_id)
}

/// 切换指定轮次的折叠/展开状态（只读查阅同样允许）。
pub fn toggle_round_collapsed(state: &mut AppState, round_idx: usize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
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
    if !pane.is_lx_host() {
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
    pane.lx.preview.follow_focused = true;
    true
}

/// 上下切换聚焦题（`delta`: -1 或 +1）。
pub fn step_question(state: &mut AppState, delta: isize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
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
    pane.lx.preview.follow_focused = true;
    true
}

/// 在当前聚焦题内上下切换选项（`↑`/`↓`）。
pub fn step_option(state: &mut AppState, delta: isize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let q_idx = round.focused_question;
    let preset_len = match &round.payload {
        PreviewPayload::GrillMe(g) => g.questions.get(q_idx).map_or(0, |q| q.options.len()),
    };
    let slots = crate::app::state::lx::preview::QuestionDraft::option_slots(preset_len) as isize;
    let Some(draft) = round.drafts.get_mut(q_idx) else {
        return false;
    };
    let next = (draft.selected_option as isize + delta).rem_euclid(slots) as usize;
    if next == draft.selected_option {
        return false;
    }
    draft.selected_option = next;
    true
}

/// 确认当前聚焦题中高亮的选项（`Enter`；若高亮为自定义输入槽且已填文本则跳往下一题）。
pub fn confirm_selected_option(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let q_idx = round.focused_question;
    let preset_len = match &round.payload {
        PreviewPayload::GrillMe(g) => g.questions.get(q_idx).map_or(0, |q| q.options.len()),
    };
    let custom_slot = crate::app::state::lx::preview::QuestionDraft::custom_slot(preset_len);
    let Some(draft) = round.drafts.get_mut(q_idx) else {
        return false;
    };
    let sel = draft.selected_option.min(custom_slot);
    if sel == 0 {
        draft.accepted_recommended = true;
        draft.chosen_option = Some(0);
        draft.input.clear();
    } else if sel < custom_slot {
        draft.accepted_recommended = false;
        draft.chosen_option = Some(sel);
        draft.input.clear();
    } else if draft.input.text().trim().is_empty() {
        return false;
    }
    if let Some(next_unanswered) = round.first_unanswered() {
        round.focused_question = next_unanswered;
    }
    true
}

/// 鼠标点击指定题目的指定选项槽位（0 = 采纳推荐，1..=N = 预设项，N+1 = 自定义输入）。
pub fn select_option_slot(state: &mut AppState, q_idx: usize, opt_idx: usize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || q_idx >= round.drafts.len() {
        return false;
    }
    round.focused_question = q_idx;
    let preset_len = match &round.payload {
        PreviewPayload::GrillMe(g) => g.questions.get(q_idx).map_or(0, |q| q.options.len()),
    };
    let custom_slot = crate::app::state::lx::preview::QuestionDraft::custom_slot(preset_len);
    let clamped = opt_idx.min(custom_slot);
    let Some(draft) = round.drafts.get_mut(q_idx) else {
        return false;
    };
    draft.selected_option = clamped;
    if clamped == 0 {
        draft.accepted_recommended = true;
        draft.chosen_option = Some(0);
        draft.input.clear();
    } else if clamped < custom_slot {
        draft.accepted_recommended = false;
        draft.chosen_option = Some(clamped);
        draft.input.clear();
    } else {
        draft.accepted_recommended = false;
        draft.chosen_option = None;
    }
    true
}

/// 对当前聚焦题一键采纳推荐答案（仅 `Pending` 态有效），并自动跳向下一道未答题。
pub fn accept_recommended_current(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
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
    draft.selected_option = 0;
    draft.chosen_option = Some(0);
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
    if !pane.is_lx_host() {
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
    if !pane.is_lx_host() {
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
            draft.selected_option = 0;
            draft.chosen_option = Some(0);
            changed = true;
        }
    }
    changed
}

/// 向当前聚焦题的输入框插入字符（仅 `Pending` 态有效；输入自定义内容会自动切换到自定义输入槽）。
pub fn insert_char(state: &mut AppState, ch: char) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() {
        return false;
    }
    let idx = round.focused_question;
    let preset_len = match &round.payload {
        PreviewPayload::GrillMe(g) => g.questions.get(idx).map_or(0, |q| q.options.len()),
    };
    let custom_slot = crate::app::state::lx::preview::QuestionDraft::custom_slot(preset_len);
    // 在单选选项上按空格时直接选中该选项；在自定义输入槽上按空格则输入空格。
    if ch == ' '
        && round
            .drafts
            .get(idx)
            .is_some_and(|d| d.selected_option < custom_slot)
    {
        return confirm_selected_option(state);
    }
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    if draft.input.text().chars().count() >= MAX_ANSWER_CHARS {
        return false;
    }
    draft.accepted_recommended = false;
    draft.chosen_option = None;
    draft.selected_option = custom_slot;
    draft.input.insert_char(ch);
    true
}

/// 删除当前聚焦题输入框光标前一个字符。
pub fn backspace(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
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
    if draft.accepted_recommended || draft.chosen_option.is_some() {
        draft.accepted_recommended = false;
        draft.chosen_option = None;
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
    if !pane.is_lx_host() {
        return Ok(None);
    }
    let session_id = pane
        .effective_lx_session_id()
        .unwrap_or_default()
        .to_string();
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
            .map(|(q, draft)| draft.to_answer(&q.recommended, &q.options))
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
    if !pane.is_lx_host() {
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
    if !pane.is_lx_host() {
        return false;
    }
    let prev = pane.lx.preview.scroll;
    let next = if delta < 0 {
        prev.saturating_sub(delta.unsigned_abs())
    } else {
        prev.saturating_add(delta as usize)
    };
    if next == prev && !pane.lx.preview.follow_focused {
        return false;
    }
    pane.lx.preview.scroll = next;
    pane.lx.preview.follow_focused = false;
    true
}

#[cfg(test)]
mod tests;
