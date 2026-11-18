//! Prompt 编辑区底部固定 Todo 栏渲染与几何命中：分割线、`[x]` 解绑、单条/聚合组树形条目与滚动条。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::prompt::geometry::{
    BoundTodoLayout, BoundTodoRow, PROMPT_TODO_BRANCH_OFFSET, PROMPT_TODO_GROUP_TEXT_OFFSET,
    PROMPT_TODO_PRIORITY_OFFSET, PROMPT_TODO_STATUS_OFFSET, PROMPT_TODO_STATUS_WIDTH,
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
    pub area: Rect,
    pub resolved: &'a ResolvedTodoBinding,
    pub layout: &'a BoundTodoLayout,
    pub scroll: usize,
    pub visible_rows: usize,
    pub focused: bool,
    pub hover: Option<PromptTodoHover>,
}

/// 分割线右上角 `[x]` 解绑按钮矩形；宽度不足或与 ` todo ` 标签重叠时为 None。
pub fn close_rect(divider: Rect) -> Option<Rect> {
    let width = u16::try_from(text::PROMPT_TODO_CLOSE_LABEL.width()).ok()?;
    let x = divider.right().checked_sub(width + 1)?;
    let label_right = divider
        .x
        .saturating_add(2)
        .saturating_add(text::PROMPT_TODO_SECTION_LABEL.width() as u16);
    (x > label_right).then_some(Rect::new(x, divider.y, width, 1))
}

/// 当前可见窗口内的 `[ ]`/`[~]`/`[x]` 状态框矩形（若锚点行可见且宽度足够）。
pub fn status_rect(
    area: Rect,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
) -> Option<Rect> {
    if area.width == 0 || area.height == 0 || visible_rows == 0 {
        return None;
    }
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    for (offset, row) in layout
        .rows
        .iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
    {
        if let BoundTodoRow::Item {
            show_status: true, ..
        } = row
        {
            let x = area.x.saturating_add(PROMPT_TODO_STATUS_OFFSET);
            let avail = area.right().saturating_sub(x);
            if avail == 0 {
                return None;
            }
            let w = PROMPT_TODO_STATUS_WIDTH.min(avail);
            let y = area
                .y
                .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
            if y < area.bottom() {
                return Some(Rect::new(x, y, w, 1));
            }
        }
    }
    None
}

/// 绘制 `├─ todo ─── [x] ─┤` 分割线与绑定 Todo 内容（单条、聚合组树形或失效占位）。
pub fn render(buf: &mut Buffer, data: &TodoBarRender<'_>) {
    let TodoBarRender {
        panel,
        divider,
        area,
        resolved,
        layout,
        scroll,
        visible_rows,
        focused,
        hover,
    } = *data;

    super::render_rule(panel, divider.y, buf, focused);
    let label = text::PROMPT_TODO_SECTION_LABEL;
    let label_x = divider.x.saturating_add(2);
    if label_x.saturating_add(label.width() as u16) < divider.right() {
        buf.set_stringn(
            label_x,
            divider.y,
            label,
            label.width(),
            style::muted_on_border(),
        );
    }
    if let Some(close) = close_rect(divider) {
        let close_style = if hover == Some(PromptTodoHover::Close) {
            style::accent()
        } else {
            style::text_on_border()
        };
        buf.set_stringn(
            close.x,
            close.y,
            text::PROMPT_TODO_CLOSE_LABEL,
            usize::from(close.width),
            close_style,
        );
    }

    if area.width == 0 || area.height == 0 || visible_rows == 0 {
        return;
    }

    if matches!(resolved, ResolvedTodoBinding::Missing) {
        let msg = text::PROMPT_TODO_MISSING;
        let msg_w = u16::try_from(msg.width()).unwrap_or(u16::MAX);
        let x = area.x.saturating_add(area.width.saturating_sub(msg_w) / 2);
        tree::paint_text(buf, x, area.y, msg, style::muted(), area.right());
        return;
    }

    let body_hovered = hover == Some(PromptTodoHover::Body);
    let status_hovered = hover == Some(PromptTodoHover::Status);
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
            let s_style = if status_hovered {
                status_style(*status).patch(style::selection())
            } else {
                status_style(*status).patch(row_bg)
            };
            tree::paint_text(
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
            let conn_style = style::todo_group_connector(*status).patch(row_bg);
            tree::paint_text(buf, branch_x, y, branch, conn_style, area.right());
        }
        let text_x = area.x.saturating_add(if *grouped {
            PROMPT_TODO_GROUP_TEXT_OFFSET
        } else if *show_status {
            PROMPT_TODO_BRANCH_OFFSET
        } else {
            PROMPT_TODO_PRIORITY_OFFSET
        });
        let content_style = text_style(*status).patch(row_bg);
        tree::paint_text(buf, text_x, y, row_text, content_style, area.right());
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
