use ratatui::layout::Rect;

use crate::app::state::{SkillDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::tool::Folds;
use crate::ui::style;

use super::{DETAIL_MAX_ROWS, draw, has_more_with_group, rows, rows_with_group};

fn sample_view() -> SkillDetailView {
    SkillDetailView {
        name: "lx-grill".into(),
        description: "Interview the user relentlessly about a plan".into(),
        scope: "user".into(),
        source: "system".into(),
        path: "/tmp/skills/.system/lx-grill/SKILL.md".into(),
        range: Some("1-31".into()),
        read_lines: Some(31),
        total_lines: Some(31),
        truncated: false,
        preview_lines: vec![
            "# lx Grill".into(),
            "Act as a rigorous technical design interviewer.".into(),
        ],
        preview_more: 0,
    }
}

fn skill_call(status: ToolStatus, view: SkillDetailView, error: Option<&str>) -> ToolCallView {
    ToolCallView {
        call_id: "call_skill_1".into(),
        name: "read".into(),
        position: 0,
        arguments_json: r#"{"path":"/tmp/skills/.system/lx-grill/SKILL.md"}"#.into(),
        status,
        summary: None,
        error: error.map(ToString::to_string),
        result_json: None,
        detail: Some(Box::new(ToolDetailView::Skill(view))),
        model_output: None,
    }
}

fn render_with_frame(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    expanded: bool,
    loading_frame: usize,
) -> (Vec<String>, Grid, usize) {
    let folds = Folds {
        body: expanded,
        output: false,
    };
    let expected = rows(call, view, width, folds);
    let height = u16::try_from(expected.max(1)).unwrap_or(u16::MAX);
    let rect = Rect::new(0, 0, width, height);
    let mut grid = Grid::new(rect);
    let mut row_index = 0usize;
    draw(
        &mut grid,
        rect,
        0,
        &mut row_index,
        call,
        view,
        loading_frame,
        folds,
        true,
    );
    let mut lines = Vec::with_capacity(expected);
    for y in 0..height {
        let mut line = String::new();
        for x in 0..width {
            line.push(grid.cell(x, y).ch);
        }
        lines.push(line.trim_end().to_string());
    }
    (lines, grid, row_index)
}

fn render(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    expanded: bool,
) -> (Vec<String>, Grid, usize) {
    render_with_frame(call, view, width, expanded, 0)
}

#[test]
fn collapsed_completed_card_is_two_lines_with_semantic_styles() {
    let view = sample_view();
    let call = skill_call(ToolStatus::Completed, view.clone(), None);
    let (lines, grid, drawn) = render(&call, &view, 80, false);

    assert_eq!(drawn, 2);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "■ Skill");
    assert_eq!(lines[1], "  └─ lx-grill (system · 31 lines)");

    // 动词玉绿，Skill 名柔沙金，元信息 dim。
    assert_eq!(grid.cell(2, 0).style.fg, style::chat_tool_verb().fg);
    assert_eq!(grid.cell(5, 1).style.fg, style::chat_tool_param().fg);
    assert_eq!(grid.cell(14, 1).style.fg, style::agent_step_detail().fg);
}

#[test]
fn running_sliced_failed_and_cancelled_states_render_expected_labels() {
    let mut running_view = sample_view();
    running_view.read_lines = None;
    running_view.total_lines = None;
    let running_call = skill_call(ToolStatus::Running, running_view.clone(), None);
    let (lines, grid, _) = render_with_frame(
        &running_call,
        &running_view,
        80,
        false,
        crate::ui::text::agent::STEP_BREATH_TICKS,
    );
    assert_eq!(lines[0], "□ Skill");
    assert_eq!(grid.cell(2, 0).style.fg, style::chat_tool_verb_running().fg);
    assert_eq!(lines[1], "  └─ lx-grill (loading…)");

    let mut sliced_view = sample_view();
    sliced_view.name = "codebase-memory".into();
    sliced_view.source = "lx".into();
    sliced_view.scope = "user".into();
    sliced_view.range = Some("1-63".into());
    sliced_view.read_lines = Some(63);
    sliced_view.total_lines = Some(120);
    sliced_view.truncated = true;
    let sliced_call = skill_call(ToolStatus::Completed, sliced_view.clone(), None);
    let (lines, _, _) = render(&sliced_call, &sliced_view, 80, false);
    assert_eq!(
        lines[1],
        "  └─ codebase-memory (user · 1-63, 63 lines, truncated)"
    );

    let failed_view = sample_view();
    let failed_call = skill_call(
        ToolStatus::Failed,
        failed_view.clone(),
        Some("permission denied"),
    );
    let (lines, _, _) = render(&failed_call, &failed_view, 80, false);
    assert_eq!(lines[0], "■ Skill · failed");
    assert_eq!(lines[1], "  └─ lx-grill — permission denied");

    let cancelled_view = sample_view();
    let cancelled_call = skill_call(ToolStatus::Cancelled, cancelled_view.clone(), None);
    let (lines, _, _) = render(&cancelled_call, &cancelled_view, 80, false);
    assert_eq!(lines[0], "■ Skill · cancelled");
    assert_eq!(lines[1], "  └─ lx-grill (cancelled)");
}

#[test]
fn expanded_card_shows_description_path_and_capped_preview_with_bg_only_on_content() {
    let mut view = sample_view();
    view.preview_lines = (1..=35).map(|i| format!("Body line {i}")).collect();
    view.preview_more = 4;
    let call = skill_call(ToolStatus::Completed, view.clone(), None);
    assert!(has_more_with_group(&call, &view, 80, false));

    let (lines, grid, drawn) = render(&call, &view, 80, true);
    assert_eq!(drawn, lines.len());
    assert!(lines[1].starts_with("  ├─ lx-grill"));
    assert!(lines[2].contains("Interview the user relentlessly"));
    assert!(lines[3].contains("/tmp/skills/.system/lx-grill/SKILL.md:1-31"));

    let preview_start = lines
        .iter()
        .position(|l| l.contains("Body line 1"))
        .expect("preview start");
    let omitted_row = lines
        .iter()
        .position(|l| l.contains("more line"))
        .expect("omitted hint");
    // 正文最多展示 DETAIL_MAX_ROWS 行 + 1 行省略提示。
    assert_eq!(omitted_row - preview_start, DETAIL_MAX_ROWS);
    // 省略数 = preview_more(4) + (35 - 24) = 15。
    assert!(
        lines[omitted_row].contains("15 more lines"),
        "got: {}",
        lines[omitted_row]
    );

    // 树连接符列（前 5 列）绝不铺展开态灰底，正文内容列（第 5 列起）必须铺灰底。
    let grey = style::chat_expanded_bg().bg;
    let preview_y = u16::try_from(preview_start).expect("y");
    assert_ne!(grid.cell(2, preview_y).style.bg, grey);
    assert_eq!(grid.cell(5, preview_y).style.bg, grey);
    assert_eq!(grid.cell(79, preview_y).style.bg, grey);
}

#[test]
fn narrow_cjk_and_long_path_rows_match_drawn_rows_exactly() {
    let mut view = sample_view();
    view.description = "这是一段用于测试窄屏折行与行高严格一致性的中文技能说明文本".into();
    view.path = "/very/long/nested/directory/structure/.lx-t-dev/skills/.system/lx-grill/SKILL.md"
        .into();
    let call = skill_call(ToolStatus::Completed, view.clone(), None);

    for width in [12u16, 20, 32, 48, 80] {
        for expanded in [false, true] {
            let expected = rows_with_group(
                &call,
                &view,
                width,
                Folds {
                    body: expanded,
                    output: false,
                },
                false,
            );
            let (_, _, drawn) = render(&call, &view, width, expanded);
            assert_eq!(
                drawn, expected,
                "row count mismatch at width={width}, expanded={expanded}"
            );
        }
    }
}

#[test]
fn skill_group_key_isolates_from_normal_read_and_renders_independent_nested_expansion() {
    use crate::ui::main_content::lx::history::tool::group::{
        GroupMode, display_verb, group_header, group_key, is_groupable,
    };

    let view1 = sample_view();
    let mut view2 = sample_view();
    view2.name = "codebase-memory".into();
    view2.source = "lx".into();
    view2.scope = "user".into();
    view2.read_lines = Some(63);
    view2.total_lines = Some(63);

    let call1 = skill_call(ToolStatus::Completed, view1.clone(), None);
    let mut call2 = skill_call(ToolStatus::Completed, view2.clone(), None);
    call2.call_id = "call_skill_2".into();
    let normal_read = ToolCallView {
        call_id: "call_read_1".into(),
        name: "read".into(),
        position: 2,
        arguments_json: r#"{"path":"src/main.rs"}"#.into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    };

    assert!(is_groupable(&call1));
    assert_eq!(group_key(&call1), "skill");
    assert_eq!(group_key(&call2), "skill");
    assert_eq!(group_key(&normal_read), "read");
    assert_ne!(group_key(&call1), group_key(&normal_read));
    assert_eq!(display_verb(&call1), "Skill");

    let header_segs = group_header(&[&call1, &call2], 2, GroupMode::List, 80, 0, false);
    let header_text: String = header_segs.iter().map(|s| s.text.as_str()).collect();
    assert_eq!(header_text, "■ Skill · 2 calls");

    // 合并组内展开第 1 个 Skill，第 2 个保持折叠：第 1 个嵌套二级子树，第 2 个保持单行。
    let rows1_expanded = super::layout_with_group(
        &call1,
        &view1,
        80,
        Folds {
            body: true,
            output: false,
        },
        true,
        false,
    )
    .layout
    .rows;
    let rows2_collapsed = super::layout_with_group(
        &call2,
        &view2,
        80,
        Folds {
            body: false,
            output: false,
        },
        true,
        true,
    )
    .layout
    .rows;
    assert!(rows1_expanded.len() > 2);
    assert_eq!(rows2_collapsed.len(), 1);
}

#[test]
fn skill_tool_signature_changes_on_settlement() {
    use crate::app::state::{AssistantStepView, ChatMessageView, LxChat, LxCompact};
    use crate::ui::main_content::lx::history::HistorySource;
    use crate::ui::main_content::lx::history::cache::list_signature_source;

    let mut running_view = sample_view();
    running_view.read_lines = None;
    running_view.total_lines = None;
    running_view.preview_lines.clear();
    let running_step = AssistantStepView::Tool {
        position: 0,
        call: skill_call(ToolStatus::Running, running_view, None),
    };
    let settled_step = AssistantStepView::Tool {
        position: 0,
        call: skill_call(ToolStatus::Completed, sample_view(), None),
    };

    let make_chat = |step: AssistantStepView| {
        let mut chat = LxChat::new();
        chat.messages = vec![ChatMessageView {
            sequence: 0,
            id: "m1".into(),
            role: "assistant".into(),
            status: "complete".into(),
            turn_index: 0,
            kind: "chat".into(),
            shell: None,
            steps: vec![step],
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_output_tokens: None,
            decode_ms: None,
            turn_context: None,
        }];
        chat
    };

    let compact = LxCompact::default();
    let chat_running = make_chat(running_step);
    let chat_settled = make_chat(settled_step);
    let sig_running = list_signature_source(HistorySource::from_chat(&chat_running, &compact), 80);
    let sig_settled = list_signature_source(HistorySource::from_chat(&chat_settled, &compact), 80);
    assert_ne!(sig_running, sig_settled);
}
