use super::test_support::{desktop_config, geometry, mouse};
use super::*;
use crate::app::state::{AiWebSite, FocusedContainer, RightTab};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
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

#[test]
fn clicking_right_web_tab_and_site_switches_site_and_focuses_web() {
    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 50;
    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 36));
    let main_pane = state.active_tab().layout.focus();
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let web_tab = ui::right_panel::tab_rects(geo.view.right_panel)
        .into_iter()
        .find_map(|(tab, rect)| (tab == RightTab::Web).then_some(rect))
        .expect("Web tab rect");
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_tab.x,
            web_tab.y,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_tab, RightTab::Web);
    assert_eq!(state.focus(), FocusedContainer::Web);

    // 切回主区终端后再点击 Web 内容区中的 Gemini 站点，必须同时切换站点并聚焦 Web（不改主区焦点）
    let main_inner = crate::tiling::pane_inner_rect(
        geo.rects
            .iter()
            .find_map(|(id, rect)| (*id == main_pane).then_some(*rect))
            .expect("main rect"),
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            main_inner.x + 1,
            main_inner.y + 1,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.focus(), FocusedContainer::Panes);

    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);
    let mut gemini_hit = None;
    'search: for y in web_inner.y..web_inner.bottom() {
        for x in web_inner.x..web_inner.right() {
            if ui::main_content::lx::ai_web_site_hit(web_inner, &state.right_web.lx, x, y)
                == Some(AiWebSite::Gemini)
            {
                gemini_hit = Some((x, y));
                break 'search;
            }
        }
    }
    let (gx, gy) = gemini_hit.expect("Gemini site hit rect");
    handle_terminal_event(
        mouse(MouseEventKind::Down(MouseButton::Left), gx, gy),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert_eq!(state.right_web.lx.ai_web_site, AiWebSite::Gemini);
    assert_eq!(state.focus(), FocusedContainer::Web);
    assert!(!state.right_web.lx.ai_web_site_focus);
    assert_eq!(state.active_tab().layout.focus(), main_pane);
}

#[test]
fn right_web_wheel_drag_selection_copy_and_toast_work_inside_right_panel() {
    use crate::app::state::{AssistantStepView, ChatMessageView, ChatPartView};
    use crate::chat::events::PartKind;

    let config = desktop_config();
    let mut state = AppState::demo();
    state.prompt_width = 50;
    update::select_right_tab(&mut state, RightTab::Web);
    state.right_web.lx.chat.messages = vec![ChatMessageView {
        sequence: 0,
        id: "m1".into(),
        role: "assistant".into(),
        status: "complete".into(),
        turn_index: 0,
        kind: "chat".into(),
        shell: None,
        steps: vec![AssistantStepView::Part {
            position: 0,
            part: ChatPartView {
                kind: PartKind::Text,
                content: (0..30)
                    .map(|i| format!("Web history line {i:02}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                provider_metadata_json: None,
                started_at_ms: None,
                ended_at_ms: None,
                completed_at_ms: None,
            },
        }],
        model_label: None,
        error_code: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        duration_ms: None,
        reports: Vec::new(),
        attachments: Vec::new(),
        turn_output_tokens: None,
        decode_ms: None,
        turn_context: None,
    }];
    state.right_web.lx.chat.follow_bottom = true;

    let geo = geometry(&state, &config, Rect::new(0, 0, 140, 24));
    let mut sessions = HashMap::new();
    let mut cache = ui::RenderCache::default();
    let mut dirty = false;

    let lx_rects = super::mouse::hit::lx_rects(&state, &geo.rects, &geo.view);
    update::resolve_lx_history(&mut state, &lx_rects, &mut cache);

    // 滚轮向上滚动历史区（不穿透，改变 history_scroll）
    let web_inner = crate::tiling::pane_inner_rect(geo.view.right_panel);
    handle_terminal_event(
        mouse(MouseEventKind::ScrollUp, web_inner.x + 2, web_inner.y + 2),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(!state.right_web.lx.chat.follow_bottom);

    // 在历史区内拖拽选中并 Ctrl+C 复制，Toast 必须落在 right_web.lx.toast（非全局）
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_inner.x + 1,
            web_inner.y + 2,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Drag(MouseButton::Left),
            web_inner.x + 12,
            web_inner.y + 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    handle_terminal_event(
        mouse(
            MouseEventKind::Up(MouseButton::Left),
            web_inner.x + 12,
            web_inner.y + 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(
        state
            .lx_selection
            .is_some_and(|sel| sel.pane() == state.right_web_id && sel.range().is_some())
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
    assert!(state.right_web.lx.toast.is_some());
    assert!(state.toast.is_none());

    // 点击 toast 外部（仍在 Web 面板内）必须关闭该 toast
    handle_terminal_event(
        mouse(
            MouseEventKind::Down(MouseButton::Left),
            web_inner.x + 1,
            web_inner.bottom() - 3,
        ),
        &mut state,
        &mut sessions,
        &geo,
        &config,
        &mut cache,
        &mut dirty,
    );
    assert!(state.right_web.lx.toast.is_none());

    // sync_layout_geometry 必须保留 right_web_id 的 RenderCache 条目
    cache.pane(state.right_web_id);
    let mut last_screen = Rect::ZERO;
    let mut last_rects = Vec::new();
    let mut last_compact = false;
    super::session::sync_layout_geometry(
        &mut state,
        &mut sessions,
        &mut cache,
        &geo,
        &mut last_rects,
        &mut last_screen,
        &mut last_compact,
        &mut dirty,
    );
    assert!(cache.has_pane(state.right_web_id));
}
