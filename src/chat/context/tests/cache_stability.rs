//! Prompt Cache 前缀稳定性：历史轮字节不随当前轮环境变化、四协议多轮前缀逐字节一致与策略保留。

use serde_json::Value;

use super::*;

fn assembly_with(
    messages: &[ChatMessage],
    draft: &str,
    environment: &str,
    runtime_summary: Option<&str>,
    permission_switches: &[crate::db::chat::PermissionSwitchRecord],
) -> Assembly {
    super::super::assemble(&crate::chat::AssemblyInput {
        messages,
        draft,
        draft_attachments: &[],
        model: &crate::db::chat::ModelSnapshot {
            provider: "example".into(),
            model: "m".into(),
            variant: None,
        },
        context_limit: Some(200_000),
        output_limit: Some(4096),
        variant_params: None,
        compact: None,
        model_identity: Some("<model_identity>m</model_identity>"),
        environment: Some(environment),
        instructions: Some("<instructions>rules</instructions>"),
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches,
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary,
        supports_image_input: true,
        current_user_sequence: None,
    })
}

fn assembly(messages: &[ChatMessage], draft: &str, environment: &str) -> Assembly {
    assembly_with(messages, draft, environment, None, &[])
}

/// 历史轮的 `<turn_context>` 与消息项逐字节稳定；当前轮环境只影响尾部。
#[test]
fn historical_turn_bytes_do_not_depend_on_current_environment() {
    let mut user = message("m1", 0, 0, "user", "complete", "old question");
    user.turn_context = Some("<environment_context>old</environment_context>".into());
    let assistant = message("m2", 1, 0, "assistant", "complete", "old answer");
    let messages = vec![user, assistant];

    let first = assembly(
        &messages,
        "new question",
        "<environment_context>new A</environment_context>",
    );
    let second = assembly(
        &messages,
        "new question",
        "<environment_context>new B</environment_context>",
    );

    // 当前轮上下文之前的所有项（环境 + 旧问答）必须完全相等。
    let stable_len = first.request.items.len() - 2;
    assert!(stable_len > 0);
    assert_eq!(
        first.request.items[..stable_len],
        second.request.items[..stable_len]
    );
    assert_eq!(
        first.request.items[0],
        ModelItem::UserText("<environment_context>old</environment_context>".into())
    );
    assert_eq!(
        first.request.items[1],
        ModelItem::UserText("old question".into())
    );
    assert_ne!(
        first.request.items[stable_len..],
        second.request.items[stable_len..]
    );
    // 系统提示不再内联环境快照：tools + system 前缀在轮间保持稳定。
    assert!(!first.system_prompt.contains("<environment_context>"));
}

/// v34 落库的模型文本优先于 UI 结果 JSON，保证跨轮回放逐字节一致。
#[test]
fn tool_replay_prefers_persisted_model_output() {
    let mut record = tool(
        0,
        "call-1",
        "read",
        "completed",
        r#"{"path":"a.rs"}"#,
        Some(r#"{"content":"raw","diff":"ui only"}"#),
        None,
    );
    record.model_output = Some("file a.rs\nline 1".into());
    let mut assistant = message("m2", 1, 0, "assistant", "complete", "done");
    assistant.tools = vec![record];
    let user = message("m1", 0, 0, "user", "complete", "look");
    let result = assembly(&[user, assistant], "next", "<env/>");
    assert!(
        result.request.items.iter().any(|item| matches!(
            item,
            ModelItem::ToolResult { content, .. } if content == "file a.rs\nline 1"
        )),
        "必须回放 model_output"
    );
}

/// P2-5：`model_output` 已包含 `[image omitted:` 时不得再重复加载图片并二次追加占位。
#[test]
fn tool_replay_does_not_duplicate_image_omitted_note() {
    let mut record = tool(
        0,
        "call-img",
        "read",
        "completed",
        r#"{"path":"img.png"}"#,
        Some(r#"{"image":{"path":"/nonexistent/img.png","mime":"image/png"}}"#),
        None,
    );
    record.model_output =
        Some("image read\n[image omitted: this model does not support image input]".into());
    let mut assistant = message("a1", 1, 0, "assistant", "complete", "done");
    assistant.tools = vec![record];
    let user = message("u1", 0, 0, "user", "complete", "look");
    let result = super::super::assemble(&crate::chat::AssemblyInput {
        messages: &[user, assistant],
        draft: "next",
        draft_attachments: &[],
        model: &model(),
        context_limit: None,
        output_limit: None,
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: false,
        current_user_sequence: None,
    });
    let tool_content = result
        .request
        .items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .expect("tool result");
    assert_eq!(tool_content.matches("[image omitted:").count(), 1);
    assert!(!tool_content.contains("[image no longer available]"));
}

/// `ModelContext::next_request()` 与 `shrink_once()` 必须保留 `cache` 策略。
#[test]
fn next_request_and_shrink_once_preserve_prompt_cache_options() {
    let history = two_complete_turns();
    let mut assembled = assembly(
        &history,
        "third",
        "<environment_context><cwd>/w</cwd></environment_context>",
    );
    assembled.request = assembled
        .request
        .with_prompt_cache_policy("sess-cache", true, true, true);
    let expected_cache = assembled.request.cache.clone();

    let shrunk = super::super::shrink_once(&assembled).expect("shrink_once");
    assert_eq!(shrunk.cache, expected_cache);

    let ctx = crate::chat::agent_loop::ModelContext::new(
        assembled.request,
        std::path::PathBuf::from("/w"),
    );
    let mut req = assembled_request_via_loop(ctx);
    assert_eq!(req.cache, expected_cache);
    req.cache.explicit_breakpoints = false;
    assert_ne!(req.cache, expected_cache);
}

fn assembled_request_via_loop(
    ctx: crate::chat::agent_loop::ModelContext,
) -> crate::chat::events::ChatRequest {
    let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
    let sink = captured.clone();
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    struct NoopHost;
    impl crate::chat::agent_loop::AgentHost for NoopHost {
        fn send(&mut self, request: crate::chat::agent_loop::AgentHostRequest) {
            if let crate::chat::agent_loop::AgentHostRequest::HasPendingSteers { reply } = request {
                let _ = reply.send(false);
            }
        }
    }
    struct NoopExec;
    impl crate::chat::agent_loop::ToolExecutor for NoopExec {
        async fn execute(
            &self,
            _: &std::path::Path,
            _: &crate::chat::agent_loop::ReadyToolCall,
        ) -> crate::chat::tools::ToolExecutionResult {
            unreachable!()
        }
    }
    let (_tx, rx) = tokio::sync::watch::channel(false);
    rt.block_on(crate::chat::agent_loop::run_agent_turn(
        ctx,
        NoopHost,
        NoopExec,
        move |req, _| {
            *sink.lock().expect("lock") = Some(req);
            std::future::ready(crate::chat::client::StreamOutcome {
                deltas: vec![crate::chat::events::ChatDelta::ResponseFinished {
                    stop: crate::chat::events::ModelStepStop::Final,
                }],
                stop: crate::chat::events::StopReason::Complete,
                metrics: Default::default(),
            })
        },
        rx,
    ));
    captured
        .lock()
        .expect("lock")
        .take()
        .expect("captured request")
}

/// 多轮（Turn 1 含 2 次工具 -> Turn 2 环境不变 -> Turn 3 权限/运行时变更）在四类 transport 上
/// 维持 `tools`、`system` 与历史消息前缀逐字节一致。
#[test]
fn multi_turn_wire_prefix_stays_byte_identical_across_all_four_transports() {
    let env_v1 = "<environment_context version=\"lx-18\">\n<cwd>/w</cwd>\n<sandbox mode=\"workspace-write\" />\n</environment_context>";
    let env_v2 = "<environment_context version=\"lx-18\">\n<cwd>/w</cwd>\n<sandbox mode=\"read-only\" />\n</environment_context>";

    // Turn 1
    let a1 = assembly_with(&[], "inspect two files", env_v1, None, &[]);
    assert!(a1.turn_context.is_some());

    let mut u1 = message("u1", 0, 0, "user", "complete", "inspect two files");
    u1.turn_context = a1.turn_context.clone();
    let mut t1 = tool(
        1,
        "call_1",
        "read",
        "completed",
        r#"{"path":"a.rs"}"#,
        Some(r#"{"tool":"read","content":"1: a"}"#),
        None,
    );
    t1.model_output = Some("1: a".into());
    let mut t2 = tool(
        2,
        "call_2",
        "search",
        "completed",
        r#"{"pattern":"fn"}"#,
        Some(r#"{"tool":"search","matches":[]}"#),
        None,
    );
    t2.model_output = Some("no matches".into());
    let mut a1_msg = message("a1", 1, 0, "assistant", "complete", "checked both");
    a1_msg.parts[0].position = 0;
    a1_msg.tools = vec![t1, t2];

    // Turn 2：环境与运行时未变，不重复注入 `<turn_context>`
    let hist_2 = vec![u1.clone(), a1_msg.clone()];
    let a2 = assembly_with(&hist_2, "follow up", env_v1, None, &[]);
    assert!(a2.turn_context.is_none(), "不变时不重复注入 turn_context");

    let mut u2 = message("u2", 2, 1, "user", "complete", "follow up");
    u2.turn_context = a2.turn_context.clone();
    let a2_msg = message("a2", 3, 1, "assistant", "complete", "ok");

    // Turn 3：权限切换 + 运行时摘要变化
    let hist_3 = vec![u1, a1_msg, u2, a2_msg];
    let perm_switches = vec![crate::db::chat::PermissionSwitchRecord {
        id: "psw-1".into(),
        sequence: 4,
        from_mode: "workspace-write".into(),
        to_mode: "read-only".into(),
        injected_prompt: "sandbox mode switched to read-only".into(),
        created_at_ms: 1,
    }];
    let a3 = assembly_with(
        &hist_3,
        "finish up",
        env_v2,
        Some("[local runtime] current plan:\n- [in_progress] verify"),
        &perm_switches,
    );
    assert!(
        a3.turn_context
            .as_deref()
            .is_some_and(|s| s.contains("read-only") && s.contains("<runtime_context>"))
    );

    let build_json = |transport: &str, req: &crate::chat::events::ChatRequest| -> Value {
        let mut req = req
            .clone()
            .with_prompt_cache_policy("sess-1", false, true, false);
        req.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
            crate::chat::agent::ToolSurface::Main,
        ));
        let built = crate::chat::transport::build_request(
            transport,
            "https://api.example.invalid/v1",
            Some("test-key"),
            &req,
        )
        .expect("build");
        serde_json::from_str(&built.body).expect("json")
    };

    // 1. OpenAI Chat
    let o1 = build_json("openai", &a1.request);
    let o2 = build_json("openai", &a2.request);
    let o3 = build_json("openai", &a3.request);
    assert_eq!(o1["tools"], o2["tools"]);
    assert_eq!(o2["tools"], o3["tools"]);
    let om1 = o1["messages"].as_array().expect("om1");
    let om2 = o2["messages"].as_array().expect("om2");
    let om3 = o3["messages"].as_array().expect("om3");
    assert_eq!(om1[..], om2[..om1.len()]);
    assert_eq!(om2[..], om3[..om2.len()]);

    // 2. OpenAI Responses
    let r1 = build_json("openai-responses", &a1.request);
    let r2 = build_json("openai-responses", &a2.request);
    let r3 = build_json("openai-responses", &a3.request);
    assert_eq!(r1["tools"], r2["tools"]);
    assert_eq!(r2["tools"], r3["tools"]);
    assert_eq!(r1["instructions"], r2["instructions"]);
    assert_eq!(r2["instructions"], r3["instructions"]);
    let ri1 = r1["input"].as_array().expect("ri1");
    let ri2 = r2["input"].as_array().expect("ri2");
    let ri3 = r3["input"].as_array().expect("ri3");
    assert_eq!(ri1[..], ri2[..ri1.len()]);
    assert_eq!(ri2[..], ri3[..ri2.len()]);

    // 3. Google
    let g1 = build_json("google", &a1.request);
    let g2 = build_json("google", &a2.request);
    let g3 = build_json("google", &a3.request);
    assert_eq!(g1["tools"], g2["tools"]);
    assert_eq!(g2["tools"], g3["tools"]);
    assert_eq!(g1["systemInstruction"], g2["systemInstruction"]);
    assert_eq!(g2["systemInstruction"], g3["systemInstruction"]);
    let gc1 = g1["contents"].as_array().expect("gc1");
    let gc2 = g2["contents"].as_array().expect("gc2");
    let gc3 = g3["contents"].as_array().expect("gc3");
    assert_eq!(gc1[..], gc2[..gc1.len()]);
    assert_eq!(gc2[..], gc3[..gc2.len()]);

    // 4. Anthropic（开启显式断点：tools / system / messages[0] 静态前缀恒定，历史消息前缀一致）
    let build_anth = |req: &crate::chat::events::ChatRequest| -> Value {
        let mut req = req
            .clone()
            .with_prompt_cache_policy("sess-1", true, false, false);
        req.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
            crate::chat::agent::ToolSurface::Main,
        ));
        let built = crate::chat::transport::build_request(
            "anthropic",
            "https://api.example.invalid",
            Some("test-key"),
            &req,
        )
        .expect("build");
        serde_json::from_str(&built.body).expect("json")
    };
    let c1 = build_anth(&a1.request);
    let c2 = build_anth(&a2.request);
    let c3 = build_anth(&a3.request);
    assert_eq!(c1["tools"], c2["tools"]);
    assert_eq!(c2["tools"], c3["tools"]);
    assert_eq!(c1["system"], c2["system"]);
    assert_eq!(c2["system"], c3["system"]);
    let cm1 = c1["messages"].as_array().expect("cm1");
    let cm2 = c2["messages"].as_array().expect("cm2");
    let cm3 = c3["messages"].as_array().expect("cm3");
    assert_eq!(cm1[0], cm2[0], "<system-instructions> 断点与内容恒定");
    assert_eq!(cm2[0], cm3[0]);
    assert_eq!(cm2[..cm2.len() - 1], cm3[..cm2.len() - 1]);
}

/// P0-A 回归：并发多工具调用与连续无文本两步工具调用在跨轮 DB 回放时，
/// 必须保持与轮内 `ModelContext` 完全一致的 `[Call1..CallN, Res1..ResN]` 顺序，避免击穿 Prompt Cache。
#[test]
fn parallel_tool_batch_replay_matches_in_turn_order_and_splits_consecutive_tool_only_steps() {
    let make_tool = |id: &str, pos: i64, started: i64, completed: i64| ToolCallRecord {
        call_id: id.into(),
        message_id: "a1".into(),
        name: "read".into(),
        arguments_json: format!(r#"{{"path":"f{pos}.rs"}}"#),
        position: pos,
        status: "completed".into(),
        result_json: Some(format!(r#"{{"content":"body-{id}"}}"#)),
        error_text: None,
        started_at_ms: started,
        completed_at_ms: Some(completed),
        duration_ms: Some(completed - started),
        model_output: Some(format!("body-{id}")),
        provider_metadata_json: None,
        context_cleared_at_ms: None,
        context_trim_anchor: None,
    };

    // 第 1 批（并发 3 个 read，同一毫秒段启动）：started=1000..1002, completed=1020..1025
    // 第 2 批（无 reasoning/text 分隔的紧接着第 2 步工具调用）：started=1500 (> 1025), completed=1510
    let mut asst = message("a1", 1, 0, "assistant", "complete", "");
    asst.external_id = "a1".into();
    asst.model_provider = Some("opencode-go".into());
    asst.model_id = Some("deepseek-v4.1-flash".into());
    asst.parts = vec![
        crate::db::chat::ChatPart {
            position: 0,
            kind: "reasoning".into(),
            content: "batch 1 plan".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
        crate::db::chat::ChatPart {
            position: 5,
            kind: "text".into(),
            content: "all done".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    ];
    asst.tools = vec![
        make_tool("c1", 1, 1000, 1020),
        make_tool("c2", 2, 1001, 1025),
        make_tool("c3", 3, 1002, 1022),
        make_tool("c4", 4, 1500, 1510),
    ];

    let model = ModelSnapshot {
        provider: "opencode-go".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("high".into()),
    };
    let history = vec![message("u0", 0, 0, "user", "complete", "read all"), asst];
    let asm = assemble(&AssemblyInput {
        messages: &history,
        draft: "next turn",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_000_000),
        output_limit: Some(384_000),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });

    let tags: Vec<String> = asm
        .request
        .items
        .iter()
        .map(|item| match item {
            crate::chat::events::ModelItem::UserText(t) => format!("U:{t}"),
            crate::chat::events::ModelItem::AssistantReasoning { .. } => "R".into(),
            crate::chat::events::ModelItem::AssistantToolCall { call_id, .. } => {
                format!("C:{call_id}")
            }
            crate::chat::events::ModelItem::ToolResult { call_id, .. } => format!("T:{call_id}"),
            crate::chat::events::ModelItem::AssistantText(t) => format!("A:{t}"),
            _ => "OTHER".into(),
        })
        .collect();
    assert_eq!(
        tags,
        vec![
            "U:read all",
            "R",
            "C:c1",
            "C:c2",
            "C:c3",
            "T:c1",
            "T:c2",
            "T:c3",
            "C:c4",
            "T:c4",
            "A:all done",
            "U:next turn",
        ],
        "并发批次必须保持 [C1,C2,C3,T1,T2,T3] 且无文本新步正确切分为 [C4,T4]"
    );
}

/// 同一步内串行/超 4 并发调用（相邻工具间隔仅数毫秒 < 250ms）与空未签名文本分段不得错误拆批。
#[test]
fn replay_keeps_intra_step_serial_calls_in_same_batch() {
    use crate::db::chat::ToolCallRecord;

    let make_tool = |id: &str, pos: i64, started: i64, completed: i64| ToolCallRecord {
        call_id: id.into(),
        message_id: "a1".into(),
        name: "read".into(),
        arguments_json: format!(r#"{{"path":"f{pos}.rs"}}"#),
        position: pos,
        status: "completed".into(),
        result_json: Some(format!(r#"{{"content":"body-{id}"}}"#)),
        error_text: None,
        started_at_ms: started,
        completed_at_ms: Some(completed),
        duration_ms: Some(completed - started),
        model_output: Some(format!("body-{id}")),
        provider_metadata_json: None,
        context_cleared_at_ms: None,
        context_trim_anchor: None,
    };

    let model = ModelSnapshot {
        provider: "opencode-go".into(),
        model: "deepseek-v4.1-flash".into(),
        variant: Some("high".into()),
    };
    let mut asst = message("a1", 1, 0, "assistant", "complete", "");
    asst.external_id = "a1".into();
    asst.model_provider = Some(model.provider.clone());
    asst.model_id = Some(model.model.clone());
    asst.parts = vec![
        crate::db::chat::ChatPart {
            position: 2,
            kind: "text".into(),
            content: String::new(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
        crate::db::chat::ChatPart {
            position: 4,
            kind: "text".into(),
            content: "done".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    ];
    asst.tools = vec![
        make_tool("c1", 1, 1010, 1020),
        // 同一步内紧邻串行调用（间隔 5ms < 250ms）且夹着空未签名 text part
        make_tool("c2", 3, 1025, 1040),
    ];
    let history = vec![message("u0", 0, 0, "user", "complete", "inspect"), asst];
    let asm = assemble(&AssemblyInput {
        messages: &history,
        draft: "next",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(128_000),
        output_limit: Some(8_000),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &[],
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });
    let tags: Vec<String> = asm
        .request
        .items
        .iter()
        .map(|item| match item {
            crate::chat::events::ModelItem::UserText(t) => format!("U:{t}"),
            crate::chat::events::ModelItem::AssistantToolCall { call_id, .. } => {
                format!("C:{call_id}")
            }
            crate::chat::events::ModelItem::ToolResult { call_id, .. } => format!("T:{call_id}"),
            crate::chat::events::ModelItem::AssistantText(t) => format!("A:{t}"),
            _ => "OTHER".into(),
        })
        .collect();
    assert_eq!(
        tags,
        vec![
            "U:inspect",
            "C:c1",
            "C:c2",
            "T:c1",
            "T:c2",
            "A:done",
            "U:next"
        ]
    );
}
