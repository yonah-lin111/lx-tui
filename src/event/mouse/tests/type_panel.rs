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

#[test]
fn right_click_on_panel_does_not_open_menu_or_commit_edit() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let rect = panel_rect(&state, &geo);
    let inner = content(rect);
    let initial_len = state.todo.len();

    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(
            MouseEventKind::Down(MouseButton::Right),
            inner.x.saturating_add(2),
            inner.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );

    assert!(state.overlay.is_none(), "右键面板不得弹出底层列表右键菜单");
    assert!(state.todo.is_editing(), "右键面板不得误提交或退出编辑");
    assert!(
        state.todo.type_panel_open(),
        "右键面板后 `@Types` 面板保持打开"
    );
    assert_eq!(edit_text(&state), "@", "编辑缓冲保持原样");
    assert_eq!(state.todo.len(), initial_len, "不得误提交新条目");
}

#[test]
fn mouse_click_cursor_reopens_dismissed_type_panel_and_syncs_query() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    // 已有 "@bu rest"，先按 Esc 抑制面板。
    for ch in ['b', 'u', ' ', 'r', 'e', 's', 't'] {
        assert!(update::apply_todo_key(&mut state, TodoKey::Char(ch)));
    }
    // 把光标移回 "@bu" 末尾使面板打开，再按 Esc 抑制。
    for _ in 0..5 {
        assert!(update::apply_todo_key(&mut state, TodoKey::Left));
    }
    assert!(state.todo.type_panel_open());
    assert!(update::apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.type_panel_open(), "Esc 抑制后应关闭面板");

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    // 扫描右栏内编辑行，找到 "rest"（索引 6）与 "@bu"（索引 2）对应的精确屏幕坐标。
    let mut rest_pos = None;
    let mut query_pos = None;
    for row in geo.view.right_panel.y..geo.view.right_panel.bottom() {
        for col in geo.view.right_panel.x..geo.view.right_panel.right() {
            if let Some(idx) =
                ui::right_panel::todo::edit_input_char_at(geo.view.right_panel, &state, col, row)
            {
                if idx == 6 && rest_pos.is_none() {
                    rest_pos = Some((col, row));
                }
                if idx == 2 && query_pos.is_none() {
                    query_pos = Some((col, row));
                }
            }
        }
    }
    let (rest_col, rest_row) = rest_pos.expect("find rest column");
    let (query_col, query_row) = query_pos.expect("find @bu column");

    let mut sessions = HashMap::new();
    let mut dirty = false;
    let mut cache = ui::RenderCache::default();
    // 鼠标点击 "rest" 离开首 token，重置 dismissed。
    handle_mouse_event(
        mouse_event(MouseEventKind::Down(MouseButton::Left), rest_col, rest_row),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!state.todo.type_panel_open(), "光标在 rest 时面板保持关闭");

    // 再点击回 "@bu" 内，面板应重新弹出且查询同步。
    handle_mouse_event(
        mouse_event(
            MouseEventKind::Down(MouseButton::Left),
            query_col,
            query_row,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state.todo.type_panel_open(),
        "鼠标移出首 token 再点回后应重置 dismissed 并重开面板"
    );
    let names: Vec<String> = state
        .todo
        .type_panel_candidates()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    assert_eq!(names, vec!["bug".to_string()]);
}
