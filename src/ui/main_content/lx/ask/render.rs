//! `ask` 面板绘制（清爽选项列表 + 自适应独立 Markdown 预览区）。
//!
//! 只读 [`AskLayout`]、[`AskState`] 与 [`Lx`]，把内容画到 lx 页 [`Grid`]，
//! 不修改任何状态、不重算几何。

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{AskEditor, AskState, ConfirmFocus, Lx};
use crate::ui::style;
use crate::ui::text::agent as a;

use super::super::grid::Grid;
use super::{
    AskChrome, AskLayout, NOTE_CONTENT_INDENT, NOTE_PREFIX_COLS, PreviewMode, QUESTION_INDENT,
    REVIEW_INDENT, REVIEW_TITLE_INDENT, ROW_PREFIX_OPTION, ROW_PREFIX_OTHER, RowKind,
    active_editor_content_offset, active_editor_row_matches, editor_row_line, option_text_width,
    other_text, other_text_width, other_window, review_answer_lines, tab_label, truncate_to_width,
    wrap,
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
    draw_top_rule(grid, &lay, ask, chrome);
    draw_tabs(grid, &lay, ask);
    draw_question(grid, &lay, ask);
    draw_rows(grid, &lay, ask);
    draw_scrollbar(grid, &lay);
    draw_preview(grid, &lay);
    draw_bottom_rule(grid, &lay);
    let cursor = cursor_cell(&lay, ask, focused);
    draw_footer(grid, &lay, lx);
    cursor
}

/// 顶线：通栏 `─` 中内嵌 `Ask · Q{cur}/{total}`（或 `Ask · Review`）、外部来源与排队计数 `1/N`。
fn draw_top_rule(grid: &mut Grid, lay: &AskLayout, ask: &AskState, chrome: AskChrome<'_>) {
    let area = lay.top_rule;
    if area.width == 0 || area.height == 0 {
        return;
    }
    grid.put_clipped(
        area.x,
        area.y,
        &"─".repeat(usize::from(area.width)),
        style::border_title(),
        area.width,
    );
    if area.width < 6 {
        return;
    }

    let mut right_limit = area.right();
    if chrome.total > 1 {
        let counter = if chrome.async_mode {
            super::async_switcher_label(chrome.index, chrome.total)
        } else {
            format!(" {}/{} ", chrome.index.max(1), chrome.total)
        };
        let cw = u16::try_from(counter.width()).unwrap_or(u16::MAX);
        if cw.saturating_add(4) < area.width {
            let cx = area.right().saturating_sub(cw).saturating_sub(1);
            if chrome.async_mode {
                let left = " ‹ ";
                let mid = format!("{}/{}", chrome.index.max(1), chrome.total);
                let right = " › ";
                let left_w = u16::try_from(left.width()).unwrap_or(u16::MAX);
                let mid_w = u16::try_from(mid.width()).unwrap_or(u16::MAX);
                grid.put_clipped(cx, area.y, left, style::accent(), left_w);
                grid.put_clipped(
                    cx.saturating_add(left_w),
                    area.y,
                    &mid,
                    style::strong(),
                    mid_w,
                );
                grid.put_clipped(
                    cx.saturating_add(left_w).saturating_add(mid_w),
                    area.y,
                    right,
                    style::accent(),
                    cw.saturating_sub(left_w).saturating_sub(mid_w),
                );
            } else {
                grid.put_clipped(cx, area.y, &counter, style::muted(), cw);
            }
            right_limit = cx;
        }
    }

    let base_title = if ask.async_mode {
        format!("{} · {}", a::ASK_TITLE, a::ASK_ASYNC_TITLE_TAG)
    } else {
        a::ASK_TITLE.to_string()
    };
    let title = if ask.is_confirm() {
        format!(" {base_title} · {} ", a::ASK_TITLE_REVIEW)
    } else if ask.tab_len() > 1 {
        format!(
            " {base_title} · Q{}/{} ",
            ask.current + 1,
            ask.questions.len()
        )
    } else {
        format!(" {base_title} ")
    };
    let mut x = area.x.saturating_add(1);
    let avail = right_limit.saturating_sub(x);
    if avail == 0 {
        return;
    }
    let title_w = u16::try_from(title.width()).unwrap_or(u16::MAX).min(avail);
    grid.put_clipped(x, area.y, &title, style::border_title(), title_w);
    x = x.saturating_add(title_w);

    if let Some(source) = chrome.source.map(str::trim).filter(|s| !s.is_empty()) {
        let sep_x = x.saturating_sub(1);
        let rem = right_limit.saturating_sub(sep_x);
        if rem > 4 {
            grid.put_clipped(sep_x, area.y, "· ", style::border_title(), 2);
            let src_x = sep_x.saturating_add(2);
            let src_budget = right_limit.saturating_sub(src_x).saturating_sub(1);
            if src_budget > 0 {
                let clipped = truncate_to_width(source, usize::from(src_budget));
                let text = format!("{clipped} ");
                grid.put_clipped(
                    src_x,
                    area.y,
                    &text,
                    style::strong(),
                    right_limit.saturating_sub(src_x),
                );
            }
        }
    }
}

/// 题目 tab（带 `✓`/`○` 已答状态与滑窗 `‹`/`›` 指示符）：当前页反显。
fn draw_tabs(grid: &mut Grid, lay: &AskLayout, ask: &AskState) {
    if lay.tabs_row.width == 0 || lay.tabs_row.height == 0 {
        return;
    }
    if lay.tabs_overflow_left {
        grid.put_clipped(lay.tabs_row.x, lay.tabs_row.y, "‹ ", style::muted(), 2);
    }
    if lay.tabs_overflow_right && lay.tabs_row.width >= 2 {
        grid.put_clipped(
            lay.tabs_row.right().saturating_sub(2),
            lay.tabs_row.y,
            " ›",
            style::muted(),
            2,
        );
    }
    let total = ask.questions.len();
    for (index, rect) in &lay.tabs {
        let active = if *index >= total {
            ask.is_confirm()
        } else {
            !ask.is_confirm() && *index == ask.current
        };
        let label = tab_label(ask, *index);
        if active {
            grid.put_clipped(rect.x, rect.y, &label, style::selected_item(), rect.width);
            continue;
        }
        if *index < total && ask.is_question_answered(*index) {
            let prefix = format!(" {}", a::ASK_TAB_DONE);
            let pw = u16::try_from(prefix.width())
                .unwrap_or(u16::MAX)
                .min(rect.width);
            grid.put_clipped(rect.x, rect.y, &prefix, style::accent(), pw);
            let rest = label.strip_prefix(&prefix).unwrap_or("");
            if !rest.is_empty() && rect.width > pw {
                grid.put_clipped(
                    rect.x.saturating_add(pw),
                    rect.y,
                    rest,
                    style::text(),
                    rect.width.saturating_sub(pw),
                );
            }
        } else {
            grid.put_clipped(rect.x, rect.y, &label, style::muted(), rect.width);
        }
    }
}

/// 题干（加粗白、左缩进 2 列、最多 4 行软折行）；`Submit` 汇总 tab 不显示题干。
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
            style::strong(),
            lay.question.width,
        );
    }
}

/// 列表：清爽选项列表（加粗标题 + 缩进压暗完整说明）/ 轻虚线分隔 / 原地 Other / 结构化 Submit 回顾。
fn draw_rows(grid: &mut Grid, lay: &AskLayout, ask: &AskState) {
    for row in &lay.rows {
        match row.kind {
            RowKind::OptionLabel { index, line } => {
                draw_option_label(grid, row.rect, ask, index, line);
            }
            RowKind::OptionGap | RowKind::ReviewGap => {}
            RowKind::OptionDesc { index, line } => {
                draw_option_desc(grid, row.rect, ask, index, line);
            }
            RowKind::Other { line } => draw_other(grid, row.rect, ask, line),
            RowKind::ReviewHeader { index } => draw_review_header(grid, row.rect, ask, index),
            RowKind::ReviewQuestion { index } => draw_review_question(grid, row.rect, ask, index),
            RowKind::ReviewAnswer { index, line } => {
                draw_review_answer(grid, row.rect, ask, index, line);
            }
            RowKind::ReviewNote { index, line } => {
                draw_review_note(grid, row.rect, ask, index, line);
            }
            RowKind::OverallNoteHeader => draw_overall_note_header(grid, row.rect, ask),
            RowKind::OverallNote { line } => draw_overall_note(grid, row.rect, ask, line),
            RowKind::SubmitButton => draw_submit_button(grid, row.rect, ask),
        }
    }
}

/// 单/多选标记字符串。
fn option_marker(multi: bool, selected: bool) -> &'static str {
    match (multi, selected) {
        (false, true) => a::ASK_SINGLE_ON,
        (false, false) => a::ASK_SINGLE_OFF,
        (true, true) => a::ASK_MULTI_ON,
        (true, false) => a::ASK_MULTI_OFF,
    }
}

/// 选项标题折行：首行绘制 `❯ (•) <label>`，续行对齐 `ROW_PREFIX_OPTION`（无 `item:` 机械前缀）。
fn draw_option_label(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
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
    let body_x = rect.x.saturating_add(ROW_PREFIX_OPTION);
    let body_w = rect.width.saturating_sub(ROW_PREFIX_OPTION);
    let wrapped = wrap(option.label.trim(), option_text_width(rect.width));
    let text = wrapped.get(line).map(String::as_str).unwrap_or("");
    let value_style = if pointed {
        style::strong()
    } else {
        style::text()
    };

    if line == 0 {
        if pointed {
            grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
        }
        let meta_style = if selected || pointed {
            style::accent()
        } else {
            style::muted()
        };
        let multi = ask.question().is_some_and(|question| question.multi_select);
        grid.put_clipped(
            rect.x.saturating_add(2),
            rect.y,
            option_marker(multi, selected),
            meta_style,
            rect.width.saturating_sub(2),
        );
    }
    if body_w > 0 && !text.is_empty() {
        grid.put_clipped(body_x, rect.y, text, value_style, body_w);
    }
}

/// 选项描述：缩进对齐 `ROW_PREFIX_OPTION`、压暗完整折行展示（无 `description:` 机械前缀）。
fn draw_option_desc(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
    let Some(description) = ask
        .question()
        .and_then(|question| question.options.get(index))
        .map(|option| option.description.trim())
    else {
        return;
    };
    let body_x = rect.x.saturating_add(ROW_PREFIX_OPTION);
    let body_w = rect.width.saturating_sub(ROW_PREFIX_OPTION);
    if body_w == 0 {
        return;
    }
    let wrapped = wrap(description, option_text_width(rect.width));
    let Some(text) = wrapped.get(line) else {
        return;
    };
    grid.put_clipped(body_x, rect.y, text, style::muted(), body_w);
}

/// 独立预览区：在选项列表下方绘制横分割标题线 `─ Preview ───` + Markdown 正文 + 右滚动条。
fn draw_preview(grid: &mut Grid, lay: &AskLayout) {
    if lay.preview_mode == PreviewMode::None || lay.preview.width == 0 || lay.preview.height == 0 {
        return;
    }
    draw_preview_header(grid, lay);
    draw_preview_body(grid, lay);
    draw_preview_scrollbar(grid, lay);
}

/// 预览区顶部标题行：`─ Preview ─────────`。
fn draw_preview_header(grid: &mut Grid, lay: &AskLayout) {
    let header = lay.preview_header;
    if header.width == 0 || header.height == 0 {
        return;
    }
    let mut x = header.x;
    let right = header.right();
    if right.saturating_sub(x) >= 2 {
        grid.put_clipped(x, header.y, "─ ", style::muted_on_border(), 2);
        x = x.saturating_add(2);
    }
    let avail = right.saturating_sub(x);
    if avail == 0 {
        return;
    }
    let title_w = u16::try_from(a::ASK_PREVIEW_TITLE.width())
        .unwrap_or(u16::MAX)
        .min(avail);
    grid.put_clipped(
        x,
        header.y,
        a::ASK_PREVIEW_TITLE,
        style::border_label_prefix(),
        title_w,
    );
    x = x.saturating_add(title_w);
    if right.saturating_sub(x) >= 2 {
        x = x.saturating_add(1);
        let rule_w = right.saturating_sub(x);
        grid.put_clipped(
            x,
            header.y,
            &"─".repeat(usize::from(rule_w)),
            style::muted_on_border(),
            rule_w,
        );
    }
}

/// 绘制预览区 Markdown 可见行（支持代码块/表格/列表/框图与水平裁剪）。
fn draw_preview_body(grid: &mut Grid, lay: &AskLayout) {
    let body = lay.preview_body;
    if body.width == 0 || body.height == 0 || lay.preview_lines.is_empty() {
        return;
    }
    let visible = usize::from(body.height);
    let content_right = body
        .x
        .saturating_add(lay.preview_text_width)
        .min(body.right());
    for (row_offset, line) in lay
        .preview_lines
        .iter()
        .skip(lay.preview_scroll)
        .take(visible)
        .enumerate()
    {
        let y = body
            .y
            .saturating_add(u16::try_from(row_offset).unwrap_or(u16::MAX));
        let mut x = body.x.saturating_add(line.indent);
        for (text, span_style) in &line.spans {
            if x >= content_right {
                break;
            }
            let remaining = content_right.saturating_sub(x);
            grid.put_clipped(x, y, text, *span_style, remaining);
            let width = u16::try_from(text.width()).unwrap_or(u16::MAX);
            x = x.saturating_add(width).min(content_right);
        }
    }
}

/// 预览区独立滚动条：内容超出预览可视高度时在最右一列画 thumb `▐`。
fn draw_preview_scrollbar(grid: &mut Grid, lay: &AskLayout) {
    let body = lay.preview_body;
    let visible = usize::from(body.height);
    let total = lay.preview_lines.len();
    if visible == 0 || total <= visible || body.width < 2 {
        return;
    }
    let track = Rect::new(body.right().saturating_sub(1), body.y, 1, body.height);
    if let Some(bar) =
        crate::ui::widgets::scrollbar::layout(track, total, visible, lay.preview_scroll)
    {
        for y in bar.thumb.y..bar.thumb.bottom() {
            grid.set(track.x, y, '▐', style::text());
        }
    }
}

/// 「其他」行：非编辑态一行占位/已写文本；编辑态原地展开 1~3 行软折行输入框。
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
        if free_text {
            grid.put_clipped(
                rect.x.saturating_add(2),
                rect.y,
                "> ",
                style::accent(),
                rect.width.saturating_sub(2),
            );
        } else {
            grid.put_clipped(
                rect.x.saturating_add(2),
                rect.y,
                option_marker(multi, custom_on),
                if custom_on || pointed {
                    style::accent()
                } else {
                    style::muted()
                },
                rect.width.saturating_sub(2),
            );
        }
    }
    let placeholder = if free_text {
        a::ASK_ANSWER_PLACEHOLDER
    } else {
        a::ASK_OTHER_LABEL
    };
    let content_x = rect.x.saturating_add(ROW_PREFIX_OTHER);
    let content_w = rect.width.saturating_sub(ROW_PREFIX_OTHER);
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
            let wrapped = wrap(&text, other_text_width(rect.width));
            if let Some(segment) = wrapped.get(line) {
                grid.put_clipped(
                    content_x,
                    rect.y,
                    segment,
                    if custom_on {
                        style::text()
                    } else {
                        style::muted()
                    },
                    content_w,
                );
            }
        }
        None if line == 0 => {
            grid.put_clipped(
                content_x,
                rect.y,
                placeholder,
                if pointed {
                    style::text()
                } else {
                    style::muted()
                },
                content_w,
            );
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
    let target = lay.rows.iter().find(|row| {
        active_editor_row_matches(ask, row.kind) && editor_row_line(row.kind) == Some(line)
    })?;
    let content_x = target
        .rect
        .x
        .saturating_add(active_editor_content_offset(ask));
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

/// `Submit` 汇总：题目头 `  ✓ <header>` / `  ○ <header>`。
fn draw_review_header(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize) {
    let Some(question) = ask.questions.get(index) else {
        return;
    };
    let answered = ask.is_question_answered(index);
    let icon = if answered {
        a::ASK_TAB_DONE
    } else {
        a::ASK_TAB_TODO
    };
    let x = rect.x.saturating_add(QUESTION_INDENT);
    let avail = rect.width.saturating_sub(QUESTION_INDENT);
    if avail == 0 {
        return;
    }
    grid.put_clipped(
        x,
        rect.y,
        icon,
        if answered {
            style::accent()
        } else {
            style::muted()
        },
        avail,
    );
    let title = format!(" {}", question.header.trim());
    let title_x = x.saturating_add(1);
    if rect.right() > title_x {
        grid.put_clipped(
            title_x,
            rect.y,
            &title,
            if answered {
                style::strong()
            } else {
                style::muted()
            },
            rect.right().saturating_sub(title_x),
        );
    }
}

/// `Submit` 汇总：题干单行摘要（缩进 `REVIEW_INDENT` 列、压暗截断）。
fn draw_review_question(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize) {
    let Some(question) = ask.questions.get(index) else {
        return;
    };
    let x = rect.x.saturating_add(REVIEW_INDENT);
    let w = rect.width.saturating_sub(REVIEW_INDENT);
    if w == 0 {
        return;
    }
    let first_line = question.question.lines().next().unwrap_or("").trim();
    let summary = truncate_to_width(first_line, usize::from(w));
    grid.put_clipped(x, rect.y, &summary, style::muted(), w);
}

/// `Submit` 汇总：答案行（缩进 `REVIEW_INDENT` 列，已答用 `style::text()`，未答用 `style::muted()`）。
fn draw_review_answer(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
    let x = rect.x.saturating_add(REVIEW_INDENT);
    let w = rect.width.saturating_sub(REVIEW_INDENT);
    if w == 0 {
        return;
    }
    let wrapped = review_answer_lines(ask, index, usize::from(w));
    let Some(text) = wrapped.get(line) else {
        return;
    };
    let answered = ask.is_question_answered(index);
    grid.put_clipped(
        x,
        rect.y,
        text,
        if answered {
            style::text()
        } else {
            style::muted()
        },
        w,
    );
}

/// `Submit` 汇总：单题备注输入框（`Note: ...`，空态占位 `Add note…`）。
fn draw_review_note(grid: &mut Grid, rect: Rect, ask: &AskState, index: usize, line: usize) {
    let prefix_x = rect.x.saturating_add(REVIEW_INDENT);
    let content_x = rect.x.saturating_add(NOTE_CONTENT_INDENT);
    let content_w = rect.right().saturating_sub(content_x);
    let pointed = ask.confirm_focus == ConfirmFocus::QuestionNote(index);
    let editing_this = ask.editing && pointed;
    if line == 0 {
        if pointed {
            grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
        }
        grid.put_clipped(
            prefix_x,
            rect.y,
            a::ASK_NOTE_PREFIX,
            if pointed {
                style::text()
            } else {
                style::muted()
            },
            NOTE_PREFIX_COLS,
        );
    }
    let editor = if editing_this {
        ask.editor()
    } else {
        ask.question_notes.get(index)
    };
    draw_note_body(
        grid,
        rect,
        ask,
        editor,
        editing_this,
        line,
        content_x,
        content_w,
        a::ASK_NOTE_PLACEHOLDER,
        pointed,
    );
}

/// `Submit` 汇总：整轮总备注标题行（标题文字与题目头对齐）。
fn draw_overall_note_header(grid: &mut Grid, rect: Rect, ask: &AskState) {
    let pointed = ask.confirm_focus == ConfirmFocus::OverallNote;
    let x = rect.x.saturating_add(REVIEW_TITLE_INDENT);
    grid.put_clipped(
        x,
        rect.y,
        a::ASK_OVERALL_NOTE_HEADER,
        if pointed {
            style::text()
        } else {
            style::muted()
        },
        rect.right().saturating_sub(x),
    );
}

/// `Submit` 汇总：整轮总备注输入框。
fn draw_overall_note(grid: &mut Grid, rect: Rect, ask: &AskState, line: usize) {
    let prefix_x = rect.x.saturating_add(REVIEW_INDENT);
    let content_x = rect.x.saturating_add(NOTE_CONTENT_INDENT);
    let content_w = rect.right().saturating_sub(content_x);
    let pointed = ask.confirm_focus == ConfirmFocus::OverallNote;
    let editing_this = ask.editing && pointed;
    if line == 0 {
        if pointed {
            grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
        }
        grid.put_clipped(
            prefix_x,
            rect.y,
            a::ASK_NOTE_PREFIX,
            if pointed {
                style::text()
            } else {
                style::muted()
            },
            NOTE_PREFIX_COLS,
        );
    }
    draw_note_body(
        grid,
        rect,
        ask,
        Some(ask.overall_note.as_ref()),
        editing_this,
        line,
        content_x,
        content_w,
        a::ASK_OVERALL_NOTE_PLACEHOLDER,
        pointed,
    );
}

/// `Submit` 汇总：底部提交按钮行。
fn draw_submit_button(grid: &mut Grid, rect: Rect, ask: &AskState) {
    let pointed = ask.confirm_focus == ConfirmFocus::SubmitButton;
    if pointed {
        grid.put_clipped(rect.x, rect.y, a::ASK_CURSOR, style::accent(), 2);
    }
    grid.put_clipped(
        rect.x.saturating_add(REVIEW_INDENT),
        rect.y,
        a::ASK_SUBMIT_BUTTON,
        if pointed {
            style::strong()
        } else {
            style::text()
        },
        rect.width.saturating_sub(REVIEW_INDENT),
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_note_body(
    grid: &mut Grid,
    rect: Rect,
    ask: &AskState,
    editor: Option<&AskEditor>,
    editing: bool,
    line: usize,
    content_x: u16,
    content_w: u16,
    placeholder: &str,
    pointed: bool,
) {
    if content_w == 0 {
        return;
    }
    if editing {
        let Some(editor) = editor else {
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
    let Some(text) = editor
        .map(|editor| editor.text())
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
    else {
        if line == 0 {
            grid.put_clipped(
                content_x,
                rect.y,
                placeholder,
                if pointed {
                    style::text()
                } else {
                    style::muted()
                },
                content_w,
            );
        }
        return;
    };
    let wrapped = wrap(&text, usize::from(content_w));
    if let Some(segment) = wrapped.get(line) {
        grid.put_clipped(content_x, rect.y, segment, style::text(), content_w);
    }
}

/// 主体与底栏之间的轻细分隔线（极矮窗格自动省略）。
fn draw_bottom_rule(grid: &mut Grid, lay: &AskLayout) {
    let area = lay.bottom_rule;
    if area.width == 0 || area.height == 0 {
        return;
    }
    grid.put_clipped(
        area.x,
        area.y,
        &"─".repeat(usize::from(area.width)),
        style::muted_on_border(),
        area.width,
    );
}

/// 底栏：左侧键位提示（有预设选项时动态含 `1-N` 提示），右侧 Esc 状态。
fn draw_footer(grid: &mut Grid, lay: &AskLayout, lx: &Lx) {
    let area = lay.footer;
    if area.width == 0 || area.height == 0 {
        return;
    }
    let right = if lx.ask.as_ref().is_some_and(|ask| ask.async_mode) {
        if lx.async_ask_count() > 1 {
            a::ASK_ASYNC_FOOTER_MULTI.to_string()
        } else {
            a::ASK_ASYNC_FOOTER_HIDE.to_string()
        }
    } else if stop_armed(lx) {
        a::ASK_FOOTER_CANCEL_ARMED.to_string()
    } else {
        a::ASK_FOOTER_CANCEL.to_string()
    };
    let keys: String = match lx.ask.as_ref() {
        Some(ask) if ask.is_single_free_text() => a::ASK_FOOTER_KEYS_FREE_TEXT.to_string(),
        Some(ask) if ask.is_confirm() => a::ASK_FOOTER_KEYS_CONFIRM.to_string(),
        Some(ask) => {
            let option_count = ask.question().map_or(0, |q| q.options.len());
            let multi = ask.question().is_some_and(|q| q.multi_select);
            a::ask_footer_keys_for_options(option_count, multi, ask.is_single_select_only())
        }
        None => a::ASK_FOOTER_KEYS.to_string(),
    };
    let right_w = u16::try_from(right.width()).unwrap_or(u16::MAX);
    if right_w.saturating_add(2) <= area.width {
        grid.put_clipped(
            area.x,
            area.y,
            &keys,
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
        grid.put_clipped(area.x, area.y, &keys, style::muted(), area.width);
    }
}

/// Esc 双击停止的待命窗口（与 `chat::escape_stop` 同一份判断）。
fn stop_armed(lx: &Lx) -> bool {
    lx.chat.stop_armed_at.is_some_and(|at| {
        std::time::Instant::now().saturating_duration_since(at)
            <= crate::app::update::STOP_ARM_WINDOW
    })
}
