use std::path::{Path, PathBuf};

use super::open_worktree_checkout;
use crate::app::effects::Effect;
use crate::app::overlay::{MenuCommand, Overlay};
use crate::app::state::{AppState, UnopenedWorktreeTarget, Workspace, WorkspaceGit};
use crate::app::trust::TrustTrigger;
use crate::app::update::{
    GitRefresh, ResolvedWorkspaceGit, activate_menu, apply_git_refresh, close_workspace,
    open_unopened_worktree, open_workspace_menu, toggle_git_worktrees, toggle_workspace_group,
};
use crate::git::WorktreeEntry;

fn git_info(repo_root: &str, checkout: &str, linked: bool, branch: Option<&str>) -> WorkspaceGit {
    WorkspaceGit {
        repo_root: PathBuf::from(repo_root),
        checkout_path: PathBuf::from(checkout),
        is_linked: linked,
        branch: branch.map(str::to_string),
        main_branch: Some("main".to_string()),
    }
}

fn wt(path: &str, branch: Option<&str>) -> WorktreeEntry {
    WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.map(str::to_string),
        is_bare: false,
    }
}

#[test]
fn git_refresh_caches_repo_worktrees_without_auto_showing() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info("/repo", "/repo", false, Some("main"))),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("main")),
                wt("/repo/.worktrees/feat", Some("feature/x")),
            ],
        }),
    );

    assert!(state.repo_has_linked_worktrees(Path::new("/repo")));
    assert!(!state.is_git_worktrees_shown(Path::new("/repo")));
    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].is_parent());
    assert!(!rows[0].git_worktrees_shown());
    assert!(!rows[0].can_toggle_collapse());
}

#[test]
fn workspace_menu_shows_toggle_git_worktrees_only_on_eligible_main_repo() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main")),
            wt("/repo/.worktrees/feat", Some("feature/x")),
        ],
    );

    open_workspace_menu(&mut state, 0, (0, 0));
    assert!(
        state.git_requests.contains(&PathBuf::from("/repo")),
        "打开 git 工作区右键菜单时应异步登记一次 git 刷新"
    );
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu expected");
    };
    assert!(menu.commands.contains(&MenuCommand::ShowGitWorktrees));
    assert!(!menu.commands.contains(&MenuCommand::HideGitWorktrees));

    // 点击激活后切换为显示状态，再打开菜单显示 HideGitWorktrees。
    let pos = menu
        .commands
        .iter()
        .position(|c| *c == MenuCommand::ShowGitWorktrees)
        .expect("pos");
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = pos;
    }
    activate_menu(&mut state);
    assert!(state.is_git_worktrees_shown(Path::new("/repo")));

    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu expected");
    };
    assert!(menu.commands.contains(&MenuCommand::HideGitWorktrees));

    // 子 worktree、普通目录与无 linked worktree 的仓库均不显示该菜单项。
    let mut child = Workspace::single_terminal(
        "feat".to_string(),
        Some(PathBuf::from("/repo/.worktrees/feat")),
    );
    child.git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat",
        true,
        Some("feature/x"),
    ));
    state.workspaces.push(child);
    open_workspace_menu(&mut state, 1, (0, 0));
    let Some(Overlay::Menu(child_menu)) = state.overlay.as_ref() else {
        panic!("child menu expected");
    };
    assert!(!child_menu.commands.iter().any(|c| matches!(
        c,
        MenuCommand::ShowGitWorktrees | MenuCommand::HideGitWorktrees
    )));
}

#[test]
fn toggle_git_worktrees_expands_group_and_requests_refresh_then_hides() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt("/repo", Some("main")),
            wt("/repo/.worktrees/feat", Some("feature/x")),
        ],
    );
    state.collapsed_groups.push(PathBuf::from("/repo"));

    toggle_git_worktrees(&mut state, 0);
    assert!(state.is_git_worktrees_shown(Path::new("/repo")));
    assert!(state.collapsed_groups.is_empty(), "开启时同步展开组");
    assert!(state.git_requests.contains(&PathBuf::from("/repo")));
    assert_eq!(state.workspace_rows().len(), 2);
    assert!(state.workspace_rows()[1].is_unopened());

    // 点击折叠只切 collapsed_groups，不影响 shown 状态。
    toggle_workspace_group(&mut state, 0);
    assert!(state.is_git_worktrees_shown(Path::new("/repo")));
    assert_eq!(state.workspace_rows().len(), 1);

    toggle_git_worktrees(&mut state, 0);
    assert!(!state.is_git_worktrees_shown(Path::new("/repo")));
}

#[test]
fn open_unopened_worktree_checks_trust_and_inserts_into_group_without_jumping_after_other_repos() {
    let base = std::env::temp_dir().join("lx-tui-test-wt-group-insert");
    let feat_dir = base.join(".worktrees/feat");
    let _ = std::fs::create_dir_all(&feat_dir);
    let repo = std::fs::canonicalize(&base).unwrap_or(base.clone());
    let feat = std::fs::canonicalize(&feat_dir).unwrap_or(feat_dir);

    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(git_info(
        &repo.to_string_lossy(),
        &repo.to_string_lossy(),
        false,
        Some("main"),
    ));
    state
        .workspaces
        .push(Workspace::single_terminal("other".to_string(), None));
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            wt(&repo.to_string_lossy(), Some("main")),
            wt(&feat.to_string_lossy(), Some("feature/x")),
        ],
    );
    state.shown_git_worktrees.push(repo.clone());

    open_unopened_worktree(
        &mut state,
        UnopenedWorktreeTarget {
            repo_root: repo.clone(),
            path: feat.clone(),
            branch: Some("feature/x".to_string()),
            main_branch: Some("main".to_string()),
        },
    );

    let Some(Effect::CheckTrust {
        path,
        root,
        trigger:
            TrustTrigger::OpenWorktree {
                path: trigger_path,
                branch,
                is_linked,
                repo_root,
                main_branch,
                after: _,
            },
    }) = state.effects.pop()
    else {
        panic!("CheckTrust(OpenWorktree) expected");
    };
    assert_eq!(path, feat);
    assert_eq!(root, Some(repo.clone()));

    open_worktree_checkout(
        &mut state,
        trigger_path,
        branch,
        is_linked,
        repo_root,
        main_branch,
    );
    assert_eq!(
        state.workspaces[1].cwd,
        Some(feat),
        "应插入到同仓库组末尾，而不是落到 other 之后"
    );
    assert_eq!(state.workspaces[2].name, "other");
    assert_eq!(state.active_workspace, 1);
    assert!(state.is_git_worktrees_shown(&repo));
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn closing_linked_worktree_while_shown_keeps_it_gray_and_does_not_enter_it() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    let mut feat = Workspace::single_terminal(
        "feat".to_string(),
        Some(PathBuf::from("/repo/.worktrees/feat")),
    );
    feat.git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat",
        true,
        Some("feature/x"),
    ));
    state.workspaces.push(feat);
    state.shown_git_worktrees.push(PathBuf::from("/repo"));
    state.active_workspace = 1;

    close_workspace(&mut state, 1);

    assert_eq!(state.workspaces.len(), 1);
    assert_eq!(state.active_workspace, 0, "关闭后不会进入被关 worktree");
    let rows = state.workspace_rows();
    assert_eq!(rows.len(), 2);
    assert!(
        rows[1].is_unopened(),
        "关闭的 worktree 原地变回灰色未打开项"
    );
    assert_eq!(
        rows[1].unopened_target().map(|t| t.path),
        Some(PathBuf::from("/repo/.worktrees/feat"))
    );
}

#[test]
fn open_worktree_checkout_inherits_manual_name_and_apply_git_refresh_cleans_removed_linked() {
    let base = std::env::temp_dir().join("lx-tui-test-wt-manual-name");
    let feat_dir = base.join(".worktrees/feat");
    let _ = std::fs::create_dir_all(&feat_dir);
    let repo = std::fs::canonicalize(&base).unwrap_or(base.clone());
    let feat = std::fs::canonicalize(&feat_dir).unwrap_or(feat_dir);

    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(git_info(
        &repo.to_string_lossy(),
        &repo.to_string_lossy(),
        false,
        Some("main"),
    ));
    state
        .workspace_history
        .entries
        .push(crate::app::state::WorkspaceHistoryEntry {
            name: "Custom WT".to_string(),
            path: feat.clone(),
            exists: true,
            trusted: true,
            position: 0,
            name_is_manual: true,
            git: None,
        });

    open_worktree_checkout(
        &mut state,
        feat,
        Some("feature/x".to_string()),
        true,
        repo.clone(),
        Some("main".to_string()),
    );
    let opened = state.active_workspace();
    assert_eq!(opened.name, "Custom WT");
    assert!(opened.name_is_manual);

    state.shown_git_worktrees.push(repo.clone());
    state.collapsed_groups.push(repo.clone());
    let active = state.active_workspace;
    super::super::close_workspace(&mut state, active);
    let main_checkout = state.workspaces[0].git.clone();
    apply_git_refresh(
        &mut state,
        &repo,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: main_checkout,
            repo_root: Some(repo.clone()),
            worktrees: vec![wt(&repo.to_string_lossy(), Some("main"))],
        }),
    );
    assert!(!state.is_git_worktrees_shown(&repo));
    assert!(!state.collapsed_groups.contains(&repo));
    let _ = std::fs::remove_dir_all(&base);
}
