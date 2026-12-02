//! Docs 条目打开与编辑生命周期。

use crate::app::docs::DocsMode;
use crate::app::state::AppState;

use super::save::commit_editing_doc;
use super::tree_view::select_docs_item;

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
