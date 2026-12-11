//! v51 迁移：新增 `agent_preview_item`（右侧 Preview 工具持久化表）与
//! `external_btw_thread`（右侧全局 BTW 外部 Agent / 工作区线程表）。

use super::{Database, Result, ensure_no_foreign_key_violation};

const SCHEMA_V51_PREVIEW_AND_GLOBAL_BTW: &str = r#"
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
    submitted_at_ms   INTEGER
);

CREATE INDEX IF NOT EXISTS idx_agent_preview_session_order
    ON agent_preview_item(session_id, id ASC);

CREATE TABLE IF NOT EXISTS external_btw_thread (
    external_id       TEXT PRIMARY KEY,
    target_kind       TEXT NOT NULL
        CHECK (target_kind IN ('claude', 'codex', 'opencode', 'antigravity', 'workspace')),
    target_session_id TEXT NOT NULL DEFAULT '',
    workspace_key     TEXT NOT NULL DEFAULT '',
    child_session_id  TEXT NOT NULL UNIQUE
        REFERENCES agent_session(external_id) ON DELETE CASCADE,
    context_origin    TEXT NOT NULL DEFAULT 'native'
        CHECK (context_origin IN ('native', 'terminal', 'workspace')),
    title             TEXT NOT NULL DEFAULT '',
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_external_btw_target
    ON external_btw_thread(target_kind, target_session_id, updated_at_ms DESC);

CREATE INDEX IF NOT EXISTS idx_external_btw_workspace
    ON external_btw_thread(workspace_key, updated_at_ms DESC);

CREATE TRIGGER IF NOT EXISTS trg_external_btw_thread_delete_child
AFTER DELETE ON external_btw_thread
BEGIN
    DELETE FROM agent_session
    WHERE external_id = OLD.child_session_id AND source = 'btw';
END;
"#;

impl Database {
    /// v51：增量建表 `agent_preview_item` 与 `external_btw_thread`（只增表/索引/触发器，幂等安全）。
    pub(super) fn migrate_v51_preview_and_global_btw(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(SCHEMA_V51_PREVIEW_AND_GLOBAL_BTW)?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 51)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::db::{Database, SCHEMA_VERSION};

    #[test]
    fn v50_upgrades_to_v51_creates_preview_and_external_btw_tables_and_is_idempotent() {
        let mut db = Database::open_in_memory().expect("open in memory");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("user_version");
        assert_eq!(version, SCHEMA_VERSION);
        const { assert!(SCHEMA_VERSION >= 51) };

        // 模拟停留在 v50 的旧库重新跑 migrate：幂等且不破坏数据。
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

        let external_btw_table: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'external_btw_thread'",
                [],
                |row| row.get(0),
            )
            .expect("external_btw_thread table");
        assert_eq!(external_btw_table, 1);
    }
}
