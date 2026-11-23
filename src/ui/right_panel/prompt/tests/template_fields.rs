use super::*;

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
fn template_preset_fields_render_distinct_colors_without_bold() {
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
    // 8 个预设字段各有独立前景色与同色系深底：仅字段名铺底色，`- ` 与 `:` 保持同前景色且透明底，全段不加粗；
    // 冒号后的空格与正文保持透明背景。
    let expected: [(&str, Color, Color); 8] = [
        ("Reference", Color::Indexed(73), Color::Indexed(23)),
        ("Location", Color::Indexed(215), Color::Indexed(94)),
        ("Description", Color::Indexed(111), Color::Indexed(24)),
        ("Reproduction", Color::Indexed(203), Color::Indexed(52)),
        ("Requirements", Color::Indexed(114), Color::Indexed(22)),
        ("Expectations", Color::Indexed(222), Color::Indexed(58)),
        ("Goal", Color::Indexed(175), Color::Indexed(53)),
        ("Notes", Color::Indexed(183), Color::Indexed(54)),
    ];
    for (name, fg, bg) in expected {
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
        // 字段名本身：前景色 + 同色系深底、不加粗。
        for dx in 0..name_len {
            let c = &buf[(x + 2 + dx, y)];
            assert_eq!(c.fg, fg, "{name} 字段名 col+={dx} 前景色（row={y}）");
            assert_eq!(c.bg, bg, "{name} 字段名 col+={dx} 背景色（row={y}）");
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
fn indented_preset_field_leaves_leading_spaces_transparent() {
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
    assert_eq!(buf[(x + 2, y)].fg, Color::Indexed(73));
    assert_eq!(buf[(x + 2, y)].bg, Color::Reset);
    assert_eq!(buf[(x + 3, y)].symbol(), " ");
    assert_eq!(buf[(x + 3, y)].fg, Color::Indexed(73));
    assert_eq!(buf[(x + 3, y)].bg, Color::Reset);

    // 仅 `Reference` 字段名本身铺深色背景。
    let name_start = x + 4;
    let name_len = "Reference".chars().count() as u16;
    for dx in 0..name_len {
        let cell = &buf[(name_start + dx, y)];
        assert_eq!(cell.fg, Color::Indexed(73), "dx={dx}");
        assert_eq!(cell.bg, Color::Indexed(23), "dx={dx}");
    }
    // `:` 同前景色且不铺背景，冒号后的空格与正文保持透明背景。
    let colon_x = name_start + name_len;
    assert_eq!(buf[(colon_x, y)].symbol(), ":");
    assert_eq!(buf[(colon_x, y)].fg, Color::Indexed(73));
    assert_eq!(buf[(colon_x, y)].bg, Color::Reset);
    assert_eq!(buf[(colon_x + 1, y)].bg, Color::Reset);
    assert_eq!(buf[(colon_x + 2, y)].bg, Color::Reset);
}

#[test]
fn full_width_colon_template_field_keeps_bullet_and_colon_transparent() {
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
        assert_eq!(cell.bg, Color::Indexed(54), "dx={dx}");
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
fn selection_over_template_field_preserves_fg_and_bg_with_reversed() {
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
    let name_len = "Requirements".chars().count() as u16;

    // 选区覆盖整段 `- Requirements:`（行坐标即视觉行 y）。
    let sel = selection(&editor, (y, x), (y, x + label_len - 1));
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, Some(&sel));

    // `- ` 与 `:` 叠加 REVERSED 且仍不铺背景色；字段名叠加 REVERSED 且保留 fg/bg。
    for dx in 0..label_len {
        let cell = &buf[(x + dx, y)];
        assert!(
            cell.modifier.contains(Modifier::REVERSED),
            "col+={dx} 应叠加 REVERSED"
        );
        assert_eq!(cell.fg, Color::Indexed(114), "col+={dx} 保留前景");
        let expected_bg = if (2..2 + name_len).contains(&dx) {
            Color::Indexed(22)
        } else {
            Color::Reset
        };
        assert_eq!(cell.bg, expected_bg, "col+={dx} 保留原背景");
    }
    assert!(
        !buf[(x + label_len, y)]
            .modifier
            .contains(Modifier::REVERSED)
    );
    assert_eq!(buf[(x + label_len, y)].bg, Color::Reset);
}

#[test]
fn template_and_supple_commands_render_bg_on_both_start_and_end_lines() {
    let cases: [(&str, &str, Color, Color); 7] = [
        ("&&&", "addTemplate", Color::Green, Color::Indexed(22)),
        ("&&&", "bugTemplate", Color::LightRed, Color::Indexed(52)),
        (
            "&&&",
            "refactorTemplate",
            Color::LightMagenta,
            Color::Indexed(53),
        ),
        (
            "&&&",
            "commonTemplate",
            Color::LightBlue,
            Color::Indexed(24),
        ),
        ("&&&", "styleTemplate", Color::Magenta, Color::Indexed(54)),
        (
            "&&&",
            "customTemplate",
            Color::LightMagenta,
            Color::Indexed(53),
        ),
        ("+++", "supplement", Color::LightMagenta, Color::Indexed(53)),
    ];
    let area = Rect::new(0, 0, 60, 6);
    for (fence, command, fg, bg) in cases {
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
            // 命令名整段铺同色系深底并加粗。
            let cmd_start = 5u16;
            let cmd_len = command.chars().count() as u16;
            for dx in 0..cmd_len {
                let cell = &buf[(cmd_start + dx, y)];
                assert_eq!(cell.fg, fg, "{command} {label} dx={dx} 前景色");
                assert_eq!(cell.bg, bg, "{command} {label} dx={dx} 背景色");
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
