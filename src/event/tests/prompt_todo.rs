//! Prompt 底部固定 Todo 栏鼠标点击与滚轮事件测试：折叠按钮、整体跳转与独立滚动。

use super::test_support::*;
use super::*;
use crate::app::effects::Effect;
use crate::app::state::RightTab;
use crate::db::PromptTodoBinding;
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};

fn click(state: &mut AppState, geo: &crate::event::session::Geometry, column: u16, row: u16) {
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), column, row),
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

#[test]
fn clicking_collapse_toggles_bar_and_clicking_anywhere_in_body_jumps_without_toggling_status() {
    let mut t1 = TodoRecord::new_on(
        "2026-11-18",
        "Ship feature",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    t1.id = "todo-ship".into();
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

    // 1. 点击 `[▼]` 折叠按钮 -> 收起内容，仅保留 1 行分割线贴底；再点击 `[▲]` -> 恢复展开。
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

    // 2. 点击左侧 `[ ]` 状态图标列：禁止切换状态，统一跳转到 Todo 标签页并选中目标。
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    click(&mut state, &geo, body.x + 1, body.y);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. })),
        "底部栏禁止点击切换 Todo 状态"
    );
    assert_eq!(state.right_tab, RightTab::Todo);
    assert_eq!(state.todo.selected_date(), "2026-11-17");
    assert_eq!(
        state.todo.selected_item().map(|r| r.id.as_str()),
        Some("todo-yest")
    );
    assert_eq!(
        state.todo.selected_item().map(|r| r.status),
        Some(TodoStatus::Todo)
    );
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
fn non_overflowing_todo_bar_hover_and_click_reach_rightmost_inner_column_while_scrollbar_column_stays_isolated()
 {
    let mut item = TodoRecord::new_on(
        "2026-11-18",
        "Rightmost hit test",
        TodoStatus::Todo,
        TodoPriority::P1,
        0,
    );
    item.id = "todo-rightmost".into();

    let (mut state, geo) = bound_prompt_state(
        PromptTodoBinding::Item("todo-rightmost".into()),
        vec![item],
        Rect::new(0, 0, 120, 30),
    );
    let split = ui::right_panel::prompt::frame::prompt_split(geo.view.right_panel, &state);
    let divider = split.todo_divider.expect("todo divider");
    let body = ui::right_panel::prompt::frame::prompt_todo_body_rect(geo.view.right_panel, &state)
        .expect("body rect");
    assert_eq!(body.width, divider.width);
    assert_eq!(body.right(), divider.right());

    let rightmost_col = divider.right() - 1;
    let config = desktop_config();
    let mut sessions = HashMap::new();
    let mut dirty = false;
    handle_terminal_event(
        mouse(MouseEventKind::Moved, rightmost_col, body.y),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(
        state.prompt_todo_hover,
        Some(crate::app::state::PromptTodoHover::Body),
        "无滚动条时最右内列悬停必须命中 Body"
    );

    click(&mut state, &geo, rightmost_col, body.y);
    assert_eq!(state.right_tab, RightTab::Todo);
    assert_eq!(
        state.todo.selected_item().map(|r| r.id.as_str()),
        Some("todo-rightmost")
    );

    // 溢出出现滚动条时，滚动条列不得触发 Body 悬停或跳转。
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

    handle_terminal_event(
        mouse(MouseEventKind::Moved, bar.track.x, ov_body.y),
        &mut ov_state,
        &mut sessions,
        &ov_geo,
        &config,
        &mut ui::RenderCache::default(),
        &mut dirty,
    );
    assert_eq!(ov_state.prompt_todo_hover, None);
    click(&mut ov_state, &ov_geo, bar.track.x, ov_body.y);
    assert_eq!(ov_state.right_tab, RightTab::Prompt);
}
