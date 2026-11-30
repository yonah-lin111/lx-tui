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

    // 未绑定时：只出现 Bind worktree，不出现 Unbind/Open/Copy worktree path。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
    assert!(menu.commands.contains(&MenuCommand::BindAgentWorktree));
    assert!(!menu.commands.contains(&MenuCommand::UnbindAgentWorktree));
    assert!(!menu.commands.contains(&MenuCommand::OpenAgentWorktree));
    assert!(!menu.commands.contains(&MenuCommand::CopyAgentWorktreePath));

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

    // 已绑定后：右键菜单出现 Open worktree、Copy worktree path 和 Unbind worktree（二次确认）。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
    assert!(menu.commands.contains(&MenuCommand::UnbindAgentWorktree));
    assert!(menu.commands.contains(&MenuCommand::OpenAgentWorktree));
    assert!(menu.commands.contains(&MenuCommand::CopyAgentWorktreePath));
    assert!(MenuCommand::UnbindAgentWorktree.requires_confirm());

    // 点击 Copy worktree path 推入 CopyToClipboard 效应（左栏菜单 anchor 为 None）。
    let copy_idx = menu
        .commands
        .iter()
        .position(|c| *c == MenuCommand::CopyAgentWorktreePath)
        .expect("copy idx");
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = copy_idx;
    }
    state.effects.clear();
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    let copied = state.effects.iter().find_map(|e| match e {
        crate::app::effects::Effect::CopyToClipboard { text, anchor } => {
            Some((text.clone(), *anchor))
        }
        _ => None,
    });
    assert_eq!(
        copied,
        Some((
            crate::git::canonical_or_raw(Path::new("/repo/.worktrees/beta"))
                .display()
                .to_string(),
            None
        ))
    );

    // 重新打开菜单测试 Unbind worktree（二次确认）。
    open_agent_menu(&mut state, 0, (1, 1));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("expected agent menu");
    };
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
