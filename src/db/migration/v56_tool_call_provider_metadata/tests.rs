//! v56 迁移单元测试：验证 `agent_tool_call.provider_metadata_json` 升级与幂等性。

use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v55_upgrades_to_v56_and_adds_provider_metadata_json_column() {
    let mut db = Database::open_in_memory().expect("open in memory");
    // 构造 v55 形态的 `agent_tool_call`（不含 provider_metadata_json 列）。
    db.conn
        .execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE agent_tool_call;
             CREATE TABLE agent_tool_call (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 external_id TEXT NOT NULL UNIQUE,
                 session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                 message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
                 call_id TEXT NOT NULL,
                 position INTEGER NOT NULL DEFAULT 0 CHECK (position >= 0),
                 namespace TEXT,
                 name TEXT NOT NULL,
                 arguments_json TEXT NOT NULL DEFAULT '{}',
                 status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'completed', 'failed', 'cancelled')),
                 result_json TEXT,
                 error_text TEXT,
                 started_at_ms INTEGER NOT NULL,
                 completed_at_ms INTEGER,
                 duration_ms INTEGER CHECK (duration_ms >= 0),
                 UNIQUE(session_id, call_id)
             );
             PRAGMA foreign_keys = ON;
             PRAGMA user_version = 55;",
        )
        .expect("simulate v55 schema");

    db.migrate().expect("upgrade v55 -> v56");
    let version: i64 = db
        .conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 56) };

    // 再次迁移幂等。
    db.migrate().expect("idempotent re-migrate");
    let has_col: bool = db
        .conn
        .prepare("PRAGMA table_info(agent_tool_call)")
        .expect("table_info")
        .query_map([], |row| row.get::<_, String>(1))
        .expect("query_map")
        .filter_map(Result::ok)
        .any(|name| name == "provider_metadata_json");
    assert!(has_col, "provider_metadata_json column should exist");

    let integrity: String = db
        .conn
        .pragma_query_value(None, "integrity_check", |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
}

#[test]
fn tool_call_provider_metadata_roundtrips_and_survives_fork() {
    use std::path::Path;

    use crate::db::chat::{ModelSnapshot, ToolCallResult, TurnOutcome, Usage};

    let db = Database::open_in_memory().expect("open in memory");
    let workspace = Path::new("/tmp/lx-v56-ws");
    db.ensure_workspace(workspace).expect("ensure workspace");
    let model = ModelSnapshot {
        provider: "google".into(),
        model: "gemini-4-neon".into(),
        variant: Some("high".into()),
    };
    let turn = db
        .begin_turn(workspace, None, "run read", &model)
        .expect("begin turn");
    let meta = r#"{"google":{"thoughtSignature":"sig-tool-1"}}"#;
    let ticket = db
        .begin_tool_call_with_metadata(
            workspace,
            &turn.session_id,
            &turn.assistant_message_id,
            "call-1",
            "read",
            r#"{"path":"src/lib.rs"}"#,
            Some(0),
            Some(meta),
        )
        .expect("begin tool call with metadata");
    db.mark_tool_running(workspace, &ticket)
        .expect("mark running");
    db.finish_tool_call(
        workspace,
        &ticket,
        &ToolCallResult::completed(Some(r#"{"ok":true}"#.into())),
    )
    .expect("finish tool call");

    let loaded = db
        .load_chat_session(workspace, &turn.session_id)
        .expect("load session")
        .expect("session exists");
    let assistant = loaded
        .iter()
        .find(|m| m.external_id == turn.assistant_message_id)
        .expect("assistant message");
    assert_eq!(assistant.tools.len(), 1);
    assert_eq!(
        assistant.tools[0].provider_metadata_json.as_deref(),
        Some(meta)
    );

    let tools = db
        .load_tool_calls_for_session(workspace, &turn.session_id)
        .expect("load tools");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].provider_metadata_json.as_deref(), Some(meta));

    db.finish(
        workspace,
        &turn.assistant_message_id,
        &[],
        &TurnOutcome::Complete {
            stop_reason: Some("complete".into()),
        },
        Usage::default(),
    )
    .expect("finish turn");

    let forked = db
        .fork_chat_session(workspace, &turn.session_id, None)
        .expect("fork session");
    let forked_tools = db
        .load_tool_calls_for_session(workspace, &forked.session_id)
        .expect("load forked tools");
    assert_eq!(forked_tools.len(), 1);
    assert_eq!(
        forked_tools[0].provider_metadata_json.as_deref(),
        Some(meta)
    );
}
