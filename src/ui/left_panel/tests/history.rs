use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

use super::*;
use crate::app::state::{WorkspaceGit, WorkspaceHistoryEntry};
use crate::app::update::show_workspace_history;
use crate::ui;

#[test]
fn workspace_mode_button_sits_right_of_add_button_and_flips_label() {
    let mut state = AppState::demo();
    let config = crate::ui::test_support::desktop_config();
    let area = Rect::new(0, 0, 100, 30);
    let view = ui::layout::compute(
        area,
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let add_btn = ui::add_workspace_button(&view).expect("add button");
    let mode_btn = ui::workspace_mode_button(&view).expect("mode button");
    assert_eq!(mode_btn.y, add_btn.y);
    assert_eq!(mode_btn.width, 3);
    assert_eq!(mode_btn.right(), view.left_panel.right() - 1);
    assert_eq!(
        add_btn.right() + 1,
        mode_btn.x,
        "[+] 位于 [≡] 左侧并留 1 列间隔"
    );

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw active");
    let buf = terminal.backend().buffer();
    let active_label: String = (0..mode_btn.width)
        .map(|dx| buf[(mode_btn.x + dx, mode_btn.y)].symbol())
        .collect();
    assert_eq!(active_label, text::PROMPT_MODE_LIST_LABEL);

    show_workspace_history(&mut state);
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw history");
    let buf = terminal.backend().buffer();
    let history_label: String = (0..mode_btn.width)
        .map(|dx| buf[(mode_btn.x + dx, mode_btn.y)].symbol())
        .collect();
    assert_eq!(history_label, text::PROMPT_MODE_EDIT_LABEL);
}

#[test]
fn missing_directory_entry_renders_in_error_color_and_git_tree_renders_connectors() {
    let mut state = AppState::demo();
    let config = crate::ui::test_support::desktop_config();
    let repo_root = PathBuf::from("/tmp/lx-tui");
    let wt_path = PathBuf::from("/tmp/lx-tui/.worktrees/workspace-history-list");
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "lx-tui".into(),
            path: repo_root.clone(),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: repo_root.clone(),
                checkout_path: repo_root.clone(),
                is_linked: false,
                branch: Some("dev".into()),
                main_branch: Some("dev".into()),
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "workspace-history-list".into(),
            path: wt_path.clone(),
            exists: false,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root,
                checkout_path: wt_path,
                is_linked: true,
                branch: Some("feature/workspace-history-list".into()),
                main_branch: Some("dev".into()),
            }),
            remote_host_id: None,
        },
    ];
    state.workspace_history.mode = WorkspaceMode::History;

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw");
    let view = ui::layout::compute(
        Rect::new(0, 0, 100, 30),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let sections =
        ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let row0_y = sections.workspaces.y + LIST_HEADER_HEIGHT;
    let row1_y = row0_y + 1;
    let name_x = sections.workspaces.x + 7;

    let buf = terminal.backend().buffer();
    let row0_text: String = (sections.workspaces.x..sections.workspaces.right())
        .map(|x| buf[(x, row0_y)].symbol())
        .collect();
    let row1_text: String = (sections.workspaces.x..sections.workspaces.right())
        .map(|x| buf[(x, row1_y)].symbol())
        .collect();
    assert!(
        row0_text.contains("▾ lx-tui"),
        "父行应显示主工作区名: {row0_text}"
    );
    assert!(
        row1_text.contains("└─ feature/work") && !row1_text.contains(text::WORKSPACE_ITEM_ICON),
        "子行应缩进显示树连接符与分支名，且不带圆点: {row1_text}"
    );
    assert_ne!(buf[(name_x, row0_y)].fg, Color::Red);
    let conn_x = sections.workspaces.x + 4;
    assert_eq!(buf[(conn_x, row1_y)].symbol(), "└");
    assert_eq!(
        buf[(conn_x, row1_y)].fg,
        Color::Reset,
        "失效 worktree 连接符仍固定暗灰"
    );
    assert!(
        buf[(conn_x, row1_y)]
            .modifier
            .contains(ratatui::style::Modifier::DIM)
    );
    assert_eq!(buf[(name_x, row1_y)].fg, Color::Red);
    assert_eq!(
        ui::workspace_history_group_toggle_at(&view, &state, sections.workspaces.x + 2, row0_y),
        Some(0)
    );
    assert_eq!(
        ui::workspace_history_row_at(&view, &state, name_x, row0_y),
        Some(0)
    );
    assert_eq!(
        ui::workspace_history_row_at(&view, &state, name_x, row1_y),
        Some(1)
    );
    assert!(ui::workspace_history_blank_at(
        &view,
        &state,
        name_x,
        row1_y + 1
    ));
}

#[test]
fn dragged_history_item_renders_selection_across_full_row() {
    let mut state = AppState::demo();
    let config = crate::ui::test_support::desktop_config();
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "alpha".into(),
            path: PathBuf::from("/tmp/lx-drag-alpha"),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "beta".into(),
            path: PathBuf::from("/tmp/lx-drag-beta"),
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
    ];
    state.workspace_history.mode = WorkspaceMode::History;
    state.workspace_history.drag = Some(0);
    state.workspace_history.dragging = true;

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw");
    let view = ui::layout::compute(
        Rect::new(0, 0, 100, 30),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let sections =
        ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let row0_y = sections.workspaces.y + LIST_HEADER_HEIGHT;
    let row1_y = row0_y + 1;
    let buf = terminal.backend().buffer();
    assert_eq!(
        buf[(sections.workspaces.x, row0_y)].bg,
        Color::Indexed(240),
        "拖动中的历史条目整行反显"
    );
    assert_eq!(
        buf[(sections.workspaces.right() - 1, row0_y)].bg,
        Color::Indexed(240),
        "反显覆盖整行空白区"
    );
    assert_ne!(
        buf[(sections.workspaces.x, row1_y)].bg,
        Color::Indexed(240),
        "未拖动的条目不高亮"
    );

    // 只按块反显：拖拽子项时同组父项一起高亮由 drag_block 决定。
    state.workspace_history.drag = None;
    state.workspace_history.dragging = false;
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw");
    let buf = terminal.backend().buffer();
    assert_ne!(buf[(sections.workspaces.x, row0_y)].bg, Color::Indexed(240));
}

/// 历史列表给 Git 组父项之外的所有条目加 `•`：普通顶层项占箭头列，子项跟在连接符后。
#[test]
fn history_marks_entries_after_group_parent() {
    let mut state = AppState::demo();
    let config = crate::ui::test_support::desktop_config();
    let repo = PathBuf::from("/tmp/lx-flat-group");
    let mid_child_path = repo.join(".worktrees/feat-a");
    let child_path = repo.join(".worktrees/detached");
    let flat_repo = PathBuf::from("/tmp/lx-git-flat");
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "plain".into(),
            path: PathBuf::from("/tmp/lx-plain"),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "repo".into(),
            path: repo.clone(),
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: repo.clone(),
                checkout_path: repo.clone(),
                is_linked: false,
                branch: None,
                main_branch: None,
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "feat-a".into(),
            path: mid_child_path.clone(),
            exists: true,
            name_is_manual: false,
            position: 2,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: repo.clone(),
                checkout_path: mid_child_path,
                is_linked: true,
                branch: Some("feat-a".into()),
                main_branch: None,
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "detached".into(),
            path: child_path.clone(),
            exists: true,
            name_is_manual: false,
            position: 3,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: repo,
                checkout_path: child_path,
                is_linked: true,
                branch: None,
                main_branch: None,
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "git-flat".into(),
            path: flat_repo.clone(),
            exists: true,
            name_is_manual: false,
            position: 4,
            trusted: true,
            git: Some(WorkspaceGit {
                repo_root: flat_repo.clone(),
                checkout_path: flat_repo,
                is_linked: false,
                branch: Some("topic".into()),
                main_branch: Some("topic".into()),
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "gone".into(),
            path: PathBuf::from("/tmp/lx-gone"),
            exists: false,
            name_is_manual: false,
            position: 5,
            trusted: true,
            git: None,
            remote_host_id: None,
        },
    ];
    state.workspace_history.mode = WorkspaceMode::History;

    let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("terminal");
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw");
    let view = ui::layout::compute(
        Rect::new(0, 0, 100, 30),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let sections =
        ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let buf = terminal.backend().buffer();
    let rows: Vec<String> = (0..6)
        .map(|offset| {
            let y = sections.workspaces.y + LIST_HEADER_HEIGHT + offset;
            (sections.workspaces.x..sections.workspaces.right())
                .map(|x| buf[(x, y)].symbol())
                .collect()
        })
        .collect();
    let row = |needle: &str| {
        rows.iter()
            .find(|row| row.contains(needle))
            .unwrap_or_else(|| panic!("{needle} row missing: {rows:?}"))
    };
    let char_col =
        |line: &str, needle: &str| line.find(needle).map(|byte| line[..byte].chars().count());
    let icon = text::WORKSPACE_ITEM_ICON;
    let plain = row("plain");
    let parent = row("repo");
    let feat_a = row("feat-a");
    let detached = row("detached");
    let git_flat = row("git-flat");
    let gone = row("gone");
    assert!(
        plain.contains(&format!("{icon} plain")),
        "普通顶层项必须在名字左侧显示标记: {plain:?}"
    );
    assert!(
        !parent.contains(icon),
        "父项不得显示普通顶层标记: {parent:?}"
    );
    assert!(
        feat_a.contains("├─ feat-a") && !feat_a.contains(icon),
        "中间子项应保留 ├─ 连接符且不显示圆点: {feat_a:?}"
    );
    assert!(
        detached.contains("└─ detached") && !detached.contains(icon),
        "子项应保留树连接符且不显示圆点: {detached:?}"
    );
    for (needle, conn_ch) in [("feat-a", "├"), ("detached", "└")] {
        let row_line = row(needle);
        let row_index = rows
            .iter()
            .position(|row| row.contains(needle))
            .expect("child row index");
        let row_y = sections.workspaces.y + LIST_HEADER_HEIGHT + row_index as u16;
        let tree_x = sections.workspaces.x
            + char_col(row_line, conn_ch).expect("child tree connector") as u16;
        let child_name_x =
            sections.workspaces.x + char_col(row_line, needle).expect("child name") as u16;
        let tree_cell = &buf[(tree_x, row_y)];
        assert_eq!(
            tree_cell.fg,
            Color::Reset,
            "历史 git worktree 连接符固定暗灰"
        );
        assert!(
            tree_cell.modifier.contains(ratatui::style::Modifier::DIM),
            "历史 git worktree 连接符使用 DIM"
        );
        assert!(
            !tree_cell.modifier.contains(ratatui::style::Modifier::BOLD),
            "历史 git worktree 连接符不得加粗"
        );

        let name_cell = &buf[(child_name_x, row_y)];
        assert_eq!(
            name_cell.fg,
            Color::Cyan,
            "已存在 git worktree 标题使用青色"
        );
        assert!(
            !name_cell.modifier.contains(ratatui::style::Modifier::BOLD),
            "git worktree 标题青色不得加粗"
        );
    }
    assert!(
        git_flat.contains(&format!("{icon} git-flat")),
        "有分支的普通项也必须显示标记: {git_flat:?}"
    );
    assert!(
        gone.contains(&format!("{icon} gone")),
        "路径失效的普通项也必须显示标记: {gone:?}"
    );
    assert_eq!(
        char_col(plain, icon),
        char_col(parent, "▾"),
        "普通顶层标记必须与分组箭头同列"
    );
    let name_col = char_col(plain, "plain");
    assert_eq!(char_col(parent, "repo"), name_col, "父项名字列不位移");
    assert_eq!(
        char_col(git_flat, "git-flat"),
        name_col,
        "有分支项名字列不位移"
    );

    let plain_index = rows
        .iter()
        .position(|row| row.contains("plain"))
        .expect("plain row index");
    let y = sections.workspaces.y + LIST_HEADER_HEIGHT + plain_index as u16;
    let x = sections.workspaces.x + char_col(plain, icon).expect("flat item icon") as u16;
    let cell = &buf[(x, y)];
    assert_eq!(cell.fg, Color::Reset);
    assert!(cell.modifier.contains(ratatui::style::Modifier::DIM));
    assert!(!cell.modifier.contains(ratatui::style::Modifier::BOLD));

    let gone_index = rows
        .iter()
        .position(|row| row.contains("gone"))
        .expect("gone row index");
    let gone_y = sections.workspaces.y + LIST_HEADER_HEIGHT + gone_index as u16;
    let gone_x = sections.workspaces.x + char_col(gone, "gone").expect("gone name") as u16;
    assert_eq!(buf[(gone_x, gone_y)].fg, Color::Red, "失效路径保持红色");
    let gone_icon_x = sections.workspaces.x + char_col(gone, icon).expect("gone icon") as u16;
    assert_eq!(
        buf[(gone_icon_x, gone_y)].fg,
        Color::Red,
        "失效路径标记保持红色"
    );

    // hover 只叠背景：selection 的白色前景不得覆盖显式 Reset + dim。
    state.workspace_history.hover = Some(plain_index);
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw hovered");
    let hovered = terminal.backend().buffer();
    let cell = &hovered[(x, y)];
    assert_eq!(cell.fg, Color::Reset);
    assert!(cell.modifier.contains(ratatui::style::Modifier::DIM));
    assert_eq!(cell.bg, Color::Indexed(240));

    // 子项 hover 保留暗灰连接符与 Cyan 标题前景，并叠加 selection 背景。
    let feat_index = rows
        .iter()
        .position(|row| row.contains("feat-a"))
        .expect("feat-a row index");
    let feat_y = sections.workspaces.y + LIST_HEADER_HEIGHT + feat_index as u16;
    let feat_tree_x =
        sections.workspaces.x + char_col(feat_a, "├").expect("feat-a conn col") as u16;
    let feat_x = sections.workspaces.x + char_col(feat_a, "feat-a").expect("feat-a col") as u16;
    state.workspace_history.hover = Some(feat_index);
    terminal
        .draw(|frame| ui::render(frame, &state, &config))
        .expect("draw hovered child");
    let hovered_child = terminal.backend().buffer();
    assert_eq!(hovered_child[(feat_tree_x, feat_y)].fg, Color::Reset);
    assert!(
        hovered_child[(feat_tree_x, feat_y)]
            .modifier
            .contains(ratatui::style::Modifier::DIM)
    );
    assert_eq!(hovered_child[(feat_tree_x, feat_y)].bg, Color::Indexed(240));
    assert_eq!(hovered_child[(feat_x, feat_y)].fg, Color::Cyan);
    assert_eq!(hovered_child[(feat_x, feat_y)].bg, Color::Indexed(240));
}

#[test]
fn drop_index_clamps_blank_area_to_last_item() {
    let mut state = AppState::demo();
    state.workspace_history.entries = (0..2)
        .map(|index| WorkspaceHistoryEntry {
            name: format!("ws-{index}"),
            path: std::path::PathBuf::from(format!("/tmp/ws-{index}")),
            exists: true,
            name_is_manual: false,
            position: index as i64,
            trusted: true,
            git: None,
            remote_host_id: None,
        })
        .collect();
    state.workspace_history.mode = WorkspaceMode::History;
    let config = crate::ui::test_support::desktop_config();
    let view = ui::layout::compute(
        Rect::new(0, 0, 100, 30),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let sections =
        ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let last_row = sections.workspaces.bottom().saturating_sub(1);
    assert_eq!(
        workspace_history_drop_index(&view, &state, last_row),
        Some(1),
        "列表条目少于视口时，末尾空白应吸附到最后一条"
    );
}

#[test]
fn group_toggle_is_disabled_while_searching() {
    let mut state = AppState::demo();
    let repo = std::path::PathBuf::from("/repo");
    let child = repo.join(".worktrees/feat");
    state.workspace_history.entries = vec![
        WorkspaceHistoryEntry {
            name: "repo".into(),
            path: repo.clone(),
            exists: true,
            name_is_manual: false,
            position: 0,
            trusted: true,
            git: Some(crate::app::state::WorkspaceGit {
                repo_root: repo.clone(),
                checkout_path: repo,
                is_linked: false,
                branch: Some("dev".into()),
                main_branch: Some("dev".into()),
            }),
            remote_host_id: None,
        },
        WorkspaceHistoryEntry {
            name: "feat".into(),
            path: child.clone(),
            exists: true,
            name_is_manual: false,
            position: 1,
            trusted: true,
            git: Some(crate::app::state::WorkspaceGit {
                repo_root: std::path::PathBuf::from("/repo"),
                checkout_path: child,
                is_linked: true,
                branch: Some("feat".into()),
                main_branch: Some("dev".into()),
            }),
            remote_host_id: None,
        },
    ];
    state.workspace_history.mode = WorkspaceMode::History;
    let config = crate::ui::test_support::desktop_config();
    let view = ui::layout::compute(
        Rect::new(0, 0, 100, 30),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let sections =
        ui::layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let row = sections.workspaces.y + LIST_HEADER_HEIGHT;
    assert_eq!(
        workspace_history_group_toggle_at(&view, &state, sections.workspaces.x + 2, row),
        Some(0)
    );

    state.workspace_history.search.insert_str("feat");
    assert_eq!(
        workspace_history_group_toggle_at(&view, &state, sections.workspaces.x + 2, row),
        None,
        "搜索态匹配项强制展开，折叠箭头不响应"
    );
}

#[test]
fn narrow_sidebar_truncates_title_before_buttons_and_renders_buttons_at_short_height() {
    let state = AppState::demo();

    // P1-2: 窄宽 11/12/14/15/16 时 Workspaces 标题必须让位于 [≡] 并至少保留 1 格 `─`，绝不覆写重叠。
    for width in [11u16, 12, 14, 15, 16] {
        let area = Rect::new(0, 0, width, 10);
        let mut terminal = Terminal::new(TestBackend::new(width, 10)).expect("terminal");
        terminal
            .draw(|frame| {
                super::super::render(frame, area, &state);
            })
            .expect("draw narrow sidebar");
        let buf = terminal.backend().buffer();
        let top: String = (0..width).map(|x| buf[(x, 0)].symbol()).collect();
        assert!(
            top.ends_with("─[≡]┐"),
            "width={width}: 标题与 [≡] 之间必须至少留 1 格 `─`: {top:?}"
        );

        // P2-4: width == 11 时放不下 `Agents` + `─` + `[▼]` 必须省略标题；width >= 12 时 `Agents` 后紧跟 `─`。
        if let Some(sections) = ui::layout::sidebar_sections(area, false) {
            let div: String = (0..width)
                .map(|x| buf[(x, sections.divider.y)].symbol())
                .collect();
            assert!(
                div.starts_with('├') && div.ends_with('┤'),
                "width={width}: Agents 分割线外框衔接符: {div:?}"
            );
            let btn = super::super::agents_button_area(area, sections.divider);
            assert_eq!(
                buf[(btn.x - 1, sections.divider.y)].symbol(),
                "─",
                "width={width}: Agents 标题与 [▼] 之间必须保留 1 格 `─`: {div:?}"
            );
            if width == 11 {
                assert!(
                    !div.contains("Agents"),
                    "width=11 放不下 `Agents` + `─` + `[▼]` 时应省略标题避免紧贴: {div:?}"
                );
            } else {
                assert!(
                    div.starts_with("├Agents─"),
                    "width={width}: Agents 标题完整显示且后接横线: {div:?}"
                );
            }
        }
    }

    // P1-2: height == 3 时 sidebar_sections 为 None，但顶边框按钮仍须渲染与命中一致（无幽灵按钮）。
    let short_area = Rect::new(0, 0, 24, 3);
    let mut short_term = Terminal::new(TestBackend::new(24, 3)).expect("terminal");
    short_term
        .draw(|frame| {
            super::super::render(frame, short_area, &state);
        })
        .expect("draw short sidebar");
    let short_buf = short_term.backend().buffer();
    let short_top: String = (0..24).map(|x| short_buf[(x, 0)].symbol()).collect();
    assert!(
        short_top.contains("[+]") && short_top.contains("[≡]"),
        "height=3 时顶边框命中按钮必须真实渲染: {short_top:?}"
    );
}
