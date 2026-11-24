//! Claude Code 风格的过程步骤单行折叠摘要：
//! 扫描相邻可折叠步骤（探索/执行工具 + 夹在中间的未展开思考）、
//! 聚合统计、英文摘要构造与单行安全绘制。

use ratatui::layout::Rect;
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
    /// 组结束下标（不含；保证止于最后一个可折叠工具之后，不倒吸尾部思考块）。
    pub(crate) end: usize,
    /// 组内首个可折叠工具的步骤下标（不随前导 `Reasoning` 进出而变化）。
    pub(crate) anchor_step: usize,
    /// 组内首个可折叠工具的 `call_id`（全局稳定的展开状态锚点）。
    pub(crate) anchor_call_id: String,
    /// 当前是否处于用户展开态。
    pub(crate) expanded: bool,
}

/// 判断工具是否纳入单行折叠摘要组。
///
/// 排除直接面向用户审阅或交互的步骤（代码编辑、提问、计划、子 agent 控制）；
/// 探索、命令执行、MCP 及未知工具一律纳入。
pub(crate) fn is_collapsible_tool(call: &ToolCallView) -> bool {
    !matches!(
        call.name.as_str(),
        "edit"
            | "write"
            | "ask"
            | "update_plan"
            | "spawn_agent"
            | "send_input"
            | "interrupt_agent"
            | "resume_agent"
            | "wait_agent"
            | "close_agent"
            | "list_agents"
            | "cancel_agent_input"
    )
}

/// 从 `start` 位置扫描一段摘要组；若该位置不构成摘要组则返回 `None`。
pub(crate) fn scan_group(
    source: HistorySource<'_>,
    message_index: usize,
    message: &ChatMessageView,
    start: usize,
) -> Option<SummaryGroup> {
    if message.role == "user" {
        return None;
    }
    let steps = &message.steps;
    let first_step = steps.get(start)?;

    // 1. 寻找首个可折叠工具，确定组锚点与展开态。
    let first_tool_index = match first_step {
        AssistantStepView::Tool { call, .. } if is_collapsible_tool(call) => start,
        AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
            let mut probe = start;
            while let Some(AssistantStepView::Part { part, .. }) = steps.get(probe) {
                if part.kind != PartKind::Reasoning {
                    break;
                }
                probe += 1;
            }
            match steps.get(probe) {
                Some(AssistantStepView::Tool { call, .. }) if is_collapsible_tool(call) => probe,
                _ => return None,
            }
        }
        _ => return None,
    };

    let AssistantStepView::Tool {
        call: anchor_call, ..
    } = &steps[first_tool_index]
    else {
        return None;
    };
    let anchor_call_id = anchor_call.call_id.clone();
    let expanded = source
        .chat
        .summary_is_expanded(&message.id, &anchor_call_id);

    // 2. 折叠态下，前导区间若包含用户手动展开的思考块，则该思考块留在组外，
    //    此处返回 None 让调用方先按独立块输出，待越过该思考块后再与工具成组。
    if !expanded
        && (start..first_tool_index).any(|idx| source.chat.reasoning_expanded(message_index, idx))
    {
        return None;
    }

    // 3. 向右扩张：吸收所有相邻可折叠工具，以及工具之间允许吸收的思考块；
    //    不倒吸最后一个工具之后的尾随思考块。
    let mut last_tool_end = first_tool_index + 1;
    let mut cursor = last_tool_end;
    while let Some(step) = steps.get(cursor) {
        match step {
            AssistantStepView::Tool { call, .. } if is_collapsible_tool(call) => {
                last_tool_end = cursor + 1;
                cursor += 1;
            }
            AssistantStepView::Part { part, .. } if part.kind == PartKind::Reasoning => {
                if !expanded && source.chat.reasoning_expanded(message_index, cursor) {
                    break;
                }
                cursor += 1;
            }
            _ => break,
        }
    }

    Some(SummaryGroup {
        start,
        end: last_tool_end,
        anchor_step: first_tool_index,
        anchor_call_id,
        expanded,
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

/// 构造摘要行分段（未裁切宽度）：2 列折叠/展开前缀 + 压暗摘要正文 + 异常语义后缀。
fn build_segments(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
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

    let mut body =
        text::agent::capitalize_ascii_sentence(&clauses.join(text::agent::SUMMARY_CLAUSE_SEP));
    if stats.any_running() {
        body.push_str(text::agent::SUMMARY_ELLIPSIS);
    }

    let prefix = if expanded {
        text::agent::SUMMARY_EXPANDED_PREFIX
    } else {
        text::agent::SUMMARY_COLLAPSED_PREFIX
    };
    let mut segments = vec![
        Segment::new(prefix, style::muted()),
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
    let segments = build_segments(source, message_index, first_step, count, expanded);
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
        let segments = build_segments(source, message_index, first_step, count, expanded);
        let fitted = fit_single_line(segments, rect.width);
        put_segments(grid, rect.x, y, rect.width, &fitted);
    }
    *row_index += 1;
}

#[cfg(test)]
mod tests;
