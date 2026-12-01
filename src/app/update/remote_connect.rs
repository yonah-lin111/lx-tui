//! 主区域窗格远程终端选择弹窗的状态更新与按键处理。

use std::time::Instant;

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{Overlay, RemoteConnectDialog};
use crate::app::state::{AppState, PaneKind, PaneRemoteStatus, PaneView};
use crate::tiling::PaneId;

use super::menu::close_overlay;

/// 打开远程终端选择弹窗：校验目标窗格并快照当前 `remote_config`。
pub fn open_remote_connect_dialog(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
) {
    let Some(pane_state) = state
        .workspaces
        .get(workspace)
        .and_then(|ws| ws.tabs.get(tab))
        .and_then(|t| t.pane(pane))
        .filter(|p| p.kind == PaneKind::Terminal && p.view == PaneView::Terminal)
    else {
        return;
    };
    let connected_host_id = pane_state
        .remote
        .as_ref()
        .filter(|remote| remote.status == PaneRemoteStatus::Connected)
        .map(|remote| remote.host_id.as_str());
    let dialog = RemoteConnectDialog::new(
        workspace,
        tab,
        pane,
        &state.remote_config,
        connected_host_id,
    );
    state.overlay = Some(Overlay::RemoteConnect(dialog));
}

/// 上下移动远程终端弹窗高亮；返回是否变化。
pub fn move_remote_connect_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.move_selection(delta)
}

/// 点选远程终端弹窗的某一行（过滤下标）。
pub fn set_remote_connect_selection(state: &mut AppState, filtered_index: usize) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.select(filtered_index)
}

/// 弹窗行双击判定：同一行在双击窗口内再次点击返回 true，并清除记录防止三击连发。
pub fn remote_connect_double_click(
    state: &mut AppState,
    filtered_index: usize,
    now: Instant,
) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let double = dialog.last_click.is_some_and(|(last, at)| {
        last == filtered_index
            && now.saturating_duration_since(at) <= super::PROMPT_DOUBLE_CLICK_WINDOW
    });
    dialog.last_click = if double {
        None
    } else {
        Some((filtered_index, now))
    };
    double
}

/// 清空搜索框（保持弹窗打开）。
pub fn clear_remote_connect_query(state: &mut AppState) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.clear_query()
}

/// 滚轮滚动远程终端弹窗列表视口。
pub fn scroll_remote_connect(
    state: &mut AppState,
    delta: isize,
    start: usize,
    visible: usize,
) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_viewport(delta, start, visible)
}

/// 直接设定远程终端弹窗列表视口起点。
pub fn set_remote_connect_viewport(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.set_viewport(offset, visible)
}

/// 提交当前高亮的远程主机：关闭弹窗并推入 `Effect::ConnectRemoteHost`。
///
/// 若当前无可选主机或目标窗格已消失，不产生连接效应。
pub fn commit_remote_connect(state: &mut AppState) {
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        return;
    };
    let Some(host) = dialog.selected_host() else {
        return;
    };
    let pane = dialog.pane;
    let host_id = host.id.clone();
    if !state
        .pane_anywhere(pane)
        .is_some_and(|p| p.kind == PaneKind::Terminal && p.view == PaneView::Terminal)
    {
        close_overlay(state);
        return;
    }
    close_overlay(state);
    state
        .effects
        .push(Effect::ConnectRemoteHost { pane, host_id });
}

/// 远程终端弹窗按键分派：Esc 关闭、上下切换、Enter 连接、Clear 清空搜索、其余编辑搜索框。
pub fn apply_remote_connect_key(state: &mut AppState, key: OverlayKey) {
    match key {
        OverlayKey::Esc => close_overlay(state),
        OverlayKey::Up => {
            move_remote_connect_selection(state, -1);
        }
        OverlayKey::Down => {
            move_remote_connect_selection(state, 1);
        }
        OverlayKey::Enter => commit_remote_connect(state),
        OverlayKey::Clear => {
            clear_remote_connect_query(state);
        }
        _ => {
            let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_mut() else {
                return;
            };
            let before = dialog.query.text().to_string();
            if dialog.query.apply_edit_key(key) && dialog.query.text() != before {
                dialog.normalize_selection();
            }
        }
    }
}

#[cfg(test)]
mod tests;
