//! 单元测试；仅测试构建编译。
use super::*;

#[test]
fn live_buffer_merges_parts_tracks_tools_and_ranks_attention_priority() {
    let mut buf = LiveTurnBuffer::new(
        "sess-1".into(),
        "/ws".into(),
        "Fix bug".into(),
        1,
        "u-1".into(),
        "please fix".into(),
        "a-1".into(),
        1,
        None,
        1_000,
    );
    assert_eq!(buf.effective_status(), SessionRunStatus::Running);

    buf.apply_part_delta(0, "reasoning", "think ", 1_010, None);
    buf.apply_part_delta(0, "reasoning", "more", 1_020, Some(1_020));
    buf.apply_part_delta(2, "text", "hello ", 1_050, None);
    buf.apply_part_delta(2, "text", "world", 1_060, None);
    assert_eq!(buf.parts.len(), 2);
    assert_eq!(buf.parts[0].content, "think more");
    assert_eq!(buf.parts[0].completed_at_ms, Some(1_020));
    assert_eq!(buf.parts[1].content, "hello world");

    buf.upsert_tool(LiveToolSnapshot {
        call_id: "call-1".into(),
        name: "read".into(),
        position: 1,
        arguments_json: "{\"path\":\"a.rs\"}".into(),
        status: "running".into(),
        summary_json: None,
        error: None,
        result_json: None,
    });
    buf.upsert_tool(LiveToolSnapshot {
        call_id: "call-1".into(),
        name: "read".into(),
        position: 1,
        arguments_json: "{\"path\":\"a.rs\"}".into(),
        status: "completed".into(),
        summary_json: Some("{\"lines\":10}".into()),
        error: None,
        result_json: Some("{\"ok\":true}".into()),
    });
    assert_eq!(buf.tools.len(), 1);
    assert_eq!(buf.tools[0].status, "completed");

    // AskUser -> NeedsInput；叠加 SandboxApproval -> 提升为 NeedsApproval。
    buf.raise_attention(
        "req-ask".into(),
        AttentionPrompt::AskUser {
            question: "Which env?".into(),
            options: vec!["dev".into(), "prod".into()],
            allow_custom: true,
        },
    );
    assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);

    buf.raise_attention(
        "req-apr".into(),
        AttentionPrompt::SandboxApproval {
            command_preview: "rm -rf build".into(),
            reason: "outside sandbox".into(),
            cwd: "/ws".into(),
        },
    );
    assert_eq!(buf.effective_status(), SessionRunStatus::NeedsApproval);

    assert!(buf.resolve_attention("req-apr"));
    assert!(
        !buf.resolve_attention("req-apr"),
        "重复 resolve 应幂等返回 false"
    );
    assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);

    assert!(buf.resolve_attention("req-ask"));
    assert_eq!(buf.effective_status(), SessionRunStatus::Running);

    // Preview -> NeedsInput，直到客户端提交或取消回执才恢复 Running。
    buf.raise_attention(
        "req-preview".into(),
        AttentionPrompt::Preview {
            round_index: 1,
            payload_json: r#"{"format":"grill_me","title":"R1","questions":[]}"#.into(),
        },
    );
    assert_eq!(buf.effective_status(), SessionRunStatus::NeedsInput);
    assert!(buf.resolve_attention("req-preview"));
    assert_eq!(buf.effective_status(), SessionRunStatus::Running);
}
