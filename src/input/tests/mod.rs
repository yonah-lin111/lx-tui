//! 单元测试；仅测试构建编译。

use super::*;

/// 无浮层、终端视图路由的测试别名；浮层与 lx 视图直接调用 `super::route`。
fn route(key: KeyEvent, mode: TermMode, prompt_focused: bool) -> Option<Routed> {
    super::route(
        key,
        mode,
        if prompt_focused {
            crate::app::state::FocusedContainer::Prompt
        } else {
            crate::app::state::FocusedContainer::Panes
        },
        None,
        false,
    )
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn bare_keys_go_to_pane() {
    assert_eq!(
        route(key(KeyCode::Char('q')), TermMode::empty(), false),
        Some(Routed::Pane(b"q".to_vec()))
    );
    assert_eq!(
        route(key(KeyCode::Char('h')), TermMode::empty(), false),
        Some(Routed::Pane(b"h".to_vec()))
    );
}

#[test]
fn ctrl_q_requests_quit() {
    let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    assert_eq!(
        route(key, TermMode::empty(), false),
        Some(Routed::Action(Action::RequestQuit))
    );
}

#[test]
fn ctrl_c_is_passed_to_pane() {
    let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(
        route(key, TermMode::empty(), false),
        Some(Routed::Pane(vec![0x03]))
    );
}

#[test]
fn ctrl_b_is_passed_to_pane() {
    let key = KeyEvent::new(KeyCode::Char('b'), KeyModifiers::CONTROL);
    assert_eq!(
        route(key, TermMode::empty(), false),
        Some(Routed::Pane(vec![0x02]))
    );
}

#[test]
fn release_events_are_ignored() {
    let mut key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
    key.kind = KeyEventKind::Release;
    assert_eq!(route(key, TermMode::empty(), false), None);
    assert_eq!(route(key, TermMode::empty(), true), None);
}

#[test]
fn navigation_keys_encode_to_pane() {
    assert_eq!(
        route(key(KeyCode::Tab), TermMode::empty(), false),
        Some(Routed::Pane(b"\t".to_vec()))
    );
    assert_eq!(
        route(key(KeyCode::Up), TermMode::APP_CURSOR, false),
        Some(Routed::Pane(b"\x1bOA".to_vec()))
    );
}

#[test]
fn prompt_focus_maps_editing_keys() {
    let route_prompt = |code| route(key(code), TermMode::empty(), true);
    assert_eq!(
        route_prompt(KeyCode::Char('a')),
        Some(Routed::Editor(EditorCommand::InsertChar('a')))
    );
    assert_eq!(
        route_prompt(KeyCode::Enter),
        Some(Routed::Editor(EditorCommand::Newline))
    );
    assert_eq!(
        route_prompt(KeyCode::Backspace),
        Some(Routed::Editor(EditorCommand::Backspace))
    );
    assert_eq!(
        route_prompt(KeyCode::Delete),
        Some(Routed::Editor(EditorCommand::Delete))
    );
    for (code, command) in [
        (KeyCode::Left, EditorCommand::Left),
        (KeyCode::Right, EditorCommand::Right),
        (KeyCode::Up, EditorCommand::Up),
        (KeyCode::Down, EditorCommand::Down),
        (KeyCode::Home, EditorCommand::Home),
        (KeyCode::End, EditorCommand::End),
    ] {
        assert_eq!(route_prompt(code), Some(Routed::Editor(command)));
    }
}

#[test]
fn prompt_focus_swallows_clipboard_paste_keys() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    // 图片/文件一律走路径引用，应用不再读取系统剪贴板：粘贴键在 prompt 内被吞掉。
    for (code, modifiers) in [
        (KeyCode::Char('v'), KeyModifiers::CONTROL),
        (KeyCode::Char('V'), KeyModifiers::CONTROL),
        (KeyCode::Char('v'), KeyModifiers::SUPER),
        (
            KeyCode::Char('V'),
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
        ),
    ] {
        assert_eq!(
            route_prompt(code, modifiers),
            None,
            "{code:?}+{modifiers:?} 在 prompt 中被吞掉"
        );
    }
    assert!(
        matches!(
            route(
                KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
                TermMode::empty(),
                false
            ),
            Some(Routed::Pane(_))
        ),
        "prompt 未聚焦时 Ctrl+V 照常写入 PTY"
    );
}

#[test]
fn prompt_focus_maps_save_keys() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            route_prompt(KeyCode::Char('s'), modifiers),
            Some(Routed::SavePrompt),
            "{modifiers:?}"
        );
    }
    assert_eq!(
        route_prompt(
            KeyCode::Char('S'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT
        ),
        Some(Routed::SavePrompt),
        "Ctrl+Shift+S 同样触发保存"
    );
    assert_eq!(
        route_prompt(
            KeyCode::Char('s'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        ),
        None,
        "Ctrl+Alt+S 不触发保存"
    );
    assert_eq!(
        route(
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            TermMode::empty(),
            false
        ),
        Some(Routed::Pane(vec![0x13])),
        "未聚焦时 Ctrl+S 原样写入窗格"
    );
}

#[test]
fn prompt_focus_accepts_shifted_characters() {
    let key = KeyEvent::new(KeyCode::Char('A'), KeyModifiers::SHIFT);
    assert_eq!(
        route(key, TermMode::empty(), true),
        Some(Routed::Editor(EditorCommand::InsertChar('A')))
    );
}

#[test]
fn prompt_focus_maps_readline_shortcuts() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for (code, modifiers, command) in [
        (
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
            EditorCommand::DeleteToLineStart,
        ),
        (
            KeyCode::Char('k'),
            KeyModifiers::CONTROL,
            EditorCommand::DeleteToLineEnd,
        ),
        (
            KeyCode::Char('w'),
            KeyModifiers::CONTROL,
            EditorCommand::DeleteWordBackward,
        ),
        (
            KeyCode::Char('a'),
            KeyModifiers::CONTROL,
            EditorCommand::LineStart,
        ),
        (
            KeyCode::Char('e'),
            KeyModifiers::CONTROL,
            EditorCommand::LineEnd,
        ),
        (
            KeyCode::Char('d'),
            KeyModifiers::CONTROL,
            EditorCommand::Delete,
        ),
        (
            KeyCode::Backspace,
            KeyModifiers::CONTROL,
            EditorCommand::DeleteWordBackward,
        ),
        (
            KeyCode::Delete,
            KeyModifiers::CONTROL,
            EditorCommand::DeleteWordForward,
        ),
        (
            KeyCode::Left,
            KeyModifiers::CONTROL,
            EditorCommand::PagePrev,
        ),
        (
            KeyCode::Right,
            KeyModifiers::CONTROL,
            EditorCommand::PageNext,
        ),
        (
            KeyCode::Char('b'),
            KeyModifiers::ALT,
            EditorCommand::WordLeft,
        ),
        (
            KeyCode::Char('f'),
            KeyModifiers::ALT,
            EditorCommand::WordRight,
        ),
        (
            KeyCode::Char('d'),
            KeyModifiers::ALT,
            EditorCommand::DeleteWordForward,
        ),
        (
            KeyCode::Backspace,
            KeyModifiers::ALT,
            EditorCommand::DeleteWordBackward,
        ),
        (KeyCode::Left, KeyModifiers::ALT, EditorCommand::WordLeft),
        (KeyCode::Right, KeyModifiers::ALT, EditorCommand::WordRight),
    ] {
        assert_eq!(
            route_prompt(code, modifiers),
            Some(Routed::Editor(command)),
            "{code:?}+{modifiers:?}"
        );
    }
}

#[test]
fn ctrl_arrows_map_to_page_navigation() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    assert_eq!(
        route_prompt(KeyCode::Left, KeyModifiers::CONTROL),
        Some(Routed::Editor(EditorCommand::PagePrev))
    );
    assert_eq!(
        route_prompt(KeyCode::Right, KeyModifiers::CONTROL),
        Some(Routed::Editor(EditorCommand::PageNext))
    );
}

#[test]
fn cmd_arrows_map_to_page_navigation() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    assert_eq!(
        route_prompt(KeyCode::Left, KeyModifiers::SUPER),
        Some(Routed::Editor(EditorCommand::PagePrev))
    );
    assert_eq!(
        route_prompt(KeyCode::Right, KeyModifiers::SUPER),
        Some(Routed::Editor(EditorCommand::PageNext))
    );
}

#[test]
fn alt_word_motion_unaffected_by_block_navigation() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for (code, command) in [
        (KeyCode::Left, EditorCommand::WordLeft),
        (KeyCode::Right, EditorCommand::WordRight),
        (KeyCode::Char('b'), EditorCommand::WordLeft),
        (KeyCode::Char('f'), EditorCommand::WordRight),
    ] {
        assert_eq!(
            route_prompt(code, KeyModifiers::ALT),
            Some(Routed::Editor(command)),
            "{code:?} 仍按词移动"
        );
    }
}

#[test]
fn prompt_focus_maps_history_and_indent_keys() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for (code, modifiers, command) in [
        (
            KeyCode::Char('z'),
            KeyModifiers::CONTROL,
            EditorCommand::Undo,
        ),
        (
            KeyCode::Char('-'),
            KeyModifiers::CONTROL,
            EditorCommand::Undo,
        ),
        (
            KeyCode::Char('Z'),
            KeyModifiers::CONTROL,
            EditorCommand::Redo,
        ),
        (
            KeyCode::Char('z'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            EditorCommand::Redo,
        ),
        (
            KeyCode::Char('y'),
            KeyModifiers::CONTROL,
            EditorCommand::Redo,
        ),
        (
            KeyCode::Char('.'),
            KeyModifiers::CONTROL,
            EditorCommand::Redo,
        ),
        (KeyCode::Char('z'), KeyModifiers::SUPER, EditorCommand::Undo),
        (
            KeyCode::Char('z'),
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
            EditorCommand::Redo,
        ),
        (KeyCode::Char('y'), KeyModifiers::SUPER, EditorCommand::Redo),
        (
            KeyCode::Enter,
            KeyModifiers::SUPER,
            EditorCommand::NewlineBelow,
        ),
        (
            KeyCode::Enter,
            KeyModifiers::SUPER | KeyModifiers::SHIFT,
            EditorCommand::NewlineBelow,
        ),
        (
            KeyCode::Enter,
            KeyModifiers::CONTROL,
            EditorCommand::NewlineBelow,
        ),
        (
            KeyCode::Enter,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            EditorCommand::NewlineBelow,
        ),
        (
            KeyCode::Enter,
            KeyModifiers::SHIFT,
            EditorCommand::EnterFolder,
        ),
        (
            KeyCode::Enter,
            KeyModifiers::SHIFT,
            EditorCommand::EnterFolder,
        ),
        (
            KeyCode::Backspace,
            KeyModifiers::SHIFT,
            EditorCommand::Backspace,
        ),
        (
            KeyCode::Backspace,
            KeyModifiers::NONE,
            EditorCommand::Backspace,
        ),
        (KeyCode::Delete, KeyModifiers::SHIFT, EditorCommand::Delete),
        (KeyCode::Tab, KeyModifiers::NONE, EditorCommand::Indent),
        (KeyCode::BackTab, KeyModifiers::NONE, EditorCommand::Outdent),
        (KeyCode::Tab, KeyModifiers::SHIFT, EditorCommand::Outdent),
    ] {
        assert_eq!(
            route_prompt(code, modifiers),
            Some(Routed::Editor(command)),
            "{code:?}+{modifiers:?}"
        );
    }
}

#[test]
fn prompt_focus_maps_copy_keys() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            route_prompt(KeyCode::Char('c'), modifiers),
            Some(Routed::Copy),
            "{modifiers:?}"
        );
        assert_eq!(
            route_prompt(KeyCode::Char('c'), modifiers | KeyModifiers::SHIFT),
            Some(Routed::CopyTemplateBlock),
            "{modifiers:?}+SHIFT"
        );
    }
    assert_eq!(
        route_prompt(
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        ),
        None
    );
}

#[test]
fn prompt_focus_swallows_unmapped_keys() {
    let cases = [
        KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL | KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT | KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT),
        KeyEvent::new(KeyCode::Char('B'), KeyModifiers::ALT | KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT),
        KeyEvent::new(KeyCode::Tab, KeyModifiers::ALT),
        KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
    ];
    for key in cases {
        assert_eq!(route(key, TermMode::empty(), true), None, "{key:?}");
    }
}

#[test]
fn super_combos_never_reach_pane() {
    let key = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER);
    assert_eq!(route(key, TermMode::empty(), false), None);
}

#[test]
fn ctrl_q_quits_even_when_prompt_focused() {
    let key = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    assert_eq!(
        route(key, TermMode::empty(), true),
        Some(Routed::Action(Action::RequestQuit))
    );
}

#[test]
fn prompt_focus_maps_escape_and_unfocused_passes_to_pane() {
    assert_eq!(
        route(key(KeyCode::Esc), TermMode::empty(), true),
        Some(Routed::Editor(EditorCommand::Escape))
    );
    assert_eq!(
        route(key(KeyCode::Esc), TermMode::empty(), false),
        Some(Routed::Pane(vec![0x1b]))
    );
}

mod overlay;
mod todo;
#[test]
fn lx_view_routes_editing_keys_and_swallows_others() {
    assert_eq!(
        super::route(
            key(KeyCode::Char('l')),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Char('l')))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Backspace),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Backspace))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Left),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Left))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Up),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Up))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Tab),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Tab))
    );
    // Shift+Tab：ask 面板的「上一步」。终端按 kitty 协议可能报 `Tab+SHIFT`
    // 而不是 `BackTab`，两种都必须映射到同一命令。
    assert_eq!(
        super::route(
            key(KeyCode::BackTab),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::PrevStep))
    );
    assert_eq!(
        super::route(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::PrevStep))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Esc),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Escape))
    );
    // Shift+Enter 在应用层区分：提及面板打开时进入高亮目录，否则回落为换行；
    // Enter 无面板时交给 update 判定（有面板则采纳候选）。
    let shift_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT);
    assert_eq!(
        super::route(
            shift_enter,
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::EnterFolder))
    );
    assert_eq!(
        super::route(
            key(KeyCode::Enter),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::Enter))
    );
    // Ctrl+A/E/U/K/W/D 等编辑快捷键映射到 lx 输入命令。
    let ctrl = |ch| {
        super::route(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true,
        )
    };
    assert_eq!(ctrl('a'), Some(Routed::Lx(LxInput::LineStart)));
    assert_eq!(ctrl('e'), Some(Routed::Lx(LxInput::LineEnd)));
    assert_eq!(ctrl('u'), Some(Routed::Lx(LxInput::DeleteToLineStart)));
    assert_eq!(ctrl('k'), Some(Routed::Lx(LxInput::DeleteToLineEnd)));
    assert_eq!(ctrl('w'), Some(Routed::Lx(LxInput::DeleteWordBackward)));
    assert_eq!(ctrl('c'), Some(Routed::Lx(LxInput::Clear)));
    // Cmd+C（macOS）映射为纯复制命令：有选区复制选区，`/resume` 复制会话 id，无选区零副作用。
    let cmd = |ch| {
        super::route(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::SUPER),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true,
        )
    };
    assert_eq!(cmd('c'), Some(Routed::Lx(LxInput::Copy)));
    assert_eq!(cmd('C'), Some(Routed::Lx(LxInput::Copy)));
    // SUPER 分支既有的撤销/重做不受影响。
    assert_eq!(cmd('z'), Some(Routed::Lx(LxInput::Undo)));
    assert_eq!(cmd('y'), Some(Routed::Lx(LxInput::Redo)));
    assert_eq!(ctrl('z'), Some(Routed::Lx(LxInput::Undo)));
    assert_eq!(ctrl('y'), Some(Routed::Lx(LxInput::Redo)));
    let ctrl_left = KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(
        super::route(
            ctrl_left,
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Lx(LxInput::WordLeft))
    );
    let quit = KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL);
    assert_eq!(
        super::route(
            quit,
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true
        ),
        Some(Routed::Action(Action::RequestQuit))
    );
    // prompt 聚焦优先于 lx 输入：按键仍进入编辑器。
    assert_eq!(
        super::route(
            key(KeyCode::Char('a')),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Prompt,
            None,
            true
        ),
        Some(Routed::Editor(EditorCommand::InsertChar('a')))
    );
}

// ===== 列表切换快捷键路由（Ctrl/Cmd+L 与 Ctrl/Cmd+P） =====

#[test]
fn ctrl_and_cmd_l_p_map_to_list_toggles_while_alt_chords_are_ignored() {
    let route_prompt =
        |code, modifiers| route(KeyEvent::new(code, modifiers), TermMode::empty(), true);
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            route_prompt(KeyCode::Char('l'), modifiers),
            Some(Routed::Editor(EditorCommand::TogglePromptList))
        );
        assert_eq!(
            route_prompt(KeyCode::Char('L'), modifiers),
            Some(Routed::Editor(EditorCommand::TogglePromptList))
        );
        assert_eq!(
            route_prompt(KeyCode::Char('p'), modifiers),
            Some(Routed::Editor(EditorCommand::TogglePageList))
        );
        assert_eq!(
            route_prompt(KeyCode::Char('P'), modifiers),
            Some(Routed::Editor(EditorCommand::TogglePageList))
        );
    }
    assert_eq!(
        route_prompt(
            KeyCode::Char('l'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        ),
        None,
        "Ctrl+Alt+L 不映射"
    );
    assert_eq!(
        route_prompt(
            KeyCode::Char('p'),
            KeyModifiers::CONTROL | KeyModifiers::ALT
        ),
        None,
        "Ctrl+Alt+P 不映射"
    );
}

#[test]
fn todo_key_routes_word_ops_and_cut() {
    let cases = [
        (
            KeyCode::Char('w'),
            KeyModifiers::CONTROL,
            TodoKey::DeleteWordBackward,
        ),
        (
            KeyCode::Backspace,
            KeyModifiers::ALT,
            TodoKey::DeleteWordBackward,
        ),
        (
            KeyCode::Char('d'),
            KeyModifiers::ALT,
            TodoKey::DeleteWordForward,
        ),
        (
            KeyCode::Delete,
            KeyModifiers::CONTROL,
            TodoKey::DeleteWordForward,
        ),
        (KeyCode::Left, KeyModifiers::CONTROL, TodoKey::WordLeft),
        (KeyCode::Char('b'), KeyModifiers::ALT, TodoKey::WordLeft),
        (KeyCode::Right, KeyModifiers::CONTROL, TodoKey::WordRight),
        (KeyCode::Char('f'), KeyModifiers::ALT, TodoKey::WordRight),
        (KeyCode::Char('x'), KeyModifiers::CONTROL, TodoKey::Cut),
        (
            KeyCode::Char('a'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            TodoKey::SelectAll,
        ),
        (
            KeyCode::Char('a'),
            KeyModifiers::CONTROL,
            TodoKey::LineStart,
        ),
    ];
    for (code, modifiers, expected) in cases {
        assert_eq!(
            super::todo_key(KeyEvent::new(code, modifiers)),
            Some(expected),
            "{code:?} {modifiers:?}"
        );
    }
}

#[test]
fn route_for_pane_forwards_super_c_only_when_enabled_and_kitty() {
    let cmd_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::SUPER);
    let kitty = TermMode::DISAMBIGUATE_ESC_CODES;
    assert_eq!(
        super::route_for_pane(
            cmd_c,
            kitty,
            crate::app::state::FocusedContainer::Panes,
            None,
            false,
            true,
        ),
        Some(Routed::Pane(b"\x1b[99;9u".to_vec()))
    );
    assert_eq!(
        super::route_for_pane(
            cmd_c,
            kitty,
            crate::app::state::FocusedContainer::Panes,
            None,
            false,
            false,
        ),
        None
    );
    assert_eq!(
        super::route_for_pane(
            cmd_c,
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            false,
            true,
        ),
        None
    );
}

#[test]
fn lx_view_routes_cut_chord() {
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            super::route(
                KeyEvent::new(KeyCode::Char('x'), modifiers),
                TermMode::empty(),
                crate::app::state::FocusedContainer::Panes,
                None,
                true
            ),
            Some(Routed::Lx(LxInput::Cut))
        );
    }
}

#[test]
fn prompt_focus_routes_cut_chord() {
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            super::route(
                KeyEvent::new(KeyCode::Char('x'), modifiers),
                TermMode::empty(),
                crate::app::state::FocusedContainer::Prompt,
                None,
                false
            ),
            Some(Routed::Cut)
        );
    }
}

#[test]
fn lx_view_routes_shift_selection_chords() {
    let route = |code, modifiers| {
        super::route(
            KeyEvent::new(code, modifiers),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true,
        )
    };
    for (code, expected) in [
        (KeyCode::Left, LxInput::SelectLeft),
        (KeyCode::Right, LxInput::SelectRight),
        (KeyCode::Up, LxInput::SelectUp),
        (KeyCode::Down, LxInput::SelectDown),
        (KeyCode::Home, LxInput::SelectHome),
        (KeyCode::End, LxInput::SelectEnd),
    ] {
        assert_eq!(
            route(code, KeyModifiers::SHIFT),
            Some(Routed::Lx(expected)),
            "{code:?}"
        );
    }
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::ALT] {
        assert_eq!(
            route(KeyCode::Left, KeyModifiers::SHIFT | modifiers),
            Some(Routed::Lx(LxInput::SelectWordLeft))
        );
        assert_eq!(
            route(KeyCode::Right, KeyModifiers::SHIFT | modifiers),
            Some(Routed::Lx(LxInput::SelectWordRight))
        );
    }
    assert_eq!(
        route(KeyCode::Char('b'), KeyModifiers::SHIFT | KeyModifiers::ALT),
        Some(Routed::Lx(LxInput::SelectWordLeft))
    );
    assert_eq!(
        route(KeyCode::Char('f'), KeyModifiers::SHIFT | KeyModifiers::ALT),
        Some(Routed::Lx(LxInput::SelectWordRight))
    );
    assert_eq!(
        route(KeyCode::Char('a'), KeyModifiers::CONTROL),
        Some(Routed::Lx(LxInput::LineStart))
    );
    assert_eq!(
        route(
            KeyCode::Char('a'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT
        ),
        Some(Routed::Lx(LxInput::SelectAll))
    );
    assert_eq!(
        route(KeyCode::Char('a'), KeyModifiers::ALT | KeyModifiers::SHIFT),
        None,
        "Alt+Shift+A 是字符输入，不得触发全选"
    );
}

#[test]
fn lx_view_routes_document_and_macos_edit_chords() {
    let route = |code, modifiers| {
        super::route(
            KeyEvent::new(code, modifiers),
            TermMode::empty(),
            crate::app::state::FocusedContainer::Panes,
            None,
            true,
        )
    };
    assert_eq!(
        route(KeyCode::Home, KeyModifiers::CONTROL),
        Some(Routed::Lx(LxInput::DocStart))
    );
    assert_eq!(
        route(KeyCode::End, KeyModifiers::CONTROL),
        Some(Routed::Lx(LxInput::DocEnd))
    );
    assert_eq!(
        route(KeyCode::Home, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectDocStart))
    );
    assert_eq!(
        route(KeyCode::End, KeyModifiers::CONTROL | KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectDocEnd))
    );

    let cmd = |code, modifiers| route(code, modifiers | KeyModifiers::SUPER);
    assert_eq!(
        cmd(KeyCode::Char('a'), KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::LineStart))
    );
    assert_eq!(
        cmd(KeyCode::Char('a'), KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectAll))
    );
    assert_eq!(
        cmd(KeyCode::Left, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::LineStart))
    );
    assert_eq!(
        cmd(KeyCode::Right, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::LineEnd))
    );
    assert_eq!(
        cmd(KeyCode::Up, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::DocStart))
    );
    assert_eq!(
        cmd(KeyCode::Down, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::DocEnd))
    );
    assert_eq!(
        cmd(KeyCode::Left, KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectHome))
    );
    assert_eq!(
        cmd(KeyCode::Right, KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectEnd))
    );
    assert_eq!(
        cmd(KeyCode::Up, KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectDocStart))
    );
    assert_eq!(
        cmd(KeyCode::Down, KeyModifiers::SHIFT),
        Some(Routed::Lx(LxInput::SelectDocEnd))
    );
    assert_eq!(
        cmd(KeyCode::Backspace, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::DeleteToLineStart))
    );
    assert_eq!(
        cmd(KeyCode::Delete, KeyModifiers::NONE),
        Some(Routed::Lx(LxInput::DeleteToLineEnd))
    );
}

#[test]
fn lx_super_c_with_ctrl_or_alt_does_not_route_to_copy() {
    for modifiers in [
        KeyModifiers::SUPER | KeyModifiers::ALT,
        KeyModifiers::SUPER | KeyModifiers::CONTROL,
    ] {
        assert_eq!(
            super::route_for_pane(
                KeyEvent::new(KeyCode::Char('c'), modifiers),
                TermMode::empty(),
                crate::app::state::FocusedContainer::Panes,
                None,
                true,
                false,
            ),
            None
        );
    }
}

#[test]
fn prompt_ctrl_or_cmd_shift_a_selects_all_while_ctrl_a_keeps_line_start() {
    for modifiers in [KeyModifiers::CONTROL, KeyModifiers::SUPER] {
        assert_eq!(
            route(
                KeyEvent::new(KeyCode::Char('a'), modifiers),
                TermMode::empty(),
                true
            ),
            Some(Routed::Editor(EditorCommand::LineStart))
        );
        assert_eq!(
            route(
                KeyEvent::new(KeyCode::Char('a'), modifiers | KeyModifiers::SHIFT),
                TermMode::empty(),
                true
            ),
            Some(Routed::Editor(EditorCommand::SelectAll))
        );
    }
}

#[test]
fn web_focus_routes_keys_to_lx_and_never_leaks_to_pty() {
    let mode = TermMode::empty();
    let ch = super::route_for_pane(
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        mode,
        crate::app::state::FocusedContainer::Web,
        None,
        false,
        false,
    );
    assert_eq!(ch, Some(Routed::Lx(LxInput::Char('x'))));

    let ctrl_c = super::route_for_pane(
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        mode,
        crate::app::state::FocusedContainer::Web,
        None,
        false,
        false,
    );
    assert_eq!(ctrl_c, Some(Routed::Lx(LxInput::Clear)));

    let ctrl_d = super::route_for_pane(
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL),
        mode,
        crate::app::state::FocusedContainer::Web,
        None,
        false,
        false,
    );
    assert!(!matches!(ctrl_d, Some(Routed::Pane(_))));

    let mut repeat_enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    repeat_enter.kind = crossterm::event::KeyEventKind::Repeat;
    assert_eq!(
        super::route_for_pane(
            repeat_enter,
            mode,
            crate::app::state::FocusedContainer::Web,
            None,
            false,
            false,
        ),
        None
    );
}

#[test]
fn docs_focus_routes_editor_save_copy_cut_and_never_leaks_to_pty() {
    let mode = TermMode::empty();
    let focus = crate::app::state::FocusedContainer::Docs;
    assert_eq!(
        super::route_for_pane(
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
            mode,
            focus,
            None,
            false,
            false,
        ),
        Some(Routed::DocsEditor(EditorCommand::InsertChar('a')))
    );
    assert_eq!(
        super::route_for_pane(
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL),
            mode,
            focus,
            None,
            false,
            false,
        ),
        Some(Routed::SaveDocs)
    );
    assert_eq!(
        super::route_for_pane(
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            mode,
            focus,
            None,
            false,
            false,
        ),
        Some(Routed::Copy)
    );
    assert_eq!(
        super::route_for_pane(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            mode,
            focus,
            None,
            false,
            false,
        ),
        Some(Routed::Cut)
    );
    // Prompt 专属分页/recent 快捷键在 Docs 下被吞掉，绝不泄漏进 PTY。
    for code in [KeyCode::Char('p'), KeyCode::Char('r'), KeyCode::Left] {
        let res = super::route_for_pane(
            KeyEvent::new(code, KeyModifiers::CONTROL),
            mode,
            focus,
            None,
            false,
            false,
        );
        assert!(!matches!(res, Some(Routed::Pane(_))));
    }
}

#[test]
fn alt_1_and_alt_2_route_panel_toggles_except_in_pty_or_overlay() {
    use crate::app::state::FocusedContainer;

    let mode = TermMode::empty();
    let alt_1 = KeyEvent::new(KeyCode::Char('1'), KeyModifiers::ALT);
    let alt_2 = KeyEvent::new(KeyCode::Char('2'), KeyModifiers::ALT);

    // Sidebar / Prompt / Docs / Todo / Web / Files 与 lx 窗格均路由为 ToggleSidebar / TogglePrompt。
    for (focus, pane_lx) in [
        (FocusedContainer::Sidebar, false),
        (FocusedContainer::Panes, true),
        (FocusedContainer::Prompt, false),
        (FocusedContainer::Docs, false),
        (FocusedContainer::Todo, false),
        (FocusedContainer::Web, false),
        (FocusedContainer::Files, false),
    ] {
        assert_eq!(
            super::route_for_pane(alt_1, mode, focus, None, pane_lx, false),
            Some(Routed::Action(Action::ToggleSidebar)),
            "focus={focus:?}, pane_lx={pane_lx}"
        );
        assert_eq!(
            super::route_for_pane(alt_2, mode, focus, None, pane_lx, false),
            Some(Routed::Action(Action::TogglePrompt)),
            "focus={focus:?}, pane_lx={pane_lx}"
        );
    }

    // 原生 PTY 终端焦点下不拦截 Alt+1 / Alt+2，保持透传给终端。
    assert!(matches!(
        super::route_for_pane(alt_1, mode, FocusedContainer::Panes, None, false, false),
        Some(Routed::Pane(_))
    ));
    assert!(matches!(
        super::route_for_pane(alt_2, mode, FocusedContainer::Panes, None, false, false),
        Some(Routed::Pane(_))
    ));

    // Overlay 打开时不拦截为 ToggleSidebar / TogglePrompt。
    assert!(!matches!(
        super::route_for_pane(
            alt_1,
            mode,
            FocusedContainer::Prompt,
            Some(OverlayKind::Menu),
            false,
            false
        ),
        Some(Routed::Action(Action::ToggleSidebar))
    ));
}

mod agent_title;
mod process_keys;
