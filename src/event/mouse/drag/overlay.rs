//! 浮层滚动条拖拽：连接、引用文件夹、Agents、确认、Todo 移动与 OpenClaw 模态的 thumb 拖动换算。

use crossterm::event::MouseEvent;

use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::ui;

use super::super::super::session::Geometry;

/// 浮层滚动条拖拽：命中已登记 thumb 的浮层时更新视口并返回 `true`（调用方应立即返回）。
pub(super) fn handle_overlay_scroll_drag(
    mouse: &MouseEvent,
    state: &mut AppState,
    geometry: &Geometry,
    dirty: &mut bool,
) -> bool {
    if let Some(grab) = state.connect_scroll_drag {
        if let Some(Overlay::Connect(panel)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::connect_layout(geometry.screen, panel)
            && let Some(bar) = layout.scrollbar
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_connect_viewport(state, offset, layout.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(grab) = state.referenced_search_scroll_drag {
        if let Some(Overlay::ReferencedFolderSearch(search)) = state.overlay.as_ref()
            && let Some(layout) = ui::overlay::referenced_search_layout(geometry.screen, search)
            && let Some(bar) = layout.scrollbar
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_referenced_search_viewport(state, offset, layout.visible()) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(grab) = state.referenced_menu_scroll_drag {
        if let Some(Overlay::ReferencedFolderMenu(menu)) = state.overlay.as_ref() {
            let layout = ui::overlay::referenced_menu_layout(geometry.screen, menu);
            if let Some(bar) = layout.scrollbar {
                let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
                if update::set_referenced_menu_viewport(state, offset, layout.visible()) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(grab) = state.new_agent_scroll_drag {
        if let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref()
            && let Some(shell) = ui::overlay::new_agent_shell(geometry.screen, dialog.agents.len())
            && let Some(bar) = ui::overlay::new_agent_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_new_agent_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(grab) = state.bind_session_scroll_drag {
        if let Some(Overlay::BindSession(dialog)) = state.overlay.as_ref()
            && let Some(shell) =
                ui::overlay::bind_session_shell(geometry.screen, dialog.sessions.len())
            && let Some(bar) = ui::overlay::bind_session_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_bind_session_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(grab) = state.bind_worktree_scroll_drag {
        if let Some(Overlay::BindWorktree(dialog)) = state.overlay.as_ref()
            && let Some(shell) =
                ui::overlay::bind_worktree_shell(geometry.screen, dialog.worktrees.len())
            && let Some(bar) = ui::overlay::bind_worktree_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_bind_worktree_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::ConfirmClose(confirm)) = state.overlay.as_ref()
        && let Some(grab) = confirm.scroll_drag
    {
        if let Some(layout) = ui::overlay::confirm_close_layout(state, geometry.screen, confirm)
            && let Some(bar) = layout.scrollbar
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_confirm_close_scroll_with_rows(state, offset, layout.visible_rows) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref()
        && let Some(grab) = dialog.scroll_drag
    {
        if let Some(shell) = ui::overlay::remote_connect_shell(geometry.screen, dialog.rows.len())
            && let Some(bar) = ui::overlay::remote_connect_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_remote_connect_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref()
        && dialog.tab == crate::app::overlay::NewWorkspaceTab::Remote
        && let Some(grab) = dialog.remote_scroll_drag
    {
        if let Some(shell) = ui::overlay::new_workspace_shell(geometry.screen, dialog)
            && let Some(bar) = ui::overlay::new_workspace_remote_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_new_workspace_remote_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref()
        && let Some(grab) = dialog.scroll_drag
    {
        if let Some(shell) = ui::overlay::move_todo_shell(geometry.screen, dialog)
            && let Some(bar) = ui::overlay::move_todo_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_move_todo_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref()
        && let Some(grab) = dialog.scroll_drag
    {
        if let Some(layout) = ui::overlay::compute_notice_layout(
            geometry.screen,
            &state.openclaw_notices,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        ) && let Some(bar) = layout.scrollbar
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_openclaw_notice_scroll(state, offset, layout.max_scroll) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref()
        && let Some(grab) = dialog.scroll_drag
    {
        if let Some(layout) = ui::overlay::compute_tasks_layout(
            geometry.screen,
            state,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        ) && let Some(bar) = layout.scrollbar
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_openclaw_tasks_scroll(state, offset, layout.max_scroll) {
                *dirty = true;
            }
        }
        return true;
    }
    if let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref()
        && let Some(grab) = dialog.scroll_drag
    {
        if let Some(shell) =
            ui::overlay::lx_inventory_shell(geometry.screen, dialog.kind, dialog.items.len())
            && let Some(bar) = ui::overlay::lx_inventory_scrollbar(&shell, dialog)
        {
            let offset = ui::widgets::scrollbar::offset_from_drag_row(&bar, mouse.row, grab);
            if update::set_lx_inventory_viewport(state, offset, bar.visible) {
                *dirty = true;
            }
        }
        return true;
    }
    false
}

/// 左键释放：清空浮层内残留的滚动条 thumb 抓取状态；命中时返回 `true`。
pub(super) fn finish_overlay_scroll_drag(state: &mut AppState, dirty: &mut bool) -> bool {
    if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut()
        && dialog.scroll_drag.take().is_some()
    {
        state.overlay_input_drag = false;
        *dirty = true;
        return true;
    }
    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut()
        && dialog.scroll_drag.take().is_some()
    {
        *dirty = true;
        return true;
    }
    if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_mut()
        && dialog.scroll_drag.take().is_some()
    {
        *dirty = true;
        return true;
    }
    if let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut()
        && dialog.scroll_drag.take().is_some()
    {
        state.overlay_input_drag = false;
        *dirty = true;
        return true;
    }
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut()
        && dialog.remote_scroll_drag.take().is_some()
    {
        state.overlay_input_drag = false;
        *dirty = true;
        return true;
    }
    if let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut()
        && dialog.scroll_drag.take().is_some()
    {
        *dirty = true;
        return true;
    }
    false
}
