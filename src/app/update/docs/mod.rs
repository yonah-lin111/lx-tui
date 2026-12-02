//! Docs 全局面板纯状态更新逻辑。

mod drag;
mod editor;
mod items;
mod menu;
mod save;
mod tree_view;

pub use drag::*;
pub use editor::*;
pub use items::*;
pub use menu::*;
pub use save::*;
pub use tree_view::*;

use crate::app::docs::{DocsFolder, DocsItem, DocsMode, DocsRowKind};
use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::db::{DocFolderRecord, DocRecord};

/// 把 Docs 的 `@` 提及扫描根同步到当前激活工作区（优先焦点终端实时 cwd，回退工作区 cwd）。
pub fn sync_docs_mention_root(state: &mut AppState) {
    let root = state.docs_mention_root();
    state.docs.set_mention_root(root);
    let _ = state.docs.set_worktree_repo(None);
}

/// 点击 Docs 面板：把键盘焦点交给 `FocusedContainer::Docs` 并切到 `RightTab::Docs`。
pub fn focus_docs(state: &mut AppState) -> bool {
    sync_docs_mention_root(state);
    if state.right_tab != RightTab::Docs {
        super::right_panel::select_right_tab(state, RightTab::Docs)
    } else {
        state.todo_drag = None;
        state.set_focus(FocusedContainer::Docs)
    }
}

/// Docs 当前是否处于树视图。
pub fn docs_tree_mode(state: &AppState) -> bool {
    state.docs_panel.mode == DocsMode::Tree
}

/// 树视图工具栏 `[/]` 按钮当前是否可返回编辑视图（选中了文档条目或有有效返回绑定）。
pub fn can_return_to_docs_editor(state: &AppState) -> bool {
    if state.docs_panel.mode != DocsMode::Tree {
        return true;
    }
    let selected_item = state
        .docs_panel
        .rows()
        .get(state.docs_panel.selected)
        .is_some_and(|row| row.kind == DocsRowKind::Item);
    selected_item || state.docs_panel.tree_restore_target().is_some()
}

/// 切换到 Docs 树视图：提交脏正文、暂存撤销历史、清理编辑态浮层并选中原编辑文档。
pub fn show_docs_tree(state: &mut AppState) {
    state.docs_drag = None;
    state.docs_search_drag = false;
    state.docs_hover = None;
    commit_editing_doc(state);
    if let Some(doc_id) = state.docs_panel.editing {
        let history = state.docs.history();
        state.docs_panel.stash_editor(doc_id, history);
    }
    state.docs_panel.enter_tree_view();
    state.docs_panel.mode = DocsMode::Tree;
    state.docs_panel.editing = None;
    state.docs.clear_panel();
    clear_docs_selection(state);
    state.prompt_resize_pending = true;
    if let Some(target) = state.docs_panel.tree_restore_target() {
        select_docs_item(state, target);
    }
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
}

/// 切换 Docs 树视图与编辑视图（工具栏模式按钮 / `Ctrl/Cmd+L`）。
pub fn toggle_docs_panel_mode(state: &mut AppState) -> bool {
    state.docs_drag = None;
    state.docs_search_drag = false;
    state.docs_hover = None;
    if docs_tree_mode(state) {
        restore_or_edit_selected_doc(state)
    } else {
        show_docs_tree(state);
        true
    }
}

/// 从树视图返回编辑视图：未改过选中时优先恢复原文档（无原文档时回退当前选中文档），
/// 改过选中时打开选中文档（非文档回退原文档），判定口径与 `can_return_to_docs_editor` 一致。
pub fn restore_or_edit_selected_doc(state: &mut AppState) -> bool {
    let selected_doc_id = || {
        state
            .docs_panel
            .rows()
            .get(state.docs_panel.selected)
            .copied()
            .and_then(|row| state.docs_panel.tree.item_of_row(row))
            .map(|item| item.id)
    };
    let target = if !state.docs_panel.tree_selection_touched() {
        state
            .docs_panel
            .tree_restore_target()
            .or_else(selected_doc_id)
    } else {
        selected_doc_id().or_else(|| state.docs_panel.tree_restore_target())
    };
    let Some(doc_id) = target else {
        return false;
    };
    edit_docs_item(state, doc_id)
}

/// 清除归属 Docs 编辑器的文本选区。
pub(super) fn clear_docs_selection(state: &mut AppState) {
    if state
        .selection
        .as_ref()
        .is_some_and(|sel| sel.pane() == state.docs.id())
    {
        state.selection = None;
    }
}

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
    if state
        .docs_panel
        .editor_stash()
        .is_some_and(|stash| !valid_ids.contains(&stash.doc_id))
    {
        state.docs_panel.clear_editor_stash();
    }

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
            clear_docs_selection(state);
            state.prompt_resize_pending = true;
        }
    }
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
    true
}

#[cfg(test)]
mod tests;
