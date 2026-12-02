//! Todo 作用域跟随工作区生命周期同步，以及作用域列表管理视图行为。
//!
//! 纯内存状态转换；遵循决策 D2 与 D3：
//! - `FollowWorkspace`：始终同步至 `state.prompt_owner().repo_key()`（缺失则落 `Global`）；
//! - `PinnedGlobal`：保持 `Global` 不动，侧栏切工作区不强行切走；
//! - `ExplicitWorkspace(_)`：侧栏主动切工作区且未 `[pin]` 时恢复 `FollowWorkspace`，
//!   否则（如仅 git 元数据晚到刷新）保持当前显式工作区。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::overlay::{Menu, MenuCommand, Overlay, OverlayTarget};
use crate::app::state::todo::{TodoScope, TodoScopeMode, TodoScopeRow, TodoViewMode};
use crate::app::state::{
    AppState, WorkspaceHistoryEntry, is_remote_workspace_key, parse_remote_workspace_key,
};
use crate::app::toast::{Toast, ToastKind};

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
        clear_todo_transient_state(state);
        changed |= state.todo.select_scope(target);
    }
    changed
}

/// 基于内存状态构建 Todo 作用域列表行快照：
/// 1. 固定置顶 `Global`（0 条也常显）；
/// 2. 按侧栏顺序加入已打开工作区（按 `repo_key()` 去重）；
/// 3. 补齐未打开但有至少 1 条 Todo 的历史工作区（`closed = true`），先查 `workspace_history`、再兜底数据库计数中残留键；
/// 4. 按搜索框关键词对 `label` 与路径做大小写不敏感子串过滤。
pub fn build_todo_scope_rows(state: &AppState) -> Vec<TodoScopeRow> {
    let counts = state.todo.scope_counts();
    let active = state.todo.active_scope();
    let mut rows = Vec::new();
    let mut seen_keys: HashSet<PathBuf> = HashSet::new();

    let (global_open, global_total) = counts.get(&TodoScope::Global).copied().unwrap_or((0, 0));
    rows.push(TodoScopeRow {
        scope: TodoScope::Global,
        label: crate::ui::text::TODO_SCOPE_GLOBAL.to_string(),
        closed: false,
        is_remote: false,
        current: *active == TodoScope::Global,
        open_count: global_open,
        total_count: global_total,
    });

    for workspace in &state.workspaces {
        let Some(key) = workspace.repo_key() else {
            continue;
        };
        let key_buf = key.to_path_buf();
        if !seen_keys.insert(key_buf.clone()) {
            continue;
        }
        let scope = TodoScope::Workspace(key_buf.clone());
        let (open_count, total_count) = counts.get(&scope).copied().unwrap_or((0, 0));
        let label = preferred_open_workspace(state, &key_buf)
            .map_or_else(|| workspace_scope_label(workspace), workspace_scope_label);
        rows.push(TodoScopeRow {
            current: *active == scope,
            scope,
            label,
            closed: false,
            is_remote: workspace.is_remote(),
            open_count,
            total_count,
        });
    }

    for entry in &state.workspace_history.entries {
        let key = history_entry_repo_key(entry);
        if seen_keys.contains(key) {
            continue;
        }
        let key_buf = key.to_path_buf();
        let scope = TodoScope::Workspace(key_buf.clone());
        let Some(&(open_count, total_count)) = counts.get(&scope) else {
            continue;
        };
        if total_count == 0 {
            continue;
        }
        seen_keys.insert(key_buf.clone());
        let preferred = preferred_history_entry(state, &key_buf).unwrap_or(entry);
        let label = history_entry_label(state, preferred, &key_buf);
        rows.push(TodoScopeRow {
            current: *active == scope,
            scope,
            label,
            closed: true,
            is_remote: preferred.is_remote(),
            open_count,
            total_count,
        });
    }

    for (scope, &(open_count, total_count)) in &counts {
        if total_count == 0 {
            continue;
        }
        if let TodoScope::Workspace(path) = scope
            && seen_keys.insert(path.clone())
        {
            rows.push(TodoScopeRow {
                scope: scope.clone(),
                label: remote_scope_label(state, path),
                closed: true,
                is_remote: is_remote_workspace_key(path),
                current: *active == *scope,
                open_count,
                total_count,
            });
        }
    }

    let query = state.todo.scope_list.search.text().trim().to_lowercase();
    if !query.is_empty() {
        rows.retain(|row| {
            row.label.to_lowercase().contains(&query)
                || row
                    .scope
                    .workspace_path()
                    .is_some_and(|path| path.to_string_lossy().to_lowercase().contains(&query))
        });
    }

    rows
}

/// 切换 Todo 作用域列表管理视图（`Items ↔ ScopeList`）。
pub fn toggle_todo_scope_list(state: &mut AppState) -> bool {
    if state.todo.view_mode() == TodoViewMode::Items {
        commit_todo_edit(state);
        state.todo.set_pending_g(false);
        clear_todo_transient_state(state);
        state.todo.scope_list.search.clear();
        state.todo.scope_list.scroll = 0;
        state.todo.set_view_mode(TodoViewMode::ScopeList);
        if !state.workspace_history.loaded {
            state.effects.push(Effect::LoadWorkspaceHistory);
        }
        let rows = build_todo_scope_rows(state);
        let active = state.todo.active_scope().clone();
        state.todo.scope_list.selected =
            rows.iter().position(|row| row.scope == active).unwrap_or(0);
        reveal_scope_list_selection(state, rows.len());
        true
    } else {
        clear_todo_transient_state(state);
        state.todo.scope_list.search.clear_selection();
        state.todo.set_view_mode(TodoViewMode::Items);
        true
    }
}

/// 切入指定 Todo 作用域并退出列表管理视图：
/// - `Global` → `PinnedGlobal`；
/// - 与当前显示中 Prompt 工作区匹配的 `Workspace` → `FollowWorkspace`；
/// - 其它 `Workspace` → `ExplicitWorkspace`。
pub fn enter_todo_scope(state: &mut AppState, scope: TodoScope) -> bool {
    commit_todo_edit(state);
    state.todo.set_pending_g(false);
    clear_todo_transient_state(state);
    state.todo.scope_list.search.clear_selection();
    let next_mode = match &scope {
        TodoScope::Global => TodoScopeMode::PinnedGlobal,
        TodoScope::Workspace(path) => {
            let owner_key = state
                .workspaces
                .get(state.prompt_workspace())
                .and_then(|ws| ws.repo_key());
            if owner_key == Some(path.as_path()) {
                TodoScopeMode::FollowWorkspace
            } else {
                TodoScopeMode::ExplicitWorkspace(path.clone())
            }
        }
    };
    state.todo.set_scope_mode(next_mode);
    state.todo.select_scope(scope);
    state.todo.set_view_mode(TodoViewMode::Items);
    true
}

/// 切入列表中当前高亮的作用域。
pub fn enter_selected_todo_scope(state: &mut AppState) -> bool {
    let rows = build_todo_scope_rows(state);
    let Some(row) = rows.get(state.todo.scope_list.selected) else {
        return false;
    };
    enter_todo_scope(state, row.scope.clone())
}

/// 上下移动列表管理视图选中项并保持在视口内；返回是否变化。
pub fn move_todo_scope_selection(state: &mut AppState, delta: isize) -> bool {
    let rows = build_todo_scope_rows(state);
    if rows.is_empty() || delta == 0 {
        return false;
    }
    let last = rows.len() - 1;
    let current = state.todo.scope_list.selected.min(last);
    let next = if delta < 0 {
        current.saturating_sub(delta.unsigned_abs())
    } else {
        current.saturating_add(delta as usize).min(last)
    };
    let prev_selected = state.todo.scope_list.selected;
    let prev_scroll = state.todo.scope_list.scroll;
    state.todo.scope_list.selected = next;
    reveal_scope_list_selection(state, rows.len());
    state.todo.scope_list.selected != prev_selected || state.todo.scope_list.scroll != prev_scroll
}

/// 编辑作用域列表搜索框并重置选中/滚动偏移；返回输入态是否发生变化。
pub fn apply_todo_scope_search(state: &mut AppState, cmd: &EditorCommand) -> bool {
    if matches!(cmd, EditorCommand::SelectAll) {
        crate::app::update::clear_selection(state);
    }
    let before_text = state.todo.scope_list.search.text().to_string();
    let before_cursor = state.todo.scope_list.search.cursor();
    let before_sel = state.todo.scope_list.search.selection();
    match cmd {
        EditorCommand::InsertChar(ch) => state.todo.scope_list.search.insert_char(*ch),
        EditorCommand::InsertText(text) => {
            let _ = state.todo.scope_list.search.insert_str(text);
        }
        EditorCommand::Backspace => state.todo.scope_list.search.backspace(),
        EditorCommand::Delete => state.todo.scope_list.search.delete(),
        EditorCommand::Left => state.todo.scope_list.search.move_left(),
        EditorCommand::Right => state.todo.scope_list.search.move_right(),
        EditorCommand::Home | EditorCommand::LineStart => {
            state.todo.scope_list.search.move_home();
        }
        EditorCommand::End | EditorCommand::LineEnd => state.todo.scope_list.search.move_end(),
        EditorCommand::SelectAll => state.todo.scope_list.search.select_all(),
        EditorCommand::DeleteToLineStart => state.todo.scope_list.search.delete_to_line_start(),
        EditorCommand::DeleteToLineEnd => state.todo.scope_list.search.delete_to_line_end(),
        EditorCommand::WordLeft => state.todo.scope_list.search.move_word_left(),
        EditorCommand::WordRight => state.todo.scope_list.search.move_word_right(),
        EditorCommand::DeleteWordBackward => state.todo.scope_list.search.delete_word_backward(),
        EditorCommand::DeleteWordForward => state.todo.scope_list.search.delete_word_forward(),
        EditorCommand::Undo => {
            let _ = state.todo.scope_list.search.undo();
        }
        EditorCommand::Redo => {
            let _ = state.todo.scope_list.search.redo();
        }
        EditorCommand::Escape => state.todo.scope_list.search.clear(),
        _ => return false,
    }
    let text_changed = state.todo.scope_list.search.text() != before_text;
    if text_changed {
        state.todo.scope_list.selected = 0;
        state.todo.scope_list.scroll = 0;
        state.todo.scope_list.hover = None;
    }
    text_changed
        || state.todo.scope_list.search.cursor() != before_cursor
        || state.todo.scope_list.search.selection() != before_sel
}

/// 清空作用域列表搜索框内容并重置选中与滚动。
pub fn clear_todo_scope_search(state: &mut AppState) -> bool {
    if state.todo.scope_list.search.text().is_empty() {
        return false;
    }
    state.todo.scope_list.search.clear();
    state.todo.scope_list.selected = 0;
    state.todo.scope_list.scroll = 0;
    state.todo.scope_list.hover = None;
    true
}

/// 剪切作用域列表搜索框选区文本并重置选中与滚动。
pub fn cut_todo_scope_search(state: &mut AppState) -> Option<String> {
    let cut = state.todo.scope_list.search.cut_selected()?;
    state.todo.scope_list.selected = 0;
    state.todo.scope_list.scroll = 0;
    state.todo.scope_list.hover = None;
    Some(cut)
}

/// 列表管理视图粘贴：写入搜索框并重置选中与滚动。
pub fn apply_todo_scope_paste(state: &mut AppState, text: &str) -> bool {
    if state.todo.view_mode() != TodoViewMode::ScopeList {
        return false;
    }
    let before = state.todo.scope_list.search.text().to_string();
    let inserted = state.todo.scope_list.search.insert_str(text);
    if state.todo.scope_list.search.text() != before {
        state.todo.scope_list.selected = 0;
        state.todo.scope_list.scroll = 0;
        state.todo.scope_list.hover = None;
    }
    inserted
}

/// 打开列表管理视图中某作用域行的右键菜单。
pub fn open_todo_scope_menu(
    state: &mut AppState,
    scope: TodoScope,
    label: String,
    col: u16,
    row: u16,
) -> bool {
    state.todo.set_pending_g(false);
    state.todo_drag = None;
    state.todo_row_click = None;
    state.todo_hover = None;
    state.todo.scope_list.hover = None;
    state.todo.scope_list.scroll_drag = None;
    let total_count = state
        .todo
        .scope_counts()
        .get(&scope)
        .map_or(0, |(_, total)| *total);
    let completed_count = state.todo.scope_completed_count(&scope);

    let mut commands = vec![MenuCommand::OpenTodoScope];
    if completed_count > 0 {
        commands.push(MenuCommand::ClearScopeCompleted);
    }
    if !scope.is_global() && total_count > 0 {
        commands.push(MenuCommand::MoveScopeToGlobal);
    }
    if total_count > 0 {
        commands.push(MenuCommand::ClearScopeAll);
    }

    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (col, row),
        target: OverlayTarget::TodoScope { scope, label },
        commands,
        selected: 0,
        confirming: false,
        scroll: None,
    }));
    true
}

/// 清空指定作用域下全部已完成 Todo，登记落库并在右侧面板弹出反馈 Toast。
pub fn clear_todo_scope_completed(state: &mut AppState, scope: &TodoScope) -> bool {
    let removed = state.todo.clear_scope_completed(scope);
    if removed == 0 {
        return false;
    }
    state.effects.push(Effect::ClearScopeCompleted {
        workspace_key: scope.to_db_key(),
    });
    crate::app::update::sync_all_bound_pages_from_todos(state);
    clamp_scope_list_viewport(state);
    let label = todo_scope_label(state, scope);
    let anchor = Some(state.prompt.id());
    super::super::show_toast_at(
        state,
        anchor,
        Toast::new(
            ToastKind::Default,
            crate::ui::text::toast_todo_cleared_completed(removed, &label),
            anchor,
            Instant::now(),
        ),
    );
    true
}

/// 将指定工作区作用域下全部 Todo 移入 Global，登记落库并在右侧面板弹出反馈 Toast。
pub fn move_todo_scope_all_to_global(state: &mut AppState, scope: &TodoScope) -> bool {
    if scope.is_global() {
        return false;
    }
    let label = todo_scope_label(state, scope);
    let moved = state.todo.move_all_scope_todos_to_global(scope);
    if moved == 0 {
        return false;
    }
    state.effects.push(Effect::MoveAllScopeTodosToGlobal {
        source_workspace_key: scope.to_db_key(),
    });
    fallback_if_closed_active_scope(state, scope);
    crate::app::update::sync_all_bound_pages_from_todos(state);
    clamp_scope_list_viewport(state);
    let anchor = Some(state.prompt.id());
    super::super::show_toast_at(
        state,
        anchor,
        Toast::new(
            ToastKind::Default,
            crate::ui::text::toast_todo_moved_all_global(moved, &label),
            anchor,
            Instant::now(),
        ),
    );
    true
}

/// 清空指定作用域下全部 Todo，登记落库并在右侧面板弹出反馈 Toast。
///
/// 若被清空的是当前正在查看的已关闭历史工作区，自动回退到当前跟随工作区策略（避免停留在列表外空壳）。
pub fn clear_todo_scope_all(state: &mut AppState, scope: &TodoScope) -> bool {
    let label = todo_scope_label(state, scope);
    let removed = state.todo.clear_scope_all(scope);
    if removed == 0 {
        return false;
    }
    state.effects.push(Effect::ClearScopeAll {
        workspace_key: scope.to_db_key(),
    });
    fallback_if_closed_active_scope(state, scope);
    crate::app::update::sync_all_bound_pages_from_todos(state);
    clamp_scope_list_viewport(state);
    let anchor = Some(state.prompt.id());
    super::super::show_toast_at(
        state,
        anchor,
        Toast::new(
            ToastKind::Default,
            crate::ui::text::toast_todo_cleared_all(removed, &label),
            anchor,
            Instant::now(),
        ),
    );
    true
}

/// 滚轮滚动作用域列表视口（不改变选中项）。
pub fn scroll_todo_scope_list(state: &mut AppState, delta: isize, visible: usize) -> bool {
    let visible = visible.max(1);
    let total = build_todo_scope_rows(state).len();
    let max = total.saturating_sub(visible);
    let current = state.todo.scope_list.scroll.min(max);
    let target = (current as isize).saturating_add(delta);
    let next = target.clamp(0, max as isize) as usize;
    if next == state.todo.scope_list.scroll {
        return false;
    }
    state.todo.scope_list.scroll = next;
    true
}

/// 直接设置作用域列表滚动偏移（滚动条轨道点击/拖拽）。
pub fn set_todo_scope_scroll(state: &mut AppState, offset: usize, visible: usize) -> bool {
    let visible = visible.max(1);
    let total = build_todo_scope_rows(state).len();
    let max = total.saturating_sub(visible);
    let next = offset.min(max);
    if next == state.todo.scope_list.scroll {
        return false;
    }
    state.todo.scope_list.scroll = next;
    true
}

/// 更新作用域列表行悬停高亮；返回是否发生变化。
pub fn set_todo_scope_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.todo.scope_list.hover == hover {
        return false;
    }
    state.todo.scope_list.hover = hover;
    true
}

/// 按当前容器高度钳制作用域列表选中与滚动偏移；返回是否发生变化。
pub(super) fn clamp_scope_list_viewport(state: &mut AppState) -> bool {
    let total = build_todo_scope_rows(state).len();
    if total == 0 {
        let changed = state.todo.scope_list.selected != 0 || state.todo.scope_list.scroll != 0;
        state.todo.scope_list.selected = 0;
        state.todo.scope_list.scroll = 0;
        return changed;
    }
    let mut changed = false;
    if state.todo.scope_list.selected >= total {
        state.todo.scope_list.selected = total - 1;
        changed = true;
    }
    let visible = state.todo.scope_list.visible_rows;
    if visible > 0 {
        let max = total.saturating_sub(visible);
        if state.todo.scope_list.scroll > max {
            state.todo.scope_list.scroll = max;
            changed = true;
        }
    }
    changed
}

fn reveal_scope_list_selection(state: &mut AppState, total: usize) {
    if total == 0 {
        state.todo.scope_list.selected = 0;
        state.todo.scope_list.scroll = 0;
        return;
    }
    state.todo.scope_list.selected = state.todo.scope_list.selected.min(total - 1);
    let visible = state.todo.scope_list.visible_rows;
    if visible == 0 {
        return;
    }
    let max = total.saturating_sub(visible);
    let mut scroll = state.todo.scope_list.scroll.min(max);
    if state.todo.scope_list.selected < scroll {
        scroll = state.todo.scope_list.selected;
    } else if state.todo.scope_list.selected >= scroll + visible {
        scroll = state.todo.scope_list.selected + 1 - visible;
    }
    state.todo.scope_list.scroll = scroll.min(max);
}

fn clear_todo_transient_state(state: &mut AppState) {
    state.todo_hover = None;
    state.todo_drag = None;
    state.todo_scroll_drag = None;
    state.todo_row_click = None;
    state.todo_input_drag = false;
    state.todo.scope_list.hover = None;
    state.todo.scope_list.scroll_drag = None;
}

fn fallback_if_closed_active_scope(state: &mut AppState, cleared_scope: &TodoScope) {
    if *state.todo.active_scope() != *cleared_scope || cleared_scope.is_global() {
        return;
    }
    let still_open = cleared_scope.workspace_path().is_some_and(|path| {
        state
            .workspaces
            .iter()
            .any(|ws| ws.repo_key() == Some(path))
    });
    if !still_open {
        state.todo.set_scope_mode(TodoScopeMode::FollowWorkspace);
        let fallback = desired_workspace_scope(state);
        state.todo.select_scope(fallback);
    }
}

/// 计算已打开工作区在 Todo 作用域列表与 Move 弹窗中的显示名：
/// 非 linked worktree 且用户手动改过名时优先沿用手动名（与历史记录一致），否则取项目名。
pub(super) fn workspace_scope_label(workspace: &crate::app::state::Workspace) -> String {
    let is_linked = workspace.git.as_ref().is_some_and(|git| git.is_linked);
    if !is_linked && workspace.name_is_manual && !workspace.name.trim().is_empty() {
        return workspace.name.clone();
    }
    let project = workspace.identity().project;
    if project.is_empty() {
        workspace.name.clone()
    } else {
        project
    }
}

/// 同 `repo_key` 下优先选取非 linked 主工作区，防止先出现的 linked worktree 遮蔽手动改名。
fn preferred_open_workspace<'a>(
    state: &'a AppState,
    key: &Path,
) -> Option<&'a crate::app::state::Workspace> {
    let mut fallback = None;
    for ws in &state.workspaces {
        if ws.repo_key() != Some(key) {
            continue;
        }
        if !ws.git.as_ref().is_some_and(|git| git.is_linked) {
            return Some(ws);
        }
        if fallback.is_none() {
            fallback = Some(ws);
        }
    }
    fallback
}

/// 同 `repo_key` 下优先选取非 linked 主历史工作区。
fn preferred_history_entry<'a>(
    state: &'a AppState,
    key: &Path,
) -> Option<&'a WorkspaceHistoryEntry> {
    let mut fallback = None;
    for entry in &state.workspace_history.entries {
        if history_entry_repo_key(entry) != key {
            continue;
        }
        if !entry.git.as_ref().is_some_and(|git| git.is_linked) {
            return Some(entry);
        }
        if fallback.is_none() {
            fallback = Some(entry);
        }
    }
    fallback
}

/// 计算任意 Todo 作用域的短显示名：`Global`、已打开工作区短名或历史关闭工作区短名（不附带分支与 `(closed)`）。
pub fn todo_scope_label(state: &AppState, scope: &TodoScope) -> String {
    match scope {
        TodoScope::Global => crate::ui::text::TODO_SCOPE_GLOBAL.to_string(),
        TodoScope::Workspace(path) => {
            if let Some(ws) = preferred_open_workspace(state, path) {
                return workspace_scope_label(ws);
            }
            if let Some(entry) = preferred_history_entry(state, path) {
                return history_entry_label(state, entry, path);
            }
            remote_scope_label(state, path)
        }
    }
}

/// 孤儿作用域（既未打开也已删历史）的显示名：远程作用域优先查配置 `display_target`，否则回退 `host_id` / 目录末段。
pub(super) fn remote_scope_label(state: &AppState, path: &Path) -> String {
    if let Some(host_id) = parse_remote_workspace_key(path) {
        return state
            .remote_config
            .host(host_id)
            .map(|host| host.display_target())
            .unwrap_or_else(|| host_id.to_string());
    }
    scope_basename(path)
}

pub(super) fn history_entry_repo_key(entry: &WorkspaceHistoryEntry) -> &Path {
    entry
        .git
        .as_ref()
        .map(|git| git.repo_root.as_path())
        .unwrap_or(entry.path.as_path())
}

pub(super) fn history_entry_label(
    state: &AppState,
    entry: &WorkspaceHistoryEntry,
    key: &Path,
) -> String {
    if entry.git.as_ref().is_some_and(|git| git.is_linked) {
        return scope_basename(key);
    }
    if entry.name.trim().is_empty() {
        if entry.is_remote() {
            remote_scope_label(state, key)
        } else {
            scope_basename(key)
        }
    } else {
        entry.name.clone()
    }
}

pub(super) fn scope_basename(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests;
