//! v53 迁移：重建 `agent_message_attachment` 放行 `kind = 'remote'`。
//!
//! SQLite 无法直接 `ALTER TABLE` 修改 `CHECK` 约束；参照 `v41` 整表重建流程，
//! 在关闭外键的独立事务内搬运已有附件、校验行数与外键完整性，再推进 `user_version = 53`。

use super::{Database, DbError, Result, ensure_no_foreign_key_violation};

const MIGRATE_V53_ATTACHMENT: &str = r#"
CREATE TABLE agent_message_attachment_v53 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external', 'remote')),
    label TEXT NOT NULL,
    marker_start INTEGER,
    marker_end INTEGER,
    source_path TEXT,
    mime TEXT,
    width INTEGER,
    height INTEGER,
    UNIQUE(message_id, position),
    CHECK ((marker_start IS NULL AND marker_end IS NULL) OR
           (marker_start >= 0 AND marker_end > marker_start)),
    CHECK (kind <> 'image' OR
           (mime IN ('image/png', 'image/jpeg') AND source_path IS NOT NULL
            AND width > 0 AND height > 0))
);

INSERT INTO agent_message_attachment_v53
    (id, external_id, message_id, position, kind, label, marker_start, marker_end,
     source_path, mime, width, height)
    SELECT id, external_id, message_id, position, kind, label, marker_start, marker_end,
           source_path, mime, width, height
    FROM agent_message_attachment;

DROP TABLE agent_message_attachment;

ALTER TABLE agent_message_attachment_v53 RENAME TO agent_message_attachment;

CREATE INDEX IF NOT EXISTS idx_agent_message_attachment_message
    ON agent_message_attachment(message_id, position);
"#;

impl Database {
    /// v53：重建 `agent_message_attachment` 扩展 `kind` 约束包含 `'remote'`。
    pub(super) fn migrate_v53_remote_attachment(&mut self) -> Result<()> {
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            let before: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM agent_message_attachment",
                [],
                |row| row.get(0),
            )?;
            let ddl: Option<String> = transaction
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'agent_message_attachment'",
                    [],
                    |row| row.get(0),
                )
                .ok();
            let already_allows_remote = ddl.as_deref().is_some_and(|sql| sql.contains("'remote'"));
            if !already_allows_remote {
                transaction.execute_batch(MIGRATE_V53_ATTACHMENT)?;
                let after: i64 = transaction.query_row(
                    "SELECT COUNT(*) FROM agent_message_attachment",
                    [],
                    |row| row.get(0),
                )?;
                if before != after {
                    return Err(DbError::ForeignKeyViolation);
                }
            }
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 53)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }
}

#[cfg(test)]
mod tests;
