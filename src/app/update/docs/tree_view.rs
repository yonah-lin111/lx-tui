//! Docs 树视图导航、选中与视口滚动辅助。

use crate::app::docs::DocsRowKind;
use crate::app::state::AppState;

/// Docs 树内容区可见行数（扣除搜索框与分割线行）。
pub fn docs_tree_visible_rows(state: &AppState) -> usize {
    usize::from(
        state
            .docs
            .size()
            .1
            .saturating_sub(crate::app::prompt::geometry::PROMPT_TREE_HEADER_HEIGHT)
            .max(1),
    )
}

/// 将 Docs 树视图滚动偏移钳制到当前可见行数范围内。
pub fn clamp_docs_tree_scroll(state: &mut AppState) {
    let visible = docs_tree_visible_rows(state);
    let max = state.docs_panel.rows().len().saturating_sub(visible);
    if state.docs_panel.scroll > max {
        state.docs_panel.scroll = max;
    }
}

/// 在 Docs 树中按 id 选中文件夹（新建后由持久化服务调用）。
pub fn select_docs_folder(state: &mut AppState, folder_id: i64) -> bool {
    let rows = state.docs_panel.rows();
    let position = rows.iter().position(|row| {
        row.kind == DocsRowKind::Folder
            && state
                .docs_panel
                .tree
                .folder_of_row(*row)
                .is_some_and(|folder| folder.id == folder_id)
    });
    let Some(position) = position else {
        return false;
    };
    state.docs_panel.selected = position;
    true
}

/// 在 Docs 树中按 id 选中文档条目（新建或打开前调用）。
pub fn select_docs_item(state: &mut AppState, item_id: i64) -> bool {
    let rows = state.docs_panel.rows();
    let position = rows.iter().position(|row| {
        row.kind == DocsRowKind::Item
            && state
                .docs_panel
                .tree
                .item_of_row(*row)
                .is_some_and(|item| item.id == item_id)
    });
    let Some(position) = position else {
        return false;
    };
    state.docs_panel.selected = position;
    true
}
