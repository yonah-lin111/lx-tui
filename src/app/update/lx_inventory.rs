//! `lx` 首页资源模态弹窗（`AGENTS.md` / `MCP Servers` / `Skills`）的状态更新与按键响应。

use std::time::Instant;

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{
    LX_INVENTORY_MAX_ITEMS, LxInventoryKind, LxInventoryOverlay, Overlay, build_lx_inventory_items,
    pane_badge_for,
};
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::tiling::PaneId;
use crate::ui::text;

use super::interaction::show_toast_at;
use super::menu::close_overlay;

/// 打开 `lx` 首页资源居中模态弹窗。
pub fn open_lx_inventory_modal(state: &mut AppState, pane: PaneId, kind: LxInventoryKind) {
    let pane_badge = pane_badge_for(state, pane);
    let items = build_lx_inventory_items(state, pane, kind);
    state.overlay = Some(Overlay::LxInventory(LxInventoryOverlay::new(
        kind, pane, pane_badge, items,
    )));
}

/// 点选资源弹窗中的指定行；返回是否发生变化。
pub fn select_lx_inventory_row(state: &mut AppState, index: usize) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.select_row(index)
}

/// 按步长移动资源弹窗高亮；返回是否发生变化。
pub fn move_lx_inventory_selection(state: &mut AppState, delta: isize, visible: usize) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.move_selection(delta, visible)
}

/// 跳至资源弹窗首项或末项；返回是否发生变化。
pub fn select_lx_inventory_edge(state: &mut AppState, to_end: bool, visible: usize) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.items.is_empty() {
        return false;
    }
    let target = if to_end { dialog.items.len() - 1 } else { 0 };
    let delta = target as isize - dialog.selected as isize;
    dialog.move_selection(delta, visible)
}

/// 滚轮滚动资源弹窗列表视口；返回是否发生变化。
pub fn scroll_lx_inventory(
    state: &mut AppState,
    delta: isize,
    base: usize,
    visible: usize,
) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_viewport(delta, base, visible)
}

/// 直接设定资源弹窗列表视口起点（滚动条点击/拖拽）；返回是否发生变化。
pub fn set_lx_inventory_viewport(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.set_viewport(offset, visible)
}

/// 在系统文件管理器中定位当前高亮资源项；路径缺失时弹出全局 Warning Toast（弹窗不关闭）。
pub fn reveal_lx_inventory_selected(state: &mut AppState) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return false;
    };
    let Some(item) = dialog.selected_item() else {
        return false;
    };
    let source_pane = dialog.source_pane;
    match item
        .reveal_path
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
    {
        Some(path) => {
            state
                .effects
                .push(Effect::RevealInFileManager { path: path.clone() });
            true
        }
        None => {
            show_toast_at(
                state,
                Some(source_pane),
                Toast::new(
                    ToastKind::Warning,
                    text::LX_INVENTORY_PATH_NOT_FOUND,
                    Some(source_pane),
                    Instant::now(),
                ),
            );
            true
        }
    }
}

/// 首页资源弹窗键盘处理（使用默认可视容量）。
pub fn apply_lx_inventory_key(state: &mut AppState, key: OverlayKey) -> bool {
    apply_lx_inventory_key_with_visible(state, key, LX_INVENTORY_MAX_ITEMS)
}

/// 首页资源弹窗键盘处理（使用屏幕实际可视条目数）。
pub fn apply_lx_inventory_key_with_visible(
    state: &mut AppState,
    key: OverlayKey,
    visible: usize,
) -> bool {
    let page = isize::try_from(visible.max(1)).unwrap_or(1);
    match key {
        OverlayKey::Esc => {
            close_overlay(state);
            true
        }
        OverlayKey::Up => move_lx_inventory_selection(state, -1, visible),
        OverlayKey::Down => move_lx_inventory_selection(state, 1, visible),
        OverlayKey::PageUp => move_lx_inventory_selection(state, -page, visible),
        OverlayKey::PageDown => move_lx_inventory_selection(state, page, visible),
        OverlayKey::Home => select_lx_inventory_edge(state, false, visible),
        OverlayKey::End => select_lx_inventory_edge(state, true, visible),
        OverlayKey::Enter | OverlayKey::Char('o' | 'O') => reveal_lx_inventory_selected(state),
        _ => false,
    }
}
