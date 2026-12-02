//! Docs 面板几何导出与鼠标命中辅助（对齐 `prompt/frame.rs`）。

use ratatui::layout::Rect;

use crate::app::docs::DocsMode;
use crate::app::state::{AppState, RightTab};
use crate::ui::{layout, widgets};

use super::geometry::{
    DocsToolbarButton, docs_scrollbar_gutter, docs_search_rect, docs_text_rect,
    docs_title_row_rect, docs_toolbar_button_rect_with_options,
};

/// Docs 主区域矩形（树视图或编辑正文区，不含右缘滚动条槽）。
pub fn docs_main_rect(panel: Rect, _state: &AppState) -> Rect {
    docs_text_rect(panel)
}

/// 坐标是否落在 Docs 标题行/分割线控件区。
pub fn docs_title_at(panel: Rect, column: u16, row: u16) -> bool {
    docs_title_row_rect(panel).is_some_and(|rect| rect.contains((column, row).into()))
}

/// 命中 Docs 工具栏按钮。
pub fn docs_toolbar_button_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<DocsToolbarButton> {
    if state.prompt_collapsed || state.right_tab != RightTab::Docs {
        return None;
    }
    let mode = state.docs_panel.mode;
    let candidates = match mode {
        DocsMode::Tree => [DocsToolbarButton::Mode, DocsToolbarButton::New].as_slice(),
        DocsMode::Editor => [
            DocsToolbarButton::Mode,
            DocsToolbarButton::Undo,
            DocsToolbarButton::Redo,
            DocsToolbarButton::Folders,
            DocsToolbarButton::Save,
        ]
        .as_slice(),
    };
    let show_ref_dir = !state.active_workspace().is_remote();
    candidates.iter().copied().find(|&button| {
        docs_toolbar_button_rect_with_options(panel, button, mode, show_ref_dir)
            .is_some_and(|rect| rect.contains((column, row).into()))
    })
}

/// Docs 树搜索框矩形（仅树视图有效）。
pub fn docs_tree_search_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed
        || state.right_tab != RightTab::Docs
        || state.docs_panel.mode != DocsMode::Tree
    {
        return None;
    }
    docs_search_rect(panel)
}

/// Docs 滚动条几何：树视图或编辑正文溢出时非空。
pub fn docs_scrollbar(
    view: &layout::ViewLayout,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    if state.right_tab != RightTab::Docs {
        return None;
    }
    docs_scrollbar_for(view.right_panel, state)
}

pub(crate) fn docs_scrollbar_for(
    panel: Rect,
    state: &AppState,
) -> Option<widgets::scrollbar::ScrollbarLayout> {
    let mode = state.docs_panel.mode;
    let gutter = docs_scrollbar_gutter(panel, mode)?;
    if gutter.height == 0 {
        return None;
    }
    let (total, offset) = match mode {
        DocsMode::Tree => (state.docs_panel.rows().len(), state.docs_panel.scroll),
        DocsMode::Editor => (
            state.docs.visual_rows().len() + state.docs.bottom_padding(),
            state.docs.scroll(),
        ),
    };
    widgets::scrollbar::layout(gutter, total, usize::from(gutter.height), offset)
}

/// 坐标是否落在 Docs 编辑区的命令浮层内（用于拦截鼠标点击/滚轮）。
pub fn docs_command_panel_contains(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
    if state.prompt_collapsed
        || state.right_tab != RightTab::Docs
        || state.docs_panel.mode != DocsMode::Editor
    {
        return false;
    }
    let text_area = docs_text_rect(panel);
    crate::ui::right_panel::prompt::command_panel_contains(&state.docs, text_area, column, row)
}
