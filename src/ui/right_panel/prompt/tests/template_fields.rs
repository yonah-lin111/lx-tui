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
        ("Reference", Color::Indexed(116), Color::Indexed(23)),
        ("Location", Color::Indexed(215), Color::Indexed(88)),
        ("Description", Color::Indexed(111), Color::Indexed(17)),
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
    assert_eq!(buf[(x + 2, y)].fg, Color::Indexed(116));
    assert_eq!(buf[(x + 2, y)].bg, Color::Reset);
    assert_eq!(buf[(x + 3, y)].symbol(), " ");
    assert_eq!(buf[(x + 3, y)].fg, Color::Indexed(116));
    assert_eq!(buf[(x + 3, y)].bg, Color::Reset);

    // 仅 `Reference` 字段名本身铺深色背景。
    let name_start = x + 4;
    let name_len = "Reference".chars().count() as u16;
    for dx in 0..name_len {
        let cell = &buf[(name_start + dx, y)];
        assert_eq!(cell.fg, Color::Indexed(116), "dx={dx}");
        assert_eq!(cell.bg, Color::Indexed(23), "dx={dx}");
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
        (
            "&&&",
            "addTemplate",
            Color::Indexed(120),
            Color::Indexed(22),
        ),
        (
            "&&&",
            "bugTemplate",
            Color::Indexed(210),
            Color::Indexed(52),
        ),
        (
            "&&&",
            "refactorTemplate",
            Color::Indexed(213),
            Color::Indexed(53),
        ),
        (
            "&&&",
            "commonTemplate",
            Color::Indexed(75),
            Color::Indexed(17),
        ),
        (
            "&&&",
            "styleTemplate",
            Color::Indexed(183),
            Color::Indexed(54),
        ),
        (
            "&&&",
            "customTemplate",
            Color::Indexed(159),
            Color::Indexed(23),
        ),
        ("+++", "supplement", Color::Indexed(219), Color::Indexed(89)),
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

#[test]
fn selection_over_template_and_supple_commands_preserves_fg_and_bg_with_reversed() {
    let area = Rect::new(0, 0, 60, 5);
    for (doc, cmd, expected_fg, expected_bg) in [
        (
            "&&& addTemplate --start\n&&& addTemplate --end",
            "addTemplate",
            Color::Indexed(120),
            Color::Indexed(22),
        ),
        (
            "+++ supplement --start\n+++ supplement --end",
            "supplement",
            Color::Indexed(219),
            Color::Indexed(89),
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
            if (cmd_start..cmd_start + cmd_len).contains(&x) {
                assert_eq!(cell.fg, expected_fg, "{cmd} col={x} 保留前景");
                assert_eq!(cell.bg, expected_bg, "{cmd} col={x} 保留背景");
            } else {
                assert_eq!(cell.bg, Color::Reset, "{cmd} col={x} 标记仍保持透明底");
            }
        }
    }
}

#[test]
fn wrapped_template_field_and_command_keep_bar_hang_and_padding_transparent() {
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
    // 左侧色条 `▎`（x=0）、续行悬挂缩进（x=1..=2）以及正文行尾空白均不得铺背景。
    assert_eq!(buf[(0, fy)].bg, Color::Reset);
    assert_eq!(buf[(0, fy + 1)].bg, Color::Reset);
    assert_eq!(buf[(1, fy + 1)].symbol(), " ");
    assert_eq!(buf[(1, fy + 1)].bg, Color::Reset);
    assert_eq!(buf[(2, fy + 1)].symbol(), " ");
    assert_eq!(buf[(2, fy + 1)].bg, Color::Reset);
    for x in 3..area.width {
        assert_eq!(
            buf[(x, fy + 1)].bg,
            Color::Reset,
            "字段续行 col={x} 不得铺背景"
        );
    }

    // 结束行 `&&& refactorTemplate --end`（宽 18，扣除色条 17 列，命令名自身发生软换行）
    // 保持跨行命令名底色且不污染色条、`--end` 和行尾空白。
    let (_, end_y1) = find_text_in_buffer(&buf, area, "&&& refactorTempl");
    let end_y2 = end_y1 + 1;
    let end_row2: String = (0..area.width).map(|x| buf[(x, end_y2)].symbol()).collect();
    assert!(
        end_row2.contains("ate --end"),
        "命令名软换行续行应含 ate --end：{end_row2:?}"
    );
    assert_eq!(buf[(0, end_y1)].bg, Color::Reset, "首行色条透明");
    assert_eq!(buf[(0, end_y2)].bg, Color::Reset, "续行色条透明");
    // 续行 `"ate"`（x=1..=3）保持 refactorTemplate 底色，之后 `" --end"` 及尾空白全部透明。
    for x in 1..4u16 {
        assert_eq!(
            buf[(x, end_y2)].bg,
            Color::Indexed(53),
            "续行命令名残留部分 col={x} 保持深紫底"
        );
    }
    for x in 4..area.width {
        assert_eq!(
            buf[(x, end_y2)].bg,
            Color::Reset,
            "续行 --end 及行尾空白 col={x} 不得铺背景"
        );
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
fn custom_supple_command_renders_supple_style_on_both_lines() {
    let area = Rect::new(0, 0, 60, 6);
    let editor = prompt(
        60,
        6,
        "+++ customSupple --start\n- Goal: ship\n+++ customSupple --end",
    );
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, None);

    let expected = style::supple_command();
    let cmd_start = 5u16;
    let cmd_len = "customSupple".chars().count() as u16;
    for (label, y) in [("start", 1u16), ("end", 3u16)] {
        assert_eq!(buf[(1, y)].bg, Color::Reset, "{label} +++ 标记透明");
        for dx in 0..cmd_len {
            let cell = &buf[(cmd_start + dx, y)];
            assert_eq!(Some(cell.fg), expected.fg, "{label} dx={dx} fg");
            assert_eq!(Some(cell.bg), expected.bg, "{label} dx={dx} bg");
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
