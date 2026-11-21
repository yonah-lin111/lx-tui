//! Todo 列表/行内编辑的 `<type>:` 前缀着色：内置与自定义色、已完成压暗、选中底保留、窄宽截断。

use super::*;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};

fn types_with(names: &[(&str, TodoTypeColor)]) -> TodoTypesConfig {
    TodoTypesConfig {
        custom_types: names
            .iter()
            .map(|(name, color)| CustomTodoType {
                name: (*name).to_string(),
                color: *color,
            })
            .collect(),
    }
}

fn replace(state: &mut AppState, texts: &[(&str, TodoStatus)]) {
    let today = state.todo.today_date().to_string();
    let records = texts
        .iter()
        .enumerate()
        .map(|(index, (text, status))| {
            TodoRecord::new_on(
                &today,
                *text,
                *status,
                TodoPriority::P1,
                i64::try_from(index).unwrap_or_default(),
            )
        })
        .collect();
    state.todo.replace(records);
}

fn colored_prefix(buffer: &Buffer, list: Rect, y: u16, len: usize) -> Vec<(char, Color, Modifier)> {
    let x = row_text_x(list);
    (0..len)
        .filter_map(|offset| {
            let cell = buffer.cell((x.saturating_add(u16::try_from(offset).ok()?), y))?;
            Some((cell.symbol().chars().next()?, cell.fg, cell.modifier))
        })
        .collect()
}

#[test]
fn row_prefix_uses_type_color_for_every_status() {
    let mut state = AppState::demo();
    replace(
        &mut state,
        &[
            ("add: open", TodoStatus::Todo),
            ("bug: active", TodoStatus::InProgress),
            ("fix: done", TodoStatus::Done),
        ],
    );
    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);

    let open = colored_prefix(&buffer, list, list.y, 4);
    assert_eq!(
        open.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "add:"
    );
    assert!(
        open.iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Emerald.ansi_256()))
    );

    let active = colored_prefix(&buffer, list, list.y + 1, 4);
    assert!(
        active
            .iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Red.ansi_256())),
        "进行中的前缀仍使用类型色（不被状态强调色覆盖）: {active:?}"
    );

    let done = colored_prefix(&buffer, list, list.y + 2, 4);
    assert!(
        done.iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Orange.ansi_256())),
        "已完成后缀仍保留类型色: {done:?}"
    );
    assert!(
        done.iter()
            .all(|(_, _, modifier)| modifier.contains(Modifier::DIM)
                && modifier.contains(Modifier::CROSSED_OUT)),
        "已完成前缀必须压暗并加删除线: {done:?}"
    );
}

#[test]
fn row_prefix_supports_custom_types_and_preserves_selection_background() {
    let mut state = AppState::demo();
    assert!(
        state
            .todo
            .set_types(types_with(&[("perf", TodoTypeColor::Yellow)]))
    );
    replace(&mut state, &[("perf: speed", TodoStatus::Todo)]);
    state.set_focus(crate::app::state::FocusedContainer::Todo);

    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let prefix = colored_prefix(&buffer, list, list.y, 5);
    assert_eq!(
        prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "perf:"
    );
    assert!(
        prefix
            .iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Yellow.ansi_256())),
        "自定义类型使用自身颜色: {prefix:?}"
    );
    assert!(
        prefix
            .iter()
            .all(|(_, _, modifier)| !modifier.contains(Modifier::DIM)),
        "未完成自定义前缀不压暗"
    );
    assert_eq!(
        buffer[(list.x + 9, list.y)].bg,
        style::selection().bg.expect("selection bg"),
        "选中行底色必须保留在前缀字符下"
    );
}

#[test]
fn row_prefix_truncates_on_narrow_width_without_panicking() {
    let mut state = AppState::demo();
    replace(&mut state, &[("add: hello", TodoStatus::Todo)]);
    let area = panel(12);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let available = usize::from(list.right().saturating_sub(row_text_x(list)));
    assert!(available < 5, "前提：正文区比 `<type>:` 更窄");

    let prefix = colored_prefix(&buffer, list, list.y, available);
    assert_eq!(
        prefix.len(),
        available,
        "所有可见列都落在列表内: {prefix:?}"
    );
    assert!(
        prefix
            .iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Emerald.ansi_256())),
        "被截断的前缀仍按类型色着色: {prefix:?}"
    );
}

#[test]
fn edit_row_prefix_colors_unselected_cells_and_keeps_selection_highlight() {
    let mut state = AppState::demo();
    let mut edit = TodoEdit::new(None, "bug: typing", 0);
    edit.input.set_selection(0, 3);
    begin_edit(&mut state, edit);

    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let cells = colored_prefix(&buffer, list, list.y, 4);
    assert_eq!(
        cells.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "bug:"
    );
    // 选中列保留反显（前景由选区决定，不再套类型色）。
    assert!(
        cells[0].2.contains(Modifier::REVERSED) && cells[2].2.contains(Modifier::REVERSED),
        "选中前缀字符保持反显: {cells:?}"
    );
    // 冒号未被选中，使用类型色。
    assert_eq!(cells[3].1, Color::Indexed(TodoTypeColor::Red.ansi_256()));
    assert!(!cells[3].2.contains(Modifier::REVERSED));
}

#[test]
fn non_prefixed_rows_keep_body_style() {
    let mut state = AppState::demo();
    replace(&mut state, &[("plain task", TodoStatus::Todo)]);
    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let cell = &buffer[(row_text_x(list), list.y)];
    assert_eq!(cell.symbol(), "p");
    assert_eq!(cell.fg, Color::Reset, "无前缀行使用默认正文色");
}
