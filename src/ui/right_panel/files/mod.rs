//! 右侧容器 `Files` 磁盘浏览器面板渲染入口。

mod favorites;
pub mod geometry;
mod list;
mod preview;

#[cfg(test)]
mod tests;

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::files::FilesViewMode;
use crate::app::state::AppState;

pub use geometry::{
    FilesHit, favorites_contains, favorites_visible_rows, hit_at, list_visible_rows,
    preview_visible_rows,
};

/// 渲染 `Files` 面板体；列表模式且聚焦时返回顶部搜索框的硬件光标位置。
pub fn render(frame: &mut Frame<'_>, panel_rect: Rect, state: &AppState) -> Option<(u16, u16)> {
    let focused = state.files_focused();
    match state.files_panel.view_mode {
        FilesViewMode::List => {
            list::render(panel_rect, frame.buffer_mut(), &state.files_panel, focused)
        }
        FilesViewMode::Preview => {
            if let Some(prev) = state.files_panel.preview.as_ref() {
                preview::render(panel_rect, frame.buffer_mut(), prev, focused);
            }
            None
        }
    }
}
