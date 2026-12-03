//! Prompt 编辑区底部固定 Todo 栏渲染与几何命中：分割线（`todo · [ ] · P(n)`）、
//! `[✕]─[↗]─[▼]`/`[✕]─[↗]─[▲]` 解绑/跳转/折叠按钮、内容块水平居中单条/聚合组树形条目、正文拖选高亮与滚动条。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::prompt::geometry::{BoundTodoLayout, BoundTodoRow, PROMPT_TODO_GROUP_BRANCH_WIDTH};
use crate::app::prompt::todo_selection::{
    TodoBarSelection, TodoTextPos, snap_col, unit_text_range,
};
use crate::app::selection::SelectionUnit;
use crate::app::state::todo::ResolvedTodoBinding;
use crate::config::todo::TodoTypesConfig;
use crate::db::todo::{TodoPriority, TodoStatus};
use crate::ui::widgets::border_text;
use crate::ui::{style, text};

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
    pub selection: Option<&'a TodoBarSelection>,
    /// Todo 类型前缀配置（类型色着色）。
    pub types: &'a TodoTypesConfig,
}

/// 按钮之间保留的横线间隙列数（与左侧栏 Workspaces `[+]─[≡]` 一致）。
const BUTTON_GAP: u16 = 1;

/// 分割线右上角按钮组：折叠钮贴右缘，跳转钮在其左侧，解绑钮位于最左侧，
/// 按钮间各隔 1 列横线（`[✕]─[↗]─[▼]` / `[✕]─[↗]─[▲]`；失效绑定为 `[✕]─[▼]` / `[✕]─[▲]`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DividerButtons {
    pub collapse: Rect,
    pub jump: Option<Rect>,
    pub unbind: Option<Rect>,
}

/// 计算分割线右上角按钮组。
///
/// `show_jump` 为 false（失效绑定）时隐藏跳转钮，解绑钮仍显示在折叠钮左侧；
/// 宽度不足时按从左到右顺序降级隐藏（先隐藏解绑钮，再隐藏跳转钮，最后隐藏折叠钮）。
/// 折叠钮恒定贴右，相邻按钮间保留 [`BUTTON_GAP`] 列横线。
pub fn divider_buttons(divider: Rect, show_jump: bool) -> Option<DividerButtons> {
    let collapse_width = u16::try_from(text::AGENTS_COLLAPSE_LABEL.width()).ok()?;
    let jump_width = u16::try_from(text::PROMPT_TODO_JUMP_LABEL.width()).unwrap_or(3);
    let unbind_width = u16::try_from(text::PROMPT_TODO_UNBIND_LABEL.width()).unwrap_or(3);
    let min_label_right = divider
        .x
        .saturating_add(border_text::EDGE_DASHES)
        .saturating_add(u16::try_from(text::PROMPT_TODO_SECTION_LABEL.trim().width()).ok()?)
        .saturating_add(border_text::TEXT_PAD * 2);
    let collapse_x = divider.right().checked_sub(collapse_width)?;
    if collapse_x <= min_label_right {
        return None;
    }
    let jump = show_jump
        .then(|| collapse_x.checked_sub(jump_width.saturating_add(BUTTON_GAP)))
        .flatten()
        .filter(|jump_x| *jump_x > min_label_right)
        .map(|jump_x| Rect::new(jump_x, divider.y, jump_width, 1));
    let left_anchor = jump.map_or(collapse_x, |rect| rect.x);
    let unbind = left_anchor
        .checked_sub(unbind_width.saturating_add(BUTTON_GAP))
        .filter(|unbind_x| *unbind_x > min_label_right)
        .map(|unbind_x| Rect::new(unbind_x, divider.y, unbind_width, 1));
    Some(DividerButtons {
        collapse: Rect::new(collapse_x, divider.y, collapse_width, 1),
        jump,
        unbind,
    })
}

/// 按条目下标提取源 Todo 原文（用于首逻辑行跨软折行连续着色 `<type>:` 前缀）。
fn source_item_text(resolved: &ResolvedTodoBinding, item_index: usize) -> Option<&str> {
    match resolved {
        ResolvedTodoBinding::Missing => None,
        ResolvedTodoBinding::Item { record, .. } => {
            (item_index == 0).then_some(record.text.as_str())
        }
        ResolvedTodoBinding::Group { records, .. } => {
            records.get(item_index).map(|record| record.text.as_str())
        }
    }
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

/// 绘制 `├todo · [ ] · P(n)──[✕]─[↗]─[▼]┤`（折叠态 `[✕]─[↗]─[▲]`，失效绑定为 `[✕]─[▼]`/`[✕]─[▲]`）分割线、
/// 绑定 Todo 内容（单条、聚合组树形或失效占位）与正文拖选高亮。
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
        selection,
        types,
    } = *data;

    super::render_rule(panel, divider.y, buf, focused);
    let buttons = divider_buttons(divider, !matches!(resolved, ResolvedTodoBinding::Missing));
    let limit_x = buttons.map_or(divider.right(), |buttons| {
        buttons
            .unbind
            .or(buttons.jump)
            .map_or(buttons.collapse.x, |leftmost| leftmost.x)
    });
    render_divider_title(buf, divider, limit_x, binding_meta(resolved));
    if let Some(buttons) = buttons {
        let collapse_label = if collapsed {
            text::AGENTS_EXPAND_LABEL
        } else {
            text::AGENTS_COLLAPSE_LABEL
        };
        paint_divider_button(buf, buttons.collapse, collapse_label);
        if let Some(jump) = buttons.jump {
            paint_divider_button(buf, jump, text::PROMPT_TODO_JUMP_LABEL);
        }
        if let Some(unbind) = buttons.unbind {
            paint_divider_button(buf, unbind, text::PROMPT_TODO_UNBIND_LABEL);
        }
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

    let paint_area = paint_area(divider, area, layout.rows.len(), visible_rows);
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
        let BoundTodoRow::Item {
            text: row_text,
            status,
            priority,
            branch,
            item_index,
            prefix_offset,
            ..
        } = visual
        else {
            continue;
        };
        if !branch.is_empty() {
            // 连接符只吃状态色：选区永不覆盖 `├─ / └─ / │`。
            paint_text_in(
                buf,
                block_x,
                y,
                branch,
                style::todo_group_connector(*status),
                paint_area.right(),
            );
        }
        if let Some(prio) = *priority {
            // 优先级徽标永不吃选区底色；非 Done 先重置单元格防止背景色残留。
            let badge_x = block_x.saturating_add(if branch.is_empty() {
                0
            } else {
                PROMPT_TODO_GROUP_BRANCH_WIDTH
            });
            paint_priority_badge(buf, badge_x, y, prio, *status, paint_area.right());
        }
        let text_x = block_x.saturating_add(visual.text_offset());
        let selected = selection.and_then(|selection| selection.row_range(start + offset));
        // 在条目原文首逻辑行一次匹配 `<type>:` 并按视觉行偏移连续着色，
        // 既覆盖跨软折行的长前缀，又不误染 `\n` 之后的次行。
        let type_prefix = prefix_offset.and_then(|offset| {
            let source = source_item_text(resolved, *item_index)?;
            let (entry, len) = types.match_prefix(source)?;
            let remaining = len.saturating_sub(offset);
            (remaining > 0).then(|| {
                (
                    style::todo_type_prefix(entry.color, *status, false),
                    remaining,
                )
            })
        });
        paint_body_row(
            buf,
            text_x,
            y,
            row_text,
            text_style(*status),
            selected,
            paint_area.right(),
            type_prefix,
        );
    }
}

/// 正文绘制区：无溢出滚动条时扩到整栏内宽（`divider.width`），避免右侧预留的 1 列滚动条槽
/// 造成视觉偏左；有滚动条时收敛在正文列 `area` 内，避免与滚动条重叠。
pub fn paint_area(divider: Rect, area: Rect, total_rows: usize, visible_rows: usize) -> Rect {
    if total_rows > visible_rows {
        area
    } else {
        Rect {
            x: divider.x,
            width: divider.width.max(area.width),
            ..area
        }
    }
}

/// 屏幕坐标 → Todo 正文 `(layout 行, 文本列)`；不在可见正文行内时为 None。
///
/// 列只统计正文文本：落在树形连接符/缩进或行尾留白时按最近文本边界吸附，
/// 宽字符续格吸附到字符首列，保证选区端点永远落在完整字符上。
pub fn text_cell_at(
    divider: Rect,
    area: Rect,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    column: u16,
    row: u16,
) -> Option<TodoTextPos> {
    if visible_rows == 0 || layout.rows.is_empty() {
        return None;
    }
    let paint = paint_area(divider, area, layout.rows.len(), visible_rows);
    if !paint.contains((column, row).into()) {
        return None;
    }
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    let index = start + usize::from(row - paint.y);
    text_pos(&paint, layout, index, column)
}

/// 与 [`text_cell_at`] 相同，但把越界坐标夹到可见正文边界（拖拽越过栏位时使用）。
pub fn text_cell_at_clamped(
    divider: Rect,
    area: Rect,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    column: u16,
    row: u16,
) -> Option<TodoTextPos> {
    if visible_rows == 0 || layout.rows.is_empty() {
        return None;
    }
    let paint = paint_area(divider, area, layout.rows.len(), visible_rows);
    if paint.width == 0 || paint.height == 0 {
        return None;
    }
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    let visible_end = start.saturating_add(visible_rows).min(layout.rows.len());
    if visible_end <= start {
        return None;
    }
    let row = row.clamp(paint.y, paint.bottom().saturating_sub(1));
    let index = (start + usize::from(row - paint.y)).min(visible_end - 1);
    text_pos(&paint, layout, index, column)
}

/// 把屏幕列换算成指定正文行的文本列（左侧连接符/优先级徽标吸附到 0，右侧越界吸附到行尾）。
fn text_pos(
    paint: &Rect,
    layout: &BoundTodoLayout,
    index: usize,
    column: u16,
) -> Option<TodoTextPos> {
    let row = layout.rows.get(index)?;
    let BoundTodoRow::Item { text, .. } = row else {
        return None;
    };
    let block_x = todo_block_start_x(*paint, &layout.rows);
    let text_x = block_x.saturating_add(row.text_offset());
    let col = column.saturating_sub(text_x);
    Some(TodoTextPos::new(index, snap_col(text, col)))
}

/// 屏幕坐标 → 按选区粒度计算 Todo 正文区起止位置；落在连接符/优先级徽标、空白边距或失效占位时返回 None。
#[allow(clippy::too_many_arguments)]
pub fn unit_range_at(
    divider: Rect,
    area: Rect,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    column: u16,
    row: u16,
    unit: SelectionUnit,
) -> Option<(TodoTextPos, TodoTextPos)> {
    if unit == SelectionUnit::Character {
        let pos = text_cell_at(divider, area, layout, scroll, visible_rows, column, row)?;
        return Some((pos, pos));
    }
    if visible_rows == 0 || layout.rows.is_empty() {
        return None;
    }
    let paint = paint_area(divider, area, layout.rows.len(), visible_rows);
    if !paint.contains((column, row).into()) {
        return None;
    }
    let start = scroll.min(layout.rows.len().saturating_sub(visible_rows));
    let index = start + usize::from(row - paint.y);
    let row_item = layout.rows.get(index)?;
    let BoundTodoRow::Item { text, .. } = row_item else {
        return None;
    };
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x.saturating_add(row_item.text_offset());
    if column < text_x {
        return None;
    }
    if unit == SelectionUnit::Word {
        let text_w = u16::try_from(text.width()).unwrap_or(u16::MAX);
        if column >= text_x.saturating_add(text_w) {
            return None;
        }
    }
    let pos = TodoTextPos::new(index, snap_col(text, column.saturating_sub(text_x)));
    unit_text_range(layout, pos, unit)
}

/// 屏幕坐标（越界夹到可见正文边界）→ 按选区粒度计算 Todo 正文区起止位置（拖拽与滚轮跟随使用）。
#[allow(clippy::too_many_arguments)]
pub fn unit_range_at_clamped(
    divider: Rect,
    area: Rect,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    column: u16,
    row: u16,
    unit: SelectionUnit,
) -> Option<(TodoTextPos, TodoTextPos)> {
    let pos = text_cell_at_clamped(divider, area, layout, scroll, visible_rows, column, row)?;
    Some(unit_text_range(layout, pos, unit).unwrap_or((pos, pos)))
}

/// 绘制分割线按钮：先清空原分割线单元格，再以静态强调色写入标签（无悬停高亮）。
fn paint_divider_button(buf: &mut Buffer, area: Rect, label: &str) {
    for x in area.x..area.right() {
        if let Some(cell) = buf.cell_mut((x, area.y)) {
            cell.reset();
        }
    }
    buf.set_stringn(
        area.x,
        area.y,
        label,
        usize::from(area.width),
        style::divider_button(),
    );
}

/// 绘制 Todo 正文行：只对 `selected`（文本区字符起始列闭区间）内的字符套选区底色；
/// 首行命中 `<type>:` 时未被选中的前缀字符改用类型色。
/// 宽字符续格照常标记 `Skip`，连接符与缩进不在本函数范围内。
#[allow(clippy::too_many_arguments)]
fn paint_body_row(
    buf: &mut Buffer,
    mut x: u16,
    y: u16,
    content: &str,
    base_style: Style,
    selected: Option<(u16, u16)>,
    right: u16,
    type_prefix: Option<(Style, usize)>,
) -> u16 {
    use ratatui::buffer::CellDiffOption;
    use unicode_width::UnicodeWidthChar;

    let prefix_len = type_prefix.map_or(0, |(_, len)| len);
    let mut col = 0u16;
    for ch in content.chars() {
        let width = u16::try_from(ch.width().unwrap_or(0)).unwrap_or(0);
        let is_selected = selected.is_some_and(|(lo, hi)| col >= lo && col <= hi);
        let in_prefix = col < u16::try_from(prefix_len).unwrap_or(u16::MAX);
        let cell_style = if is_selected {
            base_style.patch(style::selection())
        } else if in_prefix {
            type_prefix.map_or(base_style, |(prefix_style, _)| {
                base_style.patch(prefix_style)
            })
        } else {
            base_style
        };
        if width > 0 {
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
        col = col.saturating_add(width);
    }
    x
}

/// 计算 Todo 内容块在 `area` 内的整体水平居中起始列。
///
/// 按整份 `layout.rows` 的最大视觉行宽计算（而非仅可见切片），确保上下滚动时整块不左右抖动；
/// 聚合组通过 `row.text_offset()` 将树形连接符与每行 `P(n)` 徽标计入整块宽度，保证树形连线垂直对齐。
pub fn todo_block_start_x(area: Rect, rows: &[BoundTodoRow]) -> u16 {
    let max_width = rows
        .iter()
        .filter_map(|row| match row {
            BoundTodoRow::Item { text, .. } => {
                Some(usize::from(row.text_offset()).saturating_add(text.width()))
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

/// 绘制合并组行内优先级徽标：未完成条目每格先重置以隔离残留背景，再写入专属前景与底色。
fn paint_priority_badge(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    priority: TodoPriority,
    status: TodoStatus,
    right: u16,
) {
    let badge_style = style::todo_priority_badge(priority, status);
    for (offset, ch) in priority.as_str().chars().enumerate() {
        let cell_x = x.saturating_add(u16::try_from(offset).unwrap_or(u16::MAX));
        if cell_x >= right {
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
