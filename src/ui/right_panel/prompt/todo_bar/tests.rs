//! Prompt 底部固定 Todo 栏渲染与几何命中单元测试。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use crate::app::prompt::geometry::{PROMPT_TODO_TEXT_OFFSET, bound_todo_layout};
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
    assert!(div_line.contains("├─ todo · [~] · P0 ─"), "{div_line}");
    assert!(div_line.contains("[▼]"), "{div_line}");
    let btn = collapse_rect(divider).expect("collapse rect");
    assert_eq!(btn.x, divider.right() - 3, "紧贴右边框内侧对齐 Agents");
    assert_eq!(line_string(&buf, btn, btn.y), "[▼]");
    assert_eq!(buf[(divider.x, divider.y)].symbol(), "─");
    let title_cell = &buf[(divider.x + 2, divider.y)];
    assert_eq!(title_cell.symbol(), "t");
    assert_eq!(title_cell.fg, ratatui::style::Color::Cyan);
    assert!(title_cell.modifier.contains(ratatui::style::Modifier::DIM));
    assert!(!title_cell.modifier.contains(ratatui::style::Modifier::BOLD));

    let btn_cell = &buf[(btn.x, btn.y)];
    assert_eq!(btn_cell.fg, ratatui::style::Color::Cyan);
    assert!(btn_cell.modifier.contains(ratatui::style::Modifier::BOLD));
    assert!(!btn_cell.modifier.contains(ratatui::style::Modifier::DIM));

    // 正文区不再绘制状态框与优先级徽标，树形连接符紧贴左缘（列偏移 1）。
    let row0 = line_string(&buf, area, area.y);
    let row1 = line_string(&buf, area, area.y + 1);
    assert!(row0.starts_with(" ┌─ First step"), "{row0}");
    assert!(row1.starts_with(" └─ Second step"), "{row1}");
    assert!(!row0.contains("[~]") && !row0.contains("P0"), "{row0}");
}

#[test]
fn renders_collapsed_divider_with_expand_glyph_and_meta_without_body() {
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
    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains("├─ todo · [ ] · P1 ─"), "{div_line}");
    let btn = collapse_rect(divider).expect("collapse rect");
    assert_eq!(line_string(&buf, btn, btn.y), "[▲]");
}

#[test]
fn renders_missing_placeholder_with_title_only_on_divider() {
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
    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains("├─ todo ─"), "{div_line}");
    assert!(
        !div_line.contains("·"),
        "Missing 态分割线不含元信息: {div_line}"
    );
    let row = line_string(&buf, area, area.y);
    assert!(row.contains(crate::ui::text::PROMPT_TODO_MISSING), "{row}");
}

#[test]
fn narrow_divider_degrades_meta_before_hiding_collapse_button() {
    let mut r = TodoRecord::new_on(
        "2026-11-18",
        "Task",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    );
    r.id = "n1".into();
    let resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: r,
    };

    // 1. 中等宽度（panel 宽 20，divider 宽 18，btn 占 3 列，avail = 14）：降级为 `todo · [~]`，保住 `[▼]`。
    let mid_panel = Rect::new(0, 0, 20, 6);
    let mid_divider = Rect::new(1, 3, 18, 1);
    let mid_layout = bound_todo_layout(&resolved, 17);
    let mut buf = Buffer::empty(mid_panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel: mid_panel,
            divider: mid_divider,
            area: Some(Rect::new(1, 4, 17, 1)),
            resolved: &resolved,
            layout: &mid_layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    let mid_line = line_string(&buf, mid_panel, mid_divider.y);
    assert!(mid_line.contains("├─ todo · [~] ─"), "{mid_line}");
    assert!(!mid_line.contains("P1"), "{mid_line}");
    assert!(mid_line.contains("[▼]"), "{mid_line}");

    // 2. 更窄宽度（panel 宽 14，divider 宽 12，btn 占 3 列，avail = 8）：降级为仅 `todo`，仍保住 `[▼]`。
    let narrow_panel = Rect::new(0, 0, 14, 6);
    let narrow_divider = Rect::new(1, 3, 12, 1);
    let narrow_layout = bound_todo_layout(&resolved, 11);
    let mut narrow_buf = Buffer::empty(narrow_panel);
    render(
        &mut narrow_buf,
        &TodoBarRender {
            panel: narrow_panel,
            divider: narrow_divider,
            area: Some(Rect::new(1, 4, 11, 1)),
            resolved: &resolved,
            layout: &narrow_layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    let narrow_line = line_string(&narrow_buf, narrow_panel, narrow_divider.y);
    assert!(narrow_line.contains("├─ todo ─"), "{narrow_line}");
    assert!(!narrow_line.contains("[~]"), "{narrow_line}");
    assert!(narrow_line.contains("[▼]"), "{narrow_line}");
}

#[test]
fn hover_cjk_wide_char_preserves_skip_and_in_progress_cyan_and_un_dimmed_collapse_button() {
    use ratatui::style::{Color, Modifier};

    use crate::app::state::PromptTodoHover;

    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 2);
    let mut r = TodoRecord::new_on(
        "2026-11-18",
        "修复中文渲染",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    );
    r.id = "cjk-1".into();
    let resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: r,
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
            visible_rows: 2,
            collapsed: false,
            focused: true,
            hover: Some(PromptTodoHover::Body),
        },
    );

    // 1. `[▼]` 按钮不得继承分割线的 DIM 修饰。
    let btn = collapse_rect(divider).expect("collapse rect");
    for x in btn.x..btn.right() {
        let cell = &buf[(x, btn.y)];
        assert_eq!(cell.fg, Color::Cyan);
        assert!(cell.modifier.contains(Modifier::BOLD));
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "collapse button cell at {x} must not be DIM"
        );
    }

    // 2. 分割线上的 `[~]` 状态框保留进行中 Cyan 前景色。
    let div_line = line_string(&buf, panel, divider.y);
    let status_offset = div_line
        .find("[~]")
        .map(|byte_idx| div_line[..byte_idx].chars().count() as u16)
        .expect("status on divider");
    let status_cell = &buf[(panel.x + status_offset, divider.y)];
    assert_eq!(status_cell.symbol(), "[");
    assert_eq!(status_cell.fg, Color::Cyan);

    // 3. CJK 宽字符从 PROMPT_TODO_TEXT_OFFSET 起绘，不破坏续格 Skip 标记，保留 Cyan 前景与悬停底色。
    let text_x = area.x + PROMPT_TODO_TEXT_OFFSET;
    let first_cjk = &buf[(text_x, area.y)];
    let trailing = &buf[(text_x + 1, area.y)];
    assert_eq!(first_cjk.symbol(), "修");
    assert_eq!(first_cjk.fg, Color::Cyan);
    assert_eq!(first_cjk.bg, Color::Indexed(240));
    assert_eq!(
        trailing.diff_option,
        ratatui::buffer::CellDiffOption::Skip,
        "CJK wide character trailing cell must be marked Skip so ratatui diff does not overwrite it"
    );
}
