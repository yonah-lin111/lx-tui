//! 单元测试；仅测试构建编译。

use super::*;

#[test]
fn normal_width_shows_all_regions() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(view.left_panel.width, config.sidebar_width);
    assert_eq!(view.left_panel.height, 30);
    assert_eq!(view.tab_bar.height, 1);
    assert_eq!(view.tab_bar, Rect::new(24, 0, 76, 1));
    assert_eq!(view.right_panel, Rect::new(70, 1, 30, 29));
    assert_eq!(view.main_content.width, 100 - config.sidebar_width - 30);
    assert_eq!(view.main_content.height, 29);
    assert_eq!(view.main_content.bottom(), 30);
}

#[test]
fn tab_bar_spans_main_area_and_prompt() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(view.tab_bar.right(), view.right_panel.right());
    assert_eq!(view.right_panel.y, view.main_content.y);
    assert_eq!(view.right_panel.height, view.main_content.height);
    assert_eq!(view.right_panel.bottom(), view.main_content.bottom());
}

#[test]
fn narrow_width_enters_compact_single_column() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 60, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert!(view.compact);
    assert_eq!(view.left_panel.width, 0);
    assert_eq!(view.tab_bar.height, 1);
    assert_eq!(view.tab_bar.y, 0);
    assert!(view.tab_bar.width > 0);
    assert_eq!(view.compact_left_button, Rect::new(0, 0, 4, 1));
    assert_eq!(view.compact_right_button.height, 1);
    assert_eq!(view.right_panel.width, 0);
    assert_eq!(view.main_content, Rect::new(0, 1, 60, 29));
}

#[test]
fn collapsed_sidebar_keeps_strip() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 120, 30),
        &config,
        true,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(view.left_panel.width, COLLAPSED_STRIP);
    assert_eq!(view.right_panel.width, 30);
    assert_eq!(view.main_content.width, 120 - COLLAPSED_STRIP - 30);
}

#[test]
fn collapsed_narrow_sidebar_stays_compact() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 60, 30),
        &config,
        true,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert!(view.compact);
    assert_eq!(view.left_panel.width, 0);
    assert_eq!(view.right_panel.width, 0);
}

#[test]
fn compact_header_stays_one_row_on_tall_screen() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute_with_panel(
        Rect::new(0, 0, 80, 24),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert!(view.compact);
    assert_eq!(view.compact_header, Rect::new(0, 0, 80, 1));
    assert_eq!(view.main_content, Rect::new(0, 1, 80, 23));
}

#[test]
fn compact_header_uses_one_row_on_short_screen() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute_with_panel(
        Rect::new(0, 0, 60, 12),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert_eq!(view.compact_header, Rect::new(0, 0, 60, 1));
    assert_eq!(view.main_content, Rect::new(0, 1, 60, 11));
}

#[test]
fn compact_fullscreen_panel_uses_body() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute_with_panel(
        Rect::new(0, 0, 60, 20),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        Some(CompactPanel::Right),
    );
    assert!(view.compact);
    assert_eq!(view.compact_header, Rect::new(0, 0, 60, 1));
    assert_eq!(view.main_content.width, 0);
    assert_eq!(view.left_panel.width, 0);
    assert_eq!(view.right_panel, Rect::new(0, 1, 60, 19));
}

#[test]
fn compact_fullscreen_left_panel_uses_body() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute_with_panel(
        Rect::new(0, 0, 60, 20),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        Some(CompactPanel::Left),
    );
    assert!(view.compact);
    assert_eq!(view.left_panel, Rect::new(0, 1, 60, 19));
    assert_eq!(view.main_content.width, 0);
    assert_eq!(view.right_panel.width, 0);
}

#[test]
fn default_threshold_is_160_columns() {
    let config = Config::default();
    assert_eq!(config.narrow_width, 160);
    let compact = compute_with_panel(
        Rect::new(0, 0, 160, 24),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert!(compact.compact);
    let desktop = compute_with_panel(
        Rect::new(0, 0, 161, 24),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert!(!desktop.compact);
}

#[test]
fn compact_nav_row_places_buttons_at_both_edges() {
    let config = Config::default();
    let view = compute_with_panel(
        Rect::new(0, 0, 120, 24),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert_eq!(view.compact_left_button.x, 0);
    assert_eq!(view.compact_exit_button.right(), 120);
    assert_eq!(view.compact_exit_button.width, 6);
    assert!(view.compact_left_button.right() < view.tab_bar.x);
    assert!(view.tab_bar.right() < view.compact_right_button.x);
    assert!(view.compact_right_button.right() < view.compact_exit_button.x);
    assert_eq!(view.compact_header, Rect::new(0, 0, 120, 1));
}

#[test]
fn compact_exit_button_degrades_progressively_with_width() {
    let config = Config::default();
    let state = crate::app::state::AppState::demo();
    let wide_compact = compute_for_state(Rect::new(0, 0, 54, 24), &config, &state);
    assert_eq!(wide_compact.compact_exit_button.width, 6);

    let medium_compact = compute_for_state(Rect::new(0, 0, 40, 24), &config, &state);
    assert_eq!(medium_compact.compact_exit_button.width, 3);
    assert!(
        medium_compact.compact_right_button.right() < medium_compact.compact_exit_button.x
    );

    let tiny_compact = compute_for_state(Rect::new(0, 0, 24, 24), &config, &state);
    assert_eq!(tiny_compact.compact_exit_button.width, 0);
    assert_eq!(tiny_compact.compact_right_button.right(), 24);
}

#[test]
fn desktop_layout_starts_above_narrow_width() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute_with_panel(
        Rect::new(0, 0, config.narrow_width + 1, 24),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
        None,
    );
    assert!(!view.compact);
    assert_eq!(view.compact_header.width, 0);
    assert_eq!(view.tab_bar.height, 1);
    assert_eq!(view.left_panel.width, config.sidebar_width);
}

#[test]
fn collapsed_prompt_becomes_right_strip() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        true,
        30,
        false,
        false,
    );
    assert_eq!(view.right_panel, Rect::new(96, 1, COLLAPSED_STRIP, 29));
    assert_eq!(
        view.main_content.width,
        100 - config.sidebar_width - COLLAPSED_STRIP
    );
}

#[test]
fn collapsing_prompt_keeps_stored_width() {
    let config = crate::ui::test_support::desktop_config();
    let collapsed = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        true,
        42,
        false,
        false,
    );
    let expanded = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        42,
        false,
        false,
    );
    assert_eq!(collapsed.right_panel.width, COLLAPSED_STRIP);
    assert_eq!(expanded.right_panel.width, 42);
}

#[test]
fn prompt_width_is_clamped_both_sides() {
    let config = crate::ui::test_support::desktop_config();
    let too_narrow = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        5,
        false,
        false,
    );
    assert_eq!(too_narrow.right_panel.width, config.min_pane_width);
    let too_wide = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        90,
        false,
        false,
    );
    assert_eq!(
        too_wide.right_panel.width,
        100 - config.sidebar_width - config.min_pane_width
    );
}

#[test]
fn prompt_splits_evenly_when_area_is_tiny() {
    let config = crate::ui::test_support::desktop_config();
    assert_eq!(clamp_prompt_width(10, 30, config.min_pane_width), 5);
    assert_eq!(10 - clamp_prompt_width(10, 30, config.min_pane_width), 5);
}

#[test]
fn tiny_area_does_not_overflow() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 10, 2),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(view.main_content.height, 1);
    assert_eq!(view.main_content.bottom(), 2);
    assert_eq!(view.right_panel.bottom(), 2);
}

#[test]
fn sidebar_sections_split_at_vertical_middle_when_expanded() {
    let sidebar = Rect::new(0, 0, 24, 24);
    let sections = sidebar_sections(sidebar, false).expect("sections are visible");
    assert_eq!(sections.workspaces, Rect::new(1, 1, 22, 11));
    assert_eq!(sections.divider, Rect::new(1, 12, 22, 1));
    assert_eq!(sections.agents, Rect::new(1, 13, 22, 10));
}

#[test]
fn sidebar_sections_dock_divider_to_bottom_when_agents_collapsed() {
    let sidebar = Rect::new(0, 0, 24, 24);
    let sections = sidebar_sections(sidebar, true).expect("sections are visible");
    assert_eq!(sections.workspaces.height, 21);
    assert_eq!(sections.divider.y, 22);
    assert_eq!(sections.agents.height, 0);
    assert_eq!(sections.divider.bottom(), sidebar.bottom() - 1);
}

#[test]
fn sidebar_sections_need_room_for_content() {
    assert_eq!(sidebar_sections(Rect::new(0, 0, 2, 24), false), None);
    assert_eq!(sidebar_sections(Rect::new(0, 0, 24, 3), false), None);
}

#[test]
fn default_side_width_is_two_fifths_of_main_area() {
    let config = crate::ui::test_support::desktop_config();
    let area = Rect::new(0, 0, 100, 30);
    assert_eq!(default_side_width(area, &config, false), 30);
    assert_eq!(
        default_side_width(area, &config, true),
        (100 - COLLAPSED_STRIP) * 2 / 5
    );
    assert_eq!(
        default_side_width(Rect::new(0, 0, 60, 30), &config, false),
        24
    );
}

#[test]
fn side_width_is_two_fifths_and_splits_when_tiny() {
    assert_eq!(side_width(76, 10), 30);
    assert_eq!(side_width(9, 10), 4);
}

#[test]
fn prompt_width_at_follows_boundary_and_clamps() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(prompt_width_at(&view, 70, config.min_pane_width), 30);
    assert_eq!(prompt_width_at(&view, 90, config.min_pane_width), 10);
    assert_eq!(
        prompt_width_at(&view, 0, config.min_pane_width),
        100 - config.sidebar_width - config.min_pane_width
    );
}

#[test]
fn sidebar_width_is_clamped_to_config_bounds() {
    let config = crate::ui::test_support::desktop_config();
    let too_narrow = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        5,
        false,
        30,
        false,
        false,
    );
    assert_eq!(too_narrow.left_panel.width, config.sidebar_min_width);
    let too_wide = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        99,
        false,
        30,
        false,
        false,
    );
    assert_eq!(too_wide.left_panel.width, config.sidebar_max_width);
    let collapsed = compute(
        Rect::new(0, 0, 120, 30),
        &config,
        true,
        99,
        false,
        30,
        false,
        false,
    );
    assert_eq!(collapsed.left_panel.width, COLLAPSED_STRIP);
}

#[test]
fn sidebar_width_at_follows_boundary_and_keeps_pane_minimum() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        30,
        false,
        false,
    );
    assert_eq!(sidebar_width_at(&view, &config, 23), config.sidebar_width);
    assert_eq!(sidebar_width_at(&view, &config, 30), 31);
    assert_eq!(
        sidebar_width_at(&view, &config, 60),
        config.sidebar_max_width
    );
    assert_eq!(
        sidebar_width_at(&view, &config, 0),
        config.sidebar_min_width
    );

    // 主区只剩 10 列时上限收缩到总宽 - prompt - min_pane_width。
    let tight = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        24,
        false,
        60,
        false,
        false,
    );
    assert_eq!(sidebar_width_at(&tight, &config, 99), 30);
}

#[test]
fn prompt_left_places_prompt_next_to_sidebar() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        46,
        true,
        false,
    );
    assert!(view.right_panel_left);
    assert_eq!(view.tab_bar, Rect::new(24, 0, 76, 1));
    assert_eq!(view.right_panel, Rect::new(24, 1, 46, 29));
    assert_eq!(view.main_content, Rect::new(70, 1, 30, 29));
}

#[test]
fn collapsed_panes_dock_to_right_edge() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        46,
        true,
        true,
    );
    assert_eq!(view.main_content, Rect::new(96, 1, COLLAPSED_STRIP, 29));
    assert_eq!(view.right_panel, Rect::new(24, 1, 72, 29));
}

#[test]
fn collapsed_prompt_ignored_when_prompt_left() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        true,
        46,
        true,
        false,
    );
    // 位置模型：prompt 在左不可折叠，折叠标记失效。
    assert_eq!(view.right_panel, Rect::new(24, 1, 46, 29));
}

#[test]
fn prompt_width_at_mirrors_for_left_prompt() {
    let config = crate::ui::test_support::desktop_config();
    let view = compute(
        Rect::new(0, 0, 100, 30),
        &config,
        false,
        config.sidebar_width,
        false,
        46,
        true,
        false,
    );
    // 分隔线两列：69（prompt 右边框，映射为当前宽度）与 70（窗格左边框）。
    assert_eq!(prompt_width_at(&view, 69, config.min_pane_width), 46);
    assert_eq!(prompt_width_at(&view, 40, config.min_pane_width), 17);
    assert_eq!(
        prompt_width_at(&view, 99, config.min_pane_width),
        100 - config.sidebar_width - config.min_pane_width
    );
}

#[test]
fn ultra_narrow_compact_header_buttons_never_overlap() {
    let config = Config::default();
    for width in 1..=16 {
        let view = compute_with_panel(
            Rect::new(0, 0, width, 12),
            &config,
            false,
            config.sidebar_width,
            false,
            30,
            false,
            false,
            None,
        );
        assert!(view.compact);
        assert!(
            view.compact_left_button.right() <= view.compact_right_button.x,
            "width {width}: left {:?} overlaps right {:?}",
            view.compact_left_button,
            view.compact_right_button
        );
        assert!(
            view.tab_bar.right() <= view.compact_right_button.x,
            "width {width}: tab_bar {:?} overlaps right {:?}",
            view.tab_bar,
            view.compact_right_button
        );
    }
}
