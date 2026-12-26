//! Prompt 底部 Todo 栏 `<type>:` 前缀着色：类型色、选区保留与软折行续行不着色。

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use super::*;
use crate::app::prompt::geometry::bound_todo_layout;
use crate::app::prompt::todo_selection::{TodoBarSelection, TodoTextPos};
use crate::app::state::todo::ResolvedTodoBinding;
use crate::config::todo::{CustomTodoType, TodoTypeColor, TodoTypesConfig};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::ui::style;

fn custom_types(names: &[(&str, TodoTypeColor)]) -> TodoTypesConfig {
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

fn item_resolved(text: &str, status: TodoStatus) -> ResolvedTodoBinding {
    let mut record = TodoRecord::new_on("2026-11-18", text, status, TodoPriority::P1, 0);
    record.id = "prefix-item".into();
    ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record,
    }
}

fn prefix_cells(buf: &Buffer, paint: Rect, count: u16) -> Vec<(char, Color, Modifier)> {
    (0..count)
        .filter_map(|offset| {
            let cell = buf.cell((paint.x.saturating_add(offset), paint.y))?;
            Some((cell.symbol().chars().next()?, cell.fg, cell.modifier))
        })
        .collect()
}

#[test]
fn prompt_todo_bar_colors_builtin_prefix_by_type() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("add: write docs", TodoStatus::Todo);
    let layout = bound_todo_layout(&resolved, area.width);
    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        None,
        &DEFAULT_TYPES,
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    let cells = prefix_cells(&buf, Rect::new(text_x, paint.y, 4, 1), 4);
    assert_eq!(
        cells.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "add:"
    );
    assert!(
        cells
            .iter()
            .all(|(_, fg, _)| *fg == Color::Indexed(TodoTypeColor::Emerald.ansi_256())),
        "前缀使用 add 的 emerald 色：{cells:?}"
    );
    let space = &buf[(text_x + 4, paint.y)];
    assert_ne!(
        space.fg,
        Color::Indexed(TodoTypeColor::Emerald.ansi_256()),
        "冒号后的正文不着前缀色"
    );
}

#[test]
fn prompt_todo_bar_colors_custom_prefix_and_keeps_selection_highlight() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let types = custom_types(&[("perf", TodoTypeColor::Yellow)]);
    let resolved = item_resolved("perf: speed up", TodoStatus::Todo);
    let layout = bound_todo_layout(&resolved, area.width);
    // 选中前缀前两个字符。
    let mut selection = TodoBarSelection::begin(
        PromptTodoBinding::Item("prefix-item".into()),
        TodoTextPos::new(0, 0),
    );
    selection.drag(TodoTextPos::new(0, 1));
    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        Some(&selection),
        &types,
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    let yellow = Color::Indexed(TodoTypeColor::Yellow.ansi_256());
    let selected = &buf[(text_x, paint.y)];
    assert_eq!(
        selected.fg,
        style::selection().fg.expect("selection fg"),
        "选区前景覆盖类型色"
    );
    assert_eq!(
        selected.bg,
        style::selection().bg.expect("selection bg"),
        "选区底色必须保留"
    );
    assert!(!selected.modifier.contains(Modifier::REVERSED));
    let unselected = &buf[(text_x + 2, paint.y)];
    assert_eq!(unselected.fg, yellow, "未选中的前缀字符保留类型色");
    assert!(!unselected.modifier.contains(Modifier::REVERSED));
}

#[test]
fn prompt_todo_bar_skips_prefix_coloring_on_soft_wrap_continuation() {
    let panel = Rect::new(0, 0, 22, 10);
    let divider = Rect::new(1, 5, 20, 1);
    let area = Rect::new(1, 6, 19, 3);
    let types = custom_types(&[("perf", TodoTypeColor::Yellow)]);
    // 足够长，确保发生软折行；续行文本本身不会以 `perf:` 开头。
    let resolved = item_resolved("perf: a longer body that wraps", TodoStatus::Todo);
    let layout = bound_todo_layout(&resolved, area.width);
    assert!(layout.rows.len() > 1, "前提：发生软折行");
    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        layout.rows.len(),
        false,
        None,
        &types,
    );

    let paint = paint_area(divider, area, layout.rows.len(), layout.rows.len());
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    let yellow = Color::Indexed(TodoTypeColor::Yellow.ansi_256());
    assert_eq!(buf[(text_x, paint.y)].fg, yellow, "首行前缀着色");
    let continuation_y = paint.y.saturating_add(1);
    let continuation = (block_x..paint.right())
        .filter_map(|x| buf.cell((x, continuation_y)))
        .all(|cell| cell.fg != yellow);
    assert!(continuation, "软折行续行不得重新着类型色");
}

#[test]
fn prompt_todo_bar_colors_long_custom_prefix_across_soft_wrap() {
    let panel = Rect::new(0, 0, 20, 10);
    let divider = Rect::new(1, 5, 18, 1);
    let area = Rect::new(1, 6, 18, 3);
    let long_type = "abcdefghijklmnopqrstuvwx";
    let types = custom_types(&[(long_type, TodoTypeColor::Purple)]);
    let resolved = item_resolved(&format!("{long_type}: body"), TodoStatus::Todo);
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 2, "25 列前缀在 15 列正文宽下跨两行折断");

    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        layout.rows.len(),
        false,
        None,
        &types,
    );
    let paint = paint_area(divider, area, layout.rows.len(), layout.rows.len());
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    let purple = Color::Indexed(TodoTypeColor::Purple.ansi_256());

    // 首行 15 列全部属于 `<type>:` 前缀，应连续着色。
    let row0_cells = prefix_cells(&buf, Rect::new(text_x, paint.y, 15, 1), 15);
    assert_eq!(
        row0_cells.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "abcdefghijklmno"
    );
    assert!(
        row0_cells.iter().all(|(_, fg, _)| *fg == purple),
        "首行前缀段必须全部着类型色: {row0_cells:?}"
    );

    // 续行前 10 列 (`pqrstuvwx:`) 仍属前缀并延续类型色，其后 ` body` 恢复正文色。
    let row1_y = paint.y + 1;
    let row1_prefix = prefix_cells(&buf, Rect::new(text_x, row1_y, 10, 1), 10);
    assert_eq!(
        row1_prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "pqrstuvwx:"
    );
    assert!(
        row1_prefix.iter().all(|(_, fg, _)| *fg == purple),
        "跨软折行续行的前缀尾段必须继续着类型色: {row1_prefix:?}"
    );
    assert_ne!(
        buf[(text_x + 10, row1_y)].fg,
        purple,
        "冒号后的空格与正文不得着前缀色"
    );
    assert_ne!(buf[(text_x + 11, row1_y)].fg, purple);
}

#[test]
fn prompt_todo_bar_does_not_color_prefix_on_newline_second_line() {
    let panel = Rect::new(0, 0, 32, 10);
    let divider = Rect::new(1, 5, 30, 1);
    let area = Rect::new(1, 6, 30, 3);
    let resolved = item_resolved("fix: line1\nbug: line2", TodoStatus::Todo);
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 2);

    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        layout.rows.len(),
        false,
        None,
        &DEFAULT_TYPES,
    );
    let paint = paint_area(divider, area, layout.rows.len(), layout.rows.len());
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    let fix_color = Color::Indexed(TodoTypeColor::Orange.ansi_256());
    let bug_color = Color::Indexed(TodoTypeColor::Red.ansi_256());

    // 首行 `fix:` 着色。
    let row0 = prefix_cells(&buf, Rect::new(text_x, paint.y, 4, 1), 4);
    assert_eq!(
        row0.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "fix:"
    );
    assert!(row0.iter().all(|(_, fg, _)| *fg == fix_color));

    // `\n` 之后的第二逻辑行 `bug: line2` 不得误染 `bug` 类型色。
    let row1_y = paint.y + 1;
    let row1 = prefix_cells(&buf, Rect::new(text_x, row1_y, 4, 1), 4);
    assert_eq!(
        row1.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "bug:"
    );
    assert!(
        row1.iter().all(|(_, fg, _)| *fg != bug_color),
        "多行条目 \\n 次行不得误匹配 <type>: 前缀: {row1:?}"
    );
}

#[test]
fn prompt_todo_bar_colors_type_prefixes_in_grouped_items_after_branches() {
    let panel = Rect::new(0, 0, 25, 12);
    let divider = Rect::new(1, 5, 23, 1);
    let area = Rect::new(1, 6, 23, 4);
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "bug: head",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    g1.id = "tg1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "fix: child wraps nicely",
        TodoStatus::InProgress,
        TodoPriority::P1,
        1,
    );
    g2.id = "tg2".into();
    let mut g3 = TodoRecord::new_on(
        "2026-11-18",
        "add: done item",
        TodoStatus::Done,
        TodoPriority::P2,
        2,
    );
    g3.id = "tg3".into();
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "grp-types".into(),
        records: vec![g1, g2, g3],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    // width=24 -> child_first_w = 24 - 1 - 3 = 20, child_cont_w = 24 - 1 - 3 = 20:
    // "fix: child wraps nicely" (23) -> "fix: child wraps nic" (20) + "ely" (3) => 4 rows total.
    assert_eq!(layout.rows.len(), 4);

    let buf = render_with_types(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        4,
        false,
        None,
        &DEFAULT_TYPES,
    );
    let paint = paint_area(divider, area, layout.rows.len(), 4);
    let block_x = todo_block_start_x(paint, &layout.rows);

    let bug_color = Color::Indexed(TodoTypeColor::Red.ansi_256());
    let fix_color = Color::Indexed(TodoTypeColor::Orange.ansi_256());
    let add_color = Color::Indexed(TodoTypeColor::Emerald.ansi_256());

    // 首条：`• bug:`，`bug:` 从 block_x + 2 开始着红色。
    let r0_x = block_x + layout.rows[0].text_offset();
    assert_eq!(r0_x, block_x + PROMPT_TODO_BULLET_WIDTH);
    let r0_prefix = prefix_cells(&buf, Rect::new(r0_x, paint.y, 4, 1), 4);
    assert_eq!(
        r0_prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "bug:"
    );
    assert!(r0_prefix.iter().all(|(_, fg, _)| *fg == bug_color));

    // 子项首行：`├─ fix: ...`，`fix:` 在 block_x+3..block_x+7 着橙色，连接符与续行不着前缀色。
    let r1_x = block_x + layout.rows[1].text_offset();
    let r1_prefix = prefix_cells(&buf, Rect::new(r1_x, paint.y + 1, 4, 1), 4);
    assert_eq!(
        r1_prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "fix:"
    );
    assert!(r1_prefix.iter().all(|(_, fg, _)| *fg == fix_color));
    assert_ne!(buf[(block_x, paint.y + 1)].fg, fix_color);
    let r2_x = block_x + layout.rows[2].text_offset();
    assert_eq!(buf[(r2_x, paint.y + 2)].symbol(), "e");
    assert_ne!(buf[(r2_x, paint.y + 2)].fg, fix_color);

    // Done 末项：`└─ add: ...`，`add:` 在 block_x+3..block_x+7 着压暗删除线祖母绿。
    let r3_x = block_x + layout.rows[3].text_offset();
    let r3_prefix = prefix_cells(&buf, Rect::new(r3_x, paint.y + 3, 4, 1), 4);
    assert_eq!(
        r3_prefix.iter().map(|(ch, _, _)| *ch).collect::<String>(),
        "add:"
    );
    assert!(r3_prefix.iter().all(|(_, fg, m)| *fg == add_color
        && m.contains(Modifier::DIM)
        && !m.contains(Modifier::CROSSED_OUT)));
}
