//! `@` 类型命令面板渲染与几何：整宽、上下锚定、候选/空态、底边提示与滚动条。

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

fn type_at(state: &mut AppState) {
    assert!(crate::app::update::apply_todo_key(
        state,
        crate::input::TodoKey::Char('@')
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

/// 候选行内容区：边框内扣除溢出时占用的最右滚动条列。
fn content_rect(state: &AppState, rect: Rect) -> Rect {
    let inner = inner(rect);
    let overflow = state.todo.type_panel_candidates().len() > usize::from(inner.height).max(1);
    Rect {
        width: inner.width.saturating_sub(u16::from(overflow)),
        ..inner
    }
}

fn line_text(buffer: &Buffer, rect: Rect) -> String {
    (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect()
}

#[test]
fn panel_spans_list_width_and_opens_below_the_editing_row() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_at(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let list = list_rect(area);
    assert_eq!(rect.x, list.x, "左对齐列表内容区");
    assert_eq!(rect.width, list.width, "占满列表内容区整宽");
    assert_eq!(rect.y, list.y.saturating_add(1), "首行编辑行下方");
    assert_eq!(
        rect.height,
        (list.height / 2).max(3),
        "高度上限为列表区一半"
    );
    assert_eq!(type_panel_visible_rows(area, &state), Some(2));
}

#[test]
fn panel_flips_above_the_editing_row_when_below_is_too_small() {
    let mut state = todo_state();
    replace(&mut state, 8);
    begin_edit(&mut state, TodoEdit::new(None, "", 7));
    type_at(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let list = list_rect(area);
    let edit_y = list.y.saturating_add(7);
    assert!(
        rect.bottom() <= edit_y,
        "上方锚定不得覆盖编辑行: {rect:?} vs {edit_y}"
    );
    assert_eq!(rect.width, list.width, "上方锚定时仍占满整宽");
}

#[test]
fn panel_renders_title_footer_candidates_tags_and_highlight() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_at(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);

    let title_width = u16::try_from(text::TODO_TYPE_PANEL_TITLE.chars().count()).unwrap_or(0);
    let title = line_text(&buffer, Rect::new(rect.x + 1, rect.y, title_width, 1));
    assert_eq!(title, text::TODO_TYPE_PANEL_TITLE, "顶边标题");

    let footer_width = u16::try_from(text::COMMAND_PANEL_FOOTER.chars().count()).unwrap_or(0);
    let footer = line_text(
        &buffer,
        Rect::new(rect.x + 1, rect.bottom() - 1, footer_width, 1),
    );
    assert_eq!(footer, text::COMMAND_PANEL_FOOTER, "底边快捷键提示");

    let content = content_rect(&state, rect);
    assert_eq!(
        buffer[(content.x, content.y)].symbol(),
        " ",
        "左侧 1 列内边距"
    );
    assert_eq!(
        buffer[(content.x + 1, content.y)].symbol(),
        text::TODO_TYPE_PANEL_MARKER,
        "圆点位于内边距之后"
    );
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("add:"), "首行候选 add: {row0:?}");
    assert!(
        row0.contains("[built-in]"),
        "内置类型带方括号标签: {row0:?}"
    );
    let row1 = line_text(
        &buffer,
        Rect::new(content.x, content.y + 1, content.width, 1),
    );
    assert!(row1.contains("bug:"), "第二行候选 bug: {row1:?}");

    let selection_bg = style::overlay_selection().bg.expect("selection bg");
    for x in [
        content.x,
        content.x + content.width / 2,
        content.right().saturating_sub(1),
    ] {
        assert_eq!(
            buffer[(x, content.y)].bg,
            selection_bg,
            "高亮行铺满整行内容区（列 {x}）"
        );
    }
    assert_ne!(
        buffer[(content.x, content.y + 1)].bg,
        selection_bg,
        "非高亮行不铺选中底色"
    );
}

#[test]
fn panel_filters_candidates_and_shows_empty_state() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_text(&mut state, "@bu");

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = content_rect(&state, rect);
    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row0.contains("bug:"), "过滤后只显示 bug: {row0:?}");
    assert!(!row0.contains("add:"), "过滤后不显示 add: {row0:?}");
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
        "空态文案带 1 列左内边距: {empty_row:?}"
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
    type_text(&mut state, "@perf");

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = content_rect(&state, rect);
    let row = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    assert!(row.contains("perf:"), "{row:?}");
    assert!(row.contains("[custom]"), "自定义类型方括号标签: {row:?}");
    let name_x = content.x + 3;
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
    type_at(&mut state);

    let area = panel(40);
    let rect = type_panel_rect(area, &state).expect("panel visible");
    let (buffer, _) = render_panel(&state, area);
    let content = content_rect(&state, rect);
    assert_eq!(content.height, 2, "半高上限下保留两行候选: {rect:?}");
    let thumb = (content.y..content.bottom()).any(|y| buffer[(content.right(), y)].symbol() == "▐");
    assert!(thumb, "溢出时右缘绘制 thumb-only 滚动条");

    // 行命中与渲染同源：首行对应 add，最后可见行对应下一个候选。
    let first = type_panel_row_at(area, &state, content.x, content.y).expect("row 0");
    assert_eq!(first, 0);
    let second =
        type_panel_row_at(area, &state, content.x, content.bottom() - 1).expect("last visible row");
    assert_eq!(second, 1, "最后一个可见行映射到对应过滤下标");
    assert_eq!(
        type_panel_row_at(area, &state, content.right(), content.y),
        None,
        "滚动条列不参与候选命中"
    );
}

#[test]
fn narrow_panel_preserves_minimum_type_name_width_by_hiding_tags() {
    let mut state = todo_state();
    replace(&mut state, 3);
    begin_edit(&mut state, TodoEdit::new(None, "", 0));
    type_at(&mut state);

    // panel(18) -> inner 18, 扣 1 列滚动条 -> list.width == 17。
    let area = panel(18);
    let list = list_rect(area);
    assert_eq!(list.width, 17);
    let rect = type_panel_rect(area, &state).expect("narrow panel still visible");
    let (buffer, _) = render_panel(&state, area);
    let content = content_rect(&state, rect);

    let row0 = line_text(&buffer, Rect::new(content.x, content.y, content.width, 1));
    let row1 = line_text(
        &buffer,
        Rect::new(content.x, content.y + 1, content.width, 1),
    );
    assert!(row0.contains("add:"), "窄宽下必须保留类型名 add:: {row0:?}");
    assert!(row1.contains("bug:"), "窄宽下必须保留类型名 bug:: {row1:?}");
    assert!(
        !row0.contains("[built-in]"),
        "空间不足时应隐藏右侧标签以保住类型名: {row0:?}"
    );
}
