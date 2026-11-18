//! Prompt 编辑页与 Todo 绑定/解绑动作桥接（消费 `/todo` 动作与底部栏操作）。

use ratatui::layout::Rect;

use crate::app::effects::Effect;
use crate::app::markdown::SlashItem;
use crate::app::prompt::geometry::{body_text_rect, bound_todo_layout, prompt_body_rect};
use crate::app::prompt::{PromptEditing, PromptMode, PromptPageId, PromptTodoAction};
use crate::app::state::todo::TodoBindCandidate;
use crate::app::state::{AppState, PromptTodoHover, RightTab};
use crate::db::PromptTodoBinding;
use crate::db::todo::TodoStatus;
use crate::tiling::pane_inner_rect;
use crate::ui::text;

use super::workspace_cwd;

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
        if let Some(ws) = state.workspaces.get_mut(workspace) {
            ws.prompt_panel.todo_scroll = 0;
        }
        state.prompt_todo_hover = None;
        state.prompt_todo_scroll_drag = None;
        state.prompt_resize_pending = true;
    }
    changed
}

/// 点击 Prompt 底部 Todo 栏右上角 `[x]`：解绑当前编辑页 Todo。
pub fn unbind_current_page_todo(state: &mut AppState) -> bool {
    set_current_page_todo_binding(state, None)
}

/// 点击 Prompt 底部 Todo 栏状态框 `[ ]`/`[~]`/`[x]`：原地切换单条或整组状态并落库。
pub fn toggle_current_page_bound_todo_status(state: &mut AppState) -> bool {
    let Some(binding) = current_editing_page_todo_binding(state) else {
        return false;
    };
    let updated = state.todo.cycle_bound_status(&binding);
    if updated.is_empty() {
        return false;
    }
    for record in updated {
        state.effects.push(Effect::SaveTodo { record });
    }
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
