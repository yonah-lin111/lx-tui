//! Preview `Grill` 子 Tab 的渲染、底部补充说明卡片、命中与滚动计算。
//!
//! 纯只读渲染：严禁修改状态或执行 IO。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::AppState;
use crate::app::state::lx::preview::{
    LxPreviewState, PreviewRoundState, PreviewTab, QuestionDraft,
};
use crate::chat::tools::preview::PreviewPayload;
use crate::db::preview::PreviewStatus;
use crate::ui::{markdown_render, style, text};

use super::selection::wrap_plain_text;
use super::{PreviewHit, RenderLine, draw_divider, render_centered_empty, render_lines_viewport};

/// 计算底部操作栏高度：仅在存在已展开的有效 `Pending` 轮次时显示 2 行（分割线 + 按钮行），其余情况整体隐藏。
fn footer_rows(inner_height: u16, preview: &LxPreviewState) -> u16 {
    let has_open_pending = preview.active_pending().is_some_and(|r| !r.collapsed);
    if inner_height >= 5 && has_open_pending {
        2
    } else {
        0
    }
}

/// 计算底部滚动留白（对齐 Prompt 编辑器，允许将底部最后一题与补充说明滚到视野中上部舒适编辑）。
const fn bottom_padding(body_h: u16) -> usize {
    (body_h / 2) as usize
}

/// 计算 Grill 内容区几何与文档行集。
pub(super) fn body_geometry(
    inner: Rect,
    preview: &LxPreviewState,
) -> Option<(Rect, u16, usize, Vec<RenderLine>)> {
    if preview.rounds.is_empty() {
        return None;
    }
    let f_rows = footer_rows(inner.height, preview);
    let body_y = inner.y.saturating_add(2);
    let body_h = inner.height.saturating_sub(2 + f_rows);
    if body_h == 0 {
        return None;
    }
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let visible = usize::from(body_rect.height);
    let virtual_total = lines.len().saturating_add(bottom_padding(body_rect.height));
    let scroll = preview.scroll_for(PreviewTab::Grill);
    let start = scroll.min(virtual_total.saturating_sub(visible));
    Some((body_rect, content_w, start, lines))
}

/// 计算 Grill 内容区最大合法滚动行号（含底部约半屏留白占位）。
pub(super) fn max_scroll(inner: Rect, preview: &LxPreviewState) -> usize {
    if preview.rounds.is_empty() {
        return 0;
    }
    let f_rows = footer_rows(inner.height, preview);
    let body_h = inner.height.saturating_sub(2 + f_rows);
    if body_h == 0 {
        return 0;
    }
    let content_w = inner.width.saturating_sub(1).max(1);
    let total = build_lines(&preview.rounds, content_w).len();
    let virtual_total = total.saturating_add(bottom_padding(body_h));
    virtual_total.saturating_sub(usize::from(body_h))
}

/// 渲染 Grill 子 Tab 主体与底部操作栏；返回硬件光标绝对坐标。
pub(super) fn render_body(
    frame: &mut Frame<'_>,
    inner: Rect,
    state: &AppState,
    preview: &LxPreviewState,
) -> Option<(u16, u16)> {
    let body_y = inner.y.saturating_add(2);
    if preview.rounds.is_empty() {
        let empty_rect = Rect::new(inner.x, body_y, inner.width, inner.height.saturating_sub(2));
        render_centered_empty(
            frame.buffer_mut(),
            empty_rect,
            text::PREVIEW_EMPTY_NO_ROUNDS,
            text::PREVIEW_EMPTY_NO_ROUNDS_HINT,
        );
        return None;
    }

    let f_rows = footer_rows(inner.height, preview);
    let body_h = inner.height.saturating_sub(2 + f_rows);
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let visible = usize::from(body_rect.height);
    let virtual_total = lines.len().saturating_add(bottom_padding(body_rect.height));
    let scroll = preview.scroll_for(PreviewTab::Grill);
    let start = scroll.min(virtual_total.saturating_sub(visible));

    let cursor_pos = render_lines_viewport(
        frame,
        body_rect,
        content_w,
        &lines,
        virtual_total,
        start,
        state,
    );

    // 底栏（仅展开的有效 Pending 轮次绘制分割线 + 按钮行）
    if f_rows > 0
        && let Some(pending) = preview.active_pending().filter(|r| !r.collapsed)
    {
        let buf = frame.buffer_mut();
        let footer_div_y = inner.bottom().saturating_sub(f_rows);
        draw_divider(buf, inner.x, footer_div_y, inner.width);
        let btn_y = inner.bottom().saturating_sub(1);
        render_pending_footer(buf, inner.x, btn_y, inner.width, pending);
    }

    cursor_pos
}

/// 计算鼠标坐标在 Grill 子 Tab 主体与底栏中的命中目标。
pub(super) fn hit_at(
    inner: Rect,
    preview: &LxPreviewState,
    column: u16,
    row: u16,
) -> Option<PreviewHit> {
    if preview.rounds.is_empty() {
        return None;
    }
    let f_rows = footer_rows(inner.height, preview);
    if f_rows > 0 {
        let footer_y = inner.bottom().saturating_sub(1);
        if row == footer_y
            && let Some(pending) = preview.active_pending().filter(|r| !r.collapsed)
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
    let body_h = inner.height.saturating_sub(2 + f_rows);
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);
    if !body_rect.contains((column, row).into()) {
        return None;
    }

    let content_w = body_rect.width.saturating_sub(1).max(1);
    if body_rect.width > 1 && column >= body_rect.x.saturating_add(content_w) {
        return None;
    }
    let lines = build_lines(&preview.rounds, content_w);
    let visible = usize::from(body_rect.height);
    let virtual_total = lines.len().saturating_add(bottom_padding(body_rect.height));
    let scroll = preview.scroll_for(PreviewTab::Grill);
    let start = scroll.min(virtual_total.saturating_sub(visible));
    let idx = start.saturating_add(usize::from(row.saturating_sub(body_rect.y)));
    lines.get(idx).and_then(|l| l.hit.clone())
}

fn build_lines(rounds: &[PreviewRoundState], width: u16) -> Vec<RenderLine> {
    let mut out = Vec::new();
    let max_w = usize::from(width.max(1));

    for (r_idx, round) in rounds.iter().enumerate() {
        if r_idx > 0 {
            out.push(RenderLine::plain("", Style::default(), None));
        }
        let arrow = if round.collapsed { "▸" } else { "▾" };
        let badge = match round.status {
            PreviewStatus::Pending => text::PREVIEW_WAITING_LABEL,
            PreviewStatus::Submitted => text::PREVIEW_BADGE_LOCKED,
            PreviewStatus::Cancelled => text::PREVIEW_BADGE_CANCELLED,
        };
        let meta_hdr = format!(
            " {arrow} Round {} · {}/{} {badge}",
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
        let toggle_hit = Some(PreviewHit::ToggleRound(r_idx));
        out.push(RenderLine::plain(meta_hdr, hdr_style, toggle_hit.clone()));

        // 两段式 Round 头部：标题独立按面板宽度完整折行显示（绝不截断）。
        let title_trimmed = round.title.trim();
        if !title_trimmed.is_empty() {
            let title_style = if round.status == PreviewStatus::Pending {
                style::text().add_modifier(Modifier::BOLD)
            } else {
                style::muted()
            };
            let title_w = max_w.saturating_sub(3).max(8);
            for wrapped in wrap_plain_text(title_trimmed, title_w) {
                out.push(RenderLine::plain(
                    format!("   {wrapped}"),
                    title_style,
                    toggle_hit.clone(),
                ));
            }
        }

        if round.collapsed {
            continue;
        }

        let PreviewPayload::GrillMe(grill) = &round.payload;
        let is_pending = round.is_pending();
        let pad = "   ";
        let pad_style = Style::default();
        let section_style = style::muted().add_modifier(Modifier::BOLD);

        for (q_idx, q) in grill.questions.iter().enumerate() {
            if q_idx > 0 {
                // 每个问题 item 之间固定空一行
                out.push(RenderLine::plain("", Style::default(), None));
            }

            let is_focused = is_pending && round.focused_question() == Some(q_idx);
            let draft = round.drafts.get(q_idx);
            let answered = if round.status == PreviewStatus::Submitted {
                true
            } else {
                draft.is_some_and(QuestionDraft::is_answered)
            };

            let q_hit = is_pending.then_some(PreviewHit::FocusQuestion(q_idx));

            let top_bar_style = if is_focused {
                Style::default().fg(Color::Indexed(173))
            } else {
                style::border(false)
            };
            let top_rule = format!(
                "{pad}{}",
                text::PROMPT_BLOCK_TOP_BORDER.repeat(max_w.saturating_sub(3))
            );
            out.push(RenderLine::plain(top_rule, top_bar_style, q_hit.clone()));

            let right_badges = if answered {
                vec![(
                    "[✓]".to_string(),
                    Style::default()
                        .fg(Color::Indexed(72))
                        .add_modifier(Modifier::BOLD),
                )]
            } else {
                vec![("[○]".to_string(), style::muted())]
            };

            let question_label = format!("Question {}", q_idx + 1);
            out.push(RenderLine {
                spans: vec![
                    (pad.to_string(), pad_style),
                    (question_label, style::muted().add_modifier(Modifier::BOLD)),
                ],
                right_spans: right_badges,
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });

            let title_style = Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD);
            let title_w = max_w.saturating_sub(3).max(8);
            for tline in wrap_plain_text(&q.title, title_w) {
                out.push(RenderLine {
                    spans: vec![(pad.to_string(), pad_style), (tline, title_style)],
                    right_spans: Vec::new(),
                    fill_bg: None,
                    hit: q_hit.clone(),
                    input_cursor: None,
                });
            }

            let md_w = max_w.saturating_sub(3).max(8);
            push_markdown_lines(&mut out, &q.body, md_w, pad, pad_style, None, &q_hit);

            // Recommended:（区块前空一行）
            out.push(RenderLine::plain("", Style::default(), q_hit.clone()));
            out.push(RenderLine {
                spans: vec![
                    (pad.to_string(), pad_style),
                    (text::PREVIEW_REC_PREFIX.to_string(), section_style),
                ],
                right_spans: Vec::new(),
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });
            push_markdown_lines(&mut out, &q.recommended, md_w, pad, pad_style, None, &q_hit);

            // Example:（存在时区块前空一行）
            if let Some(ex) = q.example.as_deref() {
                out.push(RenderLine::plain("", Style::default(), q_hit.clone()));
                out.push(RenderLine {
                    spans: vec![
                        (pad.to_string(), pad_style),
                        (text::PREVIEW_EXAMPLE_PREFIX.to_string(), section_style),
                    ],
                    right_spans: Vec::new(),
                    fill_bg: None,
                    hit: q_hit.clone(),
                    input_cursor: None,
                });
                push_markdown_lines(
                    &mut out,
                    ex,
                    md_w,
                    pad,
                    pad_style,
                    Some(style::muted()),
                    &q_hit,
                );
            }

            // Answer:（区块前空一行）
            out.push(RenderLine::plain("", Style::default(), q_hit.clone()));
            out.push(RenderLine {
                spans: vec![
                    (pad.to_string(), pad_style),
                    (text::PREVIEW_ANSWER_PREFIX.to_string(), section_style),
                ],
                right_spans: Vec::new(),
                fill_bg: None,
                hit: q_hit.clone(),
                input_cursor: None,
            });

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
                let ans_style = Style::default().fg(Color::Indexed(72));
                let ans_w = max_w.saturating_sub(3).max(1);
                let mut pushed_any = false;
                for raw_line in ans_text.lines() {
                    for seg in wrap_plain_text(raw_line, ans_w) {
                        out.push(RenderLine {
                            spans: vec![(pad.to_string(), pad_style), (seg, ans_style)],
                            right_spans: Vec::new(),
                            fill_bg: None,
                            hit: None,
                            input_cursor: None,
                        });
                        pushed_any = true;
                    }
                }
                if !pushed_any {
                    out.push(RenderLine {
                        spans: vec![(pad.to_string(), pad_style), (String::new(), ans_style)],
                        right_spans: Vec::new(),
                        fill_bg: None,
                        hit: None,
                        input_cursor: None,
                    });
                }
            } else if is_pending && let Some(d) = draft {
                let custom_slot = QuestionDraft::custom_slot(q.options.len());
                push_option_row(
                    &mut out,
                    pad,
                    pad_style,
                    d.chosen_option == Some(0) || d.accepted_recommended,
                    text::PREVIEW_OPTION_ACCEPT_REC,
                    PreviewHit::SelectOption(q_idx, 0),
                );

                for (idx, opt) in q.options.iter().enumerate() {
                    let slot = idx + 1;
                    push_option_row(
                        &mut out,
                        pad,
                        pad_style,
                        d.chosen_option == Some(slot),
                        opt,
                        PreviewHit::SelectOption(q_idx, slot),
                    );
                }

                let is_custom_active = is_focused && d.selected_option == custom_slot;
                let is_custom_chosen =
                    d.chosen_option.is_none() && !d.input.text().trim().is_empty();
                push_option_row(
                    &mut out,
                    pad,
                    pad_style,
                    is_custom_chosen,
                    text::PREVIEW_OPTION_CUSTOM,
                    PreviewHit::SelectOption(q_idx, custom_slot),
                );

                push_multiline_input_rows(
                    &mut out,
                    pad,
                    pad_style,
                    d.input.text(),
                    d.input.cursor(),
                    max_w.saturating_sub(6).max(4),
                    text::PREVIEW_INPUT_PLACEHOLDER,
                    is_focused,
                    is_custom_active,
                    PreviewHit::SelectOption(q_idx, custom_slot),
                );
            }
        }

        // 轮次底部补充说明独立卡片（Pending 态始终展示供选填；Submitted 态非空时只读展示）
        if is_pending {
            let is_notes_focused = round.is_notes_focused();
            let top_bar_style = if is_notes_focused {
                Style::default().fg(Color::Indexed(173))
            } else {
                style::border(false)
            };
            let top_rule = format!(
                "{pad}{}",
                text::PROMPT_BLOCK_TOP_BORDER.repeat(max_w.saturating_sub(3))
            );
            out.push(RenderLine::plain("", Style::default(), None));
            out.push(RenderLine::plain(
                top_rule,
                top_bar_style,
                Some(PreviewHit::FocusNotes),
            ));
            out.push(RenderLine {
                spans: vec![
                    (pad.to_string(), pad_style),
                    (text::PREVIEW_NOTES_TITLE.to_string(), section_style),
                ],
                right_spans: Vec::new(),
                fill_bg: None,
                hit: Some(PreviewHit::FocusNotes),
                input_cursor: None,
            });
            push_multiline_input_rows(
                &mut out,
                pad,
                pad_style,
                round.notes_input.text(),
                round.notes_input.cursor(),
                max_w.saturating_sub(6).max(4),
                text::PREVIEW_NOTES_PLACEHOLDER,
                is_notes_focused,
                is_notes_focused,
                PreviewHit::FocusNotes,
            );
        } else if round.status == PreviewStatus::Submitted
            && let Some(notes) = round
                .submitted_notes
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            let top_rule = format!(
                "{pad}{}",
                text::PROMPT_BLOCK_TOP_BORDER.repeat(max_w.saturating_sub(3))
            );
            out.push(RenderLine::plain("", Style::default(), None));
            out.push(RenderLine::plain(top_rule, style::border(false), None));
            out.push(RenderLine {
                spans: vec![
                    (pad.to_string(), pad_style),
                    (text::PREVIEW_NOTES_LABEL.to_string(), section_style),
                ],
                right_spans: Vec::new(),
                fill_bg: None,
                hit: None,
                input_cursor: None,
            });
            let note_w = max_w.saturating_sub(3).max(8);
            let note_style = Style::default().fg(Color::Indexed(72));
            for raw_line in notes.lines() {
                for wrapped in wrap_plain_text(raw_line, note_w) {
                    out.push(RenderLine {
                        spans: vec![(pad.to_string(), pad_style), (wrapped, note_style)],
                        right_spans: Vec::new(),
                        fill_bg: None,
                        hit: None,
                        input_cursor: None,
                    });
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn push_multiline_input_rows(
    out: &mut Vec<RenderLine>,
    rail: &str,
    border_style: Style,
    typed: &str,
    cursor_char_idx: usize,
    input_w: usize,
    placeholder: &str,
    is_focused: bool,
    is_custom_active: bool,
    hit: PreviewHit,
) {
    let input_bg = style::modal_input();
    let prompt_fg = if is_focused {
        Color::Cyan
    } else {
        Color::Indexed(245)
    };
    if typed.is_empty() {
        out.push(RenderLine {
            spans: vec![
                (rail.to_string(), border_style),
                (" > ".to_string(), input_bg.fg(prompt_fg)),
                (placeholder.to_string(), input_bg.fg(Color::Indexed(245))),
            ],
            right_spans: Vec::new(),
            fill_bg: Some((3, 0, input_bg)),
            hit: Some(hit),
            input_cursor: is_custom_active.then_some((6, 0)),
        });
        return;
    }

    let mut visual_lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut cur_w = 0usize;
    let mut cursor_pos: Option<(usize, u16)> = None;

    for (char_idx, ch) in typed.chars().enumerate() {
        if char_idx == cursor_char_idx {
            cursor_pos = Some((visual_lines.len(), u16::try_from(cur_w).unwrap_or(u16::MAX)));
        }
        if ch == '\n' {
            visual_lines.push(cur);
            cur = String::new();
            cur_w = 0;
            continue;
        }
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if cur_w + cw > input_w && !cur.is_empty() {
            visual_lines.push(cur);
            cur = String::new();
            cur_w = 0;
            if char_idx == cursor_char_idx {
                cursor_pos = Some((visual_lines.len(), 0));
            }
        }
        cur.push(ch);
        cur_w += cw;
    }
    if cursor_pos.is_none() {
        if cur_w >= input_w && !cur.is_empty() {
            visual_lines.push(cur);
            cur = String::new();
            cursor_pos = Some((visual_lines.len(), 0));
        } else {
            cursor_pos = Some((visual_lines.len(), u16::try_from(cur_w).unwrap_or(u16::MAX)));
        }
    }
    visual_lines.push(cur);

    for (row_idx, vline) in visual_lines.into_iter().enumerate() {
        let prefix = if row_idx == 0 { " > " } else { "   " };
        let row_cursor = cursor_pos
            .filter(|(r, _)| *r == row_idx && is_custom_active)
            .map(|(_, col)| (6, col));
        out.push(RenderLine {
            spans: vec![
                (rail.to_string(), border_style),
                (prefix.to_string(), input_bg.fg(prompt_fg)),
                (vline, input_bg),
            ],
            right_spans: Vec::new(),
            fill_bg: Some((3, 0, input_bg)),
            hit: Some(hit.clone()),
            input_cursor: row_cursor,
        });
    }
}

fn push_option_row(
    out: &mut Vec<RenderLine>,
    rail: &str,
    border_style: Style,
    chosen: bool,
    label: &str,
    hit: PreviewHit,
) {
    let radio = if chosen { "(●) " } else { "( ) " };
    let (radio_st, label_st) = if chosen {
        (
            Style::default().fg(Color::Indexed(72)),
            Style::default()
                .fg(Color::Indexed(72))
                .add_modifier(Modifier::BOLD),
        )
    } else {
        (style::muted(), style::text())
    };
    out.push(RenderLine {
        spans: vec![
            (rail.to_string(), border_style),
            (radio.to_string(), radio_st),
            (label.to_string(), label_st),
        ],
        right_spans: Vec::new(),
        fill_bg: None,
        hit: Some(hit),
        input_cursor: None,
    });
}

fn push_markdown_lines(
    out: &mut Vec<RenderLine>,
    source: &str,
    width: usize,
    prefix: &str,
    border_style: Style,
    patch_style: Option<Style>,
    hit: &Option<PreviewHit>,
) {
    let w = u16::try_from(width.max(8)).unwrap_or(u16::MAX);
    let rendered = markdown_render::render_wrapped(source, w);
    if rendered.is_empty() {
        return;
    }
    for md_line in rendered {
        let mut spans = vec![(prefix.to_string(), border_style)];
        for (content, sp_style) in md_line.spans {
            let st = match patch_style {
                Some(extra) => sp_style.patch(extra),
                None => sp_style,
            };
            spans.push((content, st));
        }
        out.push(RenderLine {
            spans,
            right_spans: Vec::new(),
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
    let items = [
        (PreviewHit::AcceptAll, accept_all_label),
        (PreviewHit::SubmitRound, submit_label),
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
    let rects = footer_button_rects(x, y, width, pending);
    for (hit, rect) in rects {
        let (label, st) = match hit {
            PreviewHit::AcceptAll => (accept_all_label.as_str(), style::button_secondary()),
            PreviewHit::SubmitRound => (submit_label.as_str(), style::button_primary()),
            _ => continue,
        };
        buf.set_stringn(rect.x, rect.y, label, usize::from(rect.width), st);
    }
}
