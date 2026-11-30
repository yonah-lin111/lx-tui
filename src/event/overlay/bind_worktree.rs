//! `Bind worktree` 居中模态的点击路由与输入框命中。

use std::time::Instant;

use ratatui::layout::Rect;

use crate::app::actions::OverlayKey;
use crate::app::state::AppState;
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

use super::modal_dismissed;

pub(super) fn handle_bind_worktree_click(
    state: &mut AppState,
    entry_count: usize,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<(PaneId, Vec<u8>)> {
    let Some(shell) = ui::overlay::bind_worktree_shell(screen, entry_count) else {
        update::close_overlay(state);
        return None;
    };
    if modal_dismissed(state, &shell, column, row) {
        return None;
    }
    let Some(crate::app::overlay::Overlay::BindWorktree(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    if let Some(index) = ui::overlay::bind_worktree_row_at(&shell, dialog, column, row) {
        let double = update::bind_worktree_double_click(state, index, Instant::now());
        update::set_bind_worktree_selection(state, index);
        if double {
            return update::apply_overlay_key(state, OverlayKey::Enter);
        }
        return None;
    }
    match ui::overlay::bind_worktree_button_at(&shell, column, row) {
        Some(ui::overlay::BindWorktreeButton::Bind) => {
            update::apply_overlay_key(state, OverlayKey::Enter)
        }
        Some(ui::overlay::BindWorktreeButton::Cancel) => {
            update::close_overlay(state);
            None
        }
        None => None,
    }
}
