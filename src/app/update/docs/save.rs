//! Docs 编辑视图正文提交、自动保存与保存回执处理。

use crate::app::docs::DocsEffect;
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::tiling::PaneId;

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

/// DB 保存成功回执：更新树中正文与时间戳、清除待确认标记，并在修订号匹配时确认保存点。
pub fn mark_doc_persisted(
    state: &mut AppState,
    id: i64,
    content: &str,
    updated_at: i64,
    editor: PaneId,
    revision: u64,
) -> bool {
    let mut found = false;
    if let Some(item) = state.docs_panel.tree.item_mut(id) {
        item.content = content.to_string();
        item.updated_at = updated_at;
        found = true;
    }
    state.docs_panel.clear_pending(id);
    if state.docs.id() == editor && state.docs_panel.editing == Some(id) {
        state.docs.confirm_saved(revision);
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
