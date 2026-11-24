use super::*;
use crate::app::state::lx::chat::{ChatPartView, ToolCallView};
use crate::chat::events::PartKind;

fn assistant_message(id: &str, sequence: i64, steps: Vec<AssistantStepView>) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence,
        kind: "chat".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        shell: None,
        steps,
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }
}

fn thought_step(position: i64) -> AssistantStepView {
    AssistantStepView::Part {
        position,
        part: ChatPartView {
            kind: PartKind::Reasoning,
            content: "thinking".into(),
            provider_metadata_json: None,
            started_at_ms: Some(100),
            ended_at_ms: Some(200),
            completed_at_ms: Some(200),
        },
    }
}

fn tool_step(position: i64, call_id: &str, name: &str) -> AssistantStepView {
    AssistantStepView::Tool {
        position,
        call: ToolCallView::new(call_id, name, position),
    }
}

#[test]
fn summary_slot_formats_prefix_and_call_id() {
    assert_eq!(summary_slot("call_1"), "summary:call_1");
    assert_eq!(SUMMARY_SLOT_PREFIX, "summary:");
    let empty_call = ToolCallView::new("", "read", 4);
    assert_eq!(summary_anchor_key(&empty_call), "pos:4");
    let id_call = ToolCallView::new("c9", "read", 4);
    assert_eq!(summary_anchor_key(&id_call), "c9");
}

#[test]
fn toggle_summary_group_validates_message_role_and_collapsible_anchor() {
    let mut chat = LxChat::new();
    let mut user_msg = assistant_message("u1", 0, vec![tool_step(0, "call_u", "read")]);
    user_msg.role = "user".into();
    chat.messages.push(user_msg);
    chat.messages.push(assistant_message(
        "m1",
        1,
        vec![
            tool_step(0, "call_1", "exec_command"),
            tool_step(1, "call_edit", "edit"),
            tool_step(2, "", "search"),
        ],
    ));

    assert!(!chat.summary_is_expanded("m1", "call_1"));
    assert!(!chat.toggle_summary_group("missing_msg", "call_1"));
    assert!(!chat.toggle_summary_group("m1", "missing_call"));
    assert!(!chat.toggle_summary_group("u1", "call_u"));
    assert!(!chat.toggle_summary_group("m1", "call_edit"));
    assert!(!chat.has_summary_anchor("u1", "call_u"));
    assert!(!chat.has_summary_anchor("m1", "call_edit"));
    assert!(chat.detail_expanded.is_empty());

    assert!(chat.toggle_summary_group("m1", "call_1"));
    assert!(chat.summary_is_expanded("m1", "call_1"));

    assert!(chat.toggle_summary_group("m1", "call_1"));
    assert!(!chat.summary_is_expanded("m1", "call_1"));

    // 空 call_id 回退 `pos:<position>` 锚点键。
    assert!(chat.has_summary_anchor("m1", "pos:2"));
    assert!(chat.toggle_summary_group("m1", "pos:2"));
    assert!(chat.summary_is_expanded("m1", "pos:2"));
}

#[test]
fn collapsing_summary_group_clears_inner_thinking_toggled_only() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m0",
        0,
        vec![thought_step(0), tool_step(1, "call_m0", "read")],
    ));
    // m1（下标 1）中 step 1 为非折叠工具 edit，摘要组实时区间为 [2..6)，
    // step 0（edit 之前）与 step 6（最后一个可折叠工具之后）在组外。
    chat.messages.push(assistant_message(
        "m1",
        1,
        vec![
            thought_step(0),
            tool_step(1, "call_edit", "edit"),
            thought_step(2),
            tool_step(3, "call_anchor", "exec_command"),
            thought_step(4),
            tool_step(5, "call_read", "read"),
            thought_step(6),
        ],
    ));

    // 先手动展开组内外若干思考块，以及另一条消息的同下标思考块。
    chat.toggle_reasoning(0, 2);
    chat.toggle_reasoning(1, 0);
    chat.toggle_reasoning(1, 2);
    chat.toggle_reasoning(1, 4);
    chat.toggle_reasoning(1, 6);

    // 首次切换：从折叠 -> 展开，不清理内部 thinking_toggled。
    assert!(chat.toggle_summary_group("m1", "call_anchor"));
    assert!(chat.summary_is_expanded("m1", "call_anchor"));
    assert!(chat.reasoning_expanded(1, 2));
    assert!(chat.reasoning_expanded(1, 4));

    // 再次切换：从展开 -> 折叠，清理 m1 在 [2..6) 内的 thinking_toggled，保留组外与其它消息。
    assert!(chat.toggle_summary_group("m1", "call_anchor"));
    assert!(!chat.summary_is_expanded("m1", "call_anchor"));
    assert!(!chat.reasoning_expanded(1, 2));
    assert!(!chat.reasoning_expanded(1, 4));
    assert!(chat.reasoning_expanded(1, 0));
    assert!(chat.reasoning_expanded(1, 6));
    assert!(chat.reasoning_expanded(0, 2));
}

#[test]
fn collapsing_summary_group_uses_live_range_after_streaming_append() {
    let mut chat = LxChat::new();
    chat.messages
        .push(assistant_message("m1", 0, vec![tool_step(0, "c1", "read")]));
    assert!(chat.toggle_summary_group("m1", "c1"));

    // 展开态期间流式追加思考块与新工具，并手动展开新增思考块。
    chat.messages[0].steps.push(thought_step(1));
    chat.messages[0].steps.push(tool_step(2, "c2", "search"));
    chat.toggle_reasoning(0, 1);
    assert!(chat.reasoning_expanded(0, 1));

    // 仅传 (message_id, anchor_key) 收起，实时区间覆盖新增的 step 1，不会把组撕裂。
    assert!(chat.toggle_summary_group("m1", "c1"));
    assert!(!chat.summary_is_expanded("m1", "c1"));
    assert!(!chat.reasoning_expanded(0, 1));
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c1"));
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c2"));
}

#[test]
fn tool_hidden_by_collapsed_summary_tracks_group_state() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            tool_step(0, "c_edit", "edit"),
            thought_step(1),
            tool_step(2, "c1", "read"),
            thought_step(3),
            tool_step(4, "c2", "search"),
        ],
    ));

    assert!(!chat.tool_hidden_by_collapsed_summary("m1", "c_edit"));
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c1"));
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c2"));
    assert!(!chat.tool_hidden_by_collapsed_summary("m1", "missing"));

    // 展开中间思考：c1 仍独立折叠，c2 也独立折叠（两者均不可见）。
    chat.toggle_reasoning(0, 3);
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c1"));
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c2"));

    // 展开 c1 所在摘要组：absorbs c2，两者均可见。
    assert!(chat.toggle_summary_group("m1", "c1"));
    assert!(!chat.tool_hidden_by_collapsed_summary("m1", "c1"));
    assert!(!chat.tool_hidden_by_collapsed_summary("m1", "c2"));
}
