use super::*;
use crate::app::state::{
    CardSection, McpDetailView, McpImageView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::ui::main_content::lx::history::paint::GroupSlot;
use crate::ui::text;

fn view() -> McpDetailView {
    McpDetailView {
        server: "github".into(),
        tool: "create_issue".into(),
        summary: Some("Fix login crash on iOS".into()),
        arguments: vec![
            "{".into(),
            r#"  "title": "Fix login crash on iOS""#.into(),
            "}".into(),
        ],
        arguments_more: 0,
        result: vec!["created `#42`".into()],
        result_more: 0,
        result_truncated: false,
        images: vec![McpImageView {
            path: "/tmp/tool.png".into(),
            mime: "image/png".into(),
            width: 10,
            height: 20,
        }],
        images_omitted: 0,
        duration_ms: Some(1200),
    }
}

fn call(status: ToolStatus, error: Option<&str>) -> ToolCallView {
    ToolCallView {
        call_id: "call-mcp".into(),
        name: "mcp__github__create_issue".into(),
        position: 0,
        arguments_json: r#"{"title":"Fix login crash on iOS","body":"details"}"#.into(),
        status,
        summary: None,
        error: error.map(str::to_string),
        result_json: None,
        detail: None,
        model_output: None,
    }
}

fn render_with(call: &ToolCallView, view: &McpDetailView, width: u16, folds: Folds) -> String {
    let total = rows(call, view, width, folds);
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, view, 0, folds, false);
    assert_eq!(row, total, "绘制行数必须与 rows 一致");
    text_of(&grid, width, total)
}

fn render_body(
    call: &ToolCallView,
    view: &McpDetailView,
    width: u16,
    folds: Folds,
    last: bool,
) -> String {
    let total = layout_with_group(call, view, width, folds, true, last)
        .layout
        .rows
        .len();
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw_body(
        &mut grid, rect, 0, &mut row, call, view, 0, folds, false, last,
    );
    assert_eq!(row, total, "调用体绘制行数必须与排版一致");
    text_of(&grid, width, total)
}

fn text_of(grid: &Grid, width: u16, rows: usize) -> String {
    let mut text = String::new();
    for y in 0..rows {
        for x in 0..width {
            text.push(grid.cell(x, y as u16).ch);
        }
        text.push('\n');
    }
    text
}

#[test]
fn single_card_collapsed_shows_clean_header_and_one_line_identity() {
    let call = call(ToolStatus::Completed, None);
    let view = view();
    let text = render_with(&call, &view, 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(rows(&call, &view, 100, Folds::default()), 2);
    assert_eq!(lines[0].trim_end(), "■ MCP", "标题保持纯净：{lines:?}");
    assert_eq!(
        lines[1].trim_end(),
        "  └─ github / create_issue (1.2s, 1 image)",
        "折叠态只显示单行身份：{lines:?}"
    );
    assert!(
        !text.contains("Fix login crash on iOS") && !text.contains("created"),
        "折叠态不得显示参数或结果：{text}"
    );
    assert!(!text.contains("[image"), "不得渲染图片元数据行：{text}");
}

#[test]
fn identity_line_uses_param_normal_and_muted_styles() {
    let layout = layout_with_group(
        &call(ToolStatus::Completed, None),
        &view(),
        100,
        Folds::default(),
        false,
        false,
    );
    let row = &layout.layout.rows[0];
    let server = row
        .segments
        .iter()
        .find(|segment| segment.text == "github")
        .expect("server 段");
    assert_eq!(server.style, style::chat_tool_param());
    let slash = row
        .segments
        .iter()
        .find(|segment| segment.text == " / ")
        .expect("分隔段");
    assert_eq!(slash.style, style::agent_step_detail());
    let tool = row
        .segments
        .iter()
        .find(|segment| segment.text == "create_issue")
        .expect("tool 段");
    assert_eq!(tool.style, style::md_read_body());
    let meta = row
        .segments
        .iter()
        .find(|segment| segment.text == " (1.2s, 1 image)")
        .expect("元信息段");
    assert_eq!(meta.style, style::agent_step_detail());
}

#[test]
fn failed_card_shows_inline_error_without_duration() {
    let call = call(ToolStatus::Failed, Some("mcp tool timed out after 30s"));
    let text = render_with(&call, &view(), 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].trim_end(), "■ MCP · failed");
    assert_eq!(
        lines[1].trim_end(),
        "  └─ github / create_issue — mcp tool timed out after 30s"
    );
    assert!(!text.contains("1.2s"), "失败卡片不显示耗时状态：{text}");
}

#[test]
fn interrupted_card_shows_inline_error_and_yellow_header() {
    let call = call(ToolStatus::Interrupted, Some("cancelled by user"));
    let text = render_with(&call, &view(), 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].trim_end(), "■ MCP · interrupted");
    assert_eq!(
        lines[1].trim_end(),
        "  └─ github / create_issue — cancelled by user"
    );
    assert!(!text.contains("1.2s"), "中断卡片不显示耗时状态：{text}");
}

#[test]
fn interrupted_single_card_keeps_default_connector_color() {
    let call = call(ToolStatus::Interrupted, Some("cancelled by user"));
    let view = view();
    let total = rows(&call, &view, 80, Folds::default());
    let rect = Rect::new(0, 0, 80, u16::try_from(total).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(
        &mut grid,
        rect,
        0,
        &mut row,
        &call,
        &view,
        0,
        Folds::default(),
        false,
    );
    assert_eq!(
        grid.cell(0, 0).style.fg,
        style::agent_warn().fg,
        "中断单体标题方块应标黄"
    );
    assert_eq!(
        grid.cell(2, 0).style.fg,
        style::agent_warn().fg,
        "中断单体标题动词应标黄"
    );
    assert_eq!(
        grid.cell(2, 1).style.fg,
        style::chat_notice_connector().fg,
        "中断单体连接符必须保持默认灰"
    );
}

#[test]
fn cancelled_card_shows_cancelled_suffix_without_duration() {
    let call = call(ToolStatus::Cancelled, None);
    let text = render_with(&call, &view(), 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ MCP · cancelled");
    assert_eq!(
        lines[1].trim_end(),
        "  └─ github / create_issue (cancelled)"
    );
    assert!(!text.contains("1.2s"), "取消卡片不显示耗时状态：{text}");
}

#[test]
fn image_count_includes_omitted_images_with_pluralization() {
    let mut view = view();
    view.images_omitted = 2;
    let text = render_with(
        &call(ToolStatus::Completed, None),
        &view,
        100,
        Folds::default(),
    );
    assert!(
        text.contains("github / create_issue (1.2s, 3 images)"),
        "省略图片也计入总数并复数化：{text}"
    );
}

#[test]
fn identity_fields_are_single_line_and_bounded() {
    let mut view = view();
    view.server = format!("server\nwith-control{}", "x".repeat(10_000));
    view.tool = format!("tool\twith-control{}", "y".repeat(10_000));
    let call = call(ToolStatus::Completed, None);
    let total = rows(&call, &view, 40, Folds::default());
    assert!(total < 100, "超长身份字段必须有界：{total} rows");
    let text = render_with(&call, &view, 40, Folds::default());
    assert!(text.contains("server with-control"), "{text}");
    assert!(text.contains("tool with-"), "{text}");
    assert!(text.contains("controly"), "{text}");
}

#[test]
fn streaming_new_call_renders_identity_card_not_generic_card() {
    let call = ToolCallView::new("call-streaming", "mcp__github__create_issue", 0);
    let total = super::super::rows(&call, 80, Folds::default());
    let rect = Rect::new(0, 0, 80, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    super::super::draw(&mut grid, rect, 0, &mut row, &call, 0, Folds::default());
    let text = text_of(&grid, 80, total);
    assert!(text.contains(text::agent::VERB_MCP), "{text}");
    assert!(text.contains("github / create_issue"), "{text}");
    assert!(!text.contains("receiving input"), "{text}");
    assert!(!super::super::has_expandable_content(&call, 80));
}

#[test]
fn failed_card_without_reason_has_no_dash_suffix() {
    for error in [None, Some("")] {
        let call = call(ToolStatus::Failed, error);
        let view = view();
        assert_eq!(rows(&call, &view, 100, Folds::default()), 2);
        let text = render_with(&call, &view, 100, Folds::default());
        assert!(!text.contains(" — "), "{text}");
    }
}

#[test]
fn failed_single_card_keeps_default_connector_color() {
    let call = call(ToolStatus::Failed, Some("server not connected"));
    let view = view();
    let total = rows(&call, &view, 80, Folds::default());
    let rect = Rect::new(0, 0, 80, u16::try_from(total).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(
        &mut grid,
        rect,
        0,
        &mut row,
        &call,
        &view,
        0,
        Folds::default(),
        false,
    );
    assert_eq!(
        grid.cell(0, 0).style.fg,
        style::agent_fail().fg,
        "失败单体标题方块应标红"
    );
    assert_eq!(
        grid.cell(2, 0).style.fg,
        style::agent_fail().fg,
        "失败单体标题动词应标红"
    );
    assert_eq!(
        grid.cell(2, 1).style.fg,
        style::chat_notice_connector().fg,
        "失败单体身份行的连接符必须保持默认灰"
    );
}

#[test]
fn multiline_reason_is_collapsed_to_one_truncated_line() {
    let call = call(
        ToolStatus::Failed,
        Some("first line\nsecond line that is far too long for the card"),
    );
    let text = render_with(&call, &view(), 40, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "标题 + 单行身份错误：{lines:?}");
    assert!(
        lines[1].contains("github / create_issue — first") && lines[1].contains('…'),
        "多行原因折叠为单行并尾部省略：{lines:?}"
    );
}

#[test]
fn mcp_card_expands_args_and_muted_result_and_registers_click_region() {
    let mut call = call(ToolStatus::Completed, None);
    let mut v = view();
    v.arguments_more = 3;
    v.result_more = 4;
    call.result_json = Some(
        serde_json::json!({
            "kind": "mcp",
            "server": "github",
            "tool": "create_issue",
            "text": "created `#42`\nl2\nl3\nl4\nl5",
        })
        .to_string(),
    );
    call.detail = Some(Box::new(ToolDetailView::Mcp(v.clone())));

    let collapsed = Folds::default();
    assert!(super::super::has_expandable_content(&call, 100));
    let collapsed_rows = super::super::rows(&call, 100, collapsed);
    assert_eq!(collapsed_rows, 2);
    let regions = super::super::card_regions(&call, 100, collapsed, collapsed_rows);
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].section, CardSection::Body);
    assert!(regions[0].clickable);

    let expanded = Folds {
        body: true,
        output: false,
    };
    let rendered = render_with(&call, &v, 100, expanded);
    let lines: Vec<&str> = rendered.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ MCP");
    assert_eq!(
        lines[1].trim_end(),
        "  ├─ github / create_issue (1.2s, 1 image)"
    );
    assert!(
        lines[2].starts_with(text::agent::TREE_BRANCH)
            && lines[2].contains("args:")
            && lines[2].contains("Fix login crash on iOS")
            && lines[2].contains("… 3 more"),
        "展开显示 args 与 arguments_more：{lines:?}"
    );
    assert!(
        lines[3].starts_with(text::agent::TREE_LEAF) && lines[3].contains("created #42"),
        "展开显示压暗 markdown 结果：{lines:?}"
    );
    assert!(
        lines[4].starts_with(text::agent::TREE_PAD) && lines[4].contains("… 4 more lines"),
        "result_more 显示剩余行数：{lines:?}"
    );

    // 验证压暗 markdown 样式（inline code 保留语法色并叠加 muted）。
    let exp_layout = layout_with_group(&call, &v, 100, expanded, false, false).layout;
    let code_seg = exp_layout.rows[2]
        .segments
        .iter()
        .find(|s| s.text == "#42")
        .expect("inline code segment");
    assert_eq!(
        code_seg.style,
        style::md_read_inline_code().patch(style::muted())
    );

    // 无参数无结果时不可展开、不登记点击面。
    let mut empty_call = call;
    empty_call.detail = Some(Box::new(ToolDetailView::Mcp(McpDetailView {
        server: "github".into(),
        tool: "ping".into(),
        summary: None,
        arguments: Vec::new(),
        arguments_more: 0,
        result: Vec::new(),
        result_more: 0,
        result_truncated: false,
        images: Vec::new(),
        images_omitted: 0,
        duration_ms: Some(12),
    })));
    assert!(!super::super::has_expandable_content(&empty_call, 100));
    let total = super::super::rows(&empty_call, 100, collapsed);
    assert!(super::super::card_regions(&empty_call, 100, collapsed, total).is_empty());
}

#[test]
fn long_server_and_tool_wrap_without_losing_content() {
    let mut view = view();
    view.server = "a-very-long-mcp-server-name-that-needs-wrapping".into();
    view.tool = "a_very_long_tool_name_that_also_needs_wrapping".into();
    let text = render_with(
        &call(ToolStatus::Completed, None),
        &view,
        24,
        Folds::default(),
    );
    assert!(text.contains("a-very-long"), "{text}");
    assert!(
        text.contains("a_very_") && text.contains("long_tool_name"),
        "折行不得吞掉长 tool 名的后半段：{text}"
    );
}

#[test]
fn narrow_widths_keep_rows_and_draw_in_step() {
    for width in [1u16, 4, 8, 12, 20] {
        for expanded in [false, true] {
            let text = render_with(
                &call(ToolStatus::Completed, None),
                &view(),
                width,
                Folds {
                    body: expanded,
                    output: false,
                },
            );
            assert!(!text.is_empty(), "width {width} must render something");
        }
    }
}

#[test]
fn group_body_is_one_line_when_collapsed_and_nests_children_when_expanded() {
    let mut call = call(ToolStatus::Completed, None);
    let view = view();
    call.detail = Some(Box::new(ToolDetailView::Mcp(view.clone())));

    let collapsed = render_body(&call, &view, 80, Folds::default(), false);
    assert_eq!(collapsed.lines().count(), 1);
    assert_eq!(
        collapsed.trim_end(),
        "  ├─ github / create_issue (1.2s, 1 image)"
    );
    assert_eq!(
        super::super::group::body_rows(
            &call,
            80,
            Folds::default(),
            GroupSlot { index: 0, count: 2 }
        ),
        1,
        "折叠态 1 行时智能 │ 省略空竖线"
    );

    let expanded_folds = Folds {
        body: true,
        output: false,
    };
    let expanded = render_body(&call, &view, 80, expanded_folds, false);
    let lines: Vec<&str> = expanded.lines().collect();
    assert_eq!(
        lines[0].trim_end(),
        "  ├─ github / create_issue (1.2s, 1 image)"
    );
    assert!(
        lines[1].starts_with(text::agent::TREE_NESTED_BRANCH_BRANCH) && lines[1].contains("args:"),
        "展开参数缩进为二级 ├─：{lines:?}"
    );
    assert!(
        lines[2].starts_with(text::agent::TREE_NESTED_BRANCH_LEAF)
            && lines[2].contains("created #42"),
        "展开结果缩进为二级 └─：{lines:?}"
    );
    assert_eq!(
        super::super::group::body_rows(&call, 80, expanded_folds, GroupSlot { index: 0, count: 2 }),
        lines.len() + 1,
        "展开后多行条目在合并组内触发智能 │ 分隔"
    );
    assert_eq!(
        body_geometry(&call, &view, 80, true, true, false)
            .toggle_cols
            .len(),
        lines.len()
    );
}

#[test]
fn grouped_mcp_mixed_status_colors_only_failed_and_interrupted_items_and_keeps_connectors_grey() {
    use super::super::group::{self, GroupMode};

    let mut ok = call(ToolStatus::Completed, None);
    ok.call_id = "mcp-ok".into();
    let mut failed = call(ToolStatus::Failed, Some("connection refused"));
    failed.call_id = "mcp-fail".into();
    let mut interrupted = call(ToolStatus::Interrupted, Some("user aborted"));
    interrupted.call_id = "mcp-int".into();

    let mut v_ok = view();
    v_ok.server = "alpha".into();
    ok.detail = Some(Box::new(ToolDetailView::Mcp(v_ok)));

    let mut v_fail = view();
    v_fail.server = "beta".into();
    failed.detail = Some(Box::new(ToolDetailView::Mcp(v_fail)));

    let mut v_int = view();
    v_int.server = "gamma".into();
    interrupted.detail = Some(Box::new(ToolDetailView::Mcp(v_int)));

    let refs = [&ok, &failed, &interrupted];
    let width = 80u16;
    let total_rows = 1usize
        + refs
            .iter()
            .enumerate()
            .map(|(index, call)| {
                group::body_rows(
                    call,
                    width,
                    Folds::default(),
                    GroupSlot {
                        index,
                        count: refs.len(),
                    },
                )
            })
            .sum::<usize>();
    // 1 header + 3 single-line collapsed items (no spacers!).
    assert_eq!(total_rows, 4);
    let rect = Rect::new(0, 0, width, u16::try_from(total_rows).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    group::draw_group_header(
        &mut grid,
        rect,
        0,
        &mut row_index,
        &refs,
        refs.len(),
        GroupMode::List,
        0,
        false,
    );
    for (index, call) in refs.iter().enumerate() {
        group::draw_body_animated(
            &mut grid,
            rect,
            0,
            &mut row_index,
            call,
            GroupSlot {
                index,
                count: refs.len(),
            },
            0,
            Folds::default(),
            false,
        );
    }
    assert_eq!(row_index, total_rows);

    // Group header must NOT turn red/yellow; it stays green Done + muted status.
    assert_eq!(grid.cell(0, 0).style.fg, style::chat_step_mark_done().fg);
    assert_eq!(grid.cell(2, 0).style.fg, style::chat_tool_verb().fg);

    let text = text_of(&grid, width, total_rows);
    let lines: Vec<&str> = text.lines().collect();

    // All tree prefix columns (├─, └─) must remain chat_notice_connector().
    for (y, line) in lines.iter().enumerate().skip(1) {
        let ch = grid.cell(2, u16::try_from(y).unwrap_or(u16::MAX)).ch;
        assert!(matches!(ch, '├' | '└'), "row {y}: {line:?}");
        assert_eq!(
            grid.cell(2, u16::try_from(y).unwrap_or(u16::MAX)).style.fg,
            style::chat_notice_connector().fg,
            "row {y} connector must stay chat_notice_connector: {line:?}"
        );
    }

    assert_eq!(
        grid.cell(5, 1).style.fg,
        style::chat_tool_param().fg,
        "succeeded sibling keeps normal param style"
    );
    assert_eq!(
        grid.cell(5, 2).style.fg,
        style::agent_fail().fg,
        "failed item text must be red"
    );
    assert!(lines[2].contains("beta / create_issue — connection refused"));
    assert_eq!(
        grid.cell(5, 3).style.fg,
        style::agent_warn().fg,
        "interrupted item text must be yellow"
    );
    assert!(lines[3].contains("gamma / create_issue — user aborted"));
}

#[test]
fn mcp_more_lines_paginates_20_40_45_without_closing_and_handles_missing_source() {
    let text = (1..=45)
        .map(|i| format!("row {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let raw = serde_json::json!({
        "kind": "mcp",
        "server": "github",
        "tool": "list",
        "text": text,
    })
    .to_string();
    let mut view = McpDetailView::from_parts(Some(&raw), "{}").expect("mcp view");
    assert_eq!(view.result.len(), 20);
    assert_eq!(view.result_more, 25);

    let mut c = call(ToolStatus::Completed, None);
    c.call_id = "mcp-page".into();
    c.result_json = Some(raw.clone());
    c.detail = Some(Box::new(ToolDetailView::Mcp(view.clone())));

    let expanded = Folds {
        body: true,
        output: false,
    };
    let total = rows(&c, &view, 80, expanded);
    let regions = super::super::card_regions(&c, 80, expanded, total);
    let more_region = regions
        .iter()
        .find(|r| r.more_expected_shown == Some(20))
        .expect("must emit dedicated ToolMore region for … 25 more lines");
    assert_eq!(more_region.section, crate::app::state::CardSection::Body);
    // 普通 toggle 区域必须把续页行排除（对应行 col 为 None），避免点击续页误关卡片。
    let toggle_region = regions
        .iter()
        .find(|r| r.more_expected_shown.is_none())
        .expect("toggle region");
    if let crate::ui::main_content::lx::history::CardCols::Text(cols) = &toggle_region.cols {
        assert_eq!(cols[more_region.card.offset], None);
    }

    // 模拟点击续页：20 -> 40 -> 45；收起后窗口归零回 20。
    assert!(view.expand_result_page(Some(&raw)));
    assert_eq!(view.result.len(), 40);
    assert_eq!(view.result_more, 5);
    assert!(view.expand_result_page(Some(&raw)));
    assert_eq!(view.result.len(), 45);
    assert_eq!(view.result_more, 0);
    view.reset_result_window();
    assert_eq!(view.result.len(), 20);
    assert_eq!(view.result_more, 25);

    // 缺少 result_json 的旧记录：显示静态不可点击的 [truncated]，绝不产出 ToolMore。
    c.result_json = None;
    c.detail = Some(Box::new(ToolDetailView::Mcp(view.clone())));
    let total_no_src = rows(&c, &view, 80, expanded);
    let regions_no_src = super::super::card_regions(&c, 80, expanded, total_no_src);
    assert!(
        regions_no_src
            .iter()
            .all(|r| r.more_expected_shown.is_none()),
        "无落库原文不得产出可点 ToolMore"
    );
}
