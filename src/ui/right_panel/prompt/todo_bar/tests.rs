//! Prompt 底部固定 Todo 栏渲染与几何命中单元测试。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;

use crate::app::prompt::geometry::{
    BoundTodoLayout, BoundTodoRow, PROMPT_TODO_GROUP_BRANCH_WIDTH, bound_todo_layout,
};
use crate::app::state::todo::ResolvedTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

use super::{TodoBarRender, collapse_rect, render, todo_block_start_x};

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
    assert!(div_line.contains("├todo · [~] · P0─"), "{div_line}");
    assert!(div_line.contains("[▼]"), "{div_line}");
    let btn = collapse_rect(divider).expect("collapse rect");
    assert_eq!(btn.x, divider.right() - 3, "紧贴右边框内侧对齐 Agents");
    assert_eq!(line_string(&buf, btn, btn.y), "[▼]");
    let title_cell = &buf[(divider.x, divider.y)];
    assert_eq!(title_cell.symbol(), "t");
    assert_eq!(title_cell.fg, ratatui::style::Color::Cyan);
    assert!(title_cell.modifier.contains(ratatui::style::Modifier::DIM));
    assert!(!title_cell.modifier.contains(ratatui::style::Modifier::BOLD));

    let btn_cell = &buf[(btn.x, btn.y)];
    assert_eq!(btn_cell.fg, ratatui::style::Color::Cyan);
    assert!(btn_cell.modifier.contains(ratatui::style::Modifier::BOLD));
    assert!(!btn_cell.modifier.contains(ratatui::style::Modifier::DIM));

    // 正文区不再绘制状态框与优先级徽标；无滚动条时按整栏内宽（38 列）整体水平居中，
    // max_width = 3 + 11 = 14，offset = (38 - 14) / 2 = 12（x = divider.x + 12）。
    let paint_area = Rect {
        x: divider.x,
        width: divider.width.max(area.width),
        ..area
    };
    assert_eq!(todo_block_start_x(paint_area, &layout.rows), area.x + 12);
    let row0 = line_string(&buf, paint_area, area.y);
    let row1 = line_string(&buf, paint_area, area.y + 1);
    assert!(
        row0.starts_with(&format!("{:12}┌─ First step", "")),
        "{row0}"
    );
    assert!(
        row1.starts_with(&format!("{:12}└─ Second step", "")),
        "{row1}"
    );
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
    assert!(div_line.contains("├todo · [ ] · P1─"), "{div_line}");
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
    assert!(div_line.contains("├todo─"), "{div_line}");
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

    // 1. 中等宽度（panel 宽 18，divider 宽 16，btn 占 3 列，avail = 13）：降级为 `todo · [~]`，保住 `[▼]`。
    let mid_panel = Rect::new(0, 0, 18, 6);
    let mid_divider = Rect::new(1, 3, 16, 1);
    let mid_layout = bound_todo_layout(&resolved, 15);
    let mut buf = Buffer::empty(mid_panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel: mid_panel,
            divider: mid_divider,
            area: Some(Rect::new(1, 4, 15, 1)),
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
    assert!(mid_line.contains("├todo · [~]─"), "{mid_line}");
    assert!(!mid_line.contains("P1"), "{mid_line}");
    assert!(mid_line.contains("[▼]"), "{mid_line}");

    // 2. 更窄宽度（panel 宽 12，divider 宽 10，btn 占 3 列，avail = 7）：降级为仅 `todo`，仍保住 `[▼]`。
    let narrow_panel = Rect::new(0, 0, 12, 6);
    let narrow_divider = Rect::new(1, 3, 10, 1);
    let narrow_layout = bound_todo_layout(&resolved, 9);
    let mut narrow_buf = Buffer::empty(narrow_panel);
    render(
        &mut narrow_buf,
        &TodoBarRender {
            panel: narrow_panel,
            divider: narrow_divider,
            area: Some(Rect::new(1, 4, 9, 1)),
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
    assert!(narrow_line.contains("├todo─"), "{narrow_line}");
    assert!(!narrow_line.contains("[~]"), "{narrow_line}");
    assert!(narrow_line.contains("[▼]"), "{narrow_line}");

    // 3. 恰好 4 列可用（divider 宽 4，无折叠按钮）：`avail == base_w` 仍必须渲染 `todo`。
    let exact_panel = Rect::new(0, 0, 6, 6);
    let exact_divider = Rect::new(1, 3, 4, 1);
    let exact_layout = bound_todo_layout(&resolved, 4);
    let mut exact_buf = Buffer::empty(exact_panel);
    render(
        &mut exact_buf,
        &TodoBarRender {
            panel: exact_panel,
            divider: exact_divider,
            area: Some(Rect::new(1, 4, 4, 1)),
            resolved: &resolved,
            layout: &exact_layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    let exact_line = line_string(&exact_buf, exact_panel, exact_divider.y);
    assert!(exact_line.contains("├todo┤"), "{exact_line}");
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

    // 3. CJK 宽字符从整块居中起始列起绘（无滚动条时按整栏 38 列居中：width = 12，offset = (38 - 12) / 2 = 13），
    //    不破坏续格 Skip 标记，保留 Cyan 前景与整行悬停底色。
    let paint_area = Rect {
        x: divider.x,
        width: divider.width.max(area.width),
        ..area
    };
    let text_x = todo_block_start_x(paint_area, &layout.rows);
    assert_eq!(text_x, area.x + 13);
    let first_cjk = &buf[(text_x, area.y)];
    let trailing = &buf[(text_x + 1, area.y)];
    assert_eq!(first_cjk.symbol(), "修");
    assert_eq!(first_cjk.fg, Color::Cyan);
    assert_eq!(first_cjk.bg, Color::Indexed(240));
    assert_eq!(buf[(area.x, area.y)].bg, Color::Indexed(240));
    assert_eq!(buf[(area.right() - 1, area.y)].bg, Color::Indexed(240));
    assert_eq!(
        trailing.diff_option,
        CellDiffOption::Skip,
        "CJK wide character trailing cell must be marked Skip so ratatui diff does not overwrite it"
    );
}

#[test]
fn centers_single_item_horizontally() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let mut r = TodoRecord::new_on(
        "2026-11-18",
        "Write tests",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    r.id = "s1".into();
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
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );

    // "Write tests" 宽 11，offset = (37 - 11) / 2 = 13。
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x + 13);
    let row0 = line_string(&buf, area, area.y);
    assert_eq!(row0, format!("{:13}Write tests{:13}", "", ""));
}

#[test]
fn centers_multiline_wrapped_block_by_widest_row() {
    let panel = Rect::new(0, 0, 32, 10);
    let divider = Rect::new(1, 4, 30, 1);
    let area = Rect::new(1, 5, 30, 3);
    let mut r = TodoRecord::new_on(
        "2026-11-18",
        "alpha beta gamma\nok",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    );
    r.id = "m1".into();
    let resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: r,
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 2);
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
            focused: false,
            hover: None,
        },
    );

    // 最宽行 "alpha beta gamma" 宽 16，offset = (30 - 16) / 2 = 7；
    // 次行 "ok" 与首行保持同一左沿（offset 7），而非按单行自身居中到 offset 14。
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x + 7);
    let row0 = line_string(&buf, area, area.y);
    let row1 = line_string(&buf, area, area.y + 1);
    assert_eq!(row0, format!("{:7}alpha beta gamma{:7}", "", ""));
    assert_eq!(row1, format!("{:7}ok{:21}", "", ""));

    // 软折行场景同样按最宽视觉行对齐整块左沿。
    let wrap_panel = Rect::new(0, 0, 18, 8);
    let wrap_divider = Rect::new(1, 4, 16, 1);
    let wrap_area = Rect::new(1, 5, 16, 2);
    let mut r_wrap = TodoRecord::new_on(
        "2026-11-18",
        "123456789012345tail",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    );
    r_wrap.id = "m2".into();
    let wrap_resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: r_wrap,
    };
    let wrap_layout = bound_todo_layout(&wrap_resolved, wrap_area.width);
    assert_eq!(wrap_layout.rows.len(), 2);
    let mut wrap_buf = Buffer::empty(wrap_panel);
    render(
        &mut wrap_buf,
        &TodoBarRender {
            panel: wrap_panel,
            divider: wrap_divider,
            area: Some(wrap_area),
            resolved: &wrap_resolved,
            layout: &wrap_layout,
            scroll: 0,
            visible_rows: 2,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    assert_eq!(
        todo_block_start_x(wrap_area, &wrap_layout.rows),
        wrap_area.x
    );
    assert_eq!(
        line_string(&wrap_buf, wrap_area, wrap_area.y),
        "123456789012345 "
    );
    assert_eq!(
        line_string(&wrap_buf, wrap_area, wrap_area.y + 1),
        "tail            "
    );
}

#[test]
fn centers_grouped_three_items_and_continuation_with_aligned_connectors() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 4);
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "Step one\ncont",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    );
    g1.id = "g1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "Middle step longer",
        TodoStatus::InProgress,
        TodoPriority::P0,
        1,
    );
    g2.id = "g2".into();
    let mut g3 = TodoRecord::new_on("2026-11-18", "Done", TodoStatus::Done, TodoPriority::P1, 2);
    g3.id = "g3".into();
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "grp-3".into(),
        records: vec![g1, g2, g3],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 4);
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
            visible_rows: 4,
            collapsed: false,
            focused: true,
            hover: None,
        },
    );

    // 最宽行 "├─ Middle step longer" 宽 3 + 18 = 21，offset = (37 - 21) / 2 = 8。
    let block_x = todo_block_start_x(area, &layout.rows);
    assert_eq!(block_x, area.x + 8);
    assert_eq!(buf[(block_x, area.y)].symbol(), "┌");
    assert_eq!(buf[(block_x, area.y + 1)].symbol(), "│");
    assert_eq!(buf[(block_x, area.y + 2)].symbol(), "├");
    assert_eq!(buf[(block_x, area.y + 3)].symbol(), "└");

    let text_x = block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH;
    assert_eq!(buf[(text_x, area.y)].symbol(), "S");
    assert_eq!(buf[(text_x, area.y + 1)].symbol(), "c");
    assert_eq!(buf[(text_x, area.y + 2)].symbol(), "M");
    assert_eq!(buf[(text_x, area.y + 3)].symbol(), "D");

    assert_eq!(
        line_string(&buf, area, area.y),
        format!("{:8}┌─ Step one{:18}", "", "")
    );
    assert_eq!(
        line_string(&buf, area, area.y + 1),
        format!("{:8}│  cont{:22}", "", "")
    );
    assert_eq!(
        line_string(&buf, area, area.y + 2),
        format!("{:8}├─ Middle step longer{:8}", "", "")
    );
    assert_eq!(
        line_string(&buf, area, area.y + 3),
        format!("{:8}└─ Done{:22}", "", "")
    );
}

#[test]
fn narrow_width_falls_back_to_left_and_clips_cjk_without_half_glyph() {
    // 1. 窄宽度聚合组（area 宽 4，连接符 3 列 + CJK 2 列 = 5 > 4）：回落左沿且不在末列写出半个中文字符。
    let panel = Rect::new(0, 0, 6, 9);
    let divider = Rect::new(1, 4, 4, 1);
    let area = Rect::new(1, 5, 4, 2);
    let mut g1 = TodoRecord::new_on("2026-11-18", "中文", TodoStatus::Todo, TodoPriority::P1, 0);
    g1.id = "c1".into();
    let mut g2 = TodoRecord::new_on("2026-11-18", "a", TodoStatus::Todo, TodoPriority::P2, 1);
    g2.id = "c2".into();
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "narrow-cjk".into(),
        records: vec![g1, g2],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x);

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
            focused: false,
            hover: None,
        },
    );
    assert_eq!(buf[(area.x, area.y)].symbol(), "┌");
    assert_eq!(buf[(area.x + 1, area.y)].symbol(), "─");
    assert_eq!(buf[(area.x + 2, area.y)].symbol(), " ");
    assert_eq!(buf[(area.x + 3, area.y)].symbol(), " ");
    assert_ne!(buf[(area.x + 3, area.y)].diff_option, CellDiffOption::Skip);

    // 2. 单条右边界 CJK 裁剪："a中文" 在宽 3 内容区仅绘制 "a中"（带 Skip），"文" 被安全截掉。
    let single_panel = Rect::new(0, 0, 5, 6);
    let single_divider = Rect::new(1, 3, 3, 1);
    let single_area = Rect::new(1, 4, 3, 1);
    let single_resolved = ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: TodoRecord::new_on("2026-11-18", "a中文", TodoStatus::Todo, TodoPriority::P1, 0),
    };
    let single_layout = BoundTodoLayout {
        rows: vec![BoundTodoRow::Item {
            text: "a中文".into(),
            status: TodoStatus::Todo,
            grouped: false,
            branch: "",
        }],
    };
    assert_eq!(
        todo_block_start_x(single_area, &single_layout.rows),
        single_area.x
    );
    let mut single_buf = Buffer::empty(single_panel);
    render(
        &mut single_buf,
        &TodoBarRender {
            panel: single_panel,
            divider: single_divider,
            area: Some(single_area),
            resolved: &single_resolved,
            layout: &single_layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    assert_eq!(single_buf[(single_area.x, single_area.y)].symbol(), "a");
    assert_eq!(
        single_buf[(single_area.x + 1, single_area.y)].symbol(),
        "中"
    );
    assert_eq!(
        single_buf[(single_area.x + 2, single_area.y)].diff_option,
        CellDiffOption::Skip
    );

    // 3. 极窄 1 列宽容纳不下双宽字符时整字跳过，不写入半格字也不越界。
    let tiny_area = Rect::new(1, 4, 1, 1);
    let tiny_layout = BoundTodoLayout {
        rows: vec![BoundTodoRow::Item {
            text: "中".into(),
            status: TodoStatus::Todo,
            grouped: false,
            branch: "",
        }],
    };
    assert_eq!(
        todo_block_start_x(tiny_area, &tiny_layout.rows),
        tiny_area.x
    );
    let mut tiny_buf = Buffer::empty(Rect::new(0, 0, 3, 6));
    render(
        &mut tiny_buf,
        &TodoBarRender {
            panel: Rect::new(0, 0, 3, 6),
            divider: Rect::new(1, 3, 1, 1),
            area: Some(tiny_area),
            resolved: &single_resolved,
            layout: &tiny_layout,
            scroll: 0,
            visible_rows: 1,
            collapsed: false,
            focused: false,
            hover: None,
        },
    );
    assert_eq!(tiny_buf[(tiny_area.x, tiny_area.y)].symbol(), " ");
}

#[test]
fn scroll_keeps_block_start_x_invariant_across_scroll_offsets() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 2);
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "Very long first group item",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    g1.id = "sc1".into();
    let mut g2 = TodoRecord::new_on("2026-11-18", "mid", TodoStatus::Todo, TodoPriority::P2, 1);
    g2.id = "sc2".into();
    let mut g3 = TodoRecord::new_on(
        "2026-11-18",
        "a",
        TodoStatus::InProgress,
        TodoPriority::P0,
        2,
    );
    g3.id = "sc3".into();
    let mut g4 = TodoRecord::new_on("2026-11-18", "b", TodoStatus::Done, TodoPriority::P2, 3);
    g4.id = "sc4".into();
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "scroll-grp".into(),
        records: vec![g1, g2, g3, g4],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 4);

    // 整份 layout.rows 最宽行 "┌─ Very long first group item" 宽 29，offset = (37 - 29) / 2 = 4。
    let expected_block_x = area.x + 4;
    assert_eq!(todo_block_start_x(area, &layout.rows), expected_block_x);

    let mut top_buf = Buffer::empty(panel);
    render(
        &mut top_buf,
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
            hover: None,
        },
    );
    assert_eq!(top_buf[(expected_block_x, area.y)].symbol(), "┌");
    assert_eq!(top_buf[(expected_block_x, area.y + 1)].symbol(), "├");

    // 滚动到仅含极短条目 ("a", "b") 的底部切片时，起始列仍保持 area.x + 4 不左右抖动。
    let mut bottom_buf = Buffer::empty(panel);
    render(
        &mut bottom_buf,
        &TodoBarRender {
            panel,
            divider,
            area: Some(area),
            resolved: &resolved,
            layout: &layout,
            scroll: 2,
            visible_rows: 2,
            collapsed: false,
            focused: true,
            hover: None,
        },
    );
    assert_eq!(bottom_buf[(expected_block_x, area.y)].symbol(), "├");
    assert_eq!(bottom_buf[(expected_block_x, area.y + 1)].symbol(), "└");
    assert_eq!(
        line_string(&bottom_buf, area, area.y),
        format!("{:4}├─ a{:29}", "", "")
    );
    assert_eq!(
        line_string(&bottom_buf, area, area.y + 1),
        format!("{:4}└─ b{:29}", "", "")
    );
}

#[test]
fn single_item_centers_horizontally_within_container_width() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let mut r = TodoRecord::new_on(
        "2026-11-21",
        "global",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    r.id = "g-1".into();
    let resolved = ResolvedTodoBinding::Item {
        date: "2026-11-21".into(),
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
            visible_rows: 1,
            collapsed: false,
            focused: true,
            hover: None,
        },
    );

    // `global` 宽 6 列，容器内宽 38 列 -> 左右各 16 列留白（起始列 = divider.x + 16 = 17）。
    let expected_x = divider.x + (divider.width - 6) / 2;
    assert_eq!(buf[(expected_x, area.y)].symbol(), "g");
    assert_eq!(buf[(expected_x + 5, area.y)].symbol(), "l");
    assert_eq!(buf[(expected_x - 1, area.y)].symbol(), " ");
    assert_eq!(buf[(expected_x + 6, area.y)].symbol(), " ");
}
