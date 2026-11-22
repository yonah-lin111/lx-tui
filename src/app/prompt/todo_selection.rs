//! Prompt 底部 Todo 栏正文选区：坐标只落在文本内容列上，树形连接符与缩进永不参与选词。
//!
//! 与 Prompt 编辑器的 [`crate::app::selection::Selection`] 相互独立：后者的行号是编辑器内容行，
//! 由 `AppState::selection` 承载；本模型的行号是 `BoundTodoLayout::rows` 下标，列号从正文
//! 文本起始列算起（`0` 即正文首列），因此滚动只改变绘制偏移，不会移动选区端点。

use unicode_width::UnicodeWidthChar;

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

/// 一次 Todo 正文拖选：两端都吸附到字符起始列，绑定变化后自动失效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoBarSelection {
    binding: PromptTodoBinding,
    anchor: TodoTextPos,
    cursor: TodoTextPos,
    dragging: bool,
}

impl TodoBarSelection {
    /// 以按下点为锚点开始一次选区（松开前的拖拽直接覆盖游标）。
    pub fn begin(binding: PromptTodoBinding, anchor: TodoTextPos) -> Self {
        Self {
            binding,
            anchor,
            cursor: anchor,
            dragging: true,
        }
    }

    /// 选区归属的 Todo 绑定。
    pub fn binding(&self) -> &PromptTodoBinding {
        &self.binding
    }

    /// 拖动端点扩展到新的正文位置。
    pub fn drag(&mut self, cursor: TodoTextPos) {
        self.cursor = cursor;
    }

    /// 鼠标松开：结束拖动，选区保留。
    pub fn finish(&mut self) {
        self.dragging = false;
    }

    /// 是否仍处于按住拖动状态。
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// 规范化后的包含范围（左上 -> 右下）；单击未拖动时为 None。
    pub fn range(&self) -> Option<(TodoTextPos, TodoTextPos)> {
        (self.anchor != self.cursor).then_some(if self.anchor <= self.cursor {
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

/// 提取选区文本（排除连接符与缩进）。
///
/// 同一条目的软折行直接拼接；硬换行（条目首行、源文本 `\n` 之后）与聚合组新成员之间用 `\n`。
pub fn selection_text(layout: &BoundTodoLayout, selection: &TodoBarSelection) -> Option<String> {
    let (start, end) = selection.range()?;
    let mut text = String::new();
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
        if let Some(previous) = previous
            && (*hard_break || row != previous + 1)
        {
            text.push('\n');
        }
        text.push_str(&cell_slice(content, lo, hi));
        previous = Some(row);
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
pub fn cell_slice(text: &str, lo: u16, hi: u16) -> String {
    let mut out = String::new();
    let mut x = 0u16;
    for ch in text.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        if x >= lo && x <= hi {
            out.push(ch);
        }
        x = x.saturating_add(width);
    }
    out
}

#[cfg(test)]
mod tests;
