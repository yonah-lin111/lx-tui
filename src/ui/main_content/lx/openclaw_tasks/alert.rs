//! 顶部应用内提醒横幅（`OpenClawAlert`，将在后续阶段整体移除）。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::widgets::{Block, Widget};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AppState, OpenClawAlert};
use crate::ui::widgets::clear;
use crate::ui::{style, text};

/// 顶部应用内提醒横幅可点击动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawAlertAction {
    Open,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AlertLayout {
    pub(super) box_rect: Rect,
    pub(super) open_button: Rect,
    pub(super) dismiss_button: Rect,
    pub(super) body_rows: usize,
}

fn alert_open_label() -> String {
    format!("[ {} {} ]", text::key::ENTER, text::OPENCLAW_ALERT_OPEN)
}

fn alert_dismiss_label() -> String {
    format!("[ {} ]", text::OPENCLAW_ALERT_DISMISS_GLYPH)
}

fn alert_body_lines(body: &str, inner_w: usize) -> Vec<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() || inner_w == 0 {
        return Vec::new();
    }
    let mut lines = text::wrap(trimmed, inner_w);
    if lines.len() > 2 {
        lines.truncate(2);
        if let Some(last) = lines.last_mut() {
            let clipped = text::truncate_to_width(last, inner_w.saturating_sub(1));
            *last = format!("{clipped}…");
        }
    }
    lines
}

pub(super) fn alert_layout(frame_area: Rect, alert: &OpenClawAlert) -> Option<AlertLayout> {
    if frame_area.width < 20 || frame_area.height < 3 {
        return None;
    }
    let box_w = frame_area
        .width
        .saturating_sub(4)
        .clamp(24.min(frame_area.width), 76.min(frame_area.width));
    let box_x = frame_area
        .x
        .saturating_add(frame_area.width.saturating_sub(box_w) / 2);
    let box_y = if frame_area.height >= 6 {
        frame_area.y.saturating_add(1)
    } else {
        frame_area.y
    };
    let inner_w = usize::from(box_w.saturating_sub(4));
    let body_lines = alert_body_lines(&alert.body, inner_w);
    let max_h = frame_area.bottom().saturating_sub(box_y);
    let ideal_h = 3u16.saturating_add(u16::try_from(body_lines.len()).unwrap_or(0));
    let box_h = ideal_h.min(max_h);
    if box_h < 3 {
        return None;
    }
    let box_rect = Rect::new(box_x, box_y, box_w, box_h);

    let header_y = box_y.saturating_add(1);
    let inner_right = box_rect.right().saturating_sub(2);
    let dismiss_label = alert_dismiss_label();
    let open_label = alert_open_label();
    let dismiss_w = u16::try_from(dismiss_label.width()).unwrap_or(5);
    let open_w = u16::try_from(open_label.width()).unwrap_or(10);

    let dismiss_x = inner_right.saturating_sub(dismiss_w);
    let open_x = dismiss_x.saturating_sub(1).saturating_sub(open_w);
    let dismiss_button = Rect::new(dismiss_x, header_y, dismiss_w, 1);
    let open_button = if open_x >= box_rect.x.saturating_add(2) {
        Rect::new(open_x, header_y, open_w, 1)
    } else {
        Rect::default()
    };

    Some(AlertLayout {
        box_rect,
        open_button,
        dismiss_button,
        body_rows: usize::from(box_h.saturating_sub(3)),
    })
}

/// 返回顶部应用内提醒横幅的外框矩形（供 hover 检测与点击防穿透）。
pub fn openclaw_alert_rect(frame_area: Rect, state: &AppState) -> Option<Rect> {
    let alert = state.openclaw_alert.as_ref()?;
    alert_layout(frame_area, alert).map(|lay| lay.box_rect)
}

/// 顶部应用内提醒横幅鼠标按钮命中测试。
pub fn openclaw_alert_hit(
    frame_area: Rect,
    state: &AppState,
    col: u16,
    row: u16,
) -> Option<OpenClawAlertAction> {
    let alert = state.openclaw_alert.as_ref()?;
    let lay = alert_layout(frame_area, alert)?;
    let pos = (col, row).into();
    if lay.open_button.width > 0 && lay.open_button.contains(pos) {
        return Some(OpenClawAlertAction::Open);
    }
    if lay.dismiss_button.width > 0 && lay.dismiss_button.contains(pos) {
        return Some(OpenClawAlertAction::Dismiss);
    }
    None
}

/// 绘制全屏顶部应用内提醒横幅（跨 Native / Web / Terminal / Automation 所有界面可见）。
pub fn draw_alert_banner(frame_area: Rect, buf: &mut Buffer, state: &AppState) -> Option<Rect> {
    let alert = state.openclaw_alert.as_ref()?;
    let lay = alert_layout(frame_area, alert)?;
    clear::render_buffer(buf, lay.box_rect);
    Block::bordered()
        .border_style(style::openclaw_alert_border())
        .render(lay.box_rect, buf);

    let header_y = lay.box_rect.y.saturating_add(1);
    let title_x = lay.box_rect.x.saturating_add(2);
    let title_limit = if lay.open_button.width > 0 {
        lay.open_button.x.saturating_sub(1)
    } else {
        lay.dismiss_button.x.saturating_sub(1)
    };
    let title_avail = usize::from(title_limit.saturating_sub(title_x));
    if title_avail > 0 {
        let title_text = format!("{} {}", text::OPENCLAW_ALERT_ICON, alert.title);
        let clipped = text::truncate_to_width(&title_text, title_avail);
        buf.set_stringn(
            title_x,
            header_y,
            &clipped,
            title_avail,
            style::openclaw_alert_title(),
        );
    }

    if lay.open_button.width > 0 {
        let open_label = alert_open_label();
        buf.set_stringn(
            lay.open_button.x,
            lay.open_button.y,
            &open_label,
            usize::from(lay.open_button.width),
            style::openclaw_alert_button_primary(),
        );
    }
    if lay.dismiss_button.width > 0 {
        let dismiss_label = alert_dismiss_label();
        buf.set_stringn(
            lay.dismiss_button.x,
            lay.dismiss_button.y,
            &dismiss_label,
            usize::from(lay.dismiss_button.width),
            style::openclaw_alert_button_secondary(),
        );
    }

    let inner_w = usize::from(lay.box_rect.width.saturating_sub(4));
    for (idx, line) in alert_body_lines(&alert.body, inner_w)
        .into_iter()
        .take(lay.body_rows)
        .enumerate()
    {
        let y = header_y
            .saturating_add(1)
            .saturating_add(u16::try_from(idx).unwrap_or(0));
        let clipped = clip_str(&line, inner_w);
        buf.set_stringn(title_x, y, &clipped, inner_w, style::openclaw_alert_body());
    }

    Some(lay.box_rect)
}

fn clip_str(s: &str, max_width: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let w = ch.width().unwrap_or(0);
        if used.saturating_add(w) > max_width {
            break;
        }
        out.push(ch);
        used = used.saturating_add(w);
    }
    out
}
