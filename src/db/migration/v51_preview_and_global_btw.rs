//! v51 迁移：新增 `agent_preview_item`（右侧 Preview 工具持久化表）。

use super::{Database, Result, ensure_no_foreign_key_violation};

const SCHEMA_V51_PREVIEW: &str = r#"
CREATE TABLE IF NOT EXISTS agent_preview_item (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id        TEXT    NOT NULL
        REFERENCES agent_session(external_id) ON DELETE CASCADE,
    call_id           TEXT    NOT NULL UNIQUE,
    format            TEXT    NOT NULL,
    round_index       INTEGER NOT NULL DEFAULT 1 CHECK (round_index >= 1),
    title             TEXT    NOT NULL DEFAULT '',
    payload_json      TEXT    NOT NULL,
    answers_json      TEXT,
    status            TEXT    NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'submitted', 'cancelled')),
    created_at_ms     INTEGER NOT NULL,
    submitted_at_ms   INTEGER,
    submit_message_id TEXT
);

CREATE INDEX IF NOT EXISTS idx_agent_preview_session_order
    ON agent_preview_item(session_id, id ASC);
"#;

impl Database {
    /// v51：增量建表 `agent_preview_item`（只增表/索引，幂等安全）。
    pub(super) fn migrate_v51_preview_and_global_btw(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V51_PREVIEW)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 51)?;
        transaction.commit()?;
        Ok(())
    }

    /// 幂等补齐 `agent_preview_item.submit_message_id`（不推进 `SCHEMA_VERSION`，兼容已有 v51 库）。
    pub(super) fn ensure_preview_submit_message_column(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !super::column_exists(&transaction, "agent_preview_item", "submit_message_id")? {
            transaction.execute_batch(
                "ALTER TABLE agent_preview_item ADD COLUMN submit_message_id TEXT;",
            )?;
            ensure_no_foreign_key_violation(&transaction)?;
        }
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
