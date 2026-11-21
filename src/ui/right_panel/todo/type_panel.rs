//! `-` Todo 类型命令面板：几何、命中与渲染。
//!
//! 面板贴在编辑行下方（下方空间不足时改为上方），绝不覆盖编辑行本身；
//! 矩形夹在列表可见区内，最大 7 行候选，溢出时右缘绘制 thumb-only 滚动条。
//! 渲染只读状态：命中与绘制共用 [`type_panel_rect`] / [`type_panel_row_at`]。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::widgets::{Block, BorderType, Widget};
use unicode_width::UnicodeWidthStr;

use crate::app::state::AppState;
use crate::config::todo::TodoTypeEntry;
use crate::ui::widgets::{border_text, clear, scrollbar};
use crate::ui::{style, text};

use super::{TYPE_PANEL_MAX_ROWS, effective_list_rect, layout_visible_items, row_text_x_for};

/// 面板最大宽度（列，含边框）。
const MAX_WIDTH: u16 = 34;
/// 面板最小宽度（列，含边框）：放得下标题与左右边框。
const MIN_WIDTH: u16 = 12;
/// 内容和内边距之外的边框列数。
const BORDER_COLUMNS: u16 = 2;
/// 候选圆点与名称之间的间隔（列）。
const MARKER_GAP: u16 = 1;

/// 面板矩形；未打开、编辑行不可见或空间不足时返回 None。
pub fn type_panel_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if !state.todo.type_panel_open() {
        return None;
    }
    let list = effective_list_rect(panel, state);
    if list.width < MIN_WIDTH || list.height < 3 {
        return None;
    }
    let layout = layout_visible_items(panel, state);
    let edit = state.todo.editing()?;
    let display = match &edit.target {
        None => edit.at,
        Some(id) => state.todo.items().iter().position(|item| item.id == *id)?,
    };
    let item = layout.items.iter().find(|item| item.display == display)?;
    let candidates = state.todo.type_panel_candidates().len();
    let rows = u16::try_from(candidates.clamp(1, TYPE_PANEL_MAX_ROWS)).unwrap_or(1);
    let needed = rows.saturating_add(BORDER_COLUMNS);
    let anchor_bottom = item.y.saturating_add(item.rendered_rows);
    let below = list.bottom().saturating_sub(anchor_bottom);
    let above = item.y.saturating_sub(list.y);
    let place_below = below >= needed || below >= above;
    let space = if place_below { below } else { above };
    let height = needed.min(space);
    if height < 3 {
        return None;
    }
    let width = MAX_WIDTH.min(list.width);
    let grouped = item.role.is_grouped();
    let anchor_x = row_text_x_for(list, grouped);
    let x = anchor_x.clamp(list.x, list.right().saturating_sub(width));
    let y = if place_below {
        anchor_bottom
    } else {
        item.y.saturating_sub(height)
    };
    Some(Rect::new(x, y, width, height))
}

/// 面板实际可见候选行数（无面板时为 None）。
pub fn type_panel_visible_rows(panel: Rect, state: &AppState) -> Option<usize> {
    let rect = type_panel_rect(panel, state)?;
    Some(usize::from(rect.height.saturating_sub(BORDER_COLUMNS)).max(1))
}

/// 面板内容区（边框内）。
fn inner_rect(rect: Rect) -> Rect {
    Rect {
        x: rect.x.saturating_add(1),
        y: rect.y.saturating_add(1),
        width: rect.width.saturating_sub(BORDER_COLUMNS),
        height: rect.height.saturating_sub(BORDER_COLUMNS),
    }
}

/// 面板视口起点（按实际可见行数钳制）。
fn viewport_start(state: &AppState, visible: usize) -> usize {
    let len = state.todo.type_panel_candidates().len();
    state
        .todo
        .type_panel_scroll()
        .min(len.saturating_sub(visible.max(1)))
}

/// 命中的候选下标（过滤结果中的全局位置）。
pub fn type_panel_row_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let rect = type_panel_rect(panel, state)?;
    let inner = inner_rect(rect);
    if !inner.contains((column, row).into()) {
        return None;
    }
    let candidates = state.todo.type_panel_candidates();
    let visible = usize::from(inner.height).max(1);
    if candidates.len() > visible && column >= inner.right().saturating_sub(1) {
        // 右缘一列是滚动条轨道，不参与候选命中。
        return None;
    }
    let start = viewport_start(state, visible);
    let index = start.saturating_add(usize::from(row.saturating_sub(inner.y)));
    (index < candidates.len()).then_some(index)
}

/// 绘制面板：清底、方角边框、`Todo Types` 标题、候选行、空态与滚动条。
pub fn render(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let Some(rect) = type_panel_rect(panel, state) else {
        return;
    };
    clear::render_buffer(buf, rect);
    buf.set_style(rect, style::overlay_panel());
    Block::bordered()
        .border_type(BorderType::Plain)
        .border_style(style::border(false))
        .render(rect, buf);
    if rect.width >= MIN_WIDTH {
        border_text::paint_left_spans(
            buf,
            rect.x.saturating_add(1),
            rect.y,
            rect.right().saturating_sub(1),
            &[(text::TODO_TYPE_PANEL_TITLE, style::border_title())],
        );
    }
    let inner = inner_rect(rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let candidates = state.todo.type_panel_candidates();
    if candidates.is_empty() {
        buf.set_stringn(
            inner.x.saturating_add(1),
            inner.y,
            text::TODO_TYPE_PANEL_EMPTY,
            usize::from(inner.width.saturating_sub(1)),
            style::muted(),
        );
        return;
    }
    let visible = usize::from(inner.height).max(1);
    let start = viewport_start(state, visible);
    let overflow = candidates.len() > visible;
    let content_width = inner.width.saturating_sub(u16::from(overflow));
    let active = state.todo.type_panel_active();
    for (offset, entry) in candidates.iter().skip(start).take(visible).enumerate() {
        let row = Rect::new(
            inner.x,
            inner
                .y
                .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX)),
            content_width,
            1,
        );
        let highlighted = start.saturating_add(offset) == active;
        let base = if highlighted {
            buf.set_style(row, style::overlay_selection());
            style::overlay_selection()
        } else {
            style::overlay_panel()
        };
        render_row(buf, row, entry, base);
    }
    if overflow {
        let bar = scrollbar::layout(inner, candidates.len(), visible, start);
        if let Some(bar) = bar {
            scrollbar::render_buffer_with_base(buf, &bar, style::overlay_panel());
        }
    }
}

/// 单行候选：类型色圆点 + 名称，右端可选 `built-in` / `custom` 压暗标签。
fn render_row(buf: &mut Buffer, row: Rect, entry: &TodoTypeEntry, base: Style) {
    if row.width == 0 {
        return;
    }
    let marker_style = base.patch(style::todo_type_swatch(entry.color));
    let marker_width = u16::try_from(text::TODO_TYPE_PANEL_MARKER.width()).unwrap_or(1);
    buf.set_stringn(
        row.x,
        row.y,
        text::TODO_TYPE_PANEL_MARKER,
        usize::from(marker_width.min(row.width)),
        marker_style,
    );
    let name_x = row
        .x
        .saturating_add(marker_width)
        .saturating_add(MARKER_GAP);
    let tag = if entry.builtin {
        text::TODO_TYPE_PANEL_BUILTIN
    } else {
        text::TODO_TYPE_PANEL_CUSTOM
    };
    let tag_width = u16::try_from(tag.width()).unwrap_or(u16::MAX);
    let tag_x = row.right().saturating_sub(tag_width);
    let name_limit = if tag_x > name_x {
        tag_x.saturating_sub(name_x).saturating_sub(1)
    } else {
        row.right().saturating_sub(name_x)
    };
    if name_limit > 0 {
        buf.set_stringn(
            name_x,
            row.y,
            &entry.name,
            usize::from(name_limit),
            base.patch(style::todo_type_swatch(entry.color)),
        );
    }
    if tag_x > name_x {
        buf.set_stringn(
            tag_x,
            row.y,
            tag,
            usize::from(tag_width.min(row.right().saturating_sub(tag_x))),
            base.patch(style::muted()),
        );
    }
}
