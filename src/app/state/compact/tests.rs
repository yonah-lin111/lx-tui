use super::*;
use crate::app::state::{FocusedContainer, RightTab};
use crate::app::update;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn set_agent(state: &mut AppState, workspace: usize, agent_state: AgentState) {
    let pane = state.workspaces[workspace]
        .tabs
        .first()
        .and_then(|tab| tab.root_pane());
    let Some(pane) = pane else {
        return;
    };
    if let Some(target) = state.workspaces[workspace]
        .tabs
        .first_mut()
        .and_then(|tab| tab.pane_mut(pane))
    {
        target.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Claude,
            state: agent_state,
            title: None,
        });
    }
}

#[test]
fn compact_panel_follows_focus() {
    let mut state = AppState::demo();
    assert_eq!(state.compact_panel(), None);
    state.set_focus(FocusedContainer::Sidebar);
    assert_eq!(state.compact_panel(), Some(CompactPanel::Left));
    state.set_focus(FocusedContainer::Prompt);
    assert_eq!(state.compact_panel(), Some(CompactPanel::Right));
    state.set_focus(FocusedContainer::Todo);
    assert_eq!(state.compact_panel(), Some(CompactPanel::Right));
    state.right_tab = RightTab::Todo;
    assert_eq!(state.right_tab, RightTab::Todo);
}

#[test]
fn agent_entries_stay_in_active_workspace() {
    let mut state = AppState::demo();
    set_agent(&mut state, 0, AgentState::Working);
    assert_eq!(state.agent_entries().len(), 1);

    update::create_workspace(&mut state);
    assert_eq!(state.active_workspace, 1);
    assert!(state.agent_entries().is_empty());
    assert_eq!(state.agent_entries_for_workspace(0).len(), 1);
}

#[test]
fn workspace_own_agent_status_respects_priority_and_ignores_exited() {
    use crate::app::state::{AgentTitleOverride, Workspace};

    let mut state = AppState::demo();
    // 纯 Shell 工作区无状态标识。
    assert_eq!(state.workspace_own_agent_status(0), None);

    // 仅含已退出保留态 Agent 的工作区仍返回 None（即使 agent_done_unread 为 true）。
    let p0 = state.workspaces[0].tabs[0].root_pane().expect("p0");
    if let Some(pane) = state.workspaces[0].tabs[0].pane_mut(p0) {
        pane.terminal_agent_exited = true;
        pane.terminal_agent_title = Some((
            AgentKind::Claude,
            AgentTitleOverride::custom("Exited Claude"),
        ));
    }
    state.workspaces[0].agent_done_unread = true;
    assert_eq!(state.workspace_own_agent_status(0), None);

    // 新增一个存活 Agent：测试 Idle -> DoneUnread -> Working -> Blocked 优先级。
    let mut ws = Workspace::single_terminal("ws1".to_string(), None);
    let t1 = crate::app::state::Tab::single_terminal();
    let p_extra = t1.root_pane().expect("p_extra");
    ws.tabs.push(t1);
    state.workspaces.push(ws);

    set_agent(&mut state, 1, AgentState::Idle);
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::Idle)
    );

    state.workspaces[1].agent_done_unread = true;
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::DoneUnread)
    );

    if let Some(pane) = state.workspaces[1].tabs[1].pane_mut(p_extra) {
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
    }
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::Working)
    );

    set_agent(&mut state, 1, AgentState::Blocked);
    assert_eq!(
        state.workspace_own_agent_status(1),
        Some(WorkspaceAgentStatus::Blocked)
    );
}

#[test]
fn workspace_row_and_display_status_aggregate_collapsed_parent_excluding_active_child() {
    use std::path::PathBuf;

    use crate::app::state::{Workspace, WorkspaceGit};

    let repo_root = PathBuf::from("/tmp/repo-status-agg");
    let mut state = AppState::demo();
    state.workspaces[0] = Workspace::single_terminal("repo".to_string(), Some(repo_root.clone()));
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: Some("main".to_string()),
        main_branch: Some("main".to_string()),
    });

    let mut child1 = Workspace::single_terminal("feat-1".to_string(), Some(repo_root.join("wt1")));
    child1.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.join("wt1"),
        is_linked: true,
        branch: Some("feat-1".to_string()),
        main_branch: Some("main".to_string()),
    });
    let mut child2 = Workspace::single_terminal("feat-2".to_string(), Some(repo_root.join("wt2")));
    child2.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.join("wt2"),
        is_linked: true,
        branch: Some("feat-2".to_string()),
        main_branch: Some("main".to_string()),
    });
    state.workspaces.push(child1);
    state.workspaces.push(child2);

    set_agent(&mut state, 0, AgentState::Idle);
    set_agent(&mut state, 1, AgentState::Working);
    set_agent(&mut state, 2, AgentState::Blocked);

    // 展开态：父项与各子项只展示自身状态。
    assert_eq!(
        state.workspace_display_agent_status(0),
        Some(WorkspaceAgentStatus::Idle)
    );
    assert_eq!(
        state.workspace_display_agent_status(1),
        Some(WorkspaceAgentStatus::Working)
    );
    assert_eq!(
        state.workspace_display_agent_status(2),
        Some(WorkspaceAgentStatus::Blocked)
    );

    // 折叠态且父项激活（两子项均隐藏）：父项聚合到最高优先级 Blocked。
    state.collapsed_groups.push(repo_root.clone());
    state.active_workspace = 0;
    assert_eq!(
        state.workspace_display_agent_status(0),
        Some(WorkspaceAgentStatus::Blocked)
    );

    // 折叠态且 child2 激活（child2 在列表仍单独可见，只有 child1 隐藏）：
    // 父项仅聚合父项(Idle) + child1(Working) = Working，不重复并入已单独显示的 child2(Blocked)。
    state.active_workspace = 2;
    assert_eq!(
        state.workspace_display_agent_status(0),
        Some(WorkspaceAgentStatus::Working)
    );
    assert_eq!(
        state.workspace_display_agent_status(2),
        Some(WorkspaceAgentStatus::Blocked)
    );
    assert_eq!(
        state.workspace_row_agent_status(0, Some(&repo_root)),
        Some(WorkspaceAgentStatus::Working)
    );
}
