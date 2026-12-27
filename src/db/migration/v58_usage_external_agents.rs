//! v58 迁移：为 `usage_log` 增量增加 `agent` 列，并新增外部 Agent 用量增量扫描游标表 `external_usage_sync_state`。
//!
//! 纯增量 DDL（不重建 `usage_log`），零数据丢失风险；现有 `lx` 记录默认回填 `agent = 'lx'`。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v58：幂等新增 `usage_log.agent` 列、`idx_usage_log_agent_created` 索引及 `external_usage_sync_state` 表。
    pub(super) fn migrate_v58_usage_external_agents(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "usage_log", "agent")? {
            transaction.execute_batch(
                r#"ALTER TABLE usage_log
                       ADD COLUMN agent TEXT NOT NULL DEFAULT 'lx'
                       CHECK (agent IN ('lx', 'claude_code', 'codex', 'opencode', 'antigravity'));"#,
            )?;
        }
        transaction.execute_batch(
            r#"CREATE INDEX IF NOT EXISTS idx_usage_log_agent_created
                   ON usage_log(agent, created_at_ms DESC, id DESC);
               CREATE TABLE IF NOT EXISTS external_usage_sync_state (
                   agent         TEXT    NOT NULL CHECK (agent IN ('claude_code', 'codex', 'opencode', 'antigravity')),
                   source_path   TEXT    NOT NULL,
                   mtime_ms      INTEGER NOT NULL,
                   file_size     INTEGER NOT NULL,
                   cursor_text   TEXT    NOT NULL DEFAULT '',
                   updated_at_ms INTEGER NOT NULL,
                   PRIMARY KEY (agent, source_path)
               );"#,
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 58)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
