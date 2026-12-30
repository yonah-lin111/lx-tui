//! 同步持久化服务：打开数据库、执行 `app` 层效应出箱、按需载入提示词树。
//!
//! 事件循环持有唯一实例；app 层保持纯内存，所有 DB 读写经此收口。启动信任门由入口
//! 在进入应用前调用；应用内部触发的信任检查仍走模态浮层。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::overlay::Overlay;
use crate::app::state::AppState;
use crate::app::toast::{Toast, ToastKind};
use crate::app::update;
use crate::db::workspace_active::PersistedActiveWorkspaces;
use crate::db::workspace_layout::PersistedWorkspaceLayout;
use crate::ui::text;

use super::Database;

mod active_workspaces;
mod chat;
mod chat_favorite;
mod chat_load;
mod chat_sidecars;
mod docs;
mod layout;
mod workspace;

pub(crate) use layout::TERMINAL_AGENT_RESTORE_GRACE;
use workspace::{move_reject_message, prompt_key_for, sync_cleared_prompt_pages, workspace_index};

/// 单次泵送内效应执行的轮数上限（效应可级联产生新效应，如信任授予后的续作）。
const MAX_EFFECT_ROUNDS: usize = 16;

/// 撤销成功后的视图重载结果：消息、独立提示、compact 检查点、模型/权限/目录切换与会话 revision。
pub struct RewindView {
    pub messages: Vec<crate::db::chat::ChatMessage>,
    pub notices: Vec<crate::db::chat::NoticeRecord>,
    pub checkpoints: Vec<crate::db::chat::CompactCheckpoint>,
    pub switches: Vec<crate::db::chat::ModelSwitchRecord>,
    pub permission_switches: Vec<crate::db::chat::PermissionSwitchRecord>,
    pub cwd: Option<PathBuf>,
    pub cwd_switches: Vec<crate::db::chat::CwdSwitchRecord>,
    pub recaps: Vec<crate::db::chat::MessageRecap>,
    pub usage_cards: Vec<crate::db::chat::MessageUsageCard>,
    pub hook_events: Vec<crate::db::chat::HookEventRecord>,
    pub standalone_context_injections: Vec<crate::db::chat::StandaloneContextInjectionRecord>,
    pub revision: i64,
}

/// 持久化服务实例：数据库句柄可为 None（库不可用时降级为无持久化）。
pub struct Persistence {
    db: Option<Database>,
    /// 数据库文件路径：撤销在后台线程用独立连接执行，需要重新打开。
    path: Option<PathBuf>,
    /// 最近一次落库/恢复的工作区布局快照缓存（避免无变化的重复写库）。
    cached_layouts: HashMap<PathBuf, PersistedWorkspaceLayout>,
    /// 最近一次同步的侧栏 WS 活跃工作区列表与分组开关缓存（避免无变化每帧写盘）。
    cached_active_workspaces: Option<PersistedActiveWorkspaces>,
}

impl Persistence {
    /// 打开默认数据库；库不可用时降级为无持久化模式。
    ///
    /// `linked_worktree` 由入口解析，开发构建使用独立库文件，避免不同分支 Schema 互相判废。
    /// 不做启动信任门，由入口在进入 TUI 前处理（见 `untrusted_startup_path`）。
    pub fn start(linked_worktree: Option<&Path>) -> Self {
        let path = default_database_path(linked_worktree);
        match Database::open_default(linked_worktree) {
            Ok(db) => {
                crate::db::image_migration::migrate_legacy_session_images(&db);
                if let Ok(referenced) = db.referenced_attachment_paths() {
                    crate::platform::prune_default_session_images(&referenced);
                }
                // 遗留流的恢复由启动装配层按 session guard 执行（见 event::recover_startup）。
                Self {
                    db: Some(db),
                    path,
                    cached_layouts: HashMap::new(),
                    cached_active_workspaces: None,
                }
            }
            Err(error) => {
                tracing::warn!(%error, "database unavailable; persistence disabled");
                Self {
                    db: None,
                    path: None,
                    cached_layouts: HashMap::new(),
                    cached_active_workspaces: None,
                }
            }
        }
    }

    /// 使用指定数据库（测试）。
    pub fn with_database(db: Database) -> Self {
        Self {
            db: Some(db),
            path: None,
            cached_layouts: HashMap::new(),
            cached_active_workspaces: None,
        }
    }

    /// 使用指定文件数据库（测试撤销后台执行）。
    pub fn with_database_at(db: Database, path: PathBuf) -> Self {
        Self {
            db: Some(db),
            path: Some(path),
            cached_layouts: HashMap::new(),
            cached_active_workspaces: None,
        }
    }

    /// 启动恢复与只读扫描使用的数据库句柄。
    pub(crate) fn database(&self) -> Option<&Database> {
        self.db.as_ref()
    }

    /// 数据库文件路径；内存测试库为 None（撤销将退化为同步执行）。
    pub fn database_path(&self) -> Option<PathBuf> {
        self.path.clone()
    }

    /// 无持久化模式（测试 DB 失败路径）。
    #[cfg(test)]
    pub fn without_database() -> Self {
        Self {
            db: None,
            path: None,
            cached_layouts: HashMap::new(),
            cached_active_workspaces: None,
        }
    }

    /// 数据库是否可用（无持久化模式下为 false）。
    pub fn has_database(&self) -> bool {
        self.db.is_some()
    }

    /// 记录工作区信任（写库）；库不可用或写失败返回 false（仅日志，不阻断进入）。
    pub fn trust_path(&self, path: &Path, name: &str) -> bool {
        self.with_db(|db| db.trust_workspace(path, name)).is_some()
    }

    /// 载入全局 todo 列表并写入状态（启动时调用一次）；返回绑定快照/内存是否有变化。
    /// 库不可用或读取失败时保持空列表：todo 不应阻断启动。
    pub fn load_todos(&self, state: &mut AppState) -> bool {
        let Some(db) = self.db.as_ref() else {
            return false;
        };
        let mut changed = false;
        match db.list_todos() {
            Ok(items) => {
                update::apply_todo_list(state, items);
                changed = true;
            }
            Err(error) => tracing::warn!(%error, "loading todo list failed"),
        }
        match db.converge_prompt_todo_bindings() {
            Ok((bindings, cleared)) => {
                changed |= sync_cleared_prompt_pages(state, &cleared);
                let before = state.todo.saved_prompt_bindings().to_vec();
                state.todo.replace_saved_prompt_bindings(bindings);
                changed |= state.todo.saved_prompt_bindings() != before.as_slice();
            }
            Err(error) => tracing::warn!(%error, "loading prompt todo bindings failed"),
        }
        changed
    }

    /// 载入全局 prompt 历史并写入状态（启动时调用一次）。
    /// 库不可用或读取失败时保持空历史：历史不应阻断启动。
    pub fn load_prompt_history(&self, state: &mut AppState) {
        let Some(db) = self.db.as_ref() else {
            return;
        };
        match db.load_prompt_history(crate::app::state::PROMPT_HISTORY_LIMIT) {
            Ok(records) => state.prompt_history.replace_all(
                records
                    .into_iter()
                    .filter(|record| {
                        !crate::app::state::is_synthetic_report_history_text(&record.text)
                    })
                    .map(|record| {
                        let spans = serde_json::from_str::<crate::app::markdown::TrackedSpans>(
                            &record.spans_json,
                        )
                        .unwrap_or_else(|error| {
                            tracing::warn!(%error, "malformed prompt history spans_json; falling back to empty");
                            crate::app::markdown::TrackedSpans::default()
                        });
                        crate::app::state::PromptHistoryEntry {
                            text: record.text,
                            spans,
                        }
                    })
                    .collect(),
            ),
            Err(error) => tracing::warn!(%error, "loading prompt history failed"),
        }
    }

    /// 登记启动初始工作区并载入全局工作区历史列表（启动信任通过后调用一次）。
    pub fn load_workspace_history(&self, state: &mut AppState) {
        let Some(db) = self.db.as_ref() else {
            return;
        };
        if let Some(ws) = state.workspaces.first()
            && let Some(cwd) = ws.cwd.as_deref()
            && let Err(error) = db.record_workspace_open(cwd, &ws.name)
        {
            tracing::warn!(%error, "recording initial workspace failed");
        }
        self.reload_workspace_history(state);
    }

    /// 在 `reconcile_sessions` 之前优先执行排队中的 `RestoreWorkspaceLayout` 效应，
    /// 避免为即将被替换的临时空白工作区多起一次无意义的 shell PTY。
    pub fn pump_restore_layouts(&mut self, state: &mut AppState) -> bool {
        if !state
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::RestoreWorkspaceLayout { .. }))
        {
            return false;
        }
        let effects = std::mem::take(&mut state.effects);
        let mut remaining = Vec::with_capacity(effects.len());
        let mut changed = false;
        for effect in effects {
            if let Effect::RestoreWorkspaceLayout { path } = effect {
                changed |= self.restore_workspace_layout_for_path(state, &path);
            } else {
                remaining.push(effect);
            }
        }
        if !state.effects.is_empty() {
            remaining.extend(std::mem::take(&mut state.effects));
        }
        state.effects = remaining;
        changed
    }

    /// 执行全部待办效应并惰性载入显示中工作区的提示词树；返回状态是否有变化。
    ///
    /// 聊天网络效应不在此执行：事件层 `pump_chat_streams` 取走后本函数原样放回队尾。
    pub fn pump(&mut self, state: &mut AppState) -> bool {
        let mut changed = false;
        for _ in 0..MAX_EFFECT_ROUNDS {
            if state.effects.is_empty() {
                break;
            }
            let effects = std::mem::take(&mut state.effects);
            let mut deferred: Vec<Effect> = Vec::new();
            for effect in effects {
                if is_network_effect(state, &effect) {
                    deferred.push(effect);
                    continue;
                }
                changed |= self.execute(state, effect);
            }
            if deferred.is_empty() {
                if state.effects.is_empty() {
                    break;
                }
                continue;
            }
            // 网络效应放回队首：事件层 pump_chat_streams 尽快取走。
            let rest = std::mem::take(&mut state.effects);
            deferred.extend(rest);
            state.effects = deferred;
            break;
        }
        changed |= self.ensure_tree_loaded(state);
        changed |= self.ensure_docs_loaded(state);
        changed |= self.ensure_referenced_loaded(state);
        changed |= update::apply_pending_todo_prompt_open(state);
        self.sync_dirty_workspace_layouts(state);
        self.sync_active_workspaces(state);
        changed
    }

    /// 退出收尾是否仍需提交编辑器：确认退出路径已经提交过时不重复。
    pub(crate) fn shutdown_commits_prompt(state: &AppState) -> bool {
        !state.prompt_committed_for_quit
    }

    /// 退出前收尾：提交编辑中的提示词、Docs 文档、执行待办效应并兜底同步所有在开工作区布局。
    pub fn shutdown(&mut self, state: &mut AppState) {
        if Self::shutdown_commits_prompt(state) {
            update::commit_editing_prompt(state);
        }
        update::commit_editing_doc(state);
        update::commit_todo_edit(state);
        self.pump(state);
        self.sync_all_open_layouts(state);
        self.sync_active_workspaces(state);
    }

    /// 信任查询；库不可用或查询失败按放行处理（不因持久化故障阻断应用）。
    pub fn is_trusted(&self, path: &Path) -> bool {
        let Some(db) = &self.db else {
            return true;
        };
        match db.is_trusted(path) {
            Ok(trusted) => trusted,
            Err(error) => {
                tracing::warn!(%error, "trust query failed; allowing access");
                true
            }
        }
    }

    /// 执行单条效应；返回状态是否有变化。
    fn execute(&mut self, state: &mut AppState, effect: Effect) -> bool {
        if effect.is_openclaw() {
            tracing::warn!("openclaw effect reached persistence pump");
            return false;
        }
        if effect.is_ai_web(state) {
            tracing::warn!("ai web effect reached persistence pump");
            return false;
        }
        if chat::handles(&effect) {
            return self.execute_chat_effect(state, effect);
        }
        if workspace::handles(&effect) {
            return self.execute_workspace_effect(state, effect);
        }
        if docs::handles(&effect) {
            return self.execute_docs_effect(state, effect);
        }
        match effect {
            Effect::SaveWorkspaceLayoutSnapshot { path, layout } => {
                self.save_workspace_layout_snapshot(&path, &layout);
                false
            }
            Effect::RestoreWorkspaceLayout { path } => {
                self.restore_workspace_layout_for_path(state, &path)
            }
            Effect::CreateTerminalInWorkspace { path } => {
                let target = layout::canonical_path(&path);
                let active_matches = state
                    .workspaces
                    .get(state.active_workspace)
                    .and_then(|ws| ws.cwd.as_deref())
                    .is_some_and(|cwd| layout::canonical_path(cwd) == target);
                let index = if active_matches {
                    Some(state.active_workspace)
                } else {
                    state.workspaces.iter().position(|ws| {
                        ws.cwd
                            .as_deref()
                            .is_some_and(|cwd| layout::canonical_path(cwd) == target)
                    })
                };
                let Some(index) = index else {
                    return false;
                };
                update::create_terminal_in_workspace(state, index);
                true
            }
            // 子 agent 效应由事件层直接执行（需要 `ChatStreams` 里的句柄），
            // 与进程面板同一处置：持久化泵只记录并忽略。
            Effect::ListSubagents { .. }
            | Effect::LoadSubagentSession { .. }
            | Effect::CancelSubagents { .. }
            | Effect::DrainSubagentReports { .. }
            | Effect::LaunchReview { .. }
            | Effect::LoadExternalAgents { .. }
            | Effect::StopExternalAgents { .. }
            | Effect::CancelExternalAgents { .. }
            | Effect::ReleasePanes(_)
            | Effect::ReconcileMcpRoots { .. } => {
                tracing::warn!(target: "lx::event", "subagent effect reached the persistence pump");
                false
            }
            Effect::CreateFolder {
                workspace,
                parent_id,
                name,
            } => {
                let key = prompt_key_for(state, &workspace);
                let Some(id) = self.with_db(|db| db.create_folder(&key, parent_id, &name)) else {
                    return false;
                };
                state.run_stats.prompt_folders_created += 1;
                let changed = self.reload_tree(state, &key);
                // 来自草稿保存选择器：刷新条目并选中新文件夹（选择器已同步恢复）。
                if matches!(state.overlay, Some(Overlay::SaveDraft(_))) {
                    update::refresh_save_draft(state, id);
                    return true;
                }
                let selection = workspace_index(state, &workspace)
                    .is_some_and(|index| update::select_prompt_folder(state, index, id));
                changed || selection
            }
            Effect::CreatePrompt {
                workspace,
                folder_id,
                name,
            } => {
                let key = prompt_key_for(state, &workspace);
                let Some(id) = self.with_db(|db| db.create_prompt(&key, folder_id, &name, &[]))
                else {
                    return false;
                };
                state.run_stats.prompts_created += 1;
                let changed = self.reload_tree(state, &key);
                let selection = workspace_index(state, &workspace)
                    .is_some_and(|index| update::select_prompt_item(state, index, id));
                changed || selection
            }
            Effect::SaveDraft {
                workspace,
                folder_id,
                name,
                pages,
                active,
            } => {
                let key = prompt_key_for(state, &workspace);
                let page_values: Vec<crate::db::PromptPageInput> = pages
                    .iter()
                    .map(|page| crate::db::PromptPageInput {
                        name: page.name.clone(),
                        content: page.content.clone(),
                        todo_binding: page.todo_binding.clone(),
                    })
                    .collect();
                let Some((id, cleared)) = self.with_db(|db| {
                    db.create_prompt_with_bindings(&key, folder_id, &name, &page_values)
                }) else {
                    // 失败：TempPrompt 仍在，保存选择器可重试。
                    return false;
                };
                state.run_stats.prompts_created += 1;
                state.run_stats.prompt_pages_created += pages.len().saturating_sub(1);
                let superseded = sync_cleared_prompt_pages(state, &cleared);
                let changed = self.reload_tree(state, &key);
                let Some(index) = workspace_index(state, &workspace) else {
                    return changed || superseded;
                };
                update::finish_draft_save(state, index);
                let bound = update::open_saved_draft(state, index, id, active);
                changed || superseded || bound
            }
            Effect::RenameFolder {
                workspace,
                id,
                name,
            } => {
                self.with_db(|db| db.rename_folder(id, &name));
                self.reload_tree(state, &prompt_key_for(state, &workspace))
            }
            Effect::DeleteFolder { workspace, id } => {
                let deleted = self.with_db(|db| db.delete_folder(id));
                let key = prompt_key_for(state, &workspace);
                if self.reload_tree(state, &key) {
                    true
                } else if deleted.is_some() {
                    self.reload_saved_prompt_bindings(state)
                } else {
                    false
                }
            }
            Effect::MovePrompt {
                workspace,
                id,
                folder_id,
            } => {
                let key = prompt_key_for(state, &workspace);
                let result = self.db_result(|db| db.move_prompt(id, folder_id));
                // 失败也要重载：以 DB 真值把界面拉回原位，不留下“看起来移动了”的假象。
                let changed = self.reload_tree(state, &key);
                if let Err(ref error) = result {
                    update::show_toast(
                        state,
                        Toast::new(
                            ToastKind::Danger,
                            move_reject_message(error),
                            Some(state.prompt.id()),
                            Instant::now(),
                        ),
                    );
                }
                changed || result.is_err()
            }
            Effect::MoveFolder {
                workspace,
                id,
                parent_id,
            } => {
                let key = prompt_key_for(state, &workspace);
                let result = self.db_result(|db| db.move_folder(id, parent_id));
                let changed = self.reload_tree(state, &key);
                if let Err(ref error) = result {
                    update::show_toast(
                        state,
                        Toast::new(
                            ToastKind::Danger,
                            move_reject_message(error),
                            Some(state.prompt.id()),
                            Instant::now(),
                        ),
                    );
                }
                changed || result.is_err()
            }
            Effect::RenamePrompt {
                workspace,
                id,
                name,
            } => {
                self.with_db(|db| db.rename_prompt(id, &name));
                self.reload_tree(state, &prompt_key_for(state, &workspace))
            }
            Effect::DeletePrompt { workspace, id } => {
                self.with_db(|db| db.delete_prompt(id));
                state.todo.remove_saved_prompt(id);
                self.reload_tree(state, &prompt_key_for(state, &workspace))
            }
            Effect::SavePromptContent {
                id,
                page_id,
                content,
                prompt,
                revision,
                ..
            } => {
                let saved = self.with_db(|db| db.update_page_content(page_id, &content));
                if saved.is_some() {
                    update::mark_prompt_page_persisted(
                        state, id, page_id, &content, prompt, revision,
                    );
                    true
                } else {
                    // 失败：保留脏状态与待保存内容，下一轮静置重试并在右侧面板给出可见反馈。
                    update::reset_prompt_autosave(state, prompt);
                    let anchor = Some(state.prompt.id());
                    update::show_toast(
                        state,
                        Toast::new(
                            ToastKind::Danger,
                            text::TOAST_PROMPT_SAVE_FAILED,
                            anchor,
                            Instant::now(),
                        ),
                    );
                    true
                }
            }
            Effect::CreatePage {
                workspace,
                id,
                name,
                content,
                todo_binding,
            } => {
                let key = prompt_key_for(state, &workspace);
                let Some((page_id, cleared)) = self.with_db(|db| {
                    db.create_prompt_page_with_binding(id, &name, &content, todo_binding.as_ref())
                }) else {
                    return false;
                };
                state.run_stats.prompt_pages_created += 1;
                let superseded = sync_cleared_prompt_pages(state, &cleared);
                let changed = self.reload_tree(state, &key);
                let activated = workspace_index(state, &workspace).is_some_and(|index| {
                    update::open_created_page(state, index, id, page_id, &name)
                });
                changed || superseded || activated
            }
            Effect::SetPromptPageTodoBinding {
                workspace,
                prompt_id,
                page_id,
                binding,
            } => {
                let Some(cleared) =
                    self.with_db(|db| db.set_prompt_page_todo_binding(page_id, binding.as_ref()))
                else {
                    return false;
                };
                let mut changed = sync_cleared_prompt_pages(state, &cleared);
                if let Some(binding) = binding.as_ref() {
                    let targets = state.todo.binding_targets_for_binding(binding);
                    let (memory_changed, extra_saved) =
                        state.clear_prompt_bindings_for_targets(&targets, Some(page_id), None);
                    if memory_changed {
                        changed = true;
                    }
                    if !extra_saved.is_empty() {
                        state.todo.remove_saved_prompt_pages(&extra_saved);
                        changed = true;
                    }
                }
                let key = prompt_key_for(state, &workspace);
                state.todo.set_saved_prompt_binding(
                    key.clone(),
                    prompt_id,
                    page_id,
                    binding.clone(),
                    crate::platform::current_unix_secs(),
                );
                for ws in &mut state.workspaces {
                    if ws.repo_key() != Some(key.as_path()) {
                        continue;
                    }
                    if let Some(page) = ws.prompt_panel.tree.item_mut(prompt_id).and_then(|item| {
                        item.page_mut(crate::app::prompt::PromptPageId::Saved(page_id))
                    }) && page.todo_binding != binding
                    {
                        page.todo_binding = binding.clone();
                        changed = true;
                    }
                }
                if changed {
                    update::sync_prompt_todo_bound_flag(state);
                    state.prompt_resize_pending = true;
                }
                changed
            }
            Effect::DeletePage {
                workspace,
                id,
                page_id,
            } => {
                let deleted = self.with_db(|db| db.delete_prompt_page(page_id));
                if deleted.is_none() {
                    return false;
                }
                state.todo.remove_saved_prompt_page(page_id);
                let changed = self.reload_tree(state, &prompt_key_for(state, &workspace));
                let rebound = workspace_index(state, &workspace)
                    .is_some_and(|index| update::rebind_after_page_delete(state, index, id));
                changed || rebound
            }
            Effect::SetActivePage {
                workspace,
                id,
                page_id,
            } => {
                self.with_db(|db| db.set_prompt_active_page(id, page_id));
                self.reload_tree(state, &prompt_key_for(state, &workspace))
            }
            Effect::CopyToClipboard { text, anchor } => {
                let now = Instant::now();
                let (kind, message) = if crate::platform::write_clipboard(&text) {
                    (ToastKind::Default, text::toast_copied(&text))
                } else {
                    tracing::warn!("clipboard write failed");
                    (ToastKind::Danger, text::TOAST_COPY_FAILED.to_string())
                };
                // 按触发容器分派：lx 窗格落窗格专属槽，终端窗格与右侧面板落各自容器锚点，
                // 左侧栏与居中模态弹窗（anchor = None）落全局屏幕顶部居中。
                update::show_toast_at(
                    state,
                    anchor,
                    Toast::new(kind, message, anchor, now).with_title(text::TOAST_CLIPBOARD_TITLE),
                );
                true
            }
            // 把模型偏好写回 `ai.json`：`Some` 覆盖对应字段后一次原子写盘。
            Effect::SaveModelChoice {
                default_model,
                recent,
                favorites,
            } => {
                let path = match crate::config::ai::ai_config_path() {
                    Ok(path) => path,
                    Err(error) => {
                        tracing::warn!(%error, "ai config path unavailable");
                        return false;
                    }
                };
                match crate::config::ai::connect::load_custom_for_runtime(&path) {
                    Ok(current) => {
                        let mut settings =
                            current.unwrap_or_else(crate::config::ai::AiSettings::empty);
                        let mut changed = false;
                        if let Some(default_model) = default_model {
                            settings.default_model = Some(default_model);
                            changed = true;
                        }
                        if let Some(recent) = recent {
                            settings.recent_models = recent;
                            changed = true;
                        }
                        if let Some(favorites) = favorites {
                            settings.favorite_models = favorites;
                            changed = true;
                        }
                        if changed && let Err(error) = crate::config::ai::save_ai(&path, &settings)
                        {
                            tracing::warn!(%error, "saving model choice failed");
                        }
                    }
                    Err(error) => tracing::warn!(%error, "ai config load failed"),
                }
                false
            }
            // 网络与进程效应由事件层执行（pump 已过滤；此处兜底忽略并记录）。
            // 进程句柄只存在于事件层的运行实例里，持久化层既读不到也停不了。
            Effect::StartChatStream { .. }
            | Effect::ReloadDiskConfig { .. }
            | Effect::RevealInFileManager { .. }
            | Effect::CancelChatStream { .. }
            | Effect::CancelDaemonTurnForTakeBack { .. }
            | Effect::TakeBackUnansweredTurn { .. }
            | Effect::AnswerAsk { .. }
            | Effect::AnswerAsyncAsk { .. }
            | Effect::DismissAsyncAsk { .. }
            | Effect::RequeueAsyncAsk { .. }
            | Effect::AnswerApproval { .. } => {
                tracing::warn!("chat network effect reached persistence pump");
                false
            }
            Effect::ListSessionProcesses { .. } | Effect::StopSessionProcess { .. } => {
                tracing::warn!("process effect reached persistence pump");
                false
            }
            // 撤销/压缩/标题生成效应由事件层取走；此处只兜底忽略。
            Effect::PrepareRewind { .. }
            | Effect::ExecuteRewind(_)
            | Effect::ExecuteCompact(_)
            | Effect::RevertCompact(_)
            | Effect::RevertModelSwitch(_)
            | Effect::DeleteRecap(_)
            | Effect::RequestUsageSnapshot(_)
            | Effect::DeleteUsageCard(_)
            | Effect::DeleteUserShell(_)
            | Effect::GenerateSessionTitle { .. }
            | Effect::GenerateRecap { .. }
            | Effect::GeneratePromptBlockTitle { .. }
            | Effect::ChangeSessionCwd { .. } => {
                tracing::warn!("rewind/compact/title/cwd effect reached persistence pump");
                false
            }
            Effect::BeginUserShell { .. }
            | Effect::CancelUserShells { .. }
            | Effect::RefreshMcpCatalog { .. }
            | Effect::RestartMcpServer { .. }
            | Effect::RestartPanePty { .. }
            | Effect::ConnectRemoteHost { .. }
            | Effect::DisconnectRemoteHost { .. }
            | Effect::LoadMoveCandidates { .. }
            | Effect::PrepareMoveSessionWorkspace { .. }
            | Effect::CommitMoveSessionWorkspace { .. }
            | Effect::OpenWorkspaceInBackground { .. } => {
                tracing::warn!("user shell/mcp/pty effect reached persistence pump");
                false
            }
            // 聊天类效应已在入口由 `chat::handles` 分流到 `execute_chat_effect`。
            _ => {
                tracing::warn!("chat effect reached the non-chat persistence path");
                false
            }
        }
    }

    /// 执行一次数据库操作并透出错误类型；库不可用时返回 [`super::DbError::Unavailable`]。
    /// 与 [`Self::with_db`] 同样记录警告，区别只在调用方能按错误分流文案。
    pub(crate) fn db_result<T>(
        &self,
        operation: impl FnOnce(&Database) -> super::Result<T>,
    ) -> super::Result<T> {
        let db = self.db.as_ref().ok_or(super::DbError::Unavailable)?;
        operation(db).inspect_err(|error| tracing::warn!(%error, "database operation failed"))
    }

    /// 执行一次数据库操作并记录错误；库不可用时跳过。
    pub(crate) fn with_db<T>(
        &self,
        operation: impl FnOnce(&Database) -> super::Result<T>,
    ) -> Option<T> {
        let db = self.db.as_ref()?;
        match operation(db) {
            Ok(value) => Some(value),
            Err(error) => {
                tracing::warn!(%error, "database operation failed");
                None
            }
        }
    }
}

/// 是否为聊天网络/撤销效应（由事件层执行，非同步 DB 写）。
fn is_network_effect(state: &AppState, effect: &Effect) -> bool {
    if effect.is_openclaw() || effect.is_ai_web(state) {
        return true;
    }
    matches!(
        effect,
        Effect::StartChatStream { .. }
            | Effect::ReloadDiskConfig { .. }
            | Effect::RevealInFileManager { .. }
            | Effect::CancelChatStream { .. }
            | Effect::CancelDaemonTurnForTakeBack { .. }
            | Effect::TakeBackUnansweredTurn { .. }
            | Effect::AnswerAsk { .. }
            | Effect::AnswerAsyncAsk { .. }
            | Effect::DismissAsyncAsk { .. }
            | Effect::RequeueAsyncAsk { .. }
            | Effect::AnswerApproval { .. }
            | Effect::PersistWorkMode { .. }
            | Effect::OpenBuildReviewPanel { .. }
            | Effect::BuildFromPlanContext { .. }
            | Effect::SwitchToBuildOnly { .. }
            | Effect::ResolveBuildReview { .. }
            | Effect::CompactAndBuildFromPlanContext { .. }
            | Effect::NotifyDaemonWorkModeSync { .. }
            | Effect::AnswerExternalApproval { .. }
            | Effect::AnswerExternalUrl { .. }
            | Effect::CancelExternalAsk { .. }
            | Effect::Btw(_)
            // 进程效应与网络效应同一处置：持久化泵不碰，交给事件层。
            | Effect::ListSessionProcesses { .. }
            | Effect::StopSessionProcess { .. }
            | Effect::ListSubagents { .. }
            | Effect::LoadSubagentSession { .. }
            | Effect::CancelSubagents { .. }
            | Effect::StopSubagentsByUser { .. }
            | Effect::DrainSubagentReports { .. }
            | Effect::LaunchReview { .. }
            | Effect::LoadExternalAgents { .. }
            | Effect::StopExternalAgents { .. }
            | Effect::CancelExternalAgents { .. }
            | Effect::ReleasePanes(_)
            | Effect::ReconcileMcpRoots { .. }
            | Effect::SetExternalAgentModel { .. }
            | Effect::SetExternalDefaultModel { .. }
            // 面板追问/steer/报告要由 `apply_subagent_effects` 做 resume + 入队，持久化泵不能吞掉。
            | Effect::SendSubagentUserInput { .. }
            | Effect::SteerSubagent { .. }
            | Effect::SendSubagentReport { .. }
            // 停止面板的受管进程同样只有事件层持有句柄。
            | Effect::StopAllSessionProcesses { .. }
            | Effect::PrepareRewind { .. }
            | Effect::ExecuteRewind(_)
            | Effect::PrepareDetailRewind { .. }
            | Effect::ExecuteDetailRewind(_)
            | Effect::CompactDetail { .. }
            | Effect::ExecuteCompact(_)
            | Effect::RevertCompact(_)
            | Effect::RevertModelSwitch(_)
            | Effect::DeleteRecap(_)
            | Effect::RequestUsageSnapshot(_)
            | Effect::DeleteUsageCard(_)
            | Effect::DeleteUserShell(_)
            | Effect::GenerateSessionTitle { .. }
            | Effect::GenerateRecap { .. }
            | Effect::GeneratePromptBlockTitle { .. }
            | Effect::BeginUserShell { .. }
            | Effect::CancelUserShells { .. }
            | Effect::RefreshMcpCatalog { .. }
            | Effect::RestartMcpServer { .. }
            | Effect::RestartPanePty { .. }
            | Effect::ConnectRemoteHost { .. }
            | Effect::DisconnectRemoteHost { .. }
            | Effect::ChangeSessionCwd { .. }
            | Effect::LoadMoveCandidates { .. }
            | Effect::PrepareMoveSessionWorkspace { .. }
            | Effect::CommitMoveSessionWorkspace { .. }
            | Effect::OpenWorkspaceInBackground { .. }
    )
}

/// 默认数据库路径（与 `Database::open_default` 同一环境与宿主继承判定）。
fn default_database_path(linked_worktree: Option<&Path>) -> Option<PathBuf> {
    super::default_db_path(linked_worktree).ok()
}

/// 会话被占用/不可删除的反馈：优先落到绑定该会话的 lx 窗格自己的 toast 槽。
/// 同一会话可能被多个窗格共享或一个都没绑定，后者退化为全局 toast。
fn session_busy_feedback(state: &mut AppState, session_id: &str) {
    let toast = Toast::new(
        ToastKind::Danger,
        text::LX_CHAT_SESSION_BUSY,
        None,
        Instant::now(),
    );
    if !update::show_lx_toast_for_session(state, session_id, toast.clone()) {
        update::show_toast(state, toast);
    }
}

#[cfg(test)]
mod tests;
