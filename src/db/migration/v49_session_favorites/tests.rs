//! 单元测试；仅测试构建编译。
use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v48_upgrades_to_v49_adds_favorite_columns_and_is_idempotent() {
    let mut db = Database::open_in_memory().expect("open in memory");
    // 验证新鲜库已升级到 v49 且列与索引完整。
    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 49) };

    // 模拟停留在 v48 的旧库重新跑 migrate_v49：幂等且不破坏已有会话数据。
    db.conn
        .pragma_update(None, "user_version", 48)
        .expect("set v48");
    db.migrate().expect("migrate v48 -> latest");

    let version_after: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version after");
    assert_eq!(version_after, SCHEMA_VERSION);

    let has_index: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index' AND name = 'idx_agent_session_workspace_fav_recent'",
            [],
            |row| row.get(0),
        )
        .expect("check index");
    assert_eq!(has_index, 1);

    let has_fav_col: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('agent_session')
                 WHERE name IN ('is_favorite', 'favorited_at_ms')",
            [],
            |row| row.get(0),
        )
        .expect("check columns");
    assert_eq!(has_fav_col, 2);
}
