use ratatui::layout::Rect;

use crate::app::state::{SkillDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::main_content::lx::grid::Grid;
use crate::ui::main_content::lx::history::tool::Folds;
use crate::ui::style;

use super::{draw, rows, rows_with_group};

fn sample_view() -> SkillDetailView {
    SkillDetailView {
        name: "lx-guide".into(),
        scope: "user".into(),
        source: "system".into(),
    }
}

fn skill_call(status: ToolStatus, view: SkillDetailView, error: Option<&str>) -> ToolCallView {
    ToolCallView {
        call_id: "call_skill_1".into(),
        name: "read".into(),
        position: 0,
        arguments_json: r#"{"path":"/tmp/skills/.system/lx-guide/SKILL.md"}"#.into(),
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
fn skill_card_is_always_two_lines_and_not_expandable() {
    let view = sample_view();
    let call = skill_call(ToolStatus::Completed, view.clone(), None);
    assert!(
        !crate::ui::main_content::lx::history::tool::has_expandable_content_with_group(
            &call, 80, false
        )
    );

    let (lines, grid, drawn) = render(&call, &view, 80, false);
    assert_eq!(drawn, 2);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "■ Skill");
    assert_eq!(lines[1], "  └─ lx-guide · system");

    // 即使 folds.body = true 也严格保持两行，不展开正文。
    let (expanded_lines, _, expanded_drawn) = render(&call, &view, 80, true);
    assert_eq!(expanded_drawn, 2);
    assert_eq!(expanded_lines, lines);

    // 动词玉绿，Skill 名柔沙金，来源标签 dim。
    assert_eq!(grid.cell(2, 0).style.fg, style::chat_tool_verb().fg);
    assert_eq!(grid.cell(5, 1).style.fg, style::chat_tool_param().fg);
    assert_eq!(grid.cell(14, 1).style.fg, style::agent_step_detail().fg);
}

#[test]
fn running_source_variants_failed_and_cancelled_states_render_expected_labels() {
    let running_view = sample_view();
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
    assert_eq!(lines[1], "  └─ lx-guide · system");

    let mut project_view = sample_view();
    project_view.name = "codebase-memory".into();
    project_view.source = "lx".into();
    project_view.scope = "project".into();
    let project_call = skill_call(ToolStatus::Completed, project_view.clone(), None);
    let (lines, _, _) = render(&project_call, &project_view, 80, false);
    assert_eq!(lines[1], "  └─ codebase-memory · project");

    let failed_view = sample_view();
    let failed_call = skill_call(
        ToolStatus::Failed,
        failed_view.clone(),
        Some("permission denied"),
    );
    let (lines, _, _) = render(&failed_call, &failed_view, 80, false);
    assert_eq!(lines[0], "■ Skill · failed");
    assert_eq!(lines[1], "  └─ lx-guide — permission denied");

    let cancelled_view = sample_view();
    let cancelled_call = skill_call(ToolStatus::Cancelled, cancelled_view.clone(), None);
    let (lines, _, _) = render(&cancelled_call, &cancelled_view, 80, false);
    assert_eq!(lines[0], "■ Skill · cancelled");
    assert_eq!(lines[1], "  └─ lx-guide · cancelled");
}

#[test]
fn narrow_widths_keep_rows_equal_to_drawn_rows() {
    let view = sample_view();
    let call = skill_call(ToolStatus::Completed, view.clone(), None);
    for width in [12u16, 20, 32, 48, 80] {
        let expected = rows_with_group(&call, &view, width, Folds::default(), false);
        let (_, _, drawn) = render(&call, &view, width, false);
        assert_eq!(drawn, expected, "row count mismatch at width={width}");
    }

    // CJK 名称与超长错误在极窄宽度下仍保持行高一致，且错误被截断不会膨胀成数十行。
    let mut cjk_view = sample_view();
    cjk_view.name = "中文技能名称".into();
    let long_err = "permission denied while opening skill file ".repeat(10);
    let failed_call = skill_call(ToolStatus::Failed, cjk_view.clone(), Some(&long_err));
    for width in [12u16, 16, 20, 32] {
        let expected = rows_with_group(&failed_call, &cjk_view, width, Folds::default(), false);
        let (_, _, drawn) = render(&failed_call, &cjk_view, width, false);
        assert_eq!(
            drawn, expected,
            "failed cjk row count mismatch at width={width}"
        );
        assert!(
            expected <= 4,
            "narrow failed skill card should stay bounded, got {expected} rows at width={width}"
        );
    }
}

#[test]
fn skill_group_key_isolates_from_normal_read_and_stays_single_row_per_item() {
    use crate::ui::main_content::lx::history::tool::group::{
        GroupMode, display_verb, group_header, group_key, is_groupable,
    };

    let view1 = sample_view();
    let mut view2 = sample_view();
    view2.name = "codebase-memory".into();
    view2.source = "lx".into();
    view2.scope = "user".into();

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

    let rows1 = super::layout_with_group(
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
    .rows;
    let rows2 = super::layout_with_group(&call2, &view2, 80, Folds::default(), true, true).rows;
    assert_eq!(rows1.len(), 1);
    assert_eq!(rows2.len(), 1);
}

#[test]
fn skill_tool_signature_changes_on_status_change() {
    use crate::app::state::{AssistantStepView, ChatMessageView, LxChat, LxCompact};
    use crate::ui::main_content::lx::history::HistorySource;
    use crate::ui::main_content::lx::history::cache::list_signature_source;

    let running_step = AssistantStepView::Tool {
        position: 0,
        call: skill_call(ToolStatus::Running, sample_view(), None),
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
