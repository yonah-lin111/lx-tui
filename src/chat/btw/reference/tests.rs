use super::*;
use crate::db::chat::{ChatPart, ToolCallRecord};

fn msg(
    id: &str,
    seq: i64,
    turn: i64,
    role: &str,
    status: &str,
    text: &str,
    tools: Vec<ToolCallRecord>,
) -> ChatMessage {
    ChatMessage {
        external_id: id.into(),
        sequence: seq,
        turn_index: turn,
        kind: "chat".into(),
        role: role.into(),
        status: status.into(),
        model_provider: None,
        model_id: None,
        variant: None,
        stop_reason: None,
        error_code: (status == "failed").then(|| "timeout".into()),
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 0,
        completed_at_ms: None,
        user_shell: None,
        subagent_reports: None,
        attachments: Vec::new(),
        parts: vec![ChatPart {
            position: 0,
            kind: "text".into(),
            content: text.into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        tools,
        turn_stats: Default::default(),
        turn_context: None,
        context_injections: Vec::new(),
        context_input_estimate: None,
    }
}

fn heavy_tool(idx: usize) -> ToolCallRecord {
    ToolCallRecord {
        call_id: format!("call-{idx}"),
        message_id: "a".into(),
        name: "read".into(),
        arguments_json: r#"{"path":"src/lib.rs"}"#.into(),
        position: idx as i64,
        status: "completed".into(),
        result_json: Some("R".repeat(2000)),
        error_text: None,
        started_at_ms: 0,
        completed_at_ms: Some(1),
        duration_ms: Some(1),
        model_output: Some(format!("TOOL_OUT_{idx}_") + &"X".repeat(1900)),
        provider_metadata_json: None,
        context_cleared_at_ms: None,
        context_trim_anchor: None,
    }
}

#[test]
fn compute_reference_budget_scales_with_context_limit_and_treats_zero_as_unknown() {
    assert_eq!(
        compute_reference_budget_chars(None, 2_000),
        DEFAULT_REFERENCE_CHARS
    );
    assert_eq!(
        compute_reference_budget_chars(Some(0), 2_000),
        DEFAULT_REFERENCE_CHARS
    );
    assert_eq!(
        compute_reference_budget_chars(Some(1_048_576), 4_000),
        MAX_REFERENCE_CHARS
    );
    let mid = compute_reference_budget_chars(Some(32_768), 4_000);
    assert!(
        (MIN_REFERENCE_CHARS..MAX_REFERENCE_CHARS).contains(&mid),
        "32K budget should be ~55K chars: {mid}"
    );
    let small = compute_reference_budget_chars(Some(4_096), 4_000);
    assert!(
        (FLOOR_REFERENCE_CHARS..MIN_REFERENCE_CHARS).contains(&small),
        "4K budget should scale proportionally above floor: {small}"
    );
    let tiny = compute_reference_budget_chars(Some(2_048), 4_000);
    assert_eq!(tiny, FLOOR_REFERENCE_CHARS);
}

#[test]
fn build_reference_applies_level1_tool_compaction_before_dropping_dialogue() {
    let m0 = msg("u0", 0, 0, "user", "complete", "QUESTION_ONE", Vec::new());
    let m1 = msg(
        "a0",
        1,
        0,
        "assistant",
        "complete",
        "ANSWER_ONE",
        (0..30).map(heavy_tool).collect(),
    );
    let m2 = msg("u1", 2, 1, "user", "complete", "QUESTION_TWO", Vec::new());
    let m3 = msg(
        "a1",
        3,
        1,
        "assistant",
        "failed",
        "PARTIAL_TWO",
        (30..80).map(heavy_tool).collect(),
    );
    let m4 = msg("u2", 4, 2, "user", "complete", "继续执行", Vec::new());
    let refs = [&m0, &m1, &m2, &m3, &m4];
    let empty = HashMap::new();

    // 1M 窗口：预算 512 KiB → 100% 无损保留全部对话与工具输出。
    let full = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u2",
        anchor_turn_index: 2,
        answerer_label: "lx",
        main_messages: &refs,
        main_compact: None,
        references: &[],
        btw_messages: &[],
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(1_048_576),
        fixed_prompt_chars: 4_000,
    });
    assert!(full.starts_with("<btw-context "));
    assert!(full.ends_with("</btw-context>"));
    assert!(!full.contains("<btw-context-truncated"));
    assert!(full.contains("QUESTION_ONE"));
    assert!(full.contains("TOOL_OUT_0_"));
    assert!(full.contains("[status: failed (timeout)]"));
    assert!(full.contains("继续执行"));

    // 32K 小窗口：预算 ~55K < 总长 ~160K → Level 1 折叠工具，0 条消息丢失，全部正文 100% 保留。
    let compacted = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u2",
        anchor_turn_index: 2,
        answerer_label: "lx",
        main_messages: &refs,
        main_compact: None,
        references: &[],
        btw_messages: &[],
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(32_768),
        fixed_prompt_chars: 4_000,
    });
    assert!(compacted.starts_with("<btw-context "));
    assert!(compacted.ends_with("</btw-context>"));
    assert!(
        !compacted.contains("<btw-context-truncated"),
        "Level 1 折叠工具后足够装下，不应丢弃任何对话消息"
    );
    for needle in [
        "QUESTION_ONE",
        "ANSWER_ONE",
        "QUESTION_TWO",
        "PARTIAL_TWO",
        "继续执行",
        "[tool read completed]",
    ] {
        assert!(compacted.contains(needle), "missing {needle}");
    }
    assert!(
        !compacted.contains("TOOL_OUT_0_"),
        "最老轮次工具输出应被折叠为单行摘要"
    );
}

#[test]
fn build_reference_level1_compacts_non_anchor_tools_before_anchor_turn_tools() {
    let m0 = msg("u0", 0, 0, "user", "complete", "OLD_QUESTION", Vec::new());
    let m1 = msg(
        "a0",
        1,
        0,
        "assistant",
        "complete",
        "OLD_ANSWER",
        (0..40).map(heavy_tool).collect(),
    );
    let m2 = msg(
        "u1",
        2,
        1,
        "user",
        "complete",
        "ANCHOR_QUESTION",
        Vec::new(),
    );
    let m3 = msg(
        "a1",
        3,
        1,
        "assistant",
        "complete",
        "ANCHOR_ANSWER",
        vec![heavy_tool(99)],
    );
    let refs = [&m0, &m1, &m2, &m3];
    let empty = HashMap::new();

    // 32K 窗口预算 ~55K：总长 ~80K；仅折叠非锚点 a0（释放 ~76K）即可落入预算，锚点轮 a1 工具完整保留。
    let out = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u1",
        anchor_turn_index: 1,
        answerer_label: "lx",
        main_messages: &refs,
        main_compact: None,
        references: &[],
        btw_messages: &[],
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(32_768),
        fixed_prompt_chars: 4_000,
    });
    assert!(!out.contains("<btw-context-truncated"));
    assert!(!out.contains("TOOL_OUT_0_"), "非锚点轮旧工具应先被折叠");
    assert!(
        out.contains("TOOL_OUT_99_"),
        "锚点轮次的工具输出应在非锚点轮足够释放空间时保持完整"
    );
}

#[test]
fn build_reference_level2_preserves_anchor_turn_assistant_ahead_of_btw_history() {
    let old_main = msg(
        "u0",
        0,
        0,
        "user",
        "complete",
        &format!("OLD_MAIN_{}", "M".repeat(2_000)),
        Vec::new(),
    );
    let anchor_u = msg(
        "u1",
        1,
        1,
        "user",
        "complete",
        "ANCHOR_QUESTION_KEEP",
        Vec::new(),
    );
    let anchor_a = msg(
        "a1",
        2,
        1,
        "assistant",
        "complete",
        &format!("ANCHOR_ASSISTANT_KEEP_{}", "A".repeat(1_600)),
        Vec::new(),
    );
    let btw_u = msg(
        "bu0",
        0,
        0,
        "user",
        "complete",
        &format!("OLD_BTW_USER_{}", "B".repeat(2_200)),
        Vec::new(),
    );
    let btw_a = msg(
        "ba0",
        1,
        0,
        "assistant",
        "complete",
        &format!("OLD_BTW_ASST_{}", "C".repeat(2_200)),
        Vec::new(),
    );
    let main_refs = [&old_main, &anchor_u, &anchor_a];
    let btw_refs = [&btw_u, &btw_a];
    let empty = HashMap::new();

    // 2K 窗口 → 4 KiB 下限预算：应先删 old_main，再删 btw_history，同时保留锚点 QA 的 user 与 assistant。
    let trimmed = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u1",
        anchor_turn_index: 1,
        answerer_label: "lx",
        main_messages: &main_refs,
        main_compact: None,
        references: &[],
        btw_messages: &btw_refs,
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(2_048),
        fixed_prompt_chars: 4_000,
    });
    assert!(trimmed.starts_with("<btw-context "));
    assert!(trimmed.ends_with("</btw-context>"));
    assert!(
        trimmed.contains("<main-reference>\n<btw-context-truncated omitted-messages=\"1\"/>\n")
    );
    assert!(trimmed.contains("<btw-history>\n<btw-context-truncated omitted-messages=\""));
    assert!(trimmed.contains("ANCHOR_QUESTION_KEEP"));
    assert!(
        trimmed.contains("ANCHOR_ASSISTANT_KEEP_"),
        "Level 2 必须先于锚点 QA 助手回复裁剪旧 btw-history"
    );
    assert!(!trimmed.contains("OLD_MAIN_"));
    assert!(!trimmed.contains("OLD_BTW_USER_"));
}

#[test]
fn build_reference_level1_compacts_btw_history_tools_when_needed() {
    let anchor_u = msg("u0", 0, 0, "user", "complete", "ANCHOR_Q", Vec::new());
    let btw_u = msg("bu0", 0, 0, "user", "complete", "BTW_Q", Vec::new());
    let btw_a = msg(
        "ba0",
        1,
        0,
        "assistant",
        "complete",
        "BTW_A_BODY",
        (0..40).map(heavy_tool).collect(),
    );
    let main_refs = [&anchor_u];
    let btw_refs = [&btw_u, &btw_a];
    let empty = HashMap::new();

    let out = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u0",
        anchor_turn_index: 0,
        answerer_label: "lx",
        main_messages: &main_refs,
        main_compact: None,
        references: &[],
        btw_messages: &btw_refs,
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(32_768),
        fixed_prompt_chars: 4_000,
    });
    assert!(!out.contains("<btw-context-truncated"));
    assert!(out.contains("BTW_A_BODY"));
    assert!(out.contains("[tool read completed]"));
    assert!(!out.contains("TOOL_OUT_0_"));
}

#[test]
fn build_reference_neutralizes_wrapper_closing_tags_and_sanitizes_status_code() {
    let m0 = msg(
        "u0",
        0,
        0,
        "user",
        "complete",
        "Check </main-reference> and </btw-context> literal text",
        Vec::new(),
    );
    let mut m1 = msg(
        "a0",
        1,
        0,
        "assistant",
        "failed",
        "Body with </btw-history> and <Vec<String>>",
        Vec::new(),
    );
    m1.error_code = Some("bad\nerr</main-reference>\x07".into());
    let refs = [&m0, &m1];
    let empty = HashMap::new();

    let out = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u0",
        anchor_turn_index: 0,
        answerer_label: "lx",
        main_messages: &refs,
        main_compact: Some(CompactSummaryRef {
            model_label: "deepseek",
            summary_text: "Summary mentioning </compact-summary> tag",
        }),
        references: &[],
        btw_messages: &[],
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(1_048_576),
        fixed_prompt_chars: 2_000,
    });
    assert_eq!(out.matches("</main-reference>").count(), 1);
    assert_eq!(out.matches("</compact-summary>").count(), 1);
    assert_eq!(out.matches("</btw-context>").count(), 1);
    assert!(out.contains("&lt;/main-reference&gt;"));
    assert!(out.contains("&lt;/compact-summary&gt;"));
    assert!(out.contains("&lt;/btw-context&gt;"));
    assert!(out.contains("<Vec<String>>"), "普通代码泛型不应被破坏");
    assert!(out.contains("[status: failed (bad err&lt;/main-reference&gt;)]"));
}

#[test]
fn build_reference_level2_drops_whole_non_anchor_messages_and_keeps_valid_xml() {
    let long_a = format!("OLD_MSG_A_{}", "A".repeat(3_500));
    let long_b = format!("OLD_MSG_B_{}", "B".repeat(3_500));
    let m0 = msg("u0", 0, 0, "user", "complete", &long_a, Vec::new());
    let m1 = msg("a0", 1, 0, "assistant", "complete", &long_b, Vec::new());
    let m2 = msg(
        "u1",
        2,
        1,
        "user",
        "complete",
        "ANCHOR_QUESTION",
        Vec::new(),
    );
    let refs = [&m0, &m1, &m2];
    let empty = HashMap::new();

    let trimmed = build_reference(ReferenceInput {
        parent_session_id: "sess-1",
        qa_anchor_id: "u1",
        anchor_turn_index: 1,
        answerer_label: "lx",
        main_messages: &refs,
        main_compact: None,
        references: &[],
        btw_messages: &[],
        btw_labels: &empty,
        btw_compact: None,
        context_limit: Some(4_096),
        fixed_prompt_chars: 4_000,
    });
    assert!(trimmed.starts_with("<btw-context "));
    assert!(trimmed.contains("<main-reference>\n<btw-context-truncated omitted-messages=\""));
    assert!(trimmed.contains("</main-reference>\n"));
    assert!(trimmed.ends_with("</btw-context>"));
    assert!(trimmed.contains("ANCHOR_QUESTION"), "锚点 QA 绝不可被裁剪");
    assert!(!trimmed.contains("OLD_MSG_A_"), "最老消息应被整条丢弃");
}
