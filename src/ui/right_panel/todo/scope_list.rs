//! Todo 作用域列表管理视图渲染与坐标命中：搜索框、分割线、置顶 Global、工作区列表、计数与滚动条。
//!
//! 视觉与交互对齐 `prompt::tree` 与 `left_panel::history`；本模块只读状态，无 IO、不改状态。

use ratatui::Frame;
use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::todo::{TodoScopeRow, TodoViewMode};
use crate::app::state::{AppState, RightTab};
use crate::ui::{style, text, widgets};

/// 搜索框 + 分割线占用的固定行数。
const HEADER_ROWS: u16 = 2;

/// 列表条目区矩形（扣除顶部搜索框与分割线 2 行）。
fn list_rect(panel: Rect) -> Option<Rect> {
    let body = super::body_rect(panel);
    (body.width > 0 && body.height > HEADER_ROWS).then(|| {
        Rect::new(
            body.x,
            body.y.saturating_add(HEADER_ROWS),
            body.width,
            body.height.saturating_sub(HEADER_ROWS),
        )
    })
}

/// 列表管理视图的可见条目行数。
pub fn visible_rows(panel: Rect) -> usize {
    list_rect(panel).map_or(0, |rect| usize::from(rect.height))
}

/// 计算列表管理视图滚动条布局（无溢出或过窄时为 None）。
fn scrollbar_for_count(
    list: Rect,
    total: usize,
    scroll: usize,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if list.width < 2 {
        return None;
    }
    let visible = usize::from(list.height);
    let max_scroll = total.saturating_sub(visible.max(1));
    widgets::scrollbar::layout(list, total, visible, scroll.min(max_scroll))
}

/// 列表管理视图滚动条几何（仅 `Todo` 页且处于 `ScopeList` 视图、容器未折叠时生效）。
pub fn scrollbar(panel: Rect, state: &AppState) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if panel.width <= crate::tiling::COLLAPSED_STRIP || panel.height == 0 {
        return None;
    }
    let collapsed = state.prompt_collapsed
        && state.compact_restore.is_none()
        && state.compact_panel() != Some(crate::app::state::CompactPanel::Right);
    if state.right_tab != RightTab::Todo
        || collapsed
        || state.todo.view_mode() != TodoViewMode::ScopeList
    {
        return None;
    }
    let list = list_rect(panel)?;
    let total = crate::app::update::build_todo_scope_rows(state).len();
    scrollbar_for_count(list, total, state.todo.scope_list.scroll)
}

/// 搜索框点击列对应的全文字符索引；非搜索框行、超矮隐藏或落在 `>` 前缀区返回 None。
pub fn search_char_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    if state.todo.view_mode() != TodoViewMode::ScopeList {
        return None;
    }
    super::super::geometry::header_rect(panel)?;
    let body = super::body_rect(panel);
    if body.width == 0 || body.height == 0 || !body.contains((column, row).into()) || row != body.y
    {
        return None;
    }
    let search = &state.todo.scope_list.search;
    super::super::prompt::tree::input_char_at(body, search.text(), search.cursor(), column)
}

/// 搜索框拖拽选区时的列坐标换算（超矮隐藏返回 None；拖到左侧 `>` 前缀时钳制到 `0`，越过右缘钳制到可见末尾）。
pub fn search_drag_char_at(panel: Rect, state: &AppState, column: u16) -> Option<usize> {
    if state.todo.view_mode() != TodoViewMode::ScopeList {
        return None;
    }
    super::super::geometry::header_rect(panel)?;
    let body = super::body_rect(panel);
    if body.width == 0 || body.height == 0 {
        return None;
    }
    let search = &state.todo.scope_list.search;
    Some(
        super::super::prompt::tree::input_char_at(body, search.text(), search.cursor(), column)
            .unwrap_or(0),
    )
}

/// 命中列表管理视图中的可见作用域行下标（已排除搜索框、分割线与滚动条列）。
pub fn row_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    if state.todo.view_mode() != TodoViewMode::ScopeList {
        return None;
    }
    let list = list_rect(panel)?;
    let rows = crate::app::update::build_todo_scope_rows(state);
    let sb = scrollbar_for_count(list, rows.len(), state.todo.scope_list.scroll);
    let content = match sb {
        Some(_) => Rect {
            width: list.width.saturating_sub(1),
            ..list
        },
        None => list,
    };
    if content.width == 0 || !content.contains((column, row).into()) {
        return None;
    }
    let visible = usize::from(content.height);
    let scroll = state
        .todo
        .scope_list
        .scroll
        .min(rows.len().saturating_sub(visible.max(1)));
    let index = scroll.saturating_add(usize::from(row - content.y));
    (index < rows.len()).then_some(index)
}

/// 渲染列表管理视图（搜索框 + 分割线 + 作用域行 + 滚动条）；返回搜索框硬件光标位置。
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) -> Option<(u16, u16)> {
    let body = super::body_rect(area);
    if body.width == 0 || body.height == 0 {
        return None;
    }
    let focused = state.todo_focused();
    let cursor = paint_search_row(frame.buffer_mut(), body, state);
    if body.height <= 1 {
        return cursor;
    }
    super::prompt::render_rule(area, body.y + 1, frame.buffer_mut(), focused);
    let Some(list) = list_rect(area) else {
        return cursor;
    };
    let rows = crate::app::update::build_todo_scope_rows(state);
    let sb = scrollbar_for_count(list, rows.len(), state.todo.scope_list.scroll);
    let rows_area = match &sb {
        Some(_) => Rect {
            width: list.width.saturating_sub(1),
            ..list
        },
        None => list,
    };

    let buf = frame.buffer_mut();
    if rows.is_empty() {
        if rows_area.height >= 1 && rows_area.width > 0 {
            let empty = text::TODO_SCOPE_NO_MATCHES;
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
    } else {
        let visible = usize::from(rows_area.height);
        let max_scroll = rows.len().saturating_sub(visible.max(1));
        let scroll = state.todo.scope_list.scroll.min(max_scroll);
        let selected = state.todo.scope_list.selected.min(rows.len() - 1);
        for (index, row) in rows.iter().enumerate().skip(scroll).take(visible) {
            let y = rows_area.y + (index - scroll) as u16;
            paint_scope_row(
                buf,
                rows_area,
                y,
                row,
                index == selected,
                state.todo.scope_list.hover == Some(index),
            );
        }
    }

    if let Some(bar) = &sb {
        widgets::scrollbar::render(frame, bar);
    }
    cursor
}

/// 绘制顶部搜索框行：`> ` 前缀 + 单行输入视口；返回硬件光标坐标。
fn paint_search_row(buf: &mut Buffer, body: Rect, state: &AppState) -> Option<(u16, u16)> {
    let mut x = paint_text(
        buf,
        body.x,
        body.y,
        text::INPUT_PREFIX_ICON,
        style::accent(),
        body.right(),
    );
    x = paint_text(buf, x, body.y, " ", style::text(), body.right());
    let width = usize::from(body.right().saturating_sub(x));
    if width == 0 {
        return None;
    }
    let search = &state.todo.scope_list.search;
    let input = widgets::input::view(search.text(), search.cursor(), width);
    if search.text().is_empty() {
        paint_text(
            buf,
            x,
            body.y,
            text::TODO_SCOPE_SEARCH_PLACEHOLDER,
            style::muted(),
            body.right(),
        );
    } else {
        let mut text_x = x;
        for span in
            widgets::input::build_styled_spans(input.visible, input.start_char, search.selection())
        {
            text_x = paint_text(
                buf,
                text_x,
                body.y,
                span.content.as_ref(),
                span.style,
                body.right(),
            );
        }
    }
    let cursor_x = x
        .saturating_add(input.cursor_col)
        .min(body.right().saturating_sub(1));
    Some((cursor_x, body.y))
}

/// 绘制单行作用域项：
/// `[marker 2 cols] [label (truncated)] [optional " (closed)" muted] [optional " ●" accent] [right-aligned "{open}/{total}" muted]`
fn paint_scope_row(
    buf: &mut Buffer,
    area: Rect,
    y: u16,
    row: &TodoScopeRow,
    selected: bool,
    hovered: bool,
) {
    if area.width == 0 {
        return;
    }
    let highlight = if hovered {
        fill_row(buf, area, y);
        style::selection()
    } else {
        Style::default()
    };
    let base = style::text().patch(highlight);
    let muted = style::muted().patch(highlight);
    let accent = highlight.patch(style::accent());
    let label_style = if row.is_remote {
        highlight.patch(style::workspace_remote())
    } else {
        base
    };

    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let mut x = paint_text(buf, area.x, y, &marker, base, area.right());
    if row.is_remote {
        let remote_prefix = format!("{} ", text::WORKSPACE_REMOTE_ICON);
        x = paint_text(buf, x, y, &remote_prefix, label_style, area.right());
    }

    let count_text = format!("{}/{}", row.open_count, row.total_count);
    let count_w = u16::try_from(count_text.width()).unwrap_or(u16::MAX);
    let count_x = area.right().saturating_sub(count_w);
    let text_right = if count_w > 0 && count_x > x.saturating_add(1) {
        paint_text(buf, count_x, y, &count_text, muted, area.right());
        count_x.saturating_sub(1)
    } else {
        area.right()
    };

    let avail = usize::from(text_right.saturating_sub(x));
    if avail == 0 {
        return;
    }
    let mark = if row.current {
        text::TODO_SCOPE_CURRENT_MARK
    } else {
        ""
    };
    let closed = if row.closed {
        text::TODO_SCOPE_CLOSED_TAG
    } else {
        ""
    };
    let mark_w = mark.width();
    let closed_w = closed.width();
    let (label_budget, draw_closed, draw_mark) = if avail > mark_w + closed_w {
        (avail - mark_w - closed_w, row.closed, row.current)
    } else if avail > mark_w {
        (avail - mark_w, false, row.current)
    } else {
        (avail, false, false)
    };
    let mut next_x = paint_name(buf, x, y, &row.label, label_style, label_budget, text_right);
    if draw_closed {
        next_x = paint_text(buf, next_x, y, closed, muted, text_right);
    }
    if draw_mark {
        paint_text(buf, next_x, y, mark, accent, text_right);
    }
}

fn fill_row(buf: &mut Buffer, area: Rect, y: u16) {
    let highlight = style::selection();
    for x in area.x..area.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(' ');
            cell.set_style(highlight);
        }
    }
}

fn paint_text(
    buf: &mut Buffer,
    start_x: u16,
    y: u16,
    content: &str,
    cell_style: Style,
    right: u16,
) -> u16 {
    let mut x = start_x;
    for ch in content.chars() {
        let width = ch.width().unwrap_or(0) as u16;
        if width == 0 {
            continue;
        }
        if x.saturating_add(width) > right {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(cell_style);
            cell.set_diff_option(CellDiffOption::None);
        }
        for offset in 1..width {
            if let Some(trailing) = buf.cell_mut((x.saturating_add(offset), y)) {
                trailing.reset();
                trailing.set_char(' ');
                trailing.set_style(cell_style);
                trailing.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(width);
    }
    x
}

fn paint_name(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    name: &str,
    cell_style: Style,
    max_width: usize,
    right: u16,
) -> u16 {
    if max_width == 0 {
        return x;
    }
    if name.width() <= max_width {
        return paint_text(buf, x, y, name, cell_style, right);
    }
    if max_width == 1 {
        return paint_text(buf, x, y, "…", cell_style, right);
    }
    let truncated: String = name
        .chars()
        .scan(0usize, |width, ch| {
            let cell = ch.width().unwrap_or(0);
            if *width + cell > max_width - 1 {
                return None;
            }
            *width += cell;
            Some(ch)
        })
        .collect();
    let next = paint_text(buf, x, y, &truncated, cell_style, right);
    paint_text(buf, next, y, "…", cell_style, right)
}

#[cfg(test)]
mod tests;
