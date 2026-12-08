//! `Overlay::LxInventory` 居中模态的键鼠交互路由。

use crossterm::event::MouseEvent;
use ratatui::layout::Rect;

use crate::app::actions::OverlayKey;
use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

use super::modal_dismissed;

/// 处理 `Overlay::LxInventory` 的鼠标左键点击：
/// - 点击浮层之外关闭弹窗；
/// - 普通左键点击列表行选中高亮；
/// - `Ctrl + 左键` 点击列表行选中并在系统文件管理器定位（缺失路径时弹全局 Warning Toast）。
pub(super) fn handle_inventory_click(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
) -> Option<(PaneId, Vec<u8>)> {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    let Some(shell) = ui::overlay::lx_inventory_shell(screen, dialog.items.len()) else {
        update::close_overlay(state);
        return None;
    };
    if modal_dismissed(state, &shell, mouse.column, mouse.row) {
        return None;
    }
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    if let Some(index) = ui::overlay::lx_inventory_row_at(screen, dialog, mouse.column, mouse.row) {
        update::select_lx_inventory_row(state, index);
        if crate::event::mouse::is_ctrl_primary_click(mouse) {
            update::reveal_lx_inventory_selected(state);
        }
    }
    None
}

/// 处理 macOS 终端将 `Ctrl + 左键` 映射为 `MouseButton::Right + CONTROL` 时的资源定位点击。
pub(crate) fn handle_inventory_ctrl_right_click(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
) -> bool {
    if !crate::event::mouse::is_ctrl_primary_click(mouse) {
        return false;
    }
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return false;
    };
    let Some(index) = ui::overlay::lx_inventory_row_at(screen, dialog, mouse.column, mouse.row)
    else {
        return false;
    };
    update::select_lx_inventory_row(state, index);
    update::reveal_lx_inventory_selected(state);
    true
}

/// 处理 `Overlay::LxInventory` 的键盘导航、定位与关闭。
pub(crate) fn handle_inventory_key(state: &mut AppState, screen: Rect, key: OverlayKey) -> bool {
    let visible = match state.overlay.as_ref() {
        Some(Overlay::LxInventory(dialog)) => {
            ui::overlay::lx_inventory_shell(screen, dialog.items.len())
                .map(|shell| ui::overlay::lx_inventory_max_items(&shell))
                .unwrap_or(crate::app::overlay::LX_INVENTORY_MAX_ITEMS)
                .max(1)
        }
        _ => return false,
    };
    update::apply_lx_inventory_key_with_visible(state, key, visible)
}

/// 处理 `Overlay::LxInventory` 打开期间的鼠标滚轮滚动。
pub(crate) fn handle_inventory_wheel(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
    delta: isize,
) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return false;
    };
    let Some(shell) = ui::overlay::lx_inventory_shell(screen, dialog.items.len()) else {
        return false;
    };
    if !shell.area.contains((mouse.column, mouse.row).into()) {
        return false;
    }
    let visible = ui::overlay::lx_inventory_max_items(&shell);
    let start = ui::overlay::lx_inventory_visible_start(dialog, visible);
    update::scroll_lx_inventory(state, delta, start, visible)
}

#[cfg(test)]
mod tests;
