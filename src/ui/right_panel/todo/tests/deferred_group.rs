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

    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let row0 = row_text(&buffer, list, list.y);
    let row1 = row_text(&buffer, list, list.y + 1);
    assert!(
        row0.starts_with("❯ [~] P1 ┌─ anchor"),
        "锚点行必须承载组状态框、徽标与 ┌─: {row0:?}"
    );
    assert!(
        row1.starts_with("❯        └─ new todo"),
        "幽灵行必须以 └─ 预览并留空状态/徽标槽: {row1:?}"
    );

    // 命中：状态框只落在锚点行；幽灵行不承载状态锚点。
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

    // 输入后幽灵行仍以 └─ 展示正文。
    for ch in "peer".chars() {
        crate::app::update::apply_todo_key(&mut state, crate::input::TodoKey::Char(ch));
    }
    let (typed, _) = render_panel(&state, area);
    assert!(
        row_text(&typed, list, list.y + 1).starts_with("❯        └─ peer"),
        "幽灵行正文必须与组内子项对齐: {:?}",
        row_text(&typed, list, list.y + 1)
    );
}
