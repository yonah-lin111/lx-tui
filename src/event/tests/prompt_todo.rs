//! Prompt 底部固定 Todo 栏鼠标/键盘事件测试：折叠与跳转按钮、正文拖选复制、`Ctrl/Cmd+C` 与 `Esc`。

use super::test_support::*;
use super::*;
use crate::app::effects::Effect;
use crate::app::state::RightTab;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

fn click(state: &mut AppState, geo: &crate::event::session::Geometry, column: u16, row: u16) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Down(MouseButton::Left),
        column,
        row,
    );
}

fn send_mouse(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(kind, column, row),
        state,
        &mut sessions,
        geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

fn drag(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    from: (u16, u16),
    to: (u16, u16),
) {
    click(state, geo, from.0, from.1);
    send_mouse(
        state,
        geo,
        MouseEventKind::Drag(MouseButton::Left),
        to.0,
        to.1,
    );
    send_mouse(
        state,
        geo,
        MouseEventKind::Up(MouseButton::Left),
        to.0,
        to.1,
    );
}

fn press_key(state: &mut AppState, geo: &crate::event::session::Geometry, key: KeyEvent) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        TerminalEvent::Key(key),
        state,
        &mut sessions,
        geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
}

fn wheel(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    kind: MouseEventKind,
    column: u16,
    row: u16,
) {
    send_mouse(state, geo, kind, column, row);
}

fn bound_prompt_state(
    binding: PromptTodoBinding,
    todos: Vec<TodoRecord>,
    screen: Rect,
) -> (AppState, crate::event::session::Geometry) {
    let mut state = paged_prompt_state();
    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    state.todo.replace(todos);
    assert!(update::set_current_page_todo_binding(
        &mut state,
        Some(binding)
    ));
    state.effects.clear();
    let config = desktop_config();
    let geo = geometry(&state, &config, screen);
    update::resize_panes(&mut state, &geo.rects);
    (state, geo)
}

/// Todo 正文某一行的屏幕几何：`(文本起始列, 行号)`。
fn text_origin(state: &AppState, geo: &crate::event::session::Geometry, row: usize) -> (u16, u16) {
    use crate::app::prompt::geometry::{BoundTodoRow, PROMPT_TODO_GROUP_BRANCH_WIDTH};
    use crate::ui::right_panel::prompt::{frame, todo_bar};

    let panel = geo.view.right_panel;
    let split = frame::prompt_split(panel, state);
    let divider = split.todo_divider.expect("todo divider");
    let area = split.todo_text.expect("todo text area");
    let (_, layout) = frame::bound_todo_for_panel(panel, state).expect("bound todo layout");
    let paint = todo_bar::paint_area(divider, area, layout.rows.len(), split.todo_visible_rows);
    let block_x = todo_bar::todo_block_start_x(paint, &layout.rows);
    let prefix = match layout.rows.get(row) {
        Some(BoundTodoRow::Item { grouped, .. }) if *grouped => PROMPT_TODO_GROUP_BRANCH_WIDTH,
        _ => 0,
    };
    let screen_row =
        paint.y + u16::try_from(row - state.prompt_owner().prompt_panel.todo_scroll).unwrap();
    (block_x + prefix, screen_row)
}

fn item_todo(id: &str, text: &str, status: TodoStatus) -> TodoRecord {
    let mut record = TodoRecord::new_on("2026-11-18", text, status, TodoPriority::P1, 0);
    record.id = id.into();
    record
}

fn copied_message(text: &str) -> String {
    crate::ui::text::toast_copied(text)
}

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
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        text_x,
        body_y,
    );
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

    // 两个按钮之间的 1 列横线属于分割线，不触发任何按钮 tooltip。
    let gap_x = collapse.x - 1;
    send_mouse(&mut state, &geo, MouseEventKind::Moved, gap_x, collapse.y);
    assert_eq!(
        ui::tooltip::target_at(&geo.view, &state, geo.screen, gap_x, collapse.y),
        None,
        "按钮间隙不触发 tooltip"
    );
}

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

    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Drag(MouseButton::Left),
        text_x + 3,
        body_y,
    );
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(crate::app::prompt::TodoBarSelection::is_dragging)
    );

    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        text_x + 3,
        body_y,
    );
    assert!(
        state.toast.is_none(),
        "松开鼠标只结束拖拽并保留高亮，不得自动复制"
    );

    let panel = geo.view.right_panel;
    assert_eq!(
        ui::right_panel::prompt::frame::prompt_todo_copy_text(panel, &state).as_deref(),
        Some("Ship")
    );
    let selection = state
        .prompt_todo_selection
        .as_ref()
        .expect("selection kept after mouse up");
    assert!(!selection.is_dragging(), "松开后退出拖拽态");
    assert!(selection.range().is_some());

    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    );
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(
        toast.anchor,
        Some(state.prompt.id()),
        "复制 toast 必须锚定到右侧面板"
    );
    assert_eq!(
        toast.title.as_deref(),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert_eq!(toast.message, copied_message("Ship"));
    assert!(
        state.prompt_todo_selection.is_some(),
        "Ctrl+C 复制后保留高亮"
    );
}

#[test]
fn drag_across_group_tree_excludes_connectors_from_copied_text() {
    let mut first = TodoRecord::new_on(
        "2026-11-18",
        "Step one\ncont",
        TodoStatus::Todo,
        TodoPriority::P2,
        0,
    )
    .with_group_id(Some("tgrp-copy".into()));
    first.id = "m-1".into();
    let mut second =
        TodoRecord::new_on("2026-11-18", "Done", TodoStatus::Todo, TodoPriority::P2, 1)
            .with_group_id(Some("tgrp-copy".into()));
    second.id = "m-2".into();

    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-copy".into()),
        vec![first, second],
        Rect::new(0, 0, 120, 30),
    );
    let (row0_x, row0_y) = text_origin(&state, &geo, 0);
    let (row2_x, row2_y) = text_origin(&state, &geo, 2);
    // rows: 0=Step one, 1=cont（软折行）, 2=Done。整体拖选三行。
    drag(&mut state, &geo, (row0_x, row0_y), (row2_x + 3, row2_y));

    assert!(state.toast.is_none(), "松开鼠标不自动复制");
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
    assert_eq!(
        ui::right_panel::prompt::frame::prompt_todo_copy_text(geo.view.right_panel, &state)
            .as_deref(),
        Some("Step one\ncont\nDone"),
        "连接符 `┌─ / │ / └─` 与缩进不进入复制文本，硬换行保留"
    );
    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    );
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(toast.anchor, Some(state.prompt.id()));
    assert_eq!(toast.message, copied_message("Step one\ncont\nDone"));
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
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
    assert_eq!(
        ui::right_panel::prompt::frame::prompt_todo_copy_text(geo.view.right_panel, &state)
            .as_deref(),
        Some(text),
        "同一条目的软折行续行直接拼接，不插多余换行"
    );
    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
    );
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(toast.message, copied_message(text));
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
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
    assert_eq!(
        ui::right_panel::prompt::frame::prompt_todo_copy_text(geo.view.right_panel, &state)
            .as_deref(),
        Some("修复")
    );
    press_key(
        &mut state,
        &geo,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
    );
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(toast.message, copied_message("修复"));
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
    // 尚未拖动出范围时按 Esc 不应消费按键，但应清理空锚点。
    assert!(!update::has_visible_selection(&state));
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        text_x,
        body_y,
    );
    assert!(state.prompt_todo_selection.is_none());
    assert!(state.toast.is_none(), "单击不复制");
    assert_eq!(state.right_tab, RightTab::Prompt, "单击不跳转");
}

#[test]
fn ctrl_and_cmd_c_copy_active_selection_and_esc_clears_it() {
    for (key, _label) in [
        (
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            "ctrl",
        ),
        (
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER),
            "cmd",
        ),
    ] {
        let (mut state, geo) = bound_prompt_state(
            PromptTodoBinding::Item("todo-key".into()),
            vec![item_todo("todo-key", "Ship feature", TodoStatus::Todo)],
            Rect::new(0, 0, 120, 30),
        );
        let pane = state.active_tab().layout.focus();
        update::focus_pane(&mut state, pane);
        assert!(
            !state.prompt_focused(),
            "拖选前焦点位于主区窗格（如 Terminal）"
        );
        let (text_x, body_y) = text_origin(&state, &geo, 0);
        drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
        assert!(
            state.prompt_focused(),
            "从非 Prompt 焦点起手拖选 Todo 栏应自动聚焦 Prompt"
        );
        assert!(state.toast.is_none(), "松开鼠标不自动复制");

        press_key(&mut state, &geo, key);
        let toast = state.toast.as_ref().expect("copy toast");
        assert_eq!(toast.message, copied_message("Ship"));
        assert_eq!(toast.anchor, Some(state.prompt.id()));
        assert!(
            state.prompt_todo_selection.is_some(),
            "键盘复制后选区保持可见"
        );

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

    // 1. 拖选 Todo 正文并松开后保留高亮（!is_dragging），随后拖选 Prompt 正文不得被劫持。
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
    let main = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    drag(&mut state, &geo, (main.x, main.y), (main.x + 4, main.y));
    assert!(state.prompt_todo_selection.is_none());
    assert_eq!(
        update::prompt_selection_text(&state).as_deref(),
        Some("hello")
    );

    // 2. 再次拖选 Todo 正文并保留高亮，随后拖选 Terminal 窗格不得被劫持。
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(state.prompt_todo_selection.is_some());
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

    // 3. 鼠标上报模式终端：即使直接发 Drag / Up 也不得被已结束的 Todo 选区拦截。
    state
        .pane_mut_anywhere(pane)
        .expect("terminal pane")
        .terminal
        .feed(b"\x1b[?1000h\x1b[?1002h\x1b[?1006h");
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );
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
    assert!(dirty, "鼠标上报终端收到 Up 应正常处理而非被静默吞掉");
    assert!(state.toast.is_none());

    // 4. 保留高亮时点击 `[↗]` 正常跳转并清选区，不被劫持。
    let jump = ui::right_panel::prompt::frame::prompt_todo_jump_rect(geo.view.right_panel, &state)
        .expect("jump rect");
    click(&mut state, &geo, jump.x, jump.y);
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        jump.x,
        jump.y,
    );
    assert_eq!(state.right_tab, RightTab::Todo);
    assert!(state.prompt_todo_selection.is_none());

    // 5. 切回 Prompt，保留高亮时点击 `[▼]` 正常折叠并清选区，不被劫持。
    assert!(update::select_right_tab(&mut state, RightTab::Prompt));
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        collapse.x,
        collapse.y,
    );
    assert!(state.prompt_owner().prompt_panel.todo_collapsed);
    assert!(state.prompt_todo_selection.is_none());
}

#[test]
fn clicking_divider_clears_kept_selection_while_scrollbar_drag_keeps_it() {
    let mut todos = Vec::new();
    for idx in 0..8 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Member {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-scroll-sel".into()));
        r.id = format!("ms-{idx}");
        todos.push(r);
    }
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-scroll-sel".into()),
        todos,
        Rect::new(0, 0, 120, 14),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 5, body_y));
    assert!(
        state
            .prompt_todo_selection
            .as_ref()
            .is_some_and(|sel| !sel.is_dragging())
    );

    // 拖滚动条 thumb 必须滚动列表而不被 Todo 选区劫持，且保留选区。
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
    assert!(state.toast.is_none());

    // 点滚动条轨道跳转到顶部同样保留选区。
    click(&mut state, &geo, bar.track.x, bar.track.y);
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        bar.track.x,
        bar.track.y,
    );
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 0);
    assert!(state.prompt_todo_selection.is_some(), "轨道点击保留选区");

    // 点击分割线非按钮处（如标题位置）清除残留选区。
    let split = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state);
    let divider = split.todo_divider.expect("todo divider");
    click(&mut state, &geo, divider.x + 2, divider.y);
    assert!(
        state.prompt_todo_selection.is_none(),
        "点击分割线非正文区应清除残留选区"
    );
}

#[test]
fn undragged_press_in_todo_bar_does_not_consume_escape() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-esc".into()),
        vec![item_todo("todo-esc", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    click(&mut state, &geo, text_x, body_y);
    assert!(state.prompt_todo_selection.is_some());
    assert!(!update::escape_clear_selection(&mut state));
    assert!(
        state.prompt_todo_selection.is_none(),
        "未拖出范围的空锚点在 Esc 时被顺带清理但不消费 Esc"
    );
}

#[test]
fn collapsing_or_switching_prompt_mode_clears_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-clear".into()),
        vec![item_todo("todo-clear", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(state.prompt_todo_selection.is_some());

    let collapse =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("collapse rect");
    click(&mut state, &geo, collapse.x, collapse.y);
    assert!(
        state.prompt_todo_selection.is_none(),
        "折叠 Todo 栏必须清空选区"
    );

    // 展开后重新选区，再切换 Prompt 视图模式。
    let expand =
        ui::right_panel::prompt::frame::prompt_todo_collapse_rect(geo.view.right_panel, &state)
            .expect("expand rect");
    click(&mut state, &geo, expand.x, expand.y);
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(state.prompt_todo_selection.is_some());

    update::toggle_prompt_panel_mode(&mut state);
    assert!(
        state.prompt_todo_selection.is_none(),
        "切换视图模式必须清空选区"
    );
}

#[test]
fn clicking_outside_the_bar_clears_selection() {
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-outside".into()),
        vec![item_todo("todo-outside", "Ship feature", TodoStatus::Todo)],
        Rect::new(0, 0, 120, 30),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    drag(&mut state, &geo, (text_x, body_y), (text_x + 3, body_y));
    assert!(state.prompt_todo_selection.is_some());

    // 点击上方编辑器正文：清空 Todo 选区。
    let main = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    click(&mut state, &geo, main.x + 1, main.y);
    assert!(state.prompt_todo_selection.is_none());
}

#[test]
fn wheel_over_bound_todo_bar_scrolls_independently() {
    let mut todos = Vec::new();
    for idx in 0..8 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Member {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-tall".into()));
        r.id = format!("m-{idx}");
        todos.push(r);
    }
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-tall".into()),
        todos,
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
    let mut todos = Vec::new();
    for idx in 0..8 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Member {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-collapsed".into()));
        r.id = format!("mc-{idx}");
        todos.push(r);
    }
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-collapsed".into()),
        todos,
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
fn pane_content_inner_excludes_bottom_todo_bar_rect() {
    let mut todos = Vec::new();
    for idx in 0..6 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Step {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-bounds".into()));
        r.id = format!("b-{idx}");
        todos.push(r);
    }
    let (state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-bounds".into()),
        todos,
        Rect::new(0, 0, 120, 20),
    );

    let split = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state);
    let divider = split.todo_divider.expect("todo divider");
    let content = crate::event::mouse::hit::pane_content_inner(
        &state,
        &geo.view,
        state.prompt.id(),
        crate::tiling::pane_inner_rect(geo.view.right_panel),
    );
    assert_eq!(content, split.main);
    assert!(
        content.bottom() <= divider.y,
        "交互内容区 bottom ({}) 不得越界进入底部 Todo 栏 ({})",
        content.bottom(),
        divider.y
    );
}

#[test]
fn mouse_click_switches_add_todo_chooser_top_tabs() {
    use crate::app::markdown::TodoChooserTab;
    use crate::app::update;
    use crate::db::{PromptPageRecord, PromptRecord};
    use std::path::PathBuf;

    let mut state = demo_terminal();
    let ws_path = PathBuf::from("/tmp/prompt-todo-tab-ws");
    state.workspaces[0].cwd = Some(ws_path.clone());
    state.workspaces[0].git = None;
    let today = state.todo.today_date().to_string();
    let mut ws_todo = TodoRecord::new_on(
        &today,
        "Workspace Task",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    )
    .with_workspace_key(ws_path.to_string_lossy().as_ref());
    ws_todo.id = "ws-tab-1".into();
    let mut global_todo =
        TodoRecord::new_on(&today, "Global Task", TodoStatus::Todo, TodoPriority::P1, 0);
    global_todo.id = "gl-tab-1".into();
    update::apply_todo_list(&mut state, vec![ws_todo, global_todo]);

    let prompt_id = 51;
    let page_id = 510;
    update::apply_prompt_tree(
        &mut state,
        0,
        &ws_path,
        Vec::new(),
        vec![PromptRecord {
            id: prompt_id,
            folder_id: None,
            name: "TabTest".into(),
            content: String::new(),
            active_page_id: Some(page_id),
            pages: vec![PromptPageRecord {
                id: page_id,
                position: 0,
                name: "Page 1".into(),
                content: String::new(),
                updated_at: 0,
                todo_binding: None,
            }],
        }],
    );
    assert!(update::edit_prompt_item(&mut state, 0, prompt_id));
    update::focus_prompt(&mut state);
    for ch in "/addTodo".chars() {
        update::apply_editor(
            &mut state,
            crate::app::actions::EditorCommand::InsertChar(ch),
        );
    }
    update::apply_editor(&mut state, crate::app::actions::EditorCommand::Newline);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Workspace)
    );

    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 24));
    let area = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    let layout = ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash layout");
    assert_eq!(layout.tabs.len(), 2);

    let global_tab = layout.tabs[1].rect;
    click(&mut state, &geo, global_tab.x + 1, global_tab.y);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Global)
    );
    assert!(
        state
            .prompt
            .slash_panel()
            .expect("panel")
            .items()
            .iter()
            .any(|item| item.label().contains("Global Task"))
    );

    let layout = ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash layout");
    let ws_tab = layout.tabs[0].rect;
    click(&mut state, &geo, ws_tab.x + 1, ws_tab.y);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Workspace)
    );
    assert!(
        state
            .prompt
            .slash_panel()
            .expect("panel")
            .items()
            .iter()
            .any(|item| item.label().contains("Workspace Task"))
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
    send_mouse(
        &mut state,
        &geo,
        MouseEventKind::Up(MouseButton::Left),
        rightmost_col,
        body.y,
    );

    // 溢出出现滚动条时，滚动条列不得触发正文拖选，也不穿透跳转。
    let mut todos = Vec::new();
    for idx in 0..8 {
        let mut r = TodoRecord::new_on(
            "2026-11-18",
            format!("Member {idx}"),
            TodoStatus::Todo,
            TodoPriority::P1,
            idx,
        )
        .with_group_id(Some("tgrp-overflow".into()));
        r.id = format!("ov-{idx}");
        todos.push(r);
    }
    let (mut ov_state, ov_geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-overflow".into()),
        todos,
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

fn mouse_drag(state: &mut AppState, geo: &crate::event::session::Geometry, column: u16, row: u16) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Drag(MouseButton::Left),
        column,
        row,
    );
}

fn mouse_up(state: &mut AppState, geo: &crate::event::session::Geometry, column: u16, row: u16) {
    send_mouse(
        state,
        geo,
        MouseEventKind::Up(MouseButton::Left),
        column,
        row,
    );
}

fn grouped_todo(id: &str, text: &str, pos: i64, group_id: &str) -> TodoRecord {
    let mut record =
        TodoRecord::new_on("2026-11-18", text, TodoStatus::Todo, TodoPriority::P1, pos)
            .with_group_id(Some(group_id.into()));
    record.id = id.into();
    record
}

fn multi_click_down(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    clicks: u8,
    column: u16,
    row: u16,
) {
    for _ in 1..clicks {
        click(state, geo, column, row);
        mouse_up(state, geo, column, row);
    }
    click(state, geo, column, row);
}

fn multi_click(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    clicks: u8,
    column: u16,
    row: u16,
) {
    multi_click_down(state, geo, clicks, column, row);
    mouse_up(state, geo, column, row);
}

fn todo_copied(state: &AppState, geo: &crate::event::session::Geometry) -> Option<String> {
    ui::right_panel::prompt::frame::prompt_todo_copy_text(geo.view.right_panel, state)
}

fn assert_copy_shortcut_toast_and_highlight(
    state: &mut AppState,
    geo: &crate::event::session::Geometry,
    key: KeyEvent,
    expected: &str,
) {
    state.toast = None;
    press_key(state, geo, key);
    let toast = state.toast.as_ref().expect("copy toast");
    assert_eq!(toast.anchor, Some(state.prompt.id()));
    assert_eq!(
        toast.title.as_deref(),
        Some(crate::ui::text::TOAST_CLIPBOARD_TITLE)
    );
    assert_eq!(toast.message, copied_message(expected));
    assert!(
        state.prompt_todo_selection.is_some(),
        "复制后保留 Todo 高亮"
    );
}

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

    // 3. 双击树形连接符（`┌─ `）或右侧空白边距不得留下任何选区。
    let connector_x = r0_x - crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH;
    for (col, label) in [(connector_x, "connector"), (r0_x + 23, "right margin")] {
        state.selection_click = None;
        multi_click(&mut state, &geo, 2, col, r0_y);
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

    let conn_x = g0_x - crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH;
    multi_click(&mut gstate, &ggeo, 3, conn_x, g0_y);
    assert!(gstate.prompt_todo_selection.is_none());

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

    // 点击 Todo 栏之外清除保留的高亮。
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
    let todos = (0..8)
        .map(|idx| {
            grouped_todo(
                &format!("wd-{idx}"),
                &format!("Member {idx}"),
                idx,
                "tgrp-wheel-drag",
            )
        })
        .collect();
    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-wheel-drag".into()),
        todos,
        Rect::new(0, 0, 120, 14),
    );
    let (text_x, body_y) = text_origin(&state, &geo, 0);
    let (visible, _) =
        ui::right_panel::prompt::frame::prompt_todo_metrics(geo.view.right_panel, &state)
            .expect("metrics");
    let bottom_y = body_y + u16::try_from(visible - 1).unwrap_or(0);

    // 1. 字符拖选期间滚轮下滚，选区延伸到新滚入视口的条目行。
    click(&mut state, &geo, text_x, body_y);
    mouse_drag(&mut state, &geo, text_x + 3, bottom_y);
    wheel(
        &mut state,
        &geo,
        MouseEventKind::ScrollDown,
        text_x + 3,
        bottom_y,
    );
    assert_eq!(state.prompt_owner().prompt_panel.todo_scroll, 1);
    mouse_up(&mut state, &geo, text_x + 3, bottom_y);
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
