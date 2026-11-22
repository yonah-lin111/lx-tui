//! Prompt 底部固定 Todo 栏内容边界与 `/addTodo` 二级选择器交互测试。

use super::*;

#[test]
fn pane_content_inner_excludes_bottom_todo_bar_rect() {
    let (state, geo) = bound_prompt_state(
        PromptTodoBinding::Group("tgrp-bounds".into()),
        overflow_group_todos("tgrp-bounds", "b", 6),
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
