//! Todo 日程导航测试：相邻天切换（`‹` / `›` 与 `[` / `]`）及右上角翻周（`< DD-DD >`）。

use super::*;

#[test]
fn shift_day_and_brackets_move_adjacent_days_and_flip_week_on_boundary() {
    let mut state = todo_state(&[]);
    // 2026-11-16 是周一，2026-11-22 是周日。
    state.todo.set_today_date("2026-11-16");
    assert_eq!(state.todo.selected_date(), "2026-11-16");

    // 向前一天跨越周一边界，切到上一周周日 2026-11-15，周条同步翻周。
    assert!(shift_todo_day(&mut state, -1));
    assert_eq!(state.todo.selected_date(), "2026-11-15");
    assert_eq!(state.todo.week_days()[0].date, "2026-11-09");
    assert_eq!(state.todo.week_days()[6].date, "2026-11-15");

    // 键盘 `]` 向前切换相邻一天，回到 2026-11-16（周一）并翻回当周。
    assert!(apply_todo_key(&mut state, TodoKey::Char(']')));
    assert_eq!(state.todo.selected_date(), "2026-11-16");
    assert_eq!(state.todo.week_days()[0].date, "2026-11-16");
    assert_eq!(state.todo.week_days()[6].date, "2026-11-22");

    // 键盘 `[` 向后切换相邻一天。
    assert!(apply_todo_key(&mut state, TodoKey::Char('[')));
    assert_eq!(state.todo.selected_date(), "2026-11-15");

    // 右上角翻周按钮调用 shift_todo_week，按 ±7 天翻周。
    assert!(shift_todo_week(&mut state, 1));
    assert_eq!(state.todo.selected_date(), "2026-11-22");
    assert!(shift_todo_week(&mut state, -1));
    assert_eq!(state.todo.selected_date(), "2026-11-15");
}
