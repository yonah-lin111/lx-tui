use super::test_support::{demo_terminal, desktop_config, geometry, mouse};
use super::*;
use crate::app::effects::Effect;
use crate::app::state::WorkspaceGit;
use crate::app::trust::TrustTrigger;
use crate::git::WorktreeEntry;

#[test]
fn sidebar_click_hover_and_right_click_on_unopened_worktree() {
    let config = desktop_config();
    let mut state = demo_terminal();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo"),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            WorktreeEntry {
                path: PathBuf::from("/repo"),
                branch: Some("main".to_string()),
                is_bare: false,
            },
            WorktreeEntry {
                path: PathBuf::from("/repo/.worktrees/feat"),
                branch: Some("feature/x".to_string()),
                is_bare: false,
            },
        ],
    );
    state.shown_git_worktrees.push(PathBuf::from("/repo"));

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
    assert_eq!(
        state.workspace_unopened_hover,
        Some(PathBuf::from("/repo/.worktrees/feat"))
    );

    // 2. 右键未打开灰项：不弹出已打开工作区菜单。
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
        } if path == &PathBuf::from("/repo/.worktrees/feat")
    )));
}
