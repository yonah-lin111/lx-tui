//! v47 迁移测试：v46→v47 升级、新增表/索引/列校验、幂等重开与消息级联删除。

use rusqlite::{Connection, params};

use super::*;
use crate::db::SCHEMA_VERSION_FOR_TESTS;

#[test]
fn v46_database_upgrades_to_v47_with_usage_table_and_worktree_columns() {
    let path = temp_db_path("v46-to-v47");
    let dir = path.parent().expect("parent").to_path_buf();
    let ws = workspace_path("v46-to-v47");

    let session_id = {
        let base_db = Database::open(&path).expect("seed base");
        base_db.trust_workspace(&ws, "ws").expect("trust");
        let turn = base_db
            .begin_turn(&ws, None, "existing prompt", &model())
            .expect("seed turn");
        drop(base_db);

        let conn = Connection::open(&path).expect("open raw");
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             DROP TABLE IF EXISTS agent_message_usage;
             ALTER TABLE workspace_agent DROP COLUMN worktree_path;
             ALTER TABLE workspace_agent DROP COLUMN worktree_branch;
             ALTER TABLE workspace_agent DROP COLUMN worktree_manual;
             PRAGMA user_version = 46;
             PRAGMA foreign_keys = ON;",
        )
        .expect("downgrade to v46");
        turn.session_id
    };

    // v46 -> v47 升级
    let mut database = Database::open(&path).expect("upgrade v46 -> v47");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);

    let table_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_message_usage'",
            [],
            |row| row.get(0),
        )
        .expect("table check");
    assert_eq!(table_exists, 1);

    let idx_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_message_usage_session'",
            [],
            |row| row.get(0),
        )
        .expect("idx check");
    assert_eq!(idx_exists, 1);

    let agent_columns = columns(&database, "workspace_agent");
    for col in ["worktree_path", "worktree_branch", "worktree_manual"] {
        assert!(
            agent_columns.contains(&col.to_string()),
            "missing column {col}: {agent_columns:?}"
        );
    }

    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    let sessions = database
        .list_chat_sessions(&ws, 0, 10)
        .expect("list sessions");
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].external_id, session_id);

    // 幂等重跑 migrate()
    database.migrate().expect("idempotent migrate");
    let version_after: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version after migrate");
    assert_eq!(version_after, SCHEMA_VERSION_FOR_TESTS);

    // 幂等重开
    drop(database);
    let reopened = Database::open(&path).expect("reopen v47");
    let reopened_ver: i64 = reopened
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("reopen ver");
    assert_eq!(reopened_ver, SCHEMA_VERSION_FOR_TESTS);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v47_agent_message_usage_cascades_on_message_delete() {
    let path = temp_db_path("v47-cascade");
    let dir = path.parent().expect("parent").to_path_buf();
    let ws = workspace_path("v47-cascade");

    let database = Database::open(&path).expect("open v47");
    database.trust_workspace(&ws, "ws").expect("trust");
    let turn = database
        .begin_turn(&ws, None, "hello usage", &model())
        .expect("seed turn");

    database
        .connection()
        .execute(
            r#"INSERT INTO agent_message_usage
                   (external_id, session_id, message_id, payload_json, end_turn, end_sequence, created_at_ms)
               VALUES ('usage-1', ?1, ?2, '{}', 0, 1, 1000)"#,
            params![turn.session_id, turn.assistant_message_id],
        )
        .expect("insert usage row");

    let count_before: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_message_usage WHERE external_id = 'usage-1'",
            [],
            |row| row.get(0),
        )
        .expect("count before");
    assert_eq!(count_before, 1);

    database
        .connection()
        .execute(
            "DELETE FROM agent_message WHERE external_id = ?1",
            params![turn.assistant_message_id],
        )
        .expect("delete anchored message");

    let count_after: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM agent_message_usage WHERE external_id = 'usage-1'",
            [],
            |row| row.get(0),
        )
        .expect("count after");
    assert_eq!(
        count_after, 0,
        "deleting anchored agent_message must cascade"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
