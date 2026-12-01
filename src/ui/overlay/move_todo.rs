//! Move todo 弹窗：可选单条/整组切换栏、搜索框、分割线、目标作用域列表、滚动条、几何与命中。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::overlay::{MoveTodoDialog, MoveTodoMode, MoveTodoTarget};
use crate::ui::widgets;
use crate::ui::{style, text};

use super::dialog::{BUTTON_GAP, render_buttons, render_input};

/// 弹窗宽度、列表可视行数上限与模式切换标签间距。
const MOVE_TODO_WIDTH: u16 = 48;
const MOVE_TODO_MAX_ENTRIES: usize = 8;
const MODE_GAP: u16 = 2;
pub(crate) const MOVE_TODO_BUTTONS: [&str; 2] = [text::MOVE_TODO_CONFIRM, text::MOVE_TODO_CANCEL];

/// Move todo 弹窗按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveTodoButton {
    Move,
    Cancel,
}

/// 弹窗几何：高度随候选数与聚合组模式切换栏自适应（与 `NewAgent` 同款布局公式）。
pub fn move_todo_shell(
    screen: Rect,
    dialog: &MoveTodoDialog,
) -> Option<widgets::modal::ModalShell> {
    let rows = dialog.targets.len().clamp(1, MOVE_TODO_MAX_ENTRIES) as u16;
    let extra = if dialog.group.is_some() { 2 } else { 0 };
    widgets::modal::layout(screen, MOVE_TODO_WIDTH, rows.saturating_add(8 + extra))
}

fn mode_rows(shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) -> u16 {
    if dialog.group.is_some() && shell.inner.height >= 5 {
        2
    } else {
        0
    }
}

fn search_and_divider_rows(shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) -> u16 {
    let rem = shell.inner.height.saturating_sub(mode_rows(shell, dialog));
    if rem >= 4 {
        2
    } else if rem >= 1 {
        1
    } else {
        0
    }
}

fn header_rows(shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) -> u16 {
    mode_rows(shell, dialog).saturating_add(search_and_divider_rows(shell, dialog))
}

fn footer_rows(shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) -> u16 {
    let rem = shell.inner.height.saturating_sub(mode_rows(shell, dialog));
    if rem >= 6 {
        2
    } else if rem >= 2 {
        1
    } else {
        0
    }
}

/// 模式切换标签矩形（仅属于聚合组且内框高度充足时返回）：`(SingleItem, EntireGroup)`。
pub fn move_todo_mode_rects(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
) -> Option<(Rect, Rect)> {
    let (_, count) = dialog.group.as_ref()?;
    if mode_rows(shell, dialog) == 0 || shell.inner.width == 0 {
        return None;
    }
    let single_label = format!(" {} ", text::MOVE_TODO_MODE_SINGLE);
    let group_label = format!(" {} ", text::move_todo_mode_group_label(*count));
    let single_w = u16::try_from(single_label.width())
        .unwrap_or(u16::MAX)
        .min(shell.inner.width);
    let single_rect = Rect::new(shell.inner.x, shell.inner.y, single_w, 1);
    let group_x = single_rect.right().saturating_add(MODE_GAP);
    let avail_group = shell.inner.right().saturating_sub(group_x);
    let group_w = u16::try_from(group_label.width())
        .unwrap_or(u16::MAX)
        .min(avail_group);
    let group_rect = Rect::new(group_x, shell.inner.y, group_w, 1);
    Some((single_rect, group_rect))
}

/// 命中模式切换标签；未命中或独立条目返回 None。
pub fn move_todo_mode_at(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
    column: u16,
    row: u16,
) -> Option<MoveTodoMode> {
    let (single, group) = move_todo_mode_rects(shell, dialog)?;
    if single.contains((column, row).into()) {
        Some(MoveTodoMode::SingleItem)
    } else if group.contains((column, row).into()) {
        Some(MoveTodoMode::EntireGroup)
    } else {
        None
    }
}

/// 列表可视行数：常规高度保留模式栏（可选）、搜索行、分割线、呼吸行与按钮行；极短屏逐级让位。
pub fn move_todo_max_rows(shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) -> usize {
    usize::from(
        shell
            .inner
            .height
            .saturating_sub(header_rows(shell, dialog) + footer_rows(shell, dialog)),
    )
}

/// 列表窗口起点：显式视口优先（滚轮/滚动条）；否则按过滤后条目数夹紧高亮行保证可见。
pub fn move_todo_visible_start(dialog: &MoveTodoDialog, max_rows: usize) -> usize {
    let total = dialog.filtered_indices().len();
    if max_rows == 0 || total == 0 {
        return 0;
    }
    let max_start = total.saturating_sub(max_rows);
    if let Some(offset) = dialog.viewport {
        return offset.min(max_start);
    }
    let selected = dialog.selected.min(total - 1);
    selected.saturating_add(1).saturating_sub(max_rows)
}

/// 搜索框矩形；内框无行可放时不可见。
pub fn move_todo_search_rect(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
) -> Option<Rect> {
    let offset = mode_rows(shell, dialog);
    (shell.inner.width > 0 && shell.inner.height > offset).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y.saturating_add(offset),
        shell.inner.width,
        1,
    ))
}

/// 列表矩形：搜索框（与分割线）下方到呼吸行/按钮行之前。
pub fn move_todo_rows_rect(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
) -> Option<Rect> {
    let max_rows = move_todo_max_rows(shell, dialog);
    (shell.inner.width > 0 && max_rows > 0).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y.saturating_add(header_rows(shell, dialog)),
        shell.inner.width,
        max_rows as u16,
    ))
}

/// 列表右缘滚动条几何；未溢出或宽度不足 2 列时返回 None。
pub fn move_todo_scrollbar(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let area = move_todo_rows_rect(shell, dialog)?;
    if area.width < 2 || area.height == 0 {
        return None;
    }
    let total = dialog.filtered_indices().len();
    let visible = usize::from(area.height);
    let start = move_todo_visible_start(dialog, visible);
    widgets::scrollbar::layout(area, total, visible, start)
}

/// 命中候选行；返回 `dialog.filtered_indices()` 下标（排除滚动条列）。
pub fn move_todo_row_at(
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = move_todo_rows_rect(shell, dialog)?;
    if column < area.x || column >= area.right() || row < area.y || row >= area.bottom() {
        return None;
    }
    if move_todo_scrollbar(shell, dialog)
        .is_some_and(|bar| bar.track.contains((column, row).into()))
    {
        return None;
    }
    let offset = usize::from(row - area.y);
    let start = move_todo_visible_start(dialog, usize::from(area.height));
    let index = start.checked_add(offset)?;
    (index < dialog.filtered_indices().len()).then_some(index)
}

/// 命中弹窗按钮；内框不足 2 行时没有独立按钮行。
pub fn move_todo_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<MoveTodoButton> {
    if shell.inner.height < 2 {
        return None;
    }
    let rects = widgets::modal::button_row(
        shell.inner,
        &MOVE_TODO_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(MoveTodoButton::Move),
        Some(1) => Some(MoveTodoButton::Cancel),
        _ => None,
    }
}

/// 渲染 Move todo 弹窗：标题行（含来源作用域）、可选模式切换栏、搜索框、分隔线、目标作用域列表与底部胶囊按钮。
pub(super) fn render_move_todo(
    frame: &mut Frame<'_>,
    screen: Rect,
    dialog: &MoveTodoDialog,
) -> Option<(u16, u16)> {
    let shell = move_todo_shell(screen, dialog)?;
    widgets::modal::render_plain(frame, &shell);
    render_title(frame, &shell, dialog);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    if let Some((single_rect, group_rect)) = move_todo_mode_rects(&shell, dialog)
        && let Some((_, count)) = dialog.group
    {
        let single_label = format!(" {} ", text::MOVE_TODO_MODE_SINGLE);
        let group_label = format!(" {} ", text::move_todo_mode_group_label(count));
        let (single_style, group_style) = match dialog.mode {
            MoveTodoMode::SingleItem => (style::right_tab_active(), style::muted()),
            MoveTodoMode::EntireGroup => (style::muted(), style::right_tab_active()),
        };
        if single_rect.width > 0 {
            let clipped = text::truncate_to_width(&single_label, usize::from(single_rect.width));
            frame.render_widget(
                Paragraph::new(Span::styled(clipped, single_style)),
                single_rect,
            );
        }
        if group_rect.width > 0 {
            let clipped = text::truncate_to_width(&group_label, usize::from(group_rect.width));
            frame.render_widget(
                Paragraph::new(Span::styled(clipped, group_style)),
                group_rect,
            );
        }
    }
    let cursor = move_todo_search_rect(&shell, dialog).and_then(|area| {
        render_input(
            frame,
            area,
            dialog.query.text(),
            dialog.query.cursor(),
            dialog.query.selection(),
            Some(text::MOVE_TODO_SEARCH_PLACEHOLDER),
        )
    });
    if search_and_divider_rows(&shell, dialog) >= 2 {
        let divider_y = shell.inner.y.saturating_add(mode_rows(&shell, dialog) + 1);
        let divider_area = Rect::new(shell.inner.x, divider_y, shell.inner.width, 1);
        frame.render_widget(
            Paragraph::new(text::DIVIDER_MID.repeat(usize::from(shell.inner.width)))
                .style(style::border(false)),
            divider_area,
        );
    }
    render_rows(frame, &shell, dialog);
    if shell.inner.height >= 2 {
        let move_style = if dialog.selected_target().is_some() {
            style::button_primary()
        } else {
            style::muted()
        };
        render_buttons(
            frame,
            &widgets::modal::button_row(
                shell.inner,
                &MOVE_TODO_BUTTONS,
                BUTTON_GAP,
                shell.inner.height.saturating_sub(1),
            ),
            &[
                (text::MOVE_TODO_CONFIRM, move_style),
                (text::MOVE_TODO_CANCEL, style::button_secondary()),
            ],
        );
    }
    cursor
}

/// 渲染弹窗首行标题：`Move todo · from <scope>`（标题加粗、连接词压暗、来源作用域强调色；
/// 窄屏先截断 `<scope>`，连连接词都放不下时退化为仅渲染 `Move todo`）。
fn render_title(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    dialog: &MoveTodoDialog,
) {
    if shell.area.height < 6 || shell.area.width < 4 {
        return;
    }
    let width = shell.area.width.saturating_sub(4);
    let area = Rect::new(shell.area.x + 2, shell.area.y + 1, width, 1);
    let avail = usize::from(width);
    let base_w = text::MOVE_TODO_TITLE.width();
    let prefix_w = text::MOVE_TODO_FROM_PREFIX.width();
    let cleaned_source: String = dialog
        .source_label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let source = cleaned_source.trim();
    let line = if !source.is_empty() && avail > base_w.saturating_add(prefix_w) {
        let max_source = avail - base_w - prefix_w;
        let fitted_source = text::ellipsize_width(source, max_source);
        Line::from(vec![
            Span::styled(text::MOVE_TODO_TITLE, style::strong()),
            Span::styled(text::MOVE_TODO_FROM_PREFIX, style::muted()),
            Span::styled(fitted_source, style::accent()),
        ])
    } else {
        Line::from(Span::styled(
            text::ellipsize_width(text::MOVE_TODO_TITLE, avail),
            style::strong(),
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}

/// 渲染目标列表；无其它作用域或无过滤匹配时居中显示空态；溢出时右侧绘制滚动条。
fn render_rows(frame: &mut Frame<'_>, shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) {
    let Some(area) = move_todo_rows_rect(shell, dialog) else {
        return;
    };
    let empty_message = if dialog.targets.is_empty() {
        Some(text::MOVE_TODO_EMPTY_TARGETS)
    } else if dialog.filtered_indices().is_empty() {
        Some(text::MOVE_TODO_NO_MATCHES)
    } else {
        None
    };
    if let Some(message) = empty_message {
        let clipped = text::truncate_to_width(message, usize::from(area.width));
        let text_w = u16::try_from(clipped.width()).unwrap_or(0);
        let x = area.x.saturating_add(area.width.saturating_sub(text_w) / 2);
        let y = area.y.saturating_add(area.height.saturating_sub(1) / 2);
        frame
            .buffer_mut()
            .set_stringn(x, y, &clipped, usize::from(area.width), style::muted());
        return;
    }

    let filtered = dialog.filtered_indices();
    let scrollbar = move_todo_scrollbar(shell, dialog);
    let list_area = if scrollbar.is_some() {
        Rect {
            width: area.width.saturating_sub(1),
            ..area
        }
    } else {
        area
    };
    let max_rows = usize::from(list_area.height);
    let start = move_todo_visible_start(dialog, max_rows);
    for (visible, target_index) in filtered.iter().skip(start).take(max_rows).enumerate() {
        let Some(target) = dialog.targets.get(*target_index) else {
            continue;
        };
        render_row(
            frame,
            list_area,
            list_area.y.saturating_add(visible as u16),
            target,
            start + visible == dialog.selected,
        );
    }
    if let Some(bar) = scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }
}

/// 单行目标：`❯ ` 选中标记 + 作用域显示名 + 可选压暗 ` (closed)`。
fn render_row(frame: &mut Frame<'_>, area: Rect, y: u16, target: &MoveTodoTarget, selected: bool) {
    if area.width == 0 {
        return;
    }
    let highlight = if selected {
        style::overlay_selection()
    } else {
        Style::default()
    };
    if selected {
        frame
            .buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 1), highlight);
    }
    let width = usize::from(area.width);
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let remote_prefix = if target.is_remote {
        format!("{} ", text::WORKSPACE_REMOTE_ICON)
    } else {
        String::new()
    };
    let closed_tag = if target.closed {
        text::TODO_SCOPE_CLOSED_TAG
    } else {
        ""
    };
    let marker_w = marker.width() + remote_prefix.width();
    let closed_w = closed_tag.width();
    let avail = width.saturating_sub(marker_w);
    let (label_budget, draw_closed) = if target.closed && avail > closed_w {
        (avail - closed_w, true)
    } else {
        (avail, false)
    };
    let label = text::ellipsize_width(&target.label, label_budget);
    let label_style = if target.is_remote {
        highlight.patch(style::workspace_remote())
    } else {
        style::text().patch(highlight)
    };
    let mut spans = vec![Span::styled(marker, style::strong().patch(highlight))];
    if !remote_prefix.is_empty() {
        spans.push(Span::styled(remote_prefix, label_style));
    }
    spans.push(Span::styled(label, label_style));
    if draw_closed {
        spans.push(Span::styled(closed_tag, style::muted().patch(highlight)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(area.x, y, area.width, 1),
    );
}

#[cfg(test)]
mod tests;
