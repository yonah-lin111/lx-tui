//! 右侧统一容器 `Preview` 面板渲染（`Style-1`：极简左竖条文档流 + 零跳动常驻题卡）。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；
//! - 待答轮次中所有题项保持完全恒定的常驻结构（Markdown 正文/推荐/示例 + 单选选项 + 整行暗底输入框），
//!   按 `Tab` 切题仅移动 `┃ ACTIVE` 标识、高亮与视口滚动，绝不改变题卡内容与高度；
//! - `follow_focused == true` 时通过纯函数 `effective_scroll` 自动将 `ACTIVE` 聚焦题滚入视口。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthStr;

use crate::app::state::AppState;
use crate::app::state::lx::preview::{LxPreviewState, PreviewRoundState, QuestionDraft};
use crate::chat::tools::preview::PreviewPayload;
use crate::db::preview::PreviewStatus;
use crate::tiling;
use crate::ui::{markdown_render, style, text, widgets};

/// Preview 面板可点击命中区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    ToggleRound(usize),
    FocusQuestion(usize),
    SelectOption(usize, usize),
    AcceptRec,
    AcceptAll,
    SubmitRound,
    CancelRound,
}

struct RenderLine {
    spans: Vec<(String, Style)>,
    fill_bg: Option<(u16, u16, Style)>,
    hit: Option<PreviewHit>,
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
}

struct BuiltLines {
    lines: Vec<RenderLine>,
    /// 当前 `ACTIVE` 聚焦题的 `[start, end)` 行区间，用于 `Tab` 切题自动滚动入视口。
    focused_range: Option<(usize, usize)>,
}

/// 纯函数计算有效滚动起点：`follow_focused` 开启时自动把 `ACTIVE` 聚焦题滚入可见视口。
fn effective_scroll(
    preview: &LxPreviewState,
    total: usize,
    visible: usize,
    focused_range: Option<(usize, usize)>,
) -> usize {
    let max_scroll = total.saturating_sub(visible);
    let mut start = preview.scroll.min(max_scroll);
    if preview.follow_focused
        && visible > 0
        && let Some((q_start, q_end)) = focused_range
    {
        if q_start < start {
            start = q_start;
        } else if q_end > start.saturating_add(visible) {
            let needed = q_end.saturating_sub(visible);
            start = needed.min(q_start);
        }
        start = start.min(max_scroll);
    }
    start
}

/// 渲染右侧 `Preview` 面板体；返回硬件光标绝对坐标（仅聚焦且处于自定义输入槽时）。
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

    // 1. 顶栏（会话身份 + 轮次进度）+ 分割线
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

    // 2. 底栏高度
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

    // 3. 构建 Style-1 文档流行并计算有效视口起点
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let built = build_lines(&preview.rounds, content_w);
    let total = built.lines.len();
    let visible = usize::from(body_rect.height);
    let start = effective_scroll(preview, total, visible, built.focused_range);

    let mut cursor_pos = None;
    for (row_offset, line) in built.lines.iter().skip(start).take(visible).enumerate() {
        let y = body_rect.y.saturating_add(row_offset as u16);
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

    // 4. 底栏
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

/// 计算鼠标坐标在 Preview 面板中的命中目标（与 `render` 共用 `effective_scroll`）。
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
    let built = build_lines(&preview.rounds, content_w);
    let visible = usize::from(body_rect.height);
    let start = effective_scroll(preview, built.lines.len(), visible, built.focused_range);
    let idx = start.saturating_add(usize::from(row.saturating_sub(body_rect.y)));
    built.lines.get(idx).and_then(|l| l.hit.clone())
}

fn build_lines(rounds: &[PreviewRoundState], width: u16) -> BuiltLines {
    let mut out = Vec::new();
    let mut focused_range = None;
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
            if q_idx > 0 {
                let sep = "─".repeat(max_w.saturating_sub(2));
                out.push(RenderLine::plain(
                    format!(" {sep}"),
                    style::border(false),
                    None,
                ));
            }

            let q_start = out.len();
            let is_pending = round.is_pending();
            let is_focused = is_pending && round.focused_question == q_idx;
            let draft = round.drafts.get(q_idx);
            let answered = if round.status == PreviewStatus::Submitted {
                true
            } else {
                draft.is_some_and(QuestionDraft::is_answered)
            };

            // Style-1 极简左竖条：聚焦题亮青粗竖条 `┃`，其余题柔和暗灰 `│`
            let rail = if is_focused { " ┃ " } else { " │ " };
            let rail_style = if is_focused {
                style::accent().add_modifier(Modifier::BOLD)
            } else if answered {
                Style::default().fg(Color::Indexed(72))
            } else {
                style::border(false)
            };
            let q_hit = is_pending.then_some(PreviewHit::FocusQuestion(q_idx));

            // 题目标题行：聚焦题带 ` ACTIVE ` 徽章；无论是否聚焦，行数与正文结构完全恒定
            let status_txt = if answered { " [✓]" } else { " [○]" };
            let status_st = if answered {
                Style::default()
                    .fg(Color::Indexed(72))
                    .add_modifier(Modifier::BOLD)
            } else {
                style::muted()
            };
            let mut hdr_spans = vec![(rail.to_string(), rail_style)];
            if is_focused {
                hdr_spans.push((" ACTIVE ".to_string(), style::right_tab_active()));
                hdr_spans.push((" ".to_string(), Style::default()));
            }
            hdr_spans.push((
                format!("{} · {}", q.id, q.title),
                style::text().add_modifier(Modifier::BOLD),
            ));
            hdr_spans.push((status_txt.to_string(), status_st));
            out.push(RenderLine {
                spans: hdr_spans,
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });

            // 题干 Markdown 渲染
            let md_w = max_w.saturating_sub(3).max(8);
            push_markdown_lines(&mut out, &q.body, md_w, rail, rail_style, None, &q_hit);

            // 推荐答案（Markdown 渲染）
            out.push(RenderLine {
                spans: vec![
                    (rail.to_string(), rail_style),
                    (
                        text::PREVIEW_REC_PREFIX.to_string(),
                        style::accent().add_modifier(Modifier::BOLD),
                    ),
                ],
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });
            let rec_prefix = format!("{rail}  ");
            push_markdown_lines(
                &mut out,
                &q.recommended,
                md_w.saturating_sub(2).max(8),
                &rec_prefix,
                rail_style,
                None,
                &q_hit,
            );

            // 示例（Markdown 渲染，压暗呈现）
            if let Some(ex) = q.example.as_deref() {
                out.push(RenderLine {
                    spans: vec![
                        (rail.to_string(), rail_style),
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
                    &rec_prefix,
                    rail_style,
                    Some(style::muted()),
                    &q_hit,
                );
            }

            // 已提交只读态：仅渲染最终答案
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
                        (rail.to_string(), rail_style),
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
                // 零跳动核心：每道待答题均常驻渲染全部选项 + 整行暗底输入框，
                // 切焦点只改变 `highlighted`（当前题的选中选项高亮）与硬件光标归属！
                let custom_slot = QuestionDraft::custom_slot(q.options.len());
                out.push(RenderLine::plain(
                    rail.trim_end(),
                    rail_style,
                    q_hit.clone(),
                ));

                push_option_row(
                    &mut out,
                    rail,
                    rail_style,
                    d.chosen_option == Some(0) || d.accepted_recommended,
                    is_focused && d.selected_option == 0,
                    text::PREVIEW_OPTION_ACCEPT_REC,
                    PreviewHit::SelectOption(q_idx, 0),
                );

                for (idx, opt) in q.options.iter().enumerate() {
                    let slot = idx + 1;
                    push_option_row(
                        &mut out,
                        rail,
                        rail_style,
                        d.chosen_option == Some(slot),
                        is_focused && d.selected_option == slot,
                        opt,
                        PreviewHit::SelectOption(q_idx, slot),
                    );
                }

                let is_custom_highlighted = is_focused && d.selected_option == custom_slot;
                let is_custom_chosen =
                    d.chosen_option.is_none() && !d.input.text().trim().is_empty();
                push_option_row(
                    &mut out,
                    rail,
                    rail_style,
                    is_custom_chosen,
                    is_custom_highlighted,
                    text::PREVIEW_OPTION_CUSTOM,
                    PreviewHit::SelectOption(q_idx, custom_slot),
                );

                let typed = d.input.text();
                let input_bg = style::modal_input();
                let prompt_fg = if is_focused {
                    Color::Cyan
                } else {
                    Color::Indexed(245)
                };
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
                        (rail.to_string(), rail_style),
                        (" > ".to_string(), input_bg.fg(prompt_fg)),
                        (display_txt, txt_style),
                    ],
                    fill_bg: Some((3, 0, input_bg)),
                    hit: Some(PreviewHit::SelectOption(q_idx, custom_slot)),
                    input_cursor: is_custom_highlighted.then_some((6, cursor_col)),
                });
            }

            let q_end = out.len();
            if is_focused {
                focused_range = Some((q_start, q_end));
            }
        }
    }
    BuiltLines {
        lines: out,
        focused_range,
    }
}

fn push_option_row(
    out: &mut Vec<RenderLine>,
    rail: &str,
    rail_style: Style,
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
            (rail.to_string(), rail_style),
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
    rail_style: Style,
    patch_style: Option<Style>,
    hit: &Option<PreviewHit>,
) {
    let w = u16::try_from(width.max(8)).unwrap_or(u16::MAX);
    let rendered = markdown_render::render_wrapped(source, w);
    if rendered.is_empty() {
        return;
    }
    for md_line in rendered {
        let mut spans = vec![(prefix.to_string(), rail_style)];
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
