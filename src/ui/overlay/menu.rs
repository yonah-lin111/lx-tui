//! 菜单几何、标题解析与文案映射。

use std::borrow::Cow;

use ratatui::layout::Rect;

use crate::app::overlay::{Menu, MenuCommand, OverlayTarget};
use crate::app::state::{AppState, tab_label};
use crate::ui::text;
use crate::ui::widgets;

/// 菜单几何与文案；渲染与鼠标命中共用。
pub fn menu_layout(state: &AppState, screen: Rect, menu: &Menu) -> widgets::menu::MenuLayout {
    widgets::menu::layout_scrolled(
        screen,
        menu.anchor,
        &menu_title(state, menu),
        &menu_labels(menu),
        Some(menu.selected),
        menu.scroll,
    )
}

/// 菜单边框标题：目标名优先，取不到时回退种类名。
pub(crate) fn menu_title(state: &AppState, menu: &Menu) -> String {
    match &menu.target {
        OverlayTarget::Workspace(index) => state
            .workspaces
            .get(*index)
            .map(|workspace| workspace.name.clone())
            .unwrap_or_else(|| text::MENU_TITLE_WORKSPACE.to_string()),
        OverlayTarget::UnopenedWorktree(target) => target
            .branch
            .as_deref()
            .map(|branch| branch.strip_prefix("worktree/").unwrap_or(branch))
            .filter(|branch| !branch.is_empty())
            .map(str::to_string)
            .or_else(|| {
                target
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| text::MENU_TITLE_WORKSPACE.to_string()),
        OverlayTarget::WorkspaceHistory(index) => state
            .workspace_history
            .entries
            .get(*index)
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| text::MENU_TITLE_WORKSPACE.to_string()),
        OverlayTarget::Tab { workspace, tab } => state
            .workspaces
            .get(*workspace)
            .and_then(|workspace| workspace.tabs.get(*tab))
            .map(|tab_state| tab_label(*tab, tab_state.name.as_deref()))
            .unwrap_or_else(|| text::MENU_TITLE_TAB.to_string()),
        OverlayTarget::Pane {
            workspace,
            tab,
            pane,
        } => state
            .workspaces
            .get(*workspace)
            .and_then(|workspace| workspace.tabs.get(*tab))
            .and_then(|tab_state| tab_state.pane(*pane))
            .map(|pane_state| {
                text::pane_title(
                    *pane,
                    pane_state.terminal.title(),
                    pane_state.cwd_label.as_deref(),
                )
            })
            .unwrap_or_else(|| text::MENU_TITLE_PANE.to_string()),
        OverlayTarget::PromptFolder {
            workspace,
            folder_id,
        } => prompt_folder_name(state, *workspace, *folder_id)
            .unwrap_or_else(|| text::MENU_TITLE_FOLDER.to_string()),
        OverlayTarget::PromptItem { workspace, item_id } => {
            prompt_item_name(state, *workspace, *item_id)
                .unwrap_or_else(|| text::MENU_TITLE_PROMPT.to_string())
        }
        OverlayTarget::TempPrompt { workspace, temp_id } => {
            prompt_temp_name(state, *workspace, *temp_id)
                .unwrap_or_else(|| text::MENU_TITLE_PROMPT.to_string())
        }
        OverlayTarget::PromptTree { .. } => text::MENU_TITLE_PROMPT_TREE.to_string(),
        OverlayTarget::PromptPage { .. } | OverlayTarget::PromptPages { .. } => {
            text::MENU_TITLE_PAGES.to_string()
        }
        OverlayTarget::WorkspaceList => text::MENU_TITLE_WORKSPACES.to_string(),
        OverlayTarget::TodoItem { id } => state
            .todo
            .items()
            .iter()
            .find(|item| item.id == *id)
            .map(|item| item.text.clone())
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| text::MENU_TITLE_TODO_ITEM.to_string()),
        OverlayTarget::TodoBlank => text::MENU_TITLE_TODO_BLANK.to_string(),
        OverlayTarget::TodoScope { label, .. } => {
            if label.is_empty() {
                text::MENU_TITLE_TODO_BLANK.to_string()
            } else {
                label.clone()
            }
        }
        // 标题可能被用户改成很长或与第二行重复；边框标题保持稳定身份名，已退出保留项脱敏为 `exited`。
        OverlayTarget::Agent { pane, kind, .. } => state
            .pane_anywhere(*pane)
            .map_or_else(
                || text::agent_label(*kind),
                |target| {
                    if let Some(snapshot) = target
                        .agent
                        .as_ref()
                        .filter(|snapshot| snapshot.kind == *kind)
                    {
                        text::agent_snapshot_label(snapshot)
                    } else if target.agent.is_none() && target.terminal_agent_exited {
                        text::AGENT_EXITED_LABEL
                    } else {
                        text::agent_label(*kind)
                    }
                },
            )
            .to_string(),
        OverlayTarget::AgentsBlank { .. } => text::MENU_TITLE_AGENTS.to_string(),
        OverlayTarget::PromptSelectionWrap { .. }
        | OverlayTarget::DocsSelectionWrap { .. }
        | OverlayTarget::LxSelectionWrap { .. } => text::MENU_TITLE_PASTE_WRAP.to_string(),
        OverlayTarget::PromptPasteChip { .. }
        | OverlayTarget::DocsPasteChip { .. }
        | OverlayTarget::LxPasteChip { .. } => text::MENU_TITLE_PASTE_TAG.to_string(),
        OverlayTarget::DocsFolder { folder_id } => state
            .docs_panel
            .tree
            .folder(*folder_id)
            .map(|folder| folder.name.clone())
            .unwrap_or_else(|| text::MENU_TITLE_FOLDER.to_string()),
        OverlayTarget::DocsItem { item_id } | OverlayTarget::DocsEditor { item_id } => state
            .docs_panel
            .tree
            .item(*item_id)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| text::RIGHT_TAB_DOCS_LABEL.to_string()),
        OverlayTarget::DocsTree => text::RIGHT_TAB_DOCS_LABEL.to_string(),
        OverlayTarget::FilesPanel => text::files::RIGHT_TAB_FILES_LABEL.to_string(),
        OverlayTarget::FilesFavorite { .. } => text::files::FILES_FAVORITES_LABEL.to_string(),
    }
}

/// 菜单命令到文案的映射；当选中项处于 `confirming` 状态时切换为行内确认文案。
pub(crate) fn menu_labels(menu: &Menu) -> Vec<Cow<'static, str>> {
    menu.commands
        .iter()
        .enumerate()
        .map(|(index, command)| {
            let confirming = menu.confirming && menu.selected == index;
            if let MenuCommand::WrapAsCustom(custom_idx) = command {
                let name = match &menu.target {
                    OverlayTarget::PromptSelectionWrap { custom_names, .. }
                    | OverlayTarget::DocsSelectionWrap { custom_names, .. }
                    | OverlayTarget::LxSelectionWrap { custom_names, .. } => {
                        custom_names.get(*custom_idx).map(String::as_str)
                    }
                    _ => None,
                };
                return match name {
                    Some(name) => Cow::Owned(format!("Fold as {name}")),
                    None => Cow::Borrowed(text::MENU_FOLD_AS_TEXT),
                };
            }
            let static_label: &'static str = match command {
                MenuCommand::NewTab => text::MENU_NEW_TAB,
                MenuCommand::NewTerminal => text::MENU_NEW_TERMINAL,
                MenuCommand::NewWorkspace => text::MENU_NEW_WORKSPACE,
                MenuCommand::RenameWorkspace => text::MENU_RENAME_WORKSPACE,
                MenuCommand::ShowGitWorktrees => text::MENU_SHOW_GIT_WORKTREES,
                MenuCommand::HideGitWorktrees => text::MENU_HIDE_GIT_WORKTREES,
                MenuCommand::OpenPrompt => text::MENU_OPEN_PROMPT,
                MenuCommand::CloseWorkspace => {
                    if confirming {
                        text::MENU_CONFIRM_CLOSE
                    } else {
                        text::MENU_CLOSE_WORKSPACE
                    }
                }
                MenuCommand::RenameTab => text::MENU_RENAME_TAB,
                MenuCommand::CloseTab => {
                    if confirming {
                        text::MENU_CONFIRM_CLOSE
                    } else {
                        text::MENU_CLOSE_TAB
                    }
                }
                MenuCommand::SplitRight => text::MENU_SPLIT_RIGHT,
                MenuCommand::SplitDown => text::MENU_SPLIT_DOWN,
                MenuCommand::RemoteTerminal => text::MENU_REMOTE_TERMINAL,
                MenuCommand::ReconnectRemote => text::MENU_RECONNECT_REMOTE,
                MenuCommand::CopyRemoteTarget => text::MENU_COPY_REMOTE_TARGET,
                MenuCommand::DisconnectRemote => {
                    if confirming {
                        text::MENU_CONFIRM_DISCONNECT_REMOTE
                    } else {
                        text::MENU_DISCONNECT_REMOTE
                    }
                }
                MenuCommand::SwitchToWorkspaceCwd => {
                    if confirming {
                        text::MENU_CONFIRM_SWITCH_TO_WORKSPACE_CWD
                    } else {
                        text::MENU_SWITCH_TO_WORKSPACE_CWD
                    }
                }
                MenuCommand::SyncWorkspaceToTerminalCwd => {
                    if confirming {
                        text::MENU_CONFIRM_SYNC_WS_TO_TERMINAL_CWD
                    } else {
                        text::MENU_SYNC_WS_TO_TERMINAL_CWD
                    }
                }
                MenuCommand::ClosePane => {
                    if confirming {
                        text::MENU_CONFIRM_CLOSE
                    } else {
                        text::MENU_CLOSE_PANE
                    }
                }
                MenuCommand::NewPrompt => text::MENU_PROMPT_NEW_PROMPT,
                MenuCommand::NewFolder => text::MENU_PROMPT_NEW_FOLDER,
                MenuCommand::NewSubFolder => text::MENU_PROMPT_NEW_SUBFOLDER,
                MenuCommand::RenameFolder | MenuCommand::RenamePrompt => text::MENU_PROMPT_RENAME,
                MenuCommand::DeleteFolder | MenuCommand::DeletePrompt | MenuCommand::DeletePage => {
                    if confirming {
                        text::MENU_CONFIRM_DELETE
                    } else {
                        text::MENU_PROMPT_DELETE
                    }
                }
                MenuCommand::DeleteTemp => text::MENU_PROMPT_DELETE,
                MenuCommand::EditPrompt => text::MENU_PROMPT_EDIT,
                MenuCommand::CopyPromptContent | MenuCommand::CopyPageContent => {
                    text::MENU_PROMPT_COPY
                }
                MenuCommand::NewDoc => text::MENU_DOCS_NEW_DOC,
                MenuCommand::NewDocFolder => text::MENU_PROMPT_NEW_FOLDER,
                MenuCommand::NewDocSubFolder => text::MENU_PROMPT_NEW_SUBFOLDER,
                MenuCommand::EditDoc => text::MENU_PROMPT_EDIT,
                MenuCommand::RenameDocFolder | MenuCommand::RenameDoc => text::MENU_PROMPT_RENAME,
                MenuCommand::DeleteDocFolder | MenuCommand::DeleteDoc => {
                    if confirming {
                        text::MENU_CONFIRM_DELETE
                    } else {
                        text::MENU_PROMPT_DELETE
                    }
                }
                MenuCommand::CopyDocContent => text::MENU_PROMPT_COPY,
                MenuCommand::DocsSelectAll => text::MENU_PAGE_SELECT_ALL,
                MenuCommand::CopyPath => text::MENU_COPY_PATH,
                MenuCommand::FilesOpen => text::files::FILES_ACTION_OPEN,
                MenuCommand::FilesOpenParent => text::files::FILES_ACTION_OPEN_PARENT,
                MenuCommand::FilesCopyName => text::files::FILES_ACTION_COPY_NAME,
                MenuCommand::FilesAddFavorite => text::files::FILES_ACTION_ADD_FAVORITE,
                MenuCommand::FilesRemoveFavorite => text::files::FILES_ACTION_REMOVE_FAVORITE,
                MenuCommand::FilesRefresh => text::files::FILES_ACTION_REFRESH,
                MenuCommand::FilesShowHidden => text::files::FILES_ACTION_SHOW_HIDDEN,
                MenuCommand::FilesHideHidden => text::files::FILES_ACTION_HIDE_HIDDEN,
                MenuCommand::NewTodo => text::MENU_TODO_NEW,
                MenuCommand::EditTodo => text::MENU_TODO_EDIT,
                MenuCommand::GroupTodoWithNext => text::MENU_TODO_GROUP_NEXT,
                MenuCommand::SplitTodoFromGroup => text::MENU_TODO_SPLIT_GROUP,
                MenuCommand::UngroupTodoAll => text::MENU_TODO_UNGROUP_ALL,
                MenuCommand::CycleTodoPriority => text::MENU_TODO_PRIORITY,
                MenuCommand::MoveTodo => text::MENU_TODO_MOVE,
                MenuCommand::UnbindTodoPrompt => {
                    if confirming {
                        text::MENU_CONFIRM_UNBIND
                    } else {
                        text::MENU_TODO_UNBIND_PROMPT
                    }
                }
                MenuCommand::DeleteTodo => {
                    if confirming {
                        text::MENU_CONFIRM_DELETE
                    } else {
                        text::MENU_TODO_DELETE
                    }
                }
                MenuCommand::SortTodos => text::MENU_TODO_SORT,
                MenuCommand::OpenTodoScope => text::MENU_TODO_SCOPE_OPEN,
                MenuCommand::ClearScopeCompleted => {
                    if confirming {
                        text::MENU_CONFIRM_TODO_CLEAR_DONE
                    } else {
                        text::MENU_TODO_SCOPE_CLEAR_DONE
                    }
                }
                MenuCommand::MoveScopeToGlobal => {
                    if confirming {
                        text::MENU_CONFIRM_TODO_MOVE_GLOBAL
                    } else {
                        text::MENU_TODO_SCOPE_MOVE_GLOBAL
                    }
                }
                MenuCommand::ClearScopeAll => {
                    if confirming {
                        text::MENU_CONFIRM_TODO_CLEAR_ALL
                    } else {
                        text::MENU_TODO_SCOPE_CLEAR_ALL
                    }
                }
                MenuCommand::OpenPage => text::MENU_PAGE_OPEN,
                MenuCommand::SelectAll => text::MENU_PAGE_SELECT_ALL,
                MenuCommand::RenamePage => text::MENU_PAGE_RENAME,
                MenuCommand::NewPage => text::MENU_PAGE_NEW,
                MenuCommand::ForkPage => text::MENU_PAGE_FORK,
                MenuCommand::SyncBoundAgent => text::MENU_PAGE_SYNC_AGENT,
                MenuCommand::UnbindBoundAgent => {
                    if confirming {
                        text::MENU_CONFIRM_UNBIND
                    } else {
                        text::MENU_PAGE_UNBIND_AGENT
                    }
                }
                MenuCommand::OpenWorkspaceHistory => text::MENU_OPEN_WORKSPACE_HISTORY,
                MenuCommand::OpenWorktree => text::MENU_OPEN_WORKTREE,
                MenuCommand::DeleteWorkspaceHistory if confirming => text::MENU_CONFIRM_DELETE,
                MenuCommand::DeleteWorkspaceHistory => text::MENU_DELETE_WORKSPACE_HISTORY,
                MenuCommand::DeleteMissingWorkspaces if confirming => {
                    text::MENU_CONFIRM_DELETE_MISSING_WORKSPACES
                }
                MenuCommand::DeleteMissingWorkspaces => text::MENU_DELETE_MISSING_WORKSPACES,
                MenuCommand::EditAgentTitle => text::MENU_AGENT_EDIT_TITLE,
                MenuCommand::SyncBoundPrompt => text::MENU_AGENT_SYNC_PROMPT,
                MenuCommand::NewAgent => text::MENU_AGENT_NEW,
                MenuCommand::BindAgentSession => text::MENU_BIND_SESSION,
                MenuCommand::UnbindAgentSession => {
                    if confirming {
                        text::MENU_CONFIRM_UNBIND_SESSION
                    } else {
                        text::MENU_UNBIND_SESSION
                    }
                }
                MenuCommand::BindAgentWorktree => text::MENU_BIND_WORKTREE,
                MenuCommand::UnbindAgentWorktree => {
                    if confirming {
                        text::MENU_CONFIRM_UNBIND_WORKTREE
                    } else {
                        text::MENU_UNBIND_WORKTREE
                    }
                }
                MenuCommand::CopyAgentWorktreePath => text::MENU_COPY_AGENT_WORKTREE_PATH,
                MenuCommand::RestartAgent => {
                    if confirming {
                        text::MENU_CONFIRM_RESTART
                    } else {
                        text::MENU_RESTART_AGENT
                    }
                }
                MenuCommand::RemoveAgentTitle => {
                    let bound = matches!(menu.target, OverlayTarget::Agent { bound: true, .. });
                    if bound {
                        if confirming {
                            text::MENU_CONFIRM_UNBIND
                        } else {
                            text::MENU_AGENT_UNBIND_RECENT
                        }
                    } else if confirming {
                        text::MENU_CONFIRM_REMOVE_TITLE
                    } else {
                        text::MENU_AGENT_REMOVE_TITLE
                    }
                }
                MenuCommand::CloseAgent => {
                    if confirming {
                        text::MENU_CONFIRM_CLOSE
                    } else {
                        text::MENU_AGENT_CLOSE
                    }
                }
                MenuCommand::WrapAsText => text::MENU_FOLD_AS_TEXT,
                MenuCommand::WrapAsCode => text::MENU_FOLD_AS_CODE,
                MenuCommand::WrapAsLog => text::MENU_FOLD_AS_LOG,
                MenuCommand::WrapAsCustom(_) => text::MENU_FOLD_AS_TEXT,
                MenuCommand::UnwrapPasteTag => text::MENU_UNWRAP_PASTE_TAG,
            };
            Cow::Borrowed(static_label)
        })
        .collect()
}

/// 提示词页名（删除确认用）。
pub(crate) fn prompt_page_name(
    state: &AppState,
    workspace: usize,
    owner: crate::app::prompt::PromptEditing,
    page: crate::app::prompt::PromptPageId,
) -> Option<String> {
    let panel = &state.workspaces.get(workspace)?.prompt_panel;
    let pages = match owner {
        crate::app::prompt::PromptEditing::Item(id) => &panel.tree.item(id)?.pages,
        crate::app::prompt::PromptEditing::Temp(id) => &panel.temp(id)?.pages,
    };
    pages
        .iter()
        .find(|candidate| candidate.id == page)
        .map(|page| page.name.clone())
}

/// 提示词树文件夹名。
pub(crate) fn prompt_folder_name(
    state: &AppState,
    workspace: usize,
    folder_id: i64,
) -> Option<String> {
    state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.prompt_panel.tree.folder(folder_id))
        .map(|folder| folder.name.clone())
}

/// 提示词条目名。
pub(crate) fn prompt_item_name(state: &AppState, workspace: usize, item_id: i64) -> Option<String> {
    state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.prompt_panel.tree.item(item_id))
        .map(|item| item.name.clone())
}

/// 临时提示词展示名（内容首行摘要）；空白内容返回 None。
pub(crate) fn prompt_temp_name(state: &AppState, workspace: usize, temp_id: u64) -> Option<String> {
    state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.prompt_panel.temp(temp_id))
        .map(|temp| temp.summary().to_string())
        .filter(|name| !name.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::state::AgentTitleOverride;
    use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

    #[test]
    fn agent_menu_title_desensitizes_exited_pane_and_shows_running_agent_name() {
        let mut state = AppState::demo();
        let pane_id = state.active_tab().layout.focus();
        {
            let pane = state.pane_mut_anywhere(pane_id).expect("pane");
            pane.agent = Some(PaneAgentSnapshot {
                kind: AgentKind::Claude,
                state: AgentState::Idle,
                title: None,
            });
        }
        let menu = Menu {
            anchor: (0, 0),
            target: OverlayTarget::Agent {
                workspace: 0,
                tab: 0,
                pane: pane_id,
                kind: AgentKind::Claude,
                bound: false,
            },
            commands: vec![MenuCommand::CloseAgent],
            selected: 0,
            confirming: false,
            scroll: None,
        };
        assert_eq!(
            menu_title(&state, &menu),
            text::agent_label(AgentKind::Claude)
        );

        // 退出保留态：右键菜单标题脱敏为 `exited`，不暴露旧 Agent 名。
        {
            let pane = state.pane_mut_anywhere(pane_id).expect("pane");
            pane.agent = None;
            pane.terminal_agent_exited = true;
            pane.terminal_agent_title =
                Some((AgentKind::Claude, AgentTitleOverride::custom("Retained")));
        }
        assert_eq!(menu_title(&state, &menu), text::AGENT_EXITED_LABEL);
    }
}
