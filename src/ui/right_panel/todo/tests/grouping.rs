use super::*;

#[test]
fn two_and_three_item_groups_render_shared_status_and_tree_connectors() {
    let mut state = AppState::demo();
    let area = Rect::new(0, 0, 46, 18);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "login api", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_group_id(Some("g2".into())),
        TodoRecord::new_on(&today, "login test", TodoStatus::Todo, TodoPriority::P2, 1)
            .with_group_id(Some("g2".into())),
        TodoRecord::new_on(
            &today,
            "schema",
            TodoStatus::InProgress,
            TodoPriority::P2,
            2,
        )
        .with_group_id(Some("g3".into())),
        TodoRecord::new_on(
            &today,
            "migrate",
            TodoStatus::InProgress,
            TodoPriority::P0,
            3,
        )
        .with_group_id(Some("g3".into())),
        TodoRecord::new_on(&today, "docs", TodoStatus::InProgress, TodoPriority::P1, 4)
            .with_group_id(Some("g3".into())),
    ]);

    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);

    // 2 条聚合组（g2）：首条固定为锚点，首行 `[ ] P1 login api`，次行 `      └─ login test`（子项无 P(n)，正文列 9 对齐）
    let row0 = row_text(&buffer, list, list.y);
    let row1 = row_text(&buffer, list, list.y + 1);
    assert!(
        row0.starts_with("❯ [ ] P1 login api"),
        "2 条组首行应带共享状态框、组级 P1 与列 9 正文: {row0:?}"
    );
    assert!(
        row1.starts_with("      └─ login test"),
        "2 条组末行状态槽留空并在列 6 画 └─、列 9 直接对齐正文: {row1:?}"
    );

    // 3 条聚合组（g3）：组内优先级 [P2, P0, P1]，首行显示最高 P0，子项不显示 P(n)，三条正文均在列 9 对齐
    let row2 = row_text(&buffer, list, list.y + 2);
    let row3 = row_text(&buffer, list, list.y + 3);
    let row4 = row_text(&buffer, list, list.y + 4);
    assert!(
        row2.starts_with("  [~] P0 schema"),
        "3 条组首行应带共享状态框与组内最高 P0: {row2:?}"
    );
    assert!(
        row3.starts_with("      ├─ migrate"),
        "3 条组中行应在列 6 画 ├─ 并从列 9 直接画正文（无 P(n)）: {row3:?}"
    );
    assert!(
        row4.starts_with("      └─ docs"),
        "3 条组末行应在列 6 画 └─ 并从列 9 直接画正文（无 P(n)）: {row4:?}"
    );

    // 已完成聚合组的连接符位于子项行（list.y + 1），使用 muted 但不叠加 CROSSED_OUT 删除线，保证框线清晰。
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "done a", TodoStatus::Done, TodoPriority::P2, 0)
            .with_group_id(Some("gd".into())),
        TodoRecord::new_on(&today, "done b", TodoStatus::Done, TodoPriority::P0, 1)
            .with_group_id(Some("gd".into())),
    ]);
    let (done_buf, _) = render_panel(&state, area);
    let conn_cell = &done_buf[(row_branch_x(list), list.y + 1)];
    assert_eq!(conn_cell.symbol(), "└");
    assert!(conn_cell.modifier.contains(Modifier::DIM));
    assert!(
        !conn_cell.modifier.contains(Modifier::CROSSED_OUT),
        "连接符不得带删除线: {conn_cell:?}"
    );
    assert_eq!(done_buf[(row_priority_x(list), list.y)].symbol(), "P");
    assert_eq!(done_buf[(row_priority_x(list) + 1, list.y)].symbol(), "0");
    assert_eq!(
        done_buf[(list.x + 9, list.y + 1)].symbol(),
        "d",
        "子项无 P(n)，列 9 直接是正文首字符"
    );
}

#[test]
fn grouped_wrapped_item_draws_vertical_trunk_on_non_last_and_blank_on_last() {
    let mut state = AppState::demo();
    // 面板高度设高以便容纳 3 条各占 2 行的折行子项。
    let area = Rect::new(0, 0, 40, 20);
    let list = list_rect(area);
    let first_w = text_width(list);
    assert_eq!(first_w, usize::from(list.width - 9));

    let today = state.todo.today_date().to_string();
    let long_head = format!("{}tail0", "a".repeat(first_w));
    let long_mid = format!("{}tail1", "b".repeat(first_w));
    let long_last = format!("{}tail2", "c".repeat(first_w));
    state.todo.replace(vec![
        TodoRecord::new_on(&today, long_head, TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("wrap-g".into())),
        TodoRecord::new_on(&today, long_mid, TodoStatus::Todo, TodoPriority::P0, 1)
            .with_group_id(Some("wrap-g".into())),
        TodoRecord::new_on(&today, long_last, TodoStatus::Todo, TodoPriority::P1, 2)
            .with_group_id(Some("wrap-g".into())),
    ]);

    let layout = layout_visible_items(area, &state);
    assert_eq!(layout.items[0].rendered_rows, 2, "组首折为 2 行");
    assert_eq!(layout.items[1].rendered_rows, 2, "中间子项折为 2 行");
    assert_eq!(layout.items[2].rendered_rows, 2, "末项折为 2 行");

    let (buffer, _) = render_panel(&state, area);
    // 组首（y = list.y）展示最高 P0，续行（y = list.y + 1）：列 6..9 画 "│  "，正文从 list.x + 9 起对齐首行正文
    assert!(row_text(&buffer, list, list.y).starts_with("❯ [ ] P0 a"));
    let row0_cont = row_text(&buffer, list, list.y + 1);
    assert!(
        row0_cont.starts_with("      │  tail0"),
        "组首折行续行必须在列 6 画 │  并从列 9 对齐首行正文: {row0_cont:?}"
    );

    // 中间子项（y = list.y + 2）：首行无 P(n) 正文在列 9，续行（y = list.y + 3）在列 6..9 画 "│  "，正文从 list.x + 9 起对齐
    assert!(row_text(&buffer, list, list.y + 2).starts_with("      ├─ b"));
    let row1_cont = row_text(&buffer, list, list.y + 3);
    assert!(
        row1_cont.starts_with("      │  tail1"),
        "中间子项折行续行必须在列 6 画 │  并从列 9 对齐首行正文: {row1_cont:?}"
    );

    // 末项（y = list.y + 4）：首行无 P(n) 正文在列 9，续行（y = list.y + 5）列 6..9 画 3 列空格，正文从 list.x + 9 起对齐
    assert!(row_text(&buffer, list, list.y + 4).starts_with("      └─ c"));
    let row2_cont = row_text(&buffer, list, list.y + 5);
    assert!(
        row2_cont.starts_with("         tail2"),
        "末项折行续行连接符槽必须留空并从列 9 对齐首行正文: {row2_cont:?}"
    );
}

#[test]
fn mixed_single_and_grouped_items_align_status_and_hit_priority_badges_accurately() {
    let mut state = AppState::demo();
    let area = panel(44);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "single", TodoStatus::Todo, TodoPriority::P0, 0),
        TodoRecord::new_on(&today, "grp-0", TodoStatus::Todo, TodoPriority::P2, 1)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "grp-1", TodoStatus::Todo, TodoPriority::P0, 2)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "grp-2", TodoStatus::Todo, TodoPriority::P1, 3)
            .with_group_id(Some("g".into())),
    ]);

    let list = list_rect(area);
    let sx = row_status_x(list);
    let px = row_priority_x(list);
    assert_eq!(sx, list.x + 2);
    assert_eq!(px, list.x + 6);
    assert_eq!(row_branch_x(list), list.x + 6);
    assert_eq!(row_text_x(list), list.x + 9);

    // 状态框命中：单条（row 0）与 3 条组首条（row 1，offset = 0）命中，子项（row 2, row 3）不命中。
    assert_eq!(status_at(area, &state, sx, list.y), Some(0));
    assert_eq!(status_at(area, &state, sx + 2, list.y), Some(0));
    assert_eq!(status_at(area, &state, list.x + 1, list.y), None);
    assert_eq!(status_at(area, &state, sx, list.y + 1), Some(1));
    assert_eq!(status_at(area, &state, sx, list.y + 2), None);
    assert_eq!(status_at(area, &state, sx, list.y + 3), None);

    // 优先级徽标命中：单条与组首共用 list.x + 6..8；
    // 组首条显示组内最高 P0（grp-1，display 2），点击列 6..8 返回组最高成员 display；子项列 6..11 均不命中。
    assert_eq!(priority_at(area, &state, px, list.y), Some(0));
    assert_eq!(priority_at(area, &state, px + 1, list.y), Some(0));
    assert_eq!(
        priority_at(area, &state, px + PRIORITY_WIDTH, list.y),
        None,
        "单条徽标右缘之外不得命中"
    );
    assert_eq!(
        priority_at(area, &state, px, list.y + 1),
        Some(2),
        "组首条命中组内最高优先级成员 grp-1 (display 2)"
    );
    assert_eq!(priority_at(area, &state, px + 1, list.y + 1), Some(2));
    assert_eq!(
        priority_at(area, &state, px + PRIORITY_WIDTH, list.y + 1),
        None
    );
    for col in (list.x + 6)..=(list.x + 11) {
        assert_eq!(
            priority_at(area, &state, col, list.y + 2),
            None,
            "中间子项无优先级徽标，列 {col} 不得命中"
        );
        assert_eq!(
            priority_at(area, &state, col, list.y + 3),
            None,
            "末项无优先级徽标，列 {col} 不得命中"
        );
    }

    let (buffer, _) = render_panel(&state, area);
    assert!(
        row_text(&buffer, list, list.y + 1).starts_with("  [ ] P0 grp-0"),
        "组首必须展示组最高 P0 且正文在列 9: {:?}",
        row_text(&buffer, list, list.y + 1)
    );
    assert!(
        row_text(&buffer, list, list.y + 2).starts_with("      ├─ grp-1"),
        "中间子项必须展示 ├─ 且无 P(n)，正文在列 9: {:?}",
        row_text(&buffer, list, list.y + 2)
    );
    assert!(
        row_text(&buffer, list, list.y + 3).starts_with("      └─ grp-2"),
        "末项必须展示 └─ 且无 P(n)，正文在列 9: {:?}",
        row_text(&buffer, list, list.y + 3)
    );
}

#[test]
fn group_priority_picks_highest_and_breaks_ties_by_first_member() {
    let mut state = AppState::demo();
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "a", TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "b", TodoStatus::Todo, TodoPriority::P0, 1)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "c", TodoStatus::Todo, TodoPriority::P0, 2)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "d", TodoStatus::Todo, TodoPriority::P0, 3)
            .with_group_id(Some("h".into())),
        TodoRecord::new_on(&today, "e", TodoStatus::Todo, TodoPriority::P3, 4)
            .with_group_id(Some("h".into())),
        TodoRecord::new_on(&today, "f", TodoStatus::Todo, TodoPriority::P1, 5)
            .with_group_id(Some("h".into())),
        TodoRecord::new_on(&today, "g", TodoStatus::Todo, TodoPriority::P0, 6)
            .with_group_id(Some("h".into())),
    ]);

    let tie = item::group_priority(&state, 0, None, 7).expect("group g badge");
    assert_eq!(
        (tie.display, tie.priority),
        (1, TodoPriority::P0),
        "并列最高优先级必须归属最靠前成员 b (display 1)"
    );

    // N > 3 时同样取最高且并列取首；组尾幽灵行不参与比较。
    let tail_tie = item::group_priority(&state, 3, None, 7).expect("group h badge");
    assert_eq!((tail_tie.display, tail_tie.priority), (3, TodoPriority::P0));

    state.todo.replace(vec![
        TodoRecord::new_on(&today, "a", TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("g4".into())),
        TodoRecord::new_on(&today, "b", TodoStatus::Todo, TodoPriority::P3, 1)
            .with_group_id(Some("g4".into())),
        TodoRecord::new_on(&today, "c", TodoStatus::Todo, TodoPriority::P1, 2)
            .with_group_id(Some("g4".into())),
        TodoRecord::new_on(&today, "d", TodoStatus::Todo, TodoPriority::P0, 3)
            .with_group_id(Some("g4".into())),
    ]);
    let last_highest = item::group_priority(&state, 0, None, 4).expect("group g4 badge");
    assert_eq!(
        (last_highest.display, last_highest.priority),
        (3, TodoPriority::P0),
        "4 条组的最高优先级在末位时也必须归属末位成员"
    );

    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::After(3)
    ));
    let with_tail_ghost = item::group_priority(&state, 0, Some(4), 5).expect("group g4 with ghost");
    assert_eq!(
        (with_tail_ghost.display, with_tail_ghost.priority),
        (3, TodoPriority::P0),
        "组尾幽灵行不得改变徽标归属"
    );
}

#[test]
fn clicking_group_head_badge_cycles_highest_member_and_children_ignore_clicks() {
    let mut state = AppState::demo();
    let area = panel(44);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "head", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "mid", TodoStatus::Todo, TodoPriority::P0, 1)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "tail", TodoStatus::Todo, TodoPriority::P0, 2)
            .with_group_id(Some("g".into())),
    ]);
    let list = list_rect(area);
    let head_px = row_priority_x(list);

    // 子项列 6..11 不命中优先级，不得切换任何条目。
    for y in [list.y + 1, list.y + 2] {
        for x in (list.x + 6)..=(list.x + 11) {
            assert_eq!(priority_at(area, &state, x, y), None);
        }
    }

    // 第 1 次点击首条 P0：并列取最靠前的 mid (display 1)，将其从 P0 -> P1 并选中。
    let owner1 = priority_at(area, &state, head_px, list.y).expect("head badge hit");
    assert_eq!(owner1, 1);
    assert!(crate::app::update::click_todo_priority(&mut state, owner1));
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P1);
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P1);
    assert_eq!(state.todo.items()[2].priority, TodoPriority::P0);
    assert_eq!(state.todo.selected(), Some(1));

    // 第 2 次点击首条 P0：此时最高成员变为 tail (display 2)，将其从 P0 -> P1 并选中。
    let owner2 = priority_at(area, &state, head_px, list.y).expect("head badge hit");
    assert_eq!(owner2, 2);
    assert!(crate::app::update::click_todo_priority(&mut state, owner2));
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P1);
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P1);
    assert_eq!(state.todo.items()[2].priority, TodoPriority::P1);
    assert_eq!(state.todo.selected(), Some(2));

    // 第 3 次点击首条 P1：三项并列取首条 head (display 0)，将其从 P1 -> P2 并选中。
    let owner3 = priority_at(area, &state, head_px, list.y).expect("head badge hit");
    assert_eq!(owner3, 0);
    assert!(crate::app::update::click_todo_priority(&mut state, owner3));
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P2);
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P1);
    assert_eq!(state.todo.items()[2].priority, TodoPriority::P1);
    assert_eq!(state.todo.selected(), Some(0));
}

#[test]
fn group_ghost_child_has_no_badge_and_clicking_head_badge_commits_then_cycles_owner() {
    let mut state = AppState::demo();
    let area = panel(44);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "first", TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "second", TodoStatus::Todo, TodoPriority::P0, 1)
            .with_group_id(Some("g".into())),
    ]);
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::After(0)
    ));
    let list = list_rect(area);
    let (buffer, _) = render_panel(&state, area);
    let head_row = row_text(&buffer, list, list.y);
    let ghost_row = row_text(&buffer, list, list.y + 1);
    let second_row = row_text(&buffer, list, list.y + 2);
    assert!(
        head_row.starts_with("❯ [ ] P0 first"),
        "首条必须忽略幽灵行并展示真实组最高 P0: {head_row:?}"
    );
    assert!(
        ghost_row.starts_with("❯     ├─ new todo"),
        "组内新建幽灵子项不得画死 P(n) 徽标，正文紧跟 ├─ 在列 9: {ghost_row:?}"
    );
    assert!(
        second_row.starts_with("      └─ second"),
        "末项子项无 P(n)，正文紧跟 └─ 在列 9: {second_row:?}"
    );
    for col in (list.x + 6)..=(list.x + 11) {
        assert_eq!(priority_at(area, &state, col, list.y + 1), None);
        assert_eq!(priority_at(area, &state, col, list.y + 2), None);
    }

    // 显示序列 [first(0), ghost(1), second(2)]：点击首条 P0 徽标命中 second (display 2)，
    // 先提交销毁空幽灵行，再将 second 从 P0 -> P1 并选中 second。
    let head_hit = priority_at(area, &state, row_priority_x(list), list.y).expect("head badge hit");
    assert_eq!(head_hit, 2);
    assert!(crate::app::update::click_todo_priority(
        &mut state, head_hit
    ));
    assert!(state.todo.editing().is_none(), "点击徽标必须先提交幽灵行");
    assert_eq!(state.todo.items()[0].priority, TodoPriority::P2);
    assert_eq!(state.todo.items()[1].priority, TodoPriority::P1);
    assert_eq!(state.todo.selected(), Some(1));
}

#[test]
fn grouped_narrow_panel_renders_without_panic() {
    let mut state = AppState::demo();
    let area = Rect::new(0, 0, 12, 10);
    let today = state.todo.today_date().to_string();
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "alpha", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "beta", TodoStatus::Todo, TodoPriority::P2, 1)
            .with_group_id(Some("g".into())),
    ]);
    let _ = render_panel(&state, area);
}

#[test]
fn dragging_source_row_suppresses_hover_selection_background() {
    let mut state = AppState::demo();
    let area = panel(44);
    let today = state.todo.today_date().to_string();
    let item0 = TodoRecord::new_on(&today, "source row", TodoStatus::Todo, TodoPriority::P1, 0);
    let item0_id = item0.id.clone();
    let item1 = TodoRecord::new_on(&today, "target row", TodoStatus::Todo, TodoPriority::P2, 1);
    state.todo.replace(vec![item0, item1]);
    state.right_tab = RightTab::Todo;
    state.set_focus(crate::app::state::FocusedContainer::Todo);
    state.todo_hover = Some(0);
    state.todo_drag = Some(crate::app::state::TodoDrag {
        source_id: item0_id,
        from_display: 0,
        pressed_at: std::time::Instant::now(),
        dragging: true,
        target_index: Some(1),
    });

    let (buffer, _) = render_panel(&state, area);
    let list = list_rect(area);
    let sel_bg = style::selection().bg;
    let row0_cell = &buffer[(list.x + 9, list.y)];
    let row1_cell = &buffer[(list.x + 9, list.y + 1)];
    assert!(
        row0_cell.modifier.contains(Modifier::DIM),
        "被拖拽源行应置灰: {row0_cell:?}"
    );
    assert_ne!(
        row0_cell.bg,
        sel_bg.unwrap_or(Color::Reset),
        "被拖拽源行即使残留 todo_hover 也不得铺选中底色: {row0_cell:?}"
    );
    assert_eq!(
        Some(row1_cell.bg),
        sel_bg,
        "被悬停的目标合并行应铺选中高亮底色: {row1_cell:?}"
    );

    // 进行中条目作为拖拽源时，[~] 状态框与正文同样全部置灰。
    let ip0 = TodoRecord::new_on(
        &today,
        "active src",
        TodoStatus::InProgress,
        TodoPriority::P1,
        0,
    );
    let ip0_id = ip0.id.clone();
    let ip1 = TodoRecord::new_on(&today, "target", TodoStatus::Todo, TodoPriority::P2, 1);
    state.todo.replace(vec![ip0, ip1]);
    state.todo_drag = Some(crate::app::state::TodoDrag {
        source_id: ip0_id,
        from_display: 0,
        pressed_at: std::time::Instant::now(),
        dragging: true,
        target_index: Some(1),
    });
    let (ip_buf, _) = render_panel(&state, area);
    assert!(
        ip_buf[(row_status_x(list) + 1, list.y)]
            .modifier
            .contains(Modifier::DIM),
        "拖拽中的进行中条目 [~] 应置灰"
    );
    assert!(
        ip_buf[(list.x + 9, list.y)]
            .modifier
            .contains(Modifier::DIM),
        "拖拽中的进行中条目正文应置灰"
    );

    // 状态锚点处于行内编辑态或组内新建幽灵行时，status_at 依然准确命中该锚点行。
    state.todo_drag = None;
    state.todo_hover = None;
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::Current(0)
    ));
    let sx = row_status_x(list);
    assert_eq!(
        status_at(area, &state, sx, list.y),
        Some(0),
        "正在编辑的状态锚点行应可命中状态框"
    );
    assert!(crate::app::update::cancel_todo_edit(&mut state));

    // 2 条聚合组首项后打开组内新建幽灵行：显示序列为 [0, ghost(1), 2]，状态锚点固定在首条 display = 0。
    state.todo.replace(vec![
        TodoRecord::new_on(&today, "grp-a", TodoStatus::Todo, TodoPriority::P1, 0)
            .with_group_id(Some("g".into())),
        TodoRecord::new_on(&today, "grp-b", TodoStatus::Todo, TodoPriority::P1, 1)
            .with_group_id(Some("g".into())),
    ]);
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::After(0)
    ));
    assert_eq!(
        status_at(area, &state, sx, list.y),
        Some(0),
        "组内有幽灵行时状态框仍锚定在首条"
    );
    assert_eq!(status_at(area, &state, sx, list.y + 1), None);
    assert_eq!(status_at(area, &state, sx, list.y + 2), None);
}

#[test]
fn grouped_edit_mode_aligns_connectors_badges_cursor_and_drag_coordinates() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.set_focus(crate::app::state::FocusedContainer::Todo);
    let area = Rect::new(0, 0, 40, 20);
    let list = list_rect(area);
    let today = state.todo.today_date().to_string();

    let first_w = text_width(list);
    assert_eq!(first_w, usize::from(list.width - 9));

    let head_text = format!("{}tail", "h".repeat(first_w));
    let mid_text = format!("{}tail", "m".repeat(first_w));
    let last_text = format!("{}tail", "t".repeat(first_w));
    state.todo.replace(vec![
        TodoRecord::new_on(&today, head_text, TodoStatus::Todo, TodoPriority::P2, 0)
            .with_group_id(Some("edit-g".into())),
        TodoRecord::new_on(&today, mid_text, TodoStatus::Todo, TodoPriority::P0, 1)
            .with_group_id(Some("edit-g".into())),
        TodoRecord::new_on(&today, last_text, TodoStatus::Todo, TodoPriority::P1, 2)
            .with_group_id(Some("edit-g".into())),
    ]);

    // 1. 编辑首条（offset 0）：首行显示组最高 P0 与 text_x = 9，续行画 │  且 cont_x = 9。
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::Current(0)
    ));
    let (buf, cursor) = render_panel(&state, area);
    assert!(row_text(&buf, list, list.y).starts_with("❯ [ ] P0 h"));
    assert!(row_text(&buf, list, list.y + 1).starts_with("      │  tail"));
    assert_eq!(cursor, Some((list.x + 9 + 4, list.y + 1)));
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 8, list.y + 1),
        None
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, list.y + 1),
        Some(first_w)
    );
    assert_eq!(
        edit_input_drag_char_at(area, &state, list.x, list.y + 1),
        Some(first_w)
    );

    // 2. 编辑中间子项（offset 1）：首行只画 ├─ 且无 P(n)（text_x = 9），续行画 │  且 cont_x = 9。
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::Current(1)
    ));
    let (buf, cursor) = render_panel(&state, area);
    let mid_y = list.y + 2;
    assert!(row_text(&buf, list, mid_y).starts_with("❯     ├─ m"));
    assert!(row_text(&buf, list, mid_y + 1).starts_with("      │  tail"));
    assert_eq!(cursor, Some((list.x + 9 + 4, mid_y + 1)));
    for col in (list.x + 6)..=(list.x + 11) {
        assert_eq!(priority_at(area, &state, col, mid_y), None);
    }
    assert_eq!(edit_input_char_at(area, &state, list.x + 8, mid_y), None);
    assert_eq!(edit_input_char_at(area, &state, list.x + 9, mid_y), Some(0));
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 8, mid_y + 1),
        None
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, mid_y + 1),
        Some(first_w)
    );
    assert_eq!(
        edit_input_drag_char_at(area, &state, list.x, mid_y),
        Some(0)
    );
    assert_eq!(
        edit_input_drag_char_at(area, &state, list.x + 8, mid_y + 1),
        Some(first_w)
    );

    // 3. 编辑末项（offset 2）：首行只画 └─ 且无 P(n)（text_x = 9），续行无竖线且 cont_x = 9。
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::Current(2)
    ));
    let (buf, cursor) = render_panel(&state, area);
    let last_y = list.y + 4;
    assert!(row_text(&buf, list, last_y).starts_with("❯     └─ t"));
    assert!(row_text(&buf, list, last_y + 1).starts_with("         tail"));
    assert_eq!(cursor, Some((list.x + 9 + 4, last_y + 1)));
    for col in (list.x + 6)..=(list.x + 11) {
        assert_eq!(priority_at(area, &state, col, last_y), None);
    }
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, last_y),
        Some(0)
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, last_y + 1),
        Some(first_w)
    );

    // 4. 组内新建幽灵子项（After(0) 为中间槽位、After(2) 为末槽位）：无 P(n)，首行与续行均按 9/9 对齐。
    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::After(0)
    ));
    let ghost_mid_text = format!("{}tail", "g".repeat(first_w));
    for ch in ghost_mid_text.chars() {
        crate::app::update::apply_todo_key(&mut state, crate::input::TodoKey::Char(ch));
    }
    let (buf, cursor) = render_panel(&state, area);
    let ghost_mid_y = list.y + 2;
    assert!(row_text(&buf, list, ghost_mid_y).starts_with("❯     ├─ g"));
    assert!(row_text(&buf, list, ghost_mid_y + 1).starts_with("      │  tail"));
    assert_eq!(cursor, Some((list.x + 9 + 4, ghost_mid_y + 1)));
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 8, ghost_mid_y),
        None
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, ghost_mid_y),
        Some(0)
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 8, ghost_mid_y + 1),
        None
    );
    assert_eq!(
        edit_input_char_at(area, &state, list.x + 9, ghost_mid_y + 1),
        Some(first_w)
    );
    assert_eq!(
        edit_input_drag_char_at(area, &state, list.x, ghost_mid_y),
        Some(0)
    );
    assert_eq!(
        edit_input_drag_char_at(area, &state, list.x, ghost_mid_y + 1),
        Some(first_w)
    );
    assert!(crate::app::update::cancel_todo_edit(&mut state));

    assert!(crate::app::update::begin_todo_edit(
        &mut state,
        crate::app::state::TodoEditTarget::After(2)
    ));
    let ghost_last_text = format!("{}tail", "z".repeat(first_w));
    for ch in ghost_last_text.chars() {
        crate::app::update::apply_todo_key(&mut state, crate::input::TodoKey::Char(ch));
    }
    let (buf, cursor) = render_panel(&state, area);
    let ghost_last_y = list.y + 6;
    assert!(row_text(&buf, list, ghost_last_y).starts_with("❯     └─ z"));
    assert!(row_text(&buf, list, ghost_last_y + 1).starts_with("         tail"));
    assert_eq!(cursor, Some((list.x + 9 + 4, ghost_last_y + 1)));
}
