//! v56 迁移：为 `agent_tool_call` 增量增加可空列 `provider_metadata_json`。
//!
//! 用于持久化供应商专属的工具调用元数据（如 Gemini `functionCall` 的
//! `{"google":{"thoughtSignature":"..."}}`），支持跨 `/resume` 与 `/fork` 往返；
//! 仅增加可空列，无需重建表，旧行默认为 `NULL`。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v56：为 `agent_tool_call` 幂等增加 `provider_metadata_json TEXT`。
    pub(super) fn migrate_v56_tool_call_provider_metadata(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_tool_call", "provider_metadata_json")? {
            transaction.execute_batch(
                "ALTER TABLE agent_tool_call ADD COLUMN provider_metadata_json TEXT;",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 56)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
