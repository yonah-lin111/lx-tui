//! fork 持久化测试：边界复制、空 fork、streaming 拒绝、检查点/模型切换与图片路径。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;

use super::*;
use crate::db::chat::{
    ChatPart, CompactCommit, ModelSnapshot, ModelSwitchCommit, RecapCommit, ToolCallResult,
    TurnCommitted, TurnOutcome, Usage,
};

fn temp_paths(label: &str) -> (PathBuf, PathBuf) {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let suffix = format!(
        "{label}-{nanos:x}-{}",
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let root = std::env::temp_dir().join(format!("lx-fork-test-{suffix}"));
    (root.join("db").join("lx.db"), root.join("workspace"))
}

fn database(label: &str) -> (Database, PathBuf) {
    let (db_path, workspace) = temp_paths(label);
    let database = Database::open(&db_path).expect("database opens");
    database
        .trust_workspace(&workspace, "workspace")
        .expect("trust");
    (database, workspace)
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "example".into(),
        model: "example-chat".into(),
        variant: Some("high".into()),
    }
}

fn text_part(content: &str) -> ChatPart {
    ChatPart {
        position: 0,
        kind: "text".into(),
        content: content.into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    }
}

fn complete_turn(
    database: &Database,
    workspace: &Path,
    existing: Option<&str>,
    question: &str,
    answer: &str,
    usage: Usage,
) -> TurnCommitted {
    let committed = database
        .begin_turn(workspace, existing, question, &model())
        .expect("begin turn");
    database
        .finish(
            workspace,
            &committed.assistant_message_id,
            &[text_part(answer)],
            &TurnOutcome::Complete {
                stop_reason: Some("end_turn".into()),
            },
            usage,
        )
        .expect("finish turn");
    committed
}

fn count_rows(database: &Database, table: &str, session_id: &str) -> i64 {
    database
        .conn
        .query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE session_id = ?1"),
            params![session_id],
            |row| row.get(0),
        )
        .expect("count")
}

#[test]
fn fork_before_second_user_message_copies_first_turn() {
    let (database, workspace) = database("before-second");
    let first = complete_turn(
        &database,
        &workspace,
        None,
        "first question",
        "first answer",
        Usage {
            input: Some(10),
            output: Some(5),
            ..Default::default()
        },
    );
    let ticket = database
        .begin_tool_call(
            &workspace,
            &first.session_id,
            &first.assistant_message_id,
            "call-1",
            "read_file",
            r#"{"path":"a.txt"}"#,
        )
        .expect("tool");
    assert_eq!(ticket.position, 1);
    let second = complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "second question",
        "second answer",
        Usage::default(),
    );

    let forked = database
        .fork_chat_session(&workspace, &first.session_id, Some(&second.user_message_id))
        .expect("fork");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("session exists");
    assert_eq!(messages.len(), 2, "只复制第二轮用户消息之前的两条");
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[1].role, "assistant");
    assert_ne!(messages[0].external_id, first.user_message_id);
    assert_ne!(messages[1].external_id, first.assistant_message_id);
    assert_eq!(messages[0].parts[0].content, "first question");
    assert_eq!(messages[1].parts[0].content, "first answer");
    assert_eq!(messages[1].tools.len(), 1, "工具调用随消息复制");
    assert_eq!(messages[1].tools[0].call_id, "call-1");
    assert_eq!(forked.restore_text.as_deref(), Some("second question"));

    let sessions = database
        .list_chat_sessions(&workspace, 0, 10)
        .expect("list");
    let fork = sessions
        .iter()
        .find(|session| session.external_id == forked.session_id)
        .expect("fork session");
    assert_eq!(fork.title, "first question (fork #1)");
    assert_eq!(fork.total_input_tokens, 10);
    assert_eq!(fork.total_output_tokens, 5);

    let source = database
        .load_chat_session(&workspace, &first.session_id)
        .expect("load source")
        .expect("source exists");
    assert_eq!(source.len(), 4, "源会话保持四行");
    assert_eq!(
        count_rows(&database, "agent_turn_file_scope", &forked.session_id),
        0,
        "fork 不继承文件撤销 scope"
    );
    assert_eq!(
        count_rows(&database, "agent_file_mutation", &forked.session_id),
        0
    );
}

#[test]
fn fork_full_session_copies_all_messages() {
    let (database, workspace) = database("full");
    let first = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    let forked = database
        .fork_chat_session(&workspace, &first.session_id, None)
        .expect("fork");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("exists");
    assert_eq!(messages.len(), 4);
    assert!(forked.restore_text.is_none());
}

#[test]
fn fork_first_message_creates_empty_session() {
    let (database, workspace) = database("empty");
    let first = complete_turn(
        &database,
        &workspace,
        None,
        "only question",
        "only answer",
        Usage::default(),
    );
    let forked = database
        .fork_chat_session(&workspace, &first.session_id, Some(&first.user_message_id))
        .expect("fork");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("fork session exists");
    assert!(messages.is_empty(), "第一条消息之前允许空 fork");
    assert_eq!(forked.restore_text.as_deref(), Some("only question"));
}

#[test]
fn fork_rejects_missing_or_non_chat_boundary() {
    let (database, workspace) = database("bad-boundary");
    let first = complete_turn(&database, &workspace, None, "q", "a", Usage::default());
    assert!(matches!(
        database.fork_chat_session(&workspace, &first.session_id, Some("missing")),
        Err(DbError::ForkBoundaryMissing)
    ));
    assert!(matches!(
        database.fork_chat_session(
            &workspace,
            &first.session_id,
            Some(&first.assistant_message_id)
        ),
        Err(DbError::ForkBoundaryMissing)
    ));
}

#[test]
fn fork_rejects_streaming_source() {
    let (database, workspace) = database("streaming");
    let committed = database
        .begin_turn(&workspace, None, "in flight", &model())
        .expect("begin");
    assert!(matches!(
        database.fork_chat_session(&workspace, &committed.session_id, None),
        Err(DbError::SessionBusy)
    ));
}

#[test]
fn fork_copies_only_checkpoints_before_boundary() {
    let (database, workspace) = database("checkpoint");
    let first = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: first.session_id.clone(),
                expected_revision: revision,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 1,
                summary_text: "summary 1".into(),
                model_label: "M".into(),
                operation_id: "op-1".into(),
            },
        )
        .expect("compact 1");
    let second = complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: first.session_id.clone(),
                expected_revision: revision,
                base_checkpoint_id: Some("first".into()),
                start_sequence: 0,
                end_sequence: 3,
                summary_text: "summary 2".into(),
                model_label: "M".into(),
                operation_id: "op-2".into(),
            },
        )
        .expect("compact 2");

    let forked = database
        .fork_chat_session(&workspace, &first.session_id, Some(&second.user_message_id))
        .expect("fork");
    let checkpoints = database
        .compact_checkpoints(&workspace, &forked.session_id)
        .expect("checkpoints");
    assert_eq!(checkpoints.len(), 1, "只复制 end_sequence 在边界内的检查点");
    assert_eq!(checkpoints[0].end_sequence, 1);
    assert_ne!(checkpoints[0].operation_id, "op-1");
    assert_eq!(checkpoints[0].state, "active");
}

#[test]
fn fork_normalizes_parent_subagent_report_rows() {
    let (database, workspace) = database("subagent-report");
    let first = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let checkpoint = database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: first.session_id.clone(),
                expected_revision: revision,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 1,
                summary_text: "summary".into(),
                model_label: "M".into(),
                operation_id: "op-1".into(),
            },
        )
        .expect("compact")
        .checkpoint;
    let report_json = r#"[{"agent_id":"agent-1","title":"work"}]"#;
    database
        .conn
        .execute(
            "UPDATE agent_message SET subagent_report_json = ?1 WHERE external_id = ?2",
            params![report_json, first.user_message_id],
        )
        .expect("mark report");

    let committed = database
        .begin_subagent_turn_with_options(
            &workspace,
            &first.session_id,
            None,
            None,
            crate::chat::agent::AgentRole::Explorer,
            "inspect",
            "follow up",
            &[crate::db::chat::PersistedInputItem::Text {
                text: "follow up".into(),
            }],
            &model(),
            None,
            None,
            None,
            true,
            &None,
        )
        .expect("forked subagent");
    let messages = database
        .load_chat_session(&workspace, &committed.child_session_id)
        .expect("load")
        .expect("exists");
    assert!(
        messages[0].subagent_reports.is_none(),
        "子会话不得继承父会话的子 agent 汇报卡片"
    );
    assert_eq!(
        messages[0].parts[0].content, "q1",
        "汇报正文仍需保留在子会话历史中"
    );
    assert_eq!(messages[2].parts[0].content, "follow up");
    assert!(
        messages[2].sequence > checkpoint.sequence,
        "fork 后首条新消息的 sequence 必须大于已复制的检查点 sequence"
    );
}

#[test]
fn fork_copies_model_switches_before_boundary() {
    let (database, workspace) = database("switch");
    let first = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let committed = database
        .record_model_switch(
            &workspace,
            &ModelSwitchCommit {
                session_id: first.session_id.clone(),
                model: ModelSnapshot {
                    provider: "example2".into(),
                    model: "example-chat-2".into(),
                    variant: None,
                },
                from_label: Some("Example".into()),
                to_label: "Example 2".into(),
                updated_sources: vec!["AGENTS.md".into()],
                injected_prompt: "<system-update>model</system-update>".into(),
                cwd: None,
                to_identity: crate::chat::agent::ModelIdentity {
                    display_name: "Example 2".into(),
                    provider_id: "example2".into(),
                    model_id: "example-chat-2".into(),
                    variant: None,
                    supports_image_input: false,
                },
            },
        )
        .expect("switch")
        .expect("switch record");
    let second = complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    let forked = database
        .fork_chat_session(&workspace, &first.session_id, Some(&second.user_message_id))
        .expect("fork");
    let switches = database
        .model_switches(&workspace, &forked.session_id)
        .expect("switches");
    assert_eq!(switches.len(), 1);
    assert_eq!(switches[0].to_provider, "example2");
    assert_ne!(switches[0].id, committed.id, "fork 的记录必须使用新 id");
    assert_eq!(switches[0].sequence, committed.sequence);
}

#[test]
fn fork_remaps_checkpoint_base_ids() {
    let (database, workspace) = database("checkpoint-base");
    let first = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    let first_checkpoint = database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: first.session_id.clone(),
                expected_revision: revision,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 1,
                summary_text: "summary 1".into(),
                model_label: "M".into(),
                operation_id: "op-1".into(),
            },
        )
        .expect("compact 1")
        .checkpoint;
    let second = complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    let revision = database
        .session_revision(&first.session_id)
        .expect("revision");
    database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: first.session_id.clone(),
                expected_revision: revision,
                base_checkpoint_id: Some(first_checkpoint.id.clone()),
                start_sequence: 0,
                end_sequence: 3,
                summary_text: "summary 2".into(),
                model_label: "M".into(),
                operation_id: "op-2".into(),
            },
        )
        .expect("compact 2");
    let third = complete_turn(
        &database,
        &workspace,
        Some(&first.session_id),
        "q3",
        "a3",
        Usage::default(),
    );
    let forked = database
        .fork_chat_session(&workspace, &first.session_id, Some(&third.user_message_id))
        .expect("fork");
    let checkpoints = database
        .compact_checkpoints(&workspace, &forked.session_id)
        .expect("checkpoints");
    assert_eq!(checkpoints.len(), 2);
    assert_eq!(checkpoints[0].base_checkpoint_id, None);
    assert_eq!(
        checkpoints[1].base_checkpoint_id.as_deref(),
        Some(checkpoints[0].id.as_str()),
        "base_checkpoint_id 必须重映射到 fork 内的新检查点"
    );
    assert_ne!(checkpoints[1].operation_id, "op-2");
    assert!(!second.user_message_id.is_empty());
}

#[test]
fn fork_copies_attachments() {
    let (database, workspace) = database("attachments");
    let committed = database
        .begin_turn_with_attachments(
            &workspace,
            None,
            "q with file",
            &[crate::db::chat::MessageAttachmentInput {
                kind: crate::db::chat::MessageAttachmentKind::File,
                label: "a.txt".into(),
                marker_start: Some(0),
                marker_end: Some(5),
                source_path: Some("/tmp/a.txt".into()),
                mime: None,
                width: None,
                height: None,
            }],
            &model(),
        )
        .expect("begin with attachment");
    database
        .finish(
            &workspace,
            &committed.assistant_message_id,
            &[text_part("answer")],
            &TurnOutcome::Complete {
                stop_reason: Some("end_turn".into()),
            },
            Usage::default(),
        )
        .expect("finish");
    let forked = database
        .fork_chat_session(&workspace, &committed.session_id, None)
        .expect("fork");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("exists");
    assert_eq!(messages[0].attachments.len(), 1);
    assert_eq!(messages[0].attachments[0].label, "a.txt");
    assert_eq!(
        messages[0].attachments[0].source_path.as_deref(),
        Some("/tmp/a.txt")
    );
}

#[test]
fn fork_copies_recaps_with_remapped_message_ids() {
    let (database, workspace) = database("recaps");
    let committed = complete_turn(
        &database,
        &workspace,
        None,
        "question",
        "answer",
        Usage::default(),
    );
    database
        .commit_recap(
            &workspace,
            &RecapCommit {
                session_id: committed.session_id.clone(),
                message_id: committed.assistant_message_id.clone(),
                summary: "summary".into(),
                next_action: "next".into(),
                model: model(),
                model_label: "Model".into(),
                end_turn: 0,
                end_sequence: committed.assistant_sequence,
            },
        )
        .expect("recap");
    let forked = database
        .fork_chat_session(&workspace, &committed.session_id, None)
        .expect("fork");
    let recaps = database
        .load_recaps(&workspace, &forked.session_id)
        .expect("load recaps");
    assert_eq!(recaps.len(), 1);
    assert_ne!(recaps[0].message_id, committed.assistant_message_id);
    assert_eq!(recaps[0].summary, "summary");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("exists");
    assert!(
        messages
            .iter()
            .any(|message| message.external_id == recaps[0].message_id),
        "recap 必须挂到 fork 后的新 assistant 消息"
    );
}

#[test]
fn fork_rewrites_managed_image_prefix() {
    let rewrite = Some((
        "/root/session/source/image".to_string(),
        "/root/session/target/image".to_string(),
    ));
    assert_eq!(
        super::rewrite("/root/session/source/image/a.png", &rewrite),
        "/root/session/target/image/a.png"
    );
    assert_eq!(
        super::rewrite("/workspace/photo.png", &rewrite),
        "/workspace/photo.png"
    );
    assert_eq!(
        super::rewrite("/root/session/source/image/a.png", &None),
        "/root/session/source/image/a.png"
    );
    let win_rewrite = Some((
        "C:\\sessions\\source\\image".to_string(),
        "C:\\sessions\\target\\image".to_string(),
    ));
    assert_eq!(
        super::rewrite(
            r#"{"path":"C:\\sessions\\source\\image\\a.png"}"#,
            &win_rewrite
        ),
        r#"{"path":"C:\\sessions\\target\\image\\a.png"}"#
    );
}

#[test]
fn fork_title_increments_existing_suffix() {
    assert_eq!(fork_title("Work"), "Work (fork #1)");
    assert_eq!(fork_title("Work (fork #1)"), "Work (fork #2)");
    assert_eq!(fork_title("Work (fork #9)"), "Work (fork #10)");
    assert_eq!(fork_title("Work (fork #x)"), "Work (fork #x) (fork #1)");
    assert_eq!(fork_title(""), "Session (fork #1)");
}

/// v34：fork 复制整轮吞吐、增量上下文与工具模型可见文本。
#[test]
fn fork_copies_turn_stats_context_and_tool_model_output() {
    let (database, workspace) = database("v34-copy");
    let committed = database
        .begin_turn(&workspace, None, "question", &model())
        .expect("begin");
    database
        .set_user_message_turn_context(
            &workspace,
            &committed.user_message_id,
            Some("<turn_context/>"),
        )
        .expect("context");
    let ticket = database
        .begin_tool_call(
            &workspace,
            &committed.session_id,
            &committed.assistant_message_id,
            "call-v34",
            "read",
            "{\"path\":\"a\"}",
        )
        .expect("tool");
    database
        .mark_tool_running(&workspace, &ticket)
        .expect("running");
    database
        .finish_tool_call(
            &workspace,
            &ticket,
            &ToolCallResult::completed(Some("{\"content\":\"raw\"}".into()))
                .with_model_output("read a\nline"),
        )
        .expect("finish tool");
    database
        .finish_with_billing_and_stats(
            &workspace,
            &committed.assistant_message_id,
            Some(&[ChatPart {
                position: 1,
                ..text_part("answer")
            }]),
            &TurnOutcome::Complete {
                stop_reason: Some("end_turn".into()),
            },
            Usage::default(),
            Usage::default(),
            crate::db::chat::TurnStats {
                output_tokens: Some(11),
                decode_ms: Some(700),
                duration_ms: Some(2500),
            },
        )
        .expect("finish");
    let forked = database
        .fork_chat_session(&workspace, &committed.session_id, None)
        .expect("fork");
    let messages = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load")
        .expect("forked session");
    assert_eq!(messages[0].turn_context.as_deref(), Some("<turn_context/>"));
    assert_eq!(messages[1].turn_stats.output_tokens, Some(11));
    assert_eq!(messages[1].turn_stats.decode_ms, Some(700));
    assert_eq!(messages[1].turn_stats.duration_ms, Some(2500));
    assert_eq!(
        messages[1].tools[0].model_output.as_deref(),
        Some("read a\nline")
    );
}

/// 子 agent 继承父历史时按清洗契约清空吞吐统计列，保留 `turn_context` 与 `model_output`。
#[test]
fn subagent_history_clone_clears_turn_stats_but_keeps_context() {
    let (database, workspace) = database("subagent-clone");
    let committed = database
        .begin_turn(&workspace, None, "question", &model())
        .expect("begin");
    database
        .set_user_message_turn_context(
            &workspace,
            &committed.user_message_id,
            Some("<turn_context/>"),
        )
        .expect("context");
    let ticket = database
        .begin_tool_call(
            &workspace,
            &committed.session_id,
            &committed.assistant_message_id,
            "call-sub",
            "read",
            "{\"path\":\"a\"}",
        )
        .expect("tool");
    database
        .mark_tool_running(&workspace, &ticket)
        .expect("running");
    database
        .finish_tool_call(
            &workspace,
            &ticket,
            &ToolCallResult::completed(Some("{\"content\":\"raw\"}".into()))
                .with_model_output("read a\nline"),
        )
        .expect("finish tool");
    database
        .finish_with_billing_and_stats(
            &workspace,
            &committed.assistant_message_id,
            Some(&[ChatPart {
                position: 1,
                ..text_part("answer")
            }]),
            &TurnOutcome::Complete {
                stop_reason: Some("end_turn".into()),
            },
            Usage {
                input: Some(100),
                output: Some(11),
                ..Usage::default()
            },
            Usage::default(),
            crate::db::chat::TurnStats {
                output_tokens: Some(11),
                decode_ms: Some(700),
                duration_ms: Some(2500),
            },
        )
        .expect("finish");
    let spawned = database
        .begin_subagent_turn_with_full_options(
            &workspace,
            &committed.session_id,
            None,
            None,
            crate::chat::agent::AgentRole::Executor,
            "Task",
            "follow up",
            &[crate::db::chat::PersistedInputItem::Text {
                text: "follow up".into(),
            }],
            &model(),
            None,
            None,
            None,
            true,
            None,
            Some(1),
            &None,
        )
        .expect("spawn");
    let child_messages = database
        .load_chat_session(&workspace, &spawned.child_session_id)
        .expect("load child")
        .expect("child exists");
    assert_eq!(
        child_messages[0].turn_context.as_deref(),
        Some("<turn_context/>")
    );
    assert_eq!(child_messages[1].input_tokens, None);
    assert_eq!(child_messages[1].output_tokens, None);
    assert_eq!(child_messages[1].turn_stats.output_tokens, None);
    assert_eq!(child_messages[1].turn_stats.decode_ms, None);
    assert_eq!(child_messages[1].turn_stats.duration_ms, None);
    assert_eq!(
        child_messages[1].tools[0].model_output.as_deref(),
        Some("read a\nline")
    );
}

#[test]
fn fork_copies_hook_events_and_usage_cards_within_boundary_without_billing() {
    let (database, workspace) = database("hooks-usage-fork");
    let t1 = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    // 在轮次 1 写入一条按消息绑定的 hook 事件、一条独立 sequence hook 事件，以及一条 usage 卡片。
    database
        .conn
        .execute(
            r#"INSERT INTO agent_hook_event
               (external_id, session_id, sequence, event_name, handler_type, source, source_label,
                status, status_message, summary_text, entries_json, injected_context, visible,
                duration_ms, created_at_ms, message_id, step_position, detail_json)
               VALUES
               ('hk-msg-1', ?1, 1, 'PostToolUse', 'command', 'repo', 'lint', 'completed', NULL,
                'lint ok', '[]', 'hook-ctx-1', 1, 12, 100, ?2, 0, NULL),
               ('hk-seq-1', ?1, 2, 'SessionStart', 'command', 'user', 'init', 'completed', NULL,
                'init ok', '[]', NULL, 1, 5, 101, NULL, NULL, NULL)"#,
            rusqlite::params![t1.session_id, t1.assistant_message_id],
        )
        .expect("insert hooks before boundary");
    database
        .conn
        .execute(
            r#"INSERT INTO agent_message_usage
               (external_id, session_id, message_id, payload_json, end_turn, end_sequence, created_at_ms)
               VALUES ('uc-1', ?1, ?2, '{}', 0, 1, 105)"#,
            rusqlite::params![t1.session_id, t1.assistant_message_id],
        )
        .expect("insert usage card before boundary");

    let t2 = complete_turn(
        &database,
        &workspace,
        Some(&t1.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    // 轮次 2（边界之后）的 hook 事件与 usage 卡绝不能泄漏进 before-t2 分叉。
    database
        .conn
        .execute(
            r#"INSERT INTO agent_hook_event
               (external_id, session_id, sequence, event_name, handler_type, source, source_label,
                status, status_message, summary_text, entries_json, injected_context, visible,
                duration_ms, created_at_ms, message_id, step_position, detail_json)
               VALUES ('hk-after', ?1, 5, 'Stop', 'command', 'repo', 'after', 'completed', NULL,
                'after', '[]', 'after-fork-only', 1, 1, 200, ?2, 0, NULL)"#,
            rusqlite::params![t1.session_id, t2.assistant_message_id],
        )
        .expect("insert hook after boundary");
    database
        .conn
        .execute(
            r#"INSERT INTO agent_message_usage
               (external_id, session_id, message_id, payload_json, end_turn, end_sequence, created_at_ms)
               VALUES ('uc-after', ?1, ?2, '{}', 1, 4, 205)"#,
            rusqlite::params![t1.session_id, t2.assistant_message_id],
        )
        .expect("insert usage card after boundary");

    let forked = database
        .fork_chat_session(&workspace, &t1.session_id, Some(&t2.user_message_id))
        .expect("fork before t2");

    let forked_msgs = database
        .load_chat_session(&workspace, &forked.session_id)
        .expect("load msgs")
        .expect("exists");
    let new_asst_id = &forked_msgs[1].external_id;

    let hooks = database
        .load_hook_events(&workspace, &forked.session_id)
        .expect("load forked hooks");
    assert_eq!(hooks.len(), 2, "应仅复制边界前两条 hook 事件: {hooks:?}");
    assert_eq!(hooks[0].message_id.as_deref(), Some(new_asst_id.as_str()));
    assert_eq!(hooks[1].message_id, None);
    assert!(hooks.iter().all(|h| h.id != "hk-msg-1"));

    let cards = database
        .load_usage_cards(&workspace, &forked.session_id)
        .expect("load forked usage cards");
    assert_eq!(cards.len(), 1, "应仅复制边界前一张 usage 卡");
    assert_eq!(cards[0].message_id, *new_asst_id);
    assert_ne!(cards[0].id, "uc-1");

    let billable: i64 = database
        .conn
        .query_row(
            "SELECT COUNT(*) FROM usage_log WHERE session_id = ?1",
            rusqlite::params![forked.session_id],
            |r| r.get(0),
        )
        .expect("usage_log count");
    assert_eq!(billable, 0, "fork 不得向 usage_log 写入任何计费记录");
}

#[test]
fn fork_excludes_late_checkpoint_created_after_boundary_even_when_end_seq_is_earlier() {
    let (database, workspace) = database("late-checkpoint");
    let t1 = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let t2 = complete_turn(
        &database,
        &workspace,
        Some(&t1.session_id),
        "q2",
        "a2",
        Usage::default(),
    );
    // 在 t2 之后（sequence = 4 >= t2.user_sequence = 2）写入一张 end_sequence = 1 的晚到检查点/报告卡。
    let rev = database.session_revision(&t1.session_id).expect("revision");
    database
        .commit_compact(
            &workspace,
            &CompactCommit {
                session_id: t1.session_id.clone(),
                expected_revision: rev,
                base_checkpoint_id: None,
                start_sequence: 0,
                end_sequence: 1,
                summary_text: "late-summary-after-t2".into(),
                model_label: "M".into(),
                operation_id: "late-op".into(),
            },
        )
        .expect("commit late compact");

    let forked = database
        .fork_chat_session(&workspace, &t1.session_id, Some(&t2.user_message_id))
        .expect("fork before t2");
    let cps = database
        .compact_checkpoints(&workspace, &forked.session_id)
        .expect("checkpoints");
    assert!(
        cps.is_empty(),
        "创建 sequence 晚于分叉点的检查点绝不能泄漏进更早的分叉: {cps:?}"
    );
}

#[test]
fn fork_preserves_plan_work_mode_and_isolates_reviews_and_turn_cursors() {
    let (database, workspace) = database("plan-mode-fork");
    let t1 = complete_turn(&database, &workspace, None, "q1", "a1", Usage::default());
    let snap = database
        .set_session_work_mode(
            &t1.session_id,
            crate::chat::work_mode::WorkMode::Plan,
            Some(&["docs/feature/x/design.md".into()]),
            true,
        )
        .expect("enter plan");
    let review = crate::chat::work_mode::BuildReviewRequest::new(
        t1.session_id.clone(),
        "rev-src".into(),
        snap.epoch,
        "Plan".into(),
        crate::chat::work_mode::ReviewBody::Proposal {
            text: "Do X".into(),
        },
    );
    database.create_build_review(&review).expect("review");
    database
        .upsert_turn_compact_cursor(&crate::db::chat::compact::TurnCompactCursor {
            id: "cur-1".into(),
            session_id: t1.session_id.clone(),
            assistant_message_id: t1.assistant_message_id.clone(),
            covered_position: 0,
            base_checkpoint_id: None,
            operation_id: "cur-op-1".into(),
            summary_text: "transient".into(),
            model_label: "M".into(),
            created_at_ms: 100,
        })
        .expect("cursor");

    let forked = database
        .fork_chat_session(&workspace, &t1.session_id, None)
        .expect("fork plan session");
    let wm = database
        .session_work_mode(&forked.session_id)
        .expect("forked work mode");
    assert_eq!(wm.mode, crate::chat::work_mode::WorkMode::Plan);
    assert_eq!(wm.epoch, 0);
    assert!(wm.bound_docs.is_empty(), "分支不继承源绑定文档授权");
    assert!(wm.pending_review.is_none(), "分支不继承源待批提案");

    let cursor_count: i64 = database
        .conn
        .query_row(
            "SELECT COUNT(*) FROM agent_turn_compact_cursor WHERE session_id = ?1",
            rusqlite::params![forked.session_id],
            |r| r.get(0),
        )
        .expect("cursor count");
    assert_eq!(cursor_count, 0, "分支不得复制临时压缩游标");
}

#[test]
fn fork_selected_managed_images_copies_only_prefix_and_fails_cleanly_on_missing() {
    let root = std::env::temp_dir().join(format!("lx-fork-img-sel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let src_dir = crate::platform::session_image_dir(&root, "sess-src");
    std::fs::create_dir_all(&src_dir).expect("mkdir");
    std::fs::write(src_dir.join("before.png"), b"png-before").expect("before");
    std::fs::write(src_dir.join("after.png"), b"png-after").expect("after");

    let copied = crate::platform::fork_selected_session_images_in(
        &root,
        "sess-src",
        "sess-dst-ok",
        &["before.png".to_string()],
    )
    .expect("copy selected");
    assert!(copied);
    let dst_dir = crate::platform::session_image_dir(&root, "sess-dst-ok");
    assert!(dst_dir.join("before.png").is_file());
    assert!(
        !dst_dir.join("after.png").exists(),
        "边界之后的图片绝不能被误带入分支"
    );

    // 缺失任一被引用图片时必须报错并清理已创建的目标目录。
    let err = crate::platform::fork_selected_session_images_in(
        &root,
        "sess-src",
        "sess-dst-fail",
        &["before.png".to_string(), "missing.png".to_string()],
    );
    assert!(err.is_err());
    assert!(
        !crate::platform::session_image_dir(&root, "sess-dst-fail").exists(),
        "复制失败后必须清理残留目标图片目录"
    );
    let _ = std::fs::remove_dir_all(&root);
}
