//! `enter_plan` / `request_build` 系统工具卡片渲染测试：
//! 验证标题动词、结构化树体、压暗 Markdown 提案折叠、绝不裸露 JSON，
//! 以及从过程摘要折叠组与同名合并组中排除。

use ratatui::layout::Rect;

use crate::app::state::{ToolCallView, ToolDetailView, ToolStatus, WorkModeToolDetailView};
use crate::ui::main_content::lx::grid::Grid;

use super::{Folds, card_regions, draw_animated, grid_text, is_groupable, rows};

fn render_lines(call: &ToolCallView, width: u16, expanded: bool) -> Vec<String> {
    let folds = Folds {
        body: expanded,
        output: false,
    };
    let h = rows(call, width, folds).max(1) as u16;
    let rect = Rect::new(0, 0, width, h);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw_animated(&mut grid, rect, 0, &mut row_index, call, 0, folds, false);
    assert_eq!(
        row_index,
        rows(call, width, folds),
        "draw_animated 推进行数必须与 rows() 严格一致"
    );
    grid_text(&grid, rect).lines().map(str::to_string).collect()
}

#[test]
fn enter_plan_and_request_build_are_first_class_unfolded_ungrouped_system_tools() {
    assert!(!crate::app::state::lx::chat::is_summary_collapsible_tool_name("enter_plan"));
    assert!(!crate::app::state::lx::chat::is_summary_collapsible_tool_name("bind_plan_docs"));
    assert!(!crate::app::state::lx::chat::is_summary_collapsible_tool_name("request_build"));

    let ep = ToolCallView::new("c1", "enter_plan", 0);
    let bp = ToolCallView::new("c1b", "bind_plan_docs", 1);
    let rb = ToolCallView::new("c2", "request_build", 2);
    assert!(!is_groupable(&ep));
    assert!(!is_groupable(&bp));
    assert!(!is_groupable(&rb));

    // bind_plan_docs 渲染为 `◆ Bind plan docs`，并展示绑定文档路径而非原始 JSON。
    let mut bind_call = ToolCallView::new("c-bp", "bind_plan_docs", 0);
    bind_call.status = ToolStatus::Completed;
    bind_call.arguments_json = r#"{"files":["docs/plan.md"]}"#.into();
    let lines = render_lines(&bind_call, 80, false);
    let joined = lines.join("\n");
    assert!(lines[0].starts_with(crate::ui::text::agent::STEP_MARK_DIAMOND_FILLED));
    assert!(joined.contains("Bind plan docs"), "{joined}");
    assert!(joined.contains("docs: docs/plan.md"), "{joined}");
    assert!(!joined.contains("\"files\""), "{joined}");
}

#[test]
fn enter_plan_renders_structured_docs_and_reason_never_raw_json() {
    let mut call = ToolCallView::new("c-ep", "enter_plan", 0);
    call.status = ToolStatus::Completed;
    call.arguments_json =
        r#"{"bound_docs":["lx-verify/docs/design.md","lx-verify/docs/task.md"],"reason":"Plan first"}"#
            .into();
    call.detail = Some(Box::new(ToolDetailView::WorkMode(
        WorkModeToolDetailView::EnterPlan {
            bound_docs: vec![
                "lx-verify/docs/design.md".into(),
                "lx-verify/docs/task.md".into(),
            ],
            reason: Some("Plan first".into()),
        },
    )));

    let lines = render_lines(&call, 80, false);
    let joined = lines.join("\n");
    assert!(
        lines[0].starts_with(crate::ui::text::agent::STEP_MARK_DIAMOND_FILLED),
        "enter_plan 必须使用与 /compact 一致的菱形 ◆ 图标，不能使用方块：{joined}"
    );
    assert!(
        !lines[0].starts_with(crate::ui::text::agent::STEP_MARK_FILLED),
        "{joined}"
    );
    assert!(joined.contains("Enter plan"), "{joined}");
    assert!(
        joined.contains("docs: lx-verify/docs/design.md, lx-verify/docs/task.md"),
        "{joined}"
    );
    assert!(joined.contains("reason: Plan first"), "{joined}");
    assert!(
        !joined.contains("{\"bound_docs\""),
        "绝不允许裸露 JSON：{joined}"
    );
}

#[test]
fn request_build_renders_title_docs_version_and_legacy_fallback_without_json() {
    // 1. 新结构化结果视图
    let mut call = ToolCallView::new("c-rb", "request_build", 0);
    call.status = ToolStatus::Completed;
    call.arguments_json = r#"{"files":["lx-verify/docs/design.md","lx-verify/docs/task.md"],"title":"lx-verify --version"}"#.into();
    call.detail = Some(Box::new(ToolDetailView::WorkMode(
        WorkModeToolDetailView::RequestBuild {
            title: "lx-verify --version".into(),
            files: vec![
                "lx-verify/docs/design.md".into(),
                "lx-verify/docs/task.md".into(),
            ],
            proposal: None,
            content_version: Some("57be78a19a58cf79".into()),
        },
    )));

    let lines = render_lines(&call, 80, false);
    let joined = lines.join("\n");
    assert!(
        lines[0].starts_with(crate::ui::text::agent::STEP_MARK_DIAMOND_FILLED),
        "request_build 必须使用菱形 ◆ 图标：{joined}"
    );
    assert!(joined.contains("Request build · v:57be78a1"), "{joined}");
    assert!(joined.contains("lx-verify --version"), "{joined}");
    assert!(
        joined.contains("docs: lx-verify/docs/design.md, lx-verify/docs/task.md"),
        "{joined}"
    );
    assert!(
        !joined.contains("{\"files\""),
        "绝不允许裸露 JSON：{joined}"
    );

    // 2. 旧历史或流式早期（detail == None）回退解析 arguments_json，同样不能裸露 JSON
    call.detail = None;
    let fallback_lines = render_lines(&call, 80, false);
    let fallback_joined = fallback_lines.join("\n");
    assert!(
        fallback_joined.contains("Request build"),
        "{fallback_joined}"
    );
    assert!(
        fallback_joined.contains("lx-verify --version"),
        "{fallback_joined}"
    );
    assert!(
        fallback_joined.contains("docs: lx-verify/docs/design.md, lx-verify/docs/task.md"),
        "{fallback_joined}"
    );
    assert!(
        !fallback_joined.contains("{\"files\""),
        "无 detail 回退态同样禁止显示 JSON：{fallback_joined}"
    );
}

#[test]
fn request_build_long_proposal_collapses_and_expands_with_clickable_region() {
    let mut call = ToolCallView::new("c-rb-prop", "request_build", 0);
    call.status = ToolStatus::Completed;
    call.detail = Some(Box::new(ToolDetailView::WorkMode(
        WorkModeToolDetailView::RequestBuild {
            title: "Implement feature".into(),
            files: Vec::new(),
            proposal: Some(
                "Step 1: parse flags\nStep 2: print version\nStep 3: update README\nStep 4: run tests\nStep 5: verify binary"
                    .into(),
            ),
            content_version: Some("deadbeef1234".into()),
        },
    )));

    let collapsed = render_lines(&call, 70, false);
    let expanded = render_lines(&call, 70, true);
    assert!(
        collapsed.join("\n").contains("more lines"),
        "超长 proposal 折叠态应带省略提示：\n{}",
        collapsed.join("\n")
    );
    assert!(
        expanded.len() > collapsed.len(),
        "展开后行数应多于折叠态：{} vs {}",
        expanded.len(),
        collapsed.len()
    );
    let regions = card_regions(&call, 70, Folds::default(), collapsed.len());
    assert_eq!(regions.len(), 1);
    assert!(regions[0].clickable);
}
