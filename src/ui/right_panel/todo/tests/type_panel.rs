//! `-` 类型命令面板渲染与几何：上下锚定、候选/空态、滚动条与命中。

use super::*;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};

fn replace(state: &mut AppState, count: usize) {
    let today = state.todo.today_date().to_string();
    let records = (0..count)
        .map(|index| {
            TodoRecord::new_on(
                &today,
                format!("item {index}"),
                TodoStatus::Todo,
                TodoPriority::P1,
                i64::try_from(index).unwrap_or_default(),
            )
        })
        .collect();
    state.todo.replace(records);
}

fn todo_state() -> AppState {
    let mut state = AppState::demo();
    assert!(crate::app::update::select_right_tab(
        &mut state,
        RightTab::Todo
    ));
    state
}

fn type_dash(state: &mut AppState) {
    assert!(crate::app::update::apply_todo_key(
        state,
        crate::input::TodoKey::Char('-')
    ));
}

fn type_text(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        crate::app::update::apply_todo_key(state, crate::input::TodoKey::Char(ch));
    }
}

fn inner(rect: Rect) -> Rect {
    Rect {
        x: rect.x + 1,
        y: rect.y + 1,
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

fn line_text(buffer: &Buffer, rect: Rect) -> String {
    (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect()
}

#[test]
fn panel_opens_below_the_editing_row_when_space_allows() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_dash(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let list = list_rect(area);
    assert_eq!(rect.y, list.y.saturating_add(1), "首行编辑行下方");
    assert_eq!(rect.height, 8, "6 个内置候选 + 上下边框");
    assert!(rect.right() <= list.right(), "夹在列表可见区内");
}

#[test]
fn panel_flips_above_the_editing_row_when_below_is_too_small() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 7));
    type_dash(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let list = list_rect(area);
    let edit_y = list.y.saturating_add(7);
    assert!(
        rect.bottom() <= edit_y,
        "上方锚定不得覆盖编辑行: {rect:?} vs {edit_y}"
    );
}

#[test]
fn panel_renders_title_candidates_tags_and_highlight() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_dash(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let title = line_text(&buffer, Rect::new(rect.x + 1, rect.y, 10, 1));
    assert_eq!(title, text::TODO_TYPE_PANEL_TITLE, "顶边标题");

    let content = inner(rect);
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("add"), "首行候选 add: {row0:?}");
    assert!(row0.contains("built-in"), "内置类型带标签: {row0:?}");
    let row1 = line_text(
        &buffer,
        Rect::new(content.x, content.y + 1, content.width, 1),
    );
    assert!(row1.contains("bug"), "第二行候选 bug: {row1:?}");
    assert!(
        row0.starts_with(text::TODO_TYPE_PANEL_MARKER),
        "候选行首圆点: {row0:?}"
    );

    // 高亮行铺 overlay_selection 底色。
    assert_eq!(
        buffer[(content.x, content.y)].bg,
        style::overlay_selection().bg.expect("selection bg")
    );
    assert_ne!(
        buffer[(content.x, content.y + 1)].bg,
        style::overlay_selection().bg.expect("selection bg"),
        "非高亮行不铺选中底色"
    );
}

#[test]
fn panel_filters_candidates_and_shows_empty_state() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "-bu");

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = inner(rect);
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("bug"), "过滤后只显示 bug: {row0:?}");
    assert_eq!(rect.height, 3, "单候选面板只占一行内容");

    type_text(&mut state, "zzz");
    let empty_rect = type_panel_rect(area, &state).expect("empty panel still visible");
    let (empty_buffer, _) = render_panel(&state, area);
    let empty_inner = inner(empty_rect);
    let empty_row = line_text(
        &empty_buffer,
        Rect::new(empty_inner.x + 1, empty_inner.y, empty_inner.width - 1, 1),
    );
    assert!(
        empty_row.starts_with(text::TODO_TYPE_PANEL_EMPTY),
        "空态文案: {empty_row:?}"
    );
}

#[test]
fn panel_renders_custom_type_with_custom_tag_and_color() {
    let mut state = todo_state();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: vec![CustomTodoType {
            name: "perf".into(),
            color: TodoTypeColor::Yellow,
        }],
    }));
    replace(&mut state, 2);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "-perf");

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = inner(rect);
    let row = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row.contains("perf"), "{row:?}");
    assert!(row.contains("custom"), "自定义类型标签: {row:?}");
    let name_x = content.x + 2;
    assert_eq!(
        buffer[(name_x, content.y)].fg,
        Color::Indexed(TodoTypeColor::Yellow.ansi_256())
    );
}

#[test]
fn overflowing_panel_renders_right_edge_thumb_and_row_hits() {
    let mut state = todo_state();
    let custom = (0..10)
        .map(|index| CustomTodoType {
            name: format!("tag{index}"),
            color: TodoTypeColor::Indigo,
        })
        .collect();
    assert!(state.todo.set_types(TodoTypesConfig {
        custom_types: custom
    }));
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_dash(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = inner(rect);
    assert!(
        content.height >= 3,
        "预览空间受限时缩高但至少保留 3 行: {rect:?}"
    );
    let thumb = (content.y..content.bottom())
        .any(|y| buffer[(content.right().saturating_sub(1), y)].symbol() == "▐");
    assert!(thumb, "溢出时右缘绘制 thumb-only 滚动条");

    // 行命中与渲染同源：首行对应 add，滚动后对应更后面的候选。
    let first = type_panel_row_at(area, &state, content.x, content.y).expect("row 0");
    assert_eq!(first, 0);
    let scrolled = type_panel_row_at(area, &state, content.x, content.y + (rect.height - 3))
        .expect("last visible row");
    assert_eq!(
        scrolled,
        usize::from(content.height.saturating_sub(1)),
        "最后一个可见行映射到对应过滤下标"
    );
}
