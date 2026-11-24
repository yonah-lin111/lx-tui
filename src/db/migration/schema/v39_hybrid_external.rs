//! v39 迁移 DDL：Hybrid 外部 Agent 运行实例持久化表。

/// v39：新增 `agent_external_run` 表及按工作区、父会话与创建时间排序的索引。
pub(crate) const SCHEMA_V39_HYBRID_EXTERNAL: &str = r#"
CREATE TABLE IF NOT EXISTS agent_external_run (
    agent_id          TEXT PRIMARY KEY,
    workspace_id      TEXT NOT NULL,
    parent_session_id TEXT NOT NULL,
    provider          TEXT NOT NULL,
    acp_session_id    TEXT NOT NULL,
    title             TEXT NOT NULL,
    cwd               TEXT NOT NULL,
    model             TEXT,
    status            TEXT NOT NULL,
    last_report       TEXT,
    error_message     TEXT,
    transcript_json   TEXT NOT NULL DEFAULT '[]',
    created_at_ms     INTEGER NOT NULL,
    updated_at_ms     INTEGER NOT NULL,
    completed_at_ms   INTEGER,
    FOREIGN KEY (workspace_id) REFERENCES workspace(external_id) ON DELETE CASCADE,
    FOREIGN KEY (parent_session_id) REFERENCES agent_session(external_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_agent_external_run_parent
    ON agent_external_run (workspace_id, parent_session_id, created_at_ms ASC);
"#;
