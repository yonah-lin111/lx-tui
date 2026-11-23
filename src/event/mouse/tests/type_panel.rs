//! `/` 类型命令面板鼠标交互：顶栏 Tab 点击切换、点击采纳、悬停高亮（不动视口）与滚轮滚动（不动高亮）。

use super::*;
use crate::app::state::TodoEditTarget;
use crate::app::state::todo::TodoTypeTab;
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
    assert!(update::apply_todo_key(&mut state, TodoKey::Char('/')));
    state
}

fn panel_layout(state: &AppState, geo: &Geometry) -> ui::widgets::command_panel::PanelLayout {
    ui::right_panel::todo::todo_type_panel_layout(geo.view.right_panel, state)
        .expect("panel visible")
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
    let layout = panel_layout(&state, &geo);
    let list = ui::right_panel::todo::list_rect(geo.view.right_panel);
    assert_eq!(layout.rect.x, list.x, "面板左对齐列表内容区");
    assert_eq!(layout.rect.width, list.width, "面板占满列表内容区整宽");
    let content = layout.content;
    let initial_len = state.todo.len();

    // 行 1 对应内置候选 bug（行 0 是 add）。
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        content.x.saturating_add(2),
        content.y.saturating_add(1)
    ));

    assert_eq!(edit_text(&state), "bug: ", "点击直接采纳候选");
    assert!(state.todo.is_editing(), "点击候选不提交、不关闭编辑");
    assert!(!state.todo.type_panel_open(), "采纳后面板关闭");
    assert_eq!(state.todo.len(), initial_len, "未提交前不产生条目");
}

#[test]
fn click_on_header_tabs_switches_category_and_keeps_panel_open() {
    let config = desktop_config();
    let mut state = todo_panel_state(2);
    state.prompt_width = 45;
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 34));
    let layout = panel_layout(&state, &geo);
    assert_eq!(layout.tabs.len(), 3, "顶栏须展示 All / Built-in / Custom");
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::All);

    // 点击 Built-in Tab。
    let builtin_tab = layout.tabs[1];
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        builtin_tab.x,
        builtin_tab.y
    ));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::BuiltIn);
    assert!(state.todo.type_panel_open());
    assert!(
        state
            .todo
            .type_panel_candidates()
            .iter()
            .all(|entry| entry.builtin)
    );

    // 点击 Custom Tab。
    let layout2 = panel_layout(&state, &geo);
    let custom_tab = layout2.tabs[2];
    assert!(click_at(
        &mut state,
        &geo,
        &config,
        custom_tab.x,
        custom_tab.y
    ));
    assert_eq!(state.todo.type_panel_tab(), TodoTypeTab::Custom);
    assert_eq!(
        state
            .todo
            .type_panel_candidates()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        vec!["tag0", "tag1"]
    );
}

#[test]
fn hover_on_candidate_row_moves_highlight_without_moving_window_and_clears_row_hover() {
    let config = desktop_config();
    let mut state = todo_panel_state(10);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let layout = panel_layout(&state, &geo);
    let content = layout.content;
    assert_eq!(state.todo.type_panel_active(), 0);
    assert_eq!(state.todo.type_panel_anchor(), 0);
    assert_eq!(state.todo.type_panel_viewport(), None);

    assert!(move_to(
        &mut state,
        &geo,
        &config,
        content.x.saturating_add(2),
        content.y.saturating_add(2)
    ));

    assert_eq!(state.todo.type_panel_active(), 2, "悬停行成为高亮");
    assert_eq!(state.todo.type_panel_anchor(), 0, "悬停不得修改窗口锚点");
    assert_eq!(
        state.todo.type_panel_viewport(),
        None,
        "悬停不得触发显式视口滚动"
    );
    assert_eq!(state.todo_hover, None, "面板盖住的列表行不得同时悬停");
}

#[test]
fn wheel_over_panel_scrolls_viewport_without_moving_highlight_or_underlying_list() {
    let config = desktop_config();
    let mut state = todo_panel_state(10);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let layout = panel_layout(&state, &geo);
    let content = layout.content;
    assert_eq!(state.todo.type_panel_viewport(), None);
    assert_eq!(state.todo.type_panel_active(), 0);
    let list_scroll = state.todo.scroll();

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollDown,
        content.x.saturating_add(2),
        content.y
    ));
    assert!(
        state
            .todo
            .type_panel_viewport()
            .is_some_and(|start| start > 0),
        "滚轮滚动候选视口"
    );
    assert_eq!(state.todo.type_panel_active(), 0, "滚轮不得移动高亮");
    assert_eq!(state.todo.scroll(), list_scroll, "底层 Todo 列表不动");

    assert!(wheel_at(
        &mut state,
        &geo,
        &config,
        MouseEventKind::ScrollUp,
        content.x.saturating_add(2),
        content.y
    ));
    assert_eq!(state.todo.type_panel_viewport(), Some(0), "向上滚回顶部");
    assert_eq!(state.todo.type_panel_active(), 0, "向上滚仍不动高亮");
}

#[test]
fn right_click_on_panel_does_not_open_menu_or_commit_edit() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    let layout = panel_layout(&state, &geo);
    let content = layout.content;
    let initial_len = state.todo.len();

    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_mouse_event(
        mouse_event(
            MouseEventKind::Down(MouseButton::Right),
            content.x.saturating_add(2),
            content.y,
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
    assert!(state.todo.type_panel_open(), "右键面板后面板保持打开");
    assert_eq!(edit_text(&state), "/", "编辑缓冲保持原样");
    assert_eq!(state.todo.len(), initial_len, "不得误提交新条目");
}

#[test]
fn mouse_click_cursor_reopens_dismissed_type_panel_and_syncs_query() {
    let config = desktop_config();
    let mut state = todo_panel_state(0);
    // 已有 "/bu rest"，先按 Esc 抑制面板。
    for ch in ['b', 'u', ' ', 'r', 'e', 's', 't'] {
        assert!(update::apply_todo_key(&mut state, TodoKey::Char(ch)));
    }
    // 把光标移回 "/bu" 末尾使面板打开，再按 Esc 抑制。
    for _ in 0..5 {
        assert!(update::apply_todo_key(&mut state, TodoKey::Left));
    }
    assert!(state.todo.type_panel_open());
    assert!(update::apply_todo_key(&mut state, TodoKey::Esc));
    assert!(!state.todo.type_panel_open(), "Esc 抑制后应关闭面板");

    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 34));
    // 扫描右栏内编辑行，找到 "rest"（索引 6）与 "/bu"（索引 2）对应的精确屏幕坐标。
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
    let (query_col, query_row) = query_pos.expect("find /bu column");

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

    // 再点击回 "/bu" 内，面板应重新弹出且查询同步。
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
