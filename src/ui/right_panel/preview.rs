//! 右侧统一容器 `Preview` 面板渲染（`Preview-A`：折叠历史时间线 + Markdown 题卡流）。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；
//! - 题干、推荐答案、示例均经 `ui::markdown_render::render_wrapped` 渲染；
//! - 自定义输入框整行铺满 `style::modal_input()` 暗底（与模态/ask 输入框视觉一致）；
//! - 仅在 `state.preview_focused()` 且当前聚焦题位于自定义输入态（或 Pending）时返回硬件光标。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::state::AppState;
use crate::app::state::lx::preview::{PreviewRoundState, QuestionDraft};
use crate::chat::tools::preview::PreviewPayload;
use crate::db::preview::PreviewStatus;
use crate::tiling;
use crate::ui::{markdown_render, style, text, widgets};

/// Preview 面板可点击命中区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    /// 点击某历史/当前轮次折叠标题行。
    ToggleRound(usize),
    /// 点击当前 `Pending` 轮次的某道题（切换聚焦题）。
    FocusQuestion(usize),
    /// 点击当前 `Pending` 轮次某题的指定选项槽（0 = 采纳推荐，1..=N = 预设项，N+1 = 自定义输入）。
    SelectOption(usize, usize),
    /// 点击当前聚焦题的 `[Y] Accept Rec` 快捷动作。
    AcceptRec,
    /// 点击底栏 `Accept All` 按钮。
    AcceptAll,
    /// 点击底栏 `Submit Round` 按钮。
    SubmitRound,
    /// 点击底栏 `Cancel` 按钮。
    CancelRound,
}

/// 渲染内容行模型（支持多段 Markdown span、整行/区段底色填充与点击元数据）。
struct RenderLine {
    spans: Vec<(String, Style)>,
    /// 可选整行或子区间背景铺底 `(x_offset, width_or_0_for_full, style)`。
    fill_bg: Option<(u16, u16, Style)>,
    hit: Option<PreviewHit>,
    /// 若该行是当前聚焦题的自定义输入框行，记录 `(input_x_offset, cursor_col)`。
    input_cursor: Option<(u16, u16)>,
}

impl RenderLine {
    fn plain(text: impl Into<String>, st: Style, hit: Option<PreviewHit>) -> Self {
        Self {
            spans: vec![(text.into(), st)],
            fill_bg: None,
            hit,
            input_cursor: None,
        }
    }

    fn blank() -> Self {
        Self {
            spans: Vec::new(),
            fill_bg: None,
            hit: None,
            input_cursor: None,
        }
    }
}

/// 渲染右侧 `Preview` 面板体；返回硬件光标绝对坐标（仅聚焦且处于 `Pending` 态）。
pub(super) fn render(frame: &mut Frame<'_>, panel: Rect, state: &AppState) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let buf = frame.buffer_mut();

    let Some(pane) = state.active_pane().filter(|p| p.is_lx_host()) else {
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
        .effective_lx_session_id()
        .map(|s| s.chars().take(12).collect::<String>())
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

    // 2. 底栏（Pending 态占 3 行：分割线 + 快捷键提示 + 按钮行；只读态占 2 行）
    let is_pending_round = preview.active_pending().is_some();
    let footer_rows: u16 = if inner.height >= 6 && is_pending_round {
        3
    } else if inner.height >= 5 {
        2
    } else {
        0
    };
    let body_y = div_y.saturating_add(1);
    let body_h = inner.height.saturating_sub(2 + footer_rows);
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);

    // 3. 构建可滚动 Markdown 卡片行
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let total = lines.len();
    let visible = usize::from(body_rect.height);
    let max_scroll = total.saturating_sub(visible);
    let start = preview.scroll.min(max_scroll);

    let mut cursor_pos = None;
    for (row_offset, line) in lines.iter().skip(start).take(visible).enumerate() {
        let y = body_rect.y.saturating_add(row_offset as u16);
        // 整行或区段背景铺底（确保输入框与高亮选项整行带统一底色）
        if let Some((x_off, fill_w, bg_style)) = line.fill_bg {
            let fx = body_rect.x.saturating_add(x_off);
            let max_w = body_rect.x.saturating_add(content_w).saturating_sub(fx);
            let fw = if fill_w == 0 {
                max_w
            } else {
                fill_w.min(max_w)
            };
            if fw > 0 {
                buf.set_style(Rect::new(fx, y, fw, 1), bg_style);
            }
        }
        let mut x = body_rect.x;
        let limit = body_rect.x.saturating_add(content_w);
        for (seg, st) in &line.spans {
            if x >= limit {
                break;
            }
            let avail = usize::from(limit.saturating_sub(x));
            buf.set_stringn(x, y, seg, avail, *st);
            let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
            x = x.saturating_add(w).min(limit);
        }
        if state.preview_focused()
            && let Some((x_off, cur_col)) = line.input_cursor
        {
            let cx = body_rect
                .x
                .saturating_add(x_off)
                .saturating_add(cur_col)
                .min(limit.saturating_sub(1));
            cursor_pos = Some((cx, y));
        }
    }

    let sb = widgets::scrollbar::layout(body_rect, total, visible, start);

    // 4. 绘制底栏
    if footer_rows > 0 {
        let footer_div_y = inner.bottom().saturating_sub(footer_rows);
        draw_divider(buf, inner.x, footer_div_y, inner.width);
        if let Some(pending) = preview.active_pending() {
            if footer_rows == 3 {
                let hint_y = inner.bottom().saturating_sub(2);
                buf.set_stringn(
                    inner.x.saturating_add(1),
                    hint_y,
                    text::PREVIEW_KEY_HINT,
                    usize::from(inner.width.saturating_sub(1)),
                    style::muted(),
                );
            }
            let btn_y = inner.bottom().saturating_sub(1);
            render_pending_footer(buf, inner.x, btn_y, inner.width, pending);
        } else {
            let footer_y = inner.bottom().saturating_sub(1);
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

/// 计算鼠标坐标在 Preview 面板中的命中目标（供鼠标点击路由使用）。
pub fn hit_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<PreviewHit> {
    let inner = tiling::pane_inner_rect(panel);
    if !inner.contains((column, row).into()) {
        return None;
    }
    let pane = state.active_pane().filter(|p| p.is_lx_host())?;
    let preview = &pane.lx.preview;
    if preview.rounds.is_empty() || inner.height < 3 {
        return None;
    }

    let is_pending_round = preview.active_pending().is_some();
    let footer_rows: u16 = if inner.height >= 6 && is_pending_round {
        3
    } else if inner.height >= 5 {
        2
    } else {
        0
    };

    if footer_rows > 0 {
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
    let body_h = inner.height.saturating_sub(2 + footer_rows);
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
    let max_w = usize::from(width.max(12));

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
        out.push(RenderLine::plain(
            hdr,
            hdr_style,
            Some(PreviewHit::ToggleRound(r_idx)),
        ));

        if round.collapsed {
            continue;
        }

        let PreviewPayload::GrillMe(grill) = &round.payload;
        for (q_idx, q) in grill.questions.iter().enumerate() {
            out.push(RenderLine::blank());

            let is_pending = round.is_pending();
            let is_focused = is_pending && round.focused_question == q_idx;
            let draft = round.drafts.get(q_idx);
            let answered = if round.status == PreviewStatus::Submitted {
                true
            } else {
                draft.is_some_and(QuestionDraft::is_answered)
            };

            let gutter_style = if is_focused {
                style::accent()
            } else if answered {
                Style::default().fg(Color::Indexed(72))
            } else {
                style::border(false)
            };
            let q_hit = is_pending.then_some(PreviewHit::FocusQuestion(q_idx));

            // 卡片顶边：┌─ Q1 · <title>  [✓ / ● / ○]
            let badge_txt = if answered {
                " [✓]"
            } else if is_focused {
                " [●]"
            } else {
                " [○]"
            };
            let badge_st = if answered {
                Style::default()
                    .fg(Color::Indexed(72))
                    .add_modifier(Modifier::BOLD)
            } else if is_focused {
                Style::default()
                    .fg(Color::Indexed(173))
                    .add_modifier(Modifier::BOLD)
            } else {
                style::muted()
            };
            let title_st = if is_focused {
                style::text().add_modifier(Modifier::BOLD)
            } else {
                style::text()
            };
            out.push(RenderLine {
                spans: vec![
                    (" ┌─ ".to_string(), gutter_style),
                    (format!("{} · {}", q.id, q.title), title_st),
                    (badge_txt.to_string(), badge_st),
                ],
                fill_bg: is_focused.then_some((1, 0, style::right_tab_hover())),
                hit: q_hit.clone(),
                input_cursor: None,
            });

            // 题干 Markdown 渲染（H1 Crisp Slate）
            let md_w = max_w.saturating_sub(4).max(8);
            push_markdown_lines(&mut out, &q.body, md_w, " │ ", gutter_style, None, &q_hit);

            // 推荐答案（Markdown 渲染）
            out.push(RenderLine {
                spans: vec![
                    (" │ ".to_string(), gutter_style),
                    (
                        text::PREVIEW_REC_PREFIX.to_string(),
                        style::accent().add_modifier(Modifier::BOLD),
                    ),
                ],
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });
            push_markdown_lines(
                &mut out,
                &q.recommended,
                md_w.saturating_sub(2).max(8),
                " │   ",
                gutter_style,
                None,
                &q_hit,
            );

            // 示例（Markdown 渲染，压暗呈现）
            if let Some(ex) = q.example.as_deref() {
                out.push(RenderLine {
                    spans: vec![
                        (" │ ".to_string(), gutter_style),
                        (
                            text::PREVIEW_EXAMPLE_PREFIX.to_string(),
                            style::muted().add_modifier(Modifier::BOLD),
                        ),
                    ],
                    fill_bg: None,
                    hit: q_hit.clone(),
                    input_cursor: None,
                });
                push_markdown_lines(
                    &mut out,
                    ex,
                    md_w.saturating_sub(2).max(8),
                    " │   ",
                    gutter_style,
                    Some(style::muted()),
                    &q_hit,
                );
            }

            // 已提交只读态：展示最终答案，绝不渲染选项单选框或输入框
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
                    spans: vec![
                        (" │ ".to_string(), gutter_style),
                        (
                            text::PREVIEW_YOUR_ANSWER_PREFIX.to_string(),
                            Style::default()
                                .fg(Color::Indexed(72))
                                .add_modifier(Modifier::BOLD),
                        ),
                        (ans_text, Style::default().fg(Color::Indexed(72))),
                    ],
                    fill_bg: None,
                    hit: None,
                    input_cursor: None,
                });
            } else if is_pending && let Some(d) = draft {
                if is_focused {
                    let custom_slot = QuestionDraft::custom_slot(q.options.len());
                    out.push(RenderLine::plain(" │", gutter_style, q_hit.clone()));

                    // 选项 0：采纳推荐
                    push_option_row(
                        &mut out,
                        gutter_style,
                        d.chosen_option == Some(0) || d.accepted_recommended,
                        d.selected_option == 0,
                        text::PREVIEW_OPTION_ACCEPT_REC,
                        PreviewHit::SelectOption(q_idx, 0),
                    );

                    // 选项 1..=N：预设可选项
                    for (idx, opt) in q.options.iter().enumerate() {
                        let slot = idx + 1;
                        push_option_row(
                            &mut out,
                            gutter_style,
                            d.chosen_option == Some(slot),
                            d.selected_option == slot,
                            opt,
                            PreviewHit::SelectOption(q_idx, slot),
                        );
                    }

                    // 末尾选项：自定义回答 + 整行暗底输入框（style::modal_input）
                    let is_custom_selected = d.selected_option == custom_slot;
                    let is_custom_chosen =
                        d.chosen_option.is_none() && !d.input.text().trim().is_empty();
                    push_option_row(
                        &mut out,
                        gutter_style,
                        is_custom_chosen,
                        is_custom_selected,
                        text::PREVIEW_OPTION_CUSTOM,
                        PreviewHit::SelectOption(q_idx, custom_slot),
                    );

                    let typed = d.input.text();
                    let input_bg = style::modal_input();
                    let (display_txt, txt_style) = if typed.is_empty() {
                        (
                            text::PREVIEW_INPUT_PLACEHOLDER.to_string(),
                            input_bg.fg(Color::Indexed(245)),
                        )
                    } else {
                        (typed.to_string(), input_bg)
                    };
                    let cursor_col = u16::try_from(UnicodeWidthStr::width(typed)).unwrap_or(0);
                    out.push(RenderLine {
                        spans: vec![
                            (" │ ".to_string(), gutter_style),
                            (" > ".to_string(), input_bg.fg(Color::Cyan)),
                            (display_txt, txt_style),
                        ],
                        // 从列 3 到右缘整行铺满 modal_input 暗底色！
                        fill_bg: Some((3, 0, input_bg)),
                        hit: Some(PreviewHit::SelectOption(q_idx, custom_slot)),
                        input_cursor: is_custom_selected.then_some((6, cursor_col)),
                    });
                } else if let Some(summary) = d.answer_preview(&q.options) {
                    out.push(RenderLine {
                        spans: vec![
                            (" │ ".to_string(), gutter_style),
                            (
                                text::PREVIEW_YOUR_ANSWER_PREFIX.to_string(),
                                Style::default()
                                    .fg(Color::Indexed(72))
                                    .add_modifier(Modifier::BOLD),
                            ),
                            (summary.to_string(), Style::default().fg(Color::Indexed(72))),
                        ],
                        fill_bg: None,
                        hit: q_hit.clone(),
                        input_cursor: None,
                    });
                }
            }

            // 卡片底边
            let tail = "─".repeat(max_w.saturating_sub(3).min(48));
            out.push(RenderLine::plain(format!(" └{tail}"), gutter_style, q_hit));
        }
    }
    out
}

fn push_option_row(
    out: &mut Vec<RenderLine>,
    gutter_style: Style,
    chosen: bool,
    highlighted: bool,
    label: &str,
    hit: PreviewHit,
) {
    let radio = if chosen { "(●) " } else { "( ) " };
    let (radio_st, label_st, fill) = if highlighted {
        let sel = style::selection();
        (
            sel.fg(if chosen {
                Color::Indexed(72)
            } else {
                Color::Cyan
            }),
            sel.add_modifier(Modifier::BOLD),
            Some((3, 0, sel)),
        )
    } else if chosen {
        (
            Style::default().fg(Color::Indexed(72)),
            Style::default()
                .fg(Color::Indexed(72))
                .add_modifier(Modifier::BOLD),
            None,
        )
    } else {
        (style::muted(), style::text(), None)
    };
    out.push(RenderLine {
        spans: vec![
            (" │ ".to_string(), gutter_style),
            (" ".to_string(), label_st),
            (radio.to_string(), radio_st),
            (label.to_string(), label_st),
        ],
        fill_bg: fill,
        hit: Some(hit),
        input_cursor: None,
    });
}

fn push_markdown_lines(
    out: &mut Vec<RenderLine>,
    source: &str,
    width: usize,
    prefix: &str,
    gutter_style: Style,
    patch_style: Option<Style>,
    hit: &Option<PreviewHit>,
) {
    let w = u16::try_from(width.max(8)).unwrap_or(u16::MAX);
    let rendered = markdown_render::render_wrapped(source, w);
    if rendered.is_empty() {
        return;
    }
    for md_line in rendered {
        let mut spans = vec![(prefix.to_string(), gutter_style)];
        for (content, sp_style) in md_line.spans {
            let st = match patch_style {
                Some(extra) => sp_style.patch(extra),
                None => sp_style,
            };
            spans.push((content, st));
        }
        out.push(RenderLine {
            spans,
            fill_bg: None,
            hit: hit.clone(),
            input_cursor: None,
        });
    }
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
    let tx = area
        .x
        .saturating_add(area.width.saturating_sub(title_w) / 2);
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

#[cfg(test)]
mod tests;
