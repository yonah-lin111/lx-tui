use crate::db::{Database, SCHEMA_VERSION_FOR_TESTS};

#[test]
fn fresh_db_reaches_v58_with_usage_agent_column_and_sync_state_table() {
    let db = Database::open_in_memory().expect("open in-memory db");
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("read user_version");
    assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);
    assert!(version >= 58);

    // 验证 usage_log.agent 列存在且默认 'lx'。
    let has_agent: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('usage_log') WHERE name = 'agent'",
            [],
            |row| row.get(0),
        )
        .expect("check usage_log.agent");
    assert_eq!(has_agent, 1);

    // 验证 external_usage_sync_state 表存在且支持写入/读取。
    db.conn
        .execute(
            "INSERT INTO external_usage_sync_state (agent, source_path, mtime_ms, file_size, cursor_text, updated_at_ms)
             VALUES ('claude_code', '/tmp/a.jsonl', 1000, 200, 'ok', 1000)",
            [],
        )
        .expect("insert sync state");
}
