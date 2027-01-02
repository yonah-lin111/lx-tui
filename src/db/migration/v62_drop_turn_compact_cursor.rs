//! v62 迁移：移除已废弃的 `agent_turn_compact_cursor` 死表及其索引。
//!
//! 增量删除孤立表，不重建其他表、不关闭外键、不改写既有历史数据；幂等安全。

use super::{Database, Result, ensure_no_foreign_key_violation};

impl Database {
    /// v62：删除 `agent_turn_compact_cursor` 死表及索引，并推进 `user_version` 至 62。
    pub(super) fn migrate_v62_drop_turn_compact_cursor(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        transaction.execute_batch(
            "DROP INDEX IF EXISTS idx_agent_turn_compact_cursor_session;\
             DROP TABLE IF EXISTS agent_turn_compact_cursor;",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 62)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
