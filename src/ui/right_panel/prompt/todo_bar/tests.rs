//! Prompt 底部固定 Todo 栏渲染与几何命中单元测试。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::geometry::bound_todo_layout;
use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::{TodoBarRender, close_rect, render, status_rect};

fn line_string(buf: &Buffer, area: Rect, y: u16) -> String {
    (area.x..area.right())
        .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
        .collect()
}

#[test]
fn renders_group_tree_close_button_and_aligns_status_rect() {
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
            area,
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 3,
            focused: true,
            hover: None,
        },
    );

    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains(" todo "), "{div_line}");
    assert!(div_line.contains("[x]"), "{div_line}");
    let close = close_rect(divider).expect("close rect");
    assert_eq!(line_string(&buf, close, close.y), "[x]");

    let status = status_rect(area, &layout, 0, 3).expect("status rect");
    assert_eq!(status.y, area.y);
    assert_eq!(line_string(&buf, status, status.y), "[~]");

    let row0 = line_string(&buf, area, area.y);
    let row1 = line_string(&buf, area, area.y + 1);
    assert!(row0.contains("[~] P0 ┌─ First step"), "{row0}");
    assert!(row1.contains("└─ Second step"), "{row1}");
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
            area,
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 1,
            focused: false,
            hover: None,
        },
    );
    let row = line_string(&buf, area, area.y);
    assert!(row.contains(crate::ui::text::PROMPT_TODO_MISSING), "{row}");
    assert!(status_rect(area, &layout, 0, 1).is_none());
}
