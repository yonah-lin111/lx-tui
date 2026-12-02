//! v47 迁移：建 `agent_message_usage` 表并为 `workspace_agent` 增量添加 worktree 绑定列。

use super::schema::{SCHEMA_V47_MESSAGE_USAGE, SCHEMA_V47_WORKSPACE_AGENT_COLUMNS};
use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v47：建 `agent_message_usage` 表并为 `workspace_agent` 增量添加 worktree 绑定列。
    pub(super) fn migrate_v47_worktree_and_usage(&mut self) -> Result<()> {
        let tx = self.write_transaction()?;
        tx.execute_batch(SCHEMA_V47_MESSAGE_USAGE)?;
        for (col, def) in SCHEMA_V47_WORKSPACE_AGENT_COLUMNS {
            if !column_exists(&tx, "workspace_agent", col)? {
                tx.execute_batch(&format!(
                    "ALTER TABLE workspace_agent ADD COLUMN {col} {def};"
                ))?;
            }
        }
        ensure_no_foreign_key_violation(&tx)?;
        tx.pragma_update(None, "user_version", 47)?;
        tx.commit().map_err(Into::into)
    }
}
