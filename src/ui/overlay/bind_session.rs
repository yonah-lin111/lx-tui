//! Bind session 弹窗：搜索框、分割线、历史会话双行列表、滚动条、几何与命中。

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use unicode_width::UnicodeWidthStr;

use crate::agent_session::AgentSessionSummary;
use crate::app::overlay::BindSessionDialog;
use crate::ui::widgets;
use crate::ui::{style, text};

use super::dialog::{BUTTON_GAP, render_buttons, render_input};
use super::openclaw_notice::format_relative_time_ms;

/// 弹窗宽度与最大可见会话条目数（每条占 2 行）。
const BIND_SESSION_WIDTH: u16 = 56;
const BIND_SESSION_MAX_ENTRIES: usize = 7;
const BIND_SESSION_BUTTONS: [&str; 2] = [text::BUTTON_BIND, text::BUTTON_CANCEL];

/// Bind session 弹窗按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindSessionButton {
    Bind,
    Cancel,
}

/// 弹窗几何：高度随会话数量增长（每条 2 行，夹在 1..=7 条，共 2..=14 列表行 + 8 框行）。
pub fn bind_session_shell(
    screen: Rect,
    session_count: usize,
) -> Option<widgets::modal::ModalShell> {
    let entries = session_count.clamp(1, BIND_SESSION_MAX_ENTRIES) as u16;
    let rows = entries.saturating_mul(2);
    widgets::modal::layout(screen, BIND_SESSION_WIDTH, rows.saturating_add(8))
}

fn header_rows(shell: &widgets::modal::ModalShell) -> u16 {
    if shell.inner.height >= 4 { 2 } else { 1 }
}

fn footer_rows(shell: &widgets::modal::ModalShell) -> u16 {
    if shell.inner.height >= 6 {
        2
    } else if shell.inner.height >= 2 {
        1
    } else {
        0
    }
}

/// 列表区域可用视觉行数。
pub fn bind_session_max_rows(shell: &widgets::modal::ModalShell) -> usize {
    usize::from(
        shell
            .inner
            .height
            .saturating_sub(header_rows(shell) + footer_rows(shell)),
    )
}

/// 列表可视完整会话条目数（每条 2 行）。
pub fn bind_session_max_items(shell: &widgets::modal::ModalShell) -> usize {
    bind_session_max_rows(shell) / 2
}

/// 列表窗口起点（条目下标）：显式视口优先（滚轮/滚动条）；否则夹紧高亮项保证可见。
pub fn bind_session_visible_start(dialog: &BindSessionDialog, max_items: usize) -> usize {
    let total = dialog.filtered_indices().len();
    if max_items == 0 || total == 0 {
        return 0;
    }
    let max_start = total.saturating_sub(max_items);
    if let Some(offset) = dialog.viewport {
        return offset.min(max_start);
    }
    let selected = dialog.selected.min(total - 1);
    selected.saturating_add(1).saturating_sub(max_items)
}

/// 搜索框矩形；内框无行时不可见。
pub fn bind_session_search_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    (shell.inner.width > 0 && shell.inner.height > 0).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y,
        shell.inner.width,
        1,
    ))
}

/// 列表矩形：搜索框与分割线下方到呼吸行/按钮行之前。
pub fn bind_session_rows_rect(shell: &widgets::modal::ModalShell) -> Option<Rect> {
    let max_rows = bind_session_max_rows(shell);
    (shell.inner.width > 0 && max_rows > 0).then_some(Rect::new(
        shell.inner.x,
        shell.inner.y.saturating_add(header_rows(shell)),
        shell.inner.width,
        max_rows as u16,
    ))
}

/// 列表右缘滚动条几何；未溢出或宽度不足 2 列时返回 None。
pub fn bind_session_scrollbar(
    shell: &widgets::modal::ModalShell,
    dialog: &BindSessionDialog,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if dialog.loading {
        return None;
    }
    let area = bind_session_rows_rect(shell)?;
    let visible_items = bind_session_max_items(shell);
    if area.width < 2 || visible_items == 0 {
        return None;
    }
    let track_area = Rect {
        height: u16::try_from(visible_items.saturating_mul(2))
            .unwrap_or(u16::MAX)
            .min(area.height),
        ..area
    };
    let total = dialog.filtered_indices().len();
    let start = bind_session_visible_start(dialog, visible_items);
    widgets::scrollbar::layout(track_area, total, visible_items, start)
}

/// 命中候选条目；返回 `dialog.filtered_indices()` 下标（排除滚动条列）。
pub fn bind_session_row_at(
    shell: &widgets::modal::ModalShell,
    dialog: &BindSessionDialog,
    column: u16,
    row: u16,
) -> Option<usize> {
    if dialog.loading {
        return None;
    }
    let area = bind_session_rows_rect(shell)?;
    let visible_items = bind_session_max_items(shell);
    if visible_items == 0 {
        return None;
    }
    let usable_bottom = area
        .y
        .saturating_add((visible_items.saturating_mul(2)) as u16)
        .min(area.bottom());
    if column < area.x || column >= area.right() || row < area.y || row >= usable_bottom {
        return None;
    }
    if bind_session_scrollbar(shell, dialog)
        .is_some_and(|bar| bar.track.contains((column, row).into()))
    {
        return None;
    }
    let item_offset = usize::from(row - area.y) / 2;
    let start = bind_session_visible_start(dialog, visible_items);
    let index = start.checked_add(item_offset)?;
    (index < dialog.filtered_indices().len()).then_some(index)
}

/// 命中弹窗按钮；内框不足 2 行时没有独立按钮行。
pub fn bind_session_button_at(
    shell: &widgets::modal::ModalShell,
    column: u16,
    row: u16,
) -> Option<BindSessionButton> {
    if shell.inner.height < 2 {
        return None;
    }
    let rects = widgets::modal::button_row(
        shell.inner,
        &BIND_SESSION_BUTTONS,
        BUTTON_GAP,
        shell.inner.height.saturating_sub(1),
    );
    match widgets::modal::button_at(&rects, column, row) {
        Some(0) => Some(BindSessionButton::Bind),
        Some(1) => Some(BindSessionButton::Cancel),
        _ => None,
    }
}

/// 渲染 `Bind session` 弹窗：标题、搜索框、分隔线、双行历史会话列表、滚动条与按钮。
pub(super) fn render_bind_session(
    frame: &mut Frame<'_>,
    screen: Rect,
    dialog: &BindSessionDialog,
) -> Option<(u16, u16)> {
    let shell = bind_session_shell(screen, dialog.sessions.len())?;
    let title = format!(
        "{} · {}",
        text::BIND_SESSION_TITLE_PREFIX,
        text::agent_label(dialog.kind)
    );
    widgets::modal::render(frame, &shell, &title);
    if shell.inner.width == 0 || shell.inner.height == 0 {
        return None;
    }
    let cursor = bind_session_search_rect(&shell).and_then(|area| {
        render_input(
            frame,
            area,
            dialog.query.text(),
            dialog.query.cursor(),
            dialog.query.selection(),
            Some(text::BIND_SESSION_SEARCH_PLACEHOLDER),
        )
    });
    if shell.inner.height >= 4 {
        let divider_area = Rect::new(
            shell.inner.x,
            shell.inner.y.saturating_add(1),
            shell.inner.width,
            1,
        );
        frame.render_widget(
            Paragraph::new(text::DIVIDER_MID.repeat(usize::from(shell.inner.width)))
                .style(style::border(false)),
            divider_area,
        );
    }
    render_rows(frame, &shell, dialog);
    if shell.inner.height >= 2 {
        let bind_style = if dialog.selected_session().is_some() {
            style::button_primary()
        } else {
            style::muted()
        };
        render_buttons(
            frame,
            &widgets::modal::button_row(
                shell.inner,
                &BIND_SESSION_BUTTONS,
                BUTTON_GAP,
                shell.inner.height.saturating_sub(1),
            ),
            &[
                (text::BUTTON_BIND, bind_style),
                (text::BUTTON_CANCEL, style::button_secondary()),
            ],
        );
    }
    cursor
}

fn render_rows(
    frame: &mut Frame<'_>,
    shell: &widgets::modal::ModalShell,
    dialog: &BindSessionDialog,
) {
    let Some(area) = bind_session_rows_rect(shell) else {
        return;
    };
    let empty_message = if dialog.loading {
        Some(text::BIND_SESSION_LOADING)
    } else if dialog.sessions.is_empty() {
        Some(text::BIND_SESSION_EMPTY)
    } else if dialog.filtered_indices().is_empty() {
        Some(text::BIND_SESSION_NO_MATCH)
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

    let max_items = bind_session_max_items(shell);
    if max_items == 0 {
        return;
    }
    let filtered = dialog.filtered_indices();
    let scrollbar = bind_session_scrollbar(shell, dialog);
    let list_area = if scrollbar.is_some() {
        Rect {
            width: area.width.saturating_sub(1),
            ..area
        }
    } else {
        area
    };
    let start = bind_session_visible_start(dialog, max_items);
    let now_ms = crate::ui::main_content::lx::current_epoch_ms();
    for (visible, session_idx) in filtered.iter().skip(start).take(max_items).enumerate() {
        let Some(session) = dialog.sessions.get(*session_idx) else {
            continue;
        };
        let row_y = list_area.y.saturating_add((visible * 2) as u16);
        let is_bound = dialog.current_session_id.as_deref() == Some(session.id.as_str());
        render_session_entry(
            frame,
            list_area,
            row_y,
            session,
            start + visible == dialog.selected,
            is_bound,
            now_ms,
        );
    }
    if let Some(bar) = scrollbar {
        widgets::scrollbar::render(frame, &bar);
    }
}

fn render_session_entry(
    frame: &mut Frame<'_>,
    area: Rect,
    y: u16,
    session: &AgentSessionSummary,
    selected: bool,
    is_bound: bool,
    now_ms: i64,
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
    let time_label = if session.activity_ts_ms() > 0 {
        format_relative_time_ms(session.activity_ts_ms(), now_ms)
    } else {
        String::new()
    };
    let time_w = time_label.width();
    let title_raw = session
        .title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let (title_text, title_style) = match title_raw {
        Some(t) => (t, style::text().patch(highlight)),
        None => (text::AGENT_NO_TITLE, style::muted().patch(highlight)),
    };
    let max_title_w = width
        .saturating_sub(marker.width())
        .saturating_sub(time_w)
        .saturating_sub(usize::from(time_w > 0))
        .max(1);
    let clipped_title = text::ellipsize_width(title_text, max_title_w);
    let pad1 = width.saturating_sub(marker.width() + clipped_title.width() + time_w);
    let mut line1_spans = vec![
        Span::styled(marker, style::strong().patch(highlight)),
        Span::styled(clipped_title, title_style),
        Span::styled(" ".repeat(pad1), Style::default().patch(highlight)),
    ];
    if !time_label.is_empty() {
        line1_spans.push(Span::styled(time_label, style::muted().patch(highlight)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(line1_spans)),
        Rect::new(area.x, y, area.width, 1),
    );

    // 第二行：缩进 + 中间省略短 ID + 右侧可选 `(bound)` 强调标记。
    let indent = "  ";
    let bound_tag = is_bound.then_some(text::BIND_SESSION_BOUND_TAG);
    let bound_w = bound_tag.map(|tag| tag.width() + 1).unwrap_or(0);
    let max_id_w = width
        .saturating_sub(indent.width())
        .saturating_sub(bound_w)
        .max(1);
    let clipped_id = text::ellipsize_middle(&session.id, max_id_w);
    let mut line2_spans = vec![
        Span::styled(indent, Style::default().patch(highlight)),
        Span::styled(clipped_id.clone(), style::muted().patch(highlight)),
    ];
    if let Some(tag) = bound_tag {
        let pad2 = width.saturating_sub(indent.width() + clipped_id.width() + tag.width());
        line2_spans.push(Span::styled(
            " ".repeat(pad2),
            Style::default().patch(highlight),
        ));
        line2_spans.push(Span::styled(tag, style::accent().patch(highlight)));
    }
    frame.render_widget(
        Paragraph::new(Line::from(line2_spans)),
        Rect::new(area.x, y.saturating_add(1), area.width, 1),
    );
}

#[cfg(test)]
mod tests;
