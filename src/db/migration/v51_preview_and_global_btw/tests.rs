//! 单元测试；仅测试构建编译。
use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v50_upgrades_to_v51_creates_preview_table_and_is_idempotent() {
    let mut db = Database::open_in_memory().expect("open in memory");
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 51) };

    db.conn
        .pragma_update(None, "user_version", 50)
        .expect("set v50");
    db.migrate().expect("migrate v50 -> latest");

    let preview_table: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'agent_preview_item'",
                [],
                |row| row.get(0),
            )
            .expect("preview table");
    assert_eq!(preview_table, 1);
}
