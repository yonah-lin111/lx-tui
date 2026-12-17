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
            remote_host_id: None,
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

#[test]
fn apply_git_refresh_fans_out_branch_and_main_branch_to_sibling_worktrees() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));

    let mut linked = Workspace::single_terminal(
        "feat".to_string(),
        Some(PathBuf::from("/repo/.worktrees/feat")),
    );
    linked.git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat",
        true,
        Some("old-feat"),
    ));
    state.workspaces.push(linked);

    // 另一条同仓库但本次结果列表里缺失的兄弟工作区：应保持原状而非误清空为 None。
    let mut missing = Workspace::single_terminal(
        "stale".to_string(),
        Some(PathBuf::from("/repo/.worktrees/stale")),
    );
    missing.git = Some(git_info(
        "/repo",
        "/repo/.worktrees/stale",
        true,
        Some("stale-branch"),
    ));
    state.workspaces.push(missing);

    // Prompt 当前绑定到 linked worktree，用于验证底栏数据源 `prompt_owner().git` 同步更新。
    state.active_workspace = 1;

    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(WorkspaceGit {
                repo_root: PathBuf::from("/repo"),
                checkout_path: PathBuf::from("/repo"),
                is_linked: false,
                branch: Some("develop".to_string()),
                main_branch: Some("develop".to_string()),
            }),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: vec![
                wt("/repo", Some("develop")),
                wt("/repo/.worktrees/feat", Some("new-feat")),
            ],
        }),
    );

    let main_git = state.workspaces[0].git.as_ref().expect("main git");
    assert_eq!(main_git.branch.as_deref(), Some("develop"));
    assert_eq!(main_git.main_branch.as_deref(), Some("develop"));
    assert!(!main_git.is_linked);

    let linked_git = state.prompt_owner().git.as_ref().expect("linked git");
    assert_eq!(linked_git.branch.as_deref(), Some("new-feat"));
    assert_eq!(linked_git.main_branch.as_deref(), Some("develop"));
    assert!(linked_git.is_linked);

    let missing_git = state.workspaces[2].git.as_ref().expect("missing kept");
    assert_eq!(missing_git.branch.as_deref(), Some("stale-branch"));
}

#[test]
fn apply_git_refresh_syncs_prompt_worktree_candidates_and_failure_only_when_prompt_active() {
    let mut state = AppState::demo();
    let repo = PathBuf::from("/repo");
    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    state.prompt.set_worktree_repo(Some(repo.clone()));

    // 1. Prompt 激活时，apply_git_refresh 直接同步 worktree_candidates。
    apply_git_refresh(
        &mut state,
        &repo,
        &repo,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info("/repo", "/repo", false, Some("main"))),
            repo_root: Some(repo.clone()),
            worktrees: vec![
                wt("/repo", Some("main")),
                wt("/repo/.worktrees/feat", Some("feature/x")),
            ],
        }),
    );
    let candidates = state
        .prompt
        .worktree_candidates()
        .expect("prompt worktree candidates synced");
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].branch, "main");
    assert!(candidates[0].is_main);
    assert_eq!(candidates[1].branch, "feature/x");
    assert!(!candidates[1].is_main);

    // 2. 切到 Todo 页后，apply_git_refresh 不再改写 Prompt 候选。
    state.right_tab = crate::app::state::RightTab::Todo;
    apply_git_refresh(
        &mut state,
        &repo,
        &repo,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info("/repo", "/repo", false, Some("main"))),
            repo_root: Some(repo.clone()),
            worktrees: vec![wt("/repo", Some("main"))],
        }),
    );
    assert_eq!(
        state.prompt.worktree_candidates().map(<[_]>::len),
        Some(2),
        "Todo 激活时不得触碰 Prompt worktree 候选"
    );

    // 3. 切回 Prompt 且处于 loading 时，GitRefresh::Failed 调用 worktree_failed 清除 loading。
    state.right_tab = crate::app::state::RightTab::Prompt;
    state.prompt.set_worktree_repo(None);
    state.prompt.set_worktree_repo(Some(repo.clone()));
    assert_eq!(state.prompt.take_worktree_request(), Some(repo.clone()));
    assert!(state.prompt.worktree_loading());
    apply_git_refresh(&mut state, &repo, &repo, GitRefresh::Failed);
    assert!(
        !state.prompt.worktree_loading(),
        "失败回投应结束 Prompt 的 loading 状态"
    );
}

#[test]
fn apply_git_refresh_sibling_failure_clears_prompt_loading_and_preserves_cached_candidates() {
    let mut state = AppState::demo();
    let repo = PathBuf::from("/repo");
    let wt_a = PathBuf::from("/repo/.worktrees/feat-a");
    let wt_b = PathBuf::from("/repo/.worktrees/feat-b");

    // Prompt 归属在 linked worktree A，但失败事件由兄弟 worktree B（query_key = repo）回投。
    state.workspaces[0].cwd = Some(wt_a.clone());
    state.workspaces[0].git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat-a",
        true,
        Some("feat-a"),
    ));
    state.prompt.set_worktree_repo(Some(repo.clone()));

    // 1. 无缓存时：按 query_key 匹配并清除 loading。
    assert_eq!(state.prompt.take_worktree_request(), Some(repo.clone()));
    assert!(state.prompt.worktree_loading());
    assert!(state.prompt.worktree_pending());
    apply_git_refresh(&mut state, &repo, &wt_b, GitRefresh::Failed);
    assert!(!state.prompt.worktree_loading());
    assert!(!state.prompt.worktree_pending());
    assert!(state.prompt.worktree_candidates().is_none());

    // 2. 已有缓存且块内绑定未解析（后台重试置 worktree_pending = true）：
    //    失败时应清除 worktree_pending，同时保留已有 worktree_candidates 避免闪空。
    let mut cached_state = AppState::demo();
    cached_state.workspaces[0].cwd = Some(wt_a);
    cached_state.workspaces[0].git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat-a",
        true,
        Some("feat-a"),
    ));
    cached_state.prompt.set_worktree_repo(Some(repo.clone()));
    cached_state
        .prompt
        .set_text("&&& addTemplate --start\nbody\n\n{wt:missing-branch}\n&&& addTemplate --end\n");
    cached_state.prompt.set_cursor_offset_for_test(26);
    cached_state
        .prompt
        .apply_worktree_entries(vec![crate::app::markdown::WorktreeCandidate {
            branch: "main".into(),
            path: repo.clone(),
            is_main: true,
        }]);
    assert_eq!(
        cached_state.prompt.take_worktree_request(),
        Some(repo.clone())
    );
    assert!(
        !cached_state.prompt.worktree_loading(),
        "有缓存时不应显示 loading"
    );
    assert!(
        cached_state.prompt.worktree_pending(),
        "有缓存重试应处于 pending"
    );

    apply_git_refresh(&mut cached_state, &repo, &wt_b, GitRefresh::Failed);
    assert!(
        !cached_state.prompt.worktree_pending(),
        "有缓存时失败也必须复位 worktree_pending"
    );
    assert_eq!(
        cached_state.prompt.worktree_candidates().map(<[_]>::len),
        Some(1),
        "有缓存时失败应保留已有候选而非清空"
    );
}

#[test]
fn apply_git_refresh_initializes_pending_sibling_workspace_with_none_git() {
    let mut state = AppState::demo();
    let repo = PathBuf::from("/repo");
    let wt_feat = PathBuf::from("/repo/.worktrees/feat");

    // ws0 是已打开的 linked worktree；ws1 是刚打开的主仓库（git = None, git_pending = true）。
    state.workspaces[0].cwd = Some(wt_feat.clone());
    state.workspaces[0].git = Some(git_info(
        "/repo",
        "/repo/.worktrees/feat",
        true,
        Some("feat"),
    ));

    let mut pending_main = Workspace::single_terminal("repo".to_string(), Some(repo.clone()));
    pending_main.git = None;
    pending_main.git_pending = true;
    state.workspaces.push(pending_main);

    // 另一条同仓库、刚打开的 linked worktree（git = None, git_pending = true）。
    let wt_other = PathBuf::from("/repo/.worktrees/other");
    let mut pending_other = Workspace::single_terminal("other".to_string(), Some(wt_other.clone()));
    pending_other.git = None;
    pending_other.git_pending = true;
    state.workspaces.push(pending_other);

    // 后台刷新以 ws0（linked worktree）的 cwd 回投 Resolved。
    apply_git_refresh(
        &mut state,
        &repo,
        &wt_feat,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info(
                "/repo",
                "/repo/.worktrees/feat",
                true,
                Some("feat"),
            )),
            repo_root: Some(repo.clone()),
            worktrees: vec![
                wt("/repo", Some("main")),
                wt("/repo/.worktrees/feat", Some("feat")),
                wt("/repo/.worktrees/other", Some("other-branch")),
            ],
        }),
    );

    assert!(
        !state.workspaces[1].git_pending,
        "主仓库兄弟工作区 git_pending 必须清零"
    );
    let main_git = state.workspaces[1]
        .git
        .as_ref()
        .expect("主仓库兄弟工作区 git 必须初始化");
    assert_eq!(main_git.repo_root, repo);
    assert_eq!(main_git.checkout_path, repo);
    assert!(!main_git.is_linked);
    assert_eq!(main_git.branch.as_deref(), Some("main"));
    assert_eq!(main_git.main_branch.as_deref(), Some("main"));

    assert!(!state.workspaces[2].git_pending);
    let other_git = state.workspaces[2]
        .git
        .as_ref()
        .expect("linked 兄弟工作区 git 必须初始化");
    assert_eq!(other_git.repo_root, repo);
    assert_eq!(other_git.checkout_path, wt_other);
    assert!(other_git.is_linked);
    assert_eq!(other_git.branch.as_deref(), Some("other-branch"));
    assert_eq!(other_git.main_branch.as_deref(), Some("main"));
}

#[test]
fn toggle_workspace_group_expand_and_non_git_workspace_menu_request_git_refresh() {
    let mut state = AppState::demo();
    let repo = PathBuf::from("/repo");
    let plain = PathBuf::from("/plain-workspace");

    state.workspaces[0].cwd = Some(repo.clone());
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    state.repo_worktrees.insert(
        repo.clone(),
        vec![
            wt("/repo", Some("main")),
            wt("/repo/.worktrees/feat", Some("feat")),
        ],
    );
    state.shown_git_worktrees.push(repo.clone());
    state.workspaces.push(Workspace::single_terminal(
        "plain".to_string(),
        Some(plain.clone()),
    ));

    // 折叠分组不触发刷新，展开分组触发 request_git_refresh。
    toggle_workspace_group(&mut state, 0);
    assert!(state.collapsed_groups.contains(&repo));
    assert!(state.git_requests.is_empty());

    toggle_workspace_group(&mut state, 0);
    assert!(!state.collapsed_groups.contains(&repo));
    assert_eq!(state.git_requests, vec![repo]);
    state.git_requests.clear();

    // 非 git 工作区右键菜单也必须触发一次 git 刷新以探测外部 `git init`。
    open_workspace_menu(&mut state, 1, (0, 0));
    assert_eq!(state.git_requests, vec![plain]);
}

use super::*;

/// 构造 worktree 记录。
fn entry(path: &str, branch: Option<&str>, bare: bool) -> git::WorktreeEntry {
    git::WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.map(str::to_string),
        is_bare: bare,
    }
}

#[test]
fn candidates_exclude_detached_and_bare_and_keep_order() {
    let candidates = worktree_candidates(vec![
        entry("/repo", Some("main"), false),
        entry("/repo/.wt/detached", None, false),
        entry("/repo/.wt/feat", Some("feature/x"), false),
        entry("/repo/bare.git", Some("bare-branch"), true),
    ]);
    assert_eq!(candidates.len(), 2);
    assert_eq!(candidates[0].branch, "main");
    assert!(candidates[0].is_main);
    assert_eq!(candidates[1].branch, "feature/x");
    assert!(!candidates[1].is_main);
}
