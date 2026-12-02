//! Todo 移动模态弹窗：构建目标列表、搜索与单条/整组模式切换、滚动与确认迁移。

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::actions::OverlayKey;
use crate::app::effects::Effect;
use crate::app::overlay::{MoveTodoDialog, MoveTodoMode, MoveTodoTarget, Overlay};
use crate::app::state::todo::TodoScope;
use crate::app::state::{AppState, is_remote_workspace_key};
use crate::app::toast::{Toast, ToastKind};

use super::commit_todo_edit;
use super::scope::{history_entry_label, history_entry_repo_key, remote_scope_label};

/// 收集可移动的目标作用域列表：
/// 1. `Global` 置顶（当源作用域不是 `Global` 时）；
/// 2. 侧栏全部已打开工作区（按 `repo_key` 去重，排除 `source_scope`）；
/// 3. `workspace_history` 中未打开的历史工作区（按 `repo_key` 去重，`closed = true`）；
/// 4. 数据库计数中残留的未打开工作区作用域（兜底已删历史但仍留有 Todo 的作用域）。
pub fn build_move_todo_targets(state: &AppState, source_scope: &TodoScope) -> Vec<MoveTodoTarget> {
    let mut targets = Vec::new();
    let mut seen_keys: HashSet<PathBuf> = HashSet::new();

    if !source_scope.is_global() {
        targets.push(MoveTodoTarget {
            scope: TodoScope::Global,
            label: crate::ui::text::TODO_SCOPE_GLOBAL.to_string(),
            closed: false,
            is_remote: false,
        });
    }
    if let TodoScope::Workspace(source_path) = source_scope {
        seen_keys.insert(source_path.clone());
    }

    for workspace in &state.workspaces {
        let Some(key) = workspace.repo_key() else {
            continue;
        };
        let key_buf = key.to_path_buf();
        if !seen_keys.insert(key_buf.clone()) {
            continue;
        }
        let label = super::scope::workspace_scope_label(workspace);
        targets.push(MoveTodoTarget {
            scope: TodoScope::Workspace(key_buf),
            label,
            closed: false,
            is_remote: workspace.is_remote(),
        });
    }

    for entry in &state.workspace_history.entries {
        let key = history_entry_repo_key(entry);
        let key_buf = key.to_path_buf();
        if !seen_keys.insert(key_buf.clone()) {
            continue;
        }
        let label = history_entry_label(state, entry, &key_buf);
        targets.push(MoveTodoTarget {
            scope: TodoScope::Workspace(key_buf),
            label,
            closed: true,
            is_remote: entry.is_remote(),
        });
    }

    for scope in state.todo.scope_counts().keys() {
        if let TodoScope::Workspace(path) = scope
            && seen_keys.insert(path.clone())
        {
            targets.push(MoveTodoTarget {
                scope: scope.clone(),
                label: remote_scope_label(state, path),
                closed: true,
                is_remote: is_remote_workspace_key(path),
            });
        }
    }

    targets
}

/// 打开 Move todo 模态弹窗：先提交在途编辑，收集候选作用域并检测聚合组归属；
/// 若工作区历史尚未加载则顺带派发 `Effect::LoadWorkspaceHistory`。
pub fn open_move_todo_dialog(state: &mut AppState, todo_id: String) -> bool {
    commit_todo_edit(state);
    state.todo_drag = None;
    state.todo_row_click = None;
    state.todo_hover = None;
    let Some(source_scope) = state.todo.scope_of_id(&todo_id) else {
        return false;
    };
    let group = state.todo.group_info_for_id(&todo_id);
    let source_label = super::scope::todo_scope_label(state, &source_scope);
    let targets = build_move_todo_targets(state, &source_scope);
    state.overlay = Some(Overlay::MoveTodo(MoveTodoDialog::new(
        todo_id,
        source_scope,
        source_label,
        group,
        targets,
    )));
    if !state.workspace_history.loaded {
        state.effects.push(Effect::LoadWorkspaceHistory);
    }
    true
}

/// 异步历史记录回流时刷新打开中的 Move todo 弹窗候选列表，尽量保持原选中目标与搜索/模式状态。
pub fn refresh_move_todo_targets(state: &mut AppState) -> bool {
    let (source_scope, prev_selected_scope) = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            return false;
        };
        (
            dialog.source_scope.clone(),
            dialog.selected_target().map(|target| target.scope.clone()),
        )
    };
    let new_source_label = super::scope::todo_scope_label(state, &source_scope);
    let new_targets = build_move_todo_targets(state, &source_scope);
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let label_changed = dialog.source_label != new_source_label;
    if label_changed {
        dialog.source_label = new_source_label;
    }
    if dialog.targets == new_targets {
        return label_changed;
    }
    dialog.targets = new_targets;
    let filtered = dialog.filtered_indices();
    if let Some(prev_scope) = prev_selected_scope
        && let Some(pos) = filtered.iter().position(|&idx| {
            dialog
                .targets
                .get(idx)
                .is_some_and(|target| target.scope == prev_scope)
        })
    {
        dialog.selected = pos;
    } else if filtered.is_empty() {
        dialog.selected = 0;
    } else {
        dialog.selected = dialog.selected.min(filtered.len() - 1);
    }
    dialog.viewport = None;
    dialog.scroll_drag = None;
    dialog.last_click = None;
    true
}

/// 切换单条/整组移动模式；独立条目无操作。
pub fn toggle_move_todo_mode(state: &mut AppState) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.group.is_none() {
        return false;
    }
    dialog.mode = dialog.mode.toggle();
    true
}

/// 显式设定单条/整组移动模式；独立条目或目标未变时返回 false。
pub fn set_move_todo_mode(state: &mut AppState, mode: MoveTodoMode) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    if dialog.group.is_none() || dialog.mode == mode {
        return false;
    }
    dialog.mode = mode;
    true
}

/// 上下移动目标候选高亮（按搜索过滤后的列表）。
pub fn move_move_todo_selection(state: &mut AppState, delta: isize) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.move_selection(delta)
}

/// 点选目标候选某一行；越界返回 false。
pub fn set_move_todo_selection(state: &mut AppState, index: usize) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.select(index)
}

/// 弹窗行双击判定：同一行在时间窗口内第二次点击返回 true 并清空记录。
pub fn move_todo_double_click(state: &mut AppState, index: usize, now: Instant) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    let double = dialog.last_click.is_some_and(|(last, at)| {
        last == index
            && now.saturating_duration_since(at) <= crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW
    });
    dialog.last_click = if double { None } else { Some((index, now)) };
    double
}

/// 滚轮滚动 Move todo 弹窗候选视口；返回是否变化。
pub fn scroll_move_todo(state: &mut AppState, delta: isize, start: usize, visible: usize) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.scroll_viewport(delta, start, visible)
}

/// 直接设置 Move todo 弹窗列表视口起点；返回是否变化。
pub fn set_move_todo_viewport(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
        return false;
    };
    dialog.set_viewport(offset, visible)
}

/// Move todo 弹窗键盘处理：`Esc` 优先清选区再关闭、`↑/↓` 移动、`Tab` 切模式、`Enter` 确认、其余编辑搜索词。
pub fn apply_move_todo_key(state: &mut AppState, key: OverlayKey) {
    match key {
        OverlayKey::Esc => {
            if let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut()
                && dialog.query.has_selection()
            {
                dialog.query.clear_selection();
                return;
            }
            super::super::menu::close_overlay(state);
        }
        OverlayKey::Up => {
            move_move_todo_selection(state, -1);
        }
        OverlayKey::Down => {
            move_move_todo_selection(state, 1);
        }
        OverlayKey::Tab => {
            toggle_move_todo_mode(state);
        }
        OverlayKey::Enter => {
            confirm_move_todo(state);
        }
        _ => {
            let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_mut() else {
                return;
            };
            let before = dialog.query.text().to_string();
            if dialog.query.apply_edit_key(key) && dialog.query.text() != before {
                dialog.normalize_selection();
            }
        }
    }
}

/// 确认移动当前选中目标：更新内存状态、派发落库 Effect、同步 Prompt 绑定页、关闭弹窗并在右侧面板展示 Toast。
pub fn confirm_move_todo(state: &mut AppState) -> bool {
    let (todo_id, mode, target_scope, target_label) = {
        let Some(Overlay::MoveTodo(dialog)) = state.overlay.as_ref() else {
            return false;
        };
        let Some(target) = dialog.selected_target() else {
            return false;
        };
        (
            dialog.todo_id.clone(),
            dialog.mode,
            target.scope.clone(),
            target.label.clone(),
        )
    };

    let (ids, detach_group) = match mode {
        MoveTodoMode::SingleItem => (vec![todo_id], true),
        MoveTodoMode::EntireGroup => (state.todo.group_member_ids_for_id(&todo_id), false),
    };
    if ids.is_empty() {
        return false;
    }

    let moved = state
        .todo
        .move_items_to_scope(&ids, &target_scope, detach_group);
    if moved == 0 {
        return false;
    }
    state.effects.push(Effect::MoveTodosToScope {
        ids,
        target_workspace_key: target_scope.to_db_key(),
        detach_group,
    });
    crate::app::update::sync_all_bound_pages_from_todos(state);
    state.overlay = None;
    state.todo_row_click = None;
    state.todo_hover = None;
    state.todo_drag = None;

    let message = if moved == 1 {
        crate::ui::text::todo_moved_single_toast(&target_label)
    } else {
        crate::ui::text::todo_moved_group_toast(moved, &target_label)
    };
    let anchor = Some(state.prompt.id());
    crate::app::update::show_toast_at(
        state,
        anchor,
        Toast::new(ToastKind::Default, message, anchor, Instant::now()),
    );
    true
}

#[cfg(test)]
mod tests;
