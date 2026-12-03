//! 延迟聚合幽灵行渲染：独立锚点 + 未提交新条目预演为 2 条聚合组。

use super::*;

#[test]
fn deferred_group_ghost_previews_anchor_and_ghost_as_two_item_group() {
    let mut state = AppState::demo();
    let area = panel(44);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(
            &today,
            "anchor",
            TodoStatus::InProgress,
            TodoPriority::P1,
            0,
        ),
        TodoRecord::new_on(&today, "tail", TodoStatus::Todo, TodoPriority::P2, 1),
    ]);
    let list = list_rect(area);
    let (before_buf, _) = render_panel(&state, area);
    let before_anchor = row_text(&before_buf, list, list.y);
    assert!(
        before_anchor.starts_with("❯ [~] P1 anchor"),
        "触发延迟聚合前单条形态: {before_anchor:?}"
    );

    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::AfterGrouped(0)
    ));

    // 显示序列 [anchor, ghost, tail]：锚点与幽灵行预演为同一 2 条组。
    let layout = layout_visible_items(area, &state);
    assert_eq!(
        layout.items[0].role,
        item::DisplayGroupRole::Member {
            offset: 0,
            count: 2
        }
    );
    assert_eq!(
        layout.items[1].role,
        item::DisplayGroupRole::Member {
            offset: 1,
            count: 2
        }
    );
    assert_eq!(
        layout.items[2].role,
        item::DisplayGroupRole::Single,
        "幽灵行下方的 tail 不得被卷入预演组"
    );

    let (buffer, _) = render_panel(&state, area);
    let row0 = row_text(&buffer, list, list.y);
    let row1 = row_text(&buffer, list, list.y + 1);
    assert!(
        row0.starts_with("❯ [~] P1 anchor"),
        "延迟聚合预演时原首条必须原地不动（无 ┌─，正文仍在列 9）: {row0:?}"
    );
    assert!(
        row1.starts_with("❯     └─ new todo"),
        "幽灵子项必须呈现 └─ new todo 且不画死 P(n) 徽标: {row1:?}"
    );
    assert_eq!(
        buffer[(list.x + 9, list.y + 1)].bg,
        Color::Reset,
        "幽灵子项列 9 不得有优先级徽标底色"
    );

    // 命中：状态框与 P1 只落在首条锚点行；幽灵子项既不承载状态框也不承载死 P(n)。
    let sx = row_status_x(list);
    assert_eq!(status_at(area, &state, sx, list.y), Some(0));
    assert_eq!(status_at(area, &state, sx, list.y + 1), None);
    assert_eq!(
        priority_at(area, &state, row_priority_x(list), list.y),
        Some(0)
    );
    assert_eq!(
        priority_at(area, &state, row_priority_x(list), list.y + 1),
        None
    );
    assert_eq!(
        priority_at(
            area,
            &state,
            row_priority_x_for(list, layout.items[1].role),
            list.y + 1
        ),
        None,
        "幽灵子项列 9 处无死徽标，不得命中优先级"
    );

    // 输入后幽灵行仍以 └─ 对齐列 9 展示正文，折行续行同样对齐列 9。
    let ghost_w = text_width_for(list, layout.items[1].role, false);
    let long_peer = format!("{}tail", "p".repeat(ghost_w));
    for ch in long_peer.chars() {
        crate::app::update::apply_todo_key(&mut state, crate::input::TodoKey::Char(ch));
    }
    let (typed, cursor) = render_panel(&state, area);
    assert!(
        row_text(&typed, list, list.y + 1).starts_with("❯     └─ p"),
        "幽灵子项正文必须紧跟 └─ 从列 9 起: {:?}",
        row_text(&typed, list, list.y + 1)
    );
    assert!(
        row_text(&typed, list, list.y + 2).starts_with("         tail"),
        "幽灵子项折行续行必须从列 9 起对齐首行正文: {:?}",
        row_text(&typed, list, list.y + 2)
    );
    assert_eq!(cursor, Some((list.x + 9 + 4, list.y + 2)));
}
