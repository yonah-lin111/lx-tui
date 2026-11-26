//! Claude Code 风格的过程步骤单行折叠摘要：
//! 扫描相邻可折叠步骤（探索/执行工具 + 夹在中间的未展开思考）、
//! 聚合统计、英文摘要构造与单行安全绘制。

use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthChar;

use crate::app::state::{
    AssistantStepView, ChatMessageView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::chat::events::PartKind;
use crate::ui::{style, text};

use super::super::Grid;
use super::paint::thinking_duration;
use super::tool::{Segment, TEXT_SAMPLE_CHARS, effective_status, put_segments, single_line};
use super::{HistorySource, visible_row};

/// 一段可折叠的工具摘要组（对应 `message.steps[start..end]`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SummaryGroup {
    /// 组内首个步骤下标（可能是被吸收的前导 `Reasoning`，也可能是首个可折叠工具）。
    pub(crate) start: usize,
    /// 组结束下标（不含；止于最后一个被吸收的可折叠工具或未手动展开的 `Reasoning` 之后，
    /// 不把末尾孤立不可见空白正文强行算入组尾）。
    pub(crate) end: usize,
    /// 组内首个可折叠工具的步骤下标（不随前导 `Reasoning` 进出而变化）。
    pub(crate) anchor_step: usize,
    /// 组内首个可折叠工具的 `call_id`（全局稳定的展开状态锚点）。
    pub(crate) anchor_call_id: String,
    /// 当前是否处于用户展开态。
    pub(crate) expanded: bool,
}

/// 判断工具是否纳入单行折叠摘要组（委托 [`crate::app::state::lx::chat::is_summary_collapsible_tool_name`] 唯一来源）。
pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool {
    crate::app::state::lx::chat::is_summary_collapsible_tool_name(&call.name)
}

/// 从 `start` 位置扫描一段摘要组；若该位置不构成摘要组则返回 `None`。
pub(crate) fn scan_group(
    source: HistorySource<'_>,
    message_index: usize,
    message: &ChatMessageView,
    start: usize,
) -> Option<SummaryGroup> {
    let span = source
        .chat
        .scan_summary_group_in(message_index, message, start)?;
    Some(SummaryGroup {
        start: span.start,
        end: span.end,
        anchor_step: span.anchor_step,
        anchor_call_id: span.anchor_call_id,
        expanded: span.expanded,
    })
}

/// 从 MCP 工具调用中提取用于摘要展示的 server 名。
pub(crate) fn mcp_server_name(call: &ToolCallView) -> String {
    if let Some(ToolDetailView::Mcp(view)) = call.detail.as_deref() {
        let server = single_line(&view.server, TEXT_SAMPLE_CHARS);
        if !server.is_empty() {
            return server;
        }
    }
    if let Some((server, _)) = crate::mcp::naming::split_qualified(&call.name) {
        let server = single_line(server, TEXT_SAMPLE_CHARS);
        if !server.is_empty() {
            return server;
        }
    }
    "mcp".to_string()
}

/// 组内统计快照（纯值，按固定桶与首次出现顺序汇总）。
#[derive(Debug, Default, PartialEq, Eq)]
struct SummaryStats {
    thought_count: usize,
    thought_running: bool,
    thought_duration_ms: i64,
    read_count: usize,
    read_running: bool,
    search_count: usize,
    search_running: bool,
    web_search_count: usize,
    web_search_running: bool,
    /// `(server_name, count, any_running)` 按首次出现保序。
    mcp_servers: Vec<(String, usize, bool)>,
    shell_count: usize,
    shell_running: bool,
    curr_time_count: usize,
    curr_time_running: bool,
    /// `(tool_name, count, any_running)` 按首次出现保序。
    other_tools: Vec<(String, usize, bool)>,
    failed: usize,
    interrupted: usize,
    cancelled: usize,
}

impl SummaryStats {
    fn any_running(&self) -> bool {
        self.thought_running
            || self.read_running
            || self.search_running
            || self.web_search_running
            || self.mcp_servers.iter().any(|(_, _, running)| *running)
            || self.shell_running
            || self.curr_time_running
            || self.other_tools.iter().any(|(_, _, running)| *running)
    }
}

fn push_named_bucket(buckets: &mut Vec<(String, usize, bool)>, key: String, running: bool) {
    if let Some(entry) = buckets.iter_mut().find(|(existing, _, _)| *existing == key) {
        entry.1 += 1;
        entry.2 |= running;
    } else {
        buckets.push((key, 1, running));
    }
}

fn collect_stats(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
) -> SummaryStats {
    let mut stats = SummaryStats::default();
    let Some(message) = source.messages.get(message_index) else {
        return stats;
    };
    let end = first_step.saturating_add(count).min(message.steps.len());
    let Some(steps) = message.steps.get(first_step..end) else {
        return stats;
    };

    for (offset, step) in steps.iter().enumerate() {
        let step_index = first_step + offset;
        match step {
            AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                stats.thought_count += 1;
                if source.chat.reasoning_streaming(message_index, step_index) {
                    stats.thought_running = true;
                } else if let Some(duration) = thinking_duration(part) {
                    stats.thought_duration_ms = stats.thought_duration_ms.saturating_add(duration);
                }
            }
            AssistantStepView::Tool { call, .. } => {
                let status = effective_status(call);
                let is_running = matches!(
                    status,
                    ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
                );
                match status {
                    ToolStatus::Failed => stats.failed += 1,
                    ToolStatus::Interrupted => stats.interrupted += 1,
                    ToolStatus::Cancelled => stats.cancelled += 1,
                    _ => {}
                }
                match call.name.as_str() {
                    "read" => {
                        stats.read_count += 1;
                        stats.read_running |= is_running;
                    }
                    "search" => {
                        stats.search_count += 1;
                        stats.search_running |= is_running;
                    }
                    "web_search" => {
                        stats.web_search_count += 1;
                        stats.web_search_running |= is_running;
                    }
                    name if crate::mcp::is_mcp_or_resource_tool(name) => {
                        push_named_bucket(
                            &mut stats.mcp_servers,
                            mcp_server_name(call),
                            is_running,
                        );
                    }
                    "exec_command" | "write_stdin" => {
                        stats.shell_count += 1;
                        stats.shell_running |= is_running;
                    }
                    "curr_time" => {
                        stats.curr_time_count += 1;
                        stats.curr_time_running |= is_running;
                    }
                    _ => {
                        let name = single_line(&call.name, TEXT_SAMPLE_CHARS);
                        push_named_bucket(&mut stats.other_tools, name, is_running);
                    }
                }
            }
            _ => {}
        }
    }

    stats
}

/// 计算大折叠左侧箭头前缀与样式：
/// - 静态 / 完成 / 动画冻结：压暗 `» ` / `« `；
/// - 运行中且动画推进中：复用 `STEP_BREATH_TICKS` 节拍，在亮粗 `» ` / `« ` 与压暗 `› ` / `‹ ` 间呼吸。
///
/// 两种形态严格占用 2 显示列，保证后续文案零左右偏移。
fn summary_prefix(
    expanded: bool,
    running: bool,
    loading_frame: usize,
    animating: bool,
) -> (&'static str, Style) {
    if !running || !animating {
        let glyph = if expanded {
            text::agent::SUMMARY_EXPANDED_PREFIX
        } else {
            text::agent::SUMMARY_COLLAPSED_PREFIX
        };
        return (glyph, style::muted());
    }
    let bright = (loading_frame / text::agent::STEP_BREATH_TICKS).is_multiple_of(2);
    match (expanded, bright) {
        (false, true) => (
            text::agent::SUMMARY_COLLAPSED_PREFIX,
            style::chat_step_mark_running_body(),
        ),
        (false, false) => (text::agent::SUMMARY_COLLAPSED_PULSE_PREFIX, style::muted()),
        (true, true) => (
            text::agent::SUMMARY_EXPANDED_PREFIX,
            style::chat_step_mark_running_body(),
        ),
        (true, false) => (text::agent::SUMMARY_EXPANDED_PULSE_PREFIX, style::muted()),
    }
}

/// 构造摘要行分段（未裁切宽度）：2 列折叠/展开前缀（运行且动画推进中呼吸脉冲）+ 压暗摘要正文 + 异常语义后缀。
fn build_segments(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    animated: bool,
) -> Vec<Segment> {
    let stats = collect_stats(source, message_index, first_step, count);
    let mut clauses = Vec::new();
    if stats.thought_count > 0 {
        clauses.push(text::agent::summary_thought_label(
            stats.thought_running,
            stats.thought_duration_ms,
        ));
    }
    if stats.read_count > 0 {
        clauses.push(text::agent::summary_read_label(
            stats.read_count,
            stats.read_running,
        ));
    }
    if stats.search_count > 0 {
        clauses.push(text::agent::summary_search_label(
            stats.search_count,
            stats.search_running,
        ));
    }
    if stats.web_search_count > 0 {
        clauses.push(text::agent::summary_web_search_label(
            stats.web_search_count,
            stats.web_search_running,
        ));
    }
    for (server, n, running) in &stats.mcp_servers {
        clauses.push(text::agent::summary_mcp_label(server, *n, *running));
    }
    if stats.shell_count > 0 {
        clauses.push(text::agent::summary_shell_label(
            stats.shell_count,
            stats.shell_running,
        ));
    }
    if stats.curr_time_count > 0 {
        clauses.push(text::agent::summary_curr_time_label(
            stats.curr_time_count,
            stats.curr_time_running,
        ));
    }
    for (name, n, running) in &stats.other_tools {
        clauses.push(text::agent::summary_tool_label(name, *n, *running));
    }

    if clauses.is_empty() {
        return Vec::new();
    }

    let running = stats.any_running();
    let mut body =
        text::agent::capitalize_ascii_sentence(&clauses.join(text::agent::SUMMARY_CLAUSE_SEP));
    if running {
        body.push_str(text::agent::SUMMARY_ELLIPSIS);
    }

    let (prefix, prefix_style) = summary_prefix(
        expanded,
        running,
        source.chat.loading_frame,
        animated && source.animating,
    );
    let mut segments = vec![
        Segment::new(prefix, prefix_style),
        Segment::new(body, style::muted()),
    ];

    if stats.failed > 0 {
        segments.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        segments.push(Segment::new(
            text::agent::group_failed_label(stats.failed),
            style::agent_fail(),
        ));
    }
    if stats.interrupted > 0 {
        segments.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        segments.push(Segment::new(
            text::agent::group_interrupted_label(stats.interrupted),
            style::agent_warn(),
        ));
    }
    if stats.cancelled > 0 {
        segments.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        segments.push(Segment::new(
            text::agent::group_cancelled_label(stats.cancelled),
            style::muted(),
        ));
    }

    segments
}

/// 按逐字符 `ch.width()` 累计分段总列宽，与 `fit_single_line` 及 `Grid::put_clipped` 保持 1:1 一致。
fn segments_char_cols(segments: &[Segment]) -> usize {
    segments
        .iter()
        .flat_map(|seg| seg.text.chars())
        .map(|ch| ch.width().unwrap_or(0))
        .sum()
}

/// 严格单行宽裁切：超出 `width` 时按显示列边界保留前缀并补 `…`，绝不折行或切半个宽字符。
fn fit_single_line(segments: Vec<Segment>, width: u16) -> Vec<Segment> {
    let limit = usize::from(width);
    if limit == 0 {
        return Vec::new();
    }
    if segments_char_cols(&segments) <= limit {
        return segments;
    }
    if limit == 1 {
        return vec![Segment::new(text::agent::SUMMARY_ELLIPSIS, style::muted())];
    }

    let budget = limit.saturating_sub(1);
    let mut out = Vec::new();
    let mut used = 0usize;
    'outer: for segment in segments {
        let mut buf = String::new();
        for ch in segment.text.chars() {
            let ch_width = ch.width().unwrap_or(0);
            if used.saturating_add(ch_width) > budget {
                if !buf.is_empty() {
                    out.push(Segment::new(buf, segment.style));
                }
                break 'outer;
            }
            buf.push(ch);
            used = used.saturating_add(ch_width);
        }
        if !buf.is_empty() {
            out.push(Segment::new(buf, segment.style));
        }
    }
    out.push(Segment::new(text::agent::SUMMARY_ELLIPSIS, style::muted()));
    out
}

/// 计算单行裁切后的实际文字显示列区间 `(0, cols)`，供点击命中仅覆盖文字区。
pub(crate) fn header_cols(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = build_segments(source, message_index, first_step, count, expanded, false);
    let fitted = fit_single_line(segments, width);
    let cols = u16::try_from(segments_char_cols(&fitted))
        .unwrap_or(u16::MAX)
        .min(width);
    (cols > 0).then_some((0, cols))
}

/// 在历史网格中绘制 1 行工具摘要头并推进 `row_index`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_header(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = build_segments(source, message_index, first_step, count, expanded, true);
        let fitted = fit_single_line(segments, rect.width);
        put_segments(grid, rect.x, y, rect.width, &fitted);
    }
    *row_index += 1;
}

#[cfg(test)]
mod tests;
