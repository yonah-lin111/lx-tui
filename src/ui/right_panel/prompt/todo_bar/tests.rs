//! Prompt 底部固定 Todo 栏渲染与几何命中单元测试。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::geometry::bound_todo_layout;
use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::{TodoBarRender, collapse_rect, render};

fn line_string(buf: &Buffer, area: Rect, y: u16) -> String {
    (area.x..area.right())
        .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
        .collect()
}

#[test]
fn renders_group_tree_and_collapse_button() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 6, 38, 1);
    let area = Rect::new(1, 7, 37, 3);
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "First step",
        TodoStatus::InProgress,
        TodoPriority::P2,
        0,
    );
    g1.id = "1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "Second step",
        TodoStatus::InProgress,
        TodoPriority::P0,
        1,
    );
    g2.id = "2".into();
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "tgrp".into(),
        records: vec![g1, g2],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    let mut buf = Buffer::empty(panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel,
            divider,
            area: Some(area),
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 3,
            collapsed: false,
            focused: true,
            hover: None,
        },
    );

    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains(" todo "), "{div_line}");
    assert!(div_line.contains("[▼]"), "{div_line}");
    let btn = collapse_rect(divider).expect("collapse rect");
    assert_eq!(btn.x, divider.right() - 3, "紧贴右边框内侧对齐 Agents");
    assert_eq!(line_string(&buf, btn, btn.y), "[▼]");
    let title_cell = &buf[(divider.x, divider.y)];
    assert_eq!(title_cell.fg, ratatui::style::Color::Cyan);
    assert!(title_cell.modifier.contains(ratatui::style::Modifier::DIM));
    assert!(!title_cell.modifier.contains(ratatui::style::Modifier::BOLD));

    let btn_cell = &buf[(btn.x, btn.y)];
    assert_eq!(btn_cell.fg, ratatui::style::Color::Cyan);
    assert!(btn_cell.modifier.contains(ratatui::style::Modifier::BOLD));

    let row0 = line_string(&buf, area, area.y);
    let row1 = line_string(&buf, area, area.y + 1);
    assert!(row0.contains("[~] P0 ┌─ First step"), "{row0}");
    assert!(row1.contains("└─ Second step"), "{row1}");
}

#[test]
fn renders_collapsed_divider_with_expand_glyph_and_no_body() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 6, 38, 1);
    let mut r = TodoRecord::new_on("2026-11-18", "Task", TodoStatus::Todo, TodoPriority::P1, 0);
    r.id = "1".into();
    let resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: r,
    };
    let layout = bound_todo_layout(&resolved, 37);
    let mut buf = Buffer::empty(panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel,
            divider,
            area: None,
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 0,
            collapsed: true,
            focused: true,
            hover: None,
        },
    );
    let btn = collapse_rect(divider).expect("collapse rect");
    assert_eq!(line_string(&buf, btn, btn.y), "[▲]");
}

#[test]
fn renders_missing_placeholder_when_todo_deleted() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 1);
    let resolved = ResolvedTodoBinding::Missing;
    let layout = bound_todo_layout(&resolved, area.width);
    let mut buf = Buffer::empty(panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel,
            divider,
            area: Some(area),
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    let row = line_string(&buf, area, area.y);
    assert!(row.contains(crate::ui::text::PROMPT_TODO_MISSING), "{row}");
}
