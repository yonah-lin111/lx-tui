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

    // 2. 右键未打开灰项：不弹出已打开工作区菜单，且若已有菜单则关闭并保持 menu_hover == false。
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
    assert!(state.overlay.is_none());
    assert!(!state.menu_hover);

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
