//! 全局 Docs 持久化执行器：树惰性加载、CRUD、拖拽移动与正文保存回执。

use std::time::Instant;

use crate::app::docs::DocsEffect;
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::ui::text;

use super::Persistence;

fn docs_move_reject_message(error: &crate::db::DbError) -> &'static str {
    match error {
        crate::db::DbError::DepthExceeded => text::TOAST_DOCS_MOVE_DEPTH,
        crate::db::DbError::FolderHasChildren => text::TOAST_DOCS_MOVE_NESTED,
        _ => text::TOAST_PROMPT_MOVE_FAILED,
    }
}

/// 是否属于 Docs 持久化效应。
pub(super) fn handles(effect: &Effect) -> bool {
    matches!(effect, Effect::Docs(_))
}

impl Persistence {
    /// Docs 树尚未载入时惰性加载全局列表（不按工作区分区）。
    pub(super) fn ensure_docs_loaded(&self, state: &mut AppState) -> bool {
        if state.docs_panel.loaded {
            return false;
        }
        self.reload_docs_tree(state)
    }

    /// 从 DB 重新读取全局 Docs 文件夹与文档列表；失败时仍标记 `loaded` 避免每帧重试。
    pub(super) fn reload_docs_tree(&self, state: &mut AppState) -> bool {
        let Some(db) = &self.db else {
            return update::apply_docs_tree(state, Vec::new(), Vec::new());
        };
        let folders = match db.list_doc_folders() {
            Ok(folders) => folders,
            Err(error) => {
                tracing::warn!(%error, "loading docs folders failed");
                state.docs_panel.loaded = true;
                return false;
            }
        };
        let items = match db.list_docs() {
            Ok(items) => items,
            Err(error) => {
                tracing::warn!(%error, "loading docs items failed");
                state.docs_panel.loaded = true;
                return false;
            }
        };
        update::apply_docs_tree(state, folders, items)
    }

    /// 执行单条 `Effect::Docs(DocsEffect)`；返回状态是否变化。
    pub(super) fn execute_docs_effect(&mut self, state: &mut AppState, effect: Effect) -> bool {
        let Effect::Docs(docs_effect) = effect else {
            tracing::warn!("non-docs effect reached docs handler");
            return false;
        };
        match docs_effect {
            DocsEffect::CreateFolder { parent_id, name } => {
                let Some(id) = self.with_db(|db| db.create_doc_folder(parent_id, &name)) else {
                    return false;
                };
                state.run_stats.doc_folders_created += 1;
                let changed = self.reload_docs_tree(state);
                let selected = update::select_docs_folder(state, id);
                changed || selected
            }
            DocsEffect::RenameFolder { id, name } => {
                self.with_db(|db| db.rename_doc_folder(id, &name));
                self.reload_docs_tree(state)
            }
            DocsEffect::DeleteFolder { id } => {
                self.with_db(|db| db.delete_doc_folder(id));
                self.reload_docs_tree(state)
            }
            DocsEffect::MoveFolder { id, parent_id } => {
                let result = self.db_result(|db| db.move_doc_folder(id, parent_id));
                let changed = self.reload_docs_tree(state);
                if let Err(ref error) = result {
                    let anchor = Some(state.docs.id());
                    update::show_toast_at(
                        state,
                        anchor,
                        Toast::new(
                            ToastKind::Danger,
                            docs_move_reject_message(error),
                            anchor,
                            Instant::now(),
                        ),
                    );
                }
                changed || result.is_err()
            }
            DocsEffect::CreateDoc {
                folder_id,
                name,
                open,
            } => {
                let Some(id) = self.with_db(|db| db.create_doc(folder_id, &name, "")) else {
                    return false;
                };
                state.run_stats.docs_created += 1;
                let changed = self.reload_docs_tree(state);
                let opened = if open {
                    update::edit_docs_item(state, id)
                } else {
                    update::select_docs_item(state, id)
                };
                changed || opened
            }
            DocsEffect::RenameDoc { id, name } => {
                self.with_db(|db| db.rename_doc(id, &name));
                self.reload_docs_tree(state)
            }
            DocsEffect::DeleteDoc { id } => {
                self.with_db(|db| db.delete_doc(id));
                self.reload_docs_tree(state)
            }
            DocsEffect::MoveDoc { id, folder_id } => {
                let result = self.db_result(|db| db.move_doc(id, folder_id));
                let changed = self.reload_docs_tree(state);
                if let Err(ref error) = result {
                    let anchor = Some(state.docs.id());
                    update::show_toast_at(
                        state,
                        anchor,
                        Toast::new(
                            ToastKind::Danger,
                            docs_move_reject_message(error),
                            anchor,
                            Instant::now(),
                        ),
                    );
                }
                changed || result.is_err()
            }
            DocsEffect::SaveContent {
                id,
                content,
                editor,
                revision,
            } => {
                let saved = self.with_db(|db| db.update_doc_content(id, &content));
                if let Some(updated_at) = saved {
                    update::mark_doc_persisted(state, id, &content, updated_at, editor, revision);
                    true
                } else {
                    update::reset_docs_autosave(state, editor);
                    let anchor = Some(state.docs.id());
                    update::show_toast_at(
                        state,
                        anchor,
                        Toast::new(
                            ToastKind::Danger,
                            text::TOAST_DOCS_SAVE_FAILED,
                            anchor,
                            Instant::now(),
                        ),
                    );
                    true
                }
            }
        }
    }
}
