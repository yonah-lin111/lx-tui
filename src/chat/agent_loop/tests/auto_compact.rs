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
            provider_metadata_json: None,
        }],
    );
    ctx.record_measured_step(Usage {
        input: Some(359_900),
        output: Some(99),
        cache_read: Some(350_000),
        ..Default::default()
    });
    // 刚记录完锚点且尚无新工具结果时，预测值精确等于实测 359,999（未达 360,000 封顶触发线）。
    assert_eq!(ctx.predicted_next_tokens(), 359_999);
    let (due_below, _, _) = ctx.auto_compact_trigger_state();
    assert!(
        !due_below,
        "359,999/1,000,000 未达 360,000 封顶触发线不应提前触发"
    );

    // 追加 4 字符工具结果（+1 token）-> 精确命中 360,000 封顶触发线。
    ctx.push_tool_result("c1", "done".into(), false, Vec::new());
    assert_eq!(ctx.predicted_next_tokens(), 360_000);
    let (due_exact, _, _) = ctx.auto_compact_trigger_state();
    assert!(due_exact, "360,000/1,000,000 必须命中 360K 封顶触发线");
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
                provider_metadata_json: None,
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

#[test]
fn apply_auto_compact_skips_synthetic_injections_and_retains_full_4_call_parallel_batch() {
    let mut ctx = main_context(1_000, Some(0));
    // 早期普通工具对。
    ctx.push_response(
        String::new(),
        &[ReadyToolCall {
            call_id: "early".into(),
            name: "read".into(),
            arguments_json: r#"{"path":"old.rs"}"#.into(),
            ordinal: 0,
            provider_metadata_json: None,
        }],
    );
    ctx.push_tool_result("early", "old-body".into(), false, Vec::new());
    // 注入一条合成后台通知（绝不能顶替真实人类首条 prompt）。
    ctx.push_user_context("<background-result>Curie done</background-result>".into());
    // 紧接着一个 4 并发工具批次（4 Call + 4 Result = 8 项）。
    let calls: Vec<ReadyToolCall> = (1..=4)
        .map(|i| ReadyToolCall {
            call_id: format!("p{i}"),
            name: "read".into(),
            arguments_json: format!(r#"{{"path":"f{i}.rs"}}"#),
            ordinal: i,
            provider_metadata_json: None,
        })
        .collect();
    ctx.push_response(String::new(), &calls);
    for i in 1..=4 {
        ctx.push_tool_result(
            &format!("p{i}"),
            format!("sentinel-p{i}"),
            false,
            Vec::new(),
        );
    }

    ctx.apply_auto_compact("handoff summary".into());
    // 首条真实人类提示必须保留（未被 synthetic background-result 替换）。
    assert!(
        ctx.items
            .iter()
            .any(|it| matches!(it, ModelItem::UserText(t) if t.contains("early-rule"))),
        "真实人类 prompt 不得被合成注入替换: {:?}",
        ctx.items
    );
    // 4 并发批次的全部 4 个结果必须完整保留（不因落到 Result1 向后跳过而清零）。
    for i in 1..=4 {
        let sentinel = format!("sentinel-p{i}");
        assert!(
            ctx.items.iter().any(
                |it| matches!(it, ModelItem::ToolResult { content, .. } if content == &sentinel)
            ),
            "4 并发工具结果 {sentinel} 必须完整保留: {:?}",
            ctx.items
        );
    }
}

#[tokio::test]
async fn soft_threshold_compact_failure_backs_off_across_minor_item_growth() {
    let mut ctx = main_context(100_000, Some(0));
    ctx.push_tool_result("c1", "keep".into(), false, Vec::new());
    ctx.record_measured_step(Usage {
        input: Some(90_000),
        output: Some(1_000),
        ..Default::default()
    });
    let mut host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);
    let summary_calls = Arc::new(Mutex::new(0usize));
    let calls_ref = Arc::clone(&summary_calls);

    let fail_stream = move |_req: ChatRequest, _c: watch::Receiver<bool>| {
        let calls_ref = Arc::clone(&calls_ref);
        async move {
            *calls_ref.lock().expect("lock") += 1;
            StreamOutcome {
                deltas: Vec::new(),
                stop: StopReason::Failed {
                    code: "timeout".into(),
                },
                metrics: Default::default(),
            }
        }
    };

    auto_compact::maybe_auto_compact(&mut ctx, &mut host, &fail_stream, &cancel)
        .await
        .expect("first soft failure");
    assert_eq!(*summary_calls.lock().expect("lock"), 1);

    // 新增一条小工具结果（items.len() 变了但预测增量远低于 5% 窗口）：必须退避不再重复调摘要模型！
    ctx.push_tool_result("c2", "tiny".into(), false, Vec::new());
    auto_compact::maybe_auto_compact(&mut ctx, &mut host, &fail_stream, &cancel)
        .await
        .expect("backed off");
    assert_eq!(
        *summary_calls.lock().expect("lock"),
        1,
        "软阈值失败后小幅增长不得每步重试摘要模型"
    );
}

/// 1M 大窗口模型不得拖到 900K 才压缩，必须在 `DEFAULT_AUTO_COMPACT_CAP_TOKENS`（360K）触发。
#[test]
fn one_million_window_caps_auto_compact_trigger_at_360k() {
    let mut ctx = main_context(1_000_000, None);
    *ctx.items_mut() = vec![ModelItem::UserText("task".into())];
    ctx.record_measured_step(Usage {
        input: Some(359_000),
        output: Some(500),
        ..Default::default()
    });
    assert!(
        !ctx.auto_compact_trigger_state().0,
        "below 360K should not trigger"
    );

    ctx.record_measured_step(Usage {
        input: Some(360_000),
        output: Some(1_000),
        ..Default::default()
    });
    assert!(
        ctx.auto_compact_trigger_state().0,
        "at 361K on 1M window must trigger auto-compact cap"
    );
}

/// Auto-Compact 触发前优先尝试零 LLM 成本 Micro-Compact；若清理后已回落到 360K 触发线以下，
/// 不得发起 LLM 摘要请求。
#[tokio::test]
async fn auto_compact_tries_micro_compact_first_and_skips_llm_when_below_threshold() {
    let mut items = vec![ModelItem::UserText("long task".into())];
    // 20 个工具 × 80 KiB ≈ 400K tokens（超过 360K 封顶，但清掉最老 10 个后仅剩 ~200K）。
    for i in 0..20 {
        let cid = format!("c{i}");
        items.push(ModelItem::AssistantToolCall {
            call_id: cid.clone(),
            name: "read".into(),
            input: serde_json::json!({"path": format!("src/f{i}.rs")}),
            provider_metadata_json: None,
        });
        items.push(ModelItem::ToolResult {
            call_id: cid,
            content: "a".repeat(80 * 1024),
            is_error: false,
            images: Vec::new(),
        });
    }
    let mut ctx = main_context(1_000_000, None);
    *ctx.items_mut() = items;
    assert!(ctx.auto_compact_trigger_state().0);

    let mut host = RecordingHost::new();
    let (_tx, cancel) = watch::channel(false);
    let summary_calls = Arc::new(Mutex::new(0usize));
    let calls_ref = Arc::clone(&summary_calls);

    let never_called = move |_req: ChatRequest, _c: watch::Receiver<bool>| {
        let calls_ref = Arc::clone(&calls_ref);
        async move {
            *calls_ref.lock().expect("lock") += 1;
            StreamOutcome {
                deltas: Vec::new(),
                stop: StopReason::Complete,
                metrics: Default::default(),
            }
        }
    };

    auto_compact::maybe_auto_compact(&mut ctx, &mut host, &never_called, &cancel)
        .await
        .expect("micro-compact absorbed pressure");
    assert_eq!(
        *summary_calls.lock().expect("lock"),
        0,
        "LLM summarizer must be skipped when micro-compact brings context below 360K"
    );
    assert!(!ctx.auto_compact_trigger_state().0);
}

#[tokio::test]
async fn auto_compact_pauses_after_three_consecutive_ineffective_compactions() {
    let mut host = RecordingHost::default();
    let (_tx, cancel) = watch::channel(false);
    let calls = Arc::new(Mutex::new(0usize));
    let calls_ref = Arc::clone(&calls);
    // 每次返回超长摘要使压缩后估算仍 >= 压缩前的 90%（净回收 < 10%）。
    let bloated_summary = move |_req: ChatRequest, _cancel: watch::Receiver<bool>| {
        let calls_ref = Arc::clone(&calls_ref);
        async move {
            *calls_ref.lock().expect("lock") += 1;
            StreamOutcome {
                deltas: vec![ChatDelta::Part(PartDelta {
                    kind: PartKind::Text,
                    text: "bloated-summary ".repeat(260),
                    metadata: None,
                })],
                stop: StopReason::Complete,
                metrics: Default::default(),
            }
        }
    };

    let mut ctx = main_context(2_000, None);
    ctx.items = vec![
        ModelItem::UserText("x".repeat(1_200)),
        ModelItem::AssistantText("y".repeat(1_200)),
        ModelItem::UserText("t1".repeat(600)),
        ModelItem::AssistantText("t2".repeat(600)),
        ModelItem::UserText("t3".repeat(600)),
        ModelItem::AssistantText("t4".repeat(600)),
    ];
    // 调整窗口使每次都在 90% 软阈值之上、硬窗口之下。
    let initial = ctx.estimated_tokens();
    ctx.context_limit = Some(initial.saturating_add(150));
    for _ in 0..4 {
        if ctx.items.len() <= 5 {
            ctx.items.insert(0, ModelItem::UserText("p".repeat(80)));
            ctx.items
                .insert(1, ModelItem::AssistantText("q".repeat(80)));
        }
        let est = ctx.estimated_tokens();
        // 保持 predicted 位于 [90% * window, window) 软阈值区间内。
        ctx.context_limit = Some(est.saturating_add(20));
        auto_compact::maybe_auto_compact(&mut ctx, &mut host, &bloated_summary, &cancel)
            .await
            .expect("ok");
    }
    assert!(
        ctx.auto_compact_thrashing,
        "3 consecutive ineffective compactions must trip thrashing breaker"
    );
    assert_eq!(
        *calls.lock().expect("lock"),
        3,
        "4th call under soft threshold must be skipped after thrashing breaker trips"
    );
}

/// W3c：已有 8k 字符前序摘要 + 118k 字符新历史且末尾带唯一失败测试名时，
/// 不得在单块内静默截断块尾而推进检查点；末尾唯一事实必须进入后续摘要块。
#[tokio::test]
async fn auto_compact_preserves_tail_fact_when_prior_summary_reduces_chunk_budget() {
    let mut ctx = main_context(20_000, None);
    ctx.compact_summary = Some("S".repeat(8_000));
    // 构造 6 项各 ~19.5k 字符（总计 ~117k），最后一项附唯一未解决测试名。
    let unique_tail_fact = "UNIQUE_UNRESOLVED_TEST_SH32_WORK_MODE_ASSERT";
    let mut items = Vec::new();
    for i in 0..5 {
        items.push(ModelItem::AssistantText(format!(
            "block-{i}: {}",
            "x".repeat(19_500)
        )));
    }
    items.push(ModelItem::AssistantText(format!(
        "final block: {} {unique_tail_fact}",
        "y".repeat(19_000)
    )));
    *ctx.items_mut() = items;

    let mut host = RecordingHost::default();
    let (_tx, cancel) = watch::channel(false);
    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_ref = Arc::clone(&captured_prompts);

    let capture_stream = move |req: ChatRequest, _cancel: watch::Receiver<bool>| {
        let captured_ref = Arc::clone(&captured_ref);
        async move {
            let prompt_text = req
                .items
                .iter()
                .filter_map(|it| match it {
                    ModelItem::UserText(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            captured_ref.lock().expect("lock").push(prompt_text);
            StreamOutcome {
                deltas: vec![ChatDelta::Part(PartDelta {
                    kind: PartKind::Text,
                    text: "compact summary".into(),
                    metadata: None,
                })],
                stop: StopReason::Complete,
                metrics: Default::default(),
            }
        }
    };

    auto_compact::maybe_auto_compact(&mut ctx, &mut host, &capture_stream, &cancel)
        .await
        .expect("auto compact ok");

    let prompts = captured_prompts.lock().expect("lock");
    assert!(
        prompts.len() >= 2,
        "8k prior summary + 117k items must spill overflow unit into a second chunk, got {} chunks",
        prompts.len()
    );
    assert!(
        prompts.iter().any(|p| p.contains(unique_tail_fact)),
        "tail unique failure fact must never be silently truncated across chunk boundaries"
    );
    assert!(
        prompts
            .iter()
            .all(|p| !p.contains("older turn(s) were omitted")),
        "multi-chunk rolling compact must not falsely report other chunks as omitted turns"
    );
}

#[tokio::test]
async fn hot_micro_compact_protects_current_turn_reads_while_cold_cache_clears_them() {
    let mut ctx = main_context(250_000, None);
    let mut items = vec![ModelItem::UserText("current turn".into())];
    // 在当前用户轮中塞入 15 次大体积 `read`（约 225K tokens，足够超过 30K 阈值与 200K 软上限）。
    for i in 0..15 {
        let call_id = format!("read-cur-{i}");
        items.push(ModelItem::AssistantToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            input: serde_json::json!({"path": format!("f{i}.rs")}),
            provider_metadata_json: None,
        });
        items.push(ModelItem::ToolResult {
            call_id,
            content: "r".repeat(60_000),
            is_error: false,
            images: Vec::new(),
        });
    }
    *ctx.items_mut() = items;

    let ttl_ms = 10 * 60 * 1_000;
    let mut host = RecordingHost::default();
    // 1. 热缓存软压力（空闲仅 10s，非 force）：本轮 `read` 全部受保护，不触发清理。
    let cleared_hot = super::super::micro_compact::maybe_micro_compact(
        &mut host,
        &mut ctx,
        Some(10_000),
        ttl_ms,
        false,
    )
    .await;
    assert!(
        !cleared_hot,
        "hot soft pressure must protect current-turn read results"
    );

    // 2. 冷缓存路径（空闲 15 分钟 >= 10m TTL）：缓存已过期，旧 `read`（除最近 10 条）应被清理。
    let cleared_cold = super::super::micro_compact::maybe_micro_compact(
        &mut host,
        &mut ctx,
        Some(15 * 60 * 1_000),
        ttl_ms,
        false,
    )
    .await;
    assert!(
        cleared_cold,
        "cold cache path should still clear older reads to save tokens"
    );
}

#[test]
fn pack_next_compact_chunk_keeps_tool_call_and_result_paired_and_bounds_oversized_unit() {
    use crate::chat::agent_loop::auto_compact::pack_next_compact_chunk;
    let items = vec![
        ModelItem::AssistantText("a".repeat(200)),
        ModelItem::AssistantToolCall {
            call_id: "c1".into(),
            name: "read".into(),
            input: serde_json::json!({"path": "src/lib.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "c1".into(),
            content: "b".repeat(220),
            images: Vec::new(),
            is_error: false,
        },
    ];
    // 预算能装下第 0 项（~215 chars），加上 call(~70) 还放得下，但加上 result(~240) 会超预算：
    // 必须整对顺延到下一块，绝不把 AssistantToolCall 留在第一块、ToolResult 拆到第二块。
    let (chunk1, count1, next1) = pack_next_compact_chunk(&items, 0, 320).expect("chunk 1");
    assert_eq!(count1, 1);
    assert_eq!(next1, 1);
    assert!(
        !chunk1.contains("### Tool call"),
        "call must not split from result"
    );

    let (chunk2, count2, next2) = pack_next_compact_chunk(&items, next1, 500).expect("chunk 2");
    assert_eq!(count2, 2);
    assert_eq!(next2, 3);
    assert!(chunk2.contains("### Tool call `read`"));
    assert!(chunk2.contains("### Tool result (c1"));

    // 单项超限时严格不超过预算，且保留头尾与省略计数。
    let huge = vec![ModelItem::UserText(format!(
        "HEAD_FACT {} TAIL_CONSTRAINT",
        "x".repeat(600)
    ))];
    let (bounded, cnt, nxt) = pack_next_compact_chunk(&huge, 0, 220).expect("bounded");
    assert_eq!(cnt, 1);
    assert_eq!(nxt, 1);
    assert!(
        bounded.chars().count() <= 220,
        "len={}",
        bounded.chars().count()
    );
    assert!(bounded.contains("HEAD_FACT"), "{bounded}");
    assert!(bounded.contains("TAIL_CONSTRAINT"), "{bounded}");
    assert!(bounded.contains("chars omitted"), "{bounded}");
}
