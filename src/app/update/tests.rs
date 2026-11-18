use super::*;
use crate::app::actions::*;
use crate::app::effects::Effect;
use crate::app::markdown::MentionEntry;
use crate::app::overlay::*;
use crate::app::prompt::PromptMode;
use crate::app::state::*;
use crate::app::toast::{TOAST_DURATION, Toast, ToastKind};
use crate::app::tooltip::{TOOLTIP_DELAY, TooltipTarget};
use crate::detect::PaneAgentSnapshot;
use crate::terminal::GridSize;
use crate::tiling::PaneId;
use ratatui::layout::{Direction, Rect};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// demo 状态并把活动窗格置为终端视图。
fn demo_terminal() -> AppState {
    let mut state = AppState::demo();
    let focus = state.active_tab().layout.focus();
    if let Some(pane) = state.active_tab_mut().pane_mut(focus) {
        pane.view = PaneView::Terminal;
    }
    state
}

/// demo 状态 + 单个有效默认模型（状态行应显示 `Model M`）。
fn demo_with_default_model() -> AppState {
    let mut state = AppState::demo();
    let mut settings = crate::config::ai::AiSettings::empty();
    settings.enabled_providers = vec!["p".into()];
    settings.providers.insert(
        "p".into(),
        crate::config::ai::ProviderConfig {
            id: "p".into(),
            kind: crate::config::ai::ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: crate::config::ai::ProviderOptions {
                api_key: Some("test-key".into()),
                base_url: "https://api.example.invalid/v1".into(),
            },
            models: std::iter::once((
                "m".into(),
                crate::config::ai::ModelConfig {
                    id: "m".into(),
                    name: "Model M".into(),
                    transport: None,
                    limit: None,
                    modalities: None,
                    variants: std::collections::BTreeMap::new(),
                    variant: None,
                    pricing: None,
                    extra: serde_json::Map::new(),
                },
            ))
            .collect(),
            extra: serde_json::Map::new(),
        },
    );
    settings.default_model = Some(crate::config::ai::ModelSelection {
        provider: "p".into(),
        model: "m".into(),
        variant: None,
    });
    state.models = ModelsSnapshot { settings };
    state
}

#[test]
fn toggle_sidebar_flips_flag() {
    let mut state = AppState::demo();
    apply(Action::ToggleSidebar, &mut state);
    assert!(state.sidebar_collapsed);
    apply(Action::ToggleSidebar, &mut state);
    assert!(!state.sidebar_collapsed);
}

#[test]
fn toggle_prompt_flips_flag() {
    let mut state = AppState::demo();
    apply(Action::TogglePrompt, &mut state);
    assert!(state.prompt_collapsed);
    apply(Action::TogglePrompt, &mut state);
    assert!(!state.prompt_collapsed);
}

#[test]
fn collapsing_prompt_clears_focus() {
    let mut state = AppState::demo();
    focus_prompt(&mut state);
    assert!(state.prompt_focused());
    apply(Action::TogglePrompt, &mut state);
    assert!(!state.prompt_focused());
    apply(Action::TogglePrompt, &mut state);
    assert!(!state.prompt_focused());
}

#[test]
fn focus_switches_between_prompt_and_pane() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    focus_prompt(&mut state);
    assert!(state.prompt_focused());
    focus_pane(&mut state, pane);
    assert!(!state.prompt_focused());
    assert_eq!(state.active_tab().layout.focus(), pane);
}

#[test]
fn editor_commands_edit_prompt_text() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    apply_editor(&mut state, EditorCommand::InsertText("ab".into()));
    apply_editor(&mut state, EditorCommand::InsertChar('你'));
    apply_editor(&mut state, EditorCommand::Newline);
    apply_editor(&mut state, EditorCommand::InsertChar('c'));
    assert_eq!(state.prompt.text(), "ab你\nc");
    apply_editor(&mut state, EditorCommand::Backspace);
    apply_editor(&mut state, EditorCommand::Up);
    apply_editor(&mut state, EditorCommand::Home);
    apply_editor(&mut state, EditorCommand::Delete);
    assert_eq!(state.prompt.text(), "b你\n");
}

#[test]
fn readline_commands_apply_to_prompt() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    apply_editor(&mut state, EditorCommand::InsertText("foo bar baz".into()));
    apply_editor(&mut state, EditorCommand::DeleteWordBackward);
    assert_eq!(state.prompt.text(), "foo bar ");
    apply_editor(&mut state, EditorCommand::DeleteToLineStart);
    assert_eq!(state.prompt.text(), "");
    apply_editor(&mut state, EditorCommand::InsertText("foo bar".into()));
    apply_editor(&mut state, EditorCommand::WordLeft);
    assert_eq!(state.prompt.cursor_cell(), Some((0, 4)));
    apply_editor(&mut state, EditorCommand::WordRight);
    assert_eq!(state.prompt.cursor_cell(), Some((0, 7)));
    apply_editor(&mut state, EditorCommand::DeleteToLineEnd);
    assert_eq!(state.prompt.text(), "foo bar");
}

#[test]
fn editor_commands_apply_undo_redo_indent_and_list_newline() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    apply_editor(&mut state, EditorCommand::InsertText("- a".into()));
    apply_editor(&mut state, EditorCommand::NewlineBelow);
    assert_eq!(state.prompt.text(), "- a\n");
    apply_editor(&mut state, EditorCommand::Undo);
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(state.prompt.text(), "- a\n- ");
    apply_editor(&mut state, EditorCommand::Indent);
    assert_eq!(state.prompt.text(), "- a\n  - ");
    apply_editor(&mut state, EditorCommand::Undo);
    assert_eq!(state.prompt.text(), "- a\n- ");
    apply_editor(&mut state, EditorCommand::Redo);
    assert_eq!(state.prompt.text(), "- a\n  - ");
    apply_editor(&mut state, EditorCommand::Outdent);
    assert_eq!(state.prompt.text(), "- a\n- ");
}

#[test]
fn shift_tab_cycles_template_status_inside_block_else_outdents() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    apply_editor(
        &mut state,
        EditorCommand::InsertText(
            "&&& addTemplate --start\n{title: }\nbody\n&&& addTemplate --end".into(),
        ),
    );
    apply_editor(&mut state, EditorCommand::Outdent);
    assert!(
        state.prompt.text().contains("--end in_progress"),
        "{}",
        state.prompt.text()
    );
    apply_editor(&mut state, EditorCommand::Outdent);
    assert!(
        state.prompt.text().contains("--end done"),
        "{}",
        state.prompt.text()
    );

    apply_editor(&mut state, EditorCommand::InsertText("\n  x".into()));
    apply_editor(&mut state, EditorCommand::Outdent);
    assert!(
        state.prompt.text().ends_with("x"),
        "块外反缩进：{}",
        state.prompt.text()
    );
}

#[test]
fn scroll_prompt_moves_viewport_only() {
    let mut state = AppState::demo();
    state.prompt.resize(10, 4);
    apply_editor(
        &mut state,
        EditorCommand::InsertText("1\n2\n3\n4\n5\n6".into()),
    );
    assert_eq!(state.prompt.scroll(), 2);
    scroll_prompt(&mut state, -1);
    assert_eq!(state.prompt.scroll(), 0);
    assert_eq!(state.prompt.cursor_cell(), None);
    scroll_prompt(&mut state, 1);
    assert_eq!(state.prompt.scroll(), 3, "滚轮 3 行 + 底部留白 1 行到上限");
    assert_eq!(
        state.prompt.cursor_cell(),
        Some((2, 1)),
        "滚入留白不改变光标"
    );
    // 向上滚回：滚轮只移动视口，光标原地（仍在视口下方）。
    scroll_prompt(&mut state, -1);
    assert_eq!(state.prompt.scroll(), 0);
    assert_eq!(state.prompt.cursor_cell(), None);
}

#[test]
fn place_prompt_cursor_maps_viewport_cell() {
    let mut state = AppState::demo();
    state.prompt.resize(10, 3);
    apply_editor(&mut state, EditorCommand::InsertText("ab\ncd".into()));
    place_prompt_cursor(&mut state, 0, 1);
    assert_eq!(state.prompt.cursor_cell(), Some((0, 1)));
    place_prompt_cursor(&mut state, 1, 1);
    assert_eq!(state.prompt.cursor_cell(), Some((1, 1)));
}

#[test]
fn prompt_click_dismisses_worktree_chooser_without_text_change() {
    let mut state = AppState::demo();
    // 工作区带 git 元数据：上下文根同步不会把仓库根清成 None 而顺带关掉面板，
    // 关闭必须来自点击本身的处理。
    let workspace = state.active_workspace;
    state.workspaces[workspace].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo"),
        is_linked: false,
        branch: Some("main".into()),
        main_branch: Some("main".into()),
    });
    state.prompt.resize(60, 12);
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    state.prompt.set_worktree_repo(Some(PathBuf::from("/repo")));
    state
        .prompt
        .set_text("&&& addTemplate --start\nbody\n/gitW\n&&& addTemplate --end\n");
    let cursor = state.prompt.text().find("/gitW").expect("slash line") + "/gitW".len();
    state.prompt.set_cursor_offset_for_test(cursor);
    state.prompt.insert_char(' ');
    state.prompt.backspace();
    assert!(state.prompt.slash_confirm(), "opens chooser");
    assert!(state.prompt.worktree_chooser_open());
    let before = state.prompt.text().to_string();
    // 点击同一命令行（视觉第 0 行为块顶边框，第 1 行为起始行，第 2 行为 body，第 3 行为 `/gitWorkTree `）：锚定不变，选择器保持打开。
    place_prompt_cursor(&mut state, 3, 4);
    assert!(
        state.prompt.worktree_chooser_open(),
        "同一行内点击不关闭: {}",
        state.prompt.text()
    );
    // 点击其他行：命令行锚定失配即关闭且不改文本（对齐 lx-agent 的二级面板同步）。
    place_prompt_cursor(&mut state, 0, 1);
    assert!(
        !state.prompt.worktree_chooser_open(),
        "点击其他行关闭选择器"
    );
    assert_eq!(state.prompt.text(), before, "关闭不改文本");
}

#[test]
fn toggle_agents_flips_flag() {
    let mut state = AppState::demo();
    apply(Action::ToggleAgents, &mut state);
    assert!(state.agents_collapsed);
    apply(Action::ToggleAgents, &mut state);
    assert!(!state.agents_collapsed);
}

#[test]
fn resize_syncs_terminal_size() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    resize_panes(&mut state, &[(id, Rect::new(0, 1, 12, 6))]);
    let pane = state.active_tab().pane(id);
    assert_eq!(
        pane.map(|pane| pane.terminal.size()),
        Some(GridSize { cols: 10, rows: 4 })
    );
}

#[test]
fn resize_syncs_prompt_editor_size() {
    let mut state = AppState::demo();
    let id = state.prompt.id();
    // 30 列面板：28 列内容区，顶部 2 行表头（按钮行 + 分割线），最右 1 列预留滚动条槽。
    resize_panes(&mut state, &[(id, Rect::new(70, 0, 30, 20))]);
    assert_eq!(state.prompt.size(), (27, 16));
}

#[test]
fn feed_and_exit_mark_pane() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    let responses = feed_pane(&mut state, id, b"\x1b[6n");
    assert_eq!(String::from_utf8_lossy(&responses), "\x1b[1;1R");
    mark_pane_exited(&mut state, id);
    assert_eq!(
        state.active_tab().pane(id).map(|pane| pane.exited),
        Some(true)
    );
}

#[test]
fn terminal_selection_finish_extracts_text() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    let logs = state.workspaces[0].tabs[1].layout.pane_ids()[0];
    feed_pane(&mut state, logs, b"hello");
    begin_terminal_selection(&mut state, logs, 0, 0);
    drag_terminal_selection(&mut state, logs, 0, 4);
    assert_eq!(
        finish_terminal_selection(&mut state, logs).as_deref(),
        Some("hello")
    );
    assert!(state.terminal_selection.is_none());
}

#[test]
fn terminal_selection_finish_ignores_whitespace_only() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    let logs = state.workspaces[0].tabs[1].layout.pane_ids()[0];
    // 空终端只有空格：拖一块空白选区不应产生可复制文本。
    begin_terminal_selection(&mut state, logs, 0, 0);
    drag_terminal_selection(&mut state, logs, 0, 4);
    assert_eq!(finish_terminal_selection(&mut state, logs), None);
    assert!(state.terminal_selection.is_none());
}

/// 填满终端回滚历史。
fn fill_scrollback(state: &mut AppState, pane: PaneId, lines: usize) {
    let target = state.pane_mut_anywhere(pane).expect("terminal pane");
    for i in 0..lines {
        target.terminal.feed(format!("line {i:02}\r\n").as_bytes());
    }
}

#[test]
fn arm_selection_autoscroll_beyond_edge_scrolls_immediately() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    fill_scrollback(&mut state, pane, 80);
    let inner = Rect::new(0, 5, 40, 10);
    begin_terminal_selection(&mut state, pane, 5, 0);
    drag_terminal_selection(&mut state, pane, 5, 2);

    // 鼠标在内容区上方 3 行：立即滚动 9 行并登记计划。
    arm_selection_autoscroll(&mut state, pane, inner, (2, inner.y - 3), Instant::now());
    let autoscroll = state.selection_autoscroll.expect("autoscroll armed");
    assert_eq!(autoscroll.direction, AutoscrollDirection::Up);
    let target = state.pane_anywhere(pane).expect("terminal pane");
    assert_eq!(target.terminal.display_offset(), 9);

    let before = target.terminal.display_offset();
    assert!(tick(&mut state, Instant::now() + Duration::from_millis(31)));
    let target = state.pane_anywhere(pane).expect("terminal pane");
    assert_eq!(target.terminal.display_offset(), before + 1);
}

#[test]
fn edge_autoscroll_stops_at_scrollback_top() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    fill_scrollback(&mut state, pane, 20);
    let inner = Rect::new(0, 0, 40, 10);
    begin_terminal_selection(&mut state, pane, 5, 0);
    drag_terminal_selection(&mut state, pane, 5, 2);
    let now = Instant::now();
    arm_selection_autoscroll(&mut state, pane, inner, (2, 0), now);
    assert!(state.selection_autoscroll.is_some());

    let mut at = now;
    let mut guard = 0;
    while state.selection_autoscroll.is_some() && guard < 100 {
        at += Duration::from_millis(31);
        tick(&mut state, at);
        guard += 1;
    }
    assert!(guard < 100, "autoscroll must stop by itself");
    assert!(state.selection_autoscroll.is_none());
}

#[test]
fn prompt_selection_wheel_keeps_anchor_and_moves_cursor() {
    let mut state = AppState::demo();
    state.prompt.resize(10, 2);
    apply_editor(
        &mut state,
        EditorCommand::InsertText("1\n2\n3\n4\n5\n6".into()),
    );
    set_prompt_scroll(&mut state, 0);
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 1, 0);

    assert!(wheel_prompt_selection(&mut state, 1, 1, 0));
    let scroll = state.prompt.scroll();
    assert_eq!(scroll, WHEEL_LINES as usize);
    let range = state
        .selection
        .and_then(|selection| selection.range())
        .expect("selection range");
    // 选区是内容行：锚点钉在第 1 行不动，终点跟到鼠标所在视口行（滚动量 + 1）。
    assert_eq!(range.0, (0, 0));
    assert_eq!(range.1.0, scroll as i32 + 1);
    assert_eq!(
        prompt_selection_text(&state).as_deref(),
        Some("1\n2\n3\n4\n5")
    );
}

#[test]
fn terminal_selection_ignores_non_terminal_pane() {
    let mut state = AppState::demo();
    let focus = state.active_tab().layout.focus();
    if let Some(pane) = state.active_tab_mut().pane_mut(focus) {
        pane.kind = PaneKind::Placeholder;
    }
    begin_terminal_selection(&mut state, focus, 0, 0);
    drag_terminal_selection(&mut state, focus, 0, 3);
    assert!(state.terminal_selection.is_none());
    assert_eq!(finish_terminal_selection(&mut state, focus), None);
}

#[test]
fn selection_extracts_prompt_text() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    let prompt = state.prompt.id();
    apply_editor(&mut state, EditorCommand::InsertText("Drag".into()));
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 3);
    assert_eq!(prompt_selection_text(&state).as_deref(), Some("Drag"));
}

#[test]
fn empty_prompt_selection_yields_nothing() {
    let mut state = AppState::demo();
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 3);
    assert_eq!(prompt_selection_text(&state), None);
}

#[test]
fn typing_replaces_prompt_selection() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    apply_editor(&mut state, EditorCommand::InsertText("hello world".into()));
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    assert_eq!(prompt_selection_text(&state).as_deref(), Some("hello"));
    apply_editor(&mut state, EditorCommand::InsertChar('X'));
    assert_eq!(state.prompt.text(), "X world");
    assert!(state.selection.is_none());
}

#[test]
fn delete_keys_remove_prompt_selection() {
    for command in [EditorCommand::Backspace, EditorCommand::Delete] {
        let mut state = AppState::demo();
        state.prompt.resize(20, 5);
        apply_editor(&mut state, EditorCommand::InsertText("hello world".into()));
        let prompt = state.prompt.id();
        begin_selection(&mut state, prompt, 0, 0);
        drag_selection(&mut state, prompt, 0, 4);
        apply_editor(&mut state, command.clone());
        assert_eq!(state.prompt.text(), " world", "{command:?}");
        assert!(state.selection.is_none(), "{command:?}");
    }
}

#[test]
fn scrolling_keeps_prompt_selection_anchor_in_content() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 3);
    let prompt = state.prompt.id();
    apply_editor(
        &mut state,
        EditorCommand::InsertText("a\nb\nc\nd\ne".into()),
    );
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 2, 0);
    assert_eq!(prompt_selection_text(&state).as_deref(), Some("c\nd\ne"));

    scroll_prompt(&mut state, -1);
    assert_eq!(state.prompt.scroll(), 0);
    assert_eq!(prompt_selection_text(&state).as_deref(), Some("c\nd\ne"));
}

#[test]
fn dragging_to_prompt_edge_autoscrolls_and_extends_selection() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 4);
    let prompt = state.prompt.id();
    apply_editor(
        &mut state,
        EditorCommand::InsertText("l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7".into()),
    );
    set_prompt_scroll(&mut state, 1);
    assert_eq!(state.prompt.scroll(), 1);

    let inner = Rect::new(0, 0, 20, 4);
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 3, 1);
    arm_selection_autoscroll(&mut state, prompt, inner, (1, 3), Instant::now());
    let autoscroll = state.selection_autoscroll.expect("edge scroll armed");
    assert_eq!(autoscroll.direction, AutoscrollDirection::Down);
    assert_eq!(
        prompt_selection_text(&state).as_deref(),
        Some("l1\nl2\nl3\nl4")
    );

    let deadline = next_deadline(&state).expect("deadline");
    assert!(tick(&mut state, deadline));
    assert_eq!(state.prompt.scroll(), 2);
    assert_eq!(
        prompt_selection_text(&state).as_deref(),
        Some("l1\nl2\nl3\nl4\nl5")
    );

    // 滚到边界后停止并解除自动滚动。
    state.prompt.scroll_to(4);
    let deadline = next_deadline(&state).expect("deadline");
    assert!(!tick(&mut state, deadline));
    assert!(state.selection_autoscroll.is_none());
}

#[test]
fn autoscroll_arms_only_near_prompt_edges() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 10);
    let prompt = state.prompt.id();
    apply_editor(
        &mut state,
        EditorCommand::InsertText(
            "l0\nl1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nla\nlb\nlc\nld\nle".into(),
        ),
    );
    let inner = Rect::new(0, 0, 20, 10);
    let now = Instant::now();
    begin_selection(&mut state, prompt, 2, 0);
    drag_selection(&mut state, prompt, 5, 0);
    arm_selection_autoscroll(&mut state, prompt, inner, (0, 5), now);
    assert!(state.selection_autoscroll.is_none(), "中部拖动不自动滚动");

    drag_selection(&mut state, prompt, 9, 0);
    arm_selection_autoscroll(&mut state, prompt, inner, (0, 9), now);
    assert!(state.selection_autoscroll.is_some(), "底边拖动自动滚动");
    drag_selection(&mut state, prompt, 5, 0);
    arm_selection_autoscroll(&mut state, prompt, inner, (0, 5), now);
    assert!(state.selection_autoscroll.is_none(), "离开边缘停止");

    // 终端选区同样支持边缘自动滚动（对齐 herdr）。
    let terminal = state.active_tab().layout.focus();
    begin_terminal_selection(&mut state, terminal, 0, 0);
    drag_terminal_selection(&mut state, terminal, 0, 0);
    arm_selection_autoscroll(&mut state, terminal, inner, (0, 9), now);
    assert!(state.selection_autoscroll.is_some(), "终端底边拖动自动滚动");

    clear_selection(&mut state);
    assert!(state.selection_autoscroll.is_none(), "清除选区停止自动滚动");
}

#[test]
fn navigation_clears_prompt_selection_without_editing() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    apply_editor(&mut state, EditorCommand::InsertText("hello".into()));
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    apply_editor(&mut state, EditorCommand::Left);
    assert_eq!(state.prompt.text(), "hello");
    assert!(state.selection.is_none());
}

#[test]
fn end_selection_drag_keeps_only_nonempty_selection() {
    let mut state = AppState::demo();
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    end_selection_drag(&mut state);
    assert!(state.selection.is_none());

    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    end_selection_drag(&mut state);
    let selection = state.selection.expect("selection kept");
    assert!(!selection.is_dragging());
    assert_eq!(selection.range(), Some(((0, 0), (0, 4))));
}

#[test]
fn collapsing_prompt_clears_selection() {
    let mut state = AppState::demo();
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    apply(Action::TogglePrompt, &mut state);
    assert!(state.selection.is_none());
}

#[test]
fn prompt_resize_clears_selection() {
    let mut state = AppState::demo();
    let prompt = state.prompt.id();
    state.prompt.resize(20, 5);
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    resize_panes(&mut state, &[(prompt, Rect::new(0, 0, 30, 8))]);
    assert!(state.selection.is_none());
}

#[test]
fn selection_drag_ignores_other_pane() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    let focus = state.workspaces[0].tabs[0].layout.focus();
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, focus, 2, 2);
    assert_eq!(prompt_selection_text(&state), None);
}

#[test]
fn begin_prompt_resize_clears_selection() {
    let mut state = AppState::demo();
    let focus = state.active_tab().layout.focus();
    begin_selection(&mut state, focus, 0, 0);
    begin_prompt_resize(&mut state);
    assert!(state.selection.is_none());
    assert!(state.resizing_prompt);
}

#[test]
fn begin_selection_clears_prompt_resize() {
    let mut state = AppState::demo();
    let focus = state.active_tab().layout.focus();
    begin_prompt_resize(&mut state);
    begin_selection(&mut state, focus, 0, 0);
    assert!(!state.resizing_prompt);
    assert!(state.selection.is_some());
}

#[test]
fn drag_prompt_only_applies_while_resizing() {
    let mut state = AppState::demo();
    let before = state.prompt_width;
    drag_prompt(&mut state, 40);
    assert_eq!(state.prompt_width, before);
    begin_prompt_resize(&mut state);
    drag_prompt(&mut state, 40);
    assert_eq!(state.prompt_width, 40);
    end_prompt_resize(&mut state);
    assert!(!state.resizing_prompt);
}

#[test]
fn swap_prompt_side_resets_sides_and_restores_expanded() {
    let mut state = AppState::demo();
    state.prompt_collapsed = true;
    swap_prompt_side(&mut state, 76, 30);
    assert!(state.prompt_left);
    assert_eq!(state.prompt_width, 46, "left column takes the rest width");
    assert!(!state.prompt_collapsed, "swap restores both panels");
    assert!(!state.panes_collapsed);

    state.panes_collapsed = true;
    swap_prompt_side(&mut state, 76, 30);
    assert!(!state.prompt_left);
    assert_eq!(state.prompt_width, 30, "right column resets to side width");
    assert!(!state.panes_collapsed);
}

#[test]
fn toggle_panes_flips_flag() {
    let mut state = AppState::demo();
    apply(Action::TogglePanes, &mut state);
    assert!(state.panes_collapsed);
    apply(Action::TogglePanes, &mut state);
    assert!(!state.panes_collapsed);
}

#[test]
fn set_prompt_hover_reports_changes() {
    let mut state = AppState::demo();
    assert!(set_prompt_hover(&mut state, true));
    assert!(!set_prompt_hover(&mut state, true));
    assert!(set_prompt_hover(&mut state, false));
    assert!(!state.prompt_hover);
}

#[test]
fn show_toast_replaces_previous_and_resets_deadline() {
    let mut state = AppState::demo();
    let now = Instant::now();
    show_toast(
        &mut state,
        Toast::new(ToastKind::Default, "first", None, now),
    );
    show_toast(
        &mut state,
        Toast::new(ToastKind::Default, "second", None, now),
    );
    let toast = state.toast.as_ref().expect("toast is shown");
    assert_eq!(toast.message, "second");
    assert_eq!(toast.next_deadline(), Some(now + TOAST_DURATION));
}

#[test]
fn tick_clears_expired_toast_only() {
    let mut state = demo_terminal();
    let now = Instant::now();
    show_toast(
        &mut state,
        Toast::new(ToastKind::Default, "hello", None, now),
    );
    assert!(!tick(
        &mut state,
        now + TOAST_DURATION - Duration::from_millis(1)
    ));
    assert!(state.toast.is_some());
    assert!(tick(&mut state, now + TOAST_DURATION));
    assert!(state.toast.is_none());
    assert!(!tick(&mut state, now + TOAST_DURATION));
}

#[test]
fn toast_hover_suspends_expiry_until_pointer_leaves() {
    let mut state = demo_terminal();
    let now = Instant::now();
    show_toast(
        &mut state,
        Toast::new(ToastKind::Default, "hello", None, now),
    );
    assert!(set_toast_hover(&mut state, true));
    assert!(!set_toast_hover(&mut state, true));
    assert!(!tick(&mut state, now + Duration::from_secs(60)));
    assert!(state.toast.is_some());
    assert_eq!(next_deadline(&state), None);
    assert!(set_toast_hover(&mut state, false));
    assert!(tick(&mut state, now + Duration::from_secs(60)));
    assert!(state.toast.is_none());
}

#[test]
fn hover_without_toast_is_noop() {
    let mut state = demo_terminal();
    assert!(!set_toast_hover(&mut state, true));
    assert_eq!(next_deadline(&state), None);
    dismiss_toast(&mut state);
    assert!(state.toast.is_none());
}

#[test]
fn set_tooltip_target_keeps_timer_for_same_target() {
    let mut state = demo_terminal();
    let now = Instant::now();
    assert!(set_tooltip_target(
        &mut state,
        Some(TooltipTarget::AddTab),
        now
    ));
    assert!(!set_tooltip_target(
        &mut state,
        Some(TooltipTarget::AddTab),
        now + Duration::from_millis(100)
    ));
    assert_eq!(next_deadline(&state), Some(now + TOOLTIP_DELAY));
}

#[test]
fn set_tooltip_target_resets_timer_on_change_and_clears_on_none() {
    let mut state = demo_terminal();
    let now = Instant::now();
    assert!(set_tooltip_target(
        &mut state,
        Some(TooltipTarget::AddTab),
        now
    ));
    let later = now + Duration::from_millis(200);
    assert!(set_tooltip_target(
        &mut state,
        Some(TooltipTarget::Exit),
        later
    ));
    assert_eq!(next_deadline(&state), Some(later + TOOLTIP_DELAY));
    assert!(clear_tooltip(&mut state));
    assert!(state.tooltip.is_none());
    assert!(!clear_tooltip(&mut state));
    assert!(!set_tooltip_target(&mut state, None, now));
}

#[test]
fn tick_reveals_tooltip_at_deadline() {
    let mut state = demo_terminal();
    let now = Instant::now();
    set_tooltip_target(&mut state, Some(TooltipTarget::PromptUndo), now);
    assert!(!tick(
        &mut state,
        now + TOOLTIP_DELAY - Duration::from_millis(1)
    ));
    assert!(
        !state
            .tooltip
            .as_ref()
            .expect("tooltip present")
            .is_visible()
    );
    assert!(tick(&mut state, now + TOOLTIP_DELAY));
    assert!(
        state
            .tooltip
            .as_ref()
            .expect("tooltip present")
            .is_visible()
    );
    assert!(!tick(&mut state, now + TOOLTIP_DELAY));
    assert_eq!(next_deadline(&state), None);
}

#[test]
fn losing_prompt_focus_clears_block_panel() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('#'));
    assert!(state.prompt.panel().is_some());
    let pane = state.active_tab().layout.focus();
    focus_pane(&mut state, pane);
    assert!(state.prompt.panel().is_none());
}

#[test]
fn collapsing_prompt_clears_block_panel() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('-'));
    assert!(state.prompt.panel().is_some());
    apply(Action::TogglePrompt, &mut state);
    assert!(state.prompt.panel().is_none());
}

#[test]
fn panel_keys_are_consumed_before_editing() {
    let mut state = AppState::demo();
    state.prompt.resize(20, 5);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('-'));
    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(state.prompt.panel().map(|panel| panel.active()), Some(1));
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(state.prompt.text(), "- [ ] ");
    assert!(state.prompt.panel().is_none());
    apply_editor(&mut state, EditorCommand::Escape);
    assert_eq!(state.prompt.text(), "- [ ] ");
}

#[test]
fn create_workspace_activates_deduped_cwd_workspace() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    let workspace = state.active_workspace();
    assert_eq!(workspace.name, format!("{} 2", workspace_name()));
    assert_eq!(workspace.tabs.len(), 1);
    assert_eq!(workspace.tabs[0].name, None);
    assert_eq!(workspace.tabs[0].layout.pane_ids().len(), 1);
    assert!(!workspace.name_is_manual);
    assert!(!workspace.is_initial);
    assert!(!state.prompt_focused());
}

#[test]
fn create_workspace_uses_focused_terminal_cwd() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    let cwd = std::path::Path::new("/tmp/focused");
    assert!(update_pane_cwd(&mut state, id, cwd, "focused".to_string()));
    create_workspace(&mut state);
    let workspace = state.active_workspace();
    assert_eq!(workspace.cwd.as_deref(), Some(cwd));
    assert_eq!(workspace.name, "focused");
}

#[test]
fn workspace_scroll_clamps_and_follows_active() {
    let mut state = AppState::demo();
    for _ in 0..15 {
        create_workspace(&mut state);
    }
    assert_eq!(state.workspaces.len(), 16);
    assert!(scroll_workspace_list(&mut state, 3, 10));
    assert_eq!(state.workspace_scroll, 3);
    assert!(ensure_workspace_visible(&mut state, 10));
    assert_eq!(state.workspace_scroll, 6);
    assert!(!ensure_workspace_visible(&mut state, 10));
    assert!(set_workspace_scroll(&mut state, 4, 10));
    assert!(set_workspace_scroll(&mut state, 99, 10));
    assert_eq!(state.workspace_scroll, 6);
    assert!(!scroll_workspace_list(&mut state, 1, 10));
    assert_eq!(workspace_scroll_max(&state, 10), 6);
    assert!(scroll_workspace_list(&mut state, -99, 10));
    assert_eq!(state.workspace_scroll, 0);
    assert!(!clamp_workspace_scroll(&mut state, 16));
    assert!(!clamp_workspace_scroll(&mut state, 1));
}

#[test]
fn switch_workspace_clears_selection_and_prompt_focus() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    let pane = state.active_tab().layout.focus();
    focus_prompt(&mut state);
    begin_selection(&mut state, pane, 0, 0);
    switch_workspace(&mut state, 0);
    assert_eq!(state.active_workspace, 0);
    assert!(!state.prompt_focused());
    assert!(state.selection.is_none());
    switch_workspace(&mut state, 5);
    assert_eq!(state.active_workspace, 0);
}

/// 切/建工作区只刷新目标工作区的 lx 状态行；其它窗格的一次性省略提示不被消耗。
#[test]
fn switch_and_create_workspace_refresh_active_lx_status_model() {
    let mut state = demo_with_default_model();
    create_workspace(&mut state);
    let created = state.active_tab().layout.focus();
    assert_eq!(
        state
            .pane_anywhere(created)
            .expect("created pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "新建工作区后状态行立即显示可用模型"
    );

    let first = state.workspaces[0].tabs[0].layout.focus();
    state
        .pane_mut_anywhere(first)
        .expect("first pane")
        .lx
        .chat
        .status
        .model_name = None;
    state
        .pane_mut_anywhere(created)
        .expect("created pane")
        .lx
        .chat
        .omitted_turns_notice = Some(3);

    switch_workspace(&mut state, 0);
    assert_eq!(
        state
            .pane_anywhere(first)
            .expect("first pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "切回工作区后刷新目标窗格状态行"
    );
    assert_eq!(
        state
            .pane_anywhere(created)
            .expect("created pane")
            .lx
            .chat
            .omitted_turns_notice,
        Some(3),
        "不刷新其它工作区，一次性省略提示保留"
    );
}

/// 在当前菜单浮层中高亮指定命令项。
fn select_menu_command(state: &mut AppState, command: MenuCommand) {
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    let index = menu
        .commands
        .iter()
        .position(|candidate| *candidate == command)
        .expect("command offered by menu");
    set_menu_selection(state, index);
}

#[test]
fn open_workspace_menu_offers_terminal_prompt_rename_and_close() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    open_workspace_menu(&mut state, 0, (10, 5));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.target, OverlayTarget::Workspace(0));
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTerminal,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
            MenuCommand::RenameWorkspace,
            MenuCommand::CloseWorkspace
        ]
    );
    assert_eq!(menu.selected, 0);
}

#[test]
fn open_workspace_menu_hides_close_for_last_workspace() {
    let mut state = AppState::demo();
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTerminal,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
            MenuCommand::RenameWorkspace
        ]
    );
    open_workspace_menu(&mut state, 9, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.target, OverlayTarget::Workspace(0));
}

#[test]
fn open_workspace_list_menu_offers_new_workspace_only() {
    let mut state = AppState::demo();
    open_workspace_list_menu(&mut state, (10, 5));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.target, OverlayTarget::WorkspaceList);
    assert_eq!(menu.commands, vec![MenuCommand::NewWorkspace]);
    assert_eq!(menu.selected, 0);
    assert_eq!(menu.anchor, (10, 5));
}

fn history_menu_entry(name: &str, path: PathBuf) -> WorkspaceHistoryEntry {
    let exists = path.is_dir();
    WorkspaceHistoryEntry {
        name: name.into(),
        path,
        exists,
        name_is_manual: true,
        position: 0,
        trusted: true,
        git: None,
    }
}

fn history_menu_commands(state: &AppState) -> Vec<MenuCommand> {
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    menu.commands.clone()
}

#[test]
fn open_workspace_list_menu_offers_delete_missing_only_in_history_with_missing_entries() {
    let mut state = AppState::demo();
    let missing =
        std::env::temp_dir().join(format!("lx-nonexistent-list-menu-{}", std::process::id()));
    apply_workspace_history(&mut state, vec![history_menu_entry("Missing", missing)]);

    // 活跃工作区视图：即使历史中存在失效条目也不显示 Delete missing。
    open_workspace_list_menu(&mut state, (0, 0));
    assert_eq!(
        history_menu_commands(&state),
        vec![MenuCommand::NewWorkspace]
    );

    // 历史视图且存在失效条目：追加 Delete missing。
    show_workspace_history(&mut state);
    open_workspace_list_menu(&mut state, (0, 0));
    assert_eq!(
        history_menu_commands(&state),
        vec![
            MenuCommand::NewWorkspace,
            MenuCommand::DeleteMissingWorkspaces
        ]
    );

    // 全部条目存在：恢复为仅 New workspace。
    apply_workspace_history(
        &mut state,
        vec![history_menu_entry("Existing", std::env::temp_dir())],
    );
    open_workspace_list_menu(&mut state, (0, 0));
    assert_eq!(
        history_menu_commands(&state),
        vec![MenuCommand::NewWorkspace]
    );
}

#[test]
fn activate_menu_delete_missing_from_list_requires_two_clicks_and_opens_confirm() {
    let mut state = AppState::demo();
    let missing = std::env::temp_dir().join(format!(
        "lx-nonexistent-list-activate-{}",
        std::process::id()
    ));
    apply_workspace_history(&mut state, vec![history_menu_entry("Missing", missing)]);
    show_workspace_history(&mut state);
    open_workspace_list_menu(&mut state, (0, 0));
    if let Some(Overlay::Menu(menu)) = state.overlay.as_mut() {
        menu.selected = 1;
    }

    // 第 1 次点击仅进入行内确认态。
    activate_menu(&mut state);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu stays open on first click");
    };
    assert!(menu.confirming);

    // 第 2 次点击打开 MissingWorkspaces 口令弹窗。
    activate_menu(&mut state);
    assert!(matches!(
        state.overlay,
        Some(Overlay::ConfirmClose(ref c)) if c.target == OverlayTarget::MissingWorkspaces
    ));
}

#[test]
fn activate_menu_new_workspace_from_list_opens_dialog() {
    let mut state = AppState::demo();
    open_workspace_list_menu(&mut state, (0, 0));
    activate_menu(&mut state);

    assert!(matches!(state.overlay, Some(Overlay::NewWorkspace(_))));
    assert_eq!(state.workspaces.len(), 1, "仅打开弹窗，不直接创建工作区");
}

#[test]
fn menu_selection_wraps_and_reports_changes() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    open_workspace_menu(&mut state, 0, (0, 0));
    move_menu_selection(&mut state, -1);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.selected, 4);
    move_menu_selection(&mut state, 1);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.selected, 0);
    assert!(set_menu_selection(&mut state, 1));
    assert!(!set_menu_selection(&mut state, 1));
    assert!(!set_menu_selection(&mut state, 9));
}

#[test]
fn activate_menu_rename_opens_prefilled_input() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    let expected = state.workspaces[1].name.clone();
    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::RenameWorkspace);
    activate_menu(&mut state);
    let Some(Overlay::Rename(rename)) = state.overlay.as_ref() else {
        panic!("rename overlay expected");
    };
    assert_eq!(rename.target, RenameTarget::Workspace(1));
    assert_eq!(rename.input.text(), expected);
    assert_eq!(rename.input.cursor(), expected.chars().count());
}

#[test]
fn activate_menu_close_arms_inline_confirm_and_second_activate_closes() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu should stay open in inline confirm state");
    };
    assert!(menu.confirming);
    assert_eq!(state.workspaces.len(), 2);

    // 切换到其他菜单项时自动复位 confirming。
    move_menu_selection(&mut state, -1);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu still open");
    };
    assert!(!menu.confirming);

    // 重新选中 Close：第一次触发进入确认态，第二次触发真正关闭工作区。
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 1);
}

#[test]
fn overlay_esc_closes_and_enter_dispatches() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    open_workspace_menu(&mut state, 0, (0, 0));
    apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());

    open_workspace_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::RenameWorkspace);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(
        state.overlay.as_ref().map(Overlay::kind),
        Some(OverlayKind::Rename)
    );
    apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());

    open_workspace_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu stays open for inline confirmation");
    };
    assert!(menu.confirming);
    apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 2);
}

#[test]
fn rename_overlay_edits_and_commits_trimmed_name() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::RenameWorkspace);
    activate_menu(&mut state);
    for key in [
        OverlayKey::Backspace,
        OverlayKey::Backspace,
        OverlayKey::Char(' '),
        OverlayKey::Char('a'),
        OverlayKey::Char('p'),
        OverlayKey::Char('i'),
    ] {
        apply_overlay_key(&mut state, key);
    }
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert_eq!(
        state.workspaces[1].name,
        format!("{} api", workspace_name())
    );
}

#[test]
fn rename_overlay_rejects_empty_name() {
    let mut state = AppState::demo();
    let original = state.workspaces[0].name.clone();
    open_workspace_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::RenameWorkspace);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Home);
    for _ in 0..200 {
        apply_overlay_key(&mut state, OverlayKey::Delete);
    }
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(
        state.overlay.as_ref().map(Overlay::kind),
        Some(OverlayKind::Rename)
    );
    assert_eq!(state.workspaces[0].name, original);
}

#[test]
fn inline_confirm_close_removes_workspace_and_keeps_active_identity() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    let active_name = state.active_workspace().name.clone();
    open_workspace_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace().name, active_name);
    assert_eq!(state.active_workspace, 1);

    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 1);
    assert_eq!(state.active_workspace, 0);
}

#[test]
fn close_workspace_refuses_last_workspace() {
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (0, 0),
        target: OverlayTarget::Workspace(0),
        commands: vec![MenuCommand::CloseWorkspace],
        selected: 0,
        confirming: true,
    }));
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 1);
    assert!(state.overlay.is_none());
}

#[test]
fn switch_workspace_swaps_prompt_drafts() {
    let mut state = AppState::demo();
    assert_prompt_slots(&state);
    state.prompt.insert_str("alpha");
    create_workspace(&mut state);
    assert_prompt_slots(&state);
    assert_eq!(state.prompt_workspace(), 1);
    assert_eq!(state.prompt.text(), "", "新工作区使用独立空草稿");

    state.prompt.insert_str("beta");
    switch_workspace(&mut state, 0);
    assert_prompt_slots(&state);
    assert_eq!(state.prompt.text(), "alpha", "切回恢复原工作区草稿");
    switch_workspace(&mut state, 1);
    assert_eq!(state.prompt.text(), "beta");
}

#[test]
fn switch_workspace_defaults_to_temp_and_preserves_open_item() {
    use crate::app::prompt::{PromptEditing, PromptItem};
    let mut state = AppState::demo();
    // 初始工作区默认绑定空临时提示词。
    assert!(
        matches!(
            state.workspaces[0].prompt_panel.editing,
            Some(PromptEditing::Temp(_))
        ),
        "进入应用默认打开临时提示词"
    );
    // 工作区 0 打开条目 10。
    state.workspaces[0].prompt_panel.tree.replace(
        vec![],
        vec![PromptItem::single(10, None, "item", "item body")],
    );
    assert!(edit_prompt_item(&mut state, 0, 10));
    assert_eq!(state.prompt.text(), "item body");

    // 新工作区默认空临时提示词；切回 0 恢复条目编辑。
    create_workspace(&mut state);
    assert_eq!(state.prompt_workspace(), 1);
    assert!(matches!(
        state.workspaces[1].prompt_panel.editing,
        Some(PromptEditing::Temp(_))
    ));
    switch_workspace(&mut state, 0);
    assert_eq!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Item(10)),
        "目标工作区已打开条目：切换保留条目编辑"
    );
    assert_eq!(state.workspaces[0].prompt_panel.mode, PromptMode::Editor);
    assert_eq!(state.prompt.text(), "item body");

    // 树视图（无绑定）切走后回来默认落到新临时提示词。
    show_prompt_tree(&mut state);
    switch_workspace(&mut state, 1);
    switch_workspace(&mut state, 0);
    assert!(
        matches!(
            state.workspaces[0].prompt_panel.editing,
            Some(PromptEditing::Temp(_))
        ),
        "无条目绑定时切换默认打开临时提示词"
    );
    assert_eq!(state.workspaces[0].prompt_panel.mode, PromptMode::Editor);
    assert_eq!(state.prompt.text(), "", "树视图切回重载为空正文");
}

#[test]
fn switch_workspace_parks_temp_and_keeps_blank_default() {
    use crate::app::prompt::PromptEditing;
    let mut state = AppState::demo();
    // 空白 temp 切换走：default temp 保留在列表（清除绑定）；切回绑定同一条。
    let Some(PromptEditing::Temp(first)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound");
    };
    create_workspace(&mut state);
    assert!(
        state.workspaces[0].prompt_panel.temp(first).is_some(),
        "空白 default temp 随切换保留"
    );
    assert_eq!(state.workspaces[0].prompt_panel.editing, None);
    switch_workspace(&mut state, 0);
    assert!(
        matches!(
            state.workspaces[0].prompt_panel.editing,
            Some(PromptEditing::Temp(id)) if id == first
        ),
        "切回绑定原 default temp"
    );

    // 非空 temp 切换走：内容留存，切回恢复绑定与正文。
    let Some(PromptEditing::Temp(second)) = state.workspaces[0].prompt_panel.editing else {
        panic!("temp bound");
    };
    state.prompt.insert_str("parked");
    switch_workspace(&mut state, 1);
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .temp(second)
            .map(|temp| temp.active_content()),
        Some("parked"),
        "切走即提交到 temp"
    );
    switch_workspace(&mut state, 0);
    assert_eq!(
        state.workspaces[0].prompt_panel.editing,
        Some(PromptEditing::Temp(second))
    );
    assert_eq!(state.prompt.text(), "parked");
}

#[test]
fn switch_workspace_recreates_missing_default_temp() {
    use crate::app::prompt::PromptEditing;
    let mut state = AppState::demo();
    // 列表里删除 ws0 的 default temp 后切走再切回：自动补建并绑定。
    show_prompt_tree(&mut state);
    let blank = state.workspaces[0]
        .prompt_panel
        .blank_temp()
        .expect("default temp");
    assert!(delete_prompt_temp(&mut state, 0, blank));
    create_workspace(&mut state);
    switch_workspace(&mut state, 0);
    let panel = &state.workspaces[0].prompt_panel;
    assert!(panel.blank_temp().is_some(), "切回补建 default temp");
    assert!(matches!(panel.editing, Some(PromptEditing::Temp(_))));
    assert_eq!(panel.mode, PromptMode::Editor);
}

/// 断言 prompt 草稿槽位不变量：恰有一处 None，且属于显示中的工作区。
fn assert_prompt_slots(state: &AppState) {
    let empty: Vec<usize> = state
        .workspaces
        .iter()
        .enumerate()
        .filter(|(_, workspace)| workspace.prompt.is_none())
        .map(|(index, _)| index)
        .collect();
    assert_eq!(empty, vec![state.prompt_workspace()]);
}

#[test]
fn pinned_switch_keeps_shown_draft_and_edits_land_in_owner() {
    let mut state = AppState::demo();
    state.prompt.insert_str("alpha");
    create_workspace(&mut state);
    state.prompt.insert_str("beta");
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(1));

    switch_workspace(&mut state, 0);
    assert_eq!(state.active_workspace, 0);
    assert_eq!(state.prompt_workspace(), 1, "钉住时显示来源不随激活切换");
    assert_eq!(state.prompt.text(), "beta");
    state.prompt.insert_str("+gamma");

    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, None);
    assert_eq!(state.prompt.text(), "alpha", "释放后回到激活工作区草稿");
    switch_workspace(&mut state, 1);
    assert_eq!(
        state.prompt.text(),
        "beta+gamma",
        "钉住期间的编辑写回所属工作区"
    );
    assert_prompt_slots(&state);
}

#[test]
fn toggle_prompt_pin_releases_on_explicit_open_prompt() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    switch_workspace(&mut state, 0);
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(0));
    switch_workspace(&mut state, 1);
    assert_eq!(
        state.prompt_workspace(),
        0,
        "钉住期间点击其它工作区不换草稿"
    );

    open_prompt_for_workspace(&mut state, 1);
    assert_eq!(state.prompt_pinned, None, "显式 Open prompt 释放钉住");
    assert_eq!(state.prompt_workspace(), 1);
    assert_eq!(state.prompt_root, state.workspaces[1].cwd.clone());
    assert_prompt_slots(&state);
}

#[test]
fn toggle_prompt_pin_releases_on_pane_open_prompt() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    let pane = state.active_tab().layout.focus();
    switch_workspace(&mut state, 0);
    toggle_prompt_pin(&mut state);
    switch_workspace(&mut state, 1);
    assert_eq!(state.prompt_workspace(), 0);

    open_prompt_for_pane(&mut state, pane);
    assert_eq!(state.prompt_pinned, None, "窗格 Open prompt 释放钉住");
    assert_eq!(state.prompt_workspace(), 1);
    assert_prompt_slots(&state);
}

#[test]
fn close_pinned_workspace_releases_pin() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(1));

    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.workspaces.len(), 1);
    assert_eq!(state.prompt_pinned, None, "被钉工作区关闭即释放");
    assert_eq!(state.prompt_workspace(), 0);
    assert_prompt_slots(&state);
}

#[test]
fn close_workspace_before_pin_remaps_pin_index() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    state.prompt.insert_str("last");
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(2));

    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseWorkspace);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.prompt_pinned, Some(1), "钉住索引随前移重映射");
    assert_eq!(state.prompt_workspace(), 1);
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.prompt.text(), "last", "显示草稿随工作区身份跟随");
    assert_prompt_slots(&state);
}

#[test]
fn create_workspace_while_pinned_keeps_shown_draft() {
    let mut state = AppState::demo();
    state.prompt.insert_str("alpha");
    toggle_prompt_pin(&mut state);
    create_workspace(&mut state);
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.prompt_workspace(), 0);
    assert_eq!(state.prompt.text(), "alpha");

    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt.text(), "", "释放后显示新工作区空草稿");
    assert_prompt_slots(&state);
}

#[test]
fn drag_workspace_remaps_pinned_index() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    state.prompt.insert_str("mark");
    toggle_prompt_pin(&mut state);
    switch_workspace(&mut state, 0);
    assert_eq!(state.prompt_workspace(), 2);

    begin_workspace_drag(&mut state, 2);
    assert!(drag_workspace_to(&mut state, 0));
    assert_eq!(state.prompt_pinned, Some(0), "钉住索引随拖拽重映射");
    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.prompt.text(), "mark", "显示草稿随工作区移动");
    assert_prompt_slots(&state);
}

#[test]
fn ensure_main_workspace_shifts_pinned_index() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    state.workspaces[2].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/repo"),
        checkout_path: PathBuf::from("/repo/linked"),
        is_linked: true,
        branch: Some("feat/x".to_string()),
        main_branch: None,
    });
    state.prompt.insert_str("mark");
    toggle_prompt_pin(&mut state);
    assert_eq!(state.prompt_pinned, Some(2));

    let inserted = worktree::ensure_main_workspace(&mut state, 2).expect("main workspace inserted");
    assert_eq!(inserted, 2);
    assert_eq!(state.prompt_pinned, Some(3), "钉住索引随插入平移");
    assert_eq!(state.prompt_workspace(), 3);
    assert_eq!(state.prompt.text(), "mark", "显示草稿随工作区身份跟随");
    assert_prompt_slots(&state);
}

#[test]
fn pane_prompt_root_binding_is_per_workspace() {
    let mut state = AppState::demo();
    state.prompt_root = Some(PathBuf::from("/bound/a"));
    create_workspace(&mut state);
    assert_eq!(state.prompt_root, None, "新工作区草稿无显式绑定");
    switch_workspace(&mut state, 0);
    assert_eq!(state.prompt_root.as_deref(), Some(Path::new("/bound/a")));
    switch_workspace(&mut state, 1);
    assert_eq!(state.prompt_root, None);
}

#[test]
fn mention_scan_result_routes_to_parked_prompt_draft() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let parked = state.prompt.id();
    create_workspace(&mut state);

    let entries = vec![MentionEntry {
        path: "app.rs".into(),
        is_directory: false,
    }];
    apply_mention_entries(&mut state, parked, generation, entries);
    assert!(
        state.prompt.mention().is_none(),
        "结果不落到显示中的其它草稿"
    );
    switch_workspace(&mut state, 0);
    assert!(state.prompt.mention().is_some(), "切回后挂起草稿已有缓存");
    assert_prompt_slots(&state);
}

#[test]
fn sidebar_resize_only_applies_while_resizing() {
    let mut state = AppState::demo();
    let before = state.sidebar_width;
    drag_sidebar(&mut state, 32);
    assert_eq!(state.sidebar_width, before);
    begin_sidebar_resize(&mut state);
    assert!(state.resizing_sidebar);
    drag_sidebar(&mut state, 32);
    assert_eq!(state.sidebar_width, 32);
    end_sidebar_resize(&mut state);
    assert!(!state.resizing_sidebar);
}

#[test]
fn begin_sidebar_resize_clears_selection() {
    let mut state = AppState::demo();
    let focus = state.active_tab().layout.focus();
    begin_selection(&mut state, focus, 0, 0);
    begin_sidebar_resize(&mut state);
    assert!(state.selection.is_none());
}

#[test]
fn set_sidebar_hover_reports_changes() {
    let mut state = AppState::demo();
    assert!(set_sidebar_hover(&mut state, true));
    assert!(!set_sidebar_hover(&mut state, true));
    assert!(set_sidebar_hover(&mut state, false));
    assert!(!state.sidebar_hover);
}

#[test]
fn drag_workspace_reorders_and_follows_active() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    let names: Vec<String> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.clone())
        .collect();

    switch_workspace(&mut state, 0);
    begin_workspace_drag(&mut state, 0);
    assert!(drag_workspace_to(&mut state, 2));
    assert_eq!(state.workspace_drag, Some(2));
    assert_eq!(state.active_workspace, 2);
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(
        order,
        vec![names[1].as_str(), names[2].as_str(), names[0].as_str()]
    );
    assert!(state.workspaces[2].is_initial);

    end_workspace_drag(&mut state);
    assert!(state.workspace_drag.is_none());
}

#[test]
fn drag_workspace_clamps_and_ignores_noops() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    switch_workspace(&mut state, 0);
    begin_workspace_drag(&mut state, 0);
    assert!(!drag_workspace_to(&mut state, 0));
    assert!(drag_workspace_to(&mut state, 99));
    assert_eq!(state.workspace_drag, Some(1));
    assert_eq!(state.active_workspace, 1);

    end_workspace_drag(&mut state);
    assert!(!drag_workspace_to(&mut state, 0));
}

#[test]
fn drag_workspace_shifts_other_active_workspace() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    switch_workspace(&mut state, 1);
    begin_workspace_drag(&mut state, 0);
    assert!(drag_workspace_to(&mut state, 2));
    assert_eq!(state.active_workspace, 0);
}

#[test]
fn drag_workspace_moves_collapsed_group_as_block() {
    let mut state = AppState::demo();
    let demo = state.workspaces[0].name.clone();
    push_git_workspace(
        &mut state,
        "repo",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.wt/feat",
        git_info("/repo", "/repo/.wt/feat", true, Some("feature/x")),
    );
    state
        .workspaces
        .push(Workspace::single_terminal("tmp".to_string(), None));
    state.collapsed_groups.push(PathBuf::from("/repo"));

    begin_workspace_drag(&mut state, 1);
    assert!(drag_workspace_to(&mut state, 3));
    assert_eq!(state.workspace_drag, Some(2));
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(order, vec![demo.as_str(), "tmp", "repo", "feat"]);
}

#[test]
fn drag_workspace_child_moves_whole_group() {
    let mut state = AppState::demo();
    let demo = state.workspaces[0].name.clone();
    push_git_workspace(
        &mut state,
        "repo",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.wt/feat",
        git_info("/repo", "/repo/.wt/feat", true, Some("feature/x")),
    );
    state
        .workspaces
        .push(Workspace::single_terminal("tmp".to_string(), None));

    begin_workspace_drag(&mut state, 2);
    assert!(drag_workspace_to(&mut state, 0));
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(order, vec!["repo", "feat", demo.as_str(), "tmp"]);
    assert_eq!(state.workspace_drag, Some(1));
}

#[test]
fn drag_workspace_keeps_duplicate_main_independent() {
    let mut state = AppState::demo();
    let demo = state.workspaces[0].name.clone();
    push_git_workspace(
        &mut state,
        "repo",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "repo 2",
        "/repo",
        git_info("/repo", "/repo", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.wt/feat",
        git_info("/repo", "/repo/.wt/feat", true, Some("feature/x")),
    );

    // 拖重复主 checkout 到顶部：只移动它自己，树不动。
    begin_workspace_drag(&mut state, 2);
    assert!(drag_workspace_to(&mut state, 0));
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(order, vec!["repo 2", demo.as_str(), "repo", "feat"]);
    let rows = state.workspace_rows();
    assert!(rows[2].is_parent(), "树根身份按创建序稳定");
    assert!(rows[3].is_child());

    // 拖树（父项）越过重复项：整树移动，重复项相对位置不变。
    begin_workspace_drag(&mut state, 2);
    assert!(drag_workspace_to(&mut state, 0));
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(order, vec!["repo", "feat", "repo 2", demo.as_str()]);
    let rows = state.workspace_rows();
    assert!(rows[0].is_parent());
    assert!(rows[1].is_child());
    assert!(
        !rows[2].is_parent() && !rows[2].is_child(),
        "重复项保持独立顶层行"
    );
}

#[test]
fn workspace_drag_highlight_waits_for_pointer_move() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    begin_workspace_drag(&mut state, 0);
    assert!(!state.workspace_dragging, "按下未移动不整块反显");
    assert!(!drag_workspace_to(&mut state, 0));
    assert!(state.workspace_dragging, "指针移动后进入拖动高亮");
    end_workspace_drag(&mut state);
    assert!(state.workspace_drag.is_none() && !state.workspace_dragging);
}

#[test]
fn drag_workspace_snaps_to_other_group_boundary() {
    let mut state = AppState::demo();
    let demo = state.workspaces[0].name.clone();
    push_git_workspace(
        &mut state,
        "a",
        "/a",
        git_info("/a", "/a", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "a-feat",
        "/a/.wt/feat",
        git_info("/a", "/a/.wt/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "b",
        "/b",
        git_info("/b", "/b", false, Some("main")),
    );
    push_git_workspace(
        &mut state,
        "b-feat",
        "/b/.wt/feat",
        git_info("/b", "/b/.wt/feat", true, Some("feature/x")),
    );

    begin_workspace_drag(&mut state, 1);
    assert!(drag_workspace_to(&mut state, 4));
    let order: Vec<&str> = state
        .workspaces
        .iter()
        .map(|workspace| workspace.name.as_str())
        .collect();
    assert_eq!(order, vec![demo.as_str(), "b", "b-feat", "a", "a-feat"]);
}

#[test]
fn create_tab_appends_and_activates_auto_named_tab() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    assert_eq!(state.active_workspace().tabs.len(), 2);
    assert_eq!(state.active_workspace().active_tab, 1);
    assert_eq!(state.active_tab().name, None);
    assert_eq!(tab_label(1, state.active_tab().name.as_deref()), "tab 2");
    assert!(!state.prompt_focused());
    assert!(state.selection.is_none());
}

/// 在同一供应商下追加 `m2`，用于验证“工作区记忆优先于全局 default”。
fn add_second_model(state: &mut AppState) -> crate::config::ai::ModelSelection {
    let provider = state
        .models
        .settings
        .providers
        .get_mut("p")
        .expect("provider");
    let mut model = provider.models.get("m").expect("model").clone();
    model.id = "m2".into();
    model.name = "Model M2".into();
    provider.models.insert("m2".into(), model);
    crate::config::ai::ModelSelection {
        provider: "p".into(),
        model: "m2".into(),
        variant: None,
    }
}

#[test]
fn create_tab_inherits_workspace_model_over_default() {
    let mut state = demo_with_default_model();
    let second = add_second_model(&mut state);
    state.workspaces[0].lx_model = Some(second.clone());
    create_tab(&mut state);
    let pane = state.active_tab().root_pane().expect("new tab root pane");
    let chat = &state.pane_anywhere(pane).expect("new pane").lx.chat;
    assert_eq!(
        chat.selection,
        Some(second),
        "新标签必须继承本工作区最近使用的模型，而不是全局 default"
    );
    assert_eq!(chat.status.model_name.as_deref(), Some("Model M2"));
}

#[test]
fn split_pane_inherits_workspace_model_over_default() {
    let mut state = demo_with_default_model();
    let second = add_second_model(&mut state);
    state.workspaces[0].lx_model = Some(second.clone());
    let source = state.active_tab().layout.focus();
    assert!(super::menu::split_pane(
        &mut state,
        0,
        0,
        source,
        Direction::Horizontal
    ));
    let created = state
        .active_tab()
        .layout
        .pane_ids()
        .into_iter()
        .find(|pane| *pane != source)
        .expect("new pane");
    let chat = &state.pane_anywhere(created).expect("new pane").lx.chat;
    assert_eq!(
        chat.selection,
        Some(second),
        "分割窗格必须继承本工作区最近使用的模型"
    );
    assert_eq!(chat.status.model_name.as_deref(), Some("Model M2"));
}

#[test]
fn recent_change_refreshes_blank_fallback_panes() {
    let mut state = demo_with_default_model();
    let second = add_second_model(&mut state);
    state.models.settings.default_model = None;
    state.models.settings.recent_models.clear();
    let first = state.active_tab().layout.focus();
    crate::app::update::refresh_lx_status(&mut state, first);
    let second_pane = state
        .active_tab_mut()
        .split_pane(first, Direction::Horizontal)
        .expect("split");
    crate::app::update::refresh_lx_status(&mut state, second_pane);
    assert_eq!(
        state
            .pane_anywhere(first)
            .expect("first")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "初始按首个可用模型显示"
    );
    crate::app::update::remember_model_used(&mut state, &second);
    for pane in [first, second_pane] {
        assert_eq!(
            state
                .pane_anywhere(pane)
                .expect("pane")
                .lx
                .chat
                .status
                .model_name
                .as_deref(),
            Some("Model M2"),
            "recent 变化后空白窗格状态行必须同步，避免显示与发送不一致"
        );
    }
}

#[test]
fn model_selection_updates_workspace_model_memory() {
    let mut state = demo_with_default_model();
    let second = add_second_model(&mut state);
    let pane = state.active_tab().layout.focus();
    crate::app::update::chat::test_hooks::finish_model_selection(&mut state, pane, second.clone());
    assert_eq!(
        state.workspaces[0].lx_model,
        Some(second),
        "/model 采纳必须更新本工作区记忆"
    );
}

#[test]
fn create_tab_initializes_lx_status_model() {
    let mut state = demo_with_default_model();
    create_tab(&mut state);
    let pane = state.active_tab().root_pane().expect("new tab root pane");
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("new pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "新建标签默认是 lx 欢迎页，必须立即解析模型而不是停在 no model"
    );
}

#[test]
fn create_tab_inherits_mention_inventory_from_source_pane() {
    let mut state = AppState::demo();
    let source_id = state.active_tab().root_pane().expect("root pane");
    let role = crate::config::subagents::CustomRoleConfig {
        name: "auditor".into(),
        description: "Audit things".into(),
        system_prompt: "You audit.".into(),
        ..Default::default()
    };
    let mut section = crate::config::subagents::SubagentsSection::default();
    section.roles.push(role);
    let source = state.pane_mut_anywhere(source_id).expect("source pane");
    source.lx.set_mention_subagent_roles(section.all_roles());

    create_tab(&mut state);

    let new_id = state.active_tab().root_pane().expect("new root pane");
    let new_pane = state.pane_mut_anywhere(new_id).expect("new pane");
    let roles = new_pane.lx.mention_subagent_roles();
    assert!(
        roles.iter().any(|role| role.name == "auditor"),
        "custom role inherited: {roles:?}"
    );
}

#[test]
fn switch_tab_switches_and_ignores_out_of_range() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    focus_prompt(&mut state);
    switch_tab(&mut state, 0);
    assert_eq!(state.active_workspace().active_tab, 0);
    assert!(!state.prompt_focused());
    switch_tab(&mut state, 9);
    assert_eq!(state.active_workspace().active_tab, 0);
}

#[test]
fn open_tab_menu_offers_new_rename_and_close() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    open_tab_menu(&mut state, 0, (10, 5));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(
        menu.target,
        OverlayTarget::Tab {
            workspace: 0,
            tab: 0
        }
    );
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTab,
            MenuCommand::RenameTab,
            MenuCommand::CloseTab
        ]
    );
    assert_eq!(menu.selected, 0);
    open_tab_menu(&mut state, 9, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(
        menu.target,
        OverlayTarget::Tab {
            workspace: 0,
            tab: 0
        }
    );
}

#[test]
fn open_tab_menu_hides_close_for_last_tab() {
    let mut state = AppState::demo();
    open_tab_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![MenuCommand::NewTab, MenuCommand::RenameTab]
    );
}

#[test]
fn activate_menu_new_tab_creates_immediately() {
    let mut state = AppState::demo();
    open_tab_menu(&mut state, 0, (0, 0));
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.active_workspace().tabs.len(), 2);
    assert_eq!(state.active_workspace().active_tab, 1);
}

#[test]
fn activate_menu_rename_tab_prefills_auto_title() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    open_tab_menu(&mut state, 1, (0, 0));
    set_menu_selection(&mut state, 1);
    activate_menu(&mut state);
    let Some(Overlay::Rename(rename)) = state.overlay.as_ref() else {
        panic!("rename overlay expected");
    };
    assert_eq!(
        rename.target,
        RenameTarget::Tab {
            workspace: 0,
            tab: 1
        }
    );
    assert_eq!(rename.input.text(), "tab 2");
}

#[test]
fn rename_tab_overlay_commits_custom_name() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    open_tab_menu(&mut state, 1, (0, 0));
    set_menu_selection(&mut state, 1);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Clear);
    for ch in "dev".chars() {
        apply_overlay_key(&mut state, OverlayKey::Char(ch));
    }
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces[0].tabs[1].name.as_deref(), Some("dev"));
    assert_eq!(
        tab_label(1, state.workspaces[0].tabs[1].name.as_deref()),
        "dev"
    );
}

#[test]
fn inline_confirm_close_tab_removes_and_keeps_active_identity() {
    let mut state = AppState::demo();
    create_tab(&mut state);
    create_tab(&mut state);
    assert_eq!(state.active_workspace().active_tab, 2);
    open_tab_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseTab);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.active_workspace().tabs.len(), 2);
    assert_eq!(state.active_workspace().active_tab, 1);

    open_tab_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::CloseTab);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.active_workspace().tabs.len(), 1);
    assert_eq!(state.active_workspace().active_tab, 0);
}

#[test]
fn close_tab_refuses_last_tab() {
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (0, 0),
        target: OverlayTarget::Tab {
            workspace: 0,
            tab: 0,
        },
        commands: vec![MenuCommand::CloseTab],
        selected: 0,
        confirming: true,
    }));
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(state.active_workspace().tabs.len(), 1);
    assert!(state.overlay.is_none());
}

/// demo 状态并把活动标签拆成左右两个窗格；焦点在新窗格。
fn demo_two_panes() -> (AppState, PaneId, PaneId) {
    let mut state = AppState::demo();
    let first = state.active_tab().layout.focus();
    let second = state
        .active_tab_mut()
        .split_pane(first, Direction::Horizontal)
        .expect("split succeeds");
    (state, first, second)
}

/// 右键菜单分割：新 lx 窗格立即解析模型。
#[test]
fn split_pane_from_menu_initializes_lx_status_model() {
    let mut state = demo_with_default_model();
    let source = state.active_tab().layout.focus();
    assert!(super::menu::split_pane(
        &mut state,
        0,
        0,
        source,
        Direction::Horizontal
    ));
    let created = state
        .active_tab()
        .layout
        .pane_ids()
        .into_iter()
        .find(|pane| *pane != source)
        .expect("new pane");
    assert_eq!(
        state
            .pane_anywhere(created)
            .expect("new pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "分割出的 lx 窗格必须立即解析模型"
    );
}

#[test]
fn open_pane_menu_offers_split_switch_prompt_path_and_close() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/lx-tui"));
    open_pane_menu(&mut state, pane, (7, 3));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu overlay expected");
    };
    assert_eq!(menu.anchor, (7, 3));
    assert_eq!(
        menu.target,
        OverlayTarget::Pane {
            workspace: 0,
            tab: 0,
            pane
        }
    );
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::SplitRight,
            MenuCommand::SplitDown,
            MenuCommand::OpenPrompt,
            MenuCommand::SwitchToTerminal,
            MenuCommand::SwitchToWorkspaceCwd,
            MenuCommand::CopyPath,
            MenuCommand::ClosePane
        ]
    );

    state.overlay = None;
    open_pane_menu(&mut state, PaneId::alloc(), (0, 0));
    assert!(state.overlay.is_none());
}

#[test]
fn open_pane_menu_hides_close_and_path_for_last_pane_without_cwd() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = None;
    let only = state.active_tab().layout.focus();
    open_pane_menu(&mut state, only, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::SplitRight,
            MenuCommand::SplitDown,
            MenuCommand::OpenPrompt,
            MenuCommand::SwitchToTerminal
        ]
    );
}

#[test]
fn open_pane_menu_switch_command_follows_target_view() {
    let (mut state, _, pane) = demo_two_panes();
    state.pane_mut_anywhere(pane).expect("pane exists").view = PaneView::Terminal;
    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu overlay expected");
    };
    assert!(menu.commands.contains(&MenuCommand::SwitchToLx));
}

#[test]
fn activate_menu_split_right_creates_pane_inheriting_view() {
    let (mut state, first, _) = demo_two_panes();
    state.pane_mut_anywhere(first).expect("pane exists").view = PaneView::Terminal;
    open_pane_menu(&mut state, first, (0, 0));
    activate_menu(&mut state);

    let tab = state.active_tab();
    assert_eq!(tab.layout.pane_ids().len(), 3);
    let focus = tab.layout.focus();
    assert_ne!(focus, first);
    assert_eq!(tab.pane(focus).expect("new pane").view, PaneView::Terminal);
    assert_eq!(tab.pane(first).expect("source").view, PaneView::Terminal);
}

#[test]
fn activate_menu_split_down_places_pane_below() {
    let mut state = AppState::demo();
    let source = state.active_tab().layout.focus();
    open_pane_menu(&mut state, source, (0, 0));
    set_menu_selection(&mut state, 1);
    activate_menu(&mut state);

    let tab = state.active_tab();
    assert_eq!(tab.layout.pane_ids().len(), 2);
    let new_id = tab.layout.focus();
    let rects = crate::tiling::pane_rects(&tab.layout, Rect::new(0, 0, 80, 20), 10, 3);
    let rect_of = |id: PaneId| rects.iter().find(|(pane, _)| *pane == id).map(|(_, r)| *r);
    assert_eq!(rect_of(source).map(|rect| rect.y), Some(0));
    assert_eq!(rect_of(new_id).map(|rect| rect.y), Some(10));
}

#[test]
fn activate_menu_switch_toggles_only_target_pane() {
    let (mut state, first, second) = demo_two_panes();
    focus_pane(&mut state, first);
    open_pane_menu(&mut state, second, (0, 0));
    set_menu_selection(&mut state, 3);
    activate_menu(&mut state);

    assert_eq!(
        state.active_tab().pane(second).expect("pane exists").view,
        PaneView::Terminal
    );
    assert_eq!(
        state.active_tab().pane(first).expect("pane exists").view,
        PaneView::Lx
    );
    assert_eq!(state.active_tab().layout.focus(), first);
}

#[test]
fn activate_menu_close_pane_arms_inline_confirm_then_closes_pane() {
    let (mut state, _, second) = demo_two_panes();
    open_pane_menu(&mut state, second, (0, 0));
    select_menu_command(&mut state, MenuCommand::ClosePane);
    activate_menu(&mut state);

    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu stays open for inline confirmation");
    };
    assert!(menu.confirming);
    assert_eq!(state.active_tab().layout.pane_ids().len(), 2);

    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    assert_eq!(state.active_tab().layout.pane_ids().len(), 1);
}

#[test]
fn activate_menu_copy_path_from_workspace_emits_effect() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/Users/test/workspace"));
    open_workspace_menu(&mut state, 0, (0, 0));
    select_menu_command(&mut state, MenuCommand::CopyPath);
    activate_menu(&mut state);

    assert_eq!(
        state.effects,
        vec![Effect::CopyToClipboard {
            text: "/Users/test/workspace".to_string(),
            anchor: None,
        }]
    );
}

#[test]
fn open_workspace_menu_hides_copy_path_when_cwd_is_none() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = None;
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert!(!menu.commands.contains(&MenuCommand::CopyPath));
}

#[test]
fn open_workspace_list_menu_never_offers_copy_path() {
    let mut state = AppState::demo();
    open_workspace_list_menu(&mut state, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert_eq!(menu.commands, vec![MenuCommand::NewWorkspace]);
    assert!(!menu.commands.contains(&MenuCommand::CopyPath));
}

#[test]
fn activate_menu_copy_path_from_terminal_pane_prefers_pane_cwd() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-cwd"));
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/term-cwd"));

    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::CopyPath);
    activate_menu(&mut state);

    assert_eq!(
        state.effects,
        vec![Effect::CopyToClipboard {
            text: "/tmp/term-cwd".to_string(),
            anchor: Some(pane),
        }]
    );
}

#[test]
fn activate_menu_copy_path_from_lx_pane_falls_back_to_workspace_cwd() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-cwd"));
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Lx;
    pane_state.cwd = None;

    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::CopyPath);
    activate_menu(&mut state);

    assert_eq!(
        state.effects,
        vec![Effect::CopyToClipboard {
            text: "/tmp/ws-cwd".to_string(),
            anchor: Some(pane),
        }]
    );
}

#[test]
fn open_pane_menu_hides_copy_path_when_both_pane_and_ws_cwd_are_none() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = None;
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = None;

    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu overlay expected");
    };
    assert!(!menu.commands.contains(&MenuCommand::CopyPath));
}

#[test]
fn inline_confirm_close_pane_removes_and_focuses_sibling() {
    let (mut state, first, second) = demo_two_panes();
    assert_eq!(state.active_tab().layout.focus(), second);
    open_pane_menu(&mut state, second, (0, 0));
    select_menu_command(&mut state, MenuCommand::ClosePane);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.active_tab().layout.pane_ids(), vec![first]);
    assert_eq!(state.active_tab().layout.focus(), first);
    assert!(state.active_tab().pane(second).is_none());
}

#[test]
fn toggling_pane_view_or_closing_pane_clears_anchored_toast() {
    let (mut state, _first, second) = demo_two_panes();
    let now = Instant::now();

    // 1. 终端窗格锚定 state.toast 后切换到 Lx 视图：必须清除该窗格锚定的 state.toast。
    state.pane_mut_anywhere(second).expect("pane").view = PaneView::Terminal;
    show_toast_at(
        &mut state,
        Some(second),
        Toast::new(ToastKind::Default, "Copied 5 chars", Some(second), now),
    );
    assert_eq!(
        state.toast.as_ref().and_then(|t| t.anchor),
        Some(second),
        "终端窗格复制写入 state.toast"
    );
    assert!(toggle_pane_view(&mut state, second));
    assert!(
        state.toast.is_none(),
        "切换到 Lx 视图时必须清除锚定在该窗格的 state.toast，避免双框叠画"
    );

    // 2. Lx 窗格有 pane.lx.toast 时切回 Terminal 视图：必须清除 pane.lx.toast。
    show_toast_at(
        &mut state,
        Some(second),
        Toast::new(ToastKind::Default, "Copied 8 chars", Some(second), now),
    );
    assert!(
        state
            .pane_anywhere(second)
            .expect("pane")
            .lx
            .toast
            .is_some()
    );
    assert!(toggle_pane_view(&mut state, second));
    assert!(
        state
            .pane_anywhere(second)
            .expect("pane")
            .lx
            .toast
            .is_none(),
        "切回 Terminal 视图时必须清除残留的 pane.lx.toast"
    );

    // 3. 终端窗格锚定 state.toast 后被关闭：必须清除 state.toast，避免窜位到全屏顶部居中。
    show_toast_at(
        &mut state,
        Some(second),
        Toast::new(ToastKind::Default, "Copied 3 chars", Some(second), now),
    );
    assert!(state.toast.is_some());
    open_pane_menu(&mut state, second, (0, 0));
    select_menu_command(&mut state, MenuCommand::ClosePane);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(
        state.toast.is_none(),
        "关闭被锚定的窗格时必须同步清除其 state.toast"
    );
}

#[test]
fn show_toast_at_clears_anchor_when_anchored_pane_was_closed() {
    let (mut state, _first, second) = demo_two_panes();
    open_pane_menu(&mut state, second, (0, 0));
    select_menu_command(&mut state, MenuCommand::ClosePane);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);
    assert!(state.pane_anywhere(second).is_none());

    show_toast_at(
        &mut state,
        Some(second),
        Toast::new(
            ToastKind::Default,
            "Copied 5 chars",
            Some(second),
            Instant::now(),
        ),
    );
    let toast = state.toast.as_ref().expect("global toast");
    assert_eq!(
        toast.anchor, None,
        "锚点窗格已关闭时必须清空 anchor，降级到屏幕顶部全局可见"
    );
}

#[test]
fn close_pane_refuses_last_pane() {
    let mut state = AppState::demo();
    let only = state.active_tab().layout.focus();
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (0, 0),
        target: OverlayTarget::Pane {
            workspace: 0,
            tab: 0,
            pane: only,
        },
        commands: vec![MenuCommand::ClosePane],
        selected: 0,
        confirming: true,
    }));
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.active_tab().layout.pane_ids(), vec![only]);
}

#[test]
fn inline_confirm_close_pane_clears_transient_state_for_removed_pane() {
    let (mut state, _, second) = demo_two_panes();
    state.terminal_selection = Some(second);
    state.terminal_scroll_drag = Some((second, 3));
    state.selection_autoscroll = Some(SelectionAutoscroll {
        pane: second,
        direction: AutoscrollDirection::Down,
        mouse: (1, 1),
        inner: Rect::new(0, 0, 10, 5),
        next_at: Instant::now(),
    });
    open_pane_menu(&mut state, second, (0, 0));
    select_menu_command(&mut state, MenuCommand::ClosePane);
    activate_menu(&mut state);
    apply_overlay_key(&mut state, OverlayKey::Enter);

    assert!(state.terminal_selection.is_none());
    assert!(state.terminal_scroll_drag.is_none());
    assert!(state.selection_autoscroll.is_none());
}

#[test]
fn create_terminal_in_workspace_appends_terminal_tab_and_activates() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    let target_cwd = state.workspaces[1].cwd.clone();
    state.active_workspace = 0;
    state.set_focus(crate::app::state::FocusedContainer::Prompt);

    create_terminal_in_workspace(&mut state, 1);

    assert_eq!(state.active_workspace, 1);
    let workspace = state.active_workspace();
    assert_eq!(workspace.tabs.len(), 2);
    assert_eq!(workspace.active_tab, 1);
    let pane = workspace.tabs[1].root_pane().expect("root pane exists");
    assert_eq!(
        workspace.tabs[1].pane(pane).expect("pane exists").view,
        PaneView::Terminal
    );
    assert_eq!(state.workspace_cwd_for_pane(pane), target_cwd);
    assert!(!state.prompt_focused());

    create_terminal_in_workspace(&mut state, 9);
    assert_eq!(state.active_workspace().tabs.len(), 2);
}

#[test]
fn activate_menu_new_terminal_targets_clicked_workspace() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    create_workspace(&mut state);
    state.active_workspace = 0;
    open_workspace_menu(&mut state, 1, (0, 0));
    activate_menu(&mut state);

    assert_eq!(state.active_workspace, 1);
    assert_eq!(state.workspaces[1].tabs.len(), 2);
    assert_eq!(state.workspaces[2].tabs.len(), 1);
}

#[test]
fn open_prompt_for_workspace_switches_binds_and_focuses() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    state.workspaces[1].cwd = Some(PathBuf::from("/tmp/target"));
    state.active_workspace = 0;
    state.prompt_collapsed = true;

    open_prompt_for_workspace(&mut state, 1);

    assert_eq!(state.active_workspace, 1);
    assert!(state.prompt_focused());
    assert!(!state.prompt_collapsed);
    assert_eq!(
        state.prompt_root.as_deref(),
        Some(std::path::Path::new("/tmp/target"))
    );
}

#[test]
fn activate_menu_open_prompt_from_workspace_menu_binds_workspace_cwd() {
    let mut state = AppState::demo();
    create_workspace(&mut state);
    state.workspaces[1].cwd = Some(PathBuf::from("/tmp/ws-target"));
    state.active_workspace = 0;
    open_workspace_menu(&mut state, 1, (0, 0));
    select_menu_command(&mut state, MenuCommand::OpenPrompt);
    activate_menu(&mut state);

    assert_eq!(state.active_workspace, 1);
    assert!(state.prompt_focused());
    assert_eq!(
        state.prompt_root.as_deref(),
        Some(std::path::Path::new("/tmp/ws-target"))
    );
}

#[test]
fn open_prompt_for_pane_binds_pane_cwd_and_keeps_workspace() {
    let (mut state, _, pane) = demo_two_panes();
    state.prompt_collapsed = true;
    update_pane_cwd(
        &mut state,
        pane,
        std::path::Path::new("/tmp/pane-dir"),
        "pane-dir".to_string(),
    );

    open_prompt_for_pane(&mut state, pane);

    assert_eq!(state.active_workspace, 0);
    assert!(state.prompt_focused());
    assert!(!state.prompt_collapsed);
    assert_eq!(
        state.prompt_root.as_deref(),
        Some(std::path::Path::new("/tmp/pane-dir"))
    );
}

#[test]
fn open_prompt_for_pane_falls_back_to_workspace_cwd() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-root"));

    open_prompt_for_pane(&mut state, pane);

    assert_eq!(
        state.prompt_root.as_deref(),
        Some(std::path::Path::new("/tmp/ws-root"))
    );
}

#[test]
fn activate_menu_open_prompt_from_pane_menu_binds_pane_cwd() {
    let (mut state, _, pane) = demo_two_panes();
    update_pane_cwd(
        &mut state,
        pane,
        std::path::Path::new("/tmp/pane-dir"),
        "pane-dir".to_string(),
    );
    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::OpenPrompt);
    activate_menu(&mut state);

    assert!(state.prompt_focused());
    assert_eq!(
        state.prompt_root.as_deref(),
        Some(std::path::Path::new("/tmp/pane-dir"))
    );
}

#[test]
fn switch_to_ws_path_arms_inline_confirm_and_returns_cd_command_on_second_activate() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws path"));
    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::SwitchToWorkspaceCwd);
    assert_eq!(activate_menu(&mut state), None);

    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu stays open in inline confirm state");
    };
    assert!(menu.confirming);

    let action = apply_overlay_key(&mut state, OverlayKey::Enter);
    assert_eq!(action, Some((pane, b"cd \"/tmp/ws path\"\n".to_vec())));
    assert!(state.overlay.is_none());
}

#[test]
fn switch_to_ws_path_cancel_returns_no_command() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws"));
    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::SwitchToWorkspaceCwd);
    assert_eq!(activate_menu(&mut state), None);

    assert_eq!(apply_overlay_key(&mut state, OverlayKey::Esc), None);
    assert!(state.overlay.is_none());
}

#[test]
fn switch_cwd_command_escapes_shell_specials() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/a\"b$c\\d`e"));
    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::SwitchToWorkspaceCwd);
    assert_eq!(activate_menu(&mut state), None);

    let Some((target, bytes)) = apply_overlay_key(&mut state, OverlayKey::Enter) else {
        panic!("cd command expected");
    };
    assert_eq!(target, pane);
    let command = String::from_utf8(bytes).expect("command is utf-8");
    assert_eq!(command, "cd \"/tmp/a\\\"b\\$c\\\\d\\`e\"\n");
}

#[test]
fn switch_cwd_confirm_with_missing_pane_returns_none() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws"));
    let pane = state.active_tab().layout.focus();
    state.overlay = Some(Overlay::Menu(Menu {
        anchor: (0, 0),
        target: OverlayTarget::Pane {
            workspace: 0,
            tab: 9,
            pane,
        },
        commands: vec![MenuCommand::SwitchToWorkspaceCwd],
        selected: 0,
        confirming: true,
    }));

    assert_eq!(apply_overlay_key(&mut state, OverlayKey::Enter), None);
    assert!(state.overlay.is_none());
}

#[test]
fn open_pane_menu_offers_sync_ws_when_terminal_has_different_cwd() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-cwd"));
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/term-cwd"));

    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu expected");
    };
    assert!(
        menu.commands
            .contains(&MenuCommand::SyncWorkspaceToTerminalCwd)
    );
}

#[test]
fn open_pane_menu_hides_sync_ws_when_cwd_matches_or_missing_or_lx() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/same-cwd"));

    // Case 1: Terminal view but cwd matches
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/same-cwd"));
    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu expected");
    };
    assert!(
        !menu
            .commands
            .contains(&MenuCommand::SyncWorkspaceToTerminalCwd)
    );

    // Case 2: Terminal view but cwd is None
    state.overlay = None;
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.cwd = None;
    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu expected");
    };
    assert!(
        !menu
            .commands
            .contains(&MenuCommand::SyncWorkspaceToTerminalCwd)
    );

    // Case 3: Lx view with different cwd set
    state.overlay = None;
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Lx;
    pane_state.cwd = Some(PathBuf::from("/tmp/other-cwd"));
    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu expected");
    };
    assert!(
        !menu
            .commands
            .contains(&MenuCommand::SyncWorkspaceToTerminalCwd)
    );
}

#[test]
fn sync_ws_path_arms_inline_confirm_and_updates_all_state_after_trust() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/old-ws"));
    state.workspaces[0].name = "old-ws".to_string();
    state.workspaces[0].name_is_manual = false;
    state.workspaces[0].git = Some(WorkspaceGit {
        repo_root: PathBuf::from("/tmp/old-ws"),
        checkout_path: PathBuf::from("/tmp/old-ws"),
        branch: Some("main".into()),
        main_branch: Some("main".into()),
        is_linked: false,
    });
    state.prompt_root = Some(PathBuf::from("/tmp/old-ws"));

    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/new-term"));

    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::SyncWorkspaceToTerminalCwd);
    // 第一次触发：菜单保持打开并进入行内确认态，尚未发送 CheckTrust。
    activate_menu(&mut state);
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("menu stays open for inline confirmation");
    };
    assert!(menu.confirming);
    assert!(state.effects.is_empty());

    // 第二次触发：关闭菜单并发送信任检查，信任通过后直接完成同步。
    activate_menu(&mut state);
    assert!(state.overlay.is_none());
    let checked = state
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::CheckTrust {
                path,
                root,
                trigger,
            } => Some((path.clone(), root.clone(), trigger.clone())),
            _ => None,
        })
        .expect("trust check queued");
    assert_eq!(checked.0, PathBuf::from("/tmp/new-term"));
    assert!(checked.1.is_none(), "同步路径的仓库归属由事件层后台解析");
    resume_trust(&mut state, checked.2);
    assert!(state.overlay.is_none());

    let ws = &state.workspaces[0];
    assert_eq!(ws.cwd, Some(PathBuf::from("/tmp/new-term")));
    assert_eq!(ws.name, "new-term");
    assert!(ws.git.is_none());
    assert!(state.git_requests.contains(&PathBuf::from("/tmp/new-term")));
    assert_eq!(state.prompt_root, Some(PathBuf::from("/tmp/new-term")));
}

#[test]
fn sync_ws_path_preserves_manual_name() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/old-ws"));
    state.workspaces[0].name = "MyCustomWorkspace".to_string();
    state.workspaces[0].name_is_manual = true;
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/new-term"));

    sync_workspace_cwd(&mut state, 0, pane);
    let ws = &state.workspaces[0];
    assert_eq!(ws.cwd, Some(PathBuf::from("/tmp/new-term")));
    assert_eq!(ws.name, "MyCustomWorkspace");
}

#[test]
fn sync_ws_path_cancel_escapes_without_changes() {
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/old-ws"));
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/new-term"));

    open_pane_menu(&mut state, pane, (0, 0));
    select_menu_command(&mut state, MenuCommand::SyncWorkspaceToTerminalCwd);
    activate_menu(&mut state);
    assert_eq!(apply_overlay_key(&mut state, OverlayKey::Esc), None);
    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces[0].cwd, Some(PathBuf::from("/tmp/old-ws")));
}

#[test]
fn tab_scroll_clamps_and_reports_changes() {
    let mut state = AppState::demo();
    assert!(!set_tab_scroll(&mut state, 0, 5));
    assert!(set_tab_scroll(&mut state, 3, 5));
    assert!(scroll_tab_bar(&mut state, 1, 5));
    assert_eq!(state.tab_scroll, 4);
    assert!(scroll_tab_bar(&mut state, 99, 5));
    assert_eq!(state.tab_scroll, 5);
    assert!(!scroll_tab_bar(&mut state, 1, 5));
    assert!(scroll_tab_bar(&mut state, -99, 5));
    assert_eq!(state.tab_scroll, 0);
    assert!(set_tab_scroll(&mut state, 99, 2));
    assert_eq!(state.tab_scroll, 2);
}

#[test]
fn update_pane_cwd_reports_changes() {
    let mut state = AppState::demo();
    let id = state.active_tab().layout.focus();
    let cwd = std::path::Path::new("/tmp/lx-tui");
    assert!(update_pane_cwd(&mut state, id, cwd, "lx-tui".to_string()));
    assert!(!update_pane_cwd(&mut state, id, cwd, "lx-tui".to_string()));
    assert!(update_pane_cwd(
        &mut state,
        id,
        std::path::Path::new("/tmp/herdr"),
        "herdr".to_string()
    ));
    assert!(state.active_tab().pane(id).is_some_and(|pane| {
        pane.cwd_label.as_deref() == Some("herdr")
            && pane.cwd.as_deref() == Some(std::path::Path::new("/tmp/herdr"))
    }));
}

#[test]
fn mention_panel_keys_are_consumed_before_editing() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![MentionEntry {
            path: "app.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some());
    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(state.prompt.mention().map(|panel| panel.active()), Some(0));
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(state.prompt.text(), "@app.rs ");
    assert!(state.prompt.mention().is_none());
}

/// 构造 `@` 已触发且候选已写入的提及场景。
fn mention_state(entries: Vec<MentionEntry>) -> AppState {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    apply_mention_entries(&mut state, prompt, generation, entries);
    state
}

#[test]
fn enter_folder_key_scopes_panel_and_file_highlight_is_swallowed() {
    let mut state = mention_state(vec![
        MentionEntry {
            path: "src".into(),
            is_directory: true,
        },
        MentionEntry {
            path: "src/app.rs".into(),
            is_directory: false,
        },
    ]);
    apply_editor(&mut state, EditorCommand::EnterFolder);
    assert_eq!(state.prompt.text(), "@src/");
    let panel = state.prompt.mention().expect("scoped panel");
    assert_eq!(panel.scope_name(), Some("src"));
    assert_eq!(panel.items().len(), 1);

    // 高亮文件时 Shift+Enter 被吞掉：不插入换行、不改文本。
    apply_editor(&mut state, EditorCommand::EnterFolder);
    assert_eq!(state.prompt.text(), "@src/");
}

#[test]
fn enter_folder_falls_back_to_newline_when_panel_closed() {
    let mut state = mention_state(vec![MentionEntry {
        path: "src".into(),
        is_directory: true,
    }]);
    apply_editor(&mut state, EditorCommand::Escape);
    assert!(state.prompt.mention().is_none());
    assert!(state.prompt.text().starts_with('@'));
    apply_editor(&mut state, EditorCommand::EnterFolder);
    assert_eq!(state.prompt.text(), "@\n", "面板关闭时回落行尾另起一行");
}

#[test]
fn undo_key_steps_back_folder_levels() {
    let mut state = mention_state(vec![
        MentionEntry {
            path: "src".into(),
            is_directory: true,
        },
        MentionEntry {
            path: "src/ui".into(),
            is_directory: true,
        },
        MentionEntry {
            path: "src/ui/mod.rs".into(),
            is_directory: false,
        },
    ]);
    apply_editor(&mut state, EditorCommand::EnterFolder);
    assert_eq!(state.prompt.text(), "@src/");
    apply_editor(&mut state, EditorCommand::EnterFolder);
    assert_eq!(state.prompt.text(), "@src/ui/");

    // 回退上一级走编辑器撤销。
    apply_editor(&mut state, EditorCommand::Undo);
    assert_eq!(state.prompt.text(), "@src/");
    assert_eq!(
        state.prompt.mention().map(|panel| panel.scope_name()),
        Some(Some("src"))
    );
    apply_editor(&mut state, EditorCommand::Undo);
    assert_eq!(state.prompt.text(), "@");
    assert_eq!(
        state.prompt.mention().map(|panel| panel.scope_name()),
        Some(None)
    );
}

#[test]
fn switching_workspace_root_invalidates_mention_cache() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, first_roots) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![MentionEntry {
            path: "a.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some());

    state.workspaces[0].cwd = Some(std::path::PathBuf::from("/tmp/other"));
    apply_editor(&mut state, EditorCommand::InsertChar('a'));
    assert!(state.prompt.mention().is_none());
    let (_, next_roots) = state
        .prompt
        .take_mention_scan_request()
        .expect("rescan requested");
    assert_ne!(next_roots, first_roots);
    assert_eq!(next_roots, std::path::PathBuf::from("/tmp/other"));
}

#[test]
fn clear_panel_hides_mention_panel_on_focus_loss() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![MentionEntry {
            path: "a.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some());
    let pane = state.active_tab().layout.focus();
    focus_pane(&mut state, pane);
    assert!(state.prompt.mention().is_none());
}

#[test]
fn mouse_mention_hover_select_and_wheel_flow() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt = state.prompt.id();
    apply_mention_entries(
        &mut state,
        prompt,
        generation,
        vec![
            MentionEntry {
                path: "a.rs".into(),
                is_directory: false,
            },
            MentionEntry {
                path: "b.rs".into(),
                is_directory: false,
            },
        ],
    );

    assert!(hover_mention(&mut state, 1));
    assert_eq!(state.prompt.mention().map(|panel| panel.active()), Some(1));
    assert!(!hover_mention(&mut state, 1));
    // 滚轮只滚视口：高亮不动，视口从当前窗口起点偏移并钳制。
    assert!(scroll_mention(&mut state, 1, 0));
    assert_eq!(
        state.prompt.mention().map(|panel| panel.viewport()),
        Some(Some(1))
    );
    assert_eq!(state.prompt.mention().map(|panel| panel.active()), Some(1));
    assert!(!scroll_mention(&mut state, 1, 1), "到底后钳制不循环");
    assert!(scroll_mention(&mut state, -1, 1));
    assert_eq!(
        state.prompt.mention().map(|panel| panel.viewport()),
        Some(Some(0))
    );
    apply_editor(&mut state, EditorCommand::Up);
    assert_eq!(state.prompt.mention().map(|panel| panel.active()), Some(0));
    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(state.prompt.mention().map(|panel| panel.active()), Some(1));
    select_mention(&mut state, 1);
    assert_eq!(state.prompt.text(), "@b.rs ");
    assert!(state.prompt.mention().is_none());
}

#[test]
fn mouse_block_panel_hover_select_and_wheel_flow() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('#'));
    assert!(state.prompt.panel().is_some(), "块命令面板打开");

    assert!(hover_panel(&mut state, 2));
    assert_eq!(state.prompt.panel().map(|panel| panel.active()), Some(2));
    assert_eq!(
        state.prompt.panel().map(|panel| panel.anchor()),
        Some(0),
        "悬停只改高亮，不动窗口锚点"
    );
    assert!(!hover_panel(&mut state, 2));

    // 滚轮只滚视口：高亮与锚点不动。
    assert!(scroll_panel(&mut state, 1, 0));
    assert_eq!(
        state.prompt.panel().map(|panel| panel.viewport()),
        Some(Some(1))
    );
    assert_eq!(state.prompt.panel().map(|panel| panel.active()), Some(2));
    assert!(scroll_panel(&mut state, 99, 1));
    assert_eq!(
        state.prompt.panel().map(|panel| panel.viewport()),
        Some(Some(5))
    );
    assert!(!scroll_panel(&mut state, 1, 5), "到底后钳制不循环");
    assert!(scroll_panel(&mut state, -99, 5));
    assert_eq!(
        state.prompt.panel().map(|panel| panel.viewport()),
        Some(Some(0))
    );

    apply_editor(&mut state, EditorCommand::Up);
    assert_eq!(state.prompt.panel().map(|panel| panel.active()), Some(1));
    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(state.prompt.panel().map(|panel| panel.active()), Some(2));

    select_panel(&mut state, 1);
    assert_eq!(state.prompt.text(), "## ");
    assert!(state.prompt.panel().is_none(), "点选后关闭面板");
}

#[test]
fn toggle_pane_view_flips_target_and_hides_terminal_state() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert_eq!(view(&state, pane), PaneView::Lx);

    assert!(toggle_pane_view(&mut state, pane));
    assert_eq!(view(&state, pane), PaneView::Terminal);
    begin_terminal_selection(&mut state, pane, 0, 0);
    assert_eq!(state.terminal_selection, Some(pane));
    state.terminal_scroll_drag = Some((pane, 0));

    assert!(toggle_pane_view(&mut state, pane));
    assert_eq!(view(&state, pane), PaneView::Lx);
    assert!(state.terminal_selection.is_none(), "切回 lx 清理终端选区");
    assert!(
        state.terminal_scroll_drag.is_none(),
        "切回 lx 清理滚动条拖拽"
    );
    assert!(!toggle_pane_view(&mut state, PaneId::alloc()));
}

#[test]
fn toggling_back_to_lx_does_not_reopen_escaped_mention_panel() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    sync_lx_mention_root(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention_visible()
    );

    apply_lx_input(&mut state, LxInput::Escape);
    assert!(
        !state.pane_anywhere(pane).expect("pane").lx.mention_open(),
        "Esc 关闭并压制"
    );

    assert!(toggle_pane_view(&mut state, pane));
    assert!(toggle_pane_view(&mut state, pane));
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention_visible(),
        "非编辑的视图切换不得解除 Esc 压制"
    );
}

#[test]
fn toggling_terminal_pane_to_lx_initializes_status_model() {
    let mut state = demo_with_default_model();
    let pane = state.active_tab().layout.focus();
    {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.view = PaneView::Terminal;
        target.lx.chat.status = Default::default();
    }
    assert!(toggle_pane_view(&mut state, pane));
    assert_eq!(view(&state, pane), PaneView::Lx);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .chat
            .status
            .model_name
            .as_deref(),
        Some("Model M"),
        "首次进入 lx 视图时必须立即解析模型"
    );
}

/// 窗格视图（测试断言用）。
fn view(state: &AppState, pane: PaneId) -> PaneView {
    state.pane_anywhere(pane).expect("pane exists").view
}

/// 构造工作区 git 元数据。
fn git_info(repo_root: &str, checkout: &str, linked: bool, branch: Option<&str>) -> WorkspaceGit {
    WorkspaceGit {
        repo_root: PathBuf::from(repo_root),
        checkout_path: PathBuf::from(checkout),
        is_linked: linked,
        branch: branch.map(str::to_string),
        main_branch: branch.map(str::to_string),
    }
}

/// 追加一个带 git 元数据的自动命名工作区。
fn push_git_workspace(state: &mut AppState, name: &str, cwd: &str, git: WorkspaceGit) -> usize {
    let mut workspace = Workspace::single_terminal(name.to_string(), Some(PathBuf::from(cwd)));
    workspace.git = Some(git);
    state.workspaces.push(workspace);
    state.workspaces.len() - 1
}

/// 构造一条 git worktree 记录。
fn worktree_entry(path: &str, branch: Option<&str>, bare: bool) -> crate::git::WorktreeEntry {
    crate::git::WorktreeEntry {
        path: PathBuf::from(path),
        branch: branch.map(str::to_string),
        is_bare: bare,
    }
}

#[test]
fn workspace_menu_offers_open_worktree_only_with_git_metadata() {
    let mut state = AppState::demo();
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("workspace menu opens");
    };
    assert!(!menu.commands.contains(&MenuCommand::OpenWorktree));

    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("workspace menu opens");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTerminal,
            MenuCommand::OpenWorktree,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
            MenuCommand::RenameWorkspace
        ]
    );

    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("workspace menu opens");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTerminal,
            MenuCommand::OpenWorktree,
            MenuCommand::ShowGitWorktrees,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
            MenuCommand::RenameWorkspace,
            MenuCommand::CloseWorkspace
        ]
    );
}

/// 右键菜单统一排序规则：新建/打开 → 切换/导航 → 重命名 → 关闭，Close 恒为最后一项。
#[test]
fn menus_follow_new_open_switch_rename_close_order() {
    fn close_is_last(commands: &[MenuCommand]) -> bool {
        matches!(
            commands.last(),
            Some(MenuCommand::CloseWorkspace | MenuCommand::CloseTab | MenuCommand::ClosePane)
        )
    }

    // 工作区：New terminal → Open worktree → Show git worktrees → Open prompt → Copy path → Rename → Close。
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    open_workspace_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("workspace menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTerminal,
            MenuCommand::OpenWorktree,
            MenuCommand::ShowGitWorktrees,
            MenuCommand::OpenPrompt,
            MenuCommand::CopyPath,
            MenuCommand::RenameWorkspace,
            MenuCommand::CloseWorkspace
        ]
    );
    assert!(close_is_last(&menu.commands));

    // 标签：New tab → Rename → Close。
    create_tab(&mut state);
    open_tab_menu(&mut state, 0, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("tab menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::NewTab,
            MenuCommand::RenameTab,
            MenuCommand::CloseTab
        ]
    );
    assert!(close_is_last(&menu.commands));

    // 窗格：Split → Open prompt → Switch → Switch to ws path → Sync → Copy path → Close。
    state.overlay = None;
    let (mut state, _, pane) = demo_two_panes();
    state.workspaces[0].cwd = Some(PathBuf::from("/tmp/ws-cwd"));
    let pane_state = state.pane_mut_anywhere(pane).expect("pane exists");
    pane_state.view = PaneView::Terminal;
    pane_state.cwd = Some(PathBuf::from("/tmp/term-cwd"));
    open_pane_menu(&mut state, pane, (0, 0));
    let Some(Overlay::Menu(menu)) = state.overlay.as_ref() else {
        panic!("pane menu overlay expected");
    };
    assert_eq!(
        menu.commands,
        vec![
            MenuCommand::SplitRight,
            MenuCommand::SplitDown,
            MenuCommand::OpenPrompt,
            MenuCommand::SwitchToLx,
            MenuCommand::SwitchToWorkspaceCwd,
            MenuCommand::SyncWorkspaceToTerminalCwd,
            MenuCommand::CopyPath,
            MenuCommand::ClosePane
        ]
    );
    assert!(close_is_last(&menu.commands));
}

#[test]
fn open_worktree_dialog_requires_git_metadata_and_starts_loading() {
    let mut state = AppState::demo();
    open_worktree_dialog(&mut state, 0);
    assert!(state.overlay.is_none());

    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("worktree dialog opens");
    };
    assert_eq!(dialog.source, 0);
    assert_eq!(dialog.repo_root, PathBuf::from("/repo"));
    assert!(dialog.loading);
    assert!(dialog.entries.is_empty());
}

#[test]
fn apply_worktree_list_fills_entries_and_marks_open_checkouts() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    let linked = push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
            worktree_entry("/repo/.worktrees/notes", None, false),
        ],
        false,
    );
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("worktree dialog stays open");
    };
    assert!(!dialog.loading);
    assert!(!dialog.failed);
    assert_eq!(dialog.entries.len(), 3);
    assert_eq!(dialog.entries[0].already_open, Some(0));
    assert_eq!(dialog.entries[1].already_open, Some(linked));
    assert_eq!(dialog.entries[2].already_open, None);
    assert!(dialog.entries[2].is_linked);
    assert_eq!(dialog.entries[0].status(), WorktreeStatus::Open);
}

#[test]
fn apply_worktree_list_ignores_results_for_other_repo_or_closed_dialog() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/other"),
        vec![worktree_entry("/other", Some("main"), false)],
        false,
    );
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert!(dialog.entries.is_empty());
    assert!(dialog.loading);

    close_overlay(&mut state);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![worktree_entry("/repo", Some("main"), false)],
        false,
    );
    assert!(state.overlay.is_none());
}

#[test]
fn apply_worktree_list_marks_failure_without_entries() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(&mut state, Path::new("/repo"), Vec::new(), true);
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert!(dialog.failed);
    assert!(!dialog.loading);
    assert!(dialog.entries.is_empty());
}

#[test]
fn commit_worktree_open_creates_workspace_with_checkout_cwd_and_git() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
        false,
    );
    apply_worktree_open_key(&mut state, OverlayKey::Down);
    apply_worktree_open_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 1, "信任检查前不创建");
    let Some(Effect::CheckTrust {
        path,
        root,
        trigger,
    }) = state.effects.first().cloned()
    else {
        panic!("trust check queued");
    };
    assert_eq!(path, PathBuf::from("/repo/.worktrees/feat"));
    assert_eq!(
        root,
        Some(PathBuf::from("/repo")),
        "信任目标为仓库主 checkout"
    );
    resume_trust(&mut state, trigger);

    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, 1);
    let opened = state.active_workspace();
    assert_eq!(opened.name, "feat");
    assert_eq!(opened.cwd, Some(PathBuf::from("/repo/.worktrees/feat")));
    let git = opened.git.as_ref().expect("git metadata is carried over");
    assert_eq!(git.repo_root, PathBuf::from("/repo"));
    assert_eq!(git.checkout_path, PathBuf::from("/repo/.worktrees/feat"));
    assert!(git.is_linked);
    assert_eq!(git.branch.as_deref(), Some("feature/x"));
}

#[test]
fn commit_worktree_open_switches_to_existing_workspace_without_duplicate() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    let existing = push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
        false,
    );
    apply_worktree_open_key(&mut state, OverlayKey::Down);
    apply_worktree_open_key(&mut state, OverlayKey::Enter);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.active_workspace, existing);
}

#[test]
fn commit_worktree_open_ignores_empty_dialog() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    commit_worktree_open(&mut state);
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("empty dialog stays open");
    };
    assert!(dialog.loading);
    assert_eq!(state.workspaces.len(), 1);
}

#[test]
fn apply_worktree_open_key_edits_query_and_closes_on_escape() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
        false,
    );
    apply_worktree_open_key(&mut state, OverlayKey::Char('f'));
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert_eq!(dialog.query.text(), "f");
    assert_eq!(dialog.selected_entry_index(), Some(1));

    apply_worktree_open_key(&mut state, OverlayKey::Backspace);
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert_eq!(dialog.query.text(), "");

    apply_worktree_open_key(&mut state, OverlayKey::Char('f'));
    apply_worktree_open_key(&mut state, OverlayKey::Clear);
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert_eq!(dialog.query.text(), "");

    apply_worktree_open_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
}

#[test]
fn set_worktree_open_selection_ignores_out_of_range() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
        false,
    );
    assert!(set_worktree_open_selection(&mut state, 1));
    assert!(!set_worktree_open_selection(&mut state, 1));
    assert!(!set_worktree_open_selection(&mut state, 5));
    let Some(Overlay::WorktreeOpen(dialog)) = state.overlay.as_ref() else {
        panic!("dialog stays open");
    };
    assert_eq!(dialog.selected, 1);
}

#[test]
fn apply_git_refresh_updates_workspaces_with_matching_cwd_only() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo"));
    let other = push_git_workspace(
        &mut state,
        "other",
        "/elsewhere",
        git_info("/x", "/x", false, None),
    );

    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info("/repo", "/repo", false, Some("main"))),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: Vec::new(),
        }),
    );
    assert!(state.workspaces[0].git.is_some());
    assert!(state.workspaces[other].git.is_some());

    apply_git_refresh(
        &mut state,
        Path::new("/repo"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: None,
            repo_root: None,
            worktrees: Vec::new(),
        }),
    );
    assert!(state.workspaces[0].git.is_none());
    assert!(state.workspaces[other].git.is_some());
}

#[test]
fn apply_git_refresh_failure_keeps_old_metadata_and_schedules_retry() {
    let mut state = AppState::demo();
    let cwd = PathBuf::from("/repo");
    state.workspaces[0].cwd = Some(cwd.clone());
    let old = git_info("/repo", "/repo", false, Some("main"));
    state.workspaces[0].git = Some(old.clone());

    apply_git_refresh(&mut state, &cwd, GitRefresh::Failed);

    assert_eq!(
        state.workspaces[0].git.as_ref(),
        Some(&old),
        "查询失败必须保留旧元数据"
    );
    let retry = state.git_retry.get(&cwd).expect("失败必须安排重试");
    assert_eq!(retry.attempts, 1);
    assert!(retry.next_at > Instant::now());
}

#[test]
fn failed_git_refresh_retries_with_backoff_and_clears_on_success() {
    let mut state = AppState::demo();
    let cwd = PathBuf::from("/repo");
    state.workspaces[0].cwd = Some(cwd.clone());
    apply_git_refresh(&mut state, &cwd, GitRefresh::Failed);

    let first_at = state.git_retry[&cwd].next_at;
    assert!(
        !retry_git_queries(&mut state, Instant::now()),
        "未到期不重试"
    );
    assert!(state.git_requests.is_empty());

    assert!(
        retry_git_queries(&mut state, first_at),
        "到期后重新发起查询"
    );
    assert_eq!(state.git_requests, vec![cwd.clone()]);
    assert_eq!(state.git_retry[&cwd].attempts, 2, "重试次数递增");
    assert!(
        state.git_retry[&cwd].next_at > first_at,
        "退避间隔随失败次数增大"
    );

    apply_git_refresh(
        &mut state,
        &cwd,
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info("/repo", "/repo", false, Some("main"))),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: Vec::new(),
        }),
    );
    assert!(!state.git_retry.contains_key(&cwd), "成功后清除重试计划");
}

#[test]
fn request_git_refresh_dedups_pending_cwds_and_take_drains() {
    let mut state = AppState::demo();
    request_git_refresh(&mut state, Path::new("/a"));
    request_git_refresh(&mut state, Path::new("/a"));
    request_git_refresh(&mut state, Path::new("/b"));
    assert_eq!(
        state.git_requests,
        vec![PathBuf::from("/a"), PathBuf::from("/b")]
    );
    let taken = take_git_requests(&mut state);
    assert_eq!(taken, vec![PathBuf::from("/a"), PathBuf::from("/b")]);
    assert!(state.git_requests.is_empty());
}

#[test]
fn toggle_workspace_group_flips_repo_key_and_ignores_plain_workspaces() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    // 未开启列表且无已打开子项时不允许切换折叠。
    toggle_workspace_group(&mut state, 0);
    assert!(state.collapsed_groups.is_empty());

    // 开启「Show git worktrees」或存在已打开子项后，可独立切换折叠态。
    state.shown_git_worktrees.push(PathBuf::from("/repo"));
    toggle_workspace_group(&mut state, 0);
    assert_eq!(state.collapsed_groups, vec![PathBuf::from("/repo")]);
    toggle_workspace_group(&mut state, 0);
    assert!(state.collapsed_groups.is_empty());

    state
        .workspaces
        .push(Workspace::single_terminal("plain".to_string(), None));
    toggle_workspace_group(&mut state, 1);
    assert!(state.collapsed_groups.is_empty());
}

#[test]
fn collapsed_group_scroll_and_visibility_follow_visible_rows() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    push_git_workspace(
        &mut state,
        "notes",
        "/repo/.worktrees/notes",
        git_info("/repo", "/repo/.worktrees/notes", true, Some("notes")),
    );

    assert_eq!(workspace_scroll_max(&state, 2), 1);
    state.collapsed_groups.push(PathBuf::from("/repo"));
    assert_eq!(workspace_scroll_max(&state, 2), 0, "折叠后仅剩父项一行");

    state.active_workspace = 2;
    assert_eq!(workspace_scroll_max(&state, 1), 1);
    state.workspace_scroll = 5;
    assert!(ensure_workspace_visible(&mut state, 1));
    assert_eq!(state.workspace_scroll, 1);
}

#[test]
fn apply_git_refresh_auto_opens_parent_for_first_linked_workspace() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/.worktrees/feat"));
    apply_git_refresh(
        &mut state,
        Path::new("/repo/.worktrees/feat"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info(
                "/repo",
                "/repo/.worktrees/feat",
                true,
                Some("feature/x"),
            )),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: Vec::new(),
        }),
    );

    assert_eq!(state.workspaces.len(), 2);
    assert_eq!(state.workspaces[0].cwd, Some(PathBuf::from("/repo")));
    let parent_git = state.workspaces[0].git.as_ref().expect("parent metadata");
    assert!(!parent_git.is_linked);
    assert_eq!(parent_git.checkout_path, PathBuf::from("/repo"));
    assert_eq!(
        state.workspaces[1].cwd,
        Some(PathBuf::from("/repo/.worktrees/feat"))
    );
    assert_eq!(state.active_workspace, 1, "激活跟随原工作区");

    apply_git_refresh(
        &mut state,
        Path::new("/repo/.worktrees/feat"),
        GitRefresh::Resolved(ResolvedWorkspaceGit {
            checkout: Some(git_info(
                "/repo",
                "/repo/.worktrees/feat",
                true,
                Some("feature/x"),
            )),
            repo_root: Some(PathBuf::from("/repo")),
            worktrees: Vec::new(),
        }),
    );
    assert_eq!(state.workspaces.len(), 2, "已有元数据刷新不重复补开");
}

#[test]
fn ensure_main_workspace_skips_when_parent_is_open() {
    let mut state = AppState::demo();
    state.workspaces[0].git = Some(git_info("/repo", "/repo", false, Some("main")));
    push_git_workspace(
        &mut state,
        "feat",
        "/repo/.worktrees/feat",
        git_info("/repo", "/repo/.worktrees/feat", true, Some("feature/x")),
    );
    assert_eq!(worktree::ensure_main_workspace(&mut state, 1), None);
    assert_eq!(state.workspaces.len(), 2);
}

#[test]
fn commit_worktree_open_auto_opens_parent_before_linked_source() {
    let mut state = AppState::demo();
    state.workspaces[0].cwd = Some(PathBuf::from("/repo/.worktrees/source"));
    state.workspaces[0].git = Some(git_info(
        "/repo",
        "/repo/.worktrees/source",
        true,
        Some("source"),
    ));
    open_worktree_dialog(&mut state, 0);
    apply_worktree_list(
        &mut state,
        Path::new("/repo"),
        vec![
            worktree_entry("/repo", Some("main"), false),
            worktree_entry("/repo/.worktrees/feat", Some("feature/x"), false),
        ],
        false,
    );
    apply_worktree_open_key(&mut state, OverlayKey::Down);
    apply_worktree_open_key(&mut state, OverlayKey::Enter);
    let Some(Effect::CheckTrust { trigger, .. }) = state.effects.first().cloned() else {
        panic!("trust check queued");
    };
    resume_trust(&mut state, trigger);

    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(
        state.workspaces[0].cwd,
        Some(PathBuf::from("/repo")),
        "父项插到仓库首个成员之前"
    );
    assert!(
        state.workspaces[0]
            .git
            .as_ref()
            .is_some_and(|git| !git.is_linked)
    );
    assert_eq!(
        state.workspaces[1].cwd,
        Some(PathBuf::from("/repo/.worktrees/source"))
    );
    assert_eq!(
        state.workspaces[2].cwd,
        Some(PathBuf::from("/repo/.worktrees/feat"))
    );
    assert_eq!(state.active_workspace, 2, "激活跟随新打开的 worktree");

    let rows = state.workspace_rows();
    assert!(rows[0].is_parent());
    assert!(rows[1].is_child() && rows[2].is_child(), "树形结构始终成立");
}

#[test]
fn create_workspace_requests_git_metadata_for_cwd() {
    let mut state = AppState::demo();
    assert!(state.git_requests.is_empty());
    create_workspace(&mut state);
    assert_eq!(state.git_requests.len(), 1);
}

#[test]
fn slash_panel_keys_are_consumed_before_editing() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('/'));
    assert!(state.prompt.slash_panel().is_some());

    // 上下键只移动高亮，不移动文本光标（光标仍在行尾）。
    apply_editor(&mut state, EditorCommand::Down);
    assert_eq!(
        state.prompt.slash_panel().map(|panel| panel.active()),
        Some(1)
    );
    apply_editor(&mut state, EditorCommand::Up);
    assert_eq!(
        state.prompt.slash_panel().map(|panel| panel.active()),
        Some(0)
    );
    assert_eq!(state.prompt.text(), "/");

    // Esc 关闭面板且不改文本，下一次编辑可重新触发。
    apply_editor(&mut state, EditorCommand::Escape);
    assert!(state.prompt.slash_panel().is_none());
    apply_editor(&mut state, EditorCommand::InsertChar('a'));
    assert!(state.prompt.slash_panel().is_some());

    // 回车确认插入标准模板块（标题占位符独立成行）。
    apply_editor(&mut state, EditorCommand::Newline);
    assert!(
        state
            .prompt
            .text()
            .starts_with("&&& addTemplate --start\n{title: }")
    );
    assert!(state.prompt.slash_panel().is_none());
}

#[test]
fn prompt_copy_text_prefers_selection_then_full_text() {
    let mut state = AppState::demo();
    state.prompt.resize(40, 8);
    focus_prompt(&mut state);
    assert_eq!(prompt_copy_text(&state), None, "空 prompt 无复制内容");

    apply_editor(&mut state, EditorCommand::InsertText("hello world".into()));
    assert_eq!(
        prompt_copy_text(&state).as_deref(),
        Some("hello world"),
        "无选区复制全文"
    );

    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    drag_selection(&mut state, prompt, 0, 4);
    assert_eq!(
        prompt_copy_text(&state).as_deref(),
        Some("hello"),
        "有选区优先复制选区"
    );
}

#[test]
fn parse_workspace_path_handles_empty_quotes_and_whitespace() {
    assert_eq!(parse_workspace_path("", None), Ok(None));
    assert_eq!(parse_workspace_path("   ", None), Ok(None));
    assert_eq!(parse_workspace_path("\"\"", None), Ok(None));
    assert_eq!(parse_workspace_path("''", None), Ok(None));
    assert_eq!(parse_workspace_path("  \"\"  ", None), Ok(None));
    assert_eq!(parse_workspace_path("  ''  ", None), Ok(None));
}

#[test]
fn parse_workspace_path_strips_quotes_and_resolves_valid_dir() {
    let tmp = std::env::temp_dir();
    let canonical_tmp = tmp.canonicalize().unwrap_or(tmp);
    let path_str = canonical_tmp.to_string_lossy().to_string();

    let quoted_double = format!("\"{path_str}\"");
    let quoted_single = format!("'{path_str}'");

    assert_eq!(
        parse_workspace_path(&quoted_double, None),
        Ok(Some(canonical_tmp.clone()))
    );
    assert_eq!(
        parse_workspace_path(&quoted_single, None),
        Ok(Some(canonical_tmp.clone()))
    );
}

#[test]
fn parse_workspace_path_expands_relative_and_home() {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    let src_canonical = cwd.join("src").canonicalize().unwrap_or(cwd.join("src"));

    assert_eq!(
        parse_workspace_path("src", Some(&cwd)),
        Ok(Some(src_canonical))
    );

    if let Some(home) = home_dir() {
        let home_canonical = home.canonicalize().unwrap_or(home);
        assert_eq!(parse_workspace_path("~", None), Ok(Some(home_canonical)));
    }
}

#[test]
fn parse_workspace_path_errors_on_nonexistent_or_file() {
    assert_eq!(
        parse_workspace_path("/path/definitely/does_not_exist_abcxyz", None),
        Err(crate::ui::text::TOAST_DIRECTORY_NOT_FOUND)
    );

    // Existing file, not directory
    let cargo_toml = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    if cargo_toml.exists() {
        assert_eq!(
            parse_workspace_path(&cargo_toml.to_string_lossy(), None),
            Err(crate::ui::text::TOAST_PATH_NOT_DIR)
        );
    }
}

#[test]
fn open_new_workspace_dialog_opens_empty_overlay() {
    let mut state = AppState::demo();
    open_new_workspace_dialog(&mut state);
    match &state.overlay {
        Some(Overlay::NewWorkspace(dialog)) => {
            assert_eq!(dialog.input.text(), "");
        }
        other => panic!("expected NewWorkspace overlay, got {other:?}"),
    }
}

#[test]
fn commit_new_workspace_empty_input_uses_active_cwd() {
    let mut state = AppState::demo();
    let initial_count = state.workspaces.len();
    let active_cwd = state.active_workspace().cwd.clone();

    open_new_workspace_dialog(&mut state);
    commit_new_workspace(&mut state);

    assert!(state.overlay.is_none());
    assert_eq!(state.workspaces.len(), initial_count + 1);
    assert_eq!(state.active_workspace().cwd, active_cwd);
}

#[test]
fn commit_new_workspace_valid_path_confirms_in_place_then_grants_trust_and_creates() {
    let mut state = AppState::demo();
    let initial_count = state.workspaces.len();
    let tmp = std::env::temp_dir();
    let canonical_tmp = tmp.canonicalize().unwrap_or(tmp);

    open_new_workspace_dialog(&mut state);
    if let Some(Overlay::NewWorkspace(ref mut dialog)) = state.overlay {
        dialog.input = TextInput::new(canonical_tmp.to_string_lossy());
    }

    // 第 1 次提交：进入弹窗内二次确认态，不关闭弹窗、不直接创建。
    commit_new_workspace(&mut state);
    assert!(
        matches!(state.overlay, Some(Overlay::NewWorkspace(_))),
        "首次提交保持在首个弹窗内进行二次确认"
    );
    assert!(state.workspace_history.new_workspace_confirming);
    assert_eq!(state.workspaces.len(), initial_count, "二次确认前不创建");

    // 第 2 次提交：关闭弹窗、直接记录信任并创建工作区（不弹第二个弹窗）。
    commit_new_workspace(&mut state);
    assert!(state.overlay.is_none(), "二次确认后弹窗关闭");
    assert_eq!(state.workspaces.len(), initial_count + 1);
    assert!(state.effects.iter().any(|effect| matches!(
        effect,
        Effect::GrantTrust { path, .. } if *path == canonical_tmp
    )));
}

#[test]
fn commit_new_workspace_invalid_path_shows_toast_and_keeps_overlay() {
    let mut state = AppState::demo();
    let initial_count = state.workspaces.len();

    open_new_workspace_dialog(&mut state);
    if let Some(Overlay::NewWorkspace(ref mut dialog)) = state.overlay {
        dialog.input = TextInput::new("/nonexistent/directory/path/12345");
    }

    commit_new_workspace(&mut state);

    // Overlay must remain open
    assert!(matches!(state.overlay, Some(Overlay::NewWorkspace(_))));
    // Workspace count unchanged
    assert_eq!(state.workspaces.len(), initial_count);
    // Error toast shown
    let toast = state.toast.as_ref().expect("toast must be shown");
    assert_eq!(toast.kind, ToastKind::Danger);
    assert_eq!(toast.message, crate::ui::text::TOAST_DIRECTORY_NOT_FOUND);
}

#[test]
fn overlay_key_new_workspace_editing_and_lifecycle() {
    let mut state = AppState::demo();
    open_new_workspace_dialog(&mut state);

    // Type characters
    apply_overlay_key(&mut state, OverlayKey::Char('/'));
    apply_overlay_key(&mut state, OverlayKey::Char('t'));
    apply_overlay_key(&mut state, OverlayKey::Char('m'));
    apply_overlay_key(&mut state, OverlayKey::Char('p'));
    match &state.overlay {
        Some(Overlay::NewWorkspace(dialog)) => assert_eq!(dialog.input.text(), "/tmp"),
        _ => panic!("overlay expected"),
    }

    // Clear with Clear command
    apply_overlay_key(&mut state, OverlayKey::Clear);
    match &state.overlay {
        Some(Overlay::NewWorkspace(dialog)) => assert_eq!(dialog.input.text(), ""),
        _ => panic!("overlay expected"),
    }

    // Cancel with Esc command
    apply_overlay_key(&mut state, OverlayKey::Esc);
    assert!(state.overlay.is_none());
}

#[test]
fn overlay_shortcuts_and_selection_lifecycle() {
    let mut state = AppState::demo();
    state.overlay = Some(Overlay::Rename(Rename {
        target: RenameTarget::Workspace(0),
        input: TextInput::new("initial title"),
    }));

    // Ctrl+A / LineStart
    apply_overlay_key(&mut state, OverlayKey::LineStart);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.cursor(), 0),
        _ => panic!("rename expected"),
    }

    // Ctrl+E / LineEnd
    apply_overlay_key(&mut state, OverlayKey::LineEnd);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.cursor(), 13),
        _ => panic!("rename expected"),
    }

    // 选区替换
    if let Some(Overlay::Rename(r)) = state.overlay.as_mut() {
        r.input.set_selection(0, 7); // "initial"
    }
    apply_overlay_key(&mut state, OverlayKey::Char('n'));
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.text(), "n title"),
        _ => panic!("rename expected"),
    }

    // Ctrl+U 删至行首（此时光标在 'n' 之后为 1，删掉 'n' 剩下 " title"）
    apply_overlay_key(&mut state, OverlayKey::DeleteToLineStart);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.text(), " title"),
        _ => panic!("rename expected"),
    }

    // Ctrl+E 移至行尾后再 Ctrl+U 整行被删
    apply_overlay_key(&mut state, OverlayKey::LineEnd);
    apply_overlay_key(&mut state, OverlayKey::DeleteToLineStart);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.text(), ""),
        _ => panic!("rename expected"),
    }

    // Ctrl+Z 撤销
    apply_overlay_key(&mut state, OverlayKey::Undo);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.text(), " title"),
        _ => panic!("rename expected"),
    }

    // Ctrl+Shift+Z / Redo 重做
    apply_overlay_key(&mut state, OverlayKey::Redo);
    match &state.overlay {
        Some(Overlay::Rename(r)) => assert_eq!(r.input.text(), ""),
        _ => panic!("rename expected"),
    }
}

#[test]
fn update_pane_agent_mounts_updates_and_clears() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let snapshot = PaneAgentSnapshot {
        kind: crate::detect::AgentKind::Claude,
        state: crate::detect::AgentState::Working,
        title: Some("✳ task".to_string()),
    };
    assert!(update_pane_agent(&mut state, pane, Some(snapshot.clone())));
    assert_eq!(
        state.active_pane().and_then(|target| target.agent.clone()),
        Some(snapshot.clone())
    );
    assert!(
        !update_pane_agent(&mut state, pane, Some(snapshot)),
        "unchanged snapshot must not dirty the frame"
    );
    assert!(update_pane_agent(&mut state, pane, None));
    assert!(
        state
            .active_pane()
            .and_then(|target| target.agent.as_ref())
            .is_none()
    );
    assert!(!update_pane_agent(&mut state, pane, None));
}

#[test]
fn focus_agent_pane_switches_tab_focus_and_view() {
    use crate::detect::{AgentKind, AgentState};

    let mut state = AppState::demo();
    let first = state.active_tab().layout.focus();
    let snapshot = PaneAgentSnapshot {
        kind: AgentKind::Pi,
        state: AgentState::Idle,
        title: None,
    };
    update_pane_agent(&mut state, first, Some(snapshot.clone()));

    create_tab(&mut state);
    let second = state.active_tab().layout.focus();
    update_pane_agent(&mut state, second, Some(snapshot));
    focus_prompt(&mut state);
    assert_eq!(state.active_workspace().active_tab, 1);

    assert!(focus_agent_pane(&mut state, first));
    assert_eq!(state.active_workspace().active_tab, 0);
    assert_eq!(state.active_tab().layout.focus(), first);
    assert_eq!(
        state.active_tab().pane(first).map(|target| target.view),
        Some(PaneView::Terminal),
        "lx view must switch back to terminal"
    );
    assert!(!state.prompt_focused(), "prompt focus must be released");
}

#[test]
fn focus_agent_pane_rejects_foreign_pane() {
    let mut state = AppState::demo();
    assert!(!focus_agent_pane(&mut state, PaneId::alloc()));
}

#[test]
fn focus_agent_pane_view_switches_between_lx_and_terminal_on_same_pane() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Lx)
    );

    assert!(focus_agent_pane_view(&mut state, pane, PaneView::Terminal));
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Terminal)
    );

    assert!(focus_agent_pane_view(&mut state, pane, PaneView::Lx));
    assert_eq!(
        state.active_tab().pane(pane).map(|target| target.view),
        Some(PaneView::Lx)
    );
}

#[test]
fn agent_panes_follow_active_workspace() {
    use crate::detect::{AgentKind, AgentState};

    let mut state = AppState::demo();
    let first = state.active_tab().layout.focus();
    let snapshot = PaneAgentSnapshot {
        kind: AgentKind::Codex,
        state: AgentState::Idle,
        title: None,
    };
    update_pane_agent(&mut state, first, Some(snapshot));
    assert_eq!(state.agent_panes(), vec![(0, first)]);

    if let Some(target) = state.active_tab_mut().pane_mut(first) {
        target.lx.chat.session_id = Some("ses-1".to_string());
    }
    assert_eq!(
        state.agent_panes(),
        vec![(0, first), (0, first)],
        "pane with active lx session and terminal agent contributes 2 rows"
    );

    create_workspace(&mut state);
    assert!(
        state.agent_panes().is_empty(),
        "agents are scoped to the active workspace"
    );
}

#[test]
fn clamp_agent_scroll_and_close_containers_clear_stale_agent_hover_and_drag() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    if let Some(target) = state.active_tab_mut().pane_mut(pane) {
        target.lx.chat.session_id = Some("ses-hover".to_string());
    }
    state.agent_hover = Some(0);
    state.agent_scroll_drag = Some(0);

    // `/new` 关闭会话后列表变空，`clamp_agent_scroll` 清理越界 hover 与失效拖拽。
    assert!(new_session(&mut state, pane));
    assert!(clamp_agent_scroll(&mut state, 5));
    assert_eq!(state.agent_hover, None);
    assert_eq!(state.agent_scroll_drag, None);

    // 关闭当前激活工作区时同步复位 `agent_scroll`、`agent_hover` 与 `agent_scroll_drag`。
    create_workspace(&mut state);
    state.agent_scroll = 3;
    state.agent_hover = Some(2);
    state.agent_scroll_drag = Some(1);
    let active = state.active_workspace;
    close_workspace(&mut state, active);
    assert_eq!(state.agent_scroll, 0);
    assert_eq!(state.agent_hover, None);
    assert_eq!(state.agent_scroll_drag, None);
}

// ===== 粘贴二级面板按键路由 =====

/// 打开一个含普通文件候选的粘贴面板。
fn open_paste_panel(state: &mut AppState) {
    let anchor = crate::app::prompt::PasteAnchor::at_cursor(state.prompt.cursor());
    let request = state.prompt.begin_paste_read(anchor);
    let candidate = crate::app::prompt::PasteCandidate::external(
        PathBuf::from("/tmp/lx-tui-paste.txt"),
        crate::app::prompt::PasteCandidateKind::File,
    );
    assert!(state.prompt.paste_stage(request, vec![candidate]));
}

#[test]
fn paste_panel_swallows_editing_keys_and_confirms_reference() {
    let mut state = AppState::demo();
    state.prompt.insert_str("see ");
    open_paste_panel(&mut state);
    apply_editor(&mut state, EditorCommand::InsertChar('x'));
    assert_eq!(
        state.prompt.text(),
        "see /tmp/lx-tui-paste.txt ",
        "面板打开时其他按键吞掉，占位文本保持"
    );
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(
        state.prompt.text(),
        "see @[refer-file](/tmp/lx-tui-paste.txt) "
    );
    assert!(state.prompt.paste_panel().is_none(), "确认后关闭面板");
}

#[test]
fn paste_panel_escape_reverts_placeholder() {
    let mut state = AppState::demo();
    state.prompt.set_text("keep ");
    open_paste_panel(&mut state);
    assert_eq!(
        state.prompt.text(),
        "keep /tmp/lx-tui-paste.txt ",
        "先写占位路径"
    );
    apply_editor(&mut state, EditorCommand::Escape);
    assert_eq!(state.prompt.text(), "keep ", "Esc 回滚占位插入");
    assert!(state.prompt.paste_panel().is_none());
    assert!(!state.prompt.can_undo(), "回滚不留撤销步");
}

#[test]
fn paste_panel_takes_priority_over_mention_and_slash() {
    let mut state = AppState::demo();
    apply_editor(&mut state, EditorCommand::InsertText("see @ab".into()));
    let (generation, _root) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan request");
    state.prompt.apply_mention_entries(
        generation,
        vec![crate::app::markdown::MentionEntry {
            path: "abc".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some(), "提及面板打开");
    open_paste_panel(&mut state);
    assert!(state.prompt.paste_panel().is_some());
    apply_editor(&mut state, EditorCommand::Newline);
    assert_eq!(
        state.prompt.text(),
        "see @ab @[refer-file](/tmp/lx-tui-paste.txt) ",
        "Enter 归粘贴面板而非提及面板"
    );
}

#[test]
fn refer_panel_routes_keys_before_slash_and_edits() {
    let mut state = AppState::demo();
    state.prompt.insert_str("@abc 记录\nac");
    assert!(state.prompt.refer_panel().is_some());
    apply_editor(&mut state, EditorCommand::Newline);
    assert!(
        state.prompt.text().ends_with("@abc "),
        "回车确认快捷候选并插入候选原文: {}",
        state.prompt.text()
    );
    state.prompt.undo();
    assert!(state.prompt.text().ends_with("\nac"), "单步撤销回触发词");
}

#[test]
fn lx_refer_panel_triggers_confirms_and_quick_deletes() {
    let mut state = AppState::demo();
    if let Some(pane) = state.active_pane_mut() {
        pane.lx
            .chat
            .messages
            .push(crate::app::state::ChatMessageView {
                sequence: 0,
                id: "msg1".into(),
                role: "user".into(),
                status: "complete".into(),
                turn_index: 0,
                kind: "chat".into(),
                shell: None,
                steps: Vec::new(),
                model_label: None,
                error_code: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                duration_ms: None,
                reports: Vec::new(),
                attachments: vec![crate::db::chat::MessageAttachmentMeta {
                    id: "att".into(),
                    position: 0,
                    kind: crate::db::chat::MessageAttachmentKind::File,
                    label: "src/main.rs".into(),
                    marker_start: None,
                    marker_end: None,
                    source_path: Some("src/main.rs".into()),
                    mime: None,
                    width: None,
                    height: None,
                }],
            });
    }

    apply_lx_input(&mut state, LxInput::Char('m'));
    apply_lx_input(&mut state, LxInput::Char('a'));
    assert!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .refer_panel()
            .is_some()
    );

    apply_lx_input(&mut state, LxInput::Enter);
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "@src/main.rs ");
    assert!(pane.lx.refer_panel().is_none());

    // 快捷删除：空格后按退格，整块删除
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.active_pane().expect("pane").lx.input, "");
}

#[test]
fn lx_input_edits_focused_pane_buffer() {
    let mut state = AppState::demo();
    // demo 状态默认即为 lx 视图。
    for ch in "hi".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Left);
    apply_lx_input(&mut state, LxInput::Char('!'));
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "h!i");
    assert_eq!(pane.lx.cursor, 2);
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Delete);
    assert_eq!(state.active_pane().expect("pane").lx.input, "!i");
    apply_lx_input(&mut state, LxInput::End);
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.active_pane().expect("pane").lx.input, "!");
}

#[test]
fn lx_keyboard_selection_deletes_and_replaces_selection() {
    let mut state = AppState::demo();
    for ch in "hello world".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    // Shift+Ctrl+← 选中最后一个词，Backspace 一步删净。
    apply_lx_input(&mut state, LxInput::SelectWordLeft);
    assert_eq!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("world")
    );
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.active_pane().expect("pane").lx.input, "hello ");

    // Delete 同样优先删除选区。
    apply_lx_input(&mut state, LxInput::SelectAll);
    apply_lx_input(&mut state, LxInput::Delete);
    assert_eq!(state.active_pane().expect("pane").lx.input, "");

    // 输入字符替换选区，并且整次替换只产生一步撤销。
    for ch in "abc".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::SelectAll);
    apply_lx_input(&mut state, LxInput::Char('x'));
    assert_eq!(state.active_pane().expect("pane").lx.input, "x");
    apply_lx_input(&mut state, LxInput::Undo);
    assert_eq!(state.active_pane().expect("pane").lx.input, "abc");
}

#[test]
fn lx_shift_arrows_extend_selection_by_character_and_word() {
    let mut state = AppState::demo();
    for ch in "one two".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::SelectLeft);
    assert_eq!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("o")
    );
    apply_lx_input(&mut state, LxInput::SelectWordLeft);
    assert_eq!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("two")
    );
    apply_lx_input(&mut state, LxInput::SelectHome);
    assert_eq!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("one two")
    );
}

/// 抽出的纯编辑分派必须与 `apply_lx_input` 的编辑结果逐字段一致。
///
/// `Up`/`Down` 不在此列：它们在编辑分派**之前**被历史浏览路由接管，属于面板语义，
/// 不属于纯编辑。
#[test]
fn apply_editor_edit_matches_lx_input_for_every_editor_command() {
    let commands = [
        LxInput::Char('x'),
        LxInput::Char('中'),
        LxInput::Newline,
        LxInput::EnterFolder,
        LxInput::Backspace,
        LxInput::Delete,
        LxInput::Left,
        LxInput::Right,
        LxInput::Home,
        LxInput::LineStart,
        LxInput::End,
        LxInput::LineEnd,
        LxInput::WordLeft,
        LxInput::WordRight,
        LxInput::SelectLeft,
        LxInput::SelectRight,
        LxInput::SelectWordLeft,
        LxInput::SelectWordRight,
        LxInput::SelectHome,
        LxInput::SelectEnd,
        LxInput::SelectUp,
        LxInput::SelectDown,
        LxInput::SelectAll,
        LxInput::DocStart,
        LxInput::DocEnd,
        LxInput::SelectDocStart,
        LxInput::SelectDocEnd,
        LxInput::DeleteToLineStart,
        LxInput::DeleteToLineEnd,
        LxInput::DeleteWordBackward,
        LxInput::DeleteWordForward,
        LxInput::Undo,
        LxInput::Redo,
        LxInput::Clear,
    ];
    for command in commands {
        let mut routed = AppState::demo();
        let mut direct = AppState::demo();
        for ch in "ab cd\n中文".chars() {
            apply_lx_input(&mut routed, LxInput::Char(ch));
        }
        for ch in "ab cd\n中文".chars() {
            let pane = direct.active_pane_mut().expect("pane");
            super::pane::apply_editor_edit(&mut pane.lx, LxInput::Char(ch));
        }
        for _ in 0..3 {
            apply_lx_input(&mut routed, LxInput::Left);
            let pane = direct.active_pane_mut().expect("pane");
            super::pane::apply_editor_edit(&mut pane.lx, LxInput::Left);
        }
        apply_lx_input(&mut routed, command);
        let pane = direct.active_pane_mut().expect("pane");
        super::pane::apply_editor_edit(&mut pane.lx, command);
        let routed = routed.active_pane().expect("pane");
        let direct = direct.active_pane().expect("pane");
        assert_eq!(routed.lx.input, direct.lx.input, "{command:?} 的正文");
        assert_eq!(routed.lx.cursor, direct.lx.cursor, "{command:?} 的光标");
        assert_eq!(
            routed.lx.input_mode(),
            direct.lx.input_mode(),
            "{command:?} 的模式"
        );
        assert_eq!(
            routed.lx.revision(),
            direct.lx.revision(),
            "{command:?} 的修订号"
        );
    }
}

#[test]
fn lx_input_ignored_on_terminal_view() {
    let mut state = demo_terminal();
    apply_lx_input(&mut state, LxInput::Char('x'));
    assert!(state.active_pane().expect("pane").lx.input.is_empty());
}

#[test]
fn lx_entry_and_selection_roundtrip() {
    use crate::app::state::LxEntry;
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_lx_entry(&mut state, pane, LxEntry::Automation);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.entry,
        LxEntry::Automation
    );

    begin_lx_selection(&mut state, pane, 1, 2);
    drag_lx_selection(&mut state, pane, 3, 4);
    let selection = take_lx_selection(&mut state).expect("selection");
    assert_eq!(selection.pane(), pane);
    assert_eq!(selection.range(), Some(((1, 2), (3, 4))));
    assert!(state.lx_selection.is_none(), "取走后清空");

    // 未拖动（空选区）范围为 None。
    begin_lx_selection(&mut state, pane, 2, 2);
    assert!(
        take_lx_selection(&mut state)
            .expect("selection")
            .range()
            .is_none()
    );
}

#[test]
fn clear_selection_clears_lx_selection() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    begin_lx_selection(&mut state, pane, 0, 0);
    assert!(state.lx_selection.is_some());
    clear_selection(&mut state);
    assert!(state.lx_selection.is_none());
}

#[test]
fn lx_newline_only_on_shift_enter_command() {
    let mut state = AppState::demo();
    for ch in "ab".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    apply_lx_input(&mut state, LxInput::Char('c'));
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "ab\nc");
    assert_eq!(pane.lx.cursor, 4);
}

#[test]
fn lx_vertical_movement_keeps_column() {
    let mut state = AppState::demo();
    for ch in "abcd".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    for ch in "ef".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Home);
    apply_lx_input(&mut state, LxInput::Right);
    apply_lx_input(&mut state, LxInput::Right);
    // 第 2 行第 2 列 -> 上移回第 1 行第 2 列。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.cursor, 2);
    apply_lx_input(&mut state, LxInput::Down);
    assert_eq!(state.active_pane().expect("pane").lx.cursor, 7);
}

#[test]
fn lx_wheel_scrolls_input_viewport() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.resize(2, 2);
        lx.insert_str("abcdef");
    }
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.scroll(), 1);
    assert!(
        scroll_lx_input(&mut state, pane, -1),
        "向上滚轮移动输入框视口"
    );
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.scroll(), 0);
    assert!(
        scroll_lx_input(&mut state, pane, 1),
        "向下滚轮移动输入框视口"
    );
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.scroll(), 1);
}

#[test]
fn lx_input_selection_roundtrip() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        lx.resize(10, 5);
        for ch in "hello".chars() {
            lx.insert_char(ch);
        }
    }
    begin_lx_input_selection(&mut state, pane, 0, 1);
    drag_lx_input_selection(&mut state, pane, 0, 4);
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("ell")
    );
    assert_eq!(
        take_lx_input_selection(&mut state).map(|(_, text)| text),
        Some("ell".to_string())
    );
    assert!(
        !state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .has_text_selection()
    );
    assert!(state.lx_input_drag.is_none());
}

#[test]
fn lx_markdown_panel_navigates_and_accepts() {
    let mut state = AppState::demo();
    apply_lx_input(&mut state, LxInput::Char('#'));
    assert!(state.active_pane().expect("pane").lx.panel.is_some());
    // 下移高亮到 Heading 2，Tab 采纳。
    apply_lx_input(&mut state, LxInput::Down);
    apply_lx_input(&mut state, LxInput::Tab);
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "## ");
    assert_eq!(pane.lx.cursor, 3);
}

#[test]
fn lx_markdown_panel_escape_closes() {
    let mut state = AppState::demo();
    apply_lx_input(&mut state, LxInput::Char('-'));
    assert!(state.active_pane().expect("pane").lx.panel.is_some());
    apply_lx_input(&mut state, LxInput::Escape);
    assert!(state.active_pane().expect("pane").lx.panel.is_none());
}

#[test]
fn lx_panel_up_down_do_not_move_cursor() {
    let mut state = AppState::demo();
    apply_lx_input(&mut state, LxInput::Char('#'));
    let before = state.active_pane().expect("pane").lx.cursor;
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Down);
    assert_eq!(state.active_pane().expect("pane").lx.cursor, before);
}

#[test]
fn lx_enter_accepts_markdown_panel() {
    let mut state = AppState::demo();
    apply_lx_input(&mut state, LxInput::Char('#'));
    assert!(state.active_pane().expect("pane").lx.panel.is_some());
    apply_lx_input(&mut state, LxInput::Enter);
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "# ", "Enter 采纳高亮候选并回显到输入框");
    assert_eq!(pane.lx.cursor, 2);
}

#[test]
fn lx_enter_without_panel_is_reserved() {
    let mut state = AppState::demo();
    for ch in "hi".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.active_pane().expect("pane").lx.input,
        "hi",
        "无面板时 Enter 不动作"
    );
}

#[test]
fn lx_word_and_line_shortcuts() {
    let mut state = AppState::demo();
    for ch in "hello world".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::WordLeft);
    assert_eq!(state.active_pane().expect("pane").lx.cursor, 6);
    apply_lx_input(&mut state, LxInput::DeleteWordBackward);
    assert_eq!(state.active_pane().expect("pane").lx.input, "world");
    apply_lx_input(&mut state, LxInput::DeleteToLineEnd);
    assert_eq!(state.active_pane().expect("pane").lx.input, "");
}

#[test]
fn lx_undo_redo_roundtrip() {
    let mut state = AppState::demo();
    apply_lx_input(&mut state, LxInput::Char('a'));
    apply_lx_input(&mut state, LxInput::Char('b'));
    apply_lx_input(&mut state, LxInput::Undo);
    assert_eq!(state.active_pane().expect("pane").lx.input, "a");
    apply_lx_input(&mut state, LxInput::Redo);
    assert_eq!(state.active_pane().expect("pane").lx.input, "ab");
}

#[test]
fn lx_shift_enter_continues_bullet_list() {
    let mut state = AppState::demo();
    for ch in "- item".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    assert_eq!(state.active_pane().expect("pane").lx.input, "- item\n- ");
}

#[test]
fn lx_shift_enter_increments_ordered_list() {
    let mut state = AppState::demo();
    for ch in "1. a".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    assert_eq!(state.active_pane().expect("pane").lx.input, "1. a\n2. ");
}

#[test]
fn lx_shift_enter_on_empty_list_item_exits_level() {
    let mut state = AppState::demo();
    for ch in "- ".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    assert_eq!(state.active_pane().expect("pane").lx.input, "");
}

#[test]
fn lx_shift_enter_plain_line_is_plain_newline() {
    let mut state = AppState::demo();
    for ch in "hello".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    assert_eq!(state.active_pane().expect("pane").lx.input, "hello\n");
}

#[test]
fn lx_ctrl_u_deletes_newline_at_line_start() {
    let mut state = AppState::demo();
    for ch in "ab".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Newline);
    apply_lx_input(&mut state, LxInput::DeleteToLineStart);
    assert_eq!(
        state.active_pane().expect("pane").lx.input,
        "ab",
        "行首 Ctrl+U 删除换行并合并上一行"
    );
}

#[test]
fn lx_ctrl_c_clears_input() {
    let mut state = AppState::demo();
    for ch in "hello".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Clear);
    let pane = state.active_pane().expect("pane");
    assert!(pane.lx.input.is_empty());
    assert_eq!(pane.lx.cursor, 0);
}

// ===== lx `@` 提及面板 =====

/// 为窗格设置 cwd（同步有效根的前置）。
fn set_pane_cwd(state: &mut AppState, id: PaneId, path: &str) {
    if let Some(pane) = state.pane_mut_anywhere(id) {
        pane.cwd = Some(PathBuf::from(path));
    }
}

/// 键入 `@` 查询并写入缓存候选：同步根 → 发起扫描 → 采纳结果。
fn seed_lx_mention(state: &mut AppState, id: PaneId, query: &str, entries: Vec<MentionEntry>) {
    sync_lx_mention_root(state, id);
    for ch in query.chars() {
        if let Some(pane) = state.pane_mut_anywhere(id) {
            pane.lx.insert_char(ch);
        }
    }
    let (generation, root) = state
        .pane_mut_anywhere(id)
        .and_then(|pane| pane.lx.take_mention_scan_request())
        .expect("scan request");
    apply_lx_mention_entries(
        state,
        id,
        MentionScanOwner::Main,
        generation,
        &root,
        entries,
    );
}

#[test]
fn lx_mention_root_prefers_pane_cwd_then_workspace() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = Some(PathBuf::from("/ws"));
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/ws")),
        "pane cwd 为空回退工作区 cwd"
    );
    set_pane_cwd(&mut state, pane, "/pane");
    assert_eq!(
        lx_mention_root_for_pane(&state, pane),
        Some(PathBuf::from("/pane")),
        "pane cwd 优先"
    );
}

#[test]
fn lx_mention_scan_request_only_when_visible_and_triggered() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    sync_lx_mention_root(&mut state, pane);
    // 无 @ 触发：不发起。
    assert!(take_lx_mention_scan_requests(&mut state).is_empty());
    // 键入 @：发起请求，带窗格、代号与根。
    apply_lx_input(&mut state, LxInput::Char('@'));
    let requests = take_lx_mention_scan_requests(&mut state);
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, pane);
    assert_eq!(requests[0].3, PathBuf::from("/root"));
    // 在途（未回执）时不再重复发起。
    assert!(take_lx_mention_scan_requests(&mut state).is_empty());
    // 切到终端视图不发起。
    toggle_pane_view(&mut state, pane);
    assert!(take_lx_mention_scan_requests(&mut state).is_empty());
}

#[test]
fn lx_mention_root_change_invalidates_inflight_result() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/a");
    sync_lx_mention_root(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Char('@'));
    let (_, _, stale_generation, old_root) = take_lx_mention_scan_requests(&mut state).remove(0);
    // 根在结果到达前变化：新根产生新代号。
    set_pane_cwd(&mut state, pane, "/b");
    assert!(sync_lx_mention_root(&mut state, pane));
    let (new_generation, new_root) = state
        .pane_mut_anywhere(pane)
        .and_then(|p| p.lx.take_mention_scan_request())
        .expect("rescan");
    assert_eq!(new_root, PathBuf::from("/b"));
    // 旧代号的回执被丢弃。
    apply_lx_mention_entries(
        &mut state,
        pane,
        MentionScanOwner::Main,
        stale_generation,
        &old_root,
        vec![MentionEntry {
            path: "stale.rs".into(),
            is_directory: false,
        }],
    );
    assert!(!state.pane_anywhere(pane).expect("pane").lx.mention_open());
    // 新代号 + 新根的回执采纳。
    apply_lx_mention_entries(
        &mut state,
        pane,
        MentionScanOwner::Main,
        new_generation,
        &new_root,
        vec![MentionEntry {
            path: "fresh.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.mention_open());
}

#[test]
fn dropped_btw_scan_result_clears_composer_pending() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    let root = PathBuf::from("/btw-root");
    let (generation, request_root) = {
        let target = state.pane_mut_anywhere(pane).expect("pane");
        target.lx.btw.ensure_thread("qa-1");
        let composer = target
            .lx
            .btw
            .thread_mut("qa-1")
            .expect("thread")
            .composer
            .editor_mut();
        composer.set_mention_root(Some(root.clone()));
        composer.insert_char('@');
        composer
            .take_mention_scan_request()
            .expect("scan requested")
    };
    assert_eq!(request_root, root);

    // 扫描未回投前切到另一个 QA；旧结果按 qa 丢弃。
    state
        .pane_mut_anywhere(pane)
        .expect("pane")
        .lx
        .btw
        .ensure_thread("qa-2");
    apply_lx_mention_entries(
        &mut state,
        pane,
        MentionScanOwner::Btw("qa-1".into()),
        generation,
        &request_root,
        vec![],
    );

    let target = state.pane_mut_anywhere(pane).expect("pane");
    let composer = target
        .lx
        .btw
        .thread_mut("qa-1")
        .expect("thread")
        .composer
        .editor_mut();
    assert!(
        composer.take_mention_scan_request().is_some(),
        "被路由丢弃的结果必须清掉原 composer 的 pending，否则永久 Loading"
    );
}

#[test]
fn lx_mention_results_are_isolated_per_pane() {
    let (mut state, first, second) = demo_two_panes();
    set_pane_cwd(&mut state, first, "/one");
    set_pane_cwd(&mut state, second, "/two");
    sync_lx_mention_root(&mut state, first);
    sync_lx_mention_root(&mut state, second);
    // 第二个窗格（焦点）键入 @。
    apply_lx_input(&mut state, LxInput::Char('@'));
    let (_, _, generation, root) = take_lx_mention_scan_requests(&mut state).remove(0);
    assert_eq!(root, PathBuf::from("/two"));
    apply_lx_mention_entries(
        &mut state,
        second,
        MentionScanOwner::Main,
        generation,
        &root,
        vec![MentionEntry {
            path: "two.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.pane_anywhere(second).expect("pane").lx.mention_open());
    assert!(
        !state.pane_anywhere(first).expect("pane").lx.mention_open(),
        "结果不写入未发起的窗格"
    );
}

#[test]
fn lx_mention_scan_ignored_after_pane_removed() {
    let (mut state, _, second) = demo_two_panes();
    set_pane_cwd(&mut state, second, "/two");
    sync_lx_mention_root(&mut state, second);
    apply_lx_input(&mut state, LxInput::Char('@'));
    let (_, _, generation, root) = take_lx_mention_scan_requests(&mut state).remove(0);
    state.active_tab_mut().remove_pane(second);
    // 删除窗格后回执应被静默丢弃（无 panic 即通过）。
    apply_lx_mention_entries(
        &mut state,
        second,
        MentionScanOwner::Main,
        generation,
        &root,
        vec![MentionEntry {
            path: "x.rs".into(),
            is_directory: false,
        }],
    );
}

#[test]
fn lx_mention_no_root_yields_no_candidates() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    state.workspaces[0].cwd = None;
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.cwd = None;
    }
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(
        take_lx_mention_scan_requests(&mut state).is_empty(),
        "无根不发起扫描"
    );
    assert!(!state.pane_anywhere(pane).expect("pane").lx.mention_open());
}

#[test]
fn lx_shift_enter_enters_folder_when_panel_open_else_newline() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    // 面板未打开：Shift+Enter 换行。
    apply_lx_input(&mut state, LxInput::Char('a'));
    apply_lx_input(&mut state, LxInput::EnterFolder);
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "a\n");

    // 清空后准备面板：@ 查询高亮目录。
    apply_lx_input(&mut state, LxInput::Clear);
    seed_lx_mention(
        &mut state,
        pane,
        "@sr",
        vec![
            MentionEntry {
                path: "src".into(),
                is_directory: true,
            },
            MentionEntry {
                path: "src/main.rs".into(),
                is_directory: false,
            },
        ],
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.mention_open());
    apply_lx_input(&mut state, LxInput::EnterFolder);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "@src/", "Shift+Enter 进入高亮目录");
    assert!(lx.mention_open(), "进入目录后面板保持");
}

#[test]
fn lx_enter_accepts_mention_and_leaves_trailing_space() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    seed_lx_mention(
        &mut state,
        pane,
        "@main",
        vec![MentionEntry {
            path: "main.rs".into(),
            is_directory: false,
        }],
    );
    apply_lx_input(&mut state, LxInput::Enter);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "@main.rs "
    );
}

#[test]
fn lx_mention_escape_keeps_query_and_does_not_insert_newline() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    seed_lx_mention(
        &mut state,
        pane,
        "@main",
        vec![MentionEntry {
            path: "main.rs".into(),
            is_directory: false,
        }],
    );
    apply_lx_input(&mut state, LxInput::Escape);
    let lx = &state.pane_anywhere(pane).expect("pane").lx;
    assert_eq!(lx.input, "@main", "Esc 保留 @ 查询");
    assert!(!lx.mention_open());
}

#[test]
fn lx_mention_wheel_scrolls_viewport_not_input() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    let entries: Vec<MentionEntry> = (0..10)
        .map(|i| MentionEntry {
            path: format!("f{i}.rs"),
            is_directory: false,
        })
        .collect();
    seed_lx_mention(&mut state, pane, "@", entries);
    assert!(
        scroll_lx_mention(&mut state, pane, 1, 0),
        "滚轮移动候选视口"
    );
    assert_eq!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention()
            .panel()
            .expect("panel")
            .viewport(),
        Some(1)
    );
}

#[test]
fn lx_mention_mouse_select_accepts_candidate() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    seed_lx_mention(
        &mut state,
        pane,
        "@",
        vec![
            MentionEntry {
                path: "a.rs".into(),
                is_directory: false,
            },
            MentionEntry {
                path: "b.rs".into(),
                is_directory: false,
            },
        ],
    );
    assert!(select_lx_mention(&mut state, pane, 1));
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "@b.rs ");
}

#[test]
fn lx_mention_rejects_stale_select_without_panel() {
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    // 无面板时点选不应改写输入。
    assert!(!select_lx_mention(&mut state, pane, 0));
    assert_eq!(state.pane_anywhere(pane).expect("pane").lx.input, "");
}

#[test]
fn lx_paste_panel_keeps_priority_over_mention() {
    use crate::app::paste::{PasteCandidate, PasteCandidateKind};
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    seed_lx_mention(
        &mut state,
        pane,
        "@main",
        vec![MentionEntry {
            path: "main.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.pane_anywhere(pane).expect("pane").lx.mention_open());
    // 打开粘贴面板：二者互斥，粘贴优先。
    {
        let lx = &mut state.pane_mut_anywhere(pane).expect("pane").lx;
        assert!(lx.paste_open(vec![PasteCandidate::external(
            PathBuf::from("/tmp/dir"),
            PasteCandidateKind::Folder,
        )]));
    }
    assert!(!state.pane_anywhere(pane).expect("pane").lx.mention_open());
    // 粘贴面板打开时 Enter 走粘贴确认，不触发提及采纳。
    apply_lx_input(&mut state, LxInput::Enter);
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .paste_panel()
            .is_none()
    );
}

#[test]
fn lx_shift_enter_does_not_newline_when_mention_panel_visible() {
    // 扫描中（缓存未到）：状态行可见即吞键。
    let mut state = AppState::demo();
    let pane = state.active_tab().layout.focus();
    set_pane_cwd(&mut state, pane, "/root");
    sync_lx_mention_root(&mut state, pane);
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(
        state
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention_visible()
    );
    apply_lx_input(&mut state, LxInput::EnterFolder);
    assert_eq!(
        state.pane_anywhere(pane).expect("pane").lx.input,
        "@",
        "扫描中面板可见时 Shift+Enter 不换行"
    );

    // 空结果状态行同样吞键。
    let mut empty = AppState::demo();
    let pane = empty.active_tab().layout.focus();
    set_pane_cwd(&mut empty, pane, "/root");
    seed_lx_mention(&mut empty, pane, "@", Vec::new());
    assert!(
        empty
            .pane_anywhere(pane)
            .expect("pane")
            .lx
            .mention_visible()
    );
    apply_lx_input(&mut empty, LxInput::EnterFolder);
    assert_eq!(empty.pane_anywhere(pane).expect("pane").lx.input, "@");

    // 高亮文件：Shift+Enter 不误换行。
    let mut file_state = AppState::demo();
    let pane = file_state.active_tab().layout.focus();
    set_pane_cwd(&mut file_state, pane, "/root");
    seed_lx_mention(
        &mut file_state,
        pane,
        "@main",
        vec![MentionEntry {
            path: "main.rs".into(),
            is_directory: false,
        }],
    );
    apply_lx_input(&mut file_state, LxInput::EnterFolder);
    assert_eq!(
        file_state.pane_anywhere(pane).expect("pane").lx.input,
        "@main",
        "文件高亮时 Shift+Enter 不换行"
    );
}

#[test]
fn lx_slash_panel_opens_filters_and_closes_on_slash_delete() {
    let mut state = AppState::demo();
    for ch in "/".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    let pane = state.active_pane().expect("pane");
    assert!(pane.lx.slash.is_some(), "输入 `/` 打开命令面板");
    // 继续输入做模糊过滤（`md` 命中 /model）。
    for ch in "md".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    let pane = state.active_pane().expect("pane");
    match pane.lx.slash.as_ref() {
        Some(SlashPanel::Commands { items, .. }) => {
            assert_eq!(
                items,
                &vec![crate::app::state::SlashEntry::Command(SlashCommand::Model)],
                "模糊过滤命中 /model"
            );
        }
        other => panic!("expected commands panel, got {other:?}"),
    }
    // 退回 `/`，再删除 `/`：面板关闭（与 `@` 面板一致，编辑键不再被吞）。
    apply_lx_input(&mut state, LxInput::Backspace);
    apply_lx_input(&mut state, LxInput::Backspace);
    assert_eq!(state.active_pane().expect("pane").lx.input, "/");
    apply_lx_input(&mut state, LxInput::Backspace);
    let pane = state.active_pane().expect("pane");
    assert!(pane.lx.input.is_empty());
    assert!(pane.lx.slash.is_none(), "删除 `/` 后面板关闭");
}

#[test]
fn lx_slash_fuzzy_matches_subsequence_and_aliases() {
    // `nw` 命中 /new（子序列），`r` 命中 /resume（前缀）。
    let names: Vec<&str> = SlashPanel::commands_matching("/nw")
        .into_iter()
        .map(SlashCommand::name)
        .collect();
    assert!(names.contains(&"new"), "子序列命中：{names:?}");
    let names: Vec<&str> = SlashPanel::commands_matching("/r")
        .into_iter()
        .map(SlashCommand::name)
        .collect();
    assert_eq!(
        names,
        vec!["resume", "rewind", "recap", "rename", "fork", "permission"],
        "前缀命中 /resume、/rewind、/recap 与 /rename；/fork 仅子序列命中排后"
    );
    // 别名：/clear → new，/session → resume，/title → rename。
    let names: Vec<&str> = SlashPanel::commands_matching("/clear")
        .into_iter()
        .map(SlashCommand::name)
        .collect();
    assert_eq!(names, vec!["new"], "别名 /clear 命中 /new");
    let names: Vec<&str> = SlashPanel::commands_matching("/session")
        .into_iter()
        .map(SlashCommand::name)
        .collect();
    assert_eq!(names, vec!["resume"], "别名 /session 命中 /resume");
    let names: Vec<&str> = SlashPanel::commands_matching("/title")
        .into_iter()
        .map(SlashCommand::name)
        .collect();
    assert_eq!(names, vec!["rename"], "别名 /title 命中 /rename");
    // 别名不能命中其它命令（/clear 不应出现 /model）。
    assert!(SlashCommand::Model.aliases().is_empty(), "model 无别名");
}

#[test]
fn lx_slash_alias_opens_target_command() {
    // 输入 `/session`（/resume 的别名）后回车：执行 resume（打开历史面板）。
    let mut state = AppState::demo();
    for ch in "/session".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    // 别名命中 /resume，命令候选面板里高亮项即 /resume。
    let pane = state.active_pane().expect("pane");
    match pane.lx.slash.as_ref() {
        Some(SlashPanel::Commands { items, .. }) => {
            assert_eq!(
                items.first(),
                Some(&crate::app::state::SlashEntry::Command(
                    SlashCommand::Resume
                )),
                "别名命中 /resume"
            );
        }
        other => panic!("expected commands panel, got {other:?}"),
    }
    apply_lx_input(&mut state, LxInput::Enter);
    let pane = state.active_pane().expect("pane");
    assert!(
        matches!(pane.lx.slash, Some(SlashPanel::History(_))),
        "别名采纳后打开历史面板"
    );
    assert!(pane.lx.input.is_empty(), "命令文本已消费");
}

// ===== 历史 prompt 切换（apply_lx_input 级）=====

/// 准备带三条全局历史的 demo 状态（末尾为最近使用）。
fn history_state() -> AppState {
    let mut state = AppState::demo();
    for text in ["one", "two", "three"] {
        state.prompt_history.record(text);
    }
    state
}

#[test]
fn lx_history_up_takes_newest_and_down_restores_draft() {
    let mut state = history_state();
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "three");
    assert!(state.active_pane().expect("pane").lx.history_browsing());
    // 再按 `↑`：翻到上一条。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "two");
    // 再按 `↑`：翻到最旧一条。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "one");
    // 最旧一条继续 `↑`：钳住不接管。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "one");
}

#[test]
fn lx_history_not_taken_while_cursor_in_middle() {
    let mut state = history_state();
    for ch in "abc".chars() {
        apply_lx_input(&mut state, LxInput::Char(ch));
    }
    apply_lx_input(&mut state, LxInput::Left);
    // 光标在中间：`↑` 仍是光标移动，不换历史。
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "abc");
    assert!(!state.active_pane().expect("pane").lx.history_browsing());
}

#[test]
fn lx_history_edit_leaves_browse_and_keeps_text() {
    let mut state = history_state();
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.active_pane().expect("pane").lx.input, "three");
    // 编辑立刻退出浏览态，文本成为新草稿。
    // 恢复后光标在文首，编辑插入到开头；重点是浏览态被立刻结束。
    apply_lx_input(&mut state, LxInput::Char('X'));
    let pane = state.active_pane().expect("pane");
    assert!(!pane.lx.history_browsing());
    assert_eq!(pane.lx.input, "Xthree");
}

#[test]
fn lx_history_escape_ends_browse_without_changing_text() {
    let mut state = history_state();
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Escape);
    let pane = state.active_pane().expect("pane");
    assert!(!pane.lx.history_browsing());
    assert_eq!(pane.lx.input, "three", "Esc 退出浏览不改文本");
}

#[test]
fn lx_history_is_blocked_by_mention_panel() {
    let mut state = history_state();
    // 提及面板需要有效扫描根才会从 Hidden 变成 Loading/Items。
    let pane_id = state.active_tab().layout.focus();
    if let Some(pane) = state.pane_mut_anywhere(pane_id) {
        pane.cwd = Some(std::path::PathBuf::from("/tmp"));
    }
    super::pane::sync_lx_mention_root(&mut state, pane_id);
    // 输入 `@` 打开提及面板：方向键归面板，不换历史。
    apply_lx_input(&mut state, LxInput::Char('@'));
    assert!(state.active_pane().expect("pane").lx.mention_visible());
    let before = state.active_pane().expect("pane").lx.input.clone();
    apply_lx_input(&mut state, LxInput::Up);
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, before, "面板打开时 `↑` 不换历史");
    assert!(!pane.lx.history_browsing());
}

#[test]
fn lx_history_is_blocked_by_slash_panel() {
    let mut state = history_state();
    apply_lx_input(&mut state, LxInput::Char('/'));
    assert!(state.active_pane().expect("pane").lx.slash.is_some());
    apply_lx_input(&mut state, LxInput::Up);
    let pane = state.active_pane().expect("pane");
    assert_eq!(pane.lx.input, "/", "命令面板打开时 `↑` 不换历史");
    assert!(!pane.lx.history_browsing());
}

#[test]
fn lx_history_is_global_across_panes() {
    let mut state = history_state();
    let first = state.active_tab().layout.focus();
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.pane_anywhere(first).expect("pane").lx.input, "three");
    // 同一份历史对另一窗格同样可见（模拟第二个 lx 窗格读取同一列表）。
    let other = state.active_tab().layout.focus();
    assert!(state.prompt_history.record("four"));
    apply_lx_input(&mut state, LxInput::Up);
    // 新记录对同一窗格立即可见：游标仍在浏览态，继续向上翻到更旧的一条。
    assert_eq!(state.pane_anywhere(other).expect("pane").lx.input, "two");
}

#[test]
fn lx_history_cursor_is_per_pane_while_entries_are_shared() {
    let mut state = history_state();
    let first = state.active_tab().layout.focus();
    let second = state
        .active_tab_mut()
        .split_pane(first, Direction::Horizontal)
        .expect("split");
    // 两窗格都在 lx 视图（split 继承源窗格视图）。
    assert_eq!(
        state.pane_anywhere(second).expect("pane").view,
        PaneView::Lx
    );

    // 窗格 A 翻到第 2 条。
    state.active_tab_mut().layout.focus_pane(first);
    apply_lx_input(&mut state, LxInput::Up);
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(state.pane_anywhere(first).expect("pane").lx.input, "two");

    // 窗格 B 独立：首按 `↑` 拿到的仍是最新一条，不继承 A 的游标。
    state.active_tab_mut().layout.focus_pane(second);
    apply_lx_input(&mut state, LxInput::Up);
    assert_eq!(
        state.pane_anywhere(second).expect("pane").lx.input,
        "three",
        "游标各自独立，条目列表共享"
    );

    // 共享验证：A 的游标仍是它自己的第 2 条。
    assert_eq!(state.pane_anywhere(first).expect("pane").lx.input, "two");
}

// ===== 右侧容器 tab =====

#[test]
fn select_right_tab_preserves_prompt_content() {
    use crate::app::prompt::{PromptItem, PromptPage};

    let mut state = AppState::demo();
    // 视口压到 6 行、正文灌到溢出：滚动位置必须是**非零**才有说服力。
    state.prompt.resize(40, 6);
    let mut item = PromptItem::single(7, None, "paged", "alpha");
    item.pages.push(PromptPage::saved(70, "Page 2", "beta"));
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![item]);
    assert!(edit_prompt_item(&mut state, 0, 7));
    // 切到第 2 页：分页状态也属于"内容"，切 tab 往返后必须还在第 2 页。
    assert!(select_prompt_page(
        &mut state,
        crate::app::prompt::PromptPageId::Saved(70)
    ));
    state.prompt.insert_str(&"\nline".repeat(12));
    state.prompt.set_cursor_offset_for_test(3);
    assert!(set_prompt_scroll(&mut state, 2), "前提：正文可滚动");
    assert!(state.prompt.scroll() > 0, "前提：滚动偏移非零");

    let text = state.prompt.text().to_string();
    let cursor = state.prompt.cursor();
    let scroll = state.prompt.scroll();
    let mode = state.workspaces[0].prompt_panel.mode;
    let editing = state.workspaces[0].prompt_panel.editing;
    let active_page = state.workspaces[0]
        .prompt_panel
        .tree
        .item(7)
        .map(|item| item.active_page)
        .expect("item 7");
    let page_name = state.workspaces[0]
        .prompt_panel
        .tree
        .item(7)
        .and_then(|item| item.page(active_page))
        .map(|page| page.name.clone())
        .expect("active page");

    assert!(select_right_tab(&mut state, RightTab::Todo));
    assert_eq!(state.right_tab, RightTab::Todo);
    assert!(select_right_tab(&mut state, RightTab::Prompt));

    assert_eq!(state.prompt.text(), text, "正文原样保留");
    assert_eq!(state.prompt.cursor(), cursor, "光标原样保留");
    assert_eq!(state.prompt.scroll(), scroll, "滚动位置原样保留");
    assert_eq!(state.workspaces[0].prompt_panel.mode, mode);
    assert_eq!(state.workspaces[0].prompt_panel.editing, editing);
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(7)
            .map(|item| item.active_page),
        Some(active_page),
        "当前页原样保留"
    );
    assert_eq!(
        state.workspaces[0]
            .prompt_panel
            .tree
            .item(7)
            .and_then(|item| item.page(active_page))
            .map(|page| page.name.clone()),
        Some(page_name),
        "页数据原样保留"
    );
    assert!(state.prompt.can_undo(), "撤销栈未被改写");
    state.prompt.undo();
    assert_ne!(state.prompt.text(), text, "撤销可回到上一次编辑");
}

#[test]
fn focus_prompt_switches_back_to_prompt_tab() {
    let mut state = AppState::demo();
    assert!(select_right_tab(&mut state, RightTab::Todo));
    assert_eq!(state.right_tab, RightTab::Todo);
    focus_prompt(&mut state);
    assert_eq!(state.right_tab, RightTab::Prompt);
    assert!(state.prompt_focused());
}

#[test]
fn select_right_tab_commits_rename_and_clears_transient_state() {
    use crate::app::prompt::{PromptItem, PromptPage};

    let mut state = AppState::demo();
    state.prompt.resize(40, 10);
    let mut item = PromptItem::single(7, None, "paged", "alpha");
    item.pages.push(PromptPage::saved(70, "Page 2", "beta"));
    state.workspaces[0]
        .prompt_panel
        .tree
        .replace(vec![], vec![item]);
    assert!(edit_prompt_item(&mut state, 0, 7));
    state.effects.clear();

    // 瞬时状态全部制造出来：焦点、选区、提及面板、列表悬停、页重命名输入。
    focus_prompt(&mut state);
    apply_editor(&mut state, EditorCommand::Newline);
    apply_editor(&mut state, EditorCommand::InsertChar('@'));
    let (generation, _) = state
        .prompt
        .take_mention_scan_request()
        .expect("scan requested");
    let prompt_id = state.prompt.id();
    apply_mention_entries(
        &mut state,
        prompt_id,
        generation,
        vec![MentionEntry {
            path: "app.rs".into(),
            is_directory: false,
        }],
    );
    assert!(state.prompt.mention().is_some(), "前提：提及面板打开");
    let prompt = state.prompt.id();
    begin_selection(&mut state, prompt, 0, 0);
    assert!(state.selection.is_some(), "前提：prompt 选区存在");
    state.prompt_tree_hover = Some(0);
    state.right_tab_hover = Some(RightTab::Todo);

    assert!(select_right_tab(&mut state, RightTab::Todo));

    // 瞬时指针全部收回。
    assert!(!state.prompt_focused(), "焦点退回窗格");
    assert!(state.selection.is_none(), "prompt 选区清空");
    assert!(state.prompt.mention().is_none(), "提及面板收起");
    assert_eq!(state.prompt_tree_hover, None, "列表悬停行清空");
    assert_eq!(state.right_tab_hover, None, "tab 悬停清空");
}

/// 五种输入面板（块/斜杠/提及/引用/粘贴）互斥，不可能在同一状态里同时打开；
/// 因此逐类单独构造、单独断言，避免"断言一个从未打开过的面板"这种空转。
#[test]
fn select_right_tab_clears_each_transient_panel() {
    type Opener = fn(&mut AppState);
    let openers: [(&str, Opener); 5] = [
        ("块命令", |state| {
            apply_editor(state, EditorCommand::InsertChar('#'));
        }),
        ("斜杠", |state| {
            apply_editor(state, EditorCommand::InsertChar('/'));
        }),
        ("提及", |state| {
            apply_editor(state, EditorCommand::InsertChar('@'));
            let (generation, _) = state
                .prompt
                .take_mention_scan_request()
                .expect("scan requested");
            let prompt = state.prompt.id();
            apply_mention_entries(
                state,
                prompt,
                generation,
                vec![MentionEntry {
                    path: "app.rs".into(),
                    is_directory: false,
                }],
            );
        }),
        ("引用", |state| {
            state.prompt.insert_str("@abc 记录\nac");
        }),
        ("粘贴", open_paste_panel),
    ];
    for (label, open) in openers {
        let mut state = AppState::demo();
        state.prompt.resize(40, 8);
        focus_prompt(&mut state);
        open(&mut state);
        let opened = state.prompt.panel().is_some()
            || state.prompt.slash_panel().is_some()
            || state.prompt.mention().is_some()
            || state.prompt.refer_panel().is_some()
            || state.prompt.paste_panel().is_some();
        assert!(opened, "前提：{label}面板已打开");

        assert!(select_right_tab(&mut state, RightTab::Todo));
        assert!(
            state.prompt.panel().is_none()
                && state.prompt.slash_panel().is_none()
                && state.prompt.mention().is_none()
                && state.prompt.refer_panel().is_none()
                && state.prompt.paste_panel().is_none(),
            "切到 Todo 后{label}面板必须收起"
        );
    }
}

#[test]
fn select_right_tab_same_tab_is_noop() {
    let mut state = AppState::demo();
    state.effects.clear();
    focus_prompt(&mut state);

    assert!(
        !select_right_tab(&mut state, RightTab::Prompt),
        "已是 Prompt"
    );
    assert!(state.effects.is_empty(), "幂等：不产生任何 Effect");
    assert!(state.prompt_focused(), "幂等：不动焦点");

    assert!(select_right_tab(&mut state, RightTab::Todo));
    state.effects.clear();
    assert!(!select_right_tab(&mut state, RightTab::Todo), "已是 Todo");
    assert!(state.effects.is_empty(), "幂等：不产生任何 Effect");
    assert_eq!(state.right_tab, RightTab::Todo);
}

#[test]
fn lx_document_navigation_and_document_selection() {
    let mut state = AppState::demo();
    for ch in "first\nsecond".chars() {
        apply_lx_input(
            &mut state,
            if ch == '\n' {
                LxInput::Newline
            } else {
                LxInput::Char(ch)
            },
        );
    }
    apply_lx_input(&mut state, LxInput::DocStart);
    assert_eq!(state.active_pane().expect("pane").lx.cursor, 0);
    apply_lx_input(&mut state, LxInput::DocEnd);
    assert_eq!(
        state.active_pane().expect("pane").lx.cursor,
        "first\nsecond".len()
    );
    apply_lx_input(&mut state, LxInput::SelectDocStart);
    assert_eq!(
        state
            .active_pane()
            .expect("pane")
            .lx
            .selected_text()
            .as_deref(),
        Some("first\nsecond")
    );
    apply_lx_input(&mut state, LxInput::Delete);
    assert_eq!(state.active_pane().expect("pane").lx.input, "");
}

#[test]
fn cut_in_new_workspace_resets_inline_confirmation() {
    let mut state = AppState::demo();
    let dir = std::env::temp_dir();
    open_new_workspace_dialog(&mut state);
    if let Some(Overlay::NewWorkspace(ref mut dialog)) = state.overlay {
        dialog.input = TextInput::new(dir.to_string_lossy());
    }
    commit_new_workspace(&mut state);
    assert!(state.workspace_history.new_workspace_confirming);
    if let Some(Overlay::NewWorkspace(ref mut dialog)) = state.overlay {
        dialog.input.apply_edit_key(OverlayKey::SelectAll);
    }

    assert!(cut_overlay_selected_text(&mut state).is_some());
    assert!(
        !state.workspace_history.new_workspace_confirming,
        "Ctrl+X 改变输入后必须退出 Confirm 态"
    );
}
