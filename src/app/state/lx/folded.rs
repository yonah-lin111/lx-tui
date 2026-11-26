//! `Lx` 输入框的长文本折叠粘贴集成：面板状态、显示投影、展开文本解码与预览选区。

use crate::app::paste::{
    ChipHit, FoldedKind, MAX_FOLDED_BYTES, PasteAnchor, Projection, SegmentKind, TextPasteAction,
    TextPastePanel, clamp_cursor, encode_pasted_kind, encode_report, expand_pasted_text,
    folded_tokens, mask_pasted_text, snap_pasted_range,
};
use crate::app::prompt::{list, text, wrap};
use crate::app::selection::SelectionUnit;

use super::{Lx, LxInputMode, LxRow, LxTextPaste};

impl Lx {
    /// 当前长文本粘贴面板；未打开时为 `None`。
    pub fn text_paste_panel(&self) -> Option<&TextPastePanel> {
        self.text_paste.as_ref().map(|paste| &paste.panel)
    }

    /// 发起长文本粘贴提案；不修改缓冲区。
    ///
    /// 仅在非 plain 的 Chat 模式、且光标不在代码围栏内时生效。
    pub fn begin_text_paste(&mut self, content: String, full_text: String) -> bool {
        self.begin_text_paste_with_custom(content, full_text, &[])
    }

    /// 发起长文本粘贴提案（附带用户自定义折叠项列表）；不修改缓冲区。
    pub fn begin_text_paste_with_custom(
        &mut self,
        content: String,
        full_text: String,
        custom_names: &[String],
    ) -> bool {
        if self.plain || self.input_mode == LxInputMode::Shell {
            return false;
        }
        let anchor = PasteAnchor {
            selection: self.text_selection_range(),
            cursor: self.cursor,
        };
        let (start, _) = anchor.range();
        if list::in_fence(&mask_pasted_text(&self.input), start.min(self.input.len())) {
            return false;
        }
        self.paste_cancel();
        self.clear_preview_selection();
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        let panel = TextPastePanel::new(content, full_text, anchor, custom_names);
        self.text_paste = Some(LxTextPaste { panel });
        true
    }

    /// 键盘移动长文本粘贴面板高亮；返回是否消费。
    pub fn text_paste_move(&mut self, delta: isize) -> bool {
        self.text_paste
            .as_mut()
            .is_some_and(|paste| paste.panel.move_active(delta))
    }

    /// 鼠标悬停长文本粘贴面板条目；返回高亮是否变化。
    pub fn text_paste_set_active(&mut self, index: usize) -> bool {
        self.text_paste
            .as_mut()
            .is_some_and(|paste| paste.panel.set_active(index))
    }

    /// 滚轮滚动长文本粘贴面板视口：从 `base` 起偏移、越界钳制不循环；高亮不动。
    pub fn text_paste_scroll(&mut self, delta: isize, base: usize, visible: usize) -> bool {
        self.text_paste
            .as_mut()
            .is_some_and(|paste| paste.panel.scroll(delta, base, visible))
    }

    /// 确认文本粘贴面板：折叠类（`Text` / `Code` / `Log`）插入对应折叠 token（补空格），`Raw` 插入原文；一步撤销。
    pub fn text_paste_confirm(&mut self, action: TextPasteAction) -> bool {
        let Some(paste) = self.text_paste.as_ref() else {
            return false;
        };
        if !paste.panel.enabled(&action) {
            return false;
        }
        let panel = paste.panel.clone();
        self.text_paste = None;
        let (start, end) = panel.anchor.range();
        let range = snap_pasted_range(&self.input, start..end.min(self.input.len()));
        let overwritten: Vec<(u64, usize)> = if range.start < range.end {
            let tokens = folded_tokens(&self.input);
            tokens
                .iter()
                .enumerate()
                .filter(|(_, tok)| tok.range.start >= range.start && tok.range.end <= range.end)
                .map(|(idx, tok)| {
                    let occ = tokens[..idx].iter().filter(|t| t.id == tok.id).count();
                    (tok.id, occ)
                })
                .collect()
        } else {
            Vec::new()
        };
        let (insertion, new_token_shift) = match action.folded_kind() {
            Some(kind) => {
                let token = encode_pasted_kind(kind.clone(), &panel.content);
                let shift = folded_tokens(&token).first().map(|tok| {
                    let occ = folded_tokens(&self.input)
                        .iter()
                        .filter(|existing| {
                            existing.range.end <= range.start && existing.id == tok.id
                        })
                        .count();
                    (tok.id, occ)
                });
                (self.paste_insertion_at(range.start, &[token]), shift)
            }
            None => {
                let indent = wrap::paste_continuation_indent(&self.input, range.start);
                (wrap::indent_pasted_lines(&panel.full_text, indent), None)
            }
        };
        self.snapshot();
        self.input.replace_range(range.clone(), &insertion);
        for (id, occ) in overwritten.into_iter().rev() {
            self.expanded_pastes.remove_and_shift(id, occ);
        }
        if let Some((id, occurrence)) = new_token_shift {
            self.expanded_pastes.insert_and_shift(id, occurrence);
        }
        self.cursor = range.start + insertion.len();
        self.adopt_shell_prefix();
        if self.input_mode == LxInputMode::Chat {
            self.panel = None;
            self.refer = None;
            self.refer_suppressed = true;
            self.mention.suppress();
        }
        self.scroll_cursor_into_view();
        true
    }

    /// 取消长文本粘贴面板（不修改缓冲区）；原先打开时返回 `true`。
    pub fn text_paste_cancel(&mut self) -> bool {
        self.text_paste.take().is_some()
    }

    /// 插入/替换报告芯片：同源原位替换，否则插到顶部并与原草稿空一行。
    ///
    /// 报告芯片是用户可见草稿的一部分：写入即记一次撤销快照，光标按插入/替换
    /// 长度平移（落在被替换块内时夹到块起点）。
    pub(crate) fn insert_report_chip(
        &mut self,
        kind: FoldedKind,
        source: &str,
        body: &str,
    ) -> bool {
        if body.trim().is_empty() {
            return false;
        }
        // 报告正文常含命令/代码块：Shell 模式下按 Enter 会把它当命令执行。
        // 与 `begin_text_paste` 一致，拒绝程序化写入，保留检查点等待用户切回 Chat。
        if self.plain || self.input_mode == LxInputMode::Shell {
            return false;
        }
        // 程序化改写 buffer 后，依赖旧字节偏移的浮层必须失效：
        // 旧 `@` 区间继续替换会把芯片开标签/正文切坏。
        self.panel = None;
        self.slash = None;
        self.refer = None;
        self.mention.suppress();
        let token = encode_report(kind.clone(), source, body);
        let existing = folded_tokens(&self.input)
            .into_iter()
            .find(|tok| tok.kind == kind && tok.source.as_deref() == Some(source));
        self.snapshot();
        if let Some(hit) = existing {
            let old_cursor = self.cursor;
            let old_len = hit.range.len();
            self.input.replace_range(hit.range.clone(), &token);
            self.cursor = if old_cursor <= hit.range.start {
                old_cursor
            } else if old_cursor >= hit.range.end {
                old_cursor
                    .saturating_add(token.len())
                    .saturating_sub(old_len)
            } else {
                hit.range.start
            };
        } else {
            let prefix = format!("{token}\n\n");
            self.cursor = self.cursor.saturating_add(prefix.len());
            self.input.insert_str(0, &prefix);
        }
        self.touch();
        self.scroll_cursor_into_view();
        true
    }

    /// 切会话：报告芯片属于原会话，不能随草稿带进新会话。
    ///
    /// 撤销栈一并清空：旧会话的报告不应通过 Undo 重新出现在新会话输入框里。
    pub(crate) fn strip_report_chips(&mut self) -> bool {
        let ranges: Vec<std::ops::Range<usize>> = folded_tokens(&self.input)
            .into_iter()
            .filter(|token| {
                matches!(
                    token.kind,
                    FoldedKind::SubagentReport | FoldedKind::BtwReport
                )
            })
            .map(|token| token.range.clone())
            .collect();
        if ranges.is_empty() {
            return false;
        }
        let mut shift = 0usize;
        for range in ranges.into_iter().rev() {
            if range.end <= self.cursor {
                shift = shift.saturating_add(range.len());
            }
            self.input.replace_range(range, "");
        }
        self.cursor = self.cursor.saturating_sub(shift).min(self.input.len());
        // 芯片插入时固定带了两个换行，去掉后同步清掉顶部空行。
        let leading = self.input.len() - self.input.trim_start_matches('\n').len();
        if leading > 0 {
            self.input.drain(..leading);
            self.cursor = self.cursor.saturating_sub(leading);
        }
        self.undo.clear();
        self.redo.clear();
        self.touch();
        true
    }

    /// 当前输入的折叠/展开显示投影。
    pub fn projection(&self) -> Projection<'_> {
        Projection::new(&self.input, &self.expanded_pastes)
    }

    /// 是否有任何已展开的折叠芯片。
    pub fn has_expanded_pastes(&self) -> bool {
        !self.expanded_pastes.is_empty()
    }

    /// 切换指定身份折叠芯片的展开状态；不写缓冲区、不记撤销。
    pub fn toggle_paste(&mut self, id: u64, occurrence: usize) -> bool {
        self.preview_selection = None;
        self.preview_drag = None;
        let expanded = self.expanded_pastes.toggle(id, occurrence);
        self.scroll = self.scroll.min(self.max_scroll());
        expanded
    }

    /// 清空全部折叠芯片的展开状态与预览选区；原先有展开项或预览选区时返回 `true`。
    pub fn clear_expanded_pastes(&mut self) -> bool {
        let had_sel = self.clear_preview_selection();
        let had_exp = self.expanded_pastes.clear();
        if had_exp {
            self.scroll = self.scroll.min(self.max_scroll());
        }
        had_sel || had_exp
    }

    /// 发送/排队/标题/历史使用的展开文本：将所有折叠 token 解码替换为原始正文。
    pub fn expanded_input(&self) -> String {
        expand_pasted_text(&self.input)
    }

    /// 展开区预览选区（已按起止排序的非空投影文本字节范围）。
    pub fn preview_selection(&self) -> Option<(usize, usize)> {
        self.preview_selection
            .and_then(|(a, b)| (a != b).then_some((a.min(b), a.max(b))))
    }

    /// 直接设置展开区预览选区。
    pub fn set_preview_selection(&mut self, range: Option<(usize, usize)>) {
        self.preview_selection = range;
    }

    /// 清空展开区预览选区与拖拽状态；原先存在非空预览选区时返回 `true`。
    pub fn clear_preview_selection(&mut self) -> bool {
        let had = self.preview_selection().is_some();
        self.preview_selection = None;
        self.preview_drag = None;
        had
    }

    /// 当前是否正在拖拽展开区预览选区。
    pub fn is_preview_dragging(&self) -> bool {
        self.preview_drag.is_some()
    }

    /// 按内容宽度软换行得到的视觉行（基于折叠/展开投影文本）。
    pub fn visual_rows(&self) -> Vec<LxRow> {
        let width = usize::from(self.width.max(1));
        let proj = self.projection();
        let proj_text = proj.text();
        let rich_wrap = !self.plain && self.input_mode != LxInputMode::Shell;
        let mut rows = Vec::new();
        let mut line_start = 0;
        if !rich_wrap {
            for segment in proj_text.split('\n') {
                let line_end = line_start + segment.len();
                let mut row_start = line_start;
                let mut col = 0;
                for (offset, ch) in segment.char_indices() {
                    let absolute = line_start + offset;
                    let cell = text::char_width(ch);
                    if col > 0 && col + cell > width {
                        rows.push(LxRow {
                            start: row_start,
                            end: absolute,
                            hang: 0,
                        });
                        row_start = absolute;
                        col = 0;
                    }
                    col += cell;
                }
                rows.push(LxRow {
                    start: row_start,
                    end: line_end,
                    hang: 0,
                });
                line_start = line_end + 1;
            }
            return rows;
        }
        let masked = mask_pasted_text(&self.input);
        let fences = wrap::fence_lines(&masked);
        let mut active_chip_indent: Option<(usize, u16)> = None;
        for segment in proj_text.split('\n') {
            let line_end = line_start + segment.len();
            let raw_line = proj.raw_line_of_display(line_start);
            let in_fence = fences.get(raw_line).copied().unwrap_or(false);
            let start_expanded_seg = proj
                .segment_at(line_start)
                .filter(|seg| matches!(seg.kind, SegmentKind::Chip { expanded: true, .. }));
            let is_expanded_continuation =
                start_expanded_seg.is_some_and(|seg| line_start > seg.display.start);
            let slices = if is_expanded_continuation {
                let seg_start = start_expanded_seg.map_or(0, |seg| seg.display.start);
                let seg_end = start_expanded_seg.map_or(0, |seg| seg.display.end);
                let indent = active_chip_indent
                    .filter(|&(owner, _)| owner == seg_start)
                    .map_or(0, |(_, indent)| indent);
                if line_end >= seg_end {
                    active_chip_indent = continuing_expanded_chip(&proj, line_start, line_end)
                        .map(|next_start| (next_start, indent));
                }
                wrap::wrap_indented_segment(line_start, segment, width, indent)
            } else {
                active_chip_indent = None;
                let in_expanded_chip = start_expanded_seg.is_some();
                let allow_list = !in_fence && !in_expanded_chip;
                let word_wrap = !in_fence && !in_expanded_chip;
                let mut meta = wrap::list_wrap_meta(segment, width, allow_list);
                let line_has_chip = proj.segments().iter().any(|seg| {
                    matches!(seg.kind, SegmentKind::Chip { .. })
                        && seg.display.start < line_end
                        && seg.display.end > line_start
                });
                if line_has_chip && meta.hang == 0 && !in_fence {
                    meta.hang = wrap::line_base_indent(segment, width, allow_list);
                }
                if !in_fence
                    && let Some(chip_start) = continuing_expanded_chip(&proj, line_start, line_end)
                {
                    let base = wrap::line_base_indent(segment, width, allow_list);
                    active_chip_indent = Some((chip_start, base));
                }
                wrap::wrap_segment(line_start, segment, width, meta, word_wrap)
            };
            for slice in slices {
                rows.push(LxRow {
                    start: slice.start,
                    end: slice.end,
                    hang: slice.hang,
                });
            }
            line_start = line_end + 1;
        }
        rows
    }

    /// 光标在视觉行中的索引与显示列（跨折行边界归入下一视觉行）。
    pub fn cursor_visual(&self) -> (usize, usize) {
        let rows = self.visual_rows();
        self.cursor_visual_in(&rows)
    }

    pub(super) fn cursor_visual_in(&self, rows: &[LxRow]) -> (usize, usize) {
        let proj = self.projection();
        let disp_cursor = proj.raw_to_display(self.cursor);
        let disp_text = proj.text();
        for (index, row) in rows.iter().enumerate() {
            if disp_cursor < row.start {
                return (index, usize::from(row.hang));
            }
            if disp_cursor < row.end {
                return (
                    index,
                    usize::from(row.hang) + text::display_width(&disp_text[row.start..disp_cursor]),
                );
            }
            if disp_cursor == row.end {
                let continues = rows
                    .get(index + 1)
                    .is_some_and(|next| next.start == row.end);
                if !continues {
                    return (
                        index,
                        usize::from(row.hang) + text::display_width(&disp_text[row.start..row.end]),
                    );
                }
            }
        }
        let index = rows.len().saturating_sub(1);
        rows.get(index).map_or((0, 0), |row| {
            (
                index,
                usize::from(row.hang) + text::display_width(&disp_text[row.start..row.end]),
            )
        })
    }

    /// 视觉行索引与内容列命中的折叠芯片（折叠或已展开）。
    pub fn paste_hit_at(&self, row: usize, col: u16) -> Option<ChipHit> {
        let rows = self.visual_rows();
        let visual = *rows.get(row)?;
        if col < visual.hang {
            return None;
        }
        let proj = self.projection();
        if !proj.has_tokens() {
            return None;
        }
        if visual.start == visual.end {
            return proj.chip_at(visual.start).filter(|hit| hit.expanded);
        }
        let rel_col = usize::from(col.saturating_sub(visual.hang));
        let slice = &proj.text()[visual.start..visual.end];
        if rel_col >= text::display_width(slice) {
            return None;
        }
        let disp_offset = visual.start + text::offset_at_col(slice, rel_col);
        proj.chip_at(disp_offset)
    }

    /// 视觉行索引与内容列 → 投影显示文本字节偏移（`after` 为真时取该单元格字符之后）。
    pub fn display_offset_at_cell(&self, row: usize, col: u16, after: bool) -> usize {
        let rows = self.visual_rows();
        if rows.is_empty() {
            return 0;
        }
        let proj = self.projection();
        let index = row.min(rows.len() - 1);
        let visual = rows[index];
        if col < visual.hang {
            return visual.start;
        }
        let col = col.saturating_sub(visual.hang);
        let slice = &proj.text()[visual.start..visual.end];
        let mut cell = 0;
        for (offset, ch) in slice.char_indices() {
            let width = text::char_width(ch);
            if usize::from(col) < cell + width {
                return visual.start
                    + if after {
                        offset + ch.len_utf8()
                    } else {
                        offset
                    };
            }
            cell += width;
        }
        visual.end
    }

    /// 在展开芯片内按下鼠标：初始化预览选区（支持单击/双击选词/三击选行）。
    pub fn begin_preview_selection(&mut self, row: usize, col: u16, clicks: u8) -> bool {
        let Some(hit) = self.paste_hit_at(row, col) else {
            return false;
        };
        if !hit.expanded {
            return false;
        }
        self.text_selection = None;
        let disp_pos = self
            .display_offset_at_cell(row, col, false)
            .clamp(hit.display_range.start, hit.display_range.end);
        let unit = SelectionUnit::from_clicks(clicks);
        match unit {
            SelectionUnit::Character => {
                self.preview_selection = Some((disp_pos, disp_pos));
            }
            SelectionUnit::Word | SelectionUnit::Line => {
                let proj = self.projection();
                let body_slice = &proj.text()[hit.display_range.clone()];
                let rel = disp_pos.saturating_sub(hit.display_range.start);
                let (s, e) = unit.byte_range(body_slice, rel);
                if s == e {
                    self.preview_selection = None;
                    self.preview_drag = None;
                    return true;
                }
                self.preview_selection =
                    Some((hit.display_range.start + s, hit.display_range.start + e));
            }
        }
        self.preview_drag = Some((hit.id, hit.occurrence, hit.display_range));
        true
    }

    /// 拖拽延伸展开芯片内的预览选区（限制在同一展开芯片范围内）。
    pub fn drag_preview_selection(&mut self, row: usize, col: u16) -> bool {
        let Some((_, _, ref bounds)) = self.preview_drag else {
            return false;
        };
        let Some((anchor, _)) = self.preview_selection else {
            return false;
        };
        let bounds = bounds.clone();
        let probe = self.display_offset_at_cell(row, col, false);
        let raw_cursor = if probe > anchor {
            self.display_offset_at_cell(row, col, true)
        } else {
            probe
        };
        let cursor = raw_cursor.clamp(bounds.start, bounds.end);
        self.preview_selection = Some((anchor, cursor));
        true
    }

    /// 结束展开芯片内的鼠标按下/拖拽：未发生位移（空选区）时视为单击收起芯片，否则保留选区。
    pub fn finish_preview_selection(&mut self) -> bool {
        let Some((id, occurrence, _)) = self.preview_drag.take() else {
            return false;
        };
        if self.preview_selection().is_none() {
            self.preview_selection = None;
            self.toggle_paste(id, occurrence);
        }
        true
    }

    /// 视觉行索引与内容列是否落在给定原始字节选区高亮范围内。
    pub fn selection_contains_cell(
        &self,
        row: usize,
        col: u16,
        range: std::ops::Range<usize>,
    ) -> bool {
        let rows = self.visual_rows();
        let Some(visual) = rows.get(row).copied() else {
            return false;
        };
        if col < visual.hang {
            return false;
        }
        let proj = self.projection();
        if visual.start == visual.end {
            if col != visual.hang {
                return false;
            }
            let raw_pos = proj.display_to_raw(visual.start);
            return raw_pos >= range.start && raw_pos < range.end;
        }
        let slice = &proj.text()[visual.start..visual.end];
        let rel_col = usize::from(col.saturating_sub(visual.hang));
        if rel_col >= text::display_width(slice) {
            let soft_wrapped = rows
                .get(row + 1)
                .is_some_and(|next| next.start == visual.end);
            if soft_wrapped {
                return false;
            }
            let end_raw = proj.display_to_raw(visual.end);
            return end_raw >= range.start && end_raw < range.end;
        }
        let disp_offset = visual.start + text::offset_at_col(slice, rel_col);
        let raw_pos = proj.display_to_raw(disp_offset);
        raw_pos >= range.start && raw_pos < range.end
    }

    /// 判定 `lx` 输入框原始字节区间是否允许被包裹为折叠粘贴标签。
    pub fn can_wrap_range(&self, range: std::ops::Range<usize>) -> bool {
        if self.plain || self.input_mode == LxInputMode::Shell {
            return false;
        }
        let Some(trimmed_range) = wrap::trimmed_subrange(&self.input, range) else {
            return false;
        };
        if trimmed_range.len() > MAX_FOLDED_BYTES
            || wrap::range_touches_fence(&mask_pasted_text(&self.input), trimmed_range.clone())
        {
            return false;
        }
        !folded_tokens(&self.input)
            .iter()
            .any(|tok| tok.range.start < trimmed_range.end && trimmed_range.start < tok.range.end)
    }

    /// 将指定字节区间包裹为折叠粘贴标签；单步可撤销，光标落于新 token 之后。
    pub fn wrap_range_as_pasted(
        &mut self,
        range: std::ops::Range<usize>,
        kind: FoldedKind,
    ) -> bool {
        if !self.can_wrap_range(range.clone()) {
            return false;
        }
        let Some(wrap_range) = wrap::trimmed_subrange(&self.input, range) else {
            return false;
        };
        let content = self.input[wrap_range.clone()].to_string();
        let token = encode_pasted_kind(kind, &content);
        let new_id = folded_tokens(&token).first().map(|tok| tok.id);
        let occurrence = new_id.map_or(0, |id| {
            folded_tokens(&self.input)
                .iter()
                .filter(|tok| tok.range.end <= wrap_range.start && tok.id == id)
                .count()
        });
        self.paste_cancel();
        self.text_paste = None;
        self.snapshot();
        self.input.replace_range(wrap_range.clone(), &token);
        if let Some(id) = new_id {
            self.expanded_pastes.insert_and_shift(id, occurrence);
        }
        self.cursor = wrap_range.start + token.len();
        self.clear_text_selection();
        self.clear_preview_selection();
        self.adopt_shell_prefix();
        if self.input_mode == LxInputMode::Chat {
            self.panel = None;
            self.slash = None;
            self.refer = None;
            self.refer_suppressed = true;
            self.mention.suppress();
        }
        self.scroll_cursor_into_view();
        true
    }

    /// 移除指定 `[Pasted ...]` 芯片的包裹标签，原地还原为已反转义的原始正文；单步可撤销。
    pub fn unwrap_paste_at(&mut self, raw_range: std::ops::Range<usize>) -> bool {
        let tokens = folded_tokens(&self.input);
        let Some((idx, tok)) = tokens
            .iter()
            .enumerate()
            .find(|(_, tok)| tok.range == raw_range)
        else {
            return false;
        };
        let occurrence = tokens[..idx].iter().filter(|t| t.id == tok.id).count();
        let id = tok.id;
        let range = tok.range.clone();
        let body = tok.body.clone();
        self.paste_cancel();
        self.text_paste = None;
        self.snapshot();
        self.input.replace_range(range.clone(), &body);
        self.cursor = range.start + body.len();
        self.expanded_pastes.remove_and_shift(id, occurrence);
        self.clear_text_selection();
        self.clear_preview_selection();
        self.adopt_shell_prefix();
        if self.input_mode == LxInputMode::Chat {
            self.panel = None;
            self.slash = None;
            self.refer = None;
            self.refer_suppressed = true;
            self.mention.suppress();
        }
        self.scroll_cursor_into_view();
        true
    }
}

/// 检测 `line_end` 处是否有仍需延续到后续显示行的已展开折叠芯片，并返回其显示起点字节偏移。
fn continuing_expanded_chip(
    proj: &Projection<'_>,
    line_start: usize,
    line_end: usize,
) -> Option<usize> {
    if line_end > line_start
        && let Some(seg) = proj.segment_at(line_end - 1)
        && matches!(seg.kind, SegmentKind::Chip { expanded: true, .. })
        && seg.display.end > line_end
    {
        return Some(seg.display.start);
    }
    proj.segment_at(line_end)
        .filter(|seg| {
            matches!(seg.kind, SegmentKind::Chip { expanded: true, .. })
                && seg.display.start == line_end
                && seg.display.end > line_end
        })
        .map(|seg| seg.display.start)
}

/// 辅助：计算起止字节在被折叠 token 遮蔽后的合理行首偏移。
pub(super) fn clamp_line_start(text: &str, cursor: usize) -> usize {
    let start = text::line_start(text, cursor);
    for tok in folded_tokens(text) {
        if tok.range.start < start && start <= tok.range.end {
            return text::line_start(text, tok.range.start);
        }
    }
    clamp_cursor(text, start)
}

/// 辅助：计算逻辑行行尾；若行尾换行落在多行 token 内部，延伸到该 token 所在末行的行尾。
pub(super) fn clamp_line_end(text: &str, cursor: usize) -> usize {
    let end = text::line_end(text, cursor);
    for tok in folded_tokens(text) {
        if tok.range.start <= end && end < tok.range.end {
            return text::line_end(text, tok.range.end);
        }
    }
    end
}

impl super::LxChat {
    /// 用户消息是否处于展开状态。
    pub fn user_message_expanded(&self, message_id: &str) -> bool {
        self.expanded_user_messages.contains(message_id)
    }

    /// 切换用户消息展开状态；返回是否改变。
    pub fn toggle_user_message_expanded(&mut self, message_id: &str) -> bool {
        if self.expanded_user_messages.contains(message_id) {
            self.expanded_user_messages.remove(message_id);
        } else {
            self.expanded_user_messages.insert(message_id.to_string());
        }
        true
    }

    /// 用户消息内指定折叠粘贴芯片是否处于展开状态（存 `detail_expanded` 的 `paste:<id>:<occ>` 槽位）。
    pub fn user_paste_expanded(&self, message_id: &str, paste_id: u64, occurrence: usize) -> bool {
        let slot = format!("paste:{paste_id}:{occurrence}");
        self.detail_is_expanded(message_id, &slot)
    }

    /// 切换用户消息内指定折叠粘贴芯片的展开状态；返回切换后的状态（`true` = 已展开）。
    pub fn toggle_user_paste(
        &mut self,
        message_id: &str,
        paste_id: u64,
        occurrence: usize,
    ) -> bool {
        let slot = format!("paste:{paste_id}:{occurrence}");
        self.toggle_detail(message_id, &slot)
    }

    /// 构造指定用户消息当前已展开的折叠粘贴芯片集合。
    pub fn user_expanded_pastes(&self, message_id: &str) -> crate::app::paste::ExpandedPastes {
        let mut expanded = crate::app::paste::ExpandedPastes::default();
        for (msg, slot, part, is_exp) in &self.detail_expanded {
            if msg == message_id
                && *part == super::CardSection::Body
                && *is_exp
                && let Some(rest) = slot.strip_prefix("paste:")
                && let Some((id_str, occ_str)) = rest.split_once(':')
                && let (Ok(id), Ok(occ)) = (id_str.parse::<u64>(), occ_str.parse::<usize>())
            {
                expanded.toggle(id, occ);
            }
        }
        expanded
    }
}
