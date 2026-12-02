//! 远程终端选择模态弹窗：顶部搜索过滤框、`remote hosts` 分割线、双行主机列表、
//! 可选右缘滚动条与底部 `connect / clear / cancel` 胶囊按钮（交互与外观对齐 `AgentTitleDialog`）。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::overlay::{RemoteConnectDialog, RemoteHostRow};
use crate::ui::widgets;
use crate::ui::{style, text};

use super::dialog::{BUTTON_GAP, render_buttons, render_input};

/// 弹窗宽度与高度范围（行）：每条主机占两行，最多同时展示 5 条（对齐 `AgentTitleDialog`）。
const REMOTE_CONNECT_WIDTH: u16 = 56;
const REMOTE_CONNECT_MIN_HEIGHT: u16 = 9;
const REMOTE_CONNECT_MAX_HEIGHT: u16 = 17;
const REMOTE_CONNECT_MAX_ENTRIES: usize = 5;
const REMOTE_CONNECT_BUTTONS: [&str; 3] = [
    text::BUTTON_CONNECT,
    text::BUTTON_CLEAR,
    text::BUTTON_CANCEL,
];

/// 远程终端弹窗底部按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteConnectButton {
    Connect,
    Clear,
    Cancel,
}

/// 弹窗几何；高度随主机条目数增长并夹取在 `9..=17`。
pub fn remote_connect_shell(screen: Rect, row_count: usize) -> Option<widgets::modal::ModalShell> {
    let entries = row_count.clamp(1, REMOTE_CONNECT_MAX_ENTRIES) as u16;
    let height = entries
        .saturating_mul(2)
        .saturating_add(7)
        .clamp(REMOTE_CONNECT_MIN_HEIGHT, REMOTE_CONNECT_MAX_HEIGHT);
    widgets::modal::layout(screen, REMOTE_CONNECT_WIDTH, height)
}

/// 顶部搜索输入框矩形（内框第 0 行）。
pub fn remote_connect_search_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    (shell.inner.width > 0 && shell.inner.height > 0).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y,
        shell.inner.width,
        1,
    ))
}

/// 列表可视双行条目数：扣除输入行、分割线、按钮行。
pub fn remote_connect_max_rows(shell: &widgets::modal::ModalShell) -> usize {
    usize::from(shell.inner.height.saturating_sub(3)) / 2
}

/// 列表区域矩形：分割线下方到按钮行之前。
pub fn remote_connect_rows_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    let list_height = shell.inner.height.saturating_sub(3);
    (shell.inner.width > 0 && list_height >= 2).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y.saturating_add(2),
        shell.inner.width,
        list_height,
    ))
}

/// 列表窗口起点（按条目计）：显式 `viewport` 优先，否则保证当前高亮条目可见。
pub fn remote_connect_visible_start(dialog: &RemoteConnectDialog, max_rows: usize) -> usize {
    if max_rows == 0 {
        return 0;
    }
    let total = dialog.filtered_indices().len();
    let max_start = total.saturating_sub(max_rows);
    if let Some(viewport) = dialog.viewport {
        return viewport.min(max_start);
    }
    dialog
        .selected
        .saturating_add(1)
        .saturating_sub(max_rows)
        .min(max_start)
}

/// 列表右缘滚动条几何；未溢出或宽度不足 2 列返回 None。
pub fn remote_connect_scrollbar(
    shell: &widgets::modal::ModalShell,
    dialog: &RemoteConnectDialog,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let area = remote_connect_rows_rect(shell)?;
    if area.width < 2 || area.height < 2 {
        return None;
    }
    let total = dialog.filtered_indices().len();
    let visible = remote_connect_max_rows(shell);
    if visible == 0 {
        return None;
    }
    let track_height = u16::try_from(visible.saturating_mul(2))
        .unwrap_or(u16::MAX)
        .min(area.height);
    let track_area = Rect::new(area.x, area.y, area.width, track_height);
    let start = remote_connect_visible_start(dialog, visible);
    widgets::scrollbar::layout(track_area, total, visible, start)
}

/// 命中列表某条主机；返回 `dialog.filtered_indices()` 下标（同一条目两行命中同一下标，排除滚动条列）。
pub fn remote_connect_row_at(
    shell: &widgets::modal::ModalShell,
    dialog: &RemoteConnectDialog,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = remote_connect_rows_rect(shell)?;
    if column < area.x || column >= area.right() || row < area.y || row >= area.bottom() {
        return None;
    }
    if remote_connect_scrollbar(shell, dialog)
        .is_some_and(|bar| bar.track.contains((column, row).into()))
    {
        return None;
    }
    let max_rows = remote_connect_max_rows(shell);
    let offset = usize::from(row - area.y) / 2;
    if offset >= max_rows {
        return None;
    }
    let start = remote_connect_visible_start(dialog, max_rows);
    let filtered = dialog.filtered_indices();
    let index = start.checked_add(offset)?;
    (index < filtered.len()).then_some(index)
}

/// 命中弹窗底部按钮；内框高度不足 2 行时不命中，避免与输入行重叠。
pub fn remote_connect_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<RemoteConnectButton> {
    if shell.inner.height < 2 {
        return None;
    }
    let rects = widgets::modal::button_row(
        shell.inner,
        &REMOTE_CONNECT_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(RemoteConnectButton::Connect),
        Some(1) => Some(RemoteConnectButton::Clear),
        Some(2) => Some(RemoteConnectButton::Cancel),
        _ => None,
    }
}

/// 渲染远程终端选择弹窗；返回搜索输入框的硬件光标位置。
pub(super) fn render_remote_connect(
    frame: &mut Frame<'_>,
    screen: Rect,
    dialog: &RemoteConnectDialog,
) -> Option<(u16, u16)> {
    let shell = remote_connect_shell(screen, dialog.rows.len())?;
    widgets::modal::render(frame, &shell, text::REMOTE_CONNECT_TITLE);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    let cursor = render_input(
        frame,
        Rect::new(shell.inner.x, shell.inner.y, shell.inner.width, 1),
        dialog.query.text(),
        dialog.query.cursor(),
        dialog.query.selection(),
        Some(text::REMOTE_CONNECT_SEARCH),
    );
    if shell.inner.height >= 3 {
        render_section_rule(frame, shell.inner);
        render_host_rows(frame, &shell, dialog);
    }
    if shell.inner.height >= 2 {
        let can_connect = dialog.selected_host().is_some();
        let primary_style = if can_connect {
            style::button_primary()
        } else {
            style::muted()
        };
        render_buttons(
            frame,
            &widgets::modal::button_row(
                shell.inner,
                &REMOTE_CONNECT_BUTTONS,
                BUTTON_GAP,
                shell.inner.height.saturating_sub(1),
            ),
            &[
                (text::BUTTON_CONNECT, primary_style),
                (text::BUTTON_CLEAR, style::button_secondary()),
                (text::BUTTON_CANCEL, style::button_secondary()),
            ],
        );
    }
    cursor
}

/// `remote hosts` 紧凑分割线（与 `AgentTitleDialog` 的 `recent` 分割线保持一致）。
fn render_section_rule(frame: &mut Frame<'_>, inner: Rect) {
    let y = inner.y.saturating_add(1);
    frame.render_widget(
        Paragraph::new(text::DIVIDER_MID.repeat(usize::from(inner.width)))
            .style(style::border(false)),
        Rect::new(inner.x, y, inner.width, 1),
    );
    let start_x = inner.x.saturating_add(widgets::border_text::EDGE_DASHES);
    let limit_x = inner
        .right()
        .saturating_sub(widgets::border_text::EDGE_DASHES);
    widgets::border_text::paint_left_spans(
        frame.buffer_mut(),
        start_x,
        y,
        limit_x,
        &[(text::REMOTE_CONNECT_SECTION, style::muted_on_border())],
    );
}

/// 渲染双行主机列表或居中空态，溢出时右缘绘制滚动条 `▐`。
fn render_host_rows(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    dialog: &RemoteConnectDialog,
) {
    let Some(list_area) = remote_connect_rows_rect(shell) else {
        return;
    };
    let filtered = dialog.filtered_indices();
    if filtered.is_empty() {
        let label = if dialog.rows.is_empty() {
            text::REMOTE_CONNECT_EMPTY
        } else {
            text::REMOTE_CONNECT_NO_MATCH
        };
        let clipped = text::ellipsize_width(label, usize::from(list_area.width));
        let label_width = u16::try_from(clipped.width()).unwrap_or(u16::MAX);
        let x = list_area
            .x
            .saturating_add(list_area.width.saturating_sub(label_width) / 2);
        let y = list_area
            .y
            .saturating_add(list_area.height.saturating_sub(1) / 2);
        frame.buffer_mut().set_stringn(
            x,
            y,
            &clipped,
            usize::from(list_area.width),
            style::muted(),
        );
        return;
    }

    let scrollbar = remote_connect_scrollbar(shell, dialog);
    let content_area = if scrollbar.is_some() {
        Rect::new(
            list_area.x,
            list_area.y,
            list_area.width.saturating_sub(1),
            list_area.height,
        )
    } else {
        list_area
    };
    let max_rows = remote_connect_max_rows(shell);
    let start = remote_connect_visible_start(dialog, max_rows);
    for (visible, &row_idx) in filtered.iter().skip(start).take(max_rows).enumerate() {
        let Some(host) = dialog.rows.get(row_idx) else {
            continue;
        };
        let y = content_area
            .y
            .saturating_add((visible as u16).saturating_mul(2));
        render_host_row(
            frame,
            content_area,
            y,
            host,
            dialog.selected == start + visible,
        );
    }
    if let Some(bar) = scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }
}

/// 单条双行主机：第 1 行 `❯ user@ip` + 可选 `(connected)`，第 2 行 `  SSH · port N`；选中铺底色。
fn render_host_row(frame: &mut Frame<'_>, area: Rect, y: u16, row: &RemoteHostRow, selected: bool) {
    let highlight = if selected {
        style::overlay_selection()
    } else {
        Style::default()
    };
    if selected {
        frame
            .buffer_mut()
            .set_style(Rect::new(area.x, y, area.width, 2), highlight);
    }
    let width = usize::from(area.width);
    let marker = if selected {
        format!("{} ", text::AGENT_SELECTED_MARKER)
    } else {
        "  ".to_string()
    };
    let tag = if row.connected {
        text::REMOTE_CONNECTED_TAG
    } else {
        ""
    };
    let tag_width = tag.width();
    let reserve_tag = if tag_width > 0 { tag_width + 1 } else { 0 };
    let title_width = width
        .saturating_sub(marker.width())
        .saturating_sub(reserve_tag)
        .max(1);
    let title = text::ellipsize_width(&row.display_target, title_width);
    let padding = width.saturating_sub(marker.width() + title.width() + tag_width);
    let title_style = if selected {
        style::text().patch(highlight).patch(style::strong())
    } else {
        style::text()
    };
    let mut line1 = vec![
        Span::styled(marker, style::strong().patch(highlight)),
        Span::styled(title, title_style),
        Span::styled(" ".repeat(padding), Style::default().patch(highlight)),
    ];
    if !tag.is_empty() {
        line1.push(Span::styled(tag, highlight.patch(style::accent())));
    }
    frame.render_widget(
        Paragraph::new(Line::from(line1)),
        Rect::new(area.x, y, area.width, 1),
    );

    let subtitle = match row.os {
        Some(os) => format!(
            "{} · {}{}",
            os.label(),
            text::REMOTE_SSH_PORT_PREFIX,
            row.port
        ),
        None => format!("{}{}", text::REMOTE_SSH_PORT_PREFIX, row.port),
    };
    let sub_width = width.saturating_sub(2);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  ", Style::default().patch(highlight)),
            Span::styled(
                text::ellipsize_width(&subtitle, sub_width),
                style::muted().patch(highlight),
            ),
        ])),
        Rect::new(area.x, y.saturating_add(1), area.width, 1),
    );
}

#[cfg(test)]
mod tests;
