//! todo 面板的行为层：CRUD、三态循环、聚合与拆分、优先级切换、一键排序、跨日顺延、多图表切换、删除撤销、视口与编辑现场。
//!
//! 全部函数返回「是否产生变化」（供事件层置脏），且不碰 IO：落库一律登记 [`Effect`]，
//! 由持久化服务在同一帧内执行。内存列表是唯一真源，写库失败只 toast、不改内存。

mod drag;
mod group;
mod key;
mod move_dialog;
mod prompt;
mod scope;

use std::time::Instant;

pub use drag::{begin_todo_row_press, drag_todo_to, finish_todo_drag};
pub use group::{
    click_todo_status, cycle_todo_status, group_todo_by_id_with_next, group_todo_with_next,
    split_todo_by_id, split_todo_from_group, ungroup_todo_all, ungroup_todo_by_id,
};
pub use key::{apply_todo_key, apply_todo_paste};
pub use move_dialog::{
    apply_move_todo_key, build_move_todo_targets, confirm_move_todo, move_move_todo_selection,
    move_todo_double_click, open_move_todo_dialog, refresh_move_todo_targets, scroll_move_todo,
    set_move_todo_mode, set_move_todo_selection, set_move_todo_viewport, toggle_move_todo_mode,
};
pub use prompt::{apply_pending_todo_prompt_open, open_todo_prompt, unbind_todo_prompt};
pub use scope::{
    apply_todo_scope_paste, apply_todo_scope_search, build_todo_scope_rows, clear_todo_scope_all,
    clear_todo_scope_completed, clear_todo_scope_search, cut_todo_scope_search,
    desired_workspace_scope, enter_selected_todo_scope, enter_todo_scope,
    move_todo_scope_all_to_global, move_todo_scope_selection, open_todo_scope_menu,
    scroll_todo_scope_list, set_todo_scope_hover, set_todo_scope_scroll,
    sync_todo_scope_with_workspace, todo_scope_label, toggle_todo_scope_list,
};

use crate::app::effects::Effect;
use crate::app::overlay::{Overlay, OverlayTarget};
use crate::app::state::todo::TodoViewMode;
use crate::app::state::{AppState, FocusedContainer, RightTab, TodoEdit, TodoEditTarget};
use crate::app::toast::{Toast, ToastKind};
use crate::app::tooltip::TodoButton;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::selection::WHEEL_LINES;
use super::show_toast;

/// 登记当前选中日期下全部条目的整日同步效应。
pub(super) fn sync_current_date_todos(state: &mut AppState) {
    state.effects.push(Effect::SyncDateTodos {
        workspace_key: state.todo.active_workspace_key(),
        entry_date: state.todo.selected_date().to_string(),
        records: state.todo.items().to_vec(),
    });
}

/// 聚焦 todo 面板：收起 prompt 瞬时指针。
///
/// 不变量：焦点为 Todo ⇒ `right_tab == Todo`；容器折叠时拒绝聚焦。
/// 焦点互斥由 [`FocusedContainer`] 单一真源保证，不再逐处手工对消。
pub fn focus_todo(state: &mut AppState) -> bool {
    if state.prompt_collapsed || state.right_tab != RightTab::Todo {
        return false;
    }
    let mut changed = state.set_focus(FocusedContainer::Todo);
    // `clear_panel` 幂等且无返回值，故直接算作变化（与旧口径一致：一次聚焦就是一次重绘）。
    state.prompt.clear_panel();
    if state.prompt_tree_hover.take().is_some() {
        changed = true;
    }
    changed
}

/// 释放 todo 焦点；先提交进行中的编辑（与切 tab 同口径）。
pub fn blur_todo(state: &mut AppState) -> bool {
    let mut changed = commit_todo_edit(state);
    if state.set_focus(FocusedContainer::Panes) {
        changed = true;
    }
    if state.todo_hover.take().is_some() {
        changed = true;
    }
    if state.todo_drag.take().is_some() {
        changed = true;
    }
    if state.todo.scope_list.hover.take().is_some() {
        changed = true;
    }
    if state.todo.scope_list.scroll_drag.take().is_some() {
        changed = true;
    }
    changed
}

/// 编辑现场在**显示序列**里的位置，以及它是否占着一个幽灵槽位。
///
/// 编辑是单槽：编辑既有条目时不存在幽灵行，显示下标就是列表下标；
/// 新建时列表里还没有这条记录，显示下标即插入点 `at`，且它下方的行整体前移一位。
pub(super) fn editing_layout(state: &AppState) -> Option<(usize, bool)> {
    let edit = state.todo.editing()?;
    match edit.target.as_deref() {
        None => Some((edit.at, true)),
        Some(id) => state
            .todo
            .items()
            .iter()
            .position(|item| item.id == id)
            .map(|index| (index, false)),
    }
}

/// 编辑现场在显示序列里的位置。
pub(super) fn editing_display_index(state: &AppState) -> Option<usize> {
    editing_layout(state).map(|(index, _)| index)
}

/// 显示下标 → 列表下标；越界返回 None。
///
/// **必须在提交之前算**：幽灵行占着一个显示槽位，它下方的行在列表里都前移一位，
/// 提交后幽灵行消失，那时再换算就没有依据了。
pub(super) fn resolve_display_index(state: &AppState, display: usize) -> Option<usize> {
    let shifted = match editing_layout(state) {
        Some((ghost, true)) if display == ghost => return None,
        Some((ghost, true)) if display > ghost => display - 1,
        _ => display,
    };
    (shifted < state.todo.len()).then_some(shifted)
}

/// 点击 Todo 面板的**任何**位置都让容器进入选中态（聚焦 Todo 面板）。
///
/// 用户口径：点右侧容器就该高亮，不该"只有点进输入框才算选中"。工具栏、列表行、
/// 滚动条之外的分割线/统计区/空白全部走这里；不做任何数据改动，也不打断编辑。
pub fn focus_todo_from_click(state: &mut AppState) -> bool {
    focus_todo(state)
}

/// 列表行左键点击：单击选中 + 聚焦，双击再进入该行的行内编辑（对齐 lx-agent 点行即改）。
pub fn click_todo_row(state: &mut AppState, display: usize, now: Instant) -> bool {
    state.todo.set_pending_g(false);
    let double = state.todo_row_click.is_some_and(|(last, at)| {
        last == display
            && now.saturating_duration_since(at) <= crate::app::update::PROMPT_DOUBLE_CLICK_WINDOW
    });
    state.todo_row_click = (!double).then_some((display, now));
    // 点中的正是正在编辑的那一行（含幽灵行）：只聚焦，不提交、不重开输入框。
    if editing_display_index(state) == Some(display) {
        return focus_todo(state);
    }
    // 提交会改变下标（幽灵行消失、新条目插入），所以现在就把被点条目**按 id** 记下来，
    // 提交后再按 id 找回它的新位置。
    let Some(id) =
        resolve_display_index(state, display).map(|index| state.todo.items()[index].id.clone())
    else {
        return false;
    };
    let ghost_open = editing_layout(state).is_some_and(|(_, ghost)| ghost);
    let mut changed = commit_todo_edit(state);
    if ghost_open {
        state.todo_row_click = None;
    }
    let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
        return changed;
    };
    changed |= state.todo.select(index);
    changed |= focus_todo(state);
    if double && !ghost_open {
        changed |= begin_todo_edit(state, TodoEditTarget::Current(index));
    }
    changed
}

/// 点击某行的优先级徽标：选中该行、聚焦面板并循环切换该条目的优先级（`P0 → P1 → P2 → P3 → P0`）。
pub fn click_todo_priority(state: &mut AppState, display: usize) -> bool {
    state.todo.set_pending_g(false);
    state.todo_row_click = None;
    state.todo_drag = None;
    let Some(id) =
        resolve_display_index(state, display).map(|index| state.todo.items()[index].id.clone())
    else {
        return false;
    };
    let mut changed = commit_todo_edit(state);
    let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
        return changed;
    };
    changed |= state.todo.select(index);
    changed |= focus_todo(state);
    if let Some(record) = state.todo.cycle_priority(index) {
        state.effects.push(Effect::SaveTodo { record });
        changed = true;
    }
    changed
}

/// 键盘/悬停移动选中并滚入视口。
pub fn move_todo_selection(state: &mut AppState, delta: isize) -> bool {
    if state.todo.is_editing() {
        return false;
    }
    state.todo.move_selection(delta)
}

/// 更新悬停行；返回是否变化。
pub fn set_todo_hover(state: &mut AppState, hover: Option<usize>) -> bool {
    if state.todo_hover == hover {
        return false;
    }
    state.todo_hover = hover;
    true
}

/// 循环当前选中项的优先级并登记写库。
pub fn cycle_todo_priority(state: &mut AppState) -> bool {
    if state.todo.is_editing() {
        return false;
    }
    let Some(index) = state.todo.selected() else {
        return false;
    };
    let Some(record) = state.todo.cycle_priority(index) else {
        return false;
    };
    state.effects.push(Effect::SaveTodo { record });
    true
}

/// 一键排序当前选中日期下的条目（状态 InProgress → Todo → Done → 组内最高优先级 → 原顺序 → id）。
pub fn sort_todos(state: &mut AppState) -> bool {
    let mut changed = commit_todo_edit(state);
    state.todo_row_click = None;
    state.todo_drag = None;
    if let Some(ordered_ids) = state.todo.sort_by_priority() {
        state.effects.push(Effect::ReorderTodos {
            workspace_key: state.todo.active_workspace_key(),
            entry_date: state.todo.selected_date().to_string(),
            ordered_ids,
        });
        sync_current_date_todos(state);
        changed = true;
    }
    changed
}

/// 切换到指定日期（一周快速点击）。
pub fn select_todo_date(state: &mut AppState, date: impl Into<String>) -> bool {
    let mut changed = commit_todo_edit(state);
    if state.todo.select_date(date) {
        state.todo_row_click = None;
        state.todo_hover = None;
        state.todo_scroll_drag = None;
        state.todo_drag = None;
        state.todo_input_drag = false;
        changed = true;
    }
    changed |= focus_todo(state);
    changed
}

/// 按天快速切换选中日期（周感知带 `‹` / `›` 与 `[` / `]` 切相邻天）。
pub fn shift_todo_day(state: &mut AppState, delta_days: i32) -> bool {
    let mut changed = commit_todo_edit(state);
    if state.todo.shift_day(delta_days) {
        state.todo_row_click = None;
        state.todo_hover = None;
        state.todo_scroll_drag = None;
        state.todo_drag = None;
        state.todo_input_drag = false;
        changed = true;
    }
    changed |= focus_todo(state);
    changed
}

/// 按周快速切换选中日期（右上角 `< DD-DD >` 翻周）。
pub fn shift_todo_week(state: &mut AppState, delta_weeks: i32) -> bool {
    shift_todo_day(state, delta_weeks.saturating_mul(7))
}

/// 执行「将历史未完成待办顺延移动到今天」。
pub fn execute_todo_rollover(state: &mut AppState) -> bool {
    state.todo.set_pending_g(false);
    let mut changed = commit_todo_edit(state);
    if !state.todo.has_rollover_banner() {
        return changed;
    }
    let moved_ids = state.todo.rollover_past_incomplete_to_today();
    if !moved_ids.is_empty() {
        let count = moved_ids.len();
        let target_date = state.todo.today_date().to_string();
        state.effects.push(Effect::RolloverTodos {
            workspace_key: state.todo.active_workspace_key(),
            ids: moved_ids,
            target_date,
        });
        sync_current_date_todos(state);
        let message = crate::ui::text::toast_todo_rollover(count);
        let anchor = Some(state.prompt.id());
        show_toast(
            state,
            Toast::new(ToastKind::Default, message, anchor, Instant::now()),
        );
        state.todo_row_click = None;
        state.todo_drag = None;
        changed = true;
    }
    changed |= focus_todo(state);
    changed
}

/// 关闭「历史未完成顺延」提醒横幅。
pub fn dismiss_todo_rollover(state: &mut AppState) -> bool {
    state.todo.set_pending_g(false);
    let mut changed = state.todo.dismiss_rollover();
    changed |= focus_todo(state);
    changed
}

/// 进入编辑。
///
/// - `New`：末尾追加（独立条目，`group_id == None`）；
/// - `After(index)`：当前项之后插入；若当前项在聚合组内，则幽灵行继承该组的 `group_id` 与 `status`；
/// - `AfterStandalone(index)`：当前**整块**之后插入独立条目——聚合组内落到组尾，不拆组；
/// - `AfterGrouped(index)`：当前项之后插入组内条目——已在组内则继承组 ID，独立条目先记锚点、提交时才成组；
/// - `Current(index)`：编辑该行原文。
pub fn begin_todo_edit(state: &mut AppState, target: TodoEditTarget) -> bool {
    let changed = commit_todo_edit(state);
    state.todo_drag = None;
    // 新建不移动选中：幽灵行自己带 `❯`，选中留在原条目上（提交后落到新行）。
    let edit = match target {
        TodoEditTarget::New => TodoEdit::new(None, String::new(), state.todo.len()),
        TodoEditTarget::After(index) => {
            let at = (index + 1).min(state.todo.len());
            let edit = TodoEdit::new(None, String::new(), at);
            if let Some(item) = state.todo.items().get(index)
                && let Some(ref gid) = item.group_id
            {
                edit.with_group(Some(gid.clone()), item.status)
            } else {
                edit
            }
        }
        TodoEditTarget::AfterStandalone(index) => {
            let at = match state.todo.items().get(index) {
                Some(item) if item.group_id.is_some() => state.todo.group_range(index).end,
                Some(_) => index + 1,
                None => state.todo.len(),
            };
            TodoEdit::new(None, String::new(), at)
        }
        TodoEditTarget::AfterGrouped(index) => match state.todo.items().get(index) {
            Some(item) => {
                let edit = TodoEdit::new(None, String::new(), index + 1)
                    .with_group(item.group_id.clone(), item.status);
                if item.group_id.is_some() {
                    edit
                } else {
                    edit.with_pending_group_anchor(Some(item.id.clone()))
                }
            }
            // 空列表/无选中：退化为在 0 处新建独立条目。
            None => TodoEdit::new(None, String::new(), 0),
        },
        TodoEditTarget::Current(index) => {
            let Some(item) = state.todo.items().get(index) else {
                return changed;
            };
            let edit = TodoEdit::new(Some(item.id.clone()), item.text.clone(), index);
            state.todo.select(index);
            edit
        }
    };
    state.todo.begin_edit(edit);
    // 编辑既有文本若已是首 token `/<query>`，进入编辑即恢复候选面板。
    state.todo.sync_type_panel();
    // 编辑行可能落在视口外（列表溢出时在末尾新建）：先滚过去，否则用户看不到输入位置。
    state.todo.scroll_to_edit();
    state.set_focus(FocusedContainer::Todo);
    true
}

/// Todo 跨日零点唤醒截止时间：临近本地零点精准在 `00:00:01` 唤醒，并封顶 60s
/// 以兜底 macOS/Linux 系统休眠导致 `Instant` 暂停后醒来未触发 FocusGained 的场景。
pub fn todo_day_rollover_deadline(now: Instant) -> Instant {
    const TODO_CLOCK_POLL_CAP: std::time::Duration = std::time::Duration::from_secs(60);
    let secs = crate::platform::seconds_until_next_local_midnight().saturating_add(1);
    now + std::time::Duration::from_secs(secs).min(TODO_CLOCK_POLL_CAP)
}

/// 校对 Todo 面板今日日期基准；跨日时按「智能跟随 + 编辑/拖拽保护」策略推进，返回是否变化。
pub fn sync_todo_today_date(state: &mut AppState) -> bool {
    let today = crate::db::todo::today_date();
    sync_todo_today_date_to(state, &today)
}

/// 判断当前浮层是否正作用在 Todo 列表条目或空白区上，防止跨日切表导致菜单动作静默失效或落错日。
fn todo_overlay_blocking_rollover(overlay: Option<&Overlay>) -> bool {
    match overlay {
        Some(Overlay::MoveTodo(_)) => true,
        Some(Overlay::Menu(menu)) => matches!(
            menu.target,
            OverlayTarget::TodoItem { .. } | OverlayTarget::TodoBlank
        ),
        _ => false,
    }
}

/// 可注入目标日期的纯状态跨日同步（便于单元测试覆盖跨日/历史日/编辑中/拖拽中）。
pub(crate) fn sync_todo_today_date_to(state: &mut AppState, today: &str) -> bool {
    if today.is_empty() || state.todo.today_date() == today {
        return false;
    }
    // 跨日瞬间若正在行内编辑、拖拽排序或打开了 Todo 相关浮层：暂缓切换，避免丢弃未保存草稿、
    // 破坏拖拽索引或让右键菜单 / MoveTodo 弹窗引用已归档的旧日期条目；结束后下一轮 tick 会立即补同步。
    if state.todo.is_editing()
        || state.todo_drag.is_some()
        || todo_overlay_blocking_rollover(state.overlay.as_ref())
    {
        return false;
    }
    let was_viewing_today = state.todo.is_viewing_today();
    state.todo.set_today_date(today);
    if was_viewing_today {
        // 跟随切换了 selected_date：同步清理指向旧日期行索引的瞬态交互指针；
        // `todo_input_drag` 同时服务于 `ScopeList` 搜索框选区，仅在 `Items` 视图下清理。
        state.todo_row_click = None;
        state.todo_hover = None;
        state.todo_scroll_drag = None;
        if state.todo.view_mode() == TodoViewMode::Items {
            state.todo_input_drag = false;
        }
    }
    super::prompt::refresh_open_todo_chooser(state);
    true
}

/// 启动加载：按当前激活工作区对齐初始作用域后整体替换列表并重置选中/视口/编辑/撤销槽。
pub fn apply_todo_list(state: &mut AppState, items: Vec<TodoRecord>) {
    if *state.todo.scope_mode() == crate::app::state::todo::TodoScopeMode::FollowWorkspace {
        let target = desired_workspace_scope(state);
        state.todo.select_scope(target);
    }
    state.todo_drag = None;
    state.todo.set_today_date(crate::db::todo::today_date());
    state.todo.replace(items);
    state.todo_scroll_drag = None;
    state.todo_hover = None;
    state.prompt_todo_selection = None;
    state.prompt_todo_scroll_drag = None;
    super::prompt::refresh_open_todo_chooser(state);
    crate::app::update::sync_all_bound_pages_from_todos(state);
}

/// 提交编辑：`Esc` 之外的打断源统一调用。
pub fn commit_todo_edit(state: &mut AppState) -> bool {
    let Some(edit) = state.todo.take_edit() else {
        return false;
    };
    let text = edit.input.text().trim().to_string();
    let target = edit.target;
    let at = edit.at;
    let group_id = edit.group_id;
    let pending_group_anchor = edit.pending_group_anchor;
    let mut initial_status = if group_id.is_some() {
        edit.initial_status
    } else {
        TodoStatus::Todo
    };
    if text.is_empty() {
        let Some(id) = target else {
            return true;
        };
        let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
            return true;
        };
        return remove_todo_at(state, index);
    }
    match target {
        None => {
            let mut group_id = group_id;
            let mut anchor_to_merge = None;
            // 延迟聚合：锚点仍是紧邻上方的独立条目时，提交时同批分配 `group_id`；
            // 锚点已入组则直接加入其组；锚点消失或错位则退化为独立条目。
            if let Some(anchor_id) = pending_group_anchor.as_deref()
                && let Some(anchor_index) = state
                    .todo
                    .items()
                    .iter()
                    .position(|item| item.id == anchor_id)
            {
                let anchor = &state.todo.items()[anchor_index];
                initial_status = anchor.status;
                if let Some(gid) = anchor.group_id.clone() {
                    group_id = Some(gid);
                } else if anchor_index + 1 == at {
                    anchor_to_merge = Some(anchor_index);
                }
            }
            let initial_status = if group_id.is_some() {
                initial_status
            } else {
                TodoStatus::Todo
            };
            let record = TodoRecord::new_on(
                state.todo.selected_date(),
                text,
                initial_status,
                TodoPriority::P1,
                at as i64,
            )
            .with_workspace_key(state.todo.active_workspace_key())
            .with_group_id(group_id.clone());
            let index = state.todo.insert(at, record.clone());
            state.run_stats.todos_created += 1;
            state.todo.select(index);
            let mut grouped = group_id.is_some();
            if let Some(anchor_index) = anchor_to_merge
                && state.todo.merge_with_next(anchor_index)
            {
                grouped = true;
                if let Some(anchor) = state.todo.items().get(anchor_index).cloned() {
                    state.effects.push(Effect::SaveTodo { record: anchor });
                }
            }
            let saved = state
                .todo
                .items()
                .get(index)
                .cloned()
                .unwrap_or(TodoRecord {
                    position: index as i64,
                    ..record
                });
            state.effects.push(Effect::SaveTodo { record: saved });
            if grouped {
                sync_current_date_todos(state);
            }
            true
        }
        Some(id) => {
            let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
                return true;
            };
            let existing = &state.todo.items()[index];
            if existing.text == text {
                return true;
            }
            let status = existing.status;
            let Some(record) = state.todo.update(index, text, status) else {
                return true;
            };
            state.effects.push(Effect::SaveTodo { record });
            true
        }
    }
}

/// 取消编辑：新建丢弃、编辑恢复原文（原文本来就没被改过，直接丢弃现场即可）。
pub fn cancel_todo_edit(state: &mut AppState) -> bool {
    state.todo.take_edit().is_some()
}

/// 删除当前项（写入撤销槽）。
pub fn delete_todo_selected(state: &mut AppState) -> bool {
    if state.todo.is_editing() {
        return false;
    }
    let Some(index) = state.todo.selected() else {
        return false;
    };
    remove_todo_at(state, index)
}

/// 按条目 ID 删除指定待办。
pub fn delete_todo_by_id(state: &mut AppState, id: &str) -> bool {
    let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
        return false;
    };
    remove_todo_at(state, index)
}

/// 右键点击 Todo 列表区（`effective_list_rect`）：
///
/// 1. **在提交编辑前**解析 `display`（幽灵行占用显示槽位、空编辑提交会删除条目并重排下标，提交后再按屏幕行号换算会错位到相邻条目）；
/// 2. 复位 `pending_g`、`todo_row_click` 与 `todo_hover`，提交在途编辑并聚焦 Todo 面板；
/// 3. 若命中有效条目（含刚由非空幽灵行提交生成的新条目）则选中该行并打开条目菜单，否则打开列表空白菜单。
pub fn right_click_todo_list(state: &mut AppState, display: Option<usize>, anchor: (u16, u16)) {
    enum HitBeforeCommit {
        Ghost { non_empty: bool },
        Item(String),
        Blank,
    }

    let hit = match display {
        Some(d) => match editing_layout(state) {
            Some((ghost_at, true)) if d == ghost_at => {
                let non_empty = state
                    .todo
                    .editing()
                    .is_some_and(|edit| !edit.input.text().trim().is_empty());
                HitBeforeCommit::Ghost { non_empty }
            }
            _ => match resolve_display_index(state, d)
                .and_then(|idx| state.todo.items().get(idx))
                .map(|item| item.id.clone())
            {
                Some(id) => HitBeforeCommit::Item(id),
                None => HitBeforeCommit::Blank,
            },
        },
        None => HitBeforeCommit::Blank,
    };

    state.todo.set_pending_g(false);
    state.todo_row_click = None;
    state.todo_hover = None;
    state.todo_drag = None;
    commit_todo_edit(state);
    focus_todo(state);

    let target_id = match hit {
        HitBeforeCommit::Ghost { non_empty: true } => {
            state.todo.selected_item().map(|item| item.id.clone())
        }
        HitBeforeCommit::Ghost { non_empty: false } | HitBeforeCommit::Blank => None,
        HitBeforeCommit::Item(id) => state
            .todo
            .items()
            .iter()
            .position(|item| item.id == id)
            .map(|index| {
                state.todo.select(index);
                id
            }),
    };

    if let Some(id) = target_id {
        open_todo_item_menu(state, id, anchor);
    } else {
        open_todo_blank_menu(state, anchor);
    }
}

/// 打开 Todo 条目右键菜单：按所处位置与聚合状态动态暴露聚合/拆分命令。
pub fn open_todo_item_menu(state: &mut AppState, id: impl Into<String>, anchor: (u16, u16)) {
    state.todo_drag = None;
    let id = id.into();
    let Some(index) = state.todo.items().iter().position(|item| item.id == id) else {
        return;
    };
    state.todo.set_pending_g(false);
    state.todo_row_click = None;
    state.todo_hover = None;
    let bound = state
        .todo
        .items()
        .get(index)
        .is_some_and(|record| state.is_todo_record_bound(record));
    let mut commands = Vec::new();
    if bound {
        commands.push(crate::app::overlay::MenuCommand::OpenPrompt);
    }
    commands.push(crate::app::overlay::MenuCommand::EditTodo);
    if state.todo.has_next_to_group(index) {
        commands.push(crate::app::overlay::MenuCommand::GroupTodoWithNext);
    }
    if state.todo.is_grouped(index) {
        commands.push(crate::app::overlay::MenuCommand::SplitTodoFromGroup);
        commands.push(crate::app::overlay::MenuCommand::UngroupTodoAll);
    }
    commands.push(crate::app::overlay::MenuCommand::CycleTodoPriority);
    commands.push(crate::app::overlay::MenuCommand::MoveTodo);
    if bound {
        commands.push(crate::app::overlay::MenuCommand::UnbindTodoPrompt);
    }
    commands.push(crate::app::overlay::MenuCommand::DeleteTodo);
    state.overlay = Some(crate::app::overlay::Overlay::Menu(
        crate::app::overlay::Menu {
            anchor,
            target: crate::app::overlay::OverlayTarget::TodoItem { id },
            commands,
            selected: 0,
            confirming: false,
            scroll: None,
        },
    ));
}

/// 打开 Todo 列表空白区域右键菜单：新建待办与智能排序。
pub fn open_todo_blank_menu(state: &mut AppState, anchor: (u16, u16)) {
    state.todo.set_pending_g(false);
    state.todo_row_click = None;
    state.todo_hover = None;
    state.todo_drag = None;
    state.overlay = Some(crate::app::overlay::Overlay::Menu(
        crate::app::overlay::Menu {
            anchor,
            target: crate::app::overlay::OverlayTarget::TodoBlank,
            commands: vec![
                crate::app::overlay::MenuCommand::NewTodo,
                crate::app::overlay::MenuCommand::SortTodos,
            ],
            selected: 0,
            confirming: false,
            scroll: None,
        },
    ));
}

/// 撤销最近一次删除。
pub fn undo_todo_delete(state: &mut AppState) -> bool {
    let Some(records) = state.todo.take_undo() else {
        return false;
    };
    state.todo.restore(records.clone());
    state.todo.clamp_selection();
    state.effects.push(Effect::RestoreTodos { records });
    sync_current_date_todos(state);
    crate::app::update::sync_all_bound_pages_from_todos(state);
    true
}

/// 滚轮：只动视口，不动高亮。
pub fn scroll_todo(state: &mut AppState, direction: isize) -> bool {
    state.todo.scroll_by(direction.saturating_mul(WHEEL_LINES))
}

/// 滚动条拖拽/轨道点击。
pub fn set_todo_scroll(state: &mut AppState, offset: usize) -> bool {
    state.todo.set_scroll(offset)
}

/// 采纳 `/` 类型面板的指定候选（鼠标点击与键盘共用）；超长时弹警告提示。
pub fn click_todo_type(state: &mut AppState, index: usize) -> bool {
    if state.todo.type_panel_candidates().get(index).is_none() {
        return false;
    }
    if state.todo.adopt_type(index) {
        return true;
    }
    super::show_toast(
        state,
        Toast::new(
            ToastKind::Warning,
            crate::ui::text::TOAST_TODO_TOO_LONG,
            Some(state.prompt.id()),
            Instant::now(),
        ),
    );
    true
}

/// 鼠标点击 `/` 类型面板顶栏 Tab：切换分类 Tab。
pub fn select_todo_type_tab(state: &mut AppState, index: usize) -> bool {
    let Some(tab) = crate::app::state::todo::TodoTypeTab::from_index(index) else {
        return false;
    };
    state.todo.set_type_panel_tab(tab)
}

/// 悬停 `/` 类型面板的候选行：只把高亮移过去，不动窗口锚点与视口。
pub fn set_todo_type_hover(state: &mut AppState, index: Option<usize>) -> bool {
    index.is_some_and(|index| state.todo.set_type_panel_active(index))
}

/// 滚轮滚动 `/` 类型面板视口（不滚动底层 Todo 列表，不动高亮）。
pub fn scroll_todo_types(
    state: &mut AppState,
    direction: isize,
    current_start: usize,
    visible: usize,
) -> bool {
    state.todo.scroll_type_panel(
        direction.saturating_mul(WHEEL_LINES),
        current_start,
        visible,
    )
}

/// 服务回执：写入失败；在右侧面板展示错误 toast（内存列表保持不变）。
pub fn fail_todo_write(state: &mut AppState) {
    let anchor = Some(state.prompt.id());
    show_toast(
        state,
        Toast::new(
            ToastKind::Danger,
            crate::ui::text::TOAST_TODO_SAVE_FAILED,
            anchor,
            Instant::now(),
        ),
    );
}

/// 删除指定下标的条目并登记效应（含孤儿聚合组自动退化的整日同步）。
pub fn remove_todo_at(state: &mut AppState, index: usize) -> bool {
    let partner_snapshot = if state.todo.is_grouped(index) {
        let range = state.todo.group_range(index);
        if range.len() == 2 {
            let partner_idx = if range.start == index {
                range.start + 1
            } else {
                range.start
            };
            state.todo.items().get(partner_idx).cloned()
        } else {
            None
        }
    } else {
        None
    };
    let Some(removed) = state.todo.remove(index) else {
        return false;
    };
    state.todo.set_pending_g(false);
    state.todo_row_click = None;
    state.todo_drag = None;
    if state
        .todo_hover
        .is_some_and(|hover| hover >= state.todo.len())
    {
        state.todo_hover = None;
    }
    let mut undo_records = vec![removed.clone()];
    if let Some(partner) = partner_snapshot {
        undo_records.push(partner);
    }
    state.todo.set_undo(undo_records);
    state.todo.clamp_selection();
    state.effects.push(Effect::DeleteTodo { id: removed.id });
    if !state.todo.is_empty() {
        sync_current_date_todos(state);
    }
    true
}

/// 当前 Prompt 所属工作区对应的独立工作区 Todo 作用域；无路径（仅能回落 Global）时返回 `None`。
pub fn current_workspace_todo_scope(
    state: &AppState,
) -> Option<crate::app::state::todo::TodoScope> {
    match desired_workspace_scope(state) {
        crate::app::state::todo::TodoScope::Workspace(path) => {
            Some(crate::app::state::todo::TodoScope::Workspace(path))
        }
        crate::app::state::todo::TodoScope::Global => None,
    }
}

/// `[global]` / `[cur]` 是否处于当前激活高亮态（与 Prompt 工具栏 `[rec]` 同口径）。
pub fn todo_button_active(state: &AppState, button: TodoButton) -> bool {
    if state.todo.view_mode() != crate::app::state::todo::TodoViewMode::Items {
        return false;
    }
    match button {
        TodoButton::Global => state.todo.active_scope().is_global(),
        TodoButton::Current => current_workspace_todo_scope(state)
            .is_some_and(|scope| *state.todo.active_scope() == scope),
        TodoButton::List | TodoButton::New | TodoButton::Sort => false,
    }
}

/// 工具栏按钮是否可用（与渲染层的置灰口径必须一致）。
pub fn todo_button_enabled(state: &AppState, button: TodoButton) -> bool {
    let items_view = state.todo.view_mode() == crate::app::state::todo::TodoViewMode::Items;
    match button {
        TodoButton::List => true,
        TodoButton::Global => items_view,
        TodoButton::Current => items_view && current_workspace_todo_scope(state).is_some(),
        TodoButton::New => items_view,
        TodoButton::Sort => items_view && state.todo.len() > 1 && !state.todo.is_editing(),
    }
}

/// 工具栏按钮动作。
///
/// 无效按钮**什么都不做**：不聚焦、不置脏、不产生任何状态变化。
/// 有效按钮先隐式聚焦（与点击行同口径），再执行动作。
pub fn apply_todo_button(state: &mut AppState, button: TodoButton) -> bool {
    if !todo_button_enabled(state, button) {
        return false;
    }
    let mut changed = focus_todo(state);
    changed |= match button {
        TodoButton::List => toggle_todo_scope_list(state),
        TodoButton::Global => {
            if state.todo.active_scope().is_global() {
                if *state.todo.scope_mode() == crate::app::state::todo::TodoScopeMode::PinnedGlobal
                {
                    false
                } else {
                    state
                        .todo
                        .set_scope_mode(crate::app::state::todo::TodoScopeMode::PinnedGlobal);
                    true
                }
            } else {
                enter_todo_scope(state, crate::app::state::todo::TodoScope::Global)
            }
        }
        TodoButton::Current => {
            let Some(target) = current_workspace_todo_scope(state) else {
                return changed;
            };
            if *state.todo.active_scope() == target {
                if *state.todo.scope_mode()
                    == crate::app::state::todo::TodoScopeMode::FollowWorkspace
                {
                    false
                } else {
                    state
                        .todo
                        .set_scope_mode(crate::app::state::todo::TodoScopeMode::FollowWorkspace);
                    true
                }
            } else {
                enter_todo_scope(state, target)
            }
        }
        TodoButton::New => begin_todo_edit(state, TodoEditTarget::New),
        TodoButton::Sort => sort_todos(state),
    };
    changed
}

/// 每轮绘制前把 Todo 列表的可见行数、各条目视觉行高与多行编辑视口起点同步落状态。
///
/// `app/` 拿不到布局，几何只有渲染层一个来源；这里只做一次纯算术。
pub fn resolve_todo_viewport(state: &mut AppState, panel: ratatui::layout::Rect) -> bool {
    let scope_visible = crate::ui::right_panel::todo::scope_list::visible_rows(panel);
    if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
        let mut changed = state.todo.scope_list.visible_rows != scope_visible;
        state.todo.scope_list.visible_rows = scope_visible;
        changed |= scope::clamp_scope_list_viewport(state);
        return changed;
    }
    state.todo.scope_list.visible_rows = scope_visible;
    let (rows, item_rows, edit_scroll_row, edit_text_width, edit_cont_width) =
        crate::ui::right_panel::todo::viewport_metrics(panel, state);
    state.todo.sync_viewport_indented(
        rows,
        item_rows,
        edit_scroll_row,
        edit_text_width,
        edit_cont_width,
    )
}

#[cfg(test)]
mod tests;
