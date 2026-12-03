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

#[test]
fn add_todo_chooser_renders_single_and_merged_groups_and_clicks_member_rows() {
    use crate::app::actions::EditorCommand;
    use crate::app::update;
    use crate::db::{PromptPageRecord, PromptRecord};

    let mut state = demo_terminal();
    let ws_path = PathBuf::from("/tmp/prompt-todo-chooser-groups");
    state.workspaces[0].cwd = Some(ws_path.clone());
    state.workspaces[0].git = None;
    let today = state.todo.today_date().to_string();

    let make_todo = |id: &str,
                     text: &str,
                     status: TodoStatus,
                     prio: TodoPriority,
                     pos: i64,
                     gid: Option<&str>| {
        let mut r = TodoRecord::new_on(&today, text, status, prio, pos)
            .with_workspace_key(ws_path.to_string_lossy().as_ref())
            .with_group_id(gid.map(str::to_string));
        r.id = id.into();
        r
    };
    update::apply_todo_list(
        &mut state,
        vec![
            make_todo(
                "single-1",
                "Single task",
                TodoStatus::InProgress,
                TodoPriority::P1,
                0,
                None,
            ),
            make_todo(
                "g2-a",
                "Two A",
                TodoStatus::Todo,
                TodoPriority::P0,
                1,
                Some("grp-2"),
            ),
            make_todo(
                "g2-b",
                "Two B",
                TodoStatus::Todo,
                TodoPriority::P2,
                2,
                Some("grp-2"),
            ),
            make_todo(
                "g3-a",
                "Three A",
                TodoStatus::Todo,
                TodoPriority::P0,
                3,
                Some("grp-3"),
            ),
            make_todo(
                "g3-b",
                "Three B",
                TodoStatus::Todo,
                TodoPriority::P1,
                4,
                Some("grp-3"),
            ),
            make_todo(
                "g3-c",
                "Three C",
                TodoStatus::Todo,
                TodoPriority::P2,
                5,
                Some("grp-3"),
            ),
            make_todo(
                "g5-a",
                "Five A",
                TodoStatus::Todo,
                TodoPriority::P0,
                6,
                Some("grp-5"),
            ),
            make_todo(
                "g5-b",
                "Five B",
                TodoStatus::Todo,
                TodoPriority::P1,
                7,
                Some("grp-5"),
            ),
            make_todo(
                "g5-c",
                "Five C",
                TodoStatus::Todo,
                TodoPriority::P2,
                8,
                Some("grp-5"),
            ),
            make_todo(
                "g5-d",
                "Five D",
                TodoStatus::Todo,
                TodoPriority::P3,
                9,
                Some("grp-5"),
            ),
            make_todo(
                "g5-e",
                "Five E",
                TodoStatus::Todo,
                TodoPriority::P1,
                10,
                Some("grp-5"),
            ),
        ],
    );

    let prompt_id = 61;
    let page_id = 610;
    update::apply_prompt_tree(
        &mut state,
        0,
        &ws_path,
        Vec::new(),
        vec![PromptRecord {
            id: prompt_id,
            folder_id: None,
            name: "GroupChooser".into(),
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
    state.prompt_width = 48;

    let config = desktop_config();
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 44));
    update::resize_panes(&mut state, &geo.rects);

    let open_chooser = |state: &mut AppState| {
        for ch in "/addTodo".chars() {
            update::apply_editor(state, EditorCommand::InsertChar(ch));
        }
        update::apply_editor(state, EditorCommand::Newline);
        assert!(state.prompt.todo_chooser_open());
    };

    open_chooser(&mut state);

    let render_panel_lines = |state: &AppState| -> Vec<(u16, String)> {
        let area = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, state);
        let lay = ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash layout");
        let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(
            geo.screen.width,
            geo.screen.height,
        ))
        .expect("backend");
        terminal
            .draw(|frame| ui::render(frame, state, &config))
            .expect("draw");
        let buf = terminal.backend().buffer();
        (lay.content.y..lay.content.bottom())
            .map(|y| {
                let row: String = (lay.content.x..lay.content.right())
                    .map(|x| buf[(x, y)].symbol())
                    .collect();
                (y, row)
            })
            .collect()
    };

    let rows = render_panel_lines(&state);
    let texts: Vec<&str> = rows.iter().map(|(_, s)| s.as_str()).collect();
    assert!(
        texts.iter().any(|l| l.contains("[~] P1 Single task")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("[ ] P0 Two A")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("    └─ P2 Two B")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("[ ] P0 Three A")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("    ├─ P1 Three B")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("    └─ P2 Three C")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("[ ] P0 Five A")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("    ├─ P1 Five B")),
        "{texts:?}"
    );
    assert!(
        texts.iter().any(|l| l.contains("    └─ P2 Five C (+2)")),
        "{texts:?}"
    );

    // 点击 5 条合并组第 3 行（`    └─ P2 Five C (+2)`）应命中并绑定整组 grp-5。
    let area = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    let lay = ui::right_panel::prompt::slash_layout(&state.prompt, area).expect("slash layout");
    let &(five_c_y, _) = rows
        .iter()
        .find(|(_, line)| line.contains("Five C (+2)"))
        .expect("five c row");
    click(&mut state, &geo, lay.content.x + 2, five_c_y);
    assert!(!state.prompt.todo_chooser_open());
    assert_eq!(
        update::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Group("grp-5".into()))
    );

    // 再次打开选择器：grp-5 首行带 `[current]`，点击 2 条组第 2 行切换绑定到 grp-2。
    open_chooser(&mut state);
    let rows2 = render_panel_lines(&state);
    let texts2: Vec<&str> = rows2.iter().map(|(_, s)| s.as_str()).collect();
    assert!(
        texts2
            .iter()
            .any(|l| l.contains("Five A") && l.contains(ui::text::TODO_CHOOSER_TAG_CURRENT)),
        "{texts2:?}"
    );
    let area2 = ui::right_panel::prompt::frame::prompt_main_rect(geo.view.right_panel, &state);
    let lay2 = ui::right_panel::prompt::slash_layout(&state.prompt, area2).expect("slash layout 2");
    let &(two_b_y, _) = rows2
        .iter()
        .find(|(_, line)| line.contains("Two B"))
        .expect("two b row");
    click(&mut state, &geo, lay2.content.x + 2, two_b_y);
    assert_eq!(
        update::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Group("grp-2".into()))
    );
}
