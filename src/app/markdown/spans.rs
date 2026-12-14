//! 编辑器高亮区间追踪：纯内存弹性区间集合，随文本编辑与撤销/重做快照同步。
//!
//! 参考 `opencode-v2` 的 Extmark 思路，但允许光标自由进出路径局部微调：
//! - 外部增删自动平移区间偏移；
//! - 区间末尾纯插入单行非空白字符自动延伸，插入空白不吞后续正文；
//! - 光标紧跟区间尾随空格/Tab 按 `Backspace` 时一次性整块删除；
//! - 破坏语法不变量（删掉开头 `@`、中间插入换行、破坏 `@[refer-*](...)` 闭合）时自动解除并退回词法扫描。

use std::ops::Range;

use super::refer::{ReferKind, reference_at};

/// 编辑器追踪的高亮区间语义类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TrackedSpanKind {
    /// `@` 面板选入、字母快捷引用或 `@` 后粘贴合并产生的 `@...` 提及。
    FileMention,
    /// 通过粘贴产生的纯路径（本地 `PasteAction::Path` 或跨系统/远端路径形态粘贴）。
    PastedPath,
    /// 显式引用标记 `@[refer-*](...)`。
    Reference(ReferKind),
}

/// 单条高亮追踪区间：覆盖原文 UTF-8 字节范围 `[range.start, range.end)`（不含尾随分隔空格）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TrackedSpan {
    pub range: Range<usize>,
    pub kind: TrackedSpanKind,
}

/// 有序且互不重叠的追踪区间集合（JSON 透明序列化为数组，与 SQLite `spans_json DEFAULT '[]'` 一致）。
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct TrackedSpans {
    items: Vec<TrackedSpan>,
}

impl TrackedSpans {
    /// 区间集合是否为空。
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// 只读切片（按 `range.start` 严格递增）。
    pub fn as_slice(&self) -> &[TrackedSpan] {
        &self.items
    }

    /// 清空全部区间。
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// 登记一条新区间：校验通过后移除与之重叠的旧区间并按起点保序插入。
    pub fn insert(&mut self, range: Range<usize>, kind: TrackedSpanKind, text: &str) {
        if !validate_span(text, range.clone(), kind) {
            return;
        }
        self.items
            .retain(|span| span.range.end <= range.start || span.range.start >= range.end);
        let pos = self
            .items
            .partition_point(|span| span.range.start < range.start);
        self.items.insert(pos, TrackedSpan { range, kind });
    }

    /// 同步一次原文替换 `edit_start..edit_end -> inserted` 对全部区间的影响。
    ///
    /// 调用方必须在完成 `text.replace_range(edit_start..edit_end, inserted)` 之后立刻调用，
    /// 传入更新后的 `new_text`。
    pub fn apply_edit(
        &mut self,
        edit_start: usize,
        edit_end: usize,
        inserted: &str,
        new_text: &str,
    ) {
        self.apply_edit_inner(edit_start, edit_end, inserted, new_text, true);
    }

    /// 与 [`Self::apply_edit`] 相同，但禁止在既有区间右边界自动向右延伸（供紧邻粘贴新路径使用）。
    pub fn apply_edit_without_right_extend(
        &mut self,
        edit_start: usize,
        edit_end: usize,
        inserted: &str,
        new_text: &str,
    ) {
        self.apply_edit_inner(edit_start, edit_end, inserted, new_text, false);
    }

    fn apply_edit_inner(
        &mut self,
        edit_start: usize,
        edit_end: usize,
        inserted: &str,
        new_text: &str,
        extend_right_edge: bool,
    ) {
        if self.items.is_empty() {
            return;
        }
        let added = inserted.len();
        let removed = edit_end.saturating_sub(edit_start);
        let delta = added as isize - removed as isize;
        let has_newline = inserted.contains('\n');
        let has_whitespace = inserted.chars().any(char::is_whitespace);

        let mut next = Vec::with_capacity(self.items.len());
        for span in self.items.drain(..) {
            let s = span.range.start;
            let e = span.range.end;
            let allows_right_extend =
                extend_right_edge && !matches!(span.kind, TrackedSpanKind::Reference(_));

            // 1. 编辑严格在区间之后：偏移不变。
            if edit_start > e {
                if validate_span(new_text, s..e, span.kind) {
                    next.push(span);
                }
                continue;
            }

            // 2. 在区间右边界纯插入：`FileMention`/`PastedPath` 遇到非空白路径字符自动延伸，
            //    `Reference`（已在 `)` 处闭合）与空白/新路径粘贴不向右延伸。
            if edit_start == e && edit_end == e {
                let new_end = if allows_right_extend && !inserted.is_empty() && !has_whitespace {
                    e.saturating_add(added)
                } else {
                    e
                };
                if validate_span(new_text, s..new_end, span.kind) {
                    next.push(TrackedSpan {
                        range: s..new_end,
                        kind: span.kind,
                    });
                }
                continue;
            }

            // 3. 编辑严格在区间之前（含紧贴左边界纯插入）：整体平移。
            if edit_end <= s {
                let Some(ns) = shift_offset(s, delta) else {
                    continue;
                };
                let Some(ne) = shift_offset(e, delta) else {
                    continue;
                };
                if validate_span(new_text, ns..ne, span.kind) {
                    next.push(TrackedSpan {
                        range: ns..ne,
                        kind: span.kind,
                    });
                }
                continue;
            }

            // 4. 整块覆盖区间，或在区间内部插入换行：直接解除书签。
            if (edit_start <= s && edit_end >= e) || has_newline {
                continue;
            }

            // 5. 内部编辑或跨单侧边界编辑：按新边界伸缩并做语义校验。
            let new_start = if edit_start < s {
                edit_start.saturating_add(added)
            } else {
                s
            };
            let new_end = if edit_end > e {
                if allows_right_extend && !inserted.is_empty() && !has_whitespace {
                    edit_start.saturating_add(added)
                } else {
                    edit_start
                }
            } else {
                let Some(shifted) = shift_offset(e, delta) else {
                    continue;
                };
                shifted
            };

            if validate_span(new_text, new_start..new_end, span.kind) {
                next.push(TrackedSpan {
                    range: new_start..new_end,
                    kind: span.kind,
                });
            }
        }
        self.items = next;
    }

    /// 登记单条刚插入的 `@` 提及或 `@[refer-*]` 引用（自动跳过 `@ref/` 短引用以免覆盖其独立配色）。
    ///
    /// `start` 为插入文本起点，`insertion` 为刚写入缓冲的原文（可带尾随空格/Tab）。
    pub fn register_inserted_mention(&mut self, start: usize, insertion: &str, text: &str) {
        let trimmed = insertion.trim_end_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with(super::SHORT_REF_PREFIX) {
            return;
        }
        let end = start.saturating_add(trimmed.len());
        if let Some(parsed) = reference_at(text, start)
            && parsed.range.end == end
        {
            self.insert(parsed.range, TrackedSpanKind::Reference(parsed.kind), text);
            return;
        }
        if trimmed.starts_with('@') && trimmed.len() > 1 {
            self.insert(start..end, TrackedSpanKind::FileMention, text);
        }
    }

    /// 登记刚粘贴插入的一组空格分隔路径（可带前导/尾随空格）：
    /// 逐段按已知 `parts` 精确字节长度登记，哪怕单条路径内部含空格也不会切碎。
    pub fn register_pasted_segments(
        &mut self,
        start: usize,
        inserted: &str,
        parts: &[String],
        kind: TrackedSpanKind,
        text: &str,
    ) {
        let mut pos = start.saturating_add(usize::from(inserted.starts_with(' ')));
        for part in parts {
            let end = pos.saturating_add(part.len());
            if !part.is_empty() {
                if let TrackedSpanKind::Reference(_) = kind
                    && let Some(parsed) = reference_at(text, pos)
                    && parsed.range.end == end
                {
                    self.insert(parsed.range, TrackedSpanKind::Reference(parsed.kind), text);
                } else {
                    self.insert(pos..end, kind, text);
                }
            }
            pos = end.saturating_add(1);
        }
    }

    /// 登记刚通过 `PasteAction::Reference` 改写的一组 `@[refer-*](...)` 引用。
    pub fn register_pasted_references(&mut self, start: usize, inserted: &str, text: &str) {
        let end = start.saturating_add(inserted.len()).min(text.len());
        for parsed in super::refer::parse_references_in(text, start, end) {
            self.insert(parsed.range, TrackedSpanKind::Reference(parsed.kind), text);
        }
    }

    /// 尾部整块删除范围：光标紧跟区间后的单个空格或制表符时返回 `span.start..cursor`。
    ///
    /// 若光标紧贴区间末尾（无尾随空白）或位于区间内部，返回 None 走单字符退格。
    pub fn deletion_range(&self, text: &str, cursor: usize) -> Option<Range<usize>> {
        if cursor == 0 || cursor > text.len() || !text.is_char_boundary(cursor) {
            return None;
        }
        let previous = text[..cursor].chars().next_back()?;
        if previous != ' ' && previous != '\t' {
            return None;
        }
        let end = cursor - previous.len_utf8();
        self.items
            .iter()
            .find(|span| span.range.end == end)
            .map(|span| span.range.start..cursor)
    }

    /// 二分查找覆盖原文偏移 `raw_pos` 的追踪区间。
    pub fn span_at(&self, raw_pos: usize) -> Option<&TrackedSpan> {
        let idx = self
            .items
            .partition_point(|span| span.range.start <= raw_pos);
        let candidate = self.items.get(idx.checked_sub(1)?)?;
        candidate.range.contains(&raw_pos).then_some(candidate)
    }
}

/// 按有符号增量平移字节偏移；下溢或上溢返回 None。
fn shift_offset(offset: usize, delta: isize) -> Option<usize> {
    if delta >= 0 {
        offset.checked_add(delta as usize)
    } else {
        offset.checked_sub(delta.unsigned_abs())
    }
}

/// 校验区间是否仍满足 UTF-8 字符边界、单行非空及对应类型的语法不变量。
fn validate_span(text: &str, range: Range<usize>, kind: TrackedSpanKind) -> bool {
    if range.start >= range.end
        || range.end > text.len()
        || !text.is_char_boundary(range.start)
        || !text.is_char_boundary(range.end)
    {
        return false;
    }
    let slice = &text[range.start..range.end];
    if slice.contains('\n') || slice.trim().is_empty() {
        return false;
    }
    match kind {
        TrackedSpanKind::FileMention => {
            slice.starts_with('@')
                && !slice[1..].trim().is_empty()
                && !slice[1..].starts_with(char::is_whitespace)
        }
        TrackedSpanKind::PastedPath => true,
        TrackedSpanKind::Reference(expected) => reference_at(text, range.start)
            .is_some_and(|parsed| parsed.kind == expected && parsed.range.end == range.end),
    }
}

/// 检测光标是否紧跟在可合并路径粘贴的孤立 `@` 之后（位于行首、空白或 `[` 之后，且不在代码围栏内）。
///
/// 命中时返回该 `@` 的字节偏移，供事件层把粘贴路径直接与 `@` 合并为整段 `FileMention`。
pub fn at_mention_paste_boundary(text: &str, cursor: usize) -> Option<usize> {
    if cursor == 0 || cursor > text.len() || !text.is_char_boundary(cursor) {
        return None;
    }
    if text.as_bytes().get(cursor - 1) != Some(&b'@') {
        return None;
    }
    let at = cursor - 1;
    let boundary = at == 0
        || text[..at]
            .chars()
            .next_back()
            .is_some_and(|ch| ch.is_whitespace() || ch == '[');
    if !boundary {
        return None;
    }
    let masked = crate::app::paste::mask_pasted_text(text);
    if super::open_fence(&masked[..at]).is_some() {
        return None;
    }
    Some(at)
}

/// `@` 之后路径正文的词法扫描长度（不含开头 `@`）：供高亮与提及提取共享同一套规则。
///
/// 在原有 `is_mention_query_char` 基础上，额外兼容常见文件路径形态：
/// - Windows 盘符冒号：`@C:\...` / `@D:/...`；
/// - 行号尾缀冒号：`@src/main.rs:42` / `@src/main.rs:10-20`；
/// - 路径内配对括号：`@src/app/(auth)/login.tsx`、`@pages/[id].tsx`、`@file(1).txt`（不吞外层 `(@a)` / `[@a]`）；
/// - 路径内二次 `@`：`@node_modules/@types/node/index.d.ts`、`@assets/icon@2x.png`（不放行 `@@foo`）。
pub(crate) fn file_mention_body_len(text: &str, body_start: usize) -> usize {
    let Some(rest) = text.get(body_start..) else {
        return 0;
    };
    // `@[refer-...` 保留给显式引用语法，缺路径/未闭合时不得降级为普通文件提及。
    if rest.starts_with("[refer-") {
        return 0;
    }
    let mut end = 0usize;
    let mut prev: Option<char> = None;
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;

    for (rel, ch) in rest.char_indices() {
        let next_pos = rel + ch.len_utf8();
        if ch != '@' && super::is_mention_query_char(ch) {
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == '@'
            && prev
                .is_some_and(|p| matches!(p, '/' | '\\' | '-' | '_' | '.') || p.is_alphanumeric())
        {
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ':' {
            let tail = &rest[next_pos..];
            let is_win_drive = rel == 1
                && prev.is_some_and(|p| p.is_ascii_alphabetic())
                && tail.starts_with(['\\', '/']);
            let is_line_suffix = rel > 0 && tail.as_bytes().first().is_some_and(u8::is_ascii_digit);
            if is_win_drive || is_line_suffix {
                end = next_pos;
                prev = Some(ch);
                continue;
            }
            break;
        }
        if ch == '(' && has_matching_delimiter(&rest[next_pos..], '(', ')') {
            paren_depth += 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ')' && paren_depth > 0 {
            paren_depth -= 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == '[' && has_matching_delimiter(&rest[next_pos..], '[', ']') {
            bracket_depth += 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        if ch == ']' && bracket_depth > 0 {
            bracket_depth -= 1;
            end = next_pos;
            prev = Some(ch);
            continue;
        }
        break;
    }
    end
}

/// 在同一非空白词段内前瞻是否存在配对闭合括号，且括号内仅含合法路径字符（无 `,` / `:` 等中断标点），
/// 避免遇到 `@file(1,2).txt` 时吞入半截未闭合括号。
fn has_matching_delimiter(tail: &str, open: char, close: char) -> bool {
    let mut depth = 1usize;
    for ch in tail.chars() {
        if ch.is_whitespace() {
            return false;
        }
        if ch == open {
            depth += 1;
        } else if ch == close {
            depth -= 1;
            if depth == 0 {
                return true;
            }
        } else if ch == '@' || !super::is_mention_query_char(ch) {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests;
