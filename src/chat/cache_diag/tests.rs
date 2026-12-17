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
    let diff = note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r3)).expect("diff");
    assert!(!diff.tools_changed);
    assert!(!diff.head_changed);
    assert!(!diff.tail_changed);
    assert_eq!(diff.diff_item_index, Some(1));

    // 修改 system head：指出 head_changed。
    let mut r4 = r3.clone();
    r4.system_prompt = Some("changed head".into());
    let diff = note_fingerprint(&mut tracker, "s1", compute_fingerprint(&r4)).expect("diff");
    assert!(diff.head_changed);
    assert!(!diff.tools_changed);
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
