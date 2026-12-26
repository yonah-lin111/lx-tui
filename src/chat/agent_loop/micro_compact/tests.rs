use super::*;
use crate::chat::events::{ChatRequest, ModelItem, RequestPurpose};

fn make_context_with_tools(tool_count: usize, body_bytes: usize) -> ModelContext {
    let mut items = vec![ModelItem::UserText("task".into())];
    for i in 0..tool_count {
        let call_id = format!("call-{i}");
        items.push(ModelItem::AssistantToolCall {
            call_id: call_id.clone(),
            name: "read".into(),
            input: serde_json::json!({"path": format!("src/f{i}.rs")}),
            provider_metadata_json: None,
        });
        items.push(ModelItem::ToolResult {
            call_id,
            content: "x".repeat(body_bytes),
            is_error: false,
            images: Vec::new(),
        });
    }
    let req = ChatRequest {
        turns: Vec::new(),
        items,
        model: crate::db::chat::ModelSnapshot {
            provider: "google".into(),
            model: "gemini-4-neon".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("sys".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    ModelContext::new(req, std::env::temp_dir()).with_context_limit(Some(1_000_000))
}

struct RecordingHost {
    cleared: Vec<String>,
}

impl AgentHost for RecordingHost {
    fn send(&mut self, _request: crate::chat::agent_loop::AgentHostRequest) {}

    fn mark_tools_context_cleared(
        &mut self,
        call_ids: &[String],
        _cleared_at_ms: i64,
    ) -> impl std::future::Future<Output = Result<(), crate::chat::agent_loop::HostError>> + Send
    {
        self.cleared.extend(call_ids.iter().cloned());
        async { Ok(()) }
    }
}

#[test]
fn idle_cache_ttl_adapts_by_provider() {
    assert_eq!(idle_cache_ttl_ms_for_provider("anthropic", false), 360_000);
    assert_eq!(idle_cache_ttl_ms_for_provider("anthropic", true), 3_900_000);
    assert_eq!(idle_cache_ttl_ms_for_provider("google", false), 600_000);
    assert_eq!(
        idle_cache_ttl_ms_for_provider("opencode-go", false),
        600_000
    );
}

#[test]
fn soft_threshold_caps_1m_window_at_200k() {
    assert_eq!(soft_threshold_tokens(Some(1_000_000)), 200_000);
    assert_eq!(soft_threshold_tokens(Some(200_000)), 130_000);
}

#[tokio::test]
async fn micro_compact_protects_last_10_tools_and_preserves_spilled_path() {
    // 15 个工具 × 8 KiB = 120 KiB（前 5 个旧工具可回收 ~10K tokens）。
    let mut ctx = make_context_with_tools(15, 8 * 1024);
    // 给第 0 个工具放落盘预览文本，验证路径被保留进占位符。
    if let Some(ModelItem::ToolResult { content, .. }) = ctx.items_mut().get_mut(2) {
        let mut spilled = String::from(
            "[Output too large for inline context: 50000 bytes (1000 lines). Full output saved to: /tmp/lx-test/call-0.txt — use `read`]\n",
        );
        spilled.push_str(&"a".repeat(8192));
        *content = spilled;
    }

    let mut host = RecordingHost {
        cleared: Vec::new(),
    };
    // 强制压力触发（模拟达到软红线）。
    let compacted = maybe_micro_compact(&mut host, &mut ctx, None, 600_000, true).await;
    assert!(compacted);
    assert_eq!(host.cleared.len(), 5, "only oldest 5 of 15 tools cleared");
    assert_eq!(host.cleared[0], "call-0");
    assert_eq!(host.cleared[4], "call-4");

    // 第 0 个占位符必须保留原落盘路径，且与 replay 共用格式一致。
    if let ModelItem::ToolResult { content, .. } = &ctx.items()[2] {
        assert!(content.starts_with(CLEARED_PLACEHOLDER_PREFIX));
        assert!(content.contains("/tmp/lx-test/call-0.txt"));
    } else {
        panic!("expected ToolResult");
    }

    // 最近 10 个工具（call-5..call-14）必须保持原样。
    if let ModelItem::ToolResult { content, .. } = &ctx.items()[12] {
        assert_eq!(content.len(), 8 * 1024);
    } else {
        panic!("expected untouched recent ToolResult");
    }
}

#[tokio::test]
async fn micro_compact_strips_missing_image_suffix_for_replay_parity_and_skips_final_summary() {
    let mut ctx = make_context_with_tools(15, 8 * 1024);
    if let Some(ModelItem::ToolResult { content, .. }) = ctx.items_mut().get_mut(2) {
        content.push_str("\n[image no longer available]");
    }
    let mut host = RecordingHost {
        cleared: Vec::new(),
    };
    assert!(maybe_micro_compact(&mut host, &mut ctx, None, 600_000, true).await);
    if let ModelItem::ToolResult { content, .. } = &ctx.items()[2] {
        // 原文为 8192 字节，剔除 "\n[image no longer available]" 后应精确为 8192 bytes。
        assert!(
            content.contains("(8192 bytes)"),
            "placeholder must match replay.rs byte count: {content}"
        );
    }

    // Explorer 进入无工具总结步时，非紧急 micro-compact 必须跳过以保留待总结证据。
    let mut final_ctx = make_context_with_tools(15, 8 * 1024);
    final_ctx.disable_all_tools();
    let mut host2 = RecordingHost {
        cleared: Vec::new(),
    };
    assert!(
        !maybe_micro_compact(&mut host2, &mut final_ctx, Some(900_000), 600_000, false).await,
        "non-emergency micro-compact must be skipped when tools_explicitly_disabled"
    );
}

#[test]
fn payback_estimate_matches_formula_and_guards_unknown_or_zero_inputs() {
    // 设计文档 5.2 算例：S=10_000, D=100_000, F=$3, R=$0.15 => 100_000 * 2.85 / (10_000 * 0.15) = 190.0
    let steps = estimate_payback_requests(10_000, Some(100_000), Some(3.0), Some(0.15))
        .expect("valid payback");
    assert!((steps - 190.0).abs() < 1e-9, "got {steps}");

    // 边界保护：S=0、未知 D、未知价格、R=0、pF<=pR 均返回 None。
    assert!(estimate_payback_requests(0, Some(100_000), Some(3.0), Some(0.15)).is_none());
    assert!(estimate_payback_requests(10_000, None, Some(3.0), Some(0.15)).is_none());
    assert!(estimate_payback_requests(10_000, Some(100_000), None, Some(0.15)).is_none());
    assert!(estimate_payback_requests(10_000, Some(100_000), Some(3.0), Some(0.0)).is_none());
    assert!(estimate_payback_requests(10_000, Some(100_000), Some(0.15), Some(0.15)).is_none());
    assert!(estimate_payback_requests(10_000, Some(100_000), Some(f64::NAN), Some(0.15)).is_none());
    assert!(
        estimate_payback_requests(1, Some(u64::MAX), Some(f64::MAX), Some(f64::MIN_POSITIVE))
            .is_none()
    );
}
