//! MCP 工具卡片：`■ MCP` + `server / tool (240ms, 1 image)`，支持点击展开参数与结果。
//!
//! - 标题保持纯净 `■ MCP`（失败/中断/取消由 `header_with_mark` 自动附带状态）；
//! - 折叠态单体与合并组统一为单行 `server / tool (240ms)`（失败为 `server / tool — <error>`，
//!   取消为 `server / tool (cancelled)`）；合并组默认单行紧排、智能 `│` 省略空竖线；
//! - 点击卡片展开后，在下方追加 `args: ...` 与压暗 Markdown 结果正文（合并组内缩进为二级子树）。

use ratatui::layout::Rect;

use crate::app::state::{McpDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    Folds, Segment, TEXT_SAMPLE_CHARS, header_with_verb, muted_markdown_lines, put_segments,
    sample_markdown_source, segments_cols, single_line,
};

/// MCP 卡片的排版结果。
pub(super) struct McpLayout {
    layout: tree::Layout,
}

fn images_count_label(images: usize) -> String {
    if images == 1 {
        "1 image".to_string()
    } else {
        format!("{images} images")
    }
}

/// 单行身份节点（单体与合并组同形）：
/// - 正常：`server / tool (240ms, 1 image)`
/// - 失败/中断：`server / tool — <single-line error>`
/// - 取消：`server / tool (cancelled)`
fn identity_node(call: &ToolCallView, view: &McpDetailView, width: u16) -> Node {
    let server = single_line(&view.server, TEXT_SAMPLE_CHARS);
    let tool = single_line(&view.tool, TEXT_SAMPLE_CHARS);
    let mut spans = vec![
        Segment::new(server, style::chat_tool_param()),
        Segment::new(" / ", style::agent_step_detail()),
        Segment::new(tool, style::md_read_body()),
    ];

    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        let error = call
            .error
            .as_deref()
            .map(|reason| single_line(reason, TEXT_SAMPLE_CHARS))
            .filter(|reason| !reason.is_empty());
        if let Some(err) = error {
            let body_width = tree::content_width(width);
            let id_cols = segments_cols(&spans);
            let err_text = if body_width > id_cols.saturating_add(4) {
                super::super::truncate_with_ellipsis(
                    &err,
                    body_width.saturating_sub(id_cols.saturating_add(3)),
                )
            } else {
                err
            };
            spans.push(Segment::new(" — ", style::agent_step_detail()));
            spans.push(Segment::new(err_text, style::md_read_body()));
        }
        return Node::new(spans);
    }

    if call.status == ToolStatus::Cancelled {
        spans.push(Segment::new(
            format!(" ({})", text::tool_status_label(ToolStatus::Cancelled)),
            style::agent_step_detail(),
        ));
        return Node::new(spans);
    }

    let mut meta = Vec::new();
    if let Some(duration) = view.duration_ms {
        meta.push(text::agent::duration_label(duration));
    }
    let images = view.images.len().saturating_add(view.images_omitted);
    if images > 0 {
        meta.push(images_count_label(images));
    }
    if !meta.is_empty() {
        spans.push(Segment::new(
            format!(" ({})", meta.join(", ")),
            style::agent_step_detail(),
        ));
    }
    Node::new(spans)
}

fn args_section(view: &McpDetailView) -> Option<Section> {
    let joined = view
        .arguments
        .iter()
        .map(|line| single_line(line, TEXT_SAMPLE_CHARS))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let args_text = if !joined.is_empty() {
        joined
    } else {
        view.summary
            .as_deref()
            .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
            .filter(|s| !s.is_empty())?
    };
    let mut spans = vec![
        Segment::new("args: ", style::agent_step_detail()),
        Segment::new(args_text, style::muted()),
    ];
    if view.arguments_more > 0 {
        spans.push(Segment::new(
            format!(" … {} more", view.arguments_more),
            style::fold_hint(),
        ));
    }
    Some(Section::fixed(vec![Node::new(spans)]))
}

fn result_section(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    in_group: bool,
) -> Option<Section> {
    let can_paginate = call.result_json.is_some();
    let omitted = if can_paginate { view.result_more } else { 0 };
    let truncated = view.result_truncated || (!can_paginate && view.result_more > 0);
    if view.result.is_empty() {
        if truncated {
            return Some(Section::fixed(vec![Node::new(vec![Segment::new(
                "[truncated]",
                style::muted(),
            )])]));
        }
        return None;
    }
    let cols = if in_group {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX);
    let raw_source = sample_markdown_source(&view.result.join("\n"));
    let lines = muted_markdown_lines(&raw_source, body_width);
    if lines.is_empty() {
        if truncated {
            return Some(Section::fixed(vec![Node::new(vec![Segment::new(
                "[truncated]",
                style::muted(),
            )])]));
        }
        return None;
    }
    Some(
        Section::fixed(vec![Node::block(lines)])
            .with_omitted(omitted)
            .with_truncated(truncated)
            .with_paginate_more(true),
    )
}

fn expanded_child_sections(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    in_group: bool,
) -> Vec<Section> {
    let mut children = Vec::with_capacity(2);
    if let Some(args) = args_section(view) {
        children.push(args);
    }
    if let Some(result) = result_section(call, view, width, in_group) {
        children.push(result);
    }
    children
}

pub(super) fn layout_with_group(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
    last: bool,
) -> McpLayout {
    let mut sections = Vec::with_capacity(3);
    sections.push(Section::fixed(vec![identity_node(call, view, width)]));
    if folds.body {
        sections.extend(expanded_child_sections(call, view, width, in_group));
    }
    McpLayout {
        layout: if in_group {
            tree::layout_in_group_final(&sections, width, 1, last)
        } else {
            tree::layout(&sections, width)
        },
    }
}

/// 卡片行数（含标题行）。
#[cfg(test)]
pub(super) fn rows(call: &ToolCallView, view: &McpDetailView, width: u16, folds: Folds) -> usize {
    rows_with_group(call, view, width, folds, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &McpDetailView,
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

/// 展开后是否真的多出可显示内容（存在非空参数或结果正文）。
pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    !expanded_child_sections(call, view, width, in_group).is_empty()
}

/// 标题行的文字列区间（与 [`draw`] 同文案）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, text::agent::VERB_MCP, None);
    super::super::text_cols::segment_cols(&segments)
}

/// MCP 正文区域的点击几何：区分普通折叠正文与结果续页提示行。
pub(super) struct BodyGeometry {
    pub(super) toggle_cols: Vec<Option<(u16, u16)>>,
    /// 相对树体首行（不含标题行）的 `… N more lines` 续页提示行位置与文字列区间。
    pub(super) more_row: Option<(usize, (u16, u16))>,
}

/// 正文逐行文字列区间与续页提示行（不含标题行）。
pub(super) fn body_geometry(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> BodyGeometry {
    let mut layout = layout_with_group(
        call,
        view,
        width,
        Folds {
            body: expanded,
            output: false,
        },
        in_group,
        last,
    )
    .layout;
    if in_group {
        tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    let all_cols = layout.row_cols();
    let args_more_suffix =
        (view.arguments_more > 0).then(|| format!(" … {} more", view.arguments_more));
    let mut toggle_cols = Vec::with_capacity(all_cols.len());
    let mut more_row = None;
    for (idx, (row, cols)) in layout.rows.iter().zip(all_cols).enumerate() {
        match row.hint() {
            tree::RowHint::MoreResult => {
                toggle_cols.push(None);
                if let Some(c) = cols {
                    more_row = Some((idx, c));
                }
            }
            tree::RowHint::Truncated => {
                toggle_cols.push(None);
            }
            tree::RowHint::None | tree::RowHint::TogglePreview => {
                let adjusted = if let (Some((c0, c1)), Some(suffix)) = (cols, &args_more_suffix) {
                    if row.segments.last().is_some_and(|s| s.text == *suffix) {
                        let suffix_w =
                            u16::try_from(unicode_width::UnicodeWidthStr::width(suffix.as_str()))
                                .unwrap_or(0);
                        let trimmed_end = c1.saturating_sub(suffix_w);
                        (trimmed_end > c0).then_some((c0, trimmed_end))
                    } else {
                        Some((c0, c1))
                    }
                } else {
                    cols
                };
                toggle_cols.push(adjusted);
            }
        }
    }
    BodyGeometry {
        toggle_cols,
        more_row,
    }
}

/// 绘制 MCP 卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &McpDetailView,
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
            text::agent::VERB_MCP,
            None,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let layout = layout_with_group(call, view, rect.width, folds, false, false).layout;
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 合并组内调用体：跳过标题，默认单行 `server / tool (...)`，展开后嵌套参数与结果。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &McpDetailView,
    _loading_frame: usize,
    folds: Folds,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = layout_with_group(call, view, rect.width, folds, true, last).layout;
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
