//! 单元测试；仅测试构建编译。
use crate::app::state::lx::agent::SubagentRun;
use crate::app::state::{
    AppState, AssistantStepView, ChatMessageView, SubagentDetailView, ToolCallView, ToolDetailView,
    ToolStatus,
};
use crate::app::update;
use crate::chat::agent::AgentRole;
use crate::db::chat::SubagentRecord;
use crate::tiling::PaneId;

fn make_run(
    agent_id: &str,
    child_session: &str,
    parent_session: &str,
    agent_path: &str,
    status: &str,
    queued_count: usize,
    has_undelivered_report: bool,
) -> SubagentRun {
    let mut run = SubagentRun::from_record(&SubagentRecord {
        agent_id: agent_id.into(),
        nickname: None,
        agent_path: agent_path.into(),
        child_session_id: child_session.into(),
        parent_session_id: parent_session.into(),
        spawn_message_id: None,
        role: AgentRole::Explorer,
        model_provider: String::new(),
        model_id: String::new(),
        model_variant: None,
        status: status.into(),
        title: agent_id.into(),
        created_at_ms: 1_000,
        completed_at_ms: (status != "running").then_some(2_000),
        report_json: None,
        report_delivered: !has_undelivered_report,
    });
    run.queued_count = queued_count;
    run.has_undelivered_report = has_undelivered_report;
    run
}

fn wait_all_message() -> ChatMessageView {
    let detail = SubagentDetailView::from_arguments("wait_agent", "{}").expect("wait detail");
    ChatMessageView {
        id: "parent-wait".into(),
        sequence: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps: vec![AssistantStepView::Tool {
            position: 0,
            call: ToolCallView {
                call_id: "call-wait".into(),
                name: "wait_agent".into(),
                position: 0,
                arguments_json: "{}".into(),
                status: ToolStatus::Running,
                summary: None,
                error: None,
                result_json: None,
                detail: Some(Box::new(ToolDetailView::Subagent(detail))),
                model_output: None,
            },
        }],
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
    }
}

fn wait_view(state: &AppState, pane: PaneId) -> SubagentDetailView {
    state
        .pane_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .iter()
        .flat_map(|message| &message.steps)
        .find_map(|step| match step {
            AssistantStepView::Tool { call, .. } => match call.detail.as_deref() {
                Some(ToolDetailView::Subagent(view)) => Some(view.clone()),
                _ => None,
            },
            _ => None,
        })
        .expect("wait detail")
}

/// 运行期空 `targets` `wait_agent` 卡片过滤：
/// - 已完成且报告已交付的旧 run、仅 resume 停在 idle 的 run、孙 agent 归属 depth-1 的未交付报告均不闪现进新卡片；
/// - 正在运行、有排队输入、直接子 agent 有未交付报告的 run 正常纳入；
/// - 本轮等待期间刚跑完的 run 已在 `view.agents` 中，刷新后保留在卡片上显示 `completed`，绝不中途消失。
#[test]
fn wait_all_card_filters_old_completed_runs_and_keeps_targets_that_finish_during_wait() {
    let mut state = AppState::demo_lx();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.chat.session_id = Some("sess-root".into());
    }
    let old_done = make_run(
        "sub-old",
        "s-old",
        "sess-root",
        "/root/old",
        "completed",
        0,
        false,
    );
    let idle_only = make_run(
        "sub-idle",
        "s-idle",
        "sess-root",
        "/root/idle",
        "idle",
        0,
        false,
    );
    let running = make_run(
        "sub-run",
        "s-run",
        "sess-root",
        "/root/run",
        "running",
        0,
        false,
    );
    let queued = make_run(
        "sub-queued",
        "s-q",
        "sess-root",
        "/root/queued",
        "idle",
        1,
        false,
    );
    let pending_child = make_run(
        "sub-pending",
        "s-pending",
        "sess-root",
        "/root/pending",
        "completed",
        0,
        true,
    );
    let pending_grand = make_run(
        "sub-grand",
        "s-grand",
        "s-old",
        "/root/old/grand",
        "completed",
        0,
        true,
    );
    for item in [
        old_done,
        idle_only,
        running,
        queued,
        pending_child,
        pending_grand,
    ] {
        assert!(update::on_subagent_started(&mut state, pane, item));
    }
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .chat
        .messages
        .push(wait_all_message());

    assert!(update::refresh_subagent_cards(&mut state, pane));
    let view = wait_view(&state, pane);
    let ids: Vec<&str> = view.agents.iter().map(|a| a.agent_id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["sub-run", "sub-queued", "sub-pending"],
        "新 wait_agent 卡片不得包含已交付旧 run、空转 idle 或孙 agent 未交付报告"
    );

    // 等待期间 sub-run 跑完并把未交付标记清掉（模拟完成且已交付边界）：
    // 因它已经在 view.agents 里，必须保留并原地刷新为 completed，绝不从卡片消失。
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        let run = target.lx.agents.by_agent_mut("sub-run").expect("sub-run");
        run.status = "completed".into();
        run.has_undelivered_report = false;
    }
    assert!(update::refresh_subagent_cards(&mut state, pane));
    let view_after = wait_view(&state, pane);
    let ids_after: Vec<&str> = view_after
        .agents
        .iter()
        .map(|a| a.agent_id.as_str())
        .collect();
    assert_eq!(ids_after, vec!["sub-run", "sub-queued", "sub-pending"]);
    assert_eq!(view_after.agents[0].status, "completed");
}
