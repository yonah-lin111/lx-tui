//! Todo 绑定 Prompt 的动作层：`Open prompt` 跨工作区定位、`Unbind prompt` 全量解绑与延迟打开。

use std::path::PathBuf;
use std::time::Instant;

use crate::app::effects::Effect;
use crate::app::prompt::PromptPageId;
use crate::app::state::todo::TodoPromptTarget;
use crate::app::state::{AppState, PendingTodoPromptOpen, RightTab};
use crate::app::toast::{Toast, ToastKind};
use crate::db::PromptTodoBinding;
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
    let (changed, _) = state.clear_prompt_bindings_for_targets(&targets, None, None);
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

struct SavedBindingTarget {
    effect_workspace: PathBuf,
    snapshot_key: PathBuf,
    prompt_id: i64,
    page_id: i64,
}

struct BoundPromptCandidate {
    updated_at: i64,
    page_order: i128,
    binding: PromptTodoBinding,
    saved: Option<SavedBindingTarget>,
    temp: Option<(usize, u64, u64)>,
}

/// 合并 Todo 后收敛新聚合组等价类内的 Prompt 绑定：
/// 按 `updated_at DESC, page_id DESC` 保留最新一页，其余页静默清空并落库。
pub(super) fn converge_prompt_bindings_for_group(state: &mut AppState, group_id: &str) -> bool {
    let targets = state
        .todo
        .binding_targets_for_binding(&PromptTodoBinding::Group(group_id.to_string()));
    if targets.len() <= 1 {
        return false;
    }
    let mut candidates = Vec::new();
    let mut seen_saved_pages = Vec::new();
    for (workspace_index, workspace) in state.workspaces.iter().enumerate() {
        let persistence_key = workspace
            .persistence_key()
            .or_else(|| workspace.repo_key())
            .map(PathBuf::from);
        let snapshot_key = workspace
            .repo_key()
            .or_else(|| workspace.persistence_key())
            .map(PathBuf::from);
        let (Some(effect_workspace), Some(snapshot_key)) = (persistence_key, snapshot_key) else {
            continue;
        };
        for item in workspace.prompt_panel.tree.items() {
            for page in &item.pages {
                let Some(page_id) = page.id.saved() else {
                    continue;
                };
                let Some(binding) = page
                    .todo_binding
                    .as_ref()
                    .filter(|binding| targets.contains(binding))
                else {
                    continue;
                };
                seen_saved_pages.push(page_id);
                candidates.push(BoundPromptCandidate {
                    updated_at: page.updated_at,
                    page_order: i128::from(page_id),
                    binding: binding.clone(),
                    saved: Some(SavedBindingTarget {
                        effect_workspace: effect_workspace.clone(),
                        snapshot_key: snapshot_key.clone(),
                        prompt_id: item.id,
                        page_id,
                    }),
                    temp: None,
                });
            }
        }
        for temp in workspace.prompt_panel.temps() {
            for page in &temp.pages {
                let PromptPageId::Temp(page_id) = page.id else {
                    continue;
                };
                let Some(binding) = page
                    .todo_binding
                    .as_ref()
                    .filter(|binding| targets.contains(binding))
                else {
                    continue;
                };
                candidates.push(BoundPromptCandidate {
                    updated_at: page.updated_at,
                    page_order: i128::from(page_id),
                    binding: binding.clone(),
                    saved: None,
                    temp: Some((workspace_index, temp.id, page_id)),
                });
            }
        }
    }
    for entry in state.todo.saved_prompt_bindings() {
        if seen_saved_pages.contains(&entry.page_id) || !targets.contains(&entry.binding) {
            continue;
        }
        candidates.push(BoundPromptCandidate {
            updated_at: entry.updated_at,
            page_order: i128::from(entry.page_id),
            binding: entry.binding.clone(),
            saved: Some(SavedBindingTarget {
                effect_workspace: entry.workspace_path.clone(),
                snapshot_key: entry.workspace_path.clone(),
                prompt_id: entry.prompt_id,
                page_id: entry.page_id,
            }),
            temp: None,
        });
    }
    if candidates.len() <= 1 {
        return false;
    }
    candidates.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.page_order.cmp(&left.page_order))
    });
    let winner = candidates.remove(0);
    let keep_saved_page = winner.saved.as_ref().map(|saved| saved.page_id);
    let keep_temp = winner.temp;
    let (mut changed, cleared_saved) =
        state.clear_prompt_bindings_for_targets(&targets, keep_saved_page, keep_temp);
    state
        .todo
        .remove_saved_prompt_bindings_for_targets_except(&targets, keep_saved_page);
    if !cleared_saved.is_empty() {
        changed = true;
    }
    if let Some(saved) = winner.saved {
        state.todo.set_saved_prompt_binding(
            saved.snapshot_key.clone(),
            saved.prompt_id,
            saved.page_id,
            Some(winner.binding.clone()),
            crate::platform::current_unix_secs(),
        );
        state.effects.push(Effect::SetPromptPageTodoBinding {
            workspace: saved.effect_workspace,
            prompt_id: saved.prompt_id,
            page_id: saved.page_id,
            binding: Some(winner.binding),
        });
        changed = true;
    } else if winner.temp.is_some() {
        state
            .effects
            .push(Effect::UnbindAllPromptTodoPages { targets });
        changed = true;
    }
    if changed {
        state.prompt_todo_selection = None;
        state.prompt_resize_pending = true;
        crate::app::update::sync_prompt_todo_bound_flag(state);
    }
    changed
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
