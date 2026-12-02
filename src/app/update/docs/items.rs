//! Docs 文件夹与文档条目的创建、打开、重命名、复制与删除。

use crate::app::docs::{DocsEffect, DocsMode};
use crate::app::effects::Effect;
use crate::app::overlay::{NewNode, NewNodeKind, Overlay, RenameTarget, TextInput};
use crate::app::state::AppState;

use super::save::commit_editing_doc;
use super::tree_view::{clamp_docs_tree_scroll, select_docs_item};

/// 进入指定文档的编辑视图；若此前正在编辑另一篇文档先提交保存。
/// 若历史暂存与当前正文一致则无损恢复撤销/重做栈与光标。
pub fn edit_docs_item(state: &mut AppState, item_id: i64) -> bool {
    if let Some(prev) = state.docs_panel.editing
        && prev != item_id
    {
        commit_editing_doc(state);
    }
    let Some(item) = state.docs_panel.tree.item(item_id).cloned() else {
        return false;
    };
    select_docs_item(state, item_id);
    if let Some(stash) = state.docs_panel.take_editor_stash()
        && stash.doc_id == item_id
        && stash.history.text() == item.content
    {
        state.docs.restore_history(stash.history);
    } else {
        state.docs.set_text(&item.content);
        state.docs.mark_saved();
    }
    state.docs_panel.editing = Some(item_id);
    state.docs_panel.mode = DocsMode::Editor;
    state.prompt_resize_pending = true;
    state.docs_hover = None;
    state.docs_drag = None;
    state.docs_row_click = None;
    if state
        .selection
        .as_ref()
        .is_some_and(|sel| sel.pane() == state.docs.id())
    {
        state.selection = None;
    }
    true
}

/// 打开新建 Docs 文档命名浮层；`open` 控制创建后是否直接切入编辑视图。
pub fn open_new_doc(state: &mut AppState, folder_id: Option<i64>, open: bool) {
    state.overlay = Some(Overlay::NewNode(NewNode {
        kind: NewNodeKind::DocsItem { folder_id, open },
        name: TextInput::new(""),
        resume: None,
    }));
}

/// 打开新建 Docs 文件夹命名浮层（限制 2 层嵌套）。
pub fn open_new_doc_folder(state: &mut AppState, parent_id: Option<i64>) {
    if let Some(id) = parent_id
        && !state.docs_panel.tree.can_create_subfolder(id)
    {
        return;
    }
    state.overlay = Some(Overlay::NewNode(NewNode {
        kind: NewNodeKind::DocsFolder { parent_id },
        name: TextInput::new(""),
        resume: None,
    }));
}

/// 提交 `NewNodeKind::DocsFolder` / `DocsItem`：先清空搜索确保新建项可见，再入队写库效应。
pub fn commit_new_doc_node(state: &mut AppState, kind: NewNodeKind, name: String) {
    match kind {
        NewNodeKind::DocsFolder { parent_id } => {
            state.docs_panel.search.clear();
            state
                .effects
                .push(Effect::Docs(DocsEffect::CreateFolder { parent_id, name }));
        }
        NewNodeKind::DocsItem { folder_id, open } => {
            state.docs_panel.search.clear();
            state.effects.push(Effect::Docs(DocsEffect::CreateDoc {
                folder_id,
                name,
                open,
            }));
        }
        _ => {}
    }
}

/// 提交 `RenameTarget::DocsFolder` / `DocsItem` 重命名。
pub fn commit_docs_rename(state: &mut AppState, target: RenameTarget, name: String) {
    match target {
        RenameTarget::DocsFolder { folder_id } => {
            if let Some(folder) = state.docs_panel.tree.folder_mut(folder_id) {
                folder.name = name.clone();
            }
            state.effects.push(Effect::Docs(DocsEffect::RenameFolder {
                id: folder_id,
                name,
            }));
        }
        RenameTarget::DocsItem { item_id } => {
            if let Some(item) = state.docs_panel.tree.item_mut(item_id) {
                item.name = name.clone();
            }
            state
                .effects
                .push(Effect::Docs(DocsEffect::RenameDoc { id: item_id, name }));
        }
        _ => {}
    }
}

/// 复制 Docs 文档全文到系统剪贴板（若正编辑该文档取实时缓冲正文）。
pub fn copy_docs_content(state: &mut AppState, item_id: i64) {
    let content = if state.docs_panel.editing == Some(item_id) {
        state.docs.text().to_string()
    } else if let Some(item) = state.docs_panel.tree.item(item_id) {
        item.content.clone()
    } else {
        return;
    };
    let anchor = Some(state.docs.id());
    state.effects.push(Effect::CopyToClipboard {
        text: content,
        anchor,
    });
}

/// 删除 Docs 文档：如正处于该文档编辑态先退回树视图并清理缓冲。
pub fn delete_docs_item(state: &mut AppState, item_id: i64) {
    state.docs_panel.clear_pending(item_id);
    if state.docs_panel.editing == Some(item_id) {
        state.docs_panel.editing = None;
        state.docs_panel.mode = DocsMode::Tree;
        state.docs_panel.clear_editor_stash();
        state.docs.set_text("");
        state.docs.mark_saved();
        state.prompt_resize_pending = true;
    }
    state
        .effects
        .push(Effect::Docs(DocsEffect::DeleteDoc { id: item_id }));
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
}

/// 删除 Docs 文件夹：如当前编辑文档在其子树内先退回树视图并清理缓冲。
pub fn delete_docs_folder(state: &mut AppState, folder_id: i64) {
    let editing_removed = state
        .docs_panel
        .editing
        .and_then(|id| state.docs_panel.tree.item(id))
        .is_some_and(|item| removed_with_folder(state, folder_id, item.folder_id));
    if editing_removed {
        state.docs_panel.editing = None;
        state.docs_panel.mode = DocsMode::Tree;
        state.docs_panel.clear_editor_stash();
        state.docs.set_text("");
        state.docs.mark_saved();
        state.prompt_resize_pending = true;
    }
    state
        .effects
        .push(Effect::Docs(DocsEffect::DeleteFolder { id: folder_id }));
    state.docs_panel.clamp_selection();
    clamp_docs_tree_scroll(state);
}

fn removed_with_folder(state: &AppState, folder_id: i64, item_folder: Option<i64>) -> bool {
    let mut current = item_folder;
    while let Some(id) = current {
        if id == folder_id {
            return true;
        }
        current = state
            .docs_panel
            .tree
            .folder(id)
            .and_then(|folder| folder.parent_id);
    }
    false
}
