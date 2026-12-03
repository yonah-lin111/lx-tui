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
        TodoRecord::new_on("2026-10-30", "keep", TodoStatus::Todo, TodoPriority::P1, 0)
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

#[test]
fn open_todo_chooser_refreshes_candidates_immediately_on_rollover() {
    use crate::app::actions::EditorCommand;
    use crate::app::markdown::{SlashPanelKind, TodoChooserTab};
    use crate::app::update::{apply_editor, apply_prompt_tree, edit_prompt_item};
    use crate::db::{PromptPageRecord, PromptRecord};

    let mut state = AppState::demo();
    let prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "Alpha".into(),
        content: String::new(),
        active_page_id: Some(100),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: String::new(),
            updated_at: 0,
            todo_binding: None,
        }],
    }];
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws"),
        Vec::new(),
        prompts,
    );
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/ws"));
    state.prompt.resize(40, 12);
    assert!(edit_prompt_item(&mut state, 0, 10));

    state.todo.set_today_date("2026-10-30");
    let _ = state.todo.select_date("2026-10-30");
    let ws_key = super::scope::desired_workspace_scope(&state).to_db_key();
    let mut d1 = TodoRecord::new_on(
        "2026-10-30",
        "day1-task",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(&ws_key);
    d1.id = "todo-d1".into();
    let mut d2 = TodoRecord::new_on(
        "2026-10-31",
        "day2-task",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(&ws_key);
    d2.id = "todo-d2".into();
    state.todo.replace(vec![d1, d2]);

    for ch in "/addTodo".chars() {
        apply_editor(&mut state, EditorCommand::InsertChar(ch));
    }
    apply_editor(&mut state, EditorCommand::Newline);

    let chooser = state.prompt.slash_panel().expect("TodoChooser open");
    assert_eq!(
        chooser.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: false,
        }
    );
    assert_eq!(chooser.items().len(), 1);
    assert!(chooser.items()[0].name.contains("day1-task"));

    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    let chooser = state.prompt.slash_panel().expect("TodoChooser refreshed");
    assert_eq!(
        chooser.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: false,
        }
    );
    assert_eq!(chooser.items().len(), 1);
    assert!(chooser.items()[0].name.contains("day2-task"));
}

#[test]
fn todo_overlays_defer_rollover_until_closed() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    let ws_key = state.todo.active_workspace_key();
    let mut record = TodoRecord::new_on(
        "2026-10-30",
        "menu-target",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(&ws_key);
    record.id = "todo-overlay-1".into();
    state.todo.replace(vec![record]);

    open_todo_item_menu(&mut state, "todo-overlay-1", (0, 0));
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if matches!(m.target, OverlayTarget::TodoItem { .. })
    ));
    assert!(!sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-30");

    state.overlay = None;
    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");

    open_todo_blank_menu(&mut state, (0, 0));
    assert!(matches!(
        state.overlay,
        Some(Overlay::Menu(ref m)) if matches!(m.target, OverlayTarget::TodoBlank)
    ));
    assert!(!sync_todo_today_date_to(&mut state, "2026-11-01"));
    assert_eq!(state.todo.today_date(), "2026-10-31");

    state.overlay = None;
    assert!(sync_todo_today_date_to(&mut state, "2026-11-01"));
    assert_eq!(state.todo.today_date(), "2026-11-01");

    let mut move_state = todo_state(&[]);
    move_state.todo.set_today_date("2026-10-30");
    let move_ws = move_state.todo.active_workspace_key();
    let mut move_record = TodoRecord::new_on(
        "2026-10-30",
        "move-target",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(&move_ws);
    move_record.id = "todo-move-1".into();
    move_state.todo.replace(vec![move_record]);

    assert!(open_move_todo_dialog(&mut move_state, "todo-move-1".into()));
    assert!(matches!(move_state.overlay, Some(Overlay::MoveTodo(_))));
    assert!(!sync_todo_today_date_to(&mut move_state, "2026-10-31"));
    assert_eq!(move_state.todo.today_date(), "2026-10-30");

    move_state.overlay = None;
    assert!(sync_todo_today_date_to(&mut move_state, "2026-10-31"));
    assert_eq!(move_state.todo.today_date(), "2026-10-31");
}

#[test]
fn scope_list_mode_preserves_todo_input_drag_during_rollover() {
    let mut state = todo_state(&[]);
    state.todo.set_today_date("2026-10-30");
    assert!(toggle_todo_scope_list(&mut state));
    assert_eq!(state.todo.view_mode(), TodoViewMode::ScopeList);
    state.todo_input_drag = true;

    assert!(sync_todo_today_date_to(&mut state, "2026-10-31"));
    assert_eq!(state.todo.today_date(), "2026-10-31");
    assert_eq!(state.todo.selected_date(), "2026-10-31");
    assert!(state.todo_input_drag);
}
