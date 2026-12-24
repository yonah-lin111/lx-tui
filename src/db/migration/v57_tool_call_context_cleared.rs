//! v57 迁移：为 `agent_tool_call` 增量增加可空列 `context_cleared_at_ms`。
//!
//! 用于第 2 层缓存感知 Micro-Compact 的非破坏性持久化标记：原 `result_json` 与 `model_output`
//! 完整保留供 UI 展示与审计，跨轮 `context::assemble()` 回放带标记行时渲染一致占位符以保 Prompt Cache。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v57：为 `agent_tool_call` 幂等增加 `context_cleared_at_ms INTEGER`。
    pub(super) fn migrate_v57_tool_call_context_cleared(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_tool_call", "context_cleared_at_ms")? {
            transaction.execute_batch(
                "ALTER TABLE agent_tool_call ADD COLUMN context_cleared_at_ms INTEGER;",
            )?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 57)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
