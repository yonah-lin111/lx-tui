//! Prompt 编辑页与 Todo 绑定/解绑动作桥接、折叠开关及双向状态同步。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::markdown::{
    self, SlashItem, TemplateStatus, TodoBindState, TodoChooserEntry, TodoChooserMember,
    TodoChooserTab,
};
use crate::app::prompt::geometry::{body_text_rect, bound_todo_layout, prompt_body_rect};
use crate::app::prompt::todo_selection::{TodoBarSelection, TodoTextPos};
use crate::app::prompt::{PromptEditing, PromptMode, PromptPageId, PromptTodoAction};
use crate::app::state::todo::{TodoScope, TodoScopeMode};
use crate::app::state::{AppState, RightTab};
use crate::db::PromptTodoBinding;
use crate::db::todo::TodoStatus;
use crate::tiling::pane_inner_rect;
use crate::ui::text;

use super::workspace_persistence_key;

/// `TodoStatus` → Prompt 模板块 `TemplateStatus`。
pub(crate) fn todo_status_to_template(status: TodoStatus) -> TemplateStatus {
    match status {
        TodoStatus::Todo => TemplateStatus::Todo,
        TodoStatus::InProgress => TemplateStatus::InProgress,
        TodoStatus::Done => TemplateStatus::Done,
    }
}

/// Prompt 模板块 `TemplateStatus` → `TodoStatus`。
pub(crate) fn template_status_to_todo(status: TemplateStatus) -> TodoStatus {
    match status {
        TemplateStatus::Todo => TodoStatus::Todo,
        TemplateStatus::InProgress => TodoStatus::InProgress,
        TemplateStatus::Done => TodoStatus::Done,
    }
}

/// 计算显示中 Prompt 面板底部绑定 Todo 栏在给定外框下的视觉总行数（非 `Editor` 或未绑定时为 0）。
pub(crate) fn prompt_bound_todo_rows(state: &AppState, panel_rect: Rect) -> usize {
    let panel = &state.prompt_owner().prompt_panel;
    if panel.mode != PromptMode::Editor {
        return 0;
    }
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return 0;
    };
    let body = prompt_body_rect(pane_inner_rect(panel_rect));
    let content_width = body_text_rect(body).width;
    let resolved = state.todo.resolve_bound_todo(&binding);
    bound_todo_layout(&resolved, content_width).rows.len()
}

/// 读取当前正在编辑（或页面列表选中）页的 Todo 绑定。
pub fn current_editing_page_todo_binding(state: &AppState) -> Option<PromptTodoBinding> {
    let panel = &state.prompt_owner().prompt_panel;
    match panel.editing? {
        PromptEditing::Item(id) => panel
            .tree
            .item(id)
            .and_then(|item| item.active_page())
            .and_then(|page| page.todo_binding.clone()),
        PromptEditing::Temp(id) => panel
            .temp(id)
            .and_then(|temp| temp.active_page())
            .and_then(|page| page.todo_binding.clone()),
    }
}

/// 同步 `state.prompt` 上的“当前页是否已绑定 Todo”标记（供 `/removeTodo` 候选过滤使用）。
pub fn sync_prompt_todo_bound_flag(state: &mut AppState) {
    let bound = current_editing_page_todo_binding(state).is_some();
    state.prompt.set_page_todo_bound(bound);
}

/// 消费 `Prompt` 在 `/addTodo` 或 `/removeTodo` 确认/过滤/切 Tab 后登记的动作。
pub fn flush_prompt_todo_action(state: &mut AppState) -> bool {
    let Some(action) = state.prompt.take_todo_action() else {
        return false;
    };
    match action {
        PromptTodoAction::OpenChooser => {
            let ws_empty = current_prompt_workspace_todos_empty(state);
            let initial_tab = if ws_empty {
                TodoChooserTab::Global
            } else {
                TodoChooserTab::Workspace
            };
            let items = build_todo_chooser_items_for_tab(state, initial_tab, "");
            state
                .prompt
                .set_todo_chooser_state(initial_tab, ws_empty, items);
            true
        }
        PromptTodoAction::RefreshChooser(query) => {
            let Some(tab) = state.prompt.todo_chooser_tab() else {
                return false;
            };
            let ws_empty = current_prompt_workspace_todos_empty(state);
            let items = build_todo_chooser_items_for_tab(state, tab, &query);
            state.prompt.set_todo_chooser_state(tab, ws_empty, items);
            true
        }
        PromptTodoAction::SwitchTab(tab) => {
            let query = state
                .prompt
                .slash_panel()
                .map(|p| p.trigger().query.clone())
                .unwrap_or_default();
            let ws_empty = current_prompt_workspace_todos_empty(state);
            let items = build_todo_chooser_items_for_tab(state, tab, &query);
            state.prompt.set_todo_chooser_state(tab, ws_empty, items);
            true
        }
        PromptTodoAction::SetBinding(binding) => set_current_page_todo_binding(state, binding),
    }
}

/// 刷新已打开的 `/addTodo` 二级选择器候选列表与工作区空态标记；未打开时返回 `false`。
pub(crate) fn refresh_open_todo_chooser(state: &mut AppState) -> bool {
    if !state.prompt.todo_chooser_open() {
        return false;
    }
    let Some(tab) = state.prompt.todo_chooser_tab() else {
        return false;
    };
    let query = state
        .prompt
        .slash_panel()
        .map(|p| p.trigger().query.clone())
        .unwrap_or_default();
    let ws_empty = current_prompt_workspace_todos_empty(state);
    let items = build_todo_chooser_items_for_tab(state, tab, &query);
    state.prompt.set_todo_chooser_state(tab, ws_empty, items);
    true
}

/// 当前正在编辑页的身份（用于排他清理时排除当前页自身）。
enum EditingPageIdentity {
    Saved { prompt_id: i64, page_id: i64 },
    Temp { temp_id: u64, page_id: u64 },
}

/// 更新当前编辑页的 Todo 绑定（支持 Saved 页持久化与 Temp 页纯内存更新）。
///
/// 全局唯一绑定（含聚合组等价类）：新绑定生效时静默清除其它页的同目标绑定；
/// 绑定/换绑时自动展开底部 Todo 栏，并以 Todo 当前状态为准同步对齐 Page 的首个闭合 `&&&` 模板块。
pub fn set_current_page_todo_binding(
    state: &mut AppState,
    binding: Option<PromptTodoBinding>,
) -> bool {
    let workspace = state.prompt_workspace();
    let workspace_key = workspace_persistence_key(state, workspace);
    let prompt_key = state
        .workspaces
        .get(workspace)
        .and_then(|workspace| workspace.repo_key().map(Path::to_path_buf));
    let current = {
        let Some(ws) = state.workspaces.get(workspace) else {
            return false;
        };
        let panel = &ws.prompt_panel;
        let Some(editing) = panel.editing else {
            return false;
        };
        match editing {
            PromptEditing::Item(prompt_id) => {
                let Some(page) = panel
                    .tree
                    .item(prompt_id)
                    .and_then(|item| item.active_page())
                else {
                    return false;
                };
                if page.todo_binding == binding {
                    return false;
                }
                let Some(page_id) = page.id.saved() else {
                    return false;
                };
                EditingPageIdentity::Saved { prompt_id, page_id }
            }
            PromptEditing::Temp(temp_id) => {
                let Some(page) = panel.temp(temp_id).and_then(|temp| temp.active_page()) else {
                    return false;
                };
                if page.todo_binding == binding {
                    return false;
                }
                let PromptPageId::Temp(page_id) = page.id else {
                    return false;
                };
                EditingPageIdentity::Temp { temp_id, page_id }
            }
        }
    };

    // Saved 页没有持久化键时无法写库/同步快照，先拒绝以免只清了其它工作区内存却无法落库。
    if matches!(current, EditingPageIdentity::Saved { .. }) && workspace_key.is_none() {
        return false;
    }
    let mut superseded_for_temp = Vec::new();
    if let Some(new_binding) = binding.as_ref() {
        let targets = state.todo.binding_targets_for_binding(new_binding);
        let keep_saved_page = match current {
            EditingPageIdentity::Saved { page_id, .. } => Some(page_id),
            EditingPageIdentity::Temp { .. } => None,
        };
        let keep_temp = match current {
            EditingPageIdentity::Temp { temp_id, page_id } => Some((workspace, temp_id, page_id)),
            EditingPageIdentity::Saved { .. } => None,
        };
        let had_saved_conflict = state
            .todo
            .saved_prompt_bindings()
            .iter()
            .any(|entry| targets.contains(&entry.binding));
        let (memory_changed, cleared_saved_ids) =
            state.clear_prompt_bindings_for_targets(&targets, keep_saved_page, keep_temp);
        state
            .todo
            .remove_saved_prompt_bindings_for_targets_except(&targets, keep_saved_page);
        if matches!(current, EditingPageIdentity::Temp { .. })
            && (had_saved_conflict || memory_changed || !cleared_saved_ids.is_empty())
        {
            superseded_for_temp = targets;
        }
    }

    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let panel = &mut ws.prompt_panel;
    let mut saved_binding = None;
    match current {
        EditingPageIdentity::Saved { prompt_id, page_id } => {
            let Some(page) = panel
                .tree
                .item_mut(prompt_id)
                .and_then(|item| item.page_mut(PromptPageId::Saved(page_id)))
            else {
                return false;
            };
            page.todo_binding = binding.clone();
            if let Some(workspace_path) = workspace_key {
                saved_binding = Some((prompt_id, page_id));
                state.effects.push(Effect::SetPromptPageTodoBinding {
                    workspace: workspace_path,
                    prompt_id,
                    page_id,
                    binding: binding.clone(),
                });
            }
        }
        EditingPageIdentity::Temp { temp_id, page_id } => {
            let Some(page) = panel
                .temp_mut(temp_id)
                .and_then(|temp| temp.page_mut(PromptPageId::Temp(page_id)))
            else {
                return false;
            };
            page.todo_binding = binding.clone();
            if !superseded_for_temp.is_empty() {
                state.effects.push(Effect::UnbindAllPromptTodoPages {
                    targets: superseded_for_temp,
                });
            }
        }
    }
    if let (Some(prompt_key), Some((prompt_id, page_id))) = (prompt_key, saved_binding) {
        state.todo.set_saved_prompt_binding(
            prompt_key,
            prompt_id,
            page_id,
            binding.clone(),
            crate::platform::current_unix_secs(),
        );
    }
    if let Some(ws) = state.workspaces.get_mut(workspace) {
        ws.prompt_panel.todo_scroll = 0;
        if binding.is_some() {
            ws.prompt_panel.todo_collapsed = false;
        }
    }
    state.prompt_todo_selection = None; // 换绑/解绑后正文重排，旧选区作废
    state.prompt_todo_scroll_drag = None;
    state.prompt_resize_pending = true;
    sync_prompt_todo_bound_flag(state);
    if let Some(target_binding) = binding
        && let Some(todo_status) = state.todo.resolve_bound_todo(&target_binding).status()
        && state
            .prompt
            .set_first_template_status(todo_status_to_template(todo_status))
    {
        super::commit_editing_prompt(state);
    }
    true
}

/// 切换底部固定 Todo 栏的折叠/展开态（参考左侧 Agents 分区折叠按钮 `[▼]`/`[▲]`）。
pub fn toggle_prompt_todo_collapsed(state: &mut AppState) -> bool {
    let workspace = state.prompt_workspace();
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    ws.prompt_panel.todo_collapsed = !ws.prompt_panel.todo_collapsed;
    state.prompt_todo_scroll_drag = None;
    state.prompt_todo_selection = None; // 折叠/展开后正文列宽与行集都会变，选区必然作废
    state.prompt_resize_pending = true;
    true
}

/// 点击 Prompt 底部 Todo 栏右上角 `[↗]`：切换右侧面板到 `Todo` 标签页并选中对应条目。
pub fn jump_to_current_page_bound_todo(state: &mut AppState) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    if !state.todo.jump_to_bound(&binding) {
        return false;
    }
    if matches!(state.todo.active_scope(), TodoScope::Workspace(_))
        && *state.todo.active_scope() == crate::app::update::desired_workspace_scope(state)
    {
        state.todo.set_scope_mode(TodoScopeMode::FollowWorkspace);
    }
    state.prompt_collapsed = false;
    state.prompt_todo_selection = None;
    crate::app::update::select_right_tab(state, RightTab::Todo);
    true
}

/// 编辑/切换 Page 状态后同步到绑定的 Todo：
/// - 若 Page 原本已有闭合 `&&&` 块且状态发生变化（`Some(old) -> Some(new)`），反向更新 Todo 并落库；
/// - 若 Page 从无块变为有块（`None -> Some(_)`），以已绑定 Todo 当前状态为准自动补齐 `&&&` 块状态。
pub(crate) fn sync_bound_todo_after_prompt_edit(
    state: &mut AppState,
    prev_status: Option<TemplateStatus>,
) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    let next_status = state.prompt.first_template_status();
    match (prev_status, next_status) {
        (Some(old), Some(new)) if old != new => {
            let todo_status = template_status_to_todo(new);
            let prev_non_done = todo_status == TodoStatus::Done
                && state
                    .todo
                    .resolve_bound_todo(&binding)
                    .status()
                    .is_some_and(|status| status != TodoStatus::Done);
            let updated = state.todo.set_bound_status(&binding, todo_status);
            if updated.is_empty() {
                return false;
            }
            if prev_non_done {
                state.run_stats.todos_completed += updated.len();
            }
            for record in updated {
                state.effects.push(Effect::SaveTodo { record });
            }
            // 同步可能绑定到同一 Todo 的其他 Page。
            sync_all_bound_pages_from_todos(state);
            true
        }
        (None, Some(_)) => {
            let Some(todo_status) = state.todo.resolve_bound_todo(&binding).status() else {
                return false;
            };
            state
                .prompt
                .set_first_template_status(todo_status_to_template(todo_status))
        }
        _ => false,
    }
}

/// 撤销/重做恢复编辑器快照后，若当前页已绑定 Todo 且正文仍存在闭合 `&&&` 块，
/// 保持块状态与绑定 Todo 当前状态对齐（不反向改写 Todo）。
pub(crate) fn sync_bound_todo_for_undo(state: &mut AppState) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    if state.prompt.first_template_status().is_none() {
        return false;
    }
    let Some(todo_status) = state.todo.resolve_bound_todo(&binding).status() else {
        return false;
    };
    state
        .prompt
        .set_first_template_status(todo_status_to_template(todo_status))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum TreeScope {
    Repo(PathBuf),
    Workspace(usize),
}

fn tree_scope(state: &AppState, workspace: usize) -> TreeScope {
    match state.workspaces[workspace].repo_key() {
        Some(repo) => TreeScope::Repo(repo.to_path_buf()),
        None => TreeScope::Workspace(workspace),
    }
}

/// 将已保存页的最新正文同步到同 `repo_key` 的其余工作区内存树与干净停泊缓冲。
fn propagate_saved_page_to_repo_peers(
    state: &mut AppState,
    source_ws: usize,
    repo_key: &Path,
    item_id: i64,
    page_id: i64,
    content: &str,
    now: i64,
) {
    let prompt_ws = state.prompt_workspace();
    for (idx, ws) in state.workspaces.iter_mut().enumerate() {
        if idx == source_ws || ws.repo_key() != Some(repo_key) {
            continue;
        }
        if let Some(page) = ws
            .prompt_panel
            .tree
            .item_mut(item_id)
            .and_then(|item| item.page_mut(PromptPageId::Saved(page_id)))
        {
            page.content = content.to_string();
            page.touch(now);
        }
        let editing_same_page = ws.prompt_panel.editing == Some(PromptEditing::Item(item_id))
            && ws
                .prompt_panel
                .tree
                .item(item_id)
                .is_some_and(|item| item.active_page == PromptPageId::Saved(page_id));
        if idx != prompt_ws
            && editing_same_page
            && let Some(draft) = ws.prompt.as_mut()
            && draft.editor.is_saved()
            && draft.editor.text() != content
        {
            draft.editor.replace_text_preserving_view(content);
            draft.editor.mark_saved();
        }
    }
}

/// Todo 状态变更或加载后，将其状态同步到所有已绑定该 Todo 的 Prompt 页。
pub(crate) fn sync_all_bound_pages_from_todos(state: &mut AppState) -> bool {
    let prompt_ws = state.prompt_workspace();
    let ws_count = state.workspaces.len();
    let mut any_changed = false;
    let mut handled_saved: HashSet<(TreeScope, i64, i64)> = HashSet::new();
    let mut handled_temps: HashSet<(usize, u64, PromptPageId)> = HashSet::new();

    // 1. 先同步各工作区被编辑器持有的活跃页（优先当前显示的 `prompt_ws`，再处理停泊工作区），
    // 并按 `TreeScope + (item_id, page_id)` 去重与同步同 `repo_key` 对等树。
    let mut order: Vec<usize> = Vec::with_capacity(ws_count);
    if prompt_ws < ws_count {
        order.push(prompt_ws);
    }
    for w in 0..ws_count {
        if w != prompt_ws {
            order.push(w);
        }
    }

    for w in order {
        let (editing, active_page, mode, workspace_key, repo_key) = {
            let ws = &state.workspaces[w];
            let active_page = match ws.prompt_panel.editing {
                Some(PromptEditing::Item(id)) => {
                    ws.prompt_panel.tree.item(id).map(|item| item.active_page)
                }
                Some(PromptEditing::Temp(id)) => {
                    ws.prompt_panel.temp(id).map(|temp| temp.active_page)
                }
                None => None,
            };
            (
                ws.prompt_panel.editing,
                active_page,
                ws.prompt_panel.mode,
                ws.persistence_key().map(PathBuf::from),
                ws.repo_key().map(PathBuf::from),
            )
        };
        if mode == PromptMode::Tree {
            continue;
        }
        let Some(target_editing) = editing else {
            continue;
        };
        let Some(target_page) = active_page else {
            continue;
        };
        let binding = match target_editing {
            PromptEditing::Item(id) => state.workspaces[w]
                .prompt_panel
                .tree
                .item(id)
                .and_then(|item| item.page(target_page))
                .and_then(|page| page.todo_binding.clone()),
            PromptEditing::Temp(id) => state.workspaces[w]
                .prompt_panel
                .temp(id)
                .and_then(|temp| temp.pages.iter().find(|page| page.id == target_page))
                .and_then(|page| page.todo_binding.clone()),
        };
        let Some(binding) = binding else {
            continue;
        };
        let Some(todo_status) = state.todo.resolve_bound_todo(&binding).status() else {
            continue;
        };
        let target_template = todo_status_to_template(todo_status);
        let scope = tree_scope(state, w);

        if let PromptEditing::Item(item_id) = target_editing
            && let PromptPageId::Saved(page_id) = target_page
            && handled_saved.contains(&(scope.clone(), item_id, page_id))
        {
            continue;
        }

        if w == prompt_ws {
            if state.prompt.set_first_template_status(target_template) {
                super::commit_prompt_buffer(state, w);
                any_changed = true;
                match target_editing {
                    PromptEditing::Item(item_id) => {
                        if let PromptPageId::Saved(page_id) = target_page {
                            handled_saved.insert((scope, item_id, page_id));
                            if let Some(repo) = repo_key.as_deref()
                                && let Some(content) = state.workspaces[w]
                                    .prompt_panel
                                    .tree
                                    .item(item_id)
                                    .and_then(|item| item.page(target_page))
                                    .map(|page| page.content.clone())
                            {
                                let now = crate::platform::current_unix_secs();
                                propagate_saved_page_to_repo_peers(
                                    state, w, repo, item_id, page_id, &content, now,
                                );
                            }
                        }
                    }
                    PromptEditing::Temp(temp_id) => {
                        handled_temps.insert((w, temp_id, target_page));
                    }
                }
            } else if !state.prompt.is_saved() {
                // 活跃编辑器存在未保存修改（且已含目标状态或无闭合块），禁止 Step 2 用树内旧正文覆盖。
                match target_editing {
                    PromptEditing::Item(item_id) => {
                        if let PromptPageId::Saved(page_id) = target_page {
                            handled_saved.insert((scope, item_id, page_id));
                        }
                    }
                    PromptEditing::Temp(temp_id) => {
                        handled_temps.insert((w, temp_id, target_page));
                    }
                }
            }
        } else {
            let synced_or_dirty = if let Some(draft) = state.workspaces[w].prompt.as_mut() {
                if draft.editor.set_first_template_status(target_template) {
                    let content = draft.editor.text().to_string();
                    let prompt_id = draft.editor.id();
                    let revision = draft.editor.revision();
                    let now = crate::platform::current_unix_secs();
                    match target_editing {
                        PromptEditing::Item(item_id) => {
                            if let Some(page) = state.workspaces[w]
                                .prompt_panel
                                .tree
                                .item_mut(item_id)
                                .and_then(|item| item.page_mut(target_page))
                            {
                                page.content.clone_from(&content);
                                page.touch(now);
                                if let PromptPageId::Saved(page_id) = page.id {
                                    handled_saved.insert((scope.clone(), item_id, page_id));
                                    if let Some(ref workspace_path) = workspace_key {
                                        state.workspaces[w]
                                            .prompt_panel
                                            .mark_page_pending(item_id, page_id);
                                        state.effects.push(Effect::SavePromptContent {
                                            workspace: workspace_path.clone(),
                                            id: item_id,
                                            page_id,
                                            content: content.clone(),
                                            prompt: prompt_id,
                                            revision,
                                        });
                                    }
                                    if let Some(repo) = repo_key.as_deref() {
                                        propagate_saved_page_to_repo_peers(
                                            state, w, repo, item_id, page_id, &content, now,
                                        );
                                    }
                                }
                            }
                        }
                        PromptEditing::Temp(temp_id) => {
                            if let Some(page) = state.workspaces[w]
                                .prompt_panel
                                .temp_mut(temp_id)
                                .and_then(|temp| temp.page_mut(target_page))
                            {
                                page.content = content;
                            }
                            handled_temps.insert((w, temp_id, target_page));
                        }
                    }
                    any_changed = true;
                    true
                } else {
                    !draft.editor.is_saved()
                }
            } else {
                false
            };
            if synced_or_dirty {
                match target_editing {
                    PromptEditing::Item(item_id) => {
                        if let PromptPageId::Saved(page_id) = target_page {
                            handled_saved.insert((scope, item_id, page_id));
                        }
                    }
                    PromptEditing::Temp(temp_id) => {
                        handled_temps.insert((w, temp_id, target_page));
                    }
                }
            }
        }
    }

    // 2. 同步树与临时页集合中其余所有已绑定页（按 `TreeScope + (item_id, page_id)` 去重）。
    for w in 0..ws_count {
        let (scope, workspace_key, repo_key) = {
            let ws = &state.workspaces[w];
            (
                tree_scope(state, w),
                ws.persistence_key().map(PathBuf::from),
                ws.repo_key().map(PathBuf::from),
            )
        };
        let mut saved_updates: Vec<(i64, i64, String)> = Vec::new();
        let mut temp_updates: Vec<(u64, PromptPageId, String)> = Vec::new();
        {
            let ws = &state.workspaces[w];
            for item in ws.prompt_panel.tree.items() {
                for page in &item.pages {
                    let Some(saved_page_id) = page.id.saved() else {
                        continue;
                    };
                    if handled_saved.contains(&(scope.clone(), item.id, saved_page_id)) {
                        continue;
                    }
                    let Some(ref binding) = page.todo_binding else {
                        continue;
                    };
                    let Some(todo_status) = state.todo.resolve_bound_todo(binding).status() else {
                        continue;
                    };
                    let target = todo_status_to_template(todo_status);
                    if let Some(updated) =
                        markdown::set_first_closed_template_status(&page.content, target)
                    {
                        saved_updates.push((item.id, saved_page_id, updated));
                    }
                }
            }
            for temp in ws.prompt_panel.temps() {
                for page in &temp.pages {
                    if handled_temps.contains(&(w, temp.id, page.id)) {
                        continue;
                    }
                    let Some(ref binding) = page.todo_binding else {
                        continue;
                    };
                    let Some(todo_status) = state.todo.resolve_bound_todo(binding).status() else {
                        continue;
                    };
                    let target = todo_status_to_template(todo_status);
                    if let Some(updated) =
                        markdown::set_first_closed_template_status(&page.content, target)
                    {
                        temp_updates.push((temp.id, page.id, updated));
                    }
                }
            }
        }

        if saved_updates.is_empty() && temp_updates.is_empty() {
            continue;
        }
        let now = crate::platform::current_unix_secs();
        let prompt_pane_id = state.prompt.id();
        for (item_id, saved_page_id, updated) in saved_updates {
            if !handled_saved.insert((scope.clone(), item_id, saved_page_id)) {
                continue;
            }
            if let Some(page) = state.workspaces[w]
                .prompt_panel
                .tree
                .item_mut(item_id)
                .and_then(|item| item.page_mut(PromptPageId::Saved(saved_page_id)))
            {
                page.content.clone_from(&updated);
                page.touch(now);
                any_changed = true;
                if let Some(ref workspace_path) = workspace_key {
                    state.workspaces[w]
                        .prompt_panel
                        .mark_page_pending(item_id, saved_page_id);
                    state.effects.push(Effect::SavePromptContent {
                        workspace: workspace_path.clone(),
                        id: item_id,
                        page_id: saved_page_id,
                        content: updated.clone(),
                        prompt: prompt_pane_id,
                        revision: 0,
                    });
                }
                if let Some(repo) = repo_key.as_deref() {
                    propagate_saved_page_to_repo_peers(
                        state,
                        w,
                        repo,
                        item_id,
                        saved_page_id,
                        &updated,
                        now,
                    );
                }
            }
        }
        for (temp_id, page_id, updated) in temp_updates {
            if let Some(page) = state.workspaces[w]
                .prompt_panel
                .temp_mut(temp_id)
                .and_then(|temp| temp.page_mut(page_id))
            {
                page.content = updated;
                any_changed = true;
            }
        }
    }

    any_changed
}

/// 滚轮滚动 Prompt 底部 Todo 栏；边界钳制，返回是否变化。
pub fn scroll_prompt_todo(
    state: &mut AppState,
    delta: isize,
    visible: usize,
    total: usize,
) -> bool {
    let visible = visible.max(1);
    let max_scroll = total.saturating_sub(visible);
    let workspace = state.prompt_workspace();
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let current = ws.prompt_panel.todo_scroll.min(max_scroll);
    let next = (current as isize + delta).clamp(0, max_scroll as isize) as usize;
    if next == ws.prompt_panel.todo_scroll {
        return false;
    }
    ws.prompt_panel.todo_scroll = next;
    true
}

/// 直接设置 Prompt 底部 Todo 栏滚动偏移（滚动条点击/拖拽）。
pub fn set_prompt_todo_scroll(
    state: &mut AppState,
    offset: usize,
    visible: usize,
    total: usize,
) -> bool {
    let visible = visible.max(1);
    let max_scroll = total.saturating_sub(visible);
    let next = offset.min(max_scroll);
    let workspace = state.prompt_workspace();
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    if ws.prompt_panel.todo_scroll == next {
        return false;
    }
    ws.prompt_panel.todo_scroll = next;
    true
}

/// 当前有效的 Prompt 底部 Todo 栏正文选区。
///
/// 仅在编辑视图、右栏未折叠、Todo 栏展开，且选区登记的绑定仍是当前编辑页绑定的 Todo 时有效；
/// 切换页/条目/视图模式/工作区或换绑后，旧选区自动失效，不会被画到别的 Todo 正文上。
pub fn active_prompt_todo_selection(state: &AppState) -> Option<&TodoBarSelection> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let panel = &state.prompt_owner().prompt_panel;
    if panel.mode != PromptMode::Editor || panel.todo_collapsed {
        return None;
    }
    let selection = state.prompt_todo_selection.as_ref()?;
    let binding = current_editing_page_todo_binding(state)?;
    (selection.binding() == &binding).then_some(selection)
}

/// 按选区粒度（单字 / 双击选词 / 三击选逻辑行）在 Prompt 底部 Todo 栏开始正文选区；无有效绑定时不登记。
pub fn begin_prompt_todo_selection_range(
    state: &mut AppState,
    start: TodoTextPos,
    end: TodoTextPos,
    unit: crate::app::selection::SelectionUnit,
) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    state.prompt_todo_selection = Some(TodoBarSelection::begin_range(binding, start, end, unit));
    true
}

/// 以按下点开始一次 Prompt 底部 Todo 栏正文拖选；无有效绑定时不登记。
pub fn begin_prompt_todo_selection(state: &mut AppState, pos: TodoTextPos) -> bool {
    begin_prompt_todo_selection_range(
        state,
        pos,
        pos,
        crate::app::selection::SelectionUnit::Character,
    )
}

/// 当前显示中 Prompt 所属工作区对应的 Todo 作用域；无路径绑定时返回 None。
fn current_prompt_workspace_scope(state: &AppState) -> Option<TodoScope> {
    state
        .workspaces
        .get(state.prompt_workspace())
        .and_then(|ws| ws.repo_key())
        .map(|p| TodoScope::Workspace(p.to_path_buf()))
}

/// 当前 Prompt 所属工作区是否未绑定或今日待办列表为空。
fn current_prompt_workspace_todos_empty(state: &AppState) -> bool {
    match current_prompt_workspace_scope(state) {
        Some(scope) => state.todo.bind_candidates_for_scope(&scope).is_empty(),
        None => true,
    }
}

fn todo_candidate_bind_state(
    state: &AppState,
    candidate: &crate::app::state::todo::TodoBindCandidate,
    current_page_binding: Option<&PromptTodoBinding>,
) -> TodoBindState {
    if current_page_binding
        .is_some_and(|binding| state.binding_matches_candidate(candidate, binding))
    {
        TodoBindState::BoundCurrent
    } else if state.is_todo_candidate_bound(candidate) {
        TodoBindState::BoundOther
    } else {
        TodoBindState::Unbound
    }
}

fn build_todo_chooser_items_for_tab(
    state: &AppState,
    tab: TodoChooserTab,
    query: &str,
) -> Vec<SlashItem> {
    let bound = current_editing_page_todo_binding(state);
    let candidates = match tab {
        TodoChooserTab::Global => state.todo.bind_candidates_for_scope(&TodoScope::Global),
        TodoChooserTab::Workspace => match current_prompt_workspace_scope(state) {
            Some(scope) => state.todo.bind_candidates_for_scope(&scope),
            None => Vec::new(),
        },
    };
    let has_query = !query.trim().is_empty();
    let mut scored = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        let Some(score) = candidate.fuzzy_score(query) else {
            continue;
        };
        let target_binding = candidate.binding();
        let bind_state = todo_candidate_bind_state(state, candidate, bound.as_ref());
        scored.push((
            score,
            index,
            SlashItem::todo_entry(TodoChooserEntry {
                binding: target_binding,
                status: candidate.status(),
                priority: candidate.priority(),
                members: candidate
                    .member_entries()
                    .into_iter()
                    .map(|(priority, text)| TodoChooserMember { priority, text })
                    .collect(),
                bind_state,
            }),
        ));
    }
    if has_query {
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    }
    let mut items: Vec<SlashItem> = scored.into_iter().map(|(_, _, item)| item).collect();
    if items.is_empty() {
        let placeholder = if candidates.is_empty() {
            text::SLASH_TODO_EMPTY
        } else {
            text::SLASH_TODO_NO_MATCH
        };
        items.push(SlashItem::todo_placeholder(placeholder));
    }
    items
}

#[cfg(test)]
mod tests;
