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
/// - 点击列表行选中高亮（不再响应 `Ctrl + 点击`）。
pub(super) fn handle_inventory_click(
    state: &mut AppState,
    screen: Rect,
    mouse: &MouseEvent,
) -> Option<(PaneId, Vec<u8>)> {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    let Some(shell) = ui::overlay::lx_inventory_shell(screen, dialog.kind, dialog.items.len())
    else {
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
    }
    None
}

/// 处理 `Overlay::LxInventory` 的键盘导航、定位与关闭。
pub(crate) fn handle_inventory_key(state: &mut AppState, screen: Rect, key: OverlayKey) -> bool {
    let visible = match state.overlay.as_ref() {
        Some(Overlay::LxInventory(dialog)) => {
            ui::overlay::lx_inventory_shell(screen, dialog.kind, dialog.items.len())
                .map(|shell| ui::overlay::lx_inventory_max_items(&shell, dialog.kind))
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
    let Some(shell) = ui::overlay::lx_inventory_shell(screen, dialog.kind, dialog.items.len())
    else {
        return false;
    };
    if !shell.area.contains((mouse.column, mouse.row).into()) {
        return false;
    }
    let visible = ui::overlay::lx_inventory_max_items(&shell, dialog.kind);
    let start = ui::overlay::lx_inventory_visible_start(dialog, visible);
    update::scroll_lx_inventory(state, delta, start, visible)
}

#[cfg(test)]
mod tests;
