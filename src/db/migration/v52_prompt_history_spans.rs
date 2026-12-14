//! v52 迁移：重建 `prompt_history` 移除 `text UNIQUE` 约束并新增 `spans_json` 列。
//!
//! 对齐 `opencode-v2` 提示词历史规则：
//! - 仅相邻去重（保留非相邻重复），因此必须解除 `text UNIQUE`；
//! - 持久化 `TrackedSpans` JSON（默认 `'[]'`），召回时完整恢复 `@mention` / `@[refer-*]` 高亮与原子删除区间；
//! - 升级时保留最近 50 条历史。

use super::{Database, Result, ensure_no_foreign_key_violation};

const MIGRATE_V52_PROMPT_HISTORY: &str = r#"
CREATE TABLE prompt_history_v52 (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    text          TEXT    NOT NULL,
    spans_json    TEXT    NOT NULL DEFAULT '[]',
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO prompt_history_v52 (id, text, spans_json, updated_at_ms)
SELECT id, text, '[]', updated_at_ms
FROM prompt_history
ORDER BY updated_at_ms DESC, id DESC
LIMIT 50;

DROP TABLE prompt_history;
ALTER TABLE prompt_history_v52 RENAME TO prompt_history;

CREATE INDEX IF NOT EXISTS idx_prompt_history_updated
    ON prompt_history(updated_at_ms DESC, id DESC);
"#;

impl Database {
    /// v52：重建 `prompt_history`（无外键引用，单事务原子完成）。
    pub(super) fn migrate_v52_prompt_history_spans(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !super::column_exists(&transaction, "prompt_history", "spans_json")? {
            transaction.execute_batch(MIGRATE_V52_PROMPT_HISTORY)?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 52)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
