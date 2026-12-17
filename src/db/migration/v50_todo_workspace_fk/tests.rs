//! 单元测试；仅测试构建编译。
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
