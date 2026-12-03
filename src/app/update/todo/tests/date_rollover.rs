//! Todo 跨日日期同步测试：跟随新今日、历史日保护、编辑/拖拽暂缓、幂等与零点唤醒边界。

use super::*;

#[test]
fn viewing_old_today_advances_dates_clears_pointers_and_shows_rollover_banner() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    let ws_key = state.todo.active_workspace_key();
    state.todo.replace(vec![
        TodoRecord::new_on(
            "2026-10-30",
            "yesterday-open",
            TodoStatus::Todo,
            TodoPriority::P1,
            0,
        )
        .with_workspace_key(&ws_key),
    ]);

    state.todo_hover = Some(0);
    state.todo_row_click = Some((0, Instant::now()));
    state.todo_scroll_drag = Some(3);
    state.todo_input_drag = true;

    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");
    assert_eq!(state.todo.selected_date(), "2026-10-31");
    assert_eq!(state.todo_hover, None);
    assert_eq!(state.todo_row_click, None);
    assert_eq!(state.todo_scroll_drag, None);
    assert!(!state.todo_input_drag);
    assert!(state.todo.has_rollover_banner());
    assert_eq!(state.todo.past_incomplete_count(), 1);
}

#[test]
fn viewing_historical_date_advances_today_only_and_preserves_selected_date() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    assert!(select_todo_date(&mut state, "2026-10-28"));
    state.todo_hover = Some(0);

    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");
    assert_eq!(state.todo.selected_date(), "2026-10-28");
    assert_eq!(state.todo_hover, Some(0));
}

#[test]
fn editing_in_progress_defers_rollover_until_commit_or_cancel() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    assert!(begin_todo_edit(&mut state, TodoEditTarget::New));
    type_text(&mut state, "draft");

    assert!(!sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-30");
    assert_eq!(state.todo.selected_date(), "2026-10-30");
    assert!(state.todo.is_editing());
    assert_eq!(state.todo.editing().expect("editing").input.text(), "draft");

    assert!(commit_todo_edit(&mut state));
    assert_eq!(texts(&state), ["draft"]);
    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");
    assert_eq!(state.todo.selected_date(), "2026-10-31");

    let mut cancel_state = todo_state(&[]);
    cancel_state.todo.set_today_date("2026-10-30");
    let cancel_ws = cancel_state.todo.active_workspace_key();
    cancel_state.todo.replace(vec![
        TodoRecord::new_on(
            "2026-10-30",
            "keep",
            TodoStatus::Todo,
            TodoPriority::P1,
            0,
        )
        .with_workspace_key(&cancel_ws),
    ]);
    assert!(begin_todo_edit(
        &mut cancel_state,
        TodoEditTarget::Current(0)
    ));
    type_text(&mut cancel_state, "-wip");

    assert!(!sync_todo_today_date_to(&mut cancel_state, "2026-10-31"));
    assert!(cancel_state.todo.is_editing());
    assert_eq!(
        cancel_state.todo.editing().expect("editing").input.text(),
        "keep-wip"
    );

    assert!(cancel_todo_edit(&mut cancel_state));
    assert!(sync_todo_today_date_to(&mut cancel_state, "2026-10-31"));
    assert_eq!(cancel_state.todo.today_date(), "2026-10-31");
    assert_eq!(cancel_state.todo.selected_date(), "2026-10-31");
}

#[test]
fn dragging_in_progress_defers_rollover_until_drag_cleared() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    let ws_key = state.todo.active_workspace_key();
    state.todo.replace(vec![
        TodoRecord::new_on("2026-10-30", "a", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_workspace_key(&ws_key),
        TodoRecord::new_on("2026-10-30", "b", TodoStatus::Todo, TodoPriority::P1, 1)
            .with_workspace_key(&ws_key),
    ]);

    begin_todo_row_press(&mut state, 0, Instant::now());
    assert!(state.todo_drag.is_some());
    assert!(drag_todo_to(&mut state, Some(1)));

    assert!(!sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-30");

    finish_todo_drag(&mut state);
    assert!(state.todo_drag.is_none());
    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");
    assert_eq!(state.todo.selected_date(), "2026-10-31");
}

#[test]
fn same_or_empty_date_is_noop() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-31");

    assert!(!sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert!(!sync_todo_today_date_to(&mut state, ""));
}

#[test]
fn todo_day_rollover_deadline_is_bounded_within_61_seconds() {
    let now = Instant::now();
    let deadline = crate::app::update::todo_day_rollover_deadline(now);
    assert!(deadline > now);
    assert!(deadline <= now + Duration::from_secs(61));
}
