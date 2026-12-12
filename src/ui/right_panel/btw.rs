//! 右侧统一容器全局 `Btw` 面板渲染（`Btw-1`：顶部目标胶囊 + 单页直聊 Chat-First）。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；仅在 `state.btw_focused()` 时交出硬件光标。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::state::AppState;
use crate::app::state::right_btw::RightBtwMode;
use crate::chat::btw::external_reader::ContextOrigin;
use crate::tiling;
use crate::ui::{style, text, widgets};

/// 右侧全局 BTW 可点击命中区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RightBtwHit {
    TogglePin,
    ToggleList,
    HistoryRow(usize),
    Composer,
}

/// 渲染右侧全局 `Btw` 面板体；返回硬件光标绝对坐标。
pub(super) fn render(frame: &mut Frame<'_>, panel: Rect, state: &AppState) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let buf = frame.buffer_mut();
    let btw = &state.right_btw;

    // 1. 顶部目标胶囊行（Target: <agent · sid> [Native/Term/Workspace]   [Pin] [List]）
    let target = btw
        .effective_target()
        .cloned()
        .unwrap_or_else(|| crate::app::update::right_btw::resolve_active_target(state));
    let origin_badge = match target.origin {
        ContextOrigin::Native => text::GLOBAL_BTW_ORIGIN_NATIVE,
        ContextOrigin::Terminal => text::GLOBAL_BTW_ORIGIN_TERM,
        ContextOrigin::Workspace => text::GLOBAL_BTW_ORIGIN_WORKSPACE,
    };
    let origin_style = match target.origin {
        ContextOrigin::Native => Style::default().fg(Color::Indexed(72)),
        ContextOrigin::Terminal => Style::default().fg(Color::Indexed(173)),
        ContextOrigin::Workspace => style::muted(),
    };

    let pin_label = if btw.is_pinned() {
        text::GLOBAL_BTW_BTN_UNPIN
    } else {
        text::GLOBAL_BTW_BTN_PIN
    };
    let list_label = match btw.mode {
        RightBtwMode::Chat => text::GLOBAL_BTW_BTN_LIST,
        RightBtwMode::List => text::GLOBAL_BTW_BTN_BACK,
    };
    let right_controls_w =
        u16::try_from(UnicodeWidthStr::width(pin_label) + UnicodeWidthStr::width(list_label) + 2)
            .unwrap_or(0);

    let left_limit = inner.width.saturating_sub(right_controls_w);
    let prefix = format!(" {} ", text::GLOBAL_BTW_TARGET_PREFIX);
    buf.set_stringn(
        inner.x,
        inner.y,
        &prefix,
        usize::from(left_limit),
        style::accent(),
    );
    let mut x = inner
        .x
        .saturating_add(u16::try_from(UnicodeWidthStr::width(prefix.as_str())).unwrap_or(0));
    let label_str = format!("{} ", target.display_label);
    let rem = inner.x.saturating_add(left_limit).saturating_sub(x);
    if rem > 0 {
        buf.set_stringn(x, inner.y, &label_str, usize::from(rem), style::text());
        x = x.saturating_add(
            u16::try_from(UnicodeWidthStr::width(label_str.as_str()))
                .unwrap_or(0)
                .min(rem),
        );
    }
    let rem_badge = inner.x.saturating_add(left_limit).saturating_sub(x);
    if rem_badge > 0 {
        buf.set_stringn(
            x,
            inner.y,
            origin_badge,
            usize::from(rem_badge),
            origin_style,
        );
    }

    // 右侧 [Pin] [List] 按钮
    for (hit, rect) in header_button_rects(inner, btw.is_pinned(), btw.mode) {
        let (lbl, st) = match hit {
            RightBtwHit::TogglePin => (
                pin_label,
                if btw.is_pinned() {
                    style::accent()
                } else {
                    style::muted()
                },
            ),
            RightBtwHit::ToggleList => (list_label, style::muted()),
            _ => continue,
        };
        buf.set_stringn(rect.x, rect.y, lbl, usize::from(rect.width), st);
    }

    if inner.height < 3 {
        return None;
    }
    draw_divider(buf, inner.x, inner.y.saturating_add(1), inner.width);

    match btw.mode {
        RightBtwMode::Chat => render_chat_mode(frame, inner, state),
        RightBtwMode::List => render_list_mode(frame.buffer_mut(), inner, state),
    }
}

fn render_chat_mode(frame: &mut Frame<'_>, inner: Rect, state: &AppState) -> Option<(u16, u16)> {
    let buf = frame.buffer_mut();
    let btw = &state.right_btw;
    let has_composer = inner.height >= 6;
    let body_y = inner.y.saturating_add(2);
    let body_h = if has_composer {
        inner.height.saturating_sub(5)
    } else {
        inner.height.saturating_sub(2)
    };
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    let content_w = body_rect.width.saturating_sub(1).max(1);

    if btw.messages.is_empty() {
        let mid_y = body_rect.y.saturating_add(body_rect.height / 2);
        buf.set_stringn(
            body_rect.x.saturating_add(1),
            mid_y,
            text::GLOBAL_BTW_EMPTY,
            usize::from(content_w.saturating_sub(1)),
            style::muted(),
        );
    } else {
        let mut lines: Vec<(String, Style)> = Vec::new();
        let wrap_w = usize::from(content_w.saturating_sub(2).max(8));
        for msg in &btw.messages {
            if msg.role == "user" {
                lines.push((" You".to_string(), style::muted()));
                for l in wrap_text(&msg.text, wrap_w) {
                    lines.push((format!(" {l}"), style::text()));
                }
            } else {
                let model = msg.model_label.as_deref().unwrap_or("btw");
                let mark_style = if msg.streaming {
                    Style::default().fg(Color::Indexed(173))
                } else {
                    Style::default().fg(Color::Indexed(72))
                };
                lines.push((format!(" ● btw · {model}"), mark_style));
                if msg.text.is_empty() && msg.streaming {
                    lines.push((format!("   {}", text::GLOBAL_BTW_STREAMING), style::muted()));
                } else {
                    for l in wrap_text(&msg.text, wrap_w) {
                        lines.push((format!("   {l}"), style::text()));
                    }
                }
            }
            lines.push((String::new(), Style::default()));
        }
        if let Some(summary) = btw.context_summary.as_deref() {
            lines.push((format!(" {summary}"), style::muted()));
        }

        let total = lines.len();
        let visible = usize::from(body_rect.height);
        let max_scroll = total.saturating_sub(visible);
        let start = btw.scroll.min(max_scroll);
        for (i, (txt, st)) in lines.iter().skip(start).take(visible).enumerate() {
            let y = body_rect.y.saturating_add(i as u16);
            buf.set_stringn(body_rect.x, y, txt, usize::from(content_w), *st);
        }
        let sb = widgets::scrollbar::layout(body_rect, total, visible, start);
        if let Some(sb) = sb {
            widgets::scrollbar::render(frame, &sb);
        }
    }

    let buf = frame.buffer_mut();
    if !has_composer {
        return None;
    }

    let div_y = inner.bottom().saturating_sub(3);
    let input_y = inner.bottom().saturating_sub(2);
    let hint_y = inner.bottom().saturating_sub(1);
    draw_divider(buf, inner.x, div_y, inner.width);

    let typed = btw.composer.text();
    let (display_line, st) = if typed.is_empty() {
        (
            format!(" > {}", text::GLOBAL_BTW_PLACEHOLDER),
            style::muted(),
        )
    } else {
        (format!(" > {typed}"), style::modal_input())
    };
    buf.set_stringn(
        inner.x,
        input_y,
        &display_line,
        usize::from(inner.width),
        st,
    );
    buf.set_stringn(
        inner.x.saturating_add(1),
        hint_y,
        text::GLOBAL_BTW_FOOTER_HINT,
        usize::from(inner.width.saturating_sub(1)),
        style::muted(),
    );

    if state.btw_focused() {
        let cur_w = u16::try_from(UnicodeWidthStr::width(typed)).unwrap_or(0);
        let cx = inner
            .x
            .saturating_add(3)
            .saturating_add(cur_w)
            .min(inner.right().saturating_sub(1));
        Some((cx, input_y))
    } else {
        None
    }
}

fn render_list_mode(buf: &mut Buffer, inner: Rect, state: &AppState) -> Option<(u16, u16)> {
    let btw = &state.right_btw;
    let body_y = inner.y.saturating_add(2);
    let body_h = inner.height.saturating_sub(2);
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    let filtered = btw.filtered_history();

    if filtered.is_empty() {
        let mid_y = body_rect.y.saturating_add(body_rect.height / 2);
        buf.set_stringn(
            body_rect.x.saturating_add(1),
            mid_y,
            text::GLOBAL_BTW_HISTORY_EMPTY,
            usize::from(body_rect.width.saturating_sub(1)),
            style::muted(),
        );
        return None;
    }

    for (idx, item) in filtered
        .iter()
        .take(usize::from(body_rect.height))
        .enumerate()
    {
        let y = body_rect.y.saturating_add(idx as u16);
        let st = if idx == btw.selected_history {
            style::selection().add_modifier(Modifier::BOLD)
        } else {
            style::text()
        };
        let line = format!(
            " ● [{}] {} ({})",
            item.target_kind,
            item.title,
            item.origin.as_db_str()
        );
        buf.set_stringn(body_rect.x, y, &line, usize::from(body_rect.width), st);
    }
    None
}

/// 计算鼠标坐标在全局 BTW 面板中的命中目标（供 Phase 7 路由使用）。
pub fn hit_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<RightBtwHit> {
    let inner = tiling::pane_inner_rect(panel);
    if !inner.contains((column, row).into()) {
        return None;
    }
    if row == inner.y {
        for (hit, rect) in
            header_button_rects(inner, state.right_btw.is_pinned(), state.right_btw.mode)
        {
            if rect.contains((column, row).into()) {
                return Some(hit);
            }
        }
        return None;
    }
    if state.right_btw.mode == RightBtwMode::List && row >= inner.y.saturating_add(2) {
        let idx = usize::from(row.saturating_sub(inner.y.saturating_add(2)));
        if idx < state.right_btw.filtered_history().len() {
            return Some(RightBtwHit::HistoryRow(idx));
        }
    }
    if state.right_btw.mode == RightBtwMode::Chat
        && inner.height >= 6
        && row == inner.bottom().saturating_sub(2)
    {
        return Some(RightBtwHit::Composer);
    }
    None
}

fn header_button_rects(inner: Rect, pinned: bool, mode: RightBtwMode) -> Vec<(RightBtwHit, Rect)> {
    let pin_label = if pinned {
        text::GLOBAL_BTW_BTN_UNPIN
    } else {
        text::GLOBAL_BTW_BTN_PIN
    };
    let list_label = match mode {
        RightBtwMode::Chat => text::GLOBAL_BTW_BTN_LIST,
        RightBtwMode::List => text::GLOBAL_BTW_BTN_BACK,
    };
    let list_w = u16::try_from(UnicodeWidthStr::width(list_label)).unwrap_or(0);
    let pin_w = u16::try_from(UnicodeWidthStr::width(pin_label)).unwrap_or(0);
    let mut out = Vec::new();
    let list_x = inner.right().saturating_sub(list_w).saturating_sub(1);
    if list_x >= inner.x {
        out.push((
            RightBtwHit::ToggleList,
            Rect::new(list_x, inner.y, list_w, 1),
        ));
    }
    let pin_x = list_x.saturating_sub(pin_w).saturating_sub(1);
    if pin_x >= inner.x {
        out.push((RightBtwHit::TogglePin, Rect::new(pin_x, inner.y, pin_w, 1)));
    }
    out
}

fn draw_divider(buf: &mut Buffer, x: u16, y: u16, width: u16) {
    let line = "─".repeat(usize::from(width));
    buf.set_stringn(x, y, &line, usize::from(width), style::border(false));
}

fn wrap_text(input: &str, max_width: usize) -> Vec<String> {
    let limit = max_width.max(8);
    let mut out = Vec::new();
    for line in input.lines() {
        if line.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut cur = String::new();
        let mut w = 0usize;
        for ch in line.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            if w + cw > limit && !cur.is_empty() {
                out.push(cur);
                cur = String::new();
                w = 0;
            }
            cur.push(ch);
            w += cw;
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

#[cfg(test)]
mod tests;
