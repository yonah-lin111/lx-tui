use super::*;
use crate::app::state::{ToolDetailView, ToolSummary};

fn call() -> ToolCallView {
    ToolCallView {
        call_id: "call-web-search".into(),
        name: "web_search".into(),
        position: 0,
        arguments_json: r#"{"queries":["ratatui 0.29","tokio 1.40"]}"#.into(),
        status: ToolStatus::Completed,
        summary: Some(Box::new(ToolSummary::default())),
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    }
}

fn view() -> WebSearchDetailView {
    WebSearchDetailView {
        queries: vec!["ratatui 0.29".into(), "tokio 1.40".into()],
        search_type: "auto".into(),
        num_results: 8,
        provider: Some("exa".into()),
        result: vec!["1. Ratatui 0.29".into(), "https://ratatui.rs".into()],
        result_more: 0,
        duration_ms: Some(840),
        truncated: false,
    }
}

fn render_with(
    call: &ToolCallView,
    view: &WebSearchDetailView,
    width: u16,
    folds: Folds,
) -> String {
    let total = rows(call, view, width, folds);
    let rect = Rect::new(0, 0, width, u16::try_from(total.max(1)).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw(&mut grid, rect, 0, &mut row, call, view, 0, folds, false);
    assert_eq!(row, total, "绘制行数必须与 rows 一致");
    let mut text = String::new();
    for y in 0..total {
        for x in 0..width {
            text.push(grid.cell(x, y as u16).ch);
        }
        text.push('\n');
    }
    text
}

#[test]
fn completed_card_shows_queries_provider_and_duration() {
    let text = render_with(&call(), &view(), 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Web search");
    assert!(
        lines[1].contains("\"ratatui 0.29\" (exa, 840ms)"),
        "{lines:?}"
    );
    assert!(lines[2].contains("\"tokio 1.40\""), "{lines:?}");
    assert!(text.contains("https://ratatui.rs"), "{text}");
}

#[test]
fn single_query_completed_card_omits_the_query_count() {
    let mut view = view();
    view.queries.truncate(1);
    let text = render_with(&call(), &view, 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Web search");
    assert!(
        lines[1].contains("\"ratatui 0.29\" (exa, 840ms)"),
        "{lines:?}"
    );
}

#[test]
fn truncated_card_places_marker_in_result_body_not_title() {
    let mut view = view();
    view.truncated = true;
    view.result = (0..10)
        .map(|index| format!("line {index}…[truncated]"))
        .chain(std::iter::once("[...truncated]".to_string()))
        .collect();
    let mut call_with_json = call();
    call_with_json.result_json = Some(
        serde_json::json!({
            "tool": "web_search",
            "text": (0..15).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"),
            "truncated": true,
        })
        .to_string(),
    );
    view.result_more = 5;
    let folded = render_with(&call_with_json, &view, 100, Folds::default());
    let header = folded.lines().next().unwrap_or("");
    assert!(!header.contains(text::agent::SEARCH_TRUNCATED), "{header}");
    assert!(!header.contains("truncated"), "{header}");
    assert!(folded.contains("more lines [truncated]"), "{folded}");
    assert_eq!(
        folded.matches(text::agent::INLINE_TRUNCATED).count(),
        1,
        "折叠态只允许在 more lines 行出现一次 [truncated]：{folded}"
    );
    let expanded = render_with(
        &call_with_json,
        &view,
        100,
        Folds {
            body: false,
            output: true,
        },
    );
    assert!(
        expanded.contains("… 5 more lines [truncated]"),
        "{expanded}"
    );
    assert_eq!(
        expanded.matches(text::agent::INLINE_TRUNCATED).count(),
        1,
        "展开态也只允许在 more lines 行出现一次 [truncated]：{expanded}"
    );
}

#[test]
fn running_card_shows_searching_in_query_parentheses() {
    let mut call = call();
    call.status = ToolStatus::Running;
    let mut view = view();
    view.provider = None;
    view.duration_ms = None;
    let text = render_with(&call, &view, 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0].trim_end(), "■ Web search");
    assert!(
        lines[1].contains("\"ratatui 0.29\" (searching...)"),
        "{lines:?}"
    );
    let mut single = view;
    single.queries.truncate(1);
    let text = render_with(&call, &single, 100, Folds::default());
    assert!(text.contains("\"ratatui 0.29\" (searching...)"), "{text}");
}

#[test]
fn first_query_carries_only_non_default_parameters() {
    let mut view = view();
    view.search_type = "deep".into();
    view.num_results = 5;
    let folded = layout(&call(), &view, 100, Folds::default());
    let query_row = folded
        .layout
        .rows
        .iter()
        .find(|row| {
            row.segments
                .iter()
                .any(|segment| segment.text.contains("ratatui 0.29"))
        })
        .expect("query row");
    let params_row = query_row
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<String>();
    assert_eq!(params_row, "\"ratatui 0.29\" (deep, 5 results, exa, 840ms)");
    view.search_type = "auto".into();
    view.num_results = 8;
    let folded = layout(&call(), &view, 100, Folds::default());
    let query_row = folded
        .layout
        .rows
        .iter()
        .find(|row| {
            row.segments
                .iter()
                .any(|segment| segment.text.contains("ratatui 0.29"))
        })
        .expect("query row");
    assert!(
        !query_row
            .segments
            .iter()
            .any(|segment| segment.text.contains("results"))
    );
    let default_row = query_row
        .segments
        .iter()
        .map(|segment| segment.text.as_str())
        .collect::<String>();
    assert_eq!(default_row, "\"ratatui 0.29\" (exa, 840ms)");
}

#[test]
fn long_result_is_expandable_and_uses_muted_markdown() {
    let mut call = call();
    let mut view = view();
    view.result = (0..10)
        .map(|index| format!("line {index} with `code_{index}`"))
        .collect();
    view.result_more = 7;
    call.detail = Some(Box::new(ToolDetailView::WebSearch(view.clone())));
    assert!(has_more(&call, &view, 100));
    let folded = layout(&call, &view, 100, Folds::default());
    let result_row = folded
        .layout
        .rows
        .iter()
        .find(|row| row.segments.iter().any(|seg| seg.text.contains("line 0")))
        .expect("folded result");
    let muted_body = style::md_read_body().patch(style::muted());
    assert_eq!(result_row.segments[0].style, muted_body);
    let expanded = layout(
        &call,
        &view,
        100,
        Folds {
            body: false,
            output: true,
        },
    );
    let result_row = expanded
        .layout
        .rows
        .iter()
        .find(|row| row.segments.iter().any(|seg| seg.text.contains("line 8")))
        .expect("expanded result");
    assert_eq!(result_row.segments[0].style, muted_body);
    assert_eq!(
        result_row
            .segments
            .iter()
            .find(|seg| seg.text == "code_8")
            .expect("expanded inline code")
            .style,
        style::md_read_inline_code().patch(style::muted())
    );
}

#[test]
fn queries_and_result_register_independent_click_regions() {
    let mut call = call();
    let mut view = view();
    view.queries = (0..6).map(|index| format!("query {index}")).collect();
    view.result = (0..10).map(|index| format!("line {index}")).collect();
    view.result_more = 7;
    call.detail = Some(Box::new(ToolDetailView::WebSearch(view.clone())));
    let folds = Folds::default();
    let total = rows(&call, &view, 100, folds);
    let regions = super::super::card_regions(&call, 100, folds, total);
    assert_eq!(regions.len(), 2, "查询块与结果块各一个点击面");
    assert_eq!(regions[0].section, crate::app::state::CardSection::Body);
    assert_eq!(regions[1].section, crate::app::state::CardSection::Output);
    assert!(regions.iter().all(|region| region.clickable));
    for region in &regions {
        assert!(region.card.offset + region.card.rows <= total);
    }
    // 展开结果块不改变查询块的行数（折叠互不影响）。
    let folded_queries = layout(&call, &view, 100, Folds::default()).queries_rows;
    let expanded_result = layout(
        &call,
        &view,
        100,
        Folds {
            body: false,
            output: true,
        },
    );
    assert_eq!(folded_queries, expanded_result.queries_rows);
}

#[test]
fn expanding_the_query_block_keeps_bar_and_leaf_uses_padding() {
    let mut view = view();
    view.queries = (0..6).map(|index| format!("query {index}")).collect();
    view.result = (0..6).map(|index| format!("line {index}")).collect();
    let expanded = layout(
        &call(),
        &view,
        100,
        Folds {
            body: true,
            output: true,
        },
    );
    let query_row = expanded
        .layout
        .rows
        .iter()
        .find(|row| {
            row.segments
                .iter()
                .any(|segment| segment.text.contains("query 1"))
        })
        .expect("query continuation");
    assert_eq!(query_row.prefix, text::agent::TREE_BAR);
    let result_row = expanded
        .layout
        .rows
        .iter()
        .find(|row| {
            row.segments
                .iter()
                .any(|segment| segment.text.contains("line 1"))
        })
        .expect("result continuation");
    assert_eq!(result_row.prefix, text::agent::TREE_PAD);
}

#[test]
fn result_only_card_registers_a_single_region_from_the_header() {
    // 失败且查询词为空：只有结果块，点击面必须从标题行起算。
    let mut call = call();
    call.status = ToolStatus::Failed;
    call.error = Some("web search failed across all providers".into());
    let mut view = view();
    view.queries.clear();
    view.provider = None;
    view.duration_ms = None;
    view.result = (0..10).map(|index| format!("line {index}")).collect();
    view.result_more = 7;
    call.detail = Some(Box::new(ToolDetailView::WebSearch(view.clone())));
    let folds = Folds::default();
    let card = layout(&call, &view, 100, folds);
    assert_eq!(card.queries_rows, 0);
    assert!(card.result_rows > 0);
    let total = rows(&call, &view, 100, folds);
    let regions = super::super::card_regions(&call, 100, folds, total);
    assert_eq!(regions.len(), 1, "没有查询块时只登记结果点击面");
    assert_eq!(regions[0].section, crate::app::state::CardSection::Output);
    assert_eq!(regions[0].card.offset, 0, "结果块紧接标题行");
    assert_eq!(regions[0].card.rows, total);
    assert!(regions[0].card.offset + regions[0].card.rows <= total);
    assert!(regions[0].clickable);
}

#[test]
fn narrow_width_keeps_draw_rows_in_sync_with_rows() {
    let mut call = call();
    call.status = ToolStatus::Failed;
    call.error = Some("web search failed across all providers: upstream timeout".into());
    let mut view = view();
    view.queries = vec!["a long query that wraps on a narrow card".into()];
    view.result = (0..6)
        .map(|index| format!("line {index} with `code_{index}` and a very long tail to wrap"))
        .collect();
    view.result_more = 4;
    view.provider = None;
    view.duration_ms = None;
    let folded = render_with(&call, &view, 36, Folds::default());
    assert!(folded.contains("line 0"), "{folded}");
    let expanded = render_with(
        &call,
        &view,
        36,
        Folds {
            body: true,
            output: true,
        },
    );
    assert!(expanded.contains("line 5"), "{expanded}");
}

#[test]
fn failed_card_surfaces_inline_error_on_query_without_separate_error_block() {
    let mut call = call();
    call.status = ToolStatus::Failed;
    call.error = Some("web search failed across all providers".into());
    let mut view = view();
    view.result.clear();
    view.result_more = 0;
    view.provider = None;
    view.duration_ms = None;
    let text = render_with(&call, &view, 100, Folds::default());
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "失败且无结果只显示标题 + 单行错误：{lines:?}"
    );
    assert_eq!(lines[0].trim_end(), "■ Web search · failed");
    assert_eq!(
        lines[1].trim_end(),
        "  └─ \"ratatui 0.29\" — web search failed across all providers"
    );
    assert!(!text.contains("exa"), "{text}");
}

#[test]
fn merged_web_search_does_not_duplicate_provider_or_duration() {
    let ok = call();
    let v = view();
    let mut failed = call();
    failed.call_id = "ws-fail".into();
    failed.status = ToolStatus::Failed;
    failed.error = Some("upstream timeout".into());
    let mut v_fail = view();
    v_fail.queries.truncate(1);
    v_fail.result.clear();
    v_fail.provider = None;
    v_fail.duration_ms = None;

    let total_ok = layout_with_group(&ok, &v, 90, Folds::default(), true, false)
        .layout
        .rows
        .len();
    let rect = Rect::new(0, 0, 90, u16::try_from(total_ok).unwrap_or(u16::MAX));
    let mut grid = Grid::new(rect);
    let mut row = 0;
    draw_body(
        &mut grid,
        rect,
        0,
        &mut row,
        &ok,
        &v,
        0,
        Folds::default(),
        false,
        false,
    );
    assert_eq!(row, total_ok);
    let mut ok_text = String::new();
    for y in 0..total_ok {
        for x in 0..90 {
            ok_text.push(grid.cell(x, y as u16).ch);
        }
        ok_text.push('\n');
    }
    let ok_lines: Vec<&str> = ok_text.lines().collect();
    assert_eq!(ok_lines[0].trim_end(), "  ├─ \"ratatui 0.29\" (exa, 840ms)");
    assert_eq!(
        ok_lines[0].matches("exa").count(),
        1,
        "不得重复附加 · exa · 840ms：{ok_lines:?}"
    );
    assert!(ok_lines[2].starts_with(text::agent::TREE_NESTED_BRANCH_LEAF));

    let total_fail = layout_with_group(&failed, &v_fail, 90, Folds::default(), true, true)
        .layout
        .rows
        .len();
    assert_eq!(total_fail, 1);
    let fail_rect = Rect::new(0, 0, 90, 1);
    let mut fail_grid = Grid::new(fail_rect);
    let mut row = 0;
    draw_body(
        &mut fail_grid,
        fail_rect,
        0,
        &mut row,
        &failed,
        &v_fail,
        0,
        Folds::default(),
        false,
        true,
    );
    let fail_line: String = (0..90).map(|x| fail_grid.cell(x, 0).ch).collect();
    assert_eq!(
        fail_line.trim_end(),
        "  └─ \"ratatui 0.29\" — upstream timeout"
    );
    assert_eq!(
        fail_grid.cell(2, 0).style.fg,
        style::chat_notice_connector().fg
    );
    assert_eq!(fail_grid.cell(5, 0).style.fg, style::agent_fail().fg);
}

#[test]
fn three_line_result_with_omitted_lines_reports_exact_more_count_without_phantom_fold() {
    let mut view = view();
    view.truncated = true;
    view.result = vec![
        "line 0 with literal [truncated] token".into(),
        "line 1…[truncated]".into(),
        "line 2".into(),
    ];
    let mut call_with_json = call();
    call_with_json.result_json = Some(
        serde_json::json!({
            "tool": "web_search",
            "text": (0..13).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"),
            "truncated": true,
        })
        .to_string(),
    );
    view.result_more = 10;
    let folded_layout = layout(&call_with_json, &view, 100, Folds::default());
    assert!(
        !folded_layout.result_expandable,
        "窗口内仅 3 行时展开不会多出内容，不应标记为可展开"
    );
    assert!(
        folded_layout.result_more_row.is_some(),
        "有 result_json 与余量时应产出独立续页行"
    );
    let folded = render_with(&call_with_json, &view, 100, Folds::default());
    assert!(
        folded.contains("… 10 more lines [truncated]"),
        "应直接显示窗口外省略的 10 行：{folded}"
    );
    assert!(
        folded.contains("line 0 with literal [truncated] token"),
        "正文中间的字面量不应被误删：{folded}"
    );
    assert!(
        folded.contains("line 1…"),
        "行尾截断剥离 [truncated] 后应保留省略号：{folded}"
    );
}

#[test]
fn web_search_85_lines_paginates_40_80_85_and_separates_preview_from_more() {
    let text = (1..=85)
        .map(|i| format!("hit {i:02}"))
        .collect::<Vec<_>>()
        .join("\n");
    let raw = serde_json::json!({
        "tool": "web_search",
        "queries": ["rust ratatui"],
        "text": text,
    })
    .to_string();
    let mut v = WebSearchDetailView::from_parts(Some(&raw), r#"{"query":"rust ratatui"}"#)
        .expect("web_search view");
    assert_eq!(v.result.len(), 40);
    assert_eq!(v.result_more, 45);

    let mut c = call();
    c.result_json = Some(raw.clone());
    c.detail = Some(Box::new(ToolDetailView::WebSearch(v.clone())));

    // 1. 折叠预览态：只显示物理预览隐藏行数（40 - 3 = 37），不把 45 混在一起，也不产出 ToolMore。
    let folded = layout(&c, &v, 100, Folds::default());
    assert!(folded.result_expandable);
    assert!(folded.result_more_row.is_none());
    let folded_text = render_with(&c, &v, 100, Folds::default());
    assert!(folded_text.contains("… 37 more lines"), "{folded_text}");

    // 2. 展开 Output 后：显示前 40 行 + 独立可点击的 `… 45 more lines`（ToolMore）。
    let expanded_folds = Folds {
        body: false,
        output: true,
    };
    let expanded = layout(&c, &v, 100, expanded_folds);
    assert!(expanded.result_more_row.is_some());
    let total = rows(&c, &v, 100, expanded_folds);
    let regions = super::super::card_regions(&c, 100, expanded_folds, total);
    let more = regions
        .iter()
        .find(|r| r.more_expected_shown == Some(40))
        .expect("must emit ToolMore region");
    assert_eq!(more.section, crate::app::state::CardSection::Output);

    // 3. 连续续页 40 -> 80 -> 85；收起后恢复 40。
    assert!(v.expand_result_page(Some(&raw)));
    assert_eq!(v.result.len(), 80);
    assert_eq!(v.result_more, 5);
    assert!(v.expand_result_page(Some(&raw)));
    assert_eq!(v.result.len(), 85);
    assert_eq!(v.result_more, 0);
    v.reset_result_window();
    assert_eq!(v.result.len(), 40);
    assert_eq!(v.result_more, 45);
}
