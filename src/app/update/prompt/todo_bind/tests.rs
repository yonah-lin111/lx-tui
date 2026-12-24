//! `/todo`、`/removeTodo` 斜杠命令、`TodoChooser` 与 Todo/Page 双向状态同步测试。

use std::path::PathBuf;

use crate::app::actions::EditorCommand;
use crate::app::effects::Effect;
use crate::app::markdown::{SlashPanelKind, TemplateStatus, TodoChooserTab};
use crate::app::prompt::{PromptEditing, PromptPageId};
use crate::app::state::todo::{GLOBAL_WORKSPACE_KEY, TodoScope, TodoScopeMode, TodoViewMode};
use crate::app::state::{AppState, RightTab, Workspace, WorkspaceGit};
use crate::app::update::{
    apply_editor, apply_prompt_tree, click_todo_status, cycle_page_template_status,
    switch_todo_chooser_tab, toggle_prompt_todo_collapsed,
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
    assert_eq!(
        chooser.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Global,
            workspace_empty: true,
        }
    );
    assert_eq!(
        chooser.items().len(),
        2,
        "不再包含 Unbind 首项，仅 1 单条 + 1 组"
    );
    assert!(matches!(
        &chooser.items()[0].insertion,
        crate::app::markdown::SlashInsertion::TodoBind(entry)
            if entry.members == vec![
                crate::app::markdown::TodoChooserMember {
                    priority: TodoPriority::P1,
                    text: "Group step A".into(),
                },
                crate::app::markdown::TodoChooserMember {
                    priority: TodoPriority::P2,
                    text: "Group step B".into(),
                },
            ]
    ));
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
    assert_eq!(
        state.todo.saved_prompt_bindings().len(),
        1,
        "绑定后跨工作区索引立即写入"
    );
    assert_eq!(
        state.todo.saved_prompt_bindings()[0].binding,
        PromptTodoBinding::Group("tgrp-1".into())
    );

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
    assert!(
        state.todo.saved_prompt_bindings().is_empty(),
        "解绑后索引立即移除"
    );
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

    apply_editor(&mut state, EditorCommand::LineStart);
    let after_home = state
        .prompt
        .slash_panel()
        .expect("still open after LineStart");
    assert!(matches!(
        after_home.kind(),
        SlashPanelKind::TodoChooser { .. }
    ));
    assert_eq!(
        after_home.active(),
        1,
        "行内移光标不得重置 TodoChooser 高亮"
    );

    apply_editor(&mut state, EditorCommand::LineEnd);
    let after_end = state
        .prompt
        .slash_panel()
        .expect("still open after LineEnd");
    assert!(matches!(
        after_end.kind(),
        SlashPanelKind::TodoChooser { .. }
    ));
    assert_eq!(after_end.active(), 1, "行内移光标不得重置 TodoChooser 高亮");
}

fn seeded_scoped_record(
    id: &str,
    ws_key: &str,
    date: &str,
    text: &str,
    status: TodoStatus,
    pos: i64,
) -> TodoRecord {
    let mut record =
        TodoRecord::new_on(date, text, status, TodoPriority::P1, pos).with_workspace_key(ws_key);
    record.id = id.to_string();
    record
}

#[test]
fn add_todo_defaults_to_global_when_workspace_unbound_or_empty() {
    // 1. 无工作区路径绑定（cwd = None, git = None）→ workspace_empty = true 且默认选中 Global。
    let mut unbound = seed_state_with_todos();
    unbound.workspaces[0].cwd = None;
    unbound.workspaces[0].git = None;
    type_str(&mut unbound, "/addTodo");
    apply_editor(&mut unbound, EditorCommand::Newline);
    let panel = unbound.prompt.slash_panel().expect("TodoChooser open");
    assert_eq!(
        panel.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Global,
            workspace_empty: true,
        }
    );
    assert!(
        panel
            .items()
            .iter()
            .any(|item| item.name.contains("Fix login bug"))
    );

    // 2. 工作区仅有历史日期 Todo、今日为空 → 仍判定 workspace_empty = true 并默认选中 Global。
    let mut old_only = seed_state_with_todos();
    old_only.workspaces[0].cwd = Some(PathBuf::from("/ws-old-only"));
    old_only.todo.replace(vec![
        seeded_scoped_record(
            "g-today",
            GLOBAL_WORKSPACE_KEY,
            "2026-11-18",
            "Global today task",
            TodoStatus::Todo,
            0,
        ),
        seeded_scoped_record(
            "ws-past",
            "/ws-old-only",
            "2026-11-17",
            "Yesterday workspace task",
            TodoStatus::Todo,
            0,
        ),
    ]);
    type_str(&mut old_only, "/addTodo");
    apply_editor(&mut old_only, EditorCommand::Newline);
    let panel = old_only.prompt.slash_panel().expect("TodoChooser open");
    assert_eq!(
        panel.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Global,
            workspace_empty: true,
        }
    );
    assert_eq!(panel.items()[0].name, "Global today task");

    // 切回 `Workspace (none)` Tab 时展示不可选今日空态占位。
    apply_editor(&mut old_only, EditorCommand::Left);
    let ws_tab = old_only.prompt.slash_panel().expect("still open");
    assert_eq!(
        ws_tab.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: true,
        }
    );
    assert_eq!(ws_tab.items().len(), 1);
    assert!(!ws_tab.items()[0].selectable);
    assert_eq!(ws_tab.items()[0].preview, crate::ui::text::SLASH_TODO_EMPTY);
}

#[test]
fn add_todo_defaults_to_workspace_and_typing_filter_never_auto_jumps_tab() {
    let mut state = seed_state_with_todos();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    state.todo.replace(vec![
        seeded_scoped_record(
            "ws-1",
            "/ws-a",
            "2026-11-18",
            "Alpha workspace task",
            TodoStatus::Todo,
            0,
        ),
        seeded_scoped_record(
            "g-1",
            GLOBAL_WORKSPACE_KEY,
            "2026-11-18",
            "Beta global task",
            TodoStatus::Todo,
            0,
        ),
    ]);

    type_str(&mut state, "/addTodo");
    apply_editor(&mut state, EditorCommand::Newline);
    let opened = state.prompt.slash_panel().expect("TodoChooser open");
    assert_eq!(
        opened.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: false,
        }
    );
    assert_eq!(opened.items()[0].name, "Alpha workspace task");

    // 输入仅在 Global 命中的关键词：停留在 Workspace Tab 并展示无匹配占位，不得自动跳走。
    type_str(&mut state, "Beta");
    let filtered = state.prompt.slash_panel().expect("still open");
    assert_eq!(
        filtered.kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: false,
        }
    );
    assert_eq!(filtered.items().len(), 1);
    assert!(!filtered.items()[0].selectable);
    assert_eq!(
        filtered.items()[0].preview,
        crate::ui::text::SLASH_TODO_NO_MATCH
    );
}

#[test]
fn add_todo_keyboard_and_mouse_tab_switch_preserve_filter_query() {
    let mut state = seed_state_with_todos();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    state.todo.replace(vec![
        seeded_scoped_record(
            "ws-1",
            "/ws-a",
            "2026-11-18",
            "Alpha deploy",
            TodoStatus::Todo,
            0,
        ),
        seeded_scoped_record(
            "ws-2",
            "/ws-a",
            "2026-11-18",
            "Workspace cleanup",
            TodoStatus::Todo,
            1,
        ),
        seeded_scoped_record(
            "g-1",
            GLOBAL_WORKSPACE_KEY,
            "2026-11-18",
            "Global deploy",
            TodoStatus::InProgress,
            0,
        ),
        seeded_scoped_record(
            "g-2",
            GLOBAL_WORKSPACE_KEY,
            "2026-11-18",
            "Global notes",
            TodoStatus::Todo,
            1,
        ),
    ]);

    type_str(&mut state, "/addTodo");
    apply_editor(&mut state, EditorCommand::Newline);
    type_str(&mut state, "deploy");

    // 已经在 Workspace Tab 时按 Left 应消费按键且保持不动。
    apply_editor(&mut state, EditorCommand::Left);
    let on_ws = state.prompt.slash_panel().expect("chooser");
    assert_eq!(on_ws.todo_chooser_tab(), Some(TodoChooserTab::Workspace));
    assert_eq!(on_ws.trigger().query, "deploy");
    assert_eq!(on_ws.items().len(), 1);
    assert_eq!(on_ws.items()[0].name, "Alpha deploy");

    // Right 切换到 Global，保留过滤词 `deploy`。
    apply_editor(&mut state, EditorCommand::Right);
    let on_global = state.prompt.slash_panel().expect("chooser");
    assert_eq!(on_global.todo_chooser_tab(), Some(TodoChooserTab::Global));
    assert_eq!(on_global.trigger().query, "deploy");
    assert_eq!(on_global.items().len(), 1);
    assert_eq!(on_global.items()[0].name, "Global deploy");

    // 已经在 Global Tab 时按 Right 消费按键且不破坏 `/addTodo` 行。
    apply_editor(&mut state, EditorCommand::Right);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Global)
    );

    // Left 切回 Workspace，再通过鼠标 Tab 切换函数切到 Global。
    apply_editor(&mut state, EditorCommand::Left);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Workspace)
    );
    assert!(switch_todo_chooser_tab(&mut state, 1));
    assert!(!switch_todo_chooser_tab(&mut state, 1));
    assert!(!switch_todo_chooser_tab(&mut state, 2));
    let after_click = state.prompt.slash_panel().expect("chooser");
    assert_eq!(after_click.todo_chooser_tab(), Some(TodoChooserTab::Global));
    assert_eq!(after_click.trigger().query, "deploy");
    assert_eq!(after_click.items()[0].name, "Global deploy");
}

#[test]
fn binding_global_todo_syncs_across_scopes_and_jump_aligns_scope_and_mode() {
    let mut state = seed_state_with_todos();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    let mut ws_b = Workspace::single_terminal("ws-b".into(), Some(PathBuf::from("/ws-b")));
    ws_b.cwd = Some(PathBuf::from("/ws-b"));
    state.workspaces.push(ws_b);

    state.todo.set_today_date("2026-11-18");
    let _ = state.todo.select_date("2026-11-18");
    let _ = state
        .todo
        .select_scope(TodoScope::Workspace(PathBuf::from("/ws-a")));
    state.todo.replace(vec![
        seeded_scoped_record(
            "ws-1",
            "/ws-a",
            "2026-11-18",
            "Workspace task",
            TodoStatus::Todo,
            0,
        ),
        seeded_scoped_record(
            "g-1",
            GLOBAL_WORKSPACE_KEY,
            "2026-11-18",
            "Global task",
            TodoStatus::InProgress,
            0,
        ),
        seeded_scoped_record(
            "b-1",
            "/ws-b",
            "2026-11-18",
            "Other workspace task",
            TodoStatus::Done,
            0,
        ),
    ]);
    assert!(crate::app::update::edit_prompt_item(&mut state, 0, 10));

    // 通过 `/addTodo` 切到 Global Tab 并绑定 `g-1`（InProgress）。
    state.prompt.set_cursor_offset(0);
    apply_editor(&mut state, EditorCommand::Newline);
    state.prompt.set_cursor_offset(0);
    type_str(&mut state, "/addTodo");
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Workspace)
    );
    apply_editor(&mut state, EditorCommand::Right);
    assert_eq!(
        state.prompt.todo_chooser_tab(),
        Some(TodoChooserTab::Global)
    );
    apply_editor(&mut state, EditorCommand::Newline);

    assert_eq!(
        super::current_editing_page_todo_binding(&state),
        Some(PromptTodoBinding::Item("g-1".into()))
    );
    assert_eq!(
        state.prompt.first_template_status(),
        Some(TemplateStatus::InProgress)
    );

    // 跨作用域双向同步：Page 切到 Done -> Global 中的 g-1 同步为 Done 并附带空 workspace_key。
    state.effects.clear();
    assert!(cycle_page_template_status(&mut state));
    assert!(state.effects.iter().any(|e| matches!(
        e,
        Effect::SaveTodo { record }
            if record.id == "g-1"
                && record.workspace_key == GLOBAL_WORKSPACE_KEY
                && record.status == TodoStatus::Done
    )));

    // 1. 从折叠且处于 ScopeList 的状态下跳转 Global Todo → 展开、切 Todo tab、退出 ScopeList、进 Global + PinnedGlobal。
    state.todo.set_view_mode(TodoViewMode::ScopeList);
    state.prompt_collapsed = true;
    state.right_tab = RightTab::Prompt;
    assert!(super::jump_to_current_page_bound_todo(&mut state));
    assert!(!state.prompt_collapsed);
    assert_eq!(state.right_tab, RightTab::Todo);
    assert_eq!(state.todo.view_mode(), TodoViewMode::Items);
    assert_eq!(state.todo.active_scope(), &TodoScope::Global);
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::PinnedGlobal);
    assert_eq!(state.todo.selected(), Some(0));
    assert_eq!(state.todo.items()[0].id, "g-1");

    // 2. 绑定并跳转到当前 Prompt 所属工作区 `/ws-a` 的 Todo → 切到 `/ws-a` 且 scope_mode 归位 FollowWorkspace。
    assert!(super::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("ws-1".into()))
    ));
    assert!(super::jump_to_current_page_bound_todo(&mut state));
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from("/ws-a"))
    );
    assert_eq!(state.todo.scope_mode(), &TodoScopeMode::FollowWorkspace);
    assert_eq!(state.todo.items()[0].id, "ws-1");

    // 3. 绑定并跳转到另一工作区 `/ws-b` 的 Todo → 切到 `/ws-b` 且保持 ExplicitWorkspace("/ws-b")。
    assert!(super::set_current_page_todo_binding(
        &mut state,
        Some(PromptTodoBinding::Item("b-1".into()))
    ));
    assert!(super::jump_to_current_page_bound_todo(&mut state));
    assert_eq!(
        state.todo.active_scope(),
        &TodoScope::Workspace(PathBuf::from("/ws-b"))
    );
    assert_eq!(
        state.todo.scope_mode(),
        &TodoScopeMode::ExplicitWorkspace(PathBuf::from("/ws-b"))
    );
    assert_eq!(state.todo.items()[0].id, "b-1");
}

#[test]
fn chooser_enter_on_placeholder_consumes_newline_without_editing_prompt() {
    // 1. `/addTodo` 切到 `Workspace (none)` 空态占位行后按 Enter：不插入换行、保持选择器打开。
    let mut empty_ws = seed_state_with_todos();
    empty_ws.workspaces[0].cwd = Some(PathBuf::from("/ws-empty"));
    type_str(&mut empty_ws, "/addTodo");
    apply_editor(&mut empty_ws, EditorCommand::Newline);
    apply_editor(&mut empty_ws, EditorCommand::Left);
    assert_eq!(
        empty_ws.prompt.slash_panel().expect("chooser").kind(),
        &SlashPanelKind::TodoChooser {
            tab: TodoChooserTab::Workspace,
            workspace_empty: true,
        }
    );
    let before_text = empty_ws.prompt.text().to_string();
    let before_cursor = empty_ws.prompt.cursor();
    apply_editor(&mut empty_ws, EditorCommand::Newline);
    assert_eq!(empty_ws.prompt.text(), before_text);
    assert_eq!(empty_ws.prompt.cursor(), before_cursor);
    assert!(empty_ws.prompt.todo_chooser_open());

    // 2. `/addTodo` 搜索无匹配占位行按 Enter：同样消费换行、保持选择器打开。
    type_str(&mut empty_ws, "zzz_no_match");
    let no_match = empty_ws.prompt.slash_panel().expect("no match chooser");
    assert!(!no_match.items()[0].selectable);
    let before_text = empty_ws.prompt.text().to_string();
    let before_cursor = empty_ws.prompt.cursor();
    apply_editor(&mut empty_ws, EditorCommand::Newline);
    assert_eq!(empty_ws.prompt.text(), before_text);
    assert_eq!(empty_ws.prompt.cursor(), before_cursor);
    assert!(empty_ws.prompt.todo_chooser_open());

    // 3. `/gitWorkTree` 选择器处于占位行（如加载中/空列表）时按 Enter：同样不穿透插入换行。
    let mut wt_state = AppState::demo();
    wt_state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    wt_state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo"),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    wt_state.prompt.resize(40, 12);
    wt_state
        .prompt
        .set_text("&&& addTemplate --start\n\n&&& addTemplate --end");
    wt_state
        .prompt
        .set_cursor_offset("&&& addTemplate --start\n".len());
    type_str(&mut wt_state, "/gitWorkTree");
    apply_editor(&mut wt_state, EditorCommand::Newline);
    assert!(wt_state.prompt.worktree_chooser_open());
    wt_state.prompt.apply_worktree_entries(Vec::new());
    wt_state.prompt.rebuild_worktree_entries();
    let before_text = wt_state.prompt.text().to_string();
    let before_cursor = wt_state.prompt.cursor();
    apply_editor(&mut wt_state, EditorCommand::Newline);
    assert_eq!(wt_state.prompt.text(), before_text);
    assert_eq!(wt_state.prompt.cursor(), before_cursor);
    assert!(wt_state.prompt.worktree_chooser_open());
}

#[test]
fn add_todo_chooser_fuzzy_matches_subsequence_and_ranks_hits() {
    let mut state = seed_state_with_todos();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws-a"));
    state.todo.replace(vec![
        seeded_scoped_record(
            "ws-1",
            "/ws-a",
            "2026-11-18",
            "analyze performance",
            TodoStatus::Todo,
            0,
        ),
        seeded_scoped_record(
            "ws-2",
            "/ws-a",
            "2026-11-18",
            "check company metrics",
            TodoStatus::Todo,
            1,
        ),
        seeded_scoped_record(
            "ws-3",
            "/ws-a",
            "2026-11-18",
            "anything urgent",
            TodoStatus::Todo,
            2,
        ),
    ]);

    type_str(&mut state, "/addTodo");
    apply_editor(&mut state, EditorCommand::Newline);
    type_str(&mut state, "any");

    let filtered = state.prompt.slash_panel().expect("TodoChooser open");
    let names: Vec<&str> = filtered.items().iter().map(|i| i.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "anything urgent",
            "check company metrics",
            "analyze performance"
        ]
    );
}
mod bound_marker;
mod single_binding;
