//! `Lx` 输入框的文本编辑、光标移动与撤销/重做（含折叠粘贴 token 的原子边界处理）。

use crate::app::paste::{
    clamp_cursor, folded_tokens, mask_pasted_text, next_pasted_boundary, prev_pasted_boundary,
    snap_pasted_range, token_ending_at, token_starting_at,
};
use crate::app::prompt::{list, text};

use super::folded::{clamp_line_end, clamp_line_start};
use super::{LX_HISTORY_LIMIT, Lx, LxEntry, LxInputMode, LxSnapshot, shell};

impl Lx {
    /// 记录一次编辑前的快照，并清空重做栈。
    pub(super) fn snapshot(&mut self) {
        self.text_selection = None;
        self.preview_selection = None;
        self.preview_drag = None;
        if self.undo.len() == LX_HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.undo.push(LxSnapshot {
            text: self.input.clone(),
            cursor: self.cursor,
            mode: self.input_mode,
            spans: self.spans.clone(),
        });
        self.redo.clear();
        self.touch();
    }

    /// 原地替换输入缓冲区字节区间并同步维护追踪高亮区间偏移。
    pub(super) fn splice_input(&mut self, range: std::ops::Range<usize>, insert: &str) {
        self.input.replace_range(range.clone(), insert);
        self.spans
            .apply_edit(range.start, range.end, insert, &self.input);
    }

    /// 原地替换输入缓冲区但不延伸前邻追踪区间右边界（供紧邻粘贴新路径使用）。
    pub(super) fn splice_input_no_extend(&mut self, range: std::ops::Range<usize>, insert: &str) {
        self.input.replace_range(range.clone(), insert);
        self.spans
            .apply_edit_without_right_extend(range.start, range.end, insert, &self.input);
    }

    /// 消费斜杠命令时的无撤销整框清空（仅用于 `/exit` / `/rewind` 命令消费）。
    pub(crate) fn clear_for_command(&mut self) {
        self.input.clear();
        self.spans.clear();
        self.cursor = 0;
        self.slash = None;
    }

    /// 消费斜杠命令时的无撤销局部删除（并同步更新追踪高亮区间偏移）。
    pub(crate) fn remove_range_for_command(&mut self, range: std::ops::Range<usize>) {
        if range.start <= range.end
            && range.end <= self.input.len()
            && self.input.is_char_boundary(range.start)
            && self.input.is_char_boundary(range.end)
        {
            self.cursor = range.start;
            self.splice_input(range, "");
        }
        self.slash = None;
    }

    /// 在光标处插入一个字符（有选区时替换选区）。
    pub fn insert_char(&mut self, ch: char) {
        self.refer_suppressed = false;
        let selection = self
            .text_selection_range()
            .map(|(s, e)| snap_pasted_range(&self.input, s..e));
        self.snapshot();
        let mut buf = [0_u8; 4];
        let ch_str = ch.encode_utf8(&mut buf);
        let range = match selection {
            Some(range) => range,
            None => {
                let pos = clamp_cursor(&self.input, self.cursor);
                pos..pos
            }
        };
        let start = range.start;
        self.splice_input(range, ch_str);
        self.cursor = start + ch_str.len();
        self.adopt_shell_prefix();
        self.refresh_panel();
    }

    /// 在光标处插入一段文本；净化规则同 prompt 编辑器（换行归一、Tab 展开、丢弃控制字符）。
    ///
    /// 整段粘贴作为一步撤销。粘贴不是“正在输入”：不刷新 md 块面板，避免粘贴文本
    /// 尾部的触发标记紧接着弹出面板、被下一次 Enter 误采纳（对齐 prompt 的粘贴语义）。
    pub fn insert_str(&mut self, text: &str) {
        let sanitized = text::sanitize(text);
        if sanitized.is_empty() {
            return;
        }
        let selection = self
            .text_selection_range()
            .map(|(s, e)| snap_pasted_range(&self.input, s..e));
        self.snapshot();
        let range = match selection {
            Some(range) => range,
            None => {
                let pos = clamp_cursor(&self.input, self.cursor);
                pos..pos
            }
        };
        let start = range.start;
        self.splice_input(range, &sanitized);
        self.cursor = start + sanitized.len();
        self.adopt_shell_prefix();
        if self.input_mode == LxInputMode::Chat {
            self.panel = None;
            self.mention.suppress();
        }
        self.scroll_cursor_into_view();
    }

    /// 在光标处换行；列表项自动续写标记（对齐 prompt 编辑器）。
    pub fn newline(&mut self) {
        // 有选区时先替换整段选区，再插入换行（一步撤销）。
        if let Some((start, end)) = self.text_selection_range() {
            let range = snap_pasted_range(&self.input, start..end);
            self.snapshot();
            let start = range.start;
            self.splice_input(range, "\n");
            self.cursor = start + 1;
            if self.plain || self.input_mode == LxInputMode::Shell {
                self.scroll_cursor_into_view();
            } else {
                self.refresh_panel();
            }
            return;
        }
        self.cursor = clamp_cursor(&self.input, self.cursor);
        // 纯文本缓冲：换行就是换行，不续写列表标记、不刷新面板。
        if self.plain {
            self.snapshot();
            let pos = self.cursor;
            self.splice_input(pos..pos, "\n");
            self.cursor = pos + 1;
            self.scroll_cursor_into_view();
            return;
        }
        if self.input_mode == LxInputMode::Shell {
            self.snapshot();
            let pos = self.cursor;
            self.splice_input(pos..pos, "\n");
            self.cursor = pos + 1;
            self.scroll_cursor_into_view();
            return;
        }
        let masked = mask_pasted_text(&self.input);
        let cont = (!list::in_fence(&masked, self.cursor))
            .then(|| list::list_continuation(&masked, self.cursor))
            .flatten();
        drop(masked);
        if let Some(edit) = cont {
            self.snapshot();
            self.splice_input(edit.range, &edit.replacement);
            self.cursor = edit.cursor;
            self.refresh_panel();
            return;
        }
        self.snapshot();
        let pos = self.cursor;
        self.splice_input(pos..pos, "\n");
        self.cursor = pos + 1;
        self.refresh_panel();
    }

    /// 删除光标前一个字符（遇到折叠 token 时整块原子删除）。
    pub fn backspace(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        if self.input_mode == LxInputMode::Shell && self.cursor == 0 {
            self.snapshot();
            self.input_mode = LxInputMode::Chat;
            self.refresh_panel();
            return;
        }
        if self.cursor == 0 {
            return;
        }
        if let Some(tok) = token_ending_at(&self.input, self.cursor) {
            self.snapshot();
            self.cursor = tok.range.start;
            self.splice_input(tok.range, "");
            self.refresh_panel();
            return;
        }
        if !self.mention.is_open()
            && self.refer.is_none()
            && let Some(range) = self
                .spans
                .deletion_range(&self.input, self.cursor)
                .or_else(|| crate::app::markdown::mention_deletion_range(&self.input, self.cursor))
                .or_else(|| {
                    crate::app::markdown::reference_deletion_range(&self.input, self.cursor)
                })
                .or_else(|| {
                    crate::app::markdown::short_ref_deletion_range(&self.input, self.cursor)
                })
        {
            self.snapshot();
            self.cursor = range.start;
            self.splice_input(range, "");
            self.refresh_panel();
            return;
        }
        if !self.plain
            && !self.shell_mode()
            && let Some(edit) = list::feishu_list_backspace(&self.input, self.cursor)
        {
            self.apply_list_edit(edit);
            return;
        }
        if let Some(prev) = self.input[..self.cursor].chars().next_back() {
            self.snapshot();
            let end = self.cursor;
            self.cursor -= prev.len_utf8();
            self.splice_input(self.cursor..end, "");
            self.refresh_panel();
        }
    }

    /// 当前行处于列表项且非纯文本/Shell/围栏代码块时，执行类飞书列表缩进（+2 空格并重排连续有序列表）。
    pub fn indent_list(&mut self) -> bool {
        if self.plain || self.shell_mode() {
            return false;
        }
        self.cursor = clamp_cursor(&self.input, self.cursor);
        let Some(edit) = list::feishu_list_indent(&self.input, self.cursor) else {
            return false;
        };
        self.apply_list_edit(edit);
        true
    }

    /// 当前行处于缩进列表项且非纯文本/Shell/围栏代码块时，执行类飞书列表反缩进（-2 空格并重排连续有序列表）。
    pub fn outdent_list(&mut self) -> bool {
        if self.plain || self.shell_mode() {
            return false;
        }
        self.cursor = clamp_cursor(&self.input, self.cursor);
        let Some(edit) = list::feishu_list_outdent(&self.input, self.cursor) else {
            return false;
        };
        self.apply_list_edit(edit);
        true
    }

    /// 原子应用单个列表编辑并同步 `TrackedSpans`、光标与面板状态。
    fn apply_list_edit(&mut self, edit: list::ListEdit) {
        self.snapshot();
        list::apply_edit_with_spans(&mut self.input, &mut self.spans, &edit);
        self.cursor = edit.cursor.min(self.input.len());
        self.refresh_panel();
        self.panel = None;
    }

    /// 删除光标处字符（遇到折叠 token 时整块原子删除）。
    pub fn delete(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        if self.cursor >= self.input.len() {
            return;
        }
        if let Some(tok) = token_starting_at(&self.input, self.cursor) {
            self.snapshot();
            self.cursor = tok.range.start;
            self.splice_input(tok.range, "");
            self.refresh_panel();
            return;
        }
        if let Some(next) = self.input[self.cursor..].chars().next() {
            self.snapshot();
            self.splice_input(self.cursor..self.cursor + next.len_utf8(), "");
            self.refresh_panel();
        }
    }

    /// 光标左移一个字符（遇到折叠 token 时整块跨过）；有选区时折叠到选区开头。
    pub fn move_left(&mut self) {
        self.refer_suppressed = false;
        if let Some((start, _)) = self.text_selection_range() {
            self.cursor = clamp_cursor(&self.input, start);
            self.refresh_panel_moved();
            return;
        }
        let next = prev_pasted_boundary(&self.input, self.cursor);
        if next != self.cursor {
            self.cursor = next;
            self.refresh_panel_moved();
        }
    }

    /// 光标右移一个字符（遇到折叠 token 时整块跨过）；有选区时折叠到选区结尾。
    pub fn move_right(&mut self) {
        self.refer_suppressed = false;
        if let Some((_, end)) = self.text_selection_range() {
            self.cursor = clamp_cursor(&self.input, end);
            self.refresh_panel_moved();
            return;
        }
        let next = next_pasted_boundary(&self.input, self.cursor);
        if next != self.cursor {
            self.cursor = next;
            self.refresh_panel_moved();
        }
    }

    /// 光标移到当前视觉行行首。
    pub fn home(&mut self) {
        self.refer_suppressed = false;
        let rows = self.visual_rows();
        let proj = self.projection();
        let (index, _) = self.cursor_visual_in(&rows);
        self.cursor = proj.display_to_raw_directed(rows[index].start, false);
        self.refresh_panel_moved();
    }

    /// 光标移到当前视觉行行尾。
    pub fn end(&mut self) {
        self.refer_suppressed = false;
        let rows = self.visual_rows();
        let proj = self.projection();
        let (index, _) = self.cursor_visual_in(&rows);
        self.cursor = proj.display_to_raw_directed(rows[index].end, true);
        self.refresh_panel_moved();
    }

    /// 光标上移一个视觉行（保持显示列，越界钳到行尾；展开芯片内部行跳到芯片起点）。
    pub fn move_up(&mut self) {
        self.refer_suppressed = false;
        let rows = self.visual_rows();
        let proj = self.projection();
        let (index, col) = self.cursor_visual_in(&rows);
        if index == 0 {
            self.cursor = proj.display_to_raw_directed(rows[0].start, false);
        } else {
            let target_idx = index - 1;
            let target = rows[target_idx];
            let target_col = col.saturating_sub(usize::from(target.hang));
            let mut disp = target.start
                + text::offset_at_col(&proj.text()[target.start..target.end], target_col);
            let continues = rows
                .get(target_idx + 1)
                .is_some_and(|next| next.start == target.end);
            if continues && disp >= target.end && target.start < target.end {
                disp = text::prev_boundary(proj.text(), target.end).max(target.start);
            }
            self.cursor = proj.display_to_raw_directed(disp, false);
        }
        self.refresh_panel_moved();
    }

    /// 光标下移一个视觉行（保持显示列，越界钳到行尾；展开芯片内部行跳到芯片终点）。
    pub fn move_down(&mut self) {
        self.refer_suppressed = false;
        let rows = self.visual_rows();
        let proj = self.projection();
        let (index, col) = self.cursor_visual_in(&rows);
        if index + 1 >= rows.len() {
            self.cursor = proj.display_to_raw_directed(rows[rows.len() - 1].end, true);
        } else {
            let target_idx = index + 1;
            let target = rows[target_idx];
            let target_col = col.saturating_sub(usize::from(target.hang));
            let mut disp = target.start
                + text::offset_at_col(&proj.text()[target.start..target.end], target_col);
            let continues = rows
                .get(target_idx + 1)
                .is_some_and(|next| next.start == target.end);
            if continues && disp >= target.end && target.start < target.end {
                disp = text::prev_boundary(proj.text(), target.end).max(target.start);
            }
            self.cursor = proj.display_to_raw_directed(disp, true);
        }
        self.refresh_panel_moved();
    }

    /// 光标左移一个词；有选区时折叠到选区开头。
    pub fn word_left(&mut self) {
        self.refer_suppressed = false;
        if let Some((start, _)) = self.text_selection_range() {
            self.cursor = clamp_cursor(&self.input, start);
            self.refresh_panel_moved();
            return;
        }
        let target = text::word_start_before(&self.input, self.cursor);
        self.cursor = clamp_cursor(&self.input, target);
        self.refresh_panel_moved();
    }

    /// 光标右移一个词；有选区时折叠到选区结尾。
    pub fn word_right(&mut self) {
        self.refer_suppressed = false;
        if let Some((_, end)) = self.text_selection_range() {
            self.cursor = clamp_cursor(&self.input, end);
            self.refresh_panel_moved();
            return;
        }
        let mut target = text::word_end_after(&self.input, self.cursor);
        for tok in folded_tokens(&self.input) {
            if tok.range.start < target && target < tok.range.end {
                target = tok.range.end;
                break;
            }
        }
        self.cursor = target;
        self.refresh_panel_moved();
    }

    /// 删除光标到逻辑行首；光标已在行首时删除前一个换行（与上一行合并）。
    pub fn delete_to_line_start(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let start = clamp_line_start(&self.input, self.cursor);
        self.snapshot();
        if start < self.cursor {
            let range = snap_pasted_range(&self.input, start..self.cursor);
            self.cursor = range.start;
            self.splice_input(range, "");
        } else {
            let previous = prev_pasted_boundary(&self.input, self.cursor);
            let range = snap_pasted_range(&self.input, previous..self.cursor);
            self.cursor = range.start;
            self.splice_input(range, "");
        }
        self.refresh_panel();
    }

    /// 删除光标到逻辑行尾。
    pub fn delete_to_line_end(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        let end = clamp_line_end(&self.input, self.cursor);
        if self.cursor < end {
            let range = snap_pasted_range(&self.input, self.cursor..end);
            self.snapshot();
            self.cursor = range.start;
            self.splice_input(range, "");
            self.refresh_panel();
        }
    }

    /// 向前删除一个词。
    pub fn delete_word_backward(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        let start = text::word_start_before(&self.input, self.cursor);
        if start < self.cursor {
            let range = snap_pasted_range(&self.input, start..self.cursor);
            self.snapshot();
            self.cursor = range.start;
            self.splice_input(range, "");
            self.refresh_panel();
        }
    }

    /// 向后删除一个词（光标保持在删除起点，readline M-d 语义）。
    pub fn delete_word_forward(&mut self) {
        self.refer_suppressed = false;
        if self.delete_selected() {
            return;
        }
        let end = text::word_end_after(&self.input, self.cursor);
        if self.cursor < end {
            let range = snap_pasted_range(&self.input, self.cursor..end);
            self.snapshot();
            self.cursor = range.start;
            self.splice_input(range, "");
            self.refresh_panel();
        }
    }

    /// 清空输入框内容；空 Shell 模式也可借此退出。
    pub fn clear(&mut self) {
        self.refer_suppressed = false;
        self.text_paste = None;
        self.clear_expanded_pastes();
        if self.input.is_empty() && self.input_mode == LxInputMode::Chat {
            self.spans.clear();
            return;
        }
        self.snapshot();
        self.input.clear();
        self.spans.clear();
        self.cursor = 0;
        self.input_mode = LxInputMode::Chat;
        self.refresh_panel();
    }

    /// 撤销一步（恢复正文、光标与模式；修订号继续前进）。
    pub fn undo(&mut self) {
        if self.paste_panel().is_some() || self.text_paste_panel().is_some() {
            return;
        }
        self.refer_suppressed = false;
        if let Some(snapshot) = self.undo.pop() {
            let current = LxSnapshot {
                text: std::mem::replace(&mut self.input, snapshot.text),
                cursor: self.cursor,
                mode: self.input_mode,
                spans: std::mem::replace(&mut self.spans, snapshot.spans),
            };
            self.redo.push(current);
            self.cursor = snapshot.cursor.min(self.input.len());
            self.input_mode = snapshot.mode;
            self.clear_expanded_pastes();
            self.touch();
            self.refresh_panel();
        }
    }

    /// 重做一步（恢复正文、光标与模式；修订号继续前进）。
    pub fn redo(&mut self) {
        if self.paste_panel().is_some() || self.text_paste_panel().is_some() {
            return;
        }
        self.refer_suppressed = false;
        if let Some(snapshot) = self.redo.pop() {
            let current = LxSnapshot {
                text: std::mem::replace(&mut self.input, snapshot.text),
                cursor: self.cursor,
                mode: self.input_mode,
                spans: std::mem::replace(&mut self.spans, snapshot.spans),
            };
            self.undo.push(current);
            self.cursor = snapshot.cursor.min(self.input.len());
            self.input_mode = snapshot.mode;
            self.clear_expanded_pastes();
            self.touch();
            self.refresh_panel();
        }
    }

    /// 一次性替换输入正文（撤销回填复用）：只压一次本地编辑撤销、光标置末尾，
    /// 并关闭块面板、提及与粘贴面板。
    pub fn replace_input(&mut self, text: &str) {
        self.snapshot();
        let (mode, body) = self.resolve_input_mode(text);
        self.input = body;
        self.spans.clear();
        self.input_mode = mode;
        self.cursor = self.input.len();
        self.text_selection = None;
        self.panel = None;
        self.paste = None;
        self.text_paste = None;
        self.clear_expanded_pastes();
        self.mention.suppress();
        self.end_history_browse();
        self.scroll_cursor_into_view();
        self.refresh_panel();
    }

    /// 一次性替换输入正文并尽可能保留冻结的受保护 `TrackedSpans`（快速撤回草稿回填复用）。
    pub fn replace_input_with_spans(
        &mut self,
        text: &str,
        spans: &crate::app::markdown::TrackedSpans,
    ) {
        self.replace_input(text);
        if self.input == text && !spans.is_empty() {
            self.spans = spans.clone();
            self.refresh_panel();
        }
    }

    /// 仅支持本地命令的主聊天输入框按首部 `!`/`！` 解析模式；`plain`/`no_shell`/`AiWeb`/`Automation` 保留原文。
    pub(super) fn resolve_input_mode(&self, text: &str) -> (LxInputMode, String) {
        if !self.plain
            && !self.no_shell
            && !matches!(self.entry, LxEntry::AiWeb | LxEntry::Automation)
        {
            shell::split_mode(text)
        } else {
            (LxInputMode::Chat, text.to_string())
        }
    }

    /// 把历史条目写回输入框：吸收首部 `!`/`！` 恢复模式，平移并恢复 `TrackedSpans`，压一次撤销快照、光标置末尾。
    pub(super) fn apply_history_entry(&mut self, entry: &crate::app::state::PromptHistoryEntry) {
        self.text_paste = None;
        self.clear_expanded_pastes();
        let (mode, body) = self.resolve_input_mode(&entry.text);
        let prefix_len = entry.text.len().saturating_sub(body.len());
        let mut restored_spans = crate::app::markdown::TrackedSpans::default();
        for span in entry.spans.as_slice() {
            if span.range.start >= prefix_len {
                let start = span.range.start - prefix_len;
                let end = span.range.end.saturating_sub(prefix_len);
                if end <= body.len() {
                    restored_spans.insert(start..end, span.kind, &body);
                }
            }
        }
        if self.input == body && self.input_mode == mode && self.spans == restored_spans {
            self.cursor = self.input.len();
            self.text_selection = None;
            self.scroll_cursor_into_view();
            return;
        }
        self.snapshot();
        self.input = body;
        self.spans = restored_spans;
        self.input_mode = mode;
        self.cursor = self.input.len();
        self.text_selection = None;
        self.scroll_cursor_into_view();
        self.refresh_panel();
    }
}

#[cfg(test)]
mod tests;
