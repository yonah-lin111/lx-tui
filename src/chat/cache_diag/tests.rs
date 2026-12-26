//! 单元测试；仅测试构建编译。
use super::*;
use crate::chat::events::ChatTurn;

fn base_request() -> ChatRequest {
    ChatRequest {
        turns: Vec::new(),
        items: vec![
            ModelItem::UserText("u1".into()),
            ModelItem::AssistantText("a1".into()),
            ModelItem::UserText("u2".into()),
        ],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("short system".into()),
        tools: std::sync::Arc::new(crate::chat::tools::builtin_tools(
            crate::chat::agent::ToolSurface::Main,
        )),
        cache: Default::default(),
    }
}

#[test]
fn detects_which_segment_changed_and_skips_matching_prefix() {
    let mut tracker = Tracker::default();
    let r1 = base_request();
    assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r1)).is_none());

    // 正常续轮：历史前缀完全一致，仅末尾新增项 -> 无告警。
    let mut r2 = r1.clone();
    r2.items.push(ModelItem::AssistantText("a2".into()));
    r2.items.push(ModelItem::UserText("u3".into()));
    assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r2)).is_none());

    // 修改历史第 1 项：精确指出 diff_item_index = Some(1)。
    let mut r3 = r2.clone();
    r3.items[1] = ModelItem::AssistantText("mutated".into());
    let (diff, reason) =
        note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r3)).expect("diff");
    assert!(reason.is_none());
    assert!(!diff.model_changed);
    assert!(!diff.tools_changed);
    assert!(!diff.head_changed);
    assert!(!diff.tail_changed);
    assert!(!diff.history_shortened);
    assert_eq!(diff.diff_item_index, Some(1));

    // 修改 system head：指出 head_changed。
    let mut r4 = r3.clone();
    r4.system_prompt = Some("changed head".into());
    let (diff, _) = note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r4)).expect("diff");
    assert!(diff.head_changed);
    assert!(!diff.tools_changed);
}

#[test]
fn detects_equal_length_tail_replacement_and_history_shortening() {
    let mut tracker = Tracker::default();
    let r1 = base_request();
    assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r1)).is_none());

    // 等长替换最后一项：应检测到 diff_item_index = Some(2)。
    let mut r2 = r1.clone();
    r2.items[2] = ModelItem::UserText("u2-replaced".into());
    let (diff, _) =
        note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r2)).expect("tail diff");
    assert_eq!(diff.diff_item_index, Some(2));
    assert!(!diff.history_shortened);

    // 历史缩短（如 rewind / compact 后移除末尾项）：应标记 history_shortened。
    let mut r3 = r2.clone();
    r3.items.pop();
    let (diff, _) =
        note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r3)).expect("shortened");
    assert!(diff.history_shortened);
    assert_eq!(diff.diff_item_index, None);
}

#[test]
fn distinguishes_model_switch_late_tools_and_expected_rebuild_categories() {
    let mut tracker = Tracker::default();
    let r1 = base_request();
    assert!(note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r1)).is_none());

    // 切换模型配置：归类为 NewBaseline 而非普通 PrefixChange。
    let mut r2 = r1.clone();
    r2.model.model = "m-next".into();
    let (diff, reason) =
        note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r2)).expect("model diff");
    assert!(diff.model_changed);
    assert_eq!(
        classify_observation(true, Some(&diff), reason, Some(10_000), Some(0), true),
        CacheObservationCategory::NewBaseline
    );

    // 晚到 MCP 工具更新：登记 ExpectedRebuildReason 后归类为 ExpectedRebuild。
    tracker
        .pending_rebuilds
        .insert("s1".into(), ExpectedRebuildReason::McpSnapshotUpdate);
    let mut r3 = r2.clone();
    let mut tools = (*r3.tools).clone();
    tools.push(crate::chat::tools::ToolDecl {
        name: "mcp__late__tool".into(),
        description: "late tool".into(),
        parameters: serde_json::json!({"type": "object"}),
    });
    r3.tools = std::sync::Arc::new(tools);
    let (diff, reason) =
        note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r3)).expect("tools diff");
    assert!(diff.tools_changed);
    assert_eq!(reason, Some(ExpectedRebuildReason::McpSnapshotUpdate));
    assert_eq!(
        classify_observation(true, Some(&diff), reason, Some(10_000), Some(2_000), true),
        CacheObservationCategory::ExpectedRebuild
    );

    // 未登记前缀变化但 cache_read 回落：归类为 UnexplainedDrop。
    assert_eq!(
        classify_observation(true, None, None, Some(10_000), Some(4_000), true),
        CacheObservationCategory::UnexplainedDrop
    );
    // 正常追加且 cache_read 未回落：归类为 ReuseOrAppend。
    assert_eq!(
        classify_observation(true, None, None, Some(10_000), Some(12_000), true),
        CacheObservationCategory::ReuseOrAppend
    );
    // 用量缺失优先级最高：归类为 UnknownUsage。
    assert_eq!(
        classify_observation(true, Some(&diff), reason, Some(10_000), None, false),
        CacheObservationCategory::UnknownUsage
    );
    // has_usage=true 但缺失 cache_read 观测字段时，同样归类为 UnknownUsage（绝不误判为 ReuseOrAppend）。
    assert_eq!(
        classify_observation(true, None, None, Some(10_000), None, true),
        CacheObservationCategory::UnknownUsage
    );
    assert_eq!(
        classify_observation(true, None, None, None, Some(10_000), true),
        CacheObservationCategory::UnknownUsage
    );
}

#[test]
fn tracker_caps_sessions_at_limit() {
    let mut tracker = Tracker::default();
    let req = ChatRequest {
        turns: vec![ChatTurn {
            role: "user".into(),
            text: "hi".into(),
            reasoning_metadata: None,
        }],
        items: Vec::new(),
        ..base_request()
    };
    let fp = compute_fingerprint(&req);
    for i in 0..(MAX_TRACKED_SESSIONS + 20) {
        note_fingerprint(&mut tracker, &format!("s-{i}"), fp.clone());
    }
    assert_eq!(tracker.sessions.len(), MAX_TRACKED_SESSIONS);
    assert!(!tracker.sessions.contains_key("s-0"));
    assert!(
        tracker
            .sessions
            .contains_key(&format!("s-{}", MAX_TRACKED_SESSIONS + 19))
    );
}
