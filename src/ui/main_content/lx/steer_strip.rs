//! 输入框上方的 pending steer 提示区：每条一行，最多 [`MAX_VISIBLE`] 行。
//!
//! 在 `Steering` 队列上方独立排布流式期间的统一有序待生效队列
//!（`Model` / `Permission` / `Usage` / `Shell`，最多 [`MAX_PENDING_ACTIONS`] 行），
//! 与 `Steering` 分开排队、互不挤占 [`MAX_VISIBLE`] 额度。
//! 待生效队列 ≥ 2 项时带 `1. ` / `2. ` 序号，仅 1 项时不加编号；超出上限末行显示
//! `+N more queued`。
//!
//! 纯几何 + 纯渲染：只读 `Lx`、只写 lx 页网格；pending 属于临时交互态，不进入
//! 历史、不写选区、不参与整页复制。流中按单次 `Esc` 即可按 LIFO 依次回退并回显到输入框。
//!
//! 单行格式：`Steering  <截断文本>  · N attachments`；超过可见条数时末行改为
//! `+N more pending`。

use ratatui::layout::Rect;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::app::state::lx::chat::steer::PendingSteer;
use crate::app::state::{Lx, LxEntry, OpenClawSendMode, PendingTurnAction, QueuedOpenClawMessage};
use crate::ui::{style, text};

use super::Grid;

/// `Steering` 提示区最多占用的行数。
pub(crate) const MAX_VISIBLE: usize = 3;
/// 待生效动作队列最多占用的行数（独立于 `Steering`，互不挤占额度）。
pub(crate) const MAX_PENDING_ACTIONS: usize = 4;
/// 左右内边距（列）：与下方 `chat_bar` 左上角 loading 保持同一列缩进。
const INDENT: u16 = 1;
/// 行首标签与正文之间的空档（列）。
const LABEL_GAP: u16 = 2;
/// 正文与附件后缀之间的分隔（列宽参与预算）。
const ATTACHMENTS_SEP: &str = "  · ";

/// 当前要展示的 pending 列表；task/ask 打开时整块隐藏。
fn pending(lx: &Lx) -> &[PendingSteer] {
    if lx.task.is_some() || lx.ask.is_some() {
        return &[];
    }
    &lx.chat.pending_steers
}

/// 格式化配置切换摘要：`<from> -> <to>`，缺失源时退化为 `-> <to>`。
fn format_transition(from: Option<&str>, to: &str) -> String {
    match from.map(str::trim).filter(|label| !label.is_empty()) {
        Some(prev) => format!("{prev} -> {to}"),
        None => format!("-> {to}"),
    }
}

/// 当前要展示的待生效动作队列；task/ask/Automation 打开时整块隐藏。
fn pending_actions(lx: &Lx) -> &[PendingTurnAction] {
    if lx.task.is_some() || lx.ask.is_some() || lx.entry == LxEntry::Automation {
        return &[];
    }
    &lx.pending_actions
}

/// 将一条待生效动作格式化为 `(左标签, 右正文)`；`numbered` 为 true 时标签前置 `N. `。
fn format_pending_action_row(
    action: &PendingTurnAction,
    index: usize,
    numbered: bool,
) -> (String, String) {
    let (base_label, detail) = match action {
        PendingTurnAction::Model(pending_model) => (
            text::LX_PENDING_MODEL_LABEL,
            format_transition(pending_model.from_label.as_deref(), &pending_model.to_label),
        ),
        PendingTurnAction::Permission { from_mode, to_mode } => (
            text::LX_PENDING_PERMISSION_LABEL,
            format!("{} -> {}", from_mode.short_label(), to_mode.short_label()),
        ),
        PendingTurnAction::Usage => (
            text::LX_PENDING_USAGE_LABEL,
            text::LX_PENDING_USAGE_HINT.to_string(),
        ),
        PendingTurnAction::Shell { command, .. } => {
            (text::LX_PENDING_SHELL_LABEL, format!("!{command}"))
        }
    };
    let label = if numbered {
        format!("{}. {base_label}", index + 1)
    } else {
        base_label.to_string()
    };
    (label, detail)
}

/// 提示区高度（行）；无 pending 或 task/ask 打开时为 0。
pub(crate) fn height(lx: &Lx) -> u16 {
    if lx.task.is_some() || lx.ask.is_some() {
        return 0;
    }
    if lx.entry == LxEntry::Automation {
        return u16::try_from(lx.openclaw.queued.len().min(MAX_VISIBLE)).unwrap_or(0);
    }
    let total = pending_actions(lx)
        .len()
        .min(MAX_PENDING_ACTIONS)
        .saturating_add(pending(lx).len().min(MAX_VISIBLE));
    u16::try_from(total).unwrap_or(0)
}

/// 绘制提示区；`rect` 由 [`super::layout`] 给出，宽度与输入框一致。
pub(crate) fn draw(grid: &mut Grid, rect: Rect, lx: &Lx) {
    if rect.width == 0 || rect.height == 0 || lx.task.is_some() || lx.ask.is_some() {
        return;
    }
    if lx.entry == LxEntry::Automation {
        draw_openclaw_queue(grid, rect, lx);
        return;
    }
    let actions = pending_actions(lx);
    let pending = pending(lx);
    if actions.is_empty() && pending.is_empty() {
        return;
    }
    let start_x = rect.x.saturating_add(INDENT);
    let limit = rect.right().saturating_sub(INDENT);
    if start_x >= limit {
        return;
    }
    let avail_rows = usize::from(rect.height);
    let actions_total = avail_rows.min(actions.len()).min(MAX_PENDING_ACTIONS);
    let actions_more = actions.len() > MAX_PENDING_ACTIONS && actions_total == MAX_PENDING_ACTIONS;
    let action_rows_count = if actions_more {
        actions_total - 1
    } else {
        actions_total
    };
    let numbered = actions.len() >= 2;
    let action_rows: Vec<(String, String)> = actions
        .iter()
        .take(action_rows_count)
        .enumerate()
        .map(|(idx, action)| format_pending_action_row(action, idx, numbered))
        .collect();

    let steer_budget = avail_rows.saturating_sub(actions_total);
    let steer_total = steer_budget.min(pending.len()).min(MAX_VISIBLE);
    // 超过可见条数时最后一行改画汇总，保证不无限挤占历史。
    let more = pending.len() > MAX_VISIBLE && steer_total == MAX_VISIBLE;
    let steer_rows = if more { steer_total - 1 } else { steer_total };

    // 统一所有可见行（动作行 + Steering）的左标签对齐列宽：按最宽标签对齐正文起点。
    let mut max_label_w: u16 = 0;
    for (label, _) in &action_rows {
        max_label_w = max_label_w.max(u16::try_from(label.width()).unwrap_or(u16::MAX));
    }
    if steer_rows > 0 {
        max_label_w =
            max_label_w.max(u16::try_from(text::LX_STEER_LABEL.width()).unwrap_or(u16::MAX));
    }

    for (row, (label, detail)) in action_rows.iter().enumerate() {
        let y = rect
            .y
            .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
        draw_action_row(grid, start_x, limit, y, label, detail, max_label_w);
    }
    if actions_more {
        let y = rect
            .y
            .saturating_add(u16::try_from(action_rows_count).unwrap_or(u16::MAX));
        let label = text::lx_pending_actions_more(actions.len() - action_rows_count);
        grid.put_clipped(start_x, y, &label, style::muted(), limit - start_x);
    }
    for (row, steer) in pending.iter().take(steer_rows).enumerate() {
        let y = rect
            .y
            .saturating_add(u16::try_from(actions_total.saturating_add(row)).unwrap_or(u16::MAX));
        draw_steer(grid, start_x, limit, y, steer, max_label_w);
    }
    if more {
        let y = rect.y.saturating_add(
            u16::try_from(actions_total.saturating_add(steer_rows)).unwrap_or(u16::MAX),
        );
        let label = text::lx_steer_more(pending.len() - steer_rows);
        grid.put_clipped(start_x, y, &label, style::muted(), limit - start_x);
    }
}

/// 画一条待生效动作行（`Model` / `Permission` / `Usage` / `Shell`）：统一样式与标签右边界对齐，超宽省略。
fn draw_action_row(
    grid: &mut Grid,
    start_x: u16,
    limit: u16,
    y: u16,
    label: &str,
    detail: &str,
    label_col_width: u16,
) {
    let muted = style::muted();
    grid.put_clipped(start_x, y, label, muted, limit.saturating_sub(start_x));
    let text_x = start_x
        .saturating_add(label_col_width)
        .saturating_add(LABEL_GAP);
    if text_x < limit {
        let budget = limit - text_x;
        let body = folded_prefix(detail, budget);
        grid.put_clipped(text_x, y, &body, muted, budget);
    }
}

/// 画一条 steer：标签、单行截断正文与附件后缀（无关闭按钮，统一由单次 `Esc` 回退）。
fn draw_steer(
    grid: &mut Grid,
    start_x: u16,
    limit: u16,
    y: u16,
    steer: &PendingSteer,
    label_col_width: u16,
) {
    let muted = style::muted();
    grid.put_clipped(
        start_x,
        y,
        text::LX_STEER_LABEL,
        muted,
        limit.saturating_sub(start_x),
    );
    let text_x = start_x
        .saturating_add(label_col_width)
        .saturating_add(LABEL_GAP);
    let text_right = limit;
    if text_x < text_right {
        let total = text_right - text_x;
        let mut suffix = String::new();
        let mut body_budget = total;
        if !steer.attachments.is_empty() {
            let candidate = format!(
                "{ATTACHMENTS_SEP}{}",
                text::lx_steer_attachments(steer.attachments.len())
            );
            let width = u16::try_from(candidate.width()).unwrap_or(u16::MAX);
            if width <= total {
                body_budget = total.saturating_sub(width);
                suffix = candidate;
            }
        }
        let body = if body_budget > 0 {
            folded_prefix(&steer.text, body_budget)
        } else {
            String::new()
        };
        let body_width = u16::try_from(body.width()).unwrap_or(u16::MAX);
        grid.put_clipped(text_x, y, &body, muted, body_budget);
        if !suffix.is_empty() {
            let suffix_x = text_x.saturating_add(body_width);
            grid.put_clipped(
                suffix_x,
                y,
                &suffix,
                muted,
                text_right.saturating_sub(suffix_x),
            );
        }
    }
}

/// 单行化并截断到 `budget` 列：换行/制表/控制字符与连续空白折叠为单个空格，
/// 超宽时以 `…` 收尾（宽字符不半写）。
fn folded_prefix(text: &str, budget: u16) -> String {
    let budget = usize::from(budget);
    if budget == 0 {
        return String::new();
    }
    let mut chars: Vec<char> = Vec::new();
    let mut width = 0usize;
    let mut pending_space = false;
    let mut truncated = false;
    for original in text.chars() {
        let ch = if original.is_control() { ' ' } else { original };
        if ch.is_whitespace() {
            pending_space = !chars.is_empty();
            continue;
        }
        let cell = ch.width().unwrap_or(0);
        if cell == 0 {
            continue;
        }
        let lead = usize::from(pending_space);
        if width.saturating_add(lead).saturating_add(cell) > budget {
            truncated = true;
            break;
        }
        if pending_space {
            chars.push(' ');
            width += 1;
            pending_space = false;
        }
        chars.push(ch);
        width += cell;
    }
    if truncated {
        // 预留一列给省略号；被截掉的宽字符整字退出，绝不只画一半。
        while width.saturating_add(1) > budget {
            let Some(last) = chars.pop() else {
                break;
            };
            width = width.saturating_sub(last.width().unwrap_or(0));
        }
        while chars.last().is_some_and(|ch| ch.is_whitespace()) {
            chars.pop();
            width = width.saturating_sub(1);
        }
        chars.push('…');
    }
    chars.into_iter().collect()
}

/// 绘制 Automation 模式下的客户端待发排队预览条（最多 3 行，`[queue #N]` + 撤回/展开提示）。
fn draw_openclaw_queue(grid: &mut Grid, rect: Rect, lx: &Lx) {
    let queued = &lx.openclaw.queued;
    if queued.is_empty() {
        return;
    }
    let start_x = rect.x.saturating_add(INDENT);
    let limit = rect.right().saturating_sub(INDENT);
    if start_x >= limit {
        return;
    }
    let rows = usize::from(rect.height).min(queued.len()).min(MAX_VISIBLE);
    let more = queued.len() > MAX_VISIBLE && rows == MAX_VISIBLE;
    let queue_rows = if more { rows - 1 } else { rows };
    for (row, item) in queued.iter().take(queue_rows).enumerate() {
        let y = rect
            .y
            .saturating_add(u16::try_from(row).unwrap_or(u16::MAX));
        let show_hint = !more && row + 1 == queue_rows;
        draw_openclaw_queue_row(grid, start_x, limit, y, row + 1, item, show_hint);
    }
    if more {
        let y = rect
            .y
            .saturating_add(u16::try_from(queue_rows).unwrap_or(u16::MAX));
        let label = text::openclaw_queue_more(queued.len() - queue_rows);
        grid.put_clipped(start_x, y, &label, style::muted(), limit - start_x);
    }
}

fn draw_openclaw_queue_row(
    grid: &mut Grid,
    start_x: u16,
    limit: u16,
    y: u16,
    index: usize,
    item: &QueuedOpenClawMessage,
    show_hint: bool,
) {
    let muted = style::muted();
    let label = text::openclaw_queue_label(index);
    let label_style = style::openclaw_send_mode(OpenClawSendMode::Queue);
    let label_w = u16::try_from(label.width()).unwrap_or(u16::MAX);
    grid.put_clipped(
        start_x,
        y,
        &label,
        label_style,
        limit.saturating_sub(start_x),
    );
    let text_x = start_x.saturating_add(label_w).saturating_add(LABEL_GAP);
    if text_x >= limit {
        return;
    }
    let total = limit - text_x;
    let mut right_budget = total;
    let hint = if show_hint {
        let h = text::OPENCLAW_QUEUE_STRIP_HINT;
        let hw = u16::try_from(h.width()).unwrap_or(u16::MAX);
        // 至少留出 8 列给消息正文再附带右侧操作提示。
        if total > hw.saturating_add(10) {
            right_budget = total.saturating_sub(hw).saturating_sub(LABEL_GAP);
            Some((h, hw))
        } else {
            None
        }
    } else {
        None
    };

    let mut suffix = String::new();
    let mut body_budget = right_budget;
    if !item.attachments.is_empty() {
        let candidate = format!(
            "{ATTACHMENTS_SEP}{}",
            text::lx_steer_attachments(item.attachments.len())
        );
        let cw = u16::try_from(candidate.width()).unwrap_or(u16::MAX);
        if cw <= right_budget {
            body_budget = right_budget.saturating_sub(cw);
            suffix = candidate;
        }
    }
    let body = if body_budget > 0 {
        folded_prefix(&item.text, body_budget)
    } else {
        String::new()
    };
    let body_w = u16::try_from(body.width()).unwrap_or(u16::MAX);
    grid.put_clipped(text_x, y, &body, muted, body_budget);
    if !suffix.is_empty() {
        let sx = text_x.saturating_add(body_w);
        grid.put_clipped(sx, y, &suffix, muted, limit.saturating_sub(sx));
    }
    if let Some((hint_text, hint_w)) = hint {
        let hx = limit.saturating_sub(hint_w);
        if hx >= text_x.saturating_add(body_w) {
            grid.put_clipped(hx, y, hint_text, muted, hint_w);
        }
    }
}

#[cfg(test)]
mod tests;
