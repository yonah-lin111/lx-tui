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
        None,
        &DEFAULT_TYPES,
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let cells = prefix_cells(&buf, Rect::new(block_x, paint.y, 4, 1), 4);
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
    let space = &buf[(block_x + 4, paint.y)];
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
        None,
        Some(&selection),
        &types,
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let yellow = Color::Indexed(TodoTypeColor::Yellow.ansi_256());
    let selected = &buf[(block_x, paint.y)];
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
    let unselected = &buf[(block_x + 2, paint.y)];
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
        None,
        &types,
    );

    let paint = paint_area(divider, area, layout.rows.len(), layout.rows.len());
    let block_x = todo_block_start_x(paint, &layout.rows);
    let yellow = Color::Indexed(TodoTypeColor::Yellow.ansi_256());
    assert_eq!(buf[(block_x, paint.y)].fg, yellow, "首行前缀着色");
    let continuation_y = paint.y.saturating_add(1);
    let continuation = (block_x..paint.right())
        .filter_map(|x| buf.cell((x, continuation_y)))
        .all(|cell| cell.fg != yellow);
    assert!(continuation, "软折行续行不得重新着类型色");
}
