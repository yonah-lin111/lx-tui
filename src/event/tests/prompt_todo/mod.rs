//! Prompt 底部固定 Todo 栏鼠标/键盘事件测试：共用夹具与场景子模块入口。

use super::test_support::*;
use super::*;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

mod buttons;
mod chooser;
mod multi_click;
mod selection;

pub(super) fn click(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    column: u16,
    row: u16,
) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Down(MouseButton::Left),
        column,
        row,
    );
}

pub(super) fn send_mouse(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(kind, column, row),
        state,
        &mut sessions,
        geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

pub(super) fn mouse_drag(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    column: u16,
    row: u16,
) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Drag(MouseButton::Left),
        column,
        row,
    );
}

pub(super) fn mouse_up(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    column: u16,
    row: u16,
) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Up(MouseButton::Left),
        column,
        row,
    );
}

pub(super) fn drag(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    from: (u16, u16),
    to: (u16, u16),
) {
    click(state, geo, from.0, from.1);
    mouse_drag(state, geo, to.0, to.1);
    mouse_up(state, geo, to.0, to.1);
}

pub(super) fn press_key(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    key: KeyEvent,
) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(key),
        state,
        &mut sessions,
        geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

pub(super) fn wheel(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) {
    send_mouse(state, geo, kind, column, row);
}

pub(super) fn bound_prompt_state(
    binding: PromptTodoBinding,
    todos: Vec<TodoRecord>,
    screen: Rect,
) -> (AppState, crate::event::session::Geometry) {
    let mut state = paged_prompt_state();
    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    state.todo.replace(todos);
    assert!(update::set_current_page_todo_binding(
        &mut state,
        Some(binding)
    ));
    state.effects.clear();
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    update::resize_panes(&mut state, &geo.rects);
    (state, geo)
}

/// Todo 正文某一行的屏幕几何：`(文本起始列, 行号)`。
pub(super) fn text_origin(
    state: &AppState,
    geo: &crate::event::session::Geometry,
    row: usize,
) -> (u16, u16) {
    use crate::app::prompt::geometry::{BoundTodoRow, PROMPT_TODO_GROUP_BRANCH_WIDTH};
    use crate::ui::right_panel::prompt::{frame, todo_bar};

    let panel = geo.view.right_panel;
    let split = frame::prompt_split(panel, state);
    let divider = split.todo_divider.expect("todo divider");
    let area = split.todo_text.expect("todo text area");
    let (_, layout) = frame::bound_todo_for_panel(panel, state).expect("bound todo layout");
    let paint = todo_bar::paint_area(divider, area, layout.rows.len(), split.todo_visible_rows);
    let block_x = todo_bar::todo_block_start_x(paint, &layout.rows);
    let prefix = match layout.rows.get(row) {
        Some(BoundTodoRow::Item { grouped, .. }) if *grouped => PROMPT_TODO_GROUP_BRANCH_WIDTH,
        _ => 0,
    };
    let screen_row =
        paint.y + u16::try_from(row - state.prompt_owner().prompt_panel.todo_scroll).unwrap();
    (block_x + prefix, screen_row)
}

pub(super) fn item_todo(id: &str, text: &str, status: TodoStatus) -> TodoRecord {
    let mut record = TodoRecord::new_on("2026-11-18", text, status, TodoPriority::P1, 0);
    record.id = id.into();
    record
}

pub(super) fn grouped_todo(id: &str, text: &str, pos: i64, group_id: &str) -> TodoRecord {
    let mut record =
        TodoRecord::new_on("2026-11-18", text, TodoStatus::Todo, TodoPriority::P1, pos)
            .with_group_id(Some(group_id.into()));
    record.id = id.into();
    record
}

pub(super) fn overflow_group_todos(group_id: &str, prefix: &str, count: i64) -> Vec<TodoRecord> {
    (0..count)
        .map(|idx| {
            grouped_todo(
                &format!("{prefix}-{idx}"),
                &format!("Member {idx}"),
                idx,
                group_id,
            )
        })
        .collect()
}

pub(super) fn copied_message(text: &str) -> String {
    crate::ui::text::toast_copied(text)
}

pub(super) fn multi_click_down(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    clicks: u8,
    column: u16,
    row: u16,
) {
    for _ in 1..clicks {
        click(state, geo, column, row);
        mouse_up(state, geo, column, row);
    }
    click(state, geo, column, row);
}

pub(super) fn multi_click(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    clicks: u8,
    column: u16,
    row: u16,
) {
    multi_click_down(state, geo, clicks, column, row);
    mouse_up(state, geo, column, row);
}

pub(super) fn todo_copied(
    state: &AppState,
    geo: &crate::event::session::Geometry,
) -> Option<String> {
    ui::right_panel::prompt::frame::prompt_todo_copy_text(geo.view.right_panel, state)
}

pub(super) fn assert_copy_shortcut_toast_and_highlight(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    key: KeyEvent,
    expected: &str,
) {
    state.toast = None;
    press_key(state, geo, key);
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(toast.anchor, Some(state.prompt.id()));
    assert_eq!(
        toast.title.as_deref(),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert_eq!(toast.message, copied_message(expected));
    assert!(
        state.prompt_todo_selection.is_some(),
        "复制后保留 Todo 高亮"
    );
}
