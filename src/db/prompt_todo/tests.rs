//! Prompt 页绑定 Todo 持久层与 v36 迁移单元测试。

use std::path::Path;

use crate::db::{Database, PromptPageInput, PromptTodoBinding, SCHEMA_VERSION};

fn temp_db_path(label: &str) -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir()
        .join(format!("lx-tui-prompt-todo-test-{label}-{nanos:x}"))
        .join("lx.db")
}

#[test]
fn v35_upgrade_adds_prompt_page_todo_columns_idempotently() {
    let path = temp_db_path("v36-upgrade");
    let workspace = Path::new("/tmp/ws-v36");
    let database = Database::open(&path).expect("open");
    let prompt_id = database
        .create_prompt(
            workspace,
            None,
            "existing",
            &[("Page 1".into(), "body".into())],
        )
        .expect("create");
    // 回退到 v35 并移除 v36 列，验证旧库增量迁移。
    database
        .conn
        .execute_batch(
            "ALTER TABLE workspace_prompt_page DROP COLUMN todo_binding_kind;
             ALTER TABLE workspace_prompt_page DROP COLUMN todo_binding_id;
             PRAGMA user_version = 35;",
        )
        .expect("downgrade to v35");
    drop(database);

    let upgraded = Database::open(&path).expect("upgrade to v36");
    let version: i64 = upgraded
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(version, SCHEMA_VERSION);
    let prompts = upgraded.list_prompts(workspace).expect("list");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].id, prompt_id);
    assert_eq!(prompts[0].pages[0].todo_binding, None);
    drop(upgraded);

    // 幂等重开。
    let reopened = Database::open(&path).expect("reopen");
    let reopened_version: i64 = reopened
        .conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .expect("version");
    assert_eq!(reopened_version, SCHEMA_VERSION);
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn set_and_clear_prompt_page_todo_binding_round_trips() {
    let path = temp_db_path("roundtrip");
    let workspace = Path::new("/tmp/ws-binding");
    let database = Database::open(&path).expect("open");
    let prompt_id = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "multi",
            &[
                PromptPageInput {
                    name: "Page 1".into(),
                    content: "one".into(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-1".into())),
                },
                PromptPageInput {
                    name: "Page 2".into(),
                    content: "two".into(),
                    todo_binding: Some(PromptTodoBinding::Group("tgrp-9".into())),
                },
            ],
        )
        .expect("create");

    let list = database.list_prompts(workspace).expect("list");
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, prompt_id);
    assert_eq!(
        list[0].pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-1".into()))
    );
    assert_eq!(
        list[0].pages[1].todo_binding,
        Some(PromptTodoBinding::Group("tgrp-9".into()))
    );

    // 更新绑定 & 解绑。
    let p1 = list[0].pages[0].id;
    let p2 = list[0].pages[1].id;
    database
        .set_prompt_page_todo_binding(p1, Some(&PromptTodoBinding::Group("tgrp-new".into())))
        .expect("rebind");
    database
        .set_prompt_page_todo_binding(p2, None)
        .expect("unbind");

    let updated = database.list_prompts(workspace).expect("list");
    assert_eq!(
        updated[0].pages[0].todo_binding,
        Some(PromptTodoBinding::Group("tgrp-new".into()))
    );
    assert_eq!(updated[0].pages[1].todo_binding, None);

    // 继承式建页（Fork 场景）。
    let p3 = database
        .create_prompt_page_with_binding(
            prompt_id,
            "Page 3",
            "forked",
            Some(&PromptTodoBinding::Item("todo-3".into())),
        )
        .expect("create page with binding");
    let reloaded = database.list_prompts(workspace).expect("list");
    let page3 = reloaded[0]
        .pages
        .iter()
        .find(|p| p.id == p3)
        .expect("page 3");
    assert_eq!(
        page3.todo_binding,
        Some(PromptTodoBinding::Item("todo-3".into()))
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}
