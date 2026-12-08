//! 鼠标右键按下分派：拖拽取消、lx 嵌套/修饰右击与上下文菜单打开。

use std::collections::HashMap;

use crossterm::event::MouseEvent;

use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::config::Config;
use crate::event::remote::PaneSession;
use crate::tiling::PaneId;
use crate::ui;

use super::lx;
use crate::event::overlay::open_right_click_menu;
use crate::event::session::Geometry;

/// 鼠标右键按下事件处理。
pub(crate) fn handle_mouse_down_right(
    mouse: &MouseEvent,
    state: &mut AppState,
    sessions: &mut HashMap<PaneId, PaneSession>,
    geometry: &Geometry,
    config: &Config,
    cache: &mut ui::RenderCache,
    dirty: &mut bool,
) {
    if update::clear_tooltip(state) {
        *dirty = true;
    }
    state.agent_row_click = None;
    let Geometry { rects, view, .. } = geometry;
    let mut canceled_drag = state.todo_drag.take().is_some()
        | state.prompt_drag.take().is_some()
        | state.docs_drag.take().is_some()
        | state.docs_scroll_drag.take().is_some()
        | std::mem::take(&mut state.docs_search_drag)
        | state.prompt_todo_scroll_drag.take().is_some()
        | state.workspace_drag.take().is_some()
        | state.workspace_history.drag.take().is_some()
        | state.drag_autoscroll.take().is_some()
        | state.selection_autoscroll.take().is_some()
        | state.lx_selection_autoscroll.take().is_some();
    if let Some(sel) = state
        .prompt_todo_selection
        .as_mut()
        .filter(|sel| sel.is_dragging())
    {
        if sel.range().is_some() {
            sel.finish();
        } else {
            state.prompt_todo_selection = None;
        }
        canceled_drag = true;
    }
    state.workspace_dragging = false;
    state.workspace_drag_moved = false;
    state.workspace_history.dragging = false;
    state.workspace_history.drag_moved = false;
    if canceled_drag {
        *dirty = true;
    }
    // macOS 部分终端/触控板会将 `Ctrl + 左键点击` 映射为带 CONTROL 修饰键的右键事件：
    // 若落在 lx 聊天区的超链接或 AI Web 生图目标上，直接按 `Ctrl + 点击` 打开，不弹右键菜单。
    if lx::handle_lx_ctrl_right_click(mouse, state, geometry, config, cache, dirty) {
        return;
    }
    if super::super::is_ctrl_primary_click(mouse)
        && matches!(state.overlay, Some(Overlay::LxInventory(_)))
    {
        if ui::toast::rect(state, view, rects, geometry.screen, config)
            .is_some_and(|toast| toast.contains((mouse.column, mouse.row).into()))
        {
            return;
        }
        if crate::event::overlay::handle_inventory_ctrl_right_click(state, geometry.screen, mouse) {
            *dirty = true;
        }
        return;
    }
    if lx::forward_nested_lx_right_click(mouse, state, sessions, rects, dirty) {
        return;
    }
    // 菜单打开时右键不穿透：标签、工作区项或窗格上改挂菜单，其余位置关闭。
    if matches!(state.overlay, Some(Overlay::Menu(_))) {
        if open_right_click_menu(state, rects, view, mouse.column, mouse.row) {
            // 右键落点位于菜单容器内：初始显示悬停反馈。
            state.menu_hover = true;
        } else {
            update::close_overlay(state);
        }
        *dirty = true;
        return;
    }
    // 重命名与关闭确认期间右键吞掉，不替换模态。
    if state.overlay.is_some() {
        return;
    }
    if open_right_click_menu(state, rects, view, mouse.column, mouse.row) {
        // 右键落点位于菜单容器内：初始显示悬停反馈。
        state.menu_hover = true;
        *dirty = true;
    }
}
