//! v50 迁移：为 `todo` 表新增 `workspace_id` 外键列（`REFERENCES workspace(external_id) ON DELETE CASCADE`），
//! 与 `workspace_prompt` / `agent_session` 对齐级联删除语义：
//! - 全局 Todo（`workspace_key = ''`）：`workspace_id = NULL`，绝不受工作区删除影响；
//! - 工作区 Todo（`workspace_key != ''`）：匹配 `workspace(path)`（含本地规范路径）回填 `workspace_id`；
//! - 老库中已无对应 `workspace` 行的孤儿工作区 Todo：迁入全局作用域（`workspace_key = ''`、`workspace_id = NULL`）
//!   并按 `entry_date` 重排全局 `position`，避免唯一索引冲突与静默丢失用户待办。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::params;

use crate::app::state::is_remote_workspace_key;

use super::{Database, Result, ensure_no_foreign_key_violation};

const CREATE_TODO_V50_SQL: &str = r#"
DROP TABLE IF EXISTS todo_v50;
CREATE TABLE todo_v50 (
    id TEXT PRIMARY KEY,
    workspace_key TEXT NOT NULL DEFAULT '',
    workspace_id TEXT REFERENCES workspace(external_id) ON DELETE CASCADE,
    entry_date TEXT NOT NULL,
    text TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
    priority TEXT NOT NULL DEFAULT 'P3' CHECK (priority IN ('P0', 'P1', 'P2', 'P3')),
    completed_date TEXT,
    position INTEGER NOT NULL CHECK (position >= 0),
    group_id TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
"#;

const CREATE_TODO_V50_INDEXES_SQL: &str = r#"
CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_scope_date_position
    ON todo(workspace_key, entry_date, position);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_status
    ON todo(workspace_key, entry_date, status);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_group
    ON todo(workspace_key, entry_date, group_id);
CREATE INDEX IF NOT EXISTS idx_todo_workspace_key
    ON todo(workspace_key);
CREATE INDEX IF NOT EXISTS idx_todo_workspace_id
    ON todo(workspace_id);
"#;

struct LegacyTodoRow {
    id: String,
    workspace_key: String,
    entry_date: String,
    text: String,
    status: String,
    priority: String,
    completed_date: Option<String>,
    position: i64,
    group_id: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Database {
    /// v50：整表重建 `todo` 以增加 `workspace_id REFERENCES workspace(external_id) ON DELETE CASCADE`。
    pub(super) fn migrate_v50_todo_workspace_fk(&mut self) -> Result<()> {
        let already_has_fk = self
            .conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'todo'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .is_some_and(|sql| {
                sql.contains("workspace_id")
                    && sql.contains("REFERENCES workspace(external_id) ON DELETE CASCADE")
            });
        if already_has_fk {
            let transaction = self.write_transaction()?;
            transaction.execute_batch(CREATE_TODO_V50_INDEXES_SQL)?;
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 50)?;
            transaction.commit()?;
            return Ok(());
        }

        // 重建表需在事务外临时关闭外键，并在退出闭包后无条件恢复。
        self.conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let result = (|| -> Result<()> {
            let transaction = self.write_transaction()?;
            transaction.execute_batch(CREATE_TODO_V50_SQL)?;

            // 读取现有 workspace 映射：原始 path 与本地 canonical path 均映射到 external_id。
            let mut exact_ws: HashMap<String, String> = HashMap::new();
            let mut canon_ws: HashMap<PathBuf, String> = HashMap::new();
            {
                let mut stmt = transaction.prepare(
                    "SELECT external_id, path FROM workspace WHERE path IS NOT NULL AND path != ''",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?;
                for row in rows {
                    let (ext_id, path) = row?;
                    exact_ws.insert(path.clone(), ext_id.clone());
                    let p = Path::new(&path);
                    if !is_remote_workspace_key(p)
                        && let Ok(canon) = std::fs::canonicalize(p)
                    {
                        canon_ws.entry(canon).or_insert(ext_id);
                    }
                }
            }

            // 读取旧 todo 全量行，保持原相对顺序。
            let mut legacy_rows = Vec::new();
            {
                let mut stmt = transaction.prepare(
                    "SELECT id, workspace_key, entry_date, text, status, priority,
                            completed_date, position, group_id, created_at_ms, updated_at_ms
                     FROM todo
                     ORDER BY workspace_key ASC, entry_date ASC, position ASC, id ASC",
                )?;
                let rows = stmt.query_map([], |row| {
                    Ok(LegacyTodoRow {
                        id: row.get(0)?,
                        workspace_key: row.get(1)?,
                        entry_date: row.get(2)?,
                        text: row.get(3)?,
                        status: row.get(4)?,
                        priority: row.get(5)?,
                        completed_date: row.get(6)?,
                        position: row.get(7)?,
                        group_id: row.get(8)?,
                        created_at_ms: row.get(9)?,
                        updated_at_ms: row.get(10)?,
                    })
                })?;
                for row in rows {
                    legacy_rows.push(row?);
                }
            }

            let mut migrated_global_dates: BTreeSet<String> = BTreeSet::new();
            let mut global_rows_by_date: BTreeMap<String, Vec<(bool, LegacyTodoRow)>> =
                BTreeMap::new();

            for row in legacy_rows {
                if row.workspace_key.is_empty() {
                    global_rows_by_date
                        .entry(row.entry_date.clone())
                        .or_default()
                        .push((false, row));
                    continue;
                }
                let matched_ws_id = exact_ws.get(&row.workspace_key).cloned().or_else(|| {
                    let p = Path::new(&row.workspace_key);
                    (!is_remote_workspace_key(p))
                        .then(|| std::fs::canonicalize(p).ok())
                        .flatten()
                        .and_then(|canon| canon_ws.get(&canon).cloned())
                });
                if let Some(ws_id) = matched_ws_id {
                    transaction.execute(
                        "INSERT INTO todo_v50
                             (id, workspace_key, workspace_id, entry_date, text, status, priority,
                              completed_date, position, group_id, created_at_ms, updated_at_ms)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                        params![
                            row.id,
                            row.workspace_key,
                            ws_id,
                            row.entry_date,
                            row.text,
                            row.status,
                            row.priority,
                            row.completed_date,
                            row.position,
                            row.group_id,
                            row.created_at_ms,
                            row.updated_at_ms,
                        ],
                    )?;
                } else {
                    // 孤儿工作区 Todo：归入全局作用域，清除跨作用域 group_id 并重排全局位置。
                    migrated_global_dates.insert(row.entry_date.clone());
                    global_rows_by_date
                        .entry(row.entry_date.clone())
                        .or_default()
                        .push((true, row));
                }
            }

            // 写入全局作用域行：原全局行在前、迁入孤儿行顺延在后，按 0..n 密集编号。
            for (date, mut items) in global_rows_by_date {
                let needs_renumber = migrated_global_dates.contains(&date);
                if needs_renumber {
                    items.sort_by_key(|(is_orphan, row)| (*is_orphan, row.position));
                }
                for (idx, (is_orphan, row)) in items.into_iter().enumerate() {
                    let position = if needs_renumber {
                        idx as i64
                    } else {
                        row.position
                    };
                    let group_id = if is_orphan { None } else { row.group_id };
                    transaction.execute(
                        "INSERT INTO todo_v50
                             (id, workspace_key, workspace_id, entry_date, text, status, priority,
                              completed_date, position, group_id, created_at_ms, updated_at_ms)
                         VALUES (?1, '', NULL, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            row.id,
                            row.entry_date,
                            row.text,
                            row.status,
                            row.priority,
                            row.completed_date,
                            position,
                            group_id,
                            row.created_at_ms,
                            row.updated_at_ms,
                        ],
                    )?;
                }
            }

            transaction.execute_batch(
                "DROP TABLE todo;
                 ALTER TABLE todo_v50 RENAME TO todo;",
            )?;
            transaction.execute_batch(CREATE_TODO_V50_INDEXES_SQL)?;
            ensure_no_foreign_key_violation(&transaction)?;
            transaction.pragma_update(None, "user_version", 50)?;
            transaction.commit()?;
            Ok(())
        })();
        self.conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
    use crate::db::{Database, SCHEMA_VERSION};

    #[test]
    fn v50_migrates_workspace_todos_with_fk_preserves_global_and_rescues_orphans() {
        let mut db = Database::open_in_memory().expect("open");
        let ws = Path::new("/tmp/lx-v50-ws");
        db.record_workspace_open(ws, "ws").expect("ws");

        // 模拟 v49 旧表结构（无 workspace_id 列与外键）。
        db.conn
            .execute_batch(
                r#"
                PRAGMA foreign_keys = OFF;
                DROP TABLE todo;
                CREATE TABLE todo (
                    id TEXT PRIMARY KEY,
                    workspace_key TEXT NOT NULL DEFAULT '',
                    entry_date TEXT NOT NULL,
                    text TEXT NOT NULL,
                    status TEXT NOT NULL DEFAULT 'todo' CHECK (status IN ('todo', 'in_progress', 'done')),
                    priority TEXT NOT NULL DEFAULT 'P3' CHECK (priority IN ('P0', 'P1', 'P2', 'P3')),
                    completed_date TEXT,
                    position INTEGER NOT NULL CHECK (position >= 0),
                    group_id TEXT,
                    created_at_ms INTEGER NOT NULL,
                    updated_at_ms INTEGER NOT NULL
                );
                INSERT INTO todo (id, workspace_key, entry_date, text, status, priority, position, created_at_ms, updated_at_ms)
                VALUES
                    ('t-global', '', '2026-12-10', 'global task', 'todo', 'P2', 0, 100, 100),
                    ('t-ws', '/tmp/lx-v50-ws', '2026-12-10', 'ws task', 'todo', 'P1', 0, 100, 100),
                    ('t-orphan', '/tmp/lx-v50-deleted-ws', '2026-12-10', 'orphan task', 'todo', 'P3', 0, 100, 100);
                PRAGMA user_version = 49;
                PRAGMA foreign_keys = ON;
                "#,
            )
            .expect("seed v49");

        db.migrate().expect("migrate v49 -> v50");
        let version: i64 = db
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, SCHEMA_VERSION);

        // 全局与孤儿（迁入全局）均完好且无位置冲突，工作区 Todo 已绑定外键。
        let all = db.list_todos().expect("all todos");
        assert_eq!(all.len(), 3);
        let global_ids: Vec<&str> = all
            .iter()
            .filter(|t| t.workspace_key.is_empty())
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(global_ids, vec!["t-global", "t-orphan"]);

        // 删除工作区应通过外键 ON DELETE CASCADE 自动删除 t-ws，同时保留全局 t-global 与 t-orphan。
        db.delete_workspace(ws).expect("delete ws");
        let remaining = db.list_todos().expect("remaining todos");
        let remaining_ids: Vec<&str> = remaining.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(remaining_ids, vec!["t-global", "t-orphan"]);

        // 新写入工作区 Todo 与全局 Todo 均正常落库，删工作区继续级联。
        let ws2 = Path::new("/tmp/lx-v50-ws2");
        db.record_workspace_open(ws2, "ws2").expect("ws2");
        let mut ws2_todo = TodoRecord::new_on(
            "2026-12-11",
            "ws2 task",
            TodoStatus::Todo,
            TodoPriority::P2,
            0,
        )
        .with_workspace_key("/tmp/lx-v50-ws2");
        ws2_todo.id = "t-ws2".into();
        db.save_todo(&ws2_todo).expect("save ws2 todo");
        let mut global2_todo = TodoRecord::new_on(
            "2026-12-11",
            "global task 2",
            TodoStatus::Todo,
            TodoPriority::P2,
            0,
        );
        global2_todo.id = "t-global2".into();
        db.save_todo(&global2_todo).expect("save global2 todo");
        db.delete_workspace(ws2).expect("delete ws2");
        let after_ids: Vec<String> = db
            .list_todos()
            .expect("after")
            .into_iter()
            .map(|t| t.id)
            .collect();
        assert!(after_ids.contains(&"t-global2".to_string()));
        assert!(!after_ids.contains(&"t-ws2".to_string()));
    }

    #[test]
    fn workspace_delete_preview_aggregates_sessions_prompts_and_todos_without_global() {
        let db = Database::open_in_memory().expect("open");
        let ws = Path::new("/tmp/lx-preview-main");
        let wt = Path::new("/tmp/lx-preview-wt");
        db.record_workspace_open(ws, "main").expect("ws");
        db.record_workspace_open(wt, "wt").expect("wt");

        // 创建主会话（native）、子代理会话（subagent，不计入）、文件夹、提示词、工作区 Todo 与全局 Todo。
        let ws_id = db.workspace_external_id(ws).expect("ws_id").expect("some");
        let wt_id = db.workspace_external_id(wt).expect("wt_id").expect("some");
        db.conn
            .execute_batch(&format!(
                r#"
                INSERT INTO agent_session
                    (external_id, workspace_id, source, title, first_user_message, status, archived, created_at_ms, updated_at_ms, last_message_at_ms)
                VALUES
                    ('s-1', '{ws_id}', 'native', 'Main', 'hi', 'active', 0, 100, 100, 100),
                    ('s-sub', '{ws_id}', 'subagent', 'Sub', 'sub', 'active', 0, 100, 100, 100),
                    ('s-2', '{wt_id}', 'native', 'Wt', 'hi wt', 'active', 0, 100, 100, 100);
                "#
            ))
            .expect("seed sessions");
        let folder_id = db.create_folder(ws, None, "FolderA").expect("folder");
        let _ = db
            .create_prompt(
                ws,
                Some(folder_id),
                "PromptA",
                &[("Page 1".to_string(), "body".to_string())],
            )
            .expect("prompt");
        let mut ws_todo = TodoRecord::new_on(
            "2026-12-11",
            "ws todo",
            TodoStatus::Todo,
            TodoPriority::P2,
            0,
        )
        .with_workspace_key("/tmp/lx-preview-main");
        ws_todo.id = "t-prev-ws".into();
        db.save_todo(&ws_todo).expect("ws todo");
        let mut global_todo = TodoRecord::new_on(
            "2026-12-11",
            "global todo",
            TodoStatus::Todo,
            TodoPriority::P2,
            0,
        );
        global_todo.id = "t-prev-global".into();
        db.save_todo(&global_todo).expect("global todo");

        let preview = db
            .workspace_delete_preview(&[ws.to_path_buf(), wt.to_path_buf()])
            .expect("preview");
        assert_eq!(preview.sessions, 2);
        assert_eq!(preview.prompt_items, 1);
        assert_eq!(preview.prompt_folders, 1);
        assert_eq!(preview.todos, 1, "不得计入全局 Todo");
    }
}
