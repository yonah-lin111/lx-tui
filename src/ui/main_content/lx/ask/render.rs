//! `ask` 面板绘制：分隔线、tab、题干、统一选项/输入/预览/回顾列表、滚动条与底栏。
//!
//! 从 `ask.rs` 拆出以控制单文件体量；几何与行模型仍由父模块 [`super::AskLayout`] 单一口径给出，
//! 角色画预览行直接消费布局阶段缓存的 `preview_lines`，不在绘制阶段重复解析。

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AskState, Lx};
use crate::ui::style;
use crate::ui::text::agent as a;
use crate::ui::text::truncate_to_width;

use super::super::grid::Grid;
use super::{
    AskChrome, AskLayout, ROW_PREFIX, RowKind, desc_width, other_text, other_window, review_lines,
    tab_label, wrap,
};

/// 绘制面板；返回聚焦且编辑态时的光标绝对坐标（行, 列）。
pub(in super::super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    _pane_height: u16,
    lx: &Lx,
    focused: bool,
) -> Option<(u16, u16)> {
    let ask = lx.ask.as_ref()?;
    let chrome = AskChrome::of(lx);
    let lay = AskLayout::compute(rect, ask, chrome);
    draw_rule(grid, rect);
    draw_header(grid, &lay, chrome);
    draw_tabs(grid, &lay, ask);
    draw_question(grid, &lay, ask);
    draw_rows(grid, &lay, ask);
    draw_scrollbar(grid, &lay);
    let cursor = cursor_cell(&lay, ask, focused);
    draw_footer(grid, &lay, lx);
    cursor
}

/// 顶部一条分隔线（与后台任务面板同款：淡青 + dim，画在内容区内）。
fn draw_rule(grid: &mut Grid, rect: Rect) {
    if rect.width == 0 {
        return;
    }
    grid.put_clipped(
        rect.x,
        rect.y,
        &"─".repeat(usize::from(rect.width)),
        style::border_title(),
        rect.width,
    );
}

/// 来源头：左侧 `provider · title`（外部实例提问）、右侧排队计数 `1/N`。
///
/// 不参与命中：整行只做视觉指代，避免把点击从下方 tab / 题干上偷走。
fn draw_header(grid: &mut Grid, lay: &AskLayout, chrome: AskChrome<'_>) {
    let area = lay.header;
    if area.width == 0 || area.height == 0 {
        return;
    }
    // 排队计数优先占位：先扣掉 `1/N` + 1 列间距再截断来源头，`1/N` 永不被挤掉。
    let counter = (chrome.total > 1).then(|| format!("1/{}", chrome.total));
    let counter_width = counter.as_ref().map_or(0, |counter| counter.width());
    let reserve = if counter_width > 0 {
        counter_width + 1
    } else {
        0
    };
    let source_budget = usize::from(area.width).saturating_sub(reserve);
    let mut x = area.x;
    if let Some(source) = chrome.source
        && source_budget > 0
    {
        let clipped = truncate_to_width(source, source_budget);
        let drawn = u16::try_from(clipped.width()).unwrap_or(u16::MAX);
        grid.put_clipped(x, area.y, &clipped, style::strong(), area.width);
        x = x.saturating_add(drawn).min(area.right());
    }
    if let Some(counter) = counter {
        let width = u16::try_from(counter.width()).unwrap_or(u16::MAX);
        // 窄到连计数都放不下时宁可省略，也不覆盖来源头。
        if width <= area.width {
            let count_x = area.right().saturating_sub(width);
            if count_x >= x {
                grid.put_clipped(count_x, area.y, &counter, style::muted(), width);
            }
        }
    }
}

/// 题目 tab（最后一格是 `Submit` 汇总）：当前页反显。
fn draw_tabs(grid: &mut Grid, lay: &AskLayout, ask: &AskState) {
    let total = ask.questions.len();
    for (index, rect) in &lay.tabs {
        let active = if *index >= total {
            ask.is_confirm()
        } else {
            !ask.is_confirm() && *index == ask.current
        };
        let label = tab_label(ask, *index);
        grid.put_clipped(
            rect.x,
            rect.y,
            &label,
            if active {
                style::selected_item()
            } else {
                style::muted()
            },
            rect.width,
        );
    }
}

/// 题干（最多 3 行软折行）；`Submit` 汇总 tab 不显示题干。
fn draw_question(grid: &mut Grid, lay: &AskLayout, ask: &AskState) {
    if lay.question.width == 0 || lay.question.height == 0 || ask.is_confirm() {
        return;
    }
    let Some(question) = ask.question() else {
        return;
    };
    let lines = wrap(&question.question, usize::from(lay.question.width));
    for (index, line) in lines
        .iter()
        .take(usize::from(lay.question.height))
        .enumerate()
    {
        grid.put_clipped(
            lay.question.x,
            lay.question.y.saturating_add(index as u16),
            line,
            style::text(),
            lay.question.width,
        );
    }
}

/// 列表：选项（标签 + 完整折行描述）/ 原地 Other / 预览 / 回顾。
///
/// 行宽已在 `place_rows` 里统一收窄过：内容溢出时右侧让出一列给滚动条，
/// `▐` 绝不压住文本的最后一格。
fn draw_rows(grid: &mut Grid, lay: &AskLayout, ask: &AskState) {
    for row in &lay.rows {
        match row.kind {
            RowKind::OptionLabel(index) => draw_option_label(grid, row.rect, ask, index),
            RowKind::OptionDesc { index, line } => {
                draw_option_desc(grid, row.rect, ask, index, line);
            }
            RowKind::Other { line } => draw_other(grid, row.rect, ask, line),
            RowKind::PreviewGap => {}
            RowKind::PreviewLine(index) => draw_preview_line(grid, row.rect, lay, index),
            RowKind::PreviewPlaceholder => {
                grid.put_clipped(
                    row.rect.x,
                    row.rect.y,
                    a::ASK_NO_PREVIEW,
                    style::muted(),
                    row.rect.width,
                );
            }
            RowKind::Review { index, line } => draw_review(grid, row.rect, ask, index, line),
        }
    }
}

/// 选项标记：单选圆点 / 多选方框。
fn option_marker(multi: bool, selected: bool) -> &'static str {
    match (multi, selected) {
        (true, true) => a::ASK_MULTI_ON,
        (true, false) => a::ASK_MULTI_OFF,
        (false, true) => a::ASK_SINGLE_ON,
        (false, false) => a::ASK_SINGLE_OFF,
    }
}

fn draw_option_label(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize) {
    let Some(option) = ask
        .question()
        .and_then(|question| question.options.get(index))
    else {
        return;
    };
    let selected = ask
        .selected
        .get(ask.current)
        .is_some_and(|picked| picked.contains(&index));
    let pointed = ask.highlight.get(ask.current).copied() == Some(index);
    if pointed {
        grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
    }
    let multi = ask.question().is_some_and(|question| question.multi_select);
    grid.put_clipped(
        rect.x.saturating_add(2),
        rect.y,
        option_marker(multi, selected),
        if selected || pointed {
            style::accent()
        } else {
            style::muted()
        },
        rect.width,
    );
    grid.put_clipped(
        rect.x.saturating_add(ROW_PREFIX),
        rect.y,
        &option.label,
        if pointed {
            style::strong()
        } else {
            style::text()
        },
        rect.width.saturating_sub(ROW_PREFIX),
    );
}

/// 选项描述：缩进 6 列后按全宽折行，逐行绘制（长描述绝不截断）。
fn draw_option_desc(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
    let Some(description) = ask
        .question()
        .and_then(|question| question.options.get(index))
        .map(|option| option.description.trim())
    else {
        return;
    };
    let wrapped = wrap(description, desc_width(rect.width));
    let Some(text) = wrapped.get(line) else {
        return;
    };
    grid.put_clipped(
        rect.x.saturating_add(ROW_PREFIX),
        rect.y,
        text,
        style::muted(),
        rect.width.saturating_sub(ROW_PREFIX),
    );
}

/// 「其他」行：非编辑态一行占位/已写文本；编辑态原地展开 1~3 行软折行输入框。
///
/// 0 选项的纯自由文本题没有勾选项，只画编辑框：不画标记圆圈，占位文案改成
/// `Type your answer…`（用户已自动进入编辑态，无需先命中 `Other...`）。
fn draw_other(grid: &mut Grid, rect: Rect, ask: &AskState, line: usize) {
    let free_text = ask
        .question()
        .is_some_and(|question| question.options.is_empty());
    let multi = ask.question().is_some_and(|question| question.multi_select);
    let text = other_text(ask);
    let custom_on = ask.custom_on.get(ask.current).copied().unwrap_or(false) && text.is_some();
    let pointed = ask.highlight.get(ask.current).copied() == Some(ask.other_row());
    if line == 0 {
        if pointed {
            grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
        }
        if !free_text {
            grid.put_clipped(
                rect.x.saturating_add(2),
                rect.y,
                option_marker(multi, custom_on),
                if custom_on {
                    style::accent()
                } else {
                    style::muted()
                },
                rect.width,
            );
        }
    }
    let placeholder = if free_text {
        a::ASK_ANSWER_PLACEHOLDER
    } else {
        a::ASK_OTHER_LABEL
    };
    let content_x = rect.x.saturating_add(ROW_PREFIX);
    let content_w = rect.width.saturating_sub(ROW_PREFIX);
    if content_w == 0 {
        return;
    }
    if ask.editing {
        let Some(editor) = ask.editor() else {
            return;
        };
        let text = editor.text();
        if text.is_empty() {
            if line == 0 {
                grid.put_clipped(content_x, rect.y, placeholder, style::muted(), content_w);
            }
            return;
        }
        let rows = editor.visual_rows();
        let (start, _) = other_window(ask);
        let Some(row) = rows.get(start.saturating_add(line)) else {
            return;
        };
        let Some(segment) = text.get(row.start..row.end) else {
            return;
        };
        draw_segment(
            grid,
            content_x,
            rect.y,
            segment,
            row.start,
            editor.text_selection_range(),
            content_w,
        );
        return;
    }
    match text {
        Some(text) => {
            let wrapped = wrap(&text, desc_width(rect.width));
            if let Some(segment) = wrapped.get(line) {
                grid.put_clipped(content_x, rect.y, segment, style::muted(), content_w);
            }
        }
        None if line == 0 => {
            grid.put_clipped(content_x, rect.y, placeholder, style::muted(), content_w);
        }
        None => {}
    }
}

/// 行内编辑光标：`(行, 列)` 绝对坐标；未聚焦、未编辑或光标所在行已滚出视口返回 None。
pub(super) fn cursor_cell(lay: &AskLayout, ask: &AskState, focused: bool) -> Option<(u16, u16)> {
    if !focused || !ask.editing {
        return None;
    }
    let editor = ask.editor()?;
    let (start, _) = other_window(ask);
    let (cursor_row, cursor_col) = editor.cursor_visual();
    let line = cursor_row.checked_sub(start)?;
    let target = lay
        .rows
        .iter()
        .find(|row| matches!(row.kind, RowKind::Other { line: l } if l == line))?;
    let content_x = target.rect.x.saturating_add(ROW_PREFIX);
    if target.rect.right() <= content_x {
        return None;
    }
    let y = target.rect.y;
    let x = content_x
        .saturating_add(u16::try_from(cursor_col).unwrap_or(u16::MAX))
        .min(target.rect.right().saturating_sub(1));
    Some((y, x))
}

/// 按选区反显绘制一段文本（宽字符占两列，绝不写半个字符）。
fn draw_segment(
    grid: &mut Grid,
    x: u16,
    y: u16,
    segment: &str,
    absolute_start: usize,
    selection: Option<(usize, usize)>,
    width: u16,
) {
    let Some((sel_start, sel_end)) = selection else {
        grid.put_clipped(x, y, segment, style::text(), width);
        return;
    };
    let limit = x.saturating_add(width);
    let mut cx = x;
    for (offset, ch) in segment.char_indices() {
        let Some(cell) = UnicodeWidthChar::width(ch).filter(|width| *width > 0) else {
            continue;
        };
        let cell = u16::try_from(cell).unwrap_or(u16::MAX);
        if cx.saturating_add(cell) > limit {
            break;
        }
        let absolute = absolute_start.saturating_add(offset);
        let mut cell_style = style::text();
        if absolute >= sel_start && absolute < sel_end {
            cell_style = cell_style.add_modifier(Modifier::REVERSED);
        }
        grid.set(cx, y, ch, cell_style);
        for dx in 1..cell {
            grid.set(cx.saturating_add(dx), y, ' ', cell_style);
        }
        cx = cx.saturating_add(cell);
    }
}

/// 列表滚动条：内容超出可视区时贴列表最右一列画 thumb（只画 thumb，不画轨道）。
fn draw_scrollbar(grid: &mut Grid, lay: &AskLayout) {
    let visible = usize::from(lay.options.height);
    if visible == 0 || lay.content_rows <= visible || lay.options.width < 2 {
        return;
    }
    let track = Rect::new(
        lay.options.right().saturating_sub(1),
        lay.options.y,
        1,
        lay.options.height,
    );
    if let Some(bar) =
        crate::ui::widgets::scrollbar::layout(track, lay.content_rows, visible, lay.scroll)
    {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.set(track.x, y, '▐', style::text());
        }
    }
}

/// 角色画预览：O(1) 读取 [`AskLayout::compute`] 缓存的预览行，避免逐行重算图表流水线。
///
/// 预览行是统一列表的一部分，滚动条由列表统一绘制：这里不再有独立视口。
fn draw_preview_line(grid: &mut Grid, rect: Rect, lay: &AskLayout, index: usize) {
    let Some(line) = lay.preview_lines.get(index) else {
        return;
    };
    let mut x = rect.x.saturating_add(line.indent);
    let right = rect.right();
    for (text, span_style) in &line.spans {
        let remaining = right.saturating_sub(x);
        if remaining == 0 {
            break;
        }
        grid.put_clipped(x, rect.y, text, *span_style, remaining);
        let width = u16::try_from(text.width()).unwrap_or(u16::MAX);
        x = x.saturating_add(width).min(right);
    }
}

/// `Submit` 汇总里的一行问答回顾：`header: answers`，未作答时压暗显示 `(no answer)`。
fn draw_review(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
    let wrapped = review_lines(ask, index, usize::from(rect.width));
    let Some(text) = wrapped.get(line) else {
        return;
    };
    let answered = ask.answered(index);
    grid.put_clipped(
        rect.x,
        rect.y,
        text,
        if answered {
            style::text()
        } else {
            style::muted()
        },
        rect.width,
    );
}

/// 底栏：左侧键位提示，右侧 Esc 状态。
fn draw_footer(grid: &mut Grid, lay: &AskLayout, lx: &Lx) {
    let area = lay.footer;
    if area.width == 0 || area.height == 0 {
        return;
    }
    let right = if stop_armed(lx) {
        a::ASK_FOOTER_CANCEL_ARMED.to_string()
    } else {
        a::ASK_FOOTER_CANCEL.to_string()
    };
    let keys = match lx.ask.as_ref() {
        Some(ask) if ask.is_single_free_text() => a::ASK_FOOTER_KEYS_FREE_TEXT,
        Some(ask) if ask.is_single_select_only() => a::ASK_FOOTER_KEYS_SINGLE,
        Some(ask) if ask.is_confirm() => a::ASK_FOOTER_KEYS_CONFIRM,
        Some(ask) if ask.question().is_some_and(|q| q.multi_select) => a::ASK_FOOTER_KEYS_MULTI,
        _ => a::ASK_FOOTER_KEYS,
    };
    let right_w = u16::try_from(right.width()).unwrap_or(u16::MAX);
    if right_w.saturating_add(2) <= area.width {
        grid.put_clipped(
            area.x,
            area.y,
            keys,
            style::muted(),
            area.width.saturating_sub(right_w).saturating_sub(1),
        );
        grid.put_clipped(
            area.right().saturating_sub(right_w),
            area.y,
            &right,
            style::muted(),
            right_w,
        );
    } else {
        grid.put_clipped(area.x, area.y, keys, style::muted(), area.width);
    }
}

/// Esc 双击停止的待命窗口（与 `chat::escape_stop` 同一份判断）。
fn stop_armed(lx: &Lx) -> bool {
    lx.chat.stop_armed_at.is_some_and(|at| {
        std::time::Instant::now().saturating_duration_since(at)
            <= crate::app::update::STOP_ARM_WINDOW
    })
}
