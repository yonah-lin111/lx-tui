//! v9 迁移测试：v7/v8 旧库升级、数据保留、回填口径、幂等与失败回滚。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use super::*;
use crate::db::chat::{ChatPart, ModelSnapshot, RecapCommit, TurnOutcome, Usage};
use crate::db::{DbError, SCHEMA_VERSION, now_ms};

fn temp_db_path(label: &str) -> PathBuf {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir()
        .join(format!("lx-tui-v9-test-{label}-{nanos:x}-{sequence:x}"))
        .join("lx.db")
}

fn workspace_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!("lx-tui-v9-ws-{label}"))
}

fn model() -> ModelSnapshot {
    ModelSnapshot {
        provider: "example".into(),
        model: "example-chat".into(),
        variant: None,
    }
}

/// v8 的 `agent_tool_call` 与 `agent_message_part` 定义（无 position / completed_at_ms）。
const V8_TOOL_CALL: &str = r#"
DROP TABLE IF EXISTS agent_tool_call;
CREATE TABLE agent_tool_call (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    call_id TEXT NOT NULL,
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
CREATE INDEX idx_agent_tool_call_session_started
    ON agent_tool_call(session_id, started_at_ms, id);
"#;

const V8_MESSAGE_PART: &str = r#"
DROP TABLE IF EXISTS agent_message_part;
CREATE TABLE agent_message_part (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('text', 'reasoning')),
    content TEXT NOT NULL DEFAULT '',
    provider_metadata_json TEXT,
    created_at_ms INTEGER NOT NULL,
    started_at_ms INTEGER,
    ended_at_ms INTEGER,
    UNIQUE(message_id, position)
);
"#;

/// 构造 v8 现场：完整库建好后把两张表换回 v8 定义并回退版本号，同时写入旧数据。
///
/// 返回（库路径，工作区）。旧数据含：
/// - 一条已终态 assistant 消息，其 reasoning part 有 `ended_at_ms`；
/// - 一条 streaming assistant 消息，其 reasoning part 无 `ended_at_ms`；
/// - 该终态消息上两条旧工具行（started_at_ms 逆序插入，验证按时间稳定排序）。
fn seed_v8_database(label: &str) -> (PathBuf, PathBuf) {
    let path = temp_db_path(label);
    let workspace = workspace_path(label);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    {
        let database = Database::open(&path).expect("open to v9");
        database.trust_workspace(&workspace, "ws").expect("trust");
        database
            .conn
            .execute_batch(V8_TOOL_CALL)
            .expect("v8 tool call");
        database
            .conn
            .execute_batch(V8_MESSAGE_PART)
            .expect("v8 message part");
        // 内部 id 直接指定，便于稳定断言。
        database
            .conn
            .execute_batch(
                r#"INSERT INTO agent_session
                       (external_id, workspace_id, title, first_user_message, model_provider,
                        model_id, created_at_ms, updated_at_ms, last_message_at_ms)
                   VALUES ('sess-1', (SELECT external_id FROM workspace WHERE path IS NOT NULL),
                           'v8 title', '问', 'p', 'm', 1, 2, 2);
                   INSERT INTO agent_message
                       (external_id, session_id, sequence, turn_index, role, status,
                        model_provider, model_id, created_at_ms, completed_at_ms)
                   VALUES ('msg-user', 'sess-1', 0, 0, 'user', 'complete', NULL, NULL, 10, 10),
                          ('msg-done', 'sess-1', 1, 0, 'assistant', 'complete', 'p', 'm', 20, 90),
                          ('msg-stream', 'sess-1', 2, 1, 'assistant', 'streaming', 'p', 'm', 30, NULL);
                   INSERT INTO agent_message_part
                       (external_id, message_id, position, kind, content, created_at_ms,
                        started_at_ms, ended_at_ms)
                   VALUES ('part-done-reasoning', 'msg-done', 0, 'reasoning', '旧思考', 20, 21, 55),
                          ('part-done-text', 'msg-done', 1, 'text', '旧正文', 20, NULL, NULL),
                          ('part-stream-reasoning', 'msg-stream', 0, 'reasoning', '半截', 30, 31, NULL);
                   INSERT INTO agent_tool_call
                       (external_id, session_id, message_id, call_id, namespace, name,
                        arguments_json, status, result_json, error_text, started_at_ms,
                        completed_at_ms, duration_ms)
                   VALUES ('tc-late', 'sess-1', 'msg-done', 'call-late', NULL, 'read',
                           '{"path":"b"}', 'completed', '{"content":"b"}', NULL, 80, 85, 5),
                          ('tc-early', 'sess-1', 'msg-done', 'call-early', 'ns', 'search',
                           '{"pattern":"x"}', 'pending', NULL, NULL, 40, NULL, NULL);
                   PRAGMA user_version = 8;"#,
            )
            .expect("seed v8 data");
    }
    (path, workspace)
}

fn columns(database: &Database, table: &str) -> Vec<String> {
    let mut statement = database
        .conn
        .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
        .expect("prepare");
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query");
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .expect("collect")
}

#[test]
fn v8_database_upgrades_to_v9_keeping_all_rows() {
    let (path, workspace) = seed_v8_database("upgrade");
    let database = Database::open(&path).expect("v8 upgrades to v9");
    assert_eq!(
        database
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .expect("version"),
        SCHEMA_VERSION
    );
    let part_columns = columns(&database, "agent_message_part");
    assert!(
        part_columns.contains(&"completed_at_ms".to_string()),
        "{part_columns:?}"
    );
    let tool_columns = columns(&database, "agent_tool_call");
    for column in [
        "position",
        "namespace",
        "arguments_json",
        "result_json",
        "error_text",
        "duration_ms",
        "completed_at_ms",
        "started_at_ms",
    ] {
        assert!(
            tool_columns.contains(&column.to_string()),
            "缺列 {column}: {tool_columns:?}"
        );
    }
    // 旧会话/消息/part/工具行全部保留。
    let messages = database
        .load_chat_session(&workspace, "sess-1")
        .expect("load")
        .expect("session exists");
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(messages[1].status, "complete");
    assert_eq!(messages[1].parts.len(), 2);
    assert_eq!(messages[1].parts[0].content, "旧思考");
    assert_eq!(messages[1].parts[1].content, "旧正文");
    assert_eq!(messages[1].tools.len(), 2, "旧工具行保留");
    // 位置：part 占 0、1；工具按 (started_at_ms, id) 排在后面。
    let positions: Vec<(String, i64)> = messages[1]
        .tools
        .iter()
        .map(|call| (call.call_id.clone(), call.position))
        .collect();
    assert_eq!(
        positions,
        vec![("call-early".into(), 2), ("call-late".into(), 3)]
    );
    // 工具原有字段不丢。
    let late = messages[1]
        .tools
        .iter()
        .find(|call| call.call_id == "call-late")
        .expect("late");
    assert_eq!(late.name, "read");
    assert_eq!(late.arguments_json, r#"{"path":"b"}"#);
    assert_eq!(late.result_json.as_deref(), Some(r#"{"content":"b"}"#));
    assert_eq!(late.status, "completed");
    assert_eq!(late.duration_ms, Some(5));
    assert_eq!(late.completed_at_ms, Some(85));
    let early = messages[1]
        .tools
        .iter()
        .find(|call| call.call_id == "call-early")
        .expect("early");
    assert_eq!(early.status, "pending");
    // namespace 等 v8 列完整搬运（记录类型不暴露 namespace，直接查库核对）。
    let namespace: Option<String> = database
        .conn
        .query_row(
            "SELECT namespace FROM agent_tool_call WHERE call_id = 'call-early'",
            [],
            |row| row.get(0),
        )
        .expect("namespace");
    assert_eq!(namespace.as_deref(), Some("ns"));
    // 终态消息的 reasoning 完成时刻 = ended_at_ms。
    assert_eq!(messages[1].parts[0].completed_at_ms, Some(55));
    assert_eq!(messages[1].parts[1].completed_at_ms, None, "text 不回填");
    // streaming 消息的 reasoning 留待恢复路径。
    assert_eq!(messages[2].parts[0].completed_at_ms, None);
    // 外键干净、索引重建。
    let violations: i64 = database
        .conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("fk check");
    assert_eq!(violations, 0);
    let index: i64 = database
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_tool_call_session_started'",
            [],
            |row| row.get(0),
        )
        .expect("index query");
    assert_eq!(index, 1);
    // 重开幂等。
    drop(database);
    let reopened = Database::open(&path).expect("reopen");
    assert_eq!(
        reopened
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .expect("version"),
        SCHEMA_VERSION
    );
    assert_eq!(
        reopened
            .load_tool_calls_for_session(&workspace, "sess-1")
            .expect("load tools")
            .len(),
        2
    );
}

#[test]
fn v7_database_upgrades_to_v9_with_full_schema() {
    let path = temp_db_path("v7-upgrade");
    let workspace = workspace_path("v7-upgrade");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    {
        // 完整库建好后删掉 v9 才有的结构并回退版本号到 7。
        let database = Database::open(&path).expect("open");
        database.trust_workspace(&workspace, "ws").expect("trust");
        database
            .conn
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF;{} {V8_MESSAGE_PART} {V8_TOOL_CALL}
                 PRAGMA foreign_keys = ON; PRAGMA user_version = 7;",
                ""
            ))
            .expect("back to v7");
    }
    let database = Database::open(&path).expect("v7 upgrades to v9");
    assert_eq!(
        database
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .expect("version"),
        SCHEMA_VERSION
    );
    assert!(columns(&database, "agent_message_part").contains(&"completed_at_ms".to_string()));
    assert!(columns(&database, "agent_tool_call").contains(&"position".to_string()));
    // v9 结构可用：迁移后可以正常落一行工具。
    let committed = database
        .begin_turn(&workspace, None, "hi", &model())
        .expect("begin");
    database
        .begin_tool_call(
            &workspace,
            &committed.session_id,
            &committed.assistant_message_id,
            "call-1",
            "read",
            "{}",
        )
        .expect("tool call works after upgrade");
}

#[test]
fn interrupted_status_is_accepted_after_migration() {
    let (path, workspace) = seed_v8_database("interrupted");
    let database = Database::open(&path).expect("upgrade");
    let calls = database
        .load_tool_calls_for_session(&workspace, "sess-1")
        .expect("load");
    assert_eq!(calls.len(), 2);
    // v8 的 pending 行在启动恢复后变成 interrupted（新 CHECK 允许写入）。
    assert_eq!(
        database
            .recover_interrupted_tool_calls(&["sess-1".to_string()])
            .expect("recover"),
        1
    );
    let calls = database
        .load_tool_calls_for_session(&workspace, "sess-1")
        .expect("load");
    let early = calls
        .iter()
        .find(|call| call.call_id == "call-early")
        .expect("early");
    assert_eq!(early.status, "interrupted");
}

#[test]
fn recovery_backfills_streaming_reasoning_completion() {
    let (path, workspace) = seed_v8_database("streaming-reasoning");
    let database = Database::open(&path).expect("upgrade");
    assert_eq!(
        database
            .recover_interrupted_streams(&["sess-1".to_string()])
            .expect("recover"),
        1
    );
    let messages = database
        .load_chat_session(&workspace, "sess-1")
        .expect("load")
        .expect("session");
    let streamed = messages.last().expect("streaming message");
    assert_eq!(streamed.status, "interrupted");
    let completed = streamed.parts[0]
        .completed_at_ms
        .expect("reasoning completed after recovery");
    assert!(completed > 0, "回填当前时刻");
    // 幂等：第二次无行可改。
    assert_eq!(
        database
            .recover_interrupted_streams(&["sess-1".to_string()])
            .expect("again"),
        0
    );
}

#[test]
fn migration_is_idempotent_and_keeps_foreign_keys_clean() {
    let (path, workspace) = seed_v8_database("idempotent");
    for _ in 0..3 {
        let database = Database::open(&path).expect("open");
        let violations: i64 = database
            .conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("fk check");
        assert_eq!(violations, 0);
        assert_eq!(
            database
                .load_tool_calls_for_session(&workspace, "sess-1")
                .expect("load")
                .len(),
            2
        );
    }
}

#[test]
fn failed_migration_rolls_back_version_and_data() {
    let (path, workspace) = seed_v8_database("rollback");
    // 制造迁移中途失败：让 v9 的 INSERT 因 CHECK 失败（旧行 status 不在新集合内），
    // 通过临时插入一行非法状态不可行；改用同名临时表占位触发 CREATE 失败。
    {
        let connection = rusqlite::Connection::open(&path).expect("open raw");
        connection
            .execute_batch("CREATE VIEW agent_tool_call_v9 AS SELECT 1 AS blocked;")
            .expect("blocking view");
    }
    let error = match Database::open(&path) {
        Ok(_) => panic!("迁移应失败"),
        Err(error) => error,
    };
    assert!(
        matches!(error, DbError::Sqlite(_)),
        "unexpected error: {error}"
    );
    let connection = rusqlite::Connection::open(&path).expect("reopen raw");
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, 8, "失败不推进 user_version");
    let tools: i64 = connection
        .query_row("SELECT COUNT(*) FROM agent_tool_call", [], |row| row.get(0))
        .expect("tools");
    assert_eq!(tools, 2, "旧工具行不变");
    let parts: i64 = connection
        .query_row("SELECT COUNT(*) FROM agent_message_part", [], |row| {
            row.get(0)
        })
        .expect("parts");
    assert_eq!(parts, 3, "旧 part 行不变");
    let part_columns: Vec<String> = {
        let mut statement = connection
            .prepare("SELECT name FROM pragma_table_info('agent_message_part')")
            .expect("prepare");
        let rows = statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query");
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .expect("collect")
    };
    assert!(
        !part_columns.contains(&"completed_at_ms".to_string()),
        "失败迁移不留下半成品列: {part_columns:?}"
    );
    drop(connection);
    // 解除障碍后重试可成功（结构幂等 + 版本门控不误判）。
    {
        let connection = rusqlite::Connection::open(&path).expect("open raw");
        connection
            .execute_batch("DROP VIEW agent_tool_call_v9;")
            .expect("drop view");
    }
    let database = Database::open(&path).expect("retry succeeds");
    assert_eq!(
        database
            .load_tool_calls_for_session(&workspace, "sess-1")
            .expect("load")
            .len(),
        2
    );
}

#[test]
fn tool_position_and_ticket_survive_reopen() {
    let (path, workspace) = seed_v8_database("ticket-reopen");
    let database = Database::open(&path).expect("upgrade");
    let messages = database
        .load_chat_session(&workspace, "sess-1")
        .expect("load")
        .expect("session");
    let done = &messages[1];
    // 迁移后继续在同一消息上追加工具：位置接在既有 part/tool 之后。
    let ticket = database
        .begin_tool_call(
            &workspace,
            "sess-1",
            &done.external_id,
            "call-new",
            "write",
            "{}",
        )
        .expect("begin after migration");
    assert_eq!(ticket.position, 4, "既有 0..3 之后");
    assert!(ticket.started_at_ms <= now_ms());
}

#[test]
fn fresh_database_has_v9_structure() {
    let path = temp_db_path("fresh");
    let database = Database::open(&path).expect("open fresh");
    assert!(columns(&database, "agent_message_part").contains(&"completed_at_ms".to_string()));
    let tool_columns = columns(&database, "agent_tool_call");
    assert!(tool_columns.contains(&"position".to_string()));
    let definition: String = database
        .conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_tool_call'",
            [],
            |row| row.get(0),
        )
        .expect("definition");
    assert!(definition.contains("interrupted"), "{definition}");
    assert!(
        definition.contains("UNIQUE(message_id, position)"),
        "{definition}"
    );
    assert!(
        definition.contains("UNIQUE(session_id, call_id)"),
        "{definition}"
    );
    // 直接写 interrupted 行被接受（v8 CHECK 会拒绝）。
    let workspace = workspace_path("fresh");
    database.trust_workspace(&workspace, "ws").expect("trust");
    let committed = database
        .begin_turn(&workspace, None, "hi", &model())
        .expect("begin");
    database
        .conn
        .execute(
            r#"INSERT INTO agent_tool_call
                   (external_id, session_id, message_id, call_id, name, position, status,
                    started_at_ms)
               VALUES ('tc-int', ?1, ?2, 'call-int', 'read', 0, 'interrupted', 0)"#,
            rusqlite::params![committed.session_id, committed.assistant_message_id],
        )
        .expect("interrupted accepted");
}

/// 旧库（v7 无时刻列）经 v8 -> v9 两级迁移后，part 列齐全。
#[test]
fn v7_part_table_gains_timing_and_completion_columns() {
    let path = temp_db_path("v7-part-columns");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    let v7_part = r#"
        DROP TABLE IF EXISTS agent_message_part;
        CREATE TABLE agent_message_part (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            external_id TEXT NOT NULL UNIQUE,
            message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
            position INTEGER NOT NULL CHECK (position >= 0),
            kind TEXT NOT NULL CHECK (kind IN ('text', 'reasoning')),
            content TEXT NOT NULL DEFAULT '',
            provider_metadata_json TEXT,
            created_at_ms INTEGER NOT NULL,
            UNIQUE(message_id, position)
        );
    "#;
    {
        let database = Database::open(&path).expect("open");
        database
            .conn
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF; {v7_part} {V8_TOOL_CALL}
                 PRAGMA foreign_keys = ON; PRAGMA user_version = 7;"
            ))
            .expect("back to v7");
    }
    let database = Database::open(&path).expect("upgrade");
    let part_columns = columns(&database, "agent_message_part");
    for column in ["started_at_ms", "ended_at_ms", "completed_at_ms"] {
        assert!(
            part_columns.contains(&column.to_string()),
            "缺列 {column}: {part_columns:?}"
        );
    }
}

/// 迁移后 checkpoint / finish 仍可用，且工具行不被删除。
#[test]
fn migration_then_chat_writes_keep_tools() {
    let (path, _workspace) = seed_v8_database("chat-after-migration");
    let database = Database::open(&path).expect("upgrade");
    let workspace = workspace_path("chat-after-migration-2");
    database.trust_workspace(&workspace, "ws2").expect("trust");
    let committed = database
        .begin_turn(&workspace, None, "hi", &model())
        .expect("begin");
    let ticket = database
        .begin_tool_call(
            &workspace,
            &committed.session_id,
            &committed.assistant_message_id,
            "call-1",
            "read",
            "{}",
        )
        .expect("begin tool");
    database
        .mark_tool_running(&workspace, &ticket)
        .expect("running");
    database
        .finish_tool_call(
            &workspace,
            &ticket,
            &crate::db::chat::ToolCallResult::completed(None),
        )
        .expect("finish tool");
    let part = ChatPart {
        position: 1,
        kind: "text".into(),
        content: "done".into(),
        provider_metadata_json: None,
        started_at_ms: None,
        ended_at_ms: None,
        completed_at_ms: None,
    };
    database
        .finish(
            &workspace,
            &committed.assistant_message_id,
            &[part],
            &TurnOutcome::Complete { stop_reason: None },
            Usage::default(),
        )
        .expect("finish");
    let calls = database
        .load_tool_calls_for_session(&workspace, &committed.session_id)
        .expect("load tools");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].status, "completed");
}

/// 迁移期不执行文件操作：临时库路径旁不产生额外文件。
#[test]
fn migration_touches_no_files_besides_database() {
    let (path, _workspace) = seed_v8_database("no-side-effects");
    let before = directory_entries(path.parent().expect("parent"));
    let database = Database::open(&path).expect("upgrade");
    drop(database);
    let after = directory_entries(path.parent().expect("parent"));
    // WAL/SHM 由 SQLite 管理，只允许数据库自身相关文件。
    for entry in after {
        assert!(
            matches!(
                entry.as_str(),
                "lx.db" | "lx.db-wal" | "lx.db-shm" | "lx.db-journal"
            ),
            "迁移产生了意外文件: {entry}"
        );
    }
    assert!(!before.is_empty());
}

fn directory_entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// v11 → v13：模型列可空、消息 kind/JSON、全部历史与外键数据保留。
#[test]
fn v11_upgrade_keeps_history_and_adds_shell_columns() {
    let path = temp_db_path("v11-upgrade");
    let workspace = workspace_path("v11-upgrade");
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("temp dir");
        }
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(SCHEMA).expect("base schema");
        conn.execute_batch(SCHEMA_V7).expect("v7 schema");
        // SCHEMA_V7 已含 v8 的起止时刻列（新装库口径），v9 补齐完成时刻与工具时间线。
        migrate_v9(&conn).expect("v9 schema");
        conn.execute_batch(SCHEMA_V10).expect("v10");
        conn.execute_batch(SCHEMA_V11).expect("v11");
        let ws = workspace.to_string_lossy().into_owned();
        conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, created_at, updated_at)
               VALUES ('ws1', 'ws', 'filesystem', ?1, 1, datetime('now'), datetime('now'))"#,
            rusqlite::params![ws],
        )
        .expect("workspace");
        conn.execute(
            r#"INSERT INTO agent_session
               (external_id, workspace_id, source, title, first_user_message,
                model_provider, model_id, variant, status, archived,
                created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES ('sess1', 'ws1', 'native', '旧会话', '旧消息', 'p', 'm', NULL, 'active', 0, 1, 1, 1)"#,
            [],
        )
        .expect("session");
        conn.execute(
            r#"INSERT INTO agent_message
               (external_id, session_id, sequence, turn_index, role, status,
                model_provider, model_id, created_at_ms, completed_at_ms)
               VALUES ('msg1', 'sess1', 0, 0, 'user', 'complete', NULL, NULL, 1, 1)"#,
            [],
        )
        .expect("message");
        conn.execute(
            r#"INSERT INTO agent_message_part
               (external_id, message_id, position, kind, content, created_at_ms)
               VALUES ('part1', 'msg1', 0, 'text', '旧消息', 1)"#,
            [],
        )
        .expect("part");
        conn.execute(
            r#"INSERT INTO agent_tool_call
               (external_id, session_id, message_id, call_id, name, arguments_json,
                position, status, started_at_ms)
               VALUES ('tool1', 'sess1', 'msg1', 'c1', 'read', '{}', 1, 'completed', 1)"#,
            [],
        )
        .expect("tool");
        conn.execute(
            r#"INSERT INTO agent_process
               (external_id, chat_session_id, origin_call_id, runtime_epoch,
                process_session_id, state, command, cwd, started_at_ms)
               VALUES ('proc1', 'sess1', 'c1', 'e1', 1, 'exited', 'pwd', '/tmp', 1)"#,
            [],
        )
        .expect("process");
        conn.execute_batch("PRAGMA user_version = 11;")
            .expect("version 11");
    }
    let database = Database::open(&path).expect("migrate v11 -> v13");
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    // 模型列可空（notnull = 0），旧数据原样保留。
    let mut statement = database
        .conn
        .prepare("PRAGMA table_info(agent_session)")
        .expect("table info");
    let nullables: Vec<(String, i64)> = statement
        .query_map([], |row| Ok((row.get(1)?, row.get(3)?)))
        .expect("rows")
        .collect::<std::result::Result<_, _>>()
        .expect("collect");
    for column in ["model_provider", "model_id"] {
        assert_eq!(
            nullables
                .iter()
                .find(|(name, _)| name == column)
                .map(|(_, not_null)| *not_null),
            Some(0),
            "{column} 必须可空"
        );
    }
    // rewind v12 的 revision 列在 v13 整表重建后必须保留。
    assert_eq!(
        nullables
            .iter()
            .find(|(name, _)| name == "revision")
            .map(|(_, not_null)| *not_null),
        Some(1),
        "revision 必须保留为 NOT NULL"
    );
    let revision: i64 = database
        .conn
        .query_row(
            "SELECT revision FROM agent_session WHERE external_id = 'sess1'",
            [],
            |row| row.get(0),
        )
        .expect("revision preserved");
    assert_eq!(revision, 0);
    let messages = database
        .load_chat_session(&workspace, "sess1")
        .expect("load")
        .expect("session exists");
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].kind, "chat", "旧记录默认 chat");
    assert_eq!(messages[0].parts[0].content, "旧消息");
    let tools = database
        .load_tool_calls_for_session(&workspace, "sess1")
        .expect("tools");
    assert_eq!(tools.len(), 1);
    let processes = database
        .load_processes_for_session(&workspace, "sess1")
        .expect("processes");
    assert_eq!(processes.len(), 1);
    let violations: i64 = database
        .conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("fk check");
    assert_eq!(violations, 0);
    // 升级后可直接创建纯命令会话。
    let shell = database
        .begin_user_shell(
            &workspace,
            None,
            &crate::db::chat::UserShellRecord::starting("pwd", "/tmp", "/bin/zsh"),
        )
        .expect("shell-only session after upgrade");
    assert_eq!(
        database
            .chat_session_model(&workspace, &shell.session_id)
            .expect("model"),
        None
    );
}

/// 合并前 shell 分支的 v12 库：模型列可空、有 `kind`，但没有 rewind 五表与 revision。
/// 升级后必须补齐这些表，否则 `sessions_needing_recovery` 的 UNION 会整体报错。
#[test]
fn shell_branch_v12_upgrade_creates_rewind_tables() {
    let path = temp_db_path("shell-v12");
    let workspace = workspace_path("shell-v12");
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("temp dir");
        }
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(SCHEMA).expect("base schema");
        conn.execute_batch(SCHEMA_V7).expect("v7 schema");
        migrate_v9(&conn).expect("v9 schema");
        conn.execute_batch(SCHEMA_V10).expect("v10");
        conn.execute_batch(SCHEMA_V11).expect("v11");
        // shell 分支 v12 只加了这两列；没有 revision，也没有 rewind 表。
        conn.execute_batch(
            "ALTER TABLE agent_message ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat'
                 CHECK (kind IN ('chat', 'user_shell'));
             ALTER TABLE agent_message ADD COLUMN user_shell_json TEXT;",
        )
        .expect("shell v12 columns");
        let ws = workspace.to_string_lossy().into_owned();
        conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, created_at, updated_at)
               VALUES ('ws1', 'ws', 'filesystem', ?1, 1, datetime('now'), datetime('now'))"#,
            rusqlite::params![ws],
        )
        .expect("workspace");
        // 模型列在本模拟库里仍是 NOT NULL：升级走 v13 整表重建路径，
        // 与真实 shell v12（已可空）只差这一步，不影响缺表修复的覆盖。
        conn.execute(
            r#"INSERT INTO agent_session
               (external_id, workspace_id, source, title, first_user_message,
                model_provider, model_id, variant, status, archived,
                created_at_ms, updated_at_ms, last_message_at_ms)
               VALUES ('sess1', 'ws1', 'native', '旧命令', 'pwd', 'p', 'm', NULL, 'active', 0, 1, 1, 1)"#,
            [],
        )
        .expect("session");
        conn.execute(
            r#"INSERT INTO agent_message
               (external_id, session_id, sequence, turn_index, role, status,
                model_provider, model_id, created_at_ms, completed_at_ms, kind, user_shell_json)
               VALUES ('msg1', 'sess1', 0, 0, 'user', 'interrupted',
                       NULL, NULL, 1, 1, 'user_shell', '{"command":"pwd","cwd":"/tmp","shell":"/bin/sh","state":"interrupted","exit_code":null,"duration_ms":null,"output":"","output_start":0,"output_end":0,"dropped_bytes":0,"truncated":false,"runtime_epoch":null,"process_id":null,"revision":1}')"#,
            [],
        )
        .expect("message");
        conn.execute_batch("PRAGMA user_version = 12;")
            .expect("version 12");
    }
    let database = Database::open(&path).expect("migrate shell v12");
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    for table in [
        "agent_session_notice",
        "agent_turn_file_scope",
        "agent_file_image",
        "agent_file_mutation",
        "agent_rewind_operation",
    ] {
        let count: i64 = database
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .expect("table lookup");
        assert_eq!(count, 1, "{table} 必须由升级补建");
    }
    // 启动恢复的 UNION 查询必须能执行（缺表时这里会整体失败）。
    database.sessions_needing_recovery().expect("recovery scan");
    // 旧命令记录仍在且 kind 保留。
    let kind: String = database
        .conn
        .query_row(
            "SELECT kind FROM agent_message WHERE external_id = 'msg1'",
            [],
            |row| row.get(0),
        )
        .expect("shell message preserved");
    assert_eq!(kind, "user_shell");
}

/// v14 库（有全部历史表、无 `todo`）升级到 v15：只增表，既有数据原样保留。
#[test]
fn v14_database_upgrades_to_v15_with_todo_table() {
    let path = temp_db_path("v15-todo");
    let workspace = workspace_path("v15-todo");
    {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("temp dir");
        }
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute_batch(SCHEMA).expect("base schema");
        conn.execute_batch(SCHEMA_V7).expect("v7 schema");
        migrate_v9(&conn).expect("v9 schema");
        conn.execute_batch(SCHEMA_V10).expect("v10");
        conn.execute_batch(SCHEMA_V11).expect("v11");
        conn.execute_batch(SCHEMA_V12).expect("v12");
        conn.execute_batch(
            "ALTER TABLE agent_message ADD COLUMN kind TEXT NOT NULL DEFAULT 'chat'
                 CHECK (kind IN ('chat', 'user_shell'));
             ALTER TABLE agent_message ADD COLUMN user_shell_json TEXT;",
        )
        .expect("v12 additions");
        conn.execute_batch(SCHEMA_V14).expect("v14 schema");
        // v14 库不该有 todo 表：迁移必须由 v15 建出。
        let before: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'todo'",
                [],
                |row| row.get(0),
            )
            .expect("count todo");
        assert_eq!(before, 0, "前提：v14 库没有 todo 表");
        let ws = workspace.to_string_lossy().into_owned();
        conn.execute(
            r#"INSERT INTO workspace (external_id, name, "type", path, is_trusted, created_at, updated_at)
               VALUES ('ws1', 'ws', 'filesystem', ?1, 1, datetime('now'), datetime('now'))"#,
            rusqlite::params![ws],
        )
        .expect("workspace");
        conn.execute_batch("PRAGMA user_version = 14;")
            .expect("version 14");
    }

    let database = Database::open(&path).expect("migrate v14 -> v15");
    let version: i64 = database
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);

    // 列齐、唯一索引在。
    let mut statement = database
        .conn
        .prepare("PRAGMA table_info(todo)")
        .expect("table info");
    let columns: Vec<String> = statement
        .query_map([], |row| row.get(1))
        .expect("rows")
        .collect::<std::result::Result<_, _>>()
        .expect("collect");
    assert_eq!(
        columns,
        vec![
            "id",
            "text",
            "status",
            "position",
            "created_at_ms",
            "updated_at_ms",
            "entry_date",
            "priority",
            "completed_date",
            "group_id",
            "workspace_key",
        ]
    );
    let index: i64 = database
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_todo_scope_date_position'",
            [],
            |row| row.get(0),
        )
        .expect("index");
    assert_eq!(index, 1, "scope+date+position 唯一索引必须存在");

    // 既有数据未动。
    let workspaces: i64 = database
        .conn
        .query_row("SELECT COUNT(*) FROM workspace", [], |row| row.get(0))
        .expect("workspace count");
    assert_eq!(workspaces, 1);

    // 新表可用：写入一条再读回。
    database
        .save_todo(&crate::db::todo::TodoRecord::new(
            "hello",
            crate::db::todo::TodoStatus::Todo,
            0,
        ))
        .expect("save todo");
    assert_eq!(database.list_todos().expect("list").len(), 1);
}

/// v24 → v25：补建 recap 表、索引与消息级联删除。
#[test]
fn v24_upgrades_to_v25_with_recap_table_and_cascade() {
    let path = temp_db_path("v25-recap");
    let database = Database::open(&path).expect("open v25");
    database
        .connection()
        .execute_batch("DROP TABLE agent_message_recap; PRAGMA user_version = 24;")
        .expect("downgrade to v24");
    drop(database);

    let database = Database::open(&path).expect("reopen v24");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    let table: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_message_recap'",
            [],
            |row| row.get(0),
        )
        .expect("table");
    assert_eq!(table, 1);
    let index: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_message_recap_session'",
            [],
            |row| row.get(0),
        )
        .expect("index");
    assert_eq!(index, 1);

    let workspace = workspace_path("v25-recap");
    database.ensure_workspace(&workspace).expect("workspace");
    let turn = database
        .begin_turn(&workspace, None, "hello", &model())
        .expect("turn");
    database
        .commit_recap(
            &workspace,
            &RecapCommit {
                session_id: turn.session_id.clone(),
                message_id: turn.assistant_message_id.clone(),
                summary: "summary".into(),
                next_action: "next".into(),
                model: model(),
                model_label: "Model".into(),
                end_turn: 0,
                end_sequence: turn.assistant_sequence,
            },
        )
        .expect("recap");
    database
        .connection()
        .execute(
            "DELETE FROM agent_message WHERE external_id = ?1",
            rusqlite::params![turn.assistant_message_id],
        )
        .expect("delete message");
    let remaining: i64 = database
        .connection()
        .query_row("SELECT COUNT(*) FROM agent_message_recap", [], |row| {
            row.get(0)
        })
        .expect("recap count");
    assert_eq!(remaining, 0, "消息删除必须级联清理 recap");
}

/// v26 → v27：`todo` 表新增 `group_id` 列与 `idx_todo_date_group` 索引，并保留既有待办数据。
#[test]
fn migrate_v26_to_v27_adds_group_id_column_and_preserves_rows() {
    let path = temp_db_path("v27-todo-group");
    {
        let database = Database::open(&path).expect("open v27");
        database
            .connection()
            .execute_batch(
                r#"DROP INDEX IF EXISTS idx_todo_date_group;
                   DROP TABLE todo;
                   CREATE TABLE todo (
                       id TEXT PRIMARY KEY,
                       text TEXT NOT NULL,
                       status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
                       position INTEGER NOT NULL CHECK (position >= 0),
                       created_at_ms INTEGER NOT NULL,
                       updated_at_ms INTEGER NOT NULL,
                       entry_date TEXT NOT NULL DEFAULT '',
                       priority TEXT NOT NULL DEFAULT 'P1',
                       completed_date TEXT
                   );
                   CREATE UNIQUE INDEX idx_todo_date_position ON todo(entry_date, position);
                   INSERT INTO todo (id, entry_date, text, status, priority, completed_date, position, created_at_ms, updated_at_ms)
                   VALUES ('todo-legacy-1', '2026-11-10', 'legacy item', 'todo', 'P0', NULL, 0, 100, 100);
                   PRAGMA user_version = 26;"#,
            )
            .expect("downgrade todo to v26");
    }

    let database = Database::open(&path).expect("upgrade v26 -> v27");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    assert!(columns(&database, "todo").contains(&"group_id".to_string()));
    assert!(columns(&database, "todo").contains(&"workspace_key".to_string()));
    let index: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_todo_scope_date_group'",
            [],
            |row| row.get(0),
        )
        .expect("index");
    assert_eq!(index, 1);

    let items = database.list_todos().expect("list todos");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, "todo-legacy-1");
    assert_eq!(items[0].text, "legacy item");
    assert_eq!(items[0].group_id, None);
}

/// v29 → v30：给 `agent_compact_checkpoint` 增加 `kind` 列，旧行默认 compact 且保留。
#[test]
fn migrate_v29_to_v30_adds_report_kind_and_preserves_checkpoints() {
    let path = temp_db_path("v30-report-kind");
    let workspace = workspace_path("v30-report-kind");
    let turn = {
        let database = Database::open(&path).expect("open v30");
        database.trust_workspace(&workspace, "ws").expect("trust");
        let turn = database
            .begin_turn(&workspace, None, "legacy question", &model())
            .expect("begin turn");
        database
            .connection()
            .execute_batch(
                r#"DROP TABLE agent_compact_checkpoint;
                   CREATE TABLE agent_compact_checkpoint (
                       id INTEGER PRIMARY KEY AUTOINCREMENT,
                       external_id TEXT NOT NULL UNIQUE,
                       session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
                       sequence INTEGER NOT NULL CHECK (sequence >= 0),
                       operation_id TEXT NOT NULL UNIQUE,
                       base_checkpoint_id TEXT,
                       start_sequence INTEGER NOT NULL CHECK (start_sequence >= 0),
                       end_sequence INTEGER NOT NULL CHECK (end_sequence >= 0),
                       summary_text TEXT NOT NULL,
                       model_label TEXT NOT NULL,
                       state TEXT NOT NULL CHECK (state IN ('active', 'reverted')),
                       reverted_by_operation_id TEXT,
                       created_at_ms INTEGER NOT NULL,
                       UNIQUE(session_id, sequence),
                       CHECK (end_sequence >= start_sequence)
                   );
                   PRAGMA user_version = 29;"#,
            )
            .unwrap_or_else(|error| panic!("downgrade checkpoint: {error}"));
        database
            .connection()
            .execute(
                r#"INSERT INTO agent_compact_checkpoint
                       (external_id, session_id, sequence, operation_id, base_checkpoint_id,
                        start_sequence, end_sequence, summary_text, model_label, state,
                        reverted_by_operation_id, created_at_ms)
                   VALUES ('cp-legacy', ?1, 2, 'op-legacy', NULL, 0, 1,
                           'legacy summary', 'M', 'active', NULL, 100)"#,
                rusqlite::params![turn.session_id],
            )
            .expect("insert legacy checkpoint");
        turn
    };
    // 重新打开：v30 迁移应补列并保留旧行。
    let database = Database::open(&path).expect("upgrade v29 -> v30");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    assert!(columns(&database, "agent_compact_checkpoint").contains(&"kind".to_string()));
    let checkpoints = database
        .compact_checkpoints(&workspace, &turn.session_id)
        .expect("checkpoints");
    assert_eq!(checkpoints.len(), 1, "旧检查点必须保留");
    assert_eq!(checkpoints[0].kind, crate::db::chat::CompactKind::Compact);
    assert_eq!(checkpoints[0].summary_text, "legacy summary");
}

/// v34：旧库补齐整轮吞吐与回放列，历史行保持 NULL、数据零丢失、外键无违规。
#[test]
fn v33_database_upgrades_to_v34_with_turn_metric_columns() {
    let path = temp_db_path("v34");
    let workspace = workspace_path("v34");
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    {
        let database = Database::open(&path).expect("open");
        database.trust_workspace(&workspace, "ws").expect("trust");
        let committed = database
            .begin_turn(&workspace, None, "旧问题", &model())
            .expect("begin");
        database
            .finish(
                &workspace,
                &committed.assistant_message_id,
                &[ChatPart {
                    position: 0,
                    kind: "text".into(),
                    content: "旧回答".into(),
                    provider_metadata_json: None,
                    started_at_ms: None,
                    ended_at_ms: None,
                    completed_at_ms: None,
                }],
                &TurnOutcome::Complete {
                    stop_reason: Some("stop".into()),
                },
                Usage::default(),
            )
            .expect("finish");
        // 回退到 v33 结构：删除 v34 新增列并回退版本号。
        database
            .conn
            .execute_batch(
                r#"ALTER TABLE agent_message DROP COLUMN turn_context;
                   ALTER TABLE agent_message DROP COLUMN turn_duration_ms;
                   ALTER TABLE agent_message DROP COLUMN decode_ms;
                   ALTER TABLE agent_message DROP COLUMN turn_output_tokens;
                   ALTER TABLE agent_tool_call DROP COLUMN model_output;
                   PRAGMA user_version = 33;"#,
            )
            .expect("downgrade shape");
    }
    let database = Database::open(&path).expect("v33 upgrades to v34");
    assert_eq!(
        database
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .expect("version"),
        SCHEMA_VERSION
    );
    for column in [
        "turn_output_tokens",
        "decode_ms",
        "turn_duration_ms",
        "turn_context",
    ] {
        assert!(
            columns(&database, "agent_message").contains(&column.to_string()),
            "缺列 {column}"
        );
    }
    assert!(columns(&database, "agent_tool_call").contains(&"model_output".to_string()));
    let messages = database
        .load_chat_session(&workspace, "sess-1")
        .ok()
        .flatten()
        .or_else(|| {
            database
                .load_chat_session(&workspace, "sess-2")
                .expect("load")
        });
    // 会话 external_id 由程序生成，直接取首条会话的消息验证数据保留。
    let session_id: String = database
        .conn
        .query_row("SELECT external_id FROM agent_session LIMIT 1", [], |row| {
            row.get(0)
        })
        .expect("session");
    let messages = messages
        .filter(|rows| !rows.is_empty())
        .or_else(|| {
            database
                .load_chat_session(&workspace, &session_id)
                .expect("load")
        })
        .expect("messages");
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[1].status, "complete");
    assert_eq!(messages[1].parts[0].content, "旧回答");
    assert!(messages[1].turn_stats.is_empty(), "旧行不得伪造吞吐");
    assert_eq!(messages[0].turn_context, None);
    database
        .conn
        .execute_batch("PRAGMA foreign_key_check;")
        .expect("foreign keys healthy");
}

#[test]
fn v34_database_upgrades_to_v35_workspace_layout_and_cascades_delete() {
    let path = temp_db_path("v34-to-v35");
    let ws = PathBuf::from("/tmp/v35-ws");
    {
        let database = Database::open(&path).expect("seed db");
        database.trust_workspace(&ws, "v35-ws").expect("trust");
        // 模拟停在 v34（含 dev 吞吐统计列）且尚未建出 v35 四表的旧库。
        database
            .connection()
            .execute_batch(
                r#"DROP TABLE IF EXISTS workspace_agent;
                   DROP TABLE IF EXISTS workspace_pane;
                   DROP TABLE IF EXISTS workspace_tab;
                   DROP TABLE IF EXISTS workspace_layout_state;
                   PRAGMA user_version = 34;"#,
            )
            .expect("downgrade to v34");
    }

    // 升级后表结构存在且版本推进到 35（再次打开幂等）。
    let database = Database::open(&path).expect("upgrade v34 -> v35");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    for table in [
        "workspace_layout_state",
        "workspace_tab",
        "workspace_pane",
        "workspace_agent",
    ] {
        let exists: i64 = database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .expect("table check");
        assert_eq!(exists, 1, "{table} must exist after v35 migration");
    }

    // 外键级联删除校验：删掉 workspace 行应自动清空四张布局表。
    let ws_ext: String = database
        .connection()
        .query_row(
            "SELECT external_id FROM workspace WHERE path = ?1",
            rusqlite::params![ws.to_string_lossy().as_ref()],
            |row| row.get(0),
        )
        .expect("workspace external_id");
    database
        .connection()
        .execute(
            "INSERT INTO workspace_layout_state (workspace_id, active_tab, updated_at_ms) VALUES (?1, 0, 100)",
            rusqlite::params![ws_ext],
        )
        .expect("insert layout state");
    database
        .connection()
        .execute(
            "INSERT INTO workspace_tab (workspace_id, position, name, layout_json) VALUES (?1, 0, 't1', '{}')",
            rusqlite::params![ws_ext],
        )
        .expect("insert tab");
    database
        .connection()
        .execute(
            "DELETE FROM workspace WHERE external_id = ?1",
            rusqlite::params![ws_ext],
        )
        .expect("delete workspace");
    let remaining: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM workspace_tab WHERE workspace_id = ?1",
            rusqlite::params![ws_ext],
            |row| row.get(0),
        )
        .expect("count remaining tabs");
    assert_eq!(remaining, 0, "删除工作区必须级联清理 workspace_tab");

    drop(database);
    let reopened = Database::open(&path).expect("idempotent reopen");
    let version_reopened: i64 = reopened
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version_reopened, SCHEMA_VERSION);
}

#[test]
fn v36_database_upgrades_to_v37_with_active_ws_tables_and_agent_exited_column() {
    let path = temp_db_path("v36-to-v37");
    let dir = path.parent().expect("parent").to_path_buf();

    {
        let base_db = Database::open(&path).expect("seed base");
        drop(base_db);
        let conn = Connection::open(&path).expect("open raw");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE IF EXISTS workspace_open;
             DROP TABLE IF EXISTS workspace_git_group_state;
             ALTER TABLE workspace_agent DROP COLUMN terminal_agent_exited;
             PRAGMA user_version = 36;
             PRAGMA foreign_keys = ON;",
        )
        .expect("downgrade to v36");
    }

    let database = Database::open(&path).expect("upgrade v36 -> v37");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);

    for table in ["workspace_open", "workspace_git_group_state"] {
        let exists: i64 = database
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                rusqlite::params![table],
                |row| row.get(0),
            )
            .expect("table check");
        assert_eq!(exists, 1, "{table} must exist after v37 migration");
    }

    let col_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('workspace_agent') WHERE name = 'terminal_agent_exited'",
            [],
            |row| row.get(0),
        )
        .expect("col check");
    assert_eq!(col_exists, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v42_database_upgrades_to_v43_with_session_cwd_and_switch_table() {
    let path = temp_db_path("v42-to-v43");
    let dir = path.parent().expect("parent").to_path_buf();
    let workspace = workspace_path("v42-to-v43");
    let session_id = {
        let base_db = Database::open(&path).expect("seed base");
        base_db.trust_workspace(&workspace, "ws").expect("trust");
        let turn = base_db
            .begin_turn(&workspace, None, "hello v42", &model())
            .expect("seed session");
        drop(base_db);
        let conn = Connection::open(&path).expect("open raw");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE IF EXISTS agent_cwd_switch;
             ALTER TABLE agent_session DROP COLUMN cwd;
             PRAGMA user_version = 42;
             PRAGMA foreign_keys = ON;",
        )
        .expect("downgrade to v42");
        turn.session_id
    };
    let mut database = Database::open(&path).expect("upgrade v42 -> v43");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, 43);
    assert_eq!(version, SCHEMA_VERSION);
    let session_cwd: Option<String> = database
        .connection()
        .query_row(
            "SELECT cwd FROM agent_session WHERE external_id = ?1",
            params![session_id],
            |row| row.get(0),
        )
        .expect("read preserved session cwd");
    assert_eq!(session_cwd, None);
    let table_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_cwd_switch'",
            [],
            |row| row.get(0),
        )
        .expect("table check");
    assert_eq!(table_exists, 1);
    let index_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_cwd_switch_session_seq'",
            [],
            |row| row.get(0),
        )
        .expect("index check");
    assert_eq!(index_exists, 1);
    // Re-running migrate() must be idempotent and keep data intact.
    database.migrate().expect("idempotent migrate");
    let version_after: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version after migrate");
    assert_eq!(version_after, 43);
    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    let _ = std::fs::remove_dir_all(&dir);
}

mod v38_todo_workspace;
mod v42_hook_event;
mod v47_worktree_and_usage;
