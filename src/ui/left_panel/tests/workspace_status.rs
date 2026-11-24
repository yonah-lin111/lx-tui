use std::path::PathBuf;

use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use unicode_width::UnicodeWidthStr;

use super::*;
use crate::app::state::WorkspaceMode;
use crate::app::tooltip::TooltipTarget;
use crate::git::WorktreeEntry;
use crate::ui;

fn set_ws_agent(state: &mut AppState, ws_idx: usize, kind: AgentKind, agent_state: AgentState) {
    let pane = state.workspaces[ws_idx].root_pane().expect("root pane");
    state.pane_mut_anywhere(pane).expect("pane exists").agent =
        Some(agent_snapshot(kind, agent_state));
}

fn push_terminal_ws(state: &mut AppState, name: &str, agent: Option<AgentState>) -> usize {
    state
        .workspaces
        .push(Workspace::single_terminal(name.to_string(), None));
    let idx = state.workspaces.len() - 1;
    if let Some(agent_state) = agent {
        set_ws_agent(state, idx, AgentKind::Codex, agent_state);
    }
    idx
}

fn content_rect(state: &AppState, screen: Rect) -> Rect {
    let view = layout::compute(
        screen,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    workspace_list_content(&view, state).expect("workspace content rect")
}

fn render_with_screen(state: &AppState, screen: Rect) -> ratatui::buffer::Buffer {
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(screen.width, screen.height)).expect("test backend");
    terminal
        .draw(|frame| ui::render(frame, state, &config))
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn row_text(buf: &ratatui::buffer::Buffer, content: Rect, row_offset: u16) -> String {
    let y = content.y + row_offset;
    let mut out = String::new();
    let mut x = content.x;
    while x < content.right() {
        let sym = buf[(x, y)].symbol();
        out.push_str(sym);
        x += u16::try_from(sym.width().max(1)).expect("symbol width");
    }
    out
}

#[test]
fn renders_four_workspace_agent_statuses_at_far_right() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "ws-blocked".to_string();
    set_ws_agent(&mut state, 0, AgentKind::Claude, AgentState::Blocked);

    push_terminal_ws(&mut state, "ws-working", Some(AgentState::Working));
    let done_idx = push_terminal_ws(&mut state, "ws-done", Some(AgentState::Idle));
    state.workspaces[done_idx].agent_done_unread = true;
    push_terminal_ws(&mut state, "ws-idle", Some(AgentState::Idle));

    let screen = Rect::new(0, 0, 100, 24);
    let content = content_rect(&state, screen);
    let buf = render_with_screen(&state, screen);
    let icon_x = content.right() - 1;

    let cases = [
        (0u16, text::AGENT_STATUS_DOT, Color::Yellow, true),
        (1u16, text::AGENT_STATUS_DOT, Color::Green, true),
        (2u16, text::WORKSPACE_AGENT_DONE_ICON, Color::Green, true),
        (3u16, text::AGENT_STATUS_RING, Color::Reset, false),
    ];
    for (row, expected_sym, expected_fg, expect_bold) in cases {
        let y = content.y + row;
        let cell = &buf[(icon_x, y)];
        assert_eq!(cell.symbol(), expected_sym, "row {row} icon");
        assert_eq!(cell.fg, expected_fg, "row {row} fg");
        assert_eq!(
            cell.modifier.contains(Modifier::BOLD),
            expect_bold,
            "row {row} bold"
        );
        if !expect_bold {
            assert!(
                cell.modifier.contains(Modifier::DIM),
                "idle ring should be dim"
            );
        }
        assert_eq!(
            buf[(icon_x - 1, y)].symbol(),
            " ",
            "row {row} must keep at least 1 gap column before status icon"
        );
    }
}

#[test]
fn shell_exited_unopened_and_history_show_no_status_icon() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main-shell".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));

    let exited_idx = push_terminal_ws(&mut state, "exited-only", None);
    let exited_pane = state.workspaces[exited_idx]
        .root_pane()
        .expect("exited pane");
    {
        let pane = state.pane_mut_anywhere(exited_pane).expect("exited pane");
        pane.terminal_agent_exited = true;
        pane.terminal_agent_title =
            Some((AgentKind::Codex, AgentTitleOverride::custom("Exited Codex")));
    }

    state.repo_worktrees.insert(
        PathBuf::from("/repo"),
        vec![
            WorktreeEntry {
                path: PathBuf::from("/repo"),
                branch: Some("main".to_string()),
                is_bare: false,
            },
            WorktreeEntry {
                path: PathBuf::from("/repo/.worktrees/unopened"),
                branch: Some("feature/unopened".to_string()),
                is_bare: false,
            },
        ],
    );
    state.shown_git_worktrees.push(PathBuf::from("/repo"));

    let screen = Rect::new(0, 0, 100, 24);
    let view = layout::compute(
        screen,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let content = content_rect(&state, screen);
    let buf = render_with_screen(&state, screen);
    for row in 0..3u16 {
        let sym = buf[(content.right() - 1, content.y + row)].symbol();
        assert!(
            sym != text::AGENT_STATUS_DOT
                && sym != text::AGENT_STATUS_RING
                && sym != text::WORKSPACE_AGENT_DONE_ICON,
            "row {row} without live agent must not render status icon, got {sym:?}"
        );
    }
    assert!(workspace_status_targets(&view, &state).is_empty());

    // History 模式下不产出任何工作区状态 Tooltip 目标。
    state.workspace_history.mode = WorkspaceMode::History;
    assert!(workspace_status_targets(&view, &state).is_empty());
}

#[test]
fn right_alignment_and_cjk_truncation_preserve_prefix_index_star_and_status_icon() {
    let mut state = AppState::demo();
    state.sidebar_width = 24;
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));

    push_git_workspace(
        &mut state,
        "dup-1",
        "/repo/.worktrees/dup1",
        git_info(
            "/repo",
            "/repo/.worktrees/dup1",
            true,
            Some("中文分支非常长的名称测试截断"),
        ),
    );
    push_git_workspace(
        &mut state,
        "dup-2",
        "/repo/.worktrees/dup2",
        git_info(
            "/repo",
            "/repo/.worktrees/dup2",
            true,
            Some("中文分支非常长的名称测试截断"),
        ),
    );
    state.workspaces[2].is_initial = true;
    state.workspaces[2].agent_done_unread = true;
    set_ws_agent(&mut state, 2, AgentKind::Lx, AgentState::Idle);

    let screen = Rect::new(0, 0, 100, 24);
    let content = content_rect(&state, screen);
    let buf = render_with_screen(&state, screen);
    let line = row_text(&buf, content, 2);
    assert!(line.starts_with("    └─ "), "keeps tree prefix: {line:?}");
    assert!(
        line.contains("… 2 *"),
        "truncates CJK name while keeping duplicate index and initial star: {line:?}"
    );
    assert!(
        line.ends_with(&format!(" {}", text::WORKSPACE_AGENT_DONE_ICON)),
        "keeps gap and status icon at right edge: {line:?}"
    );
    assert_eq!(line.width(), usize::from(content.width));

    // 极端窄宽（不足 prefix + index + initial + 2）隐藏状态图标，且 Tooltip 同步不产出锚点。
    let narrow_panel = Rect::new(0, 0, 14, 24);
    let mut narrow_view = layout::compute(
        screen,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    narrow_view.left_panel = narrow_panel;
    let narrow_content = workspace_list_content(&narrow_view, &state).expect("narrow content");
    assert_eq!(narrow_content.width, 12);
    let mut narrow_term =
        RatatuiTerminal::new(TestBackend::new(narrow_panel.width, narrow_panel.height))
            .expect("narrow terminal");
    narrow_term
        .draw(|frame| {
            super::super::render(frame, narrow_panel, &state);
        })
        .expect("draw narrow panel");
    let narrow_line = row_text(narrow_term.backend().buffer(), narrow_content, 2);
    assert!(
        !narrow_line.contains(text::WORKSPACE_AGENT_DONE_ICON),
        "ultra-narrow row omits status icon: {narrow_line:?}"
    );
    assert!(
        !workspace_status_targets(&narrow_view, &state)
            .iter()
            .any(|(ws, _)| *ws == 2),
        "ultra-narrow row must not register ghost tooltip anchor"
    );
}

#[test]
fn hover_preserves_status_icon_fg_and_adds_selection_bg() {
    let mut state = AppState::demo();
    set_ws_agent(&mut state, 0, AgentKind::Claude, AgentState::Blocked);
    push_terminal_ws(&mut state, "ws-work", Some(AgentState::Working));
    let done_idx = push_terminal_ws(&mut state, "ws-done", Some(AgentState::Idle));
    state.workspaces[done_idx].agent_done_unread = true;
    push_terminal_ws(&mut state, "ws-idle", Some(AgentState::Idle));

    let screen = Rect::new(0, 0, 100, 24);
    let content = content_rect(&state, screen);
    let icon_x = content.right() - 1;

    for (ws_idx, expected_fg, expect_bold, expect_dim) in [
        (0usize, Color::Yellow, true, false),
        (1usize, Color::Green, true, false),
        (2usize, Color::Green, true, false),
        (3usize, Color::Indexed(255), false, true),
    ] {
        state.workspace_hover = Some(ws_idx);
        let buf = render_with_screen(&state, screen);
        let cell = &buf[(icon_x, content.y + ws_idx as u16)];
        assert_eq!(cell.bg, Color::Indexed(240), "ws {ws_idx} hover bg");
        assert_eq!(cell.fg, expected_fg, "ws {ws_idx} hover fg");
        assert_eq!(cell.modifier.contains(Modifier::BOLD), expect_bold);
        assert_eq!(cell.modifier.contains(Modifier::DIM), expect_dim);
    }
}

#[test]
fn collapsed_git_parent_aggregates_hidden_child_status_and_expanded_separates() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    set_ws_agent(&mut state, 0, AgentKind::Lx, AgentState::Idle);

    push_git_workspace(
        &mut state,
        "hidden-working",
        "/repo/.worktrees/wt1",
        git_info("/repo", "/repo/.worktrees/wt1", true, Some("feat/working")),
    );
    set_ws_agent(&mut state, 1, AgentKind::Codex, AgentState::Working);

    push_git_workspace(
        &mut state,
        "active-blocked",
        "/repo/.worktrees/wt2",
        git_info("/repo", "/repo/.worktrees/wt2", true, Some("feat/blocked")),
    );
    set_ws_agent(&mut state, 2, AgentKind::Claude, AgentState::Blocked);
    state.active_workspace = 2;

    let screen = Rect::new(0, 0, 100, 24);
    let content = content_rect(&state, screen);
    let icon_x = content.right() - 1;

    // 展开态：父项自身 Idle（灰 ○）、子项 1 Working（绿 ●）、激活子项 2 Blocked（黄 ●）。
    let expanded = render_with_screen(&state, screen);
    assert_eq!(
        expanded[(icon_x, content.y)].symbol(),
        text::AGENT_STATUS_RING
    );
    assert_eq!(expanded[(icon_x, content.y)].fg, Color::Reset);
    assert_eq!(
        expanded[(icon_x, content.y + 1)].symbol(),
        text::AGENT_STATUS_DOT
    );
    assert_eq!(expanded[(icon_x, content.y + 1)].fg, Color::Green);
    assert_eq!(
        expanded[(icon_x, content.y + 2)].symbol(),
        text::AGENT_STATUS_DOT
    );
    assert_eq!(expanded[(icon_x, content.y + 2)].fg, Color::Yellow);

    // 折叠态：仅隐藏子项 1（Working）聚合到父项（绿 ●），激活子项 2 仍独立展示（黄 ●）。
    state.collapsed_groups.push(PathBuf::from("/repo"));
    let collapsed = render_with_screen(&state, screen);
    assert_eq!(
        collapsed[(icon_x, content.y)].symbol(),
        text::AGENT_STATUS_DOT
    );
    assert_eq!(
        collapsed[(icon_x, content.y)].fg,
        Color::Green,
        "collapsed parent aggregates hidden child (Working), excluding visible active child (Blocked)"
    );
    assert_eq!(
        collapsed[(icon_x, content.y + 1)].symbol(),
        text::AGENT_STATUS_DOT
    );
    assert_eq!(collapsed[(icon_x, content.y + 1)].fg, Color::Yellow);
}

#[test]
fn tooltip_targets_hit_status_icon_cell_and_return_english_hints() {
    let mut state = AppState::demo();
    set_ws_agent(&mut state, 0, AgentKind::Claude, AgentState::Blocked);
    push_terminal_ws(&mut state, "ws-working", Some(AgentState::Working));
    let done_idx = push_terminal_ws(&mut state, "ws-done", Some(AgentState::Idle));
    state.workspaces[done_idx].agent_done_unread = true;
    push_terminal_ws(&mut state, "ws-idle", Some(AgentState::Idle));
    push_terminal_ws(&mut state, "ws-shell", None);

    let screen = Rect::new(0, 0, 100, 24);
    let view = layout::compute(
        screen,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    );
    let content = content_rect(&state, screen);
    let icon_x = content.right() - 1;

    let expected = [
        (0usize, "Agent blocked"),
        (1usize, "Agent working"),
        (2usize, "Agent done"),
        (3usize, "Agent idle"),
    ];
    for (ws_idx, hint) in expected {
        let y = content.y + ws_idx as u16;
        let hit = ui::tooltip::target_at(&view, &state, screen, icon_x, y);
        assert_eq!(hit, Some(TooltipTarget::WorkspaceAgentStatus(ws_idx)));
        assert_eq!(text::tooltip_hint(hit.expect("hit"), &state), hint);
        assert_eq!(
            ui::tooltip::target_at(&view, &state, screen, content.x + 4, y),
            None,
            "title columns must not trigger status tooltip"
        );
    }

    // 纯 shell 行最右侧不命中 tooltip。
    assert_eq!(
        ui::tooltip::target_at(&view, &state, screen, icon_x, content.y + 4),
        None
    );

    // 滚动偏移同步：scroll = 1 后，第 0 行视图映射到 ws 1。
    state.workspace_scroll = 1;
    assert_eq!(
        ui::tooltip::target_at(&view, &state, screen, icon_x, content.y),
        Some(TooltipTarget::WorkspaceAgentStatus(1))
    );
}
