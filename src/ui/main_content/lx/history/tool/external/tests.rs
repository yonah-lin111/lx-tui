//! 单元测试；仅测试构建编译。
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
        let (call, view) = external_call(ToolStatus::Completed, "Run tests", stale_status, None);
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
    let status_x =
        u16::try_from(unicode_width::UnicodeWidthStr::width(&first[..sep_idx]) + 2).unwrap_or(0);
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
