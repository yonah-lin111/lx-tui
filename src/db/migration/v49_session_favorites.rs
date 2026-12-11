//! v49 迁移：为 `agent_session` 新增收藏状态列（`is_favorite`、`favorited_at_ms`）与置顶排序索引。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v49：为 `agent_session` 增量添加收藏二元列与复合索引（只增列/索引，幂等安全）。
    pub(super) fn migrate_v49_session_favorites(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "is_favorite")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session
                 ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0
                 CHECK (is_favorite IN (0, 1));",
            )?;
        }
        if !column_exists(&transaction, "agent_session", "favorited_at_ms")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session
                 ADD COLUMN favorited_at_ms INTEGER;",
            )?;
        }
        transaction.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_agent_session_workspace_fav_recent
             ON agent_session(workspace_id, archived, is_favorite DESC, updated_at_ms DESC, id DESC);",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 49)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
