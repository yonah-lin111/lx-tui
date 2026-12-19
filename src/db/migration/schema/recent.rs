//! SQLite 近期版本（v15–v37）建表、索引与表重建 DDL 文本常量。

/// v15 全局 todo 表：不按工作区/会话分区（同 `prompt_history` 的全局口径）。
pub(in crate::db::migration) const SCHEMA_V15_TODO: &str = r#"
CREATE TABLE IF NOT EXISTS todo (
    id TEXT PRIMARY KEY,
    text TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
    position INTEGER NOT NULL CHECK (position >= 0),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_position ON todo(position);
"#;

/// v18：消息附件（文件/文件夹/图片可见引用元数据，图片本体存本地路径）。
pub(in crate::db::migration) const SCHEMA_V18: &str = r#"
CREATE TABLE IF NOT EXISTS agent_message_attachment (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image')),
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
CREATE INDEX IF NOT EXISTS idx_agent_message_attachment_message
    ON agent_message_attachment(message_id, position);
"#;

/// v19：子 agent 输入队列、有序输入项与逐轮报告表。
pub(in crate::db::migration) const SCHEMA_V19: &str = r#"
CREATE TABLE IF NOT EXISTS agent_subagent_input (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    agent_id TEXT NOT NULL REFERENCES agent_subagent(external_id) ON DELETE CASCADE,
    dedupe_key TEXT NOT NULL UNIQUE,
    parent_call_id TEXT,
    parent_message_id TEXT REFERENCES agent_message(external_id) ON DELETE SET NULL,
    position INTEGER NOT NULL,
    priority INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL CHECK (status IN ('queued','running','completed','failed','interrupted','cancelled')),
    child_user_message_id TEXT REFERENCES agent_message(external_id) ON DELETE SET NULL,
    created_at_ms INTEGER NOT NULL,
    started_at_ms INTEGER,
    completed_at_ms INTEGER,
    error_code TEXT,
    UNIQUE(agent_id, position)
);
CREATE INDEX IF NOT EXISTS idx_subagent_input_next
    ON agent_subagent_input(agent_id, status, priority DESC, position);

CREATE TABLE IF NOT EXISTS agent_subagent_input_item (
    input_id TEXT NOT NULL REFERENCES agent_subagent_input(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('text','image')),
    text_content TEXT,
    label TEXT,
    archive_path TEXT,
    mime TEXT,
    content_hash TEXT,
    width INTEGER,
    height INTEGER,
    PRIMARY KEY(input_id, position)
);

CREATE TABLE IF NOT EXISTS agent_subagent_report (
    external_id TEXT PRIMARY KEY,
    agent_id TEXT NOT NULL REFERENCES agent_subagent(external_id) ON DELETE CASCADE,
    child_user_message_id TEXT REFERENCES agent_message(external_id) ON DELETE SET NULL,
    status TEXT NOT NULL CHECK (status IN ('completed','failed')),
    report_json TEXT NOT NULL,
    completed_at_ms INTEGER NOT NULL,
    delivered_at_ms INTEGER
);
CREATE INDEX IF NOT EXISTS idx_subagent_report_pending
    ON agent_subagent_report(agent_id, delivered_at_ms, completed_at_ms);
"#;

/// v20：附件表增加 `skill` kind（CHECK 约束无法 ALTER，必须整表重建）。
pub(in crate::db::migration) const SCHEMA_V20_ATTACHMENT: &str = r#"
CREATE TABLE agent_message_attachment_v20 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill')),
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

INSERT INTO agent_message_attachment_v20
    (id, external_id, message_id, position, kind, label, marker_start, marker_end,
     source_path, mime, width, height)
    SELECT id, external_id, message_id, position, kind, label, marker_start, marker_end,
           source_path, mime, width, height
    FROM agent_message_attachment;

DROP TABLE agent_message_attachment;

ALTER TABLE agent_message_attachment_v20 RENAME TO agent_message_attachment;

CREATE INDEX IF NOT EXISTS idx_agent_message_attachment_message
    ON agent_message_attachment(message_id, position);
"#;

/// v21：todo 表索引重构——废弃全局 `idx_todo_position`，改为按日期 `(entry_date, position)` 唯一。
pub(in crate::db::migration) const SCHEMA_V21_TODO_INDEXES: &str = r#"
DROP INDEX IF EXISTS idx_todo_position;
CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_date_position ON todo(entry_date, position);
CREATE INDEX IF NOT EXISTS idx_todo_date_status ON todo(entry_date, status);
CREATE INDEX IF NOT EXISTS idx_todo_entry_date ON todo(entry_date);
"#;

/// v22：会话中途模型切换时间线与提示词注入记录表（与消息/notice/compact 共用 sequence）。
pub(in crate::db::migration) const SCHEMA_V22_MODEL_SWITCH: &str = r#"
CREATE TABLE IF NOT EXISTS agent_model_switch (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    from_provider TEXT,
    from_model TEXT,
    from_variant TEXT,
    to_provider TEXT NOT NULL,
    to_model TEXT NOT NULL,
    to_variant TEXT,
    from_label TEXT,
    to_label TEXT NOT NULL,
    updated_sources_json TEXT NOT NULL DEFAULT '[]',
    injected_prompt TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_agent_model_switch_session_seq
    ON agent_model_switch(session_id, sequence);
"#;

/// v24：历史列表隐藏路径（删除仍存在于磁盘的 worktree 后防止自动扫描复活）。
pub(in crate::db::migration) const SCHEMA_V24: &str = r#"
CREATE TABLE IF NOT EXISTS workspace_hidden (
    path TEXT PRIMARY KEY,
    hidden_at TEXT NOT NULL
);
"#;

/// v25：每条 assistant 消息的回顾（summary + next_action + 生成模型/时间），并清理旧版遗留的已撤销 compact 行。
pub(in crate::db::migration) const SCHEMA_V25_RECAP: &str = r#"
CREATE TABLE IF NOT EXISTS agent_message_recap (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL UNIQUE REFERENCES agent_message(external_id) ON DELETE CASCADE,
    summary_text TEXT NOT NULL,
    next_action TEXT NOT NULL DEFAULT '',
    model_provider TEXT,
    model_id TEXT,
    variant TEXT,
    model_label TEXT NOT NULL,
    end_turn INTEGER NOT NULL DEFAULT 0,
    end_sequence INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_agent_message_recap_session
    ON agent_message_recap(session_id, created_at_ms);
-- 旧版本把撤销的 compact 检查点保留为 state='reverted'；新语义是物理删除，升级时清掉残留。
DELETE FROM agent_compact_checkpoint WHERE state = 'reverted';
"#;

/// v26：新增模型调用统计流水表 `usage_log` 及历史 `agent_message` 回填。
///
/// - `session_id` / `workspace_id` 为写入时刻的快照文本，故意不建外键约束：
///   删除会话或工作区后，历史账单与 Token 消耗统计仍须保留（与 `lx-agent` 一致）。
/// - `input_tokens` 为完整输入 Token（含 `cache_read_tokens` + `cache_write_tokens`），
///   前端计算 `fresh_input = max(0, input_tokens - cache_read_tokens - cache_write_tokens)`。
pub(in crate::db::migration) const SCHEMA_V26: &str = r#"
CREATE TABLE IF NOT EXISTS usage_log (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT,
    workspace_id TEXT,
    purpose TEXT NOT NULL CHECK (purpose IN ('chat', 'subagent', 'compaction', 'title', 'recap')),
    provider TEXT NOT NULL,
    model TEXT NOT NULL,
    input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (input_tokens >= 0),
    output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (output_tokens >= 0),
    cache_read_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cache_read_tokens >= 0),
    cache_write_tokens INTEGER NOT NULL DEFAULT 0 CHECK (cache_write_tokens >= 0),
    input_cost_usd REAL,
    output_cost_usd REAL,
    cache_read_cost_usd REAL,
    cache_write_cost_usd REAL,
    total_cost_usd REAL,
    duration_ms INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    status TEXT NOT NULL DEFAULT 'success' CHECK (status IN ('success', 'error', 'aborted')),
    error_message TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_usage_log_created_at
    ON usage_log(created_at_ms DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_usage_log_model
    ON usage_log(model);
CREATE INDEX IF NOT EXISTS idx_usage_log_provider
    ON usage_log(provider);
CREATE INDEX IF NOT EXISTS idx_usage_log_workspace
    ON usage_log(workspace_id);
CREATE INDEX IF NOT EXISTS idx_usage_log_session
    ON usage_log(session_id);

INSERT OR IGNORE INTO usage_log (
    external_id,
    session_id,
    workspace_id,
    purpose,
    provider,
    model,
    input_tokens,
    output_tokens,
    cache_read_tokens,
    cache_write_tokens,
    duration_ms,
    status,
    error_message,
    created_at_ms
)
SELECT
    'ulog-backfill-' || m.external_id,
    m.session_id,
    s.workspace_id,
    CASE WHEN s.source = 'subagent' THEN 'subagent' ELSE 'chat' END,
    COALESCE(NULLIF(TRIM(m.model_provider), ''), COALESCE(NULLIF(TRIM(s.model_provider), ''), 'unknown')),
    COALESCE(NULLIF(TRIM(m.model_id), ''), COALESCE(NULLIF(TRIM(s.model_id), ''), 'unknown')),
    COALESCE(m.input_tokens, 0),
    COALESCE(m.output_tokens, 0),
    COALESCE(m.cache_read_tokens, 0),
    COALESCE(m.cache_write_tokens, 0),
    CASE
        WHEN m.completed_at_ms IS NOT NULL AND m.completed_at_ms >= m.created_at_ms
        THEN m.completed_at_ms - m.created_at_ms
        ELSE NULL
    END,
    CASE m.status
        WHEN 'complete' THEN 'success'
        WHEN 'interrupted' THEN 'aborted'
        WHEN 'failed' THEN 'error'
        ELSE 'success'
    END,
    m.error_code,
    COALESCE(m.completed_at_ms, m.created_at_ms)
FROM agent_message m
LEFT JOIN agent_session s ON s.external_id = m.session_id
WHERE m.role = 'assistant'
  AND m.kind = 'chat'
  AND m.status IN ('complete', 'interrupted', 'failed')
  AND (
      m.input_tokens IS NOT NULL
      OR m.output_tokens IS NOT NULL
      OR m.cache_read_tokens IS NOT NULL
      OR m.cache_write_tokens IS NOT NULL
      OR m.status != 'complete'
  );
"#;

/// v27 增量 Schema：`todo` 表新增可空聚合组标识 `group_id` 与按日组索引。
pub(in crate::db::migration) const SCHEMA_V27_TODO_GROUP: &str = r#"
CREATE INDEX IF NOT EXISTS idx_todo_date_group ON todo(entry_date, group_id);
"#;

/// v28：会话 `source` 增加 `btw`；旁路问答的主 QA/批次/回答者关联表与级联触发器。
///
/// 会话表只能整表重建（SQLite 不能改 CHECK）。重建必须在关闭外键的独立事务内完成，
/// 否则 `DROP TABLE agent_session` 会级联删除全部消息。
pub(in crate::db::migration) const SCHEMA_V28_BTW: &str = r#"
DROP TRIGGER IF EXISTS trg_btw_thread_delete_child;
DROP TABLE IF EXISTS agent_session_v28;

CREATE TABLE agent_session_v28 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    workspace_id TEXT NOT NULL REFERENCES workspace(external_id) ON DELETE CASCADE,
    source TEXT NOT NULL DEFAULT 'native'
        CHECK (source IN ('native', 'subagent', 'btw')),
    title TEXT NOT NULL,
    first_user_message TEXT NOT NULL DEFAULT '',
    model_provider TEXT,
    model_id TEXT,
    variant TEXT,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'closed')),
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    agent_nickname TEXT,
    agent_role TEXT,
    agent_path TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    last_message_at_ms INTEGER NOT NULL,
    total_input_tokens INTEGER NOT NULL DEFAULT 0 CHECK (total_input_tokens >= 0),
    total_output_tokens INTEGER NOT NULL DEFAULT 0 CHECK (total_output_tokens >= 0),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0)
);

INSERT INTO agent_session_v28
    (id, external_id, workspace_id, source, title, first_user_message,
     model_provider, model_id, variant, status, archived, agent_nickname, agent_role,
     agent_path, created_at_ms, updated_at_ms, last_message_at_ms,
     total_input_tokens, total_output_tokens, revision)
SELECT id, external_id, workspace_id, source, title, first_user_message,
       model_provider, model_id, variant, status, archived, agent_nickname, agent_role,
       agent_path, created_at_ms, updated_at_ms, last_message_at_ms,
       total_input_tokens, total_output_tokens, revision
FROM agent_session;

DROP TABLE agent_session;

ALTER TABLE agent_session_v28 RENAME TO agent_session;

CREATE INDEX IF NOT EXISTS idx_agent_session_workspace_recent
    ON agent_session(workspace_id, archived, updated_at_ms DESC, id DESC);

CREATE TABLE IF NOT EXISTS agent_btw_thread (
    external_id TEXT PRIMARY KEY,
    parent_session_id TEXT NOT NULL
        REFERENCES agent_session(external_id) ON DELETE CASCADE,
    parent_user_message_id TEXT NOT NULL
        REFERENCES agent_message(external_id) ON DELETE CASCADE,
    child_session_id TEXT NOT NULL UNIQUE
        REFERENCES agent_session(external_id) ON DELETE CASCADE,
    title TEXT NOT NULL DEFAULT '',
    answerer_set_json TEXT NOT NULL DEFAULT '[]',
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(parent_session_id, parent_user_message_id)
);

CREATE INDEX IF NOT EXISTS idx_btw_thread_parent
    ON agent_btw_thread(parent_session_id);

CREATE TABLE IF NOT EXISTS agent_btw_batch (
    external_id TEXT PRIMARY KEY,
    thread_id TEXT NOT NULL REFERENCES agent_btw_thread(external_id) ON DELETE CASCADE,
    user_message_id TEXT NOT NULL UNIQUE
        REFERENCES agent_message(external_id) ON DELETE CASCADE,
    target_set_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN (
        'queued', 'running', 'completed', 'partial', 'failed', 'cancelled', 'interrupted'
    )),
    created_at_ms INTEGER NOT NULL,
    completed_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_btw_batch_thread
    ON agent_btw_batch(thread_id, created_at_ms);

CREATE TABLE IF NOT EXISTS agent_btw_recipient (
    external_id TEXT PRIMARY KEY,
    batch_id TEXT NOT NULL REFERENCES agent_btw_batch(external_id) ON DELETE CASCADE,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    target_kind TEXT NOT NULL CHECK (target_kind IN ('default', 'subagent')),
    target_key TEXT NOT NULL,
    agent_id TEXT,
    source_child_session_id TEXT,
    display_nickname TEXT NOT NULL,
    role_name TEXT,
    model_provider TEXT NOT NULL,
    model_id TEXT NOT NULL,
    variant TEXT,
    assistant_message_id TEXT UNIQUE
        REFERENCES agent_message(external_id) ON DELETE CASCADE,
    status TEXT NOT NULL CHECK (status IN (
        'queued', 'running', 'completed', 'failed', 'cancelled', 'interrupted'
    )),
    error_code TEXT,
    created_at_ms INTEGER NOT NULL,
    completed_at_ms INTEGER,
    UNIQUE(batch_id, target_kind, target_key),
    UNIQUE(batch_id, ordinal),
    CHECK (
        (target_kind = 'default' AND target_key = 'default' AND agent_id IS NULL)
        OR (target_kind = 'subagent' AND agent_id IS NOT NULL AND target_key = agent_id)
    )
);

CREATE INDEX IF NOT EXISTS idx_btw_recipient_batch
    ON agent_btw_recipient(batch_id, ordinal);

CREATE INDEX IF NOT EXISTS idx_btw_recipient_assistant
    ON agent_btw_recipient(assistant_message_id);

CREATE TRIGGER IF NOT EXISTS trg_btw_thread_delete_child
AFTER DELETE ON agent_btw_thread
BEGIN
    DELETE FROM agent_session
    WHERE external_id = OLD.child_session_id AND source = 'btw';
END;
"#;

/// v32：会话中途沙箱权限切换记录表（与消息/notice/compact/model_switch 共用 sequence）。
pub(in crate::db::migration) const SCHEMA_V32_PERMISSION_SWITCH: &str = r#"
CREATE TABLE IF NOT EXISTS agent_permission_switch (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    from_mode TEXT NOT NULL,
    to_mode TEXT NOT NULL,
    injected_prompt TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_agent_permission_switch_session_seq
    ON agent_permission_switch(session_id, sequence);
"#;

/// v35：工作区顶部标签、BSP 窗格布局与在开 Agent 记录持久化表（级联跟随工作区生命周期）。
pub(in crate::db::migration) const SCHEMA_V35_WORKSPACE_LAYOUT: &str = r#"
CREATE TABLE IF NOT EXISTS workspace_layout_state (
    workspace_id TEXT PRIMARY KEY
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    active_tab INTEGER NOT NULL DEFAULT 0 CHECK (active_tab >= 0),
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_tab (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT,
    layout_json TEXT NOT NULL,
    UNIQUE(workspace_id, position)
);
CREATE INDEX IF NOT EXISTS idx_workspace_tab_ws
    ON workspace_tab(workspace_id, position);

CREATE TABLE IF NOT EXISTS workspace_pane (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    tab_position INTEGER NOT NULL CHECK (tab_position >= 0),
    pane_ordinal INTEGER NOT NULL CHECK (pane_ordinal >= 0),
    view TEXT NOT NULL CHECK (view IN ('lx', 'terminal')),
    kind TEXT NOT NULL CHECK (kind IN ('terminal', 'placeholder')),
    lx_entry TEXT NOT NULL CHECK (lx_entry IN ('native', 'hybrid', 'automation', 'ai_web')),
    ai_web_site TEXT NOT NULL CHECK (ai_web_site IN ('deepseek', 'gemini', 'grok')),
    UNIQUE(workspace_id, tab_position, pane_ordinal)
);

CREATE TABLE IF NOT EXISTS workspace_agent (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    tab_position INTEGER NOT NULL CHECK (tab_position >= 0),
    pane_ordinal INTEGER NOT NULL CHECK (pane_ordinal >= 0),
    slot TEXT NOT NULL CHECK (slot IN ('lx', 'terminal')),
    lx_entry TEXT CHECK (lx_entry IS NULL OR lx_entry IN ('native', 'hybrid', 'automation', 'ai_web')),
    ai_web_site TEXT CHECK (ai_web_site IS NULL OR ai_web_site IN ('deepseek', 'gemini', 'grok')),
    lx_session_id TEXT,
    lx_session_title TEXT,
    model_provider TEXT,
    model_id TEXT,
    model_variant TEXT,
    terminal_agent_kind TEXT,
    terminal_command TEXT,
    title TEXT,
    prompt_item_id INTEGER,
    prompt_page_id INTEGER,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(workspace_id, tab_position, pane_ordinal, slot)
);
CREATE INDEX IF NOT EXISTS idx_workspace_agent_ws
    ON workspace_agent(workspace_id, tab_position, pane_ordinal);
"#;

/// v37：活跃工作区列表（顺序与当前激活项）、Git 分组展开/折叠状态（含 `Show git worktrees`）。
/// `workspace_agent.terminal_agent_exited` 列在迁移事务内按 `column_exists` 幂等补齐。
pub(in crate::db::migration) const SCHEMA_V37_ACTIVE_WS_AND_AGENT_EXIT: &str = r#"
CREATE TABLE IF NOT EXISTS workspace_open (
    position INTEGER PRIMARY KEY CHECK (position >= 0),
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1))
);
CREATE INDEX IF NOT EXISTS idx_workspace_open_ws
    ON workspace_open(workspace_id);

CREATE TABLE IF NOT EXISTS workspace_git_group_state (
    repo_root TEXT PRIMARY KEY,
    shown_git_worktrees INTEGER NOT NULL DEFAULT 0 CHECK (shown_git_worktrees IN (0, 1)),
    collapsed INTEGER NOT NULL DEFAULT 0 CHECK (collapsed IN (0, 1))
);
"#;

/// v41：附件表扩展 `mcp` / `subagent` / `external` kind（CHECK 约束无法 ALTER，整表重建）。
pub(in crate::db::migration) const SCHEMA_V41_ATTACHMENT: &str = r#"
CREATE TABLE agent_message_attachment_v41 (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    kind TEXT NOT NULL CHECK (kind IN ('file', 'folder', 'image', 'skill', 'mcp', 'subagent', 'external')),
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

INSERT INTO agent_message_attachment_v41
    (id, external_id, message_id, position, kind, label, marker_start, marker_end,
     source_path, mime, width, height)
    SELECT id, external_id, message_id, position, kind, label, marker_start, marker_end,
           source_path, mime, width, height
    FROM agent_message_attachment;

DROP TABLE agent_message_attachment;

ALTER TABLE agent_message_attachment_v41 RENAME TO agent_message_attachment;

CREATE INDEX IF NOT EXISTS idx_agent_message_attachment_message
    ON agent_message_attachment(message_id, position);
"#;

/// v43：会话生效目录切换时间线表（与消息/notice/compact/模型/权限切换共用 sequence）。
pub(in crate::db::migration) const SCHEMA_V43_CWD_SWITCH: &str = r#"
CREATE TABLE IF NOT EXISTS agent_cwd_switch (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence INTEGER NOT NULL,
    from_cwd TEXT NOT NULL,
    to_cwd TEXT NOT NULL,
    source TEXT NOT NULL CHECK (source IN ('user', 'tool', 'move')),
    injected_prompt TEXT NOT NULL DEFAULT '',
    created_at_ms INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);
CREATE INDEX IF NOT EXISTS idx_agent_cwd_switch_session_seq
    ON agent_cwd_switch(session_id, sequence);
"#;

/// v44：Agent 运行时 Hook 事件与持久化上下文注入表（只增表，不改旧表）。
pub(in crate::db::migration) const SCHEMA_V44_HOOK_EVENT: &str = r#"
CREATE TABLE IF NOT EXISTS agent_hook_event (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id       TEXT NOT NULL UNIQUE,
    session_id        TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence          INTEGER NOT NULL CHECK (sequence >= 0),
    event_name        TEXT NOT NULL,
    handler_type      TEXT NOT NULL CHECK (handler_type IN ('command','mcp_tool','prompt','agent')),
    source            TEXT NOT NULL CHECK (source IN ('user','project_local','repo')),
    source_label      TEXT NOT NULL,
    status            TEXT NOT NULL CHECK (status IN ('completed','failed','blocked','stopped')),
    status_message    TEXT,
    summary_text      TEXT NOT NULL DEFAULT '',
    entries_json      TEXT NOT NULL DEFAULT '[]',
    injected_context  TEXT,
    visible           INTEGER NOT NULL DEFAULT 1 CHECK (visible IN (0, 1)),
    duration_ms       INTEGER NOT NULL DEFAULT 0 CHECK (duration_ms >= 0),
    created_at_ms     INTEGER NOT NULL,
    UNIQUE(session_id, sequence)
);

CREATE INDEX IF NOT EXISTS idx_agent_hook_event_session_seq
    ON agent_hook_event(session_id, sequence);
"#;

/// v45：为 `agent_hook_event` 增加消息内步进锚点（`message_id` / `step_position`），
/// 支持轮内 Hook 按调用顺序内联到助手消息步骤时间线中并跨 `/resume` 还原。
pub(in crate::db::migration) const SCHEMA_V45_HOOK_EVENT_ANCHOR: &str = r#"
ALTER TABLE agent_hook_event ADD COLUMN message_id TEXT;
ALTER TABLE agent_hook_event ADD COLUMN step_position INTEGER;
CREATE INDEX IF NOT EXISTS idx_agent_hook_event_message
    ON agent_hook_event(message_id, step_position);
"#;

/// v46：为 `agent_hook_event` 增加 `detail_json`，保存触发命令摘要、条件详情与关联 `tool_call_id`。
pub(in crate::db::migration) const SCHEMA_V46_HOOK_EVENT_DETAIL: &str = r#"
ALTER TABLE agent_hook_event ADD COLUMN detail_json TEXT;
"#;

/// v54：上下文注入时间线表（同时支持轮中工具边界内联 `message_id+position` 与空闲/轮末独立 `sequence`）。
pub(in crate::db::migration) const SCHEMA_V54_CONTEXT_INJECTION: &str = r#"
CREATE TABLE IF NOT EXISTS agent_context_injection (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    message_id    TEXT REFERENCES agent_message(external_id) ON DELETE CASCADE,
    position      INTEGER CHECK (position IS NULL OR position >= 0),
    sequence      INTEGER CHECK (sequence IS NULL OR sequence >= 0),
    content       TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    UNIQUE(message_id, position)
);

CREATE INDEX IF NOT EXISTS idx_agent_context_injection_session
    ON agent_context_injection(session_id, message_id, position);

CREATE INDEX IF NOT EXISTS idx_agent_context_injection_seq
    ON agent_context_injection(session_id, sequence);
"#;

/// v55：工作模式（Build/Plan）切换历史、独立实施审批记录与主轮临时自动压缩游标。
pub(in crate::db::migration) const SCHEMA_V55_WORK_MODE_AND_AUTO_COMPACT: &str = r#"
CREATE TABLE IF NOT EXISTS agent_work_mode_switch (
    id            TEXT PRIMARY KEY,
    session_id    TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    sequence      INTEGER NOT NULL CHECK (sequence >= 0),
    from_mode     TEXT NOT NULL CHECK (from_mode IN ('build', 'plan')),
    to_mode       TEXT NOT NULL CHECK (to_mode IN ('build', 'plan')),
    epoch         INTEGER NOT NULL CHECK (epoch >= 0),
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_work_mode_switch_session
    ON agent_work_mode_switch(session_id, sequence, id);

CREATE TABLE IF NOT EXISTS agent_build_review (
    request_id      TEXT PRIMARY KEY,
    session_id      TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    epoch           INTEGER NOT NULL CHECK (epoch >= 0),
    body_kind       TEXT NOT NULL CHECK (body_kind IN ('proposal', 'documents')),
    title           TEXT NOT NULL,
    body_json       TEXT NOT NULL,
    content_version TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (status IN ('pending', 'approved', 'rejected', 'stale')),
    operation_id    TEXT UNIQUE,
    created_at_ms   INTEGER NOT NULL,
    resolved_at_ms  INTEGER
);

CREATE INDEX IF NOT EXISTS idx_agent_build_review_session
    ON agent_build_review(session_id, status, created_at_ms DESC);

CREATE TABLE IF NOT EXISTS agent_turn_compact_cursor (
    id                   TEXT PRIMARY KEY,
    session_id           TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    assistant_message_id TEXT NOT NULL REFERENCES agent_message(external_id) ON DELETE CASCADE,
    covered_position     INTEGER NOT NULL CHECK (covered_position >= 0),
    base_checkpoint_id   TEXT,
    operation_id         TEXT NOT NULL UNIQUE,
    summary_text         TEXT NOT NULL,
    model_label          TEXT NOT NULL,
    created_at_ms        INTEGER NOT NULL,
    UNIQUE(session_id, assistant_message_id)
);

CREATE INDEX IF NOT EXISTS idx_agent_turn_compact_cursor_session
    ON agent_turn_compact_cursor(session_id, assistant_message_id);
"#;
