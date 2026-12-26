//! Prompt 底部 Todo 栏正文选区：坐标只落在文本内容列上，圆点前缀（`• `）与缩进永不参与选词。
//!
//! 与 Prompt 编辑器的 [`crate::app::selection::Selection`] 相互独立：后者的行号是编辑器内容行，
//! 由 `AppState::selection` 承载；本模型的行号是 `BoundTodoLayout::rows` 下标，列号从正文
//! 文本起始列算起（`0` 即正文首列），因此滚动只改变绘制偏移，不会移动选区端点。

use unicode_width::UnicodeWidthChar;

use crate::app::selection::{SelectionUnit, char_class};
use crate::db::PromptTodoBinding;

use super::geometry::{BoundTodoLayout, BoundTodoRow};

/// Todo 正文中的字符位置：`row` 为 `BoundTodoLayout::rows` 下标，`col` 为该行文本区内的 0 基显示列。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct TodoTextPos {
    pub row: usize,
    pub col: u16,
}

impl TodoTextPos {
    /// 构造一个正文位置。
    pub fn new(row: usize, col: u16) -> Self {
        Self { row, col }
    }
}

/// 一次 Todo 正文拖选：两端都吸附到字符起始列，支持单击逐字、双击选词与三击选逻辑行，绑定变化后自动失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoBarSelection {
    binding: PromptTodoBinding,
    origin: (TodoTextPos, TodoTextPos),
    anchor: TodoTextPos,
    cursor: TodoTextPos,
    unit: SelectionUnit,
    dragging: bool,
}

impl TodoBarSelection {
    /// 以按下点为锚点开始一次逐字选区（松开前的拖拽直接覆盖游标）。
    pub fn begin(binding: PromptTodoBinding, anchor: TodoTextPos) -> Self {
        Self::begin_range(binding, anchor, anchor, SelectionUnit::Character)
    }

    /// 以初始区间（双击选词或三击选逻辑行）开始一次选区；后续拖拽以该区间为原点按粒度扩展。
    pub fn begin_range(
        binding: PromptTodoBinding,
        start: TodoTextPos,
        end: TodoTextPos,
        unit: SelectionUnit,
    ) -> Self {
        let (first, last) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        Self {
            binding,
            origin: (first, last),
            anchor: first,
            cursor: last,
            unit,
            dragging: true,
        }
    }

    /// 选区归属的 Todo 绑定。
    pub fn binding(&self) -> &PromptTodoBinding {
        &self.binding
    }

    /// 选区粒度（单字 / 词 / 逻辑行）。
    pub fn unit(&self) -> SelectionUnit {
        self.unit
    }

    /// 初始选中区间（双击/三击按下时的锚点词或逻辑行）。
    pub fn origin(&self) -> (TodoTextPos, TodoTextPos) {
        self.origin
    }

    /// 拖动端点扩展到新的正文位置。
    pub fn drag(&mut self, cursor: TodoTextPos) {
        if self.unit == SelectionUnit::Character {
            self.cursor = cursor;
        } else {
            self.drag_range(cursor, cursor);
        }
    }

    /// 按粒度区间扩展选区：双向保留初始 `origin` 词/逻辑行并延伸到目标词/逻辑行。
    pub fn drag_range(&mut self, start: TodoTextPos, end: TodoTextPos) {
        if self.unit == SelectionUnit::Character {
            self.cursor = end;
            return;
        }
        let (first, last) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.anchor = self.origin.0.min(first);
        self.cursor = self.origin.1.max(last);
    }

    /// 鼠标松开：结束拖动，选区保留。
    pub fn finish(&mut self) {
        self.dragging = false;
    }

    /// 是否仍处于按住拖动状态。
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// 规范化后的包含范围（左上 -> 右下）；逐字粒度未拖动时为 None，词/行粒度单字符选区仍返回 Some。
    pub fn range(&self) -> Option<(TodoTextPos, TodoTextPos)> {
        if self.unit == SelectionUnit::Character && self.anchor == self.cursor {
            return None;
        }
        Some(if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        })
    }

    /// 指定行被选中的文本列闭区间；行不在选区内时为 None。
    pub fn row_range(&self, row: usize) -> Option<(u16, u16)> {
        let (start, end) = self.range()?;
        if row < start.row || row > end.row {
            return None;
        }
        if start.row == end.row {
            return Some((start.col, end.col));
        }
        if row == start.row {
            return Some((start.col, u16::MAX));
        }
        if row == end.row {
            return Some((0, end.col));
        }
        Some((0, u16::MAX))
    }
}

/// 按选区粒度（单字 / 双击选词 / 三击选逻辑行）计算 `pos` 所在的正文范围；无效位置或空行返回 None。
pub fn unit_text_range(
    layout: &BoundTodoLayout,
    pos: TodoTextPos,
    unit: SelectionUnit,
) -> Option<(TodoTextPos, TodoTextPos)> {
    match unit {
        SelectionUnit::Character => {
            let BoundTodoRow::Item { .. } = layout.rows.get(pos.row)? else {
                return None;
            };
            Some((pos, pos))
        }
        SelectionUnit::Word => {
            let BoundTodoRow::Item { text, .. } = layout.rows.get(pos.row)? else {
                return None;
            };
            let mut tokens: Vec<(u16, u16, crate::app::selection::CharClass)> = Vec::new();
            let mut x = 0u16;
            for ch in text.chars() {
                let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
                if width == 0 {
                    continue;
                }
                let end = x.saturating_add(width - 1);
                tokens.push((x, end, char_class(ch)));
                x = x.saturating_add(width);
            }
            if tokens.is_empty() {
                return None;
            }
            let idx = tokens
                .iter()
                .position(|(start, end, _)| *start <= pos.col && pos.col <= *end)
                .unwrap_or(tokens.len() - 1);
            let target_class = tokens[idx].2;
            let mut left = idx;
            while left > 0 && tokens[left - 1].2 == target_class {
                left -= 1;
            }
            let mut right = idx;
            while right + 1 < tokens.len() && tokens[right + 1].2 == target_class {
                right += 1;
            }
            Some((
                TodoTextPos::new(pos.row, tokens[left].0),
                TodoTextPos::new(pos.row, tokens[right].0),
            ))
        }
        SelectionUnit::Line => {
            let BoundTodoRow::Item { .. } = layout.rows.get(pos.row)? else {
                return None;
            };
            let mut start_row = pos.row;
            while start_row > 0 {
                let Some(BoundTodoRow::Item {
                    hard_break: false, ..
                }) = layout.rows.get(start_row)
                else {
                    break;
                };
                if !matches!(
                    layout.rows.get(start_row - 1),
                    Some(BoundTodoRow::Item { .. })
                ) {
                    break;
                }
                start_row -= 1;
            }
            let mut end_row = pos.row;
            while matches!(
                layout.rows.get(end_row + 1),
                Some(BoundTodoRow::Item {
                    hard_break: false,
                    ..
                })
            ) {
                end_row += 1;
            }
            let mut has_non_zero = false;
            let mut end_col = 0u16;
            for row_idx in start_row..=end_row {
                if let Some(BoundTodoRow::Item { text, .. }) = layout.rows.get(row_idx)
                    && let Some(last_col) = last_char_start_col(text)
                {
                    has_non_zero = true;
                    if row_idx == end_row {
                        end_col = last_col;
                    }
                }
            }
            if !has_non_zero {
                return None;
            }
            Some((
                TodoTextPos::new(start_row, 0),
                TodoTextPos::new(end_row, end_col),
            ))
        }
    }
}

/// 返回文本最后一个非零宽字符的起始显示列；空文本或全零宽文本返回 None。
fn last_char_start_col(text: &str) -> Option<u16> {
    let mut x = 0u16;
    let mut last = None;
    for ch in text.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if width == 0 {
            continue;
        }
        last = Some(x);
        x = x.saturating_add(width);
    }
    last
}

/// 提取选区文本（排除圆点前缀与缩进）。
///
/// 同一条目的软折行直接拼接；硬换行（条目首行、源文本 `\n` 之后）与聚合组新成员之间用 `\n`。
/// 延迟记账换行以消除从行尾留白起拖或拖入尾部空行产生的前导/尾随 `\n` 与纯 `"\n"` 幽灵选区，
/// 同时保留非空内容之间的显式空行（如 `"a\n\nb"`）。
pub fn selection_text(layout: &BoundTodoLayout, selection: &TodoBarSelection) -> Option<String> {
    let (start, end) = selection.range()?;
    let mut text = String::new();
    let mut has_output = false;
    let mut pending_breaks = 0usize;
    let mut previous: Option<usize> = None;
    for row in start.row..=end.row {
        let Some(BoundTodoRow::Item {
            text: content,
            hard_break,
            ..
        }) = layout.rows.get(row)
        else {
            continue;
        };
        let (lo, hi) = selection.row_range(row)?;
        let slice = cell_slice(content, lo, hi);
        let is_break = previous.is_some_and(|prev| *hard_break || row != prev + 1);
        previous = Some(row);
        if !has_output {
            if slice.is_empty() {
                continue;
            }
            text.push_str(&slice);
            has_output = true;
            continue;
        }
        if is_break {
            pending_breaks += 1;
        }
        if !slice.is_empty() {
            for _ in 0..pending_breaks {
                text.push('\n');
            }
            pending_breaks = 0;
            text.push_str(&slice);
        }
    }
    (!text.is_empty()).then_some(text)
}

/// 把文本列吸附到包含该列的字符起始列；落在行尾之后时返回行尾列。
///
/// 宽字符的右侧续格归并到首列，保证选区端点永远不会切在 UTF-8/显示宽度中间。
pub fn snap_col(text: &str, col: u16) -> u16 {
    let mut x = 0u16;
    for ch in text.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if width == 0 {
            continue;
        }
        if col < x.saturating_add(width) {
            return x;
        }
        x = x.saturating_add(width);
    }
    x
}

/// 取字符起始列落在 `lo..=hi` 内的字符；宽字符按首列归属，整字参与或整字排除。
///
/// 零宽字符（如 NFD 组合音标、Emoji 变体选择符 `U+FE0F`）归属于紧邻的前一个非零宽基字符。
pub fn cell_slice(text: &str, lo: u16, hi: u16) -> String {
    let mut out = String::new();
    let mut x = 0u16;
    let mut prev_included = false;
    for ch in text.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if width == 0 {
            if prev_included {
                out.push(ch);
            }
            continue;
        }
        let included = x >= lo && x <= hi;
        prev_included = included;
        if included {
            out.push(ch);
        }
        x = x.saturating_add(width);
    }
    out
}

#[cfg(test)]
mod tests;
