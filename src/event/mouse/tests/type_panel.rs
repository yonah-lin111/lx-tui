//! `@` 类型命令面板鼠标交互：点击采纳、悬停高亮与滚轮滚动。

use super::*;
use crate::app::state::TodoEditTarget;
use crate::app::update;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};
use crate::input::TodoKey;

fn todo_panel_state(custom: usize) -> AppState {
    let mut state = AppState::demo();
    assert!(update::select_right_tab(
        &mut state,
        crate::app::state::RightTab::Todo
    ));
    if custom > 0 {
        let custom = (0..custom)
            .map(|index| CustomTodoType {
                name: format!("tag{index}"),
                color: TodoTypeColor::Indigo,
            })
            .collect();
        assert!(state.todo.set_types(TodoTypesConfig {
            custom_types: custom
        }));
    }
    let today = state.todo.today_date().to_string();
    let records = (0..4)
        .map(|index| {
            crate::db::todo::TodoRecord::new_on(
                &today,
                format!("item {index}"),
                crate::db::todo::TodoStatus::Todo,
                crate::db::todo::TodoPriority::P1,
                index as i64,
            )
        })
        .collect();
    state.todo.replace(records);
    assert!(update::begin_todo_edit(&mut state, TodoEditTarget::New));
    assert!(update::apply_todo_key(&mut state, TodoKey::Char('@')));
    state
}

fn panel_rect(state: &AppState, geo: &Geometry) -> Rect {
    ui::right_panel::todo::type_panel_rect(geo.view.right_panel, state).expect("panel visible")
}

fn content(rect: Rect) -> Rect {
    Rect {
        x: rect.x + 1,
        y: rect.y + 1,
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

fn edit_text(state: &AppState) -> String {
    state
        .todo
        .editing()
        .map(|edit| edit.input.text().to_string())
        .unwrap_or_default()
}

#[test]
fn click_on_candidate_row_adopts_type_without_committing_edit() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let rect = panel_rect(&state, &geo);
    let list = ui::right_panel::todo::list_rect(geo.view.right_panel);
    assert_eq!(rect.x, list.x, "面板左对齐列表内容区");
    assert_eq!(rect.width, list.width, "面板占满列表内容区整宽");
    let inner = content(rect);
    let initial_len = state.todo.len();

    // 行 1 对应内置候选 bug（行 0 是 add）。
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        inner.x.saturating_add(2),
        inner.y.saturating_add(1)
    ));

    assert_eq!(edit_text(&state), "bug: ", "点击直接采纳候选");
    assert!(state.todo.is_editing(), "点击候选不提交、不关闭编辑");
    assert!(!state.todo.type_panel_open(), "采纳后面板关闭");
    assert_eq!(state.todo.len(), initial_len, "未提交前不产生条目");
}

#[test]
fn hover_on_candidate_row_moves_highlight_and_clears_row_hover() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let rect = panel_rect(&state, &geo);
    let inner = content(rect);
    assert_eq!(state.todo.type_panel_active(), 0);

    assert!(move_to(
        &mut state,
        &geo,
        &config,
        inner.x.saturating_add(2),
        inner.y.saturating_add(2)
    ));

    assert_eq!(state.todo.type_panel_active(), 2, "悬停行成为高亮");
    assert_eq!(state.todo_hover, None, "面板盖住的列表行不得同时悬停");
}

#[test]
fn wheel_over_panel_scrolls_candidates_not_underlying_todo_list() {
    let config = desktop_config();
    let mut state = todo_panel_state(10);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let rect = panel_rect(&state, &geo);
    let inner = content(rect);
    assert_eq!(state.todo.type_panel_scroll(), 0);
    let list_scroll = state.todo.scroll();

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        inner.x.saturating_add(2),
        inner.y
    ));
    assert!(state.todo.type_panel_scroll() > 0, "滚轮滚动候选视口");
    assert_eq!(state.todo.scroll(), list_scroll, "底层 Todo 列表不动");

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollUp,
        inner.x.saturating_add(2),
        inner.y
    ));
    assert_eq!(state.todo.type_panel_scroll(), 0, "向上滚回顶部");
}
