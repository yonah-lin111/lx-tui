//! W1a / W1b 回归测试：历史工具 `context_cleared_at_ms` 回填与跨轮空闲时钟（`completed_at_ms`）。

use crate::app::state::ChatMessageView;
use crate::chat::agent_loop::micro_compact;
use crate::chat::context::{AssemblyInput, assemble};
use crate::db::chat::{ChatMessage, ChatPart, ModelSnapshot, ToolCallRecord};
use crate::event::chat::stream_start::{
    backfill_db_history_metadata, resolve_previous_turn_finished_at_ms,
};

fn db_msg(id: &str, seq: i64, turn: i64, role: &str, status: &str) -> ChatMessage {
    ChatMessage {
        external_id: id.into(),
        sequence: seq,
        turn_index: turn,
        kind: "chat".into(),
        role: role.into(),
        status: status.into(),
        model_provider: Some("google".into()),
        model_id: Some("gemini-4-neon".into()),
        variant: None,
        stop_reason: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        created_at_ms: 1_000,
        completed_at_ms: Some(2_000),
        user_shell: None,
        subagent_reports: None,
        attachments: Vec::new(),
        parts: vec![ChatPart {
            position: 0,
            kind: "text".into(),
            content: "ok".into(),
            provider_metadata_json: None,
            started_at_ms: None,
            ended_at_ms: None,
            completed_at_ms: None,
        }],
        tools: Vec::new(),
        turn_stats: Default::default(),
        turn_context: None,
        context_injections: Vec::new(),
        context_input_estimate: None,
    }
}

fn db_tool(
    msg_id: &str,
    call_id: &str,
    name: &str,
    model_output: &str,
    provider_meta: Option<&str>,
    cleared_at: Option<i64>,
) -> ToolCallRecord {
    ToolCallRecord {
        call_id: call_id.into(),
        message_id: msg_id.into(),
        name: name.into(),
        arguments_json: r#"{"path":"src/lib.rs"}"#.into(),
        position: 1,
        status: "completed".into(),
        result_json: Some(format!(r#"{{"output":"{model_output}"}}"#)),
        error_text: None,
        model_output: Some(model_output.into()),
        provider_metadata_json: provider_meta.map(str::to_string),
        context_cleared_at_ms: cleared_at,
        context_trim_anchor: None,
        started_at_ms: 1_000,
        completed_at_ms: Some(1_500),
        duration_ms: Some(500),
    }
}

fn view_msg(id: &str, seq: i64, turn: i64, role: &str, status: &str) -> ChatMessageView {
    ChatMessageView {
        id: id.into(),
        sequence: seq,
        kind: "chat".into(),
        role: role.into(),
        status: status.into(),
        turn_index: turn,
        shell: None,
        steps: Vec::new(),
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        turn_output_tokens: None,
        decode_ms: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_context: None,
    }
}

#[test]
fn backfill_restores_context_cleared_at_ms_even_when_provider_metadata_present() {
    let big_output = "A".repeat(4_096);
    // DB 真相：call-1 有 metadata 且已清理；call-2 无 metadata 且已清理；call-3 未清理。
    let mut stored_a1 = db_msg("a1", 1, 0, "assistant", "complete");
    stored_a1.tools = vec![
        db_tool(
            "a1",
            "call-1",
            "read",
            &big_output,
            Some(r#"{"thoughtSignature":"sig-1"}"#),
            Some(99_000),
        ),
        db_tool("a1", "call-2", "search", &big_output, None, Some(99_500)),
        db_tool("a1", "call-3", "read", &big_output, None, None),
    ];

    // 视图重建出来的消息：context_cleared_at_ms 全为 None；call-1 已有 metadata。
    let mut view_a1 = stored_a1.clone();
    view_a1.model_provider = None;
    view_a1.model_id = None;
    view_a1.tools[0].context_cleared_at_ms = None;
    view_a1.tools[1].context_cleared_at_ms = None;
    view_a1.tools[2].context_cleared_at_ms = None;
    // 模拟一条尚未落库的运行中工具。
    view_a1
        .tools
        .push(db_tool("a1", "call-live", "read", "live", None, None));

    let mut reconstructed = vec![db_msg("u1", 0, 0, "user", "complete"), view_a1];
    let stored = vec![db_msg("u1", 0, 0, "user", "complete"), stored_a1];
    backfill_db_history_metadata(&mut reconstructed, &stored);

    let a1 = &reconstructed[1];
    assert_eq!(a1.model_provider.as_deref(), Some("google"));
    assert_eq!(a1.model_id.as_deref(), Some("gemini-4-neon"));
    assert_eq!(a1.tools[0].context_cleared_at_ms, Some(99_000));
    assert_eq!(a1.tools[1].context_cleared_at_ms, Some(99_500));
    assert_eq!(a1.tools[2].context_cleared_at_ms, None);
    assert_eq!(a1.tools[3].context_cleared_at_ms, None);

    // 经真实上下文装配后，call-1 / call-2 必须保持占位符，不得复活原文。
    let model = ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: None,
    };
    let assembled = assemble(&AssemblyInput {
        messages: &reconstructed,
        draft: "next question",
        draft_attachments: &[],
        model: &model,
        context_limit: Some(200_000),
        output_limit: Some(8_192),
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
        supports_image_input: false,
        current_user_sequence: None,
    });
    for call_id in ["call-1", "call-2"] {
        let item = assembled
            .request
            .items
            .iter()
            .find_map(|it| match it {
                crate::chat::events::ModelItem::ToolResult {
                    call_id: id,
                    content,
                    ..
                } if id == call_id => Some(content.as_str()),
                _ => None,
            })
            .expect("replayed tool result");
        assert!(
            item.starts_with(micro_compact::CLEARED_PLACEHOLDER_PREFIX),
            "{call_id} must stay cleared placeholder, got: {item}"
        );
        assert!(!item.contains(&big_output));
    }
}

#[test]
fn resolve_previous_turn_finished_at_ms_uses_completed_at_and_rejects_untrusted_states() {
    // 复现真实案例：上轮创建 20:55:44，完成 21:37:46，下一轮 21:41:27（真实空闲 221s，而非 2,743s）。
    let created_ms = 1_700_000_000_000i64;
    let completed_ms = created_ms + (42 * 60 + 2) * 1_000;
    let next_start_ms = completed_ms + 221 * 1_000;

    let mut stored_a1 = db_msg("a1", 1, 0, "assistant", "complete");
    stored_a1.created_at_ms = created_ms;
    stored_a1.completed_at_ms = Some(completed_ms);

    let visible = vec![
        view_msg("u1", 0, 0, "user", "complete"),
        view_msg("a1", 1, 0, "assistant", "complete"),
        view_msg("u2", 2, 1, "user", "complete"),
        view_msg("a2", 3, 1, "assistant", "streaming"),
    ];

    let ts = resolve_previous_turn_finished_at_ms(&visible, Some(&[stored_a1.clone()]));
    assert_eq!(ts, Some(completed_ms));
    let idle_ms = next_start_ms - ts.expect("completed_at_ms");
    assert_eq!(idle_ms, 221_000);
    assert!(idle_ms < 10 * 60 * 1_000);

    // DB 中 completed_at_ms 为 None：绝不回退到 created_at_ms。
    let mut no_completed = stored_a1.clone();
    no_completed.completed_at_ms = None;
    assert_eq!(
        resolve_previous_turn_finished_at_ms(&visible, Some(&[no_completed])),
        None
    );

    // 最近一条终态 assistant 为 cancelled/failed：不移植更早一条 complete 的时间戳。
    let visible_cancelled = vec![
        view_msg("a1", 1, 0, "assistant", "complete"),
        view_msg("a2", 3, 1, "assistant", "cancelled"),
    ];
    assert_eq!(
        resolve_previous_turn_finished_at_ms(&visible_cancelled, Some(&[stored_a1.clone()])),
        None
    );

    // DB 行自身非 complete 终态时（即使内存视图误标为 complete）不得采用该时间戳。
    let mut db_failed = stored_a1.clone();
    db_failed.status = "failed".into();
    assert_eq!(
        resolve_previous_turn_finished_at_ms(&visible, Some(&[db_failed])),
        None
    );

    // DB 快照不可用时返回 None。
    assert_eq!(resolve_previous_turn_finished_at_ms(&visible, None), None);
}

#[test]
fn frozen_system_tail_preserves_prefix_and_appends_deltas_once_until_rebind() {
    use crate::event::chat::stream_start::resolve_frozen_system_tail;

    let key_v1 = (
        "opencode-go".to_string(),
        "deepseek-v4.1-flash".to_string(),
        Some("high".to_string()),
        None,
    );
    // Turn 0：冻结初始静态尾段（尚无异步 MCP 指令）。
    let (i0, s0, m0, u0, frozen0, init0) = resolve_frozen_system_tail(
        None,
        key_v1.clone(),
        Some("rules-v1".into()),
        Some("skills-v1".into()),
        None,
    );
    assert!(init0);
    assert_eq!(i0.as_deref(), Some("rules-v1"));
    assert_eq!(s0.as_deref(), Some("skills-v1"));
    assert_eq!(m0, None);
    assert!(u0.is_empty());

    // Turn 1：异步 MCP 晚连上，且目录规则变更 -> 静态 system_prompt 保持 v1，增量追尾一次。
    let (i1, s1, m1, u1, frozen1, init1) = resolve_frozen_system_tail(
        Some(&frozen0),
        key_v1.clone(),
        Some("rules-v2".into()),
        Some("skills-v1".into()),
        Some("mcp-connected".into()),
    );
    assert!(!init1);
    assert_eq!(
        i1.as_deref(),
        Some("rules-v1"),
        "开头 system_prompt 不得漂移"
    );
    assert_eq!(s1.as_deref(), Some("skills-v1"));
    assert_eq!(m1, None, "晚连 MCP 不得改写开头 system_prompt");
    assert_eq!(u1.len(), 2);
    assert!(u1[0].contains("rules-v2"));
    assert!(u1[1].contains("mcp-connected"));

    // Turn 2：相同的新规则/MCP 不得重复追尾注入。
    let (_, _, _, u2, frozen2, _) = resolve_frozen_system_tail(
        Some(&frozen1),
        key_v1.clone(),
        Some("rules-v2".into()),
        Some("skills-v1".into()),
        Some("mcp-connected".into()),
    );
    assert!(u2.is_empty(), "已宣告过的增量不得每轮重复注入");

    // Turn 2.5：回退到初始规则 v1 且清空 MCP -> 必须追尾宣告回退与清空，不得漏报。
    let (i_rev, _, m_rev, u_rev, frozen_rev, _) = resolve_frozen_system_tail(
        Some(&frozen2),
        key_v1,
        Some("rules-v1".into()),
        Some("skills-v1".into()),
        None,
    );
    assert_eq!(i_rev.as_deref(), Some("rules-v1"));
    assert_eq!(m_rev, None);
    assert_eq!(u_rev.len(), 2);
    assert!(u_rev[0].contains("rules-v1"));
    assert!(u_rev[1].contains("MCP instructions cleared."));

    // Turn 3：生效新检查点（binding_key 变化）后重新冻结新基线。
    let key_v2 = (
        "opencode-go".to_string(),
        "deepseek-v4.1-flash".to_string(),
        Some("high".to_string()),
        Some("cp-1".to_string()),
    );
    let (i3, _, m3, u3, _, init3) = resolve_frozen_system_tail(
        Some(&frozen_rev),
        key_v2,
        Some("rules-v2".into()),
        Some("skills-v1".into()),
        Some("mcp-connected".into()),
    );
    assert!(init3);
    assert_eq!(i3.as_deref(), Some("rules-v2"));
    assert_eq!(m3.as_deref(), Some("mcp-connected"));
    assert!(u3.is_empty());
}
