//! `CommandItem::TreeRow` 绑定方括号、标签渲染与宽度预算测试。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::super::items::tree_row_width;
use super::*;

#[test]
fn tree_row_width_accounts_for_bind_tag_when_meta_row_is_widest() {
    let base = CommandItem::TreeRow {
        status: "[ ]",
        status_style: style::todo_status_open(),
        bracket_style: None,
        badge: "P1",
        badge_style: style::accent(),
        bind_tag: "",
        bind_tag_style: Style::default(),
        prefix1: "• ",
        line1: "hi",
        prefix2: "",
        line2: "",
        suffix2: "",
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
        bind_tag: text::TODO_CHOOSER_TAG_CURRENT,
        bind_tag_style: style::todo_chooser_current_tag(),
        prefix1: "• ",
        line1: "hi",
        prefix2: "",
        line2: "",
        suffix2: "",
        prefix_style: style::muted(),
        text_style: style::text(),
        suffix_style: style::muted(),
    };
    let w_base = tree_row_width(&base).expect("base width");
    let w_tag = tree_row_width(&with_tag).expect("tag width");
    assert_eq!(
        w_tag,
        w_base + COLUMN_GAP + text::TODO_CHOOSER_TAG_CURRENT.len()
    );
}

#[test]
fn tree_row_renders_colored_brackets_bind_tag_and_preserves_selection_bg() {
    let area = Rect::new(0, 0, 36, 12);
    let mut buf = Buffer::empty(area);
    let items = [
        CommandItem::TreeRow {
            status: "[~]",
            status_style: style::todo_status_active(),
            bracket_style: Some(style::todo_bound_bracket()),
            badge: "P1",
            badge_style: style::accent(),
            bind_tag: text::TODO_CHOOSER_TAG_CURRENT,
            bind_tag_style: style::todo_chooser_current_tag(),
            prefix1: "• ",
            line1: "fix",
            prefix2: "",
            line2: "",
            suffix2: "",
            prefix_style: style::muted(),
            text_style: style::text(),
            suffix_style: style::muted(),
        },
        CommandItem::TreeRow {
            status: "[ ]",
            status_style: style::todo_status_open(),
            bracket_style: Some(style::todo_bound_bracket()),
            badge: "P2",
            badge_style: style::muted(),
            bind_tag: text::TODO_CHOOSER_TAG_BOUND,
            bind_tag_style: style::todo_chooser_bound_tag(),
            prefix1: "• ",
            line1: "other",
            prefix2: "",
            line2: "",
            suffix2: "",
            prefix_style: style::muted(),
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
    let sel_bg = style::overlay_selection().bg.expect("selection bg");

    // 面板自适应宽度必须容纳完整 `[current]` 标签（不被右侧边框截断）。
    let row0 = row_text(&buf, lay.rect, lay.content.y);
    assert!(
        row0.contains("[~] · P1 [current]"),
        "首行应完整展示状态、徽标与 [current]: {row0:?}"
    );
    let b0_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, lay.content.y)].symbol() == "[")
        .expect("open bracket");
    assert_eq!(buf[(b0_x, lay.content.y)].fg, amber);
    assert_eq!(buf[(b0_x, lay.content.y)].bg, sel_bg);
    assert_eq!(buf[(b0_x + 1, lay.content.y)].symbol(), "~");
    assert_eq!(buf[(b0_x + 1, lay.content.y)].fg, accent_fg);
    assert_eq!(buf[(b0_x + 1, lay.content.y)].bg, sel_bg);
    assert_eq!(buf[(b0_x + 2, lay.content.y)].symbol(), "]");
    assert_eq!(buf[(b0_x + 2, lay.content.y)].fg, amber);
    assert_eq!(buf[(b0_x + 2, lay.content.y)].bg, sel_bg);

    let tag0_x = (b0_x + 3..lay.rect.right())
        .find(|&x| buf[(x, lay.content.y)].symbol() == "[")
        .expect("[current] start");
    assert_eq!(buf[(tag0_x, lay.content.y)].fg, accent_fg);
    assert_eq!(buf[(tag0_x, lay.content.y)].bg, sel_bg);

    // 第 2 项（BoundOther，未高亮）：橙色括号与橙色 `[bound]`。
    let y1 = lay.content.y + 2;
    let row1 = row_text(&buf, lay.rect, y1);
    assert!(row1.contains("[ ] · P2 [bound]"), "{row1:?}");
    let b1_x = (lay.rect.x..lay.rect.right())
        .find(|&x| buf[(x, y1)].symbol() == "[")
        .expect("row1 open bracket");
    assert_eq!(buf[(b1_x, y1)].fg, amber);
    assert_eq!(buf[(b1_x + 2, y1)].fg, amber);
    let tag1_x = (b1_x + 3..lay.rect.right())
        .find(|&x| buf[(x, y1)].symbol() == "[")
        .expect("[bound] start");
    assert_eq!(buf[(tag1_x, y1)].fg, amber);
}
