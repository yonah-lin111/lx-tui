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

    let short = render(&state, 30, 4);
    let text: String = short.content().iter().map(|cell| cell.symbol()).collect();
    assert!(
        text.contains("8x5"),
        "独立窗口最小尺寸提示应为 8x5: {text:?}"
    );
}

#[test]
fn narrow_split_pane_renders_standalone_lx_and_toast_above_8x5() {
    use crate::app::toast::{Toast, ToastKind};
    use std::time::Instant;

    let mut state = AppState::standalone_lx();
    // 30x12 低于工作区 config.min_width(40)，但高于独立窗口 8x5。
    let buffer = render(&state, 30, 12);
    let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
    assert!(
        !text.contains("terminal too small"),
        "30x12 窄窗格不得误报工作区过小提示: {text:?}"
    );
    assert!(text.contains('>'), "窄窗格应正常渲染输入框: {text:?}");

    state.toast = Some(Toast::new(
        ToastKind::Default,
        "Saved",
        None,
        Instant::now(),
    ));
    let config = desktop_config();
    let area = Rect::new(0, 0, 30, 12);
    assert!(
        crate::ui::toast::rect(&state, &view(area), &[], area, &config).is_some(),
        "独立窗口 30x12 下全局 toast 应正常显示"
    );
}
