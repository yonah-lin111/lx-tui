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

    // `- Reference:` 整段（12 列）上色与深色背景。
    let label_start = x + 2;
    let label_len = "- Reference:".chars().count() as u16;
    for dx in 0..label_len {
        let cell = &buf[(label_start + dx, y)];
        assert_eq!(cell.fg, Color::Indexed(73), "dx={dx}");
        assert_eq!(cell.bg, Color::Indexed(23), "dx={dx}");
    }
    // 冒号后的空格与正文保持透明背景。
    assert_eq!(buf[(label_start + label_len, y)].bg, Color::Reset);
    assert_eq!(buf[(label_start + label_len + 1, y)].bg, Color::Reset);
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

    // 选区覆盖整段 `- Requirements:`（行坐标即视觉行 y）。
    let sel = selection(&editor, (y, x), (y, x + label_len - 1));
    let mut buf = Buffer::empty(area);
    render(area, &mut buf, &editor, Some(&sel));

    for dx in 0..label_len {
        let cell = &buf[(x + dx, y)];
        assert!(
            cell.modifier.contains(Modifier::REVERSED),
            "col+={dx} 应叠加 REVERSED"
        );
        assert_eq!(cell.fg, Color::Indexed(114), "col+={dx} 保留前景");
        assert_eq!(cell.bg, Color::Indexed(22), "col+={dx} 保留背景");
    }
    assert!(
        !buf[(x + label_len, y)]
            .modifier
            .contains(Modifier::REVERSED)
    );
    assert_eq!(buf[(x + label_len, y)].bg, Color::Reset);
}
