//! Prompt 底部固定 Todo 栏多击选词/选行、拖选中滚轮/边缘自动滚动及浮层/右键守卫测试。

use super::*;
use crate::app::state::DragScrollSurface;

#[test]
fn double_click_selects_words_cjk_single_chars_punct_and_ignores_connectors_or_margin() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-dbl".into()),
        vec![
            grouped_todo("d-1", "foo_bar_123 你好世界..!", 0, "tgrp-dbl"),
            grouped_todo("d-2", "a", 1, "tgrp-dbl"),
            grouped_todo("d-3", "中", 2, "tgrp-dbl"),
        ],
        Rect::new(0, 0, 120, 30),
    );
    let (r0_x, r0_y) = text_origin(&state, &geo, 0);
    let (r1_x, r1_y) = text_origin(&state, &geo, 1);
    let (r2_x, r2_y) = text_origin(&state, &geo, 2);

    // 1. 英文标识符 + 下划线、CJK（含宽字符续格）与标点序列；松开均不自动复制。
    for (col_off, expected) in [(4u16, "foo_bar_123"), (15, "你好世界"), (21, "..!")] {
        state.selection_click = None;
        state.toast = None;
        multi_click(&mut state, &geo, 2, r0_x + col_off, r0_y);
        assert!(state.toast.is_none(), "松开鼠标不自动复制");
        assert_eq!(todo_copied(&state, &geo).as_deref(), Some(expected));
    }
    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        "..!",
    );

    // 2. 单字符英文词与单字符 CJK 词均保留高亮且 Cmd+C 可复制，Esc 后清空。
    for ((x, y), expected) in [((r1_x, r1_y), "a"), ((r2_x, r2_y), "中")] {
        state.selection_click = None;
        state.toast = None;
        multi_click(&mut state, &geo, 2, x, y);
        assert!(state.toast.is_none());
        assert_eq!(todo_copied(&state, &geo).as_deref(), Some(expected));
        assert_copy_shortcut_toast_and_highlight(
            &mut state,
            &geo,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
            expected,
        );
        state.toast = None;
        press_key(
            &mut state,
            &geo,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        );
        assert!(state.prompt_todo_selection.is_none(), "Esc 清除双击选区");
    }

    // 3. 双击首条 P1 徽标、子项树形连接符（`├─ `）/ P1 徽标或右侧空白边距不得留下任何选区。
    let head_badge_x = r0_x - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    let child_conn_x = r1_x
        - crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH
        - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    let child_badge_x = r1_x - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    for (col, y, label) in [
        (head_badge_x, r0_y, "head priority badge"),
        (child_conn_x, r1_y, "child connector"),
        (child_badge_x, r1_y, "child priority badge"),
        (r0_x + 23, r0_y, "right margin"),
    ] {
        state.selection_click = None;
        multi_click(&mut state, &geo, 2, col, y);
        assert!(
            state.prompt_todo_selection.is_none(),
            "双击 {label} 不得留下空壳选区"
        );
    }
}

#[test]
fn double_click_drag_backward_and_forward_preserves_initial_word() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-word-drag".into()),
        vec![item_todo(
            "todo-word-drag",
            "alpha beta gamma",
            TodoStatus::Todo,
        )],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    // 双击中间词 "beta"，按住第 2 下先向左拖到 "alpha"，再向右拖到 "gamma"。
    multi_click_down(&mut state, &geo, 2, text_x + 7, body_y);
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("beta"));
    mouse_drag(&mut state, &geo, text_x + 1, body_y);
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("alpha beta"));
    mouse_drag(&mut state, &geo, text_x + 12, body_y);
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("beta gamma"));
    mouse_up(&mut state, &geo, text_x + 12, body_y);
    assert!(state.toast.is_none(), "松开鼠标不自动复制");
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("beta gamma"));
}

#[test]
fn triple_click_selects_logical_line_across_wraps_and_drags_group_items() {
    // 1. 软折行单条：在续行三击选中整条逻辑行（无多余换行）。
    let wrapped = "abcdefghijklmnopqrstuvwxyz01234567";
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-triple-wrap".into()),
        vec![item_todo("todo-triple-wrap", wrapped, TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (row1_x, row1_y) = text_origin(&state, &geo, 1);
    multi_click(&mut state, &geo, 3, row1_x + 2, row1_y);
    assert!(state.toast.is_none(), "松开鼠标不自动复制");
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some(wrapped));
    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        wrapped,
    );

    // 2. 聚合组：三击连接符忽略、三击行右缘有效、按住拖选跨组员整行拼接 `\n`。
    let (mut gstate, ggeo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-triple".into()),
        vec![
            grouped_todo("t-1", "first step", 0, "tgrp-triple"),
            grouped_todo("t-2", "second step", 1, "tgrp-triple"),
            grouped_todo("t-3", "third step", 2, "tgrp-triple"),
        ],
        Rect::new(0, 0, 120, 30),
    );
    let (g0_x, g0_y) = text_origin(&gstate, &ggeo, 0);
    let (g1_x, g1_y) = text_origin(&gstate, &ggeo, 1);
    let (g2_x, g2_y) = text_origin(&gstate, &ggeo, 2);

    let head_badge_x = g0_x - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    let child_conn_x = g1_x
        - crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH
        - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    let child_badge_x = g1_x - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    for (col, y) in [
        (head_badge_x, g0_y),
        (child_conn_x, g1_y),
        (child_badge_x, g1_y),
    ] {
        gstate.selection_click = None;
        multi_click(&mut gstate, &ggeo, 3, col, y);
        assert!(gstate.prompt_todo_selection.is_none());
    }

    gstate.selection_click = None;
    multi_click_down(&mut gstate, &ggeo, 3, g1_x + 14, g1_y);
    assert_eq!(todo_copied(&gstate, &ggeo).as_deref(), Some("second step"));
    mouse_drag(&mut gstate, &ggeo, g0_x + 1, g0_y);
    assert_eq!(
        todo_copied(&gstate, &ggeo).as_deref(),
        Some("first step\nsecond step")
    );
    mouse_drag(&mut gstate, &ggeo, g2_x + 1, g2_y);
    assert_eq!(
        todo_copied(&gstate, &ggeo).as_deref(),
        Some("second step\nthird step")
    );
    mouse_up(&mut gstate, &ggeo, g2_x + 1, g2_y);
    assert!(gstate.toast.is_none());
    assert_copy_shortcut_toast_and_highlight(
        &mut gstate,
        &ggeo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
        "second step\nthird step",
    );

    let main = ui::right_panel::prompt::frame::prompt_main_rect(ggeo.view.right_panel, &gstate);
    click(&mut gstate, &ggeo, main.x + 1, main.y);
    assert!(gstate.prompt_todo_selection.is_none());
}

#[test]
fn fourth_click_cycles_back_to_character_and_clears_on_release() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-4th".into()),
        vec![item_todo("todo-4th", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    multi_click(&mut state, &geo, 3, text_x + 1, body_y);
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("Ship feature"));

    click(&mut state, &geo, text_x + 1, body_y);
    assert_eq!(
        state
            .prompt_todo_selection
            .as_ref()
            .map(crate::app::prompt::TodoBarSelection::unit),
        Some(crate::app::selection::SelectionUnit::Character)
    );
    mouse_up(&mut state, &geo, text_x + 1, body_y);
    assert!(state.prompt_todo_selection.is_none());
    assert!(state.toast.is_none());
}

#[test]
fn wheel_during_drag_extends_selection_to_newly_scrolled_rows() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-wheel-drag".into()),
        overflow_group_todos("tgrp-wheel-drag", "wd", 8),
        Rect::new(0, 0, 120, 14),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    let (visible, _) =
        ui::right_panel::prompt::frame::prompt_todo_metrics(geo.view.right_panel, &state)
            .expect("metrics");
    let (child_x, _) = text_origin(&state, &geo, visible);
    let bottom_y = body_y + u16::try_from(visible - 1).unwrap_or(0);

    // 1. 字符拖选期间滚轮下滚，选区延伸到新滚入视口的条目行。
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, child_x + 3, bottom_y);
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        child_x + 3,
        bottom_y,
    );
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 1);
    mouse_up(&mut state, &geo, child_x + 3, bottom_y);
    assert!(state.toast.is_none());
    let expected_char = (0..visible)
        .map(|i| format!("Member {i}"))
        .chain(std::iter::once("Memb".to_string()))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        todo_copied(&state, &geo).as_deref(),
        Some(expected_char.as_str())
    );

    // 2. 三击按行拖选期间滚轮下滚，同样按整行延伸；右键栏内不弹编辑器菜单。
    state.selection_click = None;
    let _ = update::scroll_prompt_todo(&mut state, -8, visible, 8);
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 0);
    multi_click_down(&mut state, &geo, 3, text_x, body_y);
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        text_x,
        bottom_y,
    );
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 1);
    mouse_up(&mut state, &geo, text_x, bottom_y);
    let expected_lines = (0..=visible)
        .map(|i| format!("Member {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    assert_eq!(
        todo_copied(&state, &geo).as_deref(),
        Some(expected_lines.as_str())
    );

    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Down(MouseButton::Right),
        text_x,
        body_y,
    );
    assert!(
        state.overlay.is_none(),
        "右键底部 Todo 栏不得弹出 Prompt 编辑器菜单"
    );
}

#[test]
fn dragging_past_todo_bar_edge_autoscrolls_and_extends_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-auto".into()),
        overflow_group_todos("tgrp-auto", "au", 10),
        Rect::new(0, 0, 120, 14),
    );
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    // 拖出下边缘 1 行：立即滚入新行并登记 PromptTodoSelection 自动滚动计划。
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, text_x + 3, body.bottom());
    let first_scroll = state.prompt_owner().prompt_panel.todo_scroll;
    assert!(first_scroll > 0, "越过下边缘应立即滚动 Todo 栏");
    assert_eq!(
        state.drag_autoscroll.map(|plan| plan.surface),
        Some(DragScrollSurface::PromptTodoSelection)
    );
    let after_jump = todo_copied(&state, &geo).expect("selection after jump");
    assert!(
        after_jump.contains("Member 3"),
        "首跳应延伸选区至新滚入行: {after_jump:?}"
    );

    // 到点 tick 继续向下滚动并延伸选区。
    let next_at = state.drag_autoscroll.expect("armed").next_at;
    assert!(crate::event::mouse::autoscroll::tick_drag(
        &mut state,
        &geo.view,
        next_at + update::AUTOSCROLL_INTERVAL,
    ));
    assert!(
        state.prompt_owner().prompt_panel.todo_scroll > first_scroll,
        "tick 应继续推进滚动"
    );

    // 松开鼠标停止自动滚动并保留延伸后的选区。
    mouse_up(&mut state, &geo, text_x + 3, body.bottom());
    assert!(state.drag_autoscroll.is_none(), "松开鼠标清理自动滚动");
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
}

#[test]
fn overlay_or_right_click_stops_active_todo_drag_without_hijacking_overlay() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-guard".into()),
        overflow_group_todos("tgrp-guard", "gd", 8),
        Rect::new(0, 0, 120, 14),
    );
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    // 1. 拖选中途浮层打开：后续 Drag 必须清理失联拖拽与自动滚动，不改写底层选区。
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, text_x + 3, body.bottom());
    assert!(state.prompt_todo_selection.is_some());
    update::open_tab_menu(&mut state, 0, (10, 4));
    mouse_drag(&mut state, &geo, text_x + 5, body_y);
    assert!(
        state.prompt_todo_selection.is_none(),
        "浮层打开后的 Drag 必须清理底层 Todo 栏拖拽"
    );
    assert!(state.drag_autoscroll.is_none());
    update::close_overlay(&mut state);

    // 2. 拖选中途解绑：后续 Drag 检测到 active_prompt_todo_selection 为 None 后自动清理。
    let _ = update::scroll_prompt_todo(&mut state, -8, 4, 8);
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, text_x + 3, body_y);
    assert!(update::set_current_page_todo_binding(&mut state, None));
    mouse_drag(&mut state, &geo, text_x + 5, body_y);
    assert!(state.prompt_todo_selection.is_none());

    // 3. 右键取消进行中的拖拽（有范围则 finish 保留，无范围则清空）以及滚动条拖拽。
    assert!(update::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Group("tgrp-guard".into())),
    ));
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, text_x + 3, body_y);
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Down(MouseButton::Right),
        text_x,
        body_y,
    );
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging() && sel.range().is_some()),
        "右键取消有效拖选时应收束为静态保留选区"
    );

    click(&mut state, &geo, text_x, body_y);
    state.prompt_todo_scroll_drag = Some(0);
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Down(MouseButton::Right),
        text_x,
        body_y,
    );
    assert!(
        state.prompt_todo_selection.is_none(),
        "未拖出范围的按压被右键取消后直接清空"
    );
    assert!(
        state.prompt_todo_scroll_drag.is_none(),
        "右键必须同步清除 Todo 栏滚动条拖拽"
    );
}
