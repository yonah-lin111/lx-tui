use std::path::PathBuf;

use super::*;
use crate::git::WorktreeEntry;

fn wt_entry(path: &str, branch: Option<&str>, is_bare: bool) -> WorktreeEntry {
    WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.map(str::to_string),
        is_bare,
    }
}

fn single_main_with_disk_worktrees() -> AppState {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt_entry("/repo", Some("main"), false),
            wt_entry("/repo/.worktrees/feat", Some("feature/x"), false),
            wt_entry("/repo/.worktrees/notes", Some("worktree/notes"), false),
        ],
    );
    state
}

#[test]
fn main_repo_with_disk_worktrees_defaults_closed_with_default_color_triangle() {
    let state = single_main_with_disk_worktrees();
    let lines = render_lines(&state);
    let buffer = render_buffer(&state);
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections visible");
    let arrow_x = sections.workspaces.x + WORKSPACE_ITEM_INDENT as u16;
    let row0_y = sections.workspaces.y;

    assert!(
        lines[row0_y as usize].contains("▸ main"),
        "存在 linked worktree 的主仓库默认显示折叠三角: {lines:?}"
    );
    assert!(
        !lines[row0_y as usize].contains(text::WORKSPACE_ITEM_ICON),
        "有工作区的父项不显示圆点: {lines:?}"
    );
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("feature/x") || l.contains("notes")),
        "默认关闭时不展开未打开的 worktree: {lines:?}"
    );
    assert_eq!(
        buffer[(arrow_x, row0_y)].fg,
        Color::Reset,
        "未开启展示时小三角用默认字体色"
    );
    assert_eq!(
        workspace_group_toggle_at(&view, &state, arrow_x, row0_y),
        None,
        "未开启列表且无已打开子项时小三角不命中折叠热区"
    );
}

#[test]
fn single_checkout_repo_and_plain_dir_keep_item_icon() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "single-repo".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/single"));
    state.workspaces[0].git = Some(git_info("/single", "/single", false, Some("main")));
    state.repo_worktrees.insert(
        PathBuf::from("/single"),
        vec![wt_entry("/single", Some("main"), false)],
    );
    state
        .workspaces
        .push(Workspace::single_terminal("plain".to_string(), None));

    let lines = render_lines(&state);
    assert!(lines.iter().any(|l| l.contains("• single-repo")));
    assert!(lines.iter().any(|l| l.contains("• plain")));
}

#[test]
fn shown_git_worktrees_renders_blue_triangle_and_gray_unopened_children() {
    let mut state = single_main_with_disk_worktrees();
    state.shown_git_worktrees.push(PathBuf::from("/repo"));

    let lines = render_lines(&state);
    let buffer = render_buffer(&state);
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections visible");
    let arrow_x = sections.workspaces.x + WORKSPACE_ITEM_INDENT as u16;
    let row0_y = sections.workspaces.y;

    assert!(lines[row0_y as usize].contains("▾ main"));
    assert_eq!(
        buffer[(arrow_x, row0_y)].fg,
        Color::Cyan,
        "开启列表后小三角变为蓝色"
    );
    assert!(buffer[(arrow_x, row0_y)].modifier.contains(Modifier::BOLD));

    let feat_row = row0_y + 1;
    let notes_row = row0_y + 2;
    assert!(lines[feat_row as usize].contains("  ├─ feature/x"));
    assert!(lines[notes_row as usize].contains("  └─ notes"));
    assert!(!lines[feat_row as usize].contains(text::WORKSPACE_ITEM_ICON));
    assert!(!lines[notes_row as usize].contains(text::WORKSPACE_ITEM_ICON));

    // 未打开 worktree 整行使用灰色（Reset + DIM）。
    let name_x = sections.workspaces.x + 7;
    assert_eq!(buffer[(name_x, feat_row)].fg, Color::Reset);
    assert!(buffer[(name_x, feat_row)].modifier.contains(Modifier::DIM));

    // 悬停未打开灰项叠高亮底色，但保留暗灰前景。
    state.workspace_unopened_hover = Some(PathBuf::from("/repo/.worktrees/feat"));
    let hovered = render_buffer(&state);
    assert_eq!(hovered[(name_x, feat_row)].bg, Color::Indexed(240));
    assert_eq!(hovered[(name_x, feat_row)].fg, Color::Reset);
    assert!(hovered[(name_x, feat_row)].modifier.contains(Modifier::DIM));

    // 命中测试：unopened 行只命中 workspace_unopened_at，不命中 workspace_item_at。
    assert_eq!(workspace_item_at(&view, &state, name_x, feat_row), None);
    let target = workspace_unopened_at(&view, &state, name_x, feat_row).expect("unopened hit");
    assert_eq!(target.path, PathBuf::from("/repo/.worktrees/feat"));
    assert_eq!(
        workspace_group_toggle_at(&view, &state, arrow_x, row0_y),
        Some(0),
        "开启列表后允许左键点击蓝色小三角折叠"
    );
}

#[test]
fn collapse_state_and_shown_state_are_independent() {
    let mut state = single_main_with_disk_worktrees();
    // 场景 A：开启列表后折叠，小三角保持蓝色、文字折叠隐藏未打开项。
    state.shown_git_worktrees.push(PathBuf::from("/repo"));
    state.collapsed_groups.push(PathBuf::from("/repo"));

    let lines = render_lines(&state);
    let buffer = render_buffer(&state);
    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections visible");
    let arrow_x = sections.workspaces.x + WORKSPACE_ITEM_INDENT as u16;
    let row0_y = sections.workspaces.y;

    assert!(lines[row0_y as usize].contains("▸ main"));
    assert_eq!(buffer[(arrow_x, row0_y)].fg, Color::Cyan);
    assert!(!lines.iter().any(|l| l.contains("feature/x")));

    // 场景 B：未开启列表但存在已打开子项时，小三角保持默认色且可独立折叠。
    state.shown_git_worktrees.clear();
    state.collapsed_groups.clear();
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    let buffer = render_buffer(&state);
    assert_eq!(buffer[(arrow_x, row0_y)].fg, Color::Reset);
    assert_eq!(
        workspace_group_toggle_at(&view, &state, arrow_x, row0_y),
        Some(0)
    );
}

#[test]
fn duplicate_branch_index_spans_opened_and_unopened_worktrees() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat1",
        "/repo/.worktrees/feat1",
        git_info("/repo", "/repo/.worktrees/feat1", true, Some("feature/x")),
    );
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt_entry("/repo", Some("main"), false),
            wt_entry("/repo/.worktrees/feat1", Some("feature/x"), false),
            wt_entry("/repo/.worktrees/feat2", Some("worktree/feature/x"), false),
        ],
    );
    state.shown_git_worktrees.push(PathBuf::from("/repo"));

    let lines = render_lines(&state);
    assert!(lines.iter().any(|l| l.contains("  ├─ feature/x")));
    assert!(lines.iter().any(|l| l.contains("  └─ feature/x 2")));
}

#[test]
fn workspace_drop_index_on_unopened_worktree_targets_group_not_duplicate_main() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "other",
        "/other",
        git_info("/other", "/other", false, Some("main")),
    );
    // 排在后面其它工作区之后的重复主 checkout（非组内成员）。
    push_git_workspace(
        &mut state,
        "main 2",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            wt_entry("/repo", Some("main"), false),
            wt_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
    );
    state.shown_git_worktrees.push(PathBuf::from("/repo"));

    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    // 第 0 行为 main（0），第 1 行为未打开灰项 feat（属于组 0，而不是索引 2 的重复 main 2）。
    assert_eq!(
        workspace_drop_index(&view, &state, sections.workspaces.y + 1),
        Some(0)
    );
}

#[test]
fn opened_git_worktree_connectors_stay_muted_and_names_use_non_bold_cyan() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "notes",
        "/repo/.worktrees/notes",
        git_info("/repo", "/repo/.worktrees/notes", true, Some("notes")),
    );

    let view = view_for(&state);
    let sections = layout::sidebar_sections(view.left_panel, false).expect("sections");
    let lines = render_lines(&state);
    let buf = render_buffer(&state);

    let parent_row = sections.workspaces.y;
    let parent_name_x = sections.workspaces.x + 4;
    // 当前激活且为启动路径的父工作区名称使用柔和灰紫色加粗高亮。
    assert_eq!(buf[(parent_name_x, parent_row)].fg, Color::Indexed(139));
    assert!(
        buf[(parent_name_x, parent_row)]
            .modifier
            .contains(Modifier::BOLD)
    );

    for (offset, conn_ch, name) in [(1u16, "├", "feature/x"), (2u16, "└", "notes")] {
        let y = parent_row + offset;
        let line = &lines[y as usize];
        let conn_x = line[..line.find(conn_ch).expect("connector col")]
            .chars()
            .count() as u16;
        let name_x = line[..line.find(name).expect("name col")].chars().count() as u16;
        let conn_cell = &buf[(conn_x, y)];
        assert_eq!(
            conn_cell.fg,
            Color::Reset,
            "row {offset} connector should stay muted"
        );
        assert!(
            conn_cell.modifier.contains(Modifier::DIM),
            "row {offset} connector should be dim"
        );
        assert!(
            !conn_cell.modifier.contains(Modifier::BOLD),
            "row {offset} connector must not be bold"
        );

        let name_cell = &buf[(name_x, y)];
        assert_eq!(
            name_cell.fg,
            Color::Cyan,
            "row {offset} name should be cyan"
        );
        assert!(
            !name_cell.modifier.contains(Modifier::BOLD),
            "row {offset} name must not be bold"
        );
    }

    // Hover keeps muted connector foreground and Cyan name foreground, adding selection background.
    state.workspace_hover = Some(1);
    let hovered = render_buffer(&state);
    let feat_y = parent_row + 1;
    let feat_conn_x = lines[feat_y as usize]
        [..lines[feat_y as usize].find('├').expect("feat conn col")]
        .chars()
        .count() as u16;
    let feat_name_x = lines[feat_y as usize]
        [..lines[feat_y as usize].find("feature/x").expect("feat col")]
        .chars()
        .count() as u16;
    assert_eq!(hovered[(feat_conn_x, feat_y)].fg, Color::Reset);
    assert!(
        hovered[(feat_conn_x, feat_y)]
            .modifier
            .contains(Modifier::DIM)
    );
    assert_eq!(hovered[(feat_conn_x, feat_y)].bg, Color::Indexed(240));
    assert_eq!(hovered[(feat_name_x, feat_y)].fg, Color::Cyan);
    assert_eq!(hovered[(feat_name_x, feat_y)].bg, Color::Indexed(240));

    // Active initial child keeps ❯ non-cyan, uses soft purple bold startup color, drops `*`, and keeps duplicate suffix N accent().
    state.workspace_hover = None;
    push_git_workspace(
        &mut state,
        "notes 2",
        "/repo/.worktrees/notes-dup",
        git_info("/repo", "/repo/.worktrees/notes-dup", true, Some("notes")),
    );
    state.workspaces[3].is_initial = true;
    state.active_workspace = 3;
    let lines = render_lines(&state);
    let buf = render_buffer(&state);
    let dup_y = parent_row + 3;
    let dup_line = &lines[dup_y as usize];
    assert!(!dup_line.contains('*'), "不再渲染 `*`: {dup_line}");
    let marker_x = dup_line[..dup_line.find("❯").expect("active marker")]
        .chars()
        .count() as u16;
    let name_x = dup_line[..dup_line.find("notes").expect("worktree name")]
        .chars()
        .count() as u16;
    let suffix_x = dup_line[..dup_line.find(" 2").expect("dup suffix")]
        .chars()
        .count() as u16
        + 1;
    assert_eq!(buf[(marker_x, dup_y)].fg, Color::Reset);
    assert_eq!(buf[(name_x, dup_y)].fg, Color::Indexed(139));
    assert!(buf[(name_x, dup_y)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(suffix_x, dup_y)].fg, Color::Cyan);
    assert!(buf[(suffix_x, dup_y)].modifier.contains(Modifier::BOLD));

    // Active non-initial child still uses LightCyan + BOLD.
    state.workspaces[3].is_initial = false;
    let buf_non_initial = render_buffer(&state);
    assert_eq!(buf_non_initial[(name_x, dup_y)].fg, Color::LightCyan);
    assert!(
        buf_non_initial[(name_x, dup_y)]
            .modifier
            .contains(Modifier::BOLD)
    );
}
