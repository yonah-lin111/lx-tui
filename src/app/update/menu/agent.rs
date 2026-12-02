//! 侧栏 Agents 分区右键菜单构建与动作执行。

use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::state::{AppState, Workspace};
use crate::tiling::PaneId;

use super::super::agent_title::{
    agent_title_prompt, open_agent_title_dialog, remove_agent_title, sync_agent_target_with_prompt,
};
use super::super::bind_session::{open_bind_session_dialog, unbind_agent_session};
use super::super::new_agent::open_new_agent_dialog;
use super::super::workspace::create_tab;
use super::{close_pane, close_tab};

/// 打开 Agents 条目右键菜单：
/// `New agent` / `Restart` / `Bind session` / 可选 `Unbind session` / `Edit title`
/// / 可选 `Sync prompt` / 可选 `Unbind recent` or `Remove title` / `Close`。
pub fn open_agent_menu(state: &mut AppState, index: usize, anchor: (u16, u16)) {
    let Some(entry) = state.agent_entries().get(index).copied() else {
        return;
    };
    state.agent_scroll_drag = None;
    let workspace = state.active_workspace;
    let prompt_target =
        agent_title_prompt(state, workspace, entry.tab_index, entry.pane_id, entry.kind);
    let panel_loaded = state
        .workspaces
        .get(workspace)
        .is_some_and(|ws| ws.prompt_panel.loaded);
    let bound = if panel_loaded {
        prompt_target.is_some()
    } else {
        state.agent_title_has_binding(entry.pane_id, entry.kind)
    };
    let mut commands = vec![MenuCommand::NewAgent];
    // 已退出保留条目不再记住旧 Agent 身份，也不提供 Restart 或按旧 Agent 种类拉会话的 Bind session。
    if !entry.exited {
        commands.push(MenuCommand::RestartAgent);
        commands.push(MenuCommand::BindAgentSession);
    }
    if entry.has_session {
        commands.push(MenuCommand::UnbindAgentSession);
    }
    if state
        .workspaces
        .get(workspace)
        .is_some_and(|ws| ws.git.is_some())
    {
        commands.push(MenuCommand::BindAgentWorktree);
    }
    if entry.has_worktree {
        commands.push(MenuCommand::OpenAgentWorktree);
        commands.push(MenuCommand::CopyAgentWorktreePath);
        commands.push(MenuCommand::UnbindAgentWorktree);
    }
    commands.push(MenuCommand::EditAgentTitle);
    if prompt_target.is_some() {
        commands.push(MenuCommand::SyncBoundPrompt);
    }
    if state
        .agent_title_override(entry.pane_id, entry.kind)
        .is_some()
    {
        commands.push(MenuCommand::RemoveAgentTitle);
    }
    commands.push(MenuCommand::CloseAgent);
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::Agent {
            workspace,
            tab: entry.tab_index,
            pane: entry.pane_id,
            kind: entry.kind,
            bound,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开 Agents 列表空白区域的右键菜单：只提供 `New agent`（远程工作区禁用）。
pub fn open_agents_blank_menu(state: &mut AppState, workspace: usize, anchor: (u16, u16)) {
    if state
        .workspaces
        .get(workspace)
        .is_some_and(Workspace::is_remote)
    {
        return;
    }
    state.agent_scroll_drag = None;
    state.agent_hover = None;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::AgentsBlank { workspace },
        commands: vec![MenuCommand::NewAgent],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 分派 Agents 右键菜单命令。
pub(super) fn activate_agent_menu(
    state: &mut AppState,
    command: MenuCommand,
    target: OverlayTarget,
) -> bool {
    match (command, target) {
        (
            MenuCommand::NewAgent,
            OverlayTarget::Agent { workspace, .. } | OverlayTarget::AgentsBlank { workspace },
        ) => {
            open_new_agent_dialog(state, workspace);
            true
        }
        (
            MenuCommand::RestartAgent,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            if state
                .pane_anywhere(pane)
                .is_some_and(|target| target.agent.is_some())
            {
                super::super::pane::restart_terminal_agent(state, workspace, tab, pane, kind);
            }
            true
        }
        (
            MenuCommand::BindAgentSession,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            if state
                .pane_anywhere(pane)
                .is_some_and(|target| target.agent.is_some())
            {
                open_bind_session_dialog(state, workspace, tab, pane, kind);
            }
            true
        }
        (
            MenuCommand::UnbindAgentSession,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            unbind_agent_session(state, workspace, tab, pane, kind);
            true
        }
        (
            MenuCommand::BindAgentWorktree,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            super::super::agent_worktree::open_bind_worktree_dialog(
                state, workspace, tab, pane, kind,
            );
            true
        }
        (
            MenuCommand::UnbindAgentWorktree,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            super::super::agent_worktree::unbind_agent_worktree(state, workspace, tab, pane, kind);
            true
        }
        (
            MenuCommand::OpenAgentWorktree,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            super::super::agent_worktree::open_bound_agent_worktree(
                state, workspace, tab, pane, kind,
            );
            true
        }
        (
            MenuCommand::CopyAgentWorktreePath,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            super::super::agent_worktree::copy_bound_agent_worktree_path(
                state, workspace, tab, pane, kind,
            );
            true
        }
        (
            MenuCommand::SyncBoundPrompt,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            sync_agent_target_with_prompt(state, workspace, tab, pane, kind);
            true
        }
        (
            MenuCommand::RemoveAgentTitle,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            remove_agent_title(state, workspace, tab, pane, kind);
            true
        }
        (
            MenuCommand::EditAgentTitle,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            open_agent_title_dialog(state, workspace, tab, pane, kind);
            true
        }
        (
            MenuCommand::CloseAgent,
            OverlayTarget::Agent {
                workspace,
                tab,
                pane,
                kind,
                ..
            },
        ) => {
            close_agent(state, workspace, tab, pane, kind);
            true
        }
        _ => false,
    }
}

/// 关闭一个 Agents 条目。执行前再次确认目标仍存在，避免菜单打开期间
/// Agent 退出/会话切换导致误关。
fn close_agent(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: crate::detect::AgentKind,
) {
    if state.active_workspace != workspace
        || !state
            .agent_entries()
            .iter()
            .any(|entry| entry.tab_index == tab && entry.pane_id == pane && entry.kind == kind)
    {
        return;
    }
    close_terminal_agent(state, workspace, tab, pane);
}

/// 关闭终端 Agent：多窗格只删窗格；唯一窗格删标签；唯一标签先建空白标签再删旧标签。
/// 工作区始终保留至少一个标签。
fn close_terminal_agent(state: &mut AppState, workspace: usize, tab: usize, pane: PaneId) {
    let Some(pane_count) = state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.tabs.get(tab))
        .map(|tab_state| tab_state.layout.pane_ids().len())
    else {
        return;
    };
    let Some(tab_count) = state
        .workspaces
        .get(workspace)
        .map(|workspace| workspace.tabs.len())
    else {
        return;
    };
    if pane_count > 1 {
        close_pane(state, workspace, tab, pane);
    } else if tab_count > 1 {
        close_tab(state, workspace, tab);
    } else {
        create_tab(state);
        close_tab(state, workspace, tab);
    }
}
