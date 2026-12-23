//! 工作区历史、信任门、提示词树惰性重载、引用文件夹与全局 Todo 的持久化辅助方法及效应执行。
//!
//! 从 `service.rs` 按职责拆出：保持单文件水位在规范上限内，这里只做 DB 读写与状态层回投。

use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::{AppState, is_remote_workspace_key};
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::db::{DbError, Result};
use crate::ui::text;

use super::{Database, Persistence};

impl Persistence {
    /// 执行工作区、信任、引用文件夹、提示词历史与 Todo 持久化效应；返回状态是否有变化。
    pub(super) fn execute_workspace_effect(
        &mut self,
        state: &mut AppState,
        effect: Effect,
    ) -> bool {
        match effect {
            Effect::CheckTrust {
                path,
                root,
                trigger,
            } => {
                let path = canonical_path(&path);
                // 路径自身已信任（含历史 worktree 路径）直接续作。
                if self.is_trusted(&path) {
                    update::resume_trust(state, trigger);
                    return true;
                }
                match root {
                    // 仓库根已知：已信任则续作，否则信任浮层以仓库根为目标。
                    Some(root) => {
                        let root = canonical_path(&root);
                        if self.is_trusted(&root) {
                            update::resume_trust(state, trigger);
                        } else {
                            update::open_trust_dialog(state, root, trigger);
                        }
                    }
                    // 仓库归属未知：交给事件层后台解析后回投重新检查。
                    None => update::request_trust_root(state, path, trigger),
                }
                true
            }
            Effect::GrantTrust { path, name } => {
                self.with_db(|db| db.trust_workspace(&path, &name));
                false
            }
            Effect::AddReferencedFolder {
                workspace,
                path,
                anchor,
            } => {
                let key = prompt_key_for(state, &workspace);
                let added = self.with_db(|db| db.add_referenced_folder(&key, &path));
                if added.is_none() {
                    // 写失败：不制造“已保存”假象，在输入弹窗上显示错误并保留输入重试（弹窗未关，show_toast_at 走全局）。
                    let source = Some(if state.right_tab == crate::app::state::RightTab::Docs {
                        state.docs.id()
                    } else {
                        state.prompt.id()
                    });
                    update::show_toast_at(
                        state,
                        source,
                        Toast::new(
                            ToastKind::Danger,
                            text::TOAST_REFERENCED_SAVE_FAILED,
                            source,
                            Instant::now(),
                        ),
                    );
                    update::apply_referenced_add_failure(state);
                    return true;
                }
                let mut changed = self.reload_referenced(state, &key);
                changed |= update::finish_referenced_add(state, anchor);
                changed
            }
            Effect::DeleteReferencedFolder { workspace, id } => {
                let key = prompt_key_for(state, &workspace);
                let deleted = self.with_db(|db| db.delete_referenced_folder(&key, id));
                if deleted.is_none() {
                    // 删除确认弹窗点击后已立即关闭，Toast 回到打开弹窗的右侧面板容器显示。
                    let source = Some(if state.right_tab == crate::app::state::RightTab::Docs {
                        state.docs.id()
                    } else {
                        state.prompt.id()
                    });
                    update::show_toast_at(
                        state,
                        source,
                        Toast::new(
                            ToastKind::Danger,
                            text::TOAST_REFERENCED_DELETE_FAILED,
                            source,
                            Instant::now(),
                        ),
                    );
                    return true;
                }
                let mut changed = update::invalidate_referenced_search(state, id);
                changed |= self.reload_referenced(state, &key);
                changed
            }
            // 持久化一条已发送/保留的 prompt 到全局历史；失败只记日志，不影响聊天。
            Effect::RecordPromptHistory { entry } => {
                if let Some(db) = self.db.as_ref() {
                    let spans_json =
                        serde_json::to_string(&entry.spans).unwrap_or_else(|_| "[]".to_string());
                    if let Err(error) = db.record_prompt_history(
                        &entry.text,
                        &spans_json,
                        crate::app::state::PROMPT_HISTORY_LIMIT,
                    ) {
                        tracing::warn!(%error, "recording prompt history failed");
                    }
                }
                false
            }
            // todo 写路径：单事务完成，失败只 toast（内存列表已更新，是真源）。
            Effect::SaveTodo { record } => self.todo_write(state, |db| db.save_todo(&record)),
            Effect::DeleteTodo { id } => {
                self.todo_write(state, |db| db.delete_todo(&id).map(|_| ()))
            }
            Effect::RestoreTodos { records } => {
                self.todo_write(state, |db| db.restore_todos(&records))
            }
            Effect::ReorderTodos {
                workspace_key,
                entry_date,
                ordered_ids,
            } => self.todo_write(state, |db| {
                db.reorder_todos(&workspace_key, &entry_date, &ordered_ids)
            }),
            Effect::RolloverTodos {
                workspace_key,
                ids,
                target_date,
            } => self.todo_write(state, |db| {
                db.rollover_todos_to_date(&workspace_key, &ids, &target_date)
                    .map(|_| ())
            }),
            Effect::SyncDateTodos {
                workspace_key,
                entry_date,
                records,
            } => self.todo_write(state, |db| {
                db.sync_date_todos(&workspace_key, &entry_date, &records)
            }),
            Effect::MoveTodosToScope {
                ids,
                target_workspace_key,
                detach_group,
            } => self.todo_write(state, |db| {
                db.move_todos_to_scope(&ids, &target_workspace_key, detach_group)
            }),
            Effect::ClearScopeCompleted { workspace_key } => self.todo_write(state, |db| {
                db.clear_scope_completed(&workspace_key).map(|_| ())
            }),
            Effect::ClearScopeAll { workspace_key } => {
                self.todo_write(state, |db| db.clear_scope_all(&workspace_key).map(|_| ()))
            }
            Effect::UnbindAllPromptTodoPages { targets } => {
                let Some(db) = self.db.as_ref() else {
                    return false;
                };
                match db.unbind_all_prompt_pages_for_todo(&targets) {
                    Ok(cleared) => {
                        let mut changed = cleared > 0;
                        let tree_cleared = state.clear_saved_prompt_bindings_for_targets(&targets);
                        let snapshot_before = state.todo.saved_prompt_bindings().len();
                        state
                            .todo
                            .remove_saved_prompt_bindings_for_targets(&targets);
                        if state.todo.saved_prompt_bindings().len() != snapshot_before {
                            changed = true;
                        }
                        if !tree_cleared.is_empty() {
                            state.todo.remove_saved_prompt_pages(&tree_cleared);
                            update::sync_prompt_todo_bound_flag(state);
                            state.prompt_resize_pending = true;
                            changed = true;
                        }
                        changed
                    }
                    Err(error) => {
                        tracing::warn!(%error, "todo write failed");
                        update::fail_todo_write(state);
                        true
                    }
                }
            }
            Effect::MoveAllScopeTodosToGlobal {
                source_workspace_key,
            } => self.todo_write(state, |db| {
                db.move_all_scope_todos_to_global(&source_workspace_key)
                    .map(|_| ())
            }),
            Effect::RecordWorkspace { path, name } => {
                self.with_db(|db| db.record_workspace_open(&path, &name));
                self.with_db(|db| db.unhide_workspace(&path));
                // 任何显式登记入口（历史列表、worktree 对话框、同步 cwd）都应解除临时隐藏，
                // 否则删除后重新打开同一 worktree 会被 apply_workspace_history 永久过滤。
                state
                    .workspace_history
                    .hidden_worktrees
                    .retain(|hidden| hidden != &path);
                self.reload_workspace_history(state)
            }
            Effect::RenameWorkspace { path, name } => {
                let written = self.with_db(|db| db.rename_workspace(&path, &name));
                if written.is_none() {
                    self.workspace_write_failed(state);
                }
                self.reload_workspace_history(state)
            }
            Effect::LoadWorkspaceDeletePreview { paths } => {
                if let Some(preview) = self.with_db(|db| db.workspace_delete_preview(&paths))
                    && let Some(crate::app::overlay::Overlay::ConfirmClose(confirm)) =
                        state.overlay.as_mut()
                {
                    confirm.preview = Some(preview);
                    return true;
                }
                false
            }
            Effect::DeleteWorkspaceHistory { path } => {
                // 最后一个打开的工作区无法关闭：删除历史后保留一条已信任行，避免以未信任默认名复活。
                let open_name = state
                    .workspaces
                    .iter()
                    .find(|workspace| {
                        workspace.persistence_key() == Some(path.as_path())
                            || workspace
                                .git
                                .as_ref()
                                .is_some_and(|git| git.checkout_path == path)
                    })
                    .map(|workspace| workspace.name.clone());
                // 分页接口有 200 条上限；循环取全量，确保第 201 条及更早的运行中会话也被中断。
                let mut offset = 0;
                while let Some(page) = self.with_db(|db| {
                    db.list_chat_sessions(&path, offset, crate::db::chat::SESSION_PAGE_SIZE)
                }) {
                    let page_len = page.len();
                    let panes = state.all_pane_ids();
                    for summary in page {
                        state.effects.push(Effect::CancelSubagents {
                            session_id: summary.external_id.clone(),
                            agent_id: None,
                        });
                        state.effects.push(Effect::CancelExternalAgents {
                            pane: None,
                            session_id: summary.external_id.clone(),
                            agent_id: None,
                        });
                        for &pane in &panes {
                            update::on_session_deleted(state, pane, &summary.external_id);
                            update::on_session_removed(state, pane, &summary.external_id);
                        }
                    }
                    if page_len < crate::db::chat::SESSION_PAGE_SIZE {
                        break;
                    }
                    offset += page_len;
                }
                let is_remote = is_remote_workspace_key(&path);
                // linked worktree（`.git` 为文件或已记入 hidden_worktrees）持久化隐藏，避免被主仓库重新扫描复活。
                if !is_remote
                    && (path.join(".git").is_file()
                        || state.workspace_history.hidden_worktrees.contains(&path))
                {
                    self.with_db(|db| db.hide_workspace(&path));
                }
                let deleted = self.with_db(|db| db.delete_workspace(&path));
                let mut changed = false;
                if deleted.is_none() {
                    self.workspace_write_failed(state);
                } else {
                    self.cached_layouts
                        .remove(&super::layout::canonical_path(&path));
                    self.cached_active_workspaces = None;
                }
                if let Some(name) = open_name {
                    self.with_db(|db| db.trust_workspace(&path, &name));
                    self.with_db(|db| db.hide_workspace(&path));
                }
                if deleted.is_some() {
                    let target = canonical_path(&path);
                    let mut reload_keys: Vec<PathBuf> = Vec::new();
                    for ws in &state.workspaces {
                        if let Some(key) = ws.repo_key()
                            && (key == path.as_path() || canonical_path(key) == target)
                            && !reload_keys.iter().any(|existing| existing == key)
                        {
                            reload_keys.push(key.to_path_buf());
                        }
                    }
                    for key in reload_keys {
                        changed |= self.reload_tree(state, &key);
                    }
                    changed |= self.load_todos(state);
                }
                changed |= self.reload_workspace_history(state);
                changed
            }
            Effect::SaveWorkspaceOrder { entries } => {
                let changed = self
                    .with_db(|db| db.save_workspace_order(&entries))
                    .is_some();
                let reloaded = self.reload_workspace_history(state);
                changed || reloaded
            }
            Effect::LoadWorkspaceHistory => self.reload_workspace_history(state),
            other => {
                tracing::warn!(?other, "non-workspace effect reached workspace handler");
                false
            }
        }
    }

    /// 执行一次 todo 写操作：失败时记录日志并提示用户（内存列表不回滚）；
    /// 与 [`Self::with_db`] 的区别只有失败反馈：todo 写入是用户可见动作，不能静默失败。
    /// 写失败写入错误 Toast 时返回 `true`，其余返回 `false`。
    pub(super) fn todo_write(
        &self,
        state: &mut AppState,
        operation: impl FnOnce(&Database) -> Result<()>,
    ) -> bool {
        let Some(db) = self.db.as_ref() else {
            return false;
        };
        if let Err(error) = operation(db) {
            tracing::warn!(%error, "todo write failed");
            update::fail_todo_write(state);
            return true;
        }
        false
    }

    /// 工作区写失败提示；无数据库（只读降级）时不打扰用户。
    pub(super) fn workspace_write_failed(&self, state: &mut AppState) {
        if self.db.is_none() {
            return;
        }
        let toast = Toast::new(
            ToastKind::Danger,
            text::TOAST_WORKSPACE_WRITE_FAILED,
            None,
            Instant::now(),
        )
        .with_title(text::TOAST_WORKSPACE_TITLE);
        update::show_toast(state, toast);
    }

    /// 重载指定 prompt 键的全部工作区面板：同仓库的主 checkout 与 linked worktree
    /// 共享同一棵树，变更后一起刷新；返回状态是否有变化。
    pub(super) fn reload_tree(&self, state: &mut AppState, key: &Path) -> bool {
        let targets: Vec<usize> = state
            .workspaces
            .iter()
            .enumerate()
            .filter(|(_, workspace)| workspace.repo_key() == Some(key))
            .map(|(index, _)| index)
            .collect();
        if targets.is_empty() {
            return false;
        }
        let Some(db) = &self.db else {
            for index in targets {
                mark_panel_loaded(state, index, Some(key));
            }
            return true;
        };
        match (db.list_folders(key), db.list_prompts(key)) {
            (Ok(folders), Ok(prompts)) => {
                let mut changed = false;
                for index in targets {
                    changed |= update::apply_prompt_tree(
                        state,
                        index,
                        key,
                        folders.clone(),
                        prompts.clone(),
                    );
                }
                changed
            }
            (Err(error), _) | (_, Err(error)) => {
                tracing::warn!(%error, "prompt tree load failed");
                for index in targets {
                    mark_panel_loaded(state, index, Some(key));
                }
                false
            }
        }
    }

    /// 惰性载入显示中与活动工作区的提示词树；git 元数据晚到使 prompt 键变化时重载。
    /// 返回状态是否有变化。
    pub(super) fn ensure_tree_loaded(&self, state: &mut AppState) -> bool {
        let mut changed = false;
        for index in [state.prompt_workspace(), state.active_workspace] {
            let Some(workspace) = state.workspaces.get(index) else {
                continue;
            };
            let key = workspace.repo_key().map(Path::to_path_buf);
            if workspace.prompt_panel.loaded && workspace.prompt_panel.loaded_key == key {
                continue;
            }
            changed |= match key {
                Some(key) => self.reload_tree(state, &key),
                None => {
                    mark_panel_loaded(state, index, None);
                    true
                }
            };
        }
        changed
    }

    /// 重载引用文件夹快照：按显示中 prompt 键读取；键变化或尚未载入时整体刷新。
    ///
    /// 数据库不可用时标记 `failed`（菜单展示不可用状态），不伪装成空表已持久化。
    pub(super) fn ensure_referenced_loaded(&self, state: &mut AppState) -> bool {
        let key = state
            .referenced_key()
            .filter(|path| !is_remote_workspace_key(path));
        if state.referenced.loaded && state.referenced.key == key {
            return false;
        }
        // 归属键变化：作废旧菜单/弹窗与在途扫描结果，避免归给新项目。
        state.referenced_requests.clear();
        let mut changed = update::invalidate_referenced_overlays(state);
        match key {
            Some(key) => changed |= self.reload_referenced(state, &key),
            None => {
                // 无归属键：记录空快照并标记已载入，避免每个 pump 周期重复触发重绘。
                let had_data =
                    state.referenced.key.is_some() || !state.referenced.folders.is_empty();
                state.referenced.reset(None);
                state.referenced.loaded = true;
                state.docs.sync_referenced_folders(&[]);
                changed |= had_data;
            }
        }
        changed
    }

    /// 按项目键重载引用文件夹快照；写失败标记不可用状态。
    pub(super) fn reload_referenced(&self, state: &mut AppState, key: &Path) -> bool {
        let Some(db) = &self.db else {
            state.referenced.apply(key.to_path_buf(), Vec::new(), true);
            state.docs.sync_referenced_folders(&[]);
            return true;
        };
        match db.list_referenced_folders(key) {
            Ok(records) => {
                let folders = records
                    .into_iter()
                    .map(update::referenced_folder_from_record)
                    .collect();
                state.referenced.apply(key.to_path_buf(), folders, false);
                state
                    .docs
                    .sync_referenced_folders(&state.referenced.folders);
                true
            }
            Err(error) => {
                tracing::warn!(%error, "referenced folder load failed");
                state.referenced.apply(key.to_path_buf(), Vec::new(), true);
                state.docs.sync_referenced_folders(&[]);
                true
            }
        }
    }

    /// 从数据库刷新全库已保存 Prompt 页绑定快照并同步被收敛页的内存树；返回是否有变化。
    pub(super) fn reload_saved_prompt_bindings(&self, state: &mut AppState) -> bool {
        let Some(db) = self.db.as_ref() else {
            return false;
        };
        match db.converge_prompt_todo_bindings() {
            Ok((bindings, cleared)) => {
                let mut changed = sync_cleared_prompt_pages(state, &cleared);
                let before = state.todo.saved_prompt_bindings().to_vec();
                state.todo.replace_saved_prompt_bindings(bindings);
                changed |= state.todo.saved_prompt_bindings() != before.as_slice();
                changed
            }
            Err(error) => {
                tracing::warn!(%error, "loading prompt todo bindings failed");
                false
            }
        }
    }

    /// 从数据库重新加载工作区历史列表并同步到 `state.workspace_history`。
    pub(super) fn reload_workspace_history(&self, state: &mut AppState) -> bool {
        let Some(db) = &self.db else {
            return false;
        };
        match db.list_workspace_history_entries() {
            Ok(entries) => update::apply_workspace_history(state, entries),
            Err(error) => {
                tracing::warn!(%error, "workspace history load failed");
                false
            }
        }
    }
}

/// 是否为工作区、信任、引用文件夹、提示词历史或 Todo 持久化效应。
pub(super) fn handles(effect: &Effect) -> bool {
    matches!(
        effect,
        Effect::CheckTrust { .. }
            | Effect::GrantTrust { .. }
            | Effect::AddReferencedFolder { .. }
            | Effect::DeleteReferencedFolder { .. }
            | Effect::RecordPromptHistory { .. }
            | Effect::UnbindAllPromptTodoPages { .. }
            | Effect::SaveTodo { .. }
            | Effect::DeleteTodo { .. }
            | Effect::RestoreTodos { .. }
            | Effect::ReorderTodos { .. }
            | Effect::RolloverTodos { .. }
            | Effect::SyncDateTodos { .. }
            | Effect::MoveTodosToScope { .. }
            | Effect::ClearScopeCompleted { .. }
            | Effect::ClearScopeAll { .. }
            | Effect::MoveAllScopeTodosToGlobal { .. }
            | Effect::RecordWorkspace { .. }
            | Effect::RenameWorkspace { .. }
            | Effect::DeleteWorkspaceHistory { .. }
            | Effect::SaveWorkspaceOrder { .. }
            | Effect::LoadWorkspaceHistory
    )
}

/// 标记面板已载入（无持久化或查询失败时的空树；键为 None 表示工作区无路径）。
fn mark_panel_loaded(state: &mut AppState, index: usize, key: Option<&Path>) {
    if let Some(workspace) = state.workspaces.get_mut(index) {
        workspace.prompt_panel.loaded = true;
        workspace.prompt_panel.loaded_key = key.map(Path::to_path_buf);
    }
}

/// 按 cwd 或远程持久化键定位工作区索引。
pub(super) fn workspace_index(state: &AppState, path: &Path) -> Option<usize> {
    state
        .workspaces
        .iter()
        .position(|workspace| workspace.persistence_key() == Some(path))
}

/// 效应目标工作区的仓库键：git 工作区为仓库主 checkout，其余为 cwd；
/// 来源工作区已关闭时回退效应携带的路径。
pub(super) fn prompt_key_for(state: &AppState, workspace: &Path) -> PathBuf {
    workspace_index(state, workspace)
        .and_then(|index| state.workspaces[index].repo_key())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.to_path_buf())
}

/// 移动被 DB 拒绝时的用户文案：状态层同样分流这三条，两层口径保持一致。
pub(super) fn move_reject_message(error: &DbError) -> &'static str {
    match error {
        DbError::DepthExceeded => text::TOAST_PROMPT_MOVE_DEPTH,
        DbError::FolderHasChildren => text::TOAST_PROMPT_MOVE_NESTED,
        _ => text::TOAST_PROMPT_MOVE_FAILED,
    }
}

/// 同步 DB 事务/收敛已清空的已保存页：清内存树绑定、移除快照旧页并同步界面标记。
/// 返回是否有变化。
pub(super) fn sync_cleared_prompt_pages(state: &mut AppState, cleared: &[i64]) -> bool {
    if cleared.is_empty() {
        return false;
    }
    let tree_changed = state.clear_saved_prompt_bindings_for_pages(cleared);
    state.todo.remove_saved_prompt_pages(cleared);
    if tree_changed {
        update::sync_prompt_todo_bound_flag(state);
        state.prompt_resize_pending = true;
    }
    true
}

/// 规范化路径；远程工作区逻辑键或无法规范化的路径保持原样。
fn canonical_path(path: &Path) -> PathBuf {
    if is_remote_workspace_key(path) {
        return path.to_path_buf();
    }
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl Persistence {
    /// 原子将指定会话迁移到目标工作区与工作目录。
    pub(crate) fn move_session_workspace(
        &self,
        session_id: &str,
        target_workspace_path: &Path,
        target_cwd: &Path,
    ) -> Result<crate::db::SessionMoveResult> {
        self.db_result(|db| {
            db.move_session_workspace(session_id, target_workspace_path, target_cwd)
        })
    }
}
