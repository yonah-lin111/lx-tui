//! Todo 日程组件测试：一周快速点击感知带（Week Strip）与历史未完成顺延横幅（Rollover Banner）。

use super::*;
use crate::ui::right_panel::todo::schedule::{divider_week_button_rects, rollover_button_rects};

#[test]
fn week_strip_and_rollover_banner_hit_and_render() {
    let mut state = AppState::demo();
    let area = panel(46);
    state.todo.set_today_date("2026-10-31");
    state.todo.replace(vec![
        TodoRecord::new_on(
            "2026-10-30",
            "yesterday-open",
            TodoStatus::Todo,
            TodoPriority::P0,
            0,
        ),
        TodoRecord::new_on(
            "2026-10-31",
            "today-open",
            TodoStatus::Todo,
            TodoPriority::P1,
            0,
        ),
    ]);

    let (buffer, _) = render_panel(&state, area);
    let header = crate::ui::right_panel::geometry::header_rect(area).expect("header");
    let divider_y = header.y + crate::ui::right_panel::geometry::PROMPT_TOOLBAR_HEIGHT;
    let divider_text: String = (area.x..area.right())
        .map(|x| buffer[(x, divider_y)].symbol())
        .collect();
    assert!(
        divider_text.contains("2026/10/31 · Global"),
        "周感知带上方左侧边框包含 yyyy/mm/dd · <ws>: {divider_text:?}"
    );
    assert!(
        divider_text.contains("< 26-01 >"),
        "周感知带上方右侧边框包含可翻周的 < 26-01 >: {divider_text:?}"
    );
    let (prev_week_rect, next_week_rect) =
        divider_week_button_rects(area, &state).expect("右上角翻周按钮可见");
    for rect in [prev_week_rect, next_week_rect] {
        let cell = &buffer[(rect.x, rect.y)];
        assert!(
            !cell.modifier.contains(Modifier::DIM),
            "翻周按钮不得继承 DIM 修饰: {cell:?}"
        );
        assert!(
            cell.modifier.contains(Modifier::BOLD),
            "翻周按钮应保持 accent BOLD 修饰: {cell:?}"
        );
    }
    assert_eq!(
        week_strip_hit_at(area, &state, prev_week_rect.x, prev_week_rect.y),
        Some(WeekStripHit::PrevWeek)
    );
    assert_eq!(
        week_strip_hit_at(area, &state, next_week_rect.x, next_week_rect.y),
        Some(WeekStripHit::NextWeek)
    );

    let strip = week_strip_rect(area).expect("周感知带可见");
    let strip_text: String = (strip.x..strip.right())
        .map(|x| buffer[(x, strip.y)].symbol())
        .collect();
    assert!(
        strip_text.contains("Mon") && strip_text.contains("Sat"),
        "周感知带包含英文星期缩写: {strip_text:?}"
    );
    assert!(
        !strip_text.contains("30") && !strip_text.contains("31"),
        "周感知带已移除日期号数字: {strip_text:?}"
    );
    assert_eq!(
        week_strip_hit_at(area, &state, strip.x, strip.y),
        Some(WeekStripHit::PrevDay)
    );
    assert_eq!(
        week_strip_hit_at(area, &state, strip.right() - 1, strip.y),
        Some(WeekStripHit::NextDay)
    );

    let banner = rollover_banner_rect(area, &state).expect("顺延横幅可见");
    let banner_text: String = (banner.x..banner.right())
        .map(|x| buffer[(x, banner.y)].symbol())
        .collect();
    assert!(
        banner_text.contains("past"),
        "横幅提示历史未完成: {banner_text:?}"
    );
    let (action_rect, dismiss_rect) = rollover_button_rects(area, &state).expect("横幅按钮可见");
    assert_eq!(
        rollover_hit_at(area, &state, action_rect.x, action_rect.y),
        Some(RolloverHit::MoveToToday)
    );
    assert_eq!(
        rollover_hit_at(area, &state, dismiss_rect.x, dismiss_rect.y),
        Some(RolloverHit::Dismiss)
    );
}

#[test]
fn narrow_divider_falls_back_to_plain_week_range_without_buttons() {
    let mut state = AppState::demo();
    state.todo.set_today_date("2026-10-31");
    // 25 列内宽：放不下 `2026/10/31 · Glo…`（>=17 列）+ 间隔 + `< 26-01 >`（9 列，合计 >=27 列），
    // 能放下 `2026/10/31 · Global`（19 列）+ 间隔 + `26-01`（5 列，合计 25 列）。
    let narrow = panel(25);
    let (buffer, _) = render_panel(&state, narrow);
    let header = crate::ui::right_panel::geometry::header_rect(narrow).expect("header");
    let divider_y = header.y + crate::ui::right_panel::geometry::PROMPT_TOOLBAR_HEIGHT;
    let divider_text: String = (narrow.x..narrow.right())
        .map(|x| buffer[(x, divider_y)].symbol())
        .collect();
    assert!(
        divider_text.contains("2026/10/31 · Global"),
        "窄屏保留 yyyy/mm/dd · <ws>: {divider_text:?}"
    );
    assert!(
        divider_text.contains("26-01") && !divider_text.contains("< 26-01 >"),
        "窄屏分割线退化为纯周跨度: {divider_text:?}"
    );
    assert!(
        divider_week_button_rects(narrow, &state).is_none(),
        "退化时不得暴露翻周按钮命中区域"
    );
}

#[test]
fn divider_shows_workspace_name_and_truncates_before_dropping_week_buttons() {
    use crate::app::state::todo::TodoScope;
    use std::path::PathBuf;

    let mut state = AppState::demo();
    let ws_path = PathBuf::from("/tmp/super-long-workspace-name");
    state.workspaces[0].cwd = Some(ws_path.clone());
    state.workspaces[0].git = None;
    state.workspaces[0].name = "super-long-workspace-name".into();
    state.workspaces[0].name_is_manual = false;
    state.todo.set_today_date("2026-10-31");
    state.todo.select_scope(TodoScope::Workspace(ws_path));

    // 32 列内宽：能放下 `2026/10/31 · <ws>` + 间隔 + `< 26-01 >`，但 `<ws>` 需截断带省略号。
    let medium = panel(32);
    let (buffer, _) = render_panel(&state, medium);
    let header = crate::ui::right_panel::geometry::header_rect(medium).expect("header");
    let divider_y = header.y + crate::ui::right_panel::geometry::PROMPT_TOOLBAR_HEIGHT;
    let divider_text: String = (medium.x..medium.right())
        .map(|x| buffer[(x, divider_y)].symbol())
        .collect();
    assert!(
        divider_text.contains("2026/10/31 · super-lo…"),
        "优先截断过长工作区名以保住周翻页按钮: {divider_text:?}"
    );
    assert!(
        divider_text.contains("< 26-01 >"),
        "保留完整翻周按钮: {divider_text:?}"
    );
    assert!(divider_week_button_rects(medium, &state).is_some());

    // 20 列内宽：隐藏周跨度，但仍保留 `2026/10/31 · super-…`。
    let tighter = panel(20);
    let (buffer, _) = render_panel(&state, tighter);
    let header = crate::ui::right_panel::geometry::header_rect(tighter).expect("header");
    let divider_y = header.y + crate::ui::right_panel::geometry::PROMPT_TOOLBAR_HEIGHT;
    let divider_text: String = (tighter.x..tighter.right())
        .map(|x| buffer[(x, divider_y)].symbol())
        .collect();
    assert!(
        divider_text.contains("2026/10/31 · super-…"),
        "周跨度隐藏后保留截断作用域: {divider_text:?}"
    );
    assert!(!divider_text.contains("26-01"), "{divider_text:?}");
    assert!(divider_week_button_rects(tighter, &state).is_none());
}

#[test]
fn narrow_divider_keeps_date_when_week_range_omitted() {
    let mut state = AppState::demo();
    state.todo.set_today_date("2026-10-31");
    // 内宽处于 10..=16 区间时：放得下 `2026/10/31`（10 列），放不下最小作用域与周跨度，保底显示日期。
    for narrow in [Rect::new(0, 0, 12, PANEL_HEIGHT), panel(12)] {
        let (buffer, _) = render_panel(&state, narrow);
        let header = crate::ui::right_panel::geometry::header_rect(narrow).expect("header");
        let divider_y = header.y + crate::ui::right_panel::geometry::PROMPT_TOOLBAR_HEIGHT;
        let divider_text: String = (narrow.x..narrow.right())
            .map(|x| buffer[(x, divider_y)].symbol())
            .collect();
        assert!(
            divider_text.contains("2026/10/31"),
            "窄屏分割线仍应保留 yyyy/mm/dd: {divider_text:?}"
        );
        assert!(
            !divider_text.contains("·"),
            "极端窄屏省略作用域与分隔符避免重叠: {divider_text:?}"
        );
        assert!(
            !divider_text.contains("26-01"),
            "宽度不足时应省略周跨度避免重叠: {divider_text:?}"
        );
        assert!(
            divider_week_button_rects(narrow, &state).is_none(),
            "周跨度省略时不得暴露翻周按钮"
        );
    }
}

#[test]
fn tooltip_targets_include_rollover_banner_buttons() {
    use crate::app::tooltip::TooltipTarget;

    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.prompt_collapsed = false;
    state.todo.set_today_date("2026-10-31");
    state.todo.replace(vec![TodoRecord::new_on(
        "2026-10-30",
        "yesterday-open",
        TodoStatus::Todo,
        TodoPriority::P0,
        0,
    )]);

    let view = view_for(&state);
    let (action, dismiss) =
        rollover_button_rects(view.right_panel, &state).expect("rollover buttons visible");
    assert_eq!(
        crate::ui::tooltip::target_at(&view, &state, SCREEN, action.x + 1, action.y),
        Some(TooltipTarget::TodoRolloverMove)
    );
    assert_eq!(
        crate::ui::tooltip::target_at(&view, &state, SCREEN, dismiss.x, dismiss.y),
        Some(TooltipTarget::TodoRolloverDismiss)
    );
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoRolloverMove, &state),
        "move past unfinished todos to today"
    );
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoRolloverDismiss, &state),
        "dismiss rollover notice"
    );
}

#[test]
fn tooltip_targets_include_todo_day_and_week_switchers() {
    use crate::app::tooltip::TooltipTarget;

    let mut state = AppState::demo();
    state.right_tab = RightTab::Todo;
    state.prompt_collapsed = false;
    state.todo.set_today_date("2026-10-31");

    let view = view_for(&state);
    let targets = crate::ui::tooltip::targets(&view, &state, SCREEN);
    let prev_day = prev_day_rect(view.right_panel).expect("‹ visible");
    let next_day = next_day_rect(view.right_panel).expect("› visible");
    let (prev_week, next_week) =
        divider_week_button_rects(view.right_panel, &state).expect("< / > visible");

    assert!(targets.contains(&(TooltipTarget::TodoDayPrev, prev_day)));
    assert!(targets.contains(&(TooltipTarget::TodoDayNext, next_day)));
    assert!(targets.contains(&(TooltipTarget::TodoWeekPrev, prev_week)));
    assert!(targets.contains(&(TooltipTarget::TodoWeekNext, next_week)));
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoDayPrev, &state),
        crate::ui::text::TODO_TOOLTIP_DAY_PREV
    );
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoDayNext, &state),
        crate::ui::text::TODO_TOOLTIP_DAY_NEXT
    );
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoWeekPrev, &state),
        crate::ui::text::TODO_TOOLTIP_WEEK_PREV
    );
    assert_eq!(
        crate::ui::text::tooltip_hint(TooltipTarget::TodoWeekNext, &state),
        crate::ui::text::TODO_TOOLTIP_WEEK_NEXT
    );

    let mut narrow_view = view;
    narrow_view.right_panel = panel(18);
    let narrow_targets = crate::ui::tooltip::targets(&narrow_view, &state, SCREEN);
    assert!(
        narrow_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoDayPrev)
    );
    assert!(
        narrow_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoDayNext)
    );
    assert!(
        !narrow_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoWeekPrev)
    );
    assert!(
        !narrow_targets
            .iter()
            .any(|(t, _)| *t == TooltipTarget::TodoWeekNext)
    );
}
