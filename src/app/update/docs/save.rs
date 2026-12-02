//! Docs 编辑视图正文提交、立即保存与保存回执处理。

use crate::app::docs::{DocsEffect, DocsMode};
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::tiling::PaneId;

/// 当前是否正处于 Docs 文档编辑视图（树视图与无绑定态不触发自动保存）。
pub(crate) fn docs_item_editing(state: &AppState) -> bool {
    state.docs_panel.mode == DocsMode::Editor && state.docs_panel.editing.is_some()
}

/// 将当前正在编辑的文档正文写入内存树并登记同步保存效应；
/// 粘贴提案未确认前先回滚占位文本，确保临时占位绝不落库。
pub fn commit_editing_doc(state: &mut AppState) {
    state.docs.paste_cancel();
    state.docs.text_paste_cancel();
    let Some(id) = state.docs_panel.editing else {
        return;
    };
    let content = state.docs.text().to_string();
    let editor = state.docs.id();
    let revision = state.docs.revision();
    let pending = state.docs_panel.is_pending(id);
    let Some(item) = state.docs_panel.tree.item_mut(id) else {
        return;
    };
    if item.content == content && !pending {
        state.docs.confirm_saved(revision);
        return;
    }
    item.content.clone_from(&content);
    state.docs_panel.mark_pending(id);
    state.effects.push(Effect::Docs(DocsEffect::SaveContent {
        id,
        content,
        editor,
        revision,
    }));
}

/// 立即保存（工具栏保存点 `●`）：粘贴提案开放时忽略；不提前置已保存，等待落库回执确认。
pub fn save_docs_now(state: &mut AppState) {
    if !docs_item_editing(state) || state.docs.paste_proposal_open() {
        return;
    }
    commit_editing_doc(state);
}

/// `Ctrl/Cmd+S` 快捷键：遵循编辑器保存语义，编辑视图立即落库。
pub fn save_docs_shortcut(state: &mut AppState) {
    save_docs_now(state);
}

/// DB 保存成功回执：更新树中正文与时间戳、清除待确认标记，并在修订号匹配时确认保存点；
/// 若当前正编辑同一文档且已有更新修订，则不覆盖树中较新的本地正文也不清除待确认保护。
pub fn mark_doc_persisted(
    state: &mut AppState,
    id: i64,
    content: &str,
    updated_at: i64,
    editor: PaneId,
    revision: u64,
) -> bool {
    let editing_this = state.docs_panel.editing == Some(id);
    let confirmed = editing_this && state.docs.id() == editor && state.docs.confirm_saved(revision);
    let is_latest = !editing_this
        || confirmed
        || (state.docs.id() == editor && state.docs.revision() == revision);
    let mut found = false;
    if let Some(item) = state.docs_panel.tree.item_mut(id) {
        if is_latest {
            item.content = content.to_string();
            item.updated_at = updated_at;
        }
        found = true;
    }
    if is_latest {
        state.docs_panel.clear_pending(id);
    }
    found
}

/// DB 保存失败：重置 Docs 编辑器的自动保存观察计时，等待下一轮静置重试。
pub fn reset_docs_autosave(state: &mut AppState, editor: PaneId) -> bool {
    if state.docs.id() == editor {
        state.docs.reset_autosave_watch();
        return true;
    }
    false
}
