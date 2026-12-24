//! `ui::controls` 单元测试：侧栏底边框 `[WEB]` 按钮几何、宽度门槛与悬浮提示。

use ratatui::Terminal as RatatuiTerminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Rect;

use super::*;
use crate::app::state::AppState;
use crate::app::tooltip::TooltipTarget;
use crate::ui::{layout, render, text};

fn render_lines(state: &AppState) -> Vec<String> {
    let config = crate::ui::test_support::desktop_config();
    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    if let Err(error) = terminal.draw(|frame| render(frame, state, &config)) {
        panic!("draw failed: {error}");
    }
    let buffer = terminal.backend().buffer().clone();
    (0..buffer.area.height)
        .map(|y| {
            (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect()
        })
        .collect()
}

fn view_for(state: &AppState) -> layout::ViewLayout {
    layout::compute(
        Rect::new(0, 0, 100, 24),
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    )
}

#[test]
fn web_button_renders_and_hits() {
    let mut state = AppState::demo();
    state.sidebar_collapsed = false;
    state.settings_available = true;
    let view = view_for(&state);
    let web = web_button(&view, &state).expect("web button fits in the sidebar");
    assert_eq!(web.x, view.left_panel.x + 1);
    assert_eq!(web.y, view.left_panel.bottom() - 1);
    assert_eq!(web.width, 5);
    assert_eq!(web.height, 1);
    for column in web.x..web.right() {
        assert!(web_button_at(&view, &state, column, web.y));
    }
    assert!(!web_button_at(&view, &state, web.x - 1, web.y));
    assert!(!web_button_at(&view, &state, web.right(), web.y));
    assert!(!web_button_at(
        &view,
        &state,
        web.x,
        web.y.saturating_sub(1)
    ));

    let lines = render_lines(&state);
    let bottom: Vec<char> = lines[web.y as usize]
        .chars()
        .skip(usize::from(view.left_panel.x))
        .take(usize::from(view.left_panel.width))
        .collect();
    assert_eq!(bottom[1..6].iter().collect::<String>(), text::WEB_LABEL);

    // 折叠态或服务不可用时隐藏。
    state.sidebar_collapsed = true;
    let collapsed_view = view_for(&state);
    assert!(web_button(&collapsed_view, &state).is_none());
    assert!(!web_button_at(&collapsed_view, &state, web.x, web.y));
    state.sidebar_collapsed = false;
    state.settings_available = false;
    let unavailable = view_for(&state);
    assert!(web_button(&unavailable, &state).is_none());
    assert!(!web_button_at(&unavailable, &state, web.x, web.y));
}

#[test]
fn web_button_width_threshold_is_eleven() {
    let mut state = AppState::demo();
    state.sidebar_collapsed = false;
    state.settings_available = true;
    let mut view = view_for(&state);

    view.left_panel = Rect::new(0, 0, 10, 24);
    assert!(
        web_button(&view, &state).is_none(),
        "宽度 10 时 [WEB] 必须隐藏"
    );
    assert!(!web_button_at(&view, &state, 1, 23));

    view.left_panel = Rect::new(0, 0, 11, 24);
    assert!(
        web_button(&view, &state).is_some(),
        "宽度 11 时 [WEB] 恰好显示"
    );
    assert!(web_button_at(&view, &state, 1, 23));
}

/// 侧栏底边框左端渲染 `[WEB]`，`[WEB]` 右侧至折叠按钮之间只剩底边线。
#[test]
fn sidebar_bottom_border_has_web_button() {
    let mut state = AppState::demo();
    state.sidebar_collapsed = false;
    state.settings_available = true;
    let view = view_for(&state);
    let web = web_button(&view, &state).expect("web button fits");
    let collapse = collapse_buttons(&view, state.agents_collapsed)
        .into_iter()
        .find(|button| button.target == CollapseTarget::Sidebar)
        .expect("sidebar collapse button visible");
    let lines = render_lines(&state);
    let bottom: Vec<char> = lines[web.y as usize]
        .chars()
        .skip(usize::from(view.left_panel.x))
        .take(usize::from(view.left_panel.width))
        .collect();
    let bottom_str: String = bottom.iter().collect();

    assert_eq!(
        bottom[1..6].iter().collect::<String>(),
        text::WEB_LABEL,
        "{bottom_str}"
    );
    let after_web = usize::from(web.right() - view.left_panel.x);
    let collapse_start = usize::from(collapse.area.x - view.left_panel.x);
    let tail: String = bottom[after_web..collapse_start].iter().collect();
    assert!(
        !tail.is_empty(),
        "`[WEB]` 与折叠按钮之间应有底边线: {bottom_str}"
    );
    assert!(
        tail.chars().all(|c| c == '─'),
        "`[WEB]` 右侧至折叠按钮之间应全为 `─`: {bottom_str}"
    );
    assert!(
        !bottom_str.contains("[SET]") && !bottom_str.contains("[USE]"),
        "不应再出现旧按钮: {bottom_str}"
    );
}

/// 侧栏底边框 tooltip 命中 `[WEB]`，且按钮右侧至折叠按钮之间无多余目标。
#[test]
fn tooltip_target_points_at_web_button() {
    let mut state = AppState::demo();
    state.sidebar_collapsed = false;
    state.settings_available = true;
    let view = view_for(&state);
    let screen = Rect::new(0, 0, 100, 24);
    let web = web_button(&view, &state).expect("web button fits");
    let collapse = collapse_buttons(&view, state.agents_collapsed)
        .into_iter()
        .find(|button| button.target == CollapseTarget::Sidebar)
        .expect("sidebar collapse button visible");

    assert_eq!(
        text::tooltip_hint(TooltipTarget::SidebarWeb, &state),
        "open web"
    );
    for column in web.x..web.right() {
        assert_eq!(
            crate::ui::tooltip::target_at(&view, &state, screen, column, web.y),
            Some(TooltipTarget::SidebarWeb)
        );
    }
    let mut column = web.right();
    while column < collapse.area.x {
        assert_eq!(
            crate::ui::tooltip::target_at(&view, &state, screen, column, web.y),
            None,
            "侧栏底边框第 {column} 列不应有 tooltip 目标（[WEB] 右侧无按钮）"
        );
        column += 1;
    }
}

#[test]
fn compact_fullscreen_left_panel_keeps_agents_toggle_and_web_button() {
    let mut state = AppState::demo();
    state.settings_available = true;
    state.sidebar_collapsed = true;
    state.set_focus(crate::app::state::FocusedContainer::Sidebar);
    let config = crate::config::Config::default();
    let view = layout::compute_with_panel(
        Rect::new(0, 0, 100, 24),
        &config,
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
        state.compact_panel(),
    );
    assert!(view.compact);
    let buttons = collapse_buttons(&view, state.agents_collapsed);
    assert_eq!(buttons.len(), 1);
    assert_eq!(buttons[0].target, CollapseTarget::Agents);
    assert!(web_button(&view, &state).is_some());

    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    terminal
        .draw(|frame| render(frame, &state, &config))
        .expect("draw compact left");
    let buffer = terminal.backend().buffer();
    let agents_row: String = (buttons[0].area.x..buttons[0].area.right())
        .map(|x| buffer[(x, buttons[0].area.y)].symbol())
        .collect();
    assert_eq!(agents_row, text::AGENTS_COLLAPSE_LABEL);
}

#[test]
fn compact_exit_button_returns_header_slot_and_renders_full_or_short_label() {
    let state = AppState::demo();
    let config = crate::config::Config::default();

    let view_full = layout::compute_for_state(Rect::new(0, 0, 80, 24), &config, &state);
    let full_rect = exit_button(&view_full).expect("compact exit at width 80");
    assert_eq!(full_rect.width, 6);
    assert!(exit_button_at(&view_full, full_rect.x, full_rect.y));

    let view_short = layout::compute_for_state(Rect::new(0, 0, 40, 24), &config, &state);
    let short_rect = exit_button(&view_short).expect("compact short exit at width 40");
    assert_eq!(short_rect.width, 3);
    assert!(exit_button_at(&view_short, short_rect.x, short_rect.y));

    let view_tiny = layout::compute_for_state(Rect::new(0, 0, 24, 24), &config, &state);
    assert!(exit_button(&view_tiny).is_none());
}

#[test]
fn compact_prompt_and_todo_show_pin_button_at_bottom_right_edge() {
    let mut state = AppState::demo();
    let config = crate::config::Config::default();
    state.right_tab = crate::app::state::RightTab::Prompt;
    state.set_focus(crate::app::state::FocusedContainer::Prompt);
    let view = layout::compute_for_state(Rect::new(0, 0, 60, 20), &config, &state);
    let pin = prompt_pin_button_in(view.right_panel, false, true).expect("compact pin");
    assert_eq!(pin.right(), view.right_panel.right() - PANEL_BUTTON_MARGIN);
    assert!(prompt_pin_at(&view, &state, pin.x, pin.y));

    let mut terminal =
        RatatuiTerminal::new(TestBackend::new(60, 20)).expect("test backend is infallible");
    terminal
        .draw(|frame| render(frame, &state, &config))
        .expect("draw compact prompt");
    let buffer = terminal.backend().buffer();
    let rendered: String = (pin.x..pin.right())
        .map(|x| buffer[(x, pin.y)].symbol())
        .collect();
    assert_eq!(rendered, text::PROMPT_UNPINNED_LABEL);

    // Todo 面板与已钉住 [unpin] 状态同样在紧凑底边右端可见且可命中。
    state.right_tab = crate::app::state::RightTab::Todo;
    state.set_focus(crate::app::state::FocusedContainer::Todo);
    state.prompt_pinned = Some(0);
    let view_todo = layout::compute_for_state(Rect::new(0, 0, 60, 20), &config, &state);
    let unpin = prompt_pin_button_in(view_todo.right_panel, true, true).expect("compact unpin");
    assert_eq!(
        unpin.right(),
        view_todo.right_panel.right() - PANEL_BUTTON_MARGIN
    );
    assert!(prompt_pin_at(&view_todo, &state, unpin.x, unpin.y));

    // 切到 Files Tab 时隐藏 [pin]。
    state.right_tab = crate::app::state::RightTab::Files;
    state.set_focus(crate::app::state::FocusedContainer::Files);
    assert!(!prompt_pin_at(&view, &state, pin.x, pin.y));
}
