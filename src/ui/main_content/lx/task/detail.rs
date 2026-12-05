//! BTW / Agents 详情区共用绘制：同一份 `HistorySource`、量行与阅读锚点。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::ui::main_content::lx::history::{self, HistorySource, StepKind};
use crate::ui::style;

use super::super::Grid;

/// 详情区的滚动状态。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DetailView<'a> {
    pub source: HistorySource<'a>,
    #[allow(dead_code)]
    pub scroll: usize,
    #[allow(dead_code)]
    pub follow: bool,
}

/// 没有历史可画时的占位。
#[derive(Debug, Clone, Copy)]
pub(crate) enum EmptyState<'a> {
    Placeholder(&'a str),
    Loading { label: &'a str, frame: usize },
}

/// 详情区绘制结果：内容总行数 + 置顶覆盖层（用户消息 + 展开大折叠）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DetailDrawResult {
    pub(crate) total_rows: usize,
    pub(crate) sticky: history::StickyHeaders,
}

/// 绘制详情区并返回总行数与双层置顶覆盖层。
pub(crate) fn draw(
    grid: &mut Grid,
    rect: Rect,
    view: DetailView<'_>,
    empty: EmptyState<'_>,
    cache: &mut crate::ui::PaneCache,
) -> DetailDrawResult {
    if rect.width == 0 || rect.height == 0 {
        return DetailDrawResult::default();
    }
    if !view.source.has_history() {
        draw_empty(grid, rect, empty);
        return DetailDrawResult {
            total_rows: 1,
            sticky: history::StickyHeaders::default(),
        };
    }
    let rendered = history::view_source(rect, view.source, cache);
    let visible = usize::from(rendered.body.height);
    let top = rendered.scroll;
    let total = history::render_source(grid, rendered.body, view.source, top, cache);
    if let Some(bar) = history::scrollbar(rendered.body, rendered.total_rows, visible, top) {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.set(bar.thumb.x, y, '▐', style::text());
        }
    }
    DetailDrawResult {
        total_rows: total,
        sticky: history::sticky_headers(&rendered),
    }
}

/// 轻量只读视图查询（复用就绪快照，供 `viewport` 同步让位后可见高度与抑制记忆）。
pub(crate) fn ready_view(
    rect: Rect,
    view: DetailView<'_>,
    cache: &mut crate::ui::PaneCache,
) -> history::HistoryView {
    history::view_source_ready(rect, view.source, cache)
}

/// 量详情区总行数；返回 `(total_rows, fresh)`。
pub(crate) fn measure(
    rect: Rect,
    view: DetailView<'_>,
    cache: &mut crate::ui::PaneCache,
) -> (usize, bool) {
    let content_width = history::content_rect(rect).width;
    if content_width == 0 {
        return (usize::from(rect.height), true);
    }
    if !view.source.has_history() {
        return (1, true);
    }
    cache.set_viewport_rows(usize::from(rect.height));
    history::measure_cached(content_width, view.source, cache)
}

/// 变化前的阅读锚点（只读上一帧同宽度快照）。
pub(crate) fn anchor_before(
    rect: Rect,
    view: DetailView<'_>,
    scroll: usize,
    cache: &mut crate::ui::PaneCache,
) -> Option<history::HistoryAnchor> {
    let width = history::content_rect(rect).width;
    if width == 0 {
        return None;
    }
    let snapshot = cache.snapshot_cached(width, view.source)?;
    history::anchor_at(&snapshot, scroll, width)
}

/// 变化后的锚点行（快照刚由 [`measure`] 重建）。
pub(crate) fn anchor_row(
    rect: Rect,
    view: DetailView<'_>,
    anchor: &history::HistoryAnchor,
    cache: &mut crate::ui::PaneCache,
) -> Option<usize> {
    let width = history::content_rect(rect).width;
    if width == 0 {
        return None;
    }
    let snapshot = cache.snapshot_ready_source(width, view.source);
    history::anchor_row(&snapshot, view.source, anchor, width)
}

/// 空内容：占位文本或与主历史一致的呼吸 loading。
pub(crate) fn draw_empty(grid: &mut Grid, rect: Rect, empty: EmptyState<'_>) {
    match empty {
        EmptyState::Placeholder(label) => super::draw_placeholder(grid, rect, label),
        EmptyState::Loading { label, frame } => {
            let mark = history::StepMark::Running;
            let mark_text = format!("{} ", mark.glyph(StepKind::Body, frame, true));
            let total_w = u16::try_from(mark_text.width() + label.width()).unwrap_or(u16::MAX);
            let x = rect.x + rect.width.saturating_sub(total_w) / 2;
            grid.put_clipped(
                x,
                rect.y,
                &mark_text,
                style::chat_step_mark_running_body(),
                rect.right().saturating_sub(x),
            );
            let text_x = x.saturating_add(2);
            grid.put_clipped(
                text_x,
                rect.y,
                label,
                style::muted(),
                rect.right().saturating_sub(text_x),
            );
        }
    }
}

/// Agents 详情区的 `(可见行数, 总行数, 快照是否最新)`；不在该页或无高亮项返回 None。
pub(in crate::ui::main_content::lx) fn agents_rows(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<(usize, usize, bool)> {
    let page = lx.task.as_ref()?;
    if page.tab != crate::app::state::TaskTab::Agents {
        return None;
    }
    let rect = super::super::layout(area, lx).task_output?;
    let run = page
        .detail_agent_index(&lx.agents)
        .and_then(|index| lx.agents.runs.get(index))?;
    let (total, fresh) = super::agents::detail_rows(rect, run, cache);
    let view = super::agents::ready_view(rect, run, cache);
    Some((usize::from(view.body.height), total, fresh))
}

/// Agents 详情区当前就绪视图（供事件循环同步 `suppressed_prompt_header`）。
pub(crate) fn agents_ready_view(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<history::HistoryView> {
    let page = lx.task.as_ref()?;
    if page.tab != crate::app::state::TaskTab::Agents {
        return None;
    }
    let rect = super::super::layout(area, lx).task_output?;
    let run = page
        .detail_agent_index(&lx.agents)
        .and_then(|index| lx.agents.runs.get(index))?;
    Some(super::agents::ready_view(rect, run, cache))
}

/// Agents 详情区变化前的阅读锚点（事件循环在重建快照前调用）。
pub(in crate::ui::main_content::lx) fn agents_anchor_before(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    super::agents::anchor_before(area, lx, cache, scroll)
}

/// Agents 详情区变化后的锚点行（事件循环在重建快照后调用）。
pub(in crate::ui::main_content::lx) fn agents_anchor_row(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    super::agents::anchor_row(area, lx, cache, anchor)
}

/// BTW 详情区变化前的阅读锚点。
pub(in crate::ui::main_content::lx) fn btw_anchor_before(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    super::btw::anchor_before(area, lx, cache, scroll)
}

/// BTW 详情区变化后的锚点行。
pub(in crate::ui::main_content::lx) fn btw_anchor_row(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    super::btw::anchor_row(area, lx, cache, anchor)
}

/// BTW 对话区的 `(可见行数, 总行数, 快照是否最新)`。
pub(in crate::ui::main_content::lx) fn btw_rows(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<(usize, usize, bool)> {
    if !lx.is_btw_tab() {
        return None;
    }
    let rect = super::super::layout(area, lx).task_output?;
    let thread = lx.btw.active_thread()?;
    let (total, fresh) = super::btw::detail_rows(rect, thread, cache);
    let view = super::btw::ready_view(rect, thread, cache);
    Some((usize::from(view.body.height), total, fresh))
}

/// 统一绘制后台任务面板上方输出区（Agents / External / BTW / Processes）并返回置顶覆盖层。
pub(in crate::ui::main_content::lx) fn draw_task_output_with_paste_items(
    grid: &mut Grid,
    rect: Rect,
    page: &crate::app::state::TaskPage,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> Option<history::StickyOverlay> {
    let (surface, result) = match page.tab {
        crate::app::state::TaskTab::Agents => (
            history::StickySurface::TaskAgents,
            super::draw_agents_detail_with_paste_items(grid, rect, lx, cache, custom_paste_items),
        ),
        crate::app::state::TaskTab::External => (
            history::StickySurface::TaskExternal,
            super::external::draw_detail_with_paste_items(
                grid,
                rect,
                lx,
                cache,
                custom_paste_items,
            ),
        ),
        crate::app::state::TaskTab::Btw => (
            history::StickySurface::TaskBtw,
            super::btw::draw_conversation_with_paste_items(
                grid,
                rect,
                lx,
                cache,
                custom_paste_items,
            ),
        ),
        crate::app::state::TaskTab::Processes => {
            super::draw_output_container(grid, rect, page);
            return None;
        }
    };
    (!result.sticky.is_empty()).then_some(history::StickyOverlay {
        surface,
        headers: result.sticky,
    })
}

/// BTW 对话区当前就绪视图（供事件循环同步 `suppressed_prompt_header`）。
pub(crate) fn btw_ready_view(
    area: Rect,
    lx: &crate::app::state::Lx,
    cache: &mut crate::ui::PaneCache,
) -> Option<history::HistoryView> {
    if !lx.is_btw_tab() {
        return None;
    }
    let rect = super::super::layout(area, lx).task_output?;
    let thread = lx.btw.active_thread()?;
    Some(super::btw::ready_view(rect, thread, cache))
}
