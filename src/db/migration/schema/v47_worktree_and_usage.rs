//! v47 迁移 DDL：`/usage` 卡片持久化表 `agent_message_usage`（`workspace_agent` worktree 列在迁移函数中幂等追加）。

/// v47：`workspace_agent` 增量追加的 worktree 绑定列（迁移内按 `column_exists` 幂等补齐）。
pub(in crate::db::migration) const SCHEMA_V47_WORKSPACE_AGENT_COLUMNS: [(&str, &str); 3] = [
    ("worktree_path", "TEXT"),
    ("worktree_branch", "TEXT"),
    ("worktree_manual", "INTEGER NOT NULL DEFAULT 0"),
];

/// v47：新增 `agent_message_usage` 表及按会话与创建时间排序的索引。
pub(in crate::db::migration) const SCHEMA_V47_MESSAGE_USAGE: &str = r#"
CREATE TABLE IF NOT EXISTS agent_message_usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL UNIQUE REFERENCES agent_message(external_id) ON DELETE CASCADE,
    payload_json TEXT NOT NULL,
    end_turn INTEGER NOT NULL CHECK (end_turn >= 0),
    end_sequence INTEGER NOT NULL CHECK (end_sequence >= 0),
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_message_usage_session
    ON agent_message_usage(session_id, created_at_ms ASC, id ASC);
"#;
