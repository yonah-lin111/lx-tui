//! v38 迁移测试：`todo.workspace_key` 增量加列、作用域级索引重建、存量归入全局、Prompt 绑定保留与幂等性。

use rusqlite::params;

use super::*;
use crate::db::{PromptPageInput, PromptTodoBinding, SCHEMA_VERSION_FOR_TESTS};

const V38_INDEXES: [&str; 4] = [
    "idx_todo_scope_date_position",
    "idx_todo_scope_date_status",
    "idx_todo_scope_date_group",
    "idx_todo_workspace_key",
];

const V37_DROPPED_INDEXES: [&str; 3] = [
    "idx_todo_date_position",
    "idx_todo_date_status",
    "idx_todo_date_group",
];

fn index_exists(database: &Database, name: &str) -> bool {
    let count: i64 = database
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
            params![name],
            |row| row.get(0),
        )
        .expect("query index");
    count == 1
}

fn index_is_unique(database: &Database, table: &str, name: &str) -> bool {
    let mut statement = database
        .connection()
        .prepare(&format!("PRAGMA index_list('{table}')"))
        .expect("prepare index_list");
    let mut rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
        })
        .expect("query index_list");
    rows.any(|row| row.is_ok_and(|(idx_name, unique)| idx_name == name && unique == 1))
}

fn assert_v38_todo_schema(database: &Database) {
    let version: i64 = database
        .connection()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("user_version");
    assert_eq!(version, SCHEMA_VERSION);
    assert_eq!(version, SCHEMA_VERSION_FOR_TESTS);

    let todo_columns = columns(database, "todo");
    assert!(
        todo_columns.contains(&"workspace_key".to_string()),
        "missing workspace_key column: {todo_columns:?}"
    );

    let mut info_stmt = database
        .connection()
        .prepare("PRAGMA table_info('todo')")
        .expect("table_info");
    let ws_meta: (i64, Option<String>) = info_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })
        .expect("query table_info")
        .filter_map(|row| row.ok())
        .find(|(name, _, _)| name == "workspace_key")
        .map(|(_, not_null, default_value)| (not_null, default_value))
        .expect("workspace_key metadata");
    assert_eq!(ws_meta.0, 1, "workspace_key must be NOT NULL");
    assert_eq!(
        ws_meta.1.as_deref(),
        Some("''"),
        "workspace_key must default to empty string"
    );

    for name in V38_INDEXES {
        assert!(index_exists(database, name), "missing v38 index {name}");
    }
    assert!(
        index_is_unique(database, "todo", "idx_todo_scope_date_position"),
        "idx_todo_scope_date_position must be UNIQUE"
    );
    for name in V37_DROPPED_INDEXES {
        assert!(
            !index_exists(database, name),
            "legacy index {name} must be dropped"
        );
    }
}

fn assert_db_healthy(database: &Database) {
    let integrity: String = database
        .connection()
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity_check");
    assert_eq!(integrity, "ok");

    let mut fk_stmt = database
        .connection()
        .prepare("PRAGMA foreign_key_check")
        .expect("prepare foreign_key_check");
    let violations: Vec<String> = fk_stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query foreign_key_check")
        .collect::<std::result::Result<_, _>>()
        .expect("collect foreign_key_check");
    assert!(
        violations.is_empty(),
        "unexpected foreign key violations: {violations:?}"
    );
}

#[test]
fn fresh_db_creates_v38_todo_workspace_schema_and_indexes() {
    let path = temp_db_path("v38-fresh");
    let dir = path.parent().expect("parent").to_path_buf();

    let database = Database::open(&path).expect("open fresh v38");
    const {
        assert!(SCHEMA_VERSION >= 38);
    }
    assert_eq!(SCHEMA_VERSION, SCHEMA_VERSION_FOR_TESTS);
    assert_v38_todo_schema(&database);
    assert_db_healthy(&database);

    drop(database);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v37_database_upgrades_to_v38_preserving_todos_prompt_binding_and_scope_uniqueness() {
    let path = temp_db_path("v37-to-v38");
    let dir = path.parent().expect("parent").to_path_buf();
    let workspace = workspace_path("v37-to-v38");

    {
        let database = Database::open(&path).expect("seed base");
        database
            .trust_workspace(&workspace, "ws")
            .expect("trust workspace");
        database
            .create_prompt_with_bindings(
                &workspace,
                None,
                "bound-prompt",
                &[
                    PromptPageInput {
                        name: "Page 1".into(),
                        content: "follow up todo".into(),
                        todo_binding: Some(PromptTodoBinding::Item("todo-d1-1".into())),
                    },
                    PromptPageInput {
                        name: "Page 2".into(),
                        content: "follow up group".into(),
                        todo_binding: Some(PromptTodoBinding::Group("tgrp-legacy".into())),
                    },
                ],
            )
            .expect("create prompt with bindings");

        // 模拟 v37 旧表：无 workspace_key 列，保留旧日期索引，写入跨多日与含聚合组的存量数据。
        database
            .connection()
            .execute_batch(
                r#"DROP TABLE todo;
                   CREATE TABLE todo (
                       id TEXT PRIMARY KEY,
                       text TEXT NOT NULL,
                       status TEXT NOT NULL DEFAULT 'todo'
                           CHECK (status IN ('todo', 'in_progress', 'done')),
                       position INTEGER NOT NULL CHECK (position >= 0),
                       created_at_ms INTEGER NOT NULL,
                       updated_at_ms INTEGER NOT NULL,
                       entry_date TEXT NOT NULL DEFAULT '',
                       priority TEXT NOT NULL DEFAULT 'P1',
                       completed_date TEXT,
                       group_id TEXT
                   );
                   CREATE UNIQUE INDEX idx_todo_date_position ON todo(entry_date, position);
                   CREATE INDEX idx_todo_date_status ON todo(entry_date, status);
                   CREATE INDEX idx_todo_entry_date ON todo(entry_date);
                   CREATE INDEX idx_todo_date_group ON todo(entry_date, group_id);
                   INSERT INTO todo
                       (id, text, status, position, created_at_ms, updated_at_ms,
                        entry_date, priority, completed_date, group_id)
                   VALUES
                       ('todo-d1-1', 'day1 solo', 'done', 0, 100, 100,
                        '2026-11-19', 'P0', '2026-11-19', NULL),
                       ('todo-d2-g1', 'day2 group first', 'todo', 0, 200, 200,
                        '2026-11-20', 'P1', NULL, 'tgrp-legacy'),
                       ('todo-d2-g2', 'day2 group second', 'in_progress', 1, 201, 201,
                        '2026-11-20', 'P2', NULL, 'tgrp-legacy'),
                       ('todo-d2-solo', 'day2 solo', 'todo', 2, 202, 202,
                        '2026-11-20', 'P3', NULL, NULL);
                   PRAGMA user_version = 37;"#,
            )
            .expect("downgrade todo to v37");
    }

    let upgraded = Database::open(&path).expect("upgrade v37 -> v38");
    assert_v38_todo_schema(&upgraded);
    assert_db_healthy(&upgraded);

    // 全部存量数据默认归入 Global（workspace_key = ''），其余字段完好无损。
    #[derive(Debug, PartialEq, Eq)]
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
    }

    let mut rows_stmt = upgraded
        .connection()
        .prepare(
            "SELECT id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id
             FROM todo
             ORDER BY entry_date ASC, position ASC, id ASC",
        )
        .expect("prepare todo query");
    let rows: Vec<LegacyTodoRow> = rows_stmt
        .query_map([], |row| {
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
            })
        })
        .expect("query todos")
        .collect::<std::result::Result<_, _>>()
        .expect("collect todos");

    assert_eq!(
        rows,
        vec![
            LegacyTodoRow {
                id: "todo-d1-1".into(),
                workspace_key: String::new(),
                entry_date: "2026-11-19".into(),
                text: "day1 solo".into(),
                status: "done".into(),
                priority: "P0".into(),
                completed_date: Some("2026-11-19".into()),
                position: 0,
                group_id: None,
            },
            LegacyTodoRow {
                id: "todo-d2-g1".into(),
                workspace_key: String::new(),
                entry_date: "2026-11-20".into(),
                text: "day2 group first".into(),
                status: "todo".into(),
                priority: "P1".into(),
                completed_date: None,
                position: 0,
                group_id: Some("tgrp-legacy".into()),
            },
            LegacyTodoRow {
                id: "todo-d2-g2".into(),
                workspace_key: String::new(),
                entry_date: "2026-11-20".into(),
                text: "day2 group second".into(),
                status: "in_progress".into(),
                priority: "P2".into(),
                completed_date: None,
                position: 1,
                group_id: Some("tgrp-legacy".into()),
            },
            LegacyTodoRow {
                id: "todo-d2-solo".into(),
                workspace_key: String::new(),
                entry_date: "2026-11-20".into(),
                text: "day2 solo".into(),
                status: "todo".into(),
                priority: "P3".into(),
                completed_date: None,
                position: 2,
                group_id: None,
            },
        ]
    );
    assert_eq!(upgraded.list_todos().expect("list_todos").len(), 4);

    // Prompt 页与 Todo 绑定在 v38 升级后完好保留。
    let prompts = upgraded.list_prompts(&workspace).expect("list_prompts");
    assert_eq!(prompts.len(), 1);
    assert_eq!(
        prompts[0].pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-d1-1".into()))
    );
    assert_eq!(
        prompts[0].pages[1].todo_binding,
        Some(PromptTodoBinding::Group("tgrp-legacy".into()))
    );

    // 两个不同作用域可以在同一 (entry_date, position) 独立写入（Global 已占用 position=0）。
    upgraded
        .connection()
        .execute(
            "INSERT INTO todo
                 (id, workspace_key, text, status, position, created_at_ms, updated_at_ms,
                  entry_date, priority, completed_date, group_id)
             VALUES (?1, ?2, ?3, 'todo', 0, 300, 300, '2026-11-20', 'P1', NULL, NULL)",
            params!["todo-ws-a", "/tmp/ws-alpha", "alpha item"],
        )
        .expect("insert scope alpha at same date/position");
    upgraded
        .connection()
        .execute(
            "INSERT INTO todo
                 (id, workspace_key, text, status, position, created_at_ms, updated_at_ms,
                  entry_date, priority, completed_date, group_id)
             VALUES (?1, ?2, ?3, 'todo', 0, 301, 301, '2026-11-20', 'P1', NULL, NULL)",
            params!["todo-ws-b", "/tmp/ws-beta", "beta item"],
        )
        .expect("insert scope beta at same date/position");

    // 同一作用域内重复 (workspace_key, entry_date, position) 仍被唯一索引拦截。
    let duplicate = upgraded.connection().execute(
        "INSERT INTO todo
             (id, workspace_key, text, status, position, created_at_ms, updated_at_ms,
              entry_date, priority, completed_date, group_id)
         VALUES (?1, ?2, ?3, 'todo', 0, 302, 302, '2026-11-20', 'P1', NULL, NULL)",
        params!["todo-ws-a-dup", "/tmp/ws-alpha", "dup item"],
    );
    assert!(
        duplicate.is_err(),
        "same (workspace_key, entry_date, position) must violate unique index"
    );

    assert_db_healthy(&upgraded);
    drop(rows_stmt);
    drop(upgraded);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v38_migration_is_idempotent_when_user_version_lowered_to_37_with_workspace_key() {
    let path = temp_db_path("v38-idempotent");
    let dir = path.parent().expect("parent").to_path_buf();

    {
        let database = Database::open(&path).expect("open v38");
        database
            .connection()
            .execute_batch(
                r#"INSERT INTO todo
                       (id, workspace_key, text, status, position, created_at_ms, updated_at_ms,
                        entry_date, priority, completed_date, group_id)
                   VALUES
                       ('todo-global', '', 'global item', 'todo', 0, 100, 100,
                        '2026-11-21', 'P1', NULL, NULL),
                       ('todo-ws', '/tmp/ws-idempotent', 'ws item', 'in_progress', 0, 101, 101,
                        '2026-11-21', 'P0', NULL, NULL);
                   PRAGMA user_version = 37;"#,
            )
            .expect("seed scoped todos and lower user_version to 37");
    }

    let reopened = Database::open(&path).expect("rerun v38 migration idempotently");
    assert_v38_todo_schema(&reopened);
    assert_db_healthy(&reopened);

    let mut stmt = reopened
        .connection()
        .prepare("SELECT id, workspace_key FROM todo ORDER BY workspace_key ASC, id ASC")
        .expect("prepare");
    let rows: Vec<(String, String)> = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<std::result::Result<_, _>>()
        .expect("collect");
    assert_eq!(
        rows,
        vec![
            ("todo-global".into(), String::new()),
            ("todo-ws".into(), "/tmp/ws-idempotent".into()),
        ]
    );

    drop(stmt);
    drop(reopened);
    let _ = std::fs::remove_dir_all(&dir);
}
