use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use crate::app::state::{AppState, FocusedContainer, RightTab};
use crate::config::Config;
use crate::ui::RenderCache;

fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
    (buf.area.y..buf.area.bottom())
        .map(|y| {
            (buf.area.x..buf.area.right())
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn right_panel_web_renders_welcome_and_reports_cursor_when_focused() {
    let mut state = AppState::demo();
    state.prompt_width = 50;
    state.right_tab = RightTab::Web;
    state.set_focus(FocusedContainer::Web);

    let config = Config::default();
    let area = Rect::new(0, 0, 120, 40);
    let view = crate::ui::layout::compute_with_panel(
        area,
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    );
    let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).expect("backend");
    let mut cache = RenderCache::default();
    let mut cursor = None;
    terminal
        .draw(|frame| {
            cursor = crate::ui::right_panel::render(frame, &view, &state, &mut cache);
        })
        .expect("draw");

    let text = buffer_text(terminal.backend().buffer());
    assert!(text.contains("DeepSeek"), "{text}");
    assert!(text.contains("Gemini"), "{text}");
    assert!(text.contains("Grok"), "{text}");
    assert!(!text.contains("Native Agent"), "{text}");
    let pos = cursor.expect("focused web panel should show cursor");
    assert!(view.right_panel.contains(pos.into()));

    // 失焦时不返回硬件光标
    state.set_focus(FocusedContainer::Panes);
    let mut cursor_unfocused = None;
    terminal
        .draw(|frame| {
            cursor_unfocused = crate::ui::right_panel::render(frame, &view, &state, &mut cache);
        })
        .expect("draw unfocused");
    assert!(cursor_unfocused.is_none());
}
