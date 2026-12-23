//! `agent_loop` Hook 插桩单元测试：PreToolUse 拦截/改写复检、PermissionRequest、PostToolUse、Stop 5 次熔断与 PreModelRequest 中止。

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::sync::watch;

use super::*;
use crate::chat::events::{
    ChatDelta, ChatRequest, ModelItem, ModelStepStop, PartDelta, PartKind, RequestPurpose,
    StopReason,
};
use crate::chat::hooks::{
    HookContextPayload, HookDispatchRequest, HookDispatchResponse, HookPermissionDecision,
    MAX_CONSECUTIVE_STOP_BLOCKS,
};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxPlan};
use crate::chat::tools::{ToolErrorCode, ToolExecutionResult, ToolFailure};
use crate::config::hooks::HookEventName;
use crate::config::sandbox::{EscalationPolicy, SandboxMode};
use crate::db::chat::ModelSnapshot;

#[derive(Clone)]
struct ScriptedHookHost {
    events: Arc<Mutex<Vec<String>>>,
    sandbox_prompt_count: Arc<AtomicUsize>,
    handler: Arc<dyn Fn(&HookDispatchRequest) -> HookDispatchResponse + Send + Sync>,
    async_drain: Arc<Mutex<Vec<HookContextPayload>>>,
}

impl ScriptedHookHost {
    fn new(
        handler: impl Fn(&HookDispatchRequest) -> HookDispatchResponse + Send + Sync + 'static,
    ) -> Self {
        Self {
            events: Arc::new(Mutex::new(Vec::new())),
            sandbox_prompt_count: Arc::new(AtomicUsize::new(0)),
            handler: Arc::new(handler),
            async_drain: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl AgentHost for ScriptedHookHost {
    fn send(&mut self, request: AgentHostRequest) {
        match request {
            AgentHostRequest::BeginTool { call, reply } => {
                let _ = reply.send(Ok(ToolCallTicket {
                    session_id: "s".into(),
                    message_id: "m".into(),
                    call_id: call.call_id,
                    position: call.ordinal as i64,
                    started_at_ms: 0,
                }));
            }
            AgentHostRequest::FinishTool { reply, .. } => {
                let _ = reply.send(Ok(()));
            }
            AgentHostRequest::ApproveSandbox { reply, .. } => {
                self.sandbox_prompt_count.fetch_add(1, Ordering::AcqRel);
                let _ = reply.send(Ok(crate::chat::sandbox::SandboxApprovalDecision::Denied));
            }
            AgentHostRequest::AskUser { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::AskUserAsync { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::EnterPlan { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::RequestBuild { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::UserShellUpdates { reply }
            | AgentHostRequest::RuntimeStateUpdates { reply } => {
                let _ = reply.send(Vec::new());
            }
            AgentHostRequest::SteerInputs { reply, .. } => {
                let _ = reply.send(Ok(Vec::new()));
            }
            AgentHostRequest::HasPendingSteers { reply } => {
                let _ = reply.send(false);
            }
            AgentHostRequest::Subagent { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::HybridAgent { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
            AgentHostRequest::RunHook { request, reply } => {
                let label = match &request {
                    HookDispatchRequest::PreToolUse { tool_name, .. } => {
                        format!("PreToolUse:{tool_name}")
                    }
                    HookDispatchRequest::PermissionRequest { tool_name, .. } => {
                        format!("PermissionRequest:{tool_name}")
                    }
                    HookDispatchRequest::PostToolUse { tool_name, .. } => {
                        format!("PostToolUse:{tool_name}")
                    }
                    HookDispatchRequest::PreCompact { .. } => "PreCompact".into(),
                    HookDispatchRequest::PostCompact { .. } => "PostCompact".into(),
                    HookDispatchRequest::Stop {
                        stop_hook_active, ..
                    } => format!("Stop:{stop_hook_active}"),
                    HookDispatchRequest::Interrupt => "Interrupt".into(),
                    HookDispatchRequest::PreModelRequest { attempt_number, .. } => {
                        format!("PreModel:{attempt_number}")
                    }
                    HookDispatchRequest::PostModelRequest { status, .. } => {
                        format!("PostModel:{status}")
                    }
                };
                self.events.lock().expect("lock").push(label);
                let resp = (self.handler)(&request);
                let _ = reply.send(resp);
            }
            AgentHostRequest::DrainAsyncHooks { reply } => {
                let items = std::mem::take(&mut *self.async_drain.lock().expect("lock"));
                let _ = reply.send(items);
            }
            AgentHostRequest::ChangeDirectory { reply, .. } => {
                let _ = reply.send(Err(HostError::Cancelled));
            }
        }
    }
}

struct CapturingExec {
    calls: Arc<Mutex<Vec<(String, String)>>>,
    sandbox_plan: Option<SandboxPlan>,
}

impl ToolExecutor for CapturingExec {
    async fn execute(&self, _cwd: &Path, call: &ReadyToolCall) -> ToolExecutionResult {
        self.calls
            .lock()
            .expect("lock")
            .push((call.name.clone(), call.arguments_json.clone()));
        ToolExecutionResult::CurrentTime {
            current_time: "2026-01-01 00:00:00 UTC".into(),
        }
    }

    fn sandbox_plan(&self) -> Option<SandboxPlan> {
        self.sandbox_plan.clone()
    }
}

fn base_context(dir: &Path, purpose: RequestPurpose) -> ModelContext {
    let request = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("go".into())],
        model: ModelSnapshot {
            provider: "openai".into(),
            model: "gpt-4.1-mini".into(),
            variant: None,
        },
        variant_params: None,
        purpose,
        system_prompt: Some("sys".into()),
        tools: Arc::new(Vec::new()),
        cache: Default::default(),
    };
    ModelContext::new(request, dir)
}

fn tool_step(call_id: &str, name: &str, args: &str) -> StreamOutcome {
    StreamOutcome {
        deltas: vec![
            ChatDelta::ToolInputStarted {
                call_id: call_id.into(),
                name: name.into(),
                ordinal: 0,
            },
            ChatDelta::ToolInputEnded {
                call_id: call_id.into(),
                arguments_json: args.into(),
                provider_metadata_json: None,
            },
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::ToolCalls,
            },
            ChatDelta::Finished {
                reason: StopReason::Complete,
            },
        ],
        stop: StopReason::Complete,
        metrics: Default::default(),
    }
}

fn final_step(text: &str) -> StreamOutcome {
    StreamOutcome {
        deltas: vec![
            ChatDelta::Part(PartDelta {
                kind: PartKind::Text,
                text: text.into(),
                metadata: None,
            }),
            ChatDelta::ResponseFinished {
                stop: ModelStepStop::Final,
            },
            ChatDelta::Finished {
                reason: StopReason::Complete,
            },
        ],
        stop: StopReason::Complete,
        metrics: Default::default(),
    }
}

#[tokio::test]
async fn pre_tool_use_blocks_execution_and_rewrites_arguments_through_validation() {
    let dir = std::env::temp_dir().join(format!("lx-loop-hooks-1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("ok.txt"), "data\n").expect("write");

    let host = ScriptedHookHost::new(|req| match req {
        HookDispatchRequest::PreToolUse { tool_name, .. } if tool_name == "curr_time" => {
            HookDispatchResponse {
                should_block: true,
                block_reason: Some("no clock allowed".into()),
                ..HookDispatchResponse::default()
            }
        }
        HookDispatchRequest::PreToolUse { tool_name, .. } if tool_name == "read" => {
            HookDispatchResponse {
                updated_input: Some(json!({"path": "ok.txt"})),
                additional_contexts: vec![HookContextPayload {
                    event_name: HookEventName::PreToolUse,
                    text: "rewritten path".into(),
                }],
                ..HookDispatchResponse::default()
            }
        }
        HookDispatchRequest::PostToolUse { .. } => HookDispatchResponse {
            feedback_message: Some("check done".into()),
            ..HookDispatchResponse::default()
        },
        _ => HookDispatchResponse::default(),
    });

    let exec_calls = Arc::new(Mutex::new(Vec::new()));
    let exec = CapturingExec {
        calls: Arc::clone(&exec_calls),
        sandbox_plan: None,
    };
    let steps = Arc::new(Mutex::new(VecDeque::from([
        tool_step("c1", "curr_time", "{}"),
        tool_step("c2", "read", r#"{"path":"secret.txt"}"#),
        final_step("all done"),
    ])));
    let seen_requests = Arc::new(Mutex::new(Vec::new()));
    let (_tx, cancel) = watch::channel(false);

    let summary = run_agent_turn(
        base_context(&dir, RequestPurpose::Chat),
        host.clone(),
        exec,
        {
            let steps = Arc::clone(&steps);
            let seen_requests = Arc::clone(&seen_requests);
            move |req, _c| {
                seen_requests.lock().expect("lock").push(req);
                let out = steps.lock().expect("lock").pop_front().expect("step");
                std::future::ready(out)
            }
        },
        cancel,
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    let recorded = exec_calls.lock().expect("lock").clone();
    assert_eq!(recorded.len(), 1, "curr_time 被阻断不应进执行器");
    assert_eq!(recorded[0].0, "read");
    assert_eq!(recorded[0].1, r#"{"path":"ok.txt"}"#);

    let reqs = seen_requests.lock().expect("lock");
    let last_items = format!("{:?}", reqs.last().expect("last").items);
    assert!(last_items.contains("no clock allowed"));
    assert!(last_items.contains("rewritten path"));
    assert!(last_items.contains("PostToolUse Hook Feedback"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn pre_tool_use_rejects_non_object_updated_input_at_validation_gate() {
    let dir = std::env::temp_dir();
    let host = ScriptedHookHost::new(|req| match req {
        HookDispatchRequest::PreToolUse { .. } => HookDispatchResponse {
            updated_input: Some(json!("not-an-object")),
            ..HookDispatchResponse::default()
        },
        _ => HookDispatchResponse::default(),
    });
    let exec_calls = Arc::new(Mutex::new(Vec::new()));
    let exec = CapturingExec {
        calls: Arc::clone(&exec_calls),
        sandbox_plan: None,
    };
    let steps = Arc::new(Mutex::new(VecDeque::from([
        tool_step("c1", "write", r#"{"path":"a","content":"x"}"#),
        final_step("done"),
    ])));
    let (_tx, cancel) = watch::channel(false);

    let summary = run_agent_turn(
        base_context(&dir, RequestPurpose::Chat),
        host,
        exec,
        move |_, _| std::future::ready(steps.lock().expect("lock").pop_front().expect("step")),
        cancel,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert!(exec_calls.lock().expect("lock").is_empty());
}

#[tokio::test]
async fn permission_request_hook_bypasses_dialog_or_denies_directly() {
    let dir = std::env::temp_dir();
    let host = ScriptedHookHost::new(|req| match req {
        HookDispatchRequest::PermissionRequest { .. } => HookDispatchResponse {
            permission_decision: Some(HookPermissionDecision::Allow),
            ..HookDispatchResponse::default()
        },
        _ => HookDispatchResponse::default(),
    });
    let mut plan = SandboxPlan::unsandboxed();
    plan.mode = SandboxMode::WorkspaceWrite;
    plan.escalation = EscalationPolicy::Ask;

    let exec_calls = Arc::new(Mutex::new(Vec::new()));
    let exec = CapturingExec {
        calls: Arc::clone(&exec_calls),
        sandbox_plan: Some(plan),
    };
    let steps = Arc::new(Mutex::new(VecDeque::from([
        tool_step(
            "c1",
            "exec_command",
            r#"{"cmd":"echo ok","sandbox_permissions":"require_escalated","justification":"test"}"#,
        ),
        final_step("done"),
    ])));
    let (_tx, cancel) = watch::channel(false);

    let summary = run_agent_turn(
        base_context(&dir, RequestPurpose::Chat),
        host.clone(),
        exec,
        move |_, _| std::future::ready(steps.lock().expect("lock").pop_front().expect("step")),
        cancel,
    )
    .await;
    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(host.sandbox_prompt_count.load(Ordering::Acquire), 0);
    assert_eq!(exec_calls.lock().expect("lock").len(), 1);
    let _ = (
        SandboxApprovalKind::Escalation,
        ToolErrorCode::Io,
        ToolFailure::invalid(""),
    );
}

#[tokio::test]
async fn stop_hook_respects_five_continuation_cap_and_pre_model_can_stop() {
    let dir = std::env::temp_dir();
    let stop_count = Arc::new(AtomicUsize::new(0));
    let seen_active_flags = Arc::new(Mutex::new(Vec::new()));

    let host = ScriptedHookHost::new({
        let stop_count = Arc::clone(&stop_count);
        let seen_active_flags = Arc::clone(&seen_active_flags);
        move |req| match req {
            HookDispatchRequest::Stop {
                stop_hook_active, ..
            } => {
                stop_count.fetch_add(1, Ordering::AcqRel);
                seen_active_flags
                    .lock()
                    .expect("lock")
                    .push(*stop_hook_active);
                HookDispatchResponse {
                    should_block: true,
                    continuation_prompt: Some("keep going".into()),
                    ..HookDispatchResponse::default()
                }
            }
            _ => HookDispatchResponse::default(),
        }
    });
    let exec = CapturingExec {
        calls: Arc::new(Mutex::new(Vec::new())),
        sandbox_plan: None,
    };
    let (_tx, cancel) = watch::channel(false);
    let summary = run_agent_turn(
        base_context(&dir, RequestPurpose::Chat),
        host,
        exec,
        |_, _| std::future::ready(final_step("trying to stop")),
        cancel.clone(),
    )
    .await;

    assert_eq!(summary.outcome, TurnOutcome::Complete);
    assert_eq!(
        stop_count.load(Ordering::Acquire),
        usize::from(MAX_CONSECUTIVE_STOP_BLOCKS) + 1
    );
    let flags = seen_active_flags.lock().expect("lock").clone();
    assert_eq!(flags, vec![false, true, true, true, true, true]);

    // PreModelRequest 阻断时不得调用 stream_one
    let model_called = Arc::new(AtomicBool::new(false));
    let stop_host = ScriptedHookHost::new(|req| match req {
        HookDispatchRequest::PreModelRequest { .. } => HookDispatchResponse {
            should_stop: true,
            stop_reason: Some("budget guard".into()),
            ..HookDispatchResponse::default()
        },
        _ => HookDispatchResponse::default(),
    });
    let stop_summary = run_agent_turn(
        base_context(&dir, RequestPurpose::Chat),
        stop_host,
        CapturingExec {
            calls: Arc::new(Mutex::new(Vec::new())),
            sandbox_plan: None,
        },
        {
            let model_called = Arc::clone(&model_called);
            move |_, _| {
                model_called.store(true, Ordering::Release);
                std::future::ready(final_step("never"))
            }
        },
        cancel,
    )
    .await;
    assert_eq!(stop_summary.outcome, TurnOutcome::Interrupted);
    assert!(!model_called.load(Ordering::Acquire));
}
