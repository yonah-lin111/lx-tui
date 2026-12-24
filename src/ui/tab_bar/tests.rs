//! 单元测试；仅测试构建编译。

use super::*;
use crate::app::state::AppState;
use crate::app::update;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::style::Color;

const SCREEN: Rect = Rect {
    x: 0,
    y: 0,
    width: 100,
    height: 24,
};

fn view_for(state: &AppState) -> ViewLayout {
    crate::ui::layout::compute(
        SCREEN,
        &crate::ui::test_support::desktop_config(),
        state.sidebar_collapsed,
        state.sidebar_width,
        state.prompt_collapsed,
        state.prompt_width,
        state.prompt_left,
        state.panes_collapsed,
    )
}

fn state_with_tabs(count: usize) -> AppState {
    let mut state = AppState::demo();
    for _ in 1..count {
        update::create_tab(&mut state);
    }
    state
}

fn render_buffer(state: &AppState) -> ratatui::buffer::Buffer {
    let view = view_for(state);
    let mut terminal =
        Terminal::new(TestBackend::new(100, 24)).expect("test backend is infallible");
    if let Err(error) = terminal.draw(|frame| super::render(frame, &view, state)) {
        panic!("draw failed: {error}");
    }
    terminal.backend().buffer().clone()
}

#[test]
fn active_and_hovered_tabs_fill_backgrounds() {
    let mut state = state_with_tabs(2);
    state.tab_hover = Some(0);
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    let buffer = render_buffer(&state);
    let (hover_index, hover_rect) = bar.tabs[0];
    let (active_index, active_rect) = bar.tabs[1];
    assert_eq!(hover_index, 0, "hover 指向非激活标签");
    assert_eq!(active_index, 1);

    // 悬停标签使用显式深色背景（selection），不含尾部 | 分隔符。
    assert!(
        !buffer[(hover_rect.x, hover_rect.y)]
            .modifier
            .contains(ratatui::style::Modifier::REVERSED)
    );
    assert_eq!(buffer[(hover_rect.x, hover_rect.y)].bg, Color::Indexed(240));
    assert_eq!(buffer[(hover_rect.x, hover_rect.y)].fg, Color::Indexed(255));
    let active = &buffer[(active_rect.x, active_rect.y)];
    assert_eq!(active.bg, Color::Cyan);
    assert_eq!(active.fg, Color::Black);
    assert!(active.modifier.contains(ratatui::style::Modifier::BOLD));
    assert_eq!(
        buffer[(active_rect.right() - 2, active_rect.y)].bg,
        Color::Cyan,
        "标签文字区铺满背景"
    );
    assert_eq!(
        buffer[(active_rect.right() - 1, active_rect.y)].bg,
        Color::Reset,
        "尾部 | 分隔符不参与高亮"
    );
}

#[test]
fn single_tab_places_add_button_after_tab_without_arrows() {
    let state = AppState::demo();
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    assert!(!bar.overflow);
    assert_eq!(bar.scroll_left, None);
    assert_eq!(bar.scroll_right, None);
    let (_, rect) = bar.tabs[0];
    let add = bar.add.expect("add button is visible");
    assert_eq!(add.x, rect.right());
    assert_eq!(add.y, view.tab_bar.y);
}

#[test]
fn overflow_shows_scroll_buttons_and_clips_add_before_exit() {
    let state = state_with_tabs(20);
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    assert!(bar.overflow);
    let exit = crate::ui::exit_button(&view).expect("exit button is visible");
    let left = bar.scroll_left.expect("left button");
    let right = bar.scroll_right.expect("right button");
    let add = bar.add.expect("add button");
    assert_eq!(left.x, view.tab_bar.x);
    assert_eq!(right.right(), exit.x);
    assert_eq!(add.right(), right.x);
    let last_visible = bar.tabs.last().expect("visible tabs");
    assert!(last_visible.1.right() <= add.x);
}

#[test]
fn compact_tab_bar_uses_header_strip_separate_from_exit_slot() {
    let state = state_with_tabs(20);
    let view = crate::ui::layout::compute_with_panel(
        Rect::new(0, 0, 120, 24),
        &crate::config::Config::default(),
        false,
        20,
        false,
        30,
        false,
        false,
        None,
    );
    assert!(view.compact);
    let exit = crate::ui::exit_button(&view).expect("compact exit slot");
    assert_eq!(exit, view.compact_exit_button);
    assert!(view.tab_bar.right() < exit.x);
    let bar = layout(&view, state.active_workspace(), 0);
    assert!(bar.overflow);
    let left = bar.scroll_left.expect("left button");
    let right = bar.scroll_right.expect("right button");
    assert_eq!(left.x, view.tab_bar.x);
    assert_eq!(right.right(), view.tab_bar.right());
    assert!(bar.add.expect("add button").right() == right.x);
}

#[test]
fn max_scroll_reveals_last_tab_and_clamps_overflow() {
    let state = state_with_tabs(20);
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    assert!(bar.max_scroll > 0);
    let scrolled = layout(&view, state.active_workspace(), bar.max_scroll);
    assert_eq!(scrolled.scroll, bar.max_scroll);
    let last_index = state.active_workspace().tabs.len() - 1;
    assert_eq!(
        scrolled.tabs.last().map(|(index, _)| *index),
        Some(last_index)
    );
    let beyond = layout(&view, state.active_workspace(), bar.max_scroll + 99);
    assert_eq!(beyond.scroll, bar.max_scroll);
}

#[test]
fn tab_at_hits_visible_tabs_and_separator() {
    let state = AppState::demo();
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    let (index, rect) = bar.tabs[0];
    assert_eq!(tab_at(&bar, rect.x, rect.y), Some(index));
    assert_eq!(tab_at(&bar, rect.right() - 1, rect.y), Some(index));
    assert_eq!(tab_at(&bar, rect.right(), rect.y), None);
    assert_eq!(tab_at(&bar, rect.x, rect.y + 1), None);
}

#[test]
fn reveal_scroll_jumps_to_clipped_active_tab() {
    let state = state_with_tabs(20);
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    let target = reveal_scroll(&bar, state.active_workspace());
    assert!(target > 0);
    let after = layout(&view, state.active_workspace(), target);
    let active = state.active_workspace().active_tab;
    assert!(
        after
            .tabs
            .iter()
            .any(|(index, rect)| { *index == active && rect.width == after.tab_widths[active] })
    );
}

#[test]
fn reveal_scroll_keeps_visible_active_untouched() {
    let state = AppState::demo();
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    assert_eq!(reveal_scroll(&bar, state.active_workspace()), 0);
}

#[test]
fn tabs_render_icon_prefix() {
    let state = AppState::demo();
    let view = view_for(&state);
    let bar = layout(&view, state.active_workspace(), 0);
    let buffer = render_buffer(&state);
    let (_, rect) = bar.tabs[0];
    let row: String = (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol())
        .collect();
    assert!(
        row.contains(text::TAB_ITEM_ICON),
        "tab row must contain tab icon: {row:?}"
    );
    assert!(row.contains("tab 1"), "tab row must contain label: {row:?}");
}

#[test]
fn tab_with_pending_ask_is_two_columns_wider_and_shows_marker() {
    use crate::app::state::{AskState, RequestKey};

    let mut state = state_with_tabs(2);
    // 固定在第一个标签上挂 ask，才能同时验证「后续标签右移」。
    update::switch_tab(&mut state, 0);
    let view = view_for(&state);
    let before = layout(&view, state.active_workspace(), 0);
    let widths_before = before.tab_widths.clone();
    let second_x_before = before.tabs[1].1.x;

    let id = state.active_tab().layout.focus();
    let ask = AskState::new(
        RequestKey {
            pane: id,
            session: "s".into(),
            generation: 1,
        },
        "call".into(),
        Vec::new(),
    );
    state
        .pane_mut_anywhere(id)
        .expect("focused pane exists")
        .lx
        .ask = Some(ask);

    let after = layout(&view, state.active_workspace(), 0);
    assert_eq!(
        after.tab_widths[0],
        widths_before[0] + 2,
        "挂起 ask 的标签必须加宽两列"
    );
    assert_eq!(
        after.tabs[1].1.x,
        second_x_before + 2,
        "后续标签起点必须同步右移"
    );

    let buffer = render_buffer(&state);
    let rect = after.tabs[0].1;
    let row: String = (rect.x..rect.right())
        .map(|x| buffer[(x, rect.y)].symbol().to_string())
        .collect();
    assert!(row.contains('?'), "标签标题必须显示 `?` 标记：{row:?}");
    let q_x = (rect.x..rect.right())
        .find(|&x| buffer[(x, rect.y)].symbol() == "?")
        .expect("question mark cell");
    assert_eq!(
        buffer[(q_x, rect.y)].bg,
        Color::Cyan,
        "`?` 必须位于激活标签的青色背景内部"
    );
    assert_eq!(
        buffer[(q_x + 1, rect.y)].bg,
        Color::Cyan,
        "`?` 右侧内边距空格同样位于青色背景内部"
    );
    assert_eq!(
        buffer[(q_x, rect.y)].fg,
        Color::Indexed(166),
        "`?` 字体颜色必须使用深琥珀色，不得与背景或普通黑字混同"
    );
}

#[test]
fn overflow_in_very_narrow_tab_bar_never_overlaps_controls() {
    let state = state_with_tabs(10);
    for width in 1..=12u16 {
        let mut view = crate::ui::layout::compute_with_panel(
            Rect::new(0, 0, 40, 24),
            &crate::config::Config::default(),
            false,
            20,
            false,
            30,
            false,
            false,
            None,
        );
        view.tab_bar = Rect::new(5, 0, width, 1);
        let bar = layout(&view, state.active_workspace(), 0);
        let buttons: Vec<Rect> = [bar.scroll_left, bar.add, bar.scroll_right]
            .into_iter()
            .flatten()
            .collect();
        for pair in buttons.windows(2) {
            assert!(
                pair[0].right() <= pair[1].x,
                "width {width}: button {:?} overlaps {:?}",
                pair[0],
                pair[1]
            );
        }
        if let (Some((_, last_tab)), Some(add)) = (bar.tabs.last(), bar.add) {
            assert!(last_tab.right() <= add.x);
        }
    }
}
