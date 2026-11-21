//! Todo 作用域跟随工作区生命周期同步。
//!
//! 纯内存状态转换；遵循决策 D2：
//! - `FollowWorkspace`：始终同步至 `state.prompt_owner().repo_key()`（缺失则落 `Global`）；
//! - `PinnedGlobal`：保持 `Global` 不动，侧栏切工作区不强行切走；
//! - `ExplicitWorkspace(_)`：侧栏主动切工作区且未 `[pin]` 时恢复 `FollowWorkspace`，
//!   否则（如仅 git 元数据晚到刷新）保持当前显式工作区。

use crate::app::state::AppState;
use crate::app::state::todo::{TodoScope, TodoScopeMode};

use super::commit_todo_edit;

/// 计算当前显示中 Prompt 所属工作区对应的目标 Todo 作用域；无路径则落入 `Global`。
pub fn desired_workspace_scope(state: &AppState) -> TodoScope {
    state
        .workspaces
        .get(state.prompt_workspace())
        .and_then(|workspace| workspace.repo_key())
        .map(|path| TodoScope::Workspace(path.to_path_buf()))
        .unwrap_or(TodoScope::Global)
}

/// 工作区切换/创建/关闭/cwd 同步/pin 释放/git 刷新后同步 Todo 面板作用域。
///
/// 返回作用域或跟踪策略是否发生变化。
pub fn sync_todo_scope_with_workspace(state: &mut AppState, workspace_switched: bool) -> bool {
    let mut changed = false;
    match state.todo.scope_mode() {
        TodoScopeMode::PinnedGlobal => return false,
        TodoScopeMode::ExplicitWorkspace(_) => {
            if workspace_switched && state.prompt_pinned.is_none() {
                state.todo.set_scope_mode(TodoScopeMode::FollowWorkspace);
                changed = true;
            } else {
                return false;
            }
        }
        TodoScopeMode::FollowWorkspace => {}
    }

    let target = desired_workspace_scope(state);
    if target != *state.todo.active_scope() {
        changed |= commit_todo_edit(state);
        state.todo_hover = None;
        state.todo_drag = None;
        state.todo_scroll_drag = None;
        state.todo_row_click = None;
        state.todo_input_drag = false;
        changed |= state.todo.select_scope(target);
    }
    changed
}

#[cfg(test)]
mod tests;
