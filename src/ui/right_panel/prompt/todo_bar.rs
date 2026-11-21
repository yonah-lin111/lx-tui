//! Prompt 编辑区底部固定 Todo 栏渲染与几何命中：分割线（`todo · [ ] · P(n)`）、`[▼]`/`[▲]` 折叠按钮、内容块水平居中单条/聚合组树形条目与滚动条。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::prompt::geometry::{BoundTodoLayout, BoundTodoRow, PROMPT_TODO_GROUP_BRANCH_WIDTH};
use crate::app::state::PromptTodoHover;
use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoStatus};
use crate::ui::widgets::border_text;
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
/// 宽度不足或与最小必需标签 `todo` 重叠时为 None。
pub fn collapse_rect(divider: Rect) -> Option<Rect> {
    let width = u16::try_from(text::AGENTS_COLLAPSE_LABEL.width()).ok()?;
    let x = divider.right().checked_sub(width)?;
    let min_label_right = divider
        .x
        .saturating_add(border_text::EDGE_DASHES)
        .saturating_add(text::PROMPT_TODO_SECTION_LABEL.trim().width() as u16)
        .saturating_add(border_text::TEXT_PAD * 2);
    (x > min_label_right).then_some(Rect::new(x, divider.y, width, 1))
}

/// 从已解析的 Todo 绑定中提取分割线元信息（状态 + 最高优先级）。
fn binding_meta(resolved: &ResolvedTodoBinding) -> Option<(TodoStatus, TodoPriority)> {
    match resolved {
        ResolvedTodoBinding::Missing => None,
        ResolvedTodoBinding::Item { record, .. } => Some((record.status, record.priority)),
        ResolvedTodoBinding::Group { records, .. } => {
            let anchor = records.len().saturating_sub(1) / 2;
            let status = records.get(anchor)?.status;
            let priority = records.iter().map(|r| r.priority).min().unwrap_or_default();
            Some((status, priority))
        }
    }
}

/// 绘制 `├todo · [ ] · P(n)───[▼]┤`（或折叠态 `[▲]`）分割线与绑定 Todo 内容（单条、聚合组树形或失效占位）。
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
    let collapse = collapse_rect(divider);
    let limit_x = collapse.map_or(divider.right(), |btn| btn.x);
    render_divider_title(buf, divider, limit_x, binding_meta(resolved));
    if let Some(btn) = collapse {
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

    // 无滚动条时按整栏内宽（`divider.width`）居中，避免右侧预留的 1 列滚动条槽造成视觉偏左；
    // 有滚动条时收敛在正文列 `area` 内，避免与滚动条重叠。
    let has_scrollbar = layout.rows.len() > visible_rows;
    let paint_area = if has_scrollbar {
        area
    } else {
        Rect {
            x: divider.x,
            width: divider.width.max(area.width),
            ..area
        }
    };

    if matches!(resolved, ResolvedTodoBinding::Missing) {
        let msg = text::PROMPT_TODO_MISSING;
        let msg_w = u16::try_from(msg.width()).unwrap_or(u16::MAX);
        let x = paint_area
            .x
            .saturating_add(paint_area.width.saturating_sub(msg_w) / 2);
        paint_text_in(
            buf,
            x,
            paint_area.y,
            msg,
            style::muted(),
            paint_area.right(),
        );
        return;
    }

    // 整体块按最宽行在容器内水平居中，块内保持左对齐，确保单条居中且多行折行/聚合组树形连线垂直对齐；
    // 基于全部行算宽可避免上下滚动时正文左右抖动。
    let body_hovered = hover == Some(PromptTodoHover::Body);
    let block_x = todo_block_start_x(paint_area, &layout.rows);
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    for (offset, visual) in layout
        .rows
        .iter()
        .skip(start)
        .take(visible_rows)
        .enumerate()
    {
        let y = paint_area
            .y
            .saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
        if y >= paint_area.bottom() {
            break;
        }
        if body_hovered {
            tree::fill_row(buf, paint_area, y);
        }
        let BoundTodoRow::Item {
            text: row_text,
            status,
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
        if *grouped && !branch.is_empty() {
            let conn_style = row_bg.patch(style::todo_group_connector(*status));
            paint_text_in(buf, block_x, y, branch, conn_style, paint_area.right());
        }
        let text_x = if *grouped {
            block_x.saturating_add(PROMPT_TODO_GROUP_BRANCH_WIDTH)
        } else {
            block_x
        };
        let content_style = row_bg.patch(text_style(*status));
        paint_text_in(buf, text_x, y, row_text, content_style, paint_area.right());
    }
}

/// 计算 Todo 内容块在 `area` 内的整体水平居中起始列。
///
/// 按整份 `layout.rows` 的最大视觉行宽计算（而非仅可见切片），确保上下滚动时整块不左右抖动；
/// 聚合组将 3 列树形连接符纳入整块宽度，保证 `┌─ / ├─ / └─ / │` 垂直对齐。
fn todo_block_start_x(area: Rect, rows: &[BoundTodoRow]) -> u16 {
    let max_width = rows
        .iter()
        .filter_map(|row| match row {
            BoundTodoRow::Item { text, grouped, .. } => {
                let prefix = if *grouped {
                    usize::from(PROMPT_TODO_GROUP_BRANCH_WIDTH)
                } else {
                    0
                };
                Some(prefix.saturating_add(text.width()))
            }
            BoundTodoRow::Missing => None,
        })
        .max()
        .unwrap_or(0);
    let block_w = u16::try_from(max_width).unwrap_or(u16::MAX).min(area.width);
    area.x
        .saturating_add(area.width.saturating_sub(block_w) / 2)
}

/// 在 `├…┤` 分割线上按紧凑格式绘制 `todo · [ ] · P(n)`；
/// 窄宽按 `todo · [ ] · P(n)` → `todo · [ ]` → `todo` 降级，确保尾部与 `limit_x` 之间至少留 1 格 `─`。
fn render_divider_title(
    buf: &mut Buffer,
    divider: Rect,
    limit_x: u16,
    meta: Option<(TodoStatus, TodoPriority)>,
) {
    let start_x = divider.x.saturating_add(border_text::EDGE_DASHES);
    let avail = usize::from(limit_x.saturating_sub(start_x));
    let title_core = text::PROMPT_TODO_SECTION_LABEL.trim();
    let base_w = title_core.width();
    if avail < base_w {
        return;
    }
    let sep = text::IDENTITY_SEPARATOR;
    let (show_status, show_priority) = match meta {
        Some((status, priority)) => {
            let s_lbl = status_label(status);
            let p_lbl = priority.as_str();
            let full_w =
                title_core.width() + sep.width() + s_lbl.width() + sep.width() + p_lbl.width();
            let mid_w = title_core.width() + sep.width() + s_lbl.width();
            if full_w < avail {
                (true, true)
            } else if mid_w < avail {
                (true, false)
            } else {
                (false, false)
            }
        }
        None => (false, false),
    };
    let mut x = paint_text_in(
        buf,
        start_x,
        divider.y,
        title_core,
        style::border_title(),
        limit_x,
    );
    if let Some((status, priority)) = meta {
        if show_status {
            x = paint_text_in(buf, x, divider.y, sep, style::muted_on_border(), limit_x);
            x = paint_text_in(
                buf,
                x,
                divider.y,
                status_label(status),
                status_style(status),
                limit_x,
            );
        }
        if show_priority {
            x = paint_text_in(buf, x, divider.y, sep, style::muted_on_border(), limit_x);
            paint_text_in(
                buf,
                x,
                divider.y,
                priority.as_str(),
                style::todo_priority_badge(priority, status),
                limit_x,
            );
        }
    }
}

/// 在 `x..right` 范围内绘制文本，对多列宽字符续格显式标记 `CellDiffOption::Skip`，返回末列之后坐标。
fn paint_text_in(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    cell_style: Style,
    right: u16,
) -> u16 {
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
    x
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

#[cfg(test)]
mod tests;
