//! `/compact` 增量范围筛选、转写边界与失败/中断轮次标注测试。

use super::*;
use crate::db::chat::{ChatPart, ToolCallRecord};

fn message(id: &str, sequence: i64, turn: i64, role: &str, text: &str) -> ChatMessage {
    ChatMessage {
        external_id: id.into(),
        sequence,
        turn_index: turn,
        kind: "chat".into(),
        role: role.into(),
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
        tools: Vec::new(),
        turn_stats: Default::default(),
        turn_context: None,
        context_injections: Vec::new(),
        context_input_estimate: None,
    }
}

fn tool(
    call_id: &str,
    name: &str,
    status: &str,
    result_json: Option<&str>,
    model_output: Option<&str>,
    error_text: Option<&str>,
) -> ToolCallRecord {
    ToolCallRecord {
        call_id: call_id.into(),
        message_id: "a1".into(),
        name: name.into(),
        arguments_json: r#"{"path":"src/main.rs"}"#.into(),
        position: 1,
        status: status.into(),
        result_json: result_json.map(str::to_string),
        error_text: error_text.map(str::to_string),
        started_at_ms: 0,
        completed_at_ms: Some(1),
        duration_ms: Some(1),
        model_output: model_output.map(str::to_string),
        provider_metadata_json: None,
        context_cleared_at_ms: None,
        context_trim_anchor: None,
    }
}

/// 增量范围只取检查点之后的完整消息，并给出精确的起止 sequence。
#[test]
fn incremental_starts_after_checkpoint() {
    let messages = vec![
        message("u1", 0, 0, "user", "old question"),
        message("a1", 1, 0, "assistant", "old answer"),
        message("u2", 2, 1, "user", "new question"),
        message("a2", 3, 1, "assistant", "new answer"),
    ];
    let input = incremental(&messages, Some(1));
    assert_eq!(input.messages.len(), 2);
    assert_eq!(input.start_sequence, 2);
    assert_eq!(input.end_sequence, 3);
    assert!(input.transcript.contains("new question"));
    assert!(!input.transcript.contains("old question"));

    // 没有检查点时覆盖全部。
    let all = incremental(&messages, None);
    assert_eq!(all.messages.len(), 4);
    assert_eq!(all.start_sequence, 0);
}

/// 摘要请求：不带工具、使用专用系统提示、正文包含转写与范围。
#[test]
fn summary_request_is_standalone() {
    let messages = vec![
        message("u1", 0, 0, "user", "do the thing"),
        message("a1", 1, 0, "assistant", "working on it"),
    ];
    let input = incremental(&messages, None);
    let request = summary_request(
        &input,
        &ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        None,
    );
    assert_eq!(
        request.purpose,
        crate::chat::events::RequestPurpose::CompactSummary
    );
    assert!(!request.includes_tools(), "摘要请求不得携带工具定义");
    assert_eq!(
        request.system_prompt.as_deref(),
        Some(COMPACT_SYSTEM_PROMPT)
    );
    assert!(
        request.items[0]
            == ModelItem::UserText(match &request.items[0] {
                ModelItem::UserText(text) => text.clone(),
                _ => unreachable!(),
            })
    );
    let ModelItem::UserText(text) = &request.items[0] else {
        panic!("expected user text");
    };
    assert!(text.contains("<transcript>"));
    assert!(text.contains("do the thing"));
    assert!(
        text.contains("sequence 0..1"),
        "范围必须覆盖完整轮次：{text}"
    );
}

/// 摘要提示词必须**逐字**是 codex 的压缩提示词（`prompts/templates/compact/prompt.md`）。
///
/// 锁死原文：这不是可以随手改文案的地方，改它等于换掉压缩协议。
#[test]
fn compact_prompt_matches_codex_verbatim() {
    const CODEX: &str = "\
You are performing a CONTEXT CHECKPOINT COMPACTION. Create a handoff summary for another LLM \
that will resume the task.

Include:
- Current progress and key decisions made
- Important context, constraints, or user preferences
- What remains to be done (clear next steps)
- Any critical data, examples, or references needed to continue

Be concise, structured, and focused on helping the next LLM seamlessly continue the work.";
    assert_eq!(COMPACT_SYSTEM_PROMPT, CODEX);
    // lx 侧的保留要求不写进系统段（否则就不再是 codex 原文），只在 user 段。
    assert!(!COMPACT_SYSTEM_PROMPT.contains("exact file paths"));
    assert!(!COMPACT_SYSTEM_PROMPT.contains("exit status"));
}

/// lx 的摘要硬要求必须出现在请求正文里（系统段是通用提示词，不能丢信息口径）。
#[test]
fn summary_request_states_the_lx_requirements() {
    let messages = vec![
        message("u1", 0, 0, "user", "改一下布局"),
        message("a1", 1, 0, "assistant", "done"),
    ];
    let input = incremental(&messages, None);
    let request = summary_request(
        &input,
        &ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        None,
    );
    let ModelItem::UserText(text) = &request.items[0] else {
        panic!("expected user text");
    };
    for needle in [
        "exact file paths",
        "exit status",
        "never invent or hide them",
        "verification results",
        "unfinished work",
        "language the user used",
        "Do not repeat raw file contents",
        "distinguish scope decisions from implementation approval",
        "Never infer approval",
    ] {
        assert!(text.contains(needle), "缺少要求 `{needle}`：{text}");
    }
    // 要求不能反过来混进系统段。
    assert_eq!(request.turns[0].text, COMPACT_SYSTEM_PROMPT);
}

/// 输出校验：空摘要失败、超限失败、正常值去空白。
#[test]
fn summary_validation_is_strict() {
    assert!(validate_summary("   ").is_err());
    let mut long = "x".repeat(MAX_SUMMARY_CHARS);
    assert!(validate_summary(&long).is_ok(), "恰好到上限仍合法");
    long.push('x');
    assert!(validate_summary(&long).is_err(), "超限必须失败而不是截断");
    assert_eq!(validate_summary("  ok  ").unwrap(), "ok");
}

/// 输入超限：从最老轮次开始丢并显式标注，最新的内容必须保留。
#[test]
fn transcript_input_is_bounded_from_the_oldest_turn() {
    let big = "y".repeat(MAX_TRANSCRIPT_CHARS / 2 + 1);
    let messages = vec![
        message("u1", 0, 0, "user", &big),
        message("a1", 1, 0, "assistant", &big),
        message("u2", 2, 1, "user", "latest request"),
        message("a2", 3, 1, "assistant", "latest answer"),
    ];
    let input = incremental(&messages, None);
    assert!(input.omitted_turns >= 1, "必须丢最老的轮次");
    assert!(input.transcript.contains("latest request"));
    assert!(input.transcript.contains("older turn(s) were omitted"));
    assert!(
        input.transcript.chars().count() <= MAX_TRANSCRIPT_CHARS + 512,
        "转写必须有界"
    );
}

/// `failed` / `interrupted` 轮次纳入转写并显式标注状态，`streaming` 轮次仍严格排除。
#[test]
fn failed_and_interrupted_turns_enter_transcript_with_explicit_status_while_streaming_is_excluded()
{
    let mut messages = vec![
        message("u1", 0, 0, "user", "first decision"),
        message("a1", 1, 0, "assistant", "partial progress"),
        message("u2", 2, 1, "user", "second task"),
        message("a2", 3, 1, "assistant", "interrupted half way"),
        message("u3", 4, 2, "user", "in flight"),
        message("a3", 5, 2, "assistant", "streaming draft"),
    ];
    messages[1].status = "failed".into();
    messages[1].error_code = Some("timeout".into());
    messages[3].status = "interrupted".into();
    messages[5].status = "streaming".into();

    let input = incremental(&messages, None);
    assert_eq!(
        input.messages.len(),
        4,
        "failed 与 interrupted 纳入，streaming 排除"
    );
    assert!(input.transcript.contains("first decision"));
    assert!(
        input
            .transcript
            .contains("### Assistant (failed: timeout)\n")
    );
    assert!(input.transcript.contains("partial progress"));
    assert!(
        input
            .transcript
            .contains("[note: assistant turn ended with status `failed` before completion]")
    );
    assert!(input.transcript.contains("second task"));
    assert!(input.transcript.contains("### Assistant (interrupted)\n"));
    assert!(
        input
            .transcript
            .contains("[note: assistant turn ended with status `interrupted` before completion]")
    );
    assert!(
        !input.transcript.contains("streaming draft") && !input.transcript.contains("in flight"),
        "streaming 轮次绝不进入转写"
    );
}

/// 失败轮次只转写已终态工具、跳过未终态与 `auto-cd:` 工具，并优先使用 `model_output` / 剥离 UI diff。
#[test]
fn failed_turn_transcript_filters_non_terminal_tools_and_prefers_model_output() {
    let mut messages = vec![
        message("u1", 0, 0, "user", "edit file"),
        message("a1", 1, 0, "assistant", "applying changes"),
    ];
    messages[1].status = "failed".into();
    messages[1].error_code = Some("timeout".into());
    messages[1].tools = vec![
        tool(
            "call_ok",
            "edit",
            "completed",
            Some(r#"{"tool":"edit","path":"src/main.rs","diff":"HUGE_UI_DIFF"}"#),
            Some("updated src/main.rs (+2 -1)"),
            None,
        ),
        tool(
            "call_legacy_edit",
            "write",
            "completed",
            Some(r#"{"tool":"write","path":"src/lib.rs","diff":"LEGACY_UI_DIFF"}"#),
            None,
            None,
        ),
        tool(
            "auto-cd:call_ok",
            "change_directory",
            "completed",
            Some(r#"{"tool":"change_directory","to":"/tmp"}"#),
            None,
            None,
        ),
        tool(
            "call_interrupted",
            "read",
            "interrupted",
            None,
            None,
            Some("interrupted"),
        ),
    ];

    let input = incremental(&messages, None);
    assert!(input.transcript.contains("### Tool `edit` (completed)"));
    assert!(input.transcript.contains("updated src/main.rs (+2 -1)"));
    assert!(
        !input.transcript.contains("HUGE_UI_DIFF"),
        "有 model_output 时不得倾倒原始 result_json diff"
    );
    assert!(input.transcript.contains("### Tool `write` (completed)"));
    assert!(
        !input.transcript.contains("LEGACY_UI_DIFF"),
        "无 model_output 时应剥离 UI diff"
    );
    assert!(
        !input.transcript.contains("change_directory"),
        "auto-cd 内部展示工具不得进入转写"
    );
    assert!(
        !input.transcript.contains("call_interrupted") && !input.transcript.contains("Tool `read`"),
        "未终态工具不得进入转写"
    );
}

/// 终态本地命令进入转写；运行中的命令不进入。
#[test]
fn user_shell_commands_enter_the_transcript_only_when_terminal() {
    use crate::db::chat::UserShellRecord;
    let mut running = message("s1", 2, 1, "user", "npm run dev");
    running.kind = "user_shell".into();
    running.status = "streaming".into();
    running.user_shell = Some(UserShellRecord {
        command: "npm run dev".into(),
        cwd: "/w".into(),
        shell: "/bin/zsh".into(),
        state: "running".into(),
        exit_code: None,
        duration_ms: None,
        output: String::new(),
        output_start: 0,
        output_end: 0,
        dropped_bytes: 0,
        truncated: false,
        runtime_epoch: None,
        process_id: None,
        revision: 0,
    });
    let mut done = running.clone();
    done.external_id = "s2".into();
    done.sequence = 3;
    done.status = "complete".into();
    if let Some(record) = done.user_shell.as_mut() {
        record.state = "exited".into();
        record.exit_code = Some(0);
    }
    let input = incremental(&[running, done], None);
    assert_eq!(input.messages.len(), 1, "运行中的命令不参与压缩");
    assert!(input.transcript.contains("npm run dev"));
    assert!(input.transcript.contains("exit: 0"));
}

/// 旧版 `/report` 轮不得进入新的总结转写：否则报告内容会被再次总结。
#[test]
fn playable_messages_skip_report_request_turns() {
    let messages = vec![
        message("u1", 0, 0, "user", "real question"),
        message("a1", 1, 0, "assistant", "real answer"),
        message(
            "u2",
            2,
            1,
            "user",
            &format!("{}\nstatus", crate::chat::agent::PANEL_REPORT_MARKER),
        ),
        message("a2", 3, 1, "assistant", "old report body"),
        message("u3", 4, 2, "user", "next question"),
        message("a3", 5, 2, "assistant", "next answer"),
    ];
    let playable = playable_messages(&messages);
    assert_eq!(playable.len(), 4);
    assert!(!playable.iter().any(|m| m.external_id == "u2"));
    assert!(!playable.iter().any(|m| m.external_id == "a2"));
}

#[test]
fn web_report_transcript_filters_incomplete_and_truncates_oldest_turns() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};
    use crate::chat::events::PartKind;

    let msg =
        |id: &str, seq: i64, turn: i64, role: &str, status: &str, text: &str| ChatMessageView {
            id: id.into(),
            sequence: seq,
            kind: "chat".into(),
            role: role.into(),
            status: status.into(),
            turn_index: turn,
            shell: None,
            steps: vec![AssistantStepView::Part {
                position: 0,
                part: ChatPartView {
                    kind: PartKind::Text,
                    content: text.into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                },
            }],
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
        };

    // 仅失败/中断轮次 → 返回 None。
    let incomplete = vec![
        msg("u0", 0, 0, "user", "complete", "hi"),
        msg("a0", 1, 0, "assistant", "interrupted", "partial"),
    ];
    assert!(web_report_transcript(&incomplete).is_none());

    // 过滤不完整轮次并保留完整轮次。
    let mixed = vec![
        msg("u0", 0, 0, "user", "complete", "first q"),
        msg("a0", 1, 0, "assistant", "complete", "first a"),
        msg("u1", 2, 1, "user", "complete", "cancelled q"),
        msg("a1", 3, 1, "assistant", "failed", "err"),
        msg("u2", 4, 2, "user", "complete", "second q"),
        msg("a2", 5, 2, "assistant", "complete", "second a"),
    ];
    let out = web_report_transcript(&mixed).expect("transcript");
    assert_eq!(out.start_sequence, 0);
    assert_eq!(out.end_sequence, 5);
    assert_eq!(out.message_count, 4);
    assert_eq!(out.omitted_turns, 0);
    assert!(out.transcript.contains("first q"));
    assert!(out.transcript.contains("second a"));
    assert!(!out.transcript.contains("cancelled q"));

    // 超出 MAX_TRANSCRIPT_CHARS 时丢最老完整轮并记录 omitted_turns。
    let huge = "x".repeat(MAX_TRANSCRIPT_CHARS - 50);
    let over = vec![
        msg("u0", 0, 0, "user", "complete", "oldest"),
        msg("a0", 1, 0, "assistant", "complete", &huge),
        msg("u1", 2, 1, "user", "complete", "newest"),
        msg("a1", 3, 1, "assistant", "complete", "latest answer"),
    ];
    let trimmed = web_report_transcript(&over).expect("trimmed transcript");
    assert_eq!(trimmed.omitted_turns, 1);
    assert_eq!(trimmed.start_sequence, 2);
    assert_eq!(trimmed.end_sequence, 3);
    assert!(trimmed.transcript.contains("newest"));
    assert!(!trimmed.transcript.contains("oldest"));
}

/// W1c：已被 Micro-Compact 清理的历史工具进入手动 `/compact` 转写时，不得复活原文正文，
/// 但保留工具名、状态、错误与落盘路径占位符。
#[test]
fn cleared_tool_uses_placeholder_and_does_not_resurrect_body_in_manual_compact() {
    let spill_marker = crate::chat::tools::spill::SPILLED_OUTPUT_MARKER;
    let secret_body = format!(
        "SECRET_CLEARED_BODY_{}\n[{spill_marker}/tmp/lx-spill-w1c.log]",
        "Z".repeat(2_048)
    );
    let mut cleared = tool(
        "c-cleared",
        "exec_command",
        "completed",
        Some(&format!(r#"{{"output":"{secret_body}"}}"#)),
        Some(&secret_body),
        Some("exit code 101"),
    );
    cleared.context_cleared_at_ms = Some(123_456);

    let mut a1 = message("a1", 1, 0, "assistant", "checked build");
    a1.tools.push(cleared);
    let u1 = message("u1", 0, 0, "user", "run tests");

    let input = incremental(&[u1, a1], None);
    assert!(input.transcript.contains("exec_command"));
    assert!(input.transcript.contains("exit code 101"));
    assert!(
        input
            .transcript
            .contains(crate::chat::agent_loop::micro_compact::CLEARED_PLACEHOLDER_PREFIX),
        "expected cleared placeholder in transcript: {}",
        input.transcript
    );
    assert!(input.transcript.contains("/tmp/lx-spill-w1c.log"));
    assert!(
        !input.transcript.contains("SECRET_CLEARED_BODY_"),
        "cleared tool body must not resurrect in manual compact transcript"
    );
}

#[test]
fn manual_compact_aligns_failed_tool_fallback_and_deduplicates_error_text() {
    // 1. 非清理态：model_output 已包含 error_text 时不重复写 error: 行。
    let failed_with_output = tool(
        "c-dup",
        "edit",
        "failed",
        None,
        Some("old_string not found in src/lib.rs"),
        Some("old_string not found in src/lib.rs"),
    );
    // 2. 清理态 + model_output=None + failed：应与 replay.rs 一致走 failure_content 算占位符字节数。
    let mut cleared_failed = tool(
        "c-fail-cleared",
        "edit",
        "failed",
        Some(r#"{"changes":[{"kind":"modified","path":"src/lib.rs","added":1,"removed":0}]}"#),
        None,
        Some("patch failed"),
    );
    cleared_failed.context_cleared_at_ms = Some(999);

    let mut a1 = message("a1", 1, 0, "assistant", "checked");
    a1.tools.push(failed_with_output);
    a1.tools.push(cleared_failed.clone());
    let u1 = message("u1", 0, 0, "user", "fix");

    let input = incremental(&[u1, a1], None);
    assert_eq!(
        input
            .transcript
            .matches("old_string not found in src/lib.rs")
            .count(),
        1,
        "error_text already in result must not be duplicated: {}",
        input.transcript
    );
    let expected_body =
        crate::chat::context::select_tool_replay_body(&cleared_failed).expect("replay body");
    let expected_placeholder =
        crate::chat::agent_loop::micro_compact::format_cleared_tool_placeholder(
            "edit",
            expected_body.len(),
            None,
        );
    assert!(
        input.transcript.contains(&expected_placeholder),
        "cleared placeholder must match replay.rs byte count: expected `{expected_placeholder}` in:\n{}",
        input.transcript
    );
}
