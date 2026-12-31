//! 侧栏工作区右侧状态徽标（`Blocked` `?` 与 `Working` 盲文 loading）单元测试。

use std::path::PathBuf;

use super::*;
use crate::app::state::{WorkspaceAgentBadge, WorkspaceRemote};

fn workspace_row_text_and_last_cell(
    state: &AppState,
    row_offset: u16,
) -> (String, (String, Color)) {
    let view = view_for(state);
    let sections =
        layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let buffer = render_buffer(state);
    let y = sections.workspaces.y + row_offset;
    let start = sections.workspaces.x;
    let end = sections.workspaces.x + sections.workspaces.width;
    let mut row = String::new();
    for x in start..end {
        row.push_str(buffer[(x, y)].symbol());
    }
    let last_cell = &buffer[(end - 1, y)];
    (row, (last_cell.symbol().to_string(), last_cell.fg))
}

#[test]
fn working_terminal_agent_renders_right_aligned_green_spinner_and_advances_frames() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "app".to_string();
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    assert_eq!(
        state.workspace_agent_badge(0),
        Some(WorkspaceAgentBadge::Working)
    );
    assert!(state.has_working_workspace_badge());

    let (row0, (last0, fg0)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last0, text::chat::SESSION_RUNNING_FRAMES[0]);
    assert_eq!(fg0, Color::Green);
    // 名称与最右侧状态符之间有留白（非紧贴文字）。
    assert!(
        row0.contains("app  "),
        "expected padding before badge: {row0:?}"
    );

    assert!(update::advance_sidebar_loading(&mut state));
    assert_eq!(state.sidebar_loading_frame, 1);
    let (_, (last1, fg1)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last1, text::chat::SESSION_RUNNING_FRAMES[1]);
    assert_eq!(fg1, Color::Green);

    // 侧栏折叠时不推进帧。
    state.sidebar_collapsed = true;
    assert!(!update::advance_sidebar_loading(&mut state));
    assert_eq!(state.sidebar_loading_frame, 1);
}

#[test]
fn blocked_badge_takes_priority_over_working_and_aligns_right() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "demo".to_string();
    let first_pane = state.active_tab().layout.focus();
    update::create_tab(&mut state);
    let second_pane = state.active_tab().layout.focus();

    state.workspaces[0].tabs[0]
        .pane_mut(first_pane)
        .expect("first pane")
        .agent = Some(agent_snapshot(AgentKind::Claude, AgentState::Working));
    state.workspaces[0].tabs[1]
        .pane_mut(second_pane)
        .expect("second pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Blocked));

    assert_eq!(
        state.workspace_agent_badge(0),
        Some(WorkspaceAgentBadge::Blocked)
    );
    assert!(!state.has_working_workspace_badge());

    let (row, (last, fg)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last, text::TAB_ASK_MARKER);
    assert_eq!(Some(fg), style::tab_ask_marker().fg);
    assert!(
        row.contains("demo  "),
        "expected right-aligned '?': {row:?}"
    );
}

#[test]
fn collapsed_git_parent_rolls_up_hidden_child_working_and_blocked_badges() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "main".to_string();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    let child_idx = push_git_workspace(
        &mut state,
        "feat-a",
        "/repo/.worktrees/feat-a",
        git_info("/repo", "/repo/.worktrees/feat-a", true, Some("feat-a")),
    );
    let child_pane = state.workspaces[child_idx].tabs[0].layout.focus();
    state.workspaces[child_idx].tabs[0]
        .pane_mut(child_pane)
        .expect("child pane")
        .agent = Some(agent_snapshot(AgentKind::Codex, AgentState::Working));

    // 折叠父组后，子工作区隐藏，Working 徽标应冒泡至父行最右侧。
    update::toggle_workspace_group(&mut state, 0);
    let (_, (last_working, fg_working)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last_working, text::chat::SESSION_RUNNING_FRAMES[0]);
    assert_eq!(fg_working, Color::Green);

    // 若隐藏子项变为 Blocked，父行应升级为 `?`。
    state.workspaces[child_idx].tabs[0]
        .pane_mut(child_pane)
        .expect("child pane")
        .agent = Some(agent_snapshot(AgentKind::Codex, AgentState::Blocked));
    let (_, (last_blocked, fg_blocked)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last_blocked, text::TAB_ASK_MARKER);
    assert_eq!(Some(fg_blocked), style::tab_ask_marker().fg);
}

#[test]
fn narrow_workspace_name_truncates_before_dropping_right_aligned_badge() {
    let mut state = AppState::demo();
    state.sidebar_width = 18;
    state.workspaces[0].name = "very-long-workspace-name-for-truncation".to_string();
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    let (row, (last, fg)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last, text::chat::SESSION_RUNNING_FRAMES[0]);
    assert_eq!(fg, Color::Green);
    assert!(row.contains('…'), "expected truncated name: {row:?}");
}

#[test]
fn remote_workspace_never_emits_agent_badge() {
    let mut state = AppState::demo();
    state.workspaces[0].remote = Some(WorkspaceRemote {
        host_id: "host-1".to_string(),
        display_target: "root@10.0.0.1".to_string(),
        scope_key: PathBuf::from("remote://host-1"),
        host_available: true,
    });
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    assert_eq!(state.workspace_agent_badge(0), None);
    assert!(!state.has_working_workspace_badge());
}

#[test]
fn cjk_workspace_name_truncates_by_display_width_keeping_right_aligned_badge() {
    let mut state = AppState::demo();
    state.sidebar_width = 18;
    // 10 个宽字符 = 20 显示列，远超窄侧栏可用宽度，按列宽截断后最右侧仍必须保留 spinner。
    state.workspaces[0].name = "中文工作区名称很长测试".to_string();
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    let (row, (last, fg)) = workspace_row_text_and_last_cell(&state, 0);
    assert_eq!(last, text::chat::SESSION_RUNNING_FRAMES[0]);
    assert_eq!(fg, Color::Green);
    assert!(row.contains('…'), "expected CJK truncation: {row:?}");
}

#[test]
fn advance_sidebar_loading_pauses_in_history_mode_and_compact_hidden_sidebar() {
    let mut state = AppState::demo();
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    // History 模式下工作区列表不可见，不得推进帧。
    state.workspace_history.mode = WorkspaceMode::History;
    assert!(!state.is_workspace_list_visible());
    assert!(!update::advance_sidebar_loading(&mut state));
    assert_eq!(state.sidebar_loading_frame, 0);

    // 切回 Active，但处于紧凑布局的 Chat 视图（非左栏）时同样不得推进帧。
    state.workspace_history.mode = WorkspaceMode::Active;
    state.compact_restore = Some(crate::app::state::CompactRestore {
        sidebar_collapsed: false,
        prompt_collapsed: false,
        panes_collapsed: false,
    });
    state.set_focus(crate::app::state::FocusedContainer::Panes);
    assert!(!state.is_workspace_list_visible());
    assert!(!update::advance_sidebar_loading(&mut state));

    // 紧凑布局打开左栏（focus == Sidebar）时恢复推进帧。
    state.set_focus(crate::app::state::FocusedContainer::Sidebar);
    assert!(state.is_workspace_list_visible());
    assert!(update::advance_sidebar_loading(&mut state));
    assert_eq!(state.sidebar_loading_frame, 1);
}

#[test]
fn hover_preserves_right_aligned_badge_fg_and_paints_continuous_bg() {
    let mut state = AppState::demo();
    state.workspaces[0].name = "app".to_string();
    state.workspace_hover = Some(0);
    let pane_id = state.active_tab().layout.focus();
    state
        .active_tab_mut()
        .pane_mut(pane_id)
        .expect("pane")
        .agent = Some(agent_snapshot(AgentKind::Lx, AgentState::Working));

    let view = view_for(&state);
    let sections =
        layout::sidebar_sections(view.left_panel, state.agents_collapsed).expect("sections");
    let buffer = render_buffer(&state);
    let y = sections.workspaces.y;
    let last_x = sections.workspaces.x + sections.workspaces.width - 1;
    let pad_cell = &buffer[(last_x - 1, y)];
    let badge_cell = &buffer[(last_x, y)];
    assert_eq!(badge_cell.symbol(), text::chat::SESSION_RUNNING_FRAMES[0]);
    assert_eq!(badge_cell.fg, Color::Green);
    assert_eq!(pad_cell.bg, style::selection().bg.expect("selection bg"));
    assert_eq!(badge_cell.bg, style::selection().bg.expect("selection bg"));
}
