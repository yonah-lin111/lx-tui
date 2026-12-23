//! 右键上下文菜单与窗格分割动作。

use std::path::{Path, PathBuf};
use std::time::Instant;

use ratatui::layout::Direction;

mod agent;
mod paste;

pub use agent::{open_agent_menu, open_agents_blank_menu};
pub use paste::{
    open_docs_paste_chip_menu, open_docs_selection_wrap_menu, open_lx_paste_chip_menu,
    open_lx_selection_wrap_menu, open_prompt_paste_chip_menu, open_prompt_selection_wrap_menu,
};

use crate::app::effects::Effect;
use crate::app::overlay::{
    Menu, MenuCommand, Overlay, OverlayTarget, Rename, RenameTarget, TextInput,
};
use crate::app::state::{
    AppState, Pane, PaneKind, PaneView, TodoEditTarget, UnopenedWorktreeTarget, Workspace,
    tab_label,
};
use crate::app::trust::{TrustTrigger, WorktreeOpenAction};
use crate::tiling::PaneId;

use super::agent_title::{open_bound_agent_for_prompt, unbind_agent_for_prompt};
use super::focus_prompt;
use super::new_workspace::open_new_workspace_dialog;
use super::prompt::{
    commit_editing_prompt, copy_page_content, copy_prompt_content, copy_prompt_temp_content,
    create_or_toast_new_page, delete_prompt_folder, delete_prompt_item, delete_prompt_temp,
    edit_prompt_item, edit_prompt_temp, fork_prompt_page, hide_prompt_pages, open_new_folder,
    open_new_prompt, open_prompt_rename, perform_delete_page, rename_prompt_page_title,
    select_prompt_page,
};
use super::selection::clear_selection;
use super::todo::{
    begin_todo_edit, clear_todo_scope_all, clear_todo_scope_completed, commit_todo_edit,
    cycle_todo_priority, enter_todo_scope, focus_todo, group_todo_by_id_with_next,
    move_todo_scope_all_to_global, open_todo_prompt, remove_todo_at, sort_todos, split_todo_by_id,
    unbind_todo_prompt, ungroup_todo_by_id,
};
use super::workspace::{
    close_pane, close_tab, close_workspace, create_tab, create_terminal_in_workspace,
    open_prompt_for_pane, open_prompt_for_workspace, switch_to_workspace_cwd,
};
use super::worktree::{
    open_unopened_worktree_with_action, request_git_refresh, toggle_git_worktrees,
};

/// 打开侧栏未打开（灰色）git worktree 右键菜单：`Open`、`New terminal`、`Open prompt`、`Copy path`。
pub fn open_unopened_worktree_menu(
    state: &mut AppState,
    target: UnopenedWorktreeTarget,
    anchor: (u16, u16),
) {
    state.workspace_scroll_drag = None;
    state.workspace_drag = None;
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::UnopenedWorktree(target),
        commands: vec![
            MenuCommand::OpenWorktree,
            MenuCommand::NewTerminal,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
        ],
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开工作区右键菜单；按「新建/打开 → 切换/导航 → 重命名 → 关闭」排序，仅剩一个工作区时不提供关闭项。
pub fn open_workspace_menu(state: &mut AppState, target: usize, anchor: (u16, u16)) {
    if target >= state.workspaces.len() {
        return;
    }
    // 打开模态时结束可能残留的滚动条拖拽与排序拖拽。
    state.workspace_scroll_drag = None;
    state.workspace_drag = None;
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    let mut commands = vec![MenuCommand::NewTerminal];
    let is_remote = state
        .workspaces
        .get(target)
        .is_some_and(Workspace::is_remote);
    let mut refresh_cwd = None;
    if !is_remote && let Some(workspace) = state.workspaces.get(target) {
        refresh_cwd = workspace.cwd.clone();
        if let Some(git) = workspace.git.as_ref()
            && !git.is_linked
            && state.repo_has_linked_worktrees(&git.repo_root)
        {
            commands.push(if state.is_git_worktrees_shown(&git.repo_root) {
                MenuCommand::HideGitWorktrees
            } else {
                MenuCommand::ShowGitWorktrees
            });
        }
    }
    if let Some(cwd) = refresh_cwd.as_deref() {
        // 异步刷新元数据（非 git 工作区同步复查，以便及时发现外部 `git init` 或新 `git worktree add`）。
        request_git_refresh(state, cwd);
    }
    commands.push(MenuCommand::OpenPrompt);
    if is_remote {
        commands.push(MenuCommand::CopyRemoteTarget);
    } else if state
        .workspaces
        .get(target)
        .is_some_and(|workspace| workspace.cwd.is_some())
    {
        commands.push(MenuCommand::CopyPath);
    }
    commands.push(MenuCommand::RenameWorkspace);
    if state.workspaces.len() > 1 {
        commands.push(MenuCommand::CloseWorkspace);
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::Workspace(target),
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开工作区列表空白区域右键菜单：新建工作区；在历史列表模式下若存在失效条目则追加一键清理项。
pub fn open_workspace_list_menu(state: &mut AppState, anchor: (u16, u16)) {
    state.workspace_scroll_drag = None;
    state.workspace_drag = None;
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.workspace_history.scroll_drag = None;
    state.workspace_history.search_drag = false;
    let mut commands = vec![MenuCommand::NewWorkspace];
    if super::workspace_history::workspace_history_mode(state) {
        state.workspace_history.refresh_existence();
        state
            .workspace_history
            .refresh_remote_availability(&state.remote_config);
        if state.workspace_history.has_missing_entries() {
            commands.push(MenuCommand::DeleteMissingWorkspaces);
        }
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::WorkspaceList,
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开工作区历史列表条目右键菜单：
/// 全部工作区均支持 `[Open, Rename, Delete]`，若存在失效条目则追加 `Delete missing`。
pub fn open_workspace_history_menu(state: &mut AppState, visible_row: usize, anchor: (u16, u16)) {
    state.workspace_history.scroll_drag = None;
    state.workspace_history.search_drag = false;
    state.workspace_history.drag = None;
    state.workspace_history.dragging = false;
    state.workspace_history.drag_moved = false;
    super::workspace_history::select_workspace_history_row(state, visible_row);
    let Some(&entry_index) = state.workspace_history.filtered_indices().get(visible_row) else {
        return;
    };
    state.workspace_history.refresh_existence();
    state
        .workspace_history
        .refresh_remote_availability(&state.remote_config);
    if state.workspace_history.entries.get(entry_index).is_none() {
        return;
    }
    let mut commands = vec![
        MenuCommand::OpenWorkspaceHistory,
        MenuCommand::RenameWorkspace,
        MenuCommand::DeleteWorkspaceHistory,
    ];
    if state.workspace_history.has_missing_entries() {
        commands.push(MenuCommand::DeleteMissingWorkspaces);
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::WorkspaceHistory(entry_index),
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开标签右键菜单；仅剩一个标签时不提供关闭项。
pub fn open_tab_menu(state: &mut AppState, tab: usize, anchor: (u16, u16)) {
    let workspace_index = state.active_workspace;
    let Some(workspace) = state.workspaces.get(workspace_index) else {
        return;
    };
    if tab >= workspace.tabs.len() {
        return;
    }
    state.workspace_scroll_drag = None;
    let mut commands = vec![MenuCommand::NewTab, MenuCommand::RenameTab];
    if workspace.tabs.len() > 1 {
        commands.push(MenuCommand::CloseTab);
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::Tab {
            workspace: workspace_index,
            tab,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 打开窗格右键菜单；按「新建/打开 → 切换/导航 → 重命名 → 关闭」排序，仅剩一个窗格时不提供关闭项。
pub fn open_pane_menu(state: &mut AppState, pane: PaneId, anchor: (u16, u16)) {
    let workspace = state.active_workspace;
    let tab = state.active_workspace().active_tab;
    if state.active_tab().pane(pane).is_none() {
        return;
    }
    state.workspace_scroll_drag = None;
    state.terminal_scroll_drag = None;
    state.selection_autoscroll = None;
    state.lx_selection_autoscroll = None;
    let pane_state = state.active_tab().pane(pane);
    let in_remote_workspace = state
        .workspaces
        .get(workspace)
        .is_some_and(Workspace::is_remote);
    let is_terminal_view = pane_state
        .is_some_and(|pane| pane.kind == PaneKind::Terminal && pane.view == PaneView::Terminal);
    let is_remote_connected = pane_state.is_some_and(Pane::is_remote_connected);
    let has_remote_state = pane_state.is_some_and(|pane| pane.remote.is_some());
    let mut commands = vec![
        MenuCommand::SplitRight,
        MenuCommand::SplitDown,
        MenuCommand::OpenPrompt,
    ];
    if in_remote_workspace {
        if pane_state.is_some_and(|p| p.is_remote_disconnected() || p.remote.is_none()) {
            commands.push(MenuCommand::ReconnectRemote);
        }
        if is_terminal_view {
            commands.push(MenuCommand::RemoteTerminal);
        }
        if pane_state.is_some_and(|p| p.is_remote_connected() || p.is_remote_connecting()) {
            commands.push(MenuCommand::DisconnectRemote);
        }
    } else {
        if is_terminal_view {
            commands.push(MenuCommand::RemoteTerminal);
        }
        if has_remote_state {
            commands.push(MenuCommand::DisconnectRemote);
        }
    }
    // 远程工作区或远程连接态下隐藏本地工作区路径命令，避免将本地路径误写入远端主机。
    if !in_remote_workspace && !is_remote_connected {
        // 仅工作区有固定路径时提供切回工作区路径。
        if state
            .workspaces
            .get(workspace)
            .is_some_and(|workspace| workspace.cwd.is_some())
        {
            commands.push(MenuCommand::SwitchToWorkspaceCwd);
        }
        // 仅目标窗格已探测到有效终端路径，且与当前工作区路径不一致时提供同步工作区路径。
        if let Some(pane_target) = state.active_tab().pane(pane)
            && let Some(terminal_cwd) = pane_effective_cwd(pane_target)
            && state
                .workspaces
                .get(workspace)
                .is_some_and(|ws| ws.cwd.as_deref() != Some(terminal_cwd.as_path()))
        {
            commands.push(MenuCommand::SyncWorkspaceToTerminalCwd);
        }
        // 目标窗格或工作区具备有效路径时提供复制路径。
        if state.workspaces.get(workspace).is_some_and(|ws| {
            ws.cwd.is_some()
                || ws
                    .tabs
                    .get(tab)
                    .and_then(|t| t.pane(pane))
                    .and_then(pane_effective_cwd)
                    .is_some()
        }) {
            commands.push(MenuCommand::CopyPath);
        }
    }
    if state.active_tab().layout.pane_ids().len() > 1 {
        commands.push(MenuCommand::ClosePane);
    }
    state.overlay = Some(Overlay::Menu(Menu {
        anchor,
        target: OverlayTarget::Pane {
            workspace,
            tab,
            pane,
        },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
}

/// 关闭当前浮层。
pub fn close_overlay(state: &mut AppState) {
    state.overlay = None;
    state.bind_worktree_click = None;
    state.bind_worktree_scroll_drag = None;
    state.pending_session_move = None;
    super::interaction::clear_tooltip(state);
}

/// 菜单高亮按步长循环移动。
pub fn move_menu_selection(state: &mut AppState, step: isize) {
    let Some(Overlay::Menu(menu)) = state.overlay.as_mut() else {
        return;
    };
    if menu.commands.is_empty() {
        return;
    }
    let len = menu.commands.len() as isize;
    let next = (menu.selected as isize + step).rem_euclid(len) as usize;
    if next != menu.selected {
        menu.confirming = false;
    }
    menu.selected = next;
    menu.scroll = None;
    // 键盘移动同样显示高亮反馈。
    state.menu_hover = true;
}

/// 鼠标悬停/点击已滚动菜单时固定当前视口偏移，避免切换高亮导致列表跳回顶部。
pub fn pin_menu_scroll(state: &mut AppState, scroll: usize) {
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut()
        && menu.scroll.is_none()
        && scroll > 0
    {
        menu.scroll = Some(scroll);
    }
}

/// 右键菜单滚轮滚动视口：显式偏移从当前窗口起移动并钳制，高亮不动；返回视口是否变化。
pub fn scroll_menu(state: &mut AppState, delta: isize, base: usize, visible: usize) -> bool {
    let Some(Overlay::Menu(menu)) = state.overlay.as_mut() else {
        return false;
    };
    let max_offset = menu.commands.len().saturating_sub(visible);
    let current = menu.scroll.unwrap_or(base).min(max_offset);
    let next = (current as isize + delta).clamp(0, max_offset as isize) as usize;
    if next == current {
        return false;
    }
    menu.scroll = Some(next);
    true
}

/// 菜单悬停高亮；索引越界忽略；返回是否变化。
pub fn set_menu_selection(state: &mut AppState, index: usize) -> bool {
    let Some(Overlay::Menu(menu)) = state.overlay.as_mut() else {
        return false;
    };
    if index >= menu.commands.len() {
        return false;
    }
    let selection_changed = menu.selected != index;
    if selection_changed {
        menu.confirming = false;
    }
    let changed = selection_changed || !state.menu_hover;
    menu.selected = index;
    state.menu_hover = true;
    changed
}

/// 指针离开菜单容器：移除悬停高亮反馈；返回是否变化。
pub fn clear_menu_hover(state: &mut AppState) -> bool {
    if !state.menu_hover {
        return false;
    }
    state.menu_hover = false;
    true
}

/// 判断工作区历史条目是否满足“路径已失效且无任何磁盘上仍存在的级联子 worktree”直删条件。
fn can_direct_delete_missing_workspace(state: &AppState, entry_index: usize) -> bool {
    state
        .workspace_history
        .entries
        .get(entry_index)
        .is_some_and(|entry| {
            let still_exists = if entry.is_remote() {
                entry
                    .host_id()
                    .is_some_and(|id| state.remote_config.host(id).is_some())
            } else {
                entry.path.is_dir()
            };
            if entry.exists || still_exists {
                return false;
            }
            let has_existing_cascade = state
                .workspace_history
                .cascade_linked_worktree_indices(entry_index)
                .into_iter()
                .any(|child_idx| {
                    state
                        .workspace_history
                        .entries
                        .get(child_idx)
                        .is_some_and(|child| {
                            if child.is_remote() {
                                child
                                    .host_id()
                                    .is_some_and(|id| state.remote_config.host(id).is_some())
                            } else {
                                child.path.is_dir()
                            }
                        })
                });
            !has_existing_cascade
        })
}

/// 执行菜单当前项：
/// - 需行内二次确认的命令在首次触发时仅切换当前项为 `confirming = true` 并保持菜单打开；
/// - 正常存在的工作区历史 `Delete` 直接打开删除确认弹窗（不重复做菜单内二次确认）；
/// - 再次触发（或无需确认的命令首次触发）时关闭菜单并立即执行动作。
pub fn activate_menu(state: &mut AppState) -> Option<(PaneId, Vec<u8>)> {
    let needs_inline_confirm = match state.overlay.as_ref() {
        Some(Overlay::Menu(menu)) => {
            match (menu.commands.get(menu.selected).copied(), &menu.target) {
                (
                    Some(MenuCommand::DeleteWorkspaceHistory),
                    OverlayTarget::WorkspaceHistory(entry_index),
                ) => !menu.confirming && can_direct_delete_missing_workspace(state, *entry_index),
                (Some(command), _) => command.requires_confirm() && !menu.confirming,
                _ => false,
            }
        }
        _ => false,
    };
    if needs_inline_confirm {
        if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
            menu.confirming = true;
            state.menu_hover = true;
        }
        return None;
    }

    let Some(Overlay::Menu(menu)) = state.overlay.take() else {
        return None;
    };
    super::interaction::clear_tooltip(state);
    let selected_cmd = menu.commands.get(menu.selected).copied();
    if paste::activate_paste_menu(state, selected_cmd, &menu.target) {
        return None;
    }
    match (menu.commands.get(menu.selected), menu.target) {
        (Some(MenuCommand::NewTab), OverlayTarget::Tab { .. }) => create_tab(state),
        (Some(MenuCommand::NewWorkspace), OverlayTarget::WorkspaceList) => {
            open_new_workspace_dialog(state);
        }
        (Some(MenuCommand::NewTerminal), OverlayTarget::Workspace(target)) => {
            create_terminal_in_workspace(state, target);
        }
        (Some(MenuCommand::OpenPrompt), OverlayTarget::Workspace(target)) => {
            open_prompt_for_workspace(state, target);
        }
        (Some(MenuCommand::OpenWorktree), OverlayTarget::UnopenedWorktree(target)) => {
            open_unopened_worktree_with_action(state, target, WorktreeOpenAction::Focus);
        }
        (Some(MenuCommand::NewTerminal), OverlayTarget::UnopenedWorktree(target)) => {
            open_unopened_worktree_with_action(state, target, WorktreeOpenAction::NewTerminal);
        }
        (Some(MenuCommand::OpenPrompt), OverlayTarget::UnopenedWorktree(target)) => {
            open_unopened_worktree_with_action(state, target, WorktreeOpenAction::OpenPrompt);
        }
        (Some(MenuCommand::CopyPath), OverlayTarget::UnopenedWorktree(target)) => {
            state.effects.push(Effect::CopyToClipboard {
                text: target.path.display().to_string(),
                anchor: None,
            });
        }
        (Some(MenuCommand::OpenPrompt), OverlayTarget::Pane { pane, .. }) => {
            open_prompt_for_pane(state, pane);
        }
        (
            Some(MenuCommand::RemoteTerminal),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            super::remote_connect::open_remote_connect_dialog(state, workspace, tab, pane);
        }
        (Some(MenuCommand::DisconnectRemote), OverlayTarget::Pane { pane, .. }) => {
            state.effects.push(Effect::DisconnectRemoteHost { pane });
        }
        (Some(MenuCommand::ReconnectRemote), OverlayTarget::Pane { pane, .. }) => {
            if let Some(host_id) = state
                .pane_anywhere(pane)
                .and_then(|p| p.remote.as_ref())
                .map(|r| r.host_id.clone())
                .or_else(|| {
                    state
                        .remote_workspace_host_for_pane(pane)
                        .map(str::to_string)
                })
            {
                state
                    .effects
                    .push(Effect::ConnectRemoteHost { pane, host_id });
            }
        }
        (
            Some(MenuCommand::SwitchToWorkspaceCwd),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            return switch_to_workspace_cwd(state, workspace, tab, pane);
        }
        (
            Some(MenuCommand::SyncWorkspaceToTerminalCwd),
            OverlayTarget::Pane {
                workspace, pane, ..
            },
        ) => {
            // 已在菜单内完成二次确认：触发信任检查，信任通过后直接执行同步（远程连接态下忽略）。
            if let Some(path) = state
                .workspaces
                .get(workspace)
                .and_then(|ws| ws.tabs.iter().find_map(|t| t.pane(pane)))
                .filter(|pane_state| !pane_state.is_remote_connected())
                .and_then(pane_effective_cwd)
            {
                state.effects.push(Effect::CheckTrust {
                    path,
                    root: None,
                    trigger: TrustTrigger::SyncWorkspaceCwd { workspace, pane },
                });
            }
        }
        (Some(MenuCommand::RenameWorkspace), OverlayTarget::Workspace(target)) => {
            let workspace = state.workspaces.get(target)?;
            state.overlay = Some(Overlay::Rename(Rename {
                target: RenameTarget::Workspace(target),
                input: TextInput::new(workspace.name.clone()),
            }));
        }
        (Some(MenuCommand::OpenWorkspaceHistory), OverlayTarget::WorkspaceHistory(entry_index)) => {
            super::workspace_history::open_workspace_history_entry(state, entry_index);
        }
        (Some(MenuCommand::RenameWorkspace), OverlayTarget::WorkspaceHistory(entry_index)) => {
            let entry = state.workspace_history.entries.get(entry_index)?;
            state.overlay = Some(Overlay::Rename(Rename {
                target: RenameTarget::WorkspaceHistory(entry_index),
                input: TextInput::new(entry.name.clone()),
            }));
        }
        (
            Some(MenuCommand::DeleteWorkspaceHistory),
            OverlayTarget::WorkspaceHistory(entry_index),
        ) => {
            if can_direct_delete_missing_workspace(state, entry_index) {
                if super::workspace_history::delete_workspace_history_entry(state, entry_index) {
                    super::show_toast_at(
                        state,
                        None,
                        crate::app::toast::Toast::new(
                            crate::app::toast::ToastKind::Default,
                            crate::ui::text::TOAST_MISSING_WORKSPACE_REMOVED,
                            None,
                            Instant::now(),
                        ),
                    );
                }
            } else {
                state.workspace_history.refresh_existence();
                state
                    .workspace_history
                    .refresh_remote_availability(&state.remote_config);
                let target = OverlayTarget::WorkspaceHistory(entry_index);
                let paths: Vec<PathBuf> = state
                    .workspace_history
                    .target_delete_entries(&target)
                    .into_iter()
                    .map(|(_, path)| path)
                    .collect();
                state.overlay = Some(Overlay::ConfirmClose(
                    crate::app::overlay::ConfirmClose::new(target),
                ));
                if !paths.is_empty() {
                    state
                        .effects
                        .push(Effect::LoadWorkspaceDeletePreview { paths });
                }
            }
        }
        (
            Some(MenuCommand::DeleteMissingWorkspaces),
            OverlayTarget::WorkspaceHistory(_) | OverlayTarget::WorkspaceList,
        ) => {
            state.workspace_history.refresh_existence();
            state
                .workspace_history
                .refresh_remote_availability(&state.remote_config);
            let removed = super::workspace_history::delete_missing_workspace_history_entries(state);
            if removed > 0 {
                super::show_toast_at(
                    state,
                    None,
                    crate::app::toast::Toast::new(
                        crate::app::toast::ToastKind::Default,
                        crate::ui::text::toast_missing_workspaces_removed(removed),
                        None,
                        Instant::now(),
                    ),
                );
            }
        }
        (
            Some(MenuCommand::ShowGitWorktrees | MenuCommand::HideGitWorktrees),
            OverlayTarget::Workspace(target),
        ) => {
            toggle_git_worktrees(state, target);
        }
        (Some(MenuCommand::CloseWorkspace), OverlayTarget::Workspace(target)) => {
            close_workspace(state, target);
        }
        (Some(MenuCommand::RenameTab), OverlayTarget::Tab { workspace, tab }) => {
            let label = state
                .workspaces
                .get(workspace)
                .and_then(|workspace| workspace.tabs.get(tab))
                .map(|tab_state| tab_label(tab, tab_state.name.as_deref()))?;
            state.overlay = Some(Overlay::Rename(Rename {
                target: RenameTarget::Tab { workspace, tab },
                input: TextInput::new(label),
            }));
        }
        (Some(MenuCommand::CloseTab), OverlayTarget::Tab { workspace, tab }) => {
            close_tab(state, workspace, tab);
        }
        (
            Some(MenuCommand::SplitRight),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            split_pane(state, workspace, tab, pane, Direction::Horizontal);
        }
        (
            Some(MenuCommand::SplitDown),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            split_pane(state, workspace, tab, pane, Direction::Vertical);
        }
        (
            Some(MenuCommand::ClosePane),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            close_pane(state, workspace, tab, pane);
        }
        (Some(MenuCommand::NewPrompt), OverlayTarget::PromptFolder { folder_id, .. }) => {
            open_new_prompt(state, Some(folder_id));
        }
        (Some(MenuCommand::NewPrompt), OverlayTarget::PromptTree { .. }) => {
            open_new_prompt(state, None);
        }
        (
            Some(MenuCommand::NewFolder | MenuCommand::NewSubFolder),
            OverlayTarget::PromptFolder { folder_id, .. },
        ) => {
            open_new_folder(state, Some(folder_id));
        }
        (Some(MenuCommand::NewFolder), OverlayTarget::PromptTree { .. }) => {
            open_new_folder(state, None);
        }
        (
            Some(MenuCommand::RenameFolder),
            OverlayTarget::PromptFolder {
                workspace,
                folder_id,
            },
        ) => {
            open_prompt_rename(
                state,
                RenameTarget::PromptFolder {
                    workspace,
                    folder_id,
                },
            );
        }
        (
            Some(MenuCommand::DeleteFolder),
            OverlayTarget::PromptFolder {
                workspace,
                folder_id,
            },
        ) => {
            delete_prompt_folder(state, workspace, folder_id);
        }
        (Some(MenuCommand::DeletePrompt), OverlayTarget::PromptItem { workspace, item_id }) => {
            delete_prompt_item(state, workspace, item_id);
        }
        (Some(MenuCommand::EditPrompt), OverlayTarget::PromptItem { workspace, item_id }) => {
            edit_prompt_item(state, workspace, item_id);
        }
        (Some(MenuCommand::RenamePrompt), OverlayTarget::PromptItem { workspace, item_id }) => {
            open_prompt_rename(state, RenameTarget::PromptItem { workspace, item_id });
        }
        (
            Some(MenuCommand::CopyPromptContent),
            OverlayTarget::PromptItem { workspace, item_id },
        ) => {
            copy_prompt_content(state, workspace, item_id);
        }
        (Some(MenuCommand::EditPrompt), OverlayTarget::TempPrompt { workspace, temp_id }) => {
            edit_prompt_temp(state, workspace, temp_id);
        }
        (
            Some(MenuCommand::CopyPromptContent),
            OverlayTarget::TempPrompt { workspace, temp_id },
        ) => {
            copy_prompt_temp_content(state, workspace, temp_id);
        }
        (Some(MenuCommand::CopyRemoteTarget), OverlayTarget::Workspace(target)) => {
            if let Some(remote) = state
                .workspaces
                .get(target)
                .and_then(|workspace| workspace.remote.as_ref())
            {
                let copied = state
                    .remote_config
                    .host(&remote.host_id)
                    .map(crate::config::remote::RemoteHostConfig::target_addr)
                    .unwrap_or_else(|| remote.display_target.clone());
                state.effects.push(Effect::CopyToClipboard {
                    text: copied,
                    anchor: None,
                });
            }
        }
        (Some(MenuCommand::CopyPath), OverlayTarget::Workspace(target)) => {
            if let Some(path) = state
                .workspaces
                .get(target)
                .and_then(|workspace| workspace.cwd.as_ref())
            {
                state.effects.push(Effect::CopyToClipboard {
                    text: path.display().to_string(),
                    anchor: None,
                });
            }
        }
        (
            Some(MenuCommand::CopyPath),
            OverlayTarget::Pane {
                workspace,
                tab,
                pane,
            },
        ) => {
            let ws = state.workspaces.get(workspace)?;
            let target_pane = ws.tabs.get(tab).and_then(|t| t.pane(pane));
            if target_pane.is_some_and(Pane::is_remote_connected) {
                return None;
            }
            let path = target_pane
                .and_then(pane_effective_cwd)
                .or_else(|| ws.cwd.clone());
            if let Some(path) = path {
                state.effects.push(Effect::CopyToClipboard {
                    text: path.display().to_string(),
                    anchor: Some(pane),
                });
            }
        }
        (Some(MenuCommand::DeleteTemp), OverlayTarget::TempPrompt { workspace, temp_id }) => {
            delete_prompt_temp(state, workspace, temp_id);
        }
        (Some(MenuCommand::NewDoc), OverlayTarget::DocsFolder { folder_id }) => {
            super::docs::open_new_doc(state, Some(folder_id), false);
        }
        (Some(MenuCommand::NewDoc), OverlayTarget::DocsTree) => {
            super::docs::open_new_doc(state, None, false);
        }
        (
            Some(MenuCommand::NewDocFolder | MenuCommand::NewDocSubFolder),
            OverlayTarget::DocsFolder { folder_id },
        ) => {
            super::docs::open_new_doc_folder(state, Some(folder_id));
        }
        (Some(MenuCommand::NewDocFolder), OverlayTarget::DocsTree) => {
            super::docs::open_new_doc_folder(state, None);
        }
        (Some(MenuCommand::RenameDocFolder), OverlayTarget::DocsFolder { folder_id }) => {
            super::docs::open_docs_rename(state, RenameTarget::DocsFolder { folder_id });
        }
        (Some(MenuCommand::DeleteDocFolder), OverlayTarget::DocsFolder { folder_id }) => {
            super::docs::delete_docs_folder(state, folder_id);
        }
        (Some(MenuCommand::EditDoc), OverlayTarget::DocsItem { item_id }) => {
            super::docs::edit_docs_item(state, item_id);
        }
        (
            Some(MenuCommand::RenameDoc),
            OverlayTarget::DocsItem { item_id } | OverlayTarget::DocsEditor { item_id },
        ) => {
            super::docs::open_docs_rename(state, RenameTarget::DocsItem { item_id });
        }
        (
            Some(MenuCommand::CopyDocContent),
            OverlayTarget::DocsItem { item_id } | OverlayTarget::DocsEditor { item_id },
        ) => {
            super::docs::copy_docs_content(state, item_id);
        }
        (
            Some(MenuCommand::DeleteDoc),
            OverlayTarget::DocsItem { item_id } | OverlayTarget::DocsEditor { item_id },
        ) => {
            super::docs::delete_docs_item(state, item_id);
        }
        (Some(MenuCommand::DocsSelectAll), OverlayTarget::DocsEditor { .. }) => {
            clear_selection(state);
            state.select_all_docs();
            super::docs::focus_docs(state);
        }
        (Some(MenuCommand::NewTodo), OverlayTarget::TodoBlank) => {
            focus_todo(state);
            begin_todo_edit(state, TodoEditTarget::New);
        }
        (Some(MenuCommand::SortTodos), OverlayTarget::TodoBlank) => {
            focus_todo(state);
            sort_todos(state);
        }
        (Some(MenuCommand::EditTodo), OverlayTarget::TodoItem { id }) => {
            commit_todo_edit(state);
            focus_todo(state);
            if let Some(index) = state.todo.items().iter().position(|item| item.id == *id) {
                state.todo.select(index);
                begin_todo_edit(state, TodoEditTarget::Current(index));
            }
        }
        (Some(MenuCommand::GroupTodoWithNext), OverlayTarget::TodoItem { id }) => {
            group_todo_by_id_with_next(state, &id);
        }
        (Some(MenuCommand::SplitTodoFromGroup), OverlayTarget::TodoItem { id }) => {
            split_todo_by_id(state, &id);
        }
        (Some(MenuCommand::UngroupTodoAll), OverlayTarget::TodoItem { id }) => {
            ungroup_todo_by_id(state, &id);
        }
        (Some(MenuCommand::CycleTodoPriority), OverlayTarget::TodoItem { id }) => {
            commit_todo_edit(state);
            focus_todo(state);
            if let Some(index) = state.todo.items().iter().position(|item| item.id == *id) {
                state.todo.select(index);
                cycle_todo_priority(state);
            }
        }
        (Some(MenuCommand::MoveTodo), OverlayTarget::TodoItem { id }) => {
            super::todo::open_move_todo_dialog(state, id);
        }
        (Some(MenuCommand::OpenPrompt), OverlayTarget::TodoItem { id }) => {
            open_todo_prompt(state, &id);
        }
        (Some(MenuCommand::UnbindTodoPrompt), OverlayTarget::TodoItem { id }) => {
            unbind_todo_prompt(state, &id);
        }
        (Some(MenuCommand::DeleteTodo), OverlayTarget::TodoItem { id }) => {
            commit_todo_edit(state);
            focus_todo(state);
            if let Some(index) = state.todo.items().iter().position(|item| item.id == *id) {
                remove_todo_at(state, index);
            }
        }
        (Some(MenuCommand::OpenTodoScope), OverlayTarget::TodoScope { scope, .. }) => {
            focus_todo(state);
            enter_todo_scope(state, scope);
        }
        (Some(MenuCommand::ClearScopeCompleted), OverlayTarget::TodoScope { scope, .. }) => {
            clear_todo_scope_completed(state, &scope);
        }
        (Some(MenuCommand::MoveScopeToGlobal), OverlayTarget::TodoScope { scope, .. }) => {
            move_todo_scope_all_to_global(state, &scope);
        }
        (Some(MenuCommand::ClearScopeAll), OverlayTarget::TodoScope { scope, .. }) => {
            clear_todo_scope_all(state, &scope);
        }
        (Some(MenuCommand::OpenPage), OverlayTarget::PromptPage { page, .. }) => {
            hide_prompt_pages(state);
            select_prompt_page(state, page);
            focus_prompt(state);
        }
        (Some(MenuCommand::SelectAll), OverlayTarget::PromptPage { .. }) => {
            clear_selection(state);
            state.select_all_prompt();
            focus_prompt(state);
        }
        (
            Some(MenuCommand::CopyPageContent),
            OverlayTarget::PromptPage {
                workspace,
                owner,
                page,
            },
        ) => {
            commit_editing_prompt(state);
            copy_page_content(state, workspace, owner, page);
        }
        (
            Some(MenuCommand::RenamePage),
            OverlayTarget::PromptPage {
                workspace,
                owner,
                page,
            },
        ) => {
            rename_prompt_page_title(state, workspace, owner, page);
        }
        (
            Some(MenuCommand::ForkPage),
            OverlayTarget::PromptPage {
                workspace,
                owner,
                page,
            },
        ) => {
            fork_prompt_page(state, workspace, owner, page);
            focus_prompt_when_editor(state);
        }
        (
            Some(cmd @ (MenuCommand::SyncBoundAgent | MenuCommand::UnbindBoundAgent)),
            OverlayTarget::PromptPage {
                workspace,
                owner,
                page,
            },
        ) => {
            if *cmd == MenuCommand::SyncBoundAgent {
                open_bound_agent_for_prompt(state, workspace, owner, page);
            } else {
                unbind_agent_for_prompt(state, workspace, owner, page);
                focus_prompt_when_editor(state);
            }
        }
        (
            Some(MenuCommand::NewPage),
            OverlayTarget::PromptPage { .. } | OverlayTarget::PromptPages { .. },
        ) => {
            create_or_toast_new_page(state);
            focus_prompt_when_editor(state);
        }
        (
            Some(MenuCommand::DeletePage),
            OverlayTarget::PromptPage {
                workspace,
                owner,
                page,
            },
        ) => {
            perform_delete_page(state, workspace, owner, page);
            focus_prompt_when_editor(state);
        }
        (Some(MenuCommand::FilesOpen), OverlayTarget::FilesPanel) => {
            super::files::activate_list_selected(state);
        }
        (Some(MenuCommand::FilesAddFavorite), OverlayTarget::FilesPanel) => {
            super::files::add_selected_to_favorites(state);
        }
        (Some(MenuCommand::FilesRemoveFavorite), OverlayTarget::FilesPanel) => {
            super::files::remove_selected_from_favorites(state);
        }
        (Some(MenuCommand::CopyPath), OverlayTarget::FilesPanel) => {
            super::files::copy_path(state, None);
        }
        (Some(MenuCommand::FilesCopyName), OverlayTarget::FilesPanel) => {
            super::files::copy_selected_name(state);
        }
        (Some(MenuCommand::FilesRefresh), OverlayTarget::FilesPanel) => {
            super::files::refresh_current(state);
        }
        (
            Some(MenuCommand::FilesShowHidden | MenuCommand::FilesHideHidden),
            OverlayTarget::FilesPanel,
        ) => {
            super::files::toggle_hidden(state);
        }
        (Some(MenuCommand::FilesOpen), OverlayTarget::FilesFavorite { index }) => {
            super::files::open_favorite(state, index);
        }
        (Some(MenuCommand::FilesOpenParent), OverlayTarget::FilesFavorite { index }) => {
            super::files::open_favorite_parent(state, index);
        }
        (Some(MenuCommand::CopyPath), OverlayTarget::FilesFavorite { index }) => {
            super::files::copy_favorite_path(state, index);
        }
        (Some(MenuCommand::FilesRemoveFavorite), OverlayTarget::FilesFavorite { index }) => {
            super::files::remove_favorite_at(state, index);
        }
        (
            Some(MenuCommand::LxUserCopy),
            OverlayTarget::LxUserMessage {
                pane,
                surface,
                message_id,
            },
        ) => {
            super::chat::copy_user_message(state, pane, surface, &message_id);
        }
        (
            Some(MenuCommand::LxUserEditInInput),
            OverlayTarget::LxUserMessage {
                pane,
                surface,
                message_id,
            },
        ) => {
            super::chat::edit_user_message_in_input(state, pane, surface, &message_id);
        }
        (
            Some(MenuCommand::LxUserForkFromHere),
            OverlayTarget::LxUserMessage {
                pane, message_id, ..
            },
        ) => {
            super::chat::fork_from_message(state, pane, message_id);
        }
        (Some(command), target)
            if matches!(
                target,
                OverlayTarget::Agent { .. } | OverlayTarget::AgentsBlank { .. }
            ) =>
        {
            agent::activate_agent_menu(state, *command, target);
        }
        _ => {}
    }
    None
}

/// 菜单动作后仍处于编辑视图时把键盘焦点交给 prompt：全选/切页/增删页后
/// 打字、退格与复制必须落在编辑器，而不是此前的终端或侧栏。
fn focus_prompt_when_editor(state: &mut AppState) {
    if state.prompt_owner().prompt_panel.mode == crate::app::prompt::PromptMode::Editor {
        focus_prompt(state);
    }
}

/// 在目标窗格处按方向分割并聚焦新窗格；新窗格继承源窗格视图。
pub(crate) fn split_pane(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    direction: Direction,
) -> bool {
    let inherited = state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.lx_model.clone());
    let Some(tab_state) = state
        .workspaces
        .get_mut(workspace)
        .and_then(|workspace| workspace.tabs.get_mut(tab))
    else {
        return false;
    };
    let Some(created) = tab_state.split_pane(pane, direction) else {
        return false;
    };
    state.run_stats.panes_split += 1;
    super::focus::focus_panes(state);
    state.prompt.clear_panel();
    state.docs.clear_panel();
    clear_selection(state);
    // 新窗格继承源窗格视图（源为 lx 时即 lx 欢迎页），并继承本工作区最近使用的模型，
    // 然后立即解析状态；否则会停在 `no model` 或错误落到全局 default/recent。
    if let Some(selection) = inherited
        && let Some(target) = state.pane_mut_anywhere(created)
    {
        target.lx.chat.selection = Some(selection);
    }
    super::chat::refresh_lx_status(state, created);
    super::workspace::mark_workspace_layout_dirty(state, workspace);
    true
}

/// 读取窗格当前生效的实时工作目录：内嵌 `lx` 窗格优先取 `OSC 777;lx-cwd`，其余窗格回退 `pane.cwd`。
pub(super) fn pane_effective_cwd(pane: &Pane) -> Option<PathBuf> {
    if pane
        .agent
        .as_ref()
        .is_some_and(|agent| agent.kind == crate::detect::AgentKind::Lx)
    {
        pane.terminal
            .lx_cwd()
            .map(Path::to_path_buf)
            .or_else(|| pane.cwd.clone())
    } else {
        pane.cwd.clone()
    }
}

#[cfg(test)]
mod tests;
