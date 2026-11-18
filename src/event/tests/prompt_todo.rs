//! Prompt 底部固定 Todo 栏鼠标点击与滚轮事件测试：解绑、切换状态、跳转 Todo 页与滚动。

use super::test_support::*;
use super::*;
use crate::app::effects::Effect;
use crate::app::state::RightTab;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

fn click(state: &mut AppState, geo: &crate::event::session::Geometry, column: u16, row: u16) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), column, row),
        state,
        &mut sessions,
        geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

fn wheel(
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

fn bound_prompt_state(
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

#[test]
fn clicking_close_status_and_body_triggers_unbind_toggle_and_jump() {
    let mut t1 = TodoRecord::new_on(
        "2026-11-18",
        "Ship feature",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    t1.id = "todo-ship".into();
    let mut t_other = TodoRecord::new_on(
        "2026-11-17",
        "Yesterday task",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    t_other.id = "todo-yest".into();

    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-yest".into()),
        vec![t1, t_other],
        Rect::new(0, 0, 120, 30),
    );
    assert_eq!(state.todo.selected_date(), "2026-11-18");

    // 1. 点击 `[ ]` 状态框 -> 原地切换为 InProgress 并产出 SaveTodo。
    let status =
        ui::right_panel::prompt::frame::prompt_todo_status_rect(geo.view.right_panel, &state)
            .expect("status rect");
    click(&mut state, &geo, status.x, status.y);
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SaveTodo { record } if record.id == "todo-yest" && record.status == TodoStatus::InProgress
    )));

    // 2. 点击正文区域 -> 切至 Todo 标签页、切换日期到 2026-11-17 并选中该条。
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    click(&mut state, &geo, body.x + 8, body.y);
    assert_eq!(state.right_tab, RightTab::Todo);
    assert_eq!(state.todo.selected_date(), "2026-11-17");
    assert_eq!(
        state.todo.selected_item().map(|r| r.id.as_str()),
        Some("todo-yest")
    );

    // 切回 Prompt 后点击 `[x]` -> 解绑。
    assert!(update::select_right_tab(&mut state, RightTab::Prompt));
    let close =
        ui::right_panel::prompt::frame::prompt_todo_close_rect(geo.view.right_panel, &state)
            .expect("close rect");
    click(&mut state, &geo, close.x, close.y);
    assert_eq!(update::current_editing_page_todo_binding(&state), None);
}

#[test]
fn wheel_over_bound_todo_bar_scrolls_independently() {
    let mut todos = Vec::new();
    for idx in 0..8 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Member {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-tall".into()));
        r.id = format!("m-{idx}");
        todos.push(r);
    }
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-tall".into()),
        todos,
        Rect::new(0, 0, 120, 14),
    );
    state
        .prompt
        .set_text("line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10");
    let before_prompt_scroll = state.prompt.scroll();

    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        body.x + 1,
        body.y,
    );
    assert!(state.prompt_owner().prompt_panel.todo_scroll > 0);
    assert_eq!(
        state.prompt.scroll(),
        before_prompt_scroll,
        "不穿透滚动上方编辑器"
    );
}
