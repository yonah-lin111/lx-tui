//! compact 状态的纯测试：默认折叠、展开保留、替换与重置。

use super::*;
use crate::db::chat::{COMPACT_ACTIVE, COMPACT_REVERTED};

fn checkpoint(id: &str, sequence: i64, active: bool) -> CompactNoticeView {
    CompactNoticeView {
        id: id.into(),
        sequence,
        model_label: "gpt-5".into(),
        created_at_ms: 0,
        start_sequence: 0,
        end_sequence: sequence.saturating_sub(1),
        summary: "sum".into(),
        active,
        auto: false,
        report: false,
        kind: CompactNoticeKind::Manual,
        header_meta: None,
        detail_meta: None,
        trim_anchor: None,
    }
}

fn record(id: &str, sequence: i64, state: &str) -> CompactCheckpoint {
    CompactCheckpoint {
        id: id.into(),
        sequence,
        operation_id: format!("op-{id}"),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: 3,
        summary_text: "summary".into(),
        model_label: "gpt-5".into(),
        kind: crate::db::chat::CompactKind::Compact,
        state: state.into(),
        created_at_ms: 1_700_000_000_000,
    }
}

/// 从持久化记录构造：状态映射为 `active` 布尔，范围可读。
#[test]
fn from_record_maps_state_and_range() {
    let view = CompactNoticeView::from_record(&record("c1", 4, COMPACT_ACTIVE));
    assert!(view.active);
    assert_eq!(view.range_label(), "sequence 0–3");
    let reverted = CompactNoticeView::from_record(&record("c2", 6, COMPACT_REVERTED));
    assert!(!reverted.active);
    let single = CompactNoticeView::from_record(&CompactCheckpoint {
        start_sequence: 4,
        end_sequence: 4,
        ..record("c3", 4, COMPACT_ACTIVE)
    });
    assert_eq!(single.range_label(), "sequence 4");
}

/// 默认折叠：新状态里没有任何展开项；切换后可在集合中往返。
#[test]
fn expansion_defaults_to_collapsed() {
    let mut compact = LxCompact::default();
    compact.replace(vec![checkpoint("c1", 4, true)]);
    assert!(!compact.is_expanded("c1"), "默认必须折叠");
    assert!(compact.toggle("c1"));
    assert!(compact.is_expanded("c1"));
    assert!(!compact.toggle("c1"));
    assert!(!compact.is_expanded("c1"));
}

/// 重载后仍存在的展开项保留；消失的条目被丢弃（不泄漏内存/不错展开）。
#[test]
fn replace_keeps_expansion_for_surviving_ids() {
    let mut compact = LxCompact::default();
    compact.replace(vec![checkpoint("c1", 4, true), checkpoint("c2", 6, true)]);
    compact.toggle("c1");
    compact.toggle("c2");
    compact.replace(vec![checkpoint("c2", 6, true)]);
    assert!(!compact.is_expanded("c1"));
    assert!(compact.is_expanded("c2"));
}

/// 最新 active 检查点就是上下文起点；已撤销的不算。
#[test]
fn active_is_the_latest_active_checkpoint() {
    let mut compact = LxCompact::default();
    assert!(compact.active().is_none());
    assert_eq!(compact.active_upto_sequence(), None);
    compact.replace(vec![
        checkpoint("c1", 4, true),
        checkpoint("c2", 6, false),
        checkpoint("c3", 8, true),
    ]);
    assert_eq!(compact.active().map(|item| item.id.as_str()), Some("c3"));
    // 边界是检查点覆盖的最后一条原始消息（sequence - 1）。
    assert_eq!(compact.active_upto_sequence(), Some(7));
}

/// 忙碌标记：重置会话时清掉，避免新会话继承“压缩中”。
#[test]
fn reset_clears_running_and_entries() {
    let mut compact = LxCompact::default();
    compact.replace(vec![checkpoint("c1", 4, true)]);
    compact.running = Some("op".into());
    assert!(compact.is_running());
    compact.reset();
    assert!(!compact.is_running());
    assert!(compact.is_empty());
}

/// 开始/结束压缩：幂等键、开始时刻与已耗时一起写入、一起清除。
#[test]
fn start_and_finish_carry_the_timer() {
    let mut compact = LxCompact::default();
    compact.start("op-1".into(), 1_700_000_000_000);
    assert_eq!(compact.running.as_deref(), Some("op-1"));
    assert_eq!(compact.started_at_ms, Some(1_700_000_000_000));
    assert_eq!(compact.elapsed_ms, None, "刚开始还没有耗时");
    compact.elapsed_ms = Some(3_000);
    compact.finish();
    assert!(!compact.is_running());
    assert_eq!(compact.started_at_ms, None, "结束后不得残留开始时刻");
    assert_eq!(compact.elapsed_ms, None, "结束后不得残留耗时");
}

/// 已有压缩在跑时不得覆盖幂等键：旧回执会因此永远对不上。
#[test]
fn start_refuses_to_overwrite_running() {
    let mut compact = LxCompact::default();
    assert!(compact.start("op-1".into(), 1_000));
    compact.elapsed_ms = Some(5_000);
    assert!(!compact.start("op-2".into(), 9_000));
    assert_eq!(compact.running.as_deref(), Some("op-1"));
    assert_eq!(compact.started_at_ms, Some(1_000));
    assert_eq!(compact.elapsed_ms, Some(5_000));
}

/// 自动压缩检查点即使是最新 active 也不能作为 `/rewind` 目标。
#[test]
fn rewindable_skips_auto_checkpoints() {
    use crate::db::chat::CompactCheckpoint;

    let record = |operation_id: &str, sequence: i64| CompactCheckpoint {
        id: format!("cp-{sequence}"),
        sequence,
        operation_id: operation_id.into(),
        base_checkpoint_id: None,
        start_sequence: 0,
        end_sequence: sequence,
        summary_text: "summary".into(),
        model_label: "m".into(),
        kind: crate::db::chat::CompactKind::Compact,
        state: "active".into(),
        created_at_ms: 0,
    };
    let mut compact = LxCompact::default();
    compact.replace(vec![
        crate::app::state::CompactNoticeView::from_record(&record("compact-1", 1)),
        crate::app::state::CompactNoticeView::from_record(&record("autocompact-2", 2)),
    ]);
    assert!(
        compact.rewindable().is_none(),
        "最新 active 是自动压缩时不得恢复更早的手动检查点"
    );
    compact.replace(vec![crate::app::state::CompactNoticeView::from_record(
        &record("compact-3", 3),
    )]);
    assert_eq!(
        compact.rewindable().map(|item| item.id.as_str()),
        Some("cp-3")
    );
}

#[test]
fn derive_context_trimmed_groups_by_cleared_timestamp_and_skips_rewind() {
    let tool = |id: &str, path: &str, bytes: usize, cleared_at: Option<i64>| {
        crate::db::chat::ToolCallRecord {
            call_id: id.into(),
            message_id: "m-1".into(),
            name: "read".into(),
            arguments_json: format!(r#"{{"path":"{path}"}}"#),
            position: 0,
            status: "completed".into(),
            result_json: Some("x".repeat(bytes)),
            error_text: None,
            started_at_ms: 1_000,
            completed_at_ms: Some(1_100),
            duration_ms: Some(100),
            model_output: None,
            provider_metadata_json: None,
            context_cleared_at_ms: cleared_at,
            context_trim_anchor: None,
        }
    };
    let msg = crate::db::chat::ChatMessage {
        external_id: "m-1".into(),
        sequence: 1,
        turn_index: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        model_provider: None,
        model_id: None,
        variant: None,
        stop_reason: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 1_000,
        completed_at_ms: Some(1_500),
        turn_stats: crate::db::chat::TurnStats::default(),
        turn_context: None,
        user_shell: None,
        subagent_reports: None,
        parts: Vec::new(),
        tools: vec![
            tool("c1", "docs/spec_01.md", 44_000, Some(2_000)),
            tool("c2", "docs/spec_02.md", 44_000, Some(2_000)),
            tool("c3", "docs/spec_03.md", 44_000, None),
        ],
        attachments: Vec::new(),
        context_injections: Vec::new(),
        context_input_estimate: None,
    };
    let views = derive_context_trimmed_views(&[msg]);
    assert_eq!(views.len(), 1);
    let v = &views[0];
    assert_eq!(v.kind, CompactNoticeKind::ContextTrimmed);
    assert_eq!(v.id, "trim-2000");
    assert_eq!(v.header_meta.as_deref(), Some("2 tools · ~22k tok"));
    assert!(v.summary.contains("read docs/spec_01.md (-11k tok)"));
    assert!(v.summary.contains("read docs/spec_02.md (-11k tok)"));
    assert!(!v.summary.contains("spec_03"));
    assert!(!v.active);
    assert!(v.auto);
}

#[test]
fn derive_context_trimmed_anchored_groups_by_batch_and_omits_rewound_anchor() {
    use crate::db::chat::{ToolCallRecord, TrimAnchor};

    let anchor_live = TrimAnchor {
        batch_id: "trim-live".into(),
        assistant_id: "a2".into(),
        before_position: 3,
        ordinal: 0,
        left_call_id: Some("c-left".into()),
    };
    let anchor_rewound = TrimAnchor {
        batch_id: "trim-rewound".into(),
        assistant_id: "a-deleted".into(),
        before_position: 1,
        ordinal: 0,
        left_call_id: None,
    };

    let mk_tool = |id: &str, anchor: Option<TrimAnchor>| ToolCallRecord {
        call_id: id.into(),
        message_id: "a1".into(),
        name: "read".into(),
        arguments_json: r#"{"path":"foo.rs"}"#.into(),
        position: 0,
        status: "completed".into(),
        result_json: None,
        error_text: None,
        started_at_ms: 1_000,
        completed_at_ms: Some(1_100),
        duration_ms: Some(100),
        model_output: Some("x".repeat(4_000)),
        provider_metadata_json: None,
        context_cleared_at_ms: Some(2_000),
        context_trim_anchor: anchor,
    };

    let m1 = ChatMessage {
        external_id: "a1".into(),
        sequence: 1,
        turn_index: 0,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        model_provider: None,
        model_id: None,
        variant: None,
        stop_reason: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 1_000,
        completed_at_ms: Some(1_500),
        turn_stats: crate::db::chat::TurnStats::default(),
        turn_context: None,
        user_shell: None,
        subagent_reports: None,
        parts: Vec::new(),
        tools: vec![
            mk_tool("t1", Some(anchor_live.clone())),
            mk_tool("t2", Some(anchor_rewound)),
        ],
        attachments: Vec::new(),
        context_injections: Vec::new(),
        context_input_estimate: None,
    };
    let m2 = ChatMessage {
        external_id: "a2".into(),
        sequence: 5,
        turn_index: 1,
        tools: Vec::new(),
        ..m1.clone()
    };

    let views = derive_context_trimmed_views(&[m1, m2]);
    assert_eq!(
        views.len(),
        1,
        "rewound anchor must be omitted, not reattached"
    );
    assert_eq!(views[0].id, "trim-live");
    assert_eq!(views[0].sequence, 5);
    assert_eq!(views[0].trim_anchor, Some(anchor_live));

    // next_trim_ordinal 按片段最大 ordinal + 1 递增。
    let mut compact = LxCompact::default();
    assert_eq!(compact.next_trim_ordinal("a2"), 0);
    compact.upsert_in_order(views[0].clone());
    assert_eq!(compact.next_trim_ordinal("a2"), 1);
    assert_eq!(compact.next_trim_ordinal("other"), 0);
}
