//! `web_search` 工具卡片：`■ Web search` + `"query" (exa, 840ms)` + 压暗结果树体。
//!
//! - 标题保持纯净 `■ Web search`（失败/中断/取消由 `header_with_mark` 自动附带状态）；
//! - `├─` 块是本次检索的查询词（首条括号内含非默认参数、引擎、耗时或 `searching...`），
//!   `└─` 块是压暗 Markdown 结果正文；两块各自折叠、各自登记点击面；
//! - 失败/中断且无结果时，直接渲染单行 `"query" — <error>`，不另起错误块；
//! - 合并组与单体共用同一查询行格式，不在末尾重复追加状态尾巴。

use ratatui::layout::Rect;

use crate::app::state::lx::chat::tool_view::MAX_RESULT_LINE_CHARS;
use crate::app::state::{ToolCallView, ToolStatus, WebSearchDetailView};
use crate::chat::tools::web_search::MAX_QUERY_CHARS;
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Preview, Section};
use super::{
    Folds, Segment, TEXT_SAMPLE_CHARS, file_summary, header_with_verb, muted_markdown_lines,
    put_segments, single_line,
};

const BLOCK_PREVIEW_ROWS: usize = 3;

pub(super) struct WebSearchLayout {
    layout: tree::Layout,
    /// 查询块（Body）的物理行数（含标题行时为 offset 0 的区域）。
    pub(super) queries_rows: usize,
    /// 结果块（Output）的物理行数。
    pub(super) result_rows: usize,
    /// 查询块逐行文字列区间（只含查询行）。
    pub(super) queries_cols: Vec<Option<(u16, u16)>>,
    /// 结果块逐行文字列区间（只含结果行，不含续页/截断提示行）。
    pub(super) result_cols: Vec<Option<(u16, u16)>>,
    /// 相对结果块首行的 `… N more lines` 续页提示行位置与文字列区间。
    pub(super) result_more_row: Option<(usize, (u16, u16))>,
    pub(super) queries_expandable: bool,
    pub(super) result_expandable: bool,
}

/// 首条查询行括号内的元信息（非默认参数 / 搜索引擎 / 耗时 / `searching...`）。
fn inline_query_meta(call: &ToolCallView, view: &WebSearchDetailView) -> Option<String> {
    let mut parts = Vec::new();
    if !view.search_type_is_default() {
        parts.push(view.search_type.clone());
    }
    if !view.num_results_is_default() {
        parts.push(text::agent::results_count_label(view.num_results));
    }
    match call.status {
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running => {
            parts.push("searching...".to_string());
        }
        ToolStatus::Cancelled => {
            parts.push(text::tool_status_label(ToolStatus::Cancelled).to_string());
        }
        ToolStatus::Completed => {
            if let Some(provider) = view
                .provider
                .as_deref()
                .filter(|provider| !provider.is_empty())
            {
                parts.push(provider.to_string());
            }
            if let Some(duration_ms) = view.duration_ms {
                parts.push(text::agent::duration_label(duration_ms));
            }
        }
        ToolStatus::Failed | ToolStatus::Interrupted => {}
    }
    (!parts.is_empty()).then(|| format!(" ({})", parts.join(", ")))
}

fn queries_section(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    expanded: bool,
) -> Option<Section> {
    let error_on_query = if view.result.is_empty()
        && matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted)
    {
        call.error
            .as_deref()
            .map(|err| single_line(err, TEXT_SAMPLE_CHARS))
            .filter(|err| !err.is_empty())
    } else {
        None
    };

    if view.queries.is_empty() {
        let err = error_on_query?;
        let body_width = tree::content_width(width);
        return Some(Section::fixed(vec![Node::text(
            super::super::truncate_with_ellipsis(&err, body_width),
            style::md_read_body(),
        )]));
    }

    if let Some(err) = error_on_query {
        let body_width = tree::content_width(width);
        let query_text = format!("\"{}\"", single_line(&view.queries[0], MAX_QUERY_CHARS));
        let node = file_summary::target_error_node(&query_text, &err, body_width, false);
        return Some(Section::fixed(vec![node]));
    }

    let meta = inline_query_meta(call, view);
    let lines: Vec<Vec<Segment>> = view
        .queries
        .iter()
        .enumerate()
        .map(|(index, query)| {
            let mut segments = vec![Segment::new(
                format!("\"{}\"", single_line(query, MAX_QUERY_CHARS)),
                style::chat_tool_param(),
            )];
            if index == 0
                && let Some(meta) = meta.as_deref()
            {
                segments.push(Segment::new(meta.to_string(), style::agent_step_detail()));
            }
            segments
        })
        .collect();
    Some(Section::new(
        vec![Node::block(lines)],
        (!expanded).then(|| Preview::head(BLOCK_PREVIEW_ROWS)),
    ))
}

/// 结果单行净化：控制字符转空格（`markdown_render` 不接受裸控制字符），超长截断补 `…`，
/// 并剥离行尾合成的 `…[truncated]` / `[...truncated]` / `[truncated]`（保留行尾截断省略号 `…`，
/// `[truncated]` 标签只显示在 `more lines` 行）。
fn sanitize_result_line(line: &str) -> String {
    let (cleaned, had_ellipsis) = if let Some(prefix) = line
        .strip_suffix("…[truncated]")
        .or_else(|| line.strip_suffix("[...truncated]"))
    {
        (prefix, !prefix.is_empty())
    } else if let Some(prefix) = line.strip_suffix(text::agent::INLINE_TRUNCATED) {
        (prefix, prefix.ends_with('…'))
    } else {
        (line, false)
    };
    let mut text = String::with_capacity(cleaned.len().min(MAX_RESULT_LINE_CHARS + 4));
    let mut clipped = false;
    for (count, ch) in cleaned.chars().enumerate() {
        if count == MAX_RESULT_LINE_CHARS {
            text.push('…');
            clipped = true;
            break;
        }
        text.push(if ch.is_control() { ' ' } else { ch });
    }
    let trimmed = text.trim_end();
    if had_ellipsis && !clipped && !trimmed.is_empty() && !trimmed.ends_with('…') {
        format!("{trimmed}…")
    } else {
        trimmed.to_string()
    }
}

fn result_section(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    expanded: bool,
    nested: bool,
) -> Option<Section> {
    if view.result.is_empty() {
        return None;
    }
    let cols = if nested {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX);
    let raw_source = view
        .result
        .iter()
        .filter(|line| {
            !matches!(
                line.trim(),
                "…[truncated]" | "[...truncated]" | "[truncated]"
            )
        })
        .map(|line| sanitize_result_line(line))
        .collect::<Vec<_>>()
        .join("\n");
    let lines = muted_markdown_lines(&raw_source, body_width);
    if lines.is_empty() {
        return None;
    }
    let can_paginate = call.result_json.is_some();
    let omitted = if can_paginate { view.result_more } else { 0 };
    let truncated = view.truncated || (!can_paginate && view.result_more > 0);
    Some(
        Section::new(
            vec![Node::block(lines)],
            (!expanded).then(|| Preview::head(BLOCK_PREVIEW_ROWS)),
        )
        .with_omitted(omitted)
        .with_truncated(truncated)
        .with_paginate_more(true),
    )
}

#[cfg(test)]
pub(super) fn layout(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    folds: Folds,
) -> WebSearchLayout {
    layout_with_group(call, view, width, folds, false, false)
}

pub(super) fn layout_with_group(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
    last: bool,
) -> WebSearchLayout {
    let folded_queries = queries_section(call, view, width, false);
    let nested_result = in_group && folded_queries.is_some();
    let folded_result = result_section(call, view, width, false, nested_result);
    let queries_expandable = folded_queries.as_ref().is_some_and(|section| {
        let l = if nested_result && folded_result.is_some() {
            tree::layout_in_group(std::slice::from_ref(section), width, 1)
        } else {
            tree::layout(std::slice::from_ref(section), width)
        };
        l.hidden > 0
    });
    let result_expandable = folded_result.as_ref().is_some_and(|section| {
        let l = if nested_result {
            tree::layout_in_group(std::slice::from_ref(section), width, 0)
        } else {
            tree::layout(std::slice::from_ref(section), width)
        };
        l.hidden > 0
    });
    let mut queries = queries_section(call, view, width, folds.body);
    let result = result_section(call, view, width, folds.output, nested_result);
    if in_group && queries.is_none() && result.is_none() {
        queries = Some(Section::fixed(vec![Node::text(
            text::tool_status_label(call.status),
            style::agent_step_detail(),
        )]));
    }
    let has_queries = queries.is_some();
    let sections: Vec<Section> = queries.into_iter().chain(result).collect();
    let mut layout = if in_group {
        tree::layout_in_group_final(&sections, width, 1, last)
    } else {
        tree::layout(&sections, width)
    };
    if in_group {
        // 状态与耗时已内联在查询行内，传 `None` 避免重复追加。
        tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    let all_cols = layout.row_cols();
    let mut queries_rows = 0usize;
    let mut queries_cols = Vec::new();
    let mut result_rows = 0usize;
    let mut result_cols = Vec::new();
    let mut result_more_row = None;
    for (row, cols) in layout.rows.iter().zip(all_cols) {
        if has_queries && row.node_index() == Some(0) {
            queries_rows += 1;
            queries_cols.push(cols);
        } else {
            let local_idx = result_rows;
            result_rows += 1;
            match row.hint() {
                tree::RowHint::MoreResult => {
                    result_cols.push(None);
                    if let Some(c) = cols {
                        result_more_row = Some((local_idx, c));
                    }
                }
                tree::RowHint::Truncated => {
                    result_cols.push(None);
                }
                tree::RowHint::None | tree::RowHint::TogglePreview => {
                    result_cols.push(cols);
                }
            }
        }
    }
    WebSearchLayout {
        layout,
        queries_rows,
        result_rows,
        queries_cols,
        result_cols,
        result_more_row,
        queries_expandable,
        result_expandable,
    }
}

/// 标题行的文字列区间（与 [`draw`] 同文案；帧不影响宽度，固定传 0/true）。
pub(super) fn header_cols(
    call: &ToolCallView,
    _view: &WebSearchDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = header_with_verb(
        call,
        width,
        0,
        true,
        text::agent::VERB_TOOL_WEB_SEARCH,
        None,
    );
    super::super::text_cols::segment_cols(&segments)
}

/// 卡片行数（含标题行）。
#[cfg(test)]
pub(super) fn rows(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    folds: Folds,
) -> usize {
    rows_with_group(call, view, width, folds, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    1 + layout_with_group(call, view, width, folds, in_group, false)
        .layout
        .rows
        .len()
}

/// 展开后是否真的多出内容（查询块或结果块任一即可）。
#[cfg(test)]
pub(super) fn has_more(call: &ToolCallView, view: &WebSearchDetailView, width: u16) -> bool {
    if width == 0 {
        return false;
    }
    let layout = layout(call, view, width, Folds::default());
    layout.queries_expandable || layout.result_expandable
}

/// 绘制联网搜索卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &WebSearchDetailView,
    loading_frame: usize,
    folds: Folds,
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
            text::agent::VERB_TOOL_WEB_SEARCH,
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
        &layout_with_group(call, view, rect.width, folds, false, false)
            .layout
            .rows,
    );
}

/// 合并组内调用体：跳过标题，查询行已包含引擎与耗时，不再重复附加状态尾巴。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &WebSearchDetailView,
    _loading_frame: usize,
    folds: Folds,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let layout = layout_with_group(call, view, rect.width, folds, true, last).layout;
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
