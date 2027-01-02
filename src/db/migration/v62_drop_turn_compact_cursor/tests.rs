//! v62 迁移回归测试：验证新库无死表、v61 旧库（含历史 cursor 行）升级后删表且完整性通过、重复打开幂等。

use rusqlite::Connection;

use crate::db::{Database, SCHEMA_VERSION_FOR_TESTS};

fn temp_db(label: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lx-v62-drop-cursor-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).expect("temp dir");
    let db_path = root.join("lx.db");
    (root, db_path)
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |row| row.get(0),
        )
        .expect("table check");
    count == 1
}

#[test]
fn fresh_db_omits_turn_compact_cursor_and_v61_upgrade_drops_it_cleanly() {
    let (root, db_path) = temp_db("upgrade");

    // 1. 全新库不应建 `agent_turn_compact_cursor` 表。
    {
        let db = Database::open(&db_path).expect("open fresh");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);
        assert!(!table_exists(&db.conn, "agent_turn_compact_cursor"));
    }

    // 2. 模拟 v61 旧库（带 `agent_turn_compact_cursor` 表与历史记录）。
    {
        let conn = Connection::open(&db_path).expect("open raw");
        conn.execute_batch(
            "CREATE TABLE agent_turn_compact_cursor (
                id                   TEXT PRIMARY KEY,
                session_id           TEXT NOT NULL,
                assistant_message_id TEXT NOT NULL,
                covered_position     INTEGER NOT NULL,
                base_checkpoint_id   TEXT,
                operation_id         TEXT NOT NULL UNIQUE,
                summary_text         TEXT NOT NULL,
                model_label          TEXT NOT NULL,
                created_at_ms        INTEGER NOT NULL,
                UNIQUE(session_id, assistant_message_id)
            );
            CREATE INDEX idx_agent_turn_compact_cursor_session
                ON agent_turn_compact_cursor(session_id, assistant_message_id);
            INSERT INTO agent_turn_compact_cursor
                (id, session_id, assistant_message_id, covered_position, base_checkpoint_id,
                 operation_id, summary_text, model_label, created_at_ms)
            VALUES ('cur-1', 'sess-1', 'asst-1', 0, NULL, 'op-1', 'legacy', 'm', 1000);
            PRAGMA user_version = 61;",
        )
        .expect("seed v61 db");
        assert!(table_exists(&conn, "agent_turn_compact_cursor"));
    }

    // 3. 重新打开触发 v61 -> v62 迁移：删表、版本推进、完整性检查通过。
    {
        let upgraded = Database::open(&db_path).expect("upgrade v61 -> v62");
        let version: i64 = upgraded
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);
        assert!(!table_exists(&upgraded.conn, "agent_turn_compact_cursor"));
        let index_count: i64 = upgraded
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_agent_turn_compact_cursor_session'",
                [],
                |row| row.get(0),
            )
            .expect("index lookup");
        assert_eq!(index_count, 0);
        let integrity: String = upgraded
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .expect("integrity_check");
        assert_eq!(integrity, "ok");
    }

    // 4. 重复打开幂等。
    let reopened = Database::open(&db_path).expect("reopen idempotent");
    assert!(!table_exists(&reopened.conn, "agent_turn_compact_cursor"));
    let _ = std::fs::remove_dir_all(&root);
}
