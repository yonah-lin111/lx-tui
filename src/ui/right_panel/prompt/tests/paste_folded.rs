use super::*;
use crate::app::paste::{
    FoldedKind, PasteAnchor, TextPasteAction, encode_pasted_kind, encode_pasted_text, folded_tokens,
};

#[test]
fn renders_collapsed_chip_with_yellow_bold_on_indexed_236_and_expanded_only_tints_pasted_text() {
    let area = Rect::new(0, 0, 40, 6);
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(area.width, area.height);
    let tok = encode_pasted_text("hello **world**\nsecond line\nthird line");
    p.set_text(&format!("prefix {tok}"));

    // 1. Collapsed state: "prefix " has default bg, chip starts at col 7 with `style::pasted_chip()`.
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    assert_eq!(buf[(0, 0)].symbol(), "p");
    assert_eq!(buf[(0, 0)].bg, Color::Reset);
    assert_eq!(buf[(7, 0)].symbol(), "[");
    assert_eq!(buf[(7, 0)].fg, Color::Yellow);
    assert_eq!(buf[(7, 0)].bg, Color::Indexed(236));
    assert!(buf[(7, 0)].modifier.contains(Modifier::BOLD));

    // 2. Expanded state: "prefix " at col 0..7 keeps default bg (no black/gray block on its left!),
    // while "hello **world**" at col 7.. and "second line" on row 1 have `Indexed(236)` bg.
    let id = folded_tokens(p.text())[0].id;
    p.toggle_paste(id, 0);
    let mut buf_exp = Buffer::empty(area);
    render(area, &mut buf_exp, &p, None);

    assert_eq!(buf_exp[(0, 0)].symbol(), "p");
    assert_eq!(
        buf_exp[(0, 0)].bg,
        Color::Reset,
        "Plain prefix text must not have dark pasted background"
    );
    assert_eq!(buf_exp[(6, 0)].symbol(), " ");
    assert_eq!(buf_exp[(6, 0)].bg, Color::Reset);
    assert_eq!(buf_exp[(7, 0)].symbol(), "h");
    assert_eq!(buf_exp[(7, 0)].bg, Color::Indexed(236));
    assert_ne!(
        buf_exp[(15, 0)].fg,
        Color::Yellow,
        "Expanded preview must not apply markdown strong styling"
    );

    // Row 1 starts "second line" at column 0 with `Indexed(236)` bg.
    assert_eq!(buf_exp[(0, 1)].symbol(), "s");
    assert_eq!(buf_exp[(0, 1)].bg, Color::Indexed(236));
}

#[test]
fn renders_text_paste_panel_and_hits_items() {
    let area = Rect::new(0, 0, 50, 10);
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(area.width, area.height);
    assert!(p.begin_text_paste(
        "1\n2\n3".into(),
        "1\n2\n3".into(),
        PasteAnchor::at_cursor(0),
    ));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);

    let layout = paste_layout(&p, area).expect("text paste layout");
    let item0_y = layout.content.y;
    let item1_y = layout.content.y + 1;
    assert_eq!(
        paste_item_at(&p, area, layout.content.x + 2, item0_y),
        Some(0)
    );
    assert_eq!(
        paste_item_at(&p, area, layout.content.x + 2, item1_y),
        Some(1)
    );
    assert!(p.text_paste_confirm(TextPasteAction::text()));
}

#[test]
fn renders_text_code_and_log_chips_with_distinct_colors_and_labels() {
    let area = Rect::new(0, 0, 50, 6);
    let mut p = Prompt::new(PaneId::from_raw_for_test(1));
    p.resize(area.width, area.height);
    let t1 = encode_pasted_kind(FoldedKind::Text, "one");
    let t2 = encode_pasted_kind(FoldedKind::Code, "fn a()\nfn b()");
    let t3 = encode_pasted_kind(FoldedKind::Log, "L1\nL2\nL3");
    p.set_text(&format!("{t1}\n{t2}\n{t3}"));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);

    // Row 0: `[Pasted text 1 line]` -> Yellow on Indexed(236)
    assert_eq!(buf[(0, 0)].symbol(), "[");
    assert_eq!(buf[(8, 0)].symbol(), "t");
    assert_eq!(buf[(0, 0)].fg, Color::Yellow);
    assert_eq!(buf[(0, 0)].bg, Color::Indexed(236));

    // Row 1: `[Pasted code 2 lines]` -> Cyan on Indexed(23)
    assert_eq!(buf[(0, 1)].symbol(), "[");
    assert_eq!(buf[(8, 1)].symbol(), "c");
    assert_eq!(buf[(0, 1)].fg, Color::Cyan);
    assert_eq!(buf[(0, 1)].bg, Color::Indexed(23));

    // Row 2: `[Pasted log 3 lines]` -> LightGreen on Indexed(22)
    assert_eq!(buf[(0, 2)].symbol(), "[");
    assert_eq!(buf[(8, 2)].symbol(), "l");
    assert_eq!(buf[(0, 2)].fg, Color::LightGreen);
    assert_eq!(buf[(0, 2)].bg, Color::Indexed(22));
}

#[test]
fn expanded_folded_chip_aligns_continuation_lines_to_first_line_indent() {
    // 1. 列表项内展开：首行 `"  - "` 占 4 列，后续行对齐到列 4，左侧 0..4 为默认底色空白。
    let area = Rect::new(0, 0, 24, 6);
    let tok = encode_pasted_kind(FoldedKind::Log, "line1\nline2\nline3");
    let mut p = prompt(24, 6, &format!("  - {tok}"));
    let hit = p.paste_hit_at(0, 5).expect("collapsed chip hit");
    assert!(p.toggle_paste(hit.id, hit.occurrence));

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    // Row 0: "  - line1"
    assert_eq!(buf[(2, 0)].symbol(), "-");
    assert_eq!(buf[(4, 0)].symbol(), "l");
    assert_eq!(buf[(4, 0)].bg, Color::Indexed(22));
    // Row 1: col 0..4 空白默认底色，col 4 起绘制 "line2" 且带展开芯片底色
    for col in 0..4 {
        assert_eq!(buf[(col, 1)].symbol(), " ");
        assert_eq!(buf[(col, 1)].bg, Color::Reset);
    }
    assert_eq!(buf[(4, 1)].symbol(), "l");
    assert_eq!(buf[(4, 1)].bg, Color::Indexed(22));
    // Row 2: col 4 起绘制 "line3"
    assert_eq!(buf[(4, 2)].symbol(), "l");
    assert_eq!(buf[(4, 2)].bg, Color::Indexed(22));

    // 点击缩进留白（col 1）不命中芯片，点击正文（col 4）命中芯片。
    assert!(p.paste_hit_at(1, 1).is_none());
    assert!(p.paste_hit_at(1, 4).is_some());

    // 2. 纯空格缩进行内展开：`"    "` 占 4 列，后续行同样对齐到列 4。
    let mut p2 = prompt(24, 6, &format!("    {tok}"));
    let hit2 = p2.paste_hit_at(0, 5).expect("space-indented chip hit");
    assert!(p2.toggle_paste(hit2.id, hit2.occurrence));
    let rows2 = p2.visual_rows();
    assert_eq!(rows2[0].hang, 0);
    assert_eq!(rows2[1].hang, 4);
    assert_eq!(rows2[2].hang, 4);
}

#[test]
fn expanded_two_chips_on_same_indented_list_line_keep_continuation_indent() {
    let area = Rect::new(0, 0, 30, 8);
    let c1 = encode_pasted_kind(FoldedKind::Code, "a1\na2");
    let c2 = encode_pasted_kind(FoldedKind::Log, "b1\nb2");
    let mut p = prompt(area.width, area.height, &format!("  - {c1} {c2}"));
    let toks = folded_tokens(p.text());
    assert_eq!(toks.len(), 2);
    assert!(p.toggle_paste(toks[0].id, 0));
    assert!(p.toggle_paste(toks[1].id, 0));

    let rows = p.visual_rows();
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert_eq!(rows[0].hang, 0);
    assert_eq!(rows[1].hang, 4);
    assert_eq!(rows[2].hang, 4);

    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &p, None);
    for col in 0..4 {
        assert_eq!(buf[(col, 2)].symbol(), " ");
        assert_eq!(buf[(col, 2)].bg, Color::Reset);
    }
    assert_eq!(buf[(4, 2)].symbol(), "b");
    assert_eq!(buf[(4, 2)].bg, Color::Indexed(22));

    // 正文以 `\n` 开头的展开芯片同样保持首行列表缩进。
    let leading_nl = "<pasted-text lines=\"2\">\nsecond</pasted-text>";
    let mut p_nl = prompt(area.width, area.height, &format!("  - {leading_nl}"));
    let nl_tok = folded_tokens(p_nl.text()).remove(0);
    assert!(p_nl.toggle_paste(nl_tok.id, 0));
    let nl_rows = p_nl.visual_rows();
    assert_eq!(nl_rows.len(), 2, "{nl_rows:?}");
    assert_eq!(nl_rows[0].hang, 0);
    assert_eq!(nl_rows[1].hang, 4);
}
