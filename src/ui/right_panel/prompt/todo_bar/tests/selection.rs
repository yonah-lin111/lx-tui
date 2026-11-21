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
fn hovered_jump_button_highlights_like_collapse_button() {
    use ratatui::style::Modifier;

    use crate::app::state::PromptTodoHover;

    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("h1", "Task", TodoStatus::Todo, TodoPriority::P1);
    let layout = bound_todo_layout(&resolved, area.width);
    let buttons = divider_buttons(divider, true).expect("buttons");
    let jump = buttons.jump.expect("jump");
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        Some(PromptTodoHover::Jump),
        None,
    );

    for x in jump.x..jump.right() {
        let cell = &buf[(x, jump.y)];
        assert_eq!(cell.fg, Color::Cyan);
        assert!(
            cell.modifier.contains(Modifier::REVERSED),
            "跳转钮悬停必须高亮 ({x})"
        );
    }
    for x in buttons.collapse.x..buttons.collapse.right() {
        assert!(
            !buf[(x, buttons.collapse.y)]
                .modifier
                .contains(Modifier::REVERSED),
            "未悬停的折叠钮保持静态样式"
        );
    }

    // 悬停折叠钮时只高亮折叠钮。
    let collapse_buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        1,
        false,
        Some(PromptTodoHover::Collapse),
        None,
    );
    for x in buttons.collapse.x..buttons.collapse.right() {
        assert!(
            collapse_buf[(x, buttons.collapse.y)]
                .modifier
                .contains(Modifier::REVERSED)
        );
    }
    for x in jump.x..jump.right() {
        assert!(
            !collapse_buf[(x, jump.y)]
                .modifier
                .contains(Modifier::REVERSED)
        );
    }
}

#[test]
fn body_rows_are_never_hover_highlighted() {
    use crate::app::state::PromptTodoHover;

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
        Some(PromptTodoHover::Jump),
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
        None,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 3);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH;

    // 连接符（`┌─ ` + 续行 `│  `）永远不吃选区底色。
    for y in [area.y, area.y + 1] {
        for x in block_x..text_x {
            assert_ne!(
                buf[(x, y)].bg,
                Color::Indexed(240),
                "连接符 (x={x}, y={y}) 不得被选中"
            );
        }
    }
    // 首行正文 8 列全部选中。
    for offset in 0..8u16 {
        assert_eq!(
            buf[(text_x + offset, area.y)].bg,
            Color::Indexed(240),
            "正文列 {offset} 应高亮"
        );
    }
    // 续行 `cont` 的 4 列全部选中（0..=3），第五列（不存在）不受影响。
    for offset in 0..4u16 {
        assert_eq!(buf[(text_x + offset, area.y + 1)].bg, Color::Indexed(240));
    }
    // 未选中的组员行保持原样。
    for offset in 0..4u16 {
        assert_ne!(buf[(text_x + offset, area.y + 2)].bg, Color::Indexed(240));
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
        None,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 2);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH;
    // 滚动后首屏显示 rows[1]（被选中）与 rows[2]（被选中）。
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
        None,
        Some(&picked),
    );

    let paint = paint_area(divider, area, layout.rows.len(), 1);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let first = &buf[(block_x, area.y)];
    assert_eq!(first.symbol(), "修");
    assert_eq!(
        first.bg,
        Color::Indexed(240),
        "选中单元格铺选区底色（前景由选区样式接管）"
    );
    let trailing = &buf[(block_x + 1, area.y)];
    assert_eq!(
        trailing.diff_option,
        CellDiffOption::Skip,
        "宽字符续格必须保持 Skip"
    );
    // 第三个字符 `中` 未被选中（选区止于 `复` 之后的列）。
    assert_ne!(buf[(block_x + 4, area.y)].bg, Color::Indexed(240));
}

#[test]
fn text_cell_at_excludes_connector_columns_and_clamps() {
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 3);
    let resolved = group_resolved("grp", vec![("a", "Step one"), ("b", "Done")]);
    let layout = bound_todo_layout(&resolved, area.width);
    let paint = paint_area(divider, area, layout.rows.len(), 3);
    let block_x = todo_block_start_x(paint, &layout.rows);
    let text_x = block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH;

    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, text_x, area.y),
        Some(TodoTextPos::new(0, 0))
    );
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, text_x + 2, area.y + 1),
        Some(TodoTextPos::new(1, 2))
    );
    // 连接符列吸附到正文首列；行尾之后吸附到行尾列。
    assert_eq!(
        text_cell_at(divider, area, &layout, 0, 3, block_x, area.y),
        Some(TodoTextPos::new(0, 0))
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
        text_cell_at(divider, area, &layout, 0, 3, text_x, area.bottom()),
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
