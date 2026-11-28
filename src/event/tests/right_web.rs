use super::test_support::{desktop_config, geometry};
use super::*;
use crate::app::state::{FocusedContainer, RightTab};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use std::collections::HashMap;

#[test]
fn right_web_keyboard_and_paste_route_to_right_web_without_touching_terminal() {
    let config = desktop_config();
    let mut state = AppState::demo();
    let geo = geometry(&state, &config, Rect::new(0, 0, 120, 30));
    let main_pane = state.active_tab().layout.focus();
    update::select_right_tab(&mut state, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);

    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(state.right_web.lx.input, "hi");
    assert_eq!(
        state
            .pane_anywhere(main_pane)
            .expect("main")
            .terminal
            .display_offset(),
        0
    );

    // 粘贴文本进入 right_web 而不写终端
    dirty = false;
    handle_terminal_event(
        TerminalEvent::Paste(" web".into()),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(dirty);
    assert_eq!(state.right_web.lx.input, "hi web");

    // 全选并 Ctrl+X 剪切
    state.right_web.lx.select_all();
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_web.lx.input, "");
    assert!(state.right_web.lx.toast.is_some());

    // 空输入 Ctrl+D 与双 Ctrl+C 绝不退出整个 lx-tui
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        TerminalEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!state.should_quit);
}
