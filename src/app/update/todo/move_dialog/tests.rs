//! Move todo 弹窗状态、候选构建、异步历史刷新与跨作用域迁移单测。

use std::path::PathBuf;

use crate::app::effects::Effect;
use crate::app::overlay::{MoveTodoMode, Overlay};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::todo::{GLOBAL_WORKSPACE_KEY, ResolvedTodoBinding, TodoScope};
use crate::app::state::{
    AppState, RightTab, TodoEditTarget, Workspace, WorkspaceGit, WorkspaceHistoryEntry,
};
use crate::app::update::{
    apply_todo_list, apply_workspace_history, begin_todo_edit, edit_prompt_item, select_right_tab,
};
use crate::db::todo::{TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

use super::*;

fn two_workspace_state(path_a: &str, path_b: &str) -> AppState {
    let mut state = AppState::demo();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from(path_a));
    state.workspaces[0].git = None;
    let mut ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from(path_b)));
    ws_b.name_is_manual = true;
    state.workspaces.push(ws_b);
    state
}

fn seeded_record(id: &str, ws_key: &str, text: &str, status: TodoStatus, pos: i64) -> TodoRecord {
    let mut r = TodoRecord::new(text, status, pos).with_workspace_key(ws_key);
    r.id = id.to_string();
    r
}

#[test]
fn open_excludes_current_scope_dedupes_worktrees_and_loads_history() {
    let repo_root = PathBuf::from("/lx-move-repo");
    let wt_path = PathBuf::from("/lx-move-repo/.worktrees/feat");
    let path_b = PathBuf::from("/lx-move-b");
    let path_closed = PathBuf::from("/lx-move-closed");
    let path_orphan = PathBuf::from("/lx-move-orphan");

    let mut state = AppState::demo();
    state.workspaces[0].name = "repo".into();
    state.workspaces[0].cwd = Some(repo_root.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });

    let mut wt_ws = Workspace::single_terminal("feat".into(), Some(wt_path.clone()));
    wt_ws.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: wt_path,
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces.push(wt_ws);
    state.workspaces.push(Workspace::single_terminal(
        "ws-b".into(),
        Some(path_b.clone()),
    ));

    state.workspace_history.loaded = false;
    state.workspace_history.entries = vec![WorkspaceHistoryEntry {
        name: "closed-ws".into(),
        path: path_closed.clone(),
        exists: true,
        name_is_manual: true,
        position: 0,
        trusted: true,
        git: None,
        remote_host_id: None,
    }];

    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![
            seeded_record(
                "a1",
                &repo_root.to_string_lossy(),
                "task a",
                TodoStatus::Todo,
                0,
            ),
            seeded_record(
                "o1",
                &path_orphan.to_string_lossy(),
                "orphan",
                TodoStatus::Todo,
                0,
            ),
        ],
    );
    state.effects.clear();

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::LoadWorkspaceHistory)),
        "历史未加载时打开 Move 弹窗必须主动请求加载"
    );

    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
        panic!("expected MoveTodo overlay");
    };
    assert_eq!(dialog.source_scope, TodoScope::Workspace(repo_root.clone()));
    assert_eq!(dialog.group, None);
    let target_scopes: Vec<&TodoScope> = dialog.targets.iter().map(|t| &t.scope).collect();
    assert_eq!(
        target_scopes,
        vec![
            &TodoScope::Global,
            &TodoScope::Workspace(path_b),
            &TodoScope::Workspace(path_closed),
            &TodoScope::Workspace(path_orphan),
        ],
        "必须排除当前作用域并按 Global -> 已打开(按 repo_key 去重) -> 历史 -> 残留作用域排列"
    );
    assert!(!dialog.targets[0].closed);
    assert!(!dialog.targets[1].closed);
    assert!(dialog.targets[2].closed);
    assert!(dialog.targets[3].closed);
}

#[test]
fn apply_workspace_history_refreshes_open_dialog_preserving_query_mode_and_selection() {
    let path_a = "/lx-refresh-a";
    let path_b = "/lx-refresh-b";
    let path_hist = PathBuf::from("/lx-refresh-hist");
    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = false;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("a1", path_a, "one", TodoStatus::Todo, 0)
                .with_group_id(Some("g1".into())),
            seeded_record("a2", path_a, "two", TodoStatus::Todo, 1)
                .with_group_id(Some("g1".into())),
        ],
    );

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    apply_move_todo_key(&mut state, OverlayKey::Tab);
    apply_move_todo_key(&mut state, OverlayKey::Char('w'));
    apply_move_todo_key(&mut state, OverlayKey::Char('s'));
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if d.selected == 0
    ));

    assert!(apply_workspace_history(
        &mut state,
        vec![
            WorkspaceHistoryEntry {
                name: "ws-b".into(),
                path: PathBuf::from(path_b),
                exists: true,
                name_is_manual: false,
                position: 0,
                trusted: true,
                git: None,
                remote_host_id: None,
            },
            WorkspaceHistoryEntry {
                name: "ws-hist".into(),
                path: path_hist.clone(),
                exists: true,
                name_is_manual: true,
                position: 1,
                trusted: true,
                git: None,
                remote_host_id: None,
            },
        ],
    ));

    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
        panic!("MoveTodo stays open");
    };
    assert_eq!(dialog.query.text(), "ws");
    assert_eq!(dialog.mode, MoveTodoMode::EntireGroup);
    assert_eq!(
        dialog.selected_target().map(|t| &t.scope),
        Some(&TodoScope::Workspace(PathBuf::from(path_b))),
        "历史回流刷新后原高亮目标保持选中"
    );
    assert!(
        dialog
            .targets
            .iter()
            .any(|t| t.scope == TodoScope::Workspace(path_hist.clone()) && t.closed)
    );
}

#[test]
fn single_item_move_detaches_dissolves_two_item_group_and_keeps_item_prompt_binding_valid() {
    let path_a = "/lx-single-a";
    let path_b = "/lx-single-b";
    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));

    let mut a1 = seeded_record("a1", path_a, "first", TodoStatus::InProgress, 0)
        .with_group_id(Some("g1".into()));
    a1.entry_date = "2026-11-20".into();
    let mut a2 = seeded_record("a2", path_a, "second", TodoStatus::InProgress, 1)
        .with_group_id(Some("g1".into()));
    a2.entry_date = "2026-11-20".into();
    let mut b0 = seeded_record("b0", path_b, "existing-b", TodoStatus::Todo, 0);
    b0.entry_date = "2026-11-20".into();
    state.todo.select_date("2026-11-20");
    apply_todo_list(&mut state, vec![a1, a2, b0]);

    // Prompt 页 1 绑定单条 a1，确保移到 ws-b 后跨作用域仍有效。
    let prompts = vec![PromptRecord {
        id: 1,
        folder_id: None,
        name: "P".into(),
        content: "&&& add --start\nbody\n&&& add --end\n".into(),
        active_page_id: Some(10),
        pages: vec![PromptPageRecord {
            id: 10,
            position: 0,
            name: "Page 1".into(),
            content: "&&& add --start\nbody\n&&& add --end\n".into(),
            updated_at: 0,
            todo_binding: Some(PromptTodoBinding::Item("a1".into())),
        }],
    }];
    crate::app::update::apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new(path_a),
        Vec::new(),
        prompts,
    );
    assert!(edit_prompt_item(&mut state, 0, 1));
    assert!(select_right_tab(&mut state, RightTab::Todo));
    state.effects.clear();

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("expected MoveTodo");
        };
        assert_eq!(dialog.group, Some(("g1".into(), 2)));
        assert_eq!(dialog.mode, MoveTodoMode::SingleItem);
    }

    // 下移选中 ws-b（index 0 为 Global，index 1 为 ws-b）并确认。
    apply_move_todo_key(&mut state, OverlayKey::Down);
    apply_move_todo_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none(), "移动后关闭弹窗");
    assert_eq!(state.todo.items().len(), 1);
    assert_eq!(state.todo.items()[0].id, "a2");
    assert_eq!(
        state.todo.items()[0].group_id,
        None,
        "2 条组移走 1 条后剩余条目自动解散为独立条目"
    );

    assert!(
        state.effects.iter().any(|e| matches!(
            e,
            Effect::MoveTodosToScope {
                ids,
                target_workspace_key,
                detach_group: true
            } if ids == &vec!["a1".to_string()] && target_workspace_key == path_b
        )),
        "必须登记 detach_group=true 的 MoveTodosToScope"
    );

    let toast = state.toast.as_ref().expect("toast created");
    assert_eq!(
        toast.anchor,
        Some(state.prompt.id()),
        "关闭全部弹窗后 Toast 必须落回右侧面板槽位"
    );
    assert_eq!(toast.message, "Moved to ws-b");

    // 验证绑定依然跨作用域有效且非 Missing
    let resolved = state
        .todo
        .resolve_bound_todo(&PromptTodoBinding::Item("a1".into()));
    assert!(matches!(
        resolved,
        ResolvedTodoBinding::Item { ref record, .. }
            if record.workspace_key == path_b && record.group_id.is_none()
    ));

    // 验证同步后 Prompt 模板状态依然跟随 a1（InProgress）
    let page_content = state.workspaces[0]
        .prompt_panel
        .tree
        .item(1)
        .and_then(|item| item.page(PromptPageId::Saved(10)))
        .map(|page| page.content.as_str());
    assert!(
        page_content.is_some_and(|c| c.contains("in_progress")),
        "Prompt 绑定同步保持有效"
    );
    assert_eq!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Item(1))
    );
}

#[test]
fn entire_group_move_preserves_group_id_and_syncs_bound_group_page() {
    let path_a = "/lx-group-a";
    let path_b = "/lx-group-b";
    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));

    let today = state.todo.today_date().to_string();
    let g_existing = seeded_record("g0", GLOBAL_WORKSPACE_KEY, "global-0", TodoStatus::Todo, 0);
    let a1 = seeded_record("a1", path_a, "one", TodoStatus::InProgress, 0)
        .with_group_id(Some("grp-1".into()));
    let a2 = seeded_record("a2", path_a, "two", TodoStatus::InProgress, 1)
        .with_group_id(Some("grp-1".into()));
    let a3 = seeded_record("a3", path_a, "three", TodoStatus::InProgress, 2)
        .with_group_id(Some("grp-1".into()));
    apply_todo_list(&mut state, vec![g_existing, a1, a2, a3]);
    state.effects.clear();

    assert!(open_move_todo_dialog(&mut state, "a2".to_string()));
    {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            panic!("MoveTodo opened");
        };
        assert_eq!(dialog.group, Some(("grp-1".into(), 3)));
    }

    // Tab 切到 EntireGroup，默认高亮第 0 项 Global，Enter 整组移入 Global。
    apply_move_todo_key(&mut state, OverlayKey::Tab);
    apply_move_todo_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert!(state.todo.items().is_empty(), "源工作区整组清空");
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::MoveTodosToScope {
            ids,
            target_workspace_key,
            detach_group: false
        } if ids == &vec!["a1".to_string(), "a2".to_string(), "a3".to_string()]
            && target_workspace_key.is_empty()
    )));

    let toast = state.toast.as_ref().expect("toast");
    assert_eq!(toast.anchor, Some(state.prompt.id()));
    assert_eq!(toast.message, "Moved 3 todos to Global");

    // 组绑定跨作用域依然解析为 Group 且状态为 InProgress
    let resolved = state
        .todo
        .resolve_bound_todo(&PromptTodoBinding::Group("grp-1".into()));
    match resolved {
        ResolvedTodoBinding::Group {
            date,
            group_id,
            records,
        } => {
            assert_eq!(date, today);
            assert_eq!(group_id, "grp-1");
            assert_eq!(
                records.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
                vec!["a1", "a2", "a3"]
            );
            assert!(records.iter().all(|r| r.workspace_key.is_empty()));
        }
        other => panic!("expected Group binding, got {other:?}"),
    }

    // 切到 Global 验证追加在 g0 末尾
    assert!(state.todo.select_scope(TodoScope::Global));
    assert_eq!(
        state
            .todo
            .items()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec!["g0", "a1", "a2", "a3"]
    );
}

#[test]
fn esc_clears_selection_first_and_no_match_enter_does_not_close() {
    let path_a = "/lx-esc-a";
    let path_b = "/lx-esc-b";
    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![seeded_record("a1", path_a, "one", TodoStatus::Todo, 0)],
    );

    // 打开前处于编辑态：必须先提交编辑。
    assert!(begin_todo_edit(&mut state, TodoEditTarget::Current(0)));
    state
        .todo
        .edit_input_mut()
        .expect("editing")
        .insert_str("-edited");
    state.effects.clear();

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    assert!(!state.todo.is_editing());
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. }))
    );

    // 独立条目按 Tab 不切换模式
    assert!(!toggle_move_todo_mode(&mut state));

    // 输入过滤无匹配时 Enter 不关闭弹窗、不派发移动
    state.effects.clear();
    apply_move_todo_key(&mut state, OverlayKey::Char('z'));
    apply_move_todo_key(&mut state, OverlayKey::Char('z'));
    apply_move_todo_key(&mut state, OverlayKey::Enter);
    assert!(matches!(state.overlay, Some(Overlay::MoveTodo(_))));
    assert!(state.effects.is_empty());

    // 选中搜索词时第一次 Esc 清选区、第二次 Esc 关闭
    if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() {
        dialog.query.select_all();
    }
    apply_move_todo_key(&mut state, OverlayKey::Esc);
    assert!(matches!(
        state.overlay,
        Some(Overlay::MoveTodo(ref d)) if !d.query.has_selection()
    ));
    apply_move_todo_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
}

#[test]
fn scrolled_row_click_preserves_viewport_and_double_click_confirms_target() {
    use std::time::{Duration, Instant};

    let path_a = "/lx-dbl-a";
    let mut state = AppState::demo();
    state.workspaces[0].name = "ws-a".into();
    state.workspaces[0].cwd = Some(PathBuf::from(path_a));
    for i in 0..6 {
        state.workspaces.push(Workspace::single_terminal(
            format!("target-{i}"),
            Some(PathBuf::from(format!("/lx-dbl-{i}"))),
        ));
    }
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![seeded_record("a1", path_a, "task", TodoStatus::Todo, 0)],
    );

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    assert!(scroll_move_todo(&mut state, 2, 0, 3));

    // 第一次点击第 4 行：选中第 4 行但保留 viewport=Some(2)。
    let t0 = Instant::now();
    assert!(!move_todo_double_click(&mut state, 4, t0));
    assert!(set_move_todo_selection(&mut state, 4));
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
        panic!("MoveTodo stays open");
    };
    assert_eq!(dialog.selected, 4);
    assert_eq!(dialog.viewport, Some(2));
    let expected_scope = dialog.selected_target().expect("target").scope.clone();

    // 窗口内第二次点击同一行：判定双击成立并确认移入第 4 行目标。
    assert!(move_todo_double_click(
        &mut state,
        4,
        t0 + Duration::from_millis(100)
    ));
    assert!(!set_move_todo_selection(&mut state, 4));
    assert!(confirm_move_todo(&mut state));
    assert!(state.overlay.is_none());
    assert_eq!(state.todo.scope_of_id("a1"), Some(expected_scope));
}

#[test]
fn apply_git_refresh_refreshes_open_move_todo_targets() {
    use crate::app::update::{GitRefresh, ResolvedWorkspaceGit, apply_git_refresh};

    let path_a = "/lx-git-src";
    let repo_root = PathBuf::from("/lx-git-repo");
    let wt_path = PathBuf::from("/lx-git-repo/.worktrees/feat");

    let mut state = two_workspace_state(path_a, &wt_path.to_string_lossy());
    state.workspace_history.loaded = true;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![seeded_record("a1", path_a, "task", TodoStatus::Todo, 0)],
    );

    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    apply_move_todo_key(&mut state, OverlayKey::Char('l'));
    apply_move_todo_key(&mut state, OverlayKey::Char('x'));

    // git 元数据异步回流：将未解析 worktree 识别为 repo_root 的 linked checkout 并补开主工作区。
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

    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
        panic!("MoveTodo stays open");
    };
    assert_eq!(dialog.query.text(), "lx");
    assert!(
        dialog
            .targets
            .iter()
            .any(|t| t.scope == TodoScope::Workspace(repo_root.clone())),
        "刷新后目标列表应包含归一化后的 repo_root"
    );
    assert!(
        !dialog
            .targets
            .iter()
            .any(|t| t.scope == TodoScope::Workspace(wt_path.clone())),
        "未解析前的 worktree 路径应被 repo_root 替换"
    );
}

#[test]
fn open_and_history_refresh_populate_and_update_source_label() {
    let path_a = "/lx-src-a";
    let path_b = "/lx-src-b";
    let path_closed = PathBuf::from("/lx-src-closed-dir");

    let mut state = two_workspace_state(path_a, path_b);
    state.workspace_history.loaded = false;
    assert!(select_right_tab(&mut state, RightTab::Todo));
    apply_todo_list(
        &mut state,
        vec![
            seeded_record("a1", path_a, "ws task", TodoStatus::Todo, 0),
            seeded_record("b1", path_b, "manual ws task", TodoStatus::Todo, 0),
            seeded_record(
                "g1",
                GLOBAL_WORKSPACE_KEY,
                "global task",
                TodoStatus::Todo,
                0,
            ),
            seeded_record(
                "c1",
                &path_closed.to_string_lossy(),
                "closed task",
                TodoStatus::Todo,
                0,
            ),
        ],
    );

    // 1. 打开已打开工作区条目：默认取项目名，手动改名工作区取自定义名。
    assert!(open_move_todo_dialog(&mut state, "a1".to_string()));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::MoveTodo(d)) if d.source_label == "lx-src-a"
    ));
    assert!(open_move_todo_dialog(&mut state, "b1".to_string()));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::MoveTodo(d)) if d.source_label == "ws-b"
    ));

    // 2. 打开 Global 条目：`source_label` 为 `Global`。
    assert!(open_move_todo_dialog(&mut state, "g1".to_string()));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::MoveTodo(d)) if d.source_label == "Global"
    ));

    // 3. 打开历史未打开工作区条目：历史未回流前先回落目录基名，历史回流后同步为自定义名称。
    assert!(open_move_todo_dialog(&mut state, "c1".to_string()));
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::MoveTodo(d)) if d.source_label == "lx-src-closed-dir"
    ));

    apply_workspace_history(
        &mut state,
        vec![WorkspaceHistoryEntry {
            name: "My Archived Repo".into(),
            path: path_closed,
            exists: true,
            name_is_manual: true,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        }],
    );
    assert!(matches!(
        state.overlay.as_ref(),
        Some(Overlay::MoveTodo(d)) if d.source_label == "My Archived Repo"
    ));
}
