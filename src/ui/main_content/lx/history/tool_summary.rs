//! Claude Code 风格的过程步骤折叠摘要：
//! 扫描相邻可折叠步骤（探索/执行工具 + 夹在中间的未展开思考）、
//! 聚合统计、英文摘要构造与最多 3 行安全折行绘制（末尾异常状态保底不省略）。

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

/// 判断 shell 工具（`exec_command` / `write_stdin`）对应的后台/前台进程是否仍在运行。
///
/// 不改变 [`effective_status`] 的已完成颜色冻结不变量，仅用于折叠摘要文案与缓存指纹：
/// 当后台进程尚未退出（`ProcessStateView::Running`）时，摘要保持 `Running N shell commands…`。
pub(super) fn is_shell_process_running(call: &ToolCallView) -> bool {
    if !matches!(call.name.as_str(), "exec_command" | "write_stdin") {
        return false;
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::Command(view)) => view.state.is_running(),
        Some(ToolDetailView::Interaction(view)) => view.state.is_running(),
        _ => false,
    }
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

/// 运行中大折叠组的实时 Hint 最大字符列宽。
const LIVE_HINT_MAX_COLS: usize = 28;

/// 运行中大折叠组的当前活跃工具提示归属段。
#[derive(Debug, Clone, PartialEq, Eq)]
enum LiveHintTarget {
    Explore,
    Shell,
    Mcp(String),
    Other(String),
}

/// 运行中大折叠组的当前活跃工具简短提示。
#[derive(Debug, Clone, PartialEq, Eq)]
struct LiveHint {
    target: LiveHintTarget,
    /// 已单行净化并按列宽预截断的简短提示（不含外层括号）。
    preview: String,
}

/// 提取路径末两段（或基名），用于运行态实时 Hint（如 `src/ui/lx/selection.rs` → `lx/selection.rs`）。
fn short_path_tail(path: &str) -> String {
    let cleaned = single_line(path, 160);
    let trimmed = cleaned.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return String::new();
    }
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    match parts.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [.., parent, leaf] => format!("{parent}/{leaf}"),
    }
}

/// 提取 MCP 工具的短工具名（不含 server 前缀）。
fn mcp_short_tool_name(call: &ToolCallView) -> String {
    if let Some(ToolDetailView::Mcp(view)) = call.detail.as_deref() {
        let tool = single_line(&view.tool, LIVE_HINT_MAX_COLS);
        if !tool.is_empty() {
            return tool;
        }
    }
    if let Some((_, tool)) = crate::mcp::naming::split_qualified(&call.name) {
        let tool = single_line(tool, LIVE_HINT_MAX_COLS);
        if !tool.is_empty() {
            return tool;
        }
    }
    single_line(&call.name, LIVE_HINT_MAX_COLS)
}

/// 提取运行中可折叠工具的实时上下文提示（纯函数，零 IO、零 `unwrap`）。
fn extract_live_hint(call: &ToolCallView) -> Option<LiveHint> {
    let raw = match call.name.as_str() {
        "read" => call
            .summary
            .as_deref()
            .and_then(|summary| summary.path.as_deref())
            .map(short_path_tail)
            .filter(|s| !s.is_empty())?,
        "search" | "glob" => {
            let pattern = call
                .summary
                .as_deref()
                .and_then(|summary| summary.pattern.as_deref())?;
            let cleaned = single_line(pattern, LIVE_HINT_MAX_COLS);
            if cleaned.is_empty() {
                return None;
            }
            format!("\"{cleaned}\"")
        }
        "web_search" => {
            let query = match call.detail.as_deref() {
                Some(ToolDetailView::WebSearch(view)) => view.queries.first().map(String::as_str),
                _ => None,
            }
            .or_else(|| {
                call.summary
                    .as_deref()
                    .and_then(|summary| summary.pattern.as_deref())
            })?;
            let cleaned = single_line(query, LIVE_HINT_MAX_COLS);
            if cleaned.is_empty() {
                return None;
            }
            format!("\"{cleaned}\"")
        }
        "exec_command" | "write_stdin" => {
            let cmd = match call.detail.as_deref() {
                Some(ToolDetailView::Command(view)) => Some(view.command.as_str()),
                Some(ToolDetailView::Interaction(view)) => Some(view.command.as_str()),
                _ => None,
            }?;
            let cleaned = single_line(cmd, LIVE_HINT_MAX_COLS);
            if cleaned.is_empty() {
                return None;
            }
            format!("$ {cleaned}")
        }
        name if crate::mcp::is_mcp_or_resource_tool(name) => {
            let tool = mcp_short_tool_name(call);
            if tool.is_empty() {
                return None;
            }
            tool
        }
        _ => return None,
    };
    let preview = text::ellipsize_width(&raw, LIVE_HINT_MAX_COLS);
    if preview.is_empty() {
        return None;
    }
    let target = match call.name.as_str() {
        "read" | "search" | "glob" | "web_search" | "curr_time" => LiveHintTarget::Explore,
        "exec_command" | "write_stdin" => LiveHintTarget::Shell,
        name if crate::mcp::is_mcp_or_resource_tool(name) => {
            LiveHintTarget::Mcp(mcp_server_name(call))
        }
        _ => LiveHintTarget::Other(single_line(&call.name, TEXT_SAMPLE_CHARS)),
    };
    Some(LiveHint { target, preview })
}

/// 供块缓存指纹调用：提取运行中工具的实时 Hint 预览文本。
pub(super) fn live_hint_preview(call: &ToolCallView) -> Option<String> {
    extract_live_hint(call).map(|hint| hint.preview)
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
    hook_count: usize,
    failed: usize,
    interrupted: usize,
    cancelled: usize,
    /// 组内最后一个处于运行态的工具目标提示；全部完成后自动为 None。
    active_hint: Option<LiveHint>,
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
                stats.hook_count += message
                    .visible_tool_hooks(&call.call_id)
                    .into_iter()
                    .filter(|event| !event.is_anomalous())
                    .count();
                let status = effective_status(call);
                let is_running = matches!(
                    status,
                    ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
                );
                let shell_running = is_shell_process_running(call);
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
                    "search" | "glob" => {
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
                        stats.shell_running |= is_running || shell_running;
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
                if (is_running || shell_running)
                    && let Some(hint) = extract_live_hint(call)
                {
                    stats.active_hint = Some(hint);
                }
            }
            AssistantStepView::Hook { event, .. }
                if event.visible
                    && !event.is_anomalous()
                    && !message.is_attached_tool_hook(event) =>
            {
                stats.hook_count += 1;
            }
            _ => {}
        }
    }

    stats
}

/// 计算大折叠左侧箭头前缀与样式：
/// - 字形恒定为 `» `（折叠态）或 `« `（展开态），永不切换为单尖括号；
/// - 静态 / 完成 / 动画冻结：压暗 `style::muted()`；
/// - 运行中且动画推进中：复用 `STEP_BREATH_TICKS` 节拍，仅在亮粗与压暗间颜色闪烁。
fn summary_prefix(
    expanded: bool,
    running: bool,
    loading_frame: usize,
    animating: bool,
) -> (&'static str, Style) {
    let glyph = if expanded {
        text::agent::SUMMARY_EXPANDED_PREFIX
    } else {
        text::agent::SUMMARY_COLLAPSED_PREFIX
    };
    let style = if running
        && animating
        && (loading_frame / text::agent::STEP_BREATH_TICKS).is_multiple_of(2)
    {
        style::chat_step_mark_running_body()
    } else {
        style::muted()
    };
    (glyph, style)
}

/// 大折叠摘要头最多展示行数。
pub(crate) const MAX_SUMMARY_LINES: usize = 3;
/// 第 2、3 行的悬挂缩进列数（与第 1 行 `» ` / `« ` 宽度对齐）。
const CONTINUATION_INDENT: u16 = 2;

/// 排版后的一行摘要：左缩进列数 + 该行带样式分段（总宽度 <= width）。
#[derive(Debug, Clone, PartialEq, Eq)]
struct SummaryLine {
    indent: u16,
    segments: Vec<Segment>,
}

impl SummaryLine {
    /// 该行实际文字覆盖的列区间 `(start_col, end_col)`（左闭右开）；空行返回 `None`。
    fn cols(&self, width: u16) -> Option<(u16, u16)> {
        let text_w = u16::try_from(segments_char_cols(&self.segments)).unwrap_or(u16::MAX);
        if text_w == 0 {
            return None;
        }
        let start = self.indent.min(width);
        let end = start.saturating_add(text_w).min(width);
        (end > start).then_some((start, end))
    }
}

/// 摘要头的逻辑拆分：2 列前缀 + 带 Hint 正文 + 无 Hint 回退正文 + 末尾异常状态后缀。
struct SummaryParts {
    prefix: Segment,
    body: String,
    body_no_hint: String,
    tail: Vec<Segment>,
}

/// 按语义段（Thought · Explore · Shell · MCP · Other）拼装摘要正文。
fn compose_summary_body(stats: &SummaryStats, hint: Option<&LiveHint>) -> Option<String> {
    let mut sections = Vec::new();
    if stats.thought_count > 0 {
        sections.push(text::agent::summary_thought_label(
            stats.thought_running,
            stats.thought_duration_ms,
        ));
    }
    if let Some(mut explore) = text::agent::summary_explore_label(
        stats.read_count,
        stats.read_running,
        stats.search_count,
        stats.search_running,
        stats.web_search_count,
        stats.web_search_running,
        stats.curr_time_count,
        stats.curr_time_running,
    ) {
        if let Some(h) = hint
            && h.target == LiveHintTarget::Explore
        {
            explore.push_str(" (");
            explore.push_str(&h.preview);
            explore.push(')');
        }
        sections.push(explore);
    }
    if stats.shell_count > 0 {
        let mut shell = text::agent::summary_shell_label(stats.shell_count, stats.shell_running);
        if let Some(h) = hint
            && h.target == LiveHintTarget::Shell
        {
            shell.push_str(" (");
            shell.push_str(&h.preview);
            shell.push(')');
        }
        sections.push(shell);
    }
    for (server, n, running) in &stats.mcp_servers {
        let mut mcp = text::agent::summary_mcp_label(server, *n, *running);
        if let Some(h) = hint
            && matches!(&h.target, LiveHintTarget::Mcp(target) if target == server)
        {
            mcp.push_str(" (");
            mcp.push_str(&h.preview);
            mcp.push(')');
        }
        sections.push(mcp);
    }
    for (name, n, running) in &stats.other_tools {
        let mut tool = text::agent::summary_tool_label(name, *n, *running);
        if let Some(h) = hint
            && matches!(&h.target, LiveHintTarget::Other(target) if target == name)
        {
            tool.push_str(" (");
            tool.push_str(&h.preview);
            tool.push(')');
        }
        sections.push(tool);
    }

    if sections.is_empty() {
        return None;
    }

    let running = stats.any_running();
    let mut body =
        text::agent::capitalize_ascii_sentence(&sections.join(text::agent::SUMMARY_SECTION_SEP));
    if stats.hook_count > 0 {
        body.push_str(text::LX_CHAT_TOOL_STATUS_SEP);
        body.push_str(&text::hooks::summary_hooks_label(stats.hook_count));
    }
    if running {
        body.push_str(text::agent::SUMMARY_ELLIPSIS);
    }
    Some(body)
}

/// 拆分构造摘要的逻辑部分：2 列前缀 + 压暗正文（含/不含实时 Hint）+ 末尾异常状态后缀。
fn build_parts(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    animated: bool,
) -> Option<SummaryParts> {
    let stats = collect_stats(source, message_index, first_step, count);
    let running = stats.any_running();
    let active_hint = running.then_some(stats.active_hint.as_ref()).flatten();
    let body_no_hint = compose_summary_body(&stats, None)?;
    let body = if active_hint.is_some() {
        compose_summary_body(&stats, active_hint).unwrap_or_else(|| body_no_hint.clone())
    } else {
        body_no_hint.clone()
    };

    let (prefix, prefix_style) = summary_prefix(
        expanded,
        running,
        source.chat.loading_frame,
        animated && source.animating,
    );
    let mut tail = Vec::new();
    if stats.failed > 0 {
        tail.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        tail.push(Segment::new(
            text::agent::group_failed_label(stats.failed),
            style::agent_fail(),
        ));
    }
    if stats.interrupted > 0 {
        tail.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        tail.push(Segment::new(
            text::agent::group_interrupted_label(stats.interrupted),
            style::agent_warn(),
        ));
    }
    if stats.cancelled > 0 {
        tail.push(Segment::new(text::LX_CHAT_TOOL_STATUS_SEP, style::muted()));
        tail.push(Segment::new(
            text::agent::group_cancelled_label(stats.cancelled),
            style::muted(),
        ));
    }

    Some(SummaryParts {
        prefix: Segment::new(prefix, prefix_style),
        body,
        body_no_hint,
        tail,
    })
}

/// 构造摘要行分段（未裁切宽度）：2 列折叠/展开前缀 + 压暗摘要正文 + 异常语义后缀。
#[cfg(test)]
fn build_segments(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    animated: bool,
) -> Vec<Segment> {
    let Some(parts) = build_parts(source, message_index, first_step, count, expanded, animated)
    else {
        return Vec::new();
    };
    let mut segments = Vec::with_capacity(2 + parts.tail.len());
    segments.push(parts.prefix);
    segments.push(Segment::new(parts.body, style::muted()));
    segments.extend(parts.tail);
    segments
}

/// 按逐字符 `ch.width()` 累计分段总列宽，与 `Grid::put_clipped` 保持 1:1 一致。
fn segments_char_cols(segments: &[Segment]) -> usize {
    segments
        .iter()
        .flat_map(|seg| seg.text.chars())
        .map(|ch| ch.width().unwrap_or(0))
        .sum()
}

/// 合并相邻同样式分段，减少网格写入与测试对比噪声。
fn coalesce_segments(segments: Vec<Segment>) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::with_capacity(segments.len());
    for seg in segments {
        if seg.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.style == seg.style
            && last.link == seg.link
        {
            last.text.push_str(&seg.text);
        } else {
            out.push(seg);
        }
    }
    out
}

/// 极窄退化单行裁切（`width <= CONTINUATION_INDENT`）：保留前缀并补 `…`，绝不切半个宽字符。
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
    coalesce_segments(out)
}

/// 折行原子：词或不可拆散的状态后缀单元（如 `· 2 failed`）。
#[derive(Debug, Clone)]
struct WrapAtom {
    segments: Vec<Segment>,
}

fn tokenize_body(body: &str) -> Vec<WrapAtom> {
    body.split(' ')
        .filter(|word| !word.is_empty())
        .map(|word| WrapAtom {
            segments: vec![Segment::new(word, style::muted())],
        })
        .collect()
}

/// 将异常后缀列表（成对的 `(" · ", muted) + ("N failed", style)`）转为原子列表：
/// 每个后缀去掉最前导空格，行内拼接时自动补单空格，换到新行时直接以 `· N failed` 顶齐。
fn tokenize_tail(tail: &[Segment]) -> Vec<WrapAtom> {
    let mut atoms = Vec::new();
    let mut iter = tail.iter();
    while let Some(sep) = iter.next() {
        let sep_trimmed = sep.text.trim_start_matches(' ');
        let mut segs = Vec::new();
        if !sep_trimmed.is_empty() {
            segs.push(Segment::new(sep_trimmed, sep.style));
        }
        if let Some(label) = iter.next() {
            segs.push(label.clone());
        }
        if !segs.is_empty() {
            atoms.push(WrapAtom { segments: segs });
        }
    }
    atoms
}

/// 将原子列表用单空格拼成单行分段（供末尾状态保底直接拼接）。
fn flatten_atoms(atoms: &[WrapAtom]) -> Vec<Segment> {
    let mut out = Vec::new();
    for (idx, atom) in atoms.iter().enumerate() {
        if idx > 0 {
            out.push(Segment::new(" ", style::muted()));
        }
        out.extend(atom.segments.iter().cloned());
    }
    coalesce_segments(out)
}

/// 按字符显示宽度将超宽单原子硬切到多行，绝不半写宽字符、不丢弃双宽字符或死循环。
fn push_oversized_segments(
    lines: &mut Vec<Vec<Segment>>,
    curr: &mut Vec<Segment>,
    used: &mut usize,
    segments: &[Segment],
    line_width: usize,
) {
    if line_width == 0 {
        return;
    }
    for seg in segments {
        let mut buf = String::new();
        for ch in seg.text.chars() {
            let ch_w = ch.width().unwrap_or(0);
            if ch_w == 0 {
                // 不在空行开头孤立收集零宽字符，防止产生无可见列的空行。
                if *used > 0 || !buf.is_empty() {
                    buf.push(ch);
                }
                continue;
            }
            if ch_w > line_width {
                if *used > 0 {
                    if !buf.is_empty() {
                        curr.push(Segment::new(std::mem::take(&mut buf), seg.style));
                    }
                    lines.push(coalesce_segments(std::mem::take(curr)));
                    *used = 0;
                }
                curr.push(Segment::new(text::agent::SUMMARY_ELLIPSIS, seg.style));
                *used = 1;
                continue;
            }
            if *used + ch_w > line_width && *used > 0 {
                if !buf.is_empty() {
                    curr.push(Segment::new(std::mem::take(&mut buf), seg.style));
                }
                lines.push(coalesce_segments(std::mem::take(curr)));
                *used = 0;
            }
            buf.push(ch);
            *used += ch_w;
        }
        if !buf.is_empty() {
            curr.push(Segment::new(buf, seg.style));
        }
    }
}

/// 按词/后缀边界贪心折行（单行宽 `line_width >= 1`）。
fn wrap_atoms(atoms: &[WrapAtom], line_width: usize) -> Vec<Vec<Segment>> {
    if atoms.is_empty() || line_width == 0 {
        return Vec::new();
    }
    let mut lines: Vec<Vec<Segment>> = Vec::new();
    let mut curr: Vec<Segment> = Vec::new();
    let mut used = 0usize;

    for atom in atoms {
        let atom_w = segments_char_cols(&atom.segments);
        if used == 0 {
            if atom_w <= line_width {
                curr.extend(atom.segments.iter().cloned());
                used = atom_w;
            } else {
                push_oversized_segments(
                    &mut lines,
                    &mut curr,
                    &mut used,
                    &atom.segments,
                    line_width,
                );
            }
        } else if used + 1 + atom_w <= line_width {
            curr.push(Segment::new(" ", style::muted()));
            curr.extend(atom.segments.iter().cloned());
            used += 1 + atom_w;
        } else {
            lines.push(coalesce_segments(std::mem::take(&mut curr)));
            used = 0;
            if atom_w <= line_width {
                curr.extend(atom.segments.iter().cloned());
                used = atom_w;
            } else {
                push_oversized_segments(
                    &mut lines,
                    &mut curr,
                    &mut used,
                    &atom.segments,
                    line_width,
                );
            }
        }
    }
    if segments_char_cols(&curr) > 0 {
        lines.push(coalesce_segments(curr));
    }
    lines
}

/// 将多行纯文本分段按单空格重新拼接为字符串（供末行截断）。
fn join_lines_text(lines: &[Vec<Segment>]) -> String {
    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 && !out.is_empty() {
            out.push(' ');
        }
        for seg in line {
            out.push_str(&seg.text);
        }
    }
    out
}

/// 在 `max_cols` 列内截断正文并补尾部 `…`（已放下时原样返回；去尾随空格/逗号/ZWJ，避免重复 `……` 与切半宽字符）。
fn truncate_text_with_ellipsis(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    let text_cols: usize = text.chars().map(|ch| ch.width().unwrap_or(0)).sum();
    if text_cols <= max_cols {
        return text.to_string();
    }
    if max_cols == 1 {
        return text::agent::SUMMARY_ELLIPSIS.to_string();
    }
    let budget = max_cols.saturating_sub(1);
    let mut buf = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let ch_w = ch.width().unwrap_or(0);
        if used.saturating_add(ch_w) > budget {
            break;
        }
        buf.push(ch);
        used = used.saturating_add(ch_w);
    }
    let trimmed = buf.trim_end_matches([' ', ',', '\u{200d}']);
    if trimmed.ends_with(text::agent::SUMMARY_ELLIPSIS) {
        trimmed.to_string()
    } else {
        format!("{trimmed}{}", text::agent::SUMMARY_ELLIPSIS)
    }
}

/// 给折行结果装配前缀与 2 列悬挂缩进。
fn assemble_summary_lines(prefix: Segment, body_lines: Vec<Vec<Segment>>) -> Vec<SummaryLine> {
    if body_lines.is_empty() {
        return vec![SummaryLine {
            indent: 0,
            segments: vec![prefix],
        }];
    }
    body_lines
        .into_iter()
        .enumerate()
        .map(|(idx, line)| {
            if idx == 0 {
                let mut segs = Vec::with_capacity(1 + line.len());
                segs.push(prefix.clone());
                segs.extend(line);
                SummaryLine {
                    indent: 0,
                    segments: coalesce_segments(segs),
                }
            } else {
                SummaryLine {
                    indent: CONTINUATION_INDENT,
                    segments: coalesce_segments(line),
                }
            }
        })
        .collect()
}

/// 将大折叠摘要排版为 1..=3 行：
/// - 3 行以内完整显示，绝不省略；
/// - 超过 3 行时，若有异常状态后缀（`failed`/`interrupted`/`cancelled`），保底完整保留在末尾，
///   仅截断前置正文并补 `…`；
/// - 第 2、3 行采用 2 列悬挂缩进，对齐第 1 行正文起点。
fn wrap_summary(prefix: Segment, body: &str, tail: Vec<Segment>, width: u16) -> Vec<SummaryLine> {
    let total_width = usize::from(width);
    if total_width == 0 {
        return Vec::new();
    }
    let indent = usize::from(CONTINUATION_INDENT);
    // width <= 3 时扣除 2 列悬挂缩进后正文区不足 2 列（放不下任何双宽字符），退化为安全单行裁切。
    if total_width <= indent + 1 {
        let mut all = Vec::with_capacity(2 + tail.len());
        all.push(prefix);
        all.push(Segment::new(body, style::muted()));
        all.extend(tail);
        let fitted = fit_single_line(all, width);
        return if fitted.is_empty() {
            Vec::new()
        } else {
            vec![SummaryLine {
                indent: 0,
                segments: fitted,
            }]
        };
    }

    let body_width = total_width - indent;
    let body_atoms = tokenize_body(body);
    let tail_atoms = tokenize_tail(&tail);

    // 1. 无截断试排：3 行以内完整展示。
    let mut all_atoms = Vec::with_capacity(body_atoms.len() + tail_atoms.len());
    all_atoms.extend(body_atoms.iter().cloned());
    all_atoms.extend(tail_atoms.iter().cloned());
    let natural = wrap_atoms(&all_atoms, body_width);
    if natural.len() <= MAX_SUMMARY_LINES {
        return assemble_summary_lines(prefix, natural);
    }

    // 2. 超过 3 行且无异常后缀：保留前 2 行，第 3 行正文安全截断补 `…`。
    if tail_atoms.is_empty() {
        let mut out_lines = Vec::with_capacity(MAX_SUMMARY_LINES);
        out_lines.push(natural[0].clone());
        out_lines.push(natural[1].clone());
        let rest = join_lines_text(&natural[2..]);
        let truncated = truncate_text_with_ellipsis(&rest, body_width);
        out_lines.push(vec![Segment::new(truncated, style::muted())]);
        return assemble_summary_lines(prefix, out_lines);
    }

    // 3. 超过 3 行且存在异常后缀：先确保全部异常后缀落入 1..=3 行（窄宽时启用紧凑字符流保底），
    //    再将剩余前置空间尽可能分配给正文与 `…`。
    let mut tail_lines = wrap_atoms(&tail_atoms, body_width);
    if tail_lines.len() > MAX_SUMMARY_LINES {
        let tail_inline = flatten_atoms(&tail_atoms);
        let mut compact = Vec::new();
        let mut curr = Vec::new();
        let mut used = 0usize;
        push_oversized_segments(&mut compact, &mut curr, &mut used, &tail_inline, body_width);
        if segments_char_cols(&curr) > 0 {
            compact.push(coalesce_segments(curr));
        }
        if compact.len() <= MAX_SUMMARY_LINES {
            tail_lines = compact;
        } else {
            // 物理上 3 * body_width 也装不下全部后缀：前 2 行保留，第 3 行安全截断补 `…`。
            let mut fitted = Vec::with_capacity(MAX_SUMMARY_LINES);
            fitted.extend(compact.iter().take(MAX_SUMMARY_LINES - 1).cloned());
            let mut rest_segs = Vec::new();
            for segs in &compact[MAX_SUMMARY_LINES - 1..] {
                rest_segs.extend(segs.iter().cloned());
            }
            fitted.push(fit_single_line(
                coalesce_segments(rest_segs),
                u16::try_from(body_width).unwrap_or(u16::MAX),
            ));
            return assemble_summary_lines(prefix, fitted);
        }
    }

    let body_lines = wrap_atoms(&body_atoms, body_width);
    let first_tail = &tail_lines[0];
    let first_tail_w = segments_char_cols(first_tail);
    let tail_rest = &tail_lines[1..];
    let head_slots = MAX_SUMMARY_LINES - tail_rest.len();
    let mut out_lines = Vec::with_capacity(MAX_SUMMARY_LINES);

    if body_width > first_tail_w.saturating_add(1) {
        // `first_tail` 所在行左侧可容纳截断正文（至少 1 列 `…`）+ 单空格。
        let inline_budget = body_width - first_tail_w - 1;
        let full_body_rows = head_slots.saturating_sub(1);
        for line in body_lines.iter().take(full_body_rows) {
            out_lines.push(line.clone());
        }
        let rest = if body_lines.len() > full_body_rows {
            join_lines_text(&body_lines[full_body_rows..])
        } else {
            String::new()
        };
        let mut shared = Vec::new();
        if !rest.is_empty() {
            let truncated = truncate_text_with_ellipsis(&rest, inline_budget);
            shared.push(Segment::new(truncated, style::muted()));
            shared.push(Segment::new(" ", style::muted()));
        }
        shared.extend(first_tail.iter().cloned());
        out_lines.push(coalesce_segments(shared));
        out_lines.extend(tail_rest.iter().cloned());
    } else {
        // `first_tail` 几乎占满整行：后缀独占底部行，上方剩余槽位给截断正文。
        let body_slots = MAX_SUMMARY_LINES.saturating_sub(tail_lines.len());
        if body_slots > 0 && !body_lines.is_empty() {
            let full_body_rows = body_slots.saturating_sub(1);
            for line in body_lines.iter().take(full_body_rows) {
                out_lines.push(line.clone());
            }
            if full_body_rows < body_lines.len() {
                let rest = join_lines_text(&body_lines[full_body_rows..]);
                let truncated = truncate_text_with_ellipsis(&rest, body_width);
                out_lines.push(vec![Segment::new(truncated, style::muted())]);
            }
        }
        out_lines.extend(tail_lines);
    }

    assemble_summary_lines(prefix, out_lines)
}

/// 判定带实时 Hint 的正文是否能在 3 行内完整容纳（无需截断）。
fn fits_within_summary_lines(body: &str, tail: &[Segment], width: u16) -> bool {
    let total_width = usize::from(width);
    let indent = usize::from(CONTINUATION_INDENT);
    if total_width <= indent + 1 {
        return false;
    }
    let body_width = total_width - indent;
    let body_atoms = tokenize_body(body);
    let tail_atoms = tokenize_tail(tail);
    let mut all_atoms = Vec::with_capacity(body_atoms.len() + tail_atoms.len());
    all_atoms.extend(body_atoms);
    all_atoms.extend(tail_atoms);
    wrap_atoms(&all_atoms, body_width).len() <= MAX_SUMMARY_LINES
}

/// 唯一排版入口：供行数、每行命中区间与绘制共享，保证 1:1 同源。
fn layout_header_lines(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    animated: bool,
    width: u16,
) -> Vec<SummaryLine> {
    let Some(parts) = build_parts(source, message_index, first_step, count, expanded, animated)
    else {
        return Vec::new();
    };
    // 超出 3 行预算时优先丢弃实时 Hint，保留核心计数与异常后缀。
    let chosen_body = if parts.body != parts.body_no_hint
        && !fits_within_summary_lines(&parts.body, &parts.tail, width)
    {
        &parts.body_no_hint
    } else {
        &parts.body
    };
    wrap_summary(parts.prefix, chosen_body, parts.tail, width)
}

/// 计算摘要头逐行实际文字显示列区间（0..=3 行），供快照行数与点击命中仅覆盖文字区。
pub(crate) fn header_row_cols(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    expanded: bool,
    width: u16,
) -> Vec<Option<(u16, u16)>> {
    layout_header_lines(
        source,
        message_index,
        first_step,
        count,
        expanded,
        false,
        width,
    )
    .into_iter()
    .map(|line| line.cols(width))
    .collect()
}

/// 在历史网格中绘制 1..=3 行工具摘要头并推进 `row_index`（推进行数与 [`header_row_cols`] 严格相等）。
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
    let lines = layout_header_lines(
        source,
        message_index,
        first_step,
        count,
        expanded,
        true,
        rect.width,
    );
    for (idx, line) in lines.into_iter().enumerate() {
        if let Some(y) = visible_row(rect, scroll, *row_index) {
            let x = rect.x.saturating_add(line.indent);
            let avail = rect.width.saturating_sub(line.indent);
            if avail > 0 {
                put_segments(grid, x, y, avail, &line.segments);
                let min_x = if idx == 0 {
                    rect.x.saturating_add(CONTINUATION_INDENT)
                } else {
                    x
                };
                let soft_wrap = if idx == 0 {
                    crate::ui::markdown_render::SoftWrapJoin::None
                } else {
                    crate::ui::markdown_render::SoftWrapJoin::Space
                };
                grid.set_row_content_min(y, min_x, soft_wrap);
            }
        }
        *row_index += 1;
    }
}

/// 构造置顶大折叠头的强制单行段序列：以 `« ` 起头（运行中带呼吸色），
/// 超宽时优先保留末尾异常后缀（`· N failed` / `interrupted` / `cancelled`），仅裁切正文并补 `…`。
pub(super) fn sticky_single_line_segments(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    width: u16,
    animated: bool,
) -> Vec<Segment> {
    let limit = usize::from(width);
    if limit == 0 {
        return Vec::new();
    }
    let Some(parts) = build_parts(source, message_index, first_step, count, true, animated) else {
        return Vec::new();
    };
    let assemble = |body: &str| {
        let mut segs = Vec::with_capacity(2 + parts.tail.len());
        segs.push(parts.prefix.clone());
        if !body.is_empty() {
            segs.push(Segment::new(body, style::muted()));
        }
        segs.extend(parts.tail.iter().cloned());
        coalesce_segments(segs)
    };
    let full = assemble(&parts.body);
    if segments_char_cols(&full) <= limit {
        return full;
    }

    // 超宽时优先回退到不含实时 Hint 的核心摘要，避免 Hint 挤掉主计数或异常后缀。
    let fallback_body = if parts.body != parts.body_no_hint {
        let no_hint = assemble(&parts.body_no_hint);
        if segments_char_cols(&no_hint) <= limit {
            return no_hint;
        }
        &parts.body_no_hint
    } else {
        &parts.body
    };

    let prefix_w = segments_char_cols(std::slice::from_ref(&parts.prefix));
    let tail_w = segments_char_cols(&parts.tail);
    // 优先保留完整异常后缀（如 ` · 2 failed`），只截断正文并在正文尾部补 `…`。
    if !parts.tail.is_empty() && prefix_w.saturating_add(tail_w).saturating_add(1) <= limit {
        let body_budget = limit.saturating_sub(prefix_w).saturating_sub(tail_w);
        let mut out = Vec::with_capacity(2 + parts.tail.len());
        out.push(parts.prefix);
        if body_budget > 0 {
            let truncated = truncate_text_with_ellipsis(fallback_body, body_budget);
            if !truncated.is_empty() {
                out.push(Segment::new(truncated, style::muted()));
            }
        }
        out.extend(parts.tail);
        return coalesce_segments(out);
    }

    fit_single_line(assemble(fallback_body), width)
}

/// 置顶大折叠头单行实际文字显示列宽（供点击命中仅覆盖文字区，避免点行尾空白误收起）。
pub(crate) fn sticky_single_line_cols(
    source: HistorySource<'_>,
    message_index: usize,
    first_step: usize,
    count: usize,
    width: u16,
) -> u16 {
    let segments =
        sticky_single_line_segments(source, message_index, first_step, count, width, false);
    u16::try_from(segments_char_cols(&segments))
        .unwrap_or(width)
        .min(width)
}

#[cfg(test)]
mod tests;
