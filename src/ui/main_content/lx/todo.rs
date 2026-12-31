//! `lx` 输入框上方的常驻 Todo 清单。
//!
//! 展示的是当前会话最近一次成功提交的 `update_todo` 快照：
//! - 收起态 1 行：`■ Todo · 2/5 completed · Next: <当前/下一项>` + 右侧 `show`；
//! - 展开态：标题 + 最多 5 条连续窗口（以 `in_progress` / 首个 `pending` 为中心），
//!   每条最多折行 2 行，超出当前窗口的条目用 `… N above` / `… N below` 提示；
//! - 无清单 / 被清空时不占任何行；只读状态，不执行 IO；
//! - 鼠标点击整块切换展开/收起（不绑定快捷键）；展开状态按会话记在 `Lx`。

use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::{Lx, PlanSnapshotView, PlanStepView};
use crate::ui::{style, text};

use super::grid::Grid;
use super::history::truncate_with_ellipsis;

/// 展开态一次最多展示的条目数（对齐 Claude Code 的 5 条上限）。
const MAX_VISIBLE_ITEMS: usize = 5;
/// 单条正文最多折行的行数。
const MAX_ITEM_LINES: usize = 2;
/// 步骤文本取样上限（字符）。
const STEP_SAMPLE_CHARS: usize = 512;
/// 树形连接符列宽（`  └─ `）。
const TREE_COLS: u16 = 5;
/// 三态标记列宽（`[x] ` / `[~] ` / `[ ] `）。
const MARKER_COLS: u16 = 4;
/// 右侧动作提示与标题文字之间的最小间隔列数。
const TOGGLE_GAP: u16 = 2;

/// 行内文本片段。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Span {
    text: String,
    style: Style,
}

impl Span {
    fn new(text: impl Into<String>, style: Style) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    fn width(&self) -> usize {
        self.text.width()
    }
}

/// 常驻清单是否可见：主聊天区存在非空快照（后台任务面板 / `ask` 面板期间隐藏）。
pub(super) fn visible(lx: &Lx) -> bool {
    lx.task.is_none()
        && lx.ask.is_none()
        && lx.chat.plan.as_ref().is_some_and(|view| !view.is_empty())
}

/// 常驻清单总高度（含标题行）；不可见或宽度为 0 时为 0。
pub(super) fn height(lx: &Lx, width: u16) -> u16 {
    if width == 0 || !visible(lx) {
        return 0;
    }
    let Some(view) = lx.chat.plan.as_ref() else {
        return 0;
    };
    let mut rows = 1usize;
    if lx.todo_expanded() {
        rows = rows.saturating_add(body_lines(view, width).len());
    }
    u16::try_from(rows).unwrap_or(u16::MAX)
}

/// 绘制常驻清单（调用方只在布局给的 `rect` 存在时调用）。
pub(super) fn draw(grid: &mut Grid, rect: Option<Rect>, lx: &Lx) {
    let Some(rect) = rect else {
        return;
    };
    if rect.width == 0 || rect.height == 0 {
        return;
    }
    let Some(view) = lx.chat.plan.as_ref() else {
        return;
    };
    if view.is_empty() {
        return;
    }
    let expanded = lx.todo_expanded();
    let toggle = if expanded {
        text::agent::TODO_TOGGLE_HIDE
    } else {
        text::agent::TODO_TOGGLE_SHOW
    };
    let toggle_w = u16::try_from(toggle.width()).unwrap_or(u16::MAX);
    let show_toggle = rect.width >= toggle_w;
    let left_width = if show_toggle && rect.width > toggle_w.saturating_add(TOGGLE_GAP) {
        rect.width
            .saturating_sub(toggle_w)
            .saturating_sub(TOGGLE_GAP)
    } else {
        rect.width
    };
    let header = clip_spans(
        &header_spans(view, expanded),
        usize::from(left_width),
        rect.width,
    );
    put_spans(grid, rect.x, rect.y, rect.width, &header);
    if show_toggle {
        let x = rect.x.saturating_add(rect.width.saturating_sub(toggle_w));
        put_spans(
            grid,
            x,
            rect.y,
            toggle_w,
            &[Span::new(toggle, style::muted())],
        );
    }
    if !expanded {
        return;
    }
    let body = body_lines(view, rect.width);
    for (index, line) in body.iter().enumerate() {
        let y = rect.y.saturating_add(1).saturating_add(index as u16);
        if y >= rect.bottom() {
            break;
        }
        put_spans(grid, rect.x, y, rect.width, line);
    }
}

/// 点击是否落在常驻清单矩形内（整块可点，用于切换展开/收起）。
pub(crate) fn hit(area: Rect, lx: &Lx, column: u16, row: u16) -> bool {
    super::layout(area, lx)
        .todo
        .is_some_and(|rect| rect.contains((column, row).into()))
}

fn header_spans(view: &PlanSnapshotView, expanded: bool) -> Vec<Span> {
    let mut spans = vec![
        Span::new(
            format!("{} ", text::agent::STEP_MARK_FILLED),
            style::chat_step_mark_done(),
        ),
        Span::new(
            text::agent::VERB_UPDATE_TODO.to_string(),
            style::chat_tool_verb(),
        ),
        Span::new(
            format!(
                "{}{}",
                text::LX_CHAT_TOOL_STATUS_SEP,
                text::agent::plan_progress(view.completed(), view.steps.len())
            ),
            style::agent_step_detail(),
        ),
    ];
    if !expanded
        && let Some((step, _)) = view
            .steps
            .iter()
            .find(|(_, status)| *status == PlanStepView::InProgress)
            .or_else(|| {
                view.steps
                    .iter()
                    .find(|(_, status)| *status == PlanStepView::Pending)
            })
    {
        spans.push(Span::new(
            text::LX_CHAT_TOOL_STATUS_SEP,
            style::agent_step_detail(),
        ));
        spans.push(Span::new(
            text::agent::TODO_NEXT_PREFIX,
            style::agent_step_detail(),
        ));
        spans.push(Span::new(
            clean_step_text(step, STEP_SAMPLE_CHARS),
            style::text(),
        ));
    }
    spans
}

/// 展开态正文行（不含标题）；每行是已裁切的 span 列表。
fn body_lines(view: &PlanSnapshotView, width: u16) -> Vec<Vec<Span>> {
    let mut lines: Vec<Vec<Span>> = Vec::new();
    let (start, end) = visible_window(view);
    let tree = width >= TREE_COLS.saturating_add(MARKER_COLS).saturating_add(1);
    let prefix_cols = if tree { TREE_COLS } else { 0 };
    let text_width =
        usize::from(width.saturating_sub(prefix_cols.saturating_add(MARKER_COLS))).max(1);
    let mut first_row = true;

    let push_row = |spans: Vec<Span>, lines: &mut Vec<Vec<Span>>, first_row: &mut bool| {
        let mut row = Vec::new();
        if tree {
            if *first_row {
                row.push(Span::new(
                    text::agent::TREE_LEAF,
                    style::chat_notice_connector(),
                ));
            } else {
                row.push(Span::new(text::agent::TREE_PAD, style::text()));
            }
        }
        row.extend(spans);
        lines.push(row);
        *first_row = false;
    };

    if start > 0 {
        let label = hidden_summary("above", &view.steps[..start]);
        push_row(
            vec![Span::new(label, style::agent_step_detail())],
            &mut lines,
            &mut first_row,
        );
    }
    for (step, status) in &view.steps[start..end] {
        let marker = text::agent::plan_marker(*status);
        let (marker_style, step_style) = step_styles(*status);
        for (line_index, line) in step_lines(step, text_width).into_iter().enumerate() {
            let mut spans = Vec::new();
            if line_index == 0 {
                spans.push(Span::new(format!("{marker} "), marker_style));
            } else {
                spans.push(Span::new(" ".repeat(MARKER_COLS as usize), style::text()));
            }
            spans.push(Span::new(line, step_style));
            push_row(spans, &mut lines, &mut first_row);
        }
    }
    if end < view.steps.len() {
        let label = hidden_summary("below", &view.steps[end..]);
        push_row(
            vec![Span::new(label, style::agent_step_detail())],
            &mut lines,
            &mut first_row,
        );
    }
    lines
}

/// 以当前 `in_progress`（否则首个 `pending`，否则开头）为中心的连续窗口。
fn visible_window(view: &PlanSnapshotView) -> (usize, usize) {
    let total = view.steps.len();
    if total <= MAX_VISIBLE_ITEMS {
        return (0, total);
    }
    let target = view
        .steps
        .iter()
        .position(|(_, status)| *status == PlanStepView::InProgress)
        .or_else(|| {
            view.steps
                .iter()
                .position(|(_, status)| *status == PlanStepView::Pending)
        })
        .unwrap_or(0);
    let start = target
        .saturating_sub(MAX_VISIBLE_ITEMS / 2)
        .min(total - MAX_VISIBLE_ITEMS);
    (start, start + MAX_VISIBLE_ITEMS)
}

fn hidden_summary(direction: &str, steps: &[(String, PlanStepView)]) -> String {
    let count = steps.len();
    let all_completed = steps
        .iter()
        .all(|(_, status)| *status == PlanStepView::Completed);
    match (direction, all_completed) {
        ("above", true) => format!("… {count} completed above"),
        ("above", false) => format!("… {count} above"),
        (_, true) => format!("… {count} completed below"),
        _ => format!("… {count} more below"),
    }
}

/// 步骤状态对应的（标记样式，正文样式）。
pub(in crate::ui::main_content::lx) fn step_styles(status: PlanStepView) -> (Style, Style) {
    match status {
        PlanStepView::Pending => (style::todo_status_open(), style::text()),
        PlanStepView::InProgress => (style::todo_status_active(), style::todo_status_active()),
        PlanStepView::Completed => (style::todo_status_done(), style::todo_text_done()),
    }
}

/// 清除控制字符并截取字符上限（保持单行安全）。
pub(in crate::ui::main_content::lx) fn clean_step_text(value: &str, max_chars: usize) -> String {
    value
        .chars()
        .take(max_chars)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 步骤文本折行（最多 `MAX_ITEM_LINES` 行；超出在末行用 `…` 收尾）。
pub(in crate::ui::main_content::lx) fn step_lines(text: &str, text_width: usize) -> Vec<String> {
    let cleaned = clean_step_text(text, STEP_SAMPLE_CHARS);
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

/// 将文本按 `max_width` 裁切，超出时保留前缀并追加 `…`。
fn clip_spans(spans: &[Span], max_width: usize, hard_width: u16) -> Vec<Span> {
    if max_width == 0 {
        return Vec::new();
    }
    let total: usize = spans.iter().map(Span::width).sum();
    if total <= max_width && total <= usize::from(hard_width) {
        return spans.to_vec();
    }
    let budget = max_width.min(usize::from(hard_width)).saturating_sub(1);
    let mut out: Vec<Span> = Vec::new();
    let mut width = 0usize;
    'outer: for span in spans {
        for ch in span.text.chars() {
            let cell = ch.width().unwrap_or(0);
            if width + cell > budget {
                break 'outer;
            }
            if let Some(last) = out.last_mut()
                && last.style == span.style
            {
                last.text.push(ch);
            } else {
                out.push(Span::new(ch.to_string(), span.style));
            }
            width += cell;
        }
    }
    out.push(Span::new("…", style::muted()));
    out
}

fn put_spans(grid: &mut Grid, x: u16, y: u16, width: u16, spans: &[Span]) {
    let right = x.saturating_add(width);
    let mut cursor = x;
    for span in spans {
        let remaining = right.saturating_sub(cursor);
        if remaining == 0 {
            break;
        }
        let text = if span.width() <= usize::from(remaining) {
            span.text.clone()
        } else {
            truncate_with_ellipsis(&span.text, usize::from(remaining))
        };
        let written = grid.put_clipped(cursor, y, &text, span.style, remaining);
        cursor = cursor.saturating_add(written);
    }
}

/// 按词边界软折行（中英文混排）：计划卡片与常驻 Todo 清单共用。
///
/// - 优先在 ASCII 空白或 CJK/全角标点边界折行，跳过续行前导 ASCII 空格；
/// - 避头尾禁则：不在行首禁则标点前折行，防止 `、` / `，` / `）` 等孤立到续行行首；
/// - 零宽组合字符（`\u{0301}` / `\u{FE0F}`）与 ZWJ 序列（`👨\u{200D}💻`）不从中间切断；
/// - 保留完整英文单词（如 `Esc` / `PendingTurnAction`）整体移至下一行；
/// - 单个超宽 token 按显示列安全硬切，不切断宽字符，不产生 `U+FFFD`；
/// - 空输入返回单行空串。
pub(in crate::ui::main_content::lx) fn wrap_step_text(text: &str, max_width: usize) -> Vec<String> {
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
