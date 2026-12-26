//! Prompt 底部固定 Todo 栏渲染与几何命中单元测试。

use ratatui::buffer::{Buffer, CellDiffOption};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};

use crate::app::prompt::geometry::{
    BoundTodoLayout, BoundTodoRow, PROMPT_TODO_BULLET_WIDTH, bound_todo_layout,
};
use crate::app::prompt::todo_selection::{TodoBarSelection, TodoTextPos};
use crate::app::state::todo::ResolvedTodoBinding;
use crate::config::todo::TodoTypesConfig;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::ui::style;

use super::{
    DividerButtons, TodoBarRender, divider_buttons, paint_area, render, text_cell_at,
    text_cell_at_clamped, todo_block_start_x, unit_range_at, unit_range_at_clamped,
};

mod selection;
mod type_prefix;

/// 未注入自定义类型时共用的默认配置（只含内置类型）。
static DEFAULT_TYPES: std::sync::LazyLock<TodoTypesConfig> =
    std::sync::LazyLock::new(TodoTypesConfig::default);

fn line_string(buf: &Buffer, area: Rect, y: u16) -> String {
    (area.x..area.right())
        .map(|x| buf[(x, y)].symbol().chars().next().unwrap_or(' '))
        .collect()
}

fn item_resolved(
    id: &str,
    text: &str,
    status: TodoStatus,
    priority: TodoPriority,
) -> ResolvedTodoBinding {
    ResolvedTodoBinding::Item {
        date: "2026-11-18".into(),
        record: group_rec(id, text, status, priority, 0),
    }
}

fn group_rec(
    id: &str,
    text: &str,
    status: TodoStatus,
    priority: TodoPriority,
    pos: i64,
) -> TodoRecord {
    let mut record = TodoRecord::new_on("2026-11-18", text, status, priority, pos);
    record.id = id.into();
    record
}

fn group_resolved(group_id: &str, records: Vec<(&str, &str)>) -> ResolvedTodoBinding {
    ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: group_id.into(),
        records: records
            .into_iter()
            .enumerate()
            .map(|(idx, (id, text))| {
                group_rec(
                    id,
                    text,
                    TodoStatus::Todo,
                    TodoPriority::P2,
                    i64::try_from(idx).unwrap_or_default(),
                )
            })
            .collect(),
    }
}

/// 测试夹具：按渲染输入逐项铺 buffer，避免每个用例重复构造 `TodoBarRender`。
#[allow(clippy::too_many_arguments)]
fn render_with(
    panel: Rect,
    divider: Rect,
    area: Option<Rect>,
    resolved: &ResolvedTodoBinding,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    collapsed: bool,
    selection: Option<&TodoBarSelection>,
) -> Buffer {
    render_with_types(
        panel,
        divider,
        area,
        resolved,
        layout,
        scroll,
        visible_rows,
        collapsed,
        selection,
        &DEFAULT_TYPES,
    )
}

/// 同 [`render_with`]，但注入具体的 Todo 类型配置。
#[allow(clippy::too_many_arguments)]
fn render_with_types(
    panel: Rect,
    divider: Rect,
    area: Option<Rect>,
    resolved: &ResolvedTodoBinding,
    layout: &BoundTodoLayout,
    scroll: usize,
    visible_rows: usize,
    collapsed: bool,
    selection: Option<&TodoBarSelection>,
    types: &TodoTypesConfig,
) -> Buffer {
    let mut buf = Buffer::empty(panel);
    render(
        &mut buf,
        &TodoBarRender {
            panel,
            divider,
            area,
            resolved,
            layout,
            scroll,
            visible_rows,
            collapsed,
            focused: true,
            selection,
            types,
        },
    );
    buf
}

#[test]
fn divider_buttons_place_jump_left_of_collapse_with_gap() {
    let divider = Rect::new(1, 6, 38, 1);
    let buttons = divider_buttons(divider, true).expect("buttons");
    assert_eq!(
        buttons.collapse,
        Rect::new(divider.right() - 3, 6, 3, 1),
        "折叠钮恒定贴右缘"
    );
    assert_eq!(
        buttons.jump,
        Some(Rect::new(divider.right() - 7, 6, 3, 1)),
        "跳转钮位于折叠钮左侧，隔 1 列横线"
    );
    assert_eq!(
        buttons.unbind,
        Some(Rect::new(divider.right() - 11, 6, 3, 1)),
        "解绑钮位于跳转钮左侧，隔 1 列横线"
    );
    assert_eq!(
        buttons.unbind.expect("unbind").right() + 1,
        buttons.jump.expect("jump").x,
        "解绑钮与跳转钮之间恰好空出 1 列"
    );
    assert_eq!(
        buttons.jump.expect("jump").right() + 1,
        buttons.collapse.x,
        "跳转钮与折叠钮之间恰好空出 1 列"
    );

    // 失效绑定隐藏跳转钮，解绑钮左移到折叠钮左侧，折叠钮位置不变。
    let missing = divider_buttons(divider, false).expect("unbind and collapse");
    assert_eq!(missing.jump, None);
    assert_eq!(
        missing.unbind,
        Some(Rect::new(divider.right() - 7, 6, 3, 1))
    );
    assert_eq!(missing.collapse, buttons.collapse);
}

#[test]
fn divider_buttons_drop_jump_when_it_would_touch_section_label() {
    // 宽 16：min_label_right = 5，unbind_x = 6 > 5，三个按钮都在（[x]─[↗]─[▼]）。
    let full = Rect::new(1, 3, 16, 1);
    let full_buttons = divider_buttons(full, true).expect("full buttons");
    assert_eq!(full_buttons.unbind, Some(Rect::new(6, 3, 3, 1)));
    assert_eq!(full_buttons.jump, Some(Rect::new(10, 3, 3, 1)));

    // 宽 15：unbind_x 落在 `todo` 右缘（5），先隐藏解绑钮，保住跳转钮与折叠钮。
    let two = Rect::new(1, 3, 15, 1);
    let two_buttons = divider_buttons(two, true).expect("two buttons");
    assert_eq!(two_buttons.unbind, None, "窄宽优先隐藏最左侧解绑钮");
    assert_eq!(two_buttons.jump, Some(Rect::new(9, 3, 3, 1)));

    // 宽 12：min_label_right = 5，jump_x = 6 > 5，保留跳转钮与折叠钮（失效态保留解绑钮与折叠钮）。
    let wide = Rect::new(1, 3, 12, 1);
    let wide_buttons = divider_buttons(wide, true).expect("buttons");
    assert_eq!(wide_buttons.unbind, None);
    assert_eq!(wide_buttons.jump, Some(Rect::new(6, 3, 3, 1)));
    let missing_wide = divider_buttons(wide, false).expect("missing buttons");
    assert_eq!(missing_wide.jump, None);
    assert_eq!(missing_wide.unbind, Some(Rect::new(6, 3, 3, 1)));

    // 宽 11：jump_x / 失效态 unbind_x 恰好落在 `todo` 标签右缘（5），必须优先保住折叠钮。
    let tight = Rect::new(1, 3, 11, 1);
    let tight_buttons = divider_buttons(tight, true).expect("collapse only");
    assert_eq!(tight_buttons.unbind, None);
    assert_eq!(tight_buttons.jump, None, "跳转钮不得与 todo 标签相撞");
    assert_eq!(tight_buttons.collapse.x, tight.right() - 3);
    let missing_tight = divider_buttons(tight, false).expect("missing collapse only");
    assert_eq!(missing_tight.unbind, None, "失效态窄宽先隐藏解绑钮");
    assert_eq!(missing_tight.collapse.x, tight.right() - 3);
}

#[test]
fn divider_buttons_degrade_to_collapse_then_nothing_on_narrow_width() {
    // 宽度 10：容得下折叠钮（右缘 -3），容不下更多按钮。
    let narrow = Rect::new(1, 3, 10, 1);
    let buttons = divider_buttons(narrow, true).expect("collapse only");
    assert_eq!(buttons.collapse.x, narrow.right() - 3);
    assert_eq!(buttons.jump, None, "窄宽优先保住折叠钮、隐藏跳转钮");
    assert_eq!(buttons.unbind, None, "窄宽隐藏解绑钮");

    // 宽度 4：连折叠钮都放不下（会压到 `todo` 标签）。
    assert_eq!(divider_buttons(Rect::new(1, 3, 4, 1), true), None);
    assert_eq!(divider_buttons(Rect::new(1, 3, 4, 1), false), None);
}

#[test]
fn divider_gap_between_jump_and_collapse_renders_border_rule() {
    use ratatui::style::Modifier;

    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 1);
    let resolved = item_resolved("gap", "Task", TodoStatus::Todo, TodoPriority::P1);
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

    let buttons = divider_buttons(divider, true).expect("buttons");
    let jump = buttons.jump.expect("jump");
    let unbind = buttons.unbind.expect("unbind");
    for gap_x in [unbind.right(), jump.right()] {
        let gap = &buf[(gap_x, divider.y)];
        assert_eq!(gap.symbol(), "─", "按钮之间必须是分割线横线");
        assert_eq!(gap.fg, Color::Reset, "间隙保留边框色，不得被按钮强调色污染");
        assert!(
            gap.modifier.contains(Modifier::DIM),
            "间隙沿用边框 muted 样式"
        );
        assert!(!gap.modifier.contains(Modifier::BOLD));
        assert!(!gap.modifier.contains(Modifier::REVERSED));
    }
    assert_eq!(jump.right(), buttons.collapse.x - 1);
    assert_eq!(unbind.right(), jump.x - 1);
}

#[test]
fn renders_group_tree_with_flush_right_collapse_and_jump_buttons() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 6, 38, 1);
    let area = Rect::new(1, 7, 37, 3);
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "tgrp".into(),
        records: vec![
            group_rec(
                "1",
                "First step",
                TodoStatus::InProgress,
                TodoPriority::P2,
                0,
            ),
            group_rec(
                "2",
                "Second step",
                TodoStatus::InProgress,
                TodoPriority::P0,
                1,
            ),
        ],
    };
    let layout = bound_todo_layout(&resolved, area.width);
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
    );

    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains("├todo · [~] · P0─"), "{div_line}");
    let buttons: DividerButtons = divider_buttons(divider, true).expect("buttons");
    assert_eq!(
        line_string(&buf, buttons.collapse, buttons.collapse.y),
        "[▼]"
    );
    let jump = buttons.jump.expect("jump button");
    assert_eq!(line_string(&buf, jump, jump.y), "[↗]");
    let unbind = buttons.unbind.expect("unbind button");
    assert_eq!(line_string(&buf, unbind, unbind.y), "[x]");
    assert_eq!(buttons.collapse.x, divider.right() - 3, "折叠钮贴右缘");
    assert!(
        div_line.ends_with("─[x]─[↗]─[▼]┤"),
        "按钮组必须以 [x]─[↗]─[▼] 形式贴右缘: {div_line}"
    );
    assert!(
        !div_line.contains("[▼][↗]"),
        "跳转钮已移到折叠钮左侧: {div_line}"
    );

    let btn_cell = &buf[(buttons.collapse.x, buttons.collapse.y)];
    assert_eq!(btn_cell.fg, Color::Cyan);
    assert!(btn_cell.modifier.contains(ratatui::style::Modifier::BOLD));
    assert!(!btn_cell.modifier.contains(ratatui::style::Modifier::DIM));

    // 正文区按整栏内宽 38 列整体水平居中：最宽行 "• Second step" 宽 2 + 11 = 13，offset = (38 - 13) / 2 = 12。
    let paint = paint_area(divider, area, layout.rows.len(), 3);
    let block_x = todo_block_start_x(paint, &layout.rows);
    assert_eq!(block_x, area.x + 12);
    let row0 = line_string(&buf, paint, area.y);
    let row1 = line_string(&buf, paint, area.y + 1);
    assert!(
        row0.starts_with(&format!("{:12}• First step", "")),
        "{row0}"
    );
    assert!(
        row1.starts_with(&format!("{:12}• Second step", "")),
        "{row1}"
    );
    let expected_fg = style::text().fg.unwrap_or(Color::Reset);
    assert_eq!(buf[(block_x, area.y + 1)].fg, expected_fg);
    assert_eq!(buf[(block_x + 2, area.y + 1)].fg, expected_fg);
    // 仅分割线上的 `[~]` 保持黄色高亮。
    let tilde_x = (divider.x..divider.right())
        .find(|&x| buf[(x, divider.y)].symbol() == "~")
        .expect("divider in-progress tilde");
    assert_eq!(buf[(tilde_x, divider.y)].fg, Color::Yellow);
}

#[test]
fn collapsed_divider_renders_expand_glyph_and_jump_button() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 6, 38, 1);
    let resolved = item_resolved("1", "Task", TodoStatus::Todo, TodoPriority::P1);
    let layout = bound_todo_layout(&resolved, 37);
    let buf = render_with(panel, divider, None, &resolved, &layout, 0, 0, true, None);
    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains("├todo · [ ] · P1─"), "{div_line}");
    let buttons = divider_buttons(divider, true).expect("buttons");
    assert_eq!(
        line_string(&buf, buttons.collapse, buttons.collapse.y),
        "[▲]"
    );
    let jump = buttons.jump.expect("jump button");
    assert_eq!(line_string(&buf, jump, jump.y), "[↗]");
    let unbind = buttons.unbind.expect("unbind button");
    assert_eq!(line_string(&buf, unbind, unbind.y), "[x]");
    assert!(div_line.ends_with("─[x]─[↗]─[▲]┤"), "{div_line}");
}

#[test]
fn missing_binding_hides_jump_button_and_keeps_collapse_flush_right() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 4, 38, 1);
    let area = Rect::new(1, 5, 37, 1);
    let resolved = ResolvedTodoBinding::Missing;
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

    let div_line = line_string(&buf, panel, divider.y);
    assert!(div_line.contains("├todo─"), "{div_line}");
    assert!(
        !div_line.contains("·"),
        "Missing 态分割线不含元信息: {div_line}"
    );
    assert!(!div_line.contains("[↗]"), "失效绑定隐藏跳转钮: {div_line}");
    assert!(
        div_line.ends_with("─[x]─[▼]┤"),
        "失效绑定保留解绑钮与折叠钮: {div_line}"
    );

    let missing_buttons = divider_buttons(divider, false).expect("missing buttons");
    let collapse = missing_buttons.collapse;
    let unbind = missing_buttons.unbind.expect("unbind button");
    assert_eq!(collapse.x, divider.right() - 3, "折叠钮贴右缘");
    assert_eq!(
        unbind.x,
        divider.right() - 7,
        "失效绑定下解绑钮紧邻折叠钮左侧"
    );
    assert_eq!(
        collapse.x,
        divider_buttons(divider, true)
            .expect("valid binding")
            .collapse
            .x,
        "失效绑定只隐藏跳转钮，折叠钮位置不变"
    );
    assert_eq!(
        buf[(collapse.x - 1, divider.y)].symbol(),
        "─",
        "解绑钮与折叠钮之间保持 1 列横线"
    );
    let row = line_string(&buf, area, area.y);
    assert!(row.contains(crate::ui::text::PROMPT_TODO_MISSING), "{row}");
}

#[test]
fn narrow_divider_degrades_meta_and_hides_jump_before_collapse() {
    let resolved = item_resolved("n1", "Task", TodoStatus::InProgress, TodoPriority::P1);

    // 1. 宽 28：三个按钮都在，元信息完整。
    let wide_panel = Rect::new(0, 0, 30, 6);
    let wide_divider = Rect::new(1, 3, 28, 1);
    let wide_layout = bound_todo_layout(&resolved, 27);
    let wide_buf = render_with(
        wide_panel,
        wide_divider,
        Some(Rect::new(1, 4, 27, 1)),
        &resolved,
        &wide_layout,
        0,
        1,
        false,
        None,
    );
    let wide_line = line_string(&wide_buf, wide_panel, wide_divider.y);
    assert!(wide_line.contains("├todo · [~] · P1"), "{wide_line}");
    assert!(wide_line.ends_with("─[x]─[↗]─[▼]┤"), "{wide_line}");
    assert!(!wide_line.contains("[▼][↗]"), "{wide_line}");

    // 2. 宽 10：降级为仅 `todo`，保住折叠钮并隐藏解绑钮与跳转钮。
    let narrow_panel = Rect::new(0, 0, 12, 6);
    let narrow_divider = Rect::new(1, 3, 10, 1);
    let narrow_layout = bound_todo_layout(&resolved, 9);
    let narrow_buf = render_with(
        narrow_panel,
        narrow_divider,
        Some(Rect::new(1, 4, 9, 1)),
        &resolved,
        &narrow_layout,
        0,
        1,
        false,
        None,
    );
    let narrow_line = line_string(&narrow_buf, narrow_panel, narrow_divider.y);
    assert!(narrow_line.contains("├todo─"), "{narrow_line}");
    assert!(!narrow_line.contains("[~]"), "{narrow_line}");
    assert!(narrow_line.ends_with("[▼]┤"), "{narrow_line}");
    assert!(!narrow_line.contains("[↗]"), "{narrow_line}");
    assert!(!narrow_line.contains("[x]"), "{narrow_line}");
    let narrow_collapse = divider_buttons(narrow_divider, true)
        .expect("collapse")
        .collapse;
    assert_eq!(
        narrow_collapse.x,
        narrow_divider.right() - 3,
        "窄宽先丢解绑钮与跳转钮，折叠钮仍贴右缘"
    );

    // 3. 恰好 4 列可用（divider 宽 4，无任何按钮）：`avail == base_w` 仍必须渲染 `todo`。
    let exact_panel = Rect::new(0, 0, 6, 6);
    let exact_divider = Rect::new(1, 3, 4, 1);
    let exact_layout = bound_todo_layout(&resolved, 4);
    let exact_buf = render_with(
        exact_panel,
        exact_divider,
        Some(Rect::new(1, 4, 4, 1)),
        &resolved,
        &exact_layout,
        0,
        1,
        false,
        None,
    );
    let exact_line = line_string(&exact_buf, exact_panel, exact_divider.y);
    assert!(exact_line.contains("├todo┤"), "{exact_line}");
}

#[test]
fn divider_title_degrades_before_leftmost_jump_button() {
    let resolved = item_resolved("t1", "Task", TodoStatus::InProgress, TodoPriority::P1);

    // 宽 24：limit_x 取最左解绑钮左缘（14），13 列可用只够 `todo · [~]`。
    let panel = Rect::new(0, 0, 26, 6);
    let divider = Rect::new(1, 3, 24, 1);
    let layout = bound_todo_layout(&resolved, 23);
    let buf = render_with(
        panel,
        divider,
        Some(Rect::new(1, 4, 23, 1)),
        &resolved,
        &layout,
        0,
        1,
        false,
        None,
    );
    let buttons = divider_buttons(divider, true).expect("buttons");
    let unbind = buttons.unbind.expect("unbind");
    let jump = buttons.jump.expect("jump");
    let line = line_string(&buf, panel, divider.y);
    assert!(line.contains("├todo · [~]"), "{line}");
    assert!(!line.contains("P1"), "先压掉优先级: {line}");
    assert_eq!(line_string(&buf, unbind, unbind.y), "[x]");
    assert_eq!(line_string(&buf, jump, jump.y), "[↗]");
    assert_eq!(
        buf[(unbind.x - 1, divider.y)].symbol(),
        "─",
        "标题与最左按钮之间至少留 1 列横线"
    );
}

#[test]
fn centers_single_item_horizontally() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("s1", "Write tests", TodoStatus::Todo, TodoPriority::P1);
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

    // "• Write tests" 宽 2 + 11 = 13，offset = (37 - 13) / 2 = 12。
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x + 12);
    let row0 = line_string(&buf, area, area.y);
    assert_eq!(row0, format!("{:12}• Write tests{:12}", "", ""));
}

#[test]
fn centers_multiline_wrapped_block_by_widest_row() {
    let panel = Rect::new(0, 0, 32, 10);
    let divider = Rect::new(1, 4, 30, 1);
    let area = Rect::new(1, 5, 30, 3);
    let resolved = item_resolved(
        "m1",
        "alpha beta gamma\nok",
        TodoStatus::Todo,
        TodoPriority::P2,
    );
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 2);
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        2,
        false,
        None,
    );

    // 最宽行 "• alpha beta gamma" 宽 2 + 16 = 18，offset = (30 - 18) / 2 = 6；
    // 次行 "  ok" 与首行保持同一左沿（offset 6），正文对齐首行正文（offset 8）。
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x + 6);
    let row0 = line_string(&buf, area, area.y);
    let row1 = line_string(&buf, area, area.y + 1);
    assert_eq!(row0, format!("{:6}• alpha beta gamma{:6}", "", ""));
    assert_eq!(row1, format!("{:6}  ok{:20}", "", ""));

    // 软折行场景同样按最宽视觉行对齐整块左沿。
    let wrap_panel = Rect::new(0, 0, 18, 8);
    let wrap_divider = Rect::new(1, 4, 16, 1);
    let wrap_area = Rect::new(1, 5, 16, 2);
    let wrap_resolved = item_resolved(
        "m2",
        "123456789012345tail",
        TodoStatus::Todo,
        TodoPriority::P2,
    );
    let wrap_layout = bound_todo_layout(&wrap_resolved, wrap_area.width);
    assert_eq!(wrap_layout.rows.len(), 2);
    let wrap_buf = render_with(
        wrap_panel,
        wrap_divider,
        Some(wrap_area),
        &wrap_resolved,
        &wrap_layout,
        0,
        2,
        false,
        None,
    );
    assert_eq!(
        todo_block_start_x(wrap_area, &wrap_layout.rows),
        wrap_area.x
    );
    assert_eq!(
        line_string(&wrap_buf, wrap_area, wrap_area.y),
        "• 1234567890123 "
    );
    assert_eq!(
        line_string(&wrap_buf, wrap_area, wrap_area.y + 1),
        "  45tail        "
    );
}

#[test]
fn centers_grouped_three_items_and_continuation_with_aligned_connectors() {
    let panel = Rect::new(0, 0, 40, 12);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 4);
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "grp-3".into(),
        records: vec![
            group_rec(
                "g1",
                "Step one\ncont",
                TodoStatus::Todo,
                TodoPriority::P2,
                0,
            ),
            group_rec(
                "g2",
                "Middle step longer",
                TodoStatus::InProgress,
                TodoPriority::P0,
                1,
            ),
            group_rec("g3", "Done", TodoStatus::Done, TodoPriority::P1, 2),
        ],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 4);
    let buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        4,
        false,
        None,
    );

    // 整栏内宽 38 列：最宽行 "• Middle step longer" 宽 2 + 18 = 20，offset = (38 - 20) / 2 = 9。
    let paint = paint_area(divider, area, layout.rows.len(), 4);
    let block_x = todo_block_start_x(paint, &layout.rows);
    assert_eq!(block_x, area.x + 9);
    assert_eq!(buf[(block_x, area.y)].symbol(), "•");
    assert_eq!(buf[(block_x + 2, area.y)].symbol(), "S");
    assert_eq!(buf[(block_x, area.y + 1)].symbol(), " ");
    assert_eq!(buf[(block_x + 2, area.y + 1)].symbol(), "c");
    assert_eq!(buf[(block_x, area.y + 2)].symbol(), "•");
    assert_eq!(buf[(block_x + 2, area.y + 2)].symbol(), "M");
    assert_eq!(buf[(block_x, area.y + 3)].symbol(), "•");
    assert_eq!(buf[(block_x + 2, area.y + 3)].symbol(), "D");

    for (idx, first) in ["S", "c", "M", "D"].iter().enumerate() {
        let y = area.y + u16::try_from(idx).unwrap_or(0);
        assert_eq!(
            buf[(block_x + layout.rows[idx].text_offset(), y)].symbol(),
            *first
        );
    }

    // InProgress 项圆点与正文均保持默认色（不再整行黄色）；Done 末项圆点压暗不加删除线，正文压暗并带删除线。
    let default_fg = style::text().fg.unwrap_or(Color::Reset);
    let active_bullet = &buf[(block_x, area.y + 2)];
    assert_eq!(active_bullet.fg, default_fg);
    let active_text = &buf[(block_x + 2, area.y + 2)];
    assert_eq!(active_text.fg, default_fg);
    assert_ne!(active_text.fg, Color::Yellow);
    let done_bullet = &buf[(block_x, area.y + 3)];
    assert!(done_bullet.modifier.contains(Modifier::DIM));
    assert!(!done_bullet.modifier.contains(Modifier::CROSSED_OUT));
    let done_text = &buf[(block_x + 2, area.y + 3)];
    assert!(done_text.modifier.contains(Modifier::DIM));
    assert!(done_text.modifier.contains(Modifier::CROSSED_OUT));

    assert_eq!(
        line_string(&buf, paint, area.y),
        format!("{:9}• Step one{:19}", "", "")
    );
    assert_eq!(
        line_string(&buf, paint, area.y + 1),
        format!("{:9}  cont{:23}", "", "")
    );
    assert_eq!(
        line_string(&buf, paint, area.y + 2),
        format!("{:9}• Middle step longer{:9}", "", "")
    );
    assert_eq!(
        line_string(&buf, paint, area.y + 3),
        format!("{:9}• Done{:23}", "", "")
    );
}

#[test]
fn narrow_width_falls_back_to_left_and_clips_cjk_without_half_glyph() {
    // 1. 窄宽度聚合组（area 宽 4）：首行与续行扣除 `"• "` / `"  "` (2 列) 后余 2 列，可完整绘出单双宽汉字。
    let panel = Rect::new(0, 0, 6, 10);
    let divider = Rect::new(1, 4, 4, 1);
    let area = Rect::new(1, 5, 4, 3);
    let resolved = group_resolved("narrow-cjk", vec![("c1", "中文"), ("c2", "a")]);
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 3);
    assert_eq!(todo_block_start_x(area, &layout.rows), area.x);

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
    );
    assert_eq!(buf[(area.x, area.y)].symbol(), "•");
    assert_eq!(buf[(area.x + 2, area.y)].symbol(), "中");
    assert_eq!(buf[(area.x + 3, area.y)].diff_option, CellDiffOption::Skip);
    assert_eq!(buf[(area.x, area.y + 1)].symbol(), " ");
    assert_eq!(buf[(area.x + 2, area.y + 1)].symbol(), "文");
    assert_eq!(
        buf[(area.x + 3, area.y + 1)].diff_option,
        CellDiffOption::Skip
    );
    assert_eq!(buf[(area.x, area.y + 2)].symbol(), "•");
    assert_eq!(buf[(area.x + 2, area.y + 2)].symbol(), "a");

    // 2. 单条右边界 CJK 裁剪："• a中文" 在宽 5 内容区仅绘制 "• a中"（带 Skip），"文" 被安全截掉。
    let single_panel = Rect::new(0, 0, 7, 6);
    let single_divider = Rect::new(1, 3, 5, 1);
    let single_area = Rect::new(1, 4, 5, 1);
    let single_resolved = item_resolved("sc", "a中文", TodoStatus::Todo, TodoPriority::P1);
    let single_layout = BoundTodoLayout {
        rows: vec![BoundTodoRow::Item {
            text: "a中文".into(),
            status: TodoStatus::Todo,
            prefix: "• ",
            hard_break: true,
            item_index: 0,
            prefix_offset: Some(0),
        }],
    };
    assert_eq!(
        todo_block_start_x(single_area, &single_layout.rows),
        single_area.x
    );
    let single_buf = render_with(
        single_panel,
        single_divider,
        Some(single_area),
        &single_resolved,
        &single_layout,
        0,
        1,
        false,
        None,
    );
    assert_eq!(single_buf[(single_area.x, single_area.y)].symbol(), "•");
    assert_eq!(single_buf[(single_area.x + 2, single_area.y)].symbol(), "a");
    assert_eq!(
        single_buf[(single_area.x + 3, single_area.y)].symbol(),
        "中"
    );
    assert_eq!(
        single_buf[(single_area.x + 4, single_area.y)].diff_option,
        CellDiffOption::Skip
    );

    // 3. 极窄 3 列宽（`"• "` 占 2 列后仅余 1 列）容纳不下双宽字符时整字跳过，不写入半格字也不越界。
    let tiny_area = Rect::new(1, 4, 3, 1);
    let tiny_layout = BoundTodoLayout {
        rows: vec![BoundTodoRow::Item {
            text: "中".into(),
            status: TodoStatus::Todo,
            prefix: "• ",
            hard_break: true,
            item_index: 0,
            prefix_offset: Some(0),
        }],
    };
    assert_eq!(
        todo_block_start_x(tiny_area, &tiny_layout.rows),
        tiny_area.x
    );
    let tiny_buf = render_with(
        Rect::new(0, 0, 5, 6),
        Rect::new(1, 3, 3, 1),
        Some(tiny_area),
        &single_resolved,
        &tiny_layout,
        0,
        1,
        false,
        None,
    );
    assert_eq!(tiny_buf[(tiny_area.x, tiny_area.y)].symbol(), "•");
    assert_eq!(tiny_buf[(tiny_area.x + 2, tiny_area.y)].symbol(), " ");
}

#[test]
fn scroll_keeps_block_start_x_invariant_across_scroll_offsets() {
    let panel = Rect::new(0, 0, 40, 10);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 2);
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "scroll-grp".into(),
        records: vec![
            group_rec(
                "sc1",
                "Very long first group item",
                TodoStatus::Todo,
                TodoPriority::P1,
                0,
            ),
            group_rec("sc2", "mid", TodoStatus::Todo, TodoPriority::P2, 1),
            group_rec("sc3", "a", TodoStatus::InProgress, TodoPriority::P0, 2),
            group_rec("sc4", "b", TodoStatus::Done, TodoPriority::P2, 3),
        ],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 4);

    // 整份 layout.rows 最宽行 "• Very long first group item" 宽 2 + 26 = 28，offset = (37 - 28) / 2 = 4。
    let expected_block_x = area.x + 4;
    assert_eq!(todo_block_start_x(area, &layout.rows), expected_block_x);

    let top_buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        0,
        2,
        false,
        None,
    );
    assert_eq!(top_buf[(expected_block_x, area.y)].symbol(), "•");
    assert_eq!(top_buf[(expected_block_x + 2, area.y)].symbol(), "V");
    assert_eq!(top_buf[(expected_block_x, area.y + 1)].symbol(), "•");

    // 滚动到仅含极短条目 ("a", "b") 的底部切片时，起始列仍保持 area.x + 4 不左右抖动。
    let bottom_buf = render_with(
        panel,
        divider,
        Some(area),
        &resolved,
        &layout,
        2,
        2,
        false,
        None,
    );
    assert_eq!(bottom_buf[(expected_block_x, area.y)].symbol(), "•");
    assert_eq!(bottom_buf[(expected_block_x, area.y + 1)].symbol(), "•");
    assert_eq!(
        line_string(&bottom_buf, area, area.y),
        format!("{:4}• a{:30}", "", "")
    );
    assert_eq!(
        line_string(&bottom_buf, area, area.y + 1),
        format!("{:4}• b{:30}", "", "")
    );
}

#[test]
fn group_divider_and_tree_rows_align_across_wraps() {
    let panel = Rect::new(0, 0, 44, 14);
    let divider = Rect::new(1, 5, 42, 1);
    let area = Rect::new(1, 6, 41, 6);
    let resolved = ResolvedTodoBinding::Group {
        date: "2026-11-18".into(),
        group_id: "grp-align".into(),
        records: vec![
            group_rec("b1", "h1\nh2", TodoStatus::Todo, TodoPriority::P2, 0),
            group_rec("b2", "m1\nm2", TodoStatus::Todo, TodoPriority::P0, 1),
            group_rec("b3", "l1\nl2", TodoStatus::Todo, TodoPriority::P1, 2),
        ],
    };
    let layout = bound_todo_layout(&resolved, area.width);
    assert_eq!(layout.rows.len(), 6);

    // 1. 折叠与展开分割线均保持 `todo · [ ] · P0`（取组最高优先级 min()）。
    let collapsed = render_with(panel, divider, None, &resolved, &layout, 0, 0, true, None);
    assert!(line_string(&collapsed, panel, divider.y).contains("├todo · [ ] · P0─"));

    // 2. 预填脏背景后绘制展开体，验证正文中不再重复绘制 P(n)，且每条续行精准对齐并重置单元格背景。
    let mut buf = Buffer::empty(panel);
    buf.set_style(area, ratatui::style::Style::default().bg(Color::Red));
    render(
        &mut buf,
        &TodoBarRender {
            panel,
            divider,
            area: Some(area),
            resolved: &resolved,
            layout: &layout,
            scroll: 0,
            visible_rows: 6,
            collapsed: false,
            focused: true,
            selection: None,
            types: &DEFAULT_TYPES,
        },
    );
    assert!(line_string(&buf, panel, divider.y).contains("├todo · [ ] · P0─"));

    let paint = paint_area(divider, area, layout.rows.len(), 6);
    let block_x = todo_block_start_x(paint, &layout.rows);
    for (idx, expected) in ["• h1", "  h2", "• m1", "  m2", "• l1", "  l2"]
        .iter()
        .enumerate()
    {
        let row = line_string(&buf, paint, area.y + u16::try_from(idx).unwrap_or(0));
        assert!(row.contains(expected), "row {idx} got {row:?}");
        assert!(!row.contains("P0") && !row.contains("P1") && !row.contains("P2"));
    }
    for (x, y) in [
        (block_x, area.y),
        (block_x, area.y + 2),
        (block_x + 2, area.y + 4),
    ] {
        assert_ne!(buf[(x, y)].bg, Color::Red);
    }
}

#[test]
fn single_item_centers_horizontally_within_container_width() {
    let panel = Rect::new(0, 0, 40, 8);
    let divider = Rect::new(1, 5, 38, 1);
    let area = Rect::new(1, 6, 37, 1);
    let resolved = item_resolved("g-1", "global", TodoStatus::Todo, TodoPriority::P1);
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

    // `• global` 宽 8 列，容器内宽 38 列 -> 左右各 15 列留白（起始列 = divider.x + 15 = 16）。
    let expected_x = divider.x + (divider.width - 8) / 2;
    assert_eq!(buf[(expected_x, area.y)].symbol(), "•");
    assert_eq!(buf[(expected_x + 2, area.y)].symbol(), "g");
    assert_eq!(buf[(expected_x + 7, area.y)].symbol(), "l");
    assert_eq!(buf[(expected_x - 1, area.y)].symbol(), " ");
    assert_eq!(buf[(expected_x + 8, area.y)].symbol(), " ");

    // 单条进行中绑定 Todo：仅分割线 `[~]` 黄色，正文与 `•` 均保持默认色。
    let ip_resolved = item_resolved("g-2", "active", TodoStatus::InProgress, TodoPriority::P1);
    let ip_layout = bound_todo_layout(&ip_resolved, area.width);
    let ip_buf = render_with(
        panel,
        divider,
        Some(area),
        &ip_resolved,
        &ip_layout,
        0,
        1,
        false,
        None,
    );
    let tilde_x = (divider.x..divider.right())
        .find(|&x| ip_buf[(x, divider.y)].symbol() == "~")
        .expect("divider in-progress tilde");
    assert_eq!(ip_buf[(tilde_x, divider.y)].fg, Color::Yellow);
    let default_fg = style::text().fg.unwrap_or(Color::Reset);
    assert_eq!(ip_buf[(expected_x, area.y)].symbol(), "•");
    assert_eq!(ip_buf[(expected_x, area.y)].fg, default_fg);
    assert_eq!(ip_buf[(expected_x + 2, area.y)].symbol(), "a");
    assert_eq!(ip_buf[(expected_x + 2, area.y)].fg, default_fg);
}
