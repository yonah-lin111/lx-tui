//! `External` tab: upper live transcript detail stream + lower external ACP run list.
//!
//! 详情流与主历史 / Agents 详情同一套几何：正文 `●/○` 在 0 列、内容从
//! [`STEP_GUTTER`] 列起；思考与工具输出走 5 列 `  └─ ` 树体。空 transcript 直接
//! 显示错误 / 最终汇报 / 占位，不再有独立的元信息头。

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use unicode_width::UnicodeWidthChar;

use crate::app::state::{ExternalAgentRunView, ExternalAgentsState, Lx, TaskPage};
use crate::ui::main_content::lx::history::{self, StepKind, StepMark};
use crate::ui::widgets::scrollbar::{self, ScrollbarLayout};
use crate::ui::{markdown_render, style, text};

use super::super::Grid;
use super::detail;
use crate::chat::hybrid::ExternalAgentStatus;

/// 列表行内各段之间的空档（列）。
const CELL_GAP: u16 = 2;
/// 状态标记（字形 + 空格）占用的列数。
const STEP_MARK_COLS: u16 = 2;
/// 身份列的最小宽度。
const IDENTITY_MIN: u16 = 4;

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

/// 详情区总行数与可见行数；与绘制共用同一份 `HistorySource` 和缓存。
pub(crate) fn detail_rows(rect: Rect, lx: &Lx, cache: &mut crate::ui::PaneCache) -> (usize, usize) {
    if rect.width == 0 || rect.height == 0 {
        return (0, 0);
    }
    let Some(run) = selected_run(lx) else {
        return (usize::from(rect.height), 1);
    };
    if run.chat.messages.is_empty() {
        let total = empty_detail_lines(run, history::content_rect(rect).width)
            .len()
            .max(1);
        return (usize::from(rect.height), total);
    }
    let view = detail::DetailView {
        source: history::HistorySource::from_external(run),
        scroll: 0,
        follow: true,
    };
    let (total, _) = detail::measure(rect, view, cache);
    (usize::from(rect.height), total.max(1))
}

/// 详情区滚动条几何（贴右缘，与主历史同款）。
pub(crate) fn detail_scrollbar(
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<ScrollbarLayout> {
    let slot = super::output_scrollbar_rect(rect)?;
    let (visible, total) = detail_rows(rect, lx, cache);
    let top = lx
        .task
        .as_ref()
        .map_or(0, |page| detail_top(page, total, visible));
    scrollbar::layout(slot, total, visible, top)
}

/// 渲染详情区（transcript history + 滚动条 thumb）。
pub(crate) fn draw_detail(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> usize {
    if rect.width == 0 || rect.height == 0 {
        return 0;
    }
    let Some(run) = selected_run(lx) else {
        super::draw_placeholder(
            grid,
            history::content_rect(rect),
            text::LX_TASK_EXTERNAL_EMPTY,
        );
        return 1;
    };
    if run.chat.messages.is_empty() {
        let body = history::content_rect(rect);
        let lines = empty_detail_lines(run, body.width);
        let total = lines.len().max(1);
        let visible = usize::from(body.height);
        let top = lx
            .task
            .as_ref()
            .map_or(0, |page| detail_top(page, total, visible));
        render_empty_detail(grid, body, &lines, top);
        if let Some(slot) = super::output_scrollbar_rect(rect)
            && let Some(bar) = scrollbar::layout(slot, total, visible, top)
        {
            for y in bar.thumb.y..bar.thumb.bottom() {
                grid.put_char(bar.thumb.x, y, super::THUMB_CHAR, style::text());
            }
        }
        return total;
    }
    let page = lx.task.as_ref();
    let (scroll, follow) = page.map_or((0, true), |page| {
        (page.external_scroll, page.external_follow)
    });
    let view = detail::DetailView {
        source: history::HistorySource::from_external(run),
        scroll,
        follow,
    };
    detail::draw(grid, rect, view, detail::EmptyState::Placeholder(""), cache)
}

/// 空 transcript 的详情：错误 > 最终汇报（压暗 markdown）> 占位。
fn empty_detail_lines(run: &ExternalAgentRunView, width: u16) -> Vec<Vec<(String, Style)>> {
    if width == 0 {
        return Vec::new();
    }
    if let Some(err) = run
        .error_message
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        return history::wrap(err, width)
            .into_iter()
            .map(|line| vec![(line, style::agent_fail())])
            .collect();
    }
    if let Some(report) = run
        .last_report
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let mut lines = Vec::new();
        for line in markdown_render::render_wrapped(report, width) {
            let mut spans = Vec::new();
            if line.indent > 0 {
                spans.push((" ".repeat(usize::from(line.indent)), style::muted()));
            }
            spans.extend(
                line.spans
                    .into_iter()
                    .map(|(text, span_style)| (text, span_style.patch(style::muted()))),
            );
            if spans.is_empty() {
                spans.push((String::new(), style::muted()));
            }
            lines.push(spans);
        }
        return lines;
    }
    vec![vec![(
        text::LX_TASK_EXTERNAL_NO_OUTPUT.to_string(),
        style::muted(),
    )]]
}

fn render_empty_detail(grid: &mut Grid, body: Rect, lines: &[Vec<(String, Style)>], start: usize) {
    if body.width == 0 || body.height == 0 || lines.is_empty() {
        return;
    }
    let visible = usize::from(body.height);
    for (offset, spans) in lines
        .iter()
        .skip(start.min(lines.len()))
        .take(visible)
        .enumerate()
    {
        let y = body.y.saturating_add(u16::try_from(offset).unwrap_or(0));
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

/// 渲染详情内容区从 `start` 行开始的片段（不带滚动条；选区复制共用）。
pub(crate) fn draw_detail_rows(
    grid: &mut Grid,
    body: Rect,
    lx: &Lx,
    start: usize,
    cache: &mut crate::ui::PaneCache,
) {
    if body.width == 0 || body.height == 0 {
        return;
    }
    let Some(run) = selected_run(lx) else {
        return;
    };
    if run.chat.messages.is_empty() {
        let lines = empty_detail_lines(run, body.width);
        render_empty_detail(grid, body, &lines, start);
        return;
    }
    let body_rect = Rect::new(
        0,
        0,
        body.width.saturating_add(history::SCROLLBAR_COLUMNS),
        body.height,
    );
    history::render_source_ready(
        grid,
        body_rect,
        history::HistorySource::from_external(run),
        start,
        cache,
    );
}

/// External 追问 composer：与 Agents 编辑态同款输入框 + 右侧目标徽标。
pub(super) fn draw_edit(grid: &mut Grid, rect: Rect, lx: &Lx, focused: bool) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height < 3 {
        return None;
    }
    let page = lx.task.as_ref()?;
    let agent_id = page.external_edit.as_deref()?;
    let editor = lx.external_composer.as_ref()?.editor();
    let run = lx.external_agents.by_agent(agent_id)?;
    let visible = usize::from(rect.height.saturating_sub(2)).max(1);
    let total = editor.visual_rows().len().max(1);
    let scroll = editor.scroll().min(total.saturating_sub(visible));
    let dims = super::super::input::draw(grid, rect, editor, focused, scroll, visible);
    let marker = text::LX_TASK_EXTERNAL_INPUT_MARK;
    let marker_w = text_width(marker);
    if rect.width >= marker_w.saturating_add(2) {
        grid.put_clipped(
            rect.x.saturating_add(1),
            rect.y,
            marker,
            style::accent(),
            marker_w,
        );
    }
    let label = format!(
        " {} [{}] · {} ",
        run.short_id(),
        run.provider,
        run.status.as_str()
    );
    let width = text_width(&label);
    if rect.width > width.saturating_add(marker_w).saturating_add(2) {
        let x = rect.right().saturating_sub(width).saturating_sub(1);
        if x > rect.x.saturating_add(marker_w) {
            grid.put_clipped(x, rect.y, &label, style::btw_qa_badge(), width);
        }
    }
    dims
}

/// composer 矩形：仅 External 编辑态且 composer 已创建时返回。
pub(crate) fn composer_rect(rect: Rect, lx: &Lx) -> Option<Rect> {
    if !lx.external_editing() || rect.height < 3 {
        return None;
    }
    lx.external_composer.as_ref()?;
    Some(rect)
}

/// 固定列几何；所有 x 都是相对 `list.x` 的偏移。
#[derive(Debug, Clone, Copy)]
struct ListColumns {
    identity_w: u16,
    status_w: u16,
    age_w: u16,
    x_identity: u16,
    x_status: u16,
    x_age: u16,
    x_title: u16,
}

fn identity_label(run: &ExternalAgentRunView) -> String {
    format!("{} [{}]", run.short_id(), run.provider)
}

fn status_label(run: &ExternalAgentRunView) -> &'static str {
    run.status.as_str()
}

/// 按筛选后的完整运行集计算列宽（滚动时列不跳），与 Agents 列表同口径。
fn list_columns(runs: &[&ExternalAgentRunView], now_ms: i64) -> ListColumns {
    let identity_w = runs
        .iter()
        .map(|run| text_width(&identity_label(run)))
        .max()
        .unwrap_or(0)
        .max(IDENTITY_MIN);
    let status_w = runs
        .iter()
        .map(|run| text_width(status_label(run)))
        .max()
        .unwrap_or(0);
    let age_w = runs
        .iter()
        .map(|run| text_width(&run.age_label(now_ms)))
        .max()
        .unwrap_or(0);
    let x_identity = super::MARKER_COLS.saturating_add(STEP_MARK_COLS);
    let x_status = x_identity
        .saturating_add(identity_w)
        .saturating_add(CELL_GAP);
    let x_age = x_status.saturating_add(status_w).saturating_add(CELL_GAP);
    let x_title = x_age.saturating_add(age_w).saturating_add(CELL_GAP);
    ListColumns {
        identity_w,
        status_w,
        age_w,
        x_identity,
        x_status,
        x_age,
        x_title,
    }
}

/// Render the lower external run list (fixed columns, aligned with Agents).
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
    let visible_indices = page.filtered_external_indices(external);
    let visible_runs: Vec<&ExternalAgentRunView> = visible_indices
        .iter()
        .filter_map(|index| external.runs.get(*index))
        .collect();
    if visible_runs.is_empty() {
        let label = if !page.external_search.text().is_empty() {
            text::LX_TASK_EXTERNAL_SEARCH_EMPTY
        } else if page.external_filter != crate::app::state::AgentFilter::All {
            text::LX_TASK_EXTERNAL_FILTER_EMPTY
        } else {
            text::LX_TASK_EXTERNAL_EMPTY
        };
        super::draw_placeholder(grid, list, label);
        return;
    }
    let visible = usize::from(list.height);
    let start = super::window_start_at(&page.external_window, visible_runs.len(), visible);
    let right = list.right();
    let hl = style::overlay_selection();
    let columns = list_columns(&visible_runs, page.now_ms);
    for (offset, run) in visible_runs.iter().skip(start).take(visible).enumerate() {
        let y = list.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let selected = start + offset == page.external_window.active;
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
        let identity_room = right.saturating_sub(identity_x);
        if identity_room == 0 {
            continue;
        }
        let identity = identity_label(run);
        if columns.identity_w <= identity_room {
            grid.put_clipped(identity_x, y, &identity, row_st, columns.identity_w);
        } else {
            let clipped = super::agents::clip_ellipsis(&identity, identity_room);
            grid.put_clipped(identity_x, y, &clipped, row_st, identity_room);
            continue;
        }
        let status_x = list.x.saturating_add(columns.x_status);
        if status_x.saturating_add(columns.status_w) <= right {
            let status = status_label(run);
            let status_style = match status {
                "running" => style::agent_warn(),
                "failed" => style::agent_fail(),
                "interrupted" => style::agent_warn(),
                _ => style::agent_step_detail(),
            };
            grid.put_clipped(status_x, y, status, patch(status_style), columns.status_w);
        }
        let age_x = list.x.saturating_add(columns.x_age);
        if age_x.saturating_add(columns.age_w) <= right {
            let age = run.age_label(page.now_ms);
            let age_w = text_width(&age);
            let age_start = age_x.saturating_add(columns.age_w).saturating_sub(age_w);
            grid.put_clipped(age_start, y, &age, muted_st, age_w);
        }
        let title_x = list.x.saturating_add(columns.x_title);
        let title_w = right.saturating_sub(title_x);
        if title_w > 0 {
            let raw = if run.title.trim().is_empty() {
                run.short_id()
            } else {
                run.title.as_str()
            };
            let title = text::chat::single_line_label(raw);
            grid.put_clipped(
                title_x,
                y,
                &super::agents::clip_ellipsis(title.as_ref(), title_w),
                row_st,
                title_w,
            );
        }
    }
}

/// Hit-test a clicked row inside the lower external run list (respecting filter + scroll).
pub(crate) fn row_at(
    rows: Rect,
    page: &TaskPage,
    external: &ExternalAgentsState,
    column: u16,
    row: u16,
) -> Option<usize> {
    if !rows.contains((column, row).into()) {
        return None;
    }
    let visible_indices = page.filtered_external_indices(external);
    if visible_indices.is_empty() {
        return None;
    }
    let visible = usize::from(rows.height);
    let start = super::window_start_at(&page.external_window, visible_indices.len(), visible);
    let position = start.saturating_add(usize::from(row.saturating_sub(rows.y)));
    visible_indices.get(position).copied()
}

fn status_mark(status: ExternalAgentStatus, _loading_frame: usize) -> (char, Style) {
    let (mark, st) = match status {
        ExternalAgentStatus::Running => (StepMark::Running, style::agent_ok()),
        ExternalAgentStatus::Idle => (StepMark::Done, Style::default().fg(Color::Cyan)),
        ExternalAgentStatus::Completed => (StepMark::Done, style::muted()),
        ExternalAgentStatus::Failed => (StepMark::Failed, style::agent_fail()),
        ExternalAgentStatus::Interrupted => (StepMark::Interrupted, style::agent_warn()),
        ExternalAgentStatus::Cancelled => (StepMark::Cancelled, style::muted()),
    };
    (
        // 列表标记保持静态：运行状态由状态文字与颜色表达，闪烁只留给详情步骤。
        mark.glyph(StepKind::Tool, 0, false),
        st,
    )
}

/// 显示宽度（列）；宽字符按 2 列计。
fn text_width(value: &str) -> u16 {
    let w: usize = value.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    u16::try_from(w).unwrap_or(u16::MAX)
}
