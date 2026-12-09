//! 浮层渲染：右键菜单、重命名与关闭确认；几何与命中供事件循环复用。

mod agent_title;
mod bind_session;
mod bind_worktree;
mod connect;
pub mod dialog;
pub mod hook_review;
mod lx_inventory;
pub mod menu;
mod move_todo;
mod new_agent;
mod new_workspace;
pub mod openclaw_notice;
pub mod openclaw_tasks;
mod referenced;
mod remote_connect;
pub mod save_draft;

pub use agent_title::{
    AgentTitleButton, agent_title_button_at, agent_title_row_at, agent_title_shell,
};
pub use bind_session::{
    BindSessionButton, bind_session_button_at, bind_session_max_items, bind_session_row_at,
    bind_session_rows_rect, bind_session_scrollbar, bind_session_search_rect, bind_session_shell,
    bind_session_visible_start,
};
pub use bind_worktree::{
    BindWorktreeButton, bind_worktree_button_at, bind_worktree_max_items, bind_worktree_row_at,
    bind_worktree_rows_rect, bind_worktree_scrollbar, bind_worktree_search_rect,
    bind_worktree_shell, bind_worktree_visible_start,
};
pub use connect::{
    CONNECT_HEIGHT, CONNECT_WIDTH, ConnectLayout, connect_layout, connect_row_at, render_connect,
};
pub use dialog::*;
pub use hook_review::{
    HookReviewLayout, compute_hook_review_layout, hook_review_button_at, hook_review_rect,
    render_hook_review,
};
pub use lx_inventory::{
    lx_inventory_max_items, lx_inventory_max_rows, lx_inventory_rows_rect, lx_inventory_scrollbar,
    lx_inventory_shell, lx_inventory_visible_start, row_at as lx_inventory_row_at,
};
pub use menu::*;
pub use move_todo::{
    MoveTodoButton, move_todo_button_at, move_todo_max_rows, move_todo_mode_at,
    move_todo_mode_rects, move_todo_row_at, move_todo_rows_rect, move_todo_scrollbar,
    move_todo_search_rect, move_todo_shell, move_todo_visible_start,
};
pub use new_agent::{
    NewAgentButton, new_agent_button_at, new_agent_max_rows, new_agent_row_at, new_agent_scrollbar,
    new_agent_search_rect, new_agent_shell, new_agent_visible_start,
};
pub use new_workspace::{
    NewWorkspaceButton, new_workspace_button_at, new_workspace_input_rect,
    new_workspace_remote_max_rows, new_workspace_remote_row_at, new_workspace_remote_rows_rect,
    new_workspace_remote_scrollbar, new_workspace_remote_visible_start, new_workspace_shell,
    new_workspace_tab_at, new_workspace_tab_rects,
};
pub use openclaw_notice::{
    MAX_EXPANDED_BODY_LINES, NoticeItemLayout, NoticeModalHit, NoticeModalLayout,
    compute_notice_layout, format_relative_time_ms, notice_hit_at, notice_modal_rect,
    render_openclaw_notice,
};
pub use openclaw_tasks::{
    TasksModalHit, TasksModalLayout, compute_tasks_layout, render_openclaw_tasks, tasks_hit_at,
    tasks_modal_rect,
};
pub use referenced::{
    ReferencedInputButton, ReferencedMenuLayout, ReferencedSearchLayout,
    referenced_input_button_at, referenced_input_shell, referenced_menu_layout,
    referenced_menu_row_at, referenced_search_copy_at, referenced_search_item_at,
    referenced_search_layout,
};
pub use remote_connect::{
    RemoteConnectButton, remote_connect_button_at, remote_connect_max_rows, remote_connect_row_at,
    remote_connect_rows_rect, remote_connect_scrollbar, remote_connect_search_rect,
    remote_connect_shell, remote_connect_visible_start,
};
pub use save_draft::*;

#[cfg(test)]
pub(crate) use dialog::BUTTON_GAP;
#[cfg(test)]
pub(crate) use save_draft::SAVE_DRAFT_BUTTONS;

use agent_title::render_agent_title;
use bind_session::render_bind_session;
use bind_worktree::render_bind_worktree;
use lx_inventory::render_lx_inventory;
use move_todo::render_move_todo;
use new_agent::render_new_agent;
use referenced::{
    render_referenced_input, render_referenced_menu, render_referenced_menu_footer,
    render_referenced_search, render_referenced_search_footer,
};
use remote_connect::render_remote_connect;

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::ui::widgets;

/// 渲染当前浮层；返回需要同步的硬件光标位置（重命名、新建工作区或删除确认口令输入）。
pub fn render(frame: &mut Frame<'_>, screen: Rect, state: &AppState) -> Option<(u16, u16)> {
    match state.overlay.as_ref()? {
        Overlay::Menu(menu_state) => {
            let labels = menu::menu_labels(menu_state);
            let title = menu::menu_title(state, menu_state);
            let layout = widgets::menu::layout_scrolled(
                screen,
                menu_state.anchor,
                &title,
                &labels,
                Some(menu_state.selected),
                menu_state.scroll,
            );
            let selected = state.menu_hover.then_some(menu_state.selected);
            let confirming = menu_state.confirming.then_some(menu_state.selected);
            widgets::menu::render_with_confirm(
                frame, &layout, &title, &labels, selected, confirming,
            );
            None
        }
        Overlay::Rename(rename) => dialog::render_rename(frame, screen, rename),
        Overlay::ResumeSessionEdit(edit) => dialog::render_resume_session_edit(frame, screen, edit),
        Overlay::NewWorkspace(new_ws) => new_workspace::render_new_workspace(
            frame,
            screen,
            new_ws,
            state.workspace_history.new_workspace_confirming,
        ),
        Overlay::ConfirmClose(confirm) => dialog::render_confirm(frame, screen, state, confirm),
        Overlay::TrustWorkspace(trust) => {
            dialog::render_trust(frame, screen, trust);
            None
        }
        Overlay::NewNode(node) => dialog::render_new_node(frame, screen, node),
        Overlay::SaveDraft(dialog) => save_draft::render_save_draft(frame, screen, dialog),
        Overlay::ReferencedFolderMenu(menu) => {
            render_referenced_menu(frame, screen, menu);
            render_referenced_menu_footer(frame, screen, menu);
            None
        }
        Overlay::ReferencedFolderInput(input) => render_referenced_input(frame, screen, input),
        Overlay::ReferencedFolderSearch(search) => {
            let cursor = render_referenced_search(frame, screen, search);
            render_referenced_search_footer(frame, screen, search);
            cursor
        }
        Overlay::ReferencedFolderDelete(delete) => {
            dialog::render_referenced_delete(frame, screen, delete);
            None
        }
        Overlay::Connect(panel) => render_connect(frame, screen, panel),
        Overlay::AgentTitle(dialog) => render_agent_title(frame, screen, dialog),
        Overlay::NewAgent(dialog) => render_new_agent(frame, screen, dialog),
        Overlay::BindSession(dialog) => render_bind_session(frame, screen, dialog),
        Overlay::BindWorktree(dialog) => render_bind_worktree(frame, screen, state, dialog),
        Overlay::MoveTodo(dialog) => render_move_todo(frame, screen, dialog),
        Overlay::OpenClawNotice(dialog) => {
            let now_ms = crate::ui::main_content::lx::current_epoch_ms();
            render_openclaw_notice(frame, screen, &state.openclaw_notices, dialog, now_ms);
            None
        }
        Overlay::OpenClawTasks(dialog) => {
            let now_ms = crate::ui::main_content::lx::current_epoch_ms();
            render_openclaw_tasks(frame, screen, state, dialog, now_ms);
            None
        }
        Overlay::HookReview(dialog) => {
            render_hook_review(frame, screen, dialog);
            None
        }
        Overlay::RemoteConnect(dialog) => render_remote_connect(frame, screen, dialog),
        Overlay::LxInventory(dialog) => {
            render_lx_inventory(frame, screen, dialog);
            None
        }
    }
}

#[cfg(test)]
#[path = "overlay/connect_tests.rs"]
mod connect_tests;
#[cfg(test)]
mod tests;
