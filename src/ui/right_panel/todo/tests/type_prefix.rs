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
    // 进行中条目的 `<type>:` 之后正文保持默认色（不再整行黄色）。
    let active_body = &buffer[(row_text_x(list) + 5, list.y + 1)];
    assert_eq!(active_body.symbol(), "a");
    assert_eq!(
        active_body.fg,
        crate::ui::style::text().fg.unwrap_or(Color::Reset),
        "进行中条目前缀后的正文应保持默认色: {active_body:?}"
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
                && !modifier.contains(Modifier::CROSSED_OUT)),
        "已完成前缀必须压暗且不带删除线: {done:?}"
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

#[test]
fn edit_row_selection_after_prefix_has_no_column_gap() {
    let mut state = AppState::demo();
    let mut edit = TodoEdit::new(None, "bug: fix crash", 0);
    edit.input.set_selection(9, 14);
    begin_edit(&mut state, edit);

    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let cells = colored_prefix(&buffer, list, list.y, 14);
    assert_eq!(
        cells.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "bug: fix crash",
        "前缀后的正文与选区必须紧接绘制，不得出现 head_width 空白裂口"
    );
    let red = Color::Indexed(TodoTypeColor::Red.ansi_256());
    for (index, (_, fg, modifier)) in cells.iter().enumerate() {
        if index < 4 {
            assert_eq!(*fg, red, "列 {index} 应为类型色");
            assert!(!modifier.contains(Modifier::REVERSED), "列 {index} 未选中");
        } else if index < 9 {
            assert_eq!(*fg, Color::Reset, "列 {index} 应为默认正文色");
            assert!(!modifier.contains(Modifier::REVERSED), "列 {index} 未选中");
        } else {
            assert!(
                modifier.contains(Modifier::REVERSED),
                "选区 \"crash\" 列 {index} 必须反显: {cells:?}"
            );
        }
    }
}

#[test]
fn edit_row_selection_crossing_prefix_boundary_stays_aligned() {
    let mut state = AppState::demo();
    let mut edit = TodoEdit::new(None, "bug: fix crash", 0);
    // 选区跨过 "bug:" 边界：选中 "g: fix"（字符 2..8）。
    edit.input.set_selection(2, 8);
    begin_edit(&mut state, edit);

    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let cells = colored_prefix(&buffer, list, list.y, 14);
    assert_eq!(
        cells.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "bug: fix crash",
        "跨前缀边界选区不得错位"
    );
    let red = Color::Indexed(TodoTypeColor::Red.ansi_256());
    for (index, (_, fg, modifier)) in cells.iter().enumerate() {
        if index < 2 {
            assert_eq!(*fg, red, "前缀未选中段列 {index} 保持类型色");
            assert!(!modifier.contains(Modifier::REVERSED));
        } else if index < 8 {
            assert!(
                modifier.contains(Modifier::REVERSED),
                "跨边界选区列 {index} 必须反显"
            );
        } else {
            assert_eq!(*fg, Color::Reset, "选区后正文列 {index} 为默认色");
            assert!(!modifier.contains(Modifier::REVERSED));
        }
    }
}

#[test]
fn wrapped_long_custom_type_prefix_colors_continuously_in_display_and_edit_modes() {
    let custom_name = "super_long_feature";
    let text = format!("{custom_name}: ship");
    let color = TodoTypeColor::Pink;
    let expected_fg = Color::Indexed(color.ansi_256());

    // 窄面板：panel(22) -> inner 22, list.width = 21, text_width = 12（首行与续行统一）。
    // 19 列前缀 "super_long_feature:" 将跨 2 行："super_long_f"（12 列）+ "eature: ship"（12 列）。
    let area = panel(22);
    let list = list_rect(area);
    assert_eq!(crate::ui::right_panel::todo::text_width(list), 12);

    // 1. 列表展示态
    let mut state = AppState::demo();
    assert!(state.todo.set_types(types_with(&[(custom_name, color)])));
    replace(&mut state, &[(&text, TodoStatus::Todo)]);
    let (buffer, _) = render_panel(&state, area);

    let row0_x = row_text_x(list);
    let row0: Vec<_> = (0..12)
        .map(|off| {
            let cell = &buffer[(row0_x + off, list.y)];
            (cell.symbol().to_string(), cell.fg)
        })
        .collect();
    assert_eq!(
        row0.iter().map(|(s, _)| s.as_str()).collect::<String>(),
        "super_long_f"
    );
    assert!(
        row0.iter().all(|(_, fg)| *fg == expected_fg),
        "展示态首行前缀段应全着类型色: {row0:?}"
    );

    let row1_x = row_text_x(list);
    let row1: Vec<_> = (0..12)
        .map(|off| {
            let cell = &buffer[(row1_x + off, list.y + 1)];
            (cell.symbol().to_string(), cell.fg)
        })
        .collect();
    assert_eq!(
        row1.iter().map(|(s, _)| s.as_str()).collect::<String>(),
        "eature: ship"
    );
    assert!(
        row1[..7].iter().all(|(_, fg)| *fg == expected_fg),
        "展示态折行续段 \"eature:\" 必须延续类型色: {row1:?}"
    );
    assert!(
        row1[7..].iter().all(|(_, fg)| *fg == Color::Reset),
        "展示态冒号后正文恢复正文色: {row1:?}"
    );

    // 2. 行内编辑态
    let mut edit_state = AppState::demo();
    assert!(
        edit_state
            .todo
            .set_types(types_with(&[(custom_name, color)]))
    );
    begin_edit(&mut edit_state, TodoEdit::new(None, text.clone(), 0));
    let (edit_buf, _) = render_panel(&edit_state, area);

    let edit_row0: Vec<_> = (0..12)
        .map(|off| {
            let cell = &edit_buf[(row0_x + off, list.y)];
            (cell.symbol().to_string(), cell.fg)
        })
        .collect();
    assert_eq!(
        edit_row0
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<String>(),
        "super_long_f"
    );
    assert!(
        edit_row0.iter().all(|(_, fg)| *fg == expected_fg),
        "编辑态首行前缀段应全着类型色: {edit_row0:?}"
    );

    let edit_row1: Vec<_> = (0..12)
        .map(|off| {
            let cell = &edit_buf[(row1_x + off, list.y + 1)];
            (cell.symbol().to_string(), cell.fg)
        })
        .collect();
    assert_eq!(
        edit_row1
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<String>(),
        "eature: ship"
    );
    assert!(
        edit_row1[..7].iter().all(|(_, fg)| *fg == expected_fg),
        "编辑态折行续段 \"eature:\" 必须延续类型色: {edit_row1:?}"
    );
    assert!(
        edit_row1[7..].iter().all(|(_, fg)| *fg == Color::Reset),
        "编辑态冒号后正文恢复默认色: {edit_row1:?}"
    );
}

#[test]
fn grouped_rows_align_type_prefix_at_column_nine_without_child_badges() {
    let mut state = AppState::demo();
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "bug: aaaaa", TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("bug-grp".into())),
        TodoRecord::new_on(&today, "bug: bbbbb", TodoStatus::Todo, TodoPriority::P1, 1)
            .with_group_id(Some("bug-grp".into())),
        TodoRecord::new_on(&today, "bug: ccccc", TodoStatus::Todo, TodoPriority::P3, 2)
            .with_group_id(Some("bug-grp".into())),
    ]);

    let area = panel(40);
    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let red = Color::Indexed(TodoTypeColor::Red.ansi_256());

    assert!(row_text(&buffer, list, list.y).starts_with("❯ [ ] P1 bug: aaaaa"));
    assert!(row_text(&buffer, list, list.y + 1).starts_with("      ├─ bug: bbbbb"));
    assert!(row_text(&buffer, list, list.y + 2).starts_with("      └─ bug: ccccc"));

    for row_offset in 0..3u16 {
        let y = list.y + row_offset;
        let prefix = colored_prefix(&buffer, list, y, 4);
        assert_eq!(
            prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
            "bug:",
            "第 {row_offset} 行的类型前缀必须全部从列 9 起"
        );
        assert!(
            prefix.iter().all(|(_, fg, _)| *fg == red),
            "第 {row_offset} 行的类型前缀必须着红色: {prefix:?}"
        );
    }
}
