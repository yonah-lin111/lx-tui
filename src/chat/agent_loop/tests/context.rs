//! 当前轮上下文的累计语义（对应 design §7.3 第二段与 G6 的“当前轮不丢步骤”）。
//!
//! 断言的是一件事：本轮在工具之间多次采样时，`ModelContext` 必须把**历史里已回放的
//! 成对调用**与**本轮刚发生的调用/结果**都保留在同一份 items 里，不从 DB 重新装配。

use super::*;
use crate::chat::context::MAX_TOOL_RESULT_REPLAY_BYTES;

/// 初始请求已含一段历史（含一对已完成工具）+ 末尾当前用户消息。
fn context_with_history(cwd: &Path) -> ModelContext {
    ModelContext::new(
        ChatRequest {
            turns: Vec::new(),
            items: vec![
                ModelItem::UserText("历史问".into()),
                ModelItem::AssistantText("历史答前".into()),
                ModelItem::AssistantToolCall {
                    call_id: "call_history".into(),
                    name: "read".into(),
                    input: serde_json::json!({"path": "old.txt"}),
                    provider_metadata_json: None,
                },
                ModelItem::ToolResult {
                    call_id: "call_history".into(),
                    content: "old content".into(),
                    is_error: false,
                    images: Vec::new(),
                },
                ModelItem::AssistantText("历史答后".into()),
                ModelItem::UserText("本轮问".into()),
            ],
            model: crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example".into(),
                variant: None,
            },
            variant_params: None,
            purpose: crate::chat::events::RequestPurpose::Chat,
            system_prompt: None,
            tools: std::sync::Arc::new(Vec::new()),
            cache: Default::default(),
        },
        cwd.to_path_buf(),
    )
}

/// 本轮发生 call/result 后，下一次采样仍保留历史成对项 + 本轮成对项（顺序不乱）。
#[tokio::test]
async fn current_turn_keeps_history_pairs_and_appends_new_ones() {
    let fixture = Fixture::new("context-accumulate");
    let write_args = r#"{"path":"fresh.txt","content":"v"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("call_now", "write", &write_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context_with_history(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let items = script.items_of(1);
    // 历史前缀原样保留（含历史成对项）。
    let ids: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            ModelItem::AssistantToolCall { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        ids,
        vec!["call_history", "call_now"],
        "历史调用在前、本轮调用追加在后"
    );
    let results: Vec<&str> = items
        .iter()
        .filter_map(|item| match item {
            ModelItem::ToolResult { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(results, vec!["call_history", "call_now"]);
    // 每个结果都紧跟其调用（成对相邻，无 orphan）。
    for (index, item) in items.iter().enumerate() {
        if let ModelItem::ToolResult { call_id, .. } = item {
            let at = items
                .iter()
                .position(|candidate| {
                    matches!(candidate, ModelItem::AssistantToolCall { call_id: id, .. } if id == call_id)
                })
                .expect("call present");
            assert_eq!(at + 1, index, "结果必须紧邻其调用: {call_id}");
        }
    }
    // 历史正文仍按原顺序在原位。
    assert!(matches!(&items[0], ModelItem::UserText(text) if text == "历史问"));
    assert!(matches!(&items[5], ModelItem::UserText(text) if text == "本轮问"));
}

/// 冻结的系统提示（环境快照 + compact 摘要）必须原样进入**每一次**采样。
///
/// 回归：`next_request` 曾把 `system_prompt` 写成 `None`，transport 于是现场重采集，
/// compact 摘要与冻结环境全部丢失。
#[tokio::test]
async fn frozen_system_prompt_is_reused_by_every_sampling() {
    let fixture = Fixture::new("context-frozen-prompt");
    let mut request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("do it".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "example".into(),
            model: "example".into(),
            variant: None,
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::Chat,
        system_prompt: Some("FROZEN PROMPT WITH COMPACT SUMMARY".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    request.turns.push(crate::chat::events::ChatTurn {
        role: "user".into(),
        text: "do it".into(),
        reasoning_metadata: None,
    });
    let write_args = r#"{"path":"fresh.txt","content":"v"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("call_now", "write", &write_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        ModelContext::new(request, fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(script.request_count(), 2, "一次工具轮 + 一次收尾采样");
    assert_eq!(
        script.system_prompts(),
        vec![
            Some("FROZEN PROMPT WITH COMPACT SUMMARY".into()),
            Some("FROZEN PROMPT WITH COMPACT SUMMARY".into()),
        ],
        "每一次采样都必须复用 turn 创建时冻结的系统提示"
    );
}

/// 本轮 read 结果受 50 KiB 输出上限保护：进入下一次采样时完整保留，不再被回放层二次截断。
#[tokio::test]
async fn current_turn_read_result_stays_inside_replay_budget() {
    let fixture = Fixture::new("context-read-budget");
    // 每行 60 字符 × 4000 行 ≈ 240 KiB；read 默认取 2000 行仍超 50 KiB。
    let line = "x".repeat(59);
    let big = format!("{line}\n").repeat(4_000);
    std::fs::write(fixture.path().join("big.txt"), &big).expect("write fixture file");
    let read_args = r#"{"path":"big.txt"}"#.to_string();
    let script = Script::new(
        vec![
            tool_calls(&[("call_big", "read", &read_args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let content = script
        .items_of(1)
        .into_iter()
        .find_map(|item| match item {
            ModelItem::ToolResult { content, .. } => Some(content),
            _ => None,
        })
        .expect("read result present");
    assert!(
        content.len() < MAX_TOOL_RESULT_REPLAY_BYTES,
        "read result must already fit the replay budget: {}",
        content.len()
    );
    assert!(
        content.contains("more lines available with offset="),
        "read itself must report paging: {content}"
    );
    assert!(
        !content.ends_with("[truncated]"),
        "read must not be truncated again by the replay layer"
    );
}

/// 直接调用累计接口：结果截断口径与历史装配一致（同一常量、同一标记）。
#[test]
fn push_tool_result_uses_the_same_replay_limit() {
    let mut context = context_helper();
    let oversized = "y".repeat(MAX_TOOL_RESULT_REPLAY_BYTES + 1);
    context.push_tool_result("call_x", oversized, false, Vec::new());
    let ModelItem::ToolResult {
        content,
        call_id,
        is_error,
        ..
    } = context.items().last().cloned().expect("result appended")
    else {
        panic!("expected tool result item");
    };
    assert_eq!(call_id, "call_x");
    assert!(!is_error);
    assert!(content.len() <= MAX_TOOL_RESULT_REPLAY_BYTES);
    assert!(content.ends_with("[truncated]"));
}

/// 空上下文（累计接口直测用）。
fn context_helper() -> ModelContext {
    ModelContext::new(
        ChatRequest {
            turns: Vec::new(),
            items: Vec::new(),
            model: crate::db::chat::ModelSnapshot {
                provider: "example".into(),
                model: "example".into(),
                variant: None,
            },
            variant_params: None,
            purpose: crate::chat::events::RequestPurpose::Chat,
            system_prompt: None,
            tools: std::sync::Arc::new(Vec::new()),
            cache: Default::default(),
        },
        std::env::temp_dir(),
    )
}

/// `set_cwd` 立即更新上下文工作区路径。
#[test]
fn set_cwd_updates_context_cwd() {
    let mut context = context_helper();
    let next = context.cwd().join("nested-workspace");
    assert_ne!(context.cwd(), next.as_path());
    context.set_cwd(next.clone());
    assert_eq!(context.cwd(), next.as_path());
}

/// 冷启动二次刷新 MCP 快照时，不得重复追加已就绪 server 的工具声明与 `## MCP servers` 段，
/// 且必须把新就绪 server 的工具与指令段合并到位。
#[test]
fn replace_mcp_snapshot_does_not_duplicate_ready_server_tools() {
    let mut ctx = context_helper();
    let tool_entry = |server: &str, tool: &str| crate::mcp::McpToolEntry {
        server: server.into(),
        raw_name: tool.into(),
        qualified: format!("mcp__{server}__{tool}"),
        description: format!("{server} {tool}"),
        parameters: serde_json::json!({"type": "object"}),
        read_only_hint: true,
        destructive_hint: false,
    };
    let initial = crate::mcp::McpToolSnapshot::for_test_with_servers(
        vec![crate::mcp::ServerSnapshot {
            name: "codegraph".into(),
            instructions: Some("codegraph guidance".into()),
            has_resources: false,
        }],
        vec![tool_entry("codegraph", "explore")],
    );
    ctx.replace_mcp_snapshot(&initial);

    let refreshed = crate::mcp::McpToolSnapshot::for_test_with_servers(
        vec![
            crate::mcp::ServerSnapshot {
                name: "codebase_memory".into(),
                instructions: Some("cbm guidance".into()),
                has_resources: false,
            },
            crate::mcp::ServerSnapshot {
                name: "codegraph".into(),
                instructions: Some("codegraph guidance".into()),
                has_resources: false,
            },
        ],
        vec![
            tool_entry("codebase_memory", "search_graph"),
            tool_entry("codegraph", "explore"),
        ],
    );
    ctx.replace_mcp_snapshot(&refreshed);

    let req = ctx.next_request();
    let names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names
            .iter()
            .filter(|&&n| n == "mcp__codegraph__explore")
            .count(),
        1,
        "codegraph tool must not be duplicated: {names:?}"
    );
    assert_eq!(
        names
            .iter()
            .filter(|&&n| n == "mcp__codebase_memory__search_graph")
            .count(),
        1,
        "newly ready codebase_memory tool must be merged: {names:?}"
    );
    let prompt = req.system_prompt.as_deref().unwrap_or_default();
    assert_eq!(
        prompt.matches("## MCP servers").count(),
        1,
        "system prompt must contain exactly one MCP servers section"
    );
    assert!(prompt.contains("### codegraph"));
    assert!(prompt.contains("### codebase_memory"));
    assert!(prompt.contains("cbm guidance"));
}

/// Explorer 步数触顶调用 `disable_all_tools()` 后，`next_request().declared_tools()` 必须为空，
/// 不得因 `tools.is_empty()` 回退重新序列化角色默认工具，且记账用途仍归属 Subagent。
#[test]
fn disable_all_tools_prevents_wire_fallback_for_subagent() {
    let mut ctx = context_helper();
    ctx.request.purpose =
        crate::chat::events::RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer);
    ctx.request.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
        crate::chat::agent::ToolSurface::Explorer,
    ));
    assert!(!ctx.next_request().declared_tools().is_empty());

    ctx.disable_all_tools();
    let req = ctx.next_request();
    assert_eq!(
        req.purpose,
        crate::chat::events::RequestPurpose::SubagentFinalSummary
    );
    assert!(req.declared_tools().is_empty());
    assert!(!req.includes_tools());
    assert_eq!(
        crate::chat::usage_recorder::resolve_purpose(
            &crate::chat::client::StreamLog::default(),
            &req
        ),
        crate::db::usage::UsagePurpose::Subagent
    );
}

/// 无实测锚点时，`estimated_tokens()` 必须把冻结工具 schema 的体积计入估算。
#[test]
fn estimated_tokens_includes_tool_schemas() {
    let mut ctx_no_tools = context_helper();
    ctx_no_tools.request.purpose = crate::chat::events::RequestPurpose::CompactSummary;
    ctx_no_tools.request.system_prompt = Some("sys".into());
    let base = ctx_no_tools.estimated_tokens();

    let mut ctx_with_tools = context_helper();
    ctx_with_tools.request.system_prompt = Some("sys".into());
    ctx_with_tools.request.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
        crate::chat::agent::ToolSurface::Main,
    ));
    let with_tools = ctx_with_tools.estimated_tokens();
    assert!(
        with_tools > base + 500,
        "tool schemas must noticeably increase estimated_tokens: base={base}, with_tools={with_tools}"
    );
    ctx_with_tools.disable_all_tools();
    assert_eq!(
        ctx_with_tools.estimated_tokens(),
        base,
        "disable_all_tools must exclude fallback tool schemas from estimated_tokens"
    );
}

#[test]
fn replace_mcp_snapshot_keeps_plan_mode_tools_constant() {
    let mut ctx = context_helper();
    ctx.work_mode = crate::chat::work_mode::WorkMode::Plan;
    ctx.request.purpose = crate::chat::events::RequestPurpose::Chat;
    let snap = crate::mcp::McpToolSnapshot::for_test(vec![crate::mcp::McpToolEntry {
        server: "ssh".into(),
        raw_name: "exec".into(),
        qualified: "mcp__ssh__exec".into(),
        description: "write tool".into(),
        parameters: serde_json::json!({"type": "object"}),
        read_only_hint: false,
        destructive_hint: true,
    }]);
    ctx.replace_mcp_snapshot(&snap);
    let names: Vec<&str> = ctx.request.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(
        names.contains(&"mcp__ssh__exec"),
        "Plan mode must keep tools array identical to Build mode for cache stability: {names:?}"
    );
}

/// 冷启动 `replace_mcp_snapshot` 合并后超过延迟阈值时，必须尊重延迟模式（只保留 always_load + mcp_search + mcp_call）。
#[test]
fn replace_mcp_snapshot_honors_deferred_mode_on_cold_start() {
    let mut ctx = context_helper();
    let make = |server: &str, tool: &str| crate::mcp::McpToolEntry {
        server: server.into(),
        raw_name: tool.into(),
        qualified: format!("mcp__{server}__{tool}"),
        description: format!("{server} {tool}"),
        parameters: serde_json::json!({"type": "object"}),
        read_only_hint: true,
        destructive_hint: false,
    };
    let mut tools = vec![make("codegraph", "codegraph_explore")];
    for i in 0..10 {
        tools.push(make("ssh-manager", &format!("op_{i}")));
    }
    let snap = crate::mcp::McpToolSnapshot::for_test(tools)
        .with_always_load_servers(["codegraph".to_string()])
        .with_defer_threshold(8);
    ctx.replace_mcp_snapshot(&snap);

    let req = ctx.next_request();
    let names: Vec<&str> = req.tools.iter().map(|t| t.name.as_str()).collect();
    assert!(names.contains(&"mcp__codegraph__codegraph_explore"));
    assert!(names.contains(&"mcp_search"));
    assert!(names.contains(&"mcp_call"));
    assert!(
        !names.contains(&"mcp__ssh-manager__op_0"),
        "cold-start replace_mcp_snapshot must not dump deferred tools into request.tools"
    );
}

#[test]
fn estimate_input_breakdown_tracks_seven_buckets_summary_shift_and_sentinel_privacy() {
    use crate::chat::events::{ChatRequest, ModelImage, ModelItem, RequestPurpose};
    use crate::db::chat::ModelSnapshot;

    let sentinel = "SENTINEL_SECRET_PROMPT_DO_NOT_LEAK_94821";
    let mut req = ChatRequest {
        turns: Vec::new(),
        items: vec![
            ModelItem::UserText(format!("<compact_summary>{sentinel}</compact_summary>")),
            ModelItem::UserText("hello user question".into()),
            ModelItem::AssistantSignedText {
                text: "assistant answer".into(),
                provider_metadata_json: "opaque-sig-should-not-count".into(),
            },
            ModelItem::AssistantToolCall {
                call_id: "c1".into(),
                name: "read".into(),
                input: serde_json::json!({"path": sentinel}),
                provider_metadata_json: None,
            },
            ModelItem::ToolResult {
                call_id: "c1".into(),
                content: "tool result body".into(),
                is_error: false,
                images: vec![ModelImage {
                    mime: "image/png".into(),
                    bytes: std::sync::Arc::new(vec![1, 2, 3, 4]),
                }],
            },
        ],
        model: ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some(format!("System rules {sentinel}")),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };

    // 1. 无 has_compact_prompt 时，手写同名标签不得算进 summary（归入 user_context）。
    let ctx_no_summary = ModelContext::new(req.clone(), std::path::PathBuf::from("/tmp"));
    let before_est = ctx_no_summary.estimated_tokens();
    let next_req = ctx_no_summary.next_request();
    let b0 = ctx_no_summary.estimate_input_breakdown(&next_req);
    assert_eq!(b0.summary, 0, "user-typed tag must not count as summary");
    assert!(b0.system > 0);
    assert!(b0.tool_definitions > 0);
    assert!(b0.user_context > 0);
    assert!(b0.assistant > 0);
    assert!(b0.tool_calls > 0);
    assert!(b0.tool_results > 0);
    assert!(b0.media_incomplete, "tool image must set media_incomplete");
    assert_eq!(
        ctx_no_summary.estimated_tokens(),
        before_est,
        "estimated_tokens must remain unchanged"
    );

    // 哨兵串绝不泄漏到估算 JSON。
    let json = b0.to_json().expect("json");
    assert!(
        !json.contains(sentinel),
        "sentinel leaked into json: {json}"
    );

    // 2. has_compact_prompt=true 时 items[0] 计入 summary；Hook 前插后索引同步右移，仍精确计入 summary。
    req.items[0] = ModelItem::UserText("real persisted summary".repeat(4));
    let mut ctx_with_summary =
        ModelContext::new(req, std::path::PathBuf::from("/tmp")).with_initial_compact_summary(true);
    let r1 = ctx_with_summary.next_request();
    let b1 = ctx_with_summary.estimate_input_breakdown(&r1);
    assert!(b1.summary > 0);

    // 模拟在仅含 summary 项前插入 Hook 上下文：initial_summary_index 应从 0 平移到 1。
    let mut ctx_shift = ModelContext::new(
        ChatRequest {
            items: vec![ModelItem::UserText("real persisted summary".repeat(4))],
            ..ctx_with_summary.next_request()
        },
        std::path::PathBuf::from("/tmp"),
    )
    .with_initial_compact_summary(true);
    let r1_shift = ctx_shift.next_request();
    let b1_shift = ctx_shift.estimate_input_breakdown(&r1_shift);
    ctx_shift.insert_hook_context_before_last_user("hook injected prefix".into());
    assert_eq!(ctx_shift.initial_summary_index, Some(1));
    let r2 = ctx_shift.next_request();
    let b2 = ctx_shift.estimate_input_breakdown(&r2);
    assert_eq!(
        b2.summary, b1_shift.summary,
        "summary bucket must follow shifted index"
    );

    // 3. 正式前缀替换后：旧 summary 清除，仅新 summary 计一次。
    ctx_with_summary.apply_completed_prefix_compact(
        "new compact summary".into(),
        "gpt-5".into(),
        2,
        0,
    );
    let r3 = ctx_with_summary.next_request();
    let b3 = ctx_with_summary.estimate_input_breakdown(&r3);
    assert!(b3.summary > 0);
    assert_eq!(ctx_with_summary.initial_summary_index, None);
}
