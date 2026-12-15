//! 右侧 `Preview` Tab 纯状态更新逻辑。
//!
//! 所有编辑动作严格受 `round.is_pending()` 门控：已提交（`Submitted`）或已取消（`Cancelled`）
//! 的轮次只允许折叠/展开查阅，严禁二次编辑或重复提交。

use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::state::lx::preview::{GrillFocusTarget, PreviewTab, QuestionDraft};
use crate::chat::tools::preview::{
    GrillMeAnswer, MAX_ANSWER_CHARS, PreviewPayload, PreviewSubmission,
};

/// 切换当前活跃 `lx` 窗格的 Preview 内部子 Tab。
pub fn select_preview_tab(state: &mut AppState, tab: PreviewTab) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    pane.lx.preview.select_tab(tab)
}

/// 返回当前聚焦输入框中已选中的文本（供 `Cmd/Ctrl+C` 优先复制输入框选区）。
pub fn active_input_selected_text(state: &AppState) -> Option<String> {
    let pane = state.active_pane()?;
    if !pane.is_lx_host() || pane.lx.preview.active_tab != PreviewTab::Grill {
        return None;
    }
    let round = pane.lx.preview.active_pending()?;
    if !round.is_pending() || round.collapsed {
        return None;
    }
    match round.focus {
        GrillFocusTarget::Question(idx) => {
            let draft = round.drafts.get(idx)?;
            draft.input.selected_text().filter(|s| !s.is_empty())
        }
        GrillFocusTarget::Notes => round.notes_input.selected_text().filter(|s| !s.is_empty()),
    }
}

/// 向当前聚焦输入框（单题自定义输入框或轮次底部补充说明）粘贴文本（仅展开态 `Pending` 有效；遵守 `MAX_ANSWER_CHARS` 上限）。
pub fn paste_text(state: &mut AppState, text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() || pane.lx.preview.active_tab != PreviewTab::Grill {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || round.collapsed {
        return false;
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    match round.focus {
        GrillFocusTarget::Question(idx) => {
            let preset_len = match &round.payload {
                PreviewPayload::GrillMe(g) => g.questions.get(idx).map_or(0, |q| q.options.len()),
            };
            let custom_slot = QuestionDraft::custom_slot(preset_len);
            let Some(draft) = round.drafts.get_mut(idx) else {
                return false;
            };
            let current_chars = draft.input.text().chars().count();
            let remaining = MAX_ANSWER_CHARS.saturating_sub(current_chars);
            if remaining == 0 {
                return false;
            }
            let pasted: String = normalized.chars().take(remaining).collect();
            if pasted.is_empty() {
                return false;
            }
            draft.accepted_recommended = false;
            draft.chosen_option = None;
            draft.selected_option = custom_slot;
            for ch in pasted.chars() {
                draft.input.insert_char(ch);
            }
            true
        }
        GrillFocusTarget::Notes => {
            let current_chars = round.notes_input.text().chars().count();
            let remaining = MAX_ANSWER_CHARS.saturating_sub(current_chars);
            if remaining == 0 {
                return false;
            }
            let pasted: String = normalized.chars().take(remaining).collect();
            if pasted.is_empty() {
                return false;
            }
            for ch in pasted.chars() {
                round.notes_input.insert_char(ch);
            }
            true
        }
    }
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
    let next = GrillFocusTarget::Question(q_idx);
    if round.focus == next {
        return false;
    }
    round.focus = next;
    true
}

/// 在当前 `Pending` 轮次中聚焦底部补充说明输入框。
pub fn focus_notes(state: &mut AppState) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || round.collapsed {
        return false;
    }
    if round.focus == GrillFocusTarget::Notes {
        return false;
    }
    round.focus = GrillFocusTarget::Notes;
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
    round.focus = GrillFocusTarget::Question(q_idx);
    let preset_len = match &round.payload {
        PreviewPayload::GrillMe(g) => g.questions.get(q_idx).map_or(0, |q| q.options.len()),
    };
    let custom_slot = QuestionDraft::custom_slot(preset_len);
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
    let Some(idx) = round.focused_question() else {
        return false;
    };
    let Some(draft) = round.drafts.get_mut(idx) else {
        return false;
    };
    draft.accepted_recommended = true;
    draft.selected_option = 0;
    draft.chosen_option = Some(0);
    draft.input.clear();
    if let Some(next_unanswered) = round.first_unanswered() {
        round.focus = GrillFocusTarget::Question(next_unanswered);
    }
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
            draft.input.clear();
            changed = true;
        }
    }
    changed
}

/// 向当前聚焦输入框（单题自定义输入框或轮次底部补充说明）插入字符（仅展开态 `Pending` 有效）。
pub fn insert_char(state: &mut AppState, ch: char) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() || pane.lx.preview.active_tab != PreviewTab::Grill {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || round.collapsed {
        return false;
    }
    match round.focus {
        GrillFocusTarget::Question(idx) => {
            let preset_len = match &round.payload {
                PreviewPayload::GrillMe(g) => g.questions.get(idx).map_or(0, |q| q.options.len()),
            };
            let custom_slot = QuestionDraft::custom_slot(preset_len);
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
        GrillFocusTarget::Notes => {
            if round.notes_input.text().chars().count() >= MAX_ANSWER_CHARS {
                return false;
            }
            round.notes_input.insert_char(ch);
            true
        }
    }
}

/// 校验并提交当前 `Pending` 轮次：
/// - 若目标会话正在运行（Busy）：拒绝提交，不锁库；
/// - 若存在未答题：跳转聚焦到首道未答题，返回 `Err("Answer all questions before submitting")`；
/// - 若全部已作答：置 `submitting = true` 防重入，收集可选补充说明并产出 `Effect::SubmitPreview`。
pub fn submit_current_round(state: &mut AppState) -> Result<Option<Effect>, &'static str> {
    let pane_id = state.active_tab().layout.focus();
    let (is_lx_host, session_id, local_busy) = match state.active_pane() {
        Some(p) => (
            p.is_lx_host(),
            p.effective_lx_session_id().unwrap_or_default().to_string(),
            p.lx.chat.request.is_busy(),
        ),
        None => return Ok(None),
    };
    if !is_lx_host {
        return Ok(None);
    }
    if local_busy || (!session_id.is_empty() && state.daemon.status_for(&session_id).is_some()) {
        return Err("Session is busy; wait for current turn to finish");
    }
    let Some(pane) = state.active_pane_mut() else {
        return Ok(None);
    };
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return Ok(None);
    };
    if !round.is_pending() {
        return Ok(None);
    }
    if let Some(missing) = round.first_unanswered() {
        round.focus = GrillFocusTarget::Question(missing);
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
    let notes = {
        let trimmed = round.notes_input.text().trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    };
    let submission = PreviewSubmission {
        format: round.payload.format_name().to_string(),
        round_index: round.round_index,
        answers,
        notes,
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

/// 应用自定义输入框或底部补充说明编辑快捷键（光标移动、词删、行删、撤销/重做、选区等）。
pub fn apply_edit_key(state: &mut AppState, key: crate::app::actions::OverlayKey) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() || pane.lx.preview.active_tab != PreviewTab::Grill {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if !round.is_pending() || round.collapsed {
        return false;
    }
    match round.focus {
        GrillFocusTarget::Question(idx) => {
            let preset_len = match &round.payload {
                PreviewPayload::GrillMe(g) => g.questions.get(idx).map_or(0, |q| q.options.len()),
            };
            let custom_slot = QuestionDraft::custom_slot(preset_len);
            let Some(draft) = round.drafts.get_mut(idx) else {
                return false;
            };
            if matches!(key, crate::app::actions::OverlayKey::Char(_))
                && draft.input.text().chars().count() >= MAX_ANSWER_CHARS
            {
                return false;
            }
            let before = draft.input.text().to_string();
            let changed = draft.input.apply_edit_key(key);
            if !changed {
                return false;
            }
            if draft.input.text() != before {
                draft.selected_option = custom_slot;
                draft.accepted_recommended = false;
                draft.chosen_option = None;
            } else if draft.chosen_option.is_none() {
                draft.selected_option = custom_slot;
            }
            true
        }
        GrillFocusTarget::Notes => {
            if matches!(key, crate::app::actions::OverlayKey::Char(_))
                && round.notes_input.text().chars().count() >= MAX_ANSWER_CHARS
            {
                return false;
            }
            round.notes_input.apply_edit_key(key)
        }
    }
}

/// 在多行自定义输入框或补充说明框内按 `\n` 逻辑行上下移动光标（保持当前行字符列偏移）。
pub fn move_cursor_vertical(state: &mut AppState, delta: isize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() || pane.lx.preview.active_tab != PreviewTab::Grill {
        return false;
    }
    let Some(round) = pane.lx.preview.active_pending_mut() else {
        return false;
    };
    if round.collapsed {
        return false;
    }
    let input = match round.focus {
        GrillFocusTarget::Question(q_idx) => {
            let Some(draft) = round.drafts.get_mut(q_idx) else {
                return false;
            };
            &mut draft.input
        }
        GrillFocusTarget::Notes => &mut round.notes_input,
    };
    let text = input.text();
    let cursor = input.cursor().min(text.len());
    // 收集各逻辑行的字节范围 [start, end)（不含末尾 '\n'）。
    let mut lines: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            lines.push((start, idx));
            start = idx + 1;
        }
    }
    lines.push((start, text.len()));
    let cur_line = lines
        .iter()
        .position(|&(s, e)| cursor >= s && cursor <= e)
        .unwrap_or(lines.len().saturating_sub(1));
    let target_line = if delta < 0 {
        cur_line.checked_sub(delta.unsigned_abs())
    } else {
        let next = cur_line.saturating_add(delta as usize);
        (next < lines.len()).then_some(next)
    };
    let Some(target_idx) = target_line else {
        return false;
    };
    let (cur_start, _) = lines[cur_line];
    let col_chars = text[cur_start..cursor].chars().count();
    let (dst_start, dst_end) = lines[target_idx];
    let dst_slice = &text[dst_start..dst_end];
    let new_cursor = dst_slice
        .char_indices()
        .nth(col_chars)
        .map(|(off, _)| dst_start + off)
        .unwrap_or(dst_end);
    input.set_cursor(new_cursor);
    true
}

/// 在当前聚焦输入框中插入换行符（`Enter`）。
pub fn insert_newline(state: &mut AppState) -> bool {
    insert_char(state, '\n')
}

/// 从 `preview` 工具卡或 `Preview report` 跳转：展开右侧面板、切到 `Preview` Tab，
/// 并展开定位到对应 `round_index` / `call_id`（未加载时暂存待展开目标，加载回填后自动展开）。
pub fn open_round_in_panel(
    state: &mut AppState,
    pane: crate::tiling::PaneId,
    round_index: Option<u32>,
    call_id: Option<&str>,
) -> bool {
    // 嵌套 `lxc` 运行在终端 PTY 内没有右侧面板：通过 `OSC 777;lx-open-preview` 通知外层 `lx-tui` 展开并定位对应轮次。
    if state.standalone_lx && state.nested_in_tui {
        state.pending_open_preview_osc = Some((round_index, call_id.map(str::to_string)));
        return true;
    }
    state.prompt_collapsed = false;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.preview.pending_open_round = round_index;
        target.lx.preview.pending_open_call_id = call_id.map(str::to_string);
    }
    crate::app::update::select_right_tab(state, crate::app::state::RightTab::Preview);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        let _ = target.lx.preview.open_round_target(round_index, call_id);
    }
    true
}

/// 滚轮滚动当前激活 Preview 子 Tab 的内容区（严格钳制在 `0..=max_scroll`，避免底部过滚后上滚迟滞）。
pub fn scroll_preview(state: &mut AppState, delta: isize, max_scroll: usize) -> bool {
    let Some(pane) = state.active_pane_mut() else {
        return false;
    };
    if !pane.is_lx_host() {
        return false;
    }
    let active_tab = pane.lx.preview.active_tab;
    let slot = pane.lx.preview.scroll_mut_for(active_tab);
    let prev = *slot;
    let clamped_prev = prev.min(max_scroll);
    let next = if delta < 0 {
        clamped_prev.saturating_sub(delta.unsigned_abs())
    } else {
        clamped_prev.saturating_add(delta as usize).min(max_scroll)
    };
    if next == prev {
        return false;
    }
    *slot = next;
    true
}

#[cfg(test)]
mod tests;
