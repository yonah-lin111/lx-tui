//! 列表悬挂缩进与 ASCII 词边界软折集成测试。

use super::*;
use crate::app::paste::encode_pasted_text;
use crate::app::selection::SelectionUnit;

#[test]
fn consecutive_wrapped_list_items_keep_hanging_indent_without_extra_blank_row() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n- second item");
    let rows = p.visual_rows();
    // 行 0: "- alpha beta " (hang=0), "gamma" (hang=2)
    // 行 1: "- second item" (hang=0)，不再插入虚拟空行
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(&p.text()[rows[0].start..rows[0].end], "- alpha beta ");
    assert_eq!(rows[0].hang, 0);
    assert!(!rows[0].top_border);

    assert_eq!(&p.text()[rows[1].start..rows[1].end], "gamma");
    assert_eq!(rows[1].hang, 2);
    assert!(!rows[1].top_border);

    assert_eq!(&p.text()[rows[2].start..rows[2].end], "- second item");
    assert_eq!(rows[2].hang, 0);
    assert!(!rows[2].top_border);
}

#[test]
fn explicit_blank_line_between_list_items_is_preserved_as_single_empty_row() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n\n- second item");
    let rows = p.visual_rows();
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(rows[2].line, 1);
    assert_eq!(rows[2].start, rows[2].end);
    assert_eq!(rows[2].hang, 0);
}

#[test]
fn fenced_code_blocks_disable_hanging_indent_and_word_wrap() {
    let mut p = prompt(16, 12);
    p.set_text("```md\n- alpha beta gamma\n- next item\n```");
    let rows = p.visual_rows();
    assert!(rows.iter().all(|r| r.hang == 0), "{rows:?}");
    // 围栏内禁用 ASCII 词边界回退："- alpha beta gam" 占满 16 列。
    assert_eq!(&p.text()[rows[1].start..rows[1].end], "- alpha beta gam");
    assert_eq!(&p.text()[rows[2].start..rows[2].end], "ma");
}

#[test]
fn hanging_indent_shifts_cursor_cell_navigation_and_click_hit_testing() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n- second");
    // 视觉行：
    // 0: "- alpha beta " (hang 0)
    // 1: "gamma" (hang 2)
    // 2: "- second" (hang 0)

    // 把光标放在续行 'm' (第 2 个字符，偏移 2 in "gamma")
    let gamma_start = p.text().find("gamma").unwrap();
    p.set_cursor_offset(gamma_start + 2);
    // 视觉列 = 2 + hang(2) = 4
    assert_eq!(p.cursor_cell(), Some((1, 4)));

    // 从 (1, 4) 上移到首行保持屏幕列 4：首行 col 4 是 'p' ("- al[p]ha")
    p.move_up();
    assert_eq!(p.cursor_cell(), Some((0, 4)));
    assert_eq!(&p.text()[p.cursor()..p.cursor() + 1], "p");

    // 回到续行 col 4，再下移直接落到 "- second" 的屏幕列 4 ('c')
    p.move_down();
    assert_eq!(p.cursor_cell(), Some((1, 4)));
    p.move_down();
    assert_eq!(p.cursor_cell(), Some((2, 4)));
    assert_eq!(&p.text()[p.cursor()..p.cursor() + 1], "c");

    // 从 "- second" col 4 上移回到续行屏幕列 4（内容偏移 2，即第一个 'm'）
    p.move_up();
    assert_eq!(p.cursor_cell(), Some((1, 4)));
    assert_eq!(p.cursor(), gamma_start + 2);

    // 点击续行悬挂缩进空白列 (row 1, col 0..=1) 钳到续行文本起点（显示为 col 2）
    p.set_cursor_from_cell(1, 0);
    assert_eq!(p.cursor(), gamma_start);
    assert_eq!(p.cursor_cell(), Some((1, 2)));
    p.set_cursor_from_cell(1, 1);
    assert_eq!(p.cursor(), gamma_start);
    assert_eq!(p.cursor_cell(), Some((1, 2)));

    // 点击续行内容列 (row 1, col 4) 落在第 2 个字符
    p.set_cursor_from_cell(1, 4);
    assert_eq!(p.cursor(), gamma_start + 2);
}

#[test]
fn selection_and_cell_ranges_respect_hanging_indent() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n- second item");
    // 选区从 row 1 续行 "gamma" 的 col 2 ('g') 到 row 2 的 col 5 ('o')
    let copied = p.selection_text((1, 2), (2, 5));
    assert_eq!(copied.as_deref(), Some("gamma\n- seco"));

    // 全选复制整段原文本。
    let all = p.selection_text((0, 0), (2, 15));
    assert_eq!(all.as_deref(), Some("- alpha beta gamma\n- second item"));

    // 按词/按行选区：cell_range_for_byte_span 计入 hang。
    let gamma_start = p.text().find("gamma").unwrap();
    let span = p.cell_range_for_byte_span(gamma_start, gamma_start + 5);
    assert_eq!(span, Some(((1, 2), (1, 6))));

    let (line_cells, line_bytes) = p.unit_cell_range(2, 2, SelectionUnit::Line);
    let second_start = p.text().find("- second item").unwrap();
    assert_eq!(line_cells, ((2, 0), (2, 15)));
    assert_eq!(line_bytes, (second_start, p.text().len()));
}

#[test]
fn paste_hit_respects_hanging_indent() {
    let tok = encode_pasted_text("line1\nline2");
    let mut p = prompt(24, 10);
    p.set_text(&format!("- prefix words {tok}\n- next"));
    let rows = p.visual_rows();
    // token 在续行上（hang = 2）
    let cont_row = rows
        .iter()
        .position(|r| !r.top_border && r.hang == 2)
        .expect("wrapped continuation row");
    assert!(p.paste_hit_at_content(cont_row, 0).is_none());
    assert!(p.paste_hit_at_content(cont_row, 1).is_none());
    assert!(p.paste_hit_at_content(cont_row, 2).is_some());
}

#[test]
fn three_row_word_wrapped_list_navigation_does_not_skip_or_stick_middle_row() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta g_1234567 zeta123456789");
    let rows = p.visual_rows();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(&p.text()[rows[0].start..rows[0].end], "- alpha beta ");
    assert_eq!(&p.text()[rows[1].start..rows[1].end], "g_1234567 ");
    assert_eq!(rows[1].hang, 2);
    assert_eq!(&p.text()[rows[2].start..rows[2].end], "zeta123456789");
    assert_eq!(rows[2].hang, 2);

    // Down from Row 0 col 12 lands on Row 1 (must NOT skip to Row 2).
    p.set_cursor_from_cell(0, 12);
    assert_eq!(p.cursor_cell(), Some((0, 12)));
    p.move_down();
    let down_cell = p.cursor_cell().expect("cell on row 1");
    assert_eq!(down_cell.0, 1, "Down must land on Row 1, got {down_cell:?}");

    // Up from Row 2 end lands on Row 1 (must NOT get stuck on Row 2).
    p.set_cursor_offset(p.text().len());
    assert_eq!(p.cursor_cell(), Some((2, 15)));
    p.move_up();
    let up_cell = p.cursor_cell().expect("cell on row 1");
    assert_eq!(up_cell.0, 1, "Up must land on Row 1, got {up_cell:?}");
}

#[test]
fn dragging_strictly_inside_left_margin_produces_no_selection() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma");
    // Row 1 is "gamma" with hang = 2 (cols 0..=1 are left margin).
    assert_eq!(p.selection_text((1, 0), (1, 1)), None);
    assert_eq!(p.selection_bounds((1, 0), (1, 1)), None);
    assert_eq!(p.selection_text_with((1, 1), (1, 1), true), None);
    assert_eq!(p.selection_bounds_with((1, 1), (1, 1), true), None);

    // Dragging into the hang margin from row 0 must stop before row 1's first character.
    assert_eq!(
        p.selection_text((0, 2), (1, 1)).as_deref(),
        Some("alpha beta ")
    );
    let gamma_start = p.text().find("gamma").expect("gamma");
    assert_eq!(p.selection_bounds((0, 2), (1, 1)), Some((2, gamma_start)));
}
