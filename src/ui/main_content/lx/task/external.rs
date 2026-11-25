//! `External` tab: upper live transcript detail stream + lower external ACP run list.
//!
//! 详情流与主历史 / Agents 详情同一套几何：正文 `●/○` 在 0 列、内容从
//! [`STEP_GUTTER`] 列起；思考与工具输出走 5 列 `  └─ ` 树体。空 transcript 直接
//! 显示错误 / 最终汇报 / 占位，不再有独立的元信息头。

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::state::{
    ExternalAgentRunView, ExternalAgentsState, ExternalModelPicker, Lx, TaskPage,
};
use crate::chat::hybrid::{ExternalAgentStatus, ExternalTranscriptItem};
use crate::ui::main_content::lx::history::{
    self, STEP_GUTTER, StepKind, StepMark, thinking_body_indent, thinking_tree,
};
use crate::ui::widgets::scrollbar::{self, ScrollbarLayout};
use crate::ui::{markdown_render, style, text};

use super::super::Grid;

/// 列表行内各段之间的空档（列）。
const CELL_GAP: u16 = 2;
/// 状态标记（字形 + 空格）占用的列数。
const STEP_MARK_COLS: u16 = 2;
/// 身份列的最小宽度。
const IDENTITY_MIN: u16 = 4;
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

/// 详情流顶部行偏移：跟随底部时始终取 `max`，否则用用户偏移并钳制。
pub(crate) fn detail_top(page: &TaskPage, total: usize, visible: usize) -> usize {
    let max = total.saturating_sub(visible);
    if page.external_follow {
        max
    } else {
        page.external_scroll.min(max)
    }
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
    let w = history::content_rect(rect).width;
    (usize::from(rect.height), measure_detail(w, lx))
}

/// Scrollbar layout for the upper detail pane when content overflows.
pub(crate) fn detail_scrollbar(rect: Rect, lx: &Lx) -> Option<ScrollbarLayout> {
    let slot = super::output_scrollbar_rect(rect)?;
    let (visible, total) = detail_rows(rect, lx);
    let top = lx
        .task
        .as_ref()
        .map_or(0, |page| detail_top(page, total, visible));
    scrollbar::layout(slot, total, visible, top)
}

/// Render the upper detail stream (transcript + scrollbar thumb).
#[allow(dead_code)]
pub(crate) fn draw_detail(grid: &mut Grid, rect: Rect, lx: &Lx) -> usize {
    if rect.width == 0 || rect.height == 0 {
        return 0;
    }
    let body = history::content_rect(rect);
    let lines = build_detail_lines(body.width, lx);
    let total = lines.len().max(1);
    let visible = usize::from(body.height);
    let top = lx
        .task
        .as_ref()
        .map_or(0, |page| detail_top(page, total, visible));
    render_detail_lines(grid, body, &lines, top);
    if let Some(slot) = super::output_scrollbar_rect(rect)
        && let Some(bar) = scrollbar::layout(slot, total, visible, top)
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

/// 固定列几何；所有 x 都是相对 `list.x` 的偏移。
#[derive(Debug, Clone, Copy)]
struct ListColumns {
    identity_w: u16,
    provider_w: u16,
    x_identity: u16,
    x_provider: u16,
    x_title: u16,
}

/// 按完整运行集计算列宽（滚动时列不跳），与 Agents 列表同口径。
fn list_columns(runs: &[&ExternalAgentRunView]) -> ListColumns {
    let identity_w = runs
        .iter()
        .map(|run| text_width(run.short_id()))
        .max()
        .unwrap_or(0)
        .max(IDENTITY_MIN);
    let provider_w = runs
        .iter()
        .map(|run| text_width(&provider_label(run)))
        .max()
        .unwrap_or(0);
    let x_identity = super::MARKER_COLS.saturating_add(STEP_MARK_COLS);
    let x_provider = x_identity
        .saturating_add(identity_w)
        .saturating_add(CELL_GAP);
    let x_title = x_provider
        .saturating_add(provider_w)
        .saturating_add(CELL_GAP);
    ListColumns {
        identity_w,
        provider_w,
        x_identity,
        x_provider,
        x_title,
    }
}

/// Render the lower external run list (fixed columns, right-aligned age).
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
    let all_runs: Vec<&ExternalAgentRunView> = external.runs.iter().collect();
    let columns = list_columns(&all_runs);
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
        let mark_x = list.x.saturating_add(super::MARKER_COLS);
        if mark_x.saturating_add(STEP_MARK_COLS) > right {
            continue;
        }
        let row_st = if selected { hl } else { style::text() };
        let muted_st = patch(style::muted());
        let (glyph, dot_raw) = status_mark(run.status, loading_frame);
        grid.put_clipped(
            mark_x,
            y,
            &format!("{glyph} "),
            patch(dot_raw),
            STEP_MARK_COLS,
        );
        let identity_x = list.x.saturating_add(columns.x_identity);
        let age = run.age_label(page.now_ms);
        let age_w = text_width(&age);
        let show_age =
            right >= identity_x.saturating_add(columns.identity_w.saturating_add(CELL_GAP + age_w));
        let content_right = if show_age {
            right.saturating_sub(age_w.saturating_add(CELL_GAP))
        } else {
            right
        };
        let identity_room = content_right.saturating_sub(identity_x);
        if identity_room == 0 {
            if show_age {
                grid.put_clipped(right.saturating_sub(age_w), y, &age, muted_st, age_w);
            }
            continue;
        }
        let identity = run.short_id();
        if columns.identity_w <= identity_room {
            grid.put_clipped(identity_x, y, identity, row_st, columns.identity_w);
        } else {
            // 极端窄窗格：身份必须保留，按显示宽度用单字符省略号收尾。
            let clipped = super::agents::clip_ellipsis(identity, identity_room);
            grid.put_clipped(identity_x, y, &clipped, row_st, identity_room);
            if show_age {
                grid.put_clipped(right.saturating_sub(age_w), y, &age, muted_st, age_w);
            }
            continue;
        }
        // 身份完整才谈固定列：provider 与标题都从身份列尾部的固定偏移起。
        let provider_x = list.x.saturating_add(columns.x_provider);
        let show_provider = columns.provider_w > 0
            && provider_x.saturating_add(columns.provider_w) <= content_right;
        if show_provider {
            let provider = provider_label(run);
            grid.put_clipped(provider_x, y, &provider, muted_st, columns.provider_w);
        }
        let title_x = list.x.saturating_add(columns.x_title);
        if show_provider {
            let title_w = content_right.saturating_sub(title_x);
            let title = text::chat::single_line_label(&run.title);
            if title_w > 0 && !title.is_empty() {
                grid.put_clipped(
                    title_x,
                    y,
                    &super::agents::clip_ellipsis(title.as_ref(), title_w),
                    row_st,
                    title_w,
                );
            }
        }
        if show_age {
            grid.put_clipped(right.saturating_sub(age_w), y, &age, muted_st, age_w);
        }
    }
}

/// Render the lower model picker (replaces the run list while open).
pub(super) fn draw_model_picker(grid: &mut Grid, list: Rect, picker: &ExternalModelPicker) {
    if list.width == 0 || list.height == 0 {
        return;
    }
    if picker.options.is_empty() {
        super::draw_placeholder(grid, list, text::LX_TASK_EXTERNAL_MODELS_UNAVAILABLE);
        return;
    }
    let filtered = picker.filtered_indices();
    if filtered.is_empty() {
        super::draw_placeholder(grid, list, text::LX_TASK_EXTERNAL_MODELS_EMPTY);
        return;
    }
    let visible = usize::from(list.height);
    let start = super::window_start_at(&picker.window, filtered.len(), visible);
    let right = list.right();
    let hl = style::overlay_selection();
    for (offset, option_index) in filtered.iter().skip(start).take(visible).enumerate() {
        let Some(option) = picker.options.get(*option_index) else {
            continue;
        };
        let y = list.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let selected = start + offset == picker.window.active;
        let patch = |st: Style| if selected { hl.patch(st) } else { st };
        if selected {
            grid.background_row(list.x, y, list.width, hl);
            grid.put_clipped(
                list.x,
                y,
                text::AGENT_SELECTED_MARKER,
                patch(style::accent()),
                list.width,
            );
        }
        let mark_x = list.x.saturating_add(super::MARKER_COLS);
        if mark_x >= right {
            continue;
        }
        let current = picker.current.as_deref() == Some(option.value.as_str());
        let dot = if current { "● " } else { "○ " };
        let dot_st = if current {
            patch(style::accent())
        } else {
            patch(style::muted())
        };
        grid.put_clipped(mark_x, y, dot, dot_st, STEP_MARK_COLS);
        let label_x = mark_x.saturating_add(STEP_MARK_COLS);
        if label_x >= right {
            continue;
        }
        let row_st = if selected { hl } else { style::text() };
        let muted_st = patch(style::muted());
        let name = text::chat::single_line_label(&option.name);
        let mut cx = label_x;
        let name_room = right.saturating_sub(cx);
        if !name.is_empty() && name_room > 0 {
            let clipped = text::ellipsize_width(name.as_ref(), usize::from(name_room));
            grid.put_clipped(cx, y, &clipped, row_st, name_room);
            cx = cx.saturating_add(text_width(&clipped)).min(right);
        }
        if option.value != option.name && cx.saturating_add(CELL_GAP) < right {
            cx = cx.saturating_add(CELL_GAP);
            let value = text::ellipsize_width(&option.value, usize::from(right.saturating_sub(cx)));
            grid.put_clipped(cx, y, &value, muted_st, right.saturating_sub(cx));
            cx = cx.saturating_add(text_width(&value)).min(right);
        }
        if let Some(desc) = option.description.as_deref()
            && cx.saturating_add(CELL_GAP) < right
        {
            let desc = text::chat::single_line_label(desc);
            if !desc.is_empty() {
                cx = cx.saturating_add(CELL_GAP);
                let clipped =
                    text::ellipsize_width(desc.as_ref(), usize::from(right.saturating_sub(cx)));
                grid.put_clipped(cx, y, &clipped, muted_st, right.saturating_sub(cx));
            }
        }
    }
}

/// Hit-test a clicked row inside the model picker; returns the filtered position.
pub(super) fn model_row_at(
    rows: Rect,
    picker: &ExternalModelPicker,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !rows.contains((column, row).into()) {
        return None;
    }
    let filtered = picker.filtered_indices();
    if filtered.is_empty() {
        return None;
    }
    let visible = usize::from(rows.height);
    let start = super::window_start_at(&picker.window, filtered.len(), visible);
    let position = start.saturating_add(usize::from(row.saturating_sub(rows.y)));
    (position < filtered.len()).then_some(position)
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
    let mut lines = Vec::new();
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
                TreePrefix::None,
                true,
                None,
            );
        } else {
            let msg = text::LX_TASK_EXTERNAL_NO_OUTPUT.into();
            lines.push((None, vec![(msg, style::muted())]));
        }
        return lines;
    }
    let running = run.status.is_running();
    let last = run.transcript.len().saturating_sub(1);
    for (idx, item) in run.transcript.iter().enumerate() {
        if idx > 0 {
            lines.push((None, Vec::new()));
        }
        push_transcript_item(
            &mut lines,
            item,
            width,
            loading_frame,
            running && idx == last,
        );
    }
    lines
}

fn push_transcript_item(
    lines: &mut Vec<DetailLine>,
    item: &ExternalTranscriptItem,
    width: u16,
    loading_frame: usize,
    running: bool,
) {
    match item {
        ExternalTranscriptItem::User { text } => {
            push_prefixed(lines, text, width, "> ", Some(style::chat_user_bg()));
        }
        ExternalTranscriptItem::Thought { text } => {
            let mark = if running {
                StepMark::Running
            } else {
                StepMark::Done
            };
            let label = if running {
                text::LX_CHAT_THINKING_LABEL
            } else {
                text::LX_CHAT_THOUGHT_LABEL
            };
            lines.push((
                None,
                vec![
                    (
                        format!(
                            "{} ",
                            mark.glyph(StepKind::Thinking, loading_frame, running)
                        ),
                        mark.style(StepKind::Thinking, false),
                    ),
                    (label.into(), StepKind::Thinking.label(running, false)),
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
            let mark = if running {
                StepMark::Running
            } else {
                StepMark::Done
            };
            let body_w = width.saturating_sub(STEP_GUTTER).max(1);
            let md = markdown_render::render_wrapped(text, body_w);
            for (i, line) in md.into_iter().enumerate() {
                let mut spans = Vec::new();
                if i == 0 {
                    spans.push((
                        mark.glyph(StepKind::Body, loading_frame, running)
                            .to_string(),
                        mark.style(StepKind::Body, false),
                    ));
                    spans.push((" ".into(), Style::default()));
                } else {
                    spans.push((" ".repeat(usize::from(STEP_GUTTER)), Style::default()));
                }
                if line.indent > 0 {
                    spans.push((" ".repeat(usize::from(line.indent)), Style::default()));
                }
                spans.extend(line.spans);
                lines.push((None, spans));
            }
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

/// 树体前缀：`  └─ `（5 列）或窄窗格回落为纯缩进。
#[derive(Debug, Clone, Copy)]
enum TreePrefix {
    None,
    Tree { indent: u16 },
}

fn push_tree_md(lines: &mut Vec<DetailLine>, text: &str, width: u16, max: Option<usize>) {
    let body_w = width.saturating_sub(thinking_body_indent(width)).max(1);
    let md = if max.is_some() {
        markdown_render::render_wrapped_literal_rules(text, body_w)
    } else {
        markdown_render::render_wrapped(text, body_w)
    };
    let prefix = if thinking_tree(width) {
        TreePrefix::Tree {
            indent: thinking_body_indent(width),
        }
    } else {
        TreePrefix::None
    };
    push_md(lines, md, prefix, true, max);
}

fn push_md(
    lines: &mut Vec<DetailLine>,
    md_lines: Vec<markdown_render::MdLine>,
    prefix: TreePrefix,
    dimmed: bool,
    max: Option<usize>,
) {
    let total = md_lines.len();
    let limit = max.map_or(total, |cap| total.min(cap));
    let indent = match prefix {
        TreePrefix::None => 0,
        TreePrefix::Tree { indent } => indent,
    };
    for (i, md) in md_lines.into_iter().take(limit).enumerate() {
        let mut spans = Vec::new();
        match prefix {
            TreePrefix::None => {}
            TreePrefix::Tree { .. } if i == 0 => {
                spans.push((
                    text::agent::TREE_LEAF.into(),
                    style::chat_notice_connector(),
                ));
            }
            TreePrefix::Tree { .. } => {
                spans.push((" ".repeat(usize::from(indent)), Style::default()));
            }
        }
        if md.indent > 0 {
            spans.push((" ".repeat(usize::from(md.indent)), Style::default()));
        }
        if dimmed {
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
        let more = format!(
            "{}… {} more lines",
            " ".repeat(usize::from(indent)),
            total - limit
        );
        lines.push((None, vec![(more, style::muted())]));
    }
}

fn provider_label(run: &ExternalAgentRunView) -> String {
    format!("[{}]", run.provider)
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
