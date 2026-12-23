//! 提示词草稿升格、分页与 Todo 绑定持久化效应测试。

use super::*;
use crate::app::prompt::PromptPageId;
use crate::db::PromptPageInput;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

#[test]
fn save_draft_effect_persists_content_binds_editor_and_removes_temp() {
    let (mut service, mut state, cwd, db_path) = trusted_service("save-draft");
    let Some(PromptEditing::Temp(temp_id)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound by default");
    };
    state.workspaces[0]
        .prompt_panel
        .temp_mut(temp_id)
        .expect("temp exists")
        .active_page_mut()
        .expect("temp has page")
        .content = "draft body".into();
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "New prompt".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "draft body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let panel = &state.workspaces[0].prompt_panel;
    assert!(panel.temp(temp_id).is_none(), "保存成功后移除已升格的 temp");
    let item = &panel.tree.items()[0];
    assert_eq!(item.active_content(), "draft body");
    assert_eq!(item.folder_id, None);
    assert_eq!(panel.editing, Some(PromptEditing::Item(item.id)));
    drop(service);
    let reader = Database::open(&db_path).expect("reader opens");
    let records = reader.list_prompts(&cwd).expect("list");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content, "draft body");
}

#[test]
fn save_draft_carries_all_temp_pages_to_formal_item() {
    let (mut service, mut state, repo_root, _) = trusted_service("draft-pages");
    state.prompt.insert_str("first");
    assert!(crate::app::update::open_new_page(&mut state));
    state.prompt.insert_str("second");
    crate::app::update::save_prompt_now(&mut state);
    crate::app::update::apply_overlay_key(&mut state, crate::app::actions::OverlayKey::Enter);
    service.pump(&mut state);
    let record = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&repo_root)
        .expect("list")
        .remove(0);
    assert_eq!(record.pages.len(), 2, "临时两页一并入库");
    assert_eq!(record.pages[0].content, "first");
    assert_eq!(record.pages[1].content, "second");
    assert_eq!(
        record.active_page_id,
        Some(record.pages[1].id),
        "当前页随保存带入正式条目"
    );
    assert_eq!(state.prompt.text(), "second", "绑定视图显示保存时页");
}

#[test]
fn save_draft_and_binding_effect_persist_prompt_todo_bindings() {
    let (mut service, mut state, cwd, db_path) = trusted_service("save-draft-todo-binding");
    let binding = PromptTodoBinding::Item("todo-draft-1".into());
    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "Bound draft".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "body".into(),
            todo_binding: Some(binding.clone()),
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    let item = &state.workspaces[0].prompt_panel.tree.items()[0];
    assert_eq!(item.pages[0].todo_binding, Some(binding.clone()));

    let page_id = item.pages[0].id.saved().expect("saved page id");
    let new_binding = PromptTodoBinding::Group("tgrp-2".into());
    state.effects.push(Effect::SetPromptPageTodoBinding {
        workspace: cwd.clone(),
        prompt_id: item.id,
        page_id,
        binding: Some(new_binding.clone()),
    });
    service.pump(&mut state);
    drop(service);

    let reader = Database::open(&db_path).expect("reopen");
    let records = reader.list_prompts(&cwd).expect("list");
    assert_eq!(records[0].pages[0].todo_binding, Some(new_binding));
}

#[test]
fn set_prompt_page_todo_binding_syncs_sharing_worktrees() {
    let (mut service, mut state, repo_root, db_path) = trusted_service("bind-sync-wt");
    let worktree = workspace_path("bind-sync-wt-linked");
    state.active_workspace_mut().git = Some(main_git(&repo_root));
    push_linked(&mut state, &repo_root, &worktree);

    let prompt_id = service
        .db
        .as_ref()
        .expect("db")
        .create_prompt(
            &repo_root,
            None,
            "Shared",
            &[("Page 1".into(), "body".into())],
        )
        .expect("seed prompt");
    service.pump(&mut state);
    assert!(crate::app::update::edit_prompt_item(
        &mut state, 0, prompt_id
    ));
    let page_id = state.workspaces[0]
        .prompt_panel
        .tree
        .item(prompt_id)
        .expect("main item")
        .pages[0]
        .id
        .saved()
        .expect("saved page id");
    // 模拟在 worktree 中绑定或切到对等工作区：未同步前对等工作区尚无绑定，pump 后两端一致。
    let binding = PromptTodoBinding::Item("todo-shared".into());
    state.effects.push(Effect::SetPromptPageTodoBinding {
        workspace: worktree.clone(),
        prompt_id,
        page_id,
        binding: Some(binding.clone()),
    });
    assert!(
        service.pump(&mut state),
        "同 repo_key 工作区树同步绑定后应返回 changed = true"
    );

    for (idx, ws) in state.workspaces.iter().enumerate() {
        let synced = ws
            .prompt_panel
            .tree
            .item(prompt_id)
            .and_then(|item| item.page(PromptPageId::Saved(page_id)))
            .and_then(|page| page.todo_binding.as_ref());
        assert_eq!(
            synced,
            Some(&binding),
            "workspace {idx} 应同步写入 todo_binding"
        );
    }

    drop(service);
    let reader = Database::open(&db_path).expect("reopen");
    let records = reader.list_prompts(&repo_root).expect("list");
    assert_eq!(records[0].pages[0].todo_binding, Some(binding));
}

#[test]
fn load_todos_seeds_cross_workspace_prompt_binding_index() {
    let (service, mut state, cwd, _db_path) = trusted_service("binding-index");
    let closed = workspace_path("binding-index-closed");
    let page = PromptPageInput {
        name: "Page 1".into(),
        content: "body".into(),
        todo_binding: Some(PromptTodoBinding::Item("todo-index-1".into())),
    };
    let database = service.db.as_ref().expect("db");
    database
        .create_prompt_with_bindings(&cwd, None, "Open", &[page])
        .expect("seed open workspace prompt");
    database
        .create_prompt_with_bindings(
            &closed,
            None,
            "Closed",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "body".into(),
                todo_binding: Some(PromptTodoBinding::Group("grp-index".into())),
            }],
        )
        .expect("seed closed workspace prompt");

    service.load_todos(&mut state);
    assert_eq!(
        state.todo.saved_prompt_bindings().len(),
        2,
        "启动索引必须覆盖已打开与未打开的工作区"
    );

    let mut record = TodoRecord::new_on(
        "2026-11-18",
        "indexed",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    record.id = "todo-index-1".into();
    state
        .todo
        .select_scope(crate::app::state::todo::TodoScope::Global);
    let _ = state.todo.select_date("2026-11-18");
    state.todo.replace(vec![record]);
    assert!(state.is_todo_record_bound(&state.todo.items()[0]));

    let mut stranger = TodoRecord::new_on(
        "2026-11-18",
        "stranger",
        TodoStatus::Todo,
        TodoPriority::P1,
        1,
    );
    stranger.id = "todo-stranger".into();
    state.todo.replace(vec![stranger]);
    assert!(!state.is_todo_record_bound(&state.todo.items()[0]));
}

#[test]
fn unbind_all_prompt_todo_pages_effect_clears_rows_in_every_workspace() {
    let (mut service, mut state, cwd, db_path) = trusted_service("unbind-all-effect");
    let closed = workspace_path("unbind-all-effect-closed");
    let targets = vec![
        PromptTodoBinding::Item("todo-1".into()),
        PromptTodoBinding::Group("grp-1".into()),
    ];
    let database = service.db.as_ref().expect("db");
    database
        .create_prompt_with_bindings(
            &cwd,
            None,
            "Open",
            &[
                PromptPageInput {
                    name: "item".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Item("todo-1".into())),
                },
                PromptPageInput {
                    name: "group".into(),
                    content: String::new(),
                    todo_binding: Some(PromptTodoBinding::Group("grp-1".into())),
                },
            ],
        )
        .expect("seed open workspace");
    database
        .create_prompt_with_bindings(
            &closed,
            None,
            "Closed",
            &[PromptPageInput {
                name: "item".into(),
                content: String::new(),
                todo_binding: Some(PromptTodoBinding::Item("todo-1".into())),
            }],
        )
        .expect("seed closed workspace");

    state
        .effects
        .push(Effect::UnbindAllPromptTodoPages { targets });
    service.pump(&mut state);
    drop(service);

    let reader = Database::open(&db_path).expect("reopen");
    assert!(
        reader
            .list_all_prompt_todo_bindings()
            .expect("list bindings")
            .is_empty(),
        "跨工作区所有匹配绑定都必须清空"
    );
}

#[test]
fn unbind_all_effect_clears_loaded_tree_bindings_and_snapshot() {
    let (mut service, mut state, cwd, _db_path) = trusted_service("unbind-loaded-tree");
    let database = service.db.as_ref().expect("db");
    database
        .create_prompt_with_bindings(
            &cwd,
            None,
            "Open",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "body".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-race".into())),
            }],
        )
        .expect("seed bound prompt");
    service.pump(&mut state);
    let page_id = state.workspaces[0].prompt_panel.tree.items()[0].pages[0]
        .id
        .saved()
        .expect("saved page");
    assert_eq!(
        state.workspaces[0].prompt_panel.tree.items()[0].pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-race".into()))
    );
    service.load_todos(&mut state);
    assert_eq!(state.todo.saved_prompt_bindings().len(), 1);

    state.effects.push(Effect::UnbindAllPromptTodoPages {
        targets: vec![PromptTodoBinding::Item("todo-race".into())],
    });
    assert!(service.pump(&mut state));
    let page = state.workspaces[0].prompt_panel.tree.items()[0]
        .page(PromptPageId::Saved(page_id))
        .expect("page");
    assert_eq!(
        page.todo_binding, None,
        "异步重载后按 target 清内存树防复活"
    );
    assert!(state.todo.saved_prompt_bindings().is_empty());
}

#[test]
fn save_draft_effect_syncs_superseded_binding_in_other_loaded_workspace() {
    let (mut service, mut state, cwd, _db_path) = trusted_service("save-draft-cross-ws");
    let other_cwd = workspace_path("save-draft-cross-ws-other");
    let other_prompt_id = {
        let db = service.db.as_ref().expect("db");
        db.create_prompt_with_bindings(
            &other_cwd,
            None,
            "Other Bound",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "other".into(),
                todo_binding: Some(PromptTodoBinding::Item("todo-draft-race".into())),
            }],
        )
        .expect("seed other prompt")
        .0
    };
    state
        .workspaces
        .push(crate::app::state::Workspace::single_terminal(
            "other".into(),
            Some(other_cwd.clone()),
        ));
    let other_prompts = service
        .db
        .as_ref()
        .expect("db")
        .list_prompts(&other_cwd)
        .expect("list other");
    crate::app::update::apply_prompt_tree(&mut state, 1, &other_cwd, Vec::new(), other_prompts);
    assert_eq!(
        state.workspaces[1]
            .prompt_panel
            .tree
            .item(other_prompt_id)
            .expect("item")
            .pages[0]
            .todo_binding,
        Some(PromptTodoBinding::Item("todo-draft-race".into()))
    );

    state.effects.push(Effect::SaveDraft {
        workspace: cwd.clone(),
        folder_id: None,
        name: "Winner".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "winner".into(),
            todo_binding: Some(PromptTodoBinding::Item("todo-draft-race".into())),
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    assert_eq!(
        state.workspaces[1]
            .prompt_panel
            .tree
            .item(other_prompt_id)
            .expect("item")
            .pages[0]
            .todo_binding,
        None,
        "SaveDraft 事务抢占后必须同步其它已打开工作区内存树"
    );
}

#[test]
fn load_todos_convergence_clears_loaded_tree_duplicate_pages() {
    let (mut service, mut state, cwd, _db_path) = trusted_service("load-converge-tree");
    let database = service.db.as_ref().expect("db");
    let prompt_a = database
        .create_prompt(&cwd, None, "A", &[("Page 1".into(), "a".into())])
        .expect("create a");
    let prompt_b = database
        .create_prompt(&cwd, None, "B", &[("Page 1".into(), "b".into())])
        .expect("create b");
    let prompts = database.list_prompts(&cwd).expect("list");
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
    for (page_id, age) in [(page_a, "-100 seconds"), (page_b, "-5 seconds")] {
        database
            .conn
            .execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = 'item', todo_binding_id = 'todo-tree-dup',
                     updated_at = datetime('now', ?1)
                 WHERE id = ?2",
                rusqlite::params![age, page_id],
            )
            .expect("raw duplicate binding");
    }
    service.pump(&mut state);
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(prompt_a)
            .expect("a")
            .page(PromptPageId::Saved(page_a))
            .expect("page a")
            .todo_binding,
        Some(PromptTodoBinding::Item("todo-tree-dup".into())),
        "重载首先按 DB 现状进入内存树"
    );
    service.load_todos(&mut state);
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(prompt_a)
            .expect("a")
            .page(PromptPageId::Saved(page_a))
            .expect("page a")
            .todo_binding,
        None,
        "收敛后旧页内存树绑定同步清空"
    );
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(prompt_b)
            .expect("b")
            .page(PromptPageId::Saved(page_b))
            .expect("page b")
            .todo_binding,
        Some(PromptTodoBinding::Item("todo-tree-dup".into()))
    );
    assert_eq!(state.todo.saved_prompt_bindings().len(), 1);
}

#[test]
fn delete_workspace_history_refreshes_saved_prompt_bindings_and_open_tree() {
    let (mut service, mut state, open_cwd, _db_path) = trusted_service("del-ws-bindings");
    let closed = workspace_path("del-ws-bindings-closed");
    let mut global_todo = TodoRecord::new_on(
        "2026-11-18",
        "global task",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    global_todo.id = "todo-del-ws".into();
    let mut open_todo = TodoRecord::new_on(
        "2026-11-18",
        "open task",
        TodoStatus::Todo,
        TodoPriority::P1,
        1,
    );
    open_todo.id = "todo-del-open-ws".into();

    {
        let db = service.db.as_ref().expect("db");
        db.save_todo(&global_todo).expect("save global todo");
        db.save_todo(&open_todo).expect("save open todo");
        db.create_prompt_with_bindings(
            &closed,
            None,
            "Closed Bound",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "closed body".into(),
                todo_binding: Some(PromptTodoBinding::Item(global_todo.id.clone())),
            }],
        )
        .expect("seed closed workspace prompt");
        db.create_prompt_with_bindings(
            &open_cwd,
            None,
            "Open Bound",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "open body".into(),
                todo_binding: Some(PromptTodoBinding::Item(open_todo.id.clone())),
            }],
        )
        .expect("seed open workspace prompt");
    }

    state
        .todo
        .select_scope(crate::app::state::todo::TodoScope::Global);
    let _ = state.todo.select_date("2026-11-18");
    service.load_todos(&mut state);
    service.pump(&mut state);
    assert_eq!(state.todo.saved_prompt_bindings().len(), 2);
    assert!(state.is_todo_record_bound(&global_todo));
    assert!(state.is_todo_record_bound(&open_todo));
    assert_eq!(state.workspaces[0].prompt_panel.tree.items().len(), 1);

    // 删除已关闭工作区历史：其级联删除的绑定立即从快照清除。
    state.effects.push(Effect::DeleteWorkspaceHistory {
        path: closed.clone(),
    });
    service.pump(&mut state);
    assert_eq!(state.todo.saved_prompt_bindings().len(), 1);
    assert!(!state.is_todo_record_bound(&global_todo));
    assert!(state.is_todo_record_bound(&open_todo));

    // 删除仍在打开态工作区历史：内存提示词树与绑定快照一并清空。
    state.effects.push(Effect::DeleteWorkspaceHistory {
        path: open_cwd.clone(),
    });
    service.pump(&mut state);
    assert!(state.todo.saved_prompt_bindings().is_empty());
    assert!(!state.is_todo_record_bound(&open_todo));
    assert!(state.workspaces[0].prompt_panel.tree.items().is_empty());
}

#[test]
fn delete_folder_effect_refreshes_saved_prompt_bindings_for_closed_workspace() {
    let (mut service, mut state, _open_cwd, _db_path) = trusted_service("del-folder-closed");
    let closed = workspace_path("del-folder-closed-target");
    let mut todo = TodoRecord::new_on(
        "2026-11-18",
        "nested folder task",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    todo.id = "todo-nested-folder".into();

    let outer_id = {
        let db = service.db.as_ref().expect("db");
        db.save_todo(&todo).expect("save todo");
        let outer = db
            .create_folder(&closed, None, "Outer")
            .expect("create outer folder");
        let inner = db
            .create_folder(&closed, Some(outer), "Inner")
            .expect("create inner folder");
        db.create_prompt_with_bindings(
            &closed,
            Some(inner),
            "Nested Bound",
            &[PromptPageInput {
                name: "Page 1".into(),
                content: "nested body".into(),
                todo_binding: Some(PromptTodoBinding::Item(todo.id.clone())),
            }],
        )
        .expect("seed nested bound prompt");
        outer
    };

    state
        .todo
        .select_scope(crate::app::state::todo::TodoScope::Global);
    let _ = state.todo.select_date("2026-11-18");
    service.load_todos(&mut state);
    assert_eq!(state.todo.saved_prompt_bindings().len(), 1);
    assert!(state.is_todo_record_bound(&todo));

    state.effects.push(Effect::DeleteFolder {
        workspace: closed,
        id: outer_id,
    });
    assert!(service.pump(&mut state));
    assert!(state.todo.saved_prompt_bindings().is_empty());
    assert!(!state.is_todo_record_bound(&todo));
}

#[test]
fn remote_workspace_prompt_tree_and_draft_are_isolated_from_local_workspace() {
    use crate::app::state::{Workspace, WorkspaceRemote};

    let (mut service, mut state, local_cwd, _db_path) = trusted_service("remote-prompt-iso");
    let remote_key = PathBuf::from("remote://host-iso");
    state.workspaces.push(Workspace::single_remote(
        "root@10.0.0.5".into(),
        WorkspaceRemote {
            host_id: "host-iso".into(),
            display_target: "root@10.0.0.5".into(),
            scope_key: remote_key.clone(),
            host_available: true,
        },
    ));

    // 给本地工作区写入并保存 Prompt 条目（workspace 0 当前为激活态）。
    state.effects.push(Effect::RecordWorkspace {
        path: remote_key.clone(),
        name: "root@10.0.0.5".into(),
    });
    state.effects.push(Effect::SaveDraft {
        workspace: local_cwd.clone(),
        folder_id: None,
        name: "Local Only".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "local body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    assert_eq!(state.prompt.text(), "local body");

    // 切到远程工作区并保存 Remote Prompt 条目。
    crate::app::update::switch_workspace(&mut state, 1);
    assert_eq!(state.prompt.text(), "");
    state.effects.push(Effect::SaveDraft {
        workspace: remote_key.clone(),
        folder_id: None,
        name: "Remote Only".into(),
        pages: vec![PromptPageDraft {
            name: "Page 1".into(),
            content: "remote body".into(),
            todo_binding: None,
        }],
        active: 0,
    });
    assert!(service.pump(&mut state));
    assert_eq!(state.workspaces[0].prompt_panel.tree.items().len(), 1);
    assert_eq!(
        state.workspaces[0].prompt_panel.tree.items()[0].name,
        "Local Only"
    );
    assert_eq!(state.workspaces[1].prompt_panel.tree.items().len(), 1);
    assert_eq!(
        state.workspaces[1].prompt_panel.tree.items()[0].name,
        "Remote Only"
    );
    assert_eq!(state.prompt.text(), "remote body");
    assert!(state.referenced.folders.is_empty());

    crate::app::update::switch_workspace(&mut state, 0);
    assert_eq!(state.prompt.text(), "local body");
}

#[test]
fn delete_last_open_remote_workspace_history_hides_until_reopened() {
    use crate::app::state::{Workspace, WorkspaceRemote};

    let (mut service, mut state, _local_cwd, _db_path) =
        trusted_service("remote-delete-history-hide");
    let remote_key = PathBuf::from("remote://host-last-open");
    state.workspaces = vec![Workspace::single_remote(
        "prod-box".into(),
        WorkspaceRemote {
            host_id: "host-last-open".into(),
            display_target: "prod-box".into(),
            scope_key: remote_key.clone(),
            host_available: true,
        },
    )];
    state.active_workspace = 0;

    state.effects.push(Effect::RecordWorkspace {
        path: remote_key.clone(),
        name: "prod-box".into(),
    });
    assert!(service.pump(&mut state));
    assert!(
        state
            .workspace_history
            .entries
            .iter()
            .any(|entry| entry.path == remote_key)
    );

    // 最后一个打开的远程工作区无法关闭，但从 History 删除后不得立即复活到历史列表。
    state.effects.push(Effect::DeleteWorkspaceHistory {
        path: remote_key.clone(),
    });
    assert!(service.pump(&mut state));
    assert!(
        !state
            .workspace_history
            .entries
            .iter()
            .any(|entry| entry.path == remote_key),
        "deleted last-open remote workspace must remain hidden in history"
    );

    // 再次显式登记该远程工作区应解除隐藏并重新出现在历史列表中。
    state.effects.push(Effect::RecordWorkspace {
        path: remote_key.clone(),
        name: "prod-box".into(),
    });
    assert!(service.pump(&mut state));
    assert!(
        state
            .workspace_history
            .entries
            .iter()
            .any(|entry| entry.path == remote_key)
    );
}

struct TempDbDirGuard(PathBuf);

impl Drop for TempDbDirGuard {
    fn drop(&mut self) {
        if let Some(parent) = self.0.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

#[test]
fn remote_workspace_full_prompt_lifecycle_via_update_layer_persists_and_reloads() {
    use crate::app::overlay::{Overlay, RenameTarget, TextInput};
    use crate::app::prompt::{PromptDropHit, recent_page_rows};
    use crate::app::state::remote_workspace_key;
    use crate::app::update;
    use crate::config::remote::{RemoteHostConfig, RemoteOs, RemoteSettings};

    let (mut service, mut state, local_cwd, db_path) = trusted_service("remote-prompt-update-e2e");
    let _guard = TempDbDirGuard(db_path.clone());
    let host_id = "win-e2e";
    let remote_key = remote_workspace_key(host_id);
    state.remote_config = RemoteSettings {
        hosts: vec![RemoteHostConfig {
            id: host_id.into(),
            name: "win-e2e-box".into(),
            os: Some(RemoteOs::Windows),
            ip: "192.0.2.61".into(),
            username: "tester".into(),
            password: "secret".into(),
            host_key_fingerprint: None,
            ..Default::default()
        }],
    };

    // 1. 通过真实 update 路径创建远程工作区并泵送持久化。
    assert!(update::create_remote_workspace(&mut state, host_id));
    let remote_idx = state.active_workspace;
    assert!(state.workspaces[remote_idx].is_remote());
    assert!(state.workspaces[remote_idx].cwd.is_none());
    assert!(service.pump(&mut state));

    // 2. 在默认 Temp 草稿输入正文并经 SaveDraft 保存为正式条目。
    state
        .prompt
        .insert_str("&&& add --start\n{title: Win Task}\ninitial body\n&&& add --end");
    update::save_prompt_now(&mut state);
    assert!(matches!(state.overlay, Some(Overlay::SaveDraft(_))));
    if let Some(Overlay::SaveDraft(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("WinDeploy");
    }
    update::commit_save_draft(&mut state);
    assert!(state.overlay.is_none());
    assert!(service.pump(&mut state));

    let item_id = match state.workspaces[remote_idx].prompt_panel.editing {
        Some(PromptEditing::Item(id)) => id,
        other => panic!("SaveDraft 泵送后应绑定新正式条目，实际: {other:?}"),
    };
    let page1_id = state.workspaces[remote_idx]
        .prompt_panel
        .tree
        .item(item_id)
        .and_then(|item| item.active_page.saved())
        .expect("saved page 1 id");

    // 3. 修改正文并手动保存 -> 落库并出现在 Recent 列表中。
    state.prompt.insert_str("\nupdated line");
    update::save_prompt_now(&mut state);
    assert!(service.pump(&mut state));
    assert!(state.prompt.is_saved());
    assert!(
        recent_page_rows(
            &state.workspaces[remote_idx].prompt_panel,
            None,
            crate::platform::current_unix_secs(),
        )
        .iter()
        .any(|row| row.item_id == item_id && row.page_id == PromptPageId::Saved(page1_id)),
        "保存后的远程 Prompt 页必须出现在 Recent 记录中"
    );

    // 4. 新建第二页、写入内容、保存并切回第二页记忆。
    assert!(update::open_new_page(&mut state));
    assert!(service.pump(&mut state));
    let page2_id = state.workspaces[remote_idx]
        .prompt_panel
        .tree
        .item(item_id)
        .and_then(|item| item.active_page.saved())
        .expect("saved page 2 id");
    assert_ne!(page2_id, page1_id);
    state.prompt.insert_str("second page content");
    update::commit_editing_prompt(&mut state);
    assert!(service.pump(&mut state));

    // 5. 新建文件夹、拖拽移动条目入文件夹、重命名、绑定 Todo。
    update::open_new_folder(&mut state, None);
    if let Some(Overlay::NewNode(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("WinFolder");
    }
    update::commit_new_node(&mut state);
    assert!(service.pump(&mut state));
    let folder_id = state.workspaces[remote_idx].prompt_panel.tree.folders()[0].id;

    update::show_prompt_tree(&mut state);
    let rows = state.workspaces[remote_idx].prompt_panel.rows().to_vec();
    let item_row = rows
        .iter()
        .position(|r| {
            state.workspaces[remote_idx]
                .prompt_panel
                .tree
                .item_of_row(*r)
                .is_some_and(|item| item.id == item_id)
        })
        .expect("item row");
    let folder_row = rows
        .iter()
        .position(|r| {
            state.workspaces[remote_idx]
                .prompt_panel
                .tree
                .folder_of_row(*r)
                .is_some_and(|folder| folder.id == folder_id)
        })
        .expect("folder row");
    update::begin_prompt_drag(&mut state, item_row);
    update::drag_prompt_to(&mut state, PromptDropHit::Row(folder_row));
    update::finish_prompt_drag(&mut state, PromptDropHit::Row(folder_row));
    assert!(service.pump(&mut state));
    assert_eq!(
        state.workspaces[remote_idx]
            .prompt_panel
            .tree
            .item(item_id)
            .and_then(|item| item.folder_id),
        Some(folder_id)
    );

    update::commit_prompt_rename(
        &mut state,
        RenameTarget::PromptItem {
            workspace: remote_idx,
            item_id,
        },
        "WinDeployRenamed".into(),
    );
    assert!(service.pump(&mut state));

    assert!(update::edit_prompt_item(&mut state, remote_idx, item_id));
    assert!(update::select_prompt_page(
        &mut state,
        PromptPageId::Saved(page1_id)
    ));
    assert!(service.pump(&mut state));
    let mut todo = TodoRecord::new_on(
        "2026-12-07",
        "Remote win todo",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    todo.id = "todo-win-e2e".into();
    todo.workspace_key = remote_key.to_string_lossy().into_owned();
    state.todo.set_today_date("2026-12-07");
    let _ = state.todo.select_date("2026-12-07");
    state.todo.replace(vec![todo]);
    assert!(update::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-win-e2e".into())),
    ));
    assert!(!service.pump(&mut state));
    assert!(state.effects.is_empty());

    // 6. 模拟进程重启：重新打开同一 SQLite 文件，恢复工作区、Todo 绑定与 Prompt 树。
    drop(service);
    let reopened_db = Database::open(&db_path).expect("reopen temp db");
    let saved_bindings = reopened_db
        .list_all_prompt_todo_bindings()
        .expect("list prompt todo bindings");
    assert!(
        saved_bindings.iter().any(|b| b.workspace_path == remote_key
            && b.prompt_id == item_id
            && b.page_id == page1_id
            && b.binding == PromptTodoBinding::Item("todo-win-e2e".into())),
        "SetPromptPageTodoBinding 必须已落盘且保留 remote://<host_id> 逻辑键"
    );
    let mut restarted_service = Persistence::with_database_at(reopened_db, db_path.clone());
    let mut restarted_state = AppState::demo();
    restarted_state.workspaces[0].cwd = Some(local_cwd);
    restarted_state.remote_config = state.remote_config.clone();
    assert!(restarted_service.restore_active_workspaces(&mut restarted_state));
    restarted_service.load_todos(&mut restarted_state);
    let restored_idx = restarted_state
        .find_remote_workspace_index(host_id)
        .expect("remote workspace restored");
    // 重启后本地启动工作区处于激活态，远程工作区停泊在后台；切过去后 pump 必须懒加载远程 Prompt 树。
    assert_ne!(restarted_state.active_workspace, restored_idx);
    update::switch_workspace(&mut restarted_state, restored_idx);
    assert!(restarted_service.pump(&mut restarted_state));

    let restored_tree = &restarted_state.workspaces[restored_idx].prompt_panel.tree;
    assert_eq!(restored_tree.folders().len(), 1);
    assert_eq!(restored_tree.folders()[0].name, "WinFolder");
    assert_eq!(restored_tree.items().len(), 1);
    let restored_item = &restored_tree.items()[0];
    assert_eq!(restored_item.name, "WinDeployRenamed");
    assert_eq!(restored_item.folder_id, Some(folder_id));
    assert_eq!(restored_item.active_page, PromptPageId::Saved(page1_id));
    assert_eq!(restored_item.pages.len(), 2);
    assert!(
        restored_item
            .page(PromptPageId::Saved(page1_id))
            .expect("page 1")
            .content
            .ends_with("\nupdated line")
    );
    assert_eq!(
        restored_item
            .page(PromptPageId::Saved(page1_id))
            .expect("page 1")
            .todo_binding,
        Some(PromptTodoBinding::Item("todo-win-e2e".into()))
    );
    assert_eq!(
        restored_item
            .page(PromptPageId::Saved(page2_id))
            .expect("page 2")
            .content,
        "second page content"
    );

    let restored_item_id = restored_item.id;

    // 7. 删页也必须真正落库（重启后不会复活）。
    assert!(update::edit_prompt_item(
        &mut restarted_state,
        restored_idx,
        restored_item_id
    ));
    assert!(update::perform_delete_page(
        &mut restarted_state,
        restored_idx,
        PromptEditing::Item(restored_item_id),
        PromptPageId::Saved(page2_id),
    ));
    assert!(restarted_service.pump(&mut restarted_state));
    assert_eq!(
        restarted_state.workspaces[restored_idx]
            .prompt_panel
            .tree
            .item(restored_item_id)
            .expect("item")
            .pages
            .len(),
        1
    );

    // 8. 本地工作区完全隔离（不含远程 Prompt）。
    let local_idx = restarted_state
        .workspaces
        .iter()
        .position(|ws| !ws.is_remote())
        .expect("local workspace");
    assert!(
        restarted_state.workspaces[local_idx]
            .prompt_panel
            .tree
            .items()
            .is_empty()
    );

    drop(restarted_service);
}

#[test]
fn unavailable_remote_workspace_from_history_can_edit_and_persist_prompts() {
    use crate::app::overlay::{Overlay, TextInput};
    use crate::app::state::{WorkspaceHistoryEntry, remote_workspace_key};
    use crate::app::update;

    let (mut service, mut state, _local_cwd, db_path) = trusted_service("remote-unavailable-rw");
    let _guard = TempDbDirGuard(db_path.clone());
    let host_id = "removed-host";
    let remote_key = remote_workspace_key(host_id);
    // remote_config 为空，模拟主机已从 config/remote.json 删除。
    state.remote_config.hosts.clear();
    let entry = WorkspaceHistoryEntry {
        name: "old-win".into(),
        path: remote_key.clone(),
        exists: false,
        name_is_manual: false,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: Some(host_id.into()),
    };
    state.workspace_history.entries.push(entry);
    assert!(update::open_workspace_history_entry(&mut state, 0));
    let idx = state.active_workspace;
    assert!(state.workspaces[idx].is_remote());
    assert!(!state.workspaces[idx].is_remote_available());
    assert!(service.pump(&mut state));

    // 失效远程工作区仍可保存草稿与编辑正文入库。
    state.prompt.insert_str("offline cleanup note");
    update::save_prompt_now(&mut state);
    if let Some(Overlay::SaveDraft(dialog)) = state.overlay.as_mut() {
        dialog.name = TextInput::new("ArchiveNote");
    }
    update::commit_save_draft(&mut state);
    assert!(service.pump(&mut state));
    assert_eq!(state.workspaces[idx].prompt_panel.tree.items().len(), 1);
    assert_eq!(
        state.workspaces[idx].prompt_panel.tree.items()[0].active_content(),
        "offline cleanup note"
    );

    state.prompt.insert_str(" + edited");
    update::commit_editing_prompt(&mut state);
    assert!(service.pump(&mut state));

    let reopened = Database::open(&db_path).expect("reopen db");
    let prompts = reopened.list_prompts(&remote_key).expect("list prompts");
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].name, "ArchiveNote");
    assert_eq!(prompts[0].pages[0].content, "offline cleanup note + edited");

    drop(reopened);
    drop(service);
}

#[test]
fn load_todos_converges_duplicate_bindings_to_newest() {
    let (service, mut state, cwd, db_path) = trusted_service("load-converge");
    let database = service.db.as_ref().expect("db");
    let prompt_a = database
        .create_prompt(&cwd, None, "A", &[("Page 1".into(), "a".into())])
        .expect("create a");
    let prompt_b = database
        .create_prompt(&cwd, None, "B", &[("Page 1".into(), "b".into())])
        .expect("create b");
    let prompts = database.list_prompts(&cwd).expect("list");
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
    let set_raw = |page_id: i64, age: &str| {
        database
            .conn
            .execute(
                "UPDATE workspace_prompt_page
                 SET todo_binding_kind = 'item', todo_binding_id = 'todo-dup',
                     updated_at = datetime('now', ?1)
                 WHERE id = ?2",
                rusqlite::params![age, page_id],
            )
            .expect("raw binding");
    };
    set_raw(page_a, "-100 seconds");
    set_raw(page_b, "-5 seconds");

    service.load_todos(&mut state);
    let snapshot = state.todo.saved_prompt_bindings();
    assert_eq!(snapshot.len(), 1, "启动加载收敛为单绑定");
    assert_eq!(snapshot[0].page_id, page_b, "保留最新页");
    let db_bindings = database
        .list_all_prompt_todo_bindings()
        .expect("list bindings");
    assert_eq!(db_bindings.len(), 1);
    let a = database
        .list_prompts(&cwd)
        .expect("list")
        .into_iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("a");
    assert_eq!(a.pages[0].todo_binding, None, "旧页写空");
    drop(service);
    drop(Database::open(&db_path).expect("reopen"));
}

#[test]
fn set_prompt_page_todo_binding_effect_steals_conflicting_page_everywhere() {
    let (mut service, mut state, cwd, db_path) = trusted_service("effect-steal");
    let database = service.db.as_ref().expect("db");
    let prompt_a = database
        .create_prompt_with_bindings(
            &cwd,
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
            &cwd,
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
    let prompts = database.list_prompts(&cwd).expect("list");
    let page_a = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("a")
        .pages[0]
        .id;
    let page_b = prompts
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b")
        .pages[0]
        .id;
    service.load_todos(&mut state);
    service.pump(&mut state);
    assert!(crate::app::update::edit_prompt_item(
        &mut state, 0, prompt_b
    ));
    state.effects.clear();

    state.effects.push(Effect::SetPromptPageTodoBinding {
        workspace: cwd.clone(),
        prompt_id: prompt_b,
        page_id: page_b,
        binding: Some(PromptTodoBinding::Item("todo-x".into())),
    });
    assert!(service.pump(&mut state));

    // 内存树两页状态同步，旧页静默清空、正文不变。
    let item_a = state.workspaces[0]
        .prompt_panel
        .tree
        .item(prompt_a)
        .expect("item a");
    let page_a_state = item_a.page(PromptPageId::Saved(page_a)).expect("page a");
    assert_eq!(page_a_state.todo_binding, None);
    assert_eq!(page_a_state.content, "a");
    let page_b_state = state.workspaces[0]
        .prompt_panel
        .tree
        .item(prompt_b)
        .expect("item b")
        .page(PromptPageId::Saved(page_b))
        .expect("page b");
    assert_eq!(
        page_b_state.todo_binding,
        Some(PromptTodoBinding::Item("todo-x".into()))
    );
    let snapshot: Vec<i64> = state
        .todo
        .saved_prompt_bindings()
        .iter()
        .map(|entry| entry.page_id)
        .collect();
    assert_eq!(snapshot, vec![page_b], "快照索引只保留新页");

    drop(service);
    let reader = Database::open(&db_path).expect("reopen");
    let records = reader.list_prompts(&cwd).expect("list prompts");
    let a = records
        .iter()
        .find(|prompt| prompt.id == prompt_a)
        .expect("a");
    assert_eq!(a.pages[0].todo_binding, None);
    let b = records
        .iter()
        .find(|prompt| prompt.id == prompt_b)
        .expect("b");
    assert_eq!(
        b.pages[0].todo_binding,
        Some(PromptTodoBinding::Item("todo-x".into()))
    );
}
