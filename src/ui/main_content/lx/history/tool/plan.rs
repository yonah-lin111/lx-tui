//! `update_plan` 卡片：完成计数与三态步骤成树节点。
//!
//! ```text
//! ■ Plan · 1/3 completed
//!   └─ [x] Implement command tools
//!      [>] Verify process cleanup
//!      [ ] Review terminal display
//! ```
//!
//! - 完成计数在标题右侧；步骤正文是一块多行节点，只在首行画 `└─`；
//! - 计数只认 `completed`，`in_progress` 不算完成；
//! - 三种状态都用 ASCII 标记（`[ ]` / `[>]` / `[x]`），不只靠颜色；
//! - 长步骤按显示列折行，续行由共用树体补 `│` / 空白；
//! - 空计划只有一个 `Plan cleared` 节点；
//! - 不提供用户点击改状态：这里是模型列出的待办。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthChar;

use crate::app::state::{PlanSnapshotView, PlanStepView, ToolCallView};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{Segment, header_with_verb, put_segments, single_line, title_rows};

/// 计划解释文字的单行取样上限。
const EXPLANATION_SAMPLE_CHARS: usize = 512;
/// 步骤状态标记宽度：`"[x] "` / `"[>] "` / `"[ ] "` 均为 4 列。
const MARKER_COLS: usize = 4;
/// 启用悬挂缩进时正文至少保留的列数（与 `markdown_render::wrap` 对齐）。
const MIN_HANG_BODY_WIDTH: usize = 4;
/// 紧凑态最多展示的未完成步骤条数（对齐 Claude Code 5 条上限）。
const COMPACT_MAX_VISIBLE_STEPS: usize = 5;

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

/// 按词边界软折行（中英文混排）：
/// - 优先在 ASCII 空白或 CJK/全角标点边界折行，跳过续行前导 ASCII 空格；
/// - 避头尾禁则：不在行首禁则标点前折行，防止 `、` / `，` / `）` 等孤立到续行行首；
/// - 零宽组合字符（`\u{0301}` / `\u{FE0F}`）与 ZWJ 序列（`👨\u{200D}💻`）不从中间切断；
/// - 保留完整英文单词（如 `Esc` / `PendingTurnAction`）整体移至下一行；
/// - 单个超宽 token 按显示列安全硬切，不切断宽字符，不产生 `U+FFFD`；
/// - 空输入返回单行空串。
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

/// 紧凑态筛选结果：最多 5 条未完成步骤（进行中优先），隐藏已完成与其余待办。
struct CompactView<'a> {
    visible: Vec<&'a (String, PlanStepView)>,
    completed_hidden: usize,
    more_hidden: usize,
    any_truncated: bool,
}

fn compact_view<'a>(view: &'a PlanSnapshotView, width: u16) -> CompactView<'a> {
    let completed = view.completed();
    let mut incomplete: Vec<&(String, PlanStepView)> = view
        .steps
        .iter()
        .filter(|(_, status)| *status != PlanStepView::Completed)
        .collect();
    incomplete.sort_by_key(|(_, status)| match status {
        PlanStepView::InProgress => 0,
        PlanStepView::Pending => 1,
        PlanStepView::Completed => 2,
    });
    let visible: Vec<_> = incomplete
        .iter()
        .copied()
        .take(COMPACT_MAX_VISIBLE_STEPS)
        .collect();
    let more_hidden = incomplete.len().saturating_sub(visible.len());
    let text_width = tree::content_width(width)
        .saturating_sub(MARKER_COLS)
        .max(1);
    let any_truncated = visible.iter().any(|(step, _)| {
        let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
        text::truncate_to_width(&cleaned, text_width) != cleaned
    });
    CompactView {
        visible,
        completed_hidden: completed,
        more_hidden,
        any_truncated,
    }
}

fn step_styles(status: PlanStepView) -> (ratatui::style::Style, ratatui::style::Style) {
    match status {
        PlanStepView::Pending => (style::todo_status_open(), style::text()),
        PlanStepView::InProgress => (style::todo_status_active(), style::todo_status_active()),
        PlanStepView::Completed => (style::todo_status_done(), style::todo_text_done()),
    }
}

/// 展开态：全部步骤按原顺序完整折行并应用 4 列悬挂缩进。
fn expanded_nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node> {
    let body_width = tree::content_width(width);
    let can_hang = body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH;
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let hang_pad = " ".repeat(MARKER_COLS);

    let mut lines: Vec<Vec<Segment>> = Vec::new();
    for (step, status) in &view.steps {
        let marker = text::agent::plan_marker(*status);
        let (marker_style, step_style) = step_styles(*status);
        let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
        if !can_hang {
            lines.push(vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(cleaned, step_style),
            ]);
            continue;
        }
        let wrapped = wrap_step_text(&cleaned, text_width);
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            if idx == 0 {
                lines.push(vec![
                    Segment::new(format!("{marker} "), marker_style),
                    Segment::new(chunk, step_style),
                ]);
            } else {
                lines.push(vec![
                    Segment::new(hang_pad.clone(), style::text()),
                    Segment::new(chunk, step_style),
                ]);
            }
        }
    }
    vec![Node::block(lines)]
}

/// 紧凑态：单行截断、最多 5 条未完成项，隐藏已完成并附摘要；全部完成时收成单行提示。
fn compact_nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node> {
    if view.completed() == view.steps.len() && !view.is_empty() {
        return vec![Node::text(
            text::agent::plan_all_completed(view.steps.len()),
            style::agent_step_detail(),
        )];
    }
    let compact = compact_view(view, width);
    let body_width = tree::content_width(width).max(1);
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let mut lines: Vec<Vec<Segment>> = Vec::new();
    for (step, status) in &compact.visible {
        let marker = text::agent::plan_marker(*status);
        let (marker_style, step_style) = step_styles(*status);
        let cleaned = single_line(step, EXPLANATION_SAMPLE_CHARS);
        let clipped = text::truncate_to_width(&cleaned, text_width);
        lines.push(vec![
            Segment::new(format!("{marker} "), marker_style),
            Segment::new(clipped, step_style),
        ]);
    }
    if let Some(summary) =
        text::agent::plan_hidden_summary(compact.completed_hidden, compact.more_hidden)
    {
        let clipped = text::truncate_to_width(&summary, body_width);
        lines.push(vec![Segment::new(clipped, style::agent_step_detail())]);
    }
    vec![Node::block(lines)]
}

/// 计划卡片的全部节点（标题之外）：紧凑态按需收起，展开态完整折行。
fn nodes(view: &PlanSnapshotView, width: u16, expanded: bool) -> Vec<Node> {
    if view.is_empty() {
        return vec![Node::text(
            text::agent::PLAN_EMPTY,
            style::agent_step_detail(),
        )];
    }
    if expanded {
        return expanded_nodes(view, width);
    }
    compact_nodes(view, width)
}

/// 紧凑态下是否存在被折叠/截断的内容（决定是否可点击展开与登记点击面）。
pub(super) fn has_more(view: &PlanSnapshotView, width: u16) -> bool {
    if width == 0 || view.is_empty() {
        return false;
    }
    if view.completed() > 0 {
        return true;
    }
    let compact = compact_view(view, width);
    compact.more_hidden > 0 || compact.any_truncated
}

/// 标题逐行文字列（点击面用）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(
        call,
        width,
        0,
        true,
        text::agent::VERB_UPDATE_PLAN,
        status_of(call),
    );
    super::super::text_cols::segment_cols(&segments)
}

/// 树体逐行文字列（点击面用）。
pub(super) fn body_cols(
    view: &PlanSnapshotView,
    width: u16,
    expanded: bool,
) -> Vec<Option<(u16, u16)>> {
    tree::layout(&[Section::fixed(nodes(view, width, expanded))], width).row_cols()
}

/// 计划卡片占用的渲染行数。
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

/// 标题状态：运行/流式期显示等待状态；结算后显示 `1/3 completed`（空计划不写）。
pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => view,
        _ => return None,
    };
    (!view.is_empty()).then(|| text::agent::plan_progress(view.completed(), view.steps.len()))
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
        .map(|s| single_line(s, EXPLANATION_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())?;
    let item_style = match call.status {
        crate::app::state::ToolStatus::Failed => style::agent_fail(),
        _ => style::agent_step_detail(),
    };
    Some(vec![Node::text(err, item_style)])
}

/// 绘制计划卡片；推进行数必须与 [`rows`] 严格相等。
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
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => Some(view),
        _ => None,
    };
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            text::agent::VERB_UPDATE_PLAN,
            status_of(call),
        );
        put_segments(grid, rect.x, y, width, &segments);
    }
    *row_index += 1;
    let body_nodes = if let Some(view) = view {
        nodes(view, width, expanded)
    } else if let Some(err_nodes) = fallback_error_nodes(call) {
        err_nodes
    } else {
        return;
    };
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&[Section::fixed(body_nodes)], width).rows,
    );
}

/// 快照合并调用体：跳过标题，直接平铺最新计划步骤（完成计数或等待状态已在组头展示）。
// draw_body 与单卡 draw/group 共用布局入参，参数数量与其它工具卡片接口对齐。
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
    let body_nodes = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => nodes(view, rect.width, expanded),
        _ => fallback_error_nodes(call).unwrap_or_else(|| {
            vec![Node::text(
                text::tool_status_label(call.status),
                style::agent_step_detail(),
            )]
        }),
    };
    let mut layout = tree::layout(&[Section::fixed(body_nodes)], rect.width);
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
