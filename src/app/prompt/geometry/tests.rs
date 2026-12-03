//! 提示词正文分割的几何单元测试。

use ratatui::layout::Rect;

use super::*;
use crate::tiling::pane_inner_rect;

#[test]
fn prompt_body_split_reserves_drawer_rows() {
    let panel = Rect::new(0, 0, 40, 18);
    let body = prompt_body_rect(pane_inner_rect(panel));
    let closed = prompt_body_split(panel, false, 10);
    assert_eq!(closed.main, body_text_rect(body));
    assert!(closed.recent_divider.is_none());

    let two = prompt_body_split(panel, true, 2);
    assert_eq!(two.visible_entries, 2);
    assert_eq!(two.main.height, body.height - 5, "1 行分割线 + 2 条双行");
    assert_eq!(two.recent_text.expect("content").height, 4);
    assert_eq!(two.recent_scrollbar.expect("scrollbar").height, 4);

    let capped = prompt_body_split(panel, true, 10);
    assert_eq!(capped.visible_entries, 3, "半屏容量 3 条");
    assert_eq!(capped.main.height, body.height - 7);

    let one = prompt_body_split(panel, true, 1);
    assert_eq!(one.visible_entries, 2, "仅 1 条记录也保留 2 条高度");
    assert_eq!(one.main.height, body.height - 5);
    assert_eq!(one.recent_text.expect("content").height, 4);
}

#[test]
fn prompt_body_split_grows_to_half_height() {
    // 面板 40x30：内容区 26 行，半屏 13 行，容量 (13-1)/2 = 6 条。
    let panel = Rect::new(0, 0, 40, 30);
    let body = prompt_body_rect(pane_inner_rect(panel));
    let split = prompt_body_split(panel, true, 10);
    assert_eq!(split.visible_entries, 6);
    assert_eq!(split.main.height, body.height - 13);
    assert_eq!(split.recent_text.expect("content").height, 12);
    assert_eq!(split.recent_scrollbar.expect("scrollbar").height, 12);
}

#[test]
fn prompt_body_split_caps_at_twenty_entries() {
    // 面板足够高时，布局仍只按 MAX_RECENT_PAGES 条参与高度计算。
    let panel = Rect::new(0, 0, 40, 100);
    let split = prompt_body_split(panel, true, 25);
    assert_eq!(split.visible_entries, 20);
    assert_eq!(split.recent_text.expect("content").height, 40);
}

#[test]
fn prompt_body_split_shrinks_to_minimum_two_then_suppresses() {
    // 内容区 10 行：抽屉上限 5 行，半屏容量 2 条（1+4）。
    let panel = Rect::new(0, 0, 40, 14);
    let split = prompt_body_split(panel, true, 10);
    assert_eq!(split.visible_entries, 2);
    let body = prompt_body_rect(pane_inner_rect(panel));
    assert_eq!(split.main.height, body.height - 5);

    // 内容区 8 行：半屏 4 行连最低 2 条（5 行）都放不下，直接收起抽屉。
    let shorter = Rect::new(0, 0, 40, 12);
    let split = prompt_body_split(shorter, true, 10);
    assert!(split.recent_divider.is_none());
    assert_eq!(
        split.main,
        body_text_rect(prompt_body_rect(pane_inner_rect(shorter)))
    );

    // 内容区 4 行：同样收起。
    let tiny = Rect::new(0, 0, 40, 8);
    let split = prompt_body_split(tiny, true, 10);
    assert!(split.recent_divider.is_none());
    assert_eq!(
        split.main,
        body_text_rect(prompt_body_rect(pane_inner_rect(tiny)))
    );
}

#[test]
fn prompt_body_split_keeps_empty_state_row() {
    let panel = Rect::new(0, 0, 40, 12);
    let split = prompt_body_split(panel, true, 0);
    assert_eq!(split.visible_entries, 0);
    assert_eq!(split.recent_text.expect("empty row").height, 1);
    assert!(split.recent_scrollbar.expect("gutter").height == 1);
}

#[test]
fn prompt_body_split_with_todo_places_todo_at_bottom_below_recent() {
    let panel = Rect::new(0, 0, 40, 30);
    let body = prompt_body_rect(pane_inner_rect(panel));
    let split = prompt_body_split_with_todo(panel, true, 10, 3, false);
    let todo_div = split.todo_divider.expect("todo divider");
    let todo_text = split.todo_text.expect("todo text");
    let recent_div = split.recent_divider.expect("recent divider");
    let recent_text = split.recent_text.expect("recent text");

    // 顺序：main < recent_divider < recent_text < todo_divider < todo_text == body.bottom()（无底空行）。
    assert!(split.main.bottom() <= recent_div.y);
    assert_eq!(recent_div.y + 1, recent_text.y);
    assert_eq!(recent_text.bottom(), todo_div.y);
    assert_eq!(todo_div.y + 1, todo_text.y);
    assert_eq!(todo_text.height, 3);
    assert_eq!(
        todo_text.bottom(),
        body.bottom(),
        "Todo 条目紧贴底边框，不额外预留底部间隔行"
    );
    assert_eq!(split.todo_visible_rows, 3);
}

#[test]
fn prompt_body_split_with_todo_collapsed_docks_one_row_divider_at_bottom() {
    let panel = Rect::new(0, 0, 40, 20);
    let body = prompt_body_rect(pane_inner_rect(panel));
    let split = prompt_body_split_with_todo(panel, false, 0, 3, true);
    let todo_div = split.todo_divider.expect("collapsed divider");
    assert_eq!(todo_div.y, body.bottom() - 1);
    assert_eq!(todo_div.height, 1);
    assert!(split.todo_text.is_none());
    assert!(split.todo_scrollbar.is_none());
    assert_eq!(split.todo_visible_rows, 0);
    assert_eq!(split.main.bottom(), todo_div.y);
}

#[test]
fn prompt_body_split_with_todo_suppresses_when_too_short() {
    let tiny = Rect::new(0, 0, 40, 7);
    let split = prompt_body_split_with_todo(tiny, false, 0, 2, false);
    assert!(split.todo_divider.is_none());
    assert!(split.todo_text.is_none());
    assert_eq!(split.todo_visible_rows, 0);
}

#[test]
fn bound_todo_layout_formats_group_tree_and_missing() {
    use crate::app::state::todo::ResolvedTodoBinding;
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    let missing = bound_todo_layout(&ResolvedTodoBinding::Missing, 30);
    assert_eq!(missing.rows, vec![BoundTodoRow::Missing]);
    assert_eq!(missing.rows[0].text_offset(), 0);

    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "alpha",
        TodoStatus::InProgress,
        TodoPriority::P2,
        0,
    );
    g1.id = "g1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "beta",
        TodoStatus::InProgress,
        TodoPriority::P0,
        1,
    );
    g2.id = "g2".into();
    let mut g3 = TodoRecord::new_on(
        "2026-11-18",
        "gamma",
        TodoStatus::InProgress,
        TodoPriority::P1,
        2,
    );
    g3.id = "g3".into();

    let group_layout = bound_todo_layout(
        &ResolvedTodoBinding::Group {
            date: "2026-11-18".into(),
            group_id: "tgrp".into(),
            records: vec![g1, g2, g3],
        },
        40,
    );
    assert_eq!(group_layout.rows.len(), 3);
    assert!(matches!(
        &group_layout.rows[0],
        BoundTodoRow::Item {
            text,
            status: TodoStatus::InProgress,
            grouped: true,
            branch: "",
            hard_break: true,
            item_index: 0,
            prefix_offset: Some(0),
        } if text == "alpha"
    ));
    assert_eq!(group_layout.rows[0].text_offset(), 0);
    assert!(matches!(
        &group_layout.rows[1],
        BoundTodoRow::Item {
            text,
            status: TodoStatus::InProgress,
            grouped: true,
            branch: "├─ ",
            hard_break: true,
            item_index: 1,
            prefix_offset: Some(0),
        } if text == "beta"
    ));
    assert_eq!(group_layout.rows[1].text_offset(), 3);
    assert!(matches!(
        &group_layout.rows[2],
        BoundTodoRow::Item {
            text,
            status: TodoStatus::InProgress,
            grouped: true,
            branch: "└─ ",
            hard_break: true,
            item_index: 2,
            prefix_offset: Some(0),
        } if text == "gamma"
    ));
    assert_eq!(group_layout.rows[2].text_offset(), 3);

    // 单条正文从 PROMPT_TODO_TEXT_OFFSET(1) 开始全宽排布：宽度 16 时可用 15 列，不因旧状态/优先级占位提前折行。
    let mut single = TodoRecord::new_on(
        "2026-11-18",
        "123456789012345",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    single.id = "s1".into();
    let single_layout = bound_todo_layout(
        &ResolvedTodoBinding::Item {
            date: "2026-11-18".into(),
            record: single,
        },
        16,
    );
    assert_eq!(single_layout.rows.len(), 1);
    assert!(matches!(
        &single_layout.rows[0],
        BoundTodoRow::Item {
            text,
            grouped: false,
            branch: "",
            item_index: 0,
            prefix_offset: Some(0),
            ..
        } if text == "123456789012345"
    ));
    assert_eq!(single_layout.rows[0].text_offset(), 0);
}

#[test]
fn bound_todo_layout_wraps_group_head_and_children_with_indented_widths() {
    use crate::app::state::todo::ResolvedTodoBinding;
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    // content_width = 16 -> base_w = 15:
    // - 首条：first_w = 15（无连线），cont_w = 12（扣 3 列 `│  `）
    // - 子项：first_w = cont_w = 12（扣 3 列 `├─ ` / `└─ ` / `│  ` / `   `）
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "123456789012345abcdefghijklX",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    g1.id = "g1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "123456789mid123456789\nbug: tail",
        TodoStatus::InProgress,
        TodoPriority::P1,
        1,
    );
    g2.id = "g2".into();
    let mut g3 = TodoRecord::new_on(
        "2026-11-18",
        "123456789abcdefghijklmnoopqrstuvwxyz!",
        TodoStatus::Done,
        TodoPriority::P2,
        2,
    );
    g3.id = "g3".into();

    let layout = bound_todo_layout(
        &ResolvedTodoBinding::Group {
            date: "2026-11-18".into(),
            group_id: "wrap-grp".into(),
            records: vec![g1.clone(), g2.clone(), g3.clone()],
        },
        16,
    );
    assert_eq!(layout.rows.len(), 9);

    // 首条首行宽 15（text_offset = 0），续行宽 12（branch = "│  "，text_offset = 3）
    assert!(matches!(
        &layout.rows[0],
        BoundTodoRow::Item {
            text,
            branch: "",
            hard_break: true,
            item_index: 0,
            prefix_offset: Some(0),
            ..
        } if text == "123456789012345"
    ));
    assert_eq!(layout.rows[0].text_offset(), 0);
    assert!(matches!(
        &layout.rows[1],
        BoundTodoRow::Item {
            text,
            branch: "│  ",
            hard_break: false,
            item_index: 0,
            prefix_offset: Some(15),
            ..
        } if text == "abcdefghijkl"
    ));
    assert_eq!(layout.rows[1].text_offset(), 3);
    assert!(matches!(
        &layout.rows[2],
        BoundTodoRow::Item {
            text,
            branch: "│  ",
            hard_break: false,
            item_index: 0,
            prefix_offset: Some(27),
            ..
        } if text == "X"
    ));
    assert_eq!(layout.rows[2].text_offset(), 3);

    // 中间子项：首行与续行均为宽 12（├─ / │  ），\n 后续行宽 12 且 prefix_offset = None
    assert!(matches!(
        &layout.rows[3],
        BoundTodoRow::Item {
            text,
            branch: "├─ ",
            hard_break: true,
            item_index: 1,
            prefix_offset: Some(0),
            ..
        } if text == "123456789mid"
    ));
    assert_eq!(layout.rows[3].text_offset(), 3);
    assert!(matches!(
        &layout.rows[4],
        BoundTodoRow::Item {
            text,
            branch: "│  ",
            hard_break: false,
            item_index: 1,
            prefix_offset: Some(12),
            ..
        } if text == "123456789"
    ));
    assert_eq!(layout.rows[4].text_offset(), 3);
    assert!(matches!(
        &layout.rows[5],
        BoundTodoRow::Item {
            text,
            branch: "│  ",
            hard_break: true,
            item_index: 1,
            prefix_offset: None,
            ..
        } if text == "bug: tail"
    ));
    assert_eq!(layout.rows[5].text_offset(), 3);

    // 末项：首行宽 12（└─ ），续行宽 12（"   "），超出 3 行时按 cont_width(12) 截断并加 `…`
    assert!(matches!(
        &layout.rows[6],
        BoundTodoRow::Item {
            text,
            branch: "└─ ",
            hard_break: true,
            item_index: 2,
            prefix_offset: Some(0),
            ..
        } if text == "123456789abc"
    ));
    assert_eq!(layout.rows[6].text_offset(), 3);
    assert!(matches!(
        &layout.rows[7],
        BoundTodoRow::Item {
            text,
            branch: "   ",
            hard_break: false,
            item_index: 2,
            prefix_offset: Some(12),
            ..
        } if text == "defghijklmno"
    ));
    assert!(matches!(
        &layout.rows[8],
        BoundTodoRow::Item {
            text,
            branch: "   ",
            hard_break: false,
            item_index: 2,
            prefix_offset: Some(24),
            ..
        } if text == "opqrstuvwxy…"
    ));

    // 单成员组续行使用 3 列空格 `"   "`（而非 `"│  "`）。
    let single_group = bound_todo_layout(
        &ResolvedTodoBinding::Group {
            date: "2026-11-18".into(),
            group_id: "single-grp".into(),
            records: vec![g1.clone()],
        },
        16,
    );
    assert!(matches!(
        &single_group.rows[0],
        BoundTodoRow::Item { branch: "", .. }
    ));
    assert!(matches!(
        &single_group.rows[1],
        BoundTodoRow::Item { branch: "   ", .. }
    ));

    // 极窄宽度（0 / 4）安全钳制，不 panic 且不发生下溢。
    for tiny_w in [0u16, 4] {
        let narrow = bound_todo_layout(
            &ResolvedTodoBinding::Group {
                date: "2026-11-18".into(),
                group_id: "tiny-grp".into(),
                records: vec![g1.clone(), g2.clone()],
            },
            tiny_w,
        );
        assert!(!narrow.rows.is_empty());
    }
}

#[test]
fn bound_todo_layout_tracks_prefix_offset_across_soft_wraps_and_clears_after_newline() {
    use crate::app::state::todo::ResolvedTodoBinding;
    use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

    let mut rec = TodoRecord::new_on(
        "2026-11-18",
        "1234567890abcdef\nbug: line2",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    rec.id = "wrap-1".into();
    let layout = bound_todo_layout(
        &ResolvedTodoBinding::Item {
            date: "2026-11-18".into(),
            record: rec,
        },
        11, // text_w = 10
    );
    assert_eq!(layout.rows.len(), 3);
    assert!(matches!(
        &layout.rows[0],
        BoundTodoRow::Item {
            text,
            hard_break: true,
            item_index: 0,
            prefix_offset: Some(0),
            ..
        } if text == "1234567890"
    ));
    assert!(matches!(
        &layout.rows[1],
        BoundTodoRow::Item {
            text,
            hard_break: false,
            item_index: 0,
            prefix_offset: Some(10),
            ..
        } if text == "abcdef"
    ));
    assert!(matches!(
        &layout.rows[2],
        BoundTodoRow::Item {
            text,
            hard_break: true,
            item_index: 0,
            prefix_offset: None,
            ..
        } if text == "bug: line2"
    ));
}

#[test]
fn prompt_body_split_handles_zero_and_narrow_rects_without_underflow() {
    for panel in [
        Rect::new(0, 0, 0, 0),
        Rect::new(0, 0, 1, 1),
        Rect::new(0, 0, 2, 10),
        Rect::new(0, 0, 3, 20),
    ] {
        for recent_open in [false, true] {
            let split = prompt_body_split(panel, recent_open, 5);
            assert!(split.main_scrollbar.is_none());
            assert!(split.recent_scrollbar.is_none());

            for todo_collapsed in [false, true] {
                let with_todo =
                    prompt_body_split_with_todo(panel, recent_open, 5, 4, todo_collapsed);
                assert!(with_todo.main_scrollbar.is_none());
                assert!(with_todo.recent_scrollbar.is_none());
                assert!(with_todo.todo_scrollbar.is_none());
            }
        }
    }

    // 直接传入 x=0, width=0 的 body，验证内部辅助函数也不会在 `body.right() - 1` 下溢。
    let zero_x_body = Rect::new(0, 0, 0, 12);
    let direct_suppressed = suppressed_split(zero_x_body);
    assert!(direct_suppressed.main_scrollbar.is_none());
    let direct_recent = split_main_and_recent(zero_x_body, true, 2);
    assert!(direct_recent.main_scrollbar.is_none());
    assert!(direct_recent.recent_scrollbar.is_none());
}
