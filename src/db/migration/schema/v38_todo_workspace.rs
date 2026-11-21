//! v38 迁移 DDL：Todo 工作区绑定列索引重建。

/// v38：todo 表新增 `workspace_key` 作用域列并重建作用域级索引。
/// - `workspace_key = ''` 表示全局 Todo（升级前全部存量数据默认落入全局）；
/// - `workspace_key = '<repo_key path>'` 表示绑定到该工作区的独立 Todo；
/// - 废弃仅按日期唯一的 `idx_todo_date_position`，改为 `(workspace_key, entry_date, position)` 唯一。
#[allow(dead_code)] // Will be wired in v38 migration commit immediately after
pub(in crate::db::migration) const SCHEMA_V38_TODO_WORKSPACE_INDEXES: &str = r#"
DROP INDEX IF EXISTS idx_todo_date_position;
DROP INDEX IF EXISTS idx_todo_date_status;
DROP INDEX IF EXISTS idx_todo_date_group;
CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_scope_date_position
    ON todo(workspace_key, entry_date, position);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_status
    ON todo(workspace_key, entry_date, status);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_group
    ON todo(workspace_key, entry_date, group_id);
CREATE INDEX IF NOT EXISTS idx_todo_workspace_key
    ON todo(workspace_key);
"#;
