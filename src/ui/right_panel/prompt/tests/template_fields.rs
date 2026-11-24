use super::*;
use crate::app::paste::{FoldedKind, encode_pasted_kind};

fn find_text_in_buffer(buf: &Buffer, area: Rect, needle: &str) -> (u16, u16) {
    for y in 0..area.height {
        let row: String = (0..area.width).map(|x| buf[(x, y)].symbol()).collect();
        if let Some(byte) = row.find(needle) {
            return (row[..byte].chars().count() as u16, y);
        }
    }
    panic!("未找到 {needle:?}");
}

#[test]
fn template_preset_fields_render_distinct_colors_without_bold_or_bg() {
    let area = Rect::new(0, 0, 32, 16);
    let editor = prompt(
        32,
        16,
        concat!(
            "&&& addTemplate --start\n",
            "- Reference: a\n",
            "- Location: b\n",
            "- Description: c\n",
            "- Reproduction: d\n",
            "- Requirements: e\n",
            "- Expectations: f\n",
            "- Goal: g\n",
            "- Notes: h\n",
            "  - child\n",
            "&&& addTemplate --end",
        ),
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);
    // 8 个预设字段各有独立前景色且整段（`- `、字段名、`:`）均不铺背景、不加粗；
    // 冒号后的空格与正文保持透明背景。
    let expected: [(&str, Color); 8] = [
        ("Reference", Color::Indexed(116)),
        ("Location", Color::Indexed(215)),
        ("Description", Color::Indexed(111)),
        ("Reproduction", Color::Indexed(203)),
        ("Requirements", Color::Indexed(114)),
        ("Expectations", Color::Indexed(222)),
        ("Goal", Color::Indexed(175)),
        ("Notes", Color::Indexed(183)),
    ];
    for (name, fg) in expected {
        let label = format!("- {name}:");
        let (x, y) = find_text_in_buffer(&buf, area, &label);
        let name_len = name.chars().count() as u16;
        let colon_x = x + 2 + name_len;
        assert_eq!(buf[(x, y)].symbol(), "-", "{name} 行首为项目符号");
        assert_eq!(buf[(colon_x, y)].symbol(), ":", "{name} 冒号位置");
        // `- `：同前景色、不铺背景、不加粗。
        for dx in 0..2u16 {
            let c = &buf[(x + dx, y)];
            assert_eq!(c.fg, fg, "{name} 前缀 col+={dx} 前景色（row={y}）");
            assert_eq!(c.bg, Color::Reset, "{name} `- ` 不得铺背景色（row={y}）");
            assert!(!c.modifier.contains(Modifier::BOLD), "{name} 前缀不得加粗");
        }
        // 字段名本身：独立前景色、不铺背景、不加粗。
        for dx in 0..name_len {
            let c = &buf[(x + 2 + dx, y)];
            assert_eq!(c.fg, fg, "{name} 字段名 col+={dx} 前景色（row={y}）");
            assert_eq!(
                c.bg,
                Color::Reset,
                "{name} 字段名 col+={dx} 不得铺背景色（row={y}）"
            );
            assert!(
                !c.modifier.contains(Modifier::BOLD),
                "{name} 字段名 col+={dx} 不得加粗"
            );
        }
        // `:`：同前景色、不铺背景、不加粗。
        let colon = &buf[(colon_x, y)];
        assert_eq!(colon.fg, fg, "{name} 冒号前景色（row={y}）");
        assert_eq!(colon.bg, Color::Reset, "{name} `:` 不得铺背景色（row={y}）");
        assert!(
            !colon.modifier.contains(Modifier::BOLD),
            "{name} 冒号不得加粗"
        );
        assert_eq!(
            buf[(colon_x + 1, y)].bg,
            Color::Reset,
            "{name} 冒号后空格保持透明底"
        );
        assert_eq!(
            buf[(colon_x + 2, y)].bg,
            Color::Reset,
            "{name} 正文保持透明底"
        );
    }
    // 普通子项 `  - ` 不是预设字段，仍走黄色的 ListBullet 且无背景。
    let (child_x, child_y) = find_text_in_buffer(&buf, area, "  - child");
    assert_eq!(buf[(child_x + 2, child_y)].symbol(), "-");
    assert_eq!(
        buf[(child_x + 2, child_y)].fg,
        Color::Yellow,
        "普通子项项目符号仍为 ListBullet 黄"
    );
    assert_eq!(
        buf[(child_x + 2, child_y)].bg,
        Color::Reset,
        "普通子项项目符号不铺背景"
    );
    assert!(
        buf[(child_x + 2, child_y)]
            .modifier
            .contains(Modifier::BOLD),
        "普通子项项目符号仍加粗"
    );
}

#[test]
fn indented_preset_field_leaves_leading_spaces_and_name_transparent() {
    let area = Rect::new(0, 0, 32, 8);
    let editor = prompt(
        32,
        8,
        concat!(
            "&&& addTemplate --start\n",
            "  - Reference: a\n",
            "&&& addTemplate --end",
        ),
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let (x, y) = find_text_in_buffer(&buf, area, "  - Reference: a");
    // 前导两个缩进空格不得铺背景色。
    assert_eq!(buf[(x, y)].symbol(), " ");
    assert_eq!(buf[(x, y)].bg, Color::Reset);
    assert_eq!(buf[(x + 1, y)].symbol(), " ");
    assert_eq!(buf[(x + 1, y)].bg, Color::Reset);

    // `- ` 同前景色且不铺背景。
    assert_eq!(buf[(x + 2, y)].symbol(), "-");
    assert_eq!(buf[(x + 2, y)].fg, Color::Indexed(116));
    assert_eq!(buf[(x + 2, y)].bg, Color::Reset);
    assert_eq!(buf[(x + 3, y)].symbol(), " ");
    assert_eq!(buf[(x + 3, y)].fg, Color::Indexed(116));
    assert_eq!(buf[(x + 3, y)].bg, Color::Reset);

    // `Reference` 字段名保留独立前景色且不铺背景。
    let name_start = x + 4;
    let name_len = "Reference".chars().count() as u16;
    for dx in 0..name_len {
        let cell = &buf[(name_start + dx, y)];
        assert_eq!(cell.fg, Color::Indexed(116), "dx={dx}");
        assert_eq!(cell.bg, Color::Reset, "dx={dx}");
    }
    // `:` 同前景色且不铺背景，冒号后的空格与正文保持透明背景。
    let colon_x = name_start + name_len;
    assert_eq!(buf[(colon_x, y)].symbol(), ":");
    assert_eq!(buf[(colon_x, y)].fg, Color::Indexed(116));
    assert_eq!(buf[(colon_x, y)].bg, Color::Reset);
    assert_eq!(buf[(colon_x + 1, y)].bg, Color::Reset);
    assert_eq!(buf[(colon_x + 2, y)].bg, Color::Reset);
}

#[test]
fn full_width_colon_template_field_keeps_entire_label_transparent() {
    let area = Rect::new(0, 0, 32, 8);
    let editor = prompt(
        32,
        8,
        concat!(
            "&&& addTemplate --start\n",
            "- Notes：说明\n",
            "&&& addTemplate --end",
        ),
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let (x, y) = find_text_in_buffer(&buf, area, "- Notes");
    assert_eq!(buf[(x, y)].fg, Color::Indexed(183));
    assert_eq!(buf[(x, y)].bg, Color::Reset);
    assert_eq!(buf[(x + 1, y)].bg, Color::Reset);
    for dx in 0.."Notes".len() as u16 {
        let cell = &buf[(x + 2 + dx, y)];
        assert_eq!(cell.fg, Color::Indexed(183), "dx={dx}");
        assert_eq!(cell.bg, Color::Reset, "dx={dx}");
    }
    let colon_x = x + 2 + "Notes".len() as u16;
    assert_eq!(buf[(colon_x, y)].symbol(), "：");
    assert_eq!(buf[(colon_x, y)].fg, Color::Indexed(183));
    assert_eq!(buf[(colon_x, y)].bg, Color::Reset);
}

#[test]
fn non_preset_field_and_nested_item_keep_list_bullet_without_bg() {
    let area = Rect::new(0, 0, 32, 8);
    let editor = prompt(
        32,
        8,
        concat!(
            "&&& addTemplate --start\n",
            "- Custom: foo\n",
            "  - child\n",
            "&&& addTemplate --end",
        ),
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let (cx, cy) = find_text_in_buffer(&buf, area, "- Custom: foo");
    assert_eq!(buf[(cx, cy)].symbol(), "-");
    assert_eq!(buf[(cx, cy)].fg, Color::Yellow);
    assert!(buf[(cx, cy)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(cx, cy)].bg, Color::Reset);
    assert_eq!(buf[(cx + 2, cy)].fg, Color::Reset);
    assert_eq!(buf[(cx + 2, cy)].bg, Color::Reset);

    let (ix, iy) = find_text_in_buffer(&buf, area, "  - child");
    assert_eq!(buf[(ix, iy)].bg, Color::Reset);
    assert_eq!(buf[(ix + 2, iy)].symbol(), "-");
    assert_eq!(buf[(ix + 2, iy)].fg, Color::Yellow);
    assert!(buf[(ix + 2, iy)].modifier.contains(Modifier::BOLD));
    assert_eq!(buf[(ix + 2, iy)].bg, Color::Reset);
}

#[test]
fn selection_over_template_field_preserves_fg_with_transparent_bg_and_reversed() {
    let area = Rect::new(0, 0, 32, 8);
    let editor = prompt(
        32,
        8,
        concat!(
            "&&& addTemplate --start\n",
            "- Requirements: keep colors\n",
            "&&& addTemplate --end",
        ),
    );
    let mut probe = Buffer::empty(area);
    render(area, &mut probe, &editor, None);
    let (x, y) = find_text_in_buffer(&probe, area, "- Requirements:");
    let label_len = "- Requirements:".chars().count() as u16;

    // 选区覆盖整段 `- Requirements:`（行坐标即视觉行 y）。
    let sel = selection(&editor, (y, x), (y, x + label_len - 1));
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, Some(&sel));

    // 整段 `- Requirements:` 叠加 REVERSED，保留前景色且背景保持透明。
    for dx in 0..label_len {
        let cell = &buf[(x + dx, y)];
        assert!(
            cell.modifier.contains(Modifier::REVERSED),
            "col+={dx} 应叠加 REVERSED"
        );
        assert_eq!(cell.fg, Color::Indexed(114), "col+={dx} 保留前景");
        assert_eq!(cell.bg, Color::Reset, "col+={dx} 保持透明背景");
    }
    assert!(
        !buf[(x + label_len, y)]
            .modifier
            .contains(Modifier::REVERSED)
    );
    assert_eq!(buf[(x + label_len, y)].bg, Color::Reset);
}

#[test]
fn template_and_supple_commands_render_without_bg_on_both_start_and_end_lines() {
    let cases: [(&str, &str, Color); 7] = [
        ("&&&", "addTemplate", Color::Indexed(120)),
        ("&&&", "bugTemplate", Color::Indexed(210)),
        ("&&&", "refactorTemplate", Color::Indexed(213)),
        ("&&&", "commonTemplate", Color::Indexed(75)),
        ("&&&", "styleTemplate", Color::Indexed(183)),
        ("&&&", "customTemplate", Color::Indexed(159)),
        ("+++", "supplement", Color::Indexed(219)),
    ];
    let area = Rect::new(0, 0, 60, 6);
    for (fence, command, fg) in cases {
        let doc = format!("{fence} {command} --start\nbody\n{fence} {command} --end");
        let editor = prompt(60, 6, &doc);
        let mut buf = Buffer::empty(area);
        render(area, &mut buf, &editor, None);

        // y = 0 顶边，y = 1 起始行，y = 2 正文，y = 3 结束行。
        for (label, y) in [("start", 1u16), ("end", 3u16)] {
            // `&&&` / `+++` 结构标记不铺背景。
            for x in 1..=4u16 {
                assert_eq!(
                    buf[(x, y)].bg,
                    Color::Reset,
                    "{fence} {command} {label} col={x} 标记不铺底"
                );
            }
            // 命令名保留 256 色前景并加粗，不铺背景色。
            let cmd_start = 5u16;
            let cmd_len = command.chars().count() as u16;
            for dx in 0..cmd_len {
                let cell = &buf[(cmd_start + dx, y)];
                assert_eq!(cell.fg, fg, "{command} {label} dx={dx} 前景色");
                assert_eq!(cell.bg, Color::Reset, "{command} {label} dx={dx} 不铺背景");
                assert!(
                    cell.modifier.contains(Modifier::BOLD),
                    "{command} {label} dx={dx} 加粗"
                );
            }
            // 命令名后空格与 `--start`/`--end` 保持透明底。
            assert_eq!(
                buf[(cmd_start + cmd_len, y)].bg,
                Color::Reset,
                "{command} {label} 后随空格不铺底"
            );
            assert_eq!(
                buf[(cmd_start + cmd_len + 1, y)].bg,
                Color::Reset,
                "{command} {label} --start/--end 不铺底"
            );
        }
    }
}

#[test]
fn selection_over_template_and_supple_commands_preserves_fg_with_transparent_bg_and_reversed() {
    let area = Rect::new(0, 0, 60, 5);
    for (doc, cmd, expected_fg) in [
        (
            "&&& addTemplate --start\n&&& addTemplate --end",
            "addTemplate",
            Color::Indexed(120),
        ),
        (
            "+++ supplement --start\n+++ supplement --end",
            "supplement",
            Color::Indexed(219),
        ),
    ] {
        let editor = prompt(60, 5, doc);
        let cmd_start = 5u16;
        let cmd_len = cmd.chars().count() as u16;
        let line_end = cmd_start + cmd_len + " --start".len() as u16 - 1;
        // 选区覆盖起始文本行（视觉行 y = 1）的 `&&&/+++ <cmd> --start`。
        let sel = selection(&editor, (1, 1), (1, line_end));
        let mut buf = Buffer::empty(area);
        render(area, &mut buf, &editor, Some(&sel));

        for x in 1..=line_end {
            let cell = &buf[(x, 1)];
            assert!(
                cell.modifier.contains(Modifier::REVERSED),
                "{cmd} col={x} 应叠加 REVERSED"
            );
            assert_eq!(cell.bg, Color::Reset, "{cmd} col={x} 保持透明背景");
            if (cmd_start..cmd_start + cmd_len).contains(&x) {
                assert_eq!(cell.fg, expected_fg, "{cmd} col={x} 保留前景");
            }
        }
    }
}

#[test]
fn wrapped_template_field_and_command_keep_entire_block_transparent() {
    let area = Rect::new(0, 0, 18, 12);
    let editor = prompt(
        18,
        12,
        concat!(
            "&&& refactorTemplate --start\n",
            "- Requirements: alpha beta\n",
            "&&& refactorTemplate --end",
        ),
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    // `- Requirements:` 所在行及其软换行续行（hang = 2）。
    let (fx, fy) = find_text_in_buffer(&buf, area, "- Requirements:");
    assert_eq!(fx, 1, "紧跟左侧色条之后");
    let next_row: String = (0..area.width).map(|x| buf[(x, fy + 1)].symbol()).collect();
    assert!(
        next_row.contains("alpha"),
        "字段正文应软换行到下一行：{next_row:?}"
    );
    // 左侧色条 `▎`（x=0）、字段名、续行悬挂缩进（x=1..=2）以及正文行尾空白均不得铺背景。
    assert_eq!(buf[(0, fy)].bg, Color::Reset);
    assert_eq!(buf[(0, fy + 1)].bg, Color::Reset);
    assert_eq!(buf[(1, fy + 1)].symbol(), " ");
    assert_eq!(buf[(1, fy + 1)].bg, Color::Reset);
    assert_eq!(buf[(2, fy + 1)].symbol(), " ");
    assert_eq!(buf[(2, fy + 1)].bg, Color::Reset);
    for x in 0..area.width {
        assert_eq!(buf[(x, fy)].bg, Color::Reset, "字段行 col={x} 不得铺背景");
        assert_eq!(
            buf[(x, fy + 1)].bg,
            Color::Reset,
            "字段续行 col={x} 不得铺背景"
        );
    }

    // 结束行 `&&& refactorTemplate --end`（宽 18，扣除色条 17 列，命令名自身发生软换行）
    // 保留跨行命令名前景与加粗，但全行透明不铺底色。
    let (_, end_y1) = find_text_in_buffer(&buf, area, "&&& refactorTempl");
    let end_y2 = end_y1 + 1;
    let end_row2: String = (0..area.width).map(|x| buf[(x, end_y2)].symbol()).collect();
    assert!(
        end_row2.contains("ate --end"),
        "命令名软换行续行应含 ate --end：{end_row2:?}"
    );
    // 续行 `"ate"`（x=1..=3）保留 refactorTemplate 前景与加粗，但不铺背景色。
    for x in 1..4u16 {
        let cell = &buf[(x, end_y2)];
        assert_eq!(
            cell.fg,
            Color::Indexed(213),
            "续行命令名 col={x} 保持亮粉前景"
        );
        assert!(
            cell.modifier.contains(Modifier::BOLD),
            "续行命令名 col={x} 保持加粗"
        );
        assert_eq!(cell.bg, Color::Reset, "续行命令名 col={x} 不铺背景");
    }
    for x in 0..area.width {
        assert_eq!(buf[(x, end_y1)].bg, Color::Reset, "首行 col={x} 不铺背景");
        assert_eq!(buf[(x, end_y2)].bg, Color::Reset, "续行 col={x} 不铺背景");
    }
}

#[test]
fn narrow_start_line_ellipsize_keeps_ellipsis_and_buttons_transparent() {
    let area = Rect::new(0, 0, 32, 6);
    let editor = prompt(
        32,
        6,
        "&&& refactorTemplate --start\nbody\n&&& refactorTemplate --end",
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let y = 1u16;
    let (ellipsis_x, ellipsis_y) = find_text_in_buffer(&buf, area, "…");
    assert_eq!(ellipsis_y, y);
    let ellipsis_cell = &buf[(ellipsis_x, y)];
    assert_eq!(ellipsis_cell.symbol(), "…");
    assert_eq!(ellipsis_cell.bg, Color::Reset, "截断省略号不得铺背景");

    for hit in template_buttons(&editor, area) {
        assert_eq!(hit.rect.y, y);
        for x in hit.rect.x..hit.rect.right() {
            assert_eq!(
                buf[(x, y)].bg,
                Color::Reset,
                "动作按钮 {:?} col={x} 不得铺背景",
                hit.button
            );
        }
    }
}

#[test]
fn custom_supple_command_renders_supple_style_without_bg_on_both_lines() {
    let area = Rect::new(0, 0, 60, 6);
    let editor = prompt(
        60,
        6,
        "+++ customSupple --start\n- Goal: ship\n+++ customSupple --end",
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let expected = style::supple_command();
    assert_eq!(expected.bg, None, "supple_command 不应配置背景色");
    let cmd_start = 5u16;
    let cmd_len = "customSupple".chars().count() as u16;
    for (label, y) in [("start", 1u16), ("end", 3u16)] {
        assert_eq!(buf[(1, y)].bg, Color::Reset, "{label} +++ 标记透明");
        for dx in 0..cmd_len {
            let cell = &buf[(cmd_start + dx, y)];
            assert_eq!(Some(cell.fg), expected.fg, "{label} dx={dx} fg");
            assert_eq!(cell.bg, Color::Reset, "{label} dx={dx} bg 透明");
            assert!(
                cell.modifier.contains(Modifier::BOLD),
                "{label} dx={dx} BOLD"
            );
        }
        assert_eq!(
            buf[(cmd_start + cmd_len, y)].bg,
            Color::Reset,
            "{label} 空格透明"
        );
        assert_eq!(
            buf[(cmd_start + cmd_len + 1, y)].bg,
            Color::Reset,
            "{label} --start/--end 透明"
        );
    }
}

#[test]
fn template_block_removes_syntax_bg_while_keeping_pasted_chip_bg() {
    let chip = encode_pasted_kind(FoldedKind::Code, "fn main() {}\nfn helper() {}");
    let doc = format!(
        concat!(
            "&&& addTemplate --start\n",
            "- Location: src/ui/style.rs\n",
            "- Notes: {chip}\n",
            "&&& addTemplate --end\n",
            "+++ supplement --start\n",
            "- Goal: transparent template syntax\n",
            "+++ supplement --end",
        ),
        chip = chip,
    );
    let area = Rect::new(0, 0, 60, 14);
    let editor = prompt(60, 14, &doc);
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    // 模板块命令、补充块命令与预设字段均保持各自前景色且透明底。
    let (add_x, add_y) = find_text_in_buffer(&buf, area, "addTemplate");
    for dx in 0.."addTemplate".len() as u16 {
        assert_eq!(buf[(add_x + dx, add_y)].fg, Color::Indexed(120));
        assert_eq!(buf[(add_x + dx, add_y)].bg, Color::Reset);
    }
    let (loc_x, loc_y) = find_text_in_buffer(&buf, area, "- Location:");
    for dx in 0.."- Location:".len() as u16 {
        assert_eq!(buf[(loc_x + dx, loc_y)].fg, Color::Indexed(215));
        assert_eq!(buf[(loc_x + dx, loc_y)].bg, Color::Reset);
    }
    let (sup_x, sup_y) = find_text_in_buffer(&buf, area, "supplement");
    for dx in 0.."supplement".len() as u16 {
        assert_eq!(buf[(sup_x + dx, sup_y)].fg, Color::Indexed(219));
        assert_eq!(buf[(sup_x + dx, sup_y)].bg, Color::Reset);
    }
    let (goal_x, goal_y) = find_text_in_buffer(&buf, area, "- Goal:");
    for dx in 0.."- Goal:".len() as u16 {
        assert_eq!(buf[(goal_x + dx, goal_y)].fg, Color::Indexed(175));
        assert_eq!(buf[(goal_x + dx, goal_y)].bg, Color::Reset);
    }

    // 同块内的 `- Notes:` 自身无背景，但紧随其后的折叠代码粘贴芯片仍保留深青蓝底。
    let (notes_x, notes_y) = find_text_in_buffer(&buf, area, "- Notes:");
    for dx in 0.."- Notes:".len() as u16 {
        assert_eq!(buf[(notes_x + dx, notes_y)].fg, Color::Indexed(183));
        assert_eq!(buf[(notes_x + dx, notes_y)].bg, Color::Reset);
    }
    let (chip_x, chip_y) = find_text_in_buffer(&buf, area, "[Pasted code 2 lines]");
    assert_eq!(chip_y, notes_y);
    assert_eq!(buf[(chip_x, chip_y)].fg, Color::Cyan);
    assert_eq!(buf[(chip_x, chip_y)].bg, Color::Indexed(23));
}
