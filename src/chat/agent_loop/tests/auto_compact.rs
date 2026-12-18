//! T3.1 / T3.2 单元测试：高缓存实报口径、锚点增量不双计、90%/预留触发、
//! 主会话长轮自动压缩（保尾 + 分块摘要）与失败降级边界。

use std::sync::{Arc, Mutex};

use tokio::sync::watch;

use super::*;
use crate::chat::events::{ChatRequest, ModelItem, PromptCacheOptions, RequestPurpose};
use crate::db::chat::Usage;

fn main_context(context_limit: u64, output_limit: Option<u64>) -> ModelContext {
    let req = ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("early-rule: wait for review".into())],
        model: crate::db::chat::ModelSnapshot {
            provider: "opencode-go".into(),
            model: "deepseek-v4.1-flash".into(),
            variant: Some("high".into()),
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("system".into()),
        tools: Arc::new(Vec::new()),
        cache: PromptCacheOptions::default(),
    };
    ModelContext::new(req, std::env::temp_dir())
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(context_limit))
        .with_output_reserve(output_limit)
}

#[test]
fn case_b_high_cache_usage_never_double_counts_cache_or_covered_assistant_items() {
    let u = Usage {
        input: Some(934_594),
        output: Some(244),
        cache_read: Some(933_760),
        ..Default::default()
    };
    // 缓存命中在 input 内：窗口占用必须等于 934,594 + 244 = 934,838。
    assert_eq!(u.context_tokens(), Some(934_838));

    // 锚点记录在 push_response 之后：已覆盖的 AssistantText / ToolCall 参数绝不再加一次。
    let mut ctx = main_context(1_000_000, Some(8_192));
    ctx.push_response(
        "x".repeat(40_000),
        &[ReadyToolCall {
            call_id: "c1".into(),
            name: "read".into(),
            arguments_json: format!(r#"{{"path":"{}"}}"#, "a".repeat(20_000)),
            ordinal: 0,
        }],
    );
    ctx.record_measured_step(Usage {
        input: Some(899_900),
        output: Some(99),
        cache_read: Some(800_000),
        ..Default::default()
    });
    // 刚记录完锚点且尚无新工具结果时，预测值精确等于实测 899,999（未达 900,000）。
    assert_eq!(ctx.predicted_next_tokens(), 899_999);
    let (due_below, _, _) = ctx.auto_compact_trigger_state();
    assert!(
        !due_below,
        "899,999/1,000,000 且预留后 908,191 < 1,000,000 不应提前触发"
    );

    // 追加 4 字符工具结果（+1 token）-> 精确命中 900,000 (90%) 触发线。
    ctx.push_tool_result("c1", "done".into(), false, Vec::new());
    assert_eq!(ctx.predicted_next_tokens(), 900_000);
    let (due_exact, _, _) = ctx.auto_compact_trigger_state();
    assert!(due_exact, "900,000/1,000,000 必须命中 90% 触发线");
}

#[test]
fn reserve_budget_triggers_before_hard_window_overflow() {
    // 20,000 窗口 + 8,192 预留：90% 线为 18,000，但 12,000 + 8,192 >= 20,000 必须提前触发。
    let mut ctx = main_context(20_000, Some(8_192));
    ctx.record_measured_step(Usage {
        input: Some(11_500),
        output: Some(500),
        ..Default::default()
    });
    let (due, predicted, window) = ctx.auto_compact_trigger_state();
    assert_eq!(predicted, 12_000);
    assert_eq!(window, 20_000);
    assert!(due, "predicted + reserve >= window 必须提前触发压缩");
}

#[test]
fn chunked_transcript_splits_large_prefix_without_dropping_older_items() {
    let mut ctx = main_context(1_000_000, Some(4_096));
    ctx.push_tool_result("c-old", "A".repeat(70_000), false, Vec::new());
    ctx.push_tool_result("c-mid", "B".repeat(70_000), false, Vec::new());
    ctx.push_tool_result("c-new", "last-tool-result".into(), false, Vec::new());

    let chunks = ctx.compact_transcript_chunks();
    assert!(chunks.len() >= 2, "超出 120k 字符必须拆成多个累进分块");
    assert!(chunks[0].0.contains("early-rule"));
    assert!(chunks.last().expect("last").0.contains("last-tool-result"));
}

#[tokio::test]
async fn case_c_main_turn_auto_compacts_mid_turn_and_preserves_tail_without_orphans() {
    let mut ctx = main_context(1_000, Some(100));
    for i in 0..5 {
        let cid = format!("call-{i}");
        ctx.push_response(
            String::new(),
            &[ReadyToolCall {
                call_id: cid.clone(),
                name: "read".into(),
                arguments_json: r#"{"path":"src/lib.rs"}"#.into(),
                ordinal: i,
            }],
        );
        let body = if i == 4 {
            "last-tool-result-sentinel".to_string()
        } else {
            "x".repeat(400)
        };
        ctx.push_tool_result(&cid, body, false, Vec::new());
    }
    ctx.record_measured_step(Usage {
        input: Some(920),
        output: Some(10),
        ..Default::default()
    });

    let mut host = RecordingHost::new();
    let summary_calls = Arc::new(Mutex::new(0usize));
    let calls_ref = Arc::clone(&summary_calls);
    let (_tx, cancel) = watch::channel(false);

    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|_req, _cancel| {
            let calls_ref = Arc::clone(&calls_ref);
            async move {
                *calls_ref.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "Handoff: early-rule active, inspected 5 files.".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        &cancel,
    )
    .await
    .expect("main turn auto compact succeeds");

    assert_eq!(*summary_calls.lock().expect("lock"), 1);
    assert!(
        ctx.compact_summary
            .as_deref()
            .is_some_and(|s| s.contains("early-rule"))
    );
    assert!(ctx.measured_anchor().is_none(), "压缩后必须清空旧实测锚点");
    // 保留初始用户消息与最新完整工具对，且不存在悬空 ToolResult。
    let mut seen_calls = std::collections::HashSet::new();
    let mut saw_last_sentinel = false;
    for item in &ctx.items {
        match item {
            ModelItem::AssistantToolCall { call_id, .. } => {
                seen_calls.insert(call_id.clone());
            }
            ModelItem::ToolResult {
                call_id, content, ..
            } => {
                assert!(
                    seen_calls.contains(call_id),
                    "压缩后绝不能出现悬空 ToolResult: {call_id}"
                );
                if content.contains("last-tool-result-sentinel") {
                    saw_last_sentinel = true;
                }
            }
            _ => {}
        }
    }
    assert!(
        saw_last_sentinel,
        "单段长轮压缩后必须保留末段最新工具结果哨兵"
    );
}

#[tokio::test]
async fn main_turn_compact_failure_backs_off_under_hard_limit_and_fails_at_hard_limit() {
    let (_tx, cancel) = watch::channel(false);

    // 软阈值（920 / 1000）失败：不丢原文、设置退避，不抛致命错误。
    let mut soft_ctx = main_context(1_000, Some(0));
    soft_ctx.push_tool_result("c1", "keep-this".into(), false, Vec::new());
    soft_ctx.record_measured_step(Usage {
        input: Some(910),
        output: Some(10),
        ..Default::default()
    });
    let mut host = RecordingHost::new();
    let items_before = soft_ctx.items.len();
    auto_compact::maybe_auto_compact(
        &mut soft_ctx,
        &mut host,
        &|_req, _c| async {
            StreamOutcome {
                deltas: Vec::new(),
                stop: StopReason::Failed {
                    code: "timeout".into(),
                },
                metrics: Default::default(),
            }
        },
        &cancel,
    )
    .await
    .expect("soft failure must back off without fatal error");
    assert_eq!(
        soft_ctx.items.len(),
        items_before,
        "主轮软阈值失败不得静默裁丢旧项"
    );

    // 硬窗口超限（1050 >= 1000）失败：必须明确报错停止。
    let mut hard_ctx = main_context(1_000, Some(0));
    hard_ctx.push_tool_result("c1", "keep-this".into(), false, Vec::new());
    hard_ctx.record_measured_step(Usage {
        input: Some(1_040),
        output: Some(10),
        ..Default::default()
    });
    let err = auto_compact::maybe_auto_compact(
        &mut hard_ctx,
        &mut host,
        &|_req, _c| async {
            StreamOutcome {
                deltas: Vec::new(),
                stop: StopReason::Failed {
                    code: "timeout".into(),
                },
                metrics: Default::default(),
            }
        },
        &cancel,
    )
    .await
    .expect_err("hard window exceeded must fail explicitly");
    assert!(matches!(err, HostError::Failed { code } if code == "context_limit_exceeded"));
}
