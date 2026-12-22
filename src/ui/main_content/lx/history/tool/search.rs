//! `search` 工具卡片：标题 + 摘要节点 + 可复制、可展开的命中行。
//!
//! ```text
//! ■ Search
//!   ├─ "pattern" in src (3 matches)
//!   └─ src/foo.rs:12: matching line
//!      src/bar.rs:7: another line
//!      … 8 more lines
//! ```
//!
//! - 标题保持纯净 `■ Search`（失败/中断/取消由 `header_with_mark` 自动附带状态）；
//! - 首节点统一为 `"pattern" in path (N matches)`（失败/中断时为 `"pattern" in path — <error>` 且不铺命中行）；
//! - 命中行就是普通网格文本，历史区的拖拽选区/Ctrl+C 与命令输出同源；
//! - 合成的行尾 `…[truncated]` 不进入可见行：超长行只由 `line_truncated`
//!   元数据追加一个 `…`，不伪造成正文；
//! - 结果级 `truncated` 在折叠提示行末尾追加 `[truncated]`（`… N more lines [truncated]`）。

use ratatui::layout::Rect;
#[cfg(test)]
use ratatui::style::Style;

use crate::app::state::{SearchDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::file_summary;
use super::tree::{self, Node, Preview, Section};
use super::{
    Segment, TEXT_SAMPLE_CHARS, header_with_verb, output_style, put_segments, single_line,
};

/// 折叠态命中行最多显示的物理行数。
const MATCH_PREVIEW_ROWS: usize = 2;

/// 搜索卡片的全部物理行（标题行除外）。
struct SearchLayout {
    layout: tree::Layout,
}

fn hit_line(hit: &crate::app::state::SearchMatchView, expanded: bool) -> Vec<Segment> {
    let path = single_line(&hit.path, TEXT_SAMPLE_CHARS);
    if hit.line == 0 && hit.text.is_empty() {
        return vec![Segment::new(path, style::agent_step_detail())];
    }
    let raw = single_line(&hit.text, TEXT_SAMPLE_CHARS);
    let body = raw
        .strip_suffix("…[truncated]")
        .or_else(|| raw.strip_suffix("[...truncated]"))
        .or_else(|| raw.strip_suffix(text::agent::INLINE_TRUNCATED))
        .map(str::trim_end)
        .unwrap_or(raw.as_str())
        .to_string();
    let mut spans = vec![
        Segment::new(format!("{path}:{}: ", hit.line), style::agent_step_detail()),
        Segment::new(body, output_style(expanded)),
    ];
    if hit.line_truncated {
        spans.push(Segment::new("…", style::agent_step_detail()));
    }
    spans
}

fn layout(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
) -> SearchLayout {
    layout_with_group(call, view, width, expanded, false, false)
}

fn layout_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> SearchLayout {
    let is_error = matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted);
    let view_matches = if !view.matches.is_empty() {
        Some(view.matches.len())
    } else if call.status == ToolStatus::Completed {
        Some(0)
    } else {
        None
    };
    let primary = file_summary::search_primary_node(call, view_matches);
    let mut sections = vec![Section::fixed(vec![primary])];
    if !is_error {
        let truncated = view.truncated
            || call
                .summary
                .as_deref()
                .is_some_and(|summary| summary.truncated);
        let hits: Vec<Vec<Segment>> = view
            .matches
            .iter()
            .map(|hit| hit_line(hit, expanded))
            .collect();
        if !hits.is_empty() {
            sections.push(
                Section::new(
                    vec![Node::block(hits)],
                    (!expanded).then(|| Preview::head(MATCH_PREVIEW_ROWS)),
                )
                .with_truncated(truncated),
            );
        }
    }
    SearchLayout {
        layout: if in_group {
            tree::layout_in_group_final(&sections, width, 1, last)
        } else {
            tree::layout(&sections, width)
        },
    }
}

/// 卡片行数（含标题行）。
#[cfg(test)]
pub(super) fn rows(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
) -> usize {
    rows_with_group(call, view, width, expanded, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    1 + layout_with_group(call, view, width, expanded, in_group, false)
        .layout
        .rows
        .len()
}

fn search_or_glob_verb(call: &ToolCallView) -> &'static str {
    if call.name == "glob" {
        text::agent::VERB_TOOL_GLOB
    } else {
        text::agent::VERB_TOOL_SEARCH
    }
}

/// 标题行的文字列区间（与 [`draw`] 同文案；帧不影响宽度，固定传 0/true）。
pub(super) fn header_cols(
    call: &ToolCallView,
    _view: &SearchDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, search_or_glob_verb(call), None);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let mut layout = layout_with_group(call, view, width, expanded, in_group, last).layout;
    if in_group {
        // 状态尾巴与 draw_body 同源：不重复附加 `(N matches)`，只对异常项文本着语义色。
        super::tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    layout.row_cols()
}

/// 展开后是否真的多出内容（决定是否登记点击面）。
#[cfg(test)]
pub(super) fn has_more(call: &ToolCallView, view: &SearchDetailView, width: u16) -> bool {
    has_more_with_group(call, view, width, false)
}

pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &SearchDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    layout_with_group(call, view, width, false, in_group, false)
        .layout
        .hidden
        > 0
}

/// 绘制搜索卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SearchDetailView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            animating,
            search_or_glob_verb(call),
            None,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &layout(call, view, rect.width, expanded).layout.rows,
    );
}

/// 合并组内调用体：跳过标题，命中数已在主节点内联展示，不再重复追加尾部状态。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SearchDetailView,
    _loading_frame: usize,
    expanded: bool,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = layout_with_group(call, view, rect.width, expanded, true, last).layout;
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 命中行的样式在网格里读取（测试用）。
#[cfg(test)]
fn row_style(layout: &SearchLayout, needle: &str) -> Option<Style> {
    layout
        .layout
        .rows
        .iter()
        .flat_map(|row| row.segments.iter())
        .find(|segment| segment.text.contains(needle))
        .map(|segment| segment.style)
}

#[cfg(test)]
mod tests;
