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
        },
        ChatDelta::ToolInputStarted {
            call_id: "c2_bad_edit".into(),
            name: "edit".into(),
            ordinal: 2,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c2_bad_edit".into(),
            arguments_json: r#"not json"#.into(),
        },
        ChatDelta::ToolInputStarted {
            call_id: "c3_read".into(),
            name: "read".into(),
            ordinal: 3,
        },
        ChatDelta::ToolInputEnded {
            call_id: "c3_read".into(),
            arguments_json: r#"{"path":"c.txt"}"#.into(),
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
