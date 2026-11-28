//! `Bind session` 居中模态的点击路由与输入框命中。

use std::time::Instant;

use ratatui::layout::Rect;

use crate::app::actions::OverlayKey;
use crate::app::state::AppState;
use crate::app::update;
use crate::tiling::PaneId;
use crate::ui;

use super::modal_dismissed;

pub(super) fn handle_bind_session_click(
    state: &mut AppState,
    session_count: usize,
    screen: Rect,
    column: u16,
    row: u16,
) -> Option<(PaneId, Vec<u8>)> {
    let Some(shell) = ui::overlay::bind_session_shell(screen, session_count) else {
        update::close_overlay(state);
        return None;
    };
    if modal_dismissed(state, &shell, column, row) {
        return None;
    }
    let Some(crate::app::overlay::Overlay::BindSession(dialog)) = state.overlay.as_ref() else {
        return None;
    };
    if let Some(index) = ui::overlay::bind_session_row_at(&shell, dialog, column, row) {
        let double = update::bind_session_double_click(state, index, Instant::now());
        update::set_bind_session_selection(state, index);
        if double {
            return update::apply_overlay_key(state, OverlayKey::Enter);
        }
        return None;
    }
    match ui::overlay::bind_session_button_at(&shell, column, row) {
        Some(ui::overlay::BindSessionButton::Bind) => {
            update::apply_overlay_key(state, OverlayKey::Enter)
        }
        Some(ui::overlay::BindSessionButton::Cancel) => {
            update::close_overlay(state);
            None
        }
        None => None,
    }
}
