//! Prompt 编辑页与 Todo 绑定/解绑动作桥接（消费 `/todo` 动作与底部栏操作）。

use crate::app::effects::Effect;
use crate::app::markdown::SlashItem;
use crate::app::prompt::{PromptEditing, PromptPageId, PromptTodoAction};
use crate::app::state::AppState;
use crate::app::state::todo::TodoBindCandidate;
use crate::db::PromptTodoBinding;
use crate::db::todo::TodoStatus;
use crate::ui::text;

use super::workspace_cwd;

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

/// 消费 `Prompt` 在 `/todo` 确认或过滤后登记的动作。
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
                    binding,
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
            page.todo_binding = binding;
            true
        }
    };
    if changed {
        state.prompt_resize_pending = true;
    }
    changed
}

fn build_todo_chooser_items(state: &AppState, query: &str) -> Vec<SlashItem> {
    let bound = current_editing_page_todo_binding(state);
    let candidates = state.todo.bind_candidates();
    let mut items = Vec::new();
    let trimmed_lower = query.trim().to_ascii_lowercase();
    if bound.is_some()
        && (trimmed_lower.is_empty()
            || text::SLASH_TODO_UNBIND_LABEL
                .to_ascii_lowercase()
                .contains(&trimmed_lower))
    {
        items.push(SlashItem::todo_unbind());
    }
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
