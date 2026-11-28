//! v42 迁移测试：v41→v42 升级、新建表与索引校验、约束检查与幂等性。

use rusqlite::{Connection, params};

use super::*;
use crate::db::SCHEMA_VERSION_FOR_TESTS;

#[test]
fn v41_database_upgrades_to_v42_with_agent_hook_event_table() {
    let path = temp_db_path("v41-to-v42");
    let dir = path.parent().expect("parent").to_path_buf();

    // 先按当前最新构造库并回退到 v41 现场
    {
        let base_db = Database::open(&path).expect("seed base");
        let ws = workspace_path("v41");
        let turn = base_db
            .begin_turn(&ws, None, "existing prompt", &model())
            .expect("seed turn");
        assert!(!turn.session_id.is_empty());
        drop(base_db);

        let conn = Connection::open(&path).expect("open raw");
        conn.execute_batch(
            "DROP TABLE IF EXISTS agent_hook_event;
             PRAGMA user_version = 41;",
        )
        .expect("downgrade to v41");
    }

    // 重开执行 v41 -> v42 迁移
    let database = Database::open(&path).expect("upgrade v41 -> v42");
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);

    let table_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_hook_event'",
            [],
            |row| row.get(0),
        )
        .expect("table check");
    assert_eq!(table_exists, 1);

    let idx_exists: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_hook_event_session_seq'",
            [],
            |row| row.get(0),
        )
        .expect("idx check");
    assert_eq!(idx_exists, 1);

    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");

    // 既有会话消息保留
    let ws = workspace_path("v41");
    let sessions = database
        .list_chat_sessions(&ws, 0, 10)
        .expect("list sessions");
    assert_eq!(sessions.len(), 1);

    // 幂等重开
    drop(database);
    let reopened = Database::open(&path).expect("reopen v42");
    let reopened_ver: i64 = reopened
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("reopen ver");
    assert_eq!(reopened_ver, SCHEMA_VERSION_FOR_TESTS);
    let _ = params![0];

    let _ = std::fs::remove_dir_all(&dir);
}
