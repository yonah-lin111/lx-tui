//! `lx-restart-context-and-btw-truncation` 独立跨模块集成与端到端验证套件（V1–V4、V10）。
//!
//! 全部验证项覆盖真实 SQLite 持久化、上下文装配、四类协议编码、`/compact`、`/btw` 动态预算
//! 与两级结构化降级及真实工作区 CLI 会话上的 DeepSeek `/btw` 实测；与 `src/` 内单元测试分离。

use std::path::{Path, PathBuf};
use std::time::Duration;

use lx_tui::chat::agent::{SUBAGENT_TURN_ABORTED_MARKER, format_turn_failed_marker};
use lx_tui::chat::btw::{BtwContextInput, assemble_btw_context};
use lx_tui::chat::compact::{incremental, summary_request};
use lx_tui::chat::context::{AssemblyInput, CompactContext, assemble, shrink_once};
use lx_tui::chat::events::{ChatDelta, ModelItem, PartKind, StopReason};
use lx_tui::chat::transport::build_request;
use lx_tui::config::sandbox::SandboxSettings;
use lx_tui::db::Database;
use lx_tui::db::chat::{
    BtwTargetSpec, ChatPart, CompactCommit, ModelSnapshot, ToolCallResult, ToolTerminalStatus,
    TurnOutcome, Usage,
};
use lx_tui::mcp::McpToolSnapshot;

fn temp_ws(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let dir =
        std::env::temp_dir().join(format!("lx-verify-{label}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp workspace");
    dir
}

fn model_snapshot() -> ModelSnapshot {
    ModelSnapshot {
        provider: "provider-alq374".into(),
        model: "cbcn/deepseek-v4.1-flash".into(),
        variant: Some("medium".into()),
    }
}

fn text_part(position: i64, content: &str) -> ChatPart {
    ChatPart {
        position,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

struct ToolSpec<'a> {
    call_id: &'a str,
    name: &'a str,
    args_json: &'a str,
    status: ToolTerminalStatus,
    result_json: Option<&'a str>,
    model_output: Option<&'a str>,
    error_text: Option<&'a str>,
}

fn record_tool(db: &Database, ws: &Path, session_id: &str, assistant_id: &str, spec: ToolSpec<'_>) {
    let ticket = db
        .begin_tool_call(
            ws,
            session_id,
            assistant_id,
            spec.call_id,
            spec.name,
            spec.args_json,
        )
        .expect("begin tool");
    db.mark_tool_running(ws, &ticket).expect("mark running");
    db.finish_tool_call(
        ws,
        &ticket,
        &ToolCallResult {
            status: spec.status,
            result_json: spec.result_json.map(str::to_string),
            error_text: spec.error_text.map(str::to_string),
            model_output: spec.model_output.map(str::to_string),
        },
    )
    .expect("finish tool");
}

fn user_text_of(item: &ModelItem) -> Option<&str> {
    match item {
        ModelItem::UserText(text) => Some(text.as_str()),
        _ => None,
    }
}

/// V1：多轮混合终态（complete + failed(timeout) + interrupted + 零产出 failed(http 503) + streaming）
/// 经真实 SQLite 持久化 → `recover_interrupted_streams` 语义 → `assemble` → `shrink_once` → 四类协议编码全链路验证。
#[test]
fn verify_v1_db_multi_turn_failure_crash_and_transport_wire_roundtrip() {
    let ws = temp_ws("v1-roundtrip");
    let db = Database::open_in_memory().expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");
    let m = model_snapshot();

    // Turn 0: complete
    let t0 = db.begin_turn(&ws, None, "V1_T0_BASELINE", &m).expect("t0");
    db.finish(
        &ws,
        &t0.assistant_message_id,
        &[text_part(0, "V1_T0_ANSWER")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish t0");

    // Turn 1: failed(timeout) with 1 completed tool + 1 interrupted tool + partial text
    let t1 = db
        .begin_turn(&ws, Some(&t0.session_id), "V1_T1_DECISION_TIMEOUT", &m)
        .expect("t1");
    record_tool(
        &db,
        &ws,
        &t0.session_id,
        &t1.assistant_message_id,
        ToolSpec {
            call_id: "call-t1-done",
            name: "read",
            args_json: r#"{"path":"src/chat/context/replay.rs"}"#,
            status: ToolTerminalStatus::Completed,
            result_json: Some(r#"{"tool":"read","content":"replay body"}"#),
            model_output: Some("READ_REPLAY_OK"),
            error_text: None,
        },
    );
    let unfinished_t1 = db
        .begin_tool_call(
            &ws,
            &t0.session_id,
            &t1.assistant_message_id,
            "call-t1-aborted",
            "read",
            r#"{"path":"NEVER_REPLAY_T1.rs"}"#,
        )
        .expect("pending tool");
    db.mark_tool_running(&ws, &unfinished_t1)
        .expect("running tool");
    db.finish(
        &ws,
        &t1.assistant_message_id,
        &[text_part(10, "V1_T1_PARTIAL")],
        &TurnOutcome::Failed {
            error_code: "timeout <upstream> \"504\"".into(),
        },
        Usage::default(),
    )
    .expect("finish t1 failed");

    // Turn 2: zero-output failed(http 503)
    let t2 = db
        .begin_turn(&ws, Some(&t0.session_id), "V1_T2_ZERO_OUTPUT_503", &m)
        .expect("t2");
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[],
        &TurnOutcome::Failed {
            error_code: "http 503".into(),
        },
        Usage::default(),
    )
    .expect("finish t2 failed");

    // Turn 3: crash/interrupted with completed tool
    let t3 = db
        .begin_turn(&ws, Some(&t0.session_id), "V1_T3_CRASHED_TURN", &m)
        .expect("t3");
    record_tool(
        &db,
        &ws,
        &t0.session_id,
        &t3.assistant_message_id,
        ToolSpec {
            call_id: "call-t3-done",
            name: "search",
            args_json: r#"{"pattern":"plan_turns"}"#,
            status: ToolTerminalStatus::Completed,
            result_json: Some(r#"{"tool":"search","hits":1}"#),
            model_output: Some("SEARCH_HIT_PLAN_TURNS"),
            error_text: None,
        },
    );
    db.finish(
        &ws,
        &t3.assistant_message_id,
        &[text_part(10, "V1_T3_PARTIAL")],
        &TurnOutcome::Interrupted,
        Usage::default(),
    )
    .expect("finish t3 interrupted");

    // Turn 4: still streaming — MUST remain excluded
    let _t4 = db
        .begin_turn(&ws, Some(&t0.session_id), "V1_T4_STREAMING_EXCLUDED", &m)
        .expect("t4 streaming");

    let messages = db
        .load_chat_session(&ws, &t0.session_id)
        .expect("load session")
        .expect("messages");

    let assembly = assemble(&AssemblyInput {
        messages: &messages,
        draft: "V1_CURRENT_FOLLOWUP",
        draft_attachments: &[],
        model: &m,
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
        supports_image_input: true,
        current_user_sequence: None,
    });

    let items = &assembly.request.items;
    // 1. 不得包含空 AssistantText("") 或 streaming 轮次或未终态工具。
    assert!(
        !items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(text) if text.is_empty())),
        "must not emit empty AssistantText: {items:?}"
    );
    assert!(
        !items
            .iter()
            .filter_map(user_text_of)
            .any(|text| text.contains("V1_T4_STREAMING_EXCLUDED")),
        "streaming turn must stay excluded"
    );
    assert!(
        !items.iter().any(|item| matches!(
            item,
            ModelItem::AssistantToolCall { call_id, .. } | ModelItem::ToolResult { call_id, .. }
            if call_id == "call-t1-aborted"
        )),
        "non-terminal tool must never be replayed"
    );

    // 2. XML 转义失败标记、中断标记、部分正文、已完成工具输出与当前提问均在位，工具严格成对相邻。
    let expected_t1_marker = format_turn_failed_marker(Some("timeout <upstream> \"504\""));
    assert!(expected_t1_marker.contains("&lt;upstream&gt; &quot;504&quot;"));
    for expected_user in [
        "V1_T0_BASELINE",
        "V1_T1_DECISION_TIMEOUT",
        "V1_T2_ZERO_OUTPUT_503",
        "V1_T3_CRASHED_TURN",
        "V1_CURRENT_FOLLOWUP",
        expected_t1_marker.as_str(),
        &format_turn_failed_marker(Some("http 503")),
        SUBAGENT_TURN_ABORTED_MARKER,
    ] {
        assert!(
            items
                .iter()
                .filter_map(user_text_of)
                .any(|text| text == expected_user),
            "missing user/marker item: {expected_user}"
        );
    }
    for expected_asst in ["V1_T0_ANSWER", "V1_T1_PARTIAL", "V1_T3_PARTIAL"] {
        assert!(
            items.iter().any(
                |item| matches!(item, ModelItem::AssistantText(text) if text == expected_asst)
            ),
            "missing assistant text: {expected_asst}"
        );
    }
    for (call, out) in [
        ("call-t1-done", "READ_REPLAY_OK"),
        ("call-t3-done", "SEARCH_HIT_PLAN_TURNS"),
    ] {
        assert!(
            items.iter().any(|item| matches!(
                item,
                ModelItem::ToolResult { call_id, content, .. }
                    if call_id == call && content.contains(out)
            )),
            "missing tool result {call}/{out}"
        );
    }
    for (idx, item) in items.iter().enumerate() {
        if let ModelItem::ToolResult { call_id, .. } = item {
            assert!(
                idx > 0
                    && matches!(
                        &items[idx - 1],
                        ModelItem::AssistantToolCall { call_id: prev, .. } if prev == call_id
                    ),
                "orphan tool result at {idx}: {call_id}"
            );
        }
    }

    // 3. 四类协议编码全部合法。
    for transport in ["openai", "openai-responses", "anthropic", "google"] {
        let built = build_request(
            transport,
            "https://api.example.invalid/v1",
            Some("test-key"),
            &assembly.request,
        );
        assert!(
            built.is_ok(),
            "transport {transport} failed to encode mixed failed/interrupted history: {built:?}"
        );
    }

    // 4. shrink_once 逐轮原子收缩，不遗留孤立标记或工具结果。
    let shrunk = shrink_once(&assembly).expect("shrink Turn 0");
    assert!(
        !shrunk
            .items
            .iter()
            .filter_map(user_text_of)
            .any(|text| text == "V1_T0_BASELINE")
    );
    assert!(
        !shrunk
            .items
            .iter()
            .any(|item| matches!(item, ModelItem::AssistantText(text) if text == "V1_T0_ANSWER"))
    );
    assert!(
        shrunk
            .items
            .iter()
            .filter_map(user_text_of)
            .any(|text| text == "V1_T1_DECISION_TIMEOUT")
    );

    let _ = std::fs::remove_dir_all(&ws);
}

/// V2：DB → `compact::incremental` → `summary_request` → `commit_compact` → 下轮 `assemble` 全链路验证。
#[test]
fn verify_v2_db_compact_pipeline_with_failed_interrupted_and_next_turn_assemble() {
    let ws = temp_ws("v2-compact");
    let db = Database::open_in_memory().expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");
    let m = model_snapshot();

    let t0 = db
        .begin_turn(&ws, None, "V2_CONSTRAINT_KEEP_SCHEMA_48", &m)
        .expect("t0");
    db.finish(
        &ws,
        &t0.assistant_message_id,
        &[text_part(0, "V2_T0_DONE")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish t0");

    let t1 = db
        .begin_turn(&ws, Some(&t0.session_id), "V2_FAILED_DECISION", &m)
        .expect("t1");
    record_tool(
        &db,
        &ws,
        &t0.session_id,
        &t1.assistant_message_id,
        ToolSpec {
            call_id: "call-edit-v2",
            name: "edit",
            args_json: r#"{"path":"src/chat/compact.rs"}"#,
            status: ToolTerminalStatus::Completed,
            result_json: Some(
                r#"{"tool":"edit","path":"src/chat/compact.rs","diff":"RAW_UI_DIFF_V2"}"#,
            ),
            model_output: Some("MODIFIED_COMPACT_RS_CLEAN"),
            error_text: None,
        },
    );
    record_tool(
        &db,
        &ws,
        &t0.session_id,
        &t1.assistant_message_id,
        ToolSpec {
            call_id: "auto-cd:call-edit-v2",
            name: "change_directory",
            args_json: r#"{"directory":"/tmp"}"#,
            status: ToolTerminalStatus::Completed,
            result_json: Some(r#"{"tool":"change_directory","to":"/tmp"}"#),
            model_output: None,
            error_text: None,
        },
    );
    let _running_tool = db
        .begin_tool_call(
            &ws,
            &t0.session_id,
            &t1.assistant_message_id,
            "call-unfinished-v2",
            "read",
            r#"{"path":"UNFINISHED_V2.rs"}"#,
        )
        .expect("pending tool");
    db.finish(
        &ws,
        &t1.assistant_message_id,
        &[text_part(10, "V2_PARTIAL_WORK")],
        &TurnOutcome::Failed {
            error_code: "timeout".into(),
        },
        Usage::default(),
    )
    .expect("finish t1");

    let t2 = db
        .begin_turn(&ws, Some(&t0.session_id), "V2_INTERRUPTED_STEP", &m)
        .expect("t2");
    db.finish(
        &ws,
        &t2.assistant_message_id,
        &[text_part(0, "V2_INTERRUPTED_PARTIAL")],
        &TurnOutcome::Interrupted,
        Usage::default(),
    )
    .expect("finish t2");

    // 活跃 streaming 轮次不得进 compact。
    let _t3 = db
        .begin_turn(&ws, Some(&t0.session_id), "V2_STREAMING_NOT_COMPACTED", &m)
        .expect("t3");

    let messages = db
        .load_chat_session(&ws, &t0.session_id)
        .expect("load")
        .expect("msgs");
    let input = incremental(&messages, None);
    assert_eq!(
        input.messages.len(),
        6,
        "3 轮（complete/failed/interrupted）纳入，streaming 排除"
    );
    assert!(
        input
            .transcript
            .contains("### Assistant (failed: timeout)\n")
    );
    assert!(input.transcript.contains("### Assistant (interrupted)\n"));
    assert!(input.transcript.contains("MODIFIED_COMPACT_RS_CLEAN"));
    assert!(!input.transcript.contains("RAW_UI_DIFF_V2"));
    assert!(!input.transcript.contains("change_directory"));
    assert!(!input.transcript.contains("UNFINISHED_V2.rs"));
    assert!(!input.transcript.contains("V2_STREAMING_NOT_COMPACTED"));

    let req = summary_request(&input, &m, None);
    assert!(!req.includes_tools());

    let rev = db.session_revision(&t0.session_id).expect("rev");
    let committed = db
        .commit_compact(
            &ws,
            &CompactCommit {
                session_id: t0.session_id.clone(),
                expected_revision: rev,
                base_checkpoint_id: None,
                start_sequence: input.start_sequence,
                end_sequence: input.end_sequence,
                summary_text: "V2_COMPACTED_HANDOFF_SUMMARY".into(),
                model_label: "deepseek-v4.1-flash".into(),
                operation_id: "op-v2-compact".into(),
            },
        )
        .expect("commit compact");

    // 压缩后下轮装配只带 compact 摘要 + 新草稿，不再重复检查点前原文。
    let next = assemble(&AssemblyInput {
        messages: &messages,
        draft: "V2_AFTER_COMPACT_QUESTION",
        draft_attachments: &[],
        model: &m,
        context_limit: Some(200_000),
        output_limit: Some(8_192),
        variant_params: None,
        compact: Some(&CompactContext {
            end_sequence: committed.checkpoint.end_sequence,
            summary: committed.checkpoint.summary_text.clone(),
            model_label: committed.checkpoint.model_label.clone(),
        }),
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
        supports_image_input: true,
        current_user_sequence: None,
    });
    let joined: String = next
        .request
        .items
        .iter()
        .filter_map(user_text_of)
        .collect::<Vec<_>>()
        .join("\n---\n");
    assert!(joined.contains("V2_COMPACTED_HANDOFF_SUMMARY"));
    assert!(joined.contains("V2_AFTER_COMPACT_QUESTION"));
    assert!(!joined.contains("V2_CONSTRAINT_KEEP_SCHEMA_48"));

    let _ = std::fs::remove_dir_all(&ws);
}

/// V3：80 工具高负载（>220K 字符）+ 三档预算降级 + 多检查点父/子 QA 边界隔离全链路验证。
#[test]
fn verify_v3_db_btw_80_tools_degradation_and_multi_checkpoint_qa_isolation() {
    let ws = temp_ws("v3-btw-stress");
    let db = Database::open_in_memory().expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");
    let m = model_snapshot();

    // QA1: 较长正文（用于验证极小窗口下 Level 1 折叠工具后仍超限 → Level 2 整条裁剪）
    let qa1_text = format!("V3_QA1_USER_PROMPT_{}", "D".repeat(3_200));
    let qa1 = db.begin_turn(&ws, None, &qa1_text, &m).expect("qa1");
    let qa1_reply = format!("V3_QA1_ASSISTANT_REPLY_{}", "E".repeat(1_500));
    db.finish(
        &ws,
        &qa1.assistant_message_id,
        &[text_part(0, &qa1_reply)],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish qa1");

    // QA2: 80 个大体积工具调用（~165K+ 字符）且最终 timeout 失败
    let qa2 = db
        .begin_turn(&ws, Some(&qa1.session_id), "V3_QA2_HEAVY_FAILED_PROMPT", &m)
        .expect("qa2");
    let payload = "P".repeat(2_000);
    for idx in 0..80 {
        let call_id = format!("v3-call-{idx}");
        let result_json = format!(r#"{{"tool":"read","content":"{payload}"}}"#);
        let model_output = format!("V3_TOOL_BODY_{idx}_{payload}");
        record_tool(
            &db,
            &ws,
            &qa1.session_id,
            &qa2.assistant_message_id,
            ToolSpec {
                call_id: &call_id,
                name: "read",
                args_json: r#"{"path":"src/lib.rs"}"#,
                status: ToolTerminalStatus::Completed,
                result_json: Some(&result_json),
                model_output: Some(&model_output),
                error_text: None,
            },
        );
    }
    db.finish(
        &ws,
        &qa2.assistant_message_id,
        &[text_part(100, "V3_QA2_PARTIAL_BEFORE_TIMEOUT")],
        &TurnOutcome::Failed {
            error_code: "timeout".into(),
        },
        Usage::default(),
    )
    .expect("finish qa2");

    // QA3: 锚点问答
    let qa3 = db
        .begin_turn(&ws, Some(&qa1.session_id), "V3_QA3_ANCHOR_CONTINUE", &m)
        .expect("qa3");
    db.finish(
        &ws,
        &qa3.assistant_message_id,
        &[text_part(0, "V3_QA3_REPLY")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish qa3");

    let acc = db
        .accept_btw_batch(
            &ws,
            &qa1.session_id,
            &qa3.user_message_id,
            "v3-side",
            "v3-btw-op-1",
            "How many questions did I ask?",
            &[BtwTargetSpec::default_assistant(m.clone())],
        )
        .expect("accept btw");
    let start = db
        .start_btw_recipient(&ws, &acc.recipients[0].id)
        .expect("start btw")
        .expect("claim btw");
    let mcp = McpToolSnapshot::default();
    let sandbox = SandboxSettings::default();

    let run_btw =
        |qa_anchor_id: &str, child_session_id: &str, current_user_id: &str, limit: Option<u64>| {
            let ctx = assemble_btw_context(BtwContextInput {
                database: &db,
                workspace: &ws,
                workspace_root: None,
                mention_root: None,
                parent_session_id: &qa1.session_id,
                qa_anchor_id,
                child_session_id,
                current_user_message_id: current_user_id,
                question: "How many questions did I ask?",
                answerer_label: "lx",
                references: &[],
                model: &m,
                variant_params: None,
                cwd: &ws,
                context_limit: limit,
                mcp: &mcp,
                sandbox: &sandbox,
                remote: None,
            })
            .expect("assemble btw");
            ctx.items()
                .iter()
                .filter_map(user_text_of)
                .find(|t| t.contains("<btw-context "))
                .expect("btw context xml")
                .to_string()
        };

    // 1. 1M 窗口：无损保真，包含全部 3 个 QA 与全部 80 个工具输出。
    let xml_1m = run_btw(
        &qa3.user_message_id,
        &start.child_session_id,
        &start.user_message_id,
        Some(1_048_576),
    );
    assert!(xml_1m.starts_with("<btw-context "));
    assert!(xml_1m.ends_with("</btw-context>"));
    assert!(!xml_1m.contains("<btw-context-truncated"));
    assert!(xml_1m.contains("V3_QA1_USER_PROMPT"));
    assert!(xml_1m.contains("V3_TOOL_BODY_0_"));
    assert!(xml_1m.contains("V3_TOOL_BODY_79_"));
    assert!(xml_1m.contains("[status: failed (timeout)]"));
    assert!(xml_1m.contains("V3_QA3_ANCHOR_CONTINUE"));

    // 2. 32K 窗口：Level 1 折叠工具，全部 3 个 QA 对话正文 100% 保留、0 条消息丢失。
    let xml_32k = run_btw(
        &qa3.user_message_id,
        &start.child_session_id,
        &start.user_message_id,
        Some(32_768),
    );
    assert!(xml_32k.starts_with("<btw-context "));
    assert!(xml_32k.ends_with("</btw-context>"));
    assert!(!xml_32k.contains("<btw-context-truncated"));
    for needle in [
        "V3_QA1_USER_PROMPT",
        "V3_QA1_ASSISTANT_REPLY",
        "V3_QA2_HEAVY_FAILED_PROMPT",
        "V3_QA2_PARTIAL_BEFORE_TIMEOUT",
        "V3_QA3_ANCHOR_CONTINUE",
        "[tool read completed]",
    ] {
        assert!(xml_32k.contains(needle), "missing {needle}");
    }
    assert!(!xml_32k.contains("V3_TOOL_BODY_0_"));

    // 3. 2K 极小窗口：触发 Level 2 整条裁剪，XML 完整闭合且锚点 QA3 永不丢失。
    let xml_2k = run_btw(
        &qa3.user_message_id,
        &start.child_session_id,
        &start.user_message_id,
        Some(2_048),
    );
    assert!(xml_2k.starts_with("<btw-context "));
    assert!(xml_2k.ends_with("</btw-context>"));
    assert!(xml_2k.contains("<main-reference>\n<btw-context-truncated omitted-messages=\""));
    assert!(xml_2k.contains("</main-reference>\n"));
    assert!(xml_2k.contains("V3_QA3_ANCHOR_CONTINUE"));
    assert!(
        !xml_2k.contains("V3_QA1_USER_PROMPT"),
        "极小窗口下最老的非锚点 QA1 应被整条裁剪"
    );

    // 4. 提交覆盖到 QA3 结尾的父会话 compact 检查点 →
    //    在 QA3 上生效；回到 QA1 发起 `/btw` 时必须被隔离拒绝，不泄漏 QA2/QA3 摘要！
    let all_msgs = db
        .load_chat_session(&ws, &qa1.session_id)
        .expect("load")
        .expect("msgs");
    let end_seq = all_msgs.last().expect("last").sequence;
    let rev = db.session_revision(&qa1.session_id).expect("rev");
    db.commit_compact(
        &ws,
        &CompactCommit {
            session_id: qa1.session_id.clone(),
            expected_revision: rev,
            base_checkpoint_id: None,
            start_sequence: 0,
            end_sequence: end_seq,
            summary_text: "V3_FUTURE_SUMMARY_COVERING_QA3".into(),
            model_label: "deepseek-v4.1-flash".into(),
            operation_id: "op-v3-cp-all".into(),
        },
    )
    .expect("commit parent compact");

    let xml_qa3_after_cp = run_btw(
        &qa3.user_message_id,
        &start.child_session_id,
        &start.user_message_id,
        Some(200_000),
    );
    assert!(xml_qa3_after_cp.contains("V3_FUTURE_SUMMARY_COVERING_QA3"));

    let acc_qa1 = db
        .accept_btw_batch(
            &ws,
            &qa1.session_id,
            &qa1.user_message_id,
            "v3-qa1-side",
            "v3-btw-qa1",
            "What happened in QA1?",
            &[BtwTargetSpec::default_assistant(m.clone())],
        )
        .expect("accept qa1 btw");
    let start_qa1 = db
        .start_btw_recipient(&ws, &acc_qa1.recipients[0].id)
        .expect("start qa1")
        .expect("claim qa1");
    let xml_qa1_isolated = run_btw(
        &qa1.user_message_id,
        &start_qa1.child_session_id,
        &start_qa1.user_message_id,
        Some(200_000),
    );
    assert!(
        !xml_qa1_isolated.contains("V3_FUTURE_SUMMARY_COVERING_QA3"),
        "future QA summary must NOT leak into QA1 /btw"
    );
    assert!(xml_qa1_isolated.contains("V3_QA1_USER_PROMPT"));
    assert!(!xml_qa1_isolated.contains("V3_QA3_ANCHOR_CONTINUE"));

    let _ = std::fs::remove_dir_all(&ws);
}

/// V4：子会话 `failed` 轮次 DB 持久化 + 特殊字符错误码 XML 转义 + 上下文重放验证。
#[test]
fn verify_v4_db_subagent_failed_turn_and_xml_escaped_marker_roundtrip() {
    let ws = temp_ws("v4-subagent");
    let db = Database::open_in_memory().expect("open db");
    db.ensure_workspace(&ws).expect("ensure ws");
    let m = model_snapshot();

    let parent = db
        .begin_turn(&ws, None, "V4_PARENT_TASK", &m)
        .expect("parent");
    db.finish(
        &ws,
        &parent.assistant_message_id,
        &[text_part(0, "spawned")],
        &TurnOutcome::Complete {
            stop_reason: Some("stop".into()),
        },
        Usage::default(),
    )
    .expect("finish parent");

    let sub = db
        .begin_subagent_turn(
            &ws,
            &parent.session_id,
            lx_tui::chat::agent::AgentRole::Explorer,
            "v4-check",
            "V4_CHILD_ORIGINAL_TASK",
            &m,
            None,
        )
        .expect("begin subagent");
    record_tool(
        &db,
        &ws,
        &sub.child_session_id,
        &sub.child_assistant_id,
        ToolSpec {
            call_id: "sub-read-ok",
            name: "read",
            args_json: r#"{"path":"Cargo.toml"}"#,
            status: ToolTerminalStatus::Completed,
            result_json: Some(r#"{"tool":"read","content":"name = lx-tui"}"#),
            model_output: Some("CARGO_TOML_READ_OK"),
            error_text: None,
        },
    );
    db.finish_subagent_turn(
        &ws,
        &sub.agent_id,
        &sub.child_assistant_id,
        &[text_part(10, "V4_CHILD_PARTIAL")],
        &TurnOutcome::Failed {
            error_code: "rate_limit <429> & \"retry\"\nnow".into(),
        },
        Usage::default(),
        Default::default(),
        Default::default(),
        None,
    )
    .expect("finish subagent failed");

    let child_msgs = db
        .load_chat_session(&ws, &sub.child_session_id)
        .expect("load child")
        .expect("child msgs");
    let assembled = assemble(&AssemblyInput {
        messages: &child_msgs,
        draft: "V4_CHILD_FOLLOWUP",
        draft_attachments: &[],
        model: &m,
        context_limit: Some(128_000),
        output_limit: Some(4_096),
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
        supports_image_input: true,
        current_user_sequence: None,
    });
    let marker = format_turn_failed_marker(Some("rate_limit <429> & \"retry\"\nnow"));
    assert!(marker.contains("reason=\"rate_limit &lt;429&gt; &amp; &quot;retry&quot; now\""));
    assert!(
        assembled
            .request
            .items
            .iter()
            .filter_map(user_text_of)
            .any(|t| t == "V4_CHILD_ORIGINAL_TASK")
    );
    assert!(
        assembled
            .request
            .items
            .iter()
            .filter_map(user_text_of)
            .any(|t| t == marker)
    );
    assert!(assembled.request.items.iter().any(|item| matches!(
        item,
        ModelItem::ToolResult { call_id, content, .. }
        if call_id == "sub-read-ok" && content == "CARGO_TOML_READ_OK"
    )));

    let _ = std::fs::remove_dir_all(&ws);
}

/// V10（实网 DeepSeek 验证）：直接读取本工作区隔离库中由 CLI 创建的真实会话（V5 失败轮会话、V8 压缩会话），
/// 调用 `assemble_btw_context` 装配真实 `/btw` 上下文并经默认 DeepSeek 模型流式问答验证。
///
/// 运行方式：
///   VERIFY_DB=<worktree_db> VERIFY_WS=<workspace> VERIFY_V5_SID=<sid> VERIFY_V8_SID=<sid> \
///     cargo test --test restart_context_btw_verify verify_v10_live_btw_deepseek_on_worktree_cli_sessions -- --ignored --nocapture
#[tokio::test]
#[ignore]
async fn verify_v10_live_btw_deepseek_on_worktree_cli_sessions() {
    let db_path = std::env::var("VERIFY_DB").expect("VERIFY_DB");
    let ws = PathBuf::from(std::env::var("VERIFY_WS").expect("VERIFY_WS"));
    let v5_sid = std::env::var("VERIFY_V5_SID").expect("VERIFY_V5_SID");
    let v8_sid = std::env::var("VERIFY_V8_SID").expect("VERIFY_V8_SID");

    let db = Database::open(Path::new(&db_path)).expect("open worktree db");
    let ai_path = lx_tui::config::ai::ai_config_path().expect("ai config path");
    let ai_settings = lx_tui::config::ai::connect::load_runtime_ai(&ai_path)
        .expect("load runtime ai")
        .expect("ai settings");
    let target = lx_tui::chat::agent::exec::cli::resolve_model_target(&ai_settings, None, None)
        .expect("resolve default deepseek model");
    println!(
        "Resolved default model: {}/{} (transport={}, context_limit={:?})",
        target.provider, target.model, target.transport, target.context_limit
    );
    let model = target.snapshot();
    let mcp = McpToolSnapshot::default();
    let sandbox = SandboxSettings::default();
    let btw_request =
        |ctx: &lx_tui::chat::agent_loop::ModelContext| lx_tui::chat::events::ChatRequest {
            turns: Vec::new(),
            items: ctx.items().to_vec(),
            model: model.clone(),
            variant_params: target.variant_params.clone(),
            purpose: lx_tui::chat::events::RequestPurpose::Btw,
            system_prompt: Some(lx_tui::chat::prompt::btw_system_prompt(None)),
            tools: std::sync::Arc::new(lx_tui::chat::tools::turn_tools_for_btw(&mcp)),
            cache: Default::default(),
        };

    // 1. V5 会话（含 failed timeout 轮次 + 后续 resume 轮次）上的真实 `/btw` 提问
    let v5_anchors = db.qa_anchors(&ws, &v5_sid).expect("v5 anchors");
    let v5_last = v5_anchors.last().expect("v5 last anchor");
    let v5_q = "Without calling any tools, tell me: (1) how many user questions exist in the main conversation so far, (2) what TOKEN-V5-* token was mentioned in the first question, and (3) did the first assistant turn fail with timeout?";
    let v5_acc = db
        .accept_btw_batch(
            &ws,
            &v5_sid,
            &v5_last.message_id,
            "v10-live-v5",
            &format!("v10-op-v5-{}", std::process::id()),
            v5_q,
            &[BtwTargetSpec::default_assistant(model.clone())],
        )
        .expect("accept v5 btw");
    let v5_start = db
        .start_btw_recipient(&ws, &v5_acc.recipients[0].id)
        .expect("start v5 btw")
        .expect("claim v5 btw");
    let v5_ctx = assemble_btw_context(BtwContextInput {
        database: &db,
        workspace: &ws,
        workspace_root: Some(&ws),
        mention_root: Some(&ws),
        parent_session_id: &v5_sid,
        qa_anchor_id: &v5_last.message_id,
        child_session_id: &v5_start.child_session_id,
        current_user_message_id: &v5_start.user_message_id,
        question: v5_q,
        answerer_label: "lx",
        references: &[],
        model: &model,
        variant_params: target.variant_params.clone(),
        cwd: &ws,
        context_limit: target.context_limit,
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("assemble v5 btw");
    let v5_ref = v5_ctx
        .items()
        .iter()
        .filter_map(user_text_of)
        .find(|t| t.contains("<btw-context "))
        .expect("v5 btw xml");
    assert!(!v5_ref.contains("<btw-context-truncated"));
    assert!(v5_ref.contains("TOKEN-V5-FAILED-ALPHA"));
    assert!(v5_ref.contains("[status: failed (timeout)]"));

    let (_tx1, rx1) = lx_tui::chat::client::uncancellable();
    let mut v5_reply = String::new();
    let v5_out = lx_tui::chat::client::run_stream(
        &target.transport,
        &target.base_url,
        Some(&target.api_key),
        Duration::from_secs(90),
        btw_request(&v5_ctx),
        rx1,
        |deltas| {
            for delta in deltas {
                if let ChatDelta::Part(part) = delta
                    && part.kind == PartKind::Text
                {
                    v5_reply.push_str(&part.text);
                }
            }
        },
    )
    .await;
    println!(
        "=== V10.1 BTW on V5 session ({v5_sid}) ===\nstop={:?}\nreply:\n{v5_reply}\n",
        v5_out.stop
    );
    assert!(matches!(v5_out.stop, StopReason::Complete));
    assert!(v5_reply.contains('2') || v5_reply.to_ascii_lowercase().contains("two"));
    assert!(v5_reply.contains("TOKEN-V5-FAILED-ALPHA"));
    assert!(v5_reply.to_ascii_lowercase().contains("timeout"));

    // 2. V8 会话（含活跃 compact 检查点，覆盖 complete + failed + interrupted 三轮）上的真实 `/btw` 提问
    let v8_anchors = db.qa_anchors(&ws, &v8_sid).expect("v8 anchors");
    let v8_last = v8_anchors.last().expect("v8 last anchor");
    let v8_q = "Without calling any tools, list the TOKEN-V8-* tokens visible from the compacted main conversation summary.";
    let v8_acc = db
        .accept_btw_batch(
            &ws,
            &v8_sid,
            &v8_last.message_id,
            "v10-live-v8",
            &format!("v10-op-v8-{}", std::process::id()),
            v8_q,
            &[BtwTargetSpec::default_assistant(model.clone())],
        )
        .expect("accept v8 btw");
    let v8_start = db
        .start_btw_recipient(&ws, &v8_acc.recipients[0].id)
        .expect("start v8 btw")
        .expect("claim v8 btw");
    let v8_ctx = assemble_btw_context(BtwContextInput {
        database: &db,
        workspace: &ws,
        workspace_root: Some(&ws),
        mention_root: Some(&ws),
        parent_session_id: &v8_sid,
        qa_anchor_id: &v8_last.message_id,
        child_session_id: &v8_start.child_session_id,
        current_user_message_id: &v8_start.user_message_id,
        question: v8_q,
        answerer_label: "lx",
        references: &[],
        model: &model,
        variant_params: target.variant_params.clone(),
        cwd: &ws,
        context_limit: target.context_limit,
        mcp: &mcp,
        sandbox: &sandbox,
        remote: None,
    })
    .expect("assemble v8 btw");
    let v8_ref = v8_ctx
        .items()
        .iter()
        .filter_map(user_text_of)
        .find(|t| t.contains("<btw-context "))
        .expect("v8 btw xml");
    assert!(v8_ref.contains("<compact-summary "));
    assert!(v8_ref.contains("TOKEN-V8-FAILED-TIMEOUT"));
    assert!(v8_ref.contains("TOKEN-V8-INTERRUPTED-CRASHTEST"));

    let (_tx2, rx2) = lx_tui::chat::client::uncancellable();
    let mut v8_reply = String::new();
    let v8_out = lx_tui::chat::client::run_stream(
        &target.transport,
        &target.base_url,
        Some(&target.api_key),
        Duration::from_secs(90),
        btw_request(&v8_ctx),
        rx2,
        |deltas| {
            for delta in deltas {
                if let ChatDelta::Part(part) = delta
                    && part.kind == PartKind::Text
                {
                    v8_reply.push_str(&part.text);
                }
            }
        },
    )
    .await;
    println!(
        "=== V10.2 BTW on V8 compacted session ({v8_sid}) ===\nstop={:?}\nreply:\n{v8_reply}\n",
        v8_out.stop
    );
    assert!(matches!(v8_out.stop, StopReason::Complete));
    assert!(v8_reply.contains("TOKEN-V8-COMPLETE"));
    assert!(v8_reply.contains("TOKEN-V8-FAILED-TIMEOUT"));
    assert!(v8_reply.contains("TOKEN-V8-INTERRUPTED-CRASHTEST"));
}
