//! Todo 面板键盘与粘贴事件处理：列表态快捷键与行内编辑态输入处理。

use std::time::Instant;

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::state::todo::TodoViewMode;
use crate::app::state::{AppState, TodoEditTarget};
use crate::app::toast::{Toast, ToastKind};
use crate::input::TodoKey;

use super::group::{
    cycle_editing_status, cycle_todo_status, group_todo_with_next, split_todo_from_group,
    ungroup_todo_all,
};
use super::{
    apply_todo_scope_paste, apply_todo_scope_search, begin_todo_edit, blur_todo, cancel_todo_edit,
    clear_todo_scope_search, commit_todo_edit, cut_todo_scope_search, cycle_todo_priority,
    delete_todo_selected, enter_selected_todo_scope, move_todo_scope_selection,
    move_todo_selection, shift_todo_day, sort_todos, toggle_todo_scope_list,
};

/// todo 按键总入口：按视图模式（`ScopeList` / `Items`）与 `editing` 分派。
pub fn apply_todo_key(state: &mut AppState, key: TodoKey) -> bool {
    state.todo_drag = None;
    if state.todo.view_mode() == TodoViewMode::ScopeList {
        return apply_scope_list_key(state, key);
    }
    if key == TodoKey::Esc && super::super::escape_clear_selection(state) {
        return true;
    }
    if state.todo.is_editing() {
        return apply_edit_key(state, key);
    }
    apply_list_key(state, key)
}

/// 作用域列表管理视图按键：导航/回车切入/Esc 返回或清选区/Ctrl+L 返回/搜索框单行编辑。
fn apply_scope_list_key(state: &mut AppState, key: TodoKey) -> bool {
    match key {
        TodoKey::ToggleList => toggle_todo_scope_list(state),
        TodoKey::Up => move_todo_scope_selection(state, -1),
        TodoKey::Down => move_todo_scope_selection(state, 1),
        TodoKey::Enter => enter_selected_todo_scope(state),
        TodoKey::Esc => {
            if state.todo.scope_list.search.has_selection() {
                state.todo.scope_list.search.clear_selection();
                state.todo_input_drag = false;
                return true;
            }
            if super::super::escape_clear_selection(state) {
                return true;
            }
            toggle_todo_scope_list(state)
        }
        TodoKey::Clear => {
            if let Some(selected) = state.todo.scope_list.search.selected_text() {
                state.effects.push(Effect::CopyToClipboard {
                    text: selected,
                    anchor: Some(state.prompt.id()),
                });
                return true;
            }
            clear_todo_scope_search(state)
        }
        TodoKey::Cut => {
            let Some(text) = cut_todo_scope_search(state) else {
                return false;
            };
            if !text.is_empty() {
                state.effects.push(Effect::CopyToClipboard {
                    text,
                    anchor: Some(state.prompt.id()),
                });
            }
            true
        }
        TodoKey::Tab | TodoKey::ShiftEnter | TodoKey::CtrlEnter => false,
        TodoKey::Char(ch) => apply_todo_scope_search(state, &EditorCommand::InsertChar(ch)),
        TodoKey::Space => apply_todo_scope_search(state, &EditorCommand::InsertChar(' ')),
        TodoKey::Backspace => apply_todo_scope_search(state, &EditorCommand::Backspace),
        TodoKey::Delete => apply_todo_scope_search(state, &EditorCommand::Delete),
        TodoKey::Left => apply_todo_scope_search(state, &EditorCommand::Left),
        TodoKey::Right => apply_todo_scope_search(state, &EditorCommand::Right),
        TodoKey::Home | TodoKey::LineStart => {
            apply_todo_scope_search(state, &EditorCommand::LineStart)
        }
        TodoKey::End | TodoKey::LineEnd => apply_todo_scope_search(state, &EditorCommand::LineEnd),
        TodoKey::SelectAll => apply_todo_scope_search(state, &EditorCommand::SelectAll),
        TodoKey::DeleteToLineStart => {
            apply_todo_scope_search(state, &EditorCommand::DeleteToLineStart)
        }
        TodoKey::DeleteToLineEnd => apply_todo_scope_search(state, &EditorCommand::DeleteToLineEnd),
        TodoKey::WordLeft => apply_todo_scope_search(state, &EditorCommand::WordLeft),
        TodoKey::WordRight => apply_todo_scope_search(state, &EditorCommand::WordRight),
        TodoKey::DeleteWordBackward => {
            apply_todo_scope_search(state, &EditorCommand::DeleteWordBackward)
        }
        TodoKey::DeleteWordForward => {
            apply_todo_scope_search(state, &EditorCommand::DeleteWordForward)
        }
        TodoKey::Undo => apply_todo_scope_search(state, &EditorCommand::Undo),
        TodoKey::Redo => apply_todo_scope_search(state, &EditorCommand::Redo),
    }
}

/// 编辑态按键。
fn apply_edit_key(state: &mut AppState, key: TodoKey) -> bool {
    if let Some(result) = apply_type_panel_key(state, key) {
        return result;
    }
    let changed = apply_edit_text_key(state, key);
    changed | state.todo.sync_type_panel()
}

/// `/` 类型面板打开时的专用按键；未命中面板语义时返回 None 走常规编辑处理。
fn apply_type_panel_key(state: &mut AppState, key: TodoKey) -> Option<bool> {
    if !state.todo.type_panel_open() {
        return None;
    }
    let result = match key {
        TodoKey::Up => state.todo.move_type_panel(-1),
        TodoKey::Down => state.todo.move_type_panel(1),
        TodoKey::Left => state.todo.switch_type_panel_tab(-1),
        TodoKey::Right => state.todo.switch_type_panel_tab(1),
        TodoKey::Tab => adopt_active_type_with_feedback(state),
        TodoKey::Enter => {
            if state.todo.type_panel_candidates().is_empty() {
                return Some(commit_todo_edit(state));
            }
            adopt_active_type_with_feedback(state)
        }
        TodoKey::Esc => return Some(state.todo.dismiss_type_panel()),
        _ => return None,
    };
    Some(result | state.todo.scroll_to_edit())
}

/// 采纳当前高亮的 `/` 类型候选；若超出最大长度上限则拒绝修改并弹右侧面板警告提示。
fn adopt_active_type_with_feedback(state: &mut AppState) -> bool {
    let candidates = state.todo.type_panel_candidates();
    if candidates.get(state.todo.type_panel_active()).is_none() {
        return false;
    }
    if state.todo.adopt_type_panel_active() {
        return true;
    }
    super::super::show_toast(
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

/// 编辑态文本与光标输入。
fn apply_edit_text_key(state: &mut AppState, key: TodoKey) -> bool {
    match key {
        // 单行输入：`Enter` 提交；`Shift+Enter` 提交后新建独立条目；
        // `Ctrl+Enter` 提交后新建组内条目（独立条目延迟成组）。
        TodoKey::Enter => commit_todo_edit(state),
        TodoKey::ShiftEnter => begin_new_todo(state, false),
        TodoKey::CtrlEnter => begin_new_todo(state, true),
        TodoKey::Esc => cancel_todo_edit(state),
        TodoKey::Clear => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            if let Some(selected) = input.selected_text() {
                state.effects.push(Effect::CopyToClipboard {
                    text: selected,
                    anchor: None,
                });
                return true;
            }
            if input.text().is_empty() {
                return false;
            }
            input.clear();
            true
        }
        TodoKey::Backspace => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let before_cursor = input.cursor();
            let had_sel = input.selection().is_some();
            input.backspace();
            input.text().len() != before_len || input.cursor() != before_cursor || had_sel
        }
        TodoKey::Delete => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let had_sel = input.selection().is_some();
            input.delete();
            input.text().len() != before_len || had_sel
        }
        TodoKey::Left => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_left();
            input.cursor() != before || had_sel
        }
        TodoKey::Right => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_right();
            input.cursor() != before || had_sel
        }
        TodoKey::Home | TodoKey::LineStart => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_home();
            input.cursor() != before || had_sel
        }
        TodoKey::End | TodoKey::LineEnd => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_end();
            input.cursor() != before || had_sel
        }
        TodoKey::SelectAll => {
            if state.todo.edit_input().is_none() {
                return false;
            }
            super::super::clear_selection(state);
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            input.select_all();
            true
        }
        TodoKey::DeleteToLineStart => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let had_sel = input.selection().is_some();
            input.delete_to_line_start();
            input.text().len() != before_len || had_sel
        }
        TodoKey::DeleteToLineEnd => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let had_sel = input.selection().is_some();
            input.delete_to_line_end();
            input.text().len() != before_len || had_sel
        }
        TodoKey::Undo => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            input.undo()
        }
        TodoKey::Redo => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            input.redo()
        }
        TodoKey::Cut => {
            let text = state
                .todo
                .edit_input_mut()
                .and_then(|input| input.cut_selected());
            let Some(text) = text else {
                return false;
            };
            if !text.is_empty() {
                let anchor = Some(state.prompt.id());
                state.effects.push(Effect::CopyToClipboard { text, anchor });
            }
            true
        }
        TodoKey::WordLeft => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_word_left();
            input.cursor() != before || had_sel
        }
        TodoKey::WordRight => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            input.move_word_right();
            input.cursor() != before || had_sel
        }
        TodoKey::DeleteWordBackward => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let had_sel = input.selection().is_some();
            input.delete_word_backward();
            input.text().len() != before_len || had_sel
        }
        TodoKey::DeleteWordForward => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before_len = input.text().len();
            let had_sel = input.selection().is_some();
            input.delete_word_forward();
            input.text().len() != before_len || had_sel
        }
        TodoKey::Char(ch) => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            insert_bounded(input, ch)
        }
        TodoKey::Space => {
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            insert_bounded(input, ' ')
        }
        // 编辑态 `Tab`：循环切换该条目的状态（不退出编辑），对齐列表态 `Space`。
        TodoKey::Tab => cycle_editing_status(state),
        TodoKey::ToggleList => toggle_todo_scope_list(state),
        // 编辑态上下键：在软折行视觉行间移动光标，不退出编辑、不切行。
        TodoKey::Up | TodoKey::Down => {
            let first_width = state.todo.edit_text_width();
            let cont_width = state.todo.edit_cont_width();
            if first_width == 0 {
                return false;
            }
            let Some(input) = state.todo.edit_input_mut() else {
                return false;
            };
            let before = input.cursor();
            let had_sel = input.selection().is_some();
            match key {
                TodoKey::Up => input.move_up_wrapped_indented(first_width, cont_width),
                TodoKey::Down => input.move_down_wrapped_indented(first_width, cont_width),
                _ => {}
            }
            input.cursor() != before || had_sel
        }
    }
}

/// 新建待办：先提交在途编辑，再以**提交后的选中项**为基准打开新建现场。
///
/// `grouped` 为真走 `Ctrl+Enter` 语义（组内新建；独立条目延迟成组），
/// 否则走 `Shift+Enter` 语义（所在整块之后新建独立条目）。
fn begin_new_todo(state: &mut AppState, grouped: bool) -> bool {
    let mut changed = commit_todo_edit(state);
    let target = match (state.todo.selected(), grouped) {
        (Some(index), true) => TodoEditTarget::AfterGrouped(index),
        (Some(index), false) => TodoEditTarget::AfterStandalone(index),
        // 空列表 / 无选中：独立条目落到列表末尾（空列表即 0）。
        (None, _) => TodoEditTarget::New,
    };
    changed |= begin_todo_edit(state, target);
    changed
}

/// 列表态按键。
fn apply_list_key(state: &mut AppState, key: TodoKey) -> bool {
    if !matches!(key, TodoKey::Char('g')) {
        state.todo.set_pending_g(false);
    }
    match key {
        TodoKey::Up => move_todo_selection(state, -1),
        TodoKey::Down => move_todo_selection(state, 1),
        TodoKey::Space => cycle_todo_status(state),
        // `Tab` 切状态（与编辑态同义）：进入编辑走双击 / `e` / 右键菜单 `Edit`。
        TodoKey::Tab => cycle_todo_status(state),
        // `Enter` 编辑当前项（对齐 lx-agent 点行即改）；`Shift+Enter` 新建独立条目，
        // `Ctrl+Enter` 新建组内条目。
        TodoKey::Enter => match state.todo.selected() {
            Some(index) => begin_todo_edit(state, TodoEditTarget::Current(index)),
            None => begin_todo_edit(state, TodoEditTarget::New),
        },
        TodoKey::ShiftEnter => begin_new_todo(state, false),
        TodoKey::CtrlEnter => begin_new_todo(state, true),
        // 列表态 Esc 留在 Todo 面板内（不切回主内容区），避免连续按 Esc 退出编辑或列表管理时误失焦；
        // 需要主动退回主区仍可通过 `q` 或鼠标点击。
        TodoKey::Esc => false,
        TodoKey::ToggleList => toggle_todo_scope_list(state),
        // 列表态完全移除/吞掉撤销与重做，不恢复已删除待办项。
        TodoKey::Undo | TodoKey::Redo => false,
        TodoKey::Clear => false,
        TodoKey::Backspace
        | TodoKey::Delete
        | TodoKey::Left
        | TodoKey::Right
        | TodoKey::WordLeft
        | TodoKey::WordRight
        | TodoKey::Home
        | TodoKey::End
        | TodoKey::LineStart
        | TodoKey::LineEnd
        | TodoKey::SelectAll
        | TodoKey::DeleteToLineStart
        | TodoKey::DeleteToLineEnd
        | TodoKey::DeleteWordBackward
        | TodoKey::DeleteWordForward
        | TodoKey::Cut => false,
        TodoKey::Char(ch) => apply_todo_command(state, ch),
    }
}

/// 列表态字符命令。
fn apply_todo_command(state: &mut AppState, ch: char) -> bool {
    match ch {
        'j' => move_todo_selection(state, 1),
        'k' => move_todo_selection(state, -1),
        'g' => {
            // 两个 `g` 跳首；中间任何非 `g` 命令都会经由 `pending_g` 重置。
            if state.todo.pending_g() {
                state.todo.set_pending_g(false);
                move_todo_selection(state, isize::MIN)
            } else {
                state.todo.set_pending_g(true);
                false
            }
        }
        'G' => {
            state.todo.set_pending_g(false);
            move_todo_selection(state, isize::MAX)
        }
        'a' => begin_todo_edit(state, TodoEditTarget::New),
        'o' => {
            let index = state.todo.selected().unwrap_or(0);
            begin_todo_edit(state, TodoEditTarget::After(index))
        }
        'e' => match state.todo.selected() {
            Some(index) => begin_todo_edit(state, TodoEditTarget::Current(index)),
            None => false,
        },
        'd' => delete_todo_selected(state),
        'm' => group_todo_with_next(state),
        'u' => split_todo_from_group(state),
        'U' => ungroup_todo_all(state),
        'p' | 'P' => {
            state.todo.set_pending_g(false);
            cycle_todo_priority(state)
        }
        's' | 'S' => {
            state.todo.set_pending_g(false);
            sort_todos(state)
        }
        '[' => {
            state.todo.set_pending_g(false);
            shift_todo_day(state, -1)
        }
        ']' => {
            state.todo.set_pending_g(false);
            shift_todo_day(state, 1)
        }
        'q' => blur_todo(state),
        _ => {
            state.todo.set_pending_g(false);
            false
        }
    }
}

/// 粘贴：列表管理态写入搜索框，编辑态写入条目输入框，常规列表态吞掉。
pub fn apply_todo_paste(state: &mut AppState, text: &str) -> bool {
    if state.todo.view_mode() == TodoViewMode::ScopeList {
        return apply_todo_scope_paste(state, text);
    }
    let changed = {
        let Some(input) = state.todo.edit_input_mut() else {
            return false;
        };
        let selected_len = input.selection().map_or(0, |(s, e)| e.saturating_sub(s));
        let remaining_chars = input.text().chars().count().saturating_sub(selected_len);
        let room = crate::db::todo::MAX_TODO_TEXT_CHARS.saturating_sub(remaining_chars);
        if room == 0 {
            return false;
        }
        let clipped: String = text.chars().take(room).collect();
        input.insert_str(&clipped)
    };
    changed | state.todo.sync_type_panel()
}

/// 在输入框里插入一个字符；已达上限时吞掉（返回 false，不产生变化）。
fn insert_bounded(input: &mut crate::app::overlay::TextInput, ch: char) -> bool {
    let selected_len = input.selection().map_or(0, |(s, e)| e.saturating_sub(s));
    let remaining_chars = input.text().chars().count().saturating_sub(selected_len);
    if remaining_chars >= crate::db::todo::MAX_TODO_TEXT_CHARS {
        return false;
    }
    input.insert_char(ch);
    true
}
