//! `/todo`、`/removeTodo` 斜杠命令、`TodoChooser` 与 Todo/Page 双向状态同步测试。

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::markdown::{SlashPanelKind, TemplateStatus};
use crate::app::prompt::PromptEditing;
use crate::app::state::AppState;
use crate::app::update::{
    apply_editor, apply_prompt_tree, click_todo_status, cycle_page_template_status,
    toggle_prompt_todo_collapsed,
};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

fn seed_state_with_todos() -> AppState {
    let mut state = AppState::demo();
    let prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "Alpha".into(),
        content: "hello\n&&& add --start\nbody\n&&& add --end\n".into(),
        active_page_id: Some(100),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: "hello\n&&& add --start\nbody\n&&& add --end\n".into(),
            updated_at: 0,
            todo_binding: None,
        }],
    }];
    apply_prompt_tree(
        &mut state,
        0,
        std::path::Path::new("/ws"),
        Vec::new(),
        prompts,
    );
    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/ws"));
    state.prompt.resize(40, 12);

    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    let mut t1 = TodoRecord::new_on(
        "2026-11-18",
        "Fix login bug",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    );
    t1.id = "todo-login".into();
    let mut g1 = TodoRecord::new_on(
        "2026-11-18",
        "Group step A",
        TodoStatus::InProgress,
        TodoPriority::P1,
        1,
    )
    .with_group_id(Some("tgrp-1".into()));
    g1.id = "todo-g1".into();
    let mut g2 = TodoRecord::new_on(
        "2026-11-18",
        "Group step B",
        TodoStatus::InProgress,
        TodoPriority::P2,
        2,
    )
    .with_group_id(Some("tgrp-1".into()));
    g2.id = "todo-g2".into();
    state.todo.replace(vec![t1, g1, g2]);
    state
}

fn type_str(state: &mut AppState, text: &str) {
    for ch in text.chars() {
        apply_editor(state, EditorCommand::InsertChar(ch));
    }
}

#[test]
fn slash_todo_keeps_empty_line_syncs_status_and_remove_todo_unbinds() {
    let mut state = seed_state_with_todos();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();

    // 未绑定时 `/` 列表不显示 `/removeTodo`。
    type_str(&mut state, "/remove");
    assert!(state.prompt.slash_panel().is_none());
    for _ in 0..7 {
        apply_editor(&mut state, EditorCommand::Backspace);
    }

    // 先折叠 Todo 栏，验证随后 `/todo` 绑定会自动展开。
    assert!(toggle_prompt_todo_collapsed(&mut state));
    assert!(state.workspaces[0].prompt_panel.todo_collapsed);

    // 在第一行前新建一个独立空行输入 `/todo`，确认后保留空行、不删 `\n`。
    state.prompt.set_cursor_offset(0);
    apply_editor(&mut state, EditorCommand::Newline);
    state.prompt.set_cursor_offset(0);
    type_str(&mut state, "/addTodo");
    let panel = state.prompt.slash_panel().expect("slash panel open");
    assert_eq!(panel.items()[0].name, "addTodo");
    apply_editor(&mut state, EditorCommand::Newline);

    let chooser = state.prompt.slash_panel().expect("TodoChooser open");
    assert!(matches!(chooser.kind(), SlashPanelKind::TodoChooser));
    assert_eq!(
        chooser.items().len(),
        2,
        "不再包含 Unbind 首项，仅 1 单条 + 1 组"
    );
    assert!(state.prompt.text().starts_with("/addTodo \nhello"));

    // 过滤关键词 `step` -> 仅剩 InProgress 的聚合组，确认绑定并同步对齐 Page 状态。
    type_str(&mut state, "step");
    let filtered = state.prompt.slash_panel().expect("filtered chooser");
    assert_eq!(filtered.items().len(), 1);
    assert!(filtered.items()[0].name.contains("Group step A"));

    apply_editor(&mut state, EditorCommand::Newline);
    assert!(state.prompt.slash_panel().is_none());
    assert!(
        state.prompt.text().starts_with("\nhello"),
        "保留命令行所在空行不移除换行: {:?}",
        state.prompt.text()
    );
    assert_eq!(state.prompt.cursor(), 0, "光标停在被清空的空行行首");
    assert!(
        !state.workspaces[0].prompt_panel.todo_collapsed,
        "绑定后自动展开"
    );
    assert_eq!(
        super::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Group("tgrp-1".into()))
    );
    assert_eq!(
        state.prompt.first_template_status(),
        Some(TemplateStatus::InProgress),
        "首次绑定以 Todo 当前状态 (InProgress) 对齐 Page &&& 块"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SetPromptPageTodoBinding {
            prompt_id: 10,
            page_id: 100,
            binding: Some(PromptTodoBinding::Group(gid)),
            ..
        } if gid == "tgrp-1"
    )));

    // 一次撤销恢复被对齐的 &&& 结束行状态，两次撤销恢复回显命令行；两次重做回到绑定后正文。
    state.prompt.undo();
    assert!(state.prompt.text().contains("&&& add --end\n"));
    state.prompt.undo();
    assert!(state.prompt.text().starts_with("/addTodo step\nhello"));
    state.prompt.redo();
    state.prompt.redo();
    assert!(state.prompt.text().starts_with("\nhello"));
    assert!(state.prompt.text().contains("&&& add --end in_progress"));
    state.effects.clear();

    type_str(&mut state, "/removeTodo");
    let remove_panel = state.prompt.slash_panel().expect("/removeTodo panel");
    assert_eq!(remove_panel.items().len(), 1);
    assert_eq!(remove_panel.items()[0].name, "removeTodo");
    apply_editor(&mut state, EditorCommand::Newline);

    assert_eq!(super::current_editing_page_todo_binding(&state), None);
    assert!(
        state.prompt.text().starts_with("\nhello"),
        "/removeTodo 同样保留当前空行: {:?}",
        state.prompt.text()
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SetPromptPageTodoBinding {
            prompt_id: 10,
            page_id: 100,
            binding: None,
            ..
        }
    )));
}

#[test]
fn bidirectional_sync_keeps_todo_and_page_template_status_aligned() {
    let mut state = seed_state_with_todos();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    // 绑定单条 Todo (`todo-login`, 初始 Todo)。
    assert!(super::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    state.effects.clear();

    // 1. Page 切换状态 (`Todo -> InProgress -> Done`) 实时同步到 Todo 与 SaveTodo。
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(
        state.todo.items()[0].status,
        TodoStatus::InProgress,
        "Page -> Todo (InProgress)"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SaveTodo { record } if record.id == "todo-login" && record.status == TodoStatus::InProgress
    )));

    state.effects.clear();
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert!(state.prompt.text().contains("&&& add --end done"));

    // 2. 在 Todo 面板点击 `[x]` 切回 `Todo` -> 同步改写 Page 的 `&&&` 块并持久化。
    state.effects.clear();
    assert!(click_todo_status(&mut state, 0));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Todo);
    assert_eq!(
        state.prompt.first_template_status(),
        Some(TemplateStatus::Todo),
        "Todo -> Page (Todo)"
    );
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SavePromptContent {
            id: 10,
            page_id: 100,
            ..
        }
    )));
}

#[test]
fn inserting_template_on_plain_bound_page_adopts_todo_status_without_resetting_todo() {
    let mut state = seed_state_with_todos();
    assert!(matches!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Temp(_))
    ));
    // 先把 `todo-login` 设成 Done，绑定到空白纯文本 Temp 页。
    let _ = state.todo.set_bound_status(
        &PromptTodoBinding::Item("todo-login".into()),
        TodoStatus::Done,
    );
    assert!(super::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    assert_eq!(state.prompt.first_template_status(), None);
    state.effects.clear();

    // 插入 `/add` 模板块（默认后缀为 Todo），应保留 Todo 的 Done 状态并自动把新块对齐为 `done`。
    type_str(&mut state, "/add");
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(
        state.prompt.first_template_status(),
        Some(TemplateStatus::Done)
    );
}
