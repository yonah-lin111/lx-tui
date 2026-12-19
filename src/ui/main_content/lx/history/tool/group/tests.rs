//! 单元测试；仅测试构建编译。
use super::*;

fn call_named(name: &str) -> ToolCallView {
    ToolCallView {
        call_id: "c".into(),
        name: name.into(),
        position: 0,
        arguments_json: "{}".into(),
        status: ToolStatus::Completed,
        summary: None,
        error: None,
        result_json: None,
        detail: None,
        model_output: None,
    }
}

#[test]
fn mcp_and_resource_bridge_tools_share_one_group_key() {
    let mcp = call_named("mcp__github__create_issue");
    let resource = call_named("list_resources");
    assert_eq!(group_key(&mcp), group_key(&resource));
    assert_eq!(group_key(&mcp), MCP_GROUP_KEY);
    assert_eq!(display_verb(&mcp), text::agent::VERB_MCP);
    assert_eq!(
        display_verb(&resource),
        text::agent::VERB_MCP,
        "流式早期没有 detail 时也必须显示 MCP"
    );
}

#[test]
fn wait_agent_is_never_groupable() {
    assert!(!is_groupable(&call_named("wait_agent")));
    assert!(!is_groupable(&call_named("ask")));
    assert!(is_groupable(&call_named("spawn_agent")));
    assert!(is_groupable(&call_named("read")));
}

#[test]
fn group_header_never_tints_red_or_yellow_on_failures() {
    for status in [ToolStatus::Failed, ToolStatus::Interrupted] {
        let mut failing = call_named("read");
        failing.status = status;
        let ok = call_named("read");
        let segs = group_header(&[&ok, &failing], 2, GroupMode::List, 80, 0, false);
        assert_eq!(segs[0].style, style::chat_step_mark_done());
        assert_eq!(segs[1].style, style::chat_tool_verb());
        assert_eq!(segs[2].style, style::agent_step_detail());
    }
}

#[test]
fn group_header_uses_alive_mark_only_when_any_call_is_running() {
    let mut failed = call_named("read");
    failed.status = ToolStatus::Failed;
    let mut running = call_named("read");
    running.status = ToolStatus::Running;
    let segs = group_header(&[&failed, &running], 2, GroupMode::List, 80, 0, false);
    assert_eq!(segs[0].style, style::chat_step_mark_alive());
    assert_eq!(segs[1].style, style::chat_tool_verb_running());
}

#[test]
fn apply_patch_matches_edit_group_key_verb_and_metric() {
    let mut edit = call_named("edit");
    edit.summary = Some(Box::new(crate::app::state::ToolSummary {
        added: Some(2),
        removed: Some(1),
        ..Default::default()
    }));
    let mut patch = call_named("apply_patch");
    patch.summary = Some(Box::new(crate::app::state::ToolSummary {
        added: Some(3),
        removed: Some(2),
        ..Default::default()
    }));
    assert_eq!(group_key(&patch), group_key(&edit));
    assert_eq!(display_verb(&patch), text::agent::VERB_TOOL_EDIT);
    assert_eq!(aggregate_metric(&[&edit, &patch]).as_deref(), Some("+5 -3"));
}

#[test]
fn header_with_mark_unifies_lead_verb_and_status_styles() {
    let completed = call_named("read");
    for (mark, expected, expected_label) in [
        (StepMark::Failed, style::agent_fail(), "failed"),
        (StepMark::Interrupted, style::agent_warn(), "interrupted"),
        (StepMark::Cancelled, style::muted(), "cancelled"),
    ] {
        let segs = super::super::header_with_mark(&completed, 80, 0, false, "Read", None, mark);
        assert_eq!(segs.len(), 3, "{segs:?}");
        assert_eq!(segs[0].style, expected);
        assert_eq!(segs[1].style, expected);
        assert_eq!(segs[2].style, expected);
        assert!(segs[2].text.contains(expected_label), "{segs:?}");
    }
    let running = super::super::header_with_mark(
        &completed,
        80,
        0,
        false,
        "Read",
        Some("running".into()),
        StepMark::Running,
    );
    assert_eq!(running[0].style, style::chat_step_mark_alive());
    assert_eq!(running[1].style, style::chat_tool_verb_running());
    assert_eq!(running[2].style, style::chat_step_label_alive());

    let done = super::super::header_with_mark(
        &completed,
        80,
        0,
        false,
        "Plan",
        Some("1/3 completed".into()),
        StepMark::Done,
    );
    assert_eq!(done[0].style, style::chat_step_mark_done());
    assert_eq!(done[1].style, style::chat_tool_verb());
    assert_eq!(done[2].style, style::agent_step_detail());
}

#[test]
fn effective_status_freezes_completed_tools_despite_post_hoc_child_or_process_state() {
    let mut spawn = call_named("spawn_agent");
    spawn.status = ToolStatus::Completed;
    spawn.detail = Some(Box::new(ToolDetailView::Subagent(
        crate::app::state::SubagentDetailView {
            role: Some(crate::chat::agent::AgentRole::Monitor),
            nickname: Some("Euler".into()),
            title: Some("sleep".into()),
            task: None,
            agent_id: Some("sub-1".into()),
            agent_path: None,
            agent_status: Some("cancelled".into()),
            live_activity: None,
            model_label: None,
            fork_context: false,
            targets: Vec::new(),
            all: false,
            mode: crate::chat::agent::WaitMode::All,
            timeout_ms: None,
            timed_out: false,
            agents: Vec::new(),
            report: None,
            closed_status: None,
            unchanged_note: None,
        },
    )));
    assert_eq!(effective_status(&spawn), ToolStatus::Completed);

    let mut cmd = call_named("exec_command");
    cmd.status = ToolStatus::Completed;
    cmd.detail = Some(Box::new(ToolDetailView::Command(
        crate::app::state::CommandView {
            process_session_id: Some(1),
            command: "sleep 30".into(),
            cwd: "/w".into(),
            tty: false,
            state: crate::app::state::ProcessStateView::Failed,
            duration_ms: None,
            output_preview: Vec::new(),
            truncated: false,
            dropped_bytes: 0,
            output_tail: "err".into(),
            started_at_ms: None,
            ended_at_ms: None,
        },
    )));
    assert_eq!(effective_status(&cmd), ToolStatus::Completed);
}

#[test]
fn smart_separator_omits_blank_bar_for_single_row_and_keeps_it_for_multi_row() {
    let non_last = GroupSlot { index: 0, count: 2 };
    let last = GroupSlot { index: 1, count: 2 };
    let single = call_named("read");
    assert_eq!(body_tree_rows(&single, 80, Folds::default()), 1);
    assert_eq!(body_rows(&single, 80, Folds::default(), non_last), 1);
    assert_eq!(body_rows(&single, 80, Folds::default(), last), 1);

    let mut multi = call_named("exec_command");
    multi.detail = Some(Box::new(ToolDetailView::Command(
        crate::app::state::CommandView {
            process_session_id: Some(1),
            command: "cargo test".into(),
            cwd: "/w".into(),
            tty: false,
            state: crate::app::state::ProcessStateView::Exited { code: Some(0) },
            duration_ms: Some(100),
            output_preview: Vec::new(),
            truncated: false,
            dropped_bytes: 0,
            output_tail: "ok\n".into(),
            started_at_ms: None,
            ended_at_ms: None,
        },
    )));
    let tree_rows = body_tree_rows(&multi, 80, Folds::default());
    assert!(tree_rows >= 2, "multi-row command tree: {tree_rows}");
    assert_eq!(
        body_rows(&multi, 80, Folds::default(), non_last),
        tree_rows + 1
    );
    assert_eq!(body_rows(&multi, 80, Folds::default(), last), tree_rows);
}
