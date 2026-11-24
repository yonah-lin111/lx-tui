//! `External` tab: upper live transcript detail stream + lower external ACP run list.

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::state::{ExternalAgentRunView, ExternalAgentsState, Lx, TaskPage};
use crate::chat::hybrid::{ExternalAgentStatus, ExternalTranscriptItem};
use crate::ui::main_content::lx::history::{self, StepKind, StepMark};
use crate::ui::widgets::scrollbar::{self, ScrollbarLayout};
use crate::ui::{markdown_render, style, text};

use super::super::Grid;

const ROW_GAP: u16 = 2;
const TOOL_OUTPUT_MAX_LINES: usize = 8;

type DetailLine = (Option<Style>, Vec<(String, Style)>);

/// Active external run displayed in the upper detail pane.
pub(crate) fn selected_run(lx: &Lx) -> Option<&ExternalAgentRunView> {
    let page = lx.task.as_ref()?;
    page.selected_external(&lx.external_agents)
        .or_else(|| {
            lx.external_agents
                .selected_id
                .as_deref()
                .and_then(|id| lx.external_agents.by_agent(id))
        })
        .or_else(|| lx.external_agents.runs.first())
}

/// Total wrapped detail rows (minimum 1 for empty placeholder).
pub(crate) fn measure_detail(width: u16, lx: &Lx) -> usize {
    build_detail_lines(width, lx).len().max(1)
}

/// `(visible_rows, total_rows)` for the upper detail pane.
pub(crate) fn detail_rows(rect: Rect, lx: &Lx) -> (usize, usize) {
    if rect.width == 0 || rect.height == 0 {
        return (0, 0);
    }
    let w = super::output_content_width(rect);
    (usize::from(rect.height), measure_detail(w, lx))
}

/// Scrollbar layout for the upper detail pane when content overflows.
pub(crate) fn detail_scrollbar(rect: Rect, lx: &Lx) -> Option<ScrollbarLayout> {
    let slot = super::output_scrollbar_rect(rect)?;
    let (visible, total) = detail_rows(rect, lx);
    let max = total.saturating_sub(visible);
    let scroll = lx.task.as_ref().map_or(0, |p| p.external_scroll).min(max);
    scrollbar::layout(slot, total, visible, scroll)
}

/// Render the upper detail stream (metadata header + transcript + scrollbar thumb).
#[allow(dead_code)]
pub(crate) fn draw_detail(grid: &mut Grid, rect: Rect, lx: &Lx) -> usize {
    if rect.width == 0 || rect.height == 0 {
        return 0;
    }
    let body = Rect::new(
        rect.x,
        rect.y,
        super::output_content_width(rect),
        rect.height,
    );
    let lines = build_detail_lines(body.width, lx);
    let total = lines.len().max(1);
    let visible = usize::from(body.height);
    let scroll = lx
        .task
        .as_ref()
        .map_or(0, |p| p.external_scroll)
        .min(total.saturating_sub(visible));
    render_detail_lines(grid, body, &lines, scroll);
    if let Some(slot) = super::output_scrollbar_rect(rect)
        && let Some(bar) = scrollbar::layout(slot, total, visible, scroll)
    {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.put_char(bar.thumb.x, y, super::THUMB_CHAR, style::text());
        }
    }
    total
}

/// Render detail content rows starting at `start` (without scrollbar; shared with selection copy).
pub(crate) fn draw_detail_rows(grid: &mut Grid, body: Rect, lx: &Lx, start: usize) {
    if body.width == 0 || body.height == 0 {
        return;
    }
    let lines = build_detail_lines(body.width, lx);
    render_detail_lines(grid, body, &lines, start);
}

fn render_detail_lines(grid: &mut Grid, body: Rect, lines: &[DetailLine], start: usize) {
    if lines.is_empty() {
        if start == 0 {
            super::draw_placeholder(grid, body, text::LX_TASK_EXTERNAL_EMPTY);
        }
        return;
    }
    let visible = usize::from(body.height);
    for (offset, (bg, spans)) in lines
        .iter()
        .skip(start.min(lines.len()))
        .take(visible)
        .enumerate()
    {
        let y = body.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        if let Some(bg_st) = bg {
            grid.background_row(body.x, y, body.width, *bg_st);
        }
        let mut cx = body.x;
        for (segment, span_style) in spans {
            if cx >= body.right() {
                break;
            }
            grid.put_clipped(cx, y, segment, *span_style, body.right().saturating_sub(cx));
            cx = cx.saturating_add(text_width(segment)).min(body.right());
        }
    }
}

/// Render the lower external run list (`● short_id [provider] title` + right-aligned `age_label`).
pub(super) fn draw_list(
    grid: &mut Grid,
    list: Rect,
    page: &TaskPage,
    external: &ExternalAgentsState,
    loading_frame: usize,
) {
    if list.width == 0 || list.height == 0 {
        return;
    }
    if external.runs.is_empty() {
        super::draw_placeholder(grid, list, text::LX_TASK_EXTERNAL_EMPTY);
        return;
    }
    let visible = usize::from(list.height);
    let start = super::window_start_at(&page.external_window, external.runs.len(), visible);
    let right = list.right();
    let hl = style::overlay_selection();
    for (offset, run) in external.runs.iter().skip(start).take(visible).enumerate() {
        let y = list.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let selected = start + offset == page.external_window.active;
        let patch = |st: Style| if selected { hl.patch(st) } else { st };
        if selected {
            grid.background_row(list.x, y, list.width, hl);
            let marker_st = patch(style::accent());
            grid.put_clipped(
                list.x,
                y,
                text::AGENT_SELECTED_MARKER,
                marker_st,
                list.width,
            );
        }
        let mut cx = list.x.saturating_add(super::MARKER_COLS);
        if cx >= right {
            continue;
        }
        let row_st = if selected { hl } else { style::text() };
        let muted_st = patch(style::muted());
        let (glyph, dot_raw) = status_mark(run.status, loading_frame);
        let dot = format!("{glyph} ");
        let dot_w = 2u16.min(right.saturating_sub(cx));
        grid.put_clipped(cx, y, &dot, patch(dot_raw), dot_w);
        cx = cx.saturating_add(dot_w);
        if cx >= right {
            continue;
        }
        let age = run.age_label(page.now_ms);
        let age_w = text_width(&age);
        let show_age = right.saturating_sub(cx) >= age_w.saturating_add(ROW_GAP + 6);
        let content_right = if show_age {
            right.saturating_sub(age_w + ROW_GAP)
        } else {
            right
        };
        let mut put_seg = |cx: &mut u16, val: &str, st: Style, min_room: u16| {
            let room = content_right.saturating_sub(*cx);
            if room >= min_room && !val.is_empty() {
                let clipped = text::ellipsize_width(val, usize::from(room));
                grid.put_clipped(*cx, y, &clipped, st, room);
                *cx = cx.saturating_add(text_width(&clipped));
            }
        };
        put_seg(&mut cx, run.short_id(), row_st, 1);
        put_seg(&mut cx, &format!(" [{}]", run.provider), muted_st, 4);
        let title = text::chat::single_line_label(&run.title);
        if !title.is_empty() && cx.saturating_add(ROW_GAP) < content_right {
            cx = cx.saturating_add(ROW_GAP);
            put_seg(&mut cx, title.as_ref(), row_st, 1);
        }
        if show_age {
            grid.put_clipped(right.saturating_sub(age_w), y, &age, muted_st, age_w);
        }
    }
}

/// Hit-test a clicked row inside the lower external run list (respecting scroll offset).
pub(crate) fn row_at(
    rows: Rect,
    page: &TaskPage,
    external: &ExternalAgentsState,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !rows.contains((column, row).into()) || external.runs.is_empty() {
        return None;
    }
    let visible = usize::from(rows.height);
    let start = super::window_start_at(&page.external_window, external.runs.len(), visible);
    let index = start.saturating_add(usize::from(row.saturating_sub(rows.y)));
    (index < external.runs.len()).then_some(index)
}

fn build_detail_lines(width: u16, lx: &Lx) -> Vec<DetailLine> {
    let Some(run) = selected_run(lx).filter(|_| width > 0) else {
        return Vec::new();
    };
    let loading_frame = lx.chat.loading_frame;
    let mut lines = vec![build_header_line(run, width), (None, Vec::new())];
    if run.transcript.is_empty() {
        if let Some(err) = run
            .error_message
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            for line in history::wrap(err, width) {
                lines.push((None, vec![(line, style::agent_fail())]));
            }
        } else if let Some(rep) = run.last_report.as_deref().filter(|s| !s.trim().is_empty()) {
            push_md(
                &mut lines,
                markdown_render::render_wrapped(rep, width),
                false,
                None,
            );
        } else {
            let msg = text::LX_TASK_EXTERNAL_NO_OUTPUT.into();
            lines.push((None, vec![(msg, style::muted())]));
        }
        return lines;
    }
    for (idx, item) in run.transcript.iter().enumerate() {
        if idx > 0 {
            lines.push((None, Vec::new()));
        }
        push_transcript_item(&mut lines, item, width, loading_frame);
    }
    lines
}

fn push_transcript_item(
    lines: &mut Vec<DetailLine>,
    item: &ExternalTranscriptItem,
    width: u16,
    loading_frame: usize,
) {
    match item {
        ExternalTranscriptItem::User { text } => {
            push_prefixed(lines, text, width, "> ", Some(style::chat_user_bg()));
        }
        ExternalTranscriptItem::Thought { text } => {
            let g = StepMark::Done.glyph(StepKind::Thinking, 0, false);
            let m_st = style::chat_step_mark_done_thinking(false);
            let l_st = style::chat_step_label_done_thinking(false);
            lines.push((
                None,
                vec![
                    (format!("{g} "), m_st),
                    (text::LX_CHAT_THOUGHT_LABEL.into(), l_st),
                ],
            ));
            push_tree_md(lines, text, width, None);
        }
        ExternalTranscriptItem::ToolCall {
            title,
            status,
            output,
            ..
        } => {
            let (g, g_st) = tool_status_mark(status, loading_frame);
            let title_s = text::chat::single_line_label(title).into_owned();
            lines.push((
                None,
                vec![
                    (format!("{g} "), g_st),
                    (title_s, style::text()),
                    (format!(" ({status})"), style::muted()),
                ],
            ));
            if let Some(out) = output.as_deref().filter(|s| !s.trim().is_empty()) {
                push_tree_md(lines, out, width, Some(TOOL_OUTPUT_MAX_LINES));
            }
        }
        ExternalTranscriptItem::Text { text } => {
            push_md(
                lines,
                markdown_render::render_wrapped(text, width),
                false,
                None,
            );
        }
        ExternalTranscriptItem::Notice { text } => {
            let p = format!("{} ", StepMark::Done.glyph(StepKind::Body, 0, false));
            push_prefixed(lines, text, width, &p, None);
        }
    }
}

fn push_prefixed(lines: &mut Vec<DetailLine>, text: &str, w: u16, first: &str, bg: Option<Style>) {
    let (p_st, c_st, b_st) = match bg {
        Some(bg) => (style::accent().patch(bg), bg, style::text().patch(bg)),
        None => (style::muted(), style::muted(), style::muted()),
    };
    for (i, line) in history::wrap(text, w.saturating_sub(2).max(1))
        .into_iter()
        .enumerate()
    {
        let p = if i == 0 {
            (first.into(), p_st)
        } else {
            ("  ".into(), c_st)
        };
        lines.push((bg, vec![p, (line, b_st)]));
    }
}

fn push_tree_md(lines: &mut Vec<DetailLine>, text: &str, width: u16, max: Option<usize>) {
    let body_w = width.saturating_sub(3).max(1);
    let md = if max.is_some() {
        markdown_render::render_wrapped_literal_rules(text, body_w)
    } else {
        markdown_render::render_wrapped(text, body_w)
    };
    push_md(lines, md, true, max);
}

fn push_md(
    lines: &mut Vec<DetailLine>,
    md_lines: Vec<markdown_render::MdLine>,
    dimmed_tree: bool,
    max: Option<usize>,
) {
    let total = md_lines.len();
    let limit = max.map_or(total, |cap| total.min(cap));
    for (i, md) in md_lines.into_iter().take(limit).enumerate() {
        let mut spans = Vec::new();
        if dimmed_tree {
            let leaf = text::agent::TREE_LEAF.trim_start().into();
            spans.push(if i == 0 {
                (leaf, style::chat_notice_connector())
            } else {
                ("   ".into(), Style::default())
            });
        }
        if md.indent > 0 {
            spans.push((" ".repeat(usize::from(md.indent)), Style::default()));
        }
        if dimmed_tree {
            spans.extend(
                md.spans
                    .into_iter()
                    .map(|(s, st)| (s, st.patch(style::muted()))),
            );
        } else {
            spans.extend(md.spans);
        }
        lines.push((None, spans));
    }
    if total > limit {
        let more = format!("   … {} more lines", total - limit);
        lines.push((None, vec![(more, style::muted())]));
    }
}

fn build_header_line(run: &ExternalAgentRunView, width: u16) -> DetailLine {
    let mut spans = vec![
        (run.short_id().to_string(), style::accent()),
        (format!(" [{}]", run.provider), style::muted()),
        (" · ".into(), style::muted()),
        (run.status.as_str().into(), status_mark(run.status, 0).1),
    ];
    for (val, st) in [(&run.title, style::text()), (&run.cwd, style::muted())] {
        let clean = text::chat::single_line_label(val);
        if !clean.is_empty() {
            spans.push((" · ".into(), style::muted()));
            spans.push((clean.into_owned(), st));
        }
    }
    let mut remaining = width;
    let mut clipped = Vec::with_capacity(spans.len());
    for (seg, st) in spans {
        if remaining == 0 {
            break;
        }
        let seg_w = text_width(&seg);
        if seg_w <= remaining {
            remaining = remaining.saturating_sub(seg_w);
            clipped.push((seg, st));
        } else {
            clipped.push((text::ellipsize_width(&seg, usize::from(remaining)), st));
            break;
        }
    }
    (None, clipped)
}

fn status_mark(status: ExternalAgentStatus, loading_frame: usize) -> (char, Style) {
    let (mark, st) = match status {
        ExternalAgentStatus::Running => (StepMark::Running, style::agent_ok()),
        ExternalAgentStatus::Idle => (StepMark::Done, Style::default().fg(Color::Cyan)),
        ExternalAgentStatus::Completed => (StepMark::Done, style::muted()),
        ExternalAgentStatus::Failed => (StepMark::Failed, style::agent_fail()),
        ExternalAgentStatus::Interrupted => (StepMark::Interrupted, style::agent_warn()),
        ExternalAgentStatus::Cancelled => (StepMark::Cancelled, style::muted()),
    };
    (
        mark.glyph(StepKind::Body, loading_frame, status.is_running()),
        st,
    )
}

fn tool_status_mark(status: &str, frame: usize) -> (char, Style) {
    let lower = status.trim().to_ascii_lowercase();
    let (mark, st, anim) = match lower.as_str() {
        "running" | "in_progress" | "pending" => {
            (StepMark::Running, style::chat_step_mark_alive(), true)
        }
        "failed" | "error" => (StepMark::Failed, style::agent_fail(), false),
        "cancelled" | "interrupted" => (StepMark::Interrupted, style::agent_warn(), false),
        _ => (StepMark::Done, style::chat_step_mark_done(), false),
    };
    (mark.glyph(StepKind::Tool, frame, anim), st)
}

fn text_width(value: &str) -> u16 {
    let w: usize = value.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    u16::try_from(w).unwrap_or(u16::MAX)
}
