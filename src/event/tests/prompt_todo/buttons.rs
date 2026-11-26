//! Prompt 底部固定 Todo 栏按钮、Tooltip、滚动条列隔离与滚轮行为测试。

use super::*;
use crate::app::effects::Effect;
use crate::app::state::RightTab;

#[test]
fn collapse_button_toggles_bar_without_jumping() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-ship".into()),
        vec![item_todo("todo-ship", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );

    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    assert!(state.prompt_owner().prompt_panel.todo_collapsed);
    assert!(
        ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
            .is_none(),
        "折叠态内容区不可见"
    );
    let expand =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("expand rect");
    click(&mut state, &geo, expand.x, expand.y);
    assert!(!state.prompt_owner().prompt_panel.todo_collapsed);
    assert_eq!(state.right_tab, RightTab::Prompt, "折叠按钮不跳转");
}

#[test]
fn jump_button_switches_to_todo_tab_while_body_click_does_not() {
    let t1 = item_todo("todo-ship", "Ship feature", TodoStatus::Todo);
    let mut t_other = TodoRecord::new_on(
        "2026-11-17",
        "Yesterday task",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    t_other.id = "todo-yest".into();

    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-yest".into()),
        vec![t1, t_other],
        Rect::new(0, 0, 120, 30),
    );
    assert_eq!(state.todo.selected_date(), "2026-11-18");

    // 1. 点击正文：只开始拖选，绝不跳转、绝不切状态。
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    click(&mut state, &geo, text_x, body_y);
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert!(state.prompt_todo_selection.is_some(), "正文按下开始选区");
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. })),
        "底部栏禁止点击切换 Todo 状态"
    );
    mouse_up(&mut state, &geo, text_x, body_y);
    assert!(
        state.prompt_todo_selection.is_none(),
        "单击未拖动即清空选区"
    );
    assert_eq!(state.right_tab, RightTab::Prompt, "正文单击不跳转");

    // 2. 点击 `[↗]`：跳至 Todo 标签页并选中绑定条目（跨日期时自动切到目标日期）。
    let jump = ui::right_panel::prompt::frame::prompt_todo_jump_rect(geo.view.right_panel, &state)
        .expect("jump rect");
    click(&mut state, &geo, jump.x, jump.y);
    assert_eq!(state.right_tab, RightTab::Todo);
    assert_eq!(state.todo.selected_date(), "2026-11-17");
    assert_eq!(
        state.todo.selected_item().map(|r| r.id.as_str()),
        Some("todo-yest")
    );
}

#[test]
fn jump_button_is_hidden_for_missing_binding() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-gone".into()),
        vec![item_todo("todo-real", "Real", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 24),
    );
    assert!(
        ui::right_panel::prompt::frame::prompt_todo_jump_rect(geo.view.right_panel, &state)
            .is_none(),
        "失效绑定不提供跳转钮命中区"
    );
    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    let split = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state);
    let divider = split.todo_divider.expect("divider");
    assert_eq!(collapse.x, divider.right() - 3, "只剩折叠钮时贴右缘");

    click(&mut state, &geo, collapse.x, collapse.y);
    assert!(state.prompt_owner().prompt_panel.todo_collapsed);
}

#[test]
fn body_hover_has_no_tooltip_while_jump_and_collapse_do() {
    use crate::app::tooltip::TooltipTarget;

    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-1".into()),
        vec![item_todo("todo-1", "Rightmost hit test", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    send_mouse(&mut state, &geo, MouseEventKind::Moved, text_x, body_y);
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, text_x, body_y),
        None,
        "正文悬停不显示 tooltip"
    );

    let jump = ui::right_panel::prompt::frame::prompt_todo_jump_rect(geo.view.right_panel, &state)
        .expect("jump rect");
    send_mouse(&mut state, &geo, MouseEventKind::Moved, jump.x, jump.y);
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, jump.x, jump.y),
        Some(TooltipTarget::PromptTodoJump)
    );
    assert_eq!(
        ui::text::tooltip_hint(TooltipTarget::PromptTodoJump, &state),
        "jump to todo"
    );

    let unbind =
        ui::right_panel::prompt::frame::prompt_todo_unbind_rect(geo.view.right_panel, &state)
            .expect("unbind rect");
    send_mouse(&mut state, &geo, MouseEventKind::Moved, unbind.x, unbind.y);
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, unbind.x, unbind.y),
        Some(TooltipTarget::PromptTodoUnbind)
    );
    assert_eq!(
        ui::text::tooltip_hint(TooltipTarget::PromptTodoUnbind, &state),
        "unbind todo"
    );

    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Moved,
        collapse.x,
        collapse.y,
    );
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, collapse.x, collapse.y),
        Some(TooltipTarget::PromptTodoCollapse)
    );

    // 按钮之间的 1 列横线属于分割线，不触发任何按钮 tooltip。
    for gap_x in [unbind.right(), collapse.x - 1] {
        send_mouse(&mut state, &geo, MouseEventKind::Moved, gap_x, collapse.y);
        assert_eq!(
            ui::tooltip::target_at(&geo.view, &state, geo.screen, gap_x, collapse.y),
            None,
            "按钮间隙不触发 tooltip"
        );
    }
}

#[test]
fn unbind_button_clears_binding_immediately_for_valid_collapsed_and_missing_states() {
    // 1. 正常展开态点击 `[✕]`：立即解绑、持久化 Effect、不切换右侧 Tab。
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-ship".into()),
        vec![item_todo("todo-ship", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let unbind =
        ui::right_panel::prompt::frame::prompt_todo_unbind_rect(geo.view.right_panel, &state)
            .expect("unbind rect");
    click(&mut state, &geo, unbind.x, unbind.y);
    assert_eq!(
        update::current_editing_page_todo_binding(&state),
        None,
        "点击解绑钮后当前页绑定必须清空"
    );
    assert_eq!(state.right_tab, RightTab::Prompt, "解绑不切换右侧 Tab");
    assert!(
        state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetPromptPageTodoBinding { binding: None, .. })),
        "已保存页解绑必须发出落库 Effect"
    );
    assert!(
        ui::right_panel::prompt::frame::prompt_todo_unbind_rect(geo.view.right_panel, &state)
            .is_none(),
        "解绑后底部 Todo 栏消失"
    );

    // 2. 折叠态点击 `[✕]` 同样立即解绑。
    let (mut collapsed_state, collapsed_geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-ship".into()),
        vec![item_todo("todo-ship", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    update::toggle_prompt_todo_collapsed(&mut collapsed_state);
    let collapsed_unbind = ui::right_panel::prompt::frame::prompt_todo_unbind_rect(
        collapsed_geo.view.right_panel,
        &collapsed_state,
    )
    .expect("collapsed unbind rect");
    click(
        &mut collapsed_state,
        &collapsed_geo,
        collapsed_unbind.x,
        collapsed_unbind.y,
    );
    assert_eq!(
        update::current_editing_page_todo_binding(&collapsed_state),
        None
    );

    // 3. 失效绑定态（Missing）隐藏 `[↗]`，但 `[✕]` 仍可点击解绑。
    let (mut missing_state, missing_geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-gone".into()),
        vec![item_todo("todo-real", "Real", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 24),
    );
    assert!(
        ui::right_panel::prompt::frame::prompt_todo_jump_rect(
            missing_geo.view.right_panel,
            &missing_state
        )
        .is_none()
    );
    let missing_unbind = ui::right_panel::prompt::frame::prompt_todo_unbind_rect(
        missing_geo.view.right_panel,
        &missing_state,
    )
    .expect("missing unbind rect");
    click(
        &mut missing_state,
        &missing_geo,
        missing_unbind.x,
        missing_unbind.y,
    );
    assert_eq!(
        update::current_editing_page_todo_binding(&missing_state),
        None
    );
}

#[test]
fn rightmost_inner_column_reaches_body_while_scrollbar_column_stays_isolated() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-rightmost".into()),
        vec![item_todo(
            "todo-rightmost",
            "Rightmost hit test",
            TodoStatus::Todo,
        )],
        Rect::new(0, 0, 120, 30),
    );
    let split = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state);
    let divider = split.todo_divider.expect("todo divider");
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    assert_eq!(body.width, divider.width);
    assert_eq!(body.right(), divider.right());

    // 无滚动条时最右内列仍落在正文行内（可开始拖选），且不跳转。
    let rightmost_col = divider.right() - 1;
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Moved,
        rightmost_col,
        body.y,
    );
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, rightmost_col, body.y),
        None,
        "正文悬停不显示 tooltip"
    );

    click(&mut state, &geo, rightmost_col, body.y);
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert!(state.prompt_todo_selection.is_some());
    mouse_up(&mut state, &geo, rightmost_col, body.y);

    // 溢出出现滚动条时，滚动条列不得触发正文拖选，也不穿透跳转。
    let (mut ov_state, ov_geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-overflow".into()),
        overflow_group_todos("tgrp-overflow", "ov", 8),
        Rect::new(0, 0, 120, 14),
    );
    let bar =
        ui::right_panel::prompt::frame::prompt_todo_scrollbar(ov_geo.view.right_panel, &ov_state)
            .expect("overflow scrollbar");
    let ov_body =
        ui::right_panel::prompt::frame::prompt_todo_body_rect(ov_geo.view.right_panel, &ov_state)
            .expect("overflow body");
    assert_eq!(ov_body.right(), bar.track.x);

    send_mouse(
        &mut ov_state,
        &ov_geo,
        MouseEventKind::Moved,
        bar.track.x,
        ov_body.y,
    );
    assert_eq!(
        ui::tooltip::target_at(
            &ov_geo.view,
            &ov_state,
            ov_geo.screen,
            bar.track.x,
            ov_body.y
        ),
        None,
        "滚动条列不触发 tooltip"
    );
    click(&mut ov_state, &ov_geo, bar.track.x, ov_body.y);
    assert_eq!(ov_state.right_tab, RightTab::Prompt);
    assert!(ov_state.prompt_todo_selection.is_none());
}

#[test]
fn wheel_over_bound_todo_bar_scrolls_independently() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-tall".into()),
        overflow_group_todos("tgrp-tall", "m", 8),
        Rect::new(0, 0, 120, 14),
    );
    state
        .prompt
        .set_text("line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10");
    let before_prompt_scroll = state.prompt.scroll();

    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        body.x + 1,
        body.y,
    );
    assert!(state.prompt_owner().prompt_panel.todo_scroll > 0);
    assert_eq!(
        state.prompt.scroll(),
        before_prompt_scroll,
        "不穿透滚动上方编辑器"
    );
}

#[test]
fn wheel_on_collapsed_divider_swallows_event_without_mutating_todo_scroll() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-collapsed".into()),
        overflow_group_todos("tgrp-collapsed", "mc", 8),
        Rect::new(0, 0, 120, 14),
    );
    state
        .prompt
        .set_text("line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10");
    let before_prompt_scroll = state.prompt.scroll();

    // 折叠底部 Todo 栏，仅保留 1 行分割线。
    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    assert!(state.prompt_owner().prompt_panel.todo_collapsed);
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 0);

    let divider = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state)
        .todo_divider
        .expect("collapsed divider");
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        divider.x + 1,
        divider.y,
    );
    assert_eq!(
        state.prompt_owner().prompt_panel.todo_scroll,
        0,
        "折叠态下滚轮不得暗中修改 todo_scroll"
    );
    assert_eq!(
        state.prompt.scroll(),
        before_prompt_scroll,
        "折叠态分割线仍吞掉滚轮，不穿透滚动上方编辑器"
    );
}

#[test]
fn horizontal_wheel_over_todo_bar_or_recent_drawer_preserves_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-hwheel".into()),
        vec![item_todo("todo-hwheel", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("Ship"));

    // 1. 悬停底部 Todo 栏触发横向滚轮不得穿透清选区。
    for kind in [MouseEventKind::ScrollLeft, MouseEventKind::ScrollRight] {
        wheel(&mut state, &geo, kind, text_x + 1, body_y);
        assert_eq!(
            todo_copied(&state, &geo).as_deref(),
            Some("Ship"),
            "Todo 栏横向滚轮不得误清选区"
        );
    }

    // 2. 展开 Recent 抽屉并保持底部 Todo 栏选区，在 Recent 抽屉触发横向滚轮同样不得误清选区。
    update::toggle_prompt_recent(&mut state);
    assert!(ui::right_panel::prompt::frame::prompt_recent_visible(
        geo.view.right_panel,
        &state
    ));
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let recent_rect = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state)
        .recent_text
        .expect("recent text rect");
    for kind in [MouseEventKind::ScrollLeft, MouseEventKind::ScrollRight] {
        wheel(&mut state, &geo, kind, recent_rect.x + 1, recent_rect.y);
        assert_eq!(
            todo_copied(&state, &geo).as_deref(),
            Some("Ship"),
            "Recent 抽屉横向滚轮不得误清选区"
        );
    }
}
