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

/// A0 复现夹具：DB 支撑的最小主会话 host，把 `notify_auto_compact` 直接接到持久化边界。
struct DbAutoCompactHost {
    db: crate::db::Database,
    workspace: std::path::PathBuf,
    session_id: String,
    in_memory_checkpoints: Vec<crate::db::chat::CompactCheckpoint>,
    notify_calls: usize,
}

impl DbAutoCompactHost {
    fn active_in_memory(&self) -> Option<&crate::db::chat::CompactCheckpoint> {
        self.in_memory_checkpoints
            .iter()
            .rev()
            .find(|cp| cp.is_active() && !cp.kind.is_report())
    }
}

impl AgentHost for DbAutoCompactHost {
    fn send(&mut self, _request: AgentHostRequest) {}

    fn notify_auto_compact(
        &mut self,
        notice: &crate::chat::compact::AutoCompactNotice,
    ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
        self.notify_calls += 1;
        let result = match &notice.scope {
            crate::chat::compact::AutoCompactScope::CompletedPrefix {
                assistant_id,
                end_assistant_id,
                base_checkpoint_id,
                expected_revision,
                start_sequence,
                end_sequence,
                operation_id,
            } => self
                .db
                .commit_completed_prefix_auto_compact(
                    &self.workspace,
                    &crate::db::chat::CompletedPrefixCompactCommit {
                        session_id: self.session_id.clone(),
                        active_assistant_id: assistant_id.clone(),
                        end_assistant_id: end_assistant_id.clone(),
                        base_checkpoint_id: base_checkpoint_id.clone(),
                        expected_revision: *expected_revision,
                        start_sequence: *start_sequence,
                        end_sequence: *end_sequence,
                        summary_text: notice.summary.clone(),
                        model_label: notice.model_label.clone(),
                        operation_id: operation_id.clone(),
                    },
                )
                .map(|committed| Some(committed.checkpoint))
                .map_err(|err| HostError::Failed {
                    code: err.code().to_string(),
                }),
            crate::chat::compact::AutoCompactScope::InTurn => self
                .db
                .persist_auto_compact_boundary(
                    &self.workspace,
                    &self.session_id,
                    &notice.summary,
                    &notice.model_label,
                )
                .map(|persisted| persisted.formal_checkpoint)
                .map_err(|err| HostError::Failed {
                    code: err.code().to_string(),
                }),
        };
        if let Ok(Some(cp)) = &result
            && !self.in_memory_checkpoints.iter().any(|c| c.id == cp.id)
        {
            self.in_memory_checkpoints.push(cp.clone());
        }
        async move { result.map(|_| ()) }
    }
}

fn request_contains_marker(req: &ChatRequest, marker: &str) -> bool {
    req.items.iter().any(|item| match item {
        ModelItem::UserText(t)
        | ModelItem::AssistantText(t)
        | ModelItem::AssistantSignedText { text: t, .. }
        | ModelItem::AssistantReasoning { text: t, .. } => t.contains(marker),
        ModelItem::UserContent { text, .. } => text.contains(marker),
        ModelItem::AssistantToolCall { input, .. } => input.to_string().contains(marker),
        ModelItem::ToolResult { content, .. } => content.contains(marker),
    }) || req.turns.iter().any(|t| t.text.contains(marker))
}

fn count_compact_summary_blocks(req: &ChatRequest) -> usize {
    req.items
        .iter()
        .filter(|item| match item {
            ModelItem::UserText(t) => t.contains("<compact_summary"),
            ModelItem::UserContent { text, .. } => text.contains("<compact_summary"),
            _ => false,
        })
        .count()
}

fn count_marker_occurrences_in_items(req: &ChatRequest, marker: &str) -> usize {
    req.items
        .iter()
        .filter(|item| match item {
            ModelItem::UserText(t)
            | ModelItem::AssistantText(t)
            | ModelItem::AssistantSignedText { text: t, .. }
            | ModelItem::AssistantReasoning { text: t, .. } => t.contains(marker),
            ModelItem::UserContent { text, .. } => text.contains(marker),
            ModelItem::AssistantToolCall { input, .. } => input.to_string().contains(marker),
            ModelItem::ToolResult { content, .. } => content.contains(marker),
        })
        .count()
}

struct A0TurnTwoObservation {
    formal_checkpoint_end_seq: Option<i64>,
    last_completed_prefix_seq: i64,
    turn1_summary_prompt_has_old_prefix: bool,
    turn1_summary_prompt_has_current_user: bool,
    turn1_summary_prompt_has_cd_result: bool,
    in_process_has_old_prefix: bool,
    reloaded_has_old_prefix: bool,
    in_process_summary_count: usize,
    reloaded_summary_count: usize,
    in_process_current_user_count: usize,
    reloaded_current_user_count: usize,
    in_process_final_count: usize,
    reloaded_final_count: usize,
    turn1_summary_calls: usize,
    turn2_summary_calls: usize,
}

async fn run_a0_cross_turn_scenario(
    label: &str,
    with_completed_prefix_plan: bool,
) -> A0TurnTwoObservation {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-a0-repro-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("workspace dir");
    let db_path = root.join("lx.db");
    let db = crate::db::Database::open(&db_path).expect("open test db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: Some("medium".into()),
    };

    // 1. 构造已完结的旧历史轮（含 OLD_PREFIX、早期约束、失败工具与变更结果）。
    let t0 = db
        .begin_turn(
            &root,
            None,
            "OLD_PREFIX early-constraint: keep edit uniqueness strict",
            &model,
        )
        .expect("begin t0");
    let session_id = t0.session_id.clone();
    let fail_edit = db
        .begin_tool_call(
            &root,
            &session_id,
            &t0.assistant_message_id,
            "t0-edit-fail",
            "edit",
            r#"{"path":"src/lib.rs","old_string":"missing","new_string":"ok"}"#,
        )
        .expect("begin fail edit");
    db.mark_tool_running(&root, &fail_edit).expect("run fail");
    db.finish_tool_call(
        &root,
        &fail_edit,
        &crate::db::chat::ToolCallResult {
            status: crate::db::chat::ToolTerminalStatus::Failed,
            result_json: Some(r#"{"code":"patch_context_mismatch"}"#.into()),
            error_text: Some("old_string not found".into()),
            model_output: Some(
                r#"{"code":"patch_context_mismatch","error":"old_string not found"}"#.into(),
            ),
        },
    )
    .expect("finish fail edit");
    db.finish(
        &root,
        &t0.assistant_message_id,
        &[crate::db::chat::ChatPart {
            position: 1,
            kind: "text".into(),
            content: "OLD_PREFIX edit recovered and applied.".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage {
            input: Some(180_000),
            output: Some(600),
            ..Default::default()
        },
    )
    .expect("finish t0");

    let t1 = db
        .begin_turn(
            &root,
            Some(&session_id),
            "OLD_PREFIX verify previous workspace state",
            &model,
        )
        .expect("begin t1");
    db.finish(
        &root,
        &t1.assistant_message_id,
        &[crate::db::chat::ChatPart {
            position: 0,
            kind: "text".into(),
            content: "OLD_PREFIX all prior checks passed.".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &crate::db::chat::TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage {
            input: Some(360_039),
            output: Some(1_349),
            ..Default::default()
        },
    )
    .expect("finish t1");

    // 按真实消息 ID 查 DB 分配的最后已完成 assistant sequence，不写死编号。
    let stored_before_active = db
        .load_chat_session(&root, &session_id)
        .expect("load")
        .expect("session");
    let last_completed_prefix_seq = stored_before_active
        .iter()
        .find(|m| m.external_id == t1.assistant_message_id)
        .expect("t1 assistant")
        .sequence;

    // 2. 启动活跃轮（对应事故 turn 22）：CURRENT_USER + streaming assistant + change_directory。
    let t_active = db
        .begin_turn(
            &root,
            Some(&session_id),
            "CURRENT_USER merge feature worktree into dev",
            &model,
        )
        .expect("begin active");
    let stored_active = db
        .load_chat_session(&root, &session_id)
        .expect("load active")
        .expect("session");
    let cwd_switches = db.cwd_switches(&root, &session_id).expect("cwd switches");
    let assembled_t1 = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &stored_active,
        draft: "CURRENT_USER merge feature worktree into dev",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_048_576),
        output_limit: Some(65_536),
        variant_params: None,
        compact: None,
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &cwd_switches,
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });

    let completed_prefix_plan = if with_completed_prefix_plan {
        let expected_revision = db.session_revision(&session_id).expect("rev");
        let db_active_cp = db.active_checkpoint(&root, &session_id).expect("active cp");
        crate::chat::context::plan_completed_prefix(
            &crate::chat::context::CompletedPrefixPlanInput {
                assembly: &assembled_t1,
                stored_messages: &stored_active,
                session_id: &session_id,
                active_assistant_id: &t_active.assistant_message_id,
                pane_active_checkpoint_id: db_active_cp.as_ref().map(|cp| cp.id.as_str()),
                db_active_checkpoint: db_active_cp.as_ref(),
                expected_revision,
            },
        )
    } else {
        None
    };

    // 固定旧触发策略（1M 窗口 + 360k 封顶），首步响应返回 361,962 / 694 并调用 change_directory。
    let mut ctx = ModelContext::new(assembled_t1.request, root.clone())
        .with_synthetic_user_indices(assembled_t1.synthetic_user_indices)
        .with_completed_prefix_plan(completed_prefix_plan)
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(1_048_576))
        .with_output_reserve(Some(65_536));
    ctx.push_response(
        String::new(),
        &[ReadyToolCall {
            call_id: "cd-1".into(),
            name: "change_directory".into(),
            arguments_json: r#"{"directory":"sub"}"#.into(),
            ordinal: 0,
            provider_metadata_json: None,
        }],
    );
    ctx.record_measured_step(Usage {
        input: Some(361_962),
        output: Some(694),
        ..Default::default()
    });
    let cd_ticket = db
        .begin_tool_call(
            &root,
            &session_id,
            &t_active.assistant_message_id,
            "cd-1",
            "change_directory",
            r#"{"directory":"sub"}"#,
        )
        .expect("begin cd");
    db.mark_tool_running(&root, &cd_ticket).expect("run cd");
    db.finish_tool_call(
        &root,
        &cd_ticket,
        &crate::db::chat::ToolCallResult {
            status: crate::db::chat::ToolTerminalStatus::Completed,
            result_json: Some(r#"{"cwd":"sub"}"#.into()),
            error_text: None,
            model_output: Some("changed directory to sub".into()),
        },
    )
    .expect("finish cd");
    let _ = db
        .record_cwd_switch(
            &root,
            &crate::db::cwd_switch::CwdSwitchCommit {
                session_id: session_id.clone(),
                from_cwd: root.to_string_lossy().into_owned(),
                to_cwd: root.join("sub").to_string_lossy().into_owned(),
                source: crate::db::cwd_switch::CwdSwitchSource::Tool,
                injected_prompt: String::new(),
            },
        )
        .expect("record cwd switch");
    ctx.push_tool_result("cd-1", "changed directory to sub".into(), false, Vec::new());

    let mut host = DbAutoCompactHost {
        db,
        workspace: root.clone(),
        session_id: session_id.clone(),
        in_memory_checkpoints: Vec::new(),
        notify_calls: 0,
    };
    let (_tx, cancel) = watch::channel(false);
    let turn1_calls = Arc::new(Mutex::new(0usize));
    let t1_calls_ref = Arc::clone(&turn1_calls);
    let turn1_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let t1_prompts_ref = Arc::clone(&turn1_prompts);
    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|req, _c| {
            let calls = Arc::clone(&t1_calls_ref);
            let prompts = Arc::clone(&t1_prompts_ref);
            async move {
                *calls.lock().expect("lock") += 1;
                let text = req
                    .items
                    .iter()
                    .filter_map(|it| match it {
                        ModelItem::UserText(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                prompts.lock().expect("lock").push(text);
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "COMPACTED_SUMMARY_OF_OLD_TURNS: early-constraint preserved, edit recovered.".into(),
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
    .expect("turn 1 auto compact");

    // 模拟压后本轮继续执行 18 次工具并输出 FINAL_AFTER_COMPACT，以 42,240 / 348 结束。
    for idx in 1..=18 {
        let cid = format!("after-{idx}");
        let ticket = host
            .db
            .begin_tool_call(
                &root,
                &session_id,
                &t_active.assistant_message_id,
                &cid,
                "read",
                &format!(r#"{{"path":"src/f{idx}.rs"}}"#),
            )
            .expect("begin after tool");
        host.db
            .mark_tool_running(&root, &ticket)
            .expect("run after tool");
        host.db
            .finish_tool_call(
                &root,
                &ticket,
                &crate::db::chat::ToolCallResult {
                    status: crate::db::chat::ToolTerminalStatus::Completed,
                    result_json: Some(r#"{"ok":true}"#.into()),
                    error_text: None,
                    model_output: Some(format!("after-output-{idx}")),
                },
            )
            .expect("finish after tool");
    }
    host.db
        .finish(
            &root,
            &t_active.assistant_message_id,
            &[crate::db::chat::ChatPart {
                position: 20,
                kind: "text".into(),
                content: "FINAL_AFTER_COMPACT merge completed cleanly.".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &crate::db::chat::TurnOutcome::Complete {
                stop_reason: Some("stop".into()),
            },
            Usage {
                input: Some(42_240),
                output: Some(348),
                ..Default::default()
            },
        )
        .expect("finish active turn");

    // 3. 下一轮只发短问题：同时检查（a）同进程继续 与（b）销毁内存后从测试 DB 重新加载。
    let t_next = host
        .db
        .begin_turn(
            &root,
            Some(&session_id),
            "FOLLOW_UP_SHORT_QUESTION did everything merge?",
            &model,
        )
        .expect("begin next turn");
    let _ = &t_next.assistant_message_id;

    let in_proc_compact = host
        .active_in_memory()
        .map(|cp| crate::chat::context::CompactContext {
            end_sequence: cp.end_sequence,
            summary: cp.summary_text.clone(),
            model_label: cp.model_label.clone(),
        });
    let in_proc_messages = host
        .db
        .load_chat_session(&root, &session_id)
        .expect("load in proc")
        .expect("session");
    let in_proc_cwds = host
        .db
        .cwd_switches(&root, &session_id)
        .expect("cwd switches");
    let assembled_in_proc = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &in_proc_messages,
        draft: "FOLLOW_UP_SHORT_QUESTION did everything merge?",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_048_576),
        output_limit: Some(65_536),
        variant_params: None,
        compact: in_proc_compact.as_ref(),
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &in_proc_cwds,
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });

    // 销毁内存状态，重新打开测试 DB 恢复。
    drop(host);
    let reopened_db = crate::db::Database::open(&db_path).expect("reopen test db");
    let reloaded_cp = reopened_db
        .active_checkpoint(&root, &session_id)
        .expect("active cp");
    let reloaded_compact = reloaded_cp
        .as_ref()
        .map(|cp| crate::chat::context::CompactContext {
            end_sequence: cp.end_sequence,
            summary: cp.summary_text.clone(),
            model_label: cp.model_label.clone(),
        });
    let reloaded_messages = reopened_db
        .load_chat_session(&root, &session_id)
        .expect("reload messages")
        .expect("session");
    let reloaded_cwds = reopened_db
        .cwd_switches(&root, &session_id)
        .expect("reload cwds");
    let assembled_reloaded = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &reloaded_messages,
        draft: "FOLLOW_UP_SHORT_QUESTION did everything merge?",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_048_576),
        output_limit: Some(65_536),
        variant_params: None,
        compact: reloaded_compact.as_ref(),
        model_identity: None,
        environment: None,
        instructions: None,
        skills: None,
        mcp: None,
        model_switches: &[],
        permission_switches: &[],
        cwd_switches: &reloaded_cwds,
        hook_contexts: &[],
        skill_blocks: &[],
        runtime_summary: None,
        supports_image_input: true,
        current_user_sequence: None,
    });

    // 第二轮模拟用量由“实际请求是否重新回放了 OLD_PREFIX”动态决定，不硬塞 388,537。
    let reloaded_has_old_prefix =
        request_contains_marker(&assembled_reloaded.request, "OLD_PREFIX");
    let mock_turn2_input = if reloaded_has_old_prefix {
        388_537
    } else {
        25_000
    };
    let mut ctx_t2 = ModelContext::new(assembled_reloaded.request.clone(), root.clone())
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(1_048_576))
        .with_output_reserve(Some(65_536));
    ctx_t2.push_response(
        String::new(),
        &[ReadyToolCall {
            call_id: "plan-1".into(),
            name: "update_todo".into(),
            arguments_json: r#"{"steps":[]}"#.into(),
            ordinal: 0,
            provider_metadata_json: None,
        }],
    );
    ctx_t2.record_measured_step(Usage {
        input: Some(mock_turn2_input),
        output: Some(240),
        ..Default::default()
    });
    ctx_t2.push_tool_result("plan-1", "updated".into(), false, Vec::new());

    let turn2_calls = Arc::new(Mutex::new(0usize));
    let t2_calls_ref = Arc::clone(&turn2_calls);
    let mut host2 = RecordingHost::default();
    auto_compact::maybe_auto_compact(
        &mut ctx_t2,
        &mut host2,
        &|_req, _c| {
            let calls = Arc::clone(&t2_calls_ref);
            async move {
                *calls.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "second summary".into(),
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
    .expect("turn 2 auto compact check");

    let combined_t1_prompt = turn1_prompts.lock().expect("lock").join("\n");
    let obs = A0TurnTwoObservation {
        formal_checkpoint_end_seq: reloaded_cp.map(|cp| cp.end_sequence),
        last_completed_prefix_seq,
        turn1_summary_prompt_has_old_prefix: combined_t1_prompt.contains("OLD_PREFIX"),
        turn1_summary_prompt_has_current_user: combined_t1_prompt.contains("CURRENT_USER"),
        turn1_summary_prompt_has_cd_result: combined_t1_prompt.contains("changed directory to sub"),
        in_process_has_old_prefix: request_contains_marker(
            &assembled_in_proc.request,
            "OLD_PREFIX",
        ),
        reloaded_has_old_prefix,
        in_process_summary_count: count_compact_summary_blocks(&assembled_in_proc.request),
        reloaded_summary_count: count_compact_summary_blocks(&assembled_reloaded.request),
        in_process_current_user_count: count_marker_occurrences_in_items(
            &assembled_in_proc.request,
            "CURRENT_USER",
        ),
        reloaded_current_user_count: count_marker_occurrences_in_items(
            &assembled_reloaded.request,
            "CURRENT_USER",
        ),
        in_process_final_count: count_marker_occurrences_in_items(
            &assembled_in_proc.request,
            "FINAL_AFTER_COMPACT",
        ),
        reloaded_final_count: count_marker_occurrences_in_items(
            &assembled_reloaded.request,
            "FINAL_AFTER_COMPACT",
        ),
        turn1_summary_calls: *turn1_calls.lock().expect("lock"),
        turn2_summary_calls: *turn2_calls.lock().expect("lock"),
    };
    let _ = std::fs::remove_dir_all(&root);
    obs
}

/// A0 复现基线（无计划路径）：无正式前缀计划时仅落临时游标，finish 后无正式检查点，
/// 导致同进程继续与重启加载都会把 `OLD_PREFIX` 重新回放进下一轮请求并再次触发压缩。
#[tokio::test]
async fn a0_repro_legacy_in_turn_auto_compact_replays_old_prefix_on_next_turn() {
    let obs = run_a0_cross_turn_scenario("legacy-defect", false).await;
    assert_eq!(obs.turn1_summary_calls, 1, "第 1 轮确实触发了自动压缩");
    assert_eq!(
        obs.formal_checkpoint_end_seq, None,
        "无计划路径 finish 后没有跨轮正式检查点"
    );
    assert!(
        obs.in_process_has_old_prefix,
        "无计划路径同进程下一轮会把 OLD_PREFIX 重新装回请求"
    );
    assert!(
        obs.reloaded_has_old_prefix,
        "无计划路径 DB 重载下一轮会把 OLD_PREFIX 重新装回请求"
    );
    assert_eq!(
        obs.turn2_summary_calls, 1,
        "无计划路径因 OLD_PREFIX 回流，下一轮在短输入下仍会再次触发压缩"
    );
}

/// A0/A-01/A-02 目标验收测试：只摘要已完结历史前缀并正式落库，
/// 当前轮用户、19 次工具和最终回复完整保留且只回放一次，同进程继续与 DB 重载均复用正式摘要。
#[tokio::test]
async fn a0_completed_prefix_auto_compact_reuses_summary_across_turns_and_reload() {
    let obs = run_a0_cross_turn_scenario("target-reuse", true).await;
    assert_eq!(obs.turn1_summary_calls, 1, "第 1 轮应触发一次自动压缩");
    assert!(
        obs.turn1_summary_prompt_has_old_prefix,
        "正式前缀摘要必须覆盖 OLD_PREFIX"
    );
    assert!(
        !obs.turn1_summary_prompt_has_current_user,
        "正式前缀摘要不得包含当前活跃轮用户指令 CURRENT_USER"
    );
    assert!(
        !obs.turn1_summary_prompt_has_cd_result,
        "正式前缀摘要不得包含当前活跃轮 change_directory 结果"
    );
    assert_eq!(
        obs.formal_checkpoint_end_seq,
        Some(obs.last_completed_prefix_seq),
        "finish 后必须保留指向最后已完成轮的正式检查点"
    );
    assert!(
        !obs.in_process_has_old_prefix,
        "同进程下一轮不得重新回放 OLD_PREFIX"
    );
    assert!(
        !obs.reloaded_has_old_prefix,
        "DB 重载下一轮不得重新回放 OLD_PREFIX"
    );
    assert_eq!(obs.in_process_summary_count, 1, "同进程应恰好有一份摘要");
    assert_eq!(obs.reloaded_summary_count, 1, "DB 重载应恰好有一份摘要");
    assert_eq!(
        obs.in_process_current_user_count, 1,
        "同进程当前轮用户正文应恰好保留一次"
    );
    assert_eq!(
        obs.reloaded_current_user_count, 1,
        "DB 重载当前轮用户正文应恰好保留一次"
    );
    assert_eq!(
        obs.in_process_final_count, 1,
        "同进程压缩后最终回复应恰好保留一次"
    );
    assert_eq!(
        obs.reloaded_final_count, 1,
        "DB 重载压缩后最终回复应恰好保留一次"
    );
    assert_eq!(
        obs.turn2_summary_calls, 0,
        "下一轮短输入不得因旧前缀再次触发自动压缩"
    );
}

/// A-04 / A-06：DB 拒绝正式前缀提交时保留原前缀与后缀、失效计划，绝不静默再发一次付费临时摘要；
/// 后缀本身已近上限时直接走 `InTurn` 兜底不发 `CompletedPrefix`。
#[tokio::test]
async fn a2_completed_prefix_db_rejection_preserves_history_and_huge_suffix_falls_back_to_in_turn()
{
    struct RejectFormalHost {
        scopes: Vec<crate::chat::compact::AutoCompactScope>,
    }
    impl AgentHost for RejectFormalHost {
        fn send(&mut self, _request: AgentHostRequest) {}
        fn notify_auto_compact(
            &mut self,
            notice: &crate::chat::compact::AutoCompactNotice,
        ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
            self.scopes.push(notice.scope.clone());
            let reject = matches!(
                notice.scope,
                crate::chat::compact::AutoCompactScope::CompletedPrefix { .. }
            );
            async move {
                if reject {
                    Err(HostError::Failed {
                        code: "rewind_target_changed".into(),
                    })
                } else {
                    Ok(())
                }
            }
        }
    }

    // 1. DB 拒绝正式提交：不替换内存、不发二次摘要、失效旧计划。
    let req = ChatRequest {
        turns: vec![
            crate::chat::events::ChatTurn {
                role: "user".into(),
                text: "OLD_Q".into(),
                reasoning_metadata: None,
            },
            crate::chat::events::ChatTurn {
                role: "assistant".into(),
                text: "OLD_A".into(),
                reasoning_metadata: None,
            },
            crate::chat::events::ChatTurn {
                role: "user".into(),
                text: "CUR_Q".into(),
                reasoning_metadata: None,
            },
        ],
        items: vec![
            ModelItem::UserText("OLD_Q".into()),
            ModelItem::AssistantText("OLD_A".into()),
            ModelItem::UserText("CUR_Q".into()),
        ],
        model: crate::db::chat::ModelSnapshot {
            provider: "google".into(),
            model: "gemini-4-neon".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("sys".into()),
        tools: Arc::new(Vec::new()),
        cache: PromptCacheOptions::default(),
    };
    let plan = crate::chat::context::CompletedPrefixPlan {
        session_id: "s".into(),
        assistant_id: "a1".into(),
        end_assistant_id: "a0".into(),
        base_checkpoint_id: None,
        expected_revision: 2,
        start_sequence: 0,
        end_sequence: 1,
        item_cut: 2,
        turn_cut: 2,
        had_prior_compact_item: false,
    };
    let mut ctx = ModelContext::new(req.clone(), std::env::temp_dir())
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(100_000))
        .with_output_reserve(Some(1_000))
        .with_completed_prefix_plan(Some(plan.clone()));
    ctx.record_measured_step(Usage {
        input: Some(91_000),
        output: Some(500),
        ..Default::default()
    });
    let mut host = RejectFormalHost { scopes: Vec::new() };
    let calls = Arc::new(Mutex::new(0usize));
    let calls_ref = Arc::clone(&calls);
    let (_tx, cancel) = watch::channel(false);
    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|_req, _c| {
            let calls_ref = Arc::clone(&calls_ref);
            async move {
                *calls_ref.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "summary text".into(),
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
    .expect("soft db rejection backs off");
    assert_eq!(
        *calls.lock().expect("lock"),
        1,
        "DB 拒绝后绝不静默重发第二次付费摘要"
    );
    assert!(
        ctx.completed_prefix_plan().is_none(),
        "被拒后必须失效旧计划"
    );
    assert_eq!(ctx.items().len(), 3, "被拒后原前缀与后缀必须完整保留");

    // 2. 当前轮后缀加上最坏摘要本身已达阈值：直接走 InTurn，不走 CompletedPrefix。
    let mut huge_req = req;
    huge_req
        .items
        .push(ModelItem::AssistantText("Z".repeat(400_000)));
    let mut ctx_huge = ModelContext::new(huge_req, std::env::temp_dir())
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(100_000))
        .with_output_reserve(Some(1_000))
        .with_completed_prefix_plan(Some(plan));
    let mut host2 = RejectFormalHost { scopes: Vec::new() };
    auto_compact::maybe_auto_compact(
        &mut ctx_huge,
        &mut host2,
        &|_req, _c| async {
            StreamOutcome {
                deltas: vec![ChatDelta::Part(PartDelta {
                    kind: PartKind::Text,
                    text: "in-turn summary".into(),
                    metadata: None,
                })],
                stop: StopReason::Complete,
                metrics: Default::default(),
            }
        },
        &cancel,
    )
    .await
    .expect("fallback to in-turn succeeds");
    assert_eq!(host2.scopes.len(), 1);
    assert!(matches!(
        host2.scopes[0],
        crate::chat::compact::AutoCompactScope::InTurn
    ));
}

/// B0 夹具：构造确定性可产生 8 块（旧 120k 字符上限）且包含 ASCII、中文、混排、重复工具结果、
/// 空 reasoning、旧摘要与 4 并发工具批次的合成历史，并埋入首/中/末唯一事实标识。
fn build_b0_eight_chunk_fixture() -> Vec<ModelItem> {
    let mut items = vec![
        ModelItem::UserText(
            "<compact_summary model=\"gemini-4-neon\">PRIOR_SUMMARY_SEED</compact_summary>".into(),
        ),
        ModelItem::UserText("UNIT-000 HEAD_CONSTRAINT: keep strict edit matching".into()),
    ];
    // 16 组 × ~52k 字符 ≈ 832k 字符：
    // - 前 9 组为 AssistantText（含 ASCII 代码、中文、混排与空 reasoning）
    // - 第 10 组为 4 并发工具批次，第 11..=16 组为 6 对工具（合计 10 个 ToolResult，受最近 10 次微清理保护）
    // 在旧 120k 字符滚动分块下每块容纳 2 组 → 精确切为 8 块；
    // 而在 1M 窗口候选预算 B=524,288 tokens 下整段字节约 880k 字节（E≈442k <= B）可单次装下。
    for idx in 1..=16 {
        let marker = if idx == 8 {
            "MID_FAILURE_CODE=patch_context_mismatch"
        } else if idx == 16 {
            "TAIL_VERIFIED_FACT=all_24_cases_green"
        } else {
            "REGULAR_UNIT_FACT"
        };
        if idx == 4 {
            // 空推理项：扫描时可推进游标但绝不产生空请求。
            items.push(ModelItem::AssistantReasoning {
                text: "   ".into(),
                provider_metadata_json: None,
            });
        }
        if idx == 10 {
            // 4 并发工具批次：必须作为单个原子单元保持完整。
            for p in 1..=4 {
                items.push(ModelItem::AssistantToolCall {
                    call_id: format!("par-{p}"),
                    name: "read".into(),
                    input: serde_json::json!({"path": format!("src/p{p}.rs")}),
                    provider_metadata_json: None,
                });
            }
            for p in 1..=4 {
                items.push(ModelItem::ToolResult {
                    call_id: format!("par-{p}"),
                    content: format!("UNIT-{idx:03}-PAR-{p} {} {marker}", "代码abc".repeat(2_000)),
                    is_error: false,
                    images: Vec::new(),
                });
            }
            continue;
        }
        if idx <= 9 {
            let text = if idx % 3 == 0 {
                format!(
                    "UNIT-{idx:03} 中文分析与混合记录 {} {marker}",
                    "甲乙丙xyz".repeat(8_200)
                )
            } else {
                format!(
                    "UNIT-{idx:03} ascii_analysis_block {} {marker}",
                    "fn_step(); ".repeat(4_650)
                )
            };
            items.push(ModelItem::AssistantText(text));
            continue;
        }
        let body = if idx % 2 == 0 {
            format!(
                "UNIT-{idx:03} repeated_tool_payload {} {marker}",
                "line_ok(); ".repeat(4_650)
            )
        } else {
            format!(
                "UNIT-{idx:03} 中文工具结果 {} {marker}",
                "甲乙丙xyz".repeat(4_600)
            )
        };
        let cid = format!("b0-call-{idx}");
        items.push(ModelItem::AssistantToolCall {
            call_id: cid.clone(),
            name: "read".into(),
            input: serde_json::json!({"path": format!("src/u{idx}.rs")}),
            provider_metadata_json: None,
        });
        items.push(ModelItem::ToolResult {
            call_id: cid,
            content: body,
            is_error: idx == 12,
            images: Vec::new(),
        });
    }
    items
}

/// B0 基线测试：在旧 120,000 字符滚动策略下确定性产生 8 个分块，
/// 校验每个原子单元按序全覆盖、无跳项、无重复转写，首/中/末事实不丢失，且能处理变化长度滚动摘要。
#[tokio::test]
async fn b0_legacy_120k_char_baseline_produces_8_chunks_with_complete_ordered_coverage() {
    let items = build_b0_eight_chunk_fixture();
    let mut ctx = main_context(1_048_576, Some(65_536));
    *ctx.items_mut() = items;
    ctx.record_measured_step(Usage {
        input: Some(365_000),
        output: Some(500),
        ..Default::default()
    });
    let mut host = RecordingHost::default();
    let (_tx, cancel) = watch::channel(false);
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let cap_ref = Arc::clone(&captured);
    let call_idx = Arc::new(Mutex::new(0usize));
    let idx_ref = Arc::clone(&call_idx);

    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|req, _c| {
            let cap_ref = Arc::clone(&cap_ref);
            let idx_ref = Arc::clone(&idx_ref);
            async move {
                let n = {
                    let mut guard = idx_ref.lock().expect("lock");
                    *guard += 1;
                    *guard
                };
                let prompt = req
                    .items
                    .iter()
                    .filter_map(|it| match it {
                        ModelItem::UserText(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                cap_ref.lock().expect("lock").push(prompt);
                // 滚动摘要长度逐块变化，验证基线不依赖固定标题长度。
                let rolling = format!("rolling-summary-{n}: {}", "S".repeat(1_200 * n));
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: rolling,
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
    .expect("legacy baseline ok");

    let prompts = captured.lock().expect("lock");
    assert_eq!(
        prompts.len(),
        8,
        "B0 合成夹具在旧 120k 字符策略下应确定性切出 8 块，实际 {} 块",
        prompts.len()
    );
    // 每个原子单元标识只出现在恰好一块的正文中，且按原始顺序单调推进。
    let mut last_chunk_seen = 0usize;
    for unit_id in (1..=16).map(|i| {
        if i == 10 {
            "UNIT-010-PAR-1".to_string()
        } else {
            format!("UNIT-{i:03}")
        }
    }) {
        let hits: Vec<usize> = prompts
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.contains(&unit_id).then_some(i))
            .collect();
        assert_eq!(
            hits.len(),
            1,
            "单元 {unit_id} 必须恰好被转写一次，实际命中块 {hits:?}"
        );
        assert!(
            hits[0] >= last_chunk_seen,
            "单元 {unit_id} 顺序不得倒退：{} < {last_chunk_seen}",
            hits[0]
        );
        last_chunk_seen = hits[0];
    }
    // 4 并发工具批次必须在同一块内同时出现，绝不拆散。
    let par_chunk = prompts
        .iter()
        .position(|p| p.contains("UNIT-010-PAR-1"))
        .expect("par-1");
    for p in 1..=4 {
        assert!(
            prompts[par_chunk].contains(&format!("UNIT-010-PAR-{p}")),
            "4 并发工具批次 par-{p} 必须留在同一块中"
        );
    }
    let joined = prompts.join("\n");
    assert!(joined.contains("HEAD_CONSTRAINT: keep strict edit matching"));
    assert!(joined.contains("MID_FAILURE_CODE=patch_context_mismatch"));
    assert!(joined.contains("TAIL_VERIFIED_FACT=all_24_cases_green"));
}

/// B-01 / B-05：1M 窗口 + 原始 65,536 输出上限不被误夹为 8,192，候选 B=524,288；
/// B0 同款 8 块夹具在 Native 大窗口路径下恰好 1 次摘要请求完成、无虚假 Chunk 1 标题、无额外合并请求。
#[tokio::test]
async fn b1_large_window_fits_b0_fixture_in_single_summary_request_and_preserves_raw_output_limit()
{
    use crate::chat::agent_loop::auto_compact::{
        compute_summary_input_budget, estimate_summary_text_tokens,
    };

    // B-05 精确数值校验
    let ctx_raw = main_context(1_048_576, Some(65_536));
    assert_eq!(ctx_raw.raw_output_limit(), Some(65_536));
    assert_eq!(main_context(1_048_576, None).raw_output_limit(), None);
    assert_eq!(main_context(1_048_576, Some(0)).raw_output_limit(), None);

    let budget_1m = compute_summary_input_budget(Some(1_048_576), Some(65_536), true);
    assert!(budget_1m.enlarged);
    assert_eq!(budget_1m.token_budget, Some(524_288));
    assert_eq!(budget_1m.max_chars, None);
    assert_eq!(estimate_summary_text_tokens(900_000), 451_024);
    assert_eq!(estimate_summary_text_tokens(1_200_000), 601_024);

    // E = B - 1 / B / B + 1 边界
    let b = 2_000u64;
    let max_bytes = ((b - 1_024) * 2) as usize; // 1952
    assert_eq!(estimate_summary_text_tokens(max_bytes - 2), b - 1);
    assert_eq!(estimate_summary_text_tokens(max_bytes), b);
    assert_eq!(estimate_summary_text_tokens(max_bytes + 1), b + 1);

    // B-01：用与 B0 完全相同的 8 块合成历史在 1M 放大路径下执行
    let items = build_b0_eight_chunk_fixture();
    let mut ctx = main_context(1_048_576, Some(65_536)).with_native_main_summary_budget(true);
    *ctx.items_mut() = items;
    ctx.record_measured_step(Usage {
        input: Some(365_000),
        output: Some(500),
        ..Default::default()
    });
    let mut host = RecordingHost::default();
    let (_tx, cancel) = watch::channel(false);
    let captured = Arc::new(Mutex::new(Vec::<String>::new()));
    let cap_ref = Arc::clone(&captured);

    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|req, _c| {
            let cap_ref = Arc::clone(&cap_ref);
            async move {
                let prompt = req
                    .items
                    .iter()
                    .filter_map(|it| match it {
                        ModelItem::UserText(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                cap_ref.lock().expect("lock").push(prompt);
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "single-pass summary covering all 16 units".into(),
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
    .expect("single-pass auto compact ok");

    let prompts = captured.lock().expect("lock");
    assert_eq!(
        prompts.len(),
        1,
        "B0 夹具在 1M 候选预算 B=524,288 下必须恰好 1 次摘要请求完成"
    );
    assert!(
        !prompts[0].contains("### Chunk 1"),
        "单次摘要不得带有虚假 Chunk 1 标题"
    );
    assert!(prompts[0].contains("HEAD_CONSTRAINT: keep strict edit matching"));
    assert!(prompts[0].contains("MID_FAILURE_CODE=patch_context_mismatch"));
    assert!(prompts[0].contains("TAIL_VERIFIED_FACT=all_24_cases_green"));
    for p in 1..=4 {
        assert!(prompts[0].contains(&format!("UNIT-010-PAR-{p}")));
    }
}

/// B-02 / B-03：未知窗口/输出不放大、已知 W <= R+S 不回退 120k 覆盖零预算、小已知窗口遵守更小 token 预算；
/// 超预算时严格串行在原子边界切分且全覆盖，纯空推理项不死循环、不发空请求。
#[tokio::test]
async fn b1_budget_edge_cases_unknown_small_zero_and_serial_multi_chunk() {
    use crate::chat::agent_loop::auto_compact::compute_summary_input_budget;

    // 1. 未知窗口/未知输出禁用放大，维持 120k 字符上限。
    let unk_w = compute_summary_input_budget(None, Some(65_536), true);
    assert!(!unk_w.enlarged && unk_w.token_budget.is_none() && unk_w.max_chars.is_some());
    let unk_r = compute_summary_input_budget(Some(1_048_576), None, true);
    assert!(!unk_r.enlarged && unk_r.token_budget.is_none() && unk_r.max_chars.is_some());

    // 2. W <= R + S（已知零可用空间）：返回 Some(0)，绝不用 120k 字符覆盖。
    let zero = compute_summary_input_budget(Some(10_000), Some(4_096), true);
    assert!(!zero.enlarged);
    assert_eq!(zero.token_budget, Some(0));

    // 3. 小已知窗口（W=32,000, R=8,192 -> S=8,192, B=15,616）：遵守更小 token 预算，多块串行切分。
    let small = compute_summary_input_budget(Some(32_000), Some(8_192), true);
    assert_eq!(small.token_budget, Some(15_616));

    let mut ctx = main_context(32_000, Some(8_192)).with_native_main_summary_budget(true);
    let mut items = Vec::new();
    for i in 1..=6 {
        items.push(ModelItem::AssistantText(format!(
            "SMALL-UNIT-{i} {}",
            "x".repeat(10_000)
        )));
    }
    // 尾部追加纯空推理项，验证不发空块、不死循环。
    items.push(ModelItem::AssistantReasoning {
        text: "   ".into(),
        provider_metadata_json: None,
    });
    *ctx.items_mut() = items;
    ctx.record_measured_step(Usage {
        input: Some(29_000),
        output: Some(200),
        ..Default::default()
    });
    let mut host = RecordingHost::default();
    let (_tx, cancel) = watch::channel(false);
    let prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let p_ref = Arc::clone(&prompts);
    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|req, _c| {
            let p_ref = Arc::clone(&p_ref);
            async move {
                let est =
                    crate::chat::agent_loop::auto_compact::estimate_summary_request_tokens(&req);
                assert!(
                    est <= 15_616,
                    "每块实际估算 {est} 不得超过小窗口预算 15,616"
                );
                let prompt = req
                    .items
                    .iter()
                    .filter_map(|it| match it {
                        ModelItem::UserText(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                p_ref.lock().expect("lock").push(prompt);
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: format!("rolling-small {}", "s".repeat(2_000)),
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
    .expect("small window multi-chunk ok");

    let captured = prompts.lock().expect("lock");
    assert!(
        captured.len() >= 3,
        "小已知窗口必须按更小 token 预算切分多块"
    );
    for i in 1..=6 {
        let marker = format!("SMALL-UNIT-{i}");
        let hits = captured.iter().filter(|p| p.contains(&marker)).count();
        assert_eq!(hits, 1, "{marker} 必须恰好转写一次");
    }
}

/// B-04：第 2 块明确输入超限且零输出时仅缩块重试一次、从已确认游标继续且绝不重发第 1 块；
/// 通用 http 400 / 部分输出后失败绝不触发缩块重试，且不发布部分检查点。
#[tokio::test]
async fn b1_reliable_overflow_shrinks_once_from_confirmed_cursor_and_rejects_ambiguous_or_partial()
{
    let (_tx, cancel) = watch::channel(false);

    // 1. 正常第 1 块成功、第 2 块零输出 context_length_exceeded -> 从第 2 块起点缩块重试一次并成功。
    let mut ctx = main_context(64_000, Some(8_192)).with_native_main_summary_budget(true);
    let mut items = Vec::new();
    for i in 1..=8 {
        items.push(ModelItem::AssistantText(format!(
            "CHUNK-UNIT-{i} {}",
            "a".repeat(16_000)
        )));
    }
    *ctx.items_mut() = items;
    ctx.record_measured_step(Usage {
        input: Some(58_000),
        output: Some(200),
        ..Default::default()
    });
    let mut host = RecordingHost::default();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_ref = Arc::clone(&seen);
    let call_no = Arc::new(Mutex::new(0usize));
    let call_no_ref = Arc::clone(&call_no);
    auto_compact::maybe_auto_compact(
        &mut ctx,
        &mut host,
        &|req, _c| {
            let seen_ref = Arc::clone(&seen_ref);
            let call_no_ref = Arc::clone(&call_no_ref);
            async move {
                let n = {
                    let mut g = call_no_ref.lock().expect("lock");
                    *g += 1;
                    *g
                };
                let prompt = req
                    .items
                    .iter()
                    .filter_map(|it| match it {
                        ModelItem::UserText(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                seen_ref.lock().expect("lock").push(prompt);
                if n == 2 {
                    return StreamOutcome {
                        deltas: Vec::new(),
                        stop: StopReason::Failed {
                            code: "http 400 · context_length_exceeded".into(),
                        },
                        metrics: Default::default(),
                    };
                }
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: format!("summary-after-call-{n}"),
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
    .expect("shrink fallback recovers from chunk 2 overflow");

    {
        let calls = seen.lock().expect("lock");
        assert!(calls.len() >= 3, "第 2 块超限后缩块继续应至少 3 次调用");
        // 第 1 块内容（CHUNK-UNIT-1）绝不在后续重试块中被重新转写。
        assert!(calls[0].contains("CHUNK-UNIT-1"));
        assert!(
            calls[1..].iter().all(|p| !p.contains("CHUNK-UNIT-1")),
            "已确认的第 1 块不得在缩块重试时重发"
        );
        // 重试块（calls[2]）必须携带第 1 块滚动摘要且严格短于失败的第 2 块（calls[1]）。
        assert!(calls[2].contains("summary-after-call-1"));
        assert!(
            calls[2].len() < calls[1].len(),
            "缩块重试正文必须严格缩短：{} vs {}",
            calls[2].len(),
            calls[1].len()
        );
    }

    // 2. 模糊 http 400 或已产部分输出后的超限错误：绝不触发缩块重试，且不发布检查点。
    for (label, code, partial_delta) in [
        ("generic_400", "http 400 · bad request", false),
        (
            "partial_output_overflow",
            "http 400 · context_length_exceeded",
            true,
        ),
    ] {
        let mut c2 = main_context(100_000, Some(8_192)).with_native_main_summary_budget(true);
        *c2.items_mut() = vec![
            ModelItem::UserText("u".into()),
            ModelItem::AssistantText("b".repeat(20_000)),
            ModelItem::AssistantText("c".repeat(20_000)),
        ];
        c2.record_measured_step(Usage {
            input: Some(90_500),
            output: Some(100),
            ..Default::default()
        });
        let mut h2 = RecordingHost::default();
        let cnt = Arc::new(Mutex::new(0usize));
        let cnt_ref = Arc::clone(&cnt);
        let code_owned = code.to_string();
        auto_compact::maybe_auto_compact(
            &mut c2,
            &mut h2,
            &|_req, _c| {
                let cnt_ref = Arc::clone(&cnt_ref);
                let code_owned = code_owned.clone();
                async move {
                    *cnt_ref.lock().expect("lock") += 1;
                    let deltas = if partial_delta {
                        vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "partial".into(),
                            metadata: None,
                        })]
                    } else {
                        Vec::new()
                    };
                    StreamOutcome {
                        deltas,
                        stop: StopReason::Failed { code: code_owned },
                        metrics: Default::default(),
                    }
                }
            },
            &cancel,
        )
        .await
        .expect("soft failure backs off");
        assert_eq!(
            *cnt.lock().expect("lock"),
            1,
            "{label} 绝不允许触发缩块重发"
        );
        assert!(
            h2.steer_trace.lock().expect("lock").is_empty(),
            "{label} 失败时绝不发布检查点通知"
        );
    }
}

/// C0 / C-04 / C-05：表驱动校验设计 C §7.2 六档精确阈值、跨档单调性、`M <= T <= D <= H`、
/// 每条线 -1/等于/+1、事故样本 ~389k 在 1M 动态阈值下不触发摘要，以及子 agent/未知窗口保持旧封顶。
#[test]
fn c0_tiered_thresholds_match_design_table_monotonicity_and_legacy_isolation() {
    use crate::chat::agent_loop::auto_compact::compute_auto_compact_thresholds;

    let table = [
        (
            128_000_u64,
            83_200_u64,
            115_200_u64,
            115_200_u64,
            115_200_u64,
        ),
        (200_000, 130_000, 180_000, 180_000, 180_000),
        (262_144, 170_393, 235_929, 235_929, 235_929),
        (524_288, 209_715, 419_430, 471_858, 471_859),
        (1_048_576, 419_430, 734_003, 838_860, 943_718),
        (2_097_152, 838_860, 1_258_291, 1_468_006, 1_887_436),
    ];
    for (w, m, t, d, h) in table {
        let got = compute_auto_compact_thresholds(Some(w), true);
        assert!(got.dynamic_enabled);
        assert_eq!(
            (
                got.micro_soft,
                got.normal_compact,
                got.defer_until,
                got.force_at
            ),
            (m, t, d, h),
            "W={w}"
        );
        assert!(got.micro_soft <= got.normal_compact);
        assert!(got.normal_compact <= got.defer_until);
        assert!(got.defer_until <= got.force_at);
    }

    // 跨档单调不降校验（+1 窗口绝不骤降触发线）
    for boundary in [262_144_u64, 524_288, 1_048_576] {
        let lo = compute_auto_compact_thresholds(Some(boundary), true);
        let hi = compute_auto_compact_thresholds(Some(boundary + 1), true);
        assert!(
            hi.micro_soft >= lo.micro_soft,
            "M monotonicity at {boundary}"
        );
        assert!(
            hi.normal_compact >= lo.normal_compact,
            "T monotonicity at {boundary}"
        );
        assert!(
            hi.defer_until >= lo.defer_until,
            "D monotonicity at {boundary}"
        );
        assert!(hi.force_at >= lo.force_at, "H monotonicity at {boundary}");
    }
    assert_eq!(
        compute_auto_compact_thresholds(Some(262_145), true).normal_compact,
        235_929
    );

    // 极小窗口与未知窗口
    let tiny = compute_auto_compact_thresholds(Some(1_000), true);
    assert!(
        tiny.micro_soft <= tiny.normal_compact
            && tiny.normal_compact <= tiny.defer_until
            && tiny.defer_until <= tiny.force_at
    );
    let unknown = compute_auto_compact_thresholds(None, true);
    assert!(!unknown.dynamic_enabled);
    assert_eq!(
        (unknown.window, unknown.micro_soft, unknown.normal_compact),
        (200_000, 130_000, 180_000)
    );

    // 1M 窗口动态阈值 -1 / 等于 / +1 与事故样本 389k（零缓存也不触发普通摘要）
    let mut ctx_1m =
        main_context(1_048_576, Some(65_536)).with_native_main_dynamic_thresholds(true);
    ctx_1m.record_measured_step(Usage {
        input: Some(388_537),
        output: Some(240),
        cache_read: Some(0),
        ..Default::default()
    });
    assert!(
        !ctx_1m.auto_compact_trigger_state().0,
        "1M 动态阈值下 389k 即使零缓存也不得过早触发摘要"
    );
    ctx_1m.record_measured_step(Usage {
        input: Some(734_002),
        output: Some(0),
        ..Default::default()
    });
    assert!(!ctx_1m.auto_compact_trigger_state().0, "T-1 不触发");
    ctx_1m.record_measured_step(Usage {
        input: Some(734_003),
        output: Some(0),
        ..Default::default()
    });
    assert!(ctx_1m.auto_compact_trigger_state().0, "T 精确触发");

    // C-05：子 agent 即使开启标志也必须隔离，维持旧 360k 封顶。
    let mut sub_req = ctx_1m.next_request();
    sub_req.purpose = RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer);
    let mut sub_ctx = ModelContext::new(sub_req, std::env::temp_dir())
        .with_context_limit(Some(1_048_576))
        .with_output_reserve(Some(65_536))
        .with_native_main_dynamic_thresholds(true);
    assert!(!sub_ctx.auto_compact_thresholds().dynamic_enabled);
    assert_eq!(sub_ctx.auto_compact_thresholds().normal_compact, 360_000);
    sub_ctx.record_measured_step(Usage {
        input: Some(360_000),
        output: Some(100),
        ..Default::default()
    });
    assert!(sub_ctx.auto_compact_trigger_state().0);
}

/// C-03 / C-08：关闭 4 处 `no_room = P + output_reserve >= W` 绕过路径（无前缀、Hook 拦截、
/// 摘要失败与发送前最终检查），且区分强制线 H（绕过软退避/防抖）与硬空间不足（不把 H 误判为硬上限）。
#[tokio::test]
async fn c0_no_room_closes_all_bypass_paths_and_separates_force_line_h_from_hard_limit() {
    let (_tx, cancel) = watch::channel(false);

    // 1. 无可压缩前缀且 P < W 但 P + reserve >= W：必须报 context_limit_exceeded，普通请求数为 0。
    let mut no_prefix = main_context(20_000, Some(8_192)).with_native_main_dynamic_thresholds(true);
    no_prefix.record_measured_step(Usage {
        input: Some(15_000),
        output: Some(0),
        ..Default::default()
    });
    let mut host = RecordingHost::default();
    let err = auto_compact::maybe_auto_compact(
        &mut no_prefix,
        &mut host,
        &|_req, _c| async { unreachable!("no prefix should not call summarizer") },
        &cancel,
    )
    .await
    .expect_err("no_room without compactable prefix must fail");
    assert!(matches!(err, HostError::Failed { code } if code == "context_limit_exceeded"));

    // 2. PreCompact Hook 阻止且 no_room 为真：尊重 Hook（不调摘要）且阻止普通发包。
    struct StopPreCompactHost;
    impl AgentHost for StopPreCompactHost {
        fn send(&mut self, _request: AgentHostRequest) {}
        fn run_hook(
            &mut self,
            request: crate::chat::hooks::HookDispatchRequest,
        ) -> impl std::future::Future<Output = crate::chat::hooks::HookDispatchResponse> + Send
        {
            let stop = matches!(
                request,
                crate::chat::hooks::HookDispatchRequest::PreCompact { .. }
            );
            async move {
                crate::chat::hooks::HookDispatchResponse {
                    should_stop: stop,
                    stop_reason: stop.then(|| "blocked".into()),
                    ..Default::default()
                }
            }
        }
    }
    let mut hook_ctx = main_context(20_000, Some(8_192)).with_native_main_dynamic_thresholds(true);
    hook_ctx.push_response("old reply".into(), &[]);
    hook_ctx.record_measured_step(Usage {
        input: Some(15_000),
        output: Some(0),
        ..Default::default()
    });
    let mut stop_host = StopPreCompactHost;
    let err = auto_compact::maybe_auto_compact(
        &mut hook_ctx,
        &mut stop_host,
        &|_req, _c| async { unreachable!("PreCompact stop must not be bypassed") },
        &cancel,
    )
    .await
    .expect_err("PreCompact stop with no_room must fail");
    assert!(matches!(err, HostError::Failed { code } if code == "context_limit_exceeded"));

    // 3. 1M 下 P = 950,000（已过 H=943,718，但 950k + 8192 < 1,048,576 仍有安全预留）：
    //    必须绕过软防抖/退避尝试摘要；若摘要失败，因 !no_room 仍可安全退避而不误判硬上限。
    let mut h_ctx = main_context(1_048_576, Some(65_536)).with_native_main_dynamic_thresholds(true);
    h_ctx.push_response("old reply".into(), &[]);
    h_ctx.auto_compact_thrashing = true;
    h_ctx.last_failed_compact_tokens = Some(949_000);
    h_ctx.record_measured_step(Usage {
        input: Some(950_000),
        output: Some(0),
        ..Default::default()
    });
    let h_calls = Arc::new(Mutex::new(0usize));
    let h_calls_ref = Arc::clone(&h_calls);
    auto_compact::maybe_auto_compact(
        &mut h_ctx,
        &mut host,
        &|_req, _c| {
            let c = Arc::clone(&h_calls_ref);
            async move {
                *c.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: Vec::new(),
                    stop: StopReason::Failed {
                        code: "timeout".into(),
                    },
                    metrics: Default::default(),
                }
            }
        },
        &cancel,
    )
    .await
    .expect("at H with remaining output headroom, failure should not falsely hard-fail");
    assert_eq!(
        *h_calls.lock().expect("lock"),
        1,
        "达到强制线 H 必须绕过软防抖和失败退避尝试一次压缩"
    );

    // 4. P = 1,042,000（P < W 但 P + 8192 >= 1,048,576，no_room 为真）：摘要失败必须报 context_limit_exceeded。
    h_ctx.record_measured_step(Usage {
        input: Some(1_042_000),
        output: Some(0),
        ..Default::default()
    });
    let err = auto_compact::maybe_auto_compact(
        &mut h_ctx,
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
    .expect_err("no_room failure must stop with context_limit_exceeded");
    assert!(matches!(err, HostError::Failed { code } if code == "context_limit_exceeded"));

    // 5. run_agent_turn 发送前最后一道检查：无前缀且 no_room 时发出 0 次普通请求并返回 context_limit_exceeded。
    let mut loop_ctx = main_context(20_000, Some(8_192)).with_native_main_dynamic_thresholds(true);
    loop_ctx.record_measured_step(Usage {
        input: Some(15_000),
        output: Some(0),
        ..Default::default()
    });
    let model_calls = Arc::new(Mutex::new(0usize));
    let mc_ref = Arc::clone(&model_calls);
    let summary = run_agent_turn(
        loop_ctx,
        RecordingHost::new(),
        RecordingExecutor::new(),
        move |_req, _c| {
            let mc = Arc::clone(&mc_ref);
            async move {
                *mc.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: Vec::new(),
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        no_cancel(),
    )
    .await;
    assert_eq!(
        *model_calls.lock().expect("lock"),
        0,
        "no_room 为真时普通请求数必须为 0"
    );
    assert!(matches!(
        summary.outcome,
        TurnOutcome::Failed { ref code } if code == "context_limit_exceeded"
    ));
}

/// C1 / C-01 / C-02 / C-03 / C-06：缓存命中证据边界（89.99%/90%/100%/0/缺失/超输入）、
/// 两次连续高命中才可在 [M, D) 与 [T, D) 同时暂缓普通压力清理与自动摘要、
/// 命中骤降/TTL 到期/达到 D(838,860)/达到 H(950k) 立即恢复处理。
#[tokio::test]
async fn c1_cache_hit_qualification_defer_protection_and_exit_boundaries() {
    // 1. 单步命中率与异常值边界
    let mut ctx = main_context(1_048_576, Some(65_536))
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    // 89.99% 不合格
    ctx.record_measured_step(Usage {
        input: Some(100_000),
        output: Some(100),
        cache_read: Some(89_990),
        ..Default::default()
    });
    assert_eq!(ctx.cache_hit_streak(), 0);
    // 精确 90.00% -> 计数 1（尚无延期资格）
    ctx.record_measured_step(Usage {
        input: Some(100_000),
        output: Some(100),
        cache_read: Some(90_000),
        ..Default::default()
    });
    assert_eq!(ctx.cache_hit_streak(), 1);
    assert!(!ctx.has_hot_cache_protection(Some(1_000), 600_000));
    // 100% -> 计数饱和于 2（获得保护资格）
    ctx.record_measured_step(Usage {
        input: Some(100_000),
        output: Some(100),
        cache_read: Some(100_000),
        ..Default::default()
    });
    assert_eq!(ctx.cache_hit_streak(), 2);
    assert!(ctx.has_hot_cache_protection(Some(1_000), 600_000));
    assert!(
        !ctx.has_hot_cache_protection(Some(600_000), 600_000),
        "TTL 到期立即失效"
    );
    // 异常值（负值、read > input、input == 0、缺失 cache_read、甚至双缺 total）必须立即清零
    for bad in [
        Usage {
            input: Some(100),
            output: Some(10),
            cache_read: Some(-10),
            ..Default::default()
        },
        Usage {
            input: Some(-100),
            output: Some(10),
            cache_read: Some(0),
            ..Default::default()
        },
        Usage {
            input: Some(100),
            output: Some(10),
            cache_read: Some(101),
            ..Default::default()
        },
        Usage {
            input: Some(0),
            output: Some(10),
            cache_read: Some(0),
            ..Default::default()
        },
        Usage {
            input: Some(100),
            output: Some(10),
            cache_read: None,
            ..Default::default()
        },
        Usage::default(),
    ] {
        ctx.record_measured_step(Usage {
            input: Some(100_000),
            output: Some(100),
            cache_read: Some(95_000),
            ..Default::default()
        });
        ctx.record_measured_step(Usage {
            input: Some(100_000),
            output: Some(100),
            cache_read: Some(96_000),
            ..Default::default()
        });
        assert_eq!(ctx.cache_hit_streak(), 2);
        ctx.record_measured_step(bad);
        assert_eq!(
            ctx.cache_hit_streak(),
            0,
            "异常或缺失样本必须清零旧命中计数: {bad:?}"
        );
    }

    // 2. C-06：1M 下 P=500k 与 P=760k 均有 >35k 可回收旧工具，连续两步高命中有效时
    //    既不写清理标记也不发摘要；TTL 到期后按空闲模式只清理一次。
    struct CountingClearHost {
        clear_calls: usize,
        cleared_ids: Vec<String>,
    }
    impl AgentHost for CountingClearHost {
        fn send(&mut self, _request: AgentHostRequest) {}
        fn mark_tools_context_cleared(
            &mut self,
            call_ids: &[String],
            _cleared_at_ms: i64,
        ) -> impl std::future::Future<Output = Result<(), HostError>> + Send {
            self.clear_calls += 1;
            self.cleared_ids.extend(call_ids.iter().cloned());
            async { Ok(()) }
        }
    }

    let make_1m_reclaimable = |measured_input: i64, hits: &[(i64, i64)]| -> ModelContext {
        let mut items = vec![ModelItem::UserText("task".into())];
        // 15 个工具 × 40 KiB：前 5 个可回收 ~50k tokens（超过 30k 压力门槛）。
        for i in 0..15 {
            let cid = format!("mc-{i}");
            items.push(ModelItem::AssistantToolCall {
                call_id: cid.clone(),
                name: "search".into(),
                input: serde_json::json!({"q":"x"}),
                provider_metadata_json: None,
            });
            items.push(ModelItem::ToolResult {
                call_id: cid,
                content: "a".repeat(40 * 1024),
                is_error: false,
                images: Vec::new(),
            });
        }
        let mut c = main_context(1_048_576, Some(65_536))
            .with_native_main_dynamic_thresholds(true)
            .with_native_main_cache_defer(true);
        *c.items_mut() = items;
        for &(inp, read) in hits {
            c.record_measured_step(Usage {
                input: Some(inp),
                output: Some(0),
                cache_read: Some(read),
                ..Default::default()
            });
        }
        if hits.is_empty() {
            c.record_measured_step(Usage {
                input: Some(measured_input),
                output: Some(0),
                cache_read: Some(0),
                ..Default::default()
            });
        }
        c
    };

    let (_tx, cancel) = watch::channel(false);
    // P=500k（[M, T)）与 P=760k（[T, D)）在两次高命中有效期内均跳过清理与摘要。
    for (p, r1, r2) in [
        (500_000_i64, 470_000_i64, 480_000_i64),
        (760_000, 714_400, 729_600),
    ] {
        let mut c = make_1m_reclaimable(p, &[(p, r1), (p, r2)]);
        let mut h = CountingClearHost {
            clear_calls: 0,
            cleared_ids: Vec::new(),
        };
        let summary_calls = Arc::new(Mutex::new(0usize));
        let sc_ref = Arc::clone(&summary_calls);
        crate::chat::agent_loop::auto_compact::govern_context_before_step(
            &mut c,
            &mut h,
            &|_req, _c| {
                let sc = Arc::clone(&sc_ref);
                async move {
                    *sc.lock().expect("lock") += 1;
                    StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "sum".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                }
            },
            &cancel,
            Some(5_000),
        )
        .await
        .expect("protected step ok");
        assert_eq!(h.clear_calls, 0, "P={p} 高命中有效期内不得触发普通压力清理");
        assert_eq!(
            *summary_calls.lock().expect("lock"),
            0,
            "P={p} 高命中有效期内不得触发付费摘要"
        );

        // TTL 到期后（15 分钟 >= 10m TTL）：退出保护，本次仅执行一次清理模式。
        crate::chat::agent_loop::auto_compact::govern_context_before_step(
            &mut c,
            &mut h,
            &|_req, _c| {
                let sc = Arc::clone(&sc_ref);
                async move {
                    *sc.lock().expect("lock") += 1;
                    StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "sum".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                }
            },
            &cancel,
            Some(15 * 60 * 1_000),
        )
        .await
        .expect("idle expired step ok");
        assert_eq!(h.clear_calls, 1, "P={p} TTL 到期后一次检查只选一种清理模式");
    }

    // 3. C-02：P=770k，两次高命中后最新一次跌到 75% -> 本次立即失去延期资格；
    //    清理后若降到 T(734,003) 以下则不发摘要。
    let mut c_drop = make_1m_reclaimable(
        770_000,
        &[
            (720_000, 676_800),
            (750_000, 720_000),
            (770_000, 577_500), // 75% 立即清零资格
        ],
    );
    assert_eq!(c_drop.cache_hit_streak(), 0);
    let mut h_drop = CountingClearHost {
        clear_calls: 0,
        cleared_ids: Vec::new(),
    };
    let sc_drop = Arc::new(Mutex::new(0usize));
    let sc_drop_ref = Arc::clone(&sc_drop);
    crate::chat::agent_loop::auto_compact::govern_context_before_step(
        &mut c_drop,
        &mut h_drop,
        &|_req, _c| {
            let sc = Arc::clone(&sc_drop_ref);
            async move {
                *sc.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "sum".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        &cancel,
        Some(5_000),
    )
    .await
    .expect("drop step ok");
    assert_eq!(h_drop.clear_calls, 1, "命中跌至 75% 立即执行强制清理");
    assert!(
        c_drop.predicted_next_tokens() < 734_003,
        "清理 5×40KiB 后应降到 T 以下: {}",
        c_drop.predicted_next_tokens()
    );
    assert_eq!(
        *sc_drop.lock().expect("lock"),
        0,
        "清理后回落到 T 以下不得再发摘要"
    );

    // 4. C-03：P=838,860（== D）且 99% 连续命中 -> 不再延期，立即触发处理。
    let mut c_at_d = main_context(1_048_576, Some(65_536))
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    c_at_d.push_response("old reply".into(), &[]);
    c_at_d.record_measured_step(Usage {
        input: Some(800_000),
        output: Some(0),
        cache_read: Some(792_000),
        ..Default::default()
    });
    c_at_d.record_measured_step(Usage {
        input: Some(838_860),
        output: Some(0),
        cache_read: Some(830_471),
        ..Default::default()
    });
    assert_eq!(c_at_d.cache_hit_streak(), 2);
    let mut h_d = RecordingHost::default();
    let sc_d = Arc::new(Mutex::new(0usize));
    let sc_d_ref = Arc::clone(&sc_d);
    crate::chat::agent_loop::auto_compact::govern_context_before_step(
        &mut c_at_d,
        &mut h_d,
        &|_req, _c| {
            let sc = Arc::clone(&sc_d_ref);
            async move {
                *sc.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "summary at D".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        &cancel,
        Some(5_000),
    )
    .await
    .expect("at D triggers compact");
    assert_eq!(
        *sc_d.lock().expect("lock"),
        1,
        "到达 D=838,860 即使 99% 命中也不得延期"
    );
}

/// C-07：中文已覆盖工具按字符差向下除以 4 保守扣减实测锚点（不按 UTF-8 字节多扣），
/// 未覆盖尾部工具不从锚点重复扣减，且 `run_agent_turn` 缺 usage / 半截流重试均清零旧命中计数。
#[tokio::test]
async fn c1_conservative_chinese_anchor_deduction_no_double_tail_deduct_and_loop_invalidation() {
    // 1. 已覆盖中文工具 + 未覆盖尾部工具
    let mut ctx = main_context(1_048_576, Some(65_536))
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    let mut items = vec![ModelItem::UserText("task".into())];
    // 放 1 个旧中文工具（4000 汉字 = 12,000 UTF-8 字节，4000 字符 -> 按字符差 /4 约扣 ~975 token，而非字节 /4 的 ~3000 token）
    // + 5 个旧工具凑足 10k 强制清理收益，先记录实测锚点，再追加 10 个未覆盖尾部工具（受保护）。
    for i in 0..5 {
        let cid = format!("zh-{i}");
        items.push(ModelItem::AssistantToolCall {
            call_id: cid.clone(),
            name: "search".into(),
            input: serde_json::json!({"q":"中文"}),
            provider_metadata_json: None,
        });
        items.push(ModelItem::ToolResult {
            call_id: cid,
            content: "汉".repeat(4_000),
            is_error: false,
            images: Vec::new(),
        });
    }
    *ctx.items_mut() = items;
    // 在前 5 个中文工具之后记录实测锚点（total = 100,000, covered = 11）
    ctx.record_measured_step(Usage {
        input: Some(100_000),
        output: Some(0),
        cache_read: Some(95_000),
        ..Default::default()
    });
    ctx.record_measured_step(Usage {
        input: Some(100_000),
        output: Some(0),
        cache_read: Some(96_000),
        ..Default::default()
    });
    assert_eq!(ctx.cache_hit_streak(), 2);
    // 追加 1 个未覆盖旧工具（索引 >= covered_item_count，也会被清理，但绝不能从锚点重复扣减）
    // + 10 个受保护尾部工具。
    ctx.push_response(
        String::new(),
        &[ReadyToolCall {
            call_id: "tail-uncovered-clearable".into(),
            name: "search".into(),
            arguments_json: r#"{"q":"tail"}"#.into(),
            ordinal: 0,
            provider_metadata_json: None,
        }],
    );
    ctx.push_tool_result(
        "tail-uncovered-clearable",
        "a".repeat(20_000),
        false,
        Vec::new(),
    );
    for i in 0..10 {
        let cid = format!("recent-{i}");
        ctx.push_response(
            String::new(),
            &[ReadyToolCall {
                call_id: cid.clone(),
                name: "search".into(),
                arguments_json: r#"{"q":"r"}"#.into(),
                ordinal: 0,
                provider_metadata_json: None,
            }],
        );
        ctx.push_tool_result(&cid, "r".repeat(200), false, Vec::new());
    }

    let mut host = RecordingHost::default();
    let cleared =
        super::super::micro_compact::maybe_micro_compact(&mut host, &mut ctx, None, 600_000, true)
            .await;
    assert!(cleared);
    assert_eq!(
        ctx.cache_hit_streak(),
        0,
        "微清理改写历史后必须立即清零高缓存命中计数"
    );
    let anchor_after = ctx.measured_anchor().expect("anchor kept").total_tokens;
    // 前 5 个中文工具每个 4000 字符、占位符约 ~100 字符 -> 最多扣 5 × (4000 / 4) = 5,000 tokens；
    // 若误用 UTF-8 字节 / 4 会扣 ~15,000，若重复扣未覆盖的 20,000 字节尾部还会再多扣 5,000！
    assert!(
        (95_000..=96_000).contains(&anchor_after),
        "实测锚点应仅按已覆盖中文字符差/4保守扣减（~95k..96k），实际 {anchor_after}"
    );

    // 2. run_agent_turn：缺 usage 步骤必须清零旧命中计数，紧随的步边界越过 T(734,003) 必须触发压缩（不得被旧命中延期）。
    let mut loop_ctx = main_context(1_048_576, Some(65_536))
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    loop_ctx.push_response("old".into(), &[]);
    loop_ctx.record_measured_step(Usage {
        input: Some(730_000),
        output: Some(0),
        cache_read: Some(693_500),
        ..Default::default()
    });
    loop_ctx.record_measured_step(Usage {
        input: Some(733_995),
        output: Some(0),
        cache_read: Some(697_296),
        ..Default::default()
    });
    assert_eq!(loop_ctx.cache_hit_streak(), 2);

    let step = Arc::new(Mutex::new(0usize));
    let step_ref = Arc::clone(&step);
    let summary_seen = Arc::new(Mutex::new(0usize));
    let ss_ref = Arc::clone(&summary_seen);
    let _summary = run_agent_turn(
        loop_ctx,
        RecordingHost::new(),
        RecordingExecutor::new(),
        move |req, _c| {
            let step_ref = Arc::clone(&step_ref);
            let ss_ref = Arc::clone(&ss_ref);
            async move {
                if req.purpose == RequestPurpose::CompactSummary {
                    *ss_ref.lock().expect("lock") += 1;
                    return StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "compacted after missing usage".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    };
                }
                let n = {
                    let mut g = step_ref.lock().expect("lock");
                    *g += 1;
                    *g
                };
                if n == 1 {
                    // 第 1 步无 Usage，发一个工具调用（推进 items 超过 T=734,003 且清零旧命中计数）。
                    return StreamOutcome {
                        deltas: tool_calls(&[("c-miss", "read", r#"{"path":"big.txt"}"#, 0)], None),
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    };
                }
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "done".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        no_cancel(),
    )
    .await;
    assert_eq!(
        *summary_seen.lock().expect("lock"),
        1,
        "缺失 usage 的普通步必须清零旧高命中计数，使下一步越过 T 时立刻触发压缩"
    );

    // 3. run_agent_turn：半截流临时失败重试（Some(true) -> continue）同样必须清零旧高命中计数。
    let mut retry_ctx = main_context(1_048_576, Some(65_536))
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    retry_ctx.push_response("old".into(), &[]);
    retry_ctx.record_measured_step(Usage {
        input: Some(740_000),
        output: Some(0),
        cache_read: Some(703_000),
        ..Default::default()
    });
    retry_ctx.record_measured_step(Usage {
        input: Some(750_000),
        output: Some(0),
        cache_read: Some(712_500),
        ..Default::default()
    });
    assert_eq!(retry_ctx.cache_hit_streak(), 2);

    let r_step = Arc::new(Mutex::new(0usize));
    let r_step_ref = Arc::clone(&r_step);
    let r_summary = Arc::new(Mutex::new(0usize));
    let r_sum_ref = Arc::clone(&r_summary);
    let _ = run_agent_turn(
        retry_ctx,
        RecordingHost::new(),
        RecordingExecutor::new(),
        move |req, _c| {
            let r_step_ref = Arc::clone(&r_step_ref);
            let r_sum_ref = Arc::clone(&r_sum_ref);
            async move {
                if req.purpose == RequestPurpose::CompactSummary {
                    *r_sum_ref.lock().expect("lock") += 1;
                    return StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "compacted after partial stream retry".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    };
                }
                let n = {
                    let mut g = r_step_ref.lock().expect("lock");
                    *g += 1;
                    *g
                };
                if n == 1 {
                    // 半截流临时中断（已产可见正文、零工具输入）：触发 maybe_retry_partial_stream -> continue，
                    // 并清零旧高命中计数；重入循环顶部 P=750k >= T 立即触发压缩。
                    return StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "halfway".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Failed {
                            code: "stream ended without completion".into(),
                        },
                        metrics: Default::default(),
                    };
                }
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "recovered".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        no_cancel(),
    )
    .await;
    assert_eq!(
        *r_summary.lock().expect("lock"),
        1,
        "半截流重试 continue 必须清零旧高命中计数，重入步边界后不再延期"
    );
}

/// C2 / C-04：同一合成任务上对比 5 种策略组合（旧策略 / 仅 A / A+B / A+B+分级阈值 / A+B+分级+缓存感知）
/// 与 4 条轨迹（持续高命中、命中骤降、缓存未知、巨型工具跨 H），验证独立开关回退、
/// 延期后仍受 B 预算约束（E≈480k 单次 vs E≈680k 分块）以及达到新 T(734,003) 的真实触发+跨轮复用。
#[tokio::test]
async fn c2_strategy_matrix_trajectories_independent_rollback_and_post_defer_budget_bound() {
    let (_tx, cancel) = watch::channel(false);

    // 1. 四种轨迹在 A+B+分级+缓存感知 vs 关闭缓存延期（独立回退）下的精确对照：
    async fn run_trajectory(
        cache_defer: bool,
        dynamic_t: bool,
        steps: &[(i64, Option<i64>)],
    ) -> usize {
        let (_tx, cancel) = watch::channel(false);
        let mut ctx = main_context(1_048_576, Some(65_536))
            .with_native_main_summary_budget(true)
            .with_native_main_dynamic_thresholds(dynamic_t)
            .with_native_main_cache_defer(cache_defer);
        ctx.push_response("old history".into(), &[]);
        let mut host = RecordingHost::default();
        let calls = Arc::new(Mutex::new(0usize));
        for &(inp, read) in steps {
            ctx.record_measured_step(Usage {
                input: Some(inp),
                output: Some(0),
                cache_read: read,
                ..Default::default()
            });
            let c_ref = Arc::clone(&calls);
            crate::chat::agent_loop::auto_compact::govern_context_before_step(
                &mut ctx,
                &mut host,
                &|_req, _c| {
                    let c_ref = Arc::clone(&c_ref);
                    async move {
                        *c_ref.lock().expect("lock") += 1;
                        StreamOutcome {
                            deltas: vec![ChatDelta::Part(PartDelta {
                                kind: PartKind::Text,
                                text: "compacted".into(),
                                metadata: None,
                            })],
                            stop: StopReason::Complete,
                            metrics: Default::default(),
                        }
                    }
                },
                &cancel,
                Some(5_000),
            )
            .await
            .expect("step ok");
        }
        *calls.lock().expect("lock")
    }

    // 轨迹 1：持续高命中停留在 [T, D)（720k -> 750k -> 780k，连续 96% 命中）
    let sustained_high = [
        (720_000, Some(691_200)),
        (750_000, Some(720_000)),
        (780_000, Some(748_800)),
    ];
    assert_eq!(
        run_trajectory(true, true, &sustained_high).await,
        0,
        "完整 C 在 [T, D) 持续高命中应暂缓摘要"
    );
    assert!(
        run_trajectory(false, true, &sustained_high).await >= 1,
        "独立关闭缓存延期后应保留分级 T=734,003 并在 750k 触发"
    );
    assert!(
        run_trajectory(false, false, &[(365_000, Some(350_000))]).await == 1,
        "独立关闭分级阈值与缓存延期后回到旧 360k 封顶"
    );

    // 轨迹 2：命中骤降（720k@96% -> 750k@96% 暂缓 -> 770k@75% 立刻触发）
    let sudden_drop = [
        (720_000, Some(691_200)),
        (750_000, Some(720_000)),
        (770_000, Some(577_500)),
    ];
    assert_eq!(run_trajectory(true, true, &sudden_drop).await, 1);

    // 轨迹 3：缓存字段未知（720k -> 750k 均 None -> 按普通 T 触发）
    let unknown_cache = [(720_000, None), (750_000, None)];
    assert_eq!(run_trajectory(true, true, &unknown_cache).await, 1);

    // 轨迹 4：巨型工具结果一步跨过 H=943,718（即使前两步 99% 命中也必须立即触发）
    let jump_past_h = [
        (720_000, Some(712_800)),
        (750_000, Some(742_500)),
        (950_000, Some(940_500)),
    ];
    assert_eq!(run_trajectory(true, true, &jump_past_h).await, 1);

    // 2. 延期后转写仍受 B=524,288 约束：E≈480k（~956k 字节）单次完成，E≈680k（~1.36M 字节）必须分块。
    async fn run_with_payload(unit_count: usize) -> usize {
        let mut ctx = main_context(1_048_576, Some(65_536))
            .with_native_main_summary_budget(true)
            .with_native_main_dynamic_thresholds(true)
            .with_native_main_cache_defer(true);
        let mut items = vec![ModelItem::UserText("root".into())];
        for i in 0..unit_count {
            items.push(ModelItem::AssistantText(format!(
                "P-{i:02} {}",
                "x".repeat(47_000)
            )));
        }
        *ctx.items_mut() = items;
        // 到达 D=838,860 结束延期并触发摘要。
        ctx.record_measured_step(Usage {
            input: Some(800_000),
            output: Some(0),
            cache_read: Some(792_000),
            ..Default::default()
        });
        ctx.record_measured_step(Usage {
            input: Some(838_860),
            output: Some(0),
            cache_read: Some(830_471),
            ..Default::default()
        });
        let mut host = RecordingHost::default();
        let (_tx, cancel) = watch::channel(false);
        let calls = Arc::new(Mutex::new(0usize));
        let c_ref = Arc::clone(&calls);
        crate::chat::agent_loop::auto_compact::govern_context_before_step(
            &mut ctx,
            &mut host,
            &|_req, _c| {
                let c_ref = Arc::clone(&c_ref);
                async move {
                    *c_ref.lock().expect("lock") += 1;
                    StreamOutcome {
                        deltas: vec![ChatDelta::Part(PartDelta {
                            kind: PartKind::Text,
                            text: "post-defer summary".into(),
                            metadata: None,
                        })],
                        stop: StopReason::Complete,
                        metrics: Default::default(),
                    }
                }
            },
            &cancel,
            Some(5_000),
        )
        .await
        .expect("post-defer compact ok");
        *calls.lock().expect("lock")
    }
    // 20 × ~47k ≈ 940k 字节 -> E ≈ 472k <= 524,288 -> 恰好 1 次请求
    assert_eq!(
        run_with_payload(20).await,
        1,
        "1M 下延期后 E≈480k 仍应单次摘要完成"
    );
    // 29 × ~47k ≈ 1.36M 字节 -> E ≈ 682k > 524,288 -> 必须分块（>= 2 次）
    assert!(
        run_with_payload(29).await >= 2,
        "1M 下延期后 E≈680k 超出 B=524,288 必须切块"
    );

    // 3. C-04 组合验证：启用 A+B+C 在 1M 下真实达到新 T(734,003) 触发，
    //    既在 B 内 1 次请求完成摘要，又经 A 写入正式检查点并在下一轮 DB 重载复用（不回放旧前缀）。
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!("lx-c04-combo-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&root).expect("mkdir");
    let db_path = root.join("lx.db");
    let db = crate::db::Database::open(&db_path).expect("db");
    let model = crate::db::chat::ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: Some("medium".into()),
    };
    let t0 = db
        .begin_turn(&root, None, "COMBO_OLD_PREFIX early rule", &model)
        .expect("t0");
    db.finish(
        &root,
        &t0.assistant_message_id,
        &[crate::db::chat::ChatPart {
            position: 0,
            kind: "text".into(),
            content: format!("COMBO_OLD_PREFIX {}", "z".repeat(220_000)),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        &crate::db::chat::TurnOutcome::Complete { stop_reason: None },
        Usage {
            input: Some(730_000),
            output: Some(500),
            ..Default::default()
        },
    )
    .expect("finish t0");
    let t1 = db
        .begin_turn(&root, Some(&t0.session_id), "COMBO_CURRENT_USER", &model)
        .expect("t1");
    let stored = db
        .load_chat_session(&root, &t0.session_id)
        .expect("load")
        .expect("session");
    let asm = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &stored,
        draft: "COMBO_CURRENT_USER",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_048_576),
        output_limit: Some(65_536),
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
    let plan = crate::chat::context::plan_completed_prefix(
        &crate::chat::context::CompletedPrefixPlanInput {
            assembly: &asm,
            stored_messages: &stored,
            session_id: &t0.session_id,
            active_assistant_id: &t1.assistant_message_id,
            pane_active_checkpoint_id: None,
            db_active_checkpoint: None,
            expected_revision: db.session_revision(&t0.session_id).expect("rev"),
        },
    )
    .expect("combo plan");
    let mut combo_ctx = ModelContext::new(asm.request, root.clone())
        .with_synthetic_user_indices(asm.synthetic_user_indices)
        .with_completed_prefix_plan(Some(plan))
        .with_subagent_depth(0, 2)
        .with_context_limit(Some(1_048_576))
        .with_output_reserve(Some(65_536))
        .with_native_main_summary_budget(true)
        .with_native_main_dynamic_thresholds(true)
        .with_native_main_cache_defer(true);
    // 明确达到新 T(734,003) 且无高命中延期 -> 真实触发 A+B+C 组合路径。
    combo_ctx.record_measured_step(Usage {
        input: Some(740_000),
        output: Some(500),
        cache_read: Some(0),
        ..Default::default()
    });
    let mut db_host = DbAutoCompactHost {
        db,
        workspace: root.clone(),
        session_id: t0.session_id.clone(),
        in_memory_checkpoints: Vec::new(),
        notify_calls: 0,
    };
    let combo_calls = Arc::new(Mutex::new(0usize));
    let cc_ref = Arc::clone(&combo_calls);
    crate::chat::agent_loop::auto_compact::govern_context_before_step(
        &mut combo_ctx,
        &mut db_host,
        &|_req, _c| {
            let cc = Arc::clone(&cc_ref);
            async move {
                *cc.lock().expect("lock") += 1;
                StreamOutcome {
                    deltas: vec![ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: "COMBO_FORMAL_SUMMARY".into(),
                        metadata: None,
                    })],
                    stop: StopReason::Complete,
                    metrics: Default::default(),
                }
            }
        },
        &cancel,
        Some(5_000),
    )
    .await
    .expect("combo A+B+C ok");
    // 220k 字符在旧 120k 策略下需 2 块，在 B 下恰好 1 次请求完成且写入正式检查点。
    assert_eq!(*combo_calls.lock().expect("lock"), 1);
    db_host
        .db
        .finish(
            &root,
            &t1.assistant_message_id,
            &[crate::db::chat::ChatPart {
                position: 0,
                kind: "text".into(),
                content: "COMBO_TURN1_DONE".into(),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            }],
            &crate::db::chat::TurnOutcome::Complete { stop_reason: None },
            Usage::default(),
        )
        .expect("finish t1");
    drop(db_host);

    // 重载 DB 装配下一轮：验证只带正式摘要与第 2 轮，不再回放 COMBO_OLD_PREFIX。
    let reopened = crate::db::Database::open(&db_path).expect("reopen");
    let cp = reopened
        .active_checkpoint(&root, &t0.session_id)
        .expect("cp")
        .expect("formal cp present");
    let compact_ctx = crate::chat::context::CompactContext {
        end_sequence: cp.end_sequence,
        summary: cp.summary_text,
        model_label: cp.model_label,
    };
    let reloaded_msgs = reopened
        .load_chat_session(&root, &t0.session_id)
        .expect("reload")
        .expect("session");
    let next_asm = crate::chat::context::assemble(&crate::chat::context::AssemblyInput {
        messages: &reloaded_msgs,
        draft: "COMBO_FOLLOW_UP",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(1_048_576),
        output_limit: Some(65_536),
        variant_params: None,
        compact: Some(&compact_ctx),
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
    assert!(!request_contains_marker(
        &next_asm.request,
        "COMBO_OLD_PREFIX"
    ));
    assert!(request_contains_marker(
        &next_asm.request,
        "COMBO_FORMAL_SUMMARY"
    ));
    assert!(request_contains_marker(
        &next_asm.request,
        "COMBO_CURRENT_USER"
    ));
    assert!(request_contains_marker(
        &next_asm.request,
        "COMBO_TURN1_DONE"
    ));
    assert_eq!(count_compact_summary_blocks(&next_asm.request), 1);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a1_completed_prefix_plan_invalidation_and_apply_preserve_suffix_and_shift_indices() {
    let req = ChatRequest {
        turns: vec![
            crate::chat::events::ChatTurn {
                role: "user".into(),
                text: "OLD_USER".into(),
                reasoning_metadata: None,
            },
            crate::chat::events::ChatTurn {
                role: "assistant".into(),
                text: "OLD_ASST".into(),
                reasoning_metadata: None,
            },
            crate::chat::events::ChatTurn {
                role: "user".into(),
                text: "CURRENT_USER".into(),
                reasoning_metadata: None,
            },
        ],
        items: vec![
            ModelItem::UserText("<compact_summary>old</compact_summary>".into()),
            ModelItem::UserText("OLD_USER".into()),
            ModelItem::AssistantText("OLD_ASST".into()),
            ModelItem::UserText("<turn_context>env</turn_context>".into()),
            ModelItem::UserText("CURRENT_USER".into()),
        ],
        model: crate::db::chat::ModelSnapshot {
            provider: "google".into(),
            model: "gemini-4-neon".into(),
            variant: Some("medium".into()),
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("system".into()),
        tools: Arc::new(Vec::new()),
        cache: PromptCacheOptions::default(),
    };
    let plan = crate::chat::context::CompletedPrefixPlan {
        session_id: "sess-1".into(),
        assistant_id: "asst-cur".into(),
        end_assistant_id: "asst-old".into(),
        base_checkpoint_id: Some("cp-old".into()),
        expected_revision: 5,
        start_sequence: 2,
        end_sequence: 3,
        item_cut: 3,
        turn_cut: 2,
        had_prior_compact_item: true,
    };
    let mut synth = std::collections::BTreeSet::new();
    synth.insert(0);
    synth.insert(3);

    // 1. Hook 插入在后缀（pos >= item_cut）不失效计划；steer 切段必须失效计划。
    let mut ctx_hook = ModelContext::new(req.clone(), std::env::temp_dir())
        .with_synthetic_user_indices(synth.clone())
        .with_completed_prefix_plan(Some(plan.clone()));
    ctx_hook.insert_hook_context_before_last_user("<hook-context>ok</hook-context>".into());
    assert!(
        ctx_hook.completed_prefix_plan().is_some(),
        "后缀处插入 Hook 不应失效前缀计划"
    );
    ctx_hook.push_steer_input(SteerInput {
        text: "steer now".into(),
        images: Vec::new(),
        skill_blocks: Vec::new(),
    });
    assert!(
        ctx_hook.completed_prefix_plan().is_none(),
        "steer 切段必须立即失效旧前缀计划"
    );

    // 2. 应用正式前缀压缩：移除前缀 items/turns、平移 synthetic_user_indices、使用主会话包装且仅一份摘要。
    let mut ctx = ModelContext::new(req, std::env::temp_dir())
        .with_synthetic_user_indices(synth)
        .with_completed_prefix_plan(Some(plan));
    ctx.record_measured_step(Usage {
        input: Some(400_000),
        output: Some(500),
        ..Default::default()
    });
    ctx.apply_completed_prefix_compact("NEW_FORMAL_SUMMARY".into(), "gemini-4-neon".into(), 3, 2);
    assert!(ctx.completed_prefix_plan().is_none());
    assert!(ctx.measured_anchor().is_none());
    assert!(ctx.synthetic_user_indices.contains(&0));
    assert_eq!(ctx.synthetic_user_indices.len(), 1);
    let next = ctx.next_request();
    assert_eq!(count_compact_summary_blocks(&next), 1);
    assert!(!request_contains_marker(&next, "OLD_USER"));
    assert!(!request_contains_marker(&next, "OLD_ASST"));
    assert!(request_contains_marker(&next, "CURRENT_USER"));
    assert!(request_contains_marker(&next, "NEW_FORMAL_SUMMARY"));
    // 主会话正式包装不得使用子 agent 措辞。
    assert!(matches!(
        &next.items[0],
        ModelItem::UserText(t) if t.contains("earlier conversation") && !t.contains("subagent run")
    ));
}
