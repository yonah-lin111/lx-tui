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

/// 把页的最后修改时间设为 `seconds_ago` 秒前（构造跨工作区排序断言）。
fn age_page(database: &Database, page_id: i64, seconds_ago: i64) {
    database
        .conn
        .execute(
            "UPDATE workspace_prompt_page SET updated_at = datetime('now', ?1) WHERE id = ?2",
            rusqlite::params![format!("-{seconds_ago} seconds"), page_id],
        )
        .expect("age page");
}

#[test]
fn list_all_prompt_todo_bindings_covers_every_workspace_in_update_order() {
    let path = temp_db_path("list-all");
    let workspace_a = Path::new("/tmp/ws-list-a");
    let workspace_b = Path::new("/tmp/ws-list-b");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace_a,
            None,
            "A",
            &[
                PromptPageInput {
                    name: "A1".into(),
                    content: "a1".into(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-a1".into())),
                },
                PromptPageInput {
                    name: "A2".into(),
                    content: "a2".into(),
                    todo_binding: Some(PromptTodoBinding::Group("grp-a2".into())),
                },
            ],
        )
        .expect("create a");
    let prompt_b = database
        .create_prompt_with_bindings(
            workspace_b,
            None,
            "B",
            &[PromptPageInput {
                name: "B1".into(),
                content: "b1".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-b1".into())),
            }],
        )
        .expect("create b");
    let page_a1 = database.list_prompts(workspace_a).expect("list a")[0].pages[0].id;
    let page_a2 = database.list_prompts(workspace_a).expect("list a")[0].pages[1].id;
    let page_b1 = database.list_prompts(workspace_b).expect("list b")[0].pages[0].id;
    age_page(&database, page_a1, 3600);
    age_page(&database, page_a2, 10);
    age_page(&database, page_b1, 60);

    let bindings = database
        .list_all_prompt_todo_bindings()
        .expect("list all bindings");
    assert_eq!(bindings.len(), 3, "跨工作区全部命中页都要返回");
    assert_eq!(bindings[0].page_id, page_a2, "最新页排最前");
    assert_eq!(bindings[1].page_id, page_b1);
    assert_eq!(bindings[2].page_id, page_a1);
    assert_eq!(bindings[0].workspace_path, workspace_a);
    assert_eq!(bindings[0].prompt_id, prompt_a);
    assert_eq!(
        bindings[0].binding,
        PromptTodoBinding::Group("grp-a2".into())
    );
    assert_eq!(bindings[1].workspace_path, workspace_b);
    assert_eq!(bindings[1].prompt_id, prompt_b);
    assert_eq!(
        bindings[1].binding,
        PromptTodoBinding::Item("todo-b1".into())
    );
    assert!(
        bindings[0].updated_at >= bindings[1].updated_at
            && bindings[1].updated_at >= bindings[2].updated_at,
        "updated_at 必须降序: {bindings:?}"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn unbind_all_prompt_pages_for_todo_clears_item_and_group_across_workspaces() {
    let path = temp_db_path("bulk-unbind");
    let workspace_a = Path::new("/tmp/ws-unbind-a");
    let workspace_b = Path::new("/tmp/ws-unbind-b");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace_a,
            None,
            "A",
            &[
                PromptPageInput {
                    name: "A-item".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-1".into())),
                },
                PromptPageInput {
                    name: "A-group".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Group("grp-1".into())),
                },
                PromptPageInput {
                    name: "A-other".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-other".into())),
                },
            ],
        )
        .expect("create a");
    let prompt_b = database
        .create_prompt_with_bindings(
            workspace_b,
            None,
            "B",
            &[
                PromptPageInput {
                    name: "B-item".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-1".into())),
                },
                PromptPageInput {
                    name: "B-member".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Item("member-9".into())),
                },
                PromptPageInput {
                    name: "B-group".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Group("grp-1".into())),
                },
            ],
        )
        .expect("create b");
    assert_ne!(prompt_a, prompt_b, "两个工作区的提示词独立入库");

    let cleared = database
        .unbind_all_prompt_pages_for_todo(&[
            PromptTodoBinding::Item("todo-1".into()),
            PromptTodoBinding::Item("member-9".into()),
            PromptTodoBinding::Group("grp-1".into()),
        ])
        .expect("bulk unbind");
    assert_eq!(cleared, 5, "两个工作区、Item 与 Group 全部清除");

    let remaining = database
        .list_all_prompt_todo_bindings()
        .expect("remaining bindings");
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].prompt_id, prompt_a);
    assert_eq!(
        remaining[0].binding,
        PromptTodoBinding::Item("todo-other".into())
    );
    let prompts_a = database.list_prompts(workspace_a).expect("list a");
    assert_eq!(prompts_a[0].pages[0].todo_binding, None);
    assert_eq!(prompts_a[0].pages[1].todo_binding, None);
    assert_eq!(
        prompts_a[0].pages[2].todo_binding,
        Some(PromptTodoBinding::Item("todo-other".into()))
    );
    let prompts_b = database.list_prompts(workspace_b).expect("list b");
    assert!(
        prompts_b[0]
            .pages
            .iter()
            .all(|page| page.todo_binding.is_none())
    );
    assert!(
        database
            .unbind_all_prompt_pages_for_todo(&[])
            .expect("empty targets")
            == 0
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn list_all_prompt_todo_bindings_canonicalizes_workspace_paths() {
    let path = temp_db_path("canonical-binding-path");
    let root = path.parent().expect("temp root");
    let dir = root.join("workspace-dir");
    let sub = dir.join("sub");
    std::fs::create_dir_all(&sub).expect("create workspace sub dir");
    let non_canonical = sub.join("..");
    let canonical = std::fs::canonicalize(&dir).expect("canonical workspace dir");

    let database = Database::open(&path).expect("open");
    database
        .create_prompt_with_bindings(
            &non_canonical,
            None,
            "Bound",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "body".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-canon".into())),
            }],
        )
        .expect("create with non-canonical workspace path");

    let bindings = database
        .list_all_prompt_todo_bindings()
        .expect("list bindings");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].workspace_path, canonical);
    let _ = std::fs::remove_dir_all(root);
}
