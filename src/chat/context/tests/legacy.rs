//! 旧纯文本会话等价性与完整轮次筛选（与工具化之前的行为逐字节一致）。

use super::*;

/// 旧纯文本会话（无 tools）装配结果与旧行为逐字节等价：turns 与 items 都断言。
#[test]
fn plain_text_history_matches_legacy_output_byte_for_byte() {
    let history = two_complete_turns();
    let assembly = assemble_unbounded(&history, "第三问");
    // turns：user/assistant 交替 + 末尾当前 user 消息，text 原样、metadata 恒 None。
    let turns: Vec<(&str, &str)> = assembly
        .request
        .turns
        .iter()
        .map(|turn| (turn.role.as_str(), turn.text.as_str()))
        .collect();
    assert_eq!(
        turns,
        vec![
            ("user", "第一问"),
            ("assistant", "第一答"),
            ("user", "第二问"),
            ("assistant", "第二答"),
            ("user", "第三问"),
        ]
    );
    assert!(
        assembly
            .request
            .turns
            .iter()
            .all(|turn| turn.reasoning_metadata.is_none()),
        "旧路径不回传思考元数据"
    );
    // items：与 turns 逐项对应（无工具时结构视图退化为纯文本序列）。
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第一问".into()),
            ItemView::Assistant("第一答".into()),
            ItemView::User("第二问".into()),
            ItemView::Assistant("第二答".into()),
            ItemView::User("第三问".into()),
        ]
    );
    assert_eq!(assembly.omitted_turns, 0);
    assert!(!assembly.draft_exceeds);
}

/// 失败轮次（`failed`）保留 user、已有 assistant 正文并追加 `<turn_failed>` 标记。
#[test]
fn failed_turn_is_replayed_with_turn_failed_marker() {
    let mut history = two_complete_turns();
    history[3].status = "failed".into();
    history[3].error_code = Some("timeout".into());
    let expected_marker = crate::chat::agent::format_turn_failed_marker(Some("timeout"));
    let assembly = assemble_unbounded(&history, "重试");
    let texts: Vec<&str> = assembly
        .request
        .turns
        .iter()
        .map(|turn| turn.text.as_str())
        .collect();
    assert_eq!(
        texts,
        vec![
            "第一问",
            "第一答",
            "第二问",
            &format!("第二答\n{expected_marker}"),
            "重试",
        ]
    );
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第一问".into()),
            ItemView::Assistant("第一答".into()),
            ItemView::User("第二问".into()),
            ItemView::Assistant("第二答".into()),
            ItemView::User(expected_marker),
            ItemView::User("重试".into()),
        ],
        "失败轮次保留正文并在末尾注入 <turn_failed>"
    );
}

/// assistant 中断（正文已部分落库）保留 user 与部分正文，并在末尾追加 `<turn_aborted>`。
#[test]
fn interrupted_assistant_turn_is_replayed_with_turn_aborted_marker() {
    let mut history = two_complete_turns();
    history[3].status = "interrupted".into();
    let marker = crate::chat::agent::SUBAGENT_TURN_ABORTED_MARKER.to_string();
    let assembly = assemble_unbounded(&history, "继续");
    assert_eq!(assembly.request.turns.len(), 5, "两轮历史 + 当前草稿");
    assert_eq!(assembly.request.turns[3].text, format!("第二答\n{marker}"));
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第一问".into()),
            ItemView::Assistant("第一答".into()),
            ItemView::User("第二问".into()),
            ItemView::Assistant("第二答".into()),
            ItemView::User(marker),
            ItemView::User("继续".into()),
        ]
    );
}

/// 零产出失败/中断轮次仍保留 user 消息与英文状态标记，不发送空 `AssistantText("")`，
/// 且能被四类 transport 合法编码。
#[test]
fn zero_output_failed_and_interrupted_turns_keep_user_without_empty_assistant_bubble() {
    let mut failed_assistant = message("a0", 1, 0, "assistant", "failed", "");
    failed_assistant.parts.clear();
    failed_assistant.error_code = Some("http 503".into());
    let mut interrupted_assistant = message("a1", 3, 1, "assistant", "interrupted", "");
    interrupted_assistant.parts.clear();
    let history = vec![
        message("u0", 0, 0, "user", "complete", "决策 A"),
        failed_assistant,
        message("u1", 2, 1, "user", "complete", "决策 B"),
        interrupted_assistant,
    ];
    let assembly = assemble_unbounded(&history, "继续执行");
    let failed_marker = crate::chat::agent::format_turn_failed_marker(Some("http 503"));
    let aborted_marker = crate::chat::agent::SUBAGENT_TURN_ABORTED_MARKER.to_string();
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("决策 A".into()),
            ItemView::User(failed_marker.clone()),
            ItemView::User("决策 B".into()),
            ItemView::User(aborted_marker.clone()),
            ItemView::User("继续执行".into()),
        ],
        "零产出失败/中断轮次不得产生空 AssistantText(\"\")"
    );
    assert_eq!(assembly.request.turns[1].text, failed_marker);
    assert_eq!(assembly.request.turns[3].text, aborted_marker);

    for transport in ["openai", "openai-responses", "anthropic", "google"] {
        let built = crate::chat::transport::build_request(
            transport,
            "https://example.invalid/v1",
            Some("test-key"),
            &assembly.request,
        );
        assert!(
            built.is_ok(),
            "transport {transport} must encode zero-output failed/interrupted turns: {built:?}"
        );
    }
}

/// 仍在流式生成中的轮次（`streaming`）必须严格排除，绝不重复进入请求。
#[test]
fn streaming_turn_is_still_excluded_from_replay() {
    let mut history = two_complete_turns();
    history[3].status = "streaming".into();
    let assembly = assemble_unbounded(&history, "继续");
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第一问".into()),
            ItemView::Assistant("第一答".into()),
            ItemView::User("继续".into()),
        ]
    );
}

/// `shrink_once` 必须将失败轮次及其 `<turn_failed>` 标记作为同一原子组整体移除。
#[test]
fn shrink_once_drops_failed_turn_and_its_status_marker_atomically() {
    let mut history = two_complete_turns();
    history[1].status = "failed".into();
    history[1].error_code = Some("timeout".into());
    let assembly = assemble_unbounded(&history, "第三问");
    let shrunk = shrink_once(&assembly).expect("can shrink oldest failed turn");
    assert_eq!(
        item_views(&shrunk.items),
        vec![
            ItemView::User("第二问".into()),
            ItemView::Assistant("第二答".into()),
            ItemView::User("第三问".into()),
        ],
        "淘汰最老失败轮后不得遗留孤立的 <turn_failed> 标记"
    );
    let turns: Vec<&str> = shrunk.turns.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(turns, vec!["第二问", "第二答", "第三问"]);
}

/// 无上限时不裁剪（按完整历史发送）。
#[test]
fn no_limit_sends_full_history() {
    let history = two_complete_turns();
    let assembly = assemble_unbounded(&history, "q");
    assert_eq!(assembly.omitted_turns, 0);
    assert_eq!(assembly.request.turns.len(), 5);
    assert_eq!(assembly.request.items.len(), 5);
}

/// 单条当前消息超限只标记报错，绝不截断用户输入。
#[test]
fn oversized_draft_is_flagged_not_truncated() {
    let history = two_complete_turns();
    let draft = "超长".repeat(10_000);
    let assembly = assemble_with_limit(&history, &draft, 100, 50);
    assert!(assembly.draft_exceeds, "单条消息超限只报错");
    assert!(assembly.request.turns.iter().any(|turn| turn.text == draft));
    assert!(
        assembly
            .request
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::UserText(text) if text == &draft))
    );
}

/// 空历史只有当前草稿（两条视图一致）。
#[test]
fn empty_history_only_has_current_draft() {
    let assembly = assemble_unbounded(&[], "第一条");
    assert_eq!(assembly.request.turns.len(), 1);
    assert_eq!(assembly.request.turns[0].role, "user");
    assert_eq!(assembly.request.turns[0].text, "第一条");
    assert_eq!(
        item_views(&assembly.request.items),
        vec![ItemView::User("第一条".into())]
    );
}

/// 同一轮内的多个 text part 依序拼接成一条 assistant 正文（旧口径：单段拼接）。
#[test]
fn consecutive_text_parts_merge_into_one_assistant_text() {
    let mut assistant = message("a0", 1, 0, "assistant", "complete", "");
    assistant.parts = vec![part(0, "text", "前半"), part(1, "text", "后半")];
    let history = vec![message("u0", 0, 0, "user", "complete", "第一问"), assistant];
    let assembly = assemble_unbounded(&history, "下一问");
    assert_eq!(assembly.request.turns[1].text, "前半后半");
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第一问".into()),
            ItemView::Assistant("前半后半".into()),
            ItemView::User("下一问".into()),
        ],
        "相邻正文合并为一条 AssistantText"
    );
}

/// reasoning part 不回放：跨 provider 不注入旧思考原文与签名。
#[test]
fn reasoning_parts_and_metadata_are_not_replayed() {
    let mut history = two_complete_turns();
    history[1].parts[0].provider_metadata_json = Some(r#"{"signature":"sig"}"#.into());
    history[1].parts.insert(0, {
        let mut thought = part(0, "reasoning", "内部思考");
        thought.provider_metadata_json = Some(r#"{"signature":"sig"}"#.into());
        thought.completed_at_ms = Some(1);
        thought
    });
    // 正文 part 的 position 需要让位给新插入的 reasoning（保持唯一编号空间）。
    history[1].parts[1].position = 1;
    let assembly = assemble_unbounded(&history, "第三问");
    for turn in &assembly.request.turns {
        assert_eq!(
            turn.reasoning_metadata, None,
            "专有 thinking 元数据不跨 provider 传输"
        );
        assert_ne!(turn.text, "内部思考");
    }
    let assistant_texts: Vec<&str> = assembly
        .request
        .turns
        .iter()
        .filter(|turn| turn.role == "assistant")
        .map(|turn| turn.text.as_str())
        .collect();
    assert_eq!(assistant_texts, vec!["第一答", "第二答"]);
    assert!(
        !assembly.request.items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantText(text) if text == "内部思考"
        )),
        "reasoning 不进入结构化历史"
    );
}

/// 缺 assistant 的轮次（用户消息后直接下一轮）不参与回放，也不与前轮错配。
#[test]
fn turn_without_assistant_is_skipped() {
    let history = vec![
        message("u0", 0, 0, "user", "complete", "孤立提问"),
        message("u1", 1, 1, "user", "complete", "第二问"),
        message("a1", 2, 1, "assistant", "complete", "第二答"),
    ];
    let assembly = assemble_unbounded(&history, "第三问");
    assert_eq!(
        item_views(&assembly.request.items),
        vec![
            ItemView::User("第二问".into()),
            ItemView::Assistant("第二答".into()),
            ItemView::User("第三问".into()),
        ]
    );
}

/// 失败/中断前仅流式输出空白字符的助手消息须剥离，避免向 Anthropic 发送空白 assistant text block。
#[test]
fn whitespace_only_failed_assistant_text_is_stripped() {
    let mut failed = message("a0", 1, 0, "assistant", "failed", " \n\t  ");
    failed.error_code = Some("timeout".into());
    let history = vec![message("u0", 0, 0, "user", "complete", "第一问"), failed];
    let assembly = assemble_unbounded(&history, "继续");
    assert!(
        !assembly
            .request
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(_))),
        "纯空白失败回复不得保留 AssistantText: {:?}",
        assembly.request.items
    );
    assert!(
        assembly.request.items.iter().any(|item| matches!(
            item,
            ModelItem::UserText(text) if text.contains("<turn_failed reason=\"timeout\">")
        )),
        "必须保留失败标记"
    );
}
