//! Todo 绑定 Prompt 的动作层：`Open prompt` 跨工作区定位、`Unbind prompt` 全量解绑与延迟打开。

use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::state::todo::TodoPromptTarget;
use crate::app::state::{AppState, PendingTodoPromptOpen, RightTab};
use crate::app::toast::{Toast, ToastKind};
use crate::ui::text;

use super::super::{
    open_prompt_item_page, open_prompt_temp_page, release_prompt_pin, switch_workspace,
};

/// 打开 Todo 绑定的最佳 Prompt 页：切换工作区、展开右栏、精确定位条目与页并聚焦。
pub fn open_todo_prompt(state: &mut AppState, id: &str) -> bool {
    let Some(record) = state.todo.record_by_id(id).cloned() else {
        return false;
    };
    let Some(target) = state.todo_prompt_target(&record) else {
        return false;
    };
    open_target(state, target)
}

/// 执行已解析的打开目标。
fn open_target(state: &mut AppState, target: TodoPromptTarget) -> bool {
    state.pending_todo_prompt_open = None;
    match target {
        TodoPromptTarget::Temp {
            workspace,
            temp_id,
            page_id,
        } => {
            if !prepare_workspace(state, workspace) {
                return false;
            }
            if open_prompt_temp_page(state, workspace, temp_id, page_id) {
                focus_prompt_tab(state);
                true
            } else {
                notify_prompt_unavailable(state);
                false
            }
        }
        TodoPromptTarget::Saved {
            workspace: Some(workspace),
            prompt_id,
            page_id,
            loaded,
            ..
        } => {
            if !prepare_workspace(state, workspace) {
                return false;
            }
            if !loaded {
                // 树尚未载入：登记延迟打开，由持久化 pump 在载入后执行。
                state.pending_todo_prompt_open = Some(PendingTodoPromptOpen {
                    workspace,
                    prompt_id,
                    page_id,
                });
                focus_prompt_tab(state);
                return true;
            }
            if open_prompt_item_page(state, workspace, prompt_id, page_id) {
                focus_prompt_tab(state);
                true
            } else {
                notify_prompt_unavailable(state);
                false
            }
        }
        TodoPromptTarget::Saved {
            workspace: None, ..
        } => {
            notify_prompt_workspace_closed(state);
            false
        }
    }
}

/// 持久化 pump 回调：目标工作区树载入后执行延迟的 `Open prompt`；返回是否有变化。
pub fn apply_pending_todo_prompt_open(state: &mut AppState) -> bool {
    let Some(pending) = state.pending_todo_prompt_open.clone() else {
        return false;
    };
    if state.prompt_workspace() != pending.workspace {
        state.pending_todo_prompt_open = None;
        return false;
    }
    let ready = state
        .workspaces
        .get(pending.workspace)
        .is_some_and(|workspace| {
            workspace.prompt_panel.loaded
                && workspace.prompt_panel.loaded_key.as_deref() == workspace.repo_key()
        });
    if !ready {
        return false;
    }
    state.pending_todo_prompt_open = None;
    if open_prompt_item_page(state, pending.workspace, pending.prompt_id, pending.page_id) {
        focus_prompt_tab(state);
        true
    } else {
        notify_prompt_unavailable(state);
        true
    }
}

/// 解绑该 Todo（或其聚合组全体成员）的全部 Prompt 页绑定。
///
/// 已载入工作区树与临时页立即清除，数据库快照同步移除，并登记跨工作区批量解绑效应。
pub fn unbind_todo_prompt(state: &mut AppState, id: &str) -> bool {
    let Some(record) = state.todo.record_by_id(id).cloned() else {
        return false;
    };
    let targets = state.todo.binding_targets_for_record(&record);
    if targets.is_empty() {
        return false;
    }
    let indexed = state
        .todo
        .saved_prompt_bindings()
        .iter()
        .any(|entry| targets.contains(&entry.binding));
    let mut changed = false;
    for workspace in &mut state.workspaces {
        let item_ids: Vec<i64> = workspace
            .prompt_panel
            .tree
            .items()
            .iter()
            .map(|item| item.id)
            .collect();
        for item_id in item_ids {
            let Some(item) = workspace.prompt_panel.tree.item_mut(item_id) else {
                continue;
            };
            for page in &mut item.pages {
                if page
                    .todo_binding
                    .as_ref()
                    .is_some_and(|binding| targets.contains(binding))
                {
                    page.todo_binding = None;
                    changed = true;
                }
            }
        }
        let temp_ids: Vec<u64> = workspace
            .prompt_panel
            .temps()
            .iter()
            .map(|temp| temp.id)
            .collect();
        for temp_id in temp_ids {
            let Some(temp) = workspace.prompt_panel.temp_mut(temp_id) else {
                continue;
            };
            for page in &mut temp.pages {
                if page
                    .todo_binding
                    .as_ref()
                    .is_some_and(|binding| targets.contains(binding))
                {
                    page.todo_binding = None;
                    changed = true;
                }
            }
        }
    }
    if !changed && !indexed {
        return false;
    }
    state
        .todo
        .remove_saved_prompt_bindings_for_targets(&targets);
    state
        .effects
        .push(Effect::UnbindAllPromptTodoPages { targets });
    state.prompt_todo_selection = None;
    state.prompt_resize_pending = true;
    crate::app::update::sync_prompt_todo_bound_flag(state);
    true
}

/// 切换并聚焦目标工作区；钉住显示别处时先释放钉住。
fn prepare_workspace(state: &mut AppState, workspace: usize) -> bool {
    if workspace >= state.workspaces.len() {
        return false;
    }
    if state.prompt_pinned.is_some() {
        release_prompt_pin(state);
    }
    if state.active_workspace != workspace {
        switch_workspace(state, workspace);
    }
    if state.prompt_workspace() != workspace {
        return false;
    }
    state.prompt_collapsed = false;
    crate::app::update::select_right_tab(state, RightTab::Prompt);
    true
}

/// 展开并聚焦 Prompt 右栏（树未载入时也先切过去，载入后自动打开）。
fn focus_prompt_tab(state: &mut AppState) {
    state.prompt_collapsed = false;
    crate::app::update::select_right_tab(state, RightTab::Prompt);
}

fn notify_prompt_unavailable(state: &mut AppState) {
    let anchor = Some(state.prompt.id());
    crate::app::update::show_toast_at(
        state,
        anchor,
        Toast::new(
            ToastKind::Danger,
            text::TOAST_TODO_PROMPT_UNAVAILABLE,
            anchor,
            Instant::now(),
        ),
    );
}

fn notify_prompt_workspace_closed(state: &mut AppState) {
    let anchor = Some(state.prompt.id());
    crate::app::update::show_toast_at(
        state,
        anchor,
        Toast::new(
            ToastKind::Danger,
            text::TOAST_TODO_PROMPT_WORKSPACE_CLOSED,
            anchor,
            Instant::now(),
        ),
    );
}
