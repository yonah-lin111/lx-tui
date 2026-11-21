//! Todo 面板的日程组件：一周快速点击感知带（Week Strip）与历史未完成顺延横幅（Rollover Banner）。
//!
//! 几何计算与渲染共用同一套纯函数，保证鼠标点击命中与画面像素严格对齐。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{AppState, WeekDayView};
use crate::ui::right_panel::geometry;
use crate::ui::{style, text};

use super::{write_cell, write_inline};

/// 一周快速点击感知带与分割线翻周控件的点击命中目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeekStripHit {
    /// 上一周（分割线右上角 `<`）。
    PrevWeek,
    /// 下一周（分割线右上角 `>`）。
    NextWeek,
    /// 前一天（周感知带左侧 `‹`）。
    PrevDay,
    /// 后一天（周感知带右侧 `›`）。
    NextDay,
    /// 选中某一天（`YYYY-MM-DD`）。
    Day(String),
}

/// 顺延横幅的点击命中目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RolloverHit {
    /// 将历史未完成一键顺延到今天。
    MoveToToday,
    /// 关闭横幅提醒。
    Dismiss,
}

/// 一周感知带所在行矩形（位于工具栏分割线正下方、列表区正上方，占主体区首行）。
///
/// 主体区过矮（`< MIN_SPLIT_BODY`）或过窄（`< 11` 列）时自动降级隐藏，让列表独占。
pub fn week_strip_rect(panel: Rect) -> Option<Rect> {
    let body = super::body_rect(panel);
    if body.height < super::MIN_SPLIT_BODY || body.width < 11 {
        return None;
    }
    Some(Rect::new(body.x, body.y, body.width, 1))
}

/// 前一天按钮 `‹` 矩形。
pub fn prev_day_rect(panel: Rect) -> Option<Rect> {
    let strip = week_strip_rect(panel)?;
    Some(Rect::new(strip.x, strip.y, 1, 1))
}

/// 后一天按钮 `›` 矩形。
pub fn next_day_rect(panel: Rect) -> Option<Rect> {
    let strip = week_strip_rect(panel)?;
    Some(Rect::new(strip.right().saturating_sub(1), strip.y, 1, 1))
}

/// 分割线左侧 `<ws>` 的最小可读宽度（不含 ` · `）；不足该宽度时先降级右侧周跨度，再极端窄屏回落为纯日期。
const MIN_DIVIDER_SCOPE_WIDTH: u16 = 4;

/// 分割线右上角周范围与翻周按钮的共享几何。
struct DividerWeekLayout {
    range_text: String,
    full_rect: Rect,
    range_rect: Rect,
    buttons: Option<(Rect, Rect)>,
}

/// 分割线整行标签（左侧 `yyyy/mm/dd · <ws>` + 右侧 `< DD-DD >` / `DD-DD`）共享几何。
///
/// 渲染与鼠标命中统一调用，避免视觉位置与点击区域错位。
struct DividerLayout {
    divider_y: u16,
    inner: Rect,
    date_str: String,
    scope_text: Option<String>,
    week: Option<DividerWeekLayout>,
}

/// 计算分割线左侧 `yyyy/mm/dd · <ws>` 与右侧周范围的共享布局：
/// 1. 优先保留完整 `yyyy/mm/dd` + `< DD-DD >`，将剩余宽度分配给 `<ws>`（超长省略号截断）；
/// 2. `<ws>` 可用宽不足 `MIN_DIVIDER_SCOPE_WIDTH` 时依次降级 `< DD-DD >` → `DD-DD` → 隐藏周跨度；
/// 3. 极端窄屏无法同时容纳 `yyyy/mm/dd · ` 与最小可读 `<ws>` 时省略作用域前缀，保底显示 `yyyy/mm/dd`。
fn divider_layout(panel: Rect, state: &AppState) -> Option<DividerLayout> {
    let header = geometry::header_rect(panel)?;
    let divider_y = header.y + geometry::PROMPT_TOOLBAR_HEIGHT;
    let inner = crate::tiling::pane_inner_rect(panel);

    let date_str = state.todo.selected_date().replace('-', "/");
    let date_w = u16::try_from(UnicodeWidthStr::width(date_str.as_str())).unwrap_or(u16::MAX);
    let sep_w = u16::try_from(UnicodeWidthStr::width(text::TODO_DIVIDER_SEP)).unwrap_or(3);
    let raw_scope = crate::app::update::todo_scope_label(state, state.todo.active_scope());
    let raw_scope_w = u16::try_from(UnicodeWidthStr::width(raw_scope.as_str())).unwrap_or(u16::MAX);
    let min_scope_w = raw_scope_w.min(MIN_DIVIDER_SCOPE_WIDTH);

    let week_dates = crate::db::todo::week_dates(state.todo.selected_date());
    let mon_day = crate::db::todo::day_of_month(&week_dates[0]);
    let sun_day = crate::db::todo::day_of_month(&week_dates[6]);
    let range_text = format!("{:02}-{:02}", mon_day, sun_day);
    let range_w = u16::try_from(UnicodeWidthStr::width(range_text.as_str())).unwrap_or(u16::MAX);
    let prev_w = u16::try_from(UnicodeWidthStr::width(text::TODO_WEEK_PREV_LABEL)).unwrap_or(1);
    let next_w = u16::try_from(UnicodeWidthStr::width(text::TODO_WEEK_NEXT_LABEL)).unwrap_or(1);
    let full_w = prev_w
        .saturating_add(1)
        .saturating_add(range_w)
        .saturating_add(1)
        .saturating_add(next_w);

    let make_full_week = || {
        let full_x = inner.right().saturating_sub(full_w);
        let prev_rect = Rect::new(full_x, divider_y, prev_w, 1);
        let range_x = full_x.saturating_add(prev_w).saturating_add(1);
        let range_rect = Rect::new(range_x, divider_y, range_w, 1);
        let next_x = range_x.saturating_add(range_w).saturating_add(1);
        let next_rect = Rect::new(next_x, divider_y, next_w, 1);
        DividerWeekLayout {
            range_text: range_text.clone(),
            full_rect: Rect::new(full_x, divider_y, full_w, 1),
            range_rect,
            buttons: Some((prev_rect, next_rect)),
        }
    };
    let make_plain_week = || {
        let range_x = inner.right().saturating_sub(range_w);
        let range_rect = Rect::new(range_x, divider_y, range_w, 1);
        DividerWeekLayout {
            range_text: range_text.clone(),
            full_rect: range_rect,
            range_rect,
            buttons: None,
        }
    };

    let avail = inner.width;
    let (scope_text, week) = if raw_scope_w > 0 {
        let min_left_with_scope = date_w.saturating_add(sep_w).saturating_add(min_scope_w);
        if min_left_with_scope.saturating_add(1).saturating_add(full_w) <= avail {
            let scope_room = avail
                .saturating_sub(full_w)
                .saturating_sub(1)
                .saturating_sub(date_w)
                .saturating_sub(sep_w);
            (
                Some(text::ellipsize_width(&raw_scope, usize::from(scope_room))),
                Some(make_full_week()),
            )
        } else if min_left_with_scope
            .saturating_add(1)
            .saturating_add(range_w)
            <= avail
        {
            let scope_room = avail
                .saturating_sub(range_w)
                .saturating_sub(1)
                .saturating_sub(date_w)
                .saturating_sub(sep_w);
            (
                Some(text::ellipsize_width(&raw_scope, usize::from(scope_room))),
                Some(make_plain_week()),
            )
        } else if min_left_with_scope <= avail {
            let scope_room = avail.saturating_sub(date_w).saturating_sub(sep_w);
            (
                Some(text::ellipsize_width(&raw_scope, usize::from(scope_room))),
                None,
            )
        } else {
            (None, None)
        }
    } else if date_w.saturating_add(1).saturating_add(full_w) <= avail {
        (None, Some(make_full_week()))
    } else if date_w.saturating_add(1).saturating_add(range_w) <= avail {
        (None, Some(make_plain_week()))
    } else {
        (None, None)
    };

    Some(DividerLayout {
        divider_y,
        inner,
        date_str,
        scope_text,
        week,
    })
}

/// 分割线右上角 `<` / `>` 翻周按钮矩形；宽度不足以并排显示时返回 `None`。
pub fn divider_week_button_rects(panel: Rect, state: &AppState) -> Option<(Rect, Rect)> {
    divider_layout(panel, state)?.week?.buttons
}

/// 周一至周日 7 个日期槽位的矩形（`index` 为 `0..7`）。
pub fn week_day_rect(panel: Rect, index: usize) -> Option<Rect> {
    if index >= 7 {
        return None;
    }
    let strip = week_strip_rect(panel)?;
    let mid_w = strip.width.saturating_sub(2);
    let slot_w = mid_w / 7;
    if slot_w == 0 {
        return None;
    }
    let total_w = slot_w.saturating_mul(7);
    let start_x = strip
        .x
        .saturating_add(1)
        .saturating_add(mid_w.saturating_sub(total_w) / 2);
    let x = start_x.saturating_add(slot_w.saturating_mul(u16::try_from(index).unwrap_or(0)));
    Some(Rect::new(x, strip.y, slot_w, 1))
}

/// 一周感知带与右上角翻周按钮鼠标点击命中。
pub fn week_strip_hit_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<WeekStripHit> {
    if let Some((prev_week, next_week)) = divider_week_button_rects(panel, state) {
        if prev_week.contains((column, row).into()) {
            return Some(WeekStripHit::PrevWeek);
        }
        if next_week.contains((column, row).into()) {
            return Some(WeekStripHit::NextWeek);
        }
    }
    if prev_day_rect(panel).is_some_and(|r| r.contains((column, row).into())) {
        return Some(WeekStripHit::PrevDay);
    }
    if next_day_rect(panel).is_some_and(|r| r.contains((column, row).into())) {
        return Some(WeekStripHit::NextDay);
    }
    let days = state.todo.week_days();
    for (index, day) in days.iter().enumerate() {
        if let Some(rect) = week_day_rect(panel, index)
            && rect.contains((column, row).into())
        {
            return Some(WeekStripHit::Day(day.date.clone()));
        }
    }
    None
}

/// 历史未完成顺延横幅矩形（仅在查看今天、有历史未完成且未忽略时占用列表区首行）。
pub fn rollover_banner_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if !state.todo.has_rollover_banner() {
        return None;
    }
    let base = super::list_rect(panel);
    if base.height < 2 || base.width < 14 {
        return None;
    }
    Some(Rect::new(base.x, base.y, base.width, 1))
}

/// 顺延横幅内 `[move to today]` 与 `[x]` 按钮矩形。
pub fn rollover_button_rects(panel: Rect, state: &AppState) -> Option<(Rect, Rect)> {
    let banner = rollover_banner_rect(panel, state)?;
    let dismiss_w =
        u16::try_from(UnicodeWidthStr::width(text::TODO_ROLLOVER_DISMISS_LABEL)).unwrap_or(3);
    let full_action_w =
        u16::try_from(UnicodeWidthStr::width(text::TODO_ROLLOVER_ACTION_LABEL)).unwrap_or(15);
    let short_action_w = u16::try_from(UnicodeWidthStr::width(
        text::TODO_ROLLOVER_SHORT_ACTION_LABEL,
    ))
    .unwrap_or(6);
    let action_w = if banner.width >= full_action_w.saturating_add(dismiss_w).saturating_add(10) {
        full_action_w
    } else {
        short_action_w
    };
    if banner.width < action_w.saturating_add(1).saturating_add(dismiss_w) {
        return None;
    }
    let dismiss_x = banner.right().saturating_sub(dismiss_w);
    let action_x = dismiss_x.saturating_sub(1).saturating_sub(action_w);
    Some((
        Rect::new(action_x, banner.y, action_w, 1),
        Rect::new(dismiss_x, banner.y, dismiss_w, 1),
    ))
}

/// 顺延横幅鼠标点击命中。
pub fn rollover_hit_at(
    panel: Rect,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<RolloverHit> {
    let (action_rect, dismiss_rect) = rollover_button_rects(panel, state)?;
    if action_rect.contains((column, row).into()) {
        return Some(RolloverHit::MoveToToday);
    }
    if dismiss_rect.contains((column, row).into()) {
        return Some(RolloverHit::Dismiss);
    }
    None
}

/// 绘制周感知带上方分割线内嵌的日期与作用域标签：
/// 左侧 `yyyy/mm/dd · <ws>`（窄屏按规则截断 `<ws>` 或降级），右侧当前周跨度与翻周按钮（`< DD-DD >`，窄屏退化为 `DD-DD`）。
pub(super) fn render_divider_labels(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let Some(layout) = divider_layout(panel, state) else {
        return;
    };
    let divider_y = layout.divider_y;
    let inner = layout.inner;

    let date_w =
        u16::try_from(UnicodeWidthStr::width(layout.date_str.as_str())).unwrap_or(u16::MAX);
    let left_x = inner.x;
    if left_x.saturating_add(date_w) <= inner.right() {
        let sep_w = u16::try_from(UnicodeWidthStr::width(text::TODO_DIVIDER_SEP)).unwrap_or(3);
        let scope_w = layout.scope_text.as_deref().map_or(0, |scope| {
            sep_w.saturating_add(u16::try_from(UnicodeWidthStr::width(scope)).unwrap_or(u16::MAX))
        });
        let total_left_w = date_w
            .saturating_add(scope_w)
            .min(inner.right().saturating_sub(left_x));
        let left_rect = Rect::new(left_x, divider_y, total_left_w, 1);
        buf.set_style(left_rect, Style::reset());
        let next_x = write_inline(
            buf,
            left_rect,
            left_x,
            &layout.date_str,
            style::border_title(),
        );
        if let Some(scope) = layout.scope_text.as_deref() {
            let next_x = write_inline(
                buf,
                left_rect,
                next_x,
                text::TODO_DIVIDER_SEP,
                style::border_label_value(),
            );
            write_inline(buf, left_rect, next_x, scope, style::border_label_value());
        }
    }

    if let Some(week) = layout.week {
        buf.set_style(week.full_rect, Style::reset());
        if let Some((prev_rect, next_rect)) = week.buttons {
            let full_text = format!(
                "{} {} {}",
                text::TODO_WEEK_PREV_LABEL,
                week.range_text,
                text::TODO_WEEK_NEXT_LABEL
            );
            write_inline(
                buf,
                week.full_rect,
                week.full_rect.x,
                &full_text,
                style::border_title(),
            );
            write_cell(
                buf,
                prev_rect.x,
                prev_rect.y,
                text::TODO_WEEK_PREV_LABEL,
                style::accent(),
            );
            write_cell(
                buf,
                next_rect.x,
                next_rect.y,
                text::TODO_WEEK_NEXT_LABEL,
                style::accent(),
            );
        } else {
            write_inline(
                buf,
                week.range_rect,
                week.range_rect.x,
                &week.range_text,
                style::border_title(),
            );
        }
    }
}

/// 绘制一周快速点击感知带（位于工具栏分割线下方）。
pub(super) fn render_week_strip(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let Some(strip) = week_strip_rect(panel) else {
        return;
    };
    buf.set_style(strip, Style::reset());
    let (Some(prev), Some(next)) = (prev_day_rect(panel), next_day_rect(panel)) else {
        return;
    };
    write_cell(
        buf,
        prev.x,
        prev.y,
        text::TODO_DAY_PREV_LABEL,
        style::accent(),
    );
    write_cell(
        buf,
        next.x,
        next.y,
        text::TODO_DAY_NEXT_LABEL,
        style::accent(),
    );

    let days = state.todo.week_days();
    for (index, day) in days.iter().enumerate() {
        let Some(slot) = week_day_rect(panel, index) else {
            continue;
        };
        render_week_day_slot(buf, slot, day);
    }
}

fn render_week_day_slot(buf: &mut Buffer, slot: Rect, day: &WeekDayView) {
    let dot = if day.is_today {
        text::TODO_TODAY_DOT
    } else {
        ""
    };
    let width = usize::from(slot.width);
    let label = if width >= 5 && day.is_today {
        format!("{} {dot}", day.weekday_short)
    } else if width >= 4 && day.is_today {
        format!("{}{dot}", day.weekday_short)
    } else if width >= 3 {
        day.weekday_short.to_string()
    } else if width >= 2 && day.is_today {
        format!("{}{dot}", day.weekday_initial)
    } else {
        day.weekday_initial.to_string()
    };
    let label_w = UnicodeWidthStr::width(label.as_str()).min(width);
    let pad_left = u16::try_from((width.saturating_sub(label_w)) / 2).unwrap_or(0);
    let slot_style = if day.is_selected {
        style::todo_week_day_selected()
    } else if day.is_today {
        style::todo_week_day_today()
    } else if day.planned_count > 0 && day.completed_count == day.planned_count {
        style::todo_bar_done()
    } else if day.planned_count > 0 {
        style::text()
    } else {
        style::muted()
    };
    buf.set_style(
        slot,
        if day.is_selected {
            slot_style
        } else {
            Style::reset()
        },
    );
    let x = slot.x.saturating_add(pad_left);
    buf.set_stringn(x, slot.y, &label, width, slot_style);
}

/// 绘制顺延横幅（位于列表顶部第一行）。
pub(super) fn render_rollover_banner(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let Some(banner) = rollover_banner_rect(panel, state) else {
        return;
    };
    buf.set_style(banner, Style::reset());
    let count = state.todo.past_incomplete_count();
    let Some((action_rect, dismiss_rect)) = rollover_button_rects(panel, state) else {
        return;
    };
    let text_limit = usize::from(action_rect.x.saturating_sub(banner.x).saturating_sub(1));
    if text_limit > 0 {
        let full_prompt = format!("! {count} past unfinished");
        let mid_prompt = format!("! {count} past");
        let short_prompt = format!("!{count}");
        let chosen = if UnicodeWidthStr::width(full_prompt.as_str()) <= text_limit {
            Some(full_prompt)
        } else if UnicodeWidthStr::width(mid_prompt.as_str()) <= text_limit {
            Some(mid_prompt)
        } else if UnicodeWidthStr::width(short_prompt.as_str()) <= text_limit {
            Some(short_prompt)
        } else {
            None
        };
        if let Some(prompt_str) = chosen {
            buf.set_stringn(
                banner.x,
                banner.y,
                &prompt_str,
                text_limit,
                style::todo_rollover_banner(),
            );
        }
    }
    let action_label = if action_rect.width
        >= u16::try_from(UnicodeWidthStr::width(text::TODO_ROLLOVER_ACTION_LABEL)).unwrap_or(15)
    {
        text::TODO_ROLLOVER_ACTION_LABEL
    } else {
        text::TODO_ROLLOVER_SHORT_ACTION_LABEL
    };
    write_inline(
        buf,
        action_rect,
        action_rect.x,
        action_label,
        style::todo_rollover_button(),
    );
    write_inline(
        buf,
        dismiss_rect,
        dismiss_rect.x,
        text::TODO_ROLLOVER_DISMISS_LABEL,
        style::muted(),
    );
}
