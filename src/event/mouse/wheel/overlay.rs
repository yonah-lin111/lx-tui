//! 模态浮层打开期间的鼠标滚轮处理（不穿透到底层容器）。

use crossterm::event::MouseEvent;

use crate::app::state::AppState;
use crate::app::update;
use crate::ui;

use super::vertical_wheel_delta;
use crate::event::session::Geometry;

/// 若当前存在浮层，则消费本次滚轮事件（仅支持滚动的浮层更新视口，其余直接吞掉）；
/// 返回 `true` 表示事件已消费，调用方不得继续穿透到底层窗格或侧栏。
pub(super) fn handle_overlay_wheel(
    mouse: &MouseEvent,
    state: &mut AppState,
    geometry: &Geometry,
    dirty: &mut bool,
) -> bool {
    if state.overlay.is_none() {
        return false;
    }
    let Some(delta) = vertical_wheel_delta(mouse.kind) else {
        return true;
    };
    if let Some(crate::app::overlay::Overlay::ReferencedFolderSearch(search)) =
        state.overlay.as_ref()
        && let Some(layout) = ui::overlay::referenced_search_layout(geometry.screen, search)
        && layout.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_referenced_search(state, delta, layout.start, layout.visible()) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::Connect(panel)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::connect_layout(geometry.screen, panel)
        && layout.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_connect(state, delta, layout.start, layout.visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::ReferencedFolderMenu(menu)) = state.overlay.as_ref() {
        let layout = ui::overlay::referenced_menu_layout(geometry.screen, menu);
        if layout.area.contains((mouse.column, mouse.row).into())
            && update::scroll_referenced_menu(state, delta, layout.start, layout.visible())
        {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::ConfirmClose(confirm)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::confirm_close_layout(state, geometry.screen, confirm)
        && layout.shell.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_confirm_close_with_rows(state, delta, layout.visible_rows) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::NewAgent(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::new_agent_shell(geometry.screen, dialog.agents.len())
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::new_agent_max_rows(&shell);
        let start = ui::overlay::new_agent_visible_start(dialog, visible);
        if update::scroll_new_agent(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::BindSession(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::bind_session_shell(geometry.screen, dialog.sessions.len())
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::bind_session_max_items(&shell);
        let start = ui::overlay::bind_session_visible_start(dialog, visible);
        if update::scroll_bind_session(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_ref()
        && let Some(shell) =
            ui::overlay::bind_worktree_shell(geometry.screen, dialog.worktrees.len())
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::bind_worktree_max_items(&shell);
        let start = ui::overlay::bind_worktree_visible_start(dialog, visible);
        if update::scroll_bind_worktree(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::RemoteConnect(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::remote_connect_shell(geometry.screen, dialog.rows.len())
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::remote_connect_max_rows(&shell);
        let start = ui::overlay::remote_connect_visible_start(dialog, visible);
        if update::scroll_remote_connect(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::NewWorkspace(dialog)) = state.overlay.as_ref()
        && dialog.tab == crate::app::overlay::NewWorkspaceTab::Remote
        && let Some(shell) = ui::overlay::new_workspace_shell(geometry.screen, dialog)
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::new_workspace_remote_max_rows(&shell);
        let start = ui::overlay::new_workspace_remote_visible_start(dialog, visible);
        if update::scroll_new_workspace_remote(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::MoveTodo(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::move_todo_shell(geometry.screen, dialog)
        && shell.area.contains((mouse.column, mouse.row).into())
    {
        let visible = ui::overlay::move_todo_max_rows(&shell, dialog);
        let start = ui::overlay::move_todo_visible_start(dialog, visible);
        if update::scroll_move_todo(state, delta, start, visible) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::compute_notice_layout(
            geometry.screen,
            &state.openclaw_notices,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        )
        && layout.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_openclaw_notice(state, layout.scroll, delta, layout.max_scroll) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::compute_tasks_layout(
            geometry.screen,
            state,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        )
        && layout.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_openclaw_tasks(state, layout.start, delta, layout.max_scroll) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::HookReview(dialog)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::compute_hook_review_layout(geometry.screen, dialog)
        && layout.area.contains((mouse.column, mouse.row).into())
    {
        if update::scroll_hook_review(state, delta, layout.max_scroll) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::LxInventory(_)) = state.overlay.as_ref() {
        if crate::event::overlay::handle_inventory_wheel(state, geometry.screen, mouse, delta) {
            *dirty = true;
        }
        return true;
    }
    if let Some(crate::app::overlay::Overlay::Menu(menu)) = state.overlay.as_ref() {
        let layout = ui::overlay::menu_layout(state, geometry.screen, menu);
        if layout.area.contains((mouse.column, mouse.row).into())
            && update::scroll_menu(state, delta, layout.scroll, layout.item_rects.len())
        {
            *dirty = true;
        }
        return true;
    }
    true
}
