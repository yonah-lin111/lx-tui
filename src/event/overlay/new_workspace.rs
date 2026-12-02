//! 双 Tab 新建工作区模态弹窗（`Local` | `Remote`）的鼠标左键点击路由。

use std::time::Instant;

use ratatui::layout::Rect;

use crate::app::overlay::{NewWorkspaceTab, Overlay};
use crate::app::state::AppState;
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

use super::modal_dismissed;

/// 处理新建工作区弹窗内的左键点击：
/// - 点弹窗外部关闭；
/// - 点顶部 `Local | Remote` Tab 切换；
/// - `Remote` Tab 点主机行：单击选中、双击立即创建/切换；
/// - 点底部按钮：`Create`/`Open` 提交、`Clear` 清空输入、`Cancel` 关闭。
pub(super) fn handle_new_workspace_click(
    state: &mut AppState,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<(PaneId, Vec<u8>)> {
    let confirming = state.workspace_history.new_workspace_confirming;
    let Some(shell) = (match state.overlay.as_ref() {
        Some(Overlay::NewWorkspace(dialog)) => ui::overlay::new_workspace_shell(screen, dialog),
        _ => return None,
    }) else {
        update::close_overlay(state);
        return None;
    };
    if modal_dismissed(state, &shell, column, row) {
        return None;
    }
    if let Some(tab) = ui::overlay::new_workspace_tab_at(&shell, column, row) {
        update::switch_new_workspace_tab(state, tab);
        return None;
    }
    let (is_remote_tab, row_hit, button_hit) = {
        let Some(Overlay::NewWorkspace(dialog)) = state.overlay.as_ref() else {
            return None;
        };
        let row_hit = (dialog.tab == NewWorkspaceTab::Remote)
            .then(|| ui::overlay::new_workspace_remote_row_at(&shell, dialog, column, row))
            .flatten();
        let button_hit =
            ui::overlay::new_workspace_button_at(&shell, dialog, confirming, column, row);
        (dialog.tab == NewWorkspaceTab::Remote, row_hit, button_hit)
    };
    if is_remote_tab && let Some(filtered_index) = row_hit {
        let is_double =
            update::new_workspace_remote_double_click(state, filtered_index, Instant::now());
        update::set_new_workspace_remote_selection(state, filtered_index);
        if is_double {
            update::commit_new_remote_workspace(state);
        }
        return None;
    }
    if let Some(button) = button_hit {
        match button {
            ui::overlay::NewWorkspaceButton::Create => {
                update::submit_new_workspace(state);
            }
            ui::overlay::NewWorkspaceButton::Clear => {
                update::clear_new_workspace_input(state);
            }
            ui::overlay::NewWorkspaceButton::Cancel => {
                update::close_overlay(state);
            }
        }
    }
    None
}
