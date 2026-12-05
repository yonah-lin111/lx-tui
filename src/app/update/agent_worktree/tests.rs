use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::app::state::{AppState, Workspace, WorkspaceGit};
use crate::app::update::worktree::{GitRefresh, ResolvedWorkspaceGit, apply_git_refresh};
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};
use crate::git::WorktreeEntry;

fn wt(path: &str, branch: Option<&str>, is_bare: bool) -> WorktreeEntry {
    WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.map(str::to_string),
        is_bare,
    }
}

fn setup_git_state(repo_root: &str) -> (AppState, PaneId) {
    let mut state = AppState::demo();
    state.workspaces[0] =
        Workspace::single_terminal("repo".to_string(), Some(PathBuf::from(repo_root)));
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from(repo_root),
        checkout_path: PathBuf::from(repo_root),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    let pane = state.workspaces[0].tabs[0].root_pane().expect("pane");
    (state, pane)
}

#[test]
fn match_linked_worktree_matches_nested_subpath_and_excludes_main_and_bare() {
    let entries = vec![
        wt("/repo", Some("main"), false),
        wt("/repo/bare.git", Some("bare"), true),
        wt("/repo/.worktrees/feat-a", Some("worktree/feat-a"), false),
        wt("/repo/.worktrees/feat-a/nested", Some("nested"), false),
    ];
    assert!(match_linked_worktree(Path::new("/repo/src"), Path::new("/repo"), &entries).is_none());
    assert!(
        match_linked_worktree(Path::new("/repo/bare.git"), Path::new("/repo"), &entries).is_none()
    );
    let hit = match_linked_worktree(
        Path::new("/repo/.worktrees/feat-a/src/lib.rs"),
        Path::new("/repo"),
        &entries,
    )
    .expect("matched feat-a");
    assert_eq!(hit.path, PathBuf::from("/repo/.worktrees/feat-a"));
    assert_eq!(hit.branch.as_deref(), Some("worktree/feat-a"));

    let nested = match_linked_worktree(
        Path::new("/repo/.worktrees/feat-a/nested/file"),
        Path::new("/repo"),
        &entries,
    )
    .expect("matched deepest prefix");
    assert_eq!(nested.path, PathBuf::from("/repo/.worktrees/feat-a/nested"));
}

#[test]
fn cwd_signal_auto_binds_and_respects_manual_override() {
    let (mut state, pane) = setup_git_state("/repo");
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/auth", Some("worktree/feat/auth"), false),
            wt("/repo/.worktrees/ui", Some("feat/ui"), false),
        ],
    );
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
    }

    assert!(apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::Claude,
        Path::new("/repo/.worktrees/auth/src")
    ));
    let bound = state
        .pane_anywhere(pane)
        .and_then(|p| p.bound_worktree(AgentKind::Claude))
        .expect("bound");
    assert_eq!(bound.display_name(), "feat/auth");
    assert!(!bound.manual);

    // 手动绑定后不被自动 cwd 信号覆盖。
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/ui"),
                branch: Some("feat/ui".to_string()),
                manual: true,
            }),
        );
    }
    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::Claude,
        Path::new("/repo/.worktrees/auth")
    ));
    assert_eq!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.agent_display_worktree(AgentKind::Claude))
            .as_deref(),
        Some("feat/ui")
    );
}

#[test]
fn git_refresh_attributes_new_worktree_to_sole_working_agent_only_and_clears_removed() {
    let (mut state, pane_a) = setup_git_state("/repo");
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![wt("/repo", Some("main"), false)],
    );
    if let Some(p) = state.pane_mut_anywhere(pane_a) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Working,
            title: None,
        });
    }

    let checkout = state.workspaces[0].git.clone();
    // 只有 1 个 Working Agent：新增 worktree 自动归属。
    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: checkout.clone(),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main"), false),
                wt("/repo/.worktrees/fix-1", Some("fix/one"), false),
            ],
        }),
    );
    assert_eq!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.agent_display_worktree(AgentKind::OpenCode))
            .as_deref(),
        Some("fix/one")
    );

    // worktree 分支改名时热更新；从仓库删除后自动解绑。
    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: checkout.clone(),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main"), false),
                wt("/repo/.worktrees/fix-1", Some("fix/renamed"), false),
            ],
        }),
    );
    assert_eq!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.agent_display_worktree(AgentKind::OpenCode))
            .as_deref(),
        Some("fix/renamed")
    );

    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout,
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![wt("/repo", Some("main"), false)],
        }),
    );
    assert!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.bound_worktree(AgentKind::OpenCode))
            .is_none()
    );
}

#[test]
fn git_refresh_refuses_to_guess_when_multiple_agents_are_working() {
    let (mut state, pane_a) = setup_git_state("/repo");
    let pane_b = state.workspaces[0].tabs[0]
        .split_pane(pane_a, crate::app::state::Direction::Horizontal)
        .expect("split");
    for (p_id, kind) in [(pane_a, AgentKind::Claude), (pane_b, AgentKind::Codex)] {
        if let Some(p) = state.pane_mut_anywhere(p_id) {
            p.agent = Some(PaneAgentSnapshot {
                kind,
                state: AgentState::Working,
                title: None,
            });
        }
        state.agent_last_working_at.insert(p_id, Instant::now());
    }
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![wt("/repo", Some("main"), false)],
    );

    let checkout = state.workspaces[0].git.clone();
    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout,
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main"), false),
                wt("/repo/.worktrees/ambig", Some("feat/ambig"), false),
            ],
        }),
    );

    assert!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.bound_worktree(AgentKind::Claude))
            .is_none()
    );
    assert!(
        state
            .pane_anywhere(pane_b)
            .and_then(|p| p.bound_worktree(AgentKind::Codex))
            .is_none()
    );
    let _ = Duration::from_secs(1);
}

#[test]
fn agent_menu_offers_bind_unbind_open_worktree_and_modal_commits_manual_binding() {
    use crate::app::actions::OverlayKey;
    use crate::app::overlay::{MenuCommand, Overlay};
    use crate::app::update::menu::{activate_menu, open_agent_menu};

    let (mut state, pane) = setup_git_state("/repo");
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/alpha", Some("feat/alpha"), false),
            wt("/repo/.worktrees/beta", Some("fix/beta"), false),
        ],
    );
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
    }

    // 未绑定时：只出现 Bind worktree，不出现 Unbind worktree。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
    assert!(menu.commands.contains(&MenuCommand::BindAgentWorktree));
    assert!(!menu.commands.contains(&MenuCommand::UnbindAgentWorktree));

    // 点击 Bind worktree 打开弹窗并过滤选中 beta。
    let bind_idx = menu
        .commands
        .iter()
        .position(|c| *c == MenuCommand::BindAgentWorktree)
        .expect("bind idx");
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = bind_idx;
    }
    activate_menu(&mut state);
    assert!(matches!(state.overlay, Some(Overlay::BindWorktree(_))));

    apply_bind_worktree_key(&mut state, OverlayKey::Char('b'));
    apply_bind_worktree_key(&mut state, OverlayKey::Char('e'));
    apply_bind_worktree_key(&mut state, OverlayKey::Char('t'));
    apply_bind_worktree_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    let bound = state
        .pane_anywhere(pane)
        .and_then(|p| p.bound_worktree(AgentKind::Claude))
        .expect("manually bound");
    assert_eq!(bound.display_name(), "fix/beta");
    assert!(bound.manual);
    let toast = state.toast.as_ref().expect("global toast");
    assert_eq!(toast.message, crate::ui::text::TOAST_WORKTREE_BOUND);
    assert!(toast.anchor.is_none());

    // 已绑定后：右键菜单互斥展示 Unbind worktree（二次确认），不再展示 Bind worktree。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
    assert!(!menu.commands.contains(&MenuCommand::BindAgentWorktree));
    assert!(menu.commands.contains(&MenuCommand::UnbindAgentWorktree));
    assert!(MenuCommand::UnbindAgentWorktree.requires_confirm());

    // 测试 Unbind worktree（二次确认）。
    let unbind_idx = menu
        .commands
        .iter()
        .position(|c| *c == MenuCommand::UnbindAgentWorktree)
        .expect("unbind idx");
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = unbind_idx;
    }
    activate_menu(&mut state);
    // 第一次只进入确认态。
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if m.confirming
    ));
    // 第二次真正解绑。
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.bound_worktree(AgentKind::Claude))
            .is_none()
    );
}

#[test]
fn p1_1_retained_metadata_and_symmetric_exit_cleanup_cover_worktree() {
    use crate::app::overlay::{AgentTitleDialog, Overlay, TextInput};
    use crate::app::prompt::{PromptItem, PromptPage, PromptPageId, PromptTree};
    use crate::app::state::{AgentPromptRef, AgentSessionBinding, AgentTitleOverride};
    use crate::app::update::agent_title::{
        commit_agent_title, remove_agent_title, unbind_other_agents_for_prompt,
    };
    use crate::app::update::bind_session::unbind_agent_session;
    use crate::app::update::pane::update_pane_agent;
    use crate::db::Database;
    use crate::db::service::Persistence;

    // 1. 仅绑定 worktree 的已退出 Agent 必须保留在侧栏；解绑 worktree 后才清空退出保留态。
    let (mut state, pane) = setup_git_state("/repo");
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        p.terminal_agent_command = Some("claude".into());
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/wt-only"),
                branch: Some("feat/wt-only".into()),
                manual: true,
            }),
        );
    }
    assert!(update_pane_agent(&mut state, pane, None));
    let p_ref = state.pane_anywhere(pane).expect("pane");
    assert!(p_ref.terminal_agent_exited);
    assert!(p_ref.has_retained_agent_metadata(Some(AgentKind::Claude)));
    assert!(!p_ref.has_retained_agent_metadata(Some(AgentKind::Codex)));
    assert!(p_ref.has_retained_agent_metadata(None));
    assert_eq!(
        p_ref.retained_terminal_agent(),
        Some((AgentKind::Claude, AgentState::Idle))
    );
    assert_eq!(state.agent_entries().len(), 1);

    // 含已退出保留 worktree 的工作区在 restore_workspace_layout_for_path 中不算空白窗格。
    let db = Database::open_in_memory().expect("db");
    let mut persistence = Persistence::with_database(db);
    assert!(!persistence.restore_workspace_layout_for_path(&mut state, Path::new("/repo")));

    assert!(unbind_agent_worktree(
        &mut state,
        0,
        0,
        pane,
        AgentKind::Claude
    ));
    let p_ref = state.pane_anywhere(pane).expect("pane");
    assert!(!p_ref.terminal_agent_exited);
    assert!(p_ref.terminal_agent_command.is_none());
    assert!(p_ref.retained_terminal_agent().is_none());

    // 2. 删除无效 worktree（无标题/会话）时同步复位退出保留态。
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        p.terminal_agent_command = Some("claude".into());
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/gone"),
                branch: Some("feat/gone".into()),
                manual: true,
            }),
        );
        p.agent = None;
        p.terminal_agent_exited = true;
    }
    assert!(sync_agent_worktrees_on_git_refresh(
        &mut state,
        Path::new("/repo"),
        &[
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/gone", Some("feat/gone"), false),
        ],
        &[wt("/repo", Some("main"), false)],
    ));
    let p_ref = state.pane_anywhere(pane).expect("pane");
    assert!(!p_ref.terminal_agent_exited);
    assert!(p_ref.terminal_agent_command.is_none());

    // 3. 移除标题、空标题提交、1:1 抢占解绑、解绑会话时若仍有 worktree 绑定，绝不提前清除保留态。
    let page = PromptPage::saved_at(9, "Task", "body", 100);
    let item = PromptItem {
        id: 7,
        folder_id: None,
        name: "Prompt".into(),
        active_page: page.id,
        pages: vec![page],
    };
    state.workspaces[0].prompt_panel.tree = PromptTree::new();
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![item]);
    let prompt_ref = AgentPromptRef {
        item_id: 7,
        page_id: PromptPageId::Saved(9),
    };
    {
        let p = state.pane_mut_anywhere(pane).expect("pane");
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Idle,
            title: None,
        });
        p.terminal_agent_command = Some("codex".into());
        p.set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride {
                text: "Task".into(),
                prompt: Some(prompt_ref),
            }),
        );
        p.set_agent_session(
            AgentKind::Codex,
            Some(AgentSessionBinding {
                session_id: "ses_codex".into(),
                title: Some("Codex ses".into()),
                manual: true,
            }),
        );
        p.set_agent_worktree(
            AgentKind::Codex,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/keep"),
                branch: Some("feat/keep".into()),
                manual: true,
            }),
        );
        p.agent = None;
        p.terminal_agent_exited = true;
    }
    remove_agent_title(&mut state, 0, 0, pane, AgentKind::Codex);
    assert!(state.pane_anywhere(pane).unwrap().terminal_agent_exited);

    // 仅剩 session + worktree，解绑 session 仍因 worktree 保留；再解绑 worktree 才清除。
    unbind_agent_session(&mut state, 0, 0, pane, AgentKind::Codex);
    let p_ref = state.pane_anywhere(pane).unwrap();
    assert!(p_ref.terminal_agent_exited);
    assert_eq!(p_ref.terminal_agent_command.as_deref(), Some("codex"));

    // 仅剩 worktree 时通过空标题提交也不能清除退出保留态。
    state.overlay = Some(Overlay::AgentTitle(AgentTitleDialog::new(
        0,
        0,
        pane,
        AgentKind::Codex,
        TextInput::new(String::new()),
        None,
        Vec::new(),
    )));
    commit_agent_title(&mut state);
    assert!(state.pane_anywhere(pane).unwrap().terminal_agent_exited);

    // 1:1 抢占解绑（unbind_other_agents_for_prompt）同样保留仍有 worktree 的已退出 Agent。
    state
        .pane_mut_anywhere(pane)
        .unwrap()
        .set_agent_title_override(
            AgentKind::Codex,
            Some(AgentTitleOverride {
                text: "Task".into(),
                prompt: Some(prompt_ref),
            }),
        );
    assert!(unbind_other_agents_for_prompt(
        &mut state, 0, prompt_ref, None
    ));
    assert!(state.pane_anywhere(pane).unwrap().terminal_agent_exited);

    assert!(unbind_agent_worktree(
        &mut state,
        0,
        0,
        pane,
        AgentKind::Codex
    ));
    let p_ref = state.pane_anywhere(pane).unwrap();
    assert!(!p_ref.terminal_agent_exited);
    assert!(p_ref.terminal_agent_command.is_none());
}

#[test]
fn p1_2_bind_worktree_scroll_drag_is_cleared_by_quit_selection_and_compact() {
    use crate::app::update::{request_quit, stop_active_selection_drags, sync_compact_layout};
    use crate::config::Config;

    let mut state = AppState::demo();
    state.bind_worktree_scroll_drag = Some(2);
    request_quit(&mut state);
    assert_eq!(state.bind_worktree_scroll_drag, None);

    state.bind_worktree_scroll_drag = Some(1);
    stop_active_selection_drags(&mut state);
    assert_eq!(state.bind_worktree_scroll_drag, None);

    state.bind_worktree_scroll_drag = Some(3);
    sync_compact_layout(&mut state, 80, &Config::default());
    assert_eq!(state.bind_worktree_scroll_drag, None);
}

#[test]
fn p1_3_rule_b_counts_linked_worktree_and_already_bound_workers_as_ambiguity() {
    // 场景 1：主工作区 1 个未绑定 Working Agent + 同仓库 linked worktree 工作区 1 个 Working Agent -> 不得自动归属！
    let (mut state, main_pane) = setup_git_state("/repo");
    if let Some(p) = state.pane_mut_anywhere(main_pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
    }
    let mut linked_ws = Workspace::single_terminal(
        "feat-existing".into(),
        Some(PathBuf::from("/repo/.worktrees/existing")),
    );
    linked_ws.git = Some(crate::app::state::WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo/.worktrees/existing"),
        is_linked: true,
        branch: Some("feat/existing".into()),
        main_branch: Some("main".into()),
    });
    let linked_pane = linked_ws.tabs[0].root_pane().expect("linked pane");
    if let Some(p) = linked_ws.tabs[0].pane_mut(linked_pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
    }
    state.workspaces.push(linked_ws);
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/existing", Some("feat/existing"), false),
        ],
    );

    let main_checkout = state.workspaces[0].git.clone();
    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: main_checkout.clone(),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main"), false),
                wt("/repo/.worktrees/existing", Some("feat/existing"), false),
                wt("/repo/.worktrees/new-wt", Some("feat/new"), false),
            ],
        }),
    );
    assert!(
        state
            .pane_anywhere(main_pane)
            .and_then(|p| p.bound_worktree(AgentKind::Claude))
            .is_none(),
        "linked worktree 中的 Working Agent 也构成并发歧义，不得错绑主工作区 Agent"
    );

    // 场景 2：主工作区 1 个已绑定 Working Agent + 主工作区 1 个未绑定 Working Agent -> 不得自动归属！
    let (mut state2, pane_a) = setup_git_state("/repo");
    let pane_b = state2.workspaces[0].tabs[0]
        .split_pane(pane_a, crate::app::state::Direction::Horizontal)
        .expect("split");
    if let Some(p) = state2.pane_mut_anywhere(pane_a) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Working,
            title: None,
        });
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: PathBuf::from("/repo/.worktrees/existing"),
                branch: Some("feat/existing".into()),
                manual: false,
            }),
        );
    }
    if let Some(p) = state2.pane_mut_anywhere(pane_b) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Working,
            title: None,
        });
    }
    state2.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/existing", Some("feat/existing"), false),
        ],
    );
    apply_git_refresh(
        &mut state2,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: main_checkout,
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main"), false),
                wt("/repo/.worktrees/existing", Some("feat/existing"), false),
                wt("/repo/.worktrees/new-wt-2", Some("feat/new-2"), false),
            ],
        }),
    );
    assert!(
        state2
            .pane_anywhere(pane_b)
            .and_then(|p| p.bound_worktree(AgentKind::OpenCode))
            .is_none(),
        "同仓库已有绑定的 Working Agent 仍应计入活跃人数歧义守卫"
    );
}

#[test]
fn p1_4_and_p2_3_rule_a_priority_and_per_workspace_dirty_flag() {
    let (mut state, pane_a) = setup_git_state("/repo");
    // 同仓库未改动兄弟工作区：不能因 ws 0 变动被误标 layout_dirty。
    let mut sibling = Workspace::single_terminal(
        "sibling".into(),
        Some(PathBuf::from("/repo/.worktrees/sibling")),
    );
    sibling.git = Some(crate::app::state::WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo/.worktrees/sibling"),
        is_linked: true,
        branch: Some("feat/sibling".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces.push(sibling);
    state.workspaces[0].layout_dirty = false;
    state.workspaces[1].layout_dirty = false;

    let entries = vec![
        wt("/repo", Some("main"), false),
        wt("/repo/.worktrees/fg", Some("feat/fg"), false),
        wt("/repo/.worktrees/ses", Some("feat/ses"), false),
        wt("/repo/.worktrees/shell", Some("feat/shell"), false),
        wt("/repo/.worktrees/sibling", Some("feat/sibling"), false),
    ];
    state
        .repo_worktrees
        .insert(PathBuf::from("/repo"), entries.clone());

    if let Some(p) = state.pane_mut_anywhere(pane_a) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        p.terminal_agent_cwd = Some(PathBuf::from("/repo/.worktrees/fg"));
        p.terminal_session_cwd = Some(PathBuf::from("/repo/.worktrees/ses"));
        p.cwd = Some(PathBuf::from("/repo/.worktrees/shell"));
    }

    // 即便静态会话同步回投过时的 ses 信号，前台 terminal_agent_cwd 仍优先并拒绝覆写。
    assert!(apply_agent_cwd_signal(
        &mut state,
        pane_a,
        AgentKind::Claude,
        Path::new("/repo/.worktrees/ses")
    ));
    assert_eq!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.agent_display_worktree(AgentKind::Claude))
            .as_deref(),
        Some("feat/fg")
    );
    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane_a,
        AgentKind::Claude,
        Path::new("/repo/.worktrees/ses")
    ));

    // 清掉前台 cwd 后，静态 terminal_session_cwd 优先于外层 shell cwd（pane.cwd）。
    if let Some(p) = state.pane_mut_anywhere(pane_a) {
        p.terminal_agent_cwd = None;
    }
    state.workspaces[0].layout_dirty = false;
    state.workspaces[1].layout_dirty = false;
    assert!(sync_agent_worktrees_on_git_refresh(
        &mut state,
        Path::new("/repo"),
        &entries,
        &entries
    ));
    assert_eq!(
        state
            .pane_anywhere(pane_a)
            .and_then(|p| p.agent_display_worktree(AgentKind::Claude))
            .as_deref(),
        Some("feat/ses")
    );
    assert!(state.workspaces[0].layout_dirty);
    assert!(
        !state.workspaces[1].layout_dirty,
        "未变动的同仓库工作区不得被误标 layout_dirty"
    );
}

#[test]
fn p2_4_remaps_pending_indices_across_insert_drag_reorder_and_clears_pane_state() {
    use crate::app::prompt::{PromptEditing, PromptPageId};
    use crate::app::selection::Selection;
    use crate::app::state::{PendingPromptTitle, PendingTodoPromptOpen, WorkspaceHistoryEntry};
    use crate::app::update::workspace::close_pane;
    use crate::app::update::workspace_history::sync_active_order_to_history;
    use crate::app::update::workspace_list::{begin_workspace_drag, drag_workspace_to};
    use crate::app::update::worktree::{ensure_main_workspace, open_worktree_checkout};
    use crate::tiling::BoundaryHit;
    use ratatui::layout::Direction;

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/other"));
    let mut linked = Workspace::single_terminal("feat".into(), Some(PathBuf::from("/repo/.wt/a")));
    linked.git = Some(crate::app::state::WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo/.wt/a"),
        is_linked: true,
        branch: Some("feat/a".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces.push(linked);
    state.pending_todo_prompt_open = Some(PendingTodoPromptOpen {
        workspace: 1,
        prompt_id: 11,
        page_id: 22,
    });
    state.pending_prompt_titles.insert(
        1,
        PendingPromptTitle {
            request_id: 1,
            workspace_cwd: Some(PathBuf::from("/repo/.wt/a")),
            workspace_index: 1,
            editing: PromptEditing::Item(11),
            page_id: PromptPageId::Saved(22),
            block_start_line: 0,
            original_title: None,
        },
    );

    // 1. ensure_main_workspace 在 index 1 前插入主工作区 -> 原 1 平移到 2。
    assert_eq!(ensure_main_workspace(&mut state, 1), Some(1));
    assert_eq!(
        state.pending_todo_prompt_open.as_ref().map(|p| p.workspace),
        Some(2)
    );
    assert_eq!(
        state
            .pending_prompt_titles
            .get(&1)
            .map(|p| p.workspace_index),
        Some(2)
    );

    // 2. open_worktree_checkout 插入在索引 3，随后拖拽移动与历史顺序重排都保持索引同步。
    let base = std::env::temp_dir().join(format!("lx-tui-p2-4-{}", std::process::id()));
    let wt_b = base.join("wt-b");
    let _ = std::fs::create_dir_all(&wt_b);
    open_worktree_checkout(
        &mut state,
        wt_b,
        Some("feat/b".into()),
        true,
        PathBuf::from("/repo"),
        Some("main".into()),
    );
    // workspace 2 仍为 /repo/.wt/a，workspace 3 是新插入的 wt-b。
    assert_eq!(
        state.pending_todo_prompt_open.as_ref().map(|p| p.workspace),
        Some(2)
    );

    // 把 /other (index 0) 拖到末尾（跳过 /repo 组）。
    begin_workspace_drag(&mut state, 0);
    assert!(drag_workspace_to(&mut state, 3));
    let linked_idx = state
        .workspaces
        .iter()
        .position(|w| w.cwd.as_deref() == Some(Path::new("/repo/.wt/a")))
        .expect("linked ws");
    assert_eq!(
        state.pending_todo_prompt_open.as_ref().map(|p| p.workspace),
        Some(linked_idx)
    );
    assert_eq!(
        state
            .pending_prompt_titles
            .get(&1)
            .map(|p| p.workspace_index),
        Some(linked_idx)
    );

    // 历史顺序重排：把 /other 放到最前面。
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "other".into(),
            path: PathBuf::from("/other"),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "a".into(),
            path: PathBuf::from("/repo/.wt/a"),
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
    ];
    assert!(sync_active_order_to_history(&mut state));
    let linked_after = state
        .workspaces
        .iter()
        .position(|w| w.cwd.as_deref() == Some(Path::new("/repo/.wt/a")))
        .expect("linked ws");
    assert_eq!(
        state.pending_todo_prompt_open.as_ref().map(|p| p.workspace),
        Some(linked_after)
    );
    assert_eq!(
        state
            .pending_prompt_titles
            .get(&1)
            .map(|p| p.workspace_index),
        Some(linked_after)
    );

    // 3. close_pane 清理命中该 pane 的 resizing_pane / pane_hover / selection / selection_click。
    let pane_a = state.workspaces[0].tabs[0].root_pane().expect("p_a");
    let pane_b = state.workspaces[0].tabs[0]
        .split_pane(pane_a, Direction::Horizontal)
        .expect("split");
    state.resizing_pane = Some(BoundaryHit {
        first: pane_a,
        second: pane_b,
        direction: Direction::Horizontal,
    });
    state.pane_hover = Some(BoundaryHit {
        first: pane_a,
        second: pane_b,
        direction: Direction::Horizontal,
    });
    state.selection = Some(Selection::begin(pane_b, 0, 1));
    state.selection_click = Some((Instant::now(), 1, 1, 2));
    close_pane(&mut state, 0, 0, pane_b);
    assert!(state.resizing_pane.is_none());
    assert!(state.pane_hover.is_none());
    assert!(state.selection.is_none());
    assert!(state.selection_click.is_none());
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn p3_1_and_p3_2_dialog_scroll_external_path_refresh_sync_and_open_without_ws_git() {
    use crate::app::overlay::BindWorktreeDialog;

    // 1. scroll_viewport 在顶部且 viewport == None 时向上滚动不写 Some(0) 且返回 false。
    let entries = (0..10)
        .map(|i| {
            wt(
                &format!("/repo/.worktrees/wt-{i}"),
                Some(&format!("b-{i}")),
                false,
            )
        })
        .collect::<Vec<_>>();
    let dialog_entries = build_worktree_dialog_entries(Path::new("/repo"), &entries);
    let mut dialog = BindWorktreeDialog::new(
        0,
        0,
        PaneId::alloc(),
        AgentKind::Claude,
        None,
        dialog_entries,
    );
    assert!(!dialog.scroll_viewport(-2, 0, 7));
    assert_eq!(dialog.viewport, None);
    assert!(dialog.scroll_viewport(2, 0, 7));
    assert_eq!(dialog.viewport, Some(2));

    // 2. 仓库外兄弟同名 worktree 保留区分路径（home 下用 ~/ 缩写）。
    let ext_entries = vec![
        wt("/repo", Some("main"), false),
        wt("/tmp/team-a/feat", Some("feat"), false),
        wt("/tmp/team-b/feat", Some("feat"), false),
    ];
    let built = build_worktree_dialog_entries(Path::new("/repo"), &ext_entries);
    assert_eq!(built.len(), 2);
    assert_ne!(built[0].relative_path, built[1].relative_path);
    assert!(built[0].relative_path.contains("team-a/feat"));
    assert!(built[1].relative_path.contains("team-b/feat"));
    if let Some(home) = crate::app::state::home_dir() {
        let home_ext = vec![wt(
            &home.join("worktrees/shared-name").to_string_lossy(),
            Some("feat"),
            false,
        )];
        let home_built = build_worktree_dialog_entries(Path::new("/repo"), &home_ext);
        assert_eq!(home_built[0].relative_path, "~/worktrees/shared-name");
    }

    // 3. refresh_bind_worktree_dialog 同步 current_path 并钳制 viewport。
    let (mut state, pane) = setup_git_state("/repo");
    state
        .repo_worktrees
        .insert(PathBuf::from("/repo"), entries.clone());
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        p.set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: canon_path(Path::new("/repo/.worktrees/wt-1")),
                branch: Some("b-1".into()),
                manual: false,
            }),
        );
    }
    open_bind_worktree_dialog(&mut state, 0, 0, pane, AgentKind::Claude);
    if let Some(crate::app::overlay::Overlay::BindWorktree(d)) = state.overlay.as_mut() {
        d.viewport = Some(8);
    }
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.terminal_agent_worktree = None;
    }
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main"), false),
            wt("/repo/.worktrees/wt-0", Some("b-0"), false),
            wt("/repo/.worktrees/wt-1", Some("b-1"), false),
        ],
    );
    refresh_bind_worktree_dialog(&mut state, Path::new("/repo"));
    if let Some(crate::app::overlay::Overlay::BindWorktree(d)) = state.overlay.as_ref() {
        assert_eq!(d.current_path, None);
        assert_eq!(d.viewport, Some(1));
    } else {
        panic!("expected BindWorktree overlay");
    }
}

#[test]
fn apply_agent_cwd_signal_requests_git_refresh_when_new_worktree_not_yet_cached() {
    let (mut state, pane) = setup_git_state("/repo");
    // 缓存里尚未刷新出新建的 `.worktrees/feat-fresh`。
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![wt("/repo", Some("dev"), false)],
    );
    state.git_requests.clear();
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Working,
            title: None,
        });
        p.terminal_session_cwd = Some(PathBuf::from("/repo/.worktrees/feat-fresh"));
    }

    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::OpenCode,
        Path::new("/repo/.worktrees/feat-fresh"),
    ));
    assert!(
        state.git_requests.contains(&PathBuf::from("/repo")),
        "unmatched external cwd signal must trigger git refresh so newly created worktree binds promptly"
    );

    // 刷新落库后，规则 A 立即借助已写入的 terminal_session_cwd 完成绑定。
    sync_agent_worktrees_on_git_refresh(
        &mut state,
        Path::new("/repo"),
        &[wt("/repo", Some("dev"), false)],
        &[
            wt("/repo", Some("dev"), false),
            wt("/repo/.worktrees/feat-fresh", Some("feat/fresh"), false),
        ],
    );
    let bound = state
        .pane_anywhere(pane)
        .and_then(|p| p.bound_worktree(AgentKind::OpenCode))
        .expect("bound after git refresh");
    assert_eq!(bound.branch.as_deref(), Some("feat/fresh"));
    assert!(!bound.manual);
}

#[test]
fn review_p1_p2_deleted_worktree_not_rebound_and_cwd_signal_guards_and_session_switch_cleanup() {
    let base = std::env::temp_dir().join(format!("lx-wt-review-guards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let repo = base.join("repo");
    let plain_src = repo.join("src");
    let nested_wt = repo.join(".worktrees/nested-new");
    let gone_wt = repo.join(".worktrees/gone");
    std::fs::create_dir_all(&plain_src).expect("plain_src");
    std::fs::create_dir_all(&nested_wt).expect("nested_wt");
    std::fs::create_dir_all(&gone_wt).expect("gone_wt");
    std::fs::write(
        nested_wt.join(".git"),
        "gitdir: ../../.git/worktrees/nested-new\n",
    )
    .expect("nested .git");
    let repo_c = canon_path(&repo);
    let gone_c = canon_path(&gone_wt);

    // 1. P1-19: 磁盘已删 worktree 在 git refresh 步骤 1 清理后，步骤 2/3 不得同帧重绑。
    let (mut state, pane) = setup_git_state(repo_c.to_str().expect("utf8"));
    let entries = vec![
        wt(repo_c.to_str().expect("utf8"), Some("dev"), false),
        wt(gone_c.to_str().expect("utf8"), Some("feat/gone"), false),
    ];
    state.repo_worktrees.insert(repo_c.clone(), entries.clone());
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::OpenCode,
            state: AgentState::Working,
            title: None,
        });
        p.terminal_session_cwd = Some(gone_c.clone());
        p.set_agent_worktree(
            AgentKind::OpenCode,
            Some(AgentWorktreeBinding {
                path: gone_c.clone(),
                branch: Some("feat/gone".into()),
                manual: false,
            }),
        );
    }
    std::fs::remove_dir_all(&gone_wt).expect("remove gone_wt");
    assert!(sync_agent_worktrees_on_git_refresh(
        &mut state, &repo_c, &entries, &entries,
    ));
    assert!(
        state
            .pane_anywhere(pane)
            .and_then(|p| p.bound_worktree(AgentKind::OpenCode))
            .is_none(),
        "prunable deleted worktree must not be re-bound in the same refresh pass"
    );

    // 2. P2-9: 普通子目录 `/repo/src` 与错误 Agent 种类不触发 git refresh；嵌套 `.git` worktree 触发。
    state.git_requests.clear();
    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::Codex,
        &nested_wt,
    ));
    assert!(
        state.git_requests.is_empty(),
        "mismatched agent kind must not trigger git refresh"
    );
    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::OpenCode,
        &plain_src,
    ));
    assert!(
        state.git_requests.is_empty(),
        "plain subdir inside checkout must not spam git refresh"
    );
    assert!(!apply_agent_cwd_signal(
        &mut state,
        pane,
        AgentKind::OpenCode,
        &nested_wt,
    ));
    assert!(
        state.git_requests.contains(&repo_c),
        "nested worktree with .git boundary must trigger git refresh"
    );

    // 3. P1-17: 首次 `None -> Some` 保留规则 B 自动绑定但清空 terminal_session_cwd；
    //    切换到不同 session 或 unbind 清空 terminal_session_cwd 与非手动自动绑定，保留 manual 绑定。
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.terminal_session_cwd = Some(nested_wt.clone());
        p.set_agent_worktree(
            AgentKind::OpenCode,
            Some(AgentWorktreeBinding {
                path: canon_path(&nested_wt),
                branch: Some("feat/nested".into()),
                manual: false,
            }),
        );
    }
    assert!(crate::app::update::sync_pane_agent_session(
        &mut state,
        pane,
        AgentKind::OpenCode,
        "ses_1".into(),
        Some("First".into()),
    ));
    let p = state.pane_anywhere(pane).expect("pane");
    assert!(p.terminal_session_cwd.is_none());
    assert!(
        p.bound_worktree(AgentKind::OpenCode).is_some(),
        "initial None -> Some session bind must keep existing Rule B worktree binding"
    );

    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal_session_cwd = Some(nested_wt.clone());
    assert!(crate::app::update::sync_pane_agent_session(
        &mut state,
        pane,
        AgentKind::OpenCode,
        "ses_2".into(),
        Some("Second".into()),
    ));
    let p = state.pane_anywhere(pane).expect("pane");
    assert!(p.terminal_session_cwd.is_none());
    assert!(
        p.bound_worktree(AgentKind::OpenCode).is_none(),
        "switching to a different session must clear stale auto-bound worktree"
    );

    // manual 绑定在 unbind session 后仍保留，但 terminal_session_cwd 被清理。
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.terminal_session_cwd = Some(nested_wt.clone());
        p.set_agent_worktree(
            AgentKind::OpenCode,
            Some(AgentWorktreeBinding {
                path: canon_path(&nested_wt),
                branch: Some("feat/nested".into()),
                manual: true,
            }),
        );
    }
    crate::app::update::unbind_agent_session(&mut state, 0, 0, pane, AgentKind::OpenCode);
    let p = state.pane_anywhere(pane).expect("pane");
    assert!(p.terminal_session_cwd.is_none());
    assert!(
        p.bound_worktree(AgentKind::OpenCode)
            .is_some_and(|b| b.manual)
    );

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn agent_menu_copy_worktree_path_visibility_order_and_execution() {
    use crate::app::effects::Effect;
    use crate::app::overlay::{MenuCommand, Overlay};
    use crate::app::update::menu::{activate_menu, open_agent_menu};
    use crate::app::update::pane::update_pane_agent;

    let (mut state, pane) = setup_git_state("/repo");
    if let Some(p) = state.pane_mut_anywhere(pane) {
        p.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: AgentState::Idle,
            title: None,
        });
        p.terminal_agent_command = Some("claude".into());
    }

    // 1. 未绑定 worktree（即使在 git 仓库且 ws.cwd 非空）：不得显示 Copy worktree path。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
    assert!(menu.commands.contains(&MenuCommand::BindAgentWorktree));
    assert!(!menu.commands.contains(&MenuCommand::CopyAgentWorktreePath));
    assert!(!MenuCommand::CopyAgentWorktreePath.requires_confirm());
    state.overlay = None;

    // 2. 运行中且已绑定 worktree：紧跟 Unbind worktree 之后，单次点击直接复制（无二次确认），
    //    发出全局 Toast 锚点 `anchor: None` 的 CopyToClipboard（不要求目录在磁盘存在）。
    let wt_path = PathBuf::from("/repo/.worktrees/nonexistent-on-disk");
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .set_agent_worktree(
            AgentKind::Claude,
            Some(AgentWorktreeBinding {
                path: wt_path.clone(),
                branch: Some("feat/copy-wt".into()),
                manual: true,
            }),
        );
    open_agent_menu(&mut state, 0, (1, 1));
    let copy_idx = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            let unbind_idx = menu
                .commands
                .iter()
                .position(|c| *c == MenuCommand::UnbindAgentWorktree)
                .expect("unbind idx");
            let copy_idx = menu
                .commands
                .iter()
                .position(|c| *c == MenuCommand::CopyAgentWorktreePath)
                .expect("copy idx");
            assert_eq!(
                copy_idx,
                unbind_idx + 1,
                "Copy worktree path 必须紧跟在 Unbind worktree 之后"
            );
            copy_idx
        }
        _ => panic!("expected agent menu"),
    };
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = copy_idx;
    }
    state.effects.clear();
    activate_menu(&mut state);
    assert!(
        state.overlay.is_none(),
        "复制动作无需二次确认，执行后立即关闭菜单"
    );
    assert_eq!(
        state.effects,
        vec![Effect::CopyToClipboard {
            text: wt_path.display().to_string(),
            anchor: None,
        }]
    );
    assert!(state.toast.is_none(), "未产生磁盘不存在错误 toast");

    // 3. 已退出保留态且仍绑定 worktree：同样展示并可复制绑定路径。
    assert!(update_pane_agent(&mut state, pane, None));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .terminal_agent_exited
    );
    open_agent_menu(&mut state, 0, (1, 1));
    let exited_copy_idx = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            let unbind_idx = menu
                .commands
                .iter()
                .position(|c| *c == MenuCommand::UnbindAgentWorktree)
                .expect("exited unbind idx");
            let copy_idx = menu
                .commands
                .iter()
                .position(|c| *c == MenuCommand::CopyAgentWorktreePath)
                .expect("exited copy idx");
            assert_eq!(copy_idx, unbind_idx + 1);
            copy_idx
        }
        _ => panic!("expected exited agent menu"),
    };
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = exited_copy_idx;
    }
    state.effects.clear();
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(
        state.effects,
        vec![Effect::CopyToClipboard {
            text: wt_path.display().to_string(),
            anchor: None,
        }]
    );

    // 4. 菜单打开期间 worktree 被解绑：执行时静默忽略，不发 CopyToClipboard Effect。
    open_agent_menu(&mut state, 0, (1, 1));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        let idx = menu
            .commands
            .iter()
            .position(|c| *c == MenuCommand::CopyAgentWorktreePath)
            .expect("copy idx");
        menu.selected = idx;
    }
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .terminal_agent_worktree = None;
    state.effects.clear();
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert!(
        state.effects.is_empty(),
        "绑定已失效时不得发出 CopyToClipboard"
    );
}
