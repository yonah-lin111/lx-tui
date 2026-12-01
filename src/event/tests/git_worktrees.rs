use super::test_support::{demo_terminal, desktop_config, geometry, mouse};
use super::*;
use crate::app::effects::Effect;
use crate::app::state::WorkspaceGit;
use crate::app::trust::TrustTrigger;
use crate::git::WorktreeEntry;

#[test]
fn sidebar_click_hover_and_right_click_on_unopened_worktree() {
    let base = std::env::temp_dir().join("lx-tui-event-unopened-wt");
    let feat_dir = base.join(".worktrees/feat");
    let _ = std::fs::create_dir_all(&feat_dir);
    let repo = std::fs::canonicalize(&base).unwrap_or(base.clone());
    let feat = std::fs::canonicalize(&feat_dir).unwrap_or(feat_dir);

    let config = desktop_config();
    let mut state = demo_terminal();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: repo.clone(),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            WorktreeEntry {
                path: repo.clone(),
                branch: Some("main".to_string()),
                is_bare: false,
            },
            WorktreeEntry {
                path: feat.clone(),
                branch: Some("feature/x".to_string()),
                is_bare: false,
            },
        ],
    );
    state.shown_git_worktrees.push(repo);

    let geo = geometry(&state, &config, Rect::new(0, 0, 100, 24));
    let sections = ui::layout::sidebar_sections(geo.view.left_panel, false).expect("sections");
    let unopened_y = sections.workspaces.y + 1;
    let click_x = sections.workspaces.x + 6;
    let mut sessions = HashMap::new();
    let mut dirty = false;

    // 1. 悬停未打开灰项：设置 workspace_unopened_hover，清空 workspace_hover。
    handle_terminal_event(
        mouse(MouseEventKind::Moved, click_x, unopened_y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(state.workspace_hover, None);
    assert_eq!(state.workspace_unopened_hover, Some(feat.clone()));

    // 2. 右键未打开灰项：打开 UnopenedWorktree 上下文菜单并展示基础项。
    update::open_workspace_menu(&mut state, 0, (1, 1));
    assert!(state.overlay.is_some());
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Right),
            click_x,
            unopened_y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    let Some(crate::app::overlay::Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected UnopenedWorktree context menu");
    };
    assert_eq!(
        menu.commands,
        vec![
            crate::app::overlay::MenuCommand::OpenWorktree,
            crate::app::overlay::MenuCommand::NewTerminal,
            crate::app::overlay::MenuCommand::OpenPrompt,
            crate::app::overlay::MenuCommand::CopyPath,
        ]
    );
    assert!(matches!(
        &menu.target,
        crate::app::overlay::OverlayTarget::UnopenedWorktree(target) if target.path == feat
    ));
    state.overlay = None;

    // 3. 左键点击未打开灰项：触发 Trust 检查打开，且不开启工作区拖拽。
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), click_x, unopened_y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(state.workspace_drag.is_none());
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::CheckTrust {
            path,
            trigger: TrustTrigger::OpenWorktree { .. },
            ..
        } if path == &feat
    )));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn clicking_removed_stale_unopened_worktree_prunes_cache_and_shows_danger_toast() {
    let base = std::env::temp_dir().join("lx-tui-event-stale-wt");
    let stale = base.join(".worktrees/deleted-wt");
    let _ = std::fs::create_dir_all(&base);
    let _ = std::fs::remove_dir_all(&stale);
    let repo = std::fs::canonicalize(&base).unwrap_or(base.clone());

    let mut state = demo_terminal();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: repo.clone(),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            WorktreeEntry {
                path: repo.clone(),
                branch: Some("main".to_string()),
                is_bare: false,
            },
            WorktreeEntry {
                path: stale.clone(),
                branch: Some("deleted".to_string()),
                is_bare: false,
            },
        ],
    );
    state.shown_git_worktrees.push(repo.clone());

    update::open_unopened_worktree(
        &mut state,
        crate::app::state::UnopenedWorktreeTarget {
            repo_root: repo.clone(),
            path: stale,
            branch: Some("deleted".to_string()),
            main_branch: Some("main".to_string()),
        },
    );

    assert!(state.effects.is_empty());
    assert!(!state.is_git_worktrees_shown(&repo));
    assert_eq!(
        state.repo_worktrees.get(&repo).map(Vec::len),
        Some(1),
        "失效 worktree 已从缓存剔除"
    );
    let toast = state.toast.as_ref().expect("danger toast shown");
    assert_eq!(toast.kind, crate::app::toast::ToastKind::Danger);
    assert_eq!(toast.message, ui::text::TOAST_DIRECTORY_NOT_FOUND);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn unopened_worktree_menu_copy_path_and_open_actions() {
    let base = std::env::temp_dir().join("lx-tui-event-unopened-menu-actions");
    let feat_dir = base.join(".worktrees/feat");
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::create_dir_all(&feat_dir);
    let repo = std::fs::canonicalize(&base).unwrap_or(base.clone());
    let feat = std::fs::canonicalize(&feat_dir).unwrap_or(feat_dir);

    let db_path = base.join("test.db");
    let db = crate::db::Database::open(&db_path).expect("open db");
    let mut persistence = crate::db::service::Persistence::with_database(db);

    // Seed saved layout for `feat` with 2 tabs so we verify RestoreWorkspaceLayout precedes NewTerminal.
    let mut seed_ws =
        crate::app::state::Workspace::single_terminal("feat".into(), Some(feat.clone()));
    seed_ws.tabs.push(crate::app::state::Tab::single_terminal());
    let saved_layout = seed_ws.to_persisted_layout();

    let mut state = demo_terminal();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: repo.clone(),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    state.effects.push(Effect::GrantTrust {
        path: repo.clone(),
        name: "main".to_string(),
    });
    state.effects.push(Effect::SaveWorkspaceLayoutSnapshot {
        path: feat.clone(),
        layout: saved_layout,
    });
    persistence.pump(&mut state);

    let target = crate::app::state::UnopenedWorktreeTarget {
        repo_root: repo.clone(),
        path: feat.clone(),
        branch: Some("worktree/feat".to_string()),
        main_branch: Some("main".to_string()),
    };

    // 1. CopyPath does not open workspace or check trust.
    update::open_unopened_worktree_menu(&mut state, target.clone(), (2, 2));
    {
        let Some(crate::app::overlay::Overlay::Menu(menu)) = state.overlay.as_mut() else {
            panic!("menu expected");
        };
        menu.selected = 3;
    }
    update::activate_menu(&mut state);
    assert_eq!(state.workspaces.len(), 1);
    assert!(matches!(
        state.effects.pop(),
        Some(Effect::CopyToClipboard { text, anchor: None }) if text == feat.display().to_string()
    ));

    // 2. NewTerminal opens workspace, restores its 2 saved tabs, THEN appends 3rd terminal tab.
    update::open_unopened_worktree_menu(&mut state, target.clone(), (2, 2));
    {
        let Some(crate::app::overlay::Overlay::Menu(menu)) = state.overlay.as_mut() else {
            panic!("menu expected");
        };
        menu.selected = 1;
    }
    update::activate_menu(&mut state);
    persistence.pump_restore_layouts(&mut state);
    persistence.pump(&mut state);
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    assert_eq!(
        state.workspaces[1].tabs.len(),
        3,
        "2 restored tabs + 1 newly appended terminal tab"
    );

    // 3. OpenPrompt on already-opened target expands and focuses prompt for that worktree.
    state.prompt_collapsed = true;
    update::open_unopened_worktree_menu(&mut state, target, (2, 2));
    {
        let Some(crate::app::overlay::Overlay::Menu(menu)) = state.overlay.as_mut() else {
            panic!("menu expected");
        };
        menu.selected = 2;
    }
    update::activate_menu(&mut state);
    assert!(!state.prompt_collapsed);
    assert_eq!(state.prompt_root.as_deref(), Some(feat.as_path()));
    assert!(state.prompt_focused());

    // 4. Untrusted worktree: NewTerminal asks trust -> accepted opens & appends terminal;
    //    if directory vanished while waiting in trust modal, confirming prunes and warns.
    let untrusted_base = std::env::temp_dir().join(format!(
        "lx-tui-event-unopened-untrusted-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&untrusted_base);
    let untrusted_repo_raw = untrusted_base.join("repo");
    let untrusted_wt_raw = untrusted_repo_raw.join(".worktrees/wt-new");
    let untrusted_gone_raw = untrusted_repo_raw.join(".worktrees/wt-gone");
    std::fs::create_dir_all(&untrusted_wt_raw).unwrap();
    std::fs::create_dir_all(&untrusted_gone_raw).unwrap();
    let untrusted_repo = std::fs::canonicalize(&untrusted_repo_raw).unwrap_or(untrusted_repo_raw);
    let untrusted_wt = std::fs::canonicalize(&untrusted_wt_raw).unwrap_or(untrusted_wt_raw);
    let untrusted_gone = std::fs::canonicalize(&untrusted_gone_raw).unwrap_or(untrusted_gone_raw);

    let mut state2 = demo_terminal();
    state2.workspaces[0].name = "untrusted-main".to_string();
    state2.workspaces[0].cwd = Some(untrusted_repo.clone());
    state2.workspaces[0].git = Some(WorkspaceGit {
        repo_root: untrusted_repo.clone(),
        checkout_path: untrusted_repo.clone(),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    state2.agent_scroll = 3;
    state2.agent_hover = Some(1);
    let mut persistence2 = crate::db::service::Persistence::with_database(
        crate::db::Database::open(&untrusted_base.join("lx.db")).expect("db2"),
    );

    let target_new = crate::app::state::UnopenedWorktreeTarget {
        repo_root: untrusted_repo.clone(),
        path: untrusted_wt.clone(),
        branch: Some("feat-new".to_string()),
        main_branch: Some("main".to_string()),
    };
    update::open_unopened_worktree_menu(&mut state2, target_new, (2, 2));
    if let Some(crate::app::overlay::Overlay::Menu(menu)) = state2.overlay.as_mut() {
        menu.selected = 1; // NewTerminal
    }
    update::activate_menu(&mut state2);
    persistence2.pump(&mut state2);
    assert!(matches!(
        state2.overlay,
        Some(crate::app::overlay::Overlay::TrustWorkspace(_))
    ));
    update::apply_overlay_key(&mut state2, crate::app::actions::OverlayKey::Enter);
    persistence2.pump(&mut state2);
    assert_eq!(state2.workspaces.len(), 2);
    assert_eq!(state2.active_workspace, 1);
    assert_eq!(state2.workspaces[1].tabs.len(), 2);
    assert_eq!(state2.agent_scroll, 0);
    assert!(state2.agent_hover.is_none());

    // Vanished directory while waiting on TrustWorkspace modal must be pruned without opening.
    let target_gone = crate::app::state::UnopenedWorktreeTarget {
        repo_root: untrusted_repo.clone(),
        path: untrusted_gone.clone(),
        branch: Some("feat-gone".to_string()),
        main_branch: Some("main".to_string()),
    };
    state2.repo_worktrees.insert(
        untrusted_repo,
        vec![crate::git::WorktreeEntry {
            path: untrusted_gone.clone(),
            branch: Some("feat-gone".to_string()),
            is_bare: false,
        }],
    );
    update::open_unopened_worktree_menu(&mut state2, target_gone, (2, 2));
    if let Some(crate::app::overlay::Overlay::Menu(menu)) = state2.overlay.as_mut() {
        menu.selected = 2; // OpenPrompt
    }
    update::activate_menu(&mut state2);
    if let Some(Effect::CheckTrust { path, trigger, .. }) = state2.effects.pop() {
        std::fs::remove_dir_all(&untrusted_gone).unwrap();
        update::open_trust_dialog(&mut state2, path, trigger);
    }
    update::apply_overlay_key(&mut state2, crate::app::actions::OverlayKey::Enter);
    assert_eq!(state2.workspaces.len(), 2, "missing dir must not open");
    assert!(state2.toast.is_some());

    let _ = std::fs::remove_dir_all(&untrusted_base);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn pump_prompt_worktree_hydrates_from_cache_and_queues_unified_git_refresh() {
    let repo = PathBuf::from("/repo-prompt-wt");
    let wt_feat = PathBuf::from("/repo-prompt-wt/.worktrees/feat");

    let mut state = demo_terminal();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo.clone(),
        checkout_path: repo.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            WorktreeEntry {
                path: repo.clone(),
                branch: Some("main".into()),
                is_bare: false,
            },
            WorktreeEntry {
                path: wt_feat,
                branch: Some("feature/unified".into()),
                is_bare: false,
            },
        ],
    );
    commands::sync_prompt_repo(&mut state);
    assert!(state.prompt.worktree_candidates().is_none());

    commands::pump_prompt_worktree(&mut state);
    let candidates = state
        .prompt
        .worktree_candidates()
        .expect("cache hydrated immediately");
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[1].branch, "feature/unified");
    assert!(
        state.git_requests.contains(&repo),
        "同时应向统一 GitRefreshMonitor 登记一次最新刷新"
    );

    // Todo 页激活时 pump_prompt_worktree 直接跳过。
    state.git_requests.clear();
    state.prompt.set_worktree_repo(None);
    state.prompt.set_worktree_repo(Some(repo.clone()));
    state.right_tab = RightTab::Todo;
    commands::pump_prompt_worktree(&mut state);
    assert!(state.git_requests.is_empty());
    assert!(state.prompt.worktree_candidates().is_none());

    // 缓存为空列表时，pump_prompt_worktree 不得提前写入空候选（保持 loading… 直到刷新返回）。
    state.right_tab = RightTab::Prompt;
    state.repo_worktrees.insert(repo.clone(), Vec::new());
    state.prompt.set_worktree_repo(None);
    state.prompt.set_worktree_repo(Some(repo.clone()));
    commands::pump_prompt_worktree(&mut state);
    assert!(
        state.prompt.worktree_loading(),
        "空缓存应维持 loading… 等待最新 git 刷新"
    );
    assert!(state.prompt.worktree_candidates().is_none());
    assert!(state.git_requests.contains(&repo));
}
