//! 外部 ACP Agent 工具调用卡片：`■ <tool title> · <status>` + 输出树体。
//!
//! 外部 Agent 的工具名、参数与输出都由 ACP 提供，不是 lx 原生工具；这里按主历史
//! 的通用工具卡片规则排版：标题状态、5 列树体、折叠预览与 `… N more lines`，
//! 点击卡片整体展开/收起输出。

use ratatui::layout::Rect;

use crate::app::state::{ExternalToolDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Preview, Section};
use super::{
    Segment, TEXT_SAMPLE_CHARS, card_text_cols, header_with_verb, muted_markdown_lines,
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

/// 标题状态：终态冻结交由 [`header_with_verb`] 按 `call.status` 统一着色与填充，仅运行中附状态词。
fn status_label(call: &ToolCallView, view: &ExternalToolDetailView) -> Option<String> {
    match call.status {
        ToolStatus::Completed
        | ToolStatus::Failed
        | ToolStatus::Interrupted
        | ToolStatus::Cancelled => None,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running => {
            let status = view.status.trim();
            if status.is_empty() || status == "completed" {
                Some(text::tool_status_label(call.status).to_string())
            } else {
                Some(single_line(status, TEXT_SAMPLE_CHARS))
            }
        }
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
        ) {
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
    let segments = header_with_verb(
        call,
        width,
        0,
        true,
        &title_text(view),
        status_label(call, view),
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
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            animating,
            &title_text(view),
            status_label(call, view),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::ToolDetailView;

    fn external_call(
        status: ToolStatus,
        title: &str,
        view_status: &str,
        output: Option<&str>,
    ) -> (ToolCallView, ExternalToolDetailView) {
        let view = ExternalToolDetailView {
            title: title.into(),
            kind: Some("execute".into()),
            status: view_status.into(),
            output: output.map(str::to_string),
        };
        let call = ToolCallView {
            call_id: "ext-call-1".into(),
            name: "exec_command".into(),
            position: 0,
            arguments_json: "{}".into(),
            status,
            summary: None,
            error: None,
            result_json: None,
            detail: Some(Box::new(ToolDetailView::External(view.clone()))),
            model_output: None,
        };
        (call, view)
    }

    fn render(
        call: &ToolCallView,
        view: &ExternalToolDetailView,
        width: u16,
        expanded: bool,
    ) -> (String, Grid) {
        let total = rows_with_group(call, view, width, expanded, false);
        let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
        let mut grid = Grid::new(rect);
        let mut row_index = 0usize;
        draw(
            &mut grid,
            rect,
            0,
            &mut row_index,
            call,
            view,
            0,
            expanded,
            false,
        );
        assert_eq!(row_index, total);
        let mut lines = Vec::new();
        for y in rect.y..rect.bottom() {
            let mut line = String::new();
            for x in rect.x..rect.right() {
                let glyph = grid.cell(x, y);
                if glyph.ch != crate::ui::main_content::lx::grid::CONTINUATION {
                    line.push(glyph.ch);
                }
            }
            lines.push(line);
        }
        (lines.join("\n"), grid)
    }

    #[test]
    fn completed_external_tool_freezes_green_header_despite_view_status() {
        for stale_status in ["failed", "interrupted", "cancelled", "running"] {
            let (call, view) =
                external_call(ToolStatus::Completed, "Run tests", stale_status, None);
            let (rendered, grid) = render(&call, &view, 60, false);
            assert_eq!(rendered.trim_end(), "■ Run tests", "{rendered}");
            assert_eq!(grid.cell(0, 0).style, style::chat_step_mark_done());
            assert_eq!(grid.cell(2, 0).style, style::chat_tool_verb());
        }
    }

    #[test]
    fn settled_error_states_keep_uniform_color_across_mark_title_and_status() {
        let cases = [
            (
                ToolStatus::Failed,
                "failed",
                "■ Run tests · failed",
                style::agent_fail(),
            ),
            (
                ToolStatus::Interrupted,
                "interrupted",
                "■ Run tests · interrupted",
                style::agent_warn(),
            ),
            (
                ToolStatus::Cancelled,
                "canceled",
                "■ Run tests · cancelled",
                style::muted(),
            ),
        ];
        for (status, view_status, expected_header, expected_style) in cases {
            let (call, view) = external_call(status, "Run tests", view_status, Some("exit code 1"));
            let (rendered, grid) = render(&call, &view, 60, false);
            let header = rendered.lines().next().unwrap_or("");
            assert_eq!(header.trim_end(), expected_header, "{rendered}");
            assert_eq!(grid.cell(0, 0).style, expected_style);
            assert_eq!(grid.cell(2, 0).style, expected_style);
            let status_byte = header.find('·').expect("status separator present");
            let status_x =
                u16::try_from(unicode_width::UnicodeWidthStr::width(&header[..status_byte]) + 2)
                    .unwrap_or(0);
            assert_eq!(grid.cell(status_x, 0).style, expected_style);
            assert_eq!(
                grid.cell(2, 1).style.fg,
                style::chat_notice_connector().fg,
                "connector must remain neutral grey"
            );
        }
    }

    #[test]
    fn running_external_tool_uses_uniform_amber_header_and_empty_title_fallback() {
        let (call, view) = external_call(ToolStatus::Running, "   ", "in_progress", None);
        let (rendered, grid) = render(&call, &view, 60, false);
        let first = rendered.lines().next().unwrap_or("");
        assert_eq!(first.trim_end(), "■ External tool · in_progress");
        assert_eq!(grid.cell(0, 0).style, style::chat_step_mark_alive());
        assert_eq!(grid.cell(2, 0).style, style::chat_tool_verb_running());
        let sep_idx = first.find('·').expect("sep");
        let status_x = u16::try_from(unicode_width::UnicodeWidthStr::width(&first[..sep_idx]) + 2)
            .unwrap_or(0);
        assert_eq!(grid.cell(status_x, 0).style, style::chat_step_label_alive());
        let cols = header_cols(&call, &view, 60).expect("header cols");
        assert_eq!(
            cols,
            (
                0,
                u16::try_from(unicode_width::UnicodeWidthStr::width(first.trim_end())).unwrap_or(0)
            )
        );
    }

    #[test]
    fn output_preview_folds_at_three_lines_and_expands() {
        let (call, view) = external_call(
            ToolStatus::Completed,
            "Inspect output",
            "completed",
            Some("line 1\nline 2\nline 3\nline 4\nline 5"),
        );
        assert!(has_more_with_group(&call, &view, 60, false));
        let (collapsed, _) = render(&call, &view, 60, false);
        assert!(collapsed.contains("line 3"), "{collapsed}");
        assert!(!collapsed.contains("line 4"), "{collapsed}");
        assert!(collapsed.contains("… 2 more lines"), "{collapsed}");
        let (expanded, _) = render(&call, &view, 60, true);
        assert!(expanded.contains("line 5"), "{expanded}");
        assert!(!expanded.contains("more lines"), "{expanded}");
    }
}
