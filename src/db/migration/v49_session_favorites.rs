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
mod tests;
