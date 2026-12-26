//! Prompt 底部 Todo 栏选区渲染与坐标映射测试：只高亮正文文本列、连接符永不参与、CJK 宽字符安全。

use ratatui::layout::Rect;
use ratatui::style::Color;

use super::*;

fn selection(anchor: (usize, u16), cursor: (usize, u16)) -> TodoBarSelection {
    let mut selection = TodoBarSelection::begin(
        PromptTodoBinding::Item("todo-1".into()),
        TodoTextPos::new(anchor.0, anchor.1),
    );
    selection.drag(TodoTextPos::new(cursor.0, cursor.1));
    selection
}

#[test]
fn divider_buttons_never_highlight_on_hover() {
    use ratatui::style::Modifier;

    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("h1", "Task", TodoStatus::Todo, TodoPriority::P1);
    let layout = bound_todo_layout(&resolved, area.width);
    let buttons = divider_buttons(divider, true).expect("buttons");
    let jump = buttons.jump.expect("jump");

    for collapsed in [false, true] {
        let buf = render_with(
            panel,
            divider,
            Some(area),
            &resolved,
            &layout,
            0,
            1,
            collapsed,
            None,
        );
        let collapse_label = if collapsed { "[▲]" } else { "[▼]" };
        for (rect, label) in [(jump, "[↗]"), (buttons.collapse, collapse_label)] {
            assert_eq!(line_string(&buf, rect, rect.y), label);
            for x in rect.x..rect.right() {
                let cell = &buf[(x, rect.y)];
                assert_eq!(cell.fg, Color::Cyan);
                assert!(cell.modifier.contains(Modifier::BOLD));
                assert!(
                    !cell.modifier.contains(Modifier::REVERSED),
                    "悬停/静态均不得反显按钮 ({label}, x={x})"
                );
                assert!(
                    !cell.modifier.contains(Modifier::DIM),
                    "按钮使用强调色而非 dim 边框色 ({label}, x={x})"
                );
            }
        }
    }
}

#[test]
fn body_rows_are_never_highlighted() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("b1", "Task body", TodoStatus::InProgress, TodoPriority::P1);
    let layout = bound_todo_layout(&resolved, area.width);
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        None,
    );
    for x in area.x..area.right() {
        assert_eq!(
            buf[(x, area.y)].bg,
            Color::Reset,
            "正文行不得整行高亮 ({x})"
        );
    }
}

#[test]
fn selection_highlights_only_text_cells_and_skips_tree_connectors() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 3);
    let resolved = group_resolved("grp", vec![("a", "Step one\ncont"), ("b", "Done")]);
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 3);

    let picked = selection((0, 0), (1, 3));
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        3,
        false,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 3);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x0 = block_x + layout.rows[0].text_offset();
    let text_x1 = block_x + layout.rows[1].text_offset();
    let text_x2 = block_x + layout.rows[2].text_offset();
    assert_eq!(text_x0, block_x + PROMPT_TODO_BULLET_WIDTH);
    assert_eq!(text_x1, block_x + PROMPT_TODO_BULLET_WIDTH);
    assert_eq!(text_x2, block_x + PROMPT_TODO_BULLET_WIDTH);

    // 续行连接符（`│  `）永远不吃选区底色。
    for x in block_x..text_x1 {
        assert_ne!(
            buf[(x, area.y + 1)].bg,
            Color::Indexed(240),
            "连接符 (x={x}) 不得被选中"
        );
    }
    // 首行正文 8 列全部选中。
    for offset in 0..8u16 {
        assert_eq!(
            buf[(text_x0 + offset, area.y)].bg,
            Color::Indexed(240),
            "正文列 {offset} 应高亮"
        );
    }
    // 续行 `cont` 的 4 列全部选中（0..=3）。
    for offset in 0..4u16 {
        assert_eq!(buf[(text_x1 + offset, area.y + 1)].bg, Color::Indexed(240));
    }
    // 未选中的组员行保持原样。
    for offset in 0..4u16 {
        assert_ne!(buf[(text_x2 + offset, area.y + 2)].bg, Color::Indexed(240));
    }

    // 跨到子项（row 2）选中时，`└─ ` 同样永不吃选区底色，仅正文 `Done` 高亮。
    let all_picked = selection((0, 0), (2, 3));
    let all_buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        3,
        false,
        Some(&all_picked),
    );
    for x in block_x..text_x2 {
        assert_ne!(
            all_buf[(x, area.y + 2)].bg,
            Color::Indexed(240),
            "子项连接符 (x={x}) 不得吃选区底色"
        );
    }
    for offset in 0..4u16 {
        assert_eq!(
            all_buf[(text_x2 + offset, area.y + 2)].bg,
            Color::Indexed(240)
        );
    }
}

#[test]
fn selection_scrolls_with_layout_rows() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 2);
    let resolved = group_resolved("grp", vec![("a", "one"), ("b", "two"), ("c", "three")]);
    let layout = bound_todo_layout(&resolved, area.width);
    let picked = selection((1, 0), (2, 4));
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        1,
        2,
        false,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 2);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[1].text_offset();
    assert_eq!(text_x, block_x + PROMPT_TODO_BULLET_WIDTH);
    // 滚动后首屏显示 rows[1]（被选中）与 rows[2]（被选中），连接符均不吃选区底色。
    for y in [area.y, area.y + 1] {
        for x in block_x..text_x {
            assert_ne!(buf[(x, y)].bg, Color::Indexed(240));
        }
    }
    for offset in 0..3u16 {
        assert_eq!(
            buf[(text_x + offset, area.y)].bg,
            Color::Indexed(240),
            "rows[1] 随滚动保持选中"
        );
    }
    for offset in 0..5u16 {
        assert_eq!(buf[(text_x + offset, area.y + 1)].bg, Color::Indexed(240));
    }
}

#[test]
fn selection_on_cjk_wide_char_keeps_skip_cell_intact() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("cjk", "修复中文", TodoStatus::InProgress, TodoPriority::P1);
    let layout = bound_todo_layout(&resolved, area.width);
    let picked = selection((0, 0), (0, 2));
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + layout.rows[0].text_offset();
    assert_eq!(buf[(block_x, area.y)].symbol(), "•");
    assert_ne!(
        buf[(block_x, area.y)].bg,
        Color::Indexed(240),
        "圆点前缀不得吃选区底色"
    );
    let first = &buf[(text_x, area.y)];
    assert_eq!(first.symbol(), "修");
    assert_eq!(
        first.bg,
        Color::Indexed(240),
        "选中单元格铺选区底色（前景由选区样式接管）"
    );
    let trailing = &buf[(text_x + 1, area.y)];
    assert_eq!(
        trailing.diff_option,
        CellDiffOption::Skip,
        "宽字符续格必须保持 Skip"
    );
    // 第三个字符 `中` 未被选中（选区止于 `复` 之后的列）。
    assert_ne!(buf[(text_x + 4, area.y)].bg, Color::Indexed(240));
}

#[test]
fn text_cell_at_excludes_connector_columns_and_clamps() {
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 3);
    let resolved = group_resolved("grp", vec![("a", "Step one"), ("b", "Done")]);
    let layout = bound_todo_layout(&resolved, area.width);
    let paint = paint_area(divider, area, layout.rows.len(), 3);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x0 = block_x + layout.rows[0].text_offset();
    let text_x1 = block_x + layout.rows[1].text_offset();
    assert_eq!(text_x0, block_x + PROMPT_TODO_BULLET_WIDTH);
    assert_eq!(text_x1, block_x + PROMPT_TODO_BULLET_WIDTH);

    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, text_x0, area.y),
        Some(TodoTextPos::new(0, 0))
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, text_x1 + 2, area.y + 1),
        Some(TodoTextPos::new(1, 2))
    );
    // 左侧留白与子项连接符列（`└─ `）均吸附到正文首列；行尾之后吸附到行尾列。
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, block_x - 1, area.y),
        Some(TodoTextPos::new(0, 0))
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, block_x, area.y + 1),
        Some(TodoTextPos::new(1, 0))
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, block_x + 2, area.y + 1),
        Some(TodoTextPos::new(1, 0))
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, area.right() - 1, area.y + 1),
        Some(TodoTextPos::new(1, 4))
    );
    // 正文区之外为 None（无滚动条时正文区扩到整栏内宽，右侧边框列才是边界）。
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, paint.right(), area.y),
        None
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, text_x0, area.bottom()),
        None
    );

    // 越界拖拽夹到可见正文边界。
    assert_eq!(
        text_cell_at_clamped(divider, area, &layout, 0, 3, 0, 0),
        Some(TodoTextPos::new(0, 0))
    );
    assert_eq!(
        text_cell_at_clamped(divider, area, &layout, 0, 3, u16::MAX, u16::MAX),
        Some(TodoTextPos::new(1, 4)),
        "越界拖拽夹到最后一条可见正文行"
    );
}

#[test]
fn missing_binding_has_no_selectable_text_position() {
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 1);
    let resolved = ResolvedTodoBinding::Missing;
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 1, area.x + 1, area.y),
        None
    );
    assert_eq!(
        text_cell_at_clamped(divider, area, &layout, 0, 1, area.x + 1, area.y),
        None
    );
}

#[test]
fn unit_range_at_enforces_strict_bounds_while_clamped_keeps_drag_alive() {
    use crate::app::selection::SelectionUnit;

    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 2);
    let resolved = group_resolved("grp", vec![("a", "foo bar"), ("b", "中文")]);
    let layout = bound_todo_layout(&resolved, area.width);
    let paint = paint_area(divider, area, layout.rows.len(), 2);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x0 = block_x + layout.rows[0].text_offset();
    let text_x1 = block_x + layout.rows[1].text_offset();

    // 1. Word 严格命中：子项连接符列、左侧留白、右侧留白均返回 None；正文字符列返回词区间。
    for col in [block_x - 1, text_x0 + 7] {
        assert_eq!(
            unit_range_at(
                divider,
                area,
                &layout,
                0,
                2,
                col,
                area.y,
                SelectionUnit::Word
            ),
            None
        );
    }
    for col in [block_x, block_x + 1] {
        assert_eq!(
            unit_range_at(
                divider,
                area,
                &layout,
                0,
                2,
                col,
                area.y + 1,
                SelectionUnit::Word
            ),
            None
        );
    }
    assert_eq!(
        unit_range_at(
            divider,
            area,
            &layout,
            0,
            2,
            text_x0 + 1,
            area.y,
            SelectionUnit::Word
        ),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 2)))
    );
    assert_eq!(
        unit_range_at(
            divider,
            area,
            &layout,
            0,
            2,
            text_x1,
            area.y + 1,
            SelectionUnit::Word
        ),
        Some((TodoTextPos::new(1, 0), TodoTextPos::new(1, 2)))
    );

    // 2. Line 严格命中：拒绝连接符与左侧留白，允许同行右侧留白。
    assert_eq!(
        unit_range_at(
            divider,
            area,
            &layout,
            0,
            2,
            block_x - 1,
            area.y,
            SelectionUnit::Line
        ),
        None
    );
    assert_eq!(
        unit_range_at(
            divider,
            area,
            &layout,
            0,
            2,
            block_x + 1,
            area.y + 1,
            SelectionUnit::Line
        ),
        None
    );
    assert_eq!(
        unit_range_at(
            divider,
            area,
            &layout,
            0,
            2,
            text_x0 + 12,
            area.y,
            SelectionUnit::Line
        ),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 6)))
    );

    // 3. Clamped 版本供拖拽与滚轮使用：越界坐标夹回首/末可见行与首/末词。
    assert_eq!(
        unit_range_at_clamped(divider, area, &layout, 0, 2, 0, 0, SelectionUnit::Word),
        Some((TodoTextPos::new(0, 0), TodoTextPos::new(0, 2)))
    );
    assert_eq!(
        unit_range_at_clamped(
            divider,
            area,
            &layout,
            0,
            2,
            u16::MAX,
            u16::MAX,
            SelectionUnit::Line
        ),
        Some((TodoTextPos::new(1, 0), TodoTextPos::new(1, 2)))
    );

    // 4. Missing 绑定对所有粒度返回 None。
    let missing = bound_todo_layout(&ResolvedTodoBinding::Missing, area.width);
    for unit in [
        SelectionUnit::Character,
        SelectionUnit::Word,
        SelectionUnit::Line,
    ] {
        assert_eq!(
            unit_range_at(divider, area, &missing, 0, 2, text_x0, area.y, unit),
            None
        );
        assert_eq!(
            unit_range_at_clamped(divider, area, &missing, 0, 2, text_x0, area.y, unit),
            None
        );
    }
}

#[test]
fn text_cell_at_returns_none_when_narrow_area_has_no_body_columns() {
    use crate::ui::right_panel::prompt::todo_bar::SelectionUnit;
    let resolved = item_resolved("narrow", "hello", TodoStatus::Todo, TodoPriority::P1);
    for width in [1u16, 2u16] {
        let divider = Rect::new(1, 3, width, 1);
        let area = Rect::new(1, 4, width, 1);
        let layout = bound_todo_layout(&resolved, area.width);
        for col in area.x..area.right() {
            assert_eq!(
                text_cell_at(divider, area, &layout, 0, 1, col, area.y),
                None,
                "width={width} 时正文无可见列，点击圆点前缀不得命中不可见字符"
            );
            assert_eq!(
                text_cell_at_clamped(divider, area, &layout, 0, 1, col, area.y),
                None
            );
            assert_eq!(
                unit_range_at(
                    divider,
                    area,
                    &layout,
                    0,
                    1,
                    col,
                    area.y,
                    SelectionUnit::Character
                ),
                None
            );
        }
    }
}
