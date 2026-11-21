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
        &wt_path.clone(),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(WorkspaceGit {
                repo_root: repo_root.clone(),
                checkout_path: wt_path,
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
