//! `CommandItem::TreeRow` 绑定方括号、标签渲染、子行与宽度预算测试。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use super::super::items::tree_row_width;
use super::*;

#[test]
fn tree_row_width_accounts_for_bind_tag_and_sub_lines() {
    let base = CommandItem::TreeRow {
        status: "[ ]",
        status_style: style::todo_status_open(),
        bracket_style: None,
        badge: "P1",
        badge_style: style::accent(),
        line1: "hi",
        line1_type_prefix: None,
        bind_tag: "",
        bind_tag_style: Style::default(),
        sub1: None,
        sub2: None,
        prefix_style: style::muted(),
        text_style: style::text(),
        suffix_style: style::muted(),
    };
    let with_tag = CommandItem::TreeRow {
        status: "[ ]",
        status_style: style::todo_status_open(),
        bracket_style: Some(style::todo_bound_bracket()),
        badge: "P1",
        badge_style: style::accent(),
        line1: "hi",
        line1_type_prefix: None,
        bind_tag: text::TODO_CHOOSER_TAG_CURRENT,
        bind_tag_style: style::todo_chooser_current_tag(),
        sub1: None,
        sub2: None,
        prefix_style: style::muted(),
        text_style: style::text(),
        suffix_style: style::muted(),
    };
    let with_subs = CommandItem::TreeRow {
        status: "[ ]",
        status_style: style::todo_status_open(),
        bracket_style: None,
        badge: "P0",
        badge_style: style::accent(),
        line1: "hi",
        line1_type_prefix: None,
        bind_tag: "",
        bind_tag_style: Style::default(),
        sub1: Some(TreeSubLine {
            prefix: "    ├─ ",
            text: "mid",
            type_prefix: None,
            suffix: "",
        }),
        sub2: Some(TreeSubLine {
            prefix: "    └─ ",
            text: "longer child",
            type_prefix: None,
            suffix: " (+2)",
        }),
        prefix_style: style::muted(),
        text_style: style::text(),
        suffix_style: style::muted(),
    };
    let w_base = tree_row_width(&base).expect("base width");
    let w_tag = tree_row_width(&with_tag).expect("tag width");
    let w_subs = tree_row_width(&with_subs).expect("subs width");
    assert_eq!(w_base, "[ ] P1 hi".len());
    assert_eq!(
        w_tag,
        w_base + COLUMN_GAP + text::TODO_CHOOSER_TAG_CURRENT.len()
    );
    assert_eq!(w_subs, "    └─ longer child (+2)".chars().count());
    assert_eq!(item_height(&base), 1);
    assert_eq!(item_height(&with_subs), 3);
}

#[test]
fn tree_row_renders_colored_brackets_bind_tag_and_preserves_selection_bg() {
    use crate::db::todo::{TodoPriority, TodoStatus};

    let area = Rect::new(0, 0, 44, 14);
    let mut buf = Buffer::empty(area);
    let items = [
        CommandItem::TreeRow {
            status: "[~]",
            status_style: style::todo_status_active(),
            bracket_style: Some(style::todo_bound_bracket()),
            badge: "P1",
            badge_style: style::todo_priority_badge(TodoPriority::P1, TodoStatus::InProgress),
            line1: "fix",
            line1_type_prefix: None,
            bind_tag: text::TODO_CHOOSER_TAG_CURRENT,
            bind_tag_style: style::todo_chooser_current_tag(),
            sub1: None,
            sub2: None,
            prefix_style: style::todo_group_connector(TodoStatus::InProgress),
            text_style: style::todo_status_active(),
            suffix_style: style::muted(),
        },
        CommandItem::TreeRow {
            status: "[ ]",
            status_style: style::todo_status_open(),
            bracket_style: Some(style::todo_bound_bracket()),
            badge: "P0",
            badge_style: style::todo_priority_badge(TodoPriority::P0, TodoStatus::Todo),
            line1: "head",
            line1_type_prefix: None,
            bind_tag: text::TODO_CHOOSER_TAG_BOUND,
            bind_tag_style: style::todo_chooser_bound_tag(),
            sub1: Some(TreeSubLine {
                prefix: "    ├─ ",
                text: "mid",
                type_prefix: None,
                suffix: "",
            }),
            sub2: Some(TreeSubLine {
                prefix: "    └─ ",
                text: "tail",
                type_prefix: None,
                suffix: " (+2)",
            }),
            prefix_style: style::todo_group_connector(TodoStatus::Todo),
            text_style: style::text(),
            suffix_style: style::muted(),
        },
    ];
    let v = CommandPanelView {
        items: &items,
        active: 0,
        current: Some(0),
        anchor_row: 0,
        ..Default::default()
    };
    let lay = layout(area, &v).expect("layout");
    render(area, &mut buf, &v).expect("render");

    let amber = Color::Indexed(214);
    let accent_fg = style::accent().fg.expect("accent fg");
    let active_fg = style::todo_status_active().fg.expect("active fg");
    let sel_bg = style::overlay_selection().bg.expect("selection bg");

    // 面板自适应宽度必须容纳完整右对齐 `[current]` 标签，且不破坏 P1 徽标自带背景色。
    let y0 = lay.content.y;
    let row0 = row_text(&buf, lay.rect, y0);
    assert!(row0.contains("[~] P1 fix"), "{row0:?}");
    assert!(row0.contains(text::TODO_CHOOSER_TAG_CURRENT), "{row0:?}");
    let b0_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, y0)].symbol() == "[")
        .expect("open bracket");
    assert_eq!(buf[(b0_x, y0)].fg, amber);
    assert_eq!(buf[(b0_x, y0)].bg, sel_bg);
    assert_eq!(buf[(b0_x + 1, y0)].symbol(), "~");
    assert_eq!(buf[(b0_x + 1, y0)].fg, active_fg);
    assert_eq!(buf[(b0_x + 1, y0)].bg, sel_bg);
    assert_eq!(buf[(b0_x + 2, y0)].symbol(), "]");
    assert_eq!(buf[(b0_x + 2, y0)].fg, amber);
    assert_eq!(buf[(b0_x + 2, y0)].bg, sel_bg);
    let p0_x = b0_x + 4;
    assert_eq!(buf[(p0_x, y0)].symbol(), "P");
    assert_eq!(
        buf[(p0_x, y0)].bg,
        style::todo_priority_badge(TodoPriority::P1, TodoStatus::InProgress)
            .bg
            .expect("badge bg")
    );

    let tag0_x = (b0_x + 3..lay.rect.right())
        .find(|&x| buf[(x, y0)].symbol() == "[")
        .expect("[current] start");
    assert_eq!(buf[(tag0_x, y0)].fg, accent_fg);
    assert_eq!(buf[(tag0_x, y0)].bg, sel_bg);

    // 第 2 项（BoundOther，3 行合并组）：首行右对齐 `[bound]`，次/三行对齐 P0（无子行徽标）并带 (+2)。
    let y1 = y0 + 1;
    let row1 = row_text(&buf, lay.rect, y1);
    assert!(row1.contains("[ ] P0 head"), "{row1:?}");
    assert!(row1.contains(text::TODO_CHOOSER_TAG_BOUND), "{row1:?}");
    let b1_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, y1)].symbol() == "[")
        .expect("row1 open bracket");
    assert_eq!(buf[(b1_x, y1)].fg, amber);
    assert_eq!(buf[(b1_x + 2, y1)].fg, amber);
    let tag1_x = (b1_x + 3..lay.rect.right())
        .find(|&x| buf[(x, y1)].symbol() == "[")
        .expect("[bound] start");
    assert_eq!(buf[(tag1_x, y1)].fg, amber);
    assert_eq!(
        tag0_x + text::TODO_CHOOSER_TAG_CURRENT.len() as u16,
        tag1_x + text::TODO_CHOOSER_TAG_BOUND.len() as u16,
        "不同长度的右端绑定标签必须右对齐到同一列"
    );

    let sub1_row = row_text(&buf, lay.rect, y1 + 1);
    assert!(sub1_row.contains("    ├─ mid"), "{sub1_row:?}");
    let branch1_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, y1 + 1)].symbol() == "├")
        .expect("sub1 branch");
    assert_eq!(branch1_x, b1_x + 4, "├─ 必须与首行 P0 同列");

    let sub2_row = row_text(&buf, lay.rect, y1 + 2);
    assert!(sub2_row.contains("    └─ tail (+2)"), "{sub2_row:?}");
    let branch2_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, y1 + 2)].symbol() == "└")
        .expect("sub2 branch");
    assert_eq!(branch2_x, b1_x + 4, "└─ 必须与首行 P0 同列");
    let suffix_x = (branch2_x..lay.rect.right())
        .find(|&x| buf[(x, y1 + 2)].symbol() == "(")
        .expect("suffix start");
    assert!(buf[(suffix_x, y1 + 2)].modifier.contains(Modifier::DIM));
}

#[test]
fn tree_row_omits_bind_tag_when_narrow_to_preserve_line1() {
    let items = [CommandItem::TreeRow {
        status: "[ ]",
        status_style: style::todo_status_open(),
        bracket_style: Some(style::todo_bound_bracket()),
        badge: "P1",
        badge_style: style::accent(),
        line1: "fix authentication bug",
        line1_type_prefix: None,
        bind_tag: text::TODO_CHOOSER_TAG_CURRENT,
        bind_tag_style: style::todo_chooser_current_tag(),
        sub1: None,
        sub2: None,
        prefix_style: style::muted(),
        text_style: style::text(),
        suffix_style: style::muted(),
    }];

    // `inner.width = width - 3`；前导 1 + `[ ] P1 `(7) = 8。
    // `width = 25` → `avail = 14` (`4 + 1 + 9`)：刚好容纳最小 4 列正文 + `[current]`。
    let fit_area = Rect::new(0, 0, 25, 8);
    let mut fit_buf = Buffer::empty(fit_area);
    let fit_view = CommandPanelView {
        items: &items,
        active: 0,
        width: Some(25),
        anchor_row: 0,
        ..Default::default()
    };
    let fit_lay = layout(fit_area, &fit_view).expect("fit layout");
    render(fit_area, &mut fit_buf, &fit_view).expect("fit render");
    let fit_row = row_text(&fit_buf, fit_lay.rect, fit_lay.content.y);
    assert!(fit_row.contains("fix… [current]"), "{fit_row:?}");

    // `width = 24` → `avail = 13` (`< 4 + 1 + 9`)：省略 `[current]`，把全部 13 列留给正文。
    let narrow_area = Rect::new(0, 0, 24, 8);
    let mut narrow_buf = Buffer::empty(narrow_area);
    let narrow_view = CommandPanelView {
        items: &items,
        active: 0,
        width: Some(24),
        anchor_row: 0,
        ..Default::default()
    };
    let narrow_lay = layout(narrow_area, &narrow_view).expect("narrow layout");
    render(narrow_area, &mut narrow_buf, &narrow_view).expect("narrow render");
    let narrow_row = row_text(&narrow_buf, narrow_lay.rect, narrow_lay.content.y);
    assert!(
        !narrow_row.contains(text::TODO_CHOOSER_TAG_CURRENT),
        "{narrow_row:?}"
    );
    assert!(narrow_row.contains("fix authenti…"), "{narrow_row:?}");
}
