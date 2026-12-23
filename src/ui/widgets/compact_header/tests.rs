use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::*;
use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::config::Config;
use crate::detect::{AgentKind, AgentState, PaneAgentSnapshot};

fn draw(state: &AppState, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("backend");
    terminal
        .draw(|frame| crate::ui::render(frame, state, &Config::default()))
        .expect("draw");
    terminal.backend().buffer().clone()
}

fn row(buffer: &Buffer, y: u16, width: u16) -> String {
    (0..width)
        .map(|x| buffer.cell((x, y)).expect("cell").symbol())
        .collect()
}

fn view(state: &AppState, width: u16, height: u16) -> ViewLayout {
    crate::ui::layout::compute_for_state(Rect::new(0, 0, width, height), &Config::default(), state)
}

#[test]
fn nav_row_has_left_button_tabs_dynamic_right_button_and_exit() {
    let state = AppState::demo();
    let view = view(&state, 120, 24);
    assert!(view.compact);
    assert_eq!(view.compact_header, Rect::new(0, 0, 120, 1));
    assert_eq!(view.compact_left_button, Rect::new(0, 0, 4, 1));
    assert_eq!(view.compact_exit_button, Rect::new(114, 0, 6, 1));
    assert_eq!(view.compact_right_button, Rect::new(105, 0, 8, 1));
    assert_eq!(view.tab_bar, Rect::new(5, 0, 99, 1));

    let buffer = draw(&state, 120, 24);
    let nav = row(&buffer, 0, 120);
    assert!(nav.starts_with(text::COMPACT_LEFT_LABEL), "got: {nav}");
    assert!(nav.contains("[Prompt]"), "got: {nav}");
    assert!(nav.ends_with(text::EXIT_LABEL), "got: {nav}");
    assert!(nav.contains("tab 1"), "got: {nav}");
}

#[test]
fn short_header_is_single_nav_row_with_short_exit() {
    let state = AppState::demo();
    let view = view(&state, 40, 10);
    assert_eq!(view.compact_header, Rect::new(0, 0, 40, 1));
    assert_eq!(view.compact_exit_button.width, 3);

    let buffer = draw(&state, 40, 10);
    let nav = row(&buffer, 0, 40);
    assert!(nav.contains(text::COMPACT_LEFT_LABEL), "got: {nav}");
    assert!(nav.contains("[Prompt]"), "got: {nav}");
    assert!(nav.ends_with(text::COMPACT_EXIT_SHORT_LABEL), "got: {nav}");
}

#[test]
fn left_button_shows_star_when_agent_working_and_fills_when_sidebar_focused() {
    let mut state = AppState::demo();
    if let Some(pane) = state.active_pane_mut() {
        pane.agent = Some(PaneAgentSnapshot {
            kind: AgentKind::Codex,
            state: AgentState::Working,
            title: None,
        });
    }
    let v = view(&state, 120, 24);
    assert_eq!(v.compact_left_button.width, 5);
    let buffer = draw(&state, 120, 24);
    let nav = row(&buffer, 0, 120);
    assert!(
        nav.starts_with(text::COMPACT_LEFT_ACTIVE_LABEL),
        "got: {nav}"
    );

    state.set_focus(FocusedContainer::Sidebar);
    let v = view(&state, 120, 24);
    let buffer = draw(&state, 120, 24);
    assert_eq!(buffer[(0, 0)].bg, ratatui::style::Color::Cyan);
    assert_eq!(buffer[(0, 0)].fg, ratatui::style::Color::Black);
    assert_ne!(
        buffer[(v.compact_right_button.x, 0)].bg,
        ratatui::style::Color::Cyan
    );
}

#[test]
fn right_button_is_filled_for_all_right_tabs_including_files() {
    let mut state = AppState::demo();
    for (tab, focus, expected_label) in [
        (RightTab::Prompt, FocusedContainer::Prompt, "[Prompt]"),
        (RightTab::Docs, FocusedContainer::Docs, "[Docs]"),
        (RightTab::Todo, FocusedContainer::Todo, "[Todo]"),
        (RightTab::Web, FocusedContainer::Web, "[Web]"),
        (RightTab::Files, FocusedContainer::Files, "[Files]"),
    ] {
        state.right_tab = tab;
        state.set_focus(focus);
        let v = view(&state, 120, 24);
        let buffer = draw(&state, 120, 24);
        let nav = row(&buffer, 0, 120);
        assert!(nav.contains(expected_label), "tab={tab:?}, got: {nav}");
        assert_eq!(
            buffer[(v.compact_right_button.x, 0)].bg,
            ratatui::style::Color::Cyan,
            "right button must highlight when {focus:?} focused"
        );
        assert_ne!(buffer[(0, 0)].bg, ratatui::style::Color::Cyan);
    }
}

#[test]
fn fullscreen_right_panel_keeps_nav_row_and_body_from_row_1() {
    let mut state = AppState::demo();
    state.set_focus(FocusedContainer::Prompt);
    let view = view(&state, 120, 24);
    assert_eq!(view.main_content.width, 0);
    assert_eq!(view.right_panel, Rect::new(0, 1, 120, 23));

    let buffer = draw(&state, 120, 24);
    assert!(row(&buffer, 0, 120).contains("[Prompt]"));
}

#[test]
fn long_tab_titles_do_not_push_buttons_off_screen() {
    let mut state = AppState::demo();
    state.workspaces[0].tabs[0].name = Some("t".repeat(120));
    let buffer = draw(&state, 120, 24);
    let nav = row(&buffer, 0, 120);
    assert!(nav.contains("[Prompt]"), "got: {nav}");
    assert!(nav.ends_with(text::EXIT_LABEL), "got: {nav}");
    assert!(nav.starts_with(text::COMPACT_LEFT_LABEL), "got: {nav}");
    let v = view(&state, 120, 24);
    assert_eq!(
        buffer[(v.compact_left_button.right(), 0)].symbol(),
        text::TAB_SEPARATOR
    );
    assert_eq!(buffer[(v.tab_bar.right(), 0)].symbol(), text::TAB_SEPARATOR);
    assert_eq!(
        buffer[(v.compact_right_button.right(), 0)].symbol(),
        text::TAB_SEPARATOR
    );
}

#[test]
fn ultra_narrow_header_without_tab_space_skips_separators_and_exit() {
    let state = AppState::demo();
    let v = view(&state, 12, 10);
    assert_eq!(v.tab_bar.width, 0);
    assert_eq!(v.compact_exit_button.width, 0);
    let mut terminal = Terminal::new(TestBackend::new(12, 10)).expect("backend");
    terminal
        .draw(|frame| render(frame, &v, &state))
        .expect("draw header");
    let nav = row(terminal.backend().buffer(), 0, 12);
    assert_eq!(nav, "[ws][Prompt]", "分隔符不得覆盖 [Prompt]: {nav:?}");
}
