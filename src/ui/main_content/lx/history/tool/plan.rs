//! `update_todo` 卡片：展示 Todo 清单并折叠顶部连续已完成项。
//!
//! ```text
//! ■ Todo · 3/5 completed
//!   └─ … 3 completed
//!      [~] Verify process cleanup
//!      [ ] Review terminal display
//! ```
//!
//! - 顶部连续已完成项（第一个未完成项之前的 `[x]`，含全部完成场景）达到 3 条及以上时
//!   默认折叠为 `… N completed`；不足 3 条以及底部、中间条目全部直接展示，保持模型原始顺序；
//! - 点击 `… N completed` 展开顶部已完成项，首行原位变为 `collapse`；仅点击 `collapse`
//!   收起，所有 Todo 条目本身不响应点击；顶部连续已完成项不足 3 条或空清单（`Todo cleared`）不登记点击面；
//! - 每条最多折行 2 行，超出在第二行用 `…` 截断；长步骤按中英文词边界软折行并 4 列悬挂缩进；
//! - 三态 ASCII 标记 `[ ]` / `[~]` / `[x]`，不提供用户点击改状态；
//! - 连续调用按快照组合并只显示最新一条，组头显示完成计数。

use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthChar;

use crate::app::state::{PlanSnapshotView, PlanStepView, ToolCallView};
use crate::ui::{style, text};

use super::super::{Grid, truncate_with_ellipsis, visible_row};
use super::tree::{self, Node, Section};
use super::{Segment, header_with_verb, put_segments, single_line, title_rows};

/// 错误/步骤取样的单行字符上限。
const TEXT_SAMPLE_CHARS: usize = 512;
/// 三态标记列宽：`"[x] "` / `"[~] "` / `"[ ] "` 均为 4 列。
const MARKER_COLS: usize = 4;
/// 启用悬挂缩进时正文至少保留的列数（与 `markdown_render::wrap` 对齐）。
const MIN_HANG_BODY_WIDTH: usize = 4;
/// 单条步骤最多展示的行数。
const MAX_ITEM_LINES: usize = 2;
/// 顶部连续已完成项达到该数量时才折叠为 `… N completed`。
const MIN_COLLAPSE_LEADING_COMPLETED: usize = 3;

/// 三态标记对应的（标记样式，正文样式）。
fn step_styles(status: PlanStepView) -> (Style, Style) {
    match status {
        PlanStepView::Pending => (style::todo_status_open(), style::text()),
        PlanStepView::InProgress => (style::todo_status_active(), style::todo_status_active()),
        PlanStepView::Completed => (style::todo_status_done(), style::todo_text_done()),
    }
}

/// 列表开头可折叠的连续已完成条目数：达到 [`MIN_COLLAPSE_LEADING_COMPLETED`] 才返回该数量，否则返回 0。
fn collapsible_leading_completed(view: &PlanSnapshotView) -> usize {
    let count = view
        .steps
        .iter()
        .take_while(|(_, status)| *status == PlanStepView::Completed)
        .count();
    if count >= MIN_COLLAPSE_LEADING_COMPLETED {
        count
    } else {
        0
    }
}

/// 顶部连续已完成项达到折叠阈值时可点击首行摘要展开或收起。
pub(super) fn has_more(view: &PlanSnapshotView, width: u16) -> bool {
    width > 0 && collapsible_leading_completed(view) > 0
}

/// 首行切换控件（`… N completed` / `collapse`）的可点列区间；无顶部已完成项时返回 `None`。
pub(super) fn toggle_cols(
    view: &PlanSnapshotView,
    width: u16,
    expanded: bool,
    step_rows: usize,
) -> Option<Vec<Option<(u16, u16)>>> {
    if !has_more(view, width) {
        return None;
    }
    let layout = tree::layout(&[Section::fixed(nodes(view, width, expanded))], width);
    let first_row = layout.row_cols().into_iter().next().flatten()?;
    let mut cols = vec![None; step_rows];
    if cols.len() > 1 {
        cols[1] = Some(first_row);
    }
    cols.iter().any(Option::is_some).then_some(cols)
}

/// 步骤文本折行（最多 2 行；超出在末行用 `…` 收尾）。
fn step_lines(text: &str, text_width: usize) -> Vec<String> {
    let cleaned = single_line(text, TEXT_SAMPLE_CHARS);
    let width = text_width.max(1);
    let mut lines = wrap_step_text(&cleaned, width);
    if lines.len() > MAX_ITEM_LINES {
        lines.truncate(MAX_ITEM_LINES);
        let last = format!("{}…", lines[MAX_ITEM_LINES - 1]);
        lines[MAX_ITEM_LINES - 1] = truncate_with_ellipsis(&last, width);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// 清空态节点（单行 `Todo cleared`）。
fn cleared_nodes() -> Vec<Node> {
    vec![Node::text(
        text::agent::TODO_CLEARED,
        style::agent_step_detail(),
    )]
}

/// Todo 卡片正文节点：顶部连续已完成项默认折叠为 `… N completed`，点击后展开并在首行显示 `collapse`。
fn nodes(view: &PlanSnapshotView, width: u16, expanded: bool) -> Vec<Node> {
    if view.is_empty() {
        return cleared_nodes();
    }
    let body_width = tree::content_width(width);
    let can_hang = body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH;
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let hang_pad = " ".repeat(MARKER_COLS);
    let leading = collapsible_leading_completed(view);

    let mut lines: Vec<Vec<Segment>> = Vec::new();
    if leading > 0 {
        let raw = if expanded {
            text::agent::FILE_DIFF_COLLAPSE.to_string()
        } else {
            format!("… {leading} completed")
        };
        let label = truncate_with_ellipsis(&raw, body_width);
        lines.push(vec![Segment::new(label, style::agent_step_detail())]);
    }
    let start = if expanded { 0 } else { leading };
    for (step, status) in &view.steps[start..] {
        let marker = text::agent::plan_marker(*status);
        let (marker_style, step_style) = step_styles(*status);
        if body_width <= MARKER_COLS {
            let line = truncate_with_ellipsis(
                &format!("{marker} {}", single_line(step, TEXT_SAMPLE_CHARS)),
                body_width,
            );
            lines.push(vec![Segment::new(line, step_style)]);
            continue;
        }
        let wrapped = step_lines(step, text_width);
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            if idx == 0 {
                lines.push(vec![
                    Segment::new(format!("{marker} "), marker_style),
                    Segment::new(chunk, step_style),
                ]);
            } else {
                let pad = if can_hang { &hang_pad } else { "" };
                lines.push(vec![
                    Segment::new(pad.to_string(), style::text()),
                    Segment::new(chunk, step_style),
                ]);
            }
        }
    }
    vec![Node::block(lines)]
}

/// 已结算非空快照的完成计数（供快照合并组头复用，避免运行态重复拼接状态词）。
pub(super) fn progress_of(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return None;
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => view,
        _ => return None,
    };
    (!view.is_empty()).then(|| text::agent::plan_progress(view.completed(), view.steps.len()))
}

/// 标题状态：运行/流式期显示等待状态；结算后显示 `1/3 completed`（空清单不写）。
pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    progress_of(call)
}

/// 未结算但已失败/中断时的单行错误节点（绝不暴露裸 JSON）。
fn fallback_error_nodes(call: &ToolCallView) -> Option<Vec<Node>> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return None;
    }
    let err = call
        .error
        .as_deref()
        .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())?;
    let item_style = match call.status {
        crate::app::state::ToolStatus::Failed => style::agent_fail(),
        _ => style::agent_step_detail(),
    };
    Some(vec![Node::text(err, item_style)])
}

/// Todo 卡片占用的渲染行数。
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    if let Some(crate::app::state::ToolDetailView::Plan(view)) = call.detail.as_deref() {
        return title_rows()
            + tree::layout(&[Section::fixed(nodes(view, width, expanded))], width)
                .rows
                .len();
    }
    if let Some(err_nodes) = fallback_error_nodes(call) {
        return title_rows() + tree::layout(&[Section::fixed(err_nodes)], width).rows.len();
    }
    title_rows()
}

/// 绘制 Todo 卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    animating: bool,
    expanded: bool,
) {
    let width = rect.width;
    if width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            text::agent::VERB_UPDATE_TODO,
            status_of(call),
        );
        put_segments(grid, rect.x, y, width, &segments);
    }
    *row_index += 1;
    let body_nodes = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => nodes(view, width, expanded),
        _ => match fallback_error_nodes(call) {
            Some(err_nodes) => err_nodes,
            None => return,
        },
    };
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&[Section::fixed(body_nodes)], width).rows,
    );
}

/// 快照合并调用体：跳过标题，直接平铺最新 Todo 窗口（完成计数已在组头展示）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    _animating: bool,
    expanded: bool,
    _last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let (body_nodes, decorate) = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => {
            (nodes(view, rect.width, expanded), true)
        }
        _ => match fallback_error_nodes(call) {
            Some(err_nodes) => (err_nodes, true),
            None => (
                vec![Node::text(
                    truncate_with_ellipsis(
                        text::tool_status_label(call.status),
                        tree::content_width(rect.width),
                    ),
                    style::agent_step_detail(),
                )],
                false,
            ),
        },
    };
    let mut layout = tree::layout(&[Section::fixed(body_nodes)], rect.width);
    if decorate {
        tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    }
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 按词边界软折行（中英文混排）：复用原 TODO 步骤折行算法。
///
/// - 优先在 ASCII 空白或 CJK/全角标点边界折行，跳过续行前导 ASCII 空格；
/// - 避头尾禁则：不在行首禁则标点前折行；
/// - 零宽组合字符与 ZWJ 序列不从中间切断；
/// - 保留完整英文单词；超宽 token 按显示列安全硬切；空输入返回单行空串。
fn wrap_step_text(text: &str, max_width: usize) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let max_width = max_width.max(1);
    let mut lines = Vec::new();
    let mut rem = text;
    while !rem.is_empty() {
        let mut col = 0usize;
        let mut last_break: Option<usize> = None;
        let mut hard_cut: Option<usize> = None;
        let mut seen_non_ws = false;
        let mut cluster_breakable = false;
        let mut after_zwj = false;
        let mut prev_opening_bracket = false;

        let mut chars = rem.char_indices().peekable();
        while let Some((byte_idx, ch)) = chars.next() {
            let next_ch = chars.peek().map(|&(_, c)| c);
            let w = ch.width().unwrap_or(0);
            if col > 0 && col + w > max_width {
                let cut = if ch.is_ascii_whitespace() {
                    byte_idx
                } else {
                    last_break.unwrap_or(byte_idx)
                };
                hard_cut = Some(cut);
                break;
            }
            if is_cjk_opening_bracket(ch) && col > 0 {
                last_break = Some(byte_idx);
            }
            if w > 0
                && !after_zwj
                && !prev_opening_bracket
                && next_ch == Some('\u{200D}')
                && col > 0
            {
                last_break = Some(byte_idx);
            }
            col += w;
            let next_byte = byte_idx + ch.len_utf8();
            let next_is_closing = next_ch.is_some_and(is_cjk_closing_punct);
            let next_is_zw =
                next_ch.is_some_and(|nc| nc.width().unwrap_or(0) == 0 && !nc.is_ascii_whitespace());

            if ch == '\u{200D}' {
                after_zwj = true;
                cluster_breakable = false;
            } else if w == 0 && !ch.is_ascii_whitespace() && !is_cjk_opening_bracket(ch) {
                if last_break == Some(byte_idx) && !after_zwj && !next_is_closing && !next_is_zw {
                    last_break = Some(next_byte);
                }
                if after_zwj {
                    cluster_breakable = false;
                } else if cluster_breakable && !next_is_closing && !next_is_zw {
                    last_break = Some(next_byte);
                    cluster_breakable = false;
                }
            } else if ch.is_ascii_whitespace() {
                after_zwj = false;
                if seen_non_ws {
                    if next_is_closing || next_is_zw {
                        cluster_breakable = true;
                    } else {
                        last_break = Some(next_byte);
                        cluster_breakable = false;
                    }
                } else {
                    cluster_breakable = false;
                }
            } else {
                seen_non_ws = true;
                after_zwj = false;
                if is_cjk_break_after(ch, w) {
                    if next_is_closing || next_is_zw {
                        cluster_breakable = true;
                    } else {
                        last_break = Some(next_byte);
                        cluster_breakable = false;
                    }
                } else {
                    cluster_breakable = false;
                }
            }

            if w > 0 {
                prev_opening_bracket = is_cjk_opening_bracket(ch);
            }
        }

        let Some(cut) = hard_cut else {
            lines.push(rem.to_string());
            break;
        };
        let head = rem[..cut].trim_end_matches(|c: char| c.is_ascii_whitespace());
        lines.push(head.to_string());
        rem = rem[cut..].trim_start_matches(|c: char| c.is_ascii_whitespace());
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn is_cjk_opening_bracket(ch: char) -> bool {
    matches!(
        ch,
        '（' | '【' | '《' | '〈' | '「' | '『' | '“' | '‘' | '〔' | '［' | '｛'
    )
}

fn is_cjk_closing_punct(ch: char) -> bool {
    matches!(
        ch,
        '、' | '，'
            | '。'
            | '；'
            | '：'
            | '？'
            | '！'
            | '）'
            | '】'
            | '》'
            | '」'
            | '』'
            | '〉'
            | '〕'
            | '｝'
            | '．'
            | '％'
    )
}

fn is_cjk_break_after(ch: char, width: usize) -> bool {
    if is_cjk_opening_bracket(ch) {
        return false;
    }
    width == 2 || is_cjk_closing_punct(ch) || matches!(ch, '”' | '’' | '］' | '…' | '—')
}

#[cfg(test)]
mod tests;
