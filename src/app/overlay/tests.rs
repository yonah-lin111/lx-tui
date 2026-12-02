//! 单元测试；仅测试构建编译。

use super::*;
use crate::app::actions::OverlayKey;

#[test]
fn text_input_prefills_cursor_at_end() {
    let input = TextInput::new("workspace 2");
    assert_eq!(input.text(), "workspace 2");
    assert_eq!(input.cursor(), 11);
}

#[test]
fn text_input_edits_at_cursor() {
    let mut input = TextInput::new("ab");
    input.move_left();
    input.insert_char('X');
    assert_eq!(input.text(), "aXb");
    assert_eq!(input.cursor(), 2);
    input.backspace();
    assert_eq!(input.text(), "ab");
    input.delete();
    assert_eq!(input.text(), "a");
    input.move_home();
    input.delete();
    assert_eq!(input.text(), "");
    input.move_end();
    input.backspace();
    assert_eq!(input.text(), "");
    input.backspace();
    assert_eq!(input.cursor(), 0);
}

#[test]
fn text_input_handles_multibyte_characters() {
    let mut input = TextInput::new("工作区");
    input.backspace();
    assert_eq!(input.text(), "工作");
    input.move_home();
    input.insert_char('新');
    assert_eq!(input.text(), "新工作");
    assert_eq!(input.cursor(), 1);
    input.move_right();
    input.delete();
    assert_eq!(input.text(), "新工");
}

#[test]
fn text_input_movement_clamps_at_bounds() {
    let mut input = TextInput::new("");
    input.move_left();
    input.move_right();
    assert_eq!(input.cursor(), 0);
    input.insert_char('a');
    input.move_end();
    input.move_right();
    assert_eq!(input.cursor(), 1);
}

#[test]
fn text_input_selection_lifecycle_and_editing() {
    let mut input = TextInput::new("hello world");
    assert!(!input.has_selection());
    assert_eq!(input.selected_text(), None);

    // 拖拽选中 "world"
    input.begin_selection(6);
    input.drag_selection(11);
    assert!(input.has_selection());
    assert_eq!(input.selection(), Some((6, 11)));
    assert_eq!(input.selected_text().as_deref(), Some("world"));

    // 键入替换
    input.insert_char('!');
    assert_eq!(input.text(), "hello !");
    assert_eq!(input.cursor(), 7);
    assert!(!input.has_selection());

    // 选中并退格删除
    input.begin_selection(0);
    input.drag_selection(5);
    assert_eq!(input.selected_text().as_deref(), Some("hello"));
    input.backspace();
    assert_eq!(input.text(), " !");
    assert_eq!(input.cursor(), 0);
    assert!(!input.has_selection());

    // 选中并方向键折叠
    let mut input = TextInput::new("abcdef");
    input.set_selection(2, 4);
    assert_eq!(input.selected_text().as_deref(), Some("cd"));
    input.move_left();
    assert!(!input.has_selection());
    assert_eq!(input.cursor(), 2);

    input.set_selection(2, 4);
    input.move_right();
    assert!(!input.has_selection());
    assert_eq!(input.cursor(), 4);
}

#[test]
fn text_input_selection_clicks_word_and_all() {
    let mut input = TextInput::new("foo bar_baz 123");
    // 双击选词
    input.begin_selection_with_clicks(5, 2);
    assert_eq!(input.selected_text().as_deref(), Some("bar_baz"));

    // 三击全选
    input.begin_selection_with_clicks(1, 3);
    assert_eq!(input.selected_text().as_deref(), Some("foo bar_baz 123"));
}

#[test]
fn text_input_shortcuts_delete_to_line_start_and_end() {
    let mut input = TextInput::new("git commit -m fix");
    // 光标在 "commit" 前
    input.set_selection(0, 0);
    input.move_home();
    input.insert_str("test ");
    // test git commit -m fix
    // 移到中间
    input.set_selection(0, 0);
    input.clear_selection();
    for _ in 0..input.text().chars().count() {
        input.move_left();
    }
    for _ in 0..5 {
        input.move_right();
    }
    assert_eq!(input.cursor(), 5);

    // Ctrl+K 删至行尾
    input.delete_to_line_end();
    assert_eq!(input.text(), "test ");
    assert_eq!(input.cursor(), 5);

    // Ctrl+U 删至行首
    input.delete_to_line_start();
    assert_eq!(input.text(), "");
    assert_eq!(input.cursor(), 0);

    // move_home / move_end
    input.insert_str("hello");
    input.move_home();
    assert_eq!(input.cursor(), 0);
    input.move_end();
    assert_eq!(input.cursor(), 5);

    // clear
    input.clear();
    assert_eq!(input.text(), "");
    assert_eq!(input.cursor(), 0);
}

#[test]
fn text_input_undo_and_redo_lifecycle() {
    let mut input = TextInput::new("hello");
    assert!(!input.undo());

    input.insert_str(" world");
    assert_eq!(input.text(), "hello world");

    input.insert_char('!');
    assert_eq!(input.text(), "hello world!");

    // 撤销 '!'
    assert!(input.undo());
    assert_eq!(input.text(), "hello world");

    // 撤销 " world"
    assert!(input.undo());
    assert_eq!(input.text(), "hello");

    // 重做 " world"
    assert!(input.redo());
    assert_eq!(input.text(), "hello world");

    // 重做 '!'
    assert!(input.redo());
    assert_eq!(input.text(), "hello world!");

    // 清空与撤销
    input.clear();
    assert_eq!(input.text(), "");
    assert!(input.undo());
    assert_eq!(input.text(), "hello world!");
}

#[test]
fn text_input_selection_replace_is_single_undo_step() {
    let mut input = TextInput::new("hello world");
    input.set_selection(6, 11);
    input.insert_char('!');
    assert_eq!(input.text(), "hello !");

    // 撤销一步直接还原选区被替换前的 "hello world"
    assert!(input.undo());
    assert_eq!(input.text(), "hello world");
}

#[test]
fn overlay_kind_reports_variant() {
    let menu = Overlay::Menu(Menu {
        anchor: (0, 0),
        target: OverlayTarget::Workspace(0),
        commands: vec![MenuCommand::RenameWorkspace],
        selected: 0,
        confirming: false,
        scroll: None,
    });
    assert_eq!(menu.kind(), OverlayKind::Menu);
    let rename = Overlay::Rename(Rename {
        target: RenameTarget::Workspace(0),
        input: TextInput::new("a"),
    });
    assert_eq!(rename.kind(), OverlayKind::Rename);
    let confirm = Overlay::ConfirmClose(ConfirmClose::new(OverlayTarget::Tab {
        workspace: 0,
        tab: 1,
    }));
    assert_eq!(confirm.kind(), OverlayKind::ConfirmClose);
    let new_ws = Overlay::NewWorkspace(NewWorkspace::local_only());
    assert_eq!(new_ws.kind(), OverlayKind::NewWorkspace);
    let trust = Overlay::TrustWorkspace(TrustWorkspace {
        path: PathBuf::from("/tmp/ws"),
        trigger: crate::app::trust::TrustTrigger::CreateWorkspace {
            cwd: PathBuf::from("/tmp/ws"),
        },
    });
    assert_eq!(trust.kind(), OverlayKind::TrustWorkspace);
    let new_agent = Overlay::NewAgent(NewAgentDialog::new(0, Vec::new()));
    assert_eq!(new_agent.kind(), OverlayKind::NewAgent);
    let bind_session = Overlay::BindSession(BindSessionDialog::new(
        1,
        0,
        0,
        crate::tiling::PaneId::alloc(),
        AgentKind::OpenCode,
        None,
    ));
    assert_eq!(bind_session.kind(), OverlayKind::BindSession);
    let move_todo = Overlay::MoveTodo(MoveTodoDialog::new(
        "t1".into(),
        crate::app::state::todo::TodoScope::Global,
        "Global".into(),
        None,
        Vec::new(),
    ));
    assert_eq!(move_todo.kind(), OverlayKind::MoveTodo);
    let notice = Overlay::OpenClawNotice(OpenClawNoticeDialog::new(None));
    assert_eq!(notice.kind(), OverlayKind::OpenClawNotice);
    let tasks = Overlay::OpenClawTasks(OpenClawTasksDialog::new(
        crate::tiling::PaneId::alloc(),
        crate::app::state::lx::OpenClawTaskTab::Tasks,
    ));
    assert_eq!(tasks.kind(), OverlayKind::OpenClawTasks);
}

#[test]
fn menu_command_requires_confirm_for_destructive_and_cwd_actions() {
    for cmd in [
        MenuCommand::CloseWorkspace,
        MenuCommand::CloseTab,
        MenuCommand::ClosePane,
        MenuCommand::DeleteFolder,
        MenuCommand::DeletePrompt,
        MenuCommand::DeleteTodo,
        MenuCommand::UnbindTodoPrompt,
        MenuCommand::UnbindBoundAgent,
        MenuCommand::DeletePage,
        MenuCommand::DeleteWorkspaceHistory,
        MenuCommand::DeleteMissingWorkspaces,
        MenuCommand::SwitchToWorkspaceCwd,
        MenuCommand::SyncWorkspaceToTerminalCwd,
        MenuCommand::UnbindAgentSession,
    ] {
        assert!(
            cmd.requires_confirm(),
            "{cmd:?} should require inline confirm"
        );
    }
    for cmd in [
        MenuCommand::NewTab,
        MenuCommand::NewTerminal,
        MenuCommand::NewWorkspace,
        MenuCommand::RenameWorkspace,
        MenuCommand::ShowGitWorktrees,
        MenuCommand::HideGitWorktrees,
        MenuCommand::OpenPrompt,
        MenuCommand::OpenWorkspaceHistory,
        MenuCommand::RenameTab,
        MenuCommand::SplitRight,
        MenuCommand::SplitDown,
        MenuCommand::NewPrompt,
        MenuCommand::NewFolder,
        MenuCommand::NewSubFolder,
        MenuCommand::RenameFolder,
        MenuCommand::RenamePrompt,
        MenuCommand::DeleteTemp,
        MenuCommand::EditPrompt,
        MenuCommand::CopyPromptContent,
        MenuCommand::SyncBoundAgent,
        MenuCommand::SyncBoundPrompt,
        MenuCommand::CopyPath,
        MenuCommand::MoveTodo,
        MenuCommand::BindAgentSession,
    ] {
        assert!(
            !cmd.requires_confirm(),
            "{cmd:?} should execute immediately without inline confirm"
        );
    }
}

#[test]
fn confirm_close_phrase_ignores_outer_whitespace_and_ascii_case() {
    let mut confirm = ConfirmClose::new(OverlayTarget::WorkspaceHistory(0));
    assert!(!confirm.is_confirmed());
    for text in [
        "delete",
        "confirm",
        "confirm  delete",
        "confirm delete\nextra",
    ] {
        confirm.input = TextInput::new(text.to_string());
        assert!(!confirm.is_confirmed(), "{text:?} must not confirm");
    }
    for text in ["confirm delete", "  Confirm Delete  ", "\tCONFIRM DELETE\n"] {
        confirm.input = TextInput::new(text.to_string());
        assert!(confirm.is_confirmed(), "{text:?} must confirm");
    }
}

#[test]
fn confirm_close_new_starts_with_empty_input_and_zero_scroll() {
    let confirm = ConfirmClose::new(OverlayTarget::WorkspaceHistory(0));
    assert!(confirm.input.text().is_empty());
    assert_eq!(confirm.scroll, 0);
    assert_eq!(confirm.scroll_drag, None);
    assert_eq!(CONFIRM_DELETE_LIST_MAX_ROWS, 5);
}

#[test]
fn text_input_word_movement_and_deletion() {
    let mut input = TextInput::new("hello world foo");
    input.move_word_left();
    assert_eq!(input.cursor(), 12);
    input.move_word_left();
    assert_eq!(input.cursor(), 6);
    input.move_word_right();
    assert_eq!(input.cursor(), 11);
    input.move_word_right();
    assert_eq!(input.cursor(), 15);

    input.move_home();
    input.delete_word_forward();
    assert_eq!(input.text(), " world foo");
    input.move_end();
    input.delete_word_backward();
    assert_eq!(input.text(), " world ");
}

#[test]
fn text_input_word_deletion_prefers_selection() {
    let mut input = TextInput::new("hello world");
    input.set_selection(6, 11);
    input.delete_word_backward();
    assert_eq!(input.text(), "hello ");

    input.insert_str("world");
    input.set_selection(0, 6);
    input.delete_word_forward();
    assert_eq!(input.text(), "world");
}

#[test]
fn text_input_cut_selected_is_one_undo_step() {
    let mut input = TextInput::new("hello world");
    assert!(!input.can_undo());
    input.set_selection(6, 11);
    assert_eq!(input.cut_selected().as_deref(), Some("world"));
    assert_eq!(input.text(), "hello ");
    assert!(input.can_undo());
    assert!(input.undo());
    assert_eq!(input.text(), "hello world");
    input.reset_history();
    assert!(!input.can_undo());
    assert!(!input.undo());
}

#[test]
fn text_input_wrapped_up_down_moves_between_visual_rows() {
    let mut input = TextInput::new("abcdefghij");
    input.move_up_wrapped(5);
    assert_eq!(input.cursor(), 5);
    input.move_up_wrapped(5);
    assert_eq!(input.cursor(), 0);
    input.move_up_wrapped(5);
    assert_eq!(input.cursor(), 0);

    input.move_down_wrapped(5);
    assert_eq!(input.cursor(), 5);
    input.move_down_wrapped(5);
    assert_eq!(input.cursor(), 10);
    input.move_down_wrapped(5);
    assert_eq!(input.cursor(), 10);
}

#[test]
fn text_input_wrapped_up_down_respects_hard_breaks() {
    let mut input = TextInput::new("ab\ncdef");
    input.move_end();
    input.move_up_wrapped(5);
    assert_eq!(input.cursor(), 2);
    input.move_down_wrapped(5);
    assert_eq!(input.cursor(), 5);
}

#[test]
fn text_input_wrapped_indented_up_down_uses_distinct_first_and_cont_widths() {
    // 首行宽 3 ("abc", 0..3)，续行宽 6 ("defghi", 3..9)，第 3 行 "jk" (9..11)。
    let mut input = TextInput::new("abcdefghijk");
    input.move_up_wrapped_indented(3, 6);
    assert_eq!(input.cursor(), 5, "从第 3 行 col 2 上移到第 2 行 col 2");
    input.move_up_wrapped_indented(3, 6);
    assert_eq!(input.cursor(), 2, "从第 2 行 col 2 上移到首行 col 2");
    input.move_down_wrapped_indented(3, 6);
    assert_eq!(input.cursor(), 5);
    input.move_down_wrapped_indented(3, 6);
    assert_eq!(input.cursor(), 11);
}

#[test]
fn text_input_apply_edit_key_covers_word_and_history_commands() {
    let mut input = TextInput::new("one two");
    assert!(input.apply_edit_key(OverlayKey::WordLeft));
    assert_eq!(input.cursor(), 4);
    assert!(input.apply_edit_key(OverlayKey::DeleteWordBackward));
    assert_eq!(input.text(), "two");
    assert!(input.apply_edit_key(OverlayKey::Undo));
    assert_eq!(input.text(), "one two");
    assert!(input.apply_edit_key(OverlayKey::Redo));
    assert_eq!(input.text(), "two");
    let all = input.text().to_string();
    assert!(input.apply_edit_key(OverlayKey::SelectAll));
    assert_eq!(input.selected_text().as_deref(), Some(all.as_str()));
}

#[test]
fn move_todo_dialog_select_preserves_viewport_while_move_selection_clears_it() {
    use crate::app::state::todo::TodoScope;

    let targets = (0..6)
        .map(|i| MoveTodoTarget {
            scope: TodoScope::Workspace(PathBuf::from(format!("/ws-{i}"))),
            label: format!("ws-{i}"),
            closed: false,
            is_remote: false,
        })
        .collect();
    let mut dialog = MoveTodoDialog::new(
        "t1".into(),
        TodoScope::Global,
        "Global".into(),
        None,
        targets,
    );

    assert!(dialog.scroll_viewport(2, 0, 3));
    assert_eq!(dialog.viewport, Some(2));

    // 鼠标点击可见行：只改变选中行，保留滚动视口，防止双击第二下命中错行。
    assert!(dialog.select(4));
    assert_eq!(dialog.selected, 4);
    assert_eq!(dialog.viewport, Some(2));
    assert!(!dialog.select(4));
    assert_eq!(dialog.viewport, Some(2));

    // 键盘方向键移动：清空显式视口以重新跟随选中项。
    assert!(dialog.move_selection(-1));
    assert_eq!(dialog.selected, 3);
    assert_eq!(dialog.viewport, None);
}

#[test]
fn text_input_replace_char_range_preserves_original_cursor_for_undo() {
    let mut input = TextInput::new("/ hello world");
    input.begin_selection(5);
    input.drag_selection(1);
    assert_eq!(input.cursor(), 1);
    assert!(input.has_selection());

    // 替换空区间且替换文本为空白控制符：不产生修改也不压栈。
    assert!(!input.replace_char_range(1, 1, "\x07"));
    assert!(!input.can_undo());

    assert!(input.replace_char_range(0, 2, "add:\t\n"));
    assert_eq!(input.text(), "add:  hello world");
    assert_eq!(input.cursor(), 6);
    assert!(!input.has_selection());

    assert!(input.undo());
    assert_eq!(input.text(), "/ hello world");
    assert_eq!(input.cursor(), 1, "撤销必须恢复替换前的原始光标位置");

    // 越界与倒序区间钳制到文本长度。
    assert!(input.replace_char_range(99, 50, "x"));
    assert_eq!(input.text(), "/ hello worldx");
    assert_eq!(input.cursor(), 14);
}

#[test]
fn bind_session_dialog_filters_preselects_bound_and_moves_selection() {
    use crate::agent_session::AgentSessionSummary;

    let mut dialog = BindSessionDialog::new(
        7,
        0,
        1,
        PaneId::alloc(),
        AgentKind::OpenCode,
        Some("ses_2".into()),
    );
    assert!(dialog.loading);
    assert_eq!(dialog.selected_session(), None);

    dialog.set_sessions(vec![
        AgentSessionSummary {
            id: "ses_1".into(),
            title: Some("Fix login".into()),
            updated_at_ms: 2000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_2".into(),
            title: Some("Refactor sidebar".into()),
            updated_at_ms: 1000,
            viewed_at_ms: None,
        },
        AgentSessionSummary {
            id: "ses_3".into(),
            title: None,
            updated_at_ms: 500,
            viewed_at_ms: None,
        },
    ]);
    assert!(!dialog.loading);
    assert_eq!(dialog.selected, 1, "加载完成后自动高亮当前已绑定的 ses_2");
    assert_eq!(
        dialog.selected_session().map(|s| s.id.as_str()),
        Some("ses_2")
    );

    // 大小写不敏感子串过滤（匹配标题或 ID）。
    dialog.query = TextInput::new("LOGIN");
    dialog.normalize_selection();
    assert_eq!(dialog.filtered_indices(), vec![0]);
    assert_eq!(
        dialog.selected_session().map(|s| s.id.as_str()),
        Some("ses_1")
    );

    dialog.query = TextInput::new("ses_3");
    dialog.normalize_selection();
    assert_eq!(dialog.filtered_indices(), vec![2]);
    assert_eq!(
        dialog.selected_session().map(|s| s.id.as_str()),
        Some("ses_3")
    );
}
