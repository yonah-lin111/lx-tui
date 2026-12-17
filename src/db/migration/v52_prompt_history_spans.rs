//! v52 迁移：重建 `prompt_history` 移除 `text UNIQUE` 约束并新增 `spans_json` 列。
//!
//! 对齐 `opencode-v2` 提示词历史规则：
//! - 仅相邻去重（保留非相邻重复），因此必须解除 `text UNIQUE`；
//! - 持久化 `TrackedSpans` JSON（默认 `'[]'`），召回时完整恢复 `@mention` / `@[refer-*]` 高亮与原子删除区间；
//! - 升级时保留最近 50 条历史。

use super::{Database, Result, ensure_no_foreign_key_violation};

const MIGRATE_V52_PROMPT_HISTORY: &str = r#"
CREATE TABLE prompt_history_v52 (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    text          TEXT    NOT NULL,
    spans_json    TEXT    NOT NULL DEFAULT '[]',
    updated_at_ms INTEGER NOT NULL
);

INSERT INTO prompt_history_v52 (id, text, spans_json, updated_at_ms)
SELECT id, text, '[]', updated_at_ms
FROM prompt_history
ORDER BY updated_at_ms DESC, id DESC
LIMIT 50;

DROP TABLE prompt_history;
ALTER TABLE prompt_history_v52 RENAME TO prompt_history;

CREATE INDEX IF NOT EXISTS idx_prompt_history_updated
    ON prompt_history(updated_at_ms DESC, id DESC);
"#;

impl Database {
    /// v52：重建 `prompt_history`（无外键引用，单事务原子完成）。
    pub(super) fn migrate_v52_prompt_history_spans(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !super::column_exists(&transaction, "prompt_history", "spans_json")? {
            transaction.execute_batch(MIGRATE_V52_PROMPT_HISTORY)?;
        }
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 52)?;
        transaction.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
