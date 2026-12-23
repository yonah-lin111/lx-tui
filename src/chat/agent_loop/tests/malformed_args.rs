//! 畸形工具参数自纠与四大防坑回归测试（历史 `{}` 净化、无回显泄露、完整 Begin/Finish 结算、3 步熔断）。

use super::*;

fn malformed_step(call_id: &str, name: &str, raw_args: &str, ordinal: usize) -> Vec<ChatDelta> {
    vec![
        ChatDelta::ToolInputStarted {
            call_id: call_id.into(),
            name: name.into(),
            ordinal,
        },
        ChatDelta::ToolInputEnded {
            call_id: call_id.into(),
            arguments_json: raw_args.into(),
            provider_metadata_json: None,
        },
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls,
        },
    ]
}

/// 第 1 步模型发畸形 JSON：绝不进 `ToolExecutor`，经 `BeginTool -> FinishTool(Failed)`
/// 以 `arguments_json == "{}"` 结算，将不含原始坏串的简洁英文错误回传模型后，第 2 步自纠成功。
#[tokio::test]
async fn malformed_json_recovers_with_safe_empty_object_and_no_raw_echo() {
    let fixture = Fixture::new("malformed-recover");
    std::fs::write(fixture.path().join("note.txt"), "hello\n").expect("seed file");
    let raw_malformed = r#"{"path":"RAW_SECRET_PAYLOAD_SHOULD_NOT_ECHO"#;
    let valid_args = r#"{"path":"note.txt"}"#.to_string();
    let script = Script::new(
        vec![
            malformed_step("c_bad", "read", raw_malformed, 0),
            tool_calls(&[("c_ok", "read", &valid_args, 0)], None),
            final_response("recovered", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &["c_ok".to_string()],
        "畸形调用 c_bad 不得进入 ToolExecutor"
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c_bad".into()),
            HostTrace::Finish("c_bad".into(), false),
            HostTrace::Begin("c_ok".into()),
            HostTrace::Finish("c_ok".into(), false),
        ]
    );
    let begun = host.begun_calls.lock().expect("lock");
    assert_eq!(begun[0].call_id, "c_bad");
    assert_eq!(
        begun[0].arguments_json, "{}",
        "DB BeginTool 持久化参数必须规范化为安全空对象"
    );
    drop(begun);

    let finished = host.finished_outcomes.lock().expect("lock");
    assert!(matches!(
        &finished[0],
        (
            id,
            ToolOutcome::Executed(ToolExecutionResult::Failed {
                code: ToolErrorCode::InvalidArguments,
                ..
            })
        ) if id == "c_bad"
    ));
    drop(finished);

    // 验证回放上下文：AssistantToolCall.input 为 {}，ToolResult.is_error == true 且无原始坏串泄露。
    let items = script.items_of(1);
    assert!(
        items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantToolCall { call_id, input, .. }
                if call_id == "c_bad" && *input == serde_json::json!({})
        )),
        "历史上下文中的畸形调用必须降级为 {{}}: {items:?}"
    );
    let tool_err = items
        .iter()
        .find_map(|item| match item {
            ModelItem::ToolResult {
                call_id,
                content,
                is_error: true,
                ..
            } if call_id == "c_bad" => Some(content.clone()),
            _ => None,
        })
        .expect("ToolResult with is_error=true must be fed back to model");
    assert!(
        tool_err.contains("Malformed JSON in tool arguments for `read`"),
        "{tool_err}"
    );
    assert!(
        !tool_err.contains("RAW_SECRET_PAYLOAD_SHOULD_NOT_ECHO"),
        "绝不向模型或历史回显原始畸形文本: {tool_err}"
    );
}

/// 混合步（同一步内合法调用 + 畸形调用，含相邻只读工具）：合法调用照常执行，畸形调用跳过执行器。
#[tokio::test]
async fn mixed_step_executes_valid_calls_and_fails_malformed_without_io() {
    let fixture = Fixture::new("malformed-mixed");
    std::fs::write(fixture.path().join("a.txt"), "alpha\n").expect("seed a");
    std::fs::write(fixture.path().join("c.txt"), "gamma\n").expect("seed c");
    let step_one = vec![
        ChatDelta::ToolInputStarted {
            call_id: "c0_read".into(),
            name: "read".into(),
            ordinal: 0,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c0_read".into(),
            arguments_json: r#"{"path":"a.txt"}"#.into(),
            provider_metadata_json: None,
        },
        // 故意用只读工具名 `read` 传畸形 JSON，验证 `can_parallel()` 不会误将其并入并行批次。
        ChatDelta::ToolInputStarted {
            call_id: "c1_bad_read".into(),
            name: "read".into(),
            ordinal: 1,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c1_bad_read".into(),
            arguments_json: r#"{"path":"bad"#.into(),
            provider_metadata_json: None,
        },
        ChatDelta::ToolInputStarted {
            call_id: "c2_bad_edit".into(),
            name: "edit".into(),
            ordinal: 2,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c2_bad_edit".into(),
            arguments_json: r#"not json"#.into(),
            provider_metadata_json: None,
        },
        ChatDelta::ToolInputStarted {
            call_id: "c3_read".into(),
            name: "read".into(),
            ordinal: 3,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c3_read".into(),
            arguments_json: r#"{"path":"c.txt"}"#.into(),
            provider_metadata_json: None,
        },
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls,
        },
    ];
    let fix_args = r#"{"path":"a.txt"}"#.to_string();
    let script = Script::new(
        vec![
            step_one,
            tool_calls(&[("c4_fix", "read", &fix_args, 0)], None),
            final_response("all good", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &[
            "c0_read".to_string(),
            "c3_read".to_string(),
            "c4_fix".to_string()
        ],
        "合法调用照常执行，畸形调用 c1_bad_read / c2_bad_edit 绝不进执行器"
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c0_read".into()),
            HostTrace::Finish("c0_read".into(), false),
            HostTrace::Begin("c1_bad_read".into()),
            HostTrace::Finish("c1_bad_read".into(), false),
            HostTrace::Begin("c2_bad_edit".into()),
            HostTrace::Finish("c2_bad_edit".into(), false),
            HostTrace::Begin("c3_read".into()),
            HostTrace::Finish("c3_read".into(), false),
            HostTrace::Begin("c4_fix".into()),
            HostTrace::Finish("c4_fix".into(), false),
        ]
    );
}

/// 连续 3 步全部为畸形参数：结算全部调用后熔断终止，返回 `TOOL_ARGUMENTS_INVALID_CODE`。
#[tokio::test]
async fn three_consecutive_all_malformed_steps_trip_circuit_breaker() {
    let fixture = Fixture::new("malformed-breaker");
    let script = Script::new(
        vec![
            malformed_step("c1", "write", "{bad1", 0),
            malformed_step("c2", "edit", "{bad2", 0),
            malformed_step("c3", "read", "{bad3", 0),
            final_response("unreachable", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: TOOL_ARGUMENTS_INVALID_CODE.into()
        }
    );
    assert_eq!(script.request_count(), 3, "第 3 步结算后立即熔断，不再采样");
    assert!(executed.lock().expect("lock").is_empty());
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c1".into()),
            HostTrace::Finish("c1".into(), false),
            HostTrace::Begin("c2".into()),
            HostTrace::Finish("c2".into(), false),
            HostTrace::Begin("c3".into()),
            HostTrace::Finish("c3".into(), false),
        ]
    );
}

/// 中间一旦出现包含合法调用的步骤，连续畸形计数清零（2 错 → 1 对 → 2 错 → 完成，不触发 3 步熔断）。
#[tokio::test]
async fn valid_step_resets_consecutive_malformed_counter() {
    let fixture = Fixture::new("malformed-reset");
    std::fs::write(fixture.path().join("ok.txt"), "ok\n").expect("seed ok");
    let valid_args = r#"{"path":"ok.txt"}"#.to_string();
    let script = Script::new(
        vec![
            malformed_step("m1", "read", "{bad", 0),
            malformed_step("m2", "read", "{bad", 0),
            tool_calls(&[("ok1", "read", &valid_args, 0)], None),
            malformed_step("m3", "read", "{bad", 0),
            malformed_step("m4", "read", "{bad", 0),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(script.request_count(), 6);
}

/// P0-2：`TruncatedToolCalls` 步内零工具执行（连 `curr_time` 与同响应已先闭合的只读调用也不执行），
/// 全部调用按零 IO 失败结算并明确告知模型因输出上限截断，第 2 步自纠恢复。
#[tokio::test]
async fn truncated_tool_calls_never_execute_zero_arg_or_closed_calls_and_recover() {
    let fixture = Fixture::new("truncated-tool-calls");
    std::fs::write(fixture.path().join("a.txt"), "alpha\n").expect("seed a");
    let step_one = vec![
        ChatDelta::ToolInputStarted {
            call_id: "c_read".into(),
            name: "read".into(),
            ordinal: 0,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c_read".into(),
            arguments_json: r#"{"path":"a.txt"}"#.into(),
            provider_metadata_json: None,
        },
        ChatDelta::ToolInputStarted {
            call_id: "c_time".into(),
            name: "curr_time".into(),
            ordinal: 1,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c_time".into(),
            arguments_json: String::new(),
            provider_metadata_json: None,
        },
        ChatDelta::ResponseFinished {
            stop: ModelStepStop::TruncatedToolCalls,
        },
    ];
    let valid_args = r#"{"path":"a.txt"}"#.to_string();
    let script = Script::new(
        vec![
            step_one,
            tool_calls(&[("c_ok", "read", &valid_args, 0)], None),
            final_response("recovered", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();
    let summary = run_agent_turn(
        context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        executed.lock().expect("lock").as_slice(),
        &["c_ok".to_string()],
        "截断步内的 read 与 curr_time 都不得进入 ToolExecutor"
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("c_read".into()),
            HostTrace::Finish("c_read".into(), false),
            HostTrace::Begin("c_time".into()),
            HostTrace::Finish("c_time".into(), false),
            HostTrace::Begin("c_ok".into()),
            HostTrace::Finish("c_ok".into(), false),
        ]
    );
    let items = script.items_of(1);
    for (expected_id, expected_name) in [("c_read", "read"), ("c_time", "curr_time")] {
        let err = items
            .iter()
            .find_map(|item| match item {
                ModelItem::ToolResult {
                    call_id,
                    content,
                    is_error: true,
                    ..
                } if call_id == expected_id => Some(content.clone()),
                _ => None,
            })
            .expect("truncated tool result");
        assert!(
            err.contains(&format!("Tool call `{expected_name}` was truncated because the response hit the output token limit")),
            "{err}"
        );
    }
}

/// P0-2：连续 3 步 `TruncatedToolCalls` 触发连续畸形熔断。
#[tokio::test]
async fn three_consecutive_truncated_tool_steps_trip_circuit_breaker() {
    let fixture = Fixture::new("truncated-breaker");
    let trunc_step = |call_id: &str| {
        vec![
            ChatDelta::ToolInputStarted {
                call_id: call_id.into(),
                name: "curr_time".into(),
                ordinal: 0,
            },
            ChatDelta::ToolInputEnded {
                call_id: call_id.into(),
                arguments_json: String::new(),
                provider_metadata_json: None,
            },
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::TruncatedToolCalls,
            },
        ]
    };
    let script = Script::new(
        vec![
            trunc_step("t1"),
            trunc_step("t2"),
            trunc_step("t3"),
            final_response("unreachable", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::new();
    let summary = run_agent_turn(
        context(fixture.path()),
        host,
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: TOOL_ARGUMENTS_INVALID_CODE.into()
        }
    );
    assert_eq!(script.request_count(), 3);
}

/// P0-2：没有工具调用却声明 `TruncatedToolCalls` 时按意外结束失败。
#[tokio::test]
async fn truncated_stop_without_tool_calls_fails_with_unexpected_stop() {
    let fixture = Fixture::new("truncated-empty");
    let script = Script::new(
        vec![vec![ChatDelta::ResponseFinished {
            stop: ModelStepStop::TruncatedToolCalls,
        }]],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(
        summary.outcome,
        TurnOutcome::Failed {
            code: UNEXPECTED_STOP_CODE.into()
        }
    );
}

/// P3-2：`call_allowed` 与深度守卫先于 `malformed_error` 判定，不可用工具或触达深度的控制工具
/// 即使参数畸形也直接报 `UNAVAILABLE_CODE` / `DEPTH_LIMIT_REACHED_CODE`。
#[tokio::test]
async fn unavailable_and_depth_limited_tools_report_availability_before_malformed() {
    use crate::chat::agent::{AgentRole, DEPTH_LIMIT_REACHED_CODE, UNAVAILABLE_CODE};
    use crate::chat::events::RequestPurpose;

    let fixture = Fixture::new("unavailable-before-malformed");
    let script = Script::new(
        vec![
            malformed_step("c_ghost", "nonexistent_tool", "{bad", 0),
            final_response("ok", None),
        ],
        StopReason::Complete,
    );
    let summary = run_agent_turn(
        context(fixture.path()),
        RecordingHost::new(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let text = format!("{:?}", script.items_of(1));
    assert!(text.contains(UNAVAILABLE_CODE), "{text}");
    assert!(!text.contains("Malformed JSON"), "{text}");

    let depth_script = Script::new(
        vec![
            malformed_step("c_spawn", "spawn_agent", "{bad", 0),
            final_response("ok", None),
        ],
        StopReason::Complete,
    );
    let mut sub_req = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("work".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(AgentRole::Executor),
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    sub_req.tools = std::sync::Arc::new(Vec::new());
    let summary = run_agent_turn(
        ModelContext::new(sub_req, fixture.path()).with_subagent_depth(2, 2),
        RecordingHost::new(),
        RecordingExecutor::new(),
        depth_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let text = format!("{:?}", depth_script.items_of(1));
    assert!(text.contains(DEPTH_LIMIT_REACHED_CODE), "{text}");
    assert!(!text.contains("Malformed JSON"), "{text}");
}
