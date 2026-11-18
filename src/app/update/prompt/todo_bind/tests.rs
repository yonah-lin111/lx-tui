//! `/todo` 斜杠命令与 `TodoChooser` 二级选择器测试。

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::markdown::SlashPanelKind;
use crate::app::prompt::PromptEditing;
use crate::app::state::AppState;
use crate::app::update::{apply_editor, apply_prompt_tree, select_slash};
use crate::db::todo::{TodoPriority, TodoRecord, TodoStatus};
use crate::db::{PromptPageRecord, PromptRecord, PromptTodoBinding};

fn seed_state_with_todos() -> AppState {
    let mut state = AppState::demo();
    let prompts = vec![PromptRecord {
        id: 10,
        folder_id: None,
        name: "Alpha".into(),
        content: "hello\n".into(),
        active_page_id: Some(100),
        pages: vec![PromptPageRecord {
            id: 100,
            position: 0,
            name: "Page 1".into(),
            content: "hello\n".into(),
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
fn slash_todo_opens_chooser_filters_binds_consumes_line_and_unbinds() {
    let mut state = seed_state_with_todos();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    state.effects.clear();

    // 输入 `/todo` 打开命令面板并确认进入 TodoChooser。
    type_str(&mut state, "/todo");
    let panel = state.prompt.slash_panel().expect("slash panel open");
    assert_eq!(panel.items()[0].name, "todo");
    apply_editor(&mut state, EditorCommand::Newline);

    let chooser = state.prompt.slash_panel().expect("TodoChooser open");
    assert!(matches!(chooser.kind(), SlashPanelKind::TodoChooser));
    assert_eq!(
        chooser.items().len(),
        2,
        "未绑定时不显示 Unbind，仅 1 单条 + 1 组"
    );
    assert!(state.prompt.text().ends_with("/todo "));

    // 继续输入过滤关键词 `step` -> 仅剩聚合组。
    type_str(&mut state, "step");
    let filtered = state.prompt.slash_panel().expect("filtered chooser");
    assert_eq!(filtered.items().len(), 1);
    assert!(filtered.items()[0].name.contains("Group step A"));

    // 确认绑定聚合组：命令行被消费，绑定写入页与 Effect。
    apply_editor(&mut state, EditorCommand::Newline);
    assert!(state.prompt.slash_panel().is_none());
    assert_eq!(state.prompt.text(), "hello");
    assert!(state.prompt_resize_pending);
    assert_eq!(
        super::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Group("tgrp-1".into()))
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

    // 撤销恢复回显命令行（单步撤销文本），随后再次 `/todo` 验证首项出现 Unbind 并可覆盖换绑。
    state.prompt.undo();
    assert_eq!(state.prompt.text(), "hello\n/todo step");
    state.effects.clear();

    // 再次打开 `/todo` 并点选第 0 项 `Unbind current todo`。
    apply_editor(&mut state, EditorCommand::Newline);
    state.prompt.set_text("hello\n");
    type_str(&mut state, "/todo");
    apply_editor(&mut state, EditorCommand::Newline);
    let chooser_bound = state.prompt.slash_panel().expect("chooser when bound");
    assert_eq!(chooser_bound.items().len(), 3, "Unbind + 2 candidates");
    assert_eq!(
        chooser_bound.items()[0].name,
        crate::ui::text::SLASH_TODO_UNBIND_LABEL
    );
    select_slash(&mut state, 0);
    assert_eq!(super::current_editing_page_todo_binding(&state), None);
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
fn slash_todo_works_on_temp_prompt_without_db_effect() {
    let mut state = seed_state_with_todos();
    assert!(matches!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Temp(_))
    ));
    state.effects.clear();

    type_str(&mut state, "/todo");
    apply_editor(&mut state, EditorCommand::Newline);
    // 直接确认第一项（单条 todo-login）。
    apply_editor(&mut state, EditorCommand::Newline);

    assert_eq!(state.prompt.text(), "");
    assert_eq!(
        super::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Item("todo-login".into()))
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SetPromptPageTodoBinding { .. })),
        "临时提示词绑定不发 DB Effect"
    );
}
