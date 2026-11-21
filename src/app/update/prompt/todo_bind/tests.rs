//! `/todo`、`/removeTodo` 斜杠命令、`TodoChooser` 与 Todo/Page 双向状态同步测试。

use std::path::PathBuf;

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::markdown::{SlashPanelKind, TemplateStatus};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::{AppState, Workspace, WorkspaceGit};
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

    // `set_first_template_status` 原地对齐不额外入栈：单步撤销即回到回显命令行，单步重做回到绑定后正文。
    state.prompt.undo();
    assert!(state.prompt.text().starts_with("/addTodo step\nhello"));
    assert!(state.prompt.text().contains("&&& add --end\n"));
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
    crate::app::update::commit_editing_prompt(&mut state);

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

#[test]
fn shared_repo_worktrees_dedup_save_effect_and_preserve_unsaved_editor_text() {
    let mut state = seed_state_with_todos();
    let repo_root = PathBuf::from("/repo");
    let wt_dir = PathBuf::from("/repo-wt");
    state.workspaces[0].cwd = Some(repo_root.clone());
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: repo_root.clone(),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    let mut wt = Workspace::single_terminal("wt".into(), Some(wt_dir.clone()));
    wt.git = Some(WorkspaceGit {
        repo_root: repo_root.clone(),
        checkout_path: wt_dir,
        is_linked: true,
        branch: Some("feat".into()),
        main_branch: Some("main".into()),
    });
    state.workspaces.push(wt);

    let bound_prompts = vec![PromptRecord {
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
            todo_binding: Some(PromptTodoBinding::Item("todo-login".into())),
        }],
    }];
    apply_prompt_tree(&mut state, 0, &repo_root, Vec::new(), bound_prompts.clone());
    apply_prompt_tree(&mut state, 1, &repo_root, Vec::new(), bound_prompts);

    // 切换到工作区 1 (`prompt_ws = 1`) 编辑同页，并在编辑器中留下未保存文本（工作区 0 仍持旧树正文）。
    // 将测试预置的全局 todo 固定在 Global 作用域，以验证共享 repo_key 的跨 worktree 同步与去重。
    state
        .todo
        .set_scope_mode(crate::app::state::todo::TodoScopeMode::PinnedGlobal);
    crate::app::update::switch_workspace(&mut state, 1);
    assert!(crate::app::update::edit_prompt_item(&mut state, 1, 10));
    state.prompt.set_cursor_offset(0);
    type_str(&mut state, "unsaved ");
    state.effects.clear();

    // 1. Todo 面板切换状态：只发 1 条 SavePromptContent，携带最新未保存正文，且同步工作区 0 树正文。
    assert!(click_todo_status(&mut state, 0));
    let saves: Vec<&Effect> = state
        .effects
        .iter()
        .filter(|e| matches!(e, Effect::SavePromptContent { .. }))
        .collect();
    assert_eq!(
        saves.len(),
        1,
        "共享 repo_key 只能发射一条 SavePromptContent"
    );
    match saves[0] {
        Effect::SavePromptContent {
            id,
            page_id,
            content,
            ..
        } => {
            assert_eq!((*id, *page_id), (10, 100));
            assert!(content.starts_with("unsaved hello"));
            assert!(content.contains("&&& add --end in_progress"));
        }
        other => unreachable!("{other:?}"),
    }
    for w in 0..2 {
        let content = &state.workspaces[w]
            .prompt_panel
            .tree
            .item(10)
            .expect("item")
            .page(PromptPageId::Saved(100))
            .expect("page")
            .content;
        assert!(content.starts_with("unsaved hello"));
        assert!(content.contains("&&& add --end in_progress"));
    }

    // 2. 在编辑器继续产生未保存文本后点击状态切换：sync_bound_todo_after_prompt_edit 调用
    // sync_all_bound_pages_from_todos 时，工作区 0 不得用旧正文覆盖或发重复 SavePromptContent。
    type_str(&mut state, "more ");
    state.effects.clear();
    assert!(cycle_page_template_status(&mut state));
    assert_eq!(state.todo.items()[0].status, TodoStatus::Done);
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SavePromptContent { .. })),
        "活跃编辑器已含目标状态且有未保存编辑时，对等工作区不得补发旧正文写库: {:?}",
        state.effects
    );
}

#[test]
fn undo_after_binding_or_inserting_template_never_reverts_bound_todo_status() {
    // 场景 A：已绑定 Done Todo 的纯文本页插入 `/add` 后单步 Ctrl+Z 撤回，Todo 保持 Done。
    let mut state = seed_state_with_todos();
    let _ = state.todo.set_bound_status(
        &PromptTodoBinding::Item("todo-login".into()),
        TodoStatus::Done,
    );
    assert!(super::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    type_str(&mut state, "/add");
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(
        state.prompt.first_template_status(),
        Some(TemplateStatus::Done)
    );
    state.effects.clear();

    apply_editor(&mut state, EditorCommand::Undo);
    assert_eq!(
        state.prompt.text(),
        "/add",
        "单步 Undo 完整撤回插入的 /add 块（无中间未对齐快照）"
    );
    assert_eq!(
        state.todo.items()[0].status,
        TodoStatus::Done,
        "Undo 不得把 Done Todo 改回 Todo"
    );
    assert!(
        !state
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. })),
        "Undo 不得触发 SaveTodo"
    );

    // 场景 B：已有闭合 &&& 块绑定到 Done Todo 后编辑正文再 Undo，块与 Todo 均保持 Done。
    let mut state_b = seed_state_with_todos();
    let _ = state_b.todo.set_bound_status(
        &PromptTodoBinding::Item("todo-login".into()),
        TodoStatus::Done,
    );
    assert!(crate::app::update::edit_prompt_item(&mut state_b, 0, 10));
    assert!(super::set_current_page_todo_binding(
        &mut state_b,
        Some(PromptTodoBinding::Item("todo-login".into()))
    ));
    assert_eq!(
        state_b.prompt.first_template_status(),
        Some(TemplateStatus::Done)
    );
    state_b.prompt.set_cursor_offset(0);
    type_str(&mut state_b, "note ");
    state_b.effects.clear();

    apply_editor(&mut state_b, EditorCommand::Undo);
    assert_eq!(state_b.todo.items()[0].status, TodoStatus::Done);
    assert_eq!(
        state_b.prompt.first_template_status(),
        Some(TemplateStatus::Done),
        "Undo 恢复后仍保持与绑定 Todo 当前状态对齐"
    );
    assert!(
        !state_b
            .effects
            .iter()
            .any(|e| matches!(e, Effect::SaveTodo { .. }))
    );
}

#[test]
fn cursor_move_inside_add_todo_line_preserves_chooser_selection() {
    let mut state = seed_state_with_todos();
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));
    state.prompt.set_cursor_offset(0);
    apply_editor(&mut state, EditorCommand::Newline);
    state.prompt.set_cursor_offset(0);
    type_str(&mut state, "/addTodo");
    apply_editor(&mut state, EditorCommand::Newline);

    let chooser = state.prompt.slash_panel().expect("TodoChooser open");
    assert_eq!(chooser.items().len(), 2);
    assert_eq!(chooser.active(), 0);

    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(state.prompt.slash_panel().expect("chooser").active(), 1);

    apply_editor(&mut state, EditorCommand::Left);
    let after_left = state.prompt.slash_panel().expect("still open after Left");
    assert!(matches!(after_left.kind(), SlashPanelKind::TodoChooser));
    assert_eq!(after_left.active(), 1, "左移光标不得重置 TodoChooser 高亮");

    apply_editor(&mut state, EditorCommand::Right);
    let after_right = state.prompt.slash_panel().expect("still open after Right");
    assert!(matches!(after_right.kind(), SlashPanelKind::TodoChooser));
    assert_eq!(after_right.active(), 1, "右移光标不得重置 TodoChooser 高亮");
}
