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
