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

/// 刷新当前打开的指定种类首页资源弹窗条目（保持高亮与滚动偏移）。
fn refresh_open_lx_inventory(state: &mut AppState, kind: LxInventoryKind) -> bool {
    let source_pane = match state.overlay.as_ref() {
        Some(Overlay::LxInventory(dialog)) if dialog.kind == kind => dialog.source_pane,
        _ => return false,
    };
    let next_items = build_lx_inventory_items(state, source_pane, kind);
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.items == next_items {
        return false;
    }
    dialog.items = next_items;
    if dialog.items.is_empty() {
        dialog.selected = 0;
        dialog.scroll = 0;
    } else {
        let last = dialog.items.len() - 1;
        dialog.selected = dialog.selected.min(last);
        dialog.scroll = dialog.scroll.min(last);
    }
    true
}

/// 刷新已打开的 MCP 资源弹窗（供 MCP 后台状态变更后原地同步）。
pub fn refresh_open_lx_inventory_mcp(state: &mut AppState) -> bool {
    refresh_open_lx_inventory(state, LxInventoryKind::Mcp)
}

/// 刷新已打开的 AGENTS.md 资源弹窗（供磁盘热重载后原地同步）。
pub fn refresh_open_lx_inventory_agents_md(state: &mut AppState) -> bool {
    refresh_open_lx_inventory(state, LxInventoryKind::AgentsMd)
}

/// 在 MCP 资源弹窗中对当前高亮服务器执行连接/断开/重连（对齐 `/mcp` 的 `Enter` / `Space`）。
pub fn toggle_lx_inventory_mcp_selected(state: &mut AppState) -> bool {
    let (source_pane, server_name) = match state.overlay.as_ref() {
        Some(Overlay::LxInventory(dialog)) if dialog.kind == LxInventoryKind::Mcp => {
            let Some(item) = dialog.selected_item() else {
                return false;
            };
            (dialog.source_pane, item.name.clone())
        }
        _ => return false,
    };
    let outcome = super::chat::mcp::toggle_mcp_server_for_pane(state, source_pane, &server_name);
    if outcome == super::chat::mcp::McpToggleOutcome::DisabledInSettings {
        show_toast_at(
            state,
            Some(source_pane),
            Toast::new(
                ToastKind::Warning,
                text::LX_MCP_DISABLED_IN_SETTINGS,
                Some(source_pane),
                Instant::now(),
            ),
        );
    }
    refresh_open_lx_inventory(state, LxInventoryKind::Mcp);
    true
}

/// 复制当前高亮资源项路径到系统剪贴板（`Ctrl+C` / `Cmd+C`）。
pub fn copy_lx_inventory_selected_path(state: &mut AppState) -> bool {
    let Some(Overlay::LxInventory(dialog)) = state.overlay.as_ref() else {
        return false;
    };
    let Some(item) = dialog.selected_item() else {
        return false;
    };
    let source_pane = dialog.source_pane;
    let path_text = item
        .reveal_path
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| (!item.detail.trim().is_empty()).then(|| item.detail.clone()));
    match path_text {
        Some(text) => {
            state
                .effects
                .push(Effect::CopyToClipboard { text, anchor: None });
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
    let is_mcp = matches!(
        state.overlay.as_ref(),
        Some(Overlay::LxInventory(dialog)) if dialog.kind == LxInventoryKind::Mcp
    );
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
        OverlayKey::Enter | OverlayKey::Char(' ') if is_mcp => {
            toggle_lx_inventory_mcp_selected(state)
        }
        OverlayKey::EnterFolder if !is_mcp => reveal_lx_inventory_selected(state),
        OverlayKey::Copy => copy_lx_inventory_selected_path(state),
        _ => false,
    }
}
