//! `llm_runner` 单元测试：结构化判定解析、`prompt` 无工具与 `agent` 只读步数/零递归上限。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::watch;

use crate::chat::client::StreamOutcome;
use crate::chat::events::{ChatDelta, ModelStepStop, PartDelta, PartKind, StopReason};
use crate::chat::hooks::llm_runner::{
    HookLlmKind, HookLlmRequest, HookModelTarget, parse_llm_hook_verdict, run_agent_with_stream,
    run_prompt_with_stream,
};
use crate::db::chat::ModelSnapshot;

fn dummy_target() -> HookModelTarget {
    HookModelTarget {
        model: ModelSnapshot {
            provider: "openai".into(),
            model: "gpt-4.1-mini".into(),
            variant: None,
        },
        transport_kind: "openai".into(),
        base_url: "https://example.invalid".into(),
        api_key: None,
        variant_params: None,
        idle_timeout: Duration::from_secs(5),
    }
}

fn text_outcome(text: &str) -> StreamOutcome {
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

#[test]
fn parse_verdict_supports_plain_and_fenced_json() {
    let v1 = parse_llm_hook_verdict(r#"{"ok":true}"#).expect("plain");
    assert!(v1.ok);
    assert!(v1.reason.is_none());

    let v2 = parse_llm_hook_verdict("```json\n{\"ok\":false,\"reason\":\"missing tests\"}\n```")
        .expect("fenced");
    assert!(!v2.ok);
    assert_eq!(v2.reason.as_deref(), Some("missing tests"));

    assert!(parse_llm_hook_verdict("not json").is_err());
}

#[tokio::test]
async fn prompt_runner_uses_zero_tools_and_parses_verdict() {
    let req = HookLlmRequest {
        kind: HookLlmKind::Prompt,
        prompt: "Check safety".into(),
        model_override: None,
        timeout_sec: 10,
        cwd: PathBuf::from("/tmp"),
        event_input_json: "{}".into(),
        default_model: Some(dummy_target()),
    };
    let (_tx, cancel) = watch::channel(false);
    let verdict = run_prompt_with_stream(
        &req,
        &dummy_target(),
        Duration::from_secs(5),
        cancel,
        |chat_req, _c| async move {
            assert!(chat_req.tools.is_empty(), "prompt hook 必须无工具");
            text_outcome(r#"{"ok":false,"reason":"unsafe"}"#)
        },
    )
    .await
    .expect("verdict");
    assert!(!verdict.ok);
    assert_eq!(verdict.reason.as_deref(), Some("unsafe"));
}

#[tokio::test]
async fn agent_runner_restricts_to_readonly_tools_and_enforces_max_steps() {
    let dir = std::env::temp_dir().join(format!("lx-hook-agent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("dir");
    std::fs::write(dir.join("note.txt"), "hello hook\n").expect("write");

    let req = HookLlmRequest {
        kind: HookLlmKind::Agent { max_steps: 3 },
        prompt: "Inspect note.txt".into(),
        model_override: None,
        timeout_sec: 10,
        cwd: dir.clone(),
        event_input_json: "{}".into(),
        default_model: Some(dummy_target()),
    };
    let (_tx, cancel) = watch::channel(false);
    let step = Arc::new(AtomicUsize::new(0));
    let verdict = run_agent_with_stream(
        &req,
        &dummy_target(),
        3,
        Duration::from_secs(5),
        cancel.clone(),
        {
            let step = Arc::clone(&step);
            move |chat_req, _c| {
                let n = step.fetch_add(1, Ordering::AcqRel);
                let tool_names: Vec<&str> =
                    chat_req.tools.iter().map(|t| t.name.as_str()).collect();
                assert_eq!(tool_names, vec!["read", "search", "curr_time"]);
                async move {
                    if n == 0 {
                        StreamOutcome {
                            deltas: vec![
                                ChatDelta::ToolInputStarted {
                                    call_id: "c1".into(),
                                    name: "read".into(),
                                    ordinal: 0,
                                },
                                ChatDelta::ToolInputEnded {
                                    call_id: "c1".into(),
                                    arguments_json: r#"{"path":"note.txt"}"#.into(),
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
                    } else {
                        text_outcome(r#"{"ok":true}"#)
                    }
                }
            }
        },
    )
    .await
    .expect("agent verdict");
    assert!(verdict.ok);
    assert_eq!(step.load(Ordering::Acquire), 2);

    // 超过 max_steps 时必须熔断
    let exceeded = run_agent_with_stream(
        &req,
        &dummy_target(),
        1,
        Duration::from_secs(5),
        cancel,
        |_chat_req, _c| async move {
            StreamOutcome {
                deltas: vec![
                    ChatDelta::ToolInputStarted {
                        call_id: "c_loop".into(),
                        name: "curr_time".into(),
                        ordinal: 0,
                    },
                    ChatDelta::ToolInputEnded {
                        call_id: "c_loop".into(),
                        arguments_json: "{}".into(),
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
        },
    )
    .await
    .expect_err("exceeded max steps");
    assert!(exceeded.contains("maxSteps"));

    let _ = std::fs::remove_dir_all(&dir);
}
