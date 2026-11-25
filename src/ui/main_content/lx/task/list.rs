//! 后台任务页 item 列表的几何与滚动指标（从 `task.rs` 拆出，避免单文件超限）。
//!
//! 列表高度、滚动条槽与 `list_metrics` 必须与绘制同源；External 模型选择器
//! 打开时额外让出顶部一行过滤输入。

use ratatui::layout::Rect;

use crate::app::state::{Lx, TaskPage, TaskTab};

use super::window_start_at;
use super::{LIST_MAX, LIST_MAX_SEARCH, SEARCH_ROW, TAB_ROW, TOP_BORDER};

/// 列表正文矩形：Processes / External 为 6 行；BTW / Agents 扣掉搜索行后为 5 行。
pub(crate) fn list_rows_rect(rect: Rect, tab: TaskTab) -> Rect {
    let has_search = matches!(tab, TaskTab::Agents | TaskTab::Btw);
    let search = if has_search { SEARCH_ROW } else { 0 };
    let rows = if has_search {
        LIST_MAX_SEARCH
    } else {
        LIST_MAX
    };
    let y = rect
        .y
        .saturating_add(TOP_BORDER + TAB_ROW + search)
        .min(rect.bottom());
    let height = u16::try_from(rows)
        .unwrap_or(u16::MAX)
        .min(rect.bottom().saturating_sub(y));
    Rect::new(rect.x, y, rect.width, height)
}

/// 当前页面的列表正文矩形：External 模型选择器打开时额外让出一行过滤输入。
pub(super) fn list_rows_rect_for_page(rect: Rect, page: &TaskPage) -> Rect {
    let rows = list_rows_rect(rect, page.tab);
    if page.tab == TaskTab::External && page.external_models.is_some() {
        Rect {
            y: rows.y.saturating_add(SEARCH_ROW).min(rect.bottom()),
            height: rows.height.saturating_sub(SEARCH_ROW),
            ..rows
        }
    } else {
        rows
    }
}

/// 滚动条槽矩形（最右一列）；宽度不足时 None。
pub(super) fn list_scrollbar_rect_for_page(rect: Rect, page: &TaskPage) -> Option<Rect> {
    let list = list_rows_rect_for_page(rect, page);
    (list.width >= 2 && list.height > 0)
        .then(|| Rect::new(list.right() - 1, list.y, 1, list.height))
}

/// item 列表的条目总数、可见行数与视口起始偏移。
fn list_metrics(rect: Rect, lx: &Lx) -> (usize, usize, usize) {
    let Some(page) = lx.task.as_ref() else {
        return (0, 0, 0);
    };
    let list = list_rows_rect_for_page(rect, page);
    let visible = usize::from(list.height);
    match page.tab {
        TaskTab::Processes => {
            let total = page.processes.len();
            let start = super::window_start(page, visible);
            (total, visible, start)
        }
        TaskTab::Agents => {
            let total = lx
                .agents
                .visible_indices(page.agent_filter, page.agents_search.text())
                .len();
            let start = super::agents::window_start(page, &lx.agents, visible);
            (total, visible, start)
        }
        TaskTab::External => {
            if let Some(picker) = page.external_models.as_ref() {
                let filtered = picker.filtered_indices();
                let start = window_start_at(&picker.window, filtered.len(), visible);
                (filtered.len(), visible, start)
            } else {
                let total = lx.external_agents.runs.len();
                let start = window_start_at(&page.external_window, total, visible);
                (total, visible, start)
            }
        }
        TaskTab::Btw => {
            let total = lx.btw.filtered_qa_indices().len();
            let start = window_start_at(&lx.btw.qa_window, total, visible);
            (total, visible, start)
        }
    }
}

/// item 列表的滚动条几何（命中与绘制用）：内容溢出时才有。
pub(crate) fn list_scrollbar(
    rect: Rect,
    lx: &Lx,
) -> Option<crate::ui::widgets::scrollbar::ScrollbarLayout> {
    // 编辑态只画 composer，列表滚动条既不可见也不应参与命中/拖拽。
    if lx.btw_editing() || lx.agents_editing() {
        return None;
    }
    let page = lx.task.as_ref()?;
    let slot = list_scrollbar_rect_for_page(rect, page)?;
    let (total, visible, start) = list_metrics(rect, lx);
    crate::ui::widgets::scrollbar::layout(slot, total, visible, start)
}
