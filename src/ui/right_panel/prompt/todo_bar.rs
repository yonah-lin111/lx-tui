//! Prompt 编辑区底部固定 Todo 栏渲染与几何命中：分割线、`[▼]`/`[▲]` 折叠按钮、单条/聚合组树形条目与滚动条。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::prompt::geometry::{
    BoundTodoLayout, BoundTodoRow, PROMPT_TODO_BRANCH_OFFSET, PROMPT_TODO_GROUP_TEXT_OFFSET,
    PROMPT_TODO_PRIORITY_OFFSET, PROMPT_TODO_STATUS_OFFSET,
};
use crate::app::state::PromptTodoHover;
use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoStatus};
use crate::ui::{style, text};

use super::tree;

/// 底部固定 Todo 栏渲染输入。
pub struct TodoBarRender<'a> {
    pub panel: Rect,
    pub divider: Rect,
    pub area: Option<Rect>,
    pub resolved: &'a ResolvedTodoBinding,
    pub layout: &'a BoundTodoLayout,
    pub scroll: usize,
    pub visible_rows: usize,
    pub collapsed: bool,
    pub focused: bool,
    pub hover: Option<PromptTodoHover>,
}

/// 分割线右上角 `[▼]`/`[▲]` 折叠按钮矩形（与左侧 Agents 折叠钮及右栏底栏同列）；
/// 宽度不足或与 ` todo ` 标签重叠时为 None。
pub fn collapse_rect(divider: Rect) -> Option<Rect> {
    let width = u16::try_from(text::AGENTS_COLLAPSE_LABEL.width()).ok()?;
    let x = divider.right().checked_sub(width)?;
    let label_right = divider
        .x
        .saturating_add(text::PROMPT_TODO_SECTION_LABEL.width() as u16);
    (x > label_right).then_some(Rect::new(x, divider.y, width, 1))
}

/// 绘制 `├─ todo ───[▼]─┤`（或折叠态 `[▲]`）分割线与绑定 Todo 内容（单条、聚合组树形或失效占位）。
pub fn render(buf: &mut Buffer, data: &TodoBarRender<'_>) {
    let TodoBarRender {
        panel,
        divider,
        area,
        resolved,
        layout,
        scroll,
        visible_rows,
        collapsed,
        focused,
        hover,
    } = *data;

    super::render_rule(panel, divider.y, buf, focused);
    let label = text::PROMPT_TODO_SECTION_LABEL;
    let label_x = divider.x;
    if label_x.saturating_add(label.width() as u16) < divider.right() {
        buf.set_stringn(
            label_x,
            divider.y,
            label,
            label.width(),
            style::border_title(),
        );
    }
    if let Some(btn) = collapse_rect(divider) {
        for x in btn.x..btn.right() {
            if let Some(cell) = buf.cell_mut((x, btn.y)) {
                cell.reset();
            }
        }
        let btn_label = if collapsed {
            text::AGENTS_EXPAND_LABEL
        } else {
            text::AGENTS_COLLAPSE_LABEL
        };
        buf.set_stringn(
            btn.x,
            btn.y,
            btn_label,
            usize::from(btn.width),
            style::accent(),
        );
    }

    if collapsed {
        return;
    }
    let Some(area) = area else {
        return;
    };
    if area.width == 0 || area.height == 0 || visible_rows == 0 {
        return;
    }

    if matches!(resolved, ResolvedTodoBinding::Missing) {
        let msg = text::PROMPT_TODO_MISSING;
        let msg_w = u16::try_from(msg.width()).unwrap_or(u16::MAX);
        let x = area.x.saturating_add(area.width.saturating_sub(msg_w) / 2);
        paint_text_in(buf, x, area.y, msg, style::muted(), area.right());
        return;
    }

    let body_hovered = hover == Some(PromptTodoHover::Body);
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    for (offset, visual) in layout
        .rows
        .iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
    {
        let y = area
            .y
            .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
        if y >= area.bottom() {
            break;
        }
        if body_hovered {
            tree::fill_row(buf, area, y);
        }
        let BoundTodoRow::Item {
            text: row_text,
            status,
            priority,
            show_status,
            show_priority,
            grouped,
            branch,
        } = visual
        else {
            continue;
        };
        let row_bg = if body_hovered {
            style::selection()
        } else {
            Style::default()
        };
        if *show_status {
            let status_x = area.x.saturating_add(PROMPT_TODO_STATUS_OFFSET);
            let s_style = row_bg.patch(status_style(*status));
            paint_text_in(
                buf,
                status_x,
                y,
                status_label(*status),
                s_style,
                area.right(),
            );
        }
        if *show_priority {
            let prio_x = area.x.saturating_add(PROMPT_TODO_PRIORITY_OFFSET);
            paint_priority_badge(buf, area, prio_x, y, *priority, *status);
        }
        if *grouped && !branch.is_empty() {
            let branch_x = area.x.saturating_add(PROMPT_TODO_BRANCH_OFFSET);
            let conn_style = row_bg.patch(style::todo_group_connector(*status));
            paint_text_in(buf, branch_x, y, branch, conn_style, area.right());
        }
        let text_x = area.x.saturating_add(if *grouped {
            PROMPT_TODO_GROUP_TEXT_OFFSET
        } else if *show_status {
            PROMPT_TODO_BRANCH_OFFSET
        } else {
            PROMPT_TODO_PRIORITY_OFFSET
        });
        let content_style = row_bg.patch(text_style(*status));
        paint_text_in(buf, text_x, y, row_text, content_style, area.right());
    }
}

/// 在 `x..right` 范围内绘制文本，对多列宽字符续格显式标记 `CellDiffOption::Skip`。
fn paint_text_in(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    cell_style: Style,
    right: u16,
) {
    use ratatui::buffer::CellDiffOption;
    use unicode_width::UnicodeWidthChar;

    for ch in content.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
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
            if let Some(cell) = buf.cell_mut((x.saturating_add(offset), y)) {
                cell.reset();
                cell.set_char(' ');
                cell.set_style(cell_style);
                cell.set_diff_option(CellDiffOption::Skip);
            }
        }
        x = x.saturating_add(width);
    }
}

fn status_label(status: TodoStatus) -> &'static str {
    match status {
        TodoStatus::Todo => text::TODO_STATUS_TODO,
        TodoStatus::InProgress => text::TODO_STATUS_IN_PROGRESS,
        TodoStatus::Done => text::TODO_STATUS_DONE,
    }
}

fn status_style(status: TodoStatus) -> Style {
    match status {
        TodoStatus::Todo => style::todo_status_open(),
        TodoStatus::InProgress => style::todo_status_active(),
        TodoStatus::Done => style::todo_status_done(),
    }
}

fn text_style(status: TodoStatus) -> Style {
    match status {
        TodoStatus::Todo => style::text(),
        TodoStatus::InProgress => style::todo_status_active(),
        TodoStatus::Done => style::todo_status_done(),
    }
}

fn paint_priority_badge(
    buf: &mut Buffer,
    area: Rect,
    x: u16,
    y: u16,
    priority: TodoPriority,
    status: TodoStatus,
) {
    let badge_style = style::todo_priority_badge(priority, status);
    for (offset, ch) in priority.as_str().chars().enumerate() {
        let cell_x = x.saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
        if cell_x >= area.right() {
            break;
        }
        if let Some(cell) = buf.cell_mut((cell_x, y)) {
            if status != TodoStatus::Done {
                cell.reset();
            }
            cell.set_char(ch);
            cell.set_style(badge_style);
        }
    }
}

#[cfg(test)]
mod tests;
