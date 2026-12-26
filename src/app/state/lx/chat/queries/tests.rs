use super::*;
use crate::app::state::lx::chat::{ChatPartView, ToolCallView};
use crate::chat::events::PartKind;

impl LxChat {
    /// 测试辅助：判定工具当前是否处于未展开的大折叠摘要组内。
    fn tool_hidden_by_collapsed_summary(&self, message_id: &str, call_id: &str) -> bool {
        let Some(message_index) = self.messages.iter().position(|m| m.id == message_id) else {
            return false;
        };
        let message = &self.messages[message_index];
        if message.role == "user" {
            return false;
        }
        let Some(target_idx) = message.steps.iter().position(
            |step| matches!(step, AssistantStepView::Tool { call, .. } if call.call_id == call_id),
        ) else {
            return false;
        };
        let AssistantStepView::Tool { call, .. } = &message.steps[target_idx] else {
            return false;
        };
        if !self.is_summary_collapsible_tool(message, call) {
            return false;
        }
        let mut step_index = 0usize;
        while step_index < message.steps.len() {
            if let Some(group) = self.scan_summary_group_in(message_index, message, step_index) {
                if target_idx >= group.start && target_idx < group.end {
                    return !group.expanded;
                }
                step_index = group.end;
            } else {
                step_index += 1;
            }
        }
        false
    }
}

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

fn text_step(position: i64, content: &str) -> AssistantStepView {
    AssistantStepView::Part {
        position,
        part: ChatPartView {
            kind: PartKind::Text,
            content: content.into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        },
    }
}

fn streaming_thought_step(position: i64) -> AssistantStepView {
    AssistantStepView::Part {
        position,
        part: ChatPartView {
            kind: PartKind::Reasoning,
            content: "streaming thinking".into(),
            provider_metadata_json: None,
            started_at_ms: Some(100),
            ended_at_ms: None,
            completed_at_ms: None,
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
            tool_step(1, "call_ask", "ask"),
            tool_step(2, "", "search"),
        ],
    ));

    assert!(!chat.summary_is_expanded("m1", "call_1"));
    assert!(!chat.toggle_summary_group("missing_msg", "call_1"));
    assert!(!chat.toggle_summary_group("m1", "missing_call"));
    assert!(!chat.toggle_summary_group("u1", "call_u"));
    assert!(!chat.toggle_summary_group("m1", "call_ask"));
    assert!(!chat.has_summary_anchor("u1", "call_u"));
    assert!(!chat.has_summary_anchor("m1", "call_ask"));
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
    // m1（下标 1）中 step 1 为非折叠工具 ask，step 7 为可见正文，
    // 摘要组实时区间覆盖前导与尾随思考 [2..7)；step 0（ask 之前）与 step 8（可见正文之后）在组外。
    chat.messages.push(assistant_message(
        "m1",
        1,
        vec![
            thought_step(0),
            tool_step(1, "call_ask", "ask"),
            thought_step(2),
            tool_step(3, "call_anchor", "exec_command"),
            thought_step(4),
            tool_step(5, "call_read", "read"),
            thought_step(6),
            text_step(7, "visible reply"),
            thought_step(8),
        ],
    ));

    // 先手动展开组内外若干思考块，以及另一条消息的同下标思考块。
    chat.toggle_reasoning(0, 2);
    chat.toggle_reasoning(1, 0);
    chat.toggle_reasoning(1, 2);
    chat.toggle_reasoning(1, 4);
    chat.toggle_reasoning(1, 6);
    chat.toggle_reasoning(1, 8);

    // 首次切换：从折叠 -> 展开，不清理内部 thinking_toggled。
    assert!(chat.toggle_summary_group("m1", "call_anchor"));
    assert!(chat.summary_is_expanded("m1", "call_anchor"));
    assert!(chat.reasoning_expanded(1, 2));
    assert!(chat.reasoning_expanded(1, 4));
    assert!(chat.reasoning_expanded(1, 6));

    // 再次切换：从展开 -> 折叠，清理 m1 在 [2..7) 内的 thinking_toggled（含尾随思考 6），保留组外 0 / 8 与其它消息。
    assert!(chat.toggle_summary_group("m1", "call_anchor"));
    assert!(!chat.summary_is_expanded("m1", "call_anchor"));
    assert!(!chat.reasoning_expanded(1, 2));
    assert!(!chat.reasoning_expanded(1, 4));
    assert!(!chat.reasoning_expanded(1, 6));
    assert!(chat.reasoning_expanded(1, 0));
    assert!(chat.reasoning_expanded(1, 8));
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
            tool_step(0, "c_ask", "ask"),
            thought_step(1),
            tool_step(2, "c1", "read"),
            thought_step(3),
            tool_step(4, "c2", "search"),
        ],
    ));

    assert!(!chat.tool_hidden_by_collapsed_summary("m1", "c_ask"));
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

#[test]
fn scan_summary_group_absorbs_trailing_streaming_and_finished_reasoning() {
    let mut chat = LxChat::new();

    // 1. 流式尾随 Thinking 直接被吸收进组（0..2），独立 Thinking 不成组。
    let mut m_stream = assistant_message(
        "m_stream",
        0,
        vec![tool_step(0, "c1", "read"), streaming_thought_step(1)],
    );
    m_stream.status = "streaming".into();
    chat.messages.push(m_stream);
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 2,
            anchor_step: 0,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );

    // 2. 已完成尾随 Thought 同样被吸收；其后出现可见 Text 才打断。
    chat.messages.push(assistant_message(
        "m_done",
        1,
        vec![
            tool_step(0, "c2", "exec_command"),
            thought_step(1),
            text_step(2, "final answer"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(1, &chat.messages[1], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 2,
            anchor_step: 0,
            anchor_call_id: "c2".into(),
            expanded: false,
        })
    );

    // 3. 无工具的独立思考不成组。
    chat.messages.push(assistant_message(
        "m_solo",
        2,
        vec![streaming_thought_step(0), text_step(1, "done")],
    ));
    assert_eq!(chat.scan_summary_group_in(2, &chat.messages[2], 0), None);
}

#[test]
fn scan_summary_group_bridges_invisible_whitespace_text_without_splitting() {
    let mut chat = LxChat::new();

    // 工具间纯空白文本透明桥接为单组（0..3），末尾孤立空白文本（3）不强行纳入组尾。
    chat.messages.push(assistant_message(
        "m_ws",
        0,
        vec![
            tool_step(0, "c1", "read"),
            text_step(1, "\n  \t "),
            tool_step(2, "c2", "search"),
            text_step(3, "   \n"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );

    // 前导思考 + 空白文本 + 工具 + 空白文本 + 尾随思考全部合并，且组外前导孤立空白不触发扫描。
    chat.messages.push(assistant_message(
        "m_lead",
        1,
        vec![
            text_step(0, "  "),
            thought_step(1),
            text_step(2, "\n "),
            tool_step(3, "c3", "exec_command"),
            text_step(4, "\n"),
            streaming_thought_step(5),
        ],
    ));
    assert_eq!(chat.scan_summary_group_in(1, &chat.messages[1], 0), None);
    assert_eq!(
        chat.scan_summary_group_in(1, &chat.messages[1], 1),
        Some(SummaryGroupSpan {
            start: 1,
            end: 6,
            anchor_step: 3,
            anchor_call_id: "c3".into(),
            expanded: false,
        })
    );
}

#[test]
fn scan_summary_group_stops_before_manually_expanded_trailing_reasoning_when_collapsed() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            tool_step(0, "c1", "read"),
            text_step(1, " \n "),
            thought_step(2),
            tool_step(3, "c2", "search"),
        ],
    ));
    // 折叠态下，手动展开的思考 2 保持在组外（且中间空白 1 不被强纳入组尾）。
    chat.toggle_reasoning(0, 2);
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
    assert_eq!(chat.scan_summary_group_in(0, &chat.messages[0], 2), None);
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 3),
        Some(SummaryGroupSpan {
            start: 3,
            end: 4,
            anchor_step: 3,
            anchor_call_id: "c2".into(),
            expanded: false,
        })
    );
}

#[test]
fn toggle_summary_group_clears_trailing_expanded_reasoning_across_whitespace_bridge() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            thought_step(0),
            text_step(1, " "),
            tool_step(2, "c1", "read"),
            text_step(3, "\n  "),
            thought_step(4),
            text_step(5, "done"),
            thought_step(6),
        ],
    ));

    assert!(chat.toggle_summary_group("m1", "c1"));
    chat.toggle_reasoning(0, 0);
    chat.toggle_reasoning(0, 4);
    chat.toggle_reasoning(0, 6);

    // 收起摘要组：桥接空白内的前导思考 0 与尾随思考 4 全部清除，可见正文之后的思考 6 保留。
    assert!(chat.toggle_summary_group("m1", "c1"));
    assert!(!chat.summary_is_expanded("m1", "c1"));
    assert!(!chat.reasoning_expanded(0, 0));
    assert!(!chat.reasoning_expanded(0, 4));
    assert!(chat.reasoning_expanded(0, 6));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 5,
            anchor_step: 2,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
}

#[test]
fn toggle_summary_group_cleans_stale_inner_summary_slots_on_expand_and_collapse() {
    use crate::app::state::CardSection;

    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            tool_step(0, "c0", "read"),
            thought_step(1),
            tool_step(2, "c2", "search"),
        ],
    ));
    chat.toggle_reasoning(0, 1);

    // 先独立展开右侧分组 c2，以及 c2 自身的输出折叠区。
    assert!(chat.toggle_summary_group("m1", "c2"));
    assert!(chat.summary_is_expanded("m1", "c2"));
    assert!(chat.toggle_section("m1", "c2", CardSection::Output));

    // 再展开 c0：c0 吞并中间思考与 c2，必须清理残留的 `summary:c2` 槽位，同时保留 c2 自身卡片展开态。
    assert!(chat.toggle_summary_group("m1", "c0"));
    assert!(chat.summary_is_expanded("m1", "c0"));
    assert!(!chat.summary_is_expanded("m1", "c2"));
    assert!(
        !chat
            .detail_expanded
            .iter()
            .any(|(msg, key, _, _)| msg == "m1" && key == "summary:c2"),
        "合并吸收 c2 后不得在 detail_expanded 残留孤儿 summary:c2 槽位"
    );
    assert!(chat.section_is_expanded("m1", "c2", CardSection::Output));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c0".into(),
            expanded: true,
        })
    );

    // 即使在收起路径遇到区间内遗留的其它 summary 槽位，收起时同样清理干净。
    chat.detail_expanded
        .push(("m1".into(), summary_slot("c2"), CardSection::Body, true));
    assert!(chat.toggle_summary_group("m1", "c0"));
    assert!(!chat.summary_is_expanded("m1", "c0"));
    assert!(!chat.reasoning_expanded(0, 1));
    assert!(
        !chat
            .detail_expanded
            .iter()
            .any(|(msg, key, _, _)| msg == "m1" && key == "summary:c2")
    );
    assert!(chat.section_is_expanded("m1", "c2", CardSection::Output));
}

#[test]
fn scan_summary_group_rejects_leading_manual_thought_and_bridges_newline_whitespace() {
    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            thought_step(0),
            text_step(1, " "),
            thought_step(2),
            tool_step(3, "c3", "read"),
        ],
    ));
    chat.toggle_reasoning(0, 2);

    assert_eq!(chat.scan_summary_group_in(0, &chat.messages[0], 0), None);
    assert_eq!(chat.scan_summary_group_in(0, &chat.messages[0], 2), None);
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 3),
        Some(SummaryGroupSpan {
            start: 3,
            end: 4,
            anchor_step: 3,
            anchor_call_id: "c3".into(),
            expanded: false,
        })
    );
    assert!(chat.tool_hidden_by_collapsed_summary("m1", "c3"));

    // 跨 `Text("\n ")` 桥接两个可折叠工具：`tool_hidden_by_collapsed_summary` 随组展开/收起精确切换。
    chat.messages.push(assistant_message(
        "m2",
        1,
        vec![
            tool_step(0, "c0", "read"),
            text_step(1, "\n "),
            tool_step(2, "c2", "search"),
        ],
    ));
    assert!(chat.tool_hidden_by_collapsed_summary("m2", "c0"));
    assert!(chat.tool_hidden_by_collapsed_summary("m2", "c2"));
    assert!(chat.toggle_summary_group("m2", "c0"));
    assert!(!chat.tool_hidden_by_collapsed_summary("m2", "c0"));
    assert!(!chat.tool_hidden_by_collapsed_summary("m2", "c2"));
}

#[test]
fn b1_auxiliary_tools_are_included_in_summary_collapsible_tools() {
    for collapsible in [
        "change_directory",
        "list_agents",
        "close_agent",
        "interrupt_agent",
        "cancel_agent_input",
        "wait_agent",
        "preview",
        "inspect_command",
        "read",
        "exec_command",
        "edit",
        "apply_patch",
        "write",
    ] {
        assert!(
            is_summary_collapsible_tool_name(collapsible),
            "{collapsible} should be collapsible"
        );
    }
    for standalone in [
        "ask",
        "ask_async",
        "update_plan",
        "enter_plan",
        "request_build",
        "spawn_agent",
        "send_input",
        "resume_agent",
        "hybrid_agent",
    ] {
        assert!(
            !is_summary_collapsible_tool_name(standalone),
            "{standalone} should remain standalone"
        );
    }
}

fn hook_step(
    position: i64,
    id: &str,
    event_name: crate::config::hooks::HookEventName,
    status: crate::chat::hooks::HookRunStatus,
    visible: bool,
    tool_call_id: Option<&str>,
) -> AssistantStepView {
    use crate::app::state::HookEventView;
    use crate::chat::hooks::HookHandlerType;
    use crate::config::hooks::HookSource;

    AssistantStepView::Hook {
        position,
        event: HookEventView {
            id: id.into(),
            sequence: position,
            event_name,
            event_label: event_name.pascal_name().into(),
            handler_type: HookHandlerType::Command,
            source: HookSource::Repo,
            source_label: "repo".into(),
            status,
            status_message: None,
            summary_text: format!("{id} summary"),
            executed_content: format!("{id} summary"),
            entries: Vec::new(),
            has_injected_context: false,
            visible,
            duration_ms: 12,
            created_at_ms: 1_000,
            message_id: Some("m1".into()),
            step_position: Some(position),
            target_summary: None,
            trigger_detail: None,
            tool_call_id: tool_call_id.map(str::to_string),
        },
    }
}

#[test]
fn scan_summary_group_admits_normal_tool_and_inline_hooks_and_blocks_anomalous_hooks() {
    use crate::chat::hooks::HookRunStatus::{Blocked, Completed, Failed, Stopped};
    use crate::config::hooks::HookEventName::{PreToolUse, SessionStart, Stop, UserPromptSubmit};

    let mut chat = LxChat::new();

    // 1. 正常非工具前导 Hook + 带正常工具 Hook 的可折叠工具 + 正常非工具中间/尾部 Hook -> 全组进大折叠
    chat.messages.push(assistant_message(
        "m_normal",
        0,
        vec![
            hook_step(0, "h_lead", SessionStart, Completed, true, None),
            tool_step(1, "c1", "read"),
            hook_step(2, "h_mid", UserPromptSubmit, Completed, true, None),
            tool_step(3, "c2", "search"),
            hook_step(4, "h_tail", Stop, Completed, true, None),
            hook_step(5, "h_t1", PreToolUse, Completed, true, Some("c1")),
            hook_step(6, "h_t2", PreToolUse, Completed, true, Some("c2")),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 5,
            anchor_step: 1,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
    assert!(chat.tool_hidden_by_collapsed_summary("m_normal", "c1"));
    assert!(chat.tool_hidden_by_collapsed_summary("m_normal", "c2"));

    // 2. 孤立正常非工具 Hook（无相邻可折叠工具）不被吸收，保留独立卡片
    chat.messages.push(assistant_message(
        "m_isolated",
        1,
        vec![
            hook_step(0, "h_solo", SessionStart, Completed, true, None),
            text_step(1, "hello"),
            hook_step(2, "h_before_ask", UserPromptSubmit, Completed, true, None),
            tool_step(3, "a1", "ask"),
            hook_step(4, "h_after_ask", Stop, Completed, true, None),
        ],
    ));
    for idx in 0..chat.messages[1].steps.len() {
        assert_eq!(chat.scan_summary_group_in(1, &chat.messages[1], idx), None);
    }

    // 3. 异常态（Blocked / Failed / Stopped）工具 Hook：对应工具直接外露，不被吸收且打断大折叠
    for anomalous in [Blocked, Failed, Stopped] {
        let mut msg = assistant_message(
            "m_anom_tool",
            2,
            vec![
                tool_step(0, "c_ok1", "read"),
                tool_step(1, "c_bad", "search"),
                hook_step(2, "h_bad", PreToolUse, anomalous, true, Some("c_bad")),
                tool_step(3, "c_ok2", "exec_command"),
            ],
        );
        msg.id = format!("m_anom_tool_{anomalous:?}");
        chat.messages.push(msg);
        let msg_idx = chat.messages.len() - 1;
        assert_eq!(
            chat.scan_summary_group_in(msg_idx, &chat.messages[msg_idx], 0),
            Some(SummaryGroupSpan {
                start: 0,
                end: 1,
                anchor_step: 0,
                anchor_call_id: "c_ok1".into(),
                expanded: false,
            })
        );
        assert_eq!(
            chat.scan_summary_group_in(msg_idx, &chat.messages[msg_idx], 1),
            None
        );
        assert_eq!(
            chat.scan_summary_group_in(msg_idx, &chat.messages[msg_idx], 3),
            Some(SummaryGroupSpan {
                start: 3,
                end: 4,
                anchor_step: 3,
                anchor_call_id: "c_ok2".into(),
                expanded: false,
            })
        );
        let msg_id = chat.messages[msg_idx].id.clone();
        assert!(!chat.tool_hidden_by_collapsed_summary(&msg_id, "c_bad"));
        assert!(!chat.has_summary_anchor(&msg_id, "c_bad"));
        assert!(!chat.toggle_summary_group(&msg_id, "c_bad"));
    }

    // 4. 异常态非工具 Hook 打断大折叠并独立外露（不会吸收后面的可折叠工具）
    chat.messages.push(assistant_message(
        "m_anom_inline",
        10,
        vec![
            hook_step(0, "h_ok", SessionStart, Completed, true, None),
            hook_step(1, "h_blk", PreToolUse, Blocked, true, None),
            tool_step(2, "c1", "read"),
        ],
    ));
    let idx_inline = chat.messages.len() - 1;
    assert_eq!(
        chat.scan_summary_group_in(idx_inline, &chat.messages[idx_inline], 0),
        None
    );
    assert_eq!(
        chat.scan_summary_group_in(idx_inline, &chat.messages[idx_inline], 1),
        None
    );
    assert_eq!(
        chat.scan_summary_group_in(idx_inline, &chat.messages[idx_inline], 2),
        Some(SummaryGroupSpan {
            start: 2,
            end: 3,
            anchor_step: 2,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
}

#[test]
fn long_running_and_background_commands_stay_in_summary_group() {
    use super::super::super::{CommandView, ProcessStateView, ToolDetailView, ToolStatus};

    let cmd_step = |pos: i64, id: &str, status: ToolStatus, view: CommandView, name: &str| {
        AssistantStepView::Tool {
            position: pos,
            call: ToolCallView {
                call_id: id.into(),
                name: name.into(),
                position: pos,
                arguments_json: r#"{"cmd":"cargo test"}"#.into(),
                status,
                summary: None,
                error: None,
                result_json: None,
                detail: Some(Box::new(ToolDetailView::Command(view))),
                model_output: None,
            },
        }
    };

    let command = |state: ProcessStateView, duration_ms: Option<u64>| CommandView {
        process_session_id: Some(1),
        command: "cargo test".into(),
        cwd: "/repo".into(),
        tty: false,
        state,
        duration_ms,
        output_preview: Vec::new(),
        truncated: false,
        dropped_bytes: 0,
        output_tail: String::new(),
        started_at_ms: Some(10_000),
        ended_at_ms: duration_ms.map(|ms| 10_000 + ms as i64),
    };

    // 1. 运行中 + 后跟 read：始终收敛在同一大折叠内。
    let mut chat = LxChat::default();
    chat.messages.push(assistant_message(
        "m_cmd",
        1,
        vec![
            tool_step(0, "c_read", "read"),
            cmd_step(
                1,
                "c_fg",
                ToolStatus::Running,
                command(ProcessStateView::Running, None),
                "exec_command",
            ),
            tool_step(2, "c_after", "read"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c_read".into(),
            expanded: false,
        })
    );

    // 2. 命令结束后耗时 >= 5s（回复完成 / 结算后）仍在大折叠内，不再移出。
    if let AssistantStepView::Tool { call, .. } = &mut chat.messages[0].steps[1] {
        call.status = ToolStatus::Completed;
        if let Some(ToolDetailView::Command(view)) = call.detail.as_deref_mut() {
            *view = command(ProcessStateView::Exited { code: Some(0) }, Some(5_000));
        }
    }
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c_read".into(),
            expanded: false,
        })
    );
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 1),
        Some(SummaryGroupSpan {
            start: 1,
            end: 3,
            anchor_step: 1,
            anchor_call_id: "c_fg".into(),
            expanded: false,
        })
    );

    // 3. 后台运行中的 exec_command / write_stdin：仍归入同一组，不独立外露。
    let mut background = LxChat::default();
    background.messages.push(assistant_message(
        "m_bg",
        2,
        vec![
            cmd_step(
                0,
                "c_bg_running",
                ToolStatus::Completed,
                command(ProcessStateView::Running, None),
                "exec_command",
            ),
            cmd_step(
                1,
                "c_stdin",
                ToolStatus::Completed,
                command(ProcessStateView::Running, None),
                "write_stdin",
            ),
        ],
    ));
    assert_eq!(
        background.scan_summary_group_in(0, &background.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 2,
            anchor_step: 0,
            anchor_call_id: "c_bg_running".into(),
            expanded: false,
        })
    );
    assert_eq!(
        background.scan_summary_group_in(0, &background.messages[0], 1),
        Some(SummaryGroupSpan {
            start: 1,
            end: 2,
            anchor_step: 1,
            anchor_call_id: "c_stdin".into(),
            expanded: false,
        })
    );

    // 4. `/resume` 重载（无内存态）：短命令、耗时 >= 5s、后台运行中都在同一组内。
    let mut reloaded = LxChat::default();
    reloaded.messages.push(assistant_message(
        "m_reload",
        3,
        vec![
            cmd_step(
                0,
                "c_short",
                ToolStatus::Completed,
                CommandView {
                    process_session_id: Some(2),
                    command: "ls".into(),
                    cwd: "/repo".into(),
                    tty: false,
                    state: ProcessStateView::Exited { code: Some(0) },
                    duration_ms: Some(1_200),
                    output_preview: Vec::new(),
                    truncated: false,
                    dropped_bytes: 0,
                    output_tail: String::new(),
                    started_at_ms: Some(0),
                    ended_at_ms: Some(1_200),
                },
                "exec_command",
            ),
            cmd_step(
                1,
                "c_long_done",
                ToolStatus::Completed,
                command(ProcessStateView::Exited { code: Some(0) }, Some(5_000)),
                "exec_command",
            ),
            cmd_step(
                2,
                "c_bg_running",
                ToolStatus::Completed,
                command(ProcessStateView::Running, None),
                "exec_command",
            ),
        ],
    ));
    assert_eq!(
        reloaded.scan_summary_group_in(0, &reloaded.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 3,
            anchor_step: 0,
            anchor_call_id: "c_short".into(),
            expanded: false,
        })
    );
    assert_eq!(
        reloaded.scan_summary_group_in(0, &reloaded.messages[0], 1),
        Some(SummaryGroupSpan {
            start: 1,
            end: 3,
            anchor_step: 1,
            anchor_call_id: "c_long_done".into(),
            expanded: false,
        })
    );
    assert_eq!(
        reloaded.scan_summary_group_in(0, &reloaded.messages[0], 2),
        Some(SummaryGroupSpan {
            start: 2,
            end: 3,
            anchor_step: 2,
            anchor_call_id: "c_bg_running".into(),
            expanded: false,
        })
    );

    // 5. Daemon 模式 / detail=None 的前台 exec_command：仍在摘要组内。
    let mut daemon_chat = LxChat::default();
    daemon_chat.messages.push(assistant_message(
        "m_daemon",
        4,
        vec![
            tool_step(0, "c_r", "read"),
            AssistantStepView::Tool {
                position: 1,
                call: ToolCallView {
                    call_id: "c_daemon_fg".into(),
                    name: "exec_command".into(),
                    position: 1,
                    arguments_json: r#"{"cmd":"sleep 8"}"#.into(),
                    status: ToolStatus::Running,
                    summary: None,
                    error: None,
                    result_json: None,
                    detail: None,
                    model_output: None,
                },
            },
        ],
    ));
    assert_eq!(
        daemon_chat.scan_summary_group_in(0, &daemon_chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 2,
            anchor_step: 0,
            anchor_call_id: "c_r".into(),
            expanded: false,
        })
    );
}

#[test]
fn toggle_summary_group_write_clears_inner_thinking_toggled_on_collapse() {
    let mut chat = LxChat::default();
    chat.messages.push(assistant_message(
        "m_write",
        0,
        vec![
            tool_step(0, "w1", "edit"),
            tool_step(1, "w2", "write"),
            thought_step(2),
            tool_step(3, "w3", "edit"),
        ],
    ));
    assert!(chat.toggle_summary_group("m_write", "w1"));
    assert!(chat.summary_is_expanded("m_write", "w1"));
    chat.thinking_toggled.push((0, 2, true));
    assert!(
        chat.thinking_toggled
            .iter()
            .any(|(m, s, _)| *m == 0 && *s == 2)
    );

    // 收起写工具大折叠组时必须清除组内后续思考块的手动展开记录。
    assert!(chat.toggle_summary_group("m_write", "w1"));
    assert!(!chat.summary_is_expanded("m_write", "w1"));
    assert!(
        !chat
            .thinking_toggled
            .iter()
            .any(|(m, s, _)| *m == 0 && *s == 2),
        "collapse must clear thinking_toggled inside write summary group"
    );
}

#[test]
fn scan_summary_group_absorbs_short_commentary_and_protects_key_findings() {
    let mut chat = LxChat::new();
    // 1. 首句方向说明保持独立；夹在可折叠工具之间的短独白并入同一摘要组；末尾简短最终回复保持独立。
    chat.messages.push(assistant_message(
        "m_short",
        0,
        vec![
            text_step(0, "先读取目标文件确认入口。"),
            tool_step(1, "c1", "read"),
            text_step(2, "继续搜索调用方。"),
            tool_step(3, "c2", "search"),
            text_step(4, "Done."),
        ],
    ));
    assert_eq!(chat.scan_summary_group_in(0, &chat.messages[0], 0), None);
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 1),
        Some(SummaryGroupSpan {
            start: 1,
            end: 4,
            anchor_step: 1,
            anchor_call_id: "c1".into(),
            expanded: false,
        })
    );
    assert_eq!(chat.scan_summary_group_in(0, &chat.messages[0], 4), None);

    // 2. 紧邻非折叠工具（ask / edit）前的短正文（即使中间夹着思考）绝不被前一组误吸。
    chat.messages.push(assistant_message(
        "m_before_non_collapsible",
        1,
        vec![
            tool_step(0, "c_r1", "read"),
            text_step(1, "先确认边界再继续。"),
            thought_step(2),
            tool_step(3, "c_ask", "ask"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(1, &chat.messages[1], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "c_r1".into(),
            expanded: false,
        })
    );
    assert_eq!(chat.scan_summary_group_in(1, &chat.messages[1], 1), None);

    // 3. 多行/结构化关键发现在两次可折叠工具之间截断摘要组，保持独立可见。
    chat.messages.push(assistant_message(
        "m_key_finding",
        2,
        vec![
            tool_step(0, "c_r2", "read"),
            text_step(
                1,
                "已核实关键现状：\n- 大折叠被中间正文切碎\n- 需保留关键发现",
            ),
            tool_step(2, "c_s2", "search"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(2, &chat.messages[2], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "c_r2".into(),
            expanded: false,
        })
    );
    assert_eq!(chat.scan_summary_group_in(2, &chat.messages[2], 1), None);
    assert_eq!(
        chat.scan_summary_group_in(2, &chat.messages[2], 2),
        Some(SummaryGroupSpan {
            start: 2,
            end: 3,
            anchor_step: 2,
            anchor_call_id: "c_s2".into(),
            expanded: false,
        })
    );

    // 4. 流式输出中的末尾短正文不被吸收。
    let mut streaming_msg = assistant_message(
        "m_streaming",
        3,
        vec![tool_step(0, "c_r3", "read"), text_step(1, "正在整理结果")],
    );
    streaming_msg.status = "streaming".into();
    chat.messages.push(streaming_msg);
    assert_eq!(
        chat.scan_summary_group_in(3, &chat.messages[3], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "c_r3".into(),
            expanded: false,
        })
    );
    assert!(!is_absorbable_commentary_step(&chat.messages[3], 1));

    // 5. 结构化短块（缩进代码块、2 行表格、无空格引用、水平线、2 行框图）绝不误吸。
    for structured in [
        "Checking:\n\n    let x = 1;",
        "| A | B |\n| 1 | 2 |",
        "| Key | Val |\n|:---|---:|",
        ">Critical finding",
        "---",
        "┌───┐\n└───┘",
    ] {
        let msg = assistant_message(
            "m_structured",
            4,
            vec![
                tool_step(0, "c_s1", "read"),
                text_step(1, structured),
                tool_step(2, "c_s2", "search"),
            ],
        );
        assert!(
            !is_absorbable_commentary_step(&msg, 1),
            "结构化 Markdown 不应被误判为短独白: {structured:?}"
        );
    }
}

#[test]
fn toggle_summary_group_cleans_slots_and_thinking_across_short_commentary() {
    use crate::app::state::CardSection;

    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m_toggle",
        0,
        vec![
            thought_step(0),
            tool_step(1, "c1", "read"),
            text_step(2, "再查调用链。"),
            thought_step(3),
            tool_step(4, "c2", "search"),
        ],
    ));
    chat.toggle_reasoning(0, 0);
    chat.toggle_reasoning(0, 3);
    chat.detail_expanded.push((
        "m_toggle".into(),
        summary_slot("c2"),
        CardSection::Body,
        true,
    ));

    // 展开 c1：跨短独白清理右侧孤儿 summary:c2 槽位。
    assert!(chat.toggle_summary_group("m_toggle", "c1"));
    assert!(chat.summary_is_expanded("m_toggle", "c1"));
    assert!(!chat.summary_is_expanded("m_toggle", "c2"));

    // 收起 c1：跨短独白清理前导 step 0 与中间 step 3 的手动思考展开记录。
    assert!(chat.toggle_summary_group("m_toggle", "c1"));
    assert!(!chat.summary_is_expanded("m_toggle", "c1"));
    assert!(!chat.reasoning_expanded(0, 0));
    assert!(!chat.reasoning_expanded(0, 3));
}

#[test]
fn toggle_summary_group_cleanup_bounds_match_scan_across_hooks_and_anomalies() {
    use crate::app::state::CardSection;
    use crate::chat::hooks::HookRunStatus::{Blocked, Completed};
    use crate::config::hooks::HookEventName::{PreToolUse, SessionStart};

    let mut chat = LxChat::new();
    chat.messages.push(assistant_message(
        "m1",
        0,
        vec![
            thought_step(0),
            hook_step(1, "h_lead", SessionStart, Completed, true, None),
            tool_step(2, "c_anchor", "read"),
            thought_step(3),
            tool_step(4, "c_inner", "search"),
            // 异常工具阻断向右吸收
            tool_step(5, "c_blocked", "exec_command"),
            hook_step(6, "h_blk", PreToolUse, Blocked, true, Some("c_blocked")),
            thought_step(7),
            tool_step(8, "c_after", "read"),
        ],
    ));

    // 预先标记组内外思维展开态与残留 summary 槽位
    assert!(chat.toggle_summary_group("m1", "c_inner"));
    assert!(chat.toggle_summary_group("m1", "c_after"));
    chat.toggle_reasoning(0, 0);
    chat.toggle_reasoning(0, 3);
    chat.toggle_reasoning(0, 7);
    assert!(chat.toggle_section("m1", "c_inner", CardSection::Output));

    // 展开 c_anchor：吸收 [0..5)，清理组内 stale `summary:c_inner`，绝不触碰阻断后的 `summary:c_after`
    assert!(chat.toggle_summary_group("m1", "c_anchor"));
    assert!(chat.summary_is_expanded("m1", "c_anchor"));
    assert!(!chat.summary_is_expanded("m1", "c_inner"));
    assert!(chat.summary_is_expanded("m1", "c_after"));
    assert!(chat.section_is_expanded("m1", "c_inner", CardSection::Output));

    // 收起 c_anchor：清理 [0..5) 内 thinking 0 与 3，保留阻断边界之外的 thinking 7 与 summary:c_after
    assert!(chat.toggle_summary_group("m1", "c_anchor"));
    assert!(!chat.summary_is_expanded("m1", "c_anchor"));
    assert!(!chat.reasoning_expanded(0, 0));
    assert!(!chat.reasoning_expanded(0, 3));
    assert!(chat.reasoning_expanded(0, 7));
    assert!(chat.summary_is_expanded("m1", "c_after"));
}

#[test]
fn unified_summary_group_merges_writes_and_activity_with_single_tool_threshold() {
    use crate::chat::hooks::HookRunStatus::Blocked;
    use crate::config::hooks::HookEventName::PreToolUse;

    let mut chat = LxChat::new();

    // 1. 单个写工具独立归入统一大折叠（1+ 门槛）
    chat.messages.push(assistant_message(
        "m_single_edit",
        0,
        vec![tool_step(0, "e1", "edit")],
    ));
    assert_eq!(
        chat.scan_summary_group_in(0, &chat.messages[0], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "e1".into(),
            expanded: false,
        })
    );
    assert!(chat.has_summary_anchor("m_single_edit", "e1"));

    // 2. 读/写/命令/写 连续混排合并为同一个大折叠
    chat.messages.push(assistant_message(
        "m_mixed",
        1,
        vec![
            thought_step(0),
            tool_step(1, "r1", "read"),
            tool_step(2, "e1", "edit"),
            tool_step(3, "cmd1", "exec_command"),
            tool_step(4, "w1", "write"),
            tool_step(5, "p1", "apply_patch"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(1, &chat.messages[1], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 6,
            anchor_step: 1,
            anchor_call_id: "r1".into(),
            expanded: false,
        })
    );
    assert!(chat.tool_hidden_by_collapsed_summary("m_mixed", "e1"));
    assert!(chat.tool_hidden_by_collapsed_summary("m_mixed", "w1"));

    // 3. 带异常工具 Hook 的写工具仍独立暴露并阻断合并
    chat.messages.push(assistant_message(
        "m_anomalous_edit",
        2,
        vec![
            tool_step(0, "r1", "read"),
            tool_step(1, "e_bad", "edit"),
            hook_step(2, "h_bad", PreToolUse, Blocked, true, Some("e_bad")),
            tool_step(3, "w1", "write"),
        ],
    ));
    assert_eq!(
        chat.scan_summary_group_in(2, &chat.messages[2], 0),
        Some(SummaryGroupSpan {
            start: 0,
            end: 1,
            anchor_step: 0,
            anchor_call_id: "r1".into(),
            expanded: false,
        })
    );
    assert_eq!(chat.scan_summary_group_in(2, &chat.messages[2], 1), None);
    assert_eq!(
        chat.scan_summary_group_in(2, &chat.messages[2], 3),
        Some(SummaryGroupSpan {
            start: 3,
            end: 4,
            anchor_step: 3,
            anchor_call_id: "w1".into(),
            expanded: false,
        })
    );
}
