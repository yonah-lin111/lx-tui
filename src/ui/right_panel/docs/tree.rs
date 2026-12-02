//! Docs 树视图渲染与坐标命中：常显搜索框、分割线、3 层树连接符、拖拽落点反显与空态。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::docs::{DocsDropHit, DocsPanel, DocsRow, DocsRowKind};
use crate::app::state::{DocsDrag, DocsDropMark};
use crate::ui::{style, text, widgets};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragRow {
    None,
    Source,
    Target,
}

/// 渲染 Docs 树视图；返回聚焦态下搜索框的硬件光标位置。
pub fn render(
    area: Rect,
    buf: &mut Buffer,
    panel: &DocsPanel,
    focused: bool,
    hover: Option<usize>,
    drag: Option<DocsDrag>,
) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let cursor = paint_search_row(buf, area, panel);
    if area.height <= 1 {
        return cursor;
    }
    paint_divider(buf, area, area.y + 1, focused);
    if area.height <= 2 {
        return cursor;
    }
    let rows_area = Rect {
        y: area.y + 2,
        height: area.height - 2,
        ..area
    };
    let rows = panel.rows();
    let scroll = effective_scroll(panel, rows.len());
    let drop_mark = drag
        .map(|drag| drag.drop_mark)
        .unwrap_or(DocsDropMark::None);
    for (index, row) in rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(usize::from(rows_area.height))
    {
        let drag_row = if drag.is_none_or(|d| !d.dragging) {
            DragRow::None
        } else if drag.is_some_and(|d| d.dragging && d.from_row == index) {
            DragRow::Source
        } else if drop_mark == DocsDropMark::Row(index) {
            DragRow::Target
        } else {
            DragRow::None
        };
        let prefix = tree_prefix(&rows, index);
        let searching = !panel.search.text().trim().is_empty();
        let expanded = row.kind == DocsRowKind::Folder
            && (!panel
                .tree
                .folder_of_row(*row)
                .is_some_and(|folder| folder.collapsed)
                || searching);
        paint_row(
            buf,
            rows_area,
            rows_area.y + (index - scroll) as u16,
            panel,
            *row,
            index == panel.selected,
            drag.is_none_or(|d| !d.dragging) && hover == Some(index),
            drag_row,
            &prefix,
            expanded,
        );
    }
    if rows.is_empty() && rows_area.height >= 1 {
        let empty = if panel.search.text().trim().is_empty() {
            text::DOCS_TREE_EMPTY
        } else {
            text::DOCS_TREE_NO_MATCHES
        };
        let text_w = u16::try_from(empty.width()).unwrap_or(u16::MAX);
        let x = rows_area
            .x
            .saturating_add(rows_area.width.saturating_sub(text_w) / 2);
        paint_text(
            buf,
            x,
            rows_area.y,
            empty,
            style::muted(),
            rows_area.right(),
        );
    }
    if drop_mark == DocsDropMark::Root && !rows.is_empty() {
        let blank = rows.len().saturating_sub(scroll);
        if blank < usize::from(rows_area.height) {
            let y = rows_area.y + blank as u16;
            fill_row(buf, rows_area, y);
            paint_text(
                buf,
                rows_area.x,
                y,
                text::PROMPT_TREE_DROP_ROOT,
                style::text().patch(style::selection()),
                rows_area.right(),
            );
        }
    }
    cursor
}

/// 命中可见行索引（`panel.rows` 下标）；搜索框/分割线行、区域外或超出末行返回 None。
pub fn row_at(area: Rect, panel: &DocsPanel, column: u16, row: u16) -> Option<usize> {
    if !area.contains((column, row).into()) {
        return None;
    }
    let rows_y = area.y.saturating_add(2);
    if row < rows_y {
        return None;
    }
    let rows_len = panel.rows().len();
    let index = effective_scroll(panel, rows_len) + usize::from(row - rows_y);
    (index < rows_len).then_some(index)
}

/// 拖拽指针落点。
pub fn drop_hit_at(area: Rect, panel: &DocsPanel, column: u16, row: u16) -> DocsDropHit {
    if !area.contains((column, row).into()) {
        return DocsDropHit::Outside;
    }
    let rows_y = area.y.saturating_add(2);
    if row < rows_y {
        return DocsDropHit::Outside;
    }
    let rows_len = panel.rows().len();
    let index = effective_scroll(panel, rows_len) + usize::from(row - rows_y);
    if index < rows_len {
        DocsDropHit::Row(index)
    } else {
        DocsDropHit::Root
    }
}

/// 搜索框点击列对应的全文字符索引。
pub fn search_char_at(area: Rect, panel: &DocsPanel, column: u16, row: u16) -> Option<usize> {
    if !area.contains((column, row).into()) || row != area.y {
        return None;
    }
    let text_x = area
        .x
        .saturating_add(width_of(text::INPUT_PREFIX_ICON) as u16)
        .saturating_add(1);
    if column < text_x {
        return None;
    }
    let width = usize::from(area.right().saturating_sub(text_x));
    Some(widgets::input::char_index_at_col(
        panel.search.text(),
        panel.search.cursor(),
        width,
        column - text_x,
    ))
}

/// 搜索框拖拽列对应的全文字符索引：左越界钳到 `0`，右越界钳到文本末尾。
pub fn search_char_at_clamped(area: Rect, panel: &DocsPanel, column: u16) -> Option<usize> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let text_x = area
        .x
        .saturating_add(width_of(text::INPUT_PREFIX_ICON) as u16)
        .saturating_add(1);
    if column < text_x {
        return Some(0);
    }
    if column >= area.right() {
        return Some(panel.search.text().chars().count());
    }
    let width = usize::from(area.right().saturating_sub(text_x));
    Some(widgets::input::char_index_at_col(
        panel.search.text(),
        panel.search.cursor(),
        width,
        column - text_x,
    ))
}

fn paint_divider(buf: &mut Buffer, area: Rect, y: u16, focused: bool) {
    let divider_style = style::border(focused);
    let left_join = area.x.saturating_sub(1);
    for x in left_join..=area.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            let symbol = if x == left_join && left_join < area.x {
                text::DIVIDER_LEFT_JOIN
            } else {
                text::DIVIDER_MID
            };
            cell.set_symbol(symbol);
            cell.set_style(divider_style);
        }
    }
    if let Some(cell) = buf.cell_mut((area.right().saturating_add(1), y)) {
        cell.reset();
        cell.set_symbol(text::DIVIDER_RIGHT_JOIN);
        cell.set_style(divider_style);
    }
}

fn paint_search_row(buf: &mut Buffer, area: Rect, panel: &DocsPanel) -> Option<(u16, u16)> {
    let mut x = paint_text(
        buf,
        area.x,
        area.y,
        text::INPUT_PREFIX_ICON,
        style::accent(),
        area.right(),
    );
    x = paint_text(buf, x, area.y, " ", style::text(), area.right());
    let width = usize::from(area.right().saturating_sub(x));
    let input = widgets::input::view(panel.search.text(), panel.search.cursor(), width);
    if panel.search.text().is_empty() {
        paint_text(
            buf,
            x,
            area.y,
            text::DOCS_TREE_SEARCH_PLACEHOLDER,
            style::muted(),
            area.right(),
        );
    } else {
        for span in widgets::input::build_styled_spans(
            input.visible,
            input.start_char,
            panel.search.selection(),
        ) {
            x = paint_text(
                buf,
                x,
                area.y,
                span.content.as_ref(),
                span.style,
                area.right(),
            );
        }
    }
    if width == 0 {
        return None;
    }
    let cursor_x = area
        .x
        .saturating_add(width_of(text::INPUT_PREFIX_ICON) as u16)
        .saturating_add(1)
        .saturating_add(input.cursor_col);
    (cursor_x < area.right()).then_some((cursor_x, area.y))
}

#[allow(clippy::too_many_arguments)]
fn paint_row(
    buf: &mut Buffer,
    area: Rect,
    y: u16,
    panel: &DocsPanel,
    row: DocsRow,
    selected: bool,
    hovered: bool,
    drag_row: DragRow,
    prefix: &str,
    expanded: bool,
) {
    let highlighted = hovered || drag_row == DragRow::Target;
    let highlight = if highlighted {
        style::selection()
    } else if drag_row == DragRow::Source {
        style::muted()
    } else {
        Style::default()
    };
    if highlighted {
        fill_row(buf, area, y);
    }
    let base = style::text().patch(highlight);
    let sub = style::muted().patch(highlight);
    let accent = highlight.patch(style::accent());
    let muted = style::muted().patch(highlight);
    let mut x = area.x;
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    x = paint_text(buf, x, y, &marker, base, area.right());
    if !prefix.is_empty() {
        x = paint_text(buf, x, y, prefix, sub, area.right());
    }
    match row.kind {
        DocsRowKind::Folder => {
            let Some(folder) = panel.tree.folder_of_row(row) else {
                return;
            };
            let triangle = if expanded {
                text::PROMPT_TREE_EXPANDED
            } else {
                text::PROMPT_TREE_COLLAPSED
            };
            x = paint_text(buf, x, y, triangle, accent, area.right());
            x = paint_text(buf, x, y, " ", base, area.right());
            let max = usize::from(area.right().saturating_sub(x));
            paint_name(buf, x, y, &folder.name, base, max, area.right());
        }
        DocsRowKind::Item => {
            let Some(item) = panel.tree.item_of_row(row) else {
                return;
            };
            x = paint_text(buf, x, y, text::PROMPT_TREE_ITEM_ICON, muted, area.right());
            x = paint_text(buf, x, y, " ", base, area.right());
            let max = usize::from(area.right().saturating_sub(x));
            paint_name(buf, x, y, &item.name, base, max, area.right());
        }
    }
}

fn tree_prefix(rows: &[DocsRow], index: usize) -> String {
    let depth = rows[index].depth;
    if depth == 0 {
        return String::new();
    }
    let mut prefix = String::new();
    for level in 1..depth {
        let ancestor = rows[..index].iter().rposition(|row| row.depth == level);
        let last = ancestor.is_none_or(|ancestor| last_sibling(rows, ancestor));
        prefix.push_str(if last { "   " } else { "│  " });
    }
    prefix.push_str(if last_sibling(rows, index) {
        text::PROMPT_TREE_LAST
    } else {
        text::PROMPT_TREE_MIDDLE
    });
    prefix.push(' ');
    prefix
}

fn last_sibling(rows: &[DocsRow], index: usize) -> bool {
    let depth = rows[index].depth;
    for row in &rows[index + 1..] {
        if row.depth < depth {
            return true;
        }
        if row.depth == depth {
            return false;
        }
    }
    true
}

fn effective_scroll(panel: &DocsPanel, rows_len: usize) -> usize {
    panel.scroll.min(rows_len.saturating_sub(1))
}

fn fill_row(buf: &mut Buffer, area: Rect, y: u16) {
    let bg = style::selection();
    for x in area.x..area.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(bg);
        }
    }
}

fn paint_name(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    name: &str,
    style: Style,
    max_width: usize,
    right: u16,
) -> u16 {
    if max_width == 0 {
        return x;
    }
    let clipped = text::truncate_to_width(name, max_width);
    paint_text(buf, x, y, &clipped, style, right)
}

fn paint_text(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    text_str: &str,
    style: Style,
    right: u16,
) -> u16 {
    for ch in text_str.chars() {
        let w = ch.width().unwrap_or(0);
        if w == 0 {
            continue;
        }
        if x.saturating_add(w as u16) > right {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(style);
        }
        x = x.saturating_add(w as u16);
    }
    x
}

fn width_of(text_str: &str) -> usize {
    text_str.width()
}
