//! T5.1 / T5.2 端到端编排测试（用例 E 与用例 F）：
//! - 用例 E：同一父轮中夹杂 `read` 的重复 `list_agents` 相同快照去重，真实状态变化不被抑制；
//! - 用例 F：Explorer `quick` 档位（5 提醒 / 8 封顶 / 9 无工具总结）触顶后禁用工具面并标 `step_limit`。

use super::*;
use crate::chat::agent::{AgentRole, ExplorerThoroughness};
use crate::chat::events::{ChatRequest, ModelItem, PromptCacheOptions, RequestPurpose};

#[tokio::test]
async fn case_f_quick_explorer_stops_after_step_cap_disables_tools_and_marks_partial() {
    let fixture = Fixture::new("explorer-quick-cap");
    // 构造 9 步脚本：前 8 步每次读取不同文件（不触发相同调用 doom_loop），第 9 步产出无工具最终总结。
    let mut steps = Vec::new();
    for i in 0..8 {
        let args = format!(r#"{{"path":"file_{i}.rs"}}"#);
        let cid = format!("c-{i}");
        steps.push(tool_calls(
            &[(cid.as_str(), "read", args.as_str(), 0)],
            None,
        ));
    }
    steps.push(final_response(
        "Partial report: inspected 8 times; uncovered: tests/.",
        None,
    ));

    let script = Script::new(steps, StopReason::Complete);
    let mcp = crate::mcp::McpToolSnapshot::default();
    let tools = crate::chat::tools::turn_tools_for_subagent_model(
        crate::chat::agent::ToolSurface::Explorer,
        crate::config::subagents::RoleCapabilities::default(),
        &mcp,
        None,
        None,
    );
    let request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("find root cause".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(AgentRole::Explorer),
        system_prompt: Some("explorer".into()),
        tools: Arc::new(tools),
        cache: PromptCacheOptions::default(),
    };
    let ctx = ModelContext::new(request, fixture.path())
        .with_subagent_depth(1, 2)
        .with_explorer_budget(ExplorerThoroughness::Quick);

    let host = RecordingHost::new();
    let summary = run_agent_turn(
        ctx,
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(summary.partial_reason.as_deref(), Some("step_limit"));
    assert_eq!(
        script.request_count(),
        9,
        "quick 档位：8 步工具探索 + 1 步无工具总结 = 9 次采样"
    );
    // 验证第 9 次请求发给模型时的工具列表已被显式清空。
    let req_tool_counts: Vec<usize> = script
        .captured_requests()
        .iter()
        .map(|r| r.tools.len())
        .collect();
    assert!(req_tool_counts[0] > 0, "前 8 步应暴露 Explorer 工具");
    assert_eq!(
        *req_tool_counts.last().expect("last req"),
        0,
        "第 9 步无工具总结必须冻结空工具面"
    );
}

#[tokio::test]
async fn case_e_repeated_list_agents_interleaved_with_reads_dedups_identical_snapshot() {
    let fixture = Fixture::new("list-agents-dedup");
    let read_args = r#"{"path":"."}"#.to_string();
    let list_args = "{}".to_string();
    // 步骤：list_agents -> read -> list_agents（相同快照，应去重压缩）-> list_agents（状态变化，应返回新快照）-> 收尾。
    let script = Script::new(
        vec![
            tool_calls(&[("l1", "list_agents", &list_args, 0)], None),
            tool_calls(&[("r1", "read", &read_args, 0)], None),
            tool_calls(&[("l2", "list_agents", &list_args, 0)], None),
            tool_calls(&[("l3", "list_agents", &list_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let snap_running = crate::chat::agent::SubagentOutcome::Listed {
        agents: vec![crate::chat::agent::AgentListItemView {
            agent_id: "sub-1".into(),
            nickname: Some("Curie".into()),
            agent_path: Some("/root/curie".into()),
            role: AgentRole::Explorer,
            title: "Scan".into(),
            status: "running".into(),
            stopped_by_user: false,
            queued_count: 0,
            private_tail: None,
        }],
    };
    let snap_done = crate::chat::agent::SubagentOutcome::Listed {
        agents: vec![crate::chat::agent::AgentListItemView {
            agent_id: "sub-1".into(),
            nickname: Some("Curie".into()),
            agent_path: Some("/root/curie".into()),
            role: AgentRole::Explorer,
            title: "Scan".into(),
            status: "completed".into(),
            stopped_by_user: false,
            queued_count: 0,
            private_tail: None,
        }],
    };
    let host = RecordingHost::new().with_subagent_results(vec![
        Ok(snap_running.clone()),
        Ok(snap_running),
        Ok(snap_done),
    ]);
    let mcp = crate::mcp::McpToolSnapshot::default();
    let tools = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );
    let request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("check progress".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("main".into()),
        tools: Arc::new(tools),
        cache: PromptCacheOptions::default(),
    };
    let ctx = ModelContext::new(request, fixture.path()).with_subagent_depth(0, 2);
    let summary = run_agent_turn(
        ctx,
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let last_items = script.items_of(script.request_count() - 1);
    let mut list_outputs = Vec::new();
    for item in &last_items {
        if let ModelItem::ToolResult {
            call_id, content, ..
        } = item
            && call_id.starts_with('l')
        {
            list_outputs.push((call_id.as_str(), content.as_str()));
        }
    }
    assert_eq!(list_outputs.len(), 3);
    assert!(list_outputs[0].1.contains("running"));
    assert!(
        list_outputs[1].1.contains("unchanged") && !list_outputs[1].1.contains("Curie"),
        "第二次相同快照即使夹杂 read 也必须压缩去重: {:?}",
        list_outputs[1]
    );
    assert!(
        list_outputs[2].1.contains("completed"),
        "状态真实变化时必须返回新快照: {:?}",
        list_outputs[2]
    );
}

#[tokio::test]
async fn plan_mode_disallowed_exec_command_reports_plan_mode_error_not_subagent_unavailable() {
    let fixture = Fixture::new("plan-exec-error");
    let script = Script::new(
        vec![
            tool_calls(
                &[("c1", "exec_command", r#"{"cmd":"rustc --version"}"#, 0)],
                None,
            ),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let mcp = crate::mcp::McpToolSnapshot::default();
    let all = crate::chat::tools::turn_tools_with_subagents_for_model(
        crate::chat::agent::ToolSurface::Main,
        &mcp,
        None,
        None,
    );
    let plan_tools = crate::chat::tools::filter_tools_for_work_mode(
        all,
        crate::chat::work_mode::WorkMode::Plan,
        false,
        &mcp,
    );
    let request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("check rustc".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("plan".into()),
        tools: Arc::new(plan_tools),
        cache: PromptCacheOptions::default(),
    };
    let ctx = ModelContext::new(request, fixture.path()).with_work_mode(
        crate::chat::work_mode::WorkMode::Plan,
        1,
        Vec::new(),
    );
    let summary = run_agent_turn(
        ctx,
        host,
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);

    let items = script.items_of(1);
    let result_text = items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id, content, ..
            } if call_id == "c1" => Some(content.as_str()),
            _ => None,
        })
        .expect("exec_command tool result");
    assert!(
        !result_text.contains(crate::chat::agent::UNAVAILABLE_CODE),
        "Plan 模式拦截 exec_command 绝不能误报 subagent tools unavailable: {result_text}"
    );
    assert!(
        result_text.contains("Plan mode") && result_text.contains("inspect_command"),
        "应提示 Plan 模式不可用并引导使用 inspect_command: {result_text}"
    );

    // enter_plan 描述应明确告知单独调用，避免与 ask 同批被取消。
    let enter_plan_spec = crate::chat::tools::available_tools()
        .iter()
        .find(|spec| spec.name == crate::chat::work_mode::ENTER_PLAN_TOOL)
        .expect("enter_plan spec");
    assert!(
        enter_plan_spec.description.contains("alone"),
        "enter_plan 描述应提醒单独调用：{}",
        enter_plan_spec.description
    );
}
