//! `BTW` 页签：上方对话（与 Agents 详情同源）+ 下方 QA 列表 / 独立输入框。
//!
//! 列表态固定 5 行正文（搜索行由 `task.rs` 绘制）；`Shift+Enter` 进入编辑态后
//! 只保留 composer，退出时退回列表并保留草稿。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::state::Lx;
use crate::ui::main_content::lx::history::{self, HistorySource, HistoryViewport};
use crate::ui::{style, text};

use super::super::Grid;
use super::detail::{self, DetailView, EmptyState};

/// 输入框最多展示的正文行数（超出后在框内滚动）。
pub(super) const COMPOSER_MAX_ROWS: u16 = 3;
/// 归属胶囊最大宽度（含左右空格与右侧留白）；超出按标题截断。
const QA_BADGE_MAX_COLS: u16 = 48;
/// 列表行首标记占位。
const MARKER_COLS: u16 = 2;
/// 标题与右侧状态之间的最小空档。
const ROW_GAP: u16 = 2;

/// 列表态：绘制过滤后的 QA 行。搜索行由调用方绘制。
pub(crate) fn draw_qa_list(grid: &mut Grid, rect: Rect, lx: &Lx) {
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    if lx.btw.qa.is_empty() {
        let label = if lx.btw.qa_loaded {
            text::LX_BTW_LIST_EMPTY
        } else {
            text::LX_BTW_LIST_LOADING
        };
        super::draw_placeholder(grid, rect, label);
        return;
    }
    let filtered = lx.btw.filtered_qa_indices();
    if filtered.is_empty() {
        super::draw_placeholder(grid, rect, text::LX_BTW_SEARCH_EMPTY);
        return;
    }
    let visible = usize::from(rect.height);
    let start = super::window_start_at(&lx.btw.qa_window, filtered.len(), visible);
    for (offset, position) in (start..filtered.len()).take(visible).enumerate() {
        let Some(index) = filtered.get(position).copied() else {
            continue;
        };
        let Some(summary) = lx.btw.qa.get(index) else {
            continue;
        };
        let y = rect.y.saturating_add(u16::try_from(offset).unwrap_or(0));
        let selected = lx.btw.selected_index() == Some(position);
        if selected {
            put_grid(
                grid,
                rect.x,
                y,
                text::AGENT_SELECTED_MARKER,
                style::accent(),
                rect.right(),
            );
        }
        let row_x = rect.x.saturating_add(MARKER_COLS);
        let row_w = rect.width.saturating_sub(MARKER_COLS);
        if row_w == 0 {
            continue;
        }
        let title = if summary.title.trim().is_empty() {
            text::LX_BTW_QA_UNTITLED.to_string()
        } else {
            text::chat::single_line_label(&summary.title).into_owned()
        };
        let label = format!("QA {} · {title}", index + 1);
        let (mut right, right_style) = row_status(lx, summary);
        let right_w = display_width(right);
        if right_w.saturating_add(ROW_GAP) >= row_w {
            right = "";
        }
        let right_w = display_width(right);
        let gap = if right.is_empty() { 0 } else { ROW_GAP };
        let title_w = row_w.saturating_sub(right_w.saturating_add(gap));
        let label = text::truncate_to_width(&label, usize::from(title_w));
        let style = if selected {
            style::text()
        } else {
            style::muted()
        };
        put_grid(grid, row_x, y, &label, style, row_x.saturating_add(title_w));
        if !right.is_empty() {
            put_grid(
                grid,
                rect.right().saturating_sub(right_w),
                y,
                right,
                right_style,
                rect.right(),
            );
        }
    }
}

/// 行右侧状态：活动/失败状态优先，其次是“已有旁路线程”。
fn row_status(
    lx: &Lx,
    summary: &crate::app::state::lx::btw::BtwQaSummary,
) -> (&'static str, ratatui::style::Style) {
    let status = summary.status.as_str();
    if matches!(status, "queued" | "running") {
        return (text::btw::btw_status_label(status), style::accent());
    }
    if status == "failed" {
        return (text::btw::btw_status_label(status), style::agent_fail());
    }
    if status == "interrupted" {
        return (text::btw::btw_status_label(status), style::agent_warn());
    }
    if lx.btw.has_side_thread(summary) {
        return (text::LX_BTW_LIST_THREAD_MARK, style::muted());
    }
    ("", style::muted())
}

/// 逐字符宽度与截断：与 [`Grid::put`] 写入口径一致，避免 ZWJ emoji 或控制字符撑破右边框。
fn display_width(value: &str) -> u16 {
    let width: usize = value.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    u16::try_from(width).unwrap_or(u16::MAX)
}

fn truncate_display_width(value: &str, max: usize) -> String {
    if usize::from(display_width(value)) <= max {
        return value.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut width = 0usize;
    for ch in value.chars() {
        let cell = ch.width().unwrap_or(0);
        if width + cell > max.saturating_sub(1) {
            break;
        }
        out.push(ch);
        width += cell;
    }
    out.push('…');
    out
}

/// 编辑态绘制：composer 占满传入矩形（高度由 `task_panel_height` 决定）。
#[cfg(test)]
pub(crate) fn draw_edit(grid: &mut Grid, rect: Rect, lx: &Lx, focused: bool) -> Option<(u16, u16)> {
    draw_edit_with_paste_items(grid, rect, lx, focused, &[])
}

/// 携带自定义粘贴项色板绘制 BTW composer。
pub(crate) fn draw_edit_with_paste_items(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    focused: bool,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> Option<(u16, u16)> {
    if rect.width == 0 || rect.height < 3 {
        return None;
    }
    let thread = lx.btw.active_thread()?;
    let editor = thread.composer.editor();
    let visible = usize::from(rect.height.saturating_sub(2)).max(1);
    let total = editor.visual_rows().len().max(1);
    let max_scroll = total.saturating_sub(visible);
    let scroll = editor.scroll().min(max_scroll);
    let dims = super::super::input::draw_with_paste_items(
        grid,
        rect,
        editor,
        focused,
        scroll,
        visible,
        custom_paste_items,
    );
    let marker = text::LX_BTW_INPUT_MARK;
    let marker_w = display_width(marker);
    if rect.width >= marker_w.saturating_add(2) {
        grid.put_clipped(
            rect.x.saturating_add(1),
            rect.y,
            marker,
            style::accent(),
            marker_w,
        );
    }
    draw_qa_badge(grid, rect, lx, marker_w.saturating_add(1));
    dims
}

/// composer 矩形：仅编辑态、且当前 QA 已有线程时返回。
pub(crate) fn composer_rect(rect: Rect, lx: &Lx) -> Option<Rect> {
    if !lx.btw.editing || rect.height < 3 || lx.btw.active_thread().is_none() {
        return None;
    }
    Some(rect)
}

/// 主问题归属胶囊：` QA 2 · 标题 `，画在 composer 顶边框右侧。
fn draw_qa_badge(grid: &mut Grid, rect: Rect, lx: &Lx, marker_w: u16) {
    let Some(thread) = lx.btw.active_thread() else {
        return;
    };
    let index = lx
        .btw
        .qa
        .iter()
        .position(|summary| summary.qa_id == thread.qa_id)
        .map(|index| index.saturating_add(1));
    let raw_title = lx
        .btw
        .qa
        .iter()
        .find(|summary| summary.qa_id == thread.qa_id)
        .map(|summary| summary.title.as_str())
        .unwrap_or("");
    let clean_title = text::chat::single_line_label(raw_title);
    let title = if clean_title.is_empty() {
        text::LX_BTW_QA_UNTITLED
    } else {
        clean_title.as_ref()
    };
    let prefix = match index {
        Some(index) => format!("QA {index} · "),
        None => "QA · ".to_string(),
    };
    let max = rect.width.saturating_sub(12).min(QA_BADGE_MAX_COLS);
    let room = max.saturating_sub(display_width(prefix.as_str()));
    if room < 4 {
        return;
    }
    let title = truncate_display_width(title, usize::from(room));
    if title.is_empty() {
        return;
    }
    let badge = format!(" {prefix}{title} ");
    let tag = if thread.compact.running_report {
        text::LX_BTW_REPORTING_TAG
    } else {
        text::LX_BTW_COMPACTING_TAG
    };
    let with_compacting = thread
        .compact
        .is_running()
        .then(|| format!(" {prefix}{title}{tag} "));
    // 先试带 ` · compacting` 的整段；放不下就整段丢弃，退化为原胶囊，不截半截。
    for candidate in with_compacting
        .as_deref()
        .into_iter()
        .chain([badge.as_str()])
    {
        let candidate_w = display_width(candidate);
        if rect.width <= candidate_w.saturating_add(marker_w).saturating_add(2) {
            continue;
        }
        let x = rect.right().saturating_sub(candidate_w).saturating_sub(1);
        if x <= rect.x.saturating_add(marker_w) {
            continue;
        }
        grid.put_clipped(x, rect.y, candidate, style::btw_qa_badge(), candidate_w);
        return;
    }
}

/// 对话区行数：与绘制同源；没有历史时按占位/loading 计 1 行。
pub(crate) fn detail_rows(
    rect: Rect,
    thread: &crate::app::state::lx::BtwThreadState,
    cache: &mut crate::ui::PaneCache,
) -> (usize, bool) {
    let view = detail_view(thread);
    detail::measure(rect, view, cache)
}

/// 对话区就绪视图（供可见高度与抑制记忆同步）。
pub(crate) fn ready_view(
    rect: Rect,
    thread: &crate::app::state::lx::BtwThreadState,
    cache: &mut crate::ui::PaneCache,
) -> history::HistoryView {
    detail::ready_view(rect, detail_view(thread), cache)
}

/// 上方对话区：与 Agents 详情共用同一套历史渲染、空态与滚动条。
#[cfg(test)]
pub(crate) fn draw_conversation(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
) -> usize {
    draw_conversation_with_paste_items(grid, rect, lx, cache, &[]).total_rows
}

/// 携带自定义粘贴项色板绘制 BTW 上方对话区。
pub(crate) fn draw_conversation_with_paste_items(
    grid: &mut Grid,
    rect: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> detail::DetailDrawResult {
    if rect.width == 0 || rect.height == 0 {
        return detail::DetailDrawResult::default();
    }
    let Some(thread) = lx.btw.active_thread() else {
        super::draw_placeholder(grid, rect, text::LX_BTW_EMPTY_THREAD);
        return detail::DetailDrawResult {
            total_rows: 1,
            sticky: history::StickyHeaders::default(),
        };
    };
    let empty = if thread.loaded {
        EmptyState::Placeholder(text::LX_BTW_EMPTY_THREAD)
    } else {
        EmptyState::Loading {
            label: text::LX_BTW_THREAD_LOADING,
            frame: thread.chat.loading_frame,
        }
    };
    let mut view = detail_view(thread);
    view.source = view.source.with_paste_items(custom_paste_items);
    detail::draw(grid, rect, view, empty, cache)
}

fn detail_view(thread: &crate::app::state::lx::BtwThreadState) -> DetailView<'_> {
    DetailView {
        source: HistorySource::from_chat(&thread.chat, &thread.compact)
            .with_surface(history::HistorySurface::Btw)
            .with_viewport(HistoryViewport {
                scroll: thread.scroll,
                follow_bottom: thread.follow,
            }),
        scroll: thread.scroll,
        follow: thread.follow,
    }
}

/// 变化前的阅读锚点。
pub(crate) fn anchor_before(
    area: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    scroll: usize,
) -> Option<history::HistoryAnchor> {
    let rect = super::super::layout(area, lx).task_output?;
    let thread = lx.btw.active_thread()?;
    detail::anchor_before(rect, detail_view(thread), scroll, cache)
}

/// 变化后的锚点行。
pub(crate) fn anchor_row(
    area: Rect,
    lx: &Lx,
    cache: &mut crate::ui::PaneCache,
    anchor: &history::HistoryAnchor,
) -> Option<usize> {
    let rect = super::super::layout(area, lx).task_output?;
    let thread = lx.btw.active_thread()?;
    detail::anchor_row(rect, detail_view(thread), anchor, cache)
}

/// 逐字符写入网格并裁剪到 `limit` 列；返回写入结束后的下一列。
fn put_grid(
    grid: &mut Grid,
    x: u16,
    y: u16,
    content: &str,
    style: ratatui::style::Style,
    limit: u16,
) -> u16 {
    let width = limit.saturating_sub(x);
    grid.put_clipped(x, y, content, style, width);
    x.saturating_add(display_width(content)).min(limit)
}
