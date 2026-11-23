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
