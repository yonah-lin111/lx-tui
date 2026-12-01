//! 侧栏工作区历史列表渲染与鼠标命中：顶部搜索框 + 分割线 + Git 树形历史条目 + 滚动条。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AppState, WorkspaceMode};
use crate::ui::{layout, style, text, widgets};

use super::WORKSPACE_ITEM_INDENT;

/// 列表顶部固定行数（搜索框 + 分割线）。
const LIST_HEADER_HEIGHT: u16 = 2;

/// 渲染工作区历史列表；当侧栏聚焦时返回搜索框硬件光标位置。
pub fn render(frame: &mut Frame<'_>, area: Rect, state: &AppState) -> Option<(u16, u16)> {
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let buf = frame.buffer_mut();
    let cursor = paint_search_row(buf, area, state);
    if area.height <= 1 {
        return cursor.filter(|_| state.sidebar_focused());
    }
    paint_divider(buf, area, area.y + 1, state.sidebar_focused());
    if area.height <= LIST_HEADER_HEIGHT {
        return cursor.filter(|_| state.sidebar_focused());
    }
    let list_area = Rect {
        y: area.y + LIST_HEADER_HEIGHT,
        height: area.height - LIST_HEADER_HEIGHT,
        ..area
    };
    let scrollbar = scrollbar_for(list_area, state);
    let rows_area = match &scrollbar {
        Some(_) => Rect {
            width: list_area.width.saturating_sub(1),
            ..list_area
        },
        None => list_area,
    };
    paint_rows(frame.buffer_mut(), rows_area, state);
    if let Some(scrollbar) = &scrollbar {
        widgets::scrollbar::render(frame, scrollbar);
    }
    cursor.filter(|_| state.sidebar_focused())
}

/// 绘制顶部搜索框行：`> ` 前缀 + 单行输入视口；返回硬件光标坐标。
fn paint_search_row(buf: &mut Buffer, area: Rect, state: &AppState) -> Option<(u16, u16)> {
    let panel = &state.workspace_history;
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
            text::WORKSPACE_HISTORY_SEARCH_PLACEHOLDER,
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
    Some((
        area.x
            .saturating_add(width_of(text::INPUT_PREFIX_ICON) as u16)
            .saturating_add(1)
            .saturating_add(input.cursor_col)
            .min(area.right().saturating_sub(1).max(area.x)),
        area.y,
    ))
}

/// 绘制搜索框下方分割线：两端 `├` / `┤` 衔接侧栏左右边框。
fn paint_divider(buf: &mut Buffer, area: Rect, y: u16, focused: bool) {
    let divider_style = style::border(focused);
    let left_join = area.x.saturating_sub(1);
    if left_join < area.x
        && let Some(cell) = buf.cell_mut((left_join, y))
    {
        cell.reset();
        cell.set_symbol(text::DIVIDER_LEFT_JOIN);
        cell.set_style(divider_style);
    }
    for x in area.x..area.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_symbol(text::DIVIDER_MID);
            cell.set_style(divider_style);
        }
    }
    if let Some(cell) = buf.cell_mut((area.right(), y)) {
        cell.reset();
        cell.set_symbol(text::DIVIDER_RIGHT_JOIN);
        cell.set_style(divider_style);
    }
}

/// 绘制历史工作区树形条目列表；路径不存在的条目使用 `style::error()` 异色高亮。
fn paint_rows(buf: &mut Buffer, rows_area: Rect, state: &AppState) {
    if rows_area.width == 0 || rows_area.height == 0 {
        return;
    }
    let panel = &state.workspace_history;
    let rows = panel.visible_rows();
    if rows.is_empty() {
        let empty = if panel.search.text().trim().is_empty() {
            text::WORKSPACE_HISTORY_EMPTY
        } else {
            text::WORKSPACE_HISTORY_NO_MATCHES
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
        return;
    }
    let max_scroll = rows.len().saturating_sub(usize::from(rows_area.height));
    let scroll = panel.scroll.min(max_scroll);
    let selected = panel.selected.min(rows.len().saturating_sub(1));
    let drag_block = panel
        .drag
        .map(|index| panel.drag_block(index))
        .unwrap_or_default();
    for (vis_row, row) in rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(usize::from(rows_area.height))
    {
        let Some(entry) = panel.entries.get(row.index) else {
            continue;
        };
        let y = rows_area.y + (vis_row - scroll) as u16;
        let dragging = panel.dragging && drag_block.contains(&row.index);
        let hovered = panel.hover == Some(vis_row);
        let highlight = if dragging || hovered {
            fill_row(buf, rows_area, y);
            style::selection()
        } else {
            Style::default()
        };
        // 磁盘路径已不存在的条目使用红色（style::error()），hover 时只借用选中底色、保留红色前景；
        // 存在的 git worktree 子项分支名与 Active 列表一致使用非加粗青色，树连接符 `├─`/`└─` 固定暗灰。
        let is_remote = entry.is_remote();
        let remote_style = if entry.exists {
            highlight.patch(style::workspace_remote())
        } else {
            highlight.patch(style::error())
        };
        let base_style = if entry.exists {
            style::text().patch(highlight)
        } else {
            highlight.patch(style::error())
        };
        let item_style = if is_remote {
            remote_style
        } else if entry.exists && row.child {
            highlight.patch(style::workspace_worktree())
        } else {
            base_style
        };
        // 组父项之外的工作区条目一律用 `•`（远程工作区用 `◈`）：普通顶层项占分组箭头列，linked 子项跟在连接符后。
        // 历史列表没有激活工作区概念，标记恒压暗；树形连接符 `├─`/`└─` 固定暗灰，不随路径是否存在变色。
        let flat_item = !row.parent && !row.child;
        let prefix_style = if is_remote {
            remote_style
        } else if row.child {
            highlight.patch(style::muted_on_border())
        } else if row.parent && entry.exists {
            highlight.patch(style::accent())
        } else if flat_item && entry.exists {
            highlight.patch(style::muted_on_border())
        } else {
            item_style
        };
        let mark_style = if entry.exists {
            highlight.patch(style::accent())
        } else {
            highlight.patch(style::error())
        };
        let marker = if vis_row == selected {
            format!("{} ", text::AGENT_SELECTED_MARKER)
        } else {
            "  ".to_string()
        };
        let group_prefix = if is_remote {
            format!("{} ", text::WORKSPACE_REMOTE_ICON)
        } else if row.parent {
            let arrow = if row.collapsed {
                text::WORKSPACE_GROUP_COLLAPSED
            } else {
                text::WORKSPACE_GROUP_EXPANDED
            };
            format!("{arrow} ")
        } else if row.child {
            let tree = if row.last_child {
                text::WORKSPACE_TREE_LAST
            } else {
                text::WORKSPACE_TREE_MIDDLE
            };
            format!("{:width$}{tree} ", "", width = WORKSPACE_ITEM_INDENT)
        } else {
            format!("{} ", text::WORKSPACE_ITEM_ICON)
        };
        let label = entry.display_label(row.child);
        let index_text = row
            .child_index
            .map(|index| format!(" {index}"))
            .unwrap_or_default();

        let mut x = paint_text(buf, rows_area.x, y, &marker, base_style, rows_area.right());
        x = paint_text(buf, x, y, &group_prefix, prefix_style, rows_area.right());
        let max_width = usize::from(rows_area.right().saturating_sub(x))
            .saturating_sub(index_text.chars().count());
        let truncated = text::ellipsize_width(&label, max_width);
        x = paint_text(buf, x, y, &truncated, item_style, rows_area.right());
        if !index_text.is_empty() {
            paint_text(buf, x, y, &index_text, mark_style, rows_area.right());
        }
    }
}

/// 工作区历史列表区域（上半区 `sections.workspaces`，仅在 `WorkspaceMode::History` 下有效）。
fn history_section_rect(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    if state.sidebar_collapsed || state.workspace_history.mode != WorkspaceMode::History {
        return None;
    }
    let sections = layout::sidebar_sections(view.left_panel, state.agents_collapsed)?;
    (sections.workspaces.width > 0 && sections.workspaces.height > 0).then_some(sections.workspaces)
}

/// 历史列表条目区矩形（扣除顶部搜索框与分割线 2 行）。
pub fn workspace_history_list_rect(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    history_list_rect(view, state)
}

fn history_list_rect(view: &layout::ViewLayout, state: &AppState) -> Option<Rect> {
    let section = history_section_rect(view, state)?;
    if section.height <= LIST_HEADER_HEIGHT {
        return None;
    }
    Some(Rect {
        y: section.y + LIST_HEADER_HEIGHT,
        height: section.height - LIST_HEADER_HEIGHT,
        ..section
    })
}

fn scrollbar_for(list: Rect, state: &AppState) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let total = state.workspace_history.visible_rows().len();
    let scroll = state
        .workspace_history
        .scroll
        .min(total.saturating_sub(usize::from(list.height)));
    widgets::scrollbar::layout(list, total, usize::from(list.height), scroll)
}

/// 历史列表滚动条几何；不需要滚动或非历史模式时返回 None。
pub fn workspace_history_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let list = history_list_rect(view, state)?;
    scrollbar_for(list, state)
}

/// 历史列表可见条目行数（扣除搜索框与分割线）。
pub fn workspace_history_visible_rows(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<usize> {
    let list = history_list_rect(view, state)?;
    Some(usize::from(list.height))
}

/// 历史列表搜索框点击列对应的全文字符索引；非搜索框行或落在 `>` 前缀上时返回 None。
pub fn workspace_history_search_char_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let section = history_section_rect(view, state)?;
    if !section.contains((column, row).into()) || row != section.y {
        return None;
    }
    let text_x = section
        .x
        .saturating_add(width_of(text::INPUT_PREFIX_ICON) as u16)
        .saturating_add(1);
    if column < text_x {
        return Some(0);
    }
    let width = usize::from(section.right().saturating_sub(text_x));
    let search = &state.workspace_history.search;
    Some(widgets::input::char_index_at_col(
        search.text(),
        search.cursor(),
        width,
        column - text_x,
    ))
}

/// 历史列表内容区行槽（排除滚动条列）。
fn history_slot_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let list = history_list_rect(view, state)?;
    let content_width = match scrollbar_for(list, state) {
        Some(_) => list.width.saturating_sub(1),
        None => list.width,
    };
    let content = Rect {
        width: content_width,
        ..list
    };
    if content.width == 0 || !content.contains((column, row).into()) {
        return None;
    }
    let total = state.workspace_history.visible_rows().len();
    let max_scroll = total.saturating_sub(usize::from(list.height));
    let scroll = state.workspace_history.scroll.min(max_scroll);
    Some(scroll.saturating_add(usize::from(row - content.y)))
}

/// 历史列表父节点折叠箭头命中：命中父节点左侧箭头格时返回该可见行下标 `visible_row`。
///
/// 行首是 2 列选中标记，箭头从内容区第 2 列开始（`▾ ` / `▸ ` 两列）；只接受箭头字形所在列，
/// 点击选中标记/名字仍按行选中处理。搜索过滤期间匹配项强制展开，不响应折叠切换。
pub fn workspace_history_group_toggle_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !state.workspace_history.search.text().trim().is_empty() {
        return None;
    }
    let list = history_list_rect(view, state)?;
    if column != list.x.saturating_add(WORKSPACE_ITEM_INDENT as u16) {
        return None;
    }
    let slot = history_slot_at(view, state, column, row)?;
    let rows = state.workspace_history.visible_rows();
    rows.get(slot).filter(|item| item.parent).map(|_| slot)
}

/// 历史列表条目命中：返回过滤后的可见行下标 `visible_row`。
pub fn workspace_history_row_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let slot = history_slot_at(view, state, column, row)?;
    let total = state.workspace_history.visible_rows().len();
    (slot < total).then_some(slot)
}

/// 拖动排序目标可见行：指针行纵向钳到列表首/末行（横向不限，对齐活跃列表）。
pub fn workspace_history_drop_index(
    view: &layout::ViewLayout,
    state: &AppState,
    row: u16,
) -> Option<usize> {
    let list = history_list_rect(view, state)?;
    let total = state.workspace_history.visible_rows().len();
    if total == 0 {
        return None;
    }
    let clamped = row.clamp(list.y, list.bottom().saturating_sub(1));
    let total = state.workspace_history.visible_rows().len();
    let max_scroll = total.saturating_sub(usize::from(list.height));
    let scroll = state.workspace_history.scroll.min(max_scroll);
    let slot = scroll.saturating_add(usize::from(clamped - list.y));
    Some(slot.min(total.saturating_sub(1)))
}

/// 历史列表空白区域命中：内容区内（排除搜索框、分割线与滚动条列）且行槽越出已渲染条目。
pub fn workspace_history_blank_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> bool {
    let total = state.workspace_history.visible_rows().len();
    history_slot_at(view, state, column, row).is_some_and(|slot| slot >= total)
}

fn fill_row(buf: &mut Buffer, area: Rect, y: u16) {
    let highlight = style::selection();
    for x in area.x..area.right() {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_style(highlight);
        }
    }
}

fn paint_text(buf: &mut Buffer, start_x: u16, y: u16, text: &str, style: Style, right: u16) -> u16 {
    let mut x = start_x;
    for ch in text.chars() {
        let ch_width = ch.width().unwrap_or(0) as u16;
        if ch_width == 0 {
            continue;
        }
        if x.saturating_add(ch_width) > right {
            break;
        }
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.reset();
            cell.set_char(ch);
            cell.set_style(style);
        }
        if ch_width == 2
            && let Some(trailing) = buf.cell_mut((x + 1, y))
        {
            trailing.reset();
            trailing.set_symbol("");
            trailing.set_style(style);
        }
        x += ch_width;
    }
    x
}

fn width_of(text: &str) -> usize {
    text.chars().map(|ch| ch.width().unwrap_or(0)).sum()
}

#[cfg(test)]
#[path = "tests/history.rs"]
mod tests;
