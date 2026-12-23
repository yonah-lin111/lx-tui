//! Prompt 页绑定 Todo 持久层与 v36 迁移单元测试。

use std::path::Path;

use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{Database, PromptPageInput, PromptTodoBinding, SCHEMA_VERSION};

fn grouped_todo(id: &str, text: &str, position: i64, group: Option<&str>) -> TodoRecord {
    let mut record = TodoRecord::new_on(
        "2026-11-18",
        text,
        TodoStatus::Todo,
        TodoPriority::P1,
        position,
    )
    .with_group_id(group.map(str::to_string));
    record.id = id.to_string();
    record
}

/// 先入库两条记录再批量同步组归属（`sync_date_todos` 只更新已存在行）。
fn save_grouped_todos(database: &Database, group_id: &str) {
    let records = [
        grouped_todo("member-a", "A", 0, Some(group_id)),
        grouped_todo("member-b", "B", 1, Some(group_id)),
    ];
    for record in &records {
        database.save_todo(record).expect("insert todo");
    }
    database
        .sync_date_todos("", "2026-11-18", &records)
        .expect("sync grouped todos");
}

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
        .expect("create")
        .0;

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
        .expect("create page with binding")
        .0;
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
        .expect("create a")
        .0;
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
        .expect("create b")
        .0;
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
        .create_prompt(
            workspace_a,
            None,
            "A",
            &[
                ("A-item".into(), String::new()),
                ("A-group".into(), String::new()),
                ("A-other".into(), String::new()),
            ],
        )
        .expect("create a");
    let prompt_b = database
        .create_prompt(
            workspace_b,
            None,
            "B",
            &[
                ("B-item".into(), String::new()),
                ("B-member".into(), String::new()),
                ("B-group".into(), String::new()),
            ],
        )
        .expect("create b");
    assert_ne!(prompt_a, prompt_b, "两个工作区的提示词独立入库");
    let prompts_a = database.list_prompts(workspace_a).expect("list a");
    let prompts_b = database.list_prompts(workspace_b).expect("list b");
    let set_raw = |page_id: i64, kind: &str, target: &str| {
        database
            .conn
            .execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = ?1, todo_binding_id = ?2
                 WHERE id = ?3",
                rusqlite::params![kind, target, page_id],
            )
            .expect("raw binding");
    };
    // 用 raw SQL 造跨工作区历史重复（建页入口已排他，不能再用它造重复）。
    set_raw(prompts_a[0].pages[0].id, "item", "todo-1");
    set_raw(prompts_a[0].pages[1].id, "group", "grp-1");
    set_raw(prompts_a[0].pages[2].id, "item", "todo-other");
    set_raw(prompts_b[0].pages[0].id, "item", "todo-1");
    set_raw(prompts_b[0].pages[1].id, "item", "member-9");
    set_raw(prompts_b[0].pages[2].id, "group", "grp-1");

    let cleared = database
        .unbind_all_prompt_pages_for_todo(&[
            PromptTodoBinding::Item("todo-1".into()),
            PromptTodoBinding::Item("member-9".into()),
            PromptTodoBinding::Group("grp-1".into()),
        ])
        .expect("bulk unbind");
    assert_eq!(cleared, 5, "跨工作区批量解绑清除全部命中页");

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
fn set_prompt_page_todo_binding_is_exclusive_across_workspaces() {
    let path = temp_db_path("set-exclusive");
    let workspace_a = Path::new("/tmp/ws-exclusive-a");
    let workspace_b = Path::new("/tmp/ws-exclusive-b");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace_a,
            None,
            "A",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "a".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-x".into())),
            }],
        )
        .expect("create a")
        .0;
    let prompt_b = database
        .create_prompt_with_bindings(
            workspace_b,
            None,
            "B",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "b".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-y".into())),
            }],
        )
        .expect("create b")
        .0;
    let page_a = database.list_prompts(workspace_a).expect("list a")[0].pages[0].id;
    let page_b = database.list_prompts(workspace_b).expect("list b")[0].pages[0].id;

    let cleared = database
        .set_prompt_page_todo_binding(page_b, Some(&PromptTodoBinding::Item("todo-x".into())))
        .expect("exclusive set");
    assert_eq!(cleared, vec![page_a], "旧工作区冲突页被静默解绑");
    let a_after = database.list_prompts(workspace_a).expect("list a")[0].pages[0]
        .todo_binding
        .clone();
    assert_eq!(a_after, None);
    let b_after = database.list_prompts(workspace_b).expect("list b")[0].pages[0]
        .todo_binding
        .clone();
    assert_eq!(b_after, Some(PromptTodoBinding::Item("todo-x".into())));
    let bindings = database.list_all_prompt_todo_bindings().expect("list all");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].page_id, page_b);
    assert_eq!(bindings[0].prompt_id, prompt_b);
    assert_eq!(
        database.list_prompts(workspace_a).expect("list a")[0].id,
        prompt_a
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn group_and_member_item_bindings_conflict_in_db() {
    let path = temp_db_path("group-conflict");
    let workspace = Path::new("/tmp/ws-group-conflict");
    let database = Database::open(&path).expect("open");
    save_grouped_todos(&database, "grp-1");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "A",
            &[PromptPageInput {
                name: "Group".into(),
                content: String::new(),
                todo_binding: Some(PromptTodoBinding::Group("grp-1".into())),
            }],
        )
        .expect("create a")
        .0;
    let prompt_b = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "B",
            &[PromptPageInput {
                name: "Item".into(),
                content: String::new(),
                todo_binding: None,
            }],
        )
        .expect("create b")
        .0;
    let page_a = database.list_prompts(workspace).expect("list")[0].pages[0].id;
    let pages = database.list_prompts(workspace).expect("list b");
    let page_b = pages
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("prompt b")
        .pages[0]
        .id;

    // 成员 Item 抢占 Group。
    let cleared = database
        .set_prompt_page_todo_binding(page_b, Some(&PromptTodoBinding::Item("member-a".into())))
        .expect("set item");
    assert_eq!(cleared, vec![page_a]);
    let bindings = database.list_all_prompt_todo_bindings().expect("list");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].page_id, page_b);
    assert_eq!(
        bindings[0].binding,
        PromptTodoBinding::Item("member-a".into())
    );

    // 当前页在同等价类内从成员换绑到 Group：不清理自身。
    let cleared = database
        .set_prompt_page_todo_binding(page_b, Some(&PromptTodoBinding::Group("grp-1".into())))
        .expect("rebind group");
    assert!(cleared.is_empty());
    let bindings = database.list_all_prompt_todo_bindings().expect("list");
    assert_eq!(bindings.len(), 1);
    assert_eq!(
        bindings[0].binding,
        PromptTodoBinding::Group("grp-1".into())
    );

    // 另一端页再绑 Group 抢占 page_b。
    let cleared = database
        .set_prompt_page_todo_binding(page_a, Some(&PromptTodoBinding::Group("grp-1".into())))
        .expect("steal back");
    assert_eq!(cleared, vec![page_b]);
    let bindings = database.list_all_prompt_todo_bindings().expect("list");
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].page_id, page_a);
    assert_eq!(bindings[0].prompt_id, prompt_a);
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn create_prompt_with_bindings_and_page_enforce_single_binding() {
    let path = temp_db_path("create-exclusive");
    let workspace = Path::new("/tmp/ws-create-exclusive");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "A",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "a".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-same".into())),
            }],
        )
        .expect("create a")
        .0;
    let (prompt_b, cleared) = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "B",
            &[
                PromptPageInput {
                    name: "Page 1".into(),
                    content: "b1".into(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-same".into())),
                },
                PromptPageInput {
                    name: "Page 2".into(),
                    content: "b2".into(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-other".into())),
                },
            ],
        )
        .expect("create b");
    assert_eq!(cleared.len(), 1, "批量建页返回被抢占的旧页 id");
    let prompts = database.list_prompts(workspace).expect("list");
    let a = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("a");
    assert_eq!(a.pages[0].todo_binding, None, "批量建页同样排他");
    let b = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b");
    assert_eq!(
        b.pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-same".into()))
    );
    assert_eq!(
        b.pages[1].todo_binding,
        Some(PromptTodoBinding::Item("todo-other".into()))
    );

    let (new_page, append_cleared) = database
        .create_prompt_page_with_binding(
            prompt_b,
            "Page 3",
            "b3",
            Some(&PromptTodoBinding::Item("todo-same".into())),
        )
        .expect("append page");
    let prompts = database.list_prompts(workspace).expect("list after append");
    let old_page = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b")
        .pages[0]
        .id;
    assert_eq!(
        append_cleared,
        vec![old_page],
        "追加带绑定页返回被抢占页 id"
    );
    let b = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b");
    assert_eq!(
        b.pages[0].todo_binding, None,
        "追加带绑定新页排他清掉同条目的旧页"
    );
    let page = b
        .pages
        .iter()
        .find(|page| page.id == new_page)
        .expect("new page");
    assert_eq!(
        page.todo_binding,
        Some(PromptTodoBinding::Item("todo-same".into()))
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn converge_prompt_todo_bindings_keeps_newest_and_clears_duplicates() {
    let path = temp_db_path("converge");
    let workspace = Path::new("/tmp/ws-converge");
    let database = Database::open(&path).expect("open");
    save_grouped_todos(&database, "grp-c");
    let prompt_a = database
        .create_prompt(
            workspace,
            None,
            "A",
            &[
                ("Page 1".into(), "a1".into()),
                ("Page 2".into(), "a2".into()),
            ],
        )
        .expect("create a");
    let prompt_b = database
        .create_prompt(workspace, None, "B", &[("Page 1".into(), "b".into())])
        .expect("create b");
    let prompt_c = database
        .create_prompt(workspace, None, "C", &[("Page 1".into(), "c".into())])
        .expect("create c");
    let prompts = database.list_prompts(workspace).expect("list");
    let page_of = |id: i64, index: usize| -> i64 {
        prompts
            .iter()
            .find(|prompt| prompt.id == id)
            .expect("prompt")
            .pages[index]
            .id
    };
    let a1 = page_of(prompt_a, 0);
    let a2 = page_of(prompt_a, 1);
    let b1 = page_of(prompt_b, 0);
    let c1 = page_of(prompt_c, 0);

    // 造历史重复：a1(Group 旧) vs b1(组内成员 Item 新)；a2(Item 旧) vs c1(Item 新)。
    let set_raw = |page_id: i64, kind: &str, target: &str, age: &str| {
        database
            .conn
            .execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = ?1, todo_binding_id = ?2,
                     updated_at = datetime('now', ?3)
                 WHERE id = ?4",
                rusqlite::params![kind, target, age, page_id],
            )
            .expect("raw binding");
    };
    set_raw(a1, "group", "grp-c", "-100 seconds");
    set_raw(b1, "item", "member-a", "-5 seconds");
    set_raw(a2, "item", "todo-dup", "-50 seconds");
    set_raw(c1, "item", "todo-dup", "-1 seconds");

    let (kept, cleared) = database.converge_prompt_todo_bindings().expect("converge");
    let kept_pages: Vec<i64> = kept.iter().map(|entry| entry.page_id).collect();
    assert_eq!(cleared.len(), 2, "被收敛清空的重复页返回给调用方");
    assert_eq!(kept_pages, vec![c1, b1], "按最新保留，组与成员视为等价冲突");
    assert_eq!(
        database
            .list_all_prompt_todo_bindings()
            .expect("list")
            .len(),
        2
    );
    let prompts = database.list_prompts(workspace).expect("list after");
    let a = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("a");
    assert_eq!(a.pages[0].todo_binding, None);
    assert_eq!(a.pages[1].todo_binding, None);
    let b = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b");
    assert_eq!(
        b.pages[0].todo_binding,
        Some(PromptTodoBinding::Item("member-a".into()))
    );

    // 二次收敛幂等。
    let (again, again_cleared) = database
        .converge_prompt_todo_bindings()
        .expect("converge again");
    assert!(again_cleared.is_empty(), "二次收敛不再产生清空");
    let again_pages: Vec<i64> = again.iter().map(|entry| entry.page_id).collect();
    assert_eq!(again_pages, vec![c1, b1]);
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn set_prompt_page_todo_binding_missing_page_rolls_back_conflicts() {
    let path = temp_db_path("missing-rollback");
    let workspace = Path::new("/tmp/ws-missing-rollback");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt_with_bindings(
            workspace,
            None,
            "A",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "a".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-keep".into())),
            }],
        )
        .expect("create a")
        .0;
    let result = database
        .set_prompt_page_todo_binding(999_999, Some(&PromptTodoBinding::Item("todo-keep".into())));
    assert!(matches!(result, Err(crate::db::DbError::PageMissing)));
    let after = database
        .list_prompts(workspace)
        .expect("list")
        .into_iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("prompt a");
    assert_eq!(
        after.pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-keep".into())),
        "目标页缺失时事务回滚，不得误清冲突页绑定"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn empty_group_binding_does_not_expand_members_with_empty_group_id() {
    let path = temp_db_path("empty-group");
    let workspace = Path::new("/tmp/ws-empty-group");
    let database = Database::open(&path).expect("open");
    database
        .save_todo(&grouped_todo("member-empty", "E", 0, Some("")))
        .expect("save empty group todo");
    database
        .create_prompt(
            workspace,
            None,
            "P",
            &[("A".into(), String::new()), ("B".into(), String::new())],
        )
        .expect("create");
    let pages = database.list_prompts(workspace).expect("list");
    let page_a = pages[0].pages[0].id;
    let page_b = pages[0].pages[1].id;
    database
        .set_prompt_page_todo_binding(
            page_a,
            Some(&PromptTodoBinding::Item("member-empty".into())),
        )
        .expect("bind item");
    let cleared = database
        .set_prompt_page_todo_binding(page_b, Some(&PromptTodoBinding::Group(String::new())))
        .expect("bind blank group");
    assert!(cleared.is_empty(), "空 group_id 不得展开同为空组的条目");
    let after = database.list_prompts(workspace).expect("list");
    assert_eq!(
        after[0].pages[0].todo_binding,
        Some(PromptTodoBinding::Item("member-empty".into()))
    );
    assert_eq!(
        after[0].pages[1].todo_binding, None,
        "空白 group_id 绑定解码按无效处理"
    );
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn converge_ties_break_by_newer_page_id() {
    let path = temp_db_path("converge-tie");
    let workspace = Path::new("/tmp/ws-converge-tie");
    let database = Database::open(&path).expect("open");
    let prompt_a = database
        .create_prompt(workspace, None, "A", &[("Page 1".into(), "a".into())])
        .expect("create a");
    let prompt_b = database
        .create_prompt(workspace, None, "B", &[("Page 1".into(), "b".into())])
        .expect("create b");
    let prompts = database.list_prompts(workspace).expect("list");
    let page_of = |id: i64| -> i64 {
        prompts
            .iter()
            .find(|prompt| prompt.id == id)
            .expect("prompt")
            .pages[0]
            .id
    };
    let page_a = page_of(prompt_a);
    let page_b = page_of(prompt_b);
    let same_time = "2026-11-18 00:00:00";
    for page_id in [page_a, page_b] {
        database
            .conn
            .execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = 'item', todo_binding_id = 'todo-tie',
                     updated_at = ?1
                 WHERE id = ?2",
                rusqlite::params![same_time, page_id],
            )
            .expect("raw tie binding");
    }
    let (kept, cleared) = database.converge_prompt_todo_bindings().expect("converge");
    assert_eq!(kept.len(), 1);
    assert_eq!(
        kept[0].page_id,
        page_b.max(page_a),
        "同时间按 page_id 降序保留"
    );
    assert_eq!(cleared, vec![page_b.min(page_a)]);
    let _ = std::fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
}

#[test]
fn converge_clears_undecodable_dirty_binding_rows() {
    let path = temp_db_path("converge-dirty");
    let workspace = Path::new("/tmp/ws-converge-dirty");
    let database = Database::open(&path).expect("open");
    database
        .create_prompt(workspace, None, "A", &[("Page 1".into(), "a".into())])
        .expect("create");
    let page_id = database.list_prompts(workspace).expect("list")[0].pages[0].id;
    database
        .conn
        .execute(
            "UPDATE workspace_prompt_page
             SET todo_binding_kind = 'item', todo_binding_id = '   '
             WHERE id = ?1",
            rusqlite::params![page_id],
        )
        .expect("raw dirty binding");
    let (kept, cleared) = database.converge_prompt_todo_bindings().expect("converge");
    assert!(kept.is_empty());
    assert_eq!(cleared, vec![page_id]);
    let page = &database.list_prompts(workspace).expect("list")[0].pages[0];
    assert_eq!(page.todo_binding, None);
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
