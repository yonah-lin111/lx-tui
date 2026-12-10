//! `External` tab: upper live transcript detail stream + lower external ACP run list.
//!
//! 详情流与主历史 / Agents 详情同一套几何：正文 `●/○` 在 0 列、内容从
//! [`STEP_GUTTER`] 列起；思考与工具输出走 5 列 `  └─ ` 树体。空 transcript 直接
//! 显示错误 / 最终汇报 / 占位，不再有独立的元信息头。

use ratatui::layout::Rect;
use ratatui::style::Style;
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
/// 状态列最小宽度（与 `agents.rs` 保持一致）。
const STATUS_MIN: u16 = 6;
/// 身份列的最小宽度。
const IDENTITY_MIN: u16 = 4;

/// Active external run displayed in the upper detail pane.
pub(crate) fn selected_run(lx: &Lx) -> Option<&ExternalAgentRunView> {
    let page = lx.task.as_ref()?;
    page.detail_external_index(&lx.external_agents)
        .and_then(|index| lx.external_agents.runs.get(index))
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

fn detail_view<'a>(
    run: &'a ExternalAgentRunView,
    page: Option<&TaskPage>,
) -> detail::DetailView<'a> {
    let (scroll, follow) = page.map_or((0, true), |page| {
        (page.external_scroll, page.external_follow)
    });
    detail::DetailView {
        source: history::HistorySource::from_external(run).with_viewport(
            history::HistoryViewport {
                scroll,
                follow_bottom: follow,
            },
        ),
        scroll,
        follow,
    }
}

/// 变化前的 External 详情区阅读锚点（只读上一帧同宽度快照）。
pub(crate) fn anchor_before(
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    let run = selected_run(lx)?;
    if run.chat.messages.is_empty() {
        return None;
    }
    let view = detail_view(run, lx.task.as_ref());
    detail::anchor_before(rect, view, scroll, cache)
}

/// 变化后的 External 详情区锚点行（快照已由 `detail_rows` 重建）。
pub(crate) fn anchor_row(
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    let run = selected_run(lx)?;
    if run.chat.messages.is_empty() {
        return None;
    }
    let view = detail_view(run, lx.task.as_ref());
    detail::anchor_row(rect, view, anchor, cache)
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
    let view = detail_view(run, lx.task.as_ref());
    let (total, _) = detail::measure(rect, view, cache);
    let hv = detail::ready_view(rect, view, cache);
    (usize::from(hv.body.height), total.max(1))
}

/// External 详情区就绪视图（供事件循环同步 `suppressed_prompt_header` 与滚动条）。
pub(crate) fn ready_view(
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<history::HistoryView> {
    let run = selected_run(lx)?;
    if run.chat.messages.is_empty() {
        return None;
    }
    let page = lx.task.as_ref();
    let (scroll, follow) = page.map_or((0, true), |page| {
        (page.external_scroll, page.external_follow)
    });
    let view = detail::DetailView {
        source: history::HistorySource::from_external(run).with_viewport(
            history::HistoryViewport {
                scroll,
                follow_bottom: follow,
            },
        ),
        scroll,
        follow,
    };
    Some(detail::ready_view(rect, view, cache))
}

/// 详情区滚动条几何（贴右缘，与主历史同款）。
pub(crate) fn detail_scrollbar(
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<ScrollbarLayout> {
    if let Some(hv) = ready_view(rect, lx, cache) {
        return history::scrollbar(
            hv.body,
            hv.total_rows,
            usize::from(hv.body.height),
            hv.scroll,
        );
    }
    let slot = super::output_scrollbar_rect(rect)?;
    let (visible, total) = detail_rows(rect, lx, cache);
    let top = lx
        .task
        .as_ref()
        .map_or(0, |page| detail_top(page, total, visible));
    scrollbar::layout(slot, total, visible, top)
}

/// 渲染详情区（transcript history + 滚动条 thumb）。
#[cfg(test)]
pub(crate) fn draw_detail(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> usize {
    draw_detail_with_paste_items(grid, rect, lx, cache, &[]).total_rows
}

/// 携带自定义粘贴项色板渲染 External 详情区。
pub(crate) fn draw_detail_with_paste_items(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> detail::DetailDrawResult {
    if rect.width == 0 || rect.height == 0 {
        return detail::DetailDrawResult::default();
    }
    let Some(run) = selected_run(lx) else {
        super::draw_placeholder(
            grid,
            history::content_rect(rect),
            text::LX_TASK_EXTERNAL_EMPTY,
        );
        return detail::DetailDrawResult {
            total_rows: 1,
            sticky: history::StickyHeaders::default(),
        };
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
        return detail::DetailDrawResult {
            total_rows: total,
            sticky: history::StickyHeaders::default(),
        };
    }
    let page = lx.task.as_ref();
    let (scroll, follow) = page.map_or((0, true), |page| {
        (page.external_scroll, page.external_follow)
    });
    let view = detail::DetailView {
        source: history::HistorySource::from_external(run)
            .with_viewport(history::HistoryViewport {
                scroll,
                follow_bottom: follow,
            })
            .with_paste_items(custom_paste_items),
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

/// External 追问编辑态已移除；保留外部列表几何与详情渲染。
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
    if run.waiting_interaction.is_some() {
        text::LX_EXTERNAL_WAITING
    } else {
        run.status.as_str()
    }
}

/// 状态列样式：等待人工审批/回答时一律黄色，先于实例自身状态被看到。
fn status_style(run: &ExternalAgentRunView, label: &str) -> Style {
    if run.waiting_interaction.is_some() {
        return style::agent_warn();
    }
    match label {
        "running" | "interrupted" => style::agent_warn(),
        "failed" => style::agent_fail(),
        _ => style::agent_step_detail(),
    }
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
        .unwrap_or(0)
        .max(STATUS_MIN);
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
    _loading_frame: usize,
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
    let columns = list_columns(&visible_runs, page.now_ms);
    for (offset, run) in visible_runs.iter().skip(start).take(visible).enumerate() {
        let y = list.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let selected = start + offset == page.external_window.active;
        if selected {
            grid.put_clipped(
                list.x,
                y,
                text::AGENT_SELECTED_MARKER,
                style::accent(),
                list.width,
            );
        }
        let row_st = if selected {
            style::text()
        } else {
            style::muted()
        };
        let mark_x = list.x.saturating_add(super::MARKER_COLS);
        if mark_x.saturating_add(STEP_MARK_COLS) > right {
            continue;
        }
        let mark = status_mark(run);
        let mark_text = format!("{} ", mark.glyph(StepKind::Tool, 0, false));
        grid.put_clipped(
            mark_x,
            y,
            &mark_text,
            mark.style(StepKind::Tool, false),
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
        if status_x.saturating_add(columns.status_w) > right {
            continue;
        }
        let status = status_label(run);
        let status_style = status_style(run, status);
        grid.put_clipped(status_x, y, status, status_style, columns.status_w);
        let age_x = list.x.saturating_add(columns.x_age);
        if age_x.saturating_add(columns.age_w) <= right {
            let age = run.age_label(page.now_ms);
            let age_w = text_width(&age);
            let age_start = age_x.saturating_add(columns.age_w).saturating_sub(age_w);
            grid.put_clipped(age_start, y, &age, style::agent_step_detail(), age_w);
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

fn status_mark(run: &ExternalAgentRunView) -> StepMark {
    if run.waiting_interaction.is_some() {
        // 等待人工交互：黄色实心方块（与 `Agents` 的中断态同款），优先于实例状态。
        return StepMark::Interrupted;
    }
    match run.status {
        ExternalAgentStatus::Running => StepMark::Running,
        ExternalAgentStatus::Failed => StepMark::Failed,
        ExternalAgentStatus::Interrupted => StepMark::Interrupted,
        ExternalAgentStatus::Cancelled => StepMark::Cancelled,
        ExternalAgentStatus::Idle | ExternalAgentStatus::Completed => StepMark::Done,
    }
}

/// 显示宽度（列）；宽字符按 2 列计。
fn text_width(value: &str) -> u16 {
    let w: usize = value.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    u16::try_from(w).unwrap_or(u16::MAX)
}
