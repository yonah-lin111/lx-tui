//! Docs 全局面板纯状态更新逻辑。

pub mod items;
pub mod save;
pub mod tree_view;

pub use items::*;
pub use save::*;
pub use tree_view::*;

use crate::app::docs::{DocsFolder, DocsItem, DocsMode};
use crate::app::state::AppState;
use crate::db::{DocFolderRecord, DocRecord};

/// 用数据库真值替换 Docs 树；保留仍在途待保存文档的本地脏正文，
/// 若当前正在编辑的文档已被删除则自动退回树视图。
pub fn apply_docs_tree(
    state: &mut AppState,
    folders: Vec<DocFolderRecord>,
    items: Vec<DocRecord>,
) -> bool {
    let folders: Vec<DocsFolder> = folders.into_iter().map(DocsFolder::from).collect();
    let mut items: Vec<DocsItem> = items.into_iter().map(DocsItem::from).collect();
    {
        let panel = &state.docs_panel;
        for item in &mut items {
            if !panel.is_pending(item.id) {
                continue;
            }
            if let Some(local) = panel.tree.item(item.id) {
                item.content.clone_from(&local.content);
            }
        }
    }
    state.docs_panel.tree.replace(folders, items);
    state.docs_panel.loaded = true;
    let valid_ids: Vec<i64> = state
        .docs_panel
        .tree
        .items()
        .iter()
        .map(|item| item.id)
        .collect();
    state.docs_panel.retain_pending(&valid_ids);

    if let Some(editing_id) = state.docs_panel.editing {
        if let Some(doc) = state.docs_panel.tree.item(editing_id).cloned() {
            if state.docs.is_saved() && state.docs.text() != doc.content {
                state.docs.replace_text_preserving_view(&doc.content);
                state.docs.mark_saved();
            }
        } else {
            state.docs_panel.editing = None;
            state.docs_panel.mode = DocsMode::Tree;
            state.docs_panel.clear_editor_stash();
            state.docs.set_text("");
            state.docs.mark_saved();
        }
    }
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
    true
}
