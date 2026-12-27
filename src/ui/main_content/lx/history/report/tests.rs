//! 单元测试；仅测试构建编译。
use super::*;

fn report(body: &str) -> SubagentReportView {
    SubagentReportView {
        agent_id: "sub-1".into(),
        nickname: None,
        title: "test title".into(),
        role: crate::chat::agent::AgentRole::Explorer,
        status: "completed".into(),
        files_changed: 2,
        changed_paths: Vec::new(),
        duration_ms: Some(14_200),
        body: body.into(),
        output_truncated: false,
        delivered_at_ms: 1,
    }
}

#[test]
fn zero_width_has_no_rows() {
    assert_eq!(rows(&report("body"), 0, false, 0), 0);
}

#[test]
fn collapsed_preview_is_two_lines_and_shows_remainder() {
    let report = report("line one\nline two\nline three\nline four");
    assert_eq!(
        rows(&report, 60, false, 0),
        6,
        "标题 + 链接 + Report + 2 行 + 剩余行"
    );
    assert!(rows(&report, 60, true, 0) > 6);
    assert!(has_more(&report, 60));
}

#[test]
fn expanded_report_expands_in_fixed_batches() {
    let body = (0..60)
        .map(|index| format!("line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    let report = report(&body);
    assert_eq!(
        hint_row(&report, 60, false, 0),
        None,
        "折叠态没有更多点击面"
    );
    assert_eq!(hint_row(&report, 60, true, 0), Some(27), "首批 24 行");
    assert_eq!(rows(&report, 60, true, 0), 28);
    assert_eq!(hint_row(&report, 60, true, 1), Some(51), "第二批再 24 行");
    assert_eq!(rows(&report, 60, true, 1), 52);
    assert_eq!(hint_row(&report, 60, true, 2), None, "全部展开后提示消失");
    assert_eq!(rows(&report, 60, true, 2), 63);
}

#[test]
fn short_body_has_no_remainder_hint() {
    let report = report("line one");
    assert_eq!(rows(&report, 60, false, 0), 4);
    assert!(!has_more(&report, 60));
}

#[test]
fn empty_body_is_title_and_link_only() {
    assert_eq!(rows(&report(""), 60, false, 0), 2);
}

#[test]
fn summary_uses_the_subagent_title() {
    let line = agent_line(&report("body"));
    assert!(
        line.contains("test title"),
        "汇报头必须带自己的标题：{line}"
    );
    assert!(!line.contains("任务提示词"), "{line}");
}

#[test]
fn nickname_renders_in_the_report_header() {
    let report = SubagentReportView {
        nickname: Some("Curie".into()),
        ..report("body")
    };
    let area = Rect::new(0, 0, 60, 10);
    let mut grid = Grid::new(area);
    let mut row = 0;
    draw(&mut grid, area, &report, 0, &mut row, 0, false, false, 0);
    let header: String = (0..60).map(|x| grid.cell(x, 1).ch).collect();
    assert!(
        header.contains("Curie [explorer] · test title"),
        "汇报头显示昵称与角色：{header}"
    );
}

#[test]
fn renders_as_a_report_card_with_triangle_title() {
    let report = report("line one\nline two\nline three");
    let area = Rect::new(0, 0, 60, 20);
    let mut grid = Grid::new(area);
    let mut row = 0;
    draw(&mut grid, area, &report, 0, &mut row, 0, false, false, 0);
    let text: String = (0..60).map(|x| grid.cell(x, 0).ch).collect();
    assert!(
        text.contains(text::agent::VERB_TOOL_SUBAGENT_REPORT),
        "{text}"
    );
    assert!(
        text.contains(text::agent::STEP_MARK_TRIANGLE_FILLED),
        "{text}"
    );
    assert!(
        !text.contains(text::agent::STEP_MARK_FILLED),
        "汇报块不再使用工具方块：{text}"
    );
    let detail: String = (0..60).map(|x| grid.cell(x, 1).ch).collect();
    assert!(detail.contains("explorer · test title"), "{detail}");
    // `Report:` 标签保持 `style::muted()`，Markdown 正文采用 Crisp Slate 冷岩板灰叠加 `DIM`（均不升为亮白默认前景）。
    let muted_body = style::md_read_body().patch(style::muted());
    assert_eq!(grid.cell(5, 2).style, style::muted());
    assert_eq!(grid.cell(5, 3).style, muted_body);
    let mut expanded_grid = Grid::new(area);
    let mut expanded_row = 0;
    draw(
        &mut expanded_grid,
        area,
        &report,
        0,
        &mut expanded_row,
        0,
        false,
        true,
        0,
    );
    assert_eq!(expanded_grid.cell(5, 2).style, style::muted());
    assert_eq!(expanded_grid.cell(5, 3).style, muted_body);
    // 极窄宽度（<= 5 列）让出缩进，正文仍写进网格且行数与 measure 一致。
    let narrow_area = Rect::new(0, 0, 4, 20);
    let mut narrow_grid = Grid::new(narrow_area);
    let mut narrow_row = 0;
    draw(
        &mut narrow_grid,
        narrow_area,
        &report,
        0,
        &mut narrow_row,
        0,
        false,
        false,
        0,
    );
    assert_eq!(narrow_row, rows(&report, 4, false, 0));
    let narrow_body: String = (0..4).map(|x| narrow_grid.cell(x, 3).ch).collect();
    assert!(
        !narrow_body.trim().is_empty(),
        "极窄宽度正文可见：{narrow_body:?}"
    );
}

#[test]
fn report_body_preserves_muted_markdown_syntax_styles_when_expanded() {
    let report = report("plain `inline_code` tail");
    let area = Rect::new(0, 0, 60, 10);
    let mut grid = Grid::new(area);
    let mut row = 0;
    draw(&mut grid, area, &report, 0, &mut row, 0, false, true, 0);
    assert_eq!(row, rows(&report, 60, true, 0));
    // 第 3 行（y=3）是正文首行：`plain inline_code tail`（反引号被折叠，保留压暗行内代码色）。
    let line_text: String = (5..40).map(|x| grid.cell(x, 3).ch).collect();
    assert!(
        line_text.starts_with("plain inline_code tail"),
        "{line_text}"
    );
    assert_eq!(
        grid.cell(5, 3).style,
        style::md_read_body().patch(style::muted()),
        "普通文本段为 Crisp Slate 冷岩板灰叠加 dim"
    );
    assert_eq!(
        grid.cell(5 + 6, 3).style,
        style::md_read_inline_code().patch(style::muted()),
        "行内代码保留语法色并叠加 dim"
    );
}

#[test]
fn shell_report_renders_shell_verb_and_command_line() {
    let report = SubagentReportView::shell_report(
        42,
        "cargo test (exit 0)".into(),
        "completed".into(),
        Some(1200),
        "test result: ok.".into(),
        1,
    );
    let header: String = header_segments(&report, 60)
        .into_iter()
        .map(|seg| seg.text)
        .collect();
    assert!(
        header.contains(text::agent::VERB_TOOL_SHELL_REPORT),
        "{header}"
    );
    assert!(
        !header.contains(text::agent::REPORT_OUTPUT_TRUNCATED),
        "{header}"
    );
    assert_eq!(agent_line(&report), "shell · cargo test (exit 0)");

    // 截断标志为 true 时，标题行展示英文短标识 Output truncated，且不改变行数。
    let truncated = report.clone().with_output_truncated(true);
    assert_eq!(rows(&truncated, 80, false, 0), rows(&report, 80, false, 0));
    let trunc_header: String = header_segments(&truncated, 80)
        .into_iter()
        .map(|seg| seg.text)
        .collect();
    assert!(
        trunc_header.contains(text::agent::REPORT_OUTPUT_TRUNCATED),
        "{trunc_header}"
    );

    // 命令非零退出时，`▲ Shell report` 保持工具绿，右侧以红色 `command failed` 标识注明。
    let failed_shell = SubagentReportView::shell_report(
        43,
        "cargo test (exit 101)".into(),
        "failed".into(),
        Some(1500),
        "test result: FAILED.".into(),
        2,
    );
    let segs = header_segments(&failed_shell, 80);
    assert_eq!(
        segs[0].style,
        style::chat_tool_verb(),
        "三角标记应保持工具绿"
    );
    assert_eq!(
        segs[1].style,
        style::chat_tool_verb(),
        "Shell report 动词应保持工具绿"
    );
    assert!(
        segs.iter()
            .any(|seg| seg.text == text::agent::REPORT_SHELL_COMMAND_FAILED
                && seg.style == style::agent_fail()),
        "命令失败应在右侧以红色 command failed 标识注明：{segs:?}"
    );

    // P2-4: `timed_out` 与 `cancelled` 保留细分徽标，不误标为 `command failed`。
    let timed_out_shell = SubagentReportView::shell_report(
        44,
        "cargo test".into(),
        "timed_out".into(),
        Some(120_000),
        "partial".into(),
        3,
    );
    let to_segs = header_segments(&timed_out_shell, 80);
    assert_eq!(to_segs[1].style, style::chat_tool_verb());
    assert!(
        to_segs
            .iter()
            .any(|seg| seg.text == text::agent::REPORT_SHELL_TIMED_OUT
                && seg.style == style::agent_fail()),
        "timed_out 应展示红色 timed out 徽标：{to_segs:?}"
    );

    let cancelled_shell = SubagentReportView::shell_report(
        45,
        "cargo test".into(),
        "cancelled".into(),
        Some(2000),
        "".into(),
        4,
    );
    let cancel_segs = header_segments(&cancelled_shell, 80);
    assert_eq!(cancel_segs[1].style, style::chat_tool_verb());
    assert!(
        cancel_segs
            .iter()
            .any(|seg| seg.text == "cancelled" && seg.style == style::agent_warn()),
        "cancelled 应展示黄色 cancelled 徽标：{cancel_segs:?}"
    );
}
