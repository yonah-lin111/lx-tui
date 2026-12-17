//! 单元测试；仅测试构建编译。
use crate::db::{Database, SCHEMA_VERSION};

#[test]
fn v51_upgrades_to_v52_drops_unique_adds_spans_and_trims_to_50() {
    let mut db = Database::open_in_memory().expect("open in memory");
    // 回退构造一个 v51 形态的 `prompt_history`（带 UNIQUE 约束，无 spans_json），写入 55 条数据。
    db.conn
        .execute_batch(
            "DROP TABLE prompt_history;
                 CREATE TABLE prompt_history (
                     id            INTEGER PRIMARY KEY AUTOINCREMENT,
                     text          TEXT    NOT NULL UNIQUE,
                     updated_at_ms INTEGER NOT NULL
                 );
                 CREATE INDEX idx_prompt_history_updated
                     ON prompt_history(updated_at_ms DESC, id DESC);",
        )
        .expect("create v51 table");
    for i in 0..55_i64 {
        db.conn
            .execute(
                "INSERT INTO prompt_history (text, updated_at_ms) VALUES (?1, ?2)",
                rusqlite::params![format!("old-{i}"), 1000 + i],
            )
            .expect("seed v51 row");
    }
    db.conn
        .pragma_update(None, "user_version", 51)
        .expect("set v51");

    db.migrate().expect("migrate v51 -> v52");

    let version: i64 = db
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    const { assert!(SCHEMA_VERSION >= 52) };

    // 保留最近 50 条且 spans_json 默认为 '[]'。
    assert_eq!(db.prompt_history_count().expect("count"), 50);
    let loaded = db.load_prompt_history(50).expect("load");
    assert_eq!(loaded.first().map(|r| r.text.as_str()), Some("old-5"));
    assert_eq!(loaded.last().map(|r| r.text.as_str()), Some("old-54"));
    assert_eq!(loaded.last().map(|r| r.spans_json.as_str()), Some("[]"));

    // 验证已解除 UNIQUE 约束：非相邻重复文本可正常写入。
    db.record_prompt_history("old-5", "[]", 50)
        .expect("non-consecutive duplicate allowed");
    assert_eq!(db.prompt_history_count().expect("count"), 50);
    let after = db.load_prompt_history(50).expect("load after");
    assert_eq!(after.last().map(|r| r.text.as_str()), Some("old-5"));

    // 完整性校验与重复迁移幂等。
    let integrity: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");
    db.migrate().expect("idempotent re-migrate");
}
