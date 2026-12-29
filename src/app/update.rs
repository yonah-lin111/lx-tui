//! 行为到状态的转换；几何信息由事件循环传入，保证逻辑纯且可测。

mod agent_title;
pub mod agent_worktree;
mod bind_session;
mod chat;
pub(crate) use chat::pending_actions::{compact_owner_pane, flush_pending_actions};
mod compact_layout;
mod dialog;
mod docs;
mod editor;
pub mod files;
mod focus;
mod interaction;
mod lx_inventory;
mod menu;
mod new_agent;
mod new_workspace;
mod pane;
mod prompt;
mod quit;
mod referenced;
mod remote_connect;
mod remote_mention;
mod remote_workspace;
mod resume_edit;
mod right_panel;
mod selection;
mod todo;
mod trust;
mod workspace;
mod workspace_history;
mod workspace_list;
mod worktree;

pub use agent_title::*;
pub use agent_worktree::{
    apply_agent_cwd_signal, apply_bind_worktree_key, bind_worktree_double_click,
    commit_selected_agent_worktree, match_linked_worktree, move_bind_worktree_selection,
    open_bind_worktree_dialog, scroll_bind_worktree, set_bind_worktree_selection,
    set_bind_worktree_viewport, sync_agent_worktrees_on_git_refresh, unbind_agent_worktree,
};
pub use bind_session::*;
pub use chat::*;
pub use compact_layout::*;
pub use dialog::*;
pub use docs::*;
pub use editor::*;
pub use focus::*;
pub use interaction::*;
pub use lx_inventory::*;
pub use menu::*;
pub use new_agent::*;
pub use new_workspace::*;
pub use pane::*;
pub use prompt::*;
pub use quit::{confirm_quit, request_quit};
pub use referenced::*;
pub use remote_connect::*;
pub use remote_mention::{apply_remote_mention_entries, resolve_remote_mention_pane};
pub use remote_workspace::*;
pub use resume_edit::*;
pub use right_panel::*;
pub use selection::*;
pub use todo::*;
pub use trust::*;
pub use workspace::*;
pub use workspace_history::*;
pub use workspace_list::*;
pub use worktree::{
    GitRefresh, ResolvedWorkspaceGit, apply_git_refresh, open_unopened_worktree,
    request_git_refresh, retry_git_queries, take_git_requests, toggle_git_worktrees,
    toggle_workspace_group, worktree_candidates,
};

use super::actions::Action;
use super::state::{AppState, FocusedContainer};

/// 应用行为。
pub fn apply(action: Action, state: &mut AppState) {
    match action {
        Action::RequestQuit => quit::request_quit(state),
        Action::ToggleSidebar => {
            if state.compact_restore.is_some() {
                compact_layout::toggle_compact_left(state);
            } else {
                state.sidebar_collapsed = !state.sidebar_collapsed;
            }
        }
        Action::TogglePrompt => {
            if state.compact_restore.is_some() {
                compact_layout::toggle_compact_right(state);
                return;
            }
            if state.prompt_left {
                return;
            }
            state.prompt_collapsed = !state.prompt_collapsed;
            if state.prompt_collapsed {
                commit_todo_edit(state);
                state.set_focus(FocusedContainer::Panes);
                clear_selection(state);
                state.prompt.clear_panel();
                state.docs.clear_panel();
                right_panel::clear_right_web_transient_state(state);
                state.prompt_drag = None;
                state.docs_drag = None;
                state.docs_hover = None;
                state.docs_scroll_drag = None;
                state.docs_search_drag = false;
                state.todo_drag = None;
                state.todo_scroll_drag = None;
                state.todo_row_click = None;
                state.todo_input_drag = false;
                state.todo_hover = None;
                state.prompt_todo_scroll_drag = None;
            }
        }
        Action::TogglePanes => {
            if state.compact_restore.is_none() {
                state.panes_collapsed = !state.panes_collapsed;
            }
        }
        Action::ToggleAgents => state.agents_collapsed = !state.agents_collapsed,
    }
}

#[cfg(test)]
mod tests;
