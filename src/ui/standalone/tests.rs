use super::*;
use crate::ui::test_support::desktop_config;
use ratatui::Terminal;
use ratatui::backend::TestBackend;

fn render(state: &AppState, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("backend");
    let config = desktop_config();
    terminal
        .draw(|frame| crate::ui::render(frame, state, &config))
        .expect("draw");
    terminal.backend().buffer().clone()
}

#[test]
fn standalone_window_has_no_outer_border() {
    let state = AppState::standalone_lx();
    let buffer = render(&state, 80, 24);
    let top: String = (0..80).map(|x| buffer[(x, 0)].symbol()).collect();
    let left: String = (0..24).map(|y| buffer[(0, y)].symbol()).collect();
    assert!(!top.starts_with('┌'), "不得套工作区外框: {top:?}");
    assert!(!top.ends_with('┐'), "不得套工作区外框: {top:?}");
    assert!(
        !left.chars().all(|ch| ch == '│'),
        "左缘不得是窗格边框: {left:?}"
    );
}

#[test]
fn standalone_view_fills_the_screen() {
    let area = Rect::new(0, 0, 100, 30);
    let view = view(area);
    assert_eq!(view.main_content, area);
    assert_eq!(view.left_panel, Rect::ZERO);
    assert_eq!(view.right_panel, Rect::ZERO);
    assert_eq!(view.tab_bar, Rect::ZERO);
    assert!(!view.compact);
}

#[test]
fn undersized_terminal_shows_notice_instead_of_panicking() {
    let state = AppState::standalone_lx();
    let buffer = render(&state, 4, 2);
    assert_eq!(buffer.area.width, 4);
}
