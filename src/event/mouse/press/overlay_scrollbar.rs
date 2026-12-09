//! 模态浮层滚动条左键按下分派：命中轨道时跳转视口，命中 thumb 时登记拖拽偏移。

use crossterm::event::MouseEvent;
use ratatui::layout::Rect;

use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::ui;

use super::super::super::overlay::confirm_close_scrollbar_press;

pub(super) fn handle_overlay_scrollbar_press(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
    dirty: &mut bool,
) -> bool {
    if let Some(Overlay::Connect(panel)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::connect_layout(screen, panel)
        && let Some(bar) = layout.scrollbar
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => state.connect_scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_connect_viewport(state, offset, layout.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::ReferencedFolderSearch(search)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::referenced_search_layout(screen, search)
        && let Some(bar) = layout.scrollbar
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => state.referenced_search_scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_referenced_search_viewport(state, offset, layout.visible()) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::ReferencedFolderMenu(menu)) = state.overlay.as_ref() {
        let layout = ui::overlay::referenced_menu_layout(screen, menu);
        if let Some(bar) = layout.scrollbar
            && bar.track.contains((mouse.column, mouse.row).into())
        {
            match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
                Some(grab) => state.referenced_menu_scroll_drag = Some(grab),
                None => {
                    let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                    if update::set_referenced_menu_viewport(state, offset, layout.visible()) {
                        *dirty = true;
                    }
                }
            }
            return true;
        }
    }
    if confirm_close_scrollbar_press(state, screen, mouse.column, mouse.row) {
        *dirty = true;
        return true;
    }
    if let Some(Overlay::NewAgent(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::new_agent_shell(screen, dialog.agents.len())
        && let Some(bar) = ui::overlay::new_agent_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => state.new_agent_scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_new_agent_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::BindSession(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::bind_session_shell(screen, dialog.sessions.len())
        && let Some(bar) = ui::overlay::bind_session_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => state.bind_session_scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_bind_session_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::BindWorktree(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::bind_worktree_shell(screen, dialog.worktrees.len())
        && let Some(bar) = ui::overlay::bind_worktree_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => state.bind_worktree_scroll_drag = Some(grab),
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_bind_worktree_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::remote_connect_shell(screen, dialog.rows.len())
        && let Some(bar) = ui::overlay::remote_connect_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() {
                    dialog.scroll_drag = Some(grab);
                }
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_remote_connect_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref()
        && dialog.tab == crate::app::overlay::NewWorkspaceTab::Remote
        && let Some(shell) = ui::overlay::new_workspace_shell(screen, dialog)
        && let Some(bar) = ui::overlay::new_workspace_remote_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_mut() {
                    dialog.remote_scroll_drag = Some(grab);
                }
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_new_workspace_remote_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref()
        && let Some(shell) = ui::overlay::move_todo_shell(screen, dialog)
        && let Some(bar) = ui::overlay::move_todo_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() {
                    dialog.scroll_drag = Some(grab);
                }
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_move_todo_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::compute_notice_layout(
            screen,
            &state.openclaw_notices,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        )
        && let Some(bar) = layout.scrollbar
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::OpenClawNotice(dialog)) = state.overlay.as_mut() {
                    dialog.scroll_drag = Some(grab);
                }
                *dirty = true;
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_openclaw_notice_scroll(state, offset, layout.max_scroll) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_ref()
        && let Some(layout) = ui::overlay::compute_tasks_layout(
            screen,
            state,
            dialog,
            ui::main_content::lx::current_epoch_ms(),
        )
        && let Some(bar) = layout.scrollbar
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::OpenClawTasks(dialog)) = state.overlay.as_mut() {
                    dialog.scroll_drag = Some(grab);
                }
                *dirty = true;
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_openclaw_tasks_scroll(state, offset, layout.max_scroll) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    if let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref()
        && let Some(shell) =
            ui::overlay::lx_inventory_shell(screen, dialog.kind, dialog.items.len())
        && let Some(bar) = ui::overlay::lx_inventory_scrollbar(&shell, dialog)
        && bar.track.contains((mouse.column, mouse.row).into())
    {
        match ui::widgets::scrollbar::thumb_grab_offset(&bar, mouse.row) {
            Some(grab) => {
                if let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() {
                    dialog.scroll_drag = Some(grab);
                }
            }
            None => {
                let offset = ui::widgets::scrollbar::offset_from_track_row(&bar, mouse.row);
                if update::set_lx_inventory_viewport(state, offset, bar.visible) {
                    *dirty = true;
                }
            }
        }
        return true;
    }
    false
}
