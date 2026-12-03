//! Prompt 底部固定 Todo 栏单字拖选、保留高亮、复制快捷键（含 recent 抽屉同屏）与清除规则测试。

use super::*;
use crate::app::state::RightTab;

#[test]
fn drag_on_single_line_keeps_highlight_until_ctrl_c_copies_with_right_panel_toast() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-copy".into()),
        vec![item_todo("todo-copy", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let pane = state.active_tab().layout.focus();
    update::focus_pane(&mut state, pane);
    assert!(!state.prompt_focused(), "初始焦点在窗格，Prompt 未聚焦");
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    click(&mut state, &geo, text_x, body_y);
    assert!(state.prompt_focused(), "按下 Todo 正文应聚焦 Prompt");
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(crate::app::prompt::TodoBarSelection::is_dragging)
    );

    mouse_drag(&mut state, &geo, text_x + 3, body_y);
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(crate::app::prompt::TodoBarSelection::is_dragging)
    );

    mouse_up(&mut state, &geo, text_x + 3, body_y);
    assert!(
        state.toast.is_none(),
        "松开鼠标只结束拖拽并保留高亮，不得自动复制"
    );
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("Ship"));
    let selection = state
        .prompt_todo_selection
        .as_ref()
        .expect("selection kept after mouse up");
    assert!(!selection.is_dragging(), "松开后退出拖拽态");
    assert!(selection.range().is_some());

    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        "Ship",
    );
}

#[test]
fn drag_across_group_tree_excludes_connectors_from_copied_text() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-copy".into()),
        vec![
            grouped_todo("m-1", "Step one\ncont", 0, "tgrp-copy"),
            grouped_todo("m-2", "Done", 1, "tgrp-copy"),
        ],
        Rect::new(0, 0, 120, 30),
    );
    let (row0_x, row0_y) = text_origin(&state, &geo, 0);
    let (row2_x, row2_y) = text_origin(&state, &geo, 2);
    drag(&mut state, &geo, (row0_x, row0_y), (row2_x + 3, row2_y));

    assert!(state.toast.is_none(), "松开鼠标不自动复制");
    assert_eq!(
        todo_copied(&state, &geo).as_deref(),
        Some("Step one\ncont\nDone"),
        "连接符 `│ / └─`、`P(n)` 徽标与缩进不进入复制文本，硬换行保留"
    );
    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        "Step one\ncont\nDone",
    );

    // 从首条 P1 徽标列拖到末行正文，以及在子项 `└─ P1` 前缀内拖选，均不得把徽标或连接符混入复制文本。
    let badge_x = row0_x - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    drag(&mut state, &geo, (badge_x, row0_y), (row2_x + 3, row2_y));
    assert_eq!(
        todo_copied(&state, &geo).as_deref(),
        Some("Step one\ncont\nDone")
    );
    let child_prefix_x = row2_x
        - crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH
        - crate::app::prompt::geometry::PROMPT_TODO_PRIORITY_WIDTH;
    drag(
        &mut state,
        &geo,
        (child_prefix_x, row2_y),
        (row2_x - 1, row2_y),
    );
    assert!(
        todo_copied(&state, &geo).is_none(),
        "仅在树形符与 P(n) 徽标列内拖选不得产生文本选区"
    );
}

#[test]
fn drag_across_soft_wrapped_rows_joins_without_newline() {
    let text = "abcdefghijklmnopqrstuvwxyz01234567";
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-wrap".into()),
        vec![item_todo("todo-wrap", text, TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (row0_x, row0_y) = text_origin(&state, &geo, 0);
    let (row1_x, row1_y) = text_origin(&state, &geo, 1);
    drag(&mut state, &geo, (row0_x, row0_y), (row1_x + 7, row1_y));
    assert!(state.toast.is_none());
    assert_eq!(
        todo_copied(&state, &geo).as_deref(),
        Some(text),
        "同一条目的软折行续行直接拼接，不插多余换行"
    );
    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        text,
    );
}

#[test]
fn drag_across_cjk_wide_chars_copies_whole_glyphs() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-cjk".into()),
        vec![item_todo("todo-cjk", "修复中文", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    // 拖到 `复` 的右侧续格：吸附回字符起始列，绝不切半个字。
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(state.toast.is_none());
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("修复"));
    assert_copy_shortcut_toast_and_highlight(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
        "修复",
    );
}

#[test]
fn single_click_clears_selection_without_copying() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-click".into()),
        vec![item_todo("todo-click", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    click(&mut state, &geo, text_x, body_y);
    assert!(state.prompt_focused());
    assert!(!update::has_visible_selection(&state));
    mouse_up(&mut state, &geo, text_x, body_y);
    assert!(state.prompt_todo_selection.is_none());
    assert!(state.toast.is_none(), "单击不复制");
    assert_eq!(state.right_tab, RightTab::Prompt, "单击不跳转");
}

#[test]
fn ctrl_and_cmd_c_copy_active_selection_and_esc_clears_it() {
    for key in [
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
    ] {
        let (mut state, geo) = bound_prompt_state(
            PromptTodoBinding::Item("todo-key".into()),
            vec![item_todo("todo-key", "Ship feature", TodoStatus::Todo)],
            Rect::new(0, 0, 120, 30),
        );
        let pane = state.active_tab().layout.focus();
        update::focus_pane(&mut state, pane);
        assert!(!state.prompt_focused(), "拖选前焦点位于主区窗格");
        let (text_x, body_y) = text_origin(&state, &geo, 0);
        drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
        assert!(state.prompt_focused(), "拖选 Todo 栏应自动聚焦 Prompt");
        assert!(state.toast.is_none(), "松开鼠标不自动复制");

        assert_copy_shortcut_toast_and_highlight(&mut state, &geo, key, "Ship");

        state.toast = None;
        press_key(
            &mut state,
            &geo,
            KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        );
        assert!(state.prompt_todo_selection.is_none(), "Esc 清除 Todo 选区");
        assert!(state.toast.is_none());
    }
}

#[test]
fn ctrl_and_cmd_c_copy_todo_selection_while_recent_drawer_is_visible() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-recent-copy".into()),
        vec![item_todo(
            "todo-recent-copy",
            "Ship feature",
            TodoStatus::Todo,
        )],
        Rect::new(0, 0, 120, 30),
    );
    update::toggle_prompt_recent(&mut state);
    assert!(
        ui::right_panel::prompt::frame::prompt_recent_visible(geo.view.right_panel, &state),
        "前提：recent 抽屉与底部 Todo 栏同屏可见"
    );

    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert_eq!(todo_copied(&state, &geo).as_deref(), Some("Ship"));

    for key in [
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
    ] {
        assert_copy_shortcut_toast_and_highlight(&mut state, &geo, key, "Ship");
    }

    // 清除选区后，recent 抽屉展开时 Ctrl+C 继续被抽屉吞掉，不复制后方编辑器内容。
    state.toast = None;
    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
    );
    assert!(state.prompt_todo_selection.is_none());
    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    );
    assert!(state.toast.is_none(), "无 Todo 选区时 recent 抽屉吞掉 Copy");
}

#[test]
fn kept_selection_does_not_hijack_buttons_or_other_container_drags() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-no-hijack".into()),
        vec![item_todo(
            "todo-no-hijack",
            "Ship feature",
            TodoStatus::Todo,
        )],
        Rect::new(0, 0, 120, 30),
    );
    state.prompt.set_text("hello prompt");
    let pane = state.active_tab().layout.focus();
    state
        .pane_mut_anywhere(pane)
        .expect("terminal pane")
        .terminal
        .feed(b"terminal output\r\n");

    // 1. 拖选 Todo 正文并保留高亮后，拖选 Prompt 正文不得被劫持。
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let main = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    drag(&mut state, &geo, (main.x, main.y), (main.x + 4, main.y));
    assert!(state.prompt_todo_selection.is_none());
    assert_eq!(
        update::prompt_selection_text(&state).as_deref(),
        Some("hello")
    );

    // 2. 再次保留高亮后，拖选 Terminal 窗格不得被劫持。
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let term_inner = pane_inner(&geo, pane);
    drag(
        &mut state,
        &geo,
        (term_inner.x, term_inner.y),
        (term_inner.x + 7, term_inner.y),
    );
    assert!(state.prompt_todo_selection.is_none());
    assert_eq!(
        update::terminal_selection_text(&state, pane).as_deref(),
        Some("terminal")
    );

    // 3. 鼠标上报模式终端收到 Up 正常处理而非被已结束的 Todo 选区拦截。
    state
        .pane_mut_anywhere(pane)
        .expect("terminal pane")
        .terminal
        .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let mut dirty = false;
    let mut sessions = HashMap::new();
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            term_inner.x + 1,
            term_inner.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &desktop_config(),
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert!(dirty, "鼠标上报终端收到 Up 应正常处理");
    assert!(state.toast.is_none());

    // 4. 保留高亮时点击 `[↗]` 与 `[▼]` 均正常触发并清选区。
    let jump = ui::right_panel::prompt::frame::prompt_todo_jump_rect(geo.view.right_panel, &state)
        .expect("jump rect");
    click(&mut state, &geo, jump.x, jump.y);
    mouse_up(&mut state, &geo, jump.x, jump.y);
    assert_eq!(state.right_tab, RightTab::Todo);
    assert!(state.prompt_todo_selection.is_none());

    assert!(update::select_right_tab(&mut state, RightTab::Prompt));
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    mouse_up(&mut state, &geo, collapse.x, collapse.y);
    assert!(state.prompt_owner().prompt_panel.todo_collapsed);
    assert!(state.prompt_todo_selection.is_none());
}

#[test]
fn clicking_divider_clears_all_selections_while_scrollbar_drag_keeps_todo_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-scroll-sel".into()),
        overflow_group_todos("tgrp-scroll-sel", "ms", 8),
        Rect::new(0, 0, 120, 14),
    );
    state.prompt.set_text("hello prompt");
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 5, body_y));

    // 拖滚动条 thumb 与点轨道均保留 Todo 选区。
    let bar = ui::right_panel::prompt::frame::prompt_todo_scrollbar(geo.view.right_panel, &state)
        .expect("scrollbar");
    drag(
        &mut state,
        &geo,
        (bar.thumb.x, bar.thumb.y),
        (bar.thumb.x, bar.track.bottom() - 1),
    );
    assert!(state.prompt_owner().prompt_panel.todo_scroll > 0);
    assert!(state.prompt_todo_scroll_drag.is_none());
    assert!(state.prompt_todo_selection.is_some(), "滚动条拖拽保留选区");

    click(&mut state, &geo, bar.track.x, bar.track.y);
    mouse_up(&mut state, &geo, bar.track.x, bar.track.y);
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 0);
    assert!(state.prompt_todo_selection.is_some(), "轨道点击保留选区");

    // 点击分割线非按钮处清除 Todo 选区，也清除其他容器（如上方 Prompt 编辑器）的选区。
    let divider = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state)
        .todo_divider
        .expect("todo divider");
    click(&mut state, &geo, divider.x + 2, divider.y);
    assert!(state.prompt_todo_selection.is_none());

    let main = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    drag(&mut state, &geo, (main.x, main.y), (main.x + 4, main.y));
    assert_eq!(
        update::prompt_selection_text(&state).as_deref(),
        Some("hello")
    );
    click(&mut state, &geo, divider.x + 2, divider.y);
    assert_eq!(
        update::prompt_selection_text(&state),
        None,
        "点击 Todo 分割线必须通过 clear_selection 清除他处选区"
    );
}

#[test]
fn undragged_press_collapse_mode_switch_and_outside_click_clear_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-clear".into()),
        vec![item_todo("todo-clear", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);

    // 1. 未拖动空锚点在 Esc 时被清理但不消费 Esc。
    click(&mut state, &geo, text_x, body_y);
    assert!(state.prompt_todo_selection.is_some());
    assert!(!update::escape_clear_selection(&mut state));
    assert!(state.prompt_todo_selection.is_none());

    // 2. 折叠 Todo 栏清空选区。
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    assert!(state.prompt_todo_selection.is_none());

    // 3. 展开重新选区，点击上方编辑器清空选区。
    let expand =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("expand rect");
    click(&mut state, &geo, expand.x, expand.y);
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let main = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    click(&mut state, &geo, main.x + 1, main.y);
    assert!(state.prompt_todo_selection.is_none());

    // 4. 切换 Prompt 视图模式清空选区。
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    update::toggle_prompt_panel_mode(&mut state);
    assert!(state.prompt_todo_selection.is_none());
}
