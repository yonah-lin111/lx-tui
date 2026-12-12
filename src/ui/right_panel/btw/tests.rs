use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::ui::text;

use super::*;

fn render_btw(state: &AppState, area: Rect) -> (ratatui::buffer::Buffer, Option<(u16, u16)>) {
    let backend = TestBackend::new(area.width, area.height);
    let mut terminal = Terminal::new(backend).expect("terminal");
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = render(frame, area, state);
        })
        .expect("draw");
    (terminal.backend().buffer().clone(), cursor)
}

#[test]
fn renders_target_header_and_yields_cursor_only_when_focused() {
    let mut state = AppState::demo();
    state.right_tab = RightTab::Btw;
    let area = Rect::new(0, 0, 52, 16);

    state.set_focus(FocusedContainer::Panes);
    let (buf, unfocused_cursor) = render_btw(&state, area);
    assert!(unfocused_cursor.is_none());

    let row0: String = (0..area.width)
        .map(|x| buf[(x, 1)].symbol())
        .collect();
    assert!(row0.contains(text::GLOBAL_BTW_TARGET_PREFIX));
    assert!(row0.contains(text::GLOBAL_BTW_BTN_PIN));
    assert!(row0.contains(text::GLOBAL_BTW_BTN_LIST));

    state.set_focus(FocusedContainer::Btw);
    let (_, focused_cursor) = render_btw(&state, area);
    assert!(focused_cursor.is_some());
}
