//! 行首列表项解析、类飞书缩进/删除编辑原语与连续有序列表重编号；纯函数、无 UI 依赖。

use super::{EditKind, INDENT_UNIT, Prompt, line_end, line_start};

/// 行首列表项标记类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListKind {
    Bullet(char),
    Ordered { number: u64, delimiter: char },
    Task(char),
}

/// 行首列表项：缩进、分隔空格结束偏移（标记+一个空格）、标记段结束偏移（含后随全部空白）与类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ListItem {
    pub(super) indent: usize,
    pub(super) sep_end: usize,
    pub(super) marker_end: usize,
    pub(super) kind: ListKind,
}

impl ListItem {
    /// 下一行延续用的标记文本（不含缩进）。
    pub(super) fn continuation(self) -> String {
        match self.kind {
            ListKind::Bullet(marker) => format!("{marker} "),
            ListKind::Ordered { number, delimiter } => format!("{}{delimiter} ", number + 1),
            ListKind::Task(marker) => format!("{marker} [ ] "),
        }
    }
}

/// 解析行首列表项（无序/有序/任务）；非列表返回 None。
pub(super) fn parse_list_item(line: &str) -> Option<ListItem> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let first = rest.chars().next()?;
    let (kind, marker_len) = if matches!(first, '-' | '*' | '+') {
        (ListKind::Bullet(first), 1)
    } else if first.is_ascii_digit() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let delimiter = *rest.as_bytes().get(digits)?;
        if !matches!(delimiter, b'.' | b')') {
            return None;
        }
        (
            ListKind::Ordered {
                number: rest[..digits].parse().ok()?,
                delimiter: delimiter as char,
            },
            digits + 1,
        )
    } else {
        return None;
    };
    let spaces = rest[marker_len..]
        .bytes()
        .take_while(|byte| *byte == b' ')
        .count();
    if spaces == 0 {
        return None;
    }
    let mut sep_end = indent + marker_len + 1;
    let mut marker_end = indent + marker_len + spaces;
    let mut kind = kind;
    if let ListKind::Bullet(marker) = kind {
        let after = &line.as_bytes()[marker_end..];
        if after.len() >= 4
            && after[0] == b'['
            && after[2] == b']'
            && matches!(after[1], b' ' | b'x' | b'X')
        {
            let task_spaces = after[3..].iter().take_while(|byte| **byte == b' ').count();
            if task_spaces > 0 {
                sep_end = marker_end + 3 + 1;
                marker_end += 3 + task_spaces;
                kind = ListKind::Task(marker);
            }
        }
    }
    Some(ListItem {
        indent,
        sep_end,
        marker_end,
        kind,
    })
}

/// 列表续写编辑：把 `range` 替换为 `replacement`，并把光标落到 `cursor`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListEdit {
    pub(crate) range: core::ops::Range<usize>,
    pub(crate) replacement: String,
    pub(crate) cursor: usize,
}

/// 列表项续写换行；非列表语义返回 None（调用方回退为普通换行）。
///
/// 空列表项退出层级（顶层清空标记、嵌套回退到上级前缀），非空项在光标处
/// 插入换行 + 缩进 + 续写标记（有序序号 +1）。
pub(crate) fn list_continuation(text: &str, cursor: usize) -> Option<ListEdit> {
    let start = line_start(text, cursor);
    let end = line_end(text, cursor);
    let item = parse_list_item(&text[start..end])?;
    if cursor - start < item.marker_end {
        return None;
    }
    if text[start + item.marker_end..end].trim().is_empty() {
        let replacement = if item.indent == 0 {
            String::new()
        } else {
            outer_list_prefix(text, start, item.indent).unwrap_or_default()
        };
        let cursor = start + replacement.len();
        return Some(ListEdit {
            range: start..start + item.marker_end,
            replacement,
            cursor,
        });
    }
    let insert = format!("\n{}{}", " ".repeat(item.indent), item.continuation());
    let cursor = cursor + insert.len();
    Some(ListEdit {
        range: cursor - insert.len()..cursor - insert.len(),
        replacement: insert,
        cursor,
    })
}

/// 沿上文找最近的低缩进列表项，返回其缩进 + 标记，用于空项退出层级。
fn outer_list_prefix(text: &str, line_start_offset: usize, indent: usize) -> Option<String> {
    text[..line_start_offset]
        .split('\n')
        .rev()
        .find_map(|line| {
            let item = parse_list_item(line)?;
            (item.indent < indent)
                .then(|| format!("{}{}", " ".repeat(item.indent), item.continuation()))
        })
}

/// 光标所在行是否位于未闭合的围栏代码块内。
pub(crate) fn in_fence(text: &str, cursor: usize) -> bool {
    let clamped = cursor.min(text.len());
    if !text.is_char_boundary(clamped) {
        return false;
    }
    let start = line_start(text, clamped);
    crate::app::markdown::open_fence(&text[..start]).is_some()
}

struct LineSlice<'a> {
    start: usize,
    end: usize,
    text: &'a str,
}

fn split_lines_with_offsets(text: &str) -> Vec<LineSlice<'_>> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for segment in text.split('\n') {
        let end = start + segment.len();
        lines.push(LineSlice {
            start,
            end,
            text: segment,
        });
        start = end + 1;
    }
    lines
}

fn line_inside_token(tokens: &[crate::app::paste::FoldedToken], line_start_at: usize) -> bool {
    tokens
        .iter()
        .any(|tok| tok.range.start < line_start_at && line_start_at < tok.range.end)
}

fn contiguous_list_block(
    lines: &[LineSlice<'_>],
    fences: &[bool],
    tokens: &[crate::app::paste::FoldedToken],
    target_idx: usize,
) -> (usize, usize) {
    let mut block_start = target_idx;
    let mut i = target_idx;
    while i > 0 {
        let prev = i - 1;
        if fences.get(prev).copied().unwrap_or(false) {
            break;
        }
        if line_inside_token(tokens, lines[prev].start) {
            i = prev;
            continue;
        }
        let line = lines[prev].text;
        if line.trim().is_empty() {
            break;
        }
        if parse_list_item(line).is_some() {
            block_start = prev;
            i = prev;
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            break;
        }
        i = prev;
    }

    let mut block_end = target_idx;
    for (next, slice) in lines.iter().enumerate().skip(target_idx + 1) {
        if fences.get(next).copied().unwrap_or(false) {
            break;
        }
        if line_inside_token(tokens, slice.start) {
            continue;
        }
        let line = slice.text;
        if line.trim().is_empty() {
            break;
        }
        if parse_list_item(line).is_some() {
            block_end = next;
            continue;
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent == 0 {
            break;
        }
    }

    (block_start, block_end)
}

/// 对包含 `target_idx` 的连续列表块执行有序列表重编号。
///
/// 规则（对齐飞书 Markdown）：
/// - `idx < target_idx` 的前置行保持原有编号不变，同时为同层级后续项提供起始编号；
/// - 维护 `stack: Vec<(usize /* indent */, char /* delimiter */, u64 /* next_num */)>`：
///   - 遇到缩进严格小于栈顶或同缩进不同分隔符时弹出更深/旧层级；
///   - 遇到无序/任务列表时，清空同缩进及更深层级的有序计数（不同族不串号）；
///   - 遇到空行或缩进为 0 的非列表行时清空栈；遇到缩进非列表续行时弹出 `>= line_indent` 的层级；
///   - 遇到有序列表时，若栈顶同缩进同分隔符则取 `next_num` 并自增，否则压入 `(indent, delim, 2)` 并写 `1`；
/// - 同步调整 `target_idx` 行内光标偏移。
pub(crate) fn renumber_ordered_list_block(
    lines: &[String],
    target_idx: usize,
    cursor_in_target: usize,
) -> (Vec<String>, usize) {
    renumber_ordered_list_block_with_skip(lines, target_idx, cursor_in_target, &[])
}

fn renumber_ordered_list_block_with_skip(
    lines: &[String],
    target_idx: usize,
    cursor_in_target: usize,
    skip_lines: &[bool],
) -> (Vec<String>, usize) {
    let mut out = lines.to_vec();
    let mut next_cursor = cursor_in_target;
    let mut stack: Vec<(usize, char, u64)> = Vec::new();

    for (idx, line) in lines.iter().enumerate() {
        if skip_lines.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let Some(item) = parse_list_item(line) else {
            if line.trim().is_empty() {
                stack.clear();
            } else {
                let line_indent = line.len() - line.trim_start_matches(' ').len();
                if line_indent == 0 {
                    stack.clear();
                } else {
                    while stack.last().is_some_and(|entry| entry.0 >= line_indent) {
                        stack.pop();
                    }
                }
            }
            continue;
        };

        match item.kind {
            ListKind::Bullet(_) | ListKind::Task(_) => {
                while stack.last().is_some_and(|entry| entry.0 >= item.indent) {
                    stack.pop();
                }
            }
            ListKind::Ordered { number, delimiter } => {
                while stack.last().is_some_and(|entry| {
                    entry.0 > item.indent || (entry.0 == item.indent && entry.1 != delimiter)
                }) {
                    stack.pop();
                }
                let matched_top = stack
                    .last()
                    .is_some_and(|entry| entry.0 == item.indent && entry.1 == delimiter);
                if idx < target_idx {
                    if matched_top {
                        if let Some(top) = stack.last_mut() {
                            top.2 = number.saturating_add(1);
                        }
                    } else {
                        stack.push((item.indent, delimiter, number.saturating_add(1)));
                    }
                    continue;
                }
                let assigned = if matched_top {
                    let top = stack.last_mut();
                    if let Some(entry) = top {
                        let current = entry.2;
                        entry.2 = current.saturating_add(1);
                        current
                    } else {
                        1
                    }
                } else {
                    stack.push((item.indent, delimiter, 2));
                    1
                };
                if assigned != number {
                    let digits_start = item.indent;
                    let digits_len = line[digits_start..]
                        .bytes()
                        .take_while(u8::is_ascii_digit)
                        .count();
                    let digits_end = digits_start + digits_len;
                    let new_digits = assigned.to_string();
                    let mut updated = String::with_capacity(line.len() + new_digits.len());
                    updated.push_str(&line[..digits_start]);
                    updated.push_str(&new_digits);
                    updated.push_str(&line[digits_end..]);
                    out[idx] = updated;
                    if idx == target_idx {
                        if next_cursor >= digits_end {
                            next_cursor = (next_cursor as isize
                                + (new_digits.len() as isize - digits_len as isize))
                                .max(0) as usize;
                        } else if next_cursor > digits_start {
                            next_cursor = next_cursor.min(digits_start + new_digits.len());
                        }
                    }
                }
            }
        }
    }

    (out, next_cursor)
}

fn common_char_prefix_len(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (ca, cb) in a.chars().zip(b.chars()) {
        if ca != cb {
            break;
        }
        len += ca.len_utf8();
    }
    len
}

fn common_char_suffix_len(a: &str, b: &str) -> usize {
    let mut len = 0;
    for (ca, cb) in a.chars().rev().zip(b.chars().rev()) {
        if ca != cb {
            break;
        }
        len += ca.len_utf8();
    }
    len
}

fn build_block_list_edit(
    lines: &[LineSlice<'_>],
    block_start: usize,
    target_idx: usize,
    new_block_lines: &[String],
    new_cursor_in_target: usize,
) -> Option<ListEdit> {
    let mut first_changed = None;
    let mut last_changed = None;
    for (rel, new_line) in new_block_lines.iter().enumerate() {
        if new_line.as_str() != lines[block_start + rel].text {
            if first_changed.is_none() {
                first_changed = Some(rel);
            }
            last_changed = Some(rel);
        }
    }
    let first_changed = first_changed?;
    let last_changed = last_changed?;
    let target_rel = target_idx - block_start;

    if first_changed == last_changed {
        let abs = block_start + first_changed;
        let old_line = lines[abs].text;
        let new_line = &new_block_lines[first_changed];
        let pref = common_char_prefix_len(old_line, new_line);
        let suf = common_char_suffix_len(&old_line[pref..], &new_line[pref..]);
        let line_start_at = lines[abs].start;
        let range = line_start_at + pref..line_start_at + old_line.len() - suf;
        let replacement = new_line[pref..new_line.len() - suf].to_string();
        let cursor = lines[target_idx].start + new_cursor_in_target;
        return Some(ListEdit {
            range,
            replacement,
            cursor,
        });
    }

    let abs_first = block_start + first_changed;
    let abs_last = block_start + last_changed;
    let range = lines[abs_first].start..lines[abs_last].end;
    let replacement = new_block_lines[first_changed..=last_changed].join("\n");
    let target_offset_in_rep: usize = new_block_lines[first_changed..target_rel]
        .iter()
        .map(|s| s.len() + 1)
        .sum();
    let cursor = lines[abs_first].start + target_offset_in_rep + new_cursor_in_target;
    Some(ListEdit {
        range,
        replacement,
        cursor,
    })
}

struct PreparedListTarget<'a> {
    lines: Vec<LineSlice<'a>>,
    fences: Vec<bool>,
    tokens: Vec<crate::app::paste::FoldedToken>,
    target_idx: usize,
    item: ListItem,
    offset: usize,
}

fn prepare_list_target(text: &str, cursor: usize) -> Option<PreparedListTarget<'_>> {
    if cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    let masked = crate::app::paste::mask_pasted_text(text);
    if in_fence(&masked, cursor) {
        return None;
    }
    let tokens = crate::app::paste::folded_tokens(text);
    let lines = split_lines_with_offsets(text);
    let target_idx = lines
        .iter()
        .position(|line| cursor >= line.start && cursor <= line.end)?;
    if line_inside_token(&tokens, lines[target_idx].start) {
        return None;
    }
    let item = parse_list_item(lines[target_idx].text)?;
    let offset = cursor - lines[target_idx].start;
    let fences = super::wrap::fence_lines(&masked);
    Some(PreparedListTarget {
        lines,
        fences,
        tokens,
        target_idx,
        item,
        offset,
    })
}

fn finish_block_list_edit(
    target: &PreparedListTarget<'_>,
    transform: impl FnOnce(&mut String) -> usize,
) -> Option<ListEdit> {
    let (block_start, block_end) = contiguous_list_block(
        &target.lines,
        &target.fences,
        &target.tokens,
        target.target_idx,
    );
    let mut block_lines: Vec<String> = target.lines[block_start..=block_end]
        .iter()
        .map(|slice| slice.text.to_string())
        .collect();
    let skip_lines: Vec<bool> = target.lines[block_start..=block_end]
        .iter()
        .map(|slice| line_inside_token(&target.tokens, slice.start))
        .collect();
    let rel = target.target_idx - block_start;
    let cursor_in_target = transform(&mut block_lines[rel]);
    let (renumbered, final_cursor) = if skip_lines.iter().any(|&skip| skip) {
        renumber_ordered_list_block_with_skip(&block_lines, rel, cursor_in_target, &skip_lines)
    } else {
        renumber_ordered_list_block(&block_lines, rel, cursor_in_target)
    };
    build_block_list_edit(
        &target.lines,
        block_start,
        target.target_idx,
        &renumbered,
        final_cursor,
    )
}

/// 类飞书 `Backspace` 列表删除/退级原语：
/// - 围栏代码块内与折叠粘贴 token 内部返回 `None`；
/// - 仅在光标位于 `[line_start + sep_end ..= line_start + marker_end]` 时生效：
///   - 标记后有多余空格时，先删多余空格回到 `sep_end`；
///   - `indent > 0` 时退一级缩进（删去 `min(INDENT_UNIT, indent)` 个前导空格）并重排连续有序列表块；
///   - `indent == 0` 时直接删除列表标记（不留空格）并重排后续相邻有序列表项。
pub(crate) fn feishu_list_backspace(text: &str, cursor: usize) -> Option<ListEdit> {
    let target = prepare_list_target(text, cursor)?;
    if target.offset < target.item.sep_end || target.offset > target.item.marker_end {
        return None;
    }
    let line_slice = &target.lines[target.target_idx];
    if target.offset > target.item.sep_end {
        if !line_slice.text[target.item.sep_end..target.offset]
            .bytes()
            .all(|byte| byte == b' ')
        {
            return None;
        }
        let target_cursor = line_slice.start + target.item.sep_end;
        return Some(ListEdit {
            range: target_cursor..cursor,
            replacement: String::new(),
            cursor: target_cursor,
        });
    }

    finish_block_list_edit(&target, |line| {
        if target.item.indent > 0 {
            let remove = target.item.indent.min(INDENT_UNIT);
            *line = line[remove..].to_string();
            target.offset - remove
        } else {
            *line = line[target.item.sep_end..].to_string();
            0
        }
    })
}

/// 类飞书 `Tab` 列表缩进原语：行首增加 `INDENT_UNIT` 个空格并重排连续有序列表块。
pub(crate) fn feishu_list_indent(text: &str, cursor: usize) -> Option<ListEdit> {
    let target = prepare_list_target(text, cursor)?;
    finish_block_list_edit(&target, |line| {
        *line = format!("{}{}", " ".repeat(INDENT_UNIT), line);
        target.offset + INDENT_UNIT
    })
}

/// 类飞书 `Shift+Tab` 列表反缩进原语：
/// - 顶层列表项（`indent == 0`）返回 `None`（顶层移除交由 `Backspace`）；
/// - `indent > 0` 时减 `min(INDENT_UNIT, indent)` 个前导空格并重排连续有序列表块。
pub(crate) fn feishu_list_outdent(text: &str, cursor: usize) -> Option<ListEdit> {
    let target = prepare_list_target(text, cursor)?;
    if target.item.indent == 0 {
        return None;
    }
    let remove = target.item.indent.min(INDENT_UNIT);
    finish_block_list_edit(&target, |line| {
        *line = line[remove..].to_string();
        target.offset.saturating_sub(remove)
    })
}

/// 将 `ListEdit` 写入正文并同步维护 `TrackedSpans`：
/// 多行有序列表重编号时逐行按前缀替换，避免整段覆盖误清正文中的 `@` / 路径高亮书签。
pub(crate) fn apply_edit_with_spans(
    text: &mut String,
    spans: &mut crate::app::markdown::TrackedSpans,
    edit: &ListEdit,
) {
    if spans.is_empty() || !edit.replacement.contains('\n') {
        text.replace_range(edit.range.clone(), &edit.replacement);
        spans.apply_edit(edit.range.start, edit.range.end, &edit.replacement, text);
        return;
    }
    let old_lines: Vec<String> = text[edit.range.clone()]
        .split('\n')
        .map(str::to_string)
        .collect();
    let new_lines: Vec<&str> = edit.replacement.split('\n').collect();
    if old_lines.len() != new_lines.len() {
        text.replace_range(edit.range.clone(), &edit.replacement);
        spans.apply_edit(edit.range.start, edit.range.end, &edit.replacement, text);
        return;
    }
    let mut offsets = Vec::with_capacity(old_lines.len());
    let mut pos = edit.range.start;
    for line in &old_lines {
        offsets.push((pos, pos + line.len()));
        pos += line.len() + 1;
    }
    for (((start, end), old_l), new_l) in offsets.into_iter().zip(old_lines).zip(new_lines).rev() {
        if old_l == new_l {
            continue;
        }
        let pref = common_char_prefix_len(&old_l, new_l);
        let suf = common_char_suffix_len(&old_l[pref..], &new_l[pref..]);
        let edit_start = start + pref;
        let edit_end = end - suf;
        let rep = &new_l[pref..new_l.len() - suf];
        text.replace_range(edit_start..edit_end, rep);
        spans.apply_edit(edit_start, edit_end, rep, text);
    }
}

impl Prompt {
    /// 列表项续写换行；返回是否已按列表语义处理。
    pub(super) fn continue_list(&mut self) -> bool {
        let masked = crate::app::paste::mask_pasted_text(&self.text);
        let Some(edit) = list_continuation(&masked, self.cursor) else {
            return false;
        };
        self.record(EditKind::Other);
        self.splice_text(edit.range.start, edit.range.end, &edit.replacement);
        self.cursor = edit.cursor;
        self.settle();
        true
    }

    /// Backspace 的类飞书列表标记删除与退缩进；命中返回 `true`。
    pub(super) fn delete_list_markup(&mut self) -> bool {
        let Some(edit) = feishu_list_backspace(&self.text, self.cursor) else {
            return false;
        };
        self.apply_list_edit(edit, EditKind::Other)
    }

    /// 将单个 `ListEdit` 原子写入缓冲，校验受保护行并刷新面板。
    pub(super) fn apply_list_edit(&mut self, edit: ListEdit, kind: EditKind) -> bool {
        if self.protected_edit(edit.range.start, edit.range.end) {
            return false;
        }
        self.record(kind);
        apply_edit_with_spans(&mut self.text, &mut self.spans, &edit);
        self.cursor = edit.cursor.min(self.text.len());
        self.settle();
        self.panel = None;
        true
    }

    /// 光标所在行是否位于未闭合的围栏代码块内。
    pub(super) fn in_fence(&self) -> bool {
        in_fence(
            &crate::app::paste::mask_pasted_text(&self.text),
            self.cursor,
        )
    }
}

#[cfg(test)]
mod tests;
