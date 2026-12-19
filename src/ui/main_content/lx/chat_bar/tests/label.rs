//! 文案派生（A01–A11）：todo 优先级、阶段判定、assistant 定位与会话隔离。

use super::*;

// ===== 文案派生（A01–A11）=====

/// A01（D9 / T7）：真实工具动作优先于会话进度清单（不再让陈旧 todo 盖住实际动作）。
#[test]
fn real_action_wins_over_stale_todo_and_classifies_read_search_checks() {
    let mut lx = streaming_lx(
        "a1",
        vec![reasoning_step(0, true), tool_step(1, ToolStatus::Running)],
    );
    lx.chat.plan = Some(plan(&[
        ("第一步", PlanStepView::Completed),
        ("修复输入框布局", PlanStepView::InProgress),
    ]));
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::READING_LABEL), "{row:?}");
    assert!(!row.contains("修复输入框布局"), "{row:?}");

    // 检索/图查询工具归类为 Searching...
    let mut search_step = tool_step(0, ToolStatus::Running);
    if let AssistantStepView::Tool { call, .. } = &mut search_step {
        call.name = "search".into();
    }
    let lx_search = streaming_lx("a1", vec![search_step]);
    assert!(
        row_text(&draw_bar(&lx_search, 40).0, draw_bar(&lx_search, 40).1)
            .contains(text::chat::SEARCHING_LABEL)
    );

    // 可验证检查命令归类为 Running checks...
    let mut check_step = tool_step(0, ToolStatus::Running);
    if let AssistantStepView::Tool { call, .. } = &mut check_step {
        call.name = "exec_command".into();
        call.arguments_json = r#"{"cmd":"rtk cargo test --lib"}"#.into();
    }
    let lx_check = streaming_lx("a1", vec![check_step]);
    let (grid_check, bar_check) = draw_bar(&lx_check, 60);
    let row_check = row_text(&grid_check, bar_check);
    assert!(
        row_check.contains(text::chat::RUNNING_CHECKS_LABEL),
        "expected Running checks..., got {row_check:?}"
    );

    // 普通生成按 6 秒桶稳定轮换中性动词。
    assert_eq!(text::chat::working_verb_for_elapsed(None), "Working...");
    assert_eq!(
        text::chat::working_verb_for_elapsed(Some(5_999)),
        "Working..."
    );
    assert_eq!(
        text::chat::working_verb_for_elapsed(Some(6_000)),
        "Processing..."
    );
    assert_eq!(
        text::chat::working_verb_for_elapsed(Some(12_000)),
        "Drafting..."
    );
    assert_eq!(
        text::chat::working_verb_for_elapsed(Some(18_000)),
        "Composing..."
    );
    assert_eq!(
        text::chat::working_verb_for_elapsed(Some(24_000)),
        "Working..."
    );
}

/// A02：只有 Pending 步骤 + 开放思考 → Thinking（不把 Pending 当当前任务）。
#[test]
fn pending_plan_steps_fall_back_to_thinking() {
    let mut lx = streaming_lx("a1", vec![reasoning_step(0, true)]);
    lx.chat.plan = Some(plan(&[
        ("待办一", PlanStepView::Pending),
        ("待办二", PlanStepView::Pending),
    ]));
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::THINKING_LABEL), "{row:?}");
    assert!(!row.contains("待办"), "Pending 不是当前任务：{row:?}");
}

/// A02 续：计划全部 Completed 或已清空时同样展示实际阶段（`read` 归类为 `Reading...`）。
#[test]
fn completed_or_cleared_plan_falls_back_to_stage() {
    let mut lx = streaming_lx("a1", vec![tool_step(0, ToolStatus::Running)]);
    lx.chat.plan = Some(plan(&[("做完的", PlanStepView::Completed)]));
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::READING_LABEL));
    lx.chat.plan = None;
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::READING_LABEL), "{row:?}");
    assert!(!row.contains("做完的"), "{row:?}");
}

/// BTW 线程没有 `RequestState::Streaming`，仍要按 streaming assistant 报告真实工具阶段。
#[test]
fn btw_stream_without_request_reports_running_tools() {
    let mut lx = streaming_lx("a1", vec![tool_step(0, ToolStatus::Running)]);
    lx.chat.request = RequestState::Idle;
    lx.chat.stream_assistant = Some("a1".into());
    assert_eq!(
        activity_label_for_chat(&lx.chat).text(),
        text::chat::READING_LABEL
    );
}

/// wait_agent 运行中必须显示等待子 agent 的 loading，而不是 Running tools。
#[test]
fn running_wait_agent_shows_waiting_agents() {
    let mut step = tool_step(0, ToolStatus::Running);
    if let AssistantStepView::Tool { call, .. } = &mut step {
        call.name = "wait_agent".into();
    }
    let lx = streaming_lx("a1", vec![step]);
    let (grid, bar) = draw_bar(&lx, 48);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::WAITING_AGENTS_LABEL), "{row:?}");
    assert!(!row.contains(text::chat::RUNNING_TOOLS_LABEL), "{row:?}");
}

/// A03：Pending 或 Running 工具显示对应动作（`read` -> `Reading...`，`edit` -> `Running tools...`）。
#[test]
fn pending_and_running_tools_show_running_tools() {
    for status in [ToolStatus::Pending, ToolStatus::Running] {
        let mut step = tool_step(0, status);
        if let AssistantStepView::Tool { call, .. } = &mut step {
            call.name = "edit".into();
        }
        let lx = streaming_lx("a1", vec![step]);
        let (grid, bar) = draw_bar(&lx, 40);
        let row = row_text(&grid, bar);
        assert!(
            row.contains(text::chat::RUNNING_TOOLS_LABEL),
            "{status:?}: {row:?}"
        );
    }
}

/// A04：只有 InputStreaming 工具（参数还在接收）不算「在运行」。
#[test]
fn input_streaming_tool_is_not_running() {
    let lx = streaming_lx("a1", vec![tool_step(0, ToolStatus::InputStreaming)]);
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::LOADING_LABEL), "{row:?}");
    assert!(!row.contains(text::chat::RUNNING_TOOLS_LABEL), "{row:?}");
}

/// A05：工具已终态、最后一步是普通正文 → Working。
#[test]
fn settled_tools_fall_back_to_working() {
    let lx = streaming_lx(
        "a1",
        vec![
            tool_step(0, ToolStatus::Completed),
            text_step("继续输出正文"),
        ],
    );
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::LOADING_LABEL), "{row:?}");
    assert!(!row.contains(text::chat::RUNNING_TOOLS_LABEL), "{row:?}");
}

/// A06：历史有思考、当前思考已关闭 → 不显示 Thinking。
#[test]
fn closed_reasoning_is_not_thinking() {
    let lx = streaming_lx(
        "a1",
        vec![reasoning_step(0, false), text_step("想完了，开始写")],
    );
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::LOADING_LABEL));
}

/// A06 续：开放思考不是**最后一步**（后面已有正文/工具）也不算正在思考。
#[test]
fn open_reasoning_must_be_the_last_step() {
    let lx = streaming_lx(
        "a1",
        vec![reasoning_step(0, true), text_step("已经有正文了")],
    );
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::LOADING_LABEL));
}

/// A07：Committing / Finishing 不读取上一轮阶段。
#[test]
fn committing_and_finishing_never_show_stale_stage() {
    use crate::chat::events::StopReason;
    let key = RequestKey {
        pane: PaneId::alloc(),
        session: "session".into(),
        generation: 2,
    };
    for request in [
        RequestState::Committing {
            generation: 2,
            draft: "下一轮".into(),
            record_history: true,
        },
        RequestState::Finishing {
            key: key.clone(),
            reason: StopReason::Complete,
        },
    ] {
        let mut lx = streaming_lx("a1", vec![reasoning_step(0, true)]);
        // 上一条历史仍是「开放思考」，但本轮没有 Streaming assistant。
        lx.chat.request = request;
        let (grid, bar) = draw_bar(&lx, 40);
        let row = row_text(&grid, bar);
        assert!(row.contains(text::chat::LOADING_LABEL), "{row:?}");
        assert!(!row.contains(text::chat::THINKING_LABEL), "{row:?}");
    }
}

/// A08：本地命令记录追加在当前 assistant 之后，仍按 assistant_id 派生阶段。
#[test]
fn shell_record_after_assistant_keeps_model_stage() {
    let mut lx = streaming_lx("a1", vec![reasoning_step(0, true)]);
    lx.chat.messages.push(shell_message("shell-1"));
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(
        row_text(&grid, bar).contains(text::chat::THINKING_LABEL),
        "必须定位 assistant 而不是最后一条消息"
    );
}

/// A09：计划更新保留在会话 canonical plan 中，loading 行持续反映实际思考阶段。
#[test]
fn plan_changes_apply_on_the_next_frame() {
    let mut lx = streaming_lx("a1", vec![reasoning_step(0, true)]);
    lx.chat.plan = Some(plan(&[("旧任务", PlanStepView::InProgress)]));
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::THINKING_LABEL));
    assert_eq!(lx.chat.plan.as_ref().expect("plan").steps[0].0, "旧任务");

    lx.chat.plan = Some(plan(&[("新任务", PlanStepView::InProgress)]));
    assert_eq!(lx.chat.plan.as_ref().expect("plan").steps[0].0, "新任务");
    let (grid, bar) = draw_bar(&lx, 40);
    assert!(row_text(&grid, bar).contains(text::chat::THINKING_LABEL));
}

/// A10：新一轮沿用未完成计划数据（会话级 canonical plan），但 loading 显示真实阶段。
#[test]
fn new_turn_keeps_the_unfinished_plan() {
    let mut lx = streaming_lx("a2", vec![reasoning_step(0, true)]);
    lx.chat.plan = Some(plan(&[("修复输入框布局", PlanStepView::InProgress)]));
    assert!(lx.chat.plan.is_some());
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::THINKING_LABEL), "{row:?}");
    assert!(!row.contains("修复输入框布局"), "{row:?}");
}

/// A11：切会话后只读当前会话的 canonical plan（旧计划已清空时不显示）。
#[test]
fn session_switch_does_not_leak_previous_plan() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.plan = Some(plan(&[("上个会话的任务", PlanStepView::InProgress)]));
    lx.chat.reset_session_view();
    lx.chat.request = streaming_request("b1");
    lx.chat.status.streaming = true;
    lx.chat
        .messages
        .push(assistant("b1", "streaming", vec![text_step("答")]));
    let (grid, bar) = draw_bar(&lx, 40);
    let row = row_text(&grid, bar);
    assert!(!row.contains("上个会话的任务"), "{row:?}");
    assert!(row.contains(text::chat::LOADING_LABEL), "{row:?}");
}

/// Retrying overrides Todo / Thinking / Working and clears cleanly when retry ends.
#[test]
fn retrying_overrides_todo_and_clears_when_cleared() {
    let mut lx = streaming_lx("a1", vec![reasoning_step(0, true)]);
    lx.chat.plan = Some(plan(&[("修复输入框布局", PlanStepView::InProgress)]));
    lx.chat.set_retrying(1, 5, "timeout", 500);
    let (grid, bar) = draw_bar(&lx, 60);
    let row = row_text(&grid, bar);
    assert!(row.contains("Reconnecting... 1/5"), "{row:?}");
    assert!(!row.contains("修复输入框布局"), "{row:?}");

    lx.chat.set_retrying(2, 5, "http 429", 30_000);
    let (grid, bar) = draw_bar(&lx, 60);
    let row = row_text(&grid, bar);
    assert!(
        row.contains("Server is busy, reconnecting 2/5 (30s)"),
        "{row:?}"
    );

    // Compacting still takes priority over retry if compact is running.
    lx.compact.running = Some("op-1".into());
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(
        row_text(&grid, bar).contains(text::chat::COMPACTING_LABEL),
        "Compacting takes precedence over Reconnecting"
    );
    lx.compact.running = None;

    lx.chat.clear_retry();
    let (grid, bar) = draw_bar(&lx, 60);
    let row = row_text(&grid, bar);
    assert!(row.contains(text::chat::THINKING_LABEL), "{row:?}");
    assert!(!row.contains("Reconnecting"), "{row:?}");
    assert!(!row.contains("Server is busy"), "{row:?}");
}

#[test]
fn wide_reconnecting_label_does_not_leave_jump_bottom_residue() {
    let mut lx = streaming_lx("a1", vec![text_step("答")]);
    lx.chat.follow_bottom = false;
    lx.chat.set_retrying(2, 5, "http 429", 30_000);

    let (grid, bar) = draw_bar(&lx, 44);
    let narrow_row = row_text(&grid, bar);
    assert!(
        narrow_row.contains("Server is busy, reconnecting 2/5"),
        "{narrow_row:?}"
    );
    assert!(
        !narrow_row.contains("ottom"),
        "must not leave partial jump-to-bottom residue at width 44: {narrow_row:?}"
    );
    assert!(
        narrow_row.contains(text::LX_JUMP_BOTTOM),
        "must keep compact ↓ visible at width 44: {narrow_row:?}"
    );
    let narrow_btn = resolve_bar_layout(bar, &lx)
        .jump_rect
        .expect("compact jump rect");
    assert_eq!(narrow_btn.width, 1);
    assert_eq!(char_at_col(&grid, bar, narrow_btn.x), Some('↓'));
    assert_eq!(char_at_col(&grid, bar, narrow_btn.x - 1), Some(' '));

    let (grid, bar) = draw_bar(&lx, 52);
    let mid_row = row_text(&grid, bar);
    assert!(
        mid_row.contains("Server is busy, reconnecting 2/5 (30s)"),
        "{mid_row:?}"
    );
    assert!(
        !mid_row.contains("ottom"),
        "must not leave partial jump-to-bottom residue at width 52: {mid_row:?}"
    );
    assert!(
        mid_row.contains(text::LX_JUMP_BOTTOM),
        "must keep compact ↓ visible at width 52: {mid_row:?}"
    );
    let mid_btn = resolve_bar_layout(bar, &lx)
        .jump_rect
        .expect("compact jump rect");
    assert_eq!(mid_btn.width, 1);
    assert_eq!(char_at_col(&grid, bar, mid_btn.x), Some('↓'));
    assert_eq!(char_at_col(&grid, bar, mid_btn.x - 1), Some(' '));
}

/// 高优状态（Compacting / Reconnecting / Todo / Esc 待命）立即打破普通阶段驻留；清除后回到驻留阶段。
#[test]
fn high_priority_states_bypass_held_loading_phase() {
    let mut lx = streaming_lx("a1", vec![tool_step(0, ToolStatus::Running)]);
    // 模拟当前驻留在 Thinking（即使瞬时已是 RunningTools）。
    lx.chat.loading_display.phase = Some(crate::app::state::lx::chat::LoadingPhase::Thinking);
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(
        row_text(&grid, bar).contains(text::chat::THINKING_LABEL),
        "无高优状态时渲染驻留中的阶段文案"
    );

    // 1. Reconnecting 立即覆盖驻留。
    lx.chat.set_retrying(1, 3, "timeout", 500);
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains("Reconnecting... 1/3"));

    // 2. Compacting 立即覆盖 Reconnecting 与驻留。
    lx.compact.running = Some("op-1".into());
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains(text::chat::COMPACTING_LABEL));
    lx.compact.running = None;

    // 3. Esc 待命立即覆盖 Reconnecting / 驻留。
    lx.chat.stop_armed_at = Some(std::time::Instant::now());
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains(text::LX_CHAT_STOP_PHRASES[0]));

    // 全部清除后回到驻留中的 Thinking。
    lx.chat.stop_armed_at = None;
    lx.chat.clear_retry();
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains(text::chat::THINKING_LABEL));
}

// ===== 联网搜索与外部代理文案 =====

/// 带查询词的 `web_search` 工具步骤。
fn search_call(status: ToolStatus, queries: &[&str]) -> ToolCallView {
    use crate::app::state::{ToolDetailView, ToolSummary, WebSearchDetailView};
    ToolCallView {
        call_id: "call-web".into(),
        name: "web_search".into(),
        position: 0,
        arguments_json: "{}".into(),
        status,
        summary: Some(Box::new(ToolSummary::default())),
        error: None,
        result_json: None,
        detail: Some(Box::new(ToolDetailView::WebSearch(WebSearchDetailView {
            queries: queries.iter().map(|query| (*query).to_string()).collect(),
            search_type: "auto".into(),
            num_results: 8,
            provider: None,
            result: Vec::new(),
            result_more: 0,
            duration_ms: None,
            truncated: false,
        }))),
        model_output: None,
    }
}

#[test]
fn running_web_search_wins_over_the_generic_running_tools_label() {
    let lx = streaming_lx(
        "assistant",
        vec![AssistantStepView::Tool {
            position: 0,
            call: search_call(ToolStatus::Running, &["ratatui 0.29", "tokio 1.40"]),
        }],
    );
    assert_eq!(
        activity_label(&lx).text(),
        "Searching the web: \"ratatui 0.29\" (+1 more)"
    );
    let lx = streaming_lx(
        "assistant",
        vec![AssistantStepView::Tool {
            position: 0,
            call: search_call(ToolStatus::Pending, &["ratatui 0.29"]),
        }],
    );
    assert_eq!(
        activity_label(&lx).text(),
        "Searching the web: \"ratatui 0.29\""
    );
}

#[test]
fn web_search_without_parsed_queries_falls_back_to_the_plain_label() {
    let mut call = search_call(ToolStatus::Running, &[]);
    call.detail = None;
    let lx = streaming_lx(
        "assistant",
        vec![AssistantStepView::Tool { position: 0, call }],
    );
    assert_eq!(activity_label(&lx).text(), text::chat::SEARCHING_WEB_LABEL);
}

#[test]
fn finished_web_search_does_not_claim_the_status_bar() {
    let lx = streaming_lx(
        "assistant",
        vec![
            AssistantStepView::Tool {
                position: 0,
                call: search_call(ToolStatus::Completed, &["ratatui 0.29"]),
            },
            AssistantStepView::Part {
                position: 1,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: String::new(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            },
        ],
    );
    assert_eq!(
        activity_label(&lx).text(),
        text::chat::LOADING_LABEL,
        "工具已结算：不再显示联网搜索文案"
    );
}

#[test]
fn idle_main_with_running_external_agents_shows_count_and_esc_stop_hint() {
    use crate::app::state::ExternalAgentRunView;
    use crate::chat::hybrid::ExternalAgentStatus;

    let make_run = |id: &str| ExternalAgentRunView {
        agent_id: id.into(),
        provider: "opencode".into(),
        acp_session_id: format!("ses_{id}"),
        title: "Task".into(),
        cwd: "/tmp".into(),
        model: None,
        status: ExternalAgentStatus::Running,
        started_at_ms: 0,
        last_active_at_ms: None,
        completed_at_ms: None,
        live_activity: None,
        last_report: None,
        error_message: None,
        chat: LxChat::new(),
        available_models: Vec::new(),
        waiting_interaction: None,
        wait_pending_delivery: true,
    };

    let mut lx = Lx::new();
    lx.external_agents.runs.push(make_run("ext_1"));
    assert!(loading_visible(&lx));

    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains("Running 1 external agent..."));

    lx.external_agents.runs.push(make_run("ext_2"));
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains("Running 2 external agents..."));

    lx.chat.main_stopped = true;
    lx.chat.stop_armed_at = Some(std::time::Instant::now());
    assert!(loading_visible(&lx));
    let (grid, bar) = draw_bar(&lx, 60);
    assert!(row_text(&grid, bar).contains(text::LX_CHAT_STOP_PHRASES[0]));
}
