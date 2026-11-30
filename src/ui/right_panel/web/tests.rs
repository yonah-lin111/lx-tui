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

    // 紧凑全屏 Web 态：底边框占满无 `[▶]`、header `[panel]` 高亮、right_web.lx.toast 在框内渲染
    let mut compact_cfg = Config {
        narrow_width: 100,
        ..Config::default()
    };
    let compact_area = Rect::new(0, 0, 90, 30);
    state.right_tab = RightTab::Web;
    crate::app::update::sync_compact_layout(&mut state, compact_area.width, &compact_cfg);
    state.set_focus(FocusedContainer::Web);
    let web_id = state.right_web_id;
    crate::app::update::show_lx_toast(
        &mut state,
        web_id,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Warning,
            "Web toast inside panel",
            Some(web_id),
            std::time::Instant::now(),
        ),
    );
    compact_cfg.narrow_width = 100;
    let mut compact_term =
        Terminal::new(TestBackend::new(compact_area.width, compact_area.height)).expect("backend");
    compact_term
        .draw(|frame| crate::ui::render_cached(frame, &state, &compact_cfg, &mut cache))
        .expect("compact draw");
    let compact_buf = compact_term.backend().buffer();
    let compact_text = buffer_text(compact_buf);
    assert!(
        compact_text.contains("Web toast inside panel"),
        "{compact_text}"
    );
    assert!(!compact_text.contains("[▶]"), "{compact_text}");
    assert!(!compact_text.contains("[pin]"), "{compact_text}");
    let compact_view = crate::ui::layout::compute_with_panel(
        compact_area,
        &compact_cfg,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    );
    assert_eq!(
        compact_buf[(
            compact_view.compact_right_button.x,
            compact_view.compact_right_button.y
        )]
            .bg,
        crate::ui::style::selected_item().bg.unwrap_or_default()
    );
}

#[test]
fn right_panel_web_renders_prompt_injection_hint_and_badge_from_app_state() {
    let mut state = AppState::demo();
    state.prompt_width = 64;
    state.right_tab = RightTab::Web;
    state.set_focus(FocusedContainer::Web);
    state.ai_web_prompts.deepseek.enabled = true;
    state.ai_web_prompts.deepseek.prompt = "Keep answers crisp.".into();

    let config = Config::default();
    let area = Rect::new(0, 0, 140, 40);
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
    terminal
        .draw(|frame| {
            let _ = crate::ui::right_panel::render(frame, &view, &state, &mut cache);
        })
        .expect("draw active");
    let active_text = buffer_text(terminal.backend().buffer());
    assert!(
        active_text.contains("● Prompt injection: On"),
        "{active_text}"
    );
    assert!(active_text.contains("─Prompt: On─"), "{active_text}");

    state.ai_web_prompts.deepseek.enabled = false;
    terminal
        .draw(|frame| {
            let _ = crate::ui::right_panel::render(frame, &view, &state, &mut cache);
        })
        .expect("draw off");
    let off_text = buffer_text(terminal.backend().buffer());
    assert!(off_text.contains("○ Prompt injection: Off"), "{off_text}");
    assert!(off_text.contains("─Prompt: Off─"), "{off_text}");

    state.ai_web_prompts.deepseek.prompt.clear();
    terminal
        .draw(|frame| {
            let _ = crate::ui::right_panel::render(frame, &view, &state, &mut cache);
        })
        .expect("draw unconfigured");
    let none_text = buffer_text(terminal.backend().buffer());
    assert!(none_text.contains("○ No prompt configured"), "{none_text}");
    assert!(none_text.contains("─Prompt: None─"), "{none_text}");
}
