//! Hybrid 外部 agent 编排工具 (`hybrid_agent`) 在 `agent_loop` 中的调度与门控单测。

use std::path::Path;

use super::*;
use crate::chat::agent::UNAVAILABLE_CODE;
use crate::chat::events::RequestPurpose;
use crate::chat::hybrid::{ERR_UNAVAILABLE, HYBRID_TOOL_NAME, HybridOp, HybridOutcome};

fn hybrid_context(cwd: &Path) -> ModelContext {
    let mut ctx = context(cwd);
    ctx.request.purpose = RequestPurpose::HybridChat;
    ctx.request
        .items
        .push(ModelItem::UserText("delegate to external agent".into()));
    ctx
}

#[tokio::test]
async fn hybrid_chat_allows_and_dispatches_hybrid_agent_op() {
    let fixture = Fixture::new("hybrid-dispatch");
    let args =
        r#"{"action":"spawn","agent":"opencode","title":"Audit auth","task":"Review src/auth.rs"}"#;
    let script = Script::new(
        vec![
            tool_calls(&[("call_hybrid", HYBRID_TOOL_NAME, args, 0)], None),
            final_response("spawned", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::hybrid_returning(HybridOutcome::Spawned {
        agent_id: "ext_01".into(),
        provider: "opencode".into(),
        title: "Audit auth".into(),
        acp_session_id: "ses_123".into(),
        cwd: fixture.path().display().to_string(),
        model: None,
    });
    let executor = RecordingExecutor::new();
    let executed = executor.executed.clone();

    let summary = run_agent_turn(
        hybrid_context(fixture.path()),
        host.clone(),
        executor,
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        executed.lock().expect("lock").is_empty(),
        "hybrid_agent must bypass file ToolExecutor"
    );

    let ops = host.hybrid_ops();
    assert_eq!(
        ops,
        vec![(
            "call_hybrid".to_string(),
            HybridOp::Spawn {
                provider: "opencode".into(),
                title: "Audit auth".into(),
                task: "Review src/auth.rs".into(),
                model: None,
                cwd: None,
            }
        )]
    );

    let finished = host.finished_outcomes.lock().expect("lock").clone();
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0].0, "call_hybrid");
    assert!(matches!(
        &finished[0].1,
        ToolOutcome::Executed(ToolExecutionResult::Hybrid(outcome))
            if matches!(outcome.as_ref(), HybridOutcome::Spawned { agent_id, .. } if agent_id == "ext_01")
    ));

    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains("ext_01"), "{items}");
    assert!(items.contains("ses_123"), "{items}");
    assert_eq!(
        script.requests.lock().expect("lock")[1].purpose,
        RequestPurpose::HybridChat
    );
}

#[tokio::test]
async fn hybrid_set_model_op_dispatches_and_returns_model_changed() {
    let fixture = Fixture::new("hybrid-set-model");
    let args = r#"{"action":"set_model","target":"ext_01","model":"openai/gpt-5"}"#;
    let script = Script::new(
        vec![
            tool_calls(&[("call_set_model", HYBRID_TOOL_NAME, args, 0)], None),
            final_response("model switched", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::hybrid_returning(HybridOutcome::ModelChanged {
        agent_id: "ext_01".into(),
        provider: "opencode".into(),
        title: "Audit auth".into(),
        model: "openai/gpt-5".into(),
        previous_model: Some("anthropic/claude-sonnet-4".into()),
    });

    let summary = run_agent_turn(
        hybrid_context(fixture.path()),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        host.hybrid_ops(),
        vec![(
            "call_set_model".to_string(),
            HybridOp::SetModel {
                target: "ext_01".into(),
                model: "openai/gpt-5".into(),
            }
        )]
    );

    let finished = host.finished_outcomes.lock().expect("lock").clone();
    assert_eq!(finished.len(), 1);
    assert!(matches!(
        &finished[0].1,
        ToolOutcome::Executed(ToolExecutionResult::Hybrid(outcome))
            if matches!(
                outcome.as_ref(),
                HybridOutcome::ModelChanged { model, .. } if model == "openai/gpt-5"
            )
    ));

    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains("openai/gpt-5"), "{items}");
}

#[tokio::test]
async fn native_chat_rejects_hybrid_agent_without_invoking_host() {
    let fixture = Fixture::new("native-rejects-hybrid");
    let args = r#"{"action":"list"}"#;
    let script = Script::new(
        vec![
            tool_calls(&[("call_hybrid", HYBRID_TOOL_NAME, args, 0)], None),
            final_response("done", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::hybrid_returning(HybridOutcome::Listed { agents: Vec::new() });
    let mut ctx = context(fixture.path());
    ctx.request.purpose = RequestPurpose::Chat;
    ctx.request.items.push(ModelItem::UserText("list".into()));

    let summary = run_agent_turn(
        ctx,
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        host.hybrid_ops().is_empty(),
        "Native Chat surface must reject hybrid_agent before invoking host"
    );
    assert_eq!(
        host.trace(),
        vec![
            HostTrace::Begin("call_hybrid".into()),
            HostTrace::Finish("call_hybrid".into(), false),
        ]
    );
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains(UNAVAILABLE_CODE), "{items}");
}

#[tokio::test]
async fn invalid_hybrid_agent_arguments_return_tool_error_without_invoking_host() {
    let fixture = Fixture::new("hybrid-invalid-args");
    let args = r#"{"action":"send","target":"ext_01","task":"wrong field"}"#;
    let script = Script::new(
        vec![
            tool_calls(&[("call_bad", HYBRID_TOOL_NAME, args, 0)], None),
            final_response("fixed", None),
        ],
        StopReason::Complete,
    );
    let host = RecordingHost::hybrid_returning(HybridOutcome::Listed { agents: Vec::new() });

    let summary = run_agent_turn(
        hybrid_context(fixture.path()),
        host.clone(),
        RecordingExecutor::new(),
        script.stream_one(),
        no_cancel(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(
        host.hybrid_ops().is_empty(),
        "invalid hybrid_agent args must fail before invoking host"
    );
    let finished = host.finished_outcomes.lock().expect("lock").clone();
    assert_eq!(finished.len(), 1);
    assert!(matches!(
        &finished[0].1,
        ToolOutcome::Executed(ToolExecutionResult::Failed {
            code: ToolErrorCode::InvalidArguments,
            ..
        })
    ));
    let items = format!("{:?}", script.items_of(1));
    assert!(items.contains("invalid_arguments"), "{items}");
    assert!(items.contains("message"), "{items}");
}

#[tokio::test]
async fn hybrid_agent_host_cancelled_and_failed_map_cleanly() {
    let fixture = Fixture::new("hybrid-host-errors");
    let args = r#"{"action":"list"}"#;

    // 1. HostError::Cancelled -> turn interrupted & tool finished as cancelled.
    let cancel_script = Script::new(
        vec![tool_calls(
            &[("call_cancel", HYBRID_TOOL_NAME, args, 0)],
            None,
        )],
        StopReason::Complete,
    );
    let cancel_host = RecordingHost::hybrid_failing(HostError::Cancelled);
    let cancel_summary = run_agent_turn(
        hybrid_context(fixture.path()),
        cancel_host.clone(),
        RecordingExecutor::new(),
        cancel_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(cancel_summary.outcome, TurnOutcome::Interrupted);
    assert_eq!(
        cancel_host.trace(),
        vec![
            HostTrace::Begin("call_cancel".into()),
            HostTrace::Finish("call_cancel".into(), true),
        ]
    );

    // 2. HostError::Failed -> ToolExecutionResult::Failed so model can recover.
    let fail_script = Script::new(
        vec![
            tool_calls(&[("call_fail", HYBRID_TOOL_NAME, args, 0)], None),
            final_response("handled error", None),
        ],
        StopReason::Complete,
    );
    let fail_host = RecordingHost::hybrid_failing(HostError::Failed {
        code: ERR_UNAVAILABLE.into(),
    });
    let fail_summary = run_agent_turn(
        hybrid_context(fixture.path()),
        fail_host.clone(),
        RecordingExecutor::new(),
        fail_script.stream_one(),
        no_cancel(),
    )
    .await;
    assert_eq!(fail_summary.outcome, TurnOutcome::Complete);
    let items = format!("{:?}", fail_script.items_of(1));
    assert!(items.contains(ERR_UNAVAILABLE), "{items}");
}
