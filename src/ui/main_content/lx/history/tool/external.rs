//! 外部 ACP Agent 工具调用卡片：`■ <tool title> · <status>` + 输出树体。
//!
//! 外部 Agent 的工具名、参数与输出都由 ACP 提供，不是 lx 原生工具；这里按主历史
//! 的通用工具卡片规则排版：标题状态、5 列树体、折叠预览与 `… N more lines`，
//! 点击卡片整体展开/收起输出。

use ratatui::layout::Rect;

use crate::app::state::{ExternalToolDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, StepMark, visible_row};
use super::tree::{self, Node, Preview, Section};
use super::{
    Segment, TEXT_SAMPLE_CHARS, card_text_cols, header_with_mark, muted_markdown_lines,
    put_segments, single_line, title_rows,
};

/// 折叠态输出预览行数。
const OUTPUT_PREVIEW_ROWS: usize = 3;

fn title_text(view: &ExternalToolDetailView) -> String {
    let title = single_line(&view.title, TEXT_SAMPLE_CHARS);
    if title.trim().is_empty() {
        text::VERB_EXTERNAL_TOOL.to_string()
    } else {
        title
    }
}

fn status_label(view: &ExternalToolDetailView) -> Option<String> {
    let status = view.status.trim();
    if status.is_empty() || status == "completed" {
        return None;
    }
    Some(single_line(status, TEXT_SAMPLE_CHARS))
}

fn mark(call: &ToolCallView, view: &ExternalToolDetailView, loading_frame: usize) -> StepMark {
    if matches!(
        call.status,
        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled
    ) {
        return super::mark_of(call.status, loading_frame);
    }
    match view.status.trim() {
        "running" | "pending" | "in_progress" => StepMark::Running,
        "failed" => StepMark::Failed,
        "cancelled" | "canceled" => StepMark::Cancelled,
        "interrupted" => StepMark::Interrupted,
        _ if matches!(
            call.status,
            ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
        ) =>
        {
            StepMark::Running
        }
        _ => StepMark::Done,
    }
}

fn body_section(
    view: &ExternalToolDetailView,
    call: &ToolCallView,
    width: u16,
    expanded: bool,
) -> Section {
    let cols = tree::content_width(width);
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX).max(1);
    let output = view.output.as_deref().unwrap_or("").trim_end();
    let mut lines = if output.is_empty() {
        let label = if matches!(
            call.status,
            ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
        ) || matches!(view.status.trim(), "running" | "pending" | "in_progress")
        {
            text::tool_status_label(call.status)
        } else {
            ""
        };
        if label.is_empty() {
            Vec::new()
        } else {
            vec![vec![Segment::new(label, style::muted())]]
        }
    } else {
        muted_markdown_lines(output, body_width)
    };
    if lines.is_empty() {
        return Section::fixed(Vec::new());
    }
    let preview = (!expanded).then(|| Preview::head(OUTPUT_PREVIEW_ROWS));
    Section::new(vec![Node::block(std::mem::take(&mut lines))], preview)
}

fn layout(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> tree::Layout {
    let sections = vec![body_section(view, call, width, expanded)];
    if in_group {
        tree::layout_in_group_final(&sections, width, 1, last)
    } else {
        tree::layout(&sections, width)
    }
}

/// 卡片占用总行数（标题 + 树体）。
pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    title_rows()
        + layout(call, view, width, expanded, in_group, false)
            .rows
            .len()
}

/// 标题行的文字列区间（与绘制同源）。
pub(super) fn header_cols(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = header_with_mark(
        call,
        width,
        0,
        true,
        &title_text(view),
        status_label(view),
        mark(call, view, 0),
    );
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    layout(call, view, width, expanded, in_group, last).row_cols()
}

/// 展开后是否真的多出内容。
pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    width > 0 && layout(call, view, width, false, in_group, false).hidden > 0
}

/// 卡片的文字点击列（用于整卡折叠面）。
pub(super) fn card_cols(
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
    step_rows: usize,
) -> super::CardCols {
    card_text_cols(
        header_cols(call, view, width),
        body_cols(call, view, width, expanded, in_group, last),
        step_rows,
    )
}

/// 绘制外部工具卡片；推进行数必须与 [`rows_with_group`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_mark(
            call,
            rect.width,
            loading_frame,
            animating,
            &single_line(&view.title, TEXT_SAMPLE_CHARS),
            status_label(view),
            mark(call, view, loading_frame),
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let layout = layout(call, view, rect.width, expanded, false, false);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 合并组内调用体：只画树体，不画标题行。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &ExternalToolDetailView,
    _loading_frame: usize,
    expanded: bool,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = layout(call, view, rect.width, expanded, true, last);
    tree::apply_group_connector(&mut layout.rows, last);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}
