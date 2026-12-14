//! 右侧统一容器 `Preview` 面板渲染（细线左+顶边框题卡 + 右上角状态徽标 + 标题自动折行）。
//!
//! 纯只读渲染：严禁修改状态或执行 IO；
//! - Round 头部采用两段式（首行元信息 + 标题按面板宽度完整换行）；
//! - 问题项仅绘制细线连接的顶边 `┌───` 与左侧 `│`（无右/底边），相邻题卡之间空一行；
//! - `active` 小字符（青色 `●`）与作答状态（绿色 `✓` / 暗灰 `○`）右对齐落在题卡第一行内容行右侧；
//! - 无 `Tab` 切题、无自动跳滚、无选项整行高亮条，纯鼠标点击作答 + 自由滚动。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::AppState;
use crate::app::state::lx::preview::{LxPreviewState, PreviewRoundState, QuestionDraft};
use crate::chat::tools::preview::PreviewPayload;
use crate::db::preview::PreviewStatus;
use crate::tiling;
use crate::ui::{markdown_render, style, text, widgets};

mod selection;
use selection::wrap_plain_text;
pub use selection::{content_cell, content_cell_clamped, selected_text, unit_cell_range};

/// Preview 面板可点击命中区域。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewHit {
    ToggleRound(usize),
    FocusQuestion(usize),
    SelectOption(usize, usize),
    AcceptRec,
    AcceptAll,
    SubmitRound,
}

struct RenderLine {
    spans: Vec<(String, Style)>,
    /// 右对齐徽标（如题卡首行右上角 `● ✓`），渲染时贴齐内容区右缘并防止正文覆盖。
    right_spans: Vec<(String, Style)>,
    fill_bg: Option<(u16, u16, Style)>,
    hit: Option<PreviewHit>,
    input_cursor: Option<(u16, u16)>,
}

impl RenderLine {
    fn plain(text: impl Into<String>, st: Style, hit: Option<PreviewHit>) -> Self {
        Self {
            spans: vec![(text.into(), st)],
            right_spans: Vec::new(),
            fill_bg: None,
            hit,
            input_cursor: None,
        }
    }

    fn plain_text(&self) -> String {
        let mut out = String::new();
        for (seg, _) in &self.spans {
            out.push_str(seg);
        }
        out
    }
}

/// 统一计算 Preview 内容区矩形与行集，供 `render`、`hit_at`、选区和复制共用。
fn preview_body_geometry(
    panel: Rect,
    state: &AppState,
) -> Option<(Rect, u16, usize, Vec<RenderLine>)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height < 3 {
        return None;
    }
    let pane = state.active_pane().filter(|p| p.is_lx_host())?;
    let preview = &pane.lx.preview;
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
    let start = preview.scroll.min(lines.len().saturating_sub(visible));
    Some((body_rect, content_w, start, lines))
}

/// 计算底部操作栏高度：仅在存在已展开的有效 `Pending` 轮次时显示 2 行（分割线 + 按钮行），其余情况整体隐藏。
fn footer_rows(inner_height: u16, preview: &LxPreviewState) -> u16 {
    let has_open_pending = preview.active_pending().is_some_and(|r| !r.collapsed);
    if inner_height >= 5 && has_open_pending {
        2
    } else {
        0
    }
}

/// 计算当前 Preview 内容区的最大合法滚动行号（供滚轮钳制，防止底部过滚后上滚迟滞）。
pub fn max_scroll(panel: Rect, state: &AppState) -> usize {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height < 3 {
        return 0;
    }
    let Some(pane) = state.active_pane().filter(|p| p.is_lx_host()) else {
        return 0;
    };
    let preview = &pane.lx.preview;
    if preview.rounds.is_empty() {
        return 0;
    }
    let f_rows = footer_rows(inner.height, preview);
    let body_h = inner.height.saturating_sub(2 + f_rows);
    let content_w = inner.width.saturating_sub(1).max(1);
    let total = build_lines(&preview.rounds, content_w).len();
    total.saturating_sub(usize::from(body_h))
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

    // 2. 底栏高度（仅展开的有效 Pending 轮次显示底部操作按钮）
    let f_rows = footer_rows(inner.height, preview);
    let body_y = div_y.saturating_add(1);
    let body_h = inner.height.saturating_sub(2 + f_rows);
    let body_rect = Rect::new(inner.x, body_y, inner.width, body_h);

    // 3. 构建文档流行并按用户滚动位置直接切片（无自动跳滚）
    let content_w = body_rect.width.saturating_sub(1).max(1);
    let lines = build_lines(&preview.rounds, content_w);
    let total = lines.len();
    let visible = usize::from(body_rect.height);
    let start = preview.scroll.min(total.saturating_sub(visible));

    let mut cursor_pos = None;
    let sel_range = state.preview_selection.and_then(|s| s.range());
    for (row_offset, line) in lines.iter().skip(start).take(visible).enumerate() {
        let y = body_rect.y.saturating_add(row_offset as u16);
        let limit = body_rect.x.saturating_add(content_w);
        let line_idx = (start + row_offset) as i32;
        if let Some((x_off, fill_w, bg_style)) = line.fill_bg {
            let fx = body_rect.x.saturating_add(x_off);
            let max_w = limit.saturating_sub(fx);
            let fw = if fill_w == 0 {
                max_w
            } else {
                fill_w.min(max_w)
            };
            if fw > 0 {
                buf.set_style(Rect::new(fx, y, fw, 1), bg_style);
            }
        }

        let right_w: u16 = line
            .right_spans
            .iter()
            .map(|(s, _)| u16::try_from(UnicodeWidthStr::width(s.as_str())).unwrap_or(0))
            .sum();
        let left_limit = if right_w > 0 {
            limit.saturating_sub(right_w.saturating_add(1))
        } else {
            limit
        };

        let mut x = body_rect.x;
        for (seg, st) in &line.spans {
            if x >= left_limit {
                break;
            }
            let avail = usize::from(left_limit.saturating_sub(x));
            buf.set_stringn(x, y, seg, avail, *st);
            let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
            x = x.saturating_add(w).min(left_limit);
        }

        if right_w > 0 && right_w <= content_w {
            let mut rx = limit.saturating_sub(right_w);
            for (seg, st) in &line.right_spans {
                if rx >= limit {
                    break;
                }
                let avail = usize::from(limit.saturating_sub(rx));
                buf.set_stringn(rx, y, seg, avail, *st);
                let w = u16::try_from(UnicodeWidthStr::width(seg.as_str())).unwrap_or(0);
                rx = rx.saturating_add(w).min(limit);
            }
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

        // 文本选区反色高亮（与 lx 消息列表同款）
        if let Some(((r0, c0), (r1, c1))) = sel_range
            && line_idx >= r0
            && line_idx <= r1
        {
            let sc = if line_idx == r0 { c0 } else { 0 };
            let ec = if line_idx == r1 { c1 } else { content_w }.min(content_w);
            for col in sc..ec {
                if let Some(cell) = buf.cell_mut((body_rect.x.saturating_add(col), y)) {
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                }
            }
        }
    }

    let sb = widgets::scrollbar::layout(body_rect, total, visible, start);

    // 4. 底栏（仅展开的有效 Pending 轮次绘制分割线 + 按钮行，无快捷键提示行）
    if f_rows > 0
        && let Some(pending) = preview.active_pending().filter(|r| !r.collapsed)
    {
        let footer_div_y = inner.bottom().saturating_sub(f_rows);
        draw_divider(buf, inner.x, footer_div_y, inner.width);
        let btn_y = inner.bottom().saturating_sub(1);
        render_pending_footer(buf, inner.x, btn_y, inner.width, pending);
    }
    if let Some(sb) = sb {
        widgets::scrollbar::render(frame, &sb);
    }

    cursor_pos
}

/// 计算鼠标坐标在 Preview 面板中的命中目标。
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

        for (q_idx, q) in grill.questions.iter().enumerate() {
            if q_idx > 0 {
                // 每个问题 item 之间固定空一行
                out.push(RenderLine::plain("", Style::default(), None));
            }

            let is_pending = round.is_pending();
            let is_focused = is_pending && round.focused_question() == Some(q_idx);
            let draft = round.drafts.get(q_idx);
            let answered = if round.status == PreviewStatus::Submitted {
                true
            } else {
                draft.is_some_and(QuestionDraft::is_answered)
            };

            // 缩进 3 列对齐 Round 正文（不越过左侧小三角 `▾`）；
            // 激活态通过顶部 `▂` 边框暖琥珀橙高亮标识，非激活维持暗灰。
            let pad = "   ";
            let pad_style = Style::default();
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

            // 右上角仅保留单个作答状态 `[✓]` / `[○]`（移除 active 槽位）。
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

            // 首行：`Question N`（不变色）+ 右上角 `[✓]` / `[○]`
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

            // 下一行：高亮题目标题（暖黄加粗，便于区分不同问题 item，自动折行）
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

            // 题干 Markdown 渲染
            let md_w = max_w.saturating_sub(3).max(8);
            push_markdown_lines(&mut out, &q.body, md_w, pad, pad_style, None, &q_hit);

            // Recommended: / Example: / Answer: 统一采用 Example 同款暗灰加粗样式
            let section_style = style::muted().add_modifier(Modifier::BOLD);

            // Recommended:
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

            // Example:
            if let Some(ex) = q.example.as_deref() {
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

            // Answer:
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

            // 已提交只读态：渲染最终答案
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
                        (pad.to_string(), pad_style),
                        (ans_text, Style::default().fg(Color::Indexed(72))),
                    ],
                    right_spans: Vec::new(),
                    fill_bg: None,
                    hit: None,
                    input_cursor: None,
                });
            } else if is_pending && let Some(d) = draft {
                // 常驻渲染全部选项 + 整行暗底多行输入框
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
                    is_focused,
                    is_custom_active,
                    PreviewHit::SelectOption(q_idx, custom_slot),
                );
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
                (
                    text::PREVIEW_INPUT_PLACEHOLDER.to_string(),
                    input_bg.fg(Color::Indexed(245)),
                ),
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
