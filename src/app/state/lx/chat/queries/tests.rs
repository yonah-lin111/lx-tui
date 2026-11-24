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
}

#[test]
fn toggle_summary_group_validates_message_and_anchor_call() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        1,
        vec![tool_step(0, "call_1", "exec_command")],
    ));

    assert!(!chat.summary_is_expanded("m1", "call_1"));
    assert!(!chat.toggle_summary_group("missing_msg", "call_1", 0, 1));
    assert!(!chat.toggle_summary_group("m1", "missing_call", 0, 1));
    assert!(chat.detail_expanded.is_empty());

    assert!(chat.toggle_summary_group("m1", "call_1", 0, 1));
    assert!(chat.summary_is_expanded("m1", "call_1"));

    assert!(chat.toggle_summary_group("m1", "call_1", 0, 1));
    assert!(!chat.summary_is_expanded("m1", "call_1"));
}

#[test]
fn collapsing_summary_group_clears_inner_thinking_toggled_only() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m0",
        0,
        vec![thought_step(0), tool_step(1, "call_m0", "read")],
    ));
    // m1（下标 1）在 step 1..4 构成摘要组，step 0 与 step 4 在组外。
    chat.messages.push(assistant_message(
        "m1",
        1,
        vec![
            thought_step(0),
            thought_step(1),
            tool_step(2, "call_anchor", "exec_command"),
            thought_step(3),
            thought_step(4),
        ],
    ));

    // 先手动展开组内外若干思考块，以及另一条消息的同下标思考块。
    chat.toggle_reasoning(0, 2);
    chat.toggle_reasoning(1, 0);
    chat.toggle_reasoning(1, 1);
    chat.toggle_reasoning(1, 3);
    chat.toggle_reasoning(1, 4);

    // 首次切换：从折叠 -> 展开，不清理内部 thinking_toggled。
    assert!(chat.toggle_summary_group("m1", "call_anchor", 1, 3));
    assert!(chat.summary_is_expanded("m1", "call_anchor"));
    assert!(chat.reasoning_expanded(1, 1));
    assert!(chat.reasoning_expanded(1, 3));

    // 再次切换：从展开 -> 折叠，清理 m1 在 [1..4) 内的 thinking_toggled，保留组外与其它消息。
    assert!(chat.toggle_summary_group("m1", "call_anchor", 1, 3));
    assert!(!chat.summary_is_expanded("m1", "call_anchor"));
    assert!(!chat.reasoning_expanded(1, 1));
    assert!(!chat.reasoning_expanded(1, 3));
    assert!(chat.reasoning_expanded(1, 0));
    assert!(chat.reasoning_expanded(1, 4));
    assert!(chat.reasoning_expanded(0, 2));
}
