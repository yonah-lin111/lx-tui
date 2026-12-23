//! 历史绘制：按内容行偏移把块写进 lx 页网格。
//!
//! 从 `history.rs` 拆出（单文件行数上限）。行数与绘制数据同源：
//! [`super::snapshot`] 里每块的 `rows` 就是 `paint.rows()`，这里只按视口挑块与行。
//!
//! 三层裁剪：整条时间线条目在视口外 → 整块在视口外 → 块内按行窗口裁剪。

use ratatui::layout::Rect;

use crate::app::state::Lx;

use super::source::HistorySource;

use super::cache::{BlockKey, PaneCache};
use super::content_rect;

/// 渲染历史内容；`scroll` 为顶部行偏移（0 表示从最早开始）。`rect` 为内容区
/// （body，不含置顶行；含右侧滚动条列）。
///
/// 返回值仍是本次推进的内容行数，与 [`super::layout`] 的 `total_rows` **必须相等**。
#[cfg(test)]
pub(crate) fn render(
    grid: &mut super::Grid,
    rect: Rect,
    lx: &Lx,
    scroll: usize,
    cache: &mut PaneCache,
) -> usize {
    render_with_paste_items(grid, rect, lx, scroll, cache, &[])
}

/// 携带自定义粘贴项色板渲染主会话历史内容。
pub(crate) fn render_with_paste_items(
    grid: &mut super::Grid,
    rect: Rect,
    lx: &Lx,
    scroll: usize,
    cache: &mut PaneCache,
    custom_paste_items: &[crate::config::paste::CustomPasteItem],
) -> usize {
    render_source(
        grid,
        rect,
        HistorySource::from(lx).with_paste_items(custom_paste_items),
        scroll,
        cache,
    )
}

/// 数据源版本（主窗格与子 agent 详情共用）。
pub(crate) fn render_source(
    grid: &mut super::Grid,
    rect: Rect,
    source: HistorySource<'_>,
    scroll: usize,
    cache: &mut PaneCache,
) -> usize {
    render_source_inner(grid, rect, source, scroll, cache, false)
}

/// 事件路径（选区复制/探测）使用的就绪渲染：只读已画出的快照，不重建。
pub(crate) fn render_source_ready(
    grid: &mut super::Grid,
    rect: Rect,
    source: HistorySource<'_>,
    scroll: usize,
    cache: &mut PaneCache,
) -> usize {
    render_source_inner(grid, rect, source, scroll, cache, true)
}

fn render_source_inner(
    grid: &mut super::Grid,
    rect: Rect,
    source: HistorySource<'_>,
    scroll: usize,
    cache: &mut PaneCache,
    ready: bool,
) -> usize {
    if rect.width == 0 || rect.height == 0 {
        return 0;
    }
    let content = content_rect(rect);
    let snapshot = if ready {
        cache.snapshot_ready_source(content.width, source)
    } else {
        cache.snapshot_source(content.width, source)
    };
    let viewport_end = scroll.saturating_add(usize::from(rect.height));
    let mut used: Vec<BlockKey> = Vec::new();
    for entry in &snapshot.entries {
        // 整条在视口外：不排版、不绘制。
        if entry.end <= scroll || entry.start >= viewport_end {
            continue;
        }
        for block in &entry.blocks {
            let end = block.start.saturating_add(block.rows);
            if end <= scroll || block.start >= viewport_end {
                continue;
            }
            used.push(block.key);
            let muted_body = is_in_expanded_summary(&snapshot.summary_expanded_ranges, block.start);
            block.paint.draw(
                grid,
                content,
                scroll,
                block.start,
                source,
                block.source,
                muted_body,
            );
        }
    }
    tint_expanded_summary_rows(
        grid,
        content,
        scroll,
        viewport_end,
        &snapshot.summary_expanded_ranges,
    );
    // 视口内真正画过的块刷新 LRU；快照重建本身不算使用。
    for key in used {
        cache.mark_used(key);
    }
    // 显示之后回收：此刻 LRU 才反映本帧真实使用情况，超限才会扫描（未超限零成本）。
    // 两次快照重建之间（静置、只滚动）这是唯一的回收点。
    cache.reclaim();
    snapshot.total_rows
}

fn is_in_expanded_summary(ranges: &[super::snapshot::ExpandedSummaryRange], row: usize) -> bool {
    let idx = ranges.partition_point(|range| range.body_end <= row);
    ranges
        .get(idx)
        .is_some_and(|range| row >= range.body_start && row < range.body_end)
}

/// 为视口内可见的展开大折叠内容行补齐整行底色（不含 `« ...` 摘要头、不含右侧滚动条列）。
///
/// 必须在全部块绘制完成之后调用：`Grid::set` 会覆盖单元格样式；使用 `tint_row_bg_if_unset`
/// 可在保留字符、前景色、修饰符与子块自带底色的前提下，连续覆盖内容行与组内空行。
fn tint_expanded_summary_rows(
    grid: &mut super::Grid,
    content: Rect,
    scroll: usize,
    viewport_end: usize,
    ranges: &[super::snapshot::ExpandedSummaryRange],
) {
    if ranges.is_empty() || content.width == 0 {
        return;
    }
    let summary_bg = crate::ui::style::chat_summary_expanded_bg();
    let first = ranges.partition_point(|range| range.body_end <= scroll);
    for range in &ranges[first..] {
        if range.body_start >= viewport_end {
            break;
        }
        let vis_start = range.body_start.max(scroll);
        let vis_end = range.body_end.min(viewport_end);
        for content_row in vis_start..vis_end {
            if let Some(y) = super::visible_row(content, scroll, content_row) {
                grid.tint_row_bg_if_unset(content.x, y, content.width, summary_bg);
            }
        }
    }
}
