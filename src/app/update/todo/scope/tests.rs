//! Todo 作用域跟随、工作区生命周期同步与多作用域持久化单元测试。

use std::path::PathBuf;

use crate::app::effects::Effect;
use crate::app::state::todo::{GLOBAL_WORKSPACE_KEY, TodoScope, TodoScopeMode};
use crate::app::state::{
    AppState, PaneView, RightTab, TodoDrag, TodoEditTarget, Workspace, WorkspaceGit,
};
use crate::app::update::{
    GitRefresh, ResolvedWorkspaceGit, apply_git_refresh, apply_todo_list, begin_todo_edit,
    close_workspace, create_workspace_with_cwd, release_prompt_pin, select_right_tab,
    switch_workspace, sync_workspace_cwd, toggle_prompt_pin,
};
use crate::db::Database;
use crate::db::service::Persistence;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::*;

fn two_workspace_state(path_a: &str, path_b: &str) -> AppState {
    let mut state = AppState::demo();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from(path_a));
    state.workspaces[0].git = None;
    let ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from(path_b)));
    state.workspaces.push(ws_b);
    state
}

fn seeded_record(id: &str, ws_key: &str, text: &str, status: TodoStatus, pos: i64) -> TodoRecord {
    let mut r = TodoRecord::new(text, status, pos).with_workspace_key(ws_key);
    r.id = id.to_string();
    r
}

#[test]
fn follow_workspace_aligns_on_load_and_follows_switch_create_close_and_sync_cwd() {
    let path_a = "/lx-test-ws-a";
    let path_b = "/lx-test-ws-b";
    let path_c = "/lx-test-ws-c";
    let path_a2 = "/lx-test-ws-a2";
    let mut state = two_workspace_state(path_a, path_b);
    assert!(select_right_tab(&mut state, RightTab::Todo));

    apply_todo_list(
        &mut state,
        vec![
            seeded_record("g1", GLOBAL_WORKSPACE_KEY, "global", TodoStatus::Todo, 0),
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a)),
        "启动加载时按激活工作区对齐初始作用域"
    );
    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a1"]
    );

    // 编辑中途 + 各类交互瞬态：切工作区时必须先提交到源作用域再清理瞬态并切换目标作用域。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    state
        .todo
        .edit_input_mut()
        .expect("editing")
        .insert_str("-edited");
    state.todo_hover = Some(0);
    state.todo_scroll_drag = Some(1);
    state.todo_input_drag = true;
    state.todo_drag = Some(TodoDrag {
        source_id: "a1".into(),
        from_display: 0,
        pressed_at: std::time::Instant::now(),
        dragging: false,
        target_index: None,
    });
    state.effects.clear();

    switch_workspace(&mut state, 1);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_b))
    );
    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["b1"]
    );
    assert!(state.todo_hover.is_none());
    assert!(state.todo_drag.is_none());
    assert!(state.todo_scroll_drag.is_none());
    assert!(state.todo_row_click.is_none());
    assert!(!state.todo_input_drag);
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::SaveTodo { record } if record.id == "a1" && record.workspace_key == path_a
        )),
        "离开前进行中的编辑必须写入源作用域"
    );

    // 新建非存在路径工作区（canonicalize 回退原路径）：跟随切换到新作用域。
    create_workspace_with_cwd(&mut state, Some(PathBuf::from(path_c)));
    assert_eq!(state.active_workspace, 2);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_c))
    );
    assert!(state.todo.items().is_empty());

    // 关闭当前工作区：自动跟随回到新的激活工作区。
    close_workspace(&mut state, 2);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_b))
    );

    // 同步当前工作区 cwd：随新目录同步作用域。
    switch_workspace(&mut state, 0);
    let pane_id = state.active_tab().layout.focus();
    let pane = state.pane_mut_anywhere(pane_id).expect("pane");
    pane.view = PaneView::Terminal;
    pane.cwd = Some(PathBuf::from(path_a2));
    sync_workspace_cwd(&mut state, 0, pane_id);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a2))
    );

    // 工作区无路径且无 git 元数据时，回落到 Global。
    state.workspaces[0].cwd = None;
    state.workspaces[0].git = None;
    assert_eq!(desired_workspace_scope(&state), TodoScope::Global);
}

#[test]
fn follow_workspace_respects_prompt_pin_and_realigns_on_release() {
    let path_a = "/lx-test-pin-a";
    let path_b = "/lx-test-pin-b";
    let mut state = two_workspace_state(path_a, path_b);
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a))
    );

    // 钉住 Prompt 在 ws-a，切换侧栏到 ws-b：Todo 保持在 ws-a。
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(0));
    switch_workspace(&mut state, 1);
    assert_eq!(state.active_workspace, 1);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a))
    );

    // 释放钉住：Todo 立即重新对齐当前激活工作区 ws-b。
    release_prompt_pin(&mut state);
    assert!(state.prompt_pinned.is_none());
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_b))
    );
}

#[test]
fn pinned_global_stays_on_global_across_switches_and_pin_release() {
    let path_a = "/lx-test-global-a";
    let path_b = "/lx-test-global-b";
    let mut state = two_workspace_state(path_a, path_b);
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("g1", GLOBAL_WORKSPACE_KEY, "global", TodoStatus::Todo, 0),
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );

    state.todo.set_scope_mode(TodoScopeMode::PinnedGlobal);
    assert!(state.todo.select_scope(TodoScope::Global));

    switch_workspace(&mut state, 1);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::PinnedGlobal);

    toggle_prompt_pin(&mut state);
    switch_workspace(&mut state, 0);
    release_prompt_pin(&mut state);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::PinnedGlobal);

    create_workspace_with_cwd(&mut state, Some(PathBuf::from("/lx-test-global-c")));
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
    close_workspace(&mut state, 2);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
}

#[test]
fn explicit_workspace_resumes_following_on_unpinned_switch_only() {
    let path_a = "/lx-test-exp-a";
    let path_b = "/lx-test-exp-b";
    let mut state = two_workspace_state(path_a, path_b);
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );

    // 激活工作区是 A，但显式查看 B。
    let scope_b = TodoScope::Workspace(PathBuf::from(path_b));
    state
        .todo
        .set_scope_mode(TodoScopeMode::ExplicitWorkspace(PathBuf::from(path_b)));
    assert!(state.todo.select_scope(scope_b.clone()));

    // 非工作区切换事件（如 git 元数据刷新）不打断显式查看。
    assert!(!sync_todo_scope_with_workspace(&mut state, false));
    assert_eq!(state.todo.active_scope(), &scope_b);

    // 被 `[pin]` 钉住时切工作区，仍保持显式查看。
    toggle_prompt_pin(&mut state);
    switch_workspace(&mut state, 1);
    assert_eq!(state.todo.active_scope(), &scope_b);
    assert_eq!(
        state.todo.scope_mode(),
        &TodoScopeMode::ExplicitWorkspace(PathBuf::from(path_b))
    );

    // 取消 pin 后再通过侧栏切换工作区：恢复 FollowWorkspace 并对齐新的激活工作区 A。
    release_prompt_pin(&mut state);
    assert_eq!(state.todo.active_scope(), &scope_b);
    switch_workspace(&mut state, 0);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a))
    );
}

#[test]
fn apply_git_refresh_realigns_linked_worktree_to_repo_root() {
    let repo_root = PathBuf::from("/lx-test-repo");
    let wt_path = PathBuf::from("/lx-test-repo/.worktrees/feat");

    let mut state = AppState::demo();
    state.workspaces[0].name = "feat".into();
    state.workspaces[0].cwd = Some(wt_path.clone());
    state.workspaces[0].git = None;

    apply_todo_list(
        &mut state,
        vec![seeded_record(
            "repo-1",
            &repo_root.to_string_lossy(),
            "shared repo task",
            TodoStatus::Todo,
            0,
        )],
    );
    // 元数据未到前，暂按 worktree cwd 作为 repo_key。
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(wt_path.clone())
    );
    assert!(state.todo.items().is_empty());

    // Git 元数据异步回流：识别为 linked worktree 并补开主工作区，Todo 立即对齐到 repo_root。
    apply_git_refresh(
        &mut state,
        &wt_path,
        &wt_path,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(WorkspaceGit {
                repo_root: repo_root.clone(),
                checkout_path: wt_path.clone(),
                is_linked: true,
                branch: Some("feat".into()),
                main_branch: Some("main".into()),
            }),
            repo_root: Some(repo_root.clone()),
            worktrees: Vec::new(),
        }),
    );
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.todo.active_scope(), &TodoScope::Workspace(repo_root));
    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["repo-1"]
    );
}

#[test]
fn persistence_service_handles_all_scoped_todo_effects() {
    let db = Database::open_in_memory().expect("in-memory db");
    let mut service = Persistence::with_database(db);
    let ws_a = "/lx-test-db-a";
    let ws_b = "/lx-test-db-b";

    let mut state = two_workspace_state(ws_a, ws_b);
    let today = state.todo.today_date().to_string();

    let mut r1 = TodoRecord::new_on(&today, "one", TodoStatus::Todo, TodoPriority::P2, 0)
        .with_workspace_key(ws_a);
    r1.id = "db-1".into();
    let mut r2 = TodoRecord::new_on(&today, "two", TodoStatus::Done, TodoPriority::P0, 1)
        .with_workspace_key(ws_a);
    r2.id = "db-2".into();
    let mut r3 = TodoRecord::new_on("2026-01-01", "past", TodoStatus::Todo, TodoPriority::P1, 0)
        .with_workspace_key(ws_a);
    r3.id = "db-3".into();

    state.effects.push(Effect::SaveTodo { record: r1.clone() });
    state.effects.push(Effect::SaveTodo { record: r2.clone() });
    state.effects.push(Effect::SaveTodo { record: r3.clone() });
    state.effects.push(Effect::ReorderTodos {
        workspace_key: ws_a.into(),
        entry_date: today.clone(),
        ordered_ids: vec![r2.id.clone(), r1.id.clone()],
    });
    state.effects.push(Effect::RolloverTodos {
        workspace_key: ws_a.into(),
        ids: vec![r3.id.clone()],
        target_date: today.clone(),
    });
    state.effects.push(Effect::MoveTodosToScope {
        ids: vec![r1.id.clone()],
        target_workspace_key: ws_b.into(),
        detach_group: true,
    });
    let mut r1_done = r1.clone();
    r1_done.workspace_key = ws_b.into();
    r1_done.status = TodoStatus::InProgress;
    state.effects.push(Effect::SyncDateTodos {
        workspace_key: ws_b.into(),
        entry_date: today.clone(),
        records: vec![r1_done],
    });
    state.effects.push(Effect::ClearScopeCompleted {
        workspace_key: ws_a.into(),
    });
    state.effects.push(Effect::MoveAllScopeTodosToGlobal {
        source_workspace_key: ws_a.into(),
    });
    service.pump(&mut state);
    assert!(state.effects.is_empty());

    // 重新载入校验：db-2 已被清掉，db-3 已顺延到 today 并移入 Global，db-1 在 ws_b 且状态已同步为 InProgress。
    let mut reloaded = two_workspace_state(ws_b, ws_a);
    service.load_todos(&mut reloaded);
    assert_eq!(
        reloaded
            .todo
            .items()
            .iter()
            .map(|r| (r.id.as_str(), r.status))
            .collect::<Vec<_>>(),
        vec![("db-1", TodoStatus::InProgress)]
    );
    assert!(reloaded.todo.select_scope(TodoScope::Global));
    assert_eq!(
        reloaded
            .todo
            .items()
            .iter()
            .map(|r| (r.id.as_str(), r.entry_date.as_str()))
            .collect::<Vec<_>>(),
        vec![("db-3", today.as_str())]
    );

    reloaded.effects.push(Effect::ClearScopeAll {
        workspace_key: GLOBAL_WORKSPACE_KEY.into(),
    });
    service.pump(&mut reloaded);
    let mut after_clear = two_workspace_state(ws_b, ws_a);
    service.load_todos(&mut after_clear);
    assert!(after_clear.todo.select_scope(TodoScope::Global));
    assert!(after_clear.todo.items().is_empty());
}

#[test]
fn ctrl_l_toggle_and_scope_list_navigation_enter_and_esc_behavior() {
    use crate::app::actions::EditorCommand;
    use crate::app::state::todo::TodoViewMode;
    use crate::app::update::{apply_todo_key, apply_todo_paste};
    use crate::input::TodoKey;

    let path_a = "/lx-test-nav-a";
    let path_b = "/lx-test-nav-b";
    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = false;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("g1", GLOBAL_WORKSPACE_KEY, "global", TodoStatus::Todo, 0),
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a))
    );

    // 1) 编辑中途按 Ctrl/Cmd+L：先提交编辑再进入 ScopeList，请求加载工作区历史并高亮当前作用域。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    assert!(apply_todo_key(&mut state, TodoKey::Char('!')));
    state.effects.clear();
    assert!(apply_todo_key(&mut state, TodoKey::ToggleList));
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert!(!state.todo.is_editing());
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. }))
    );
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LoadWorkspaceHistory))
    );
    assert_eq!(state.todo.scope_list.selected, 1, "默认高亮当前作用域 ws-a");

    // 2) 搜索输入、选区 `Esc` 优先清选区，第二次 `Esc` 才退出 ScopeList（保留原作用域）。
    assert!(apply_todo_paste(&mut state, "ws"));
    assert_eq!(state.todo.scope_list.search.text(), "ws");
    assert!(apply_todo_key(&mut state, TodoKey::SelectAll));
    assert!(state.todo.scope_list.search.has_selection());
    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert_eq!(
        state.todo.view_mode(),
        TodoViewMode::ScopeList,
        "首次 Esc 只清搜索选区，不退出列表"
    );
    assert!(!state.todo.scope_list.search.has_selection());
    assert!(apply_todo_key(&mut state, TodoKey::Esc));
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a)),
        "Esc 退出不改变 active_scope"
    );

    // 3) 再次进入列表：上移选中 Global 并回车切入 -> PinnedGlobal。
    assert!(apply_todo_key(&mut state, TodoKey::ToggleList));
    assert_eq!(state.todo.scope_list.selected, 1);
    assert!(apply_todo_key(&mut state, TodoKey::Up));
    assert_eq!(state.todo.scope_list.selected, 0);
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::PinnedGlobal);

    // 4) 切入其它工作区 ws-b -> ExplicitWorkspace；切回当前工作区 ws-a -> FollowWorkspace。
    assert!(toggle_todo_scope_list(&mut state));
    assert!(apply_todo_scope_search(
        &mut state,
        &EditorCommand::InsertText("nav-b".into())
    ));
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_b))
    );
    assert_eq!(
        state.todo.scope_mode(),
        &TodoScopeMode::ExplicitWorkspace(PathBuf::from(path_b))
    );

    assert!(toggle_todo_scope_list(&mut state));
    assert!(apply_todo_key(&mut state, TodoKey::Up));
    assert!(apply_todo_key(&mut state, TodoKey::Enter));
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a))
    );
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);
}

#[test]
fn scope_context_menu_commands_confirm_inline_sync_prompts_and_toast_in_right_panel() {
    use crate::app::overlay::{MenuCommand, Overlay, OverlayTarget};
    use crate::app::state::todo::TodoViewMode;
    use crate::app::update::{activate_menu, apply_prompt_tree, edit_prompt_item};
    use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

    let path_a = "/lx-test-menu-a";
    let path_closed = "/lx-test-menu-closed";
    let mut state = two_workspace_state(path_a, "/lx-test-menu-b");
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));

    let today = state.todo.today_date().to_string();
    let mut a_open = seeded_record("a-open", path_a, &today, TodoStatus::Todo, 0);
    a_open.priority = TodoPriority::P1;
    let a_done = seeded_record("a-done", path_a, &today, TodoStatus::Done, 1);
    let c_open = seeded_record("c-open", path_closed, &today, TodoStatus::InProgress, 0);
    state.todo.replace(vec![a_open, a_done, c_open]);

    // Prompt 页绑定到 closed 工作区里的 todo：后续跨作用域操作后必须仍可解析并同步。
    let prompts = vec![PromptRecord {
        id: 1,
        folder_id: None,
        name: "P".into(),
        content: "&&& addTemplate --start\n&&& addTemplate --end in_progress".into(),
        active_page_id: Some(10),
        pages: vec![PromptPageRecord {
            id: 10,
            position: 0,
            name: "Page 1".into(),
            content: "&&& addTemplate --start\n&&& addTemplate --end in_progress".into(),
            updated_at: 0,
            todo_binding: Some(PromptTodoBinding::Item("c-open".into())),
        }],
    }];
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new(path_a),
        Vec::new(),
        prompts,
    );
    assert!(edit_prompt_item(&mut state, 0, 1));
    assert!(select_right_tab(&mut state, RightTab::Todo));
    assert!(toggle_todo_scope_list(&mut state));

    // 1) Global 0 条：仅提供 Open。
    assert!(open_todo_scope_menu(
        &mut state,
        TodoScope::Global,
        "Global".into(),
        10,
        10
    ));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu");
    };
    assert_eq!(menu.commands, vec![MenuCommand::OpenTodoScope]);
    assert_eq!(
        menu.target,
        OverlayTarget::TodoScope {
            scope: TodoScope::Global,
            label: "Global".into()
        }
    );

    // 2) ws-a 有 1 open + 1 done：提供 Open / Clear completed / Move all to Global / Clear all todos。
    assert!(open_todo_scope_menu(
        &mut state,
        TodoScope::Workspace(PathBuf::from(path_a)),
        "ws-a".into(),
        10,
        10
    ));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::OpenTodoScope,
            MenuCommand::ClearScopeCompleted,
            MenuCommand::MoveScopeToGlobal,
            MenuCommand::ClearScopeAll,
        ]
    );

    // Clear completed 需要行内二次确认，执行后落库效应 + 右侧面板 Toast。
    assert!(crate::app::update::set_menu_selection(&mut state, 1));
    state.effects.clear();
    assert!(activate_menu(&mut state).is_none());
    assert!(
        matches!(state.overlay, Some(Overlay::Menu(ref m)) if m.confirming),
        "第一次点击 Clear completed 进入行内确认"
    );
    assert!(activate_menu(&mut state).is_none());
    assert!(state.overlay.is_none());
    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::ClearScopeCompleted { workspace_key } if workspace_key == path_a
        )),
        "登记 ClearScopeCompleted 效应"
    );
    assert_eq!(
        state
            .todo
            .scope_counts()
            .get(&TodoScope::Workspace(PathBuf::from(path_a))),
        Some(&(1, 1))
    );
    assert_eq!(
        state.toast.as_ref().and_then(|t| t.anchor),
        Some(state.prompt.id())
    );

    // 3) 对 closed 工作区执行 Move all to Global：全部移入 Global，原 closed 项消失，Prompt 绑定仍有效！
    let closed_scope = TodoScope::Workspace(PathBuf::from(path_closed));
    assert!(open_todo_scope_menu(
        &mut state,
        closed_scope.clone(),
        "closed".into(),
        10,
        10
    ));
    // c-open 为 InProgress (completed == 0)，菜单不含 ClearScopeCompleted。
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::OpenTodoScope,
            MenuCommand::MoveScopeToGlobal,
            MenuCommand::ClearScopeAll,
        ]
    );
    assert!(crate::app::update::set_menu_selection(&mut state, 1));
    state.effects.clear();
    assert!(activate_menu(&mut state).is_none());
    assert!(matches!(state.overlay, Some(Overlay::Menu(ref m)) if m.confirming));
    assert!(activate_menu(&mut state).is_none());
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::MoveAllScopeTodosToGlobal { source_workspace_key } if source_workspace_key == path_closed
    )));
    assert!(
        !build_todo_scope_rows(&state)
            .iter()
            .any(|row| row.scope == closed_scope),
        "closed 工作区移空后从列表消失"
    );
    assert_eq!(
        state.todo.scope_counts().get(&TodoScope::Global),
        Some(&(1, 1))
    );
    assert!(
        state
            .todo
            .resolve_bound_todo(&PromptTodoBinding::Item("c-open".into()))
            .status()
            == Some(TodoStatus::InProgress),
        "移入 Global 后 Prompt 绑定依然有效"
    );

    // 4) 查看一个已关闭历史作用域后，在列表中对其执行 Clear all todos：
    // 自动回退到当前跟随工作区策略（避免停留在已消失的空壳作用域上）。
    let closed_scope2 = TodoScope::Workspace(PathBuf::from("/lx-test-menu-closed-2"));
    assert!(state.todo.select_scope(closed_scope2.clone()));
    state
        .todo
        .set_scope_mode(TodoScopeMode::ExplicitWorkspace(PathBuf::from(
            "/lx-test-menu-closed-2",
        )));
    state.todo.insert(
        0,
        seeded_record(
            "c2-1",
            "/lx-test-menu-closed-2",
            &today,
            TodoStatus::Todo,
            0,
        ),
    );
    assert!(open_todo_scope_menu(
        &mut state,
        closed_scope2.clone(),
        "closed-2".into(),
        10,
        10
    ));
    assert!(crate::app::update::set_menu_selection(&mut state, 2));
    assert!(activate_menu(&mut state).is_none());
    assert!(activate_menu(&mut state).is_none());
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from(path_a)),
        "清空当前查看的已关闭作用域后回退到 FollowWorkspace 目标作用域"
    );
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);

    // 5) 菜单 OpenTodoScope 直接切入并退出 ScopeList。
    assert!(open_todo_scope_menu(
        &mut state,
        TodoScope::Global,
        "Global".into(),
        10,
        10
    ));
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if m.selected == 0
    ));
    assert!(activate_menu(&mut state).is_none());
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
}

#[test]
fn close_workspace_preserves_explicit_workspace_unless_active_or_displayed() {
    let path_a = "/lx-close-exp-a";
    let path_b = "/lx-close-exp-b";
    let path_c = "/lx-close-exp-c";
    let mut state = two_workspace_state(path_a, path_b);
    state.workspaces.push(Workspace::single_terminal(
        "ws-c".into(),
        Some(PathBuf::from(path_c)),
    ));
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("a1", path_a, "task a", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "task b", TodoStatus::Todo, 0),
        ],
    );

    let scope_b = TodoScope::Workspace(PathBuf::from(path_b));
    state
        .todo
        .set_scope_mode(TodoScopeMode::ExplicitWorkspace(PathBuf::from(path_b)));
    assert!(state.todo.select_scope(scope_b.clone()));

    // 关闭无关后台工作区 ws-c：不得重置 ExplicitWorkspace。
    close_workspace(&mut state, 2);
    assert_eq!(
        state.todo.scope_mode(),
        &TodoScopeMode::ExplicitWorkspace(PathBuf::from(path_b))
    );
    assert_eq!(state.todo.active_scope(), &scope_b);

    // 关闭当前激活且显示中的工作区 ws-a：重置为 FollowWorkspace 并对齐新的激活工作区 ws-b。
    close_workspace(&mut state, 0);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);
    assert_eq!(state.todo.active_scope(), &scope_b);
}

#[test]
fn todo_scope_label_and_rows_prefer_non_linked_primary_over_earlier_linked_worktree() {
    use crate::app::state::WorkspaceHistoryEntry;

    let open_repo = PathBuf::from("/lx-open-blog-repo");
    let open_wt = PathBuf::from("/lx-open-blog-repo/.worktrees/feat");
    let closed_repo = PathBuf::from("/lx-closed-blog-repo");
    let closed_wt = PathBuf::from("/lx-closed-blog-repo/.worktrees/wt-1");

    // 1. 已打开列表：linked worktree 排在手动改名的非 linked 主 checkout 之前。
    let mut state = AppState::demo();
    let mut wt_ws = Workspace::single_terminal("feat".into(), Some(open_wt.clone()));
    wt_ws.git = Some(WorkspaceGit {
        repo_root: open_repo.clone(),
        checkout_path: open_wt,
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    });
    let mut main_ws = Workspace::single_terminal("MyBlog".into(), Some(open_repo.clone()));
    main_ws.name_is_manual = true;
    main_ws.git = Some(WorkspaceGit {
        repo_root: open_repo.clone(),
        checkout_path: open_repo.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces = vec![wt_ws, main_ws];

    // 2. 历史列表（未打开）：linked worktree 历史项排在手动改名主 checkout 历史项之前。
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "wt-1".into(),
            path: closed_wt,
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: closed_repo.clone(),
                checkout_path: PathBuf::from("/lx-closed-blog-repo/.worktrees/wt-1"),
                is_linked: true,
                branch: Some("wt-1".into()),
                main_branch: Some("main".into()),
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "ClosedBlog".into(),
            path: closed_repo.clone(),
            exists: true,
            name_is_manual: true,
            position: 1,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: closed_repo.clone(),
                checkout_path: closed_repo.clone(),
                is_linked: false,
                branch: Some("main".into()),
                main_branch: Some("main".into()),
            }),
            remote_host_id: None,
        },
    ];
    apply_todo_list(
        &mut state,
        vec![
            seeded_record(
                "o1",
                &open_repo.to_string_lossy(),
                "open task",
                TodoStatus::Todo,
                0,
            ),
            seeded_record(
                "c1",
                &closed_repo.to_string_lossy(),
                "closed task",
                TodoStatus::Todo,
                0,
            ),
        ],
    );

    let open_scope = TodoScope::Workspace(open_repo);
    let closed_scope = TodoScope::Workspace(closed_repo);
    assert_eq!(todo_scope_label(&state, &open_scope), "MyBlog");
    assert_eq!(todo_scope_label(&state, &closed_scope), "ClosedBlog");

    let rows = build_todo_scope_rows(&state);
    let open_row = rows
        .iter()
        .find(|row| row.scope == open_scope)
        .expect("open scope row");
    assert_eq!(open_row.label, "MyBlog");
    assert!(!open_row.closed);

    let closed_row = rows
        .iter()
        .find(|row| row.scope == closed_scope)
        .expect("closed scope row");
    assert_eq!(closed_row.label, "ClosedBlog");
    assert!(closed_row.closed);
}

#[test]
fn remote_workspace_todo_scope_follows_persists_and_formats_orphan_label() {
    use crate::app::state::WorkspaceRemote;
    use crate::config::remote::{RemoteHostConfig, RemoteSettings};

    let mut state = AppState::demo();
    state.remote_config = RemoteSettings {
        hosts: vec![
            RemoteHostConfig {
                id: "h1".into(),
                name: String::new(),
                os: None,
                ip: "10.0.0.10".into(),
                username: "root".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
                ..Default::default()
            },
            RemoteHostConfig {
                id: "h2".into(),
                name: String::new(),
                os: None,
                ip: "10.0.0.20:2222".into(),
                username: "deploy".into(),
                password: "pw".into(),
                host_key_fingerprint: None,
                ..Default::default()
            },
        ],
    };

    let remote_ws = Workspace::single_remote(
        "prod-box".into(),
        WorkspaceRemote {
            host_id: "h1".into(),
            display_target: "root@10.0.0.10".into(),
            scope_key: PathBuf::from("remote://h1"),
            host_available: true,
        },
    );
    state.workspaces.push(remote_ws);
    crate::app::update::switch_workspace(&mut state, 1);

    let remote_scope = TodoScope::Workspace(PathBuf::from("remote://h1"));
    assert_eq!(state.todo.active_scope(), &remote_scope);
    assert_eq!(todo_scope_label(&state, &remote_scope), "prod-box");

    // 孤儿 remote://h2 作用域（已关闭且无历史条目）优先展示配置里的 display_target。
    let orphan_scope = TodoScope::Workspace(PathBuf::from("remote://h2"));
    assert_eq!(
        todo_scope_label(&state, &orphan_scope),
        "deploy@10.0.0.20:2222"
    );

    apply_todo_list(
        &mut state,
        vec![
            seeded_record("r1", "remote://h1", "remote todo", TodoStatus::Todo, 0),
            seeded_record("r2", "remote://h2", "orphan todo", TodoStatus::Todo, 0),
        ],
    );
    let rows = build_todo_scope_rows(&state);
    let r1 = rows.iter().find(|r| r.scope == remote_scope).expect("r1");
    assert!(r1.is_remote);
    assert!(!r1.closed);
    assert_eq!(r1.label, "prod-box");

    let r2 = rows.iter().find(|r| r.scope == orphan_scope).expect("r2");
    assert!(r2.is_remote);
    assert!(r2.closed);
    assert_eq!(r2.label, "deploy@10.0.0.20:2222");

    // MoveTodo 目标包含 remote 标记并支持跨作用域迁移。
    let targets = crate::app::update::build_move_todo_targets(&state, &TodoScope::Global);
    assert!(
        targets
            .iter()
            .any(|t| t.scope == remote_scope && t.is_remote)
    );
    assert_eq!(
        state
            .todo
            .move_items_to_scope(&["r1".to_string()], &TodoScope::Global, false),
        1
    );
    assert_eq!(state.todo.scope_of_id("r1"), Some(TodoScope::Global));
}
