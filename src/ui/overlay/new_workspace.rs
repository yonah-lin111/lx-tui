//! 新建工作区双 Tab（`Local` | `Remote`）模态弹窗几何、命中与渲染。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::app::overlay::{NewWorkspace, NewWorkspaceRemoteRow, NewWorkspaceTab};
use crate::ui::widgets;
use crate::ui::{style, text};

use super::dialog::{BUTTON_GAP, render_buttons, render_input};

const NEW_WORKSPACE_WIDTH: u16 = 56;
const NEW_WORKSPACE_LOCAL_HEIGHT: u16 = 8;
const NEW_WORKSPACE_REMOTE_MIN_HEIGHT: u16 = 12;
const NEW_WORKSPACE_REMOTE_MAX_HEIGHT: u16 = 20;
const NEW_WORKSPACE_REMOTE_MAX_ENTRIES: usize = 5;

pub(crate) const NEW_WORKSPACE_BUTTONS: [&str; 3] =
    [text::BUTTON_CREATE, text::BUTTON_CLEAR, text::BUTTON_CANCEL];
pub(crate) const NEW_WORKSPACE_CONFIRM_BUTTONS: [&str; 3] = [
    text::BUTTON_CONFIRM,
    text::BUTTON_CLEAR,
    text::BUTTON_CANCEL,
];
pub(crate) const NEW_WORKSPACE_OPEN_BUTTONS: [&str; 3] =
    [text::BUTTON_OPEN, text::BUTTON_CLEAR, text::BUTTON_CANCEL];

/// 新建工作区浮层按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewWorkspaceButton {
    Create,
    Clear,
    Cancel,
}

/// 弹窗外框与内框几何：按当前 Tab 自适应高度。
pub fn new_workspace_shell(
    screen: Rect,
    dialog: &NewWorkspace,
) -> Option<widgets::modal::ModalShell> {
    let height = match dialog.tab {
        NewWorkspaceTab::Local => NEW_WORKSPACE_LOCAL_HEIGHT,
        NewWorkspaceTab::Remote => {
            let entries = dialog
                .remote_rows
                .len()
                .clamp(1, NEW_WORKSPACE_REMOTE_MAX_ENTRIES) as u16;
            entries.saturating_mul(2).saturating_add(10).clamp(
                NEW_WORKSPACE_REMOTE_MIN_HEIGHT,
                NEW_WORKSPACE_REMOTE_MAX_HEIGHT,
            )
        }
    };
    widgets::modal::layout(screen, NEW_WORKSPACE_WIDTH, height)
}

fn tab_bar_y(shell: &widgets::modal::ModalShell) -> Option<u16> {
    (shell.area.height >= 6).then_some(shell.area.y.saturating_add(2))
}

/// 顶栏 `Local │ Remote` 两个 Tab 的命中矩形。
pub fn new_workspace_tab_rects(shell: &widgets::modal::ModalShell) -> Option<(Rect, Rect)> {
    let y = tab_bar_y(shell)?;
    if shell.inner.width < 4 {
        return None;
    }
    let start_x = shell.inner.x.saturating_add(1);
    let max_right = shell.inner.right();
    let local_label = format!(" {} ", text::NEW_WORKSPACE_TAB_LOCAL);
    let remote_label = format!(" {} ", text::NEW_WORKSPACE_TAB_REMOTE);

    let local_w = u16::try_from(local_label.width())
        .unwrap_or(u16::MAX)
        .min(max_right.saturating_sub(start_x));
    let local_rect = Rect::new(start_x, y, local_w, 1);

    let sep_w = u16::try_from(text::STRIP_LINE.width()).unwrap_or(1);
    let remote_x = local_rect.right().saturating_add(sep_w);
    let avail_remote = max_right.saturating_sub(remote_x);
    let remote_w = u16::try_from(remote_label.width())
        .unwrap_or(u16::MAX)
        .min(avail_remote);
    let remote_rect = Rect::new(remote_x, y, remote_w, 1);

    Some((local_rect, remote_rect))
}

/// 命中弹窗顶部 Tab 栏。
pub fn new_workspace_tab_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<NewWorkspaceTab> {
    let (local_rect, remote_rect) = new_workspace_tab_rects(shell)?;
    if local_rect.width > 0 && local_rect.contains((column, row).into()) {
        Some(NewWorkspaceTab::Local)
    } else if remote_rect.width > 0 && remote_rect.contains((column, row).into()) {
        Some(NewWorkspaceTab::Remote)
    } else {
        None
    }
}

/// 当前 Tab 单行输入框矩形（`Local` 为路径输入，`Remote` 为搜索过滤框）。
pub fn new_workspace_input_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    let y = if shell.area.height >= 6 && shell.inner.height >= 2 {
        shell.inner.y.saturating_add(1)
    } else {
        shell.inner.y
    };
    Some(Rect::new(shell.inner.x, y, shell.inner.width, 1))
}

/// Remote Tab 分割线行号。
fn remote_divider_y(shell: &widgets::modal::ModalShell) -> Option<u16> {
    let input = new_workspace_input_rect(shell)?;
    let y = input.y.saturating_add(1);
    (shell.inner.bottom().saturating_sub(y) >= 2).then_some(y)
}

/// Remote Tab 列表可视双行条目数。
pub fn new_workspace_remote_max_rows(shell: &widgets::modal::ModalShell) -> usize {
    new_workspace_remote_rows_rect(shell).map_or(0, |rect| usize::from(rect.height) / 2)
}

/// Remote Tab 主机列表区域矩形。
pub fn new_workspace_remote_rows_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    let divider_y = remote_divider_y(shell)?;
    let list_y = divider_y.saturating_add(1);
    // 预留底部按钮行（至少 1 行）；高度充裕时在列表与按钮之间保留 1 行呼吸区。
    let footer_reserved = if shell.inner.bottom().saturating_sub(list_y) >= 4 {
        2
    } else {
        1
    };
    let list_height = shell
        .inner
        .bottom()
        .saturating_sub(list_y)
        .saturating_sub(footer_reserved);
    (shell.inner.width > 0 && list_height >= 2).then_some(Rect::new(
        shell.inner.x,
        list_y,
        shell.inner.width,
        list_height,
    ))
}

/// Remote Tab 列表窗口起点（按条目计）：显式 `remote_viewport` 优先，否则跟随 `remote_selected`。
pub fn new_workspace_remote_visible_start(dialog: &NewWorkspace, max_rows: usize) -> usize {
    if max_rows == 0 {
        return 0;
    }
    let total = dialog.filtered_remote_indices().len();
    let max_start = total.saturating_sub(max_rows);
    if let Some(viewport) = dialog.remote_viewport {
        return viewport.min(max_start);
    }
    dialog
        .remote_selected
        .saturating_add(1)
        .saturating_sub(max_rows)
        .min(max_start)
}

/// Remote Tab 列表右缘滚动条几何；未溢出或宽度不足 2 列返回 None。
pub fn new_workspace_remote_scrollbar(
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let area = new_workspace_remote_rows_rect(shell)?;
    if area.width < 2 || area.height < 2 {
        return None;
    }
    let total = dialog.filtered_remote_indices().len();
    let visible = new_workspace_remote_max_rows(shell);
    if visible == 0 {
        return None;
    }
    let track_height = u16::try_from(visible.saturating_mul(2))
        .unwrap_or(u16::MAX)
        .min(area.height);
    let track_area = Rect::new(area.x, area.y, area.width, track_height);
    let start = new_workspace_remote_visible_start(dialog, visible);
    widgets::scrollbar::layout(track_area, total, visible, start)
}

/// 命中 Remote Tab 主机行；返回 `dialog.filtered_remote_indices()` 下标（排除滚动条列）。
pub fn new_workspace_remote_row_at(
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
    column: u16,
    row: u16,
) -> Option<usize> {
    let area = new_workspace_remote_rows_rect(shell)?;
    if column < area.x || column >= area.right() || row < area.y || row >= area.bottom() {
        return None;
    }
    if new_workspace_remote_scrollbar(shell, dialog)
        .is_some_and(|bar| bar.track.contains((column, row).into()))
    {
        return None;
    }
    let max_rows = new_workspace_remote_max_rows(shell);
    let offset = usize::from(row - area.y) / 2;
    if offset >= max_rows {
        return None;
    }
    let start = new_workspace_remote_visible_start(dialog, max_rows);
    let filtered = dialog.filtered_remote_indices();
    let index = start.checked_add(offset)?;
    (index < filtered.len()).then_some(index)
}

fn button_labels_and_row<'a>(
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
    confirming: bool,
) -> Option<(&'a [&'a str; 3], u16)> {
    if shell.inner.height < 3 {
        return None;
    }
    let labels = match dialog.tab {
        NewWorkspaceTab::Local => {
            if confirming {
                &NEW_WORKSPACE_CONFIRM_BUTTONS
            } else {
                &NEW_WORKSPACE_BUTTONS
            }
        }
        NewWorkspaceTab::Remote => {
            if dialog.selected_remote_host().is_some_and(|row| row.opened) {
                &NEW_WORKSPACE_OPEN_BUTTONS
            } else {
                &NEW_WORKSPACE_BUTTONS
            }
        }
    };
    let row = shell.inner.height.saturating_sub(1);
    Some((labels, row))
}

/// 命中新建工作区弹窗底部按钮。
pub fn new_workspace_button_at(
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
    confirming: bool,
    column: u16,
    row: u16,
) -> Option<NewWorkspaceButton> {
    let (labels, button_row) = button_labels_and_row(shell, dialog, confirming)?;
    let rects = widgets::modal::button_row(shell.inner, labels, BUTTON_GAP, button_row);
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(NewWorkspaceButton::Create),
        Some(1) => Some(NewWorkspaceButton::Clear),
        Some(2) => Some(NewWorkspaceButton::Cancel),
        _ => None,
    }
}

/// 渲染双 Tab 新建工作区浮层；返回当前激活输入框的硬件光标位置。
pub(crate) fn render_new_workspace(
    frame: &mut Frame<'_>,
    screen: Rect,
    dialog: &NewWorkspace,
    confirming: bool,
) -> Option<(u16, u16)> {
    let shell = new_workspace_shell(screen, dialog)?;
    if shell.area.height >= 6 {
        widgets::modal::render(frame, &shell, text::NEW_WORKSPACE_TITLE);
        render_tab_bar(frame, &shell, dialog);
    } else {
        widgets::modal::render_plain(frame, &shell);
    }
    let input_rect = new_workspace_input_rect(&shell)?;

    let (cursor, primary_enabled) = match dialog.tab {
        NewWorkspaceTab::Local => {
            let cursor = render_input(
                frame,
                input_rect,
                dialog.input.text(),
                dialog.input.cursor(),
                dialog.input.selection(),
                Some(text::NEW_WORKSPACE_PLACEHOLDER),
            );
            (cursor, true)
        }
        NewWorkspaceTab::Remote => {
            let cursor = render_input(
                frame,
                input_rect,
                dialog.remote_query.text(),
                dialog.remote_query.cursor(),
                dialog.remote_query.selection(),
                Some(text::REMOTE_CONNECT_SEARCH),
            );
            if let Some(div_y) = remote_divider_y(&shell) {
                render_section_rule(frame, shell.inner, div_y);
            }
            render_remote_rows(frame, &shell, dialog);
            (cursor, dialog.selected_remote_host().is_some())
        }
    };

    if let Some((labels, button_row)) = button_labels_and_row(&shell, dialog, confirming) {
        let primary_style = if primary_enabled {
            style::button_primary()
        } else {
            style::muted()
        };
        render_buttons(
            frame,
            &widgets::modal::button_row(shell.inner, labels, BUTTON_GAP, button_row),
            &[
                (labels[0], primary_style),
                (labels[1], style::button_secondary()),
                (labels[2], style::button_secondary()),
            ],
        );
    }
    cursor
}

fn render_tab_bar(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
) {
    let Some((local_rect, remote_rect)) = new_workspace_tab_rects(shell) else {
        return;
    };
    let tab_style = |tab: NewWorkspaceTab| {
        if dialog.tab == tab {
            style::right_tab_active()
        } else if dialog.tab_hover == Some(tab) {
            style::right_tab_hover()
        } else {
            style::muted()
        }
    };
    let local_label = format!(" {} ", text::NEW_WORKSPACE_TAB_LOCAL);
    let remote_label = format!(" {} ", text::NEW_WORKSPACE_TAB_REMOTE);

    let mut spans = Vec::new();
    if local_rect.width > 0 {
        spans.push(Span::styled(
            text::ellipsize_width(&local_label, usize::from(local_rect.width)),
            tab_style(NewWorkspaceTab::Local),
        ));
    }
    let sep_x = local_rect.right();
    if sep_x < shell.inner.right() {
        spans.push(Span::styled(text::STRIP_LINE, style::muted()));
    }
    if remote_rect.width > 0 {
        spans.push(Span::styled(
            text::ellipsize_width(&remote_label, usize::from(remote_rect.width)),
            tab_style(NewWorkspaceTab::Remote),
        ));
    }
    let bar_rect = Rect::new(
        local_rect.x,
        local_rect.y,
        shell.inner.right().saturating_sub(local_rect.x),
        1,
    );
    frame.render_widget(Paragraph::new(Line::from(spans)), bar_rect);
}

fn render_section_rule(frame: &mut Frame<'_>, inner: Rect, y: u16) {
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

fn render_remote_rows(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    dialog: &NewWorkspace,
) {
    let Some(list_area) = new_workspace_remote_rows_rect(shell) else {
        return;
    };
    let filtered = dialog.filtered_remote_indices();
    if filtered.is_empty() {
        let label = if dialog.remote_rows.is_empty() {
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

    let scrollbar = new_workspace_remote_scrollbar(shell, dialog);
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
    let max_rows = new_workspace_remote_max_rows(shell);
    let start = new_workspace_remote_visible_start(dialog, max_rows);
    for (visible, &row_idx) in filtered.iter().skip(start).take(max_rows).enumerate() {
        let Some(host) = dialog.remote_rows.get(row_idx) else {
            continue;
        };
        let y = content_area
            .y
            .saturating_add((visible as u16).saturating_mul(2));
        render_remote_row(
            frame,
            content_area,
            y,
            host,
            dialog.remote_selected == start + visible,
        );
    }
    if let Some(bar) = scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }
}

fn render_remote_row(
    frame: &mut Frame<'_>,
    area: Rect,
    y: u16,
    row: &NewWorkspaceRemoteRow,
    selected: bool,
) {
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
    let tag = if row.opened {
        text::REMOTE_OPENED_TAG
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
        line1.push(Span::styled(
            tag,
            highlight.patch(style::workspace_remote()),
        ));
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
#[path = "new_workspace/tests.rs"]
mod tests;
