//! 远程终端选择弹窗的鼠标左键点击路由。

use std::time::Instant;

use ratatui::layout::Rect;

use crate::app::actions::OverlayKey;
use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

use super::modal_dismissed;

/// 处理远程终端选择弹窗内的左键点击：
/// - 点弹窗外部关闭；
/// - 点列表行：单击选中、双击立即发起连接；
/// - 点底部按钮：`Connect` 提交、`Clear` 清空搜索、`Cancel` 关闭。
pub(super) fn handle_remote_connect_click(
    state: &mut AppState,
    row_count: usize,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<(PaneId, Vec<u8>)> {
    let Some(shell) = ui::overlay::remote_connect_shell(screen, row_count) else {
        update::close_overlay(state);
        return None;
    };
    if modal_dismissed(state, &shell, column, row) {
        return None;
    }
    let Some(Overlay::RemoteConnect(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    if let Some(filtered_index) = ui::overlay::remote_connect_row_at(&shell, dialog, column, row) {
        let is_double = update::remote_connect_double_click(state, filtered_index, Instant::now());
        update::set_remote_connect_selection(state, filtered_index);
        if is_double {
            update::apply_overlay_key(state, OverlayKey::Enter);
        }
        return None;
    }
    if let Some(button) = ui::overlay::remote_connect_button_at(&shell, column, row) {
        match button {
            ui::overlay::RemoteConnectButton::Connect => {
                update::apply_overlay_key(state, OverlayKey::Enter);
            }
            ui::overlay::RemoteConnectButton::Clear => {
                update::clear_remote_connect_query(state);
            }
            ui::overlay::RemoteConnectButton::Cancel => update::close_overlay(state),
        }
    }
    None
}
