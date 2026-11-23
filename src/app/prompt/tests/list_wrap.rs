//! 列表悬挂缩进、多行列表项后呼吸空行与 ASCII 词边界软折集成测试。

use super::*;
use crate::app::paste::encode_pasted_text;
use crate::app::selection::SelectionUnit;

#[test]
fn consecutive_wrapped_list_items_insert_single_spacer_row() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n- second item");
    let rows = p.visual_rows();
    // 行 0: "- alpha beta " (hang=0), "gamma" (hang=2)
    // 呼吸空行: spacer=true (line=1)
    // 行 1: "- second item" (hang=0)
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert_eq!(&p.text()[rows[0].start..rows[0].end], "- alpha beta ");
    assert_eq!(rows[0].hang, 0);
    assert!(!rows[0].is_virtual());

    assert_eq!(&p.text()[rows[1].start..rows[1].end], "gamma");
    assert_eq!(rows[1].hang, 2);
    assert!(!rows[1].is_virtual());

    assert!(rows[2].spacer);
    assert!(rows[2].is_virtual());
    assert_eq!(rows[2].line, 1);
    assert_eq!(rows[2].start, rows[2].end);

    assert_eq!(&p.text()[rows[3].start..rows[3].end], "- second item");
    assert_eq!(rows[3].hang, 0);
    assert!(!rows[3].spacer);
}

#[test]
fn empty_headers_and_parent_to_child_stay_tight_while_single_line_siblings_space() {
    let mut p = prompt(40, 12);
    p.set_text("- Reference:\n- Location:\n- Notes:\n  - first short\n  - second short");
    let rows = p.visual_rows();
    // 0: "- Reference:"
    // 1: "- Location:"        (空字段头之间无空行)
    // 2: "- Notes:"           (空字段头之间无空行)
    // 3: "  - first short"    (父标题 → 首条缩进子项无空行)
    // 4: spacer               (同级单行子项统一触发空行)
    // 5: "  - second short"
    assert_eq!(rows.len(), 6, "{rows:?}");
    assert!(!rows[0].spacer && !rows[1].spacer && !rows[2].spacer && !rows[3].spacer);
    assert!(rows[4].spacer);
    assert_eq!(rows[4].line, 4);
    assert!(!rows[5].spacer);
}

#[test]
fn explicit_blank_line_between_wrapped_list_items_does_not_double_space() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n\n- second item");
    let rows = p.visual_rows();
    // 显式空行本身不是列表项（meta.is_list = false），不会在空行前再插 spacer。
    assert_eq!(rows.len(), 4, "{rows:?}");
    assert!(rows.iter().all(|r| !r.spacer));
    assert_eq!(rows[2].line, 1);
    assert_eq!(rows[2].start, rows[2].end);
}

#[test]
fn fenced_code_blocks_disable_hanging_indent_word_wrap_and_spacer() {
    let mut p = prompt(16, 12);
    p.set_text("```md\n- alpha beta gamma\n- next item\n```");
    let rows = p.visual_rows();
    assert!(rows.iter().all(|r| !r.spacer && r.hang == 0), "{rows:?}");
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
    // 2: spacer (virtual)
    // 3: "- second" (hang 0)

    // 把光标放在续行 'm' (第 2 个字符，偏移 2 in "gamma")
    let gamma_start = p.text().find("gamma").unwrap();
    p.set_cursor_offset(gamma_start + 2);
    // 视觉列 = 2 + hang(2) = 4
    assert_eq!(p.cursor_cell(), Some((1, 4)));

    // 从 (1, 4) 上移到首行保持屏幕列 4：首行 col 4 是 'p' ("- al[p]ha")
    p.move_up();
    assert_eq!(p.cursor_cell(), Some((0, 4)));
    assert_eq!(&p.text()[p.cursor()..p.cursor() + 1], "p");

    // 回到续行 col 4，再下移：跳过 spacer 直接落到 "- second" 的屏幕列 4 ('c')
    p.move_down();
    assert_eq!(p.cursor_cell(), Some((1, 4)));
    p.move_down();
    assert_eq!(p.cursor_cell(), Some((3, 4)));
    assert_eq!(&p.text()[p.cursor()..p.cursor() + 1], "c");

    // 从 "- second" col 4 上移：跳过 spacer 回到续行屏幕列 4（内容偏移 2，即第一个 'm'）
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

    // 点击 spacer 行 (row 2) 归位到下一行行首 ("- second")
    let second_start = p.text().find("- second").unwrap();
    p.set_cursor_from_cell(2, 5);
    assert_eq!(p.cursor(), second_start);
    assert_eq!(p.cursor_cell(), Some((3, 0)));
}

#[test]
fn selection_across_spacer_copies_single_newline_and_respects_hang() {
    let mut p = prompt(16, 10);
    p.set_text("- alpha beta gamma\n- second item");
    // 选区从 row 1 续行 "gamma" 的 col 2 ('g') 跨过 spacer(row 2) 到 row 3 的 col 5 ('o')
    let copied = p.selection_text((1, 2), (3, 5));
    assert_eq!(copied.as_deref(), Some("gamma\n- seco"));

    // 全选跨 spacer 复制整段原文本，绝不多出空行。
    let all = p.selection_text((0, 0), (3, 15));
    assert_eq!(all.as_deref(), Some("- alpha beta gamma\n- second item"));

    // 按词/按行选区：cell_range_for_byte_span 计入 hang，Line 粒度跳过 spacer。
    let gamma_start = p.text().find("gamma").unwrap();
    let span = p.cell_range_for_byte_span(gamma_start, gamma_start + 5);
    assert_eq!(span, Some(((1, 2), (1, 6))));

    let (line_cells, line_bytes) = p.unit_cell_range(3, 2, SelectionUnit::Line);
    let second_start = p.text().find("- second item").unwrap();
    assert_eq!(line_cells, ((3, 0), (3, 15)));
    assert_eq!(line_bytes, (second_start, p.text().len()));
}

#[test]
fn paste_hit_respects_hanging_indent_and_skips_spacer() {
    let tok = encode_pasted_text("line1\nline2");
    let mut p = prompt(24, 10);
    p.set_text(&format!("- prefix words {tok}\n- next"));
    let rows = p.visual_rows();
    // token 在续行上（hang = 2）
    let cont_row = rows
        .iter()
        .position(|r| !r.is_virtual() && r.hang == 2)
        .expect("wrapped continuation row");
    assert!(p.paste_hit_at_content(cont_row, 0).is_none());
    assert!(p.paste_hit_at_content(cont_row, 1).is_none());
    assert!(p.paste_hit_at_content(cont_row, 2).is_some());

    let spacer_row = rows.iter().position(|r| r.spacer).expect("spacer row");
    assert!(p.paste_hit_at_content(spacer_row, 0).is_none());
    assert!(p.paste_hit_at_content(spacer_row, 4).is_none());
}
