//! v59 迁移：为 `agent_tool_call` 增加 `context_trim_anchor_json`，
//! 为 `agent_message` 增加 `context_input_estimate_json`。
//!
//! 两列均为可空 `TEXT`，增量原子升级、无整表重建、不回填旧行。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v59：幂等增加 `agent_tool_call.context_trim_anchor_json` 与 `agent_message.context_input_estimate_json`。
    pub(super) fn migrate_v59_context_feedback(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_tool_call", "context_trim_anchor_json")? {
            transaction.execute_batch(
                "ALTER TABLE agent_tool_call ADD COLUMN context_trim_anchor_json TEXT;",
            )?;
        }
        if !column_exists(&transaction, "agent_message", "context_input_estimate_json")? {
            transaction.execute_batch(
                "ALTER TABLE agent_message ADD COLUMN context_input_estimate_json TEXT;",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 59)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
