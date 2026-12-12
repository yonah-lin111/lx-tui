//! 右侧统一容器 `Preview` 面板渲染（`Preview-A`：折叠历史时间线 + 当前轮次卡片流）。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；仅在 `state.preview_focused()` 且存在 `Pending`
//! 轮次时返回硬件光标坐标。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::state::lx::preview::PreviewRoundState;
use crate::app::state::{AppState, PaneView};
use crate::chat::tools::preview::PreviewPayload;
use crate::db::preview::PreviewStatus;
use crate::tiling;
use crate::ui::{style, text, widgets};

/// Preview 面板可点击命中区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    /// 点击某历史/当前轮次折叠标题行。
    ToggleRound(usize),
    /// 点击当前 `Pending` 轮次的某道题（切换聚焦题）。
    FocusQuestion(usize),
    /// 点击当前聚焦题的 `[Y] Accept Rec` 按钮。
    AcceptRec,
    /// 点击底栏 `Accept All` 按钮。
    AcceptAll,
    /// 点击底栏 `Submit Round` 按钮。
    SubmitRound,
    /// 点击底栏 `Cancel` 按钮。
    CancelRound,
}

/// 渲染内容行模型（含行级点击元数据）。
struct RenderLine {
    text: String,
    style: Style,
    hit: Option<PreviewHit>,
    /// 若该行是当前聚焦题的输入框行，记录 `(input_x_offset, cursor_col)`。
    input_cursor: Option<(u16, u16)>,
}

/// 渲染右侧 `Preview` 面板体；返回硬件光标绝对坐标（仅聚焦且处于 `Pending` 输入态）。
pub(super) fn render(
    frame: &mut Frame<'_>,
    panel: Rect,
    state: &AppState,
) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let buf = frame.buffer_mut();

    let Some(pane) = state.active_pane().filter(|p| p.view == PaneView::Lx) else {
        render_centered_empty(
            buf,
            inner,
            text::PREVIEW_EMPTY_NO_LX,
            text::PREVIEW_EMPTY_NO_LX_HINT,
        );
        return None;
    };

    let preview = &pane.lx.preview;
    if preview.rounds.is_empty() {
        render_centered_empty(
            buf,
            inner,
            text::PREVIEW_EMPTY_NO_ROUNDS,
            text::PREVIEW_EMPTY_NO_ROUNDS_HINT,
        );
        return None;
    }

    // 1. 顶栏（1 行会话身份 + 进度）+ 分割线（1 行）
    let sid_short = pane
        .lx
        .chat
        .session_id
        .as_deref()
        .map(|s| s.chars().take(10).collect::<String>())
        .unwrap_or_else(|| "new".to_string());
    let left_hdr = format!(" lx · {sid_short}");
    buf.set_stringn(
        inner.x,
        inner.y,
        &left_hdr,
        usize::from(inner.width),
        style::accent(),
    );

    let status_hdr = if let Some(pending) = preview.active_pending() {
        format!(
            "● Round {} ({}/{}) ",
            pending.round_index,
            pending.answered_count(),
            pending.question_count()
        )
    } else {
        format!("{} rounds [Locked] ", preview.rounds.len())
    };
    let status_w = u16::try_from(UnicodeWidthStr::width(status_hdr.as_str())).unwrap_or(0);
    if inner.width > status_w.saturating_add(4) {
        let sx = inner.right().saturating_sub(status_w);
        let st = if preview.has_pending() {
            Style::default().fg(Color::Indexed(173))
        } else {
            style::muted()
        };
        buf.set_stringn(sx, inner.y, &status_hdr, usize::from(status_w), st);
    }

    if inner.height < 3 {
        return None;
    }
    let div_y = inner.y.saturating_add(1);
    draw_divider(buf, inner.x, div_y, inner.width);

    // 2. 底栏（Pending 态占 2 行：分割线 + 按钮行；只读态占 2 行：分割线 + 只读提示）
    let has_footer = inner.height >= 5;
    let body_y = div_y.saturating_add(1);
    let body_h = if has_footer {
        inner.height.saturating_sub(4)
    } else {
        inner.height.saturating_sub(2)
    };
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);

    // 3. 构建可滚动内容行
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let total = lines.len();
    let visible = usize::from(body_rect.height);
    let max_scroll = total.saturating_sub(visible);
    let start = preview.scroll.min(max_scroll);

    let mut cursor_pos = None;
    for (row_offset, line) in lines.iter().skip(start).take(visible).enumerate() {
        let y = body_rect.y.saturating_add(row_offset as u16);
        buf.set_stringn(
            body_rect.x,
            y,
            &line.text,
            usize::from(content_w),
            line.style,
        );
        if state.preview_focused()
            && let Some((x_off, cur_col)) = line.input_cursor
        {
            let cx = body_rect
                .x
                .saturating_add(x_off)
                .saturating_add(cur_col)
                .min(body_rect.right().saturating_sub(1));
            cursor_pos = Some((cx, y));
        }
    }

    // 仅溢出时在最右 1 列绘制无轨道 `▐` 滚动条
    let sb = widgets::scrollbar::layout(body_rect, total, visible, start);

    // 4. 绘制底栏
    if has_footer {
        let footer_div_y = inner.bottom().saturating_sub(2);
        let footer_y = inner.bottom().saturating_sub(1);
        draw_divider(buf, inner.x, footer_div_y, inner.width);
        if let Some(pending) = preview.active_pending() {
            render_pending_footer(buf, inner.x, footer_y, inner.width, pending);
        } else {
            buf.set_stringn(
                inner.x.saturating_add(1),
                footer_y,
                text::PREVIEW_READ_ONLY_FOOTER,
                usize::from(inner.width.saturating_sub(1)),
                style::muted(),
            );
        }
    }
    if let Some(sb) = sb {
        widgets::scrollbar::render(frame, &sb);
    }

    cursor_pos
}

/// 计算鼠标坐标在 Preview 面板中的命中目标（供 Phase 7 鼠标点击路由使用）。
pub fn hit_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<PreviewHit> {
    let inner = tiling::pane_inner_rect(panel);
    if !inner.contains((column, row).into()) {
        return None;
    }
    let pane = state.active_pane().filter(|p| p.view == PaneView::Lx)?;
    let preview = &pane.lx.preview;
    if preview.rounds.is_empty() || inner.height < 3 {
        return None;
    }

    // 检查底栏按钮命中
    if inner.height >= 5 {
        let footer_y = inner.bottom().saturating_sub(1);
        if row == footer_y
            && let Some(pending) = preview.active_pending()
        {
            for (hit, rect) in footer_button_rects(inner.x, footer_y, inner.width, pending) {
                if rect.contains((column, row).into()) {
                    return Some(hit);
                }
            }
            return None;
        }
    }

    let body_y = inner.y.saturating_add(2);
    let body_h = if inner.height >= 5 {
        inner.height.saturating_sub(4)
    } else {
        inner.height.saturating_sub(2)
    };
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    if !body_rect.contains((column, row).into()) {
        return None;
    }

    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let visible = usize::from(body_rect.height);
    let start = preview.scroll.min(lines.len().saturating_sub(visible));
    let idx = start.saturating_add(usize::from(row.saturating_sub(body_rect.y)));
    lines.get(idx).and_then(|l| l.hit.clone())
}

fn build_lines(rounds: &[PreviewRoundState], width: u16) -> Vec<RenderLine> {
    let mut out = Vec::new();
    let max_w = usize::from(width.max(8));

    for (r_idx, round) in rounds.iter().enumerate() {
        let arrow = if round.collapsed { "▸" } else { "▾" };
        let badge = match round.status {
            PreviewStatus::Pending => text::PREVIEW_WAITING_LABEL,
            PreviewStatus::Submitted => text::PREVIEW_BADGE_LOCKED,
            PreviewStatus::Cancelled => text::PREVIEW_BADGE_CANCELLED,
        };
        let title_suffix = if round.title.is_empty() {
            String::new()
        } else {
            format!(" · {}", round.title)
        };
        let hdr = format!(
            " {arrow} Round {}{title_suffix} · {}/{} {badge}",
            round.round_index,
            round.answered_count(),
            round.question_count()
        );
        let hdr_style = if round.status == PreviewStatus::Pending {
            Style::default()
                .fg(Color::Indexed(173))
                .add_modifier(Modifier::BOLD)
        } else {
            style::muted()
        };
        out.push(RenderLine {
            text: hdr,
            style: hdr_style,
            hit: Some(PreviewHit::ToggleRound(r_idx)),
            input_cursor: None,
        });

        if round.collapsed {
            continue;
        }

        let PreviewPayload::GrillMe(grill) = &round.payload;
        for (q_idx, q) in grill.questions.iter().enumerate() {
            out.push(RenderLine {
                text: String::new(),
                style: Style::default(),
                hit: None,
                input_cursor: None,
            });

            let is_pending = round.is_pending();
            let is_focused = is_pending && round.focused_question == q_idx;
            let draft = round.drafts.get(q_idx);
            let answered = if round.status == PreviewStatus::Submitted {
                true
            } else {
                draft.is_some_and(|d| d.is_answered())
            };

            let mark = if answered { "✓" } else { "○" };
            let q_hdr = format!(" {mark} {} · {}", q.id, q.title);
            let q_hdr_style = if is_focused {
                style::selection().add_modifier(Modifier::BOLD)
            } else if answered {
                Style::default()
                    .fg(Color::Indexed(72))
                    .add_modifier(Modifier::BOLD)
            } else {
                style::text().add_modifier(Modifier::BOLD)
            };
            out.push(RenderLine {
                text: q_hdr,
                style: q_hdr_style,
                hit: is_pending.then_some(PreviewHit::FocusQuestion(q_idx)),
                input_cursor: None,
            });

            // 题干（折行展示）
            for wrapped in wrap_plain(&q.body, max_w.saturating_sub(3)) {
                out.push(RenderLine {
                    text: format!("   {wrapped}"),
                    style: style::text(),
                    hit: is_pending.then_some(PreviewHit::FocusQuestion(q_idx)),
                    input_cursor: None,
                });
            }

            // 推荐答案
            for wrapped in wrap_plain(
                &format!("{}{}", text::PREVIEW_REC_PREFIX, q.recommended),
                max_w.saturating_sub(3),
            ) {
                out.push(RenderLine {
                    text: format!("   {wrapped}"),
                    style: style::accent(),
                    hit: is_pending.then_some(PreviewHit::FocusQuestion(q_idx)),
                    input_cursor: None,
                });
            }

            // 示例
            if let Some(ex) = q.example.as_deref() {
                for wrapped in wrap_plain(
                    &format!("{}{ex}", text::PREVIEW_EXAMPLE_PREFIX),
                    max_w.saturating_sub(3),
                ) {
                    out.push(RenderLine {
                        text: format!("   {wrapped}"),
                        style: style::muted(),
                        hit: is_pending.then_some(PreviewHit::FocusQuestion(q_idx)),
                        input_cursor: None,
                    });
                }
            }

            // 已提交只读态：展示最终答案，绝不渲染输入框
            if round.status == PreviewStatus::Submitted {
                let ans_text = round
                    .submitted_answers
                    .iter()
                    .find(|a| a.id == q.id)
                    .map(|a| {
                        if a.accepted_recommended {
                            text::PREVIEW_ACCEPTED_REC_VALUE.to_string()
                        } else {
                            a.answer.clone()
                        }
                    })
                    .unwrap_or_default();
                out.push(RenderLine {
                    text: format!("   {}{ans_text}", text::PREVIEW_YOUR_ANSWER_PREFIX),
                    style: Style::default().fg(Color::Indexed(72)),
                    hit: None,
                    input_cursor: None,
                });
            } else if is_pending && let Some(d) = draft {
                if is_focused {
                    let typed = if d.accepted_recommended {
                        text::PREVIEW_ACCEPTED_REC_VALUE
                    } else {
                        d.input.text()
                    };
                    let cursor_col =
                        u16::try_from(UnicodeWidthStr::width(typed)).unwrap_or(0);
                    out.push(RenderLine {
                        text: format!("   > {typed}"),
                        style: style::modal_input(),
                        hit: Some(PreviewHit::FocusQuestion(q_idx)),
                        input_cursor: Some((5, cursor_col)),
                    });
                    out.push(RenderLine {
                        text: format!(
                            "   {}  {}",
                            text::PREVIEW_BTN_ACCEPT_REC,
                            text::PREVIEW_KEY_HINT
                        ),
                        style: style::muted(),
                        hit: Some(PreviewHit::AcceptRec),
                        input_cursor: None,
                    });
                } else if d.is_answered() {
                    let ans = if d.accepted_recommended {
                        text::PREVIEW_ACCEPTED_REC_VALUE
                    } else {
                        d.input.text()
                    };
                    out.push(RenderLine {
                        text: format!("   {}{ans}", text::PREVIEW_YOUR_ANSWER_PREFIX),
                        style: Style::default().fg(Color::Indexed(72)),
                        hit: Some(PreviewHit::FocusQuestion(q_idx)),
                        input_cursor: None,
                    });
                }
            }
        }
    }
    out
}

fn footer_button_rects(
    x: u16,
    y: u16,
    width: u16,
    pending: &PreviewRoundState,
) -> Vec<(PreviewHit, Rect)> {
    let submit_label = format!(
        " {} ({}/{}) ",
        text::PREVIEW_BTN_SUBMIT,
        pending.answered_count(),
        pending.question_count()
    );
    let accept_all_label = format!(" {} ", text::PREVIEW_BTN_ACCEPT_ALL);
    let cancel_label = format!(" {} ", text::PREVIEW_BTN_CANCEL);
    let items = [
        (PreviewHit::AcceptAll, accept_all_label),
        (PreviewHit::SubmitRound, submit_label),
        (PreviewHit::CancelRound, cancel_label),
    ];
    let mut out = Vec::new();
    let mut cur_x = x.saturating_add(1);
    let limit = x.saturating_add(width);
    for (hit, label) in items {
        let w = u16::try_from(UnicodeWidthStr::width(label.as_str())).unwrap_or(0);
        if cur_x.saturating_add(w) > limit {
            break;
        }
        out.push((hit, Rect::new(cur_x, y, w, 1)));
        cur_x = cur_x.saturating_add(w).saturating_add(1);
    }
    out
}

fn render_pending_footer(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    pending: &PreviewRoundState,
) {
    let submit_label = format!(
        " {} ({}/{}) ",
        text::PREVIEW_BTN_SUBMIT,
        pending.answered_count(),
        pending.question_count()
    );
    let accept_all_label = format!(" {} ", text::PREVIEW_BTN_ACCEPT_ALL);
    let cancel_label = format!(" {} ", text::PREVIEW_BTN_CANCEL);
    let rects = footer_button_rects(x, y, width, pending);
    for (hit, rect) in rects {
        let (label, st) = match hit {
            PreviewHit::AcceptAll => (accept_all_label.as_str(), style::button_secondary()),
            PreviewHit::SubmitRound => (submit_label.as_str(), style::button_primary()),
            PreviewHit::CancelRound => (cancel_label.as_str(), style::button_secondary()),
            _ => continue,
        };
        buf.set_stringn(rect.x, rect.y, label, usize::from(rect.width), st);
    }
}

fn render_centered_empty(buf: &mut Buffer, area: Rect, title: &str, hint: &str) {
    let mid_y = area.y.saturating_add(area.height / 2);
    let title_w = u16::try_from(UnicodeWidthStr::width(title)).unwrap_or(0);
    let tx = area.x.saturating_add(area.width.saturating_sub(title_w) / 2);
    buf.set_stringn(tx, mid_y, title, usize::from(area.width), style::text());
    if mid_y.saturating_add(1) < area.bottom() {
        let hint_w = u16::try_from(UnicodeWidthStr::width(hint)).unwrap_or(0);
        let hx = area.x.saturating_add(area.width.saturating_sub(hint_w) / 2);
        buf.set_stringn(
            hx,
            mid_y.saturating_add(1),
            hint,
            usize::from(area.width),
            style::muted(),
        );
    }
}

fn draw_divider(buf: &mut Buffer, x: u16, y: u16, width: u16) {
    let line = "─".repeat(usize::from(width));
    buf.set_stringn(x, y, &line, usize::from(width), style::border(false));
}

fn wrap_plain(text: &str, max_width: usize) -> Vec<String> {
    let limit = max_width.max(8);
    let mut lines = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut cur_w = 0usize;
        for ch in raw.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            if cur_w + cw > limit && !current.is_empty() {
                lines.push(current);
                current = String::new();
                cur_w = 0;
            }
            current.push(ch);
            cur_w += cw;
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

#[cfg(test)]
mod tests;
