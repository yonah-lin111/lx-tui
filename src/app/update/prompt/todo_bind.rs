//! Prompt 编辑页与 Todo 绑定/解绑动作桥接、折叠开关及双向状态同步。

use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::markdown::{self, SlashItem, TemplateStatus};
use crate::app::prompt::geometry::{body_text_rect, bound_todo_layout, prompt_body_rect};
use crate::app::prompt::{PromptEditing, PromptMode, PromptPageId, PromptTodoAction};
use crate::app::state::todo::TodoBindCandidate;
use crate::app::state::{AppState, PromptTodoHover, RightTab};
use crate::db::PromptTodoBinding;
use crate::db::todo::TodoStatus;
use crate::tiling::pane_inner_rect;
use crate::ui::text;

use super::workspace_cwd;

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
pub(crate) fn sync_prompt_todo_bound_flag(state: &mut AppState) {
    let bound = current_editing_page_todo_binding(state).is_some();
    state.prompt.set_page_todo_bound(bound);
}

/// 消费 `Prompt` 在 `/todo` 或 `/removeTodo` 确认/过滤后登记的动作。
pub fn flush_prompt_todo_action(state: &mut AppState) -> bool {
    let Some(action) = state.prompt.take_todo_action() else {
        return false;
    };
    match action {
        PromptTodoAction::RefreshChooser(query) => {
            let items = build_todo_chooser_items(state, &query);
            state.prompt.set_todo_chooser_entries(items);
            true
        }
        PromptTodoAction::SetBinding(binding) => set_current_page_todo_binding(state, binding),
    }
}

/// 更新当前编辑页的 Todo 绑定（支持 Saved 页持久化与 Temp 页纯内存更新）。
///
/// 绑定/换绑时自动展开底部 Todo 栏，并以 Todo 当前状态为准同步对齐 Page 的首个闭合 `&&&` 模板块。
pub fn set_current_page_todo_binding(
    state: &mut AppState,
    binding: Option<PromptTodoBinding>,
) -> bool {
    let workspace = state.prompt_workspace();
    let cwd = workspace_cwd(state, workspace);
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    let panel = &mut ws.prompt_panel;
    let Some(editing) = panel.editing else {
        return false;
    };
    let changed = match editing {
        PromptEditing::Item(prompt_id) => {
            let Some(item) = panel.tree.item_mut(prompt_id) else {
                return false;
            };
            let Some(page) = item.active_page_mut() else {
                return false;
            };
            if page.todo_binding == binding {
                return false;
            }
            page.todo_binding = binding.clone();
            if let PromptPageId::Saved(page_id) = page.id
                && let Some(workspace_path) = cwd
            {
                state.effects.push(Effect::SetPromptPageTodoBinding {
                    workspace: workspace_path,
                    prompt_id,
                    page_id,
                    binding: binding.clone(),
                });
            }
            true
        }
        PromptEditing::Temp(temp_id) => {
            let Some(temp) = panel.temp_mut(temp_id) else {
                return false;
            };
            let Some(page) = temp.active_page_mut() else {
                return false;
            };
            if page.todo_binding == binding {
                return false;
            }
            page.todo_binding = binding.clone();
            true
        }
    };
    if changed {
        if let Some(ws) = state.workspaces.get_mut(workspace) {
            ws.prompt_panel.todo_scroll = 0;
            if binding.is_some() {
                ws.prompt_panel.todo_collapsed = false;
            }
        }
        state.prompt_todo_hover = None;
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
    }
    changed
}

/// 切换底部固定 Todo 栏的折叠/展开态（参考左侧 Agents 分区折叠按钮 `[▼]`/`[▲]`）。
pub fn toggle_prompt_todo_collapsed(state: &mut AppState) -> bool {
    let workspace = state.prompt_workspace();
    let Some(ws) = state.workspaces.get_mut(workspace) else {
        return false;
    };
    ws.prompt_panel.todo_collapsed = !ws.prompt_panel.todo_collapsed;
    state.prompt_todo_scroll_drag = None;
    state.prompt_resize_pending = true;
    true
}

/// 点击 Prompt 底部 Todo 栏正文：切换右侧面板到 `Todo` 标签页并选中对应条目。
pub fn jump_to_current_page_bound_todo(state: &mut AppState) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    if !state.todo.jump_to_bound(&binding) {
        return false;
    }
    state.prompt_collapsed = false;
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
            let updated = state.todo.set_bound_status(&binding, todo_status);
            if updated.is_empty() {
                return false;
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

/// Todo 状态变更或加载后，将其状态同步到所有已绑定该 Todo 的 Prompt 页。
pub(crate) fn sync_all_bound_pages_from_todos(state: &mut AppState) -> bool {
    let prompt_ws = state.prompt_workspace();
    let mut any_changed = false;
    let ws_count = state.workspaces.len();

    for w in 0..ws_count {
        let mut active_editor_synced = false;
        let (editing, active_page, mode, cwd) = {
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
                ws.cwd.clone(),
            )
        };

        // 1. 先同步当前正被编辑器持有的活跃页（在 `state.prompt` 或挂起的 `ws.prompt` 中）。
        if mode != PromptMode::Tree
            && let Some(target_editing) = editing
            && let Some(target_page) = active_page
        {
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
            if let Some(binding) = binding
                && let Some(todo_status) = state.todo.resolve_bound_todo(&binding).status()
            {
                let target_template = todo_status_to_template(todo_status);
                if w == prompt_ws {
                    if state.prompt.set_first_template_status(target_template) {
                        super::commit_prompt_buffer(state, w);
                        active_editor_synced = true;
                        any_changed = true;
                    }
                } else if let Some(draft) = state.workspaces[w].prompt.as_mut()
                    && draft.editor.set_first_template_status(target_template)
                {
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
                                if let PromptPageId::Saved(page_id) = page.id
                                    && let Some(ref workspace_path) = cwd
                                {
                                    state.workspaces[w]
                                        .prompt_panel
                                        .mark_page_pending(item_id, page_id);
                                    state.effects.push(Effect::SavePromptContent {
                                        workspace: workspace_path.clone(),
                                        id: item_id,
                                        page_id,
                                        content,
                                        prompt: prompt_id,
                                        revision,
                                    });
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
                        }
                    }
                    active_editor_synced = true;
                    any_changed = true;
                }
            }
        }

        // 2. 同步树与临时页集合中其余所有已绑定页（先只读收集待更新项）。
        let mut saved_updates: Vec<(i64, PromptPageId, String)> = Vec::new();
        let mut temp_updates: Vec<(u64, PromptPageId, String)> = Vec::new();
        {
            let ws = &state.workspaces[w];
            for item in ws.prompt_panel.tree.items() {
                for page in &item.pages {
                    if active_editor_synced
                        && editing == Some(PromptEditing::Item(item.id))
                        && active_page == Some(page.id)
                    {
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
                        saved_updates.push((item.id, page.id, updated));
                    }
                }
            }
            for temp in ws.prompt_panel.temps() {
                for page in &temp.pages {
                    if active_editor_synced
                        && editing == Some(PromptEditing::Temp(temp.id))
                        && active_page == Some(page.id)
                    {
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
        any_changed = true;
        let now = crate::platform::current_unix_secs();
        let prompt_pane_id = state.prompt.id();
        for (item_id, page_id, updated) in saved_updates {
            if let Some(page) = state.workspaces[w]
                .prompt_panel
                .tree
                .item_mut(item_id)
                .and_then(|item| item.page_mut(page_id))
            {
                page.content.clone_from(&updated);
                page.touch(now);
                if let PromptPageId::Saved(saved_page_id) = page_id
                    && let Some(ref workspace_path) = cwd
                {
                    state.workspaces[w]
                        .prompt_panel
                        .mark_page_pending(item_id, saved_page_id);
                    state.effects.push(Effect::SavePromptContent {
                        workspace: workspace_path.clone(),
                        id: item_id,
                        page_id: saved_page_id,
                        content: updated,
                        prompt: prompt_pane_id,
                        revision: 0,
                    });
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

/// 更新 Prompt 底部 Todo 栏鼠标悬停目标；返回是否变化。
pub fn set_prompt_todo_hover(state: &mut AppState, hover: Option<PromptTodoHover>) -> bool {
    if state.prompt_todo_hover == hover {
        return false;
    }
    state.prompt_todo_hover = hover;
    true
}

fn build_todo_chooser_items(state: &AppState, query: &str) -> Vec<SlashItem> {
    let bound = current_editing_page_todo_binding(state);
    let candidates = state.todo.bind_candidates();
    let mut items = Vec::new();
    for candidate in &candidates {
        if !candidate.matches_query(query) {
            continue;
        }
        let target_binding = candidate.binding();
        let is_bound = bound.as_ref() == Some(&target_binding);
        items.push(SlashItem::todo_entry(
            candidate.summary_text(),
            todo_candidate_preview(candidate, is_bound),
            target_binding,
        ));
    }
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

fn todo_candidate_preview(candidate: &TodoBindCandidate, is_bound: bool) -> String {
    let status = match candidate.status() {
        TodoStatus::Todo => text::TODO_STATUS_TODO,
        TodoStatus::InProgress => text::TODO_STATUS_IN_PROGRESS,
        TodoStatus::Done => text::TODO_STATUS_DONE,
    };
    let prio = candidate.priority().as_str();
    let date = candidate.date();
    let base = match candidate {
        TodoBindCandidate::Item { .. } => format!("{status} {prio} · {date}"),
        TodoBindCandidate::Group { records, .. } => {
            format!("{status} {prio} · {} items · {date}", records.len())
        }
    };
    if is_bound {
        format!("{base} · bound")
    } else {
        base
    }
}

#[cfg(test)]
mod tests;
