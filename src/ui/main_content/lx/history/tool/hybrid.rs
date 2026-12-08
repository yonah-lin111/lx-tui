//! `hybrid_agent` 外部 ACP Agent 工具卡片（对齐 `subagent.rs` 视觉与交互）。
//!
//! ```text
//! ■ Spawn external
//!   └─ [opencode] Survey lx-tui (opencode-go/hungerg-free)
//!
//! ■ Wait external · 1 target · all · 8s
//!   └─ [opencode] Survey lx-tui (completed)
//! ```
//!
//! - 动词由 `HybridToolDetailView.action`（或 `arguments_json` 回退）决定；
//! - 颜色严格冻结到本次 `call.status`：一旦 `spawn` 等调用结算完成，标题与方块
//!   永久保持完成态绿色，不随外部实例事后状态回写变色；
//! - `wait` / `list` 移除行内彩色 `■`，统一使用 `[provider] title (status)`；
//! - 目标行是链接，点击打开 `TaskTab::External` 并定位；
//! - `send` 折叠态附一行引号压暗预览，展开态渲染完整压暗 Markdown 指令；
//! - 展开态按需追加报告（`Report:` + 压暗 markdown 正文）。

use ratatui::layout::Rect;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::app::state::lx::hybrid::short_agent_id;
use crate::app::state::{HybridToolDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::chat::agent::WaitMode;
use crate::chat::hybrid::ExternalAgentItemView;
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, header_with_verb, muted_markdown_lines,
    put_segments, sample_markdown_source, single_line,
};

const TITLE_SEP: &str = " — ";
const WAIT_ALL_EXTERNAL: &str = "All external agents";

/// `hybrid_agent` 动作名 → 标题动词。
pub(super) fn verb_for_action(action: &str) -> &'static str {
    match action.trim() {
        "spawn" => text::VERB_TOOL_HYBRID_SPAWN,
        "send" => text::VERB_TOOL_HYBRID_SEND,
        "wait" => text::VERB_TOOL_HYBRID_WAIT,
        "interrupt" => text::VERB_TOOL_HYBRID_INTERRUPT,
        "resume" => text::VERB_TOOL_HYBRID_RESUME,
        "set_model" => text::VERB_TOOL_HYBRID_SET_MODEL,
        "close" => text::VERB_TOOL_HYBRID_CLOSE,
        "list" => text::VERB_TOOL_HYBRID_LIST,
        _ => text::VERB_TOOL_HYBRID_GENERIC,
    }
}

/// 读取工具调用对应的 `hybrid_agent` 标题动词（优先 `HybridToolDetailView`，缺失时回退解析参数 JSON）。
pub(super) fn verb_for_call(call: &ToolCallView) -> &'static str {
    action_of(call)
        .as_deref()
        .map_or(text::VERB_TOOL_HYBRID_GENERIC, verb_for_action)
}

/// 从 `ToolCallView` 提取动作名（优先 `HybridToolDetailView`，缺失时回退解析参数 JSON）。
pub(super) fn action_of(call: &ToolCallView) -> Option<String> {
    if let Some(ToolDetailView::Hybrid(view)) = call.detail.as_deref() {
        return Some(view.action.trim().to_string());
    }
    if call.arguments_json.len() <= MAX_FALLBACK_PARSE_BYTES
        && let Ok(val) = serde_json::from_str::<Value>(&call.arguments_json)
        && let Some(action) = val.get("action").and_then(Value::as_str)
    {
        return Some(action.trim().to_string());
    }
    None
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
}

fn external_identity(provider: Option<&str>, agent_id: Option<&str>) -> String {
    if let Some(provider) = clean_opt(provider) {
        return format!("[{provider}]");
    }
    if let Some(agent_id) = clean_opt(agent_id) {
        return agent_id;
    }
    text::agent::AGENTS_LABEL.to_string()
}

fn format_external_head(
    provider: Option<&str>,
    title: Option<&str>,
    agent_id: Option<&str>,
) -> String {
    let clean_provider = clean_opt(provider);
    let clean_title = clean_opt(title);
    let clean_id = clean_opt(agent_id);
    match (clean_provider, clean_title, clean_id) {
        (Some(provider), Some(title), _) => format!("[{provider}] {title}"),
        (Some(provider), None, _) => format!("[{provider}]"),
        (None, Some(title), Some(id)) => format!("{id}{TITLE_SEP}{title}"),
        (None, Some(title), None) => title,
        (None, None, Some(id)) => id,
        (None, None, None) => text::agent::AGENTS_LABEL.to_string(),
    }
}

fn non_empty_error(call: &ToolCallView, view: &HybridToolDetailView) -> Option<String> {
    if !matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        return None;
    }
    call.error
        .as_deref()
        .or(view.error.as_deref())
        .map(|err| single_line(err, TEXT_SAMPLE_CHARS))
        .filter(|err| !err.is_empty())
}

fn agent_status_suffix(status: &str, stopped_by_user: bool) -> Option<String> {
    let clean = single_line(status, TEXT_SAMPLE_CHARS);
    let normalized = clean.trim().replace(text::agent::SPAWN_ROLE_SEP, ", ");
    let label = match (normalized.is_empty(), stopped_by_user) {
        (true, false) => return None,
        (true, true) => text::agent::WAIT_STOPPED.to_string(),
        (false, false) => normalized,
        (false, true) => {
            if normalized == text::agent::WAIT_STOPPED || normalized.starts_with("stopped,") {
                normalized
            } else {
                format!("{normalized}, {}", text::agent::WAIT_STOPPED)
            }
        }
    };
    Some(format!(" ({label})"))
}

fn was_status_suffix(raw: &str) -> Option<String> {
    let clean = single_line(raw, TEXT_SAMPLE_CHARS);
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }
    let normalized = clean.replace(text::agent::SPAWN_ROLE_SEP, ", ");
    Some(format!(" (was {normalized})"))
}

fn collapse_single_line(raw: &str, limit: usize) -> String {
    raw.chars()
        .take(limit)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn instruction_preview_node(instruction: &str, width: u16, expanded: bool, in_group: bool) -> Node {
    let cols = if in_group {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX).max(1);
    let cols_usize = usize::from(body_width);
    if expanded {
        let lines = muted_markdown_lines(&sample_markdown_source(instruction), body_width);
        if !lines.is_empty() {
            return Node::block(lines);
        }
    }
    let flat = collapse_single_line(
        instruction,
        cols_usize.max(TEXT_SAMPLE_CHARS).saturating_add(1),
    );
    let inner_budget = cols_usize.saturating_sub(2);
    let quoted = if inner_budget < 2 {
        text::truncate_to_width(&format!("\"{flat}\""), cols_usize)
    } else if flat.width() <= inner_budget {
        format!("\"{flat}\"")
    } else {
        format!("\"{}\"", text::truncate_to_width(&flat, inner_budget))
    };
    Node::text(quoted, style::muted())
}

/// wait 头部展示的停止参数：范围 + 模式 + 超时时间（与 `subagent.rs` 一致）。
fn wait_condition(view: &HybridToolDetailView) -> String {
    let explicit = !view.all && !view.targets.is_empty();
    let mut parts = Vec::new();
    if explicit {
        let count = view.targets.len();
        parts.push(if count == 1 {
            text::agent::WAIT_TARGET_ONE.to_string()
        } else {
            format!("{count} {}", text::agent::WAIT_TARGETS_SUFFIX)
        });
        parts.push(view.mode.as_str().to_string());
    } else {
        parts.push(match view.mode {
            WaitMode::All => text::agent::WAIT_SCOPE_ALL.to_string(),
            WaitMode::Any => text::agent::WAIT_SCOPE_ANY.to_string(),
        });
    }
    if let Some(timeout) = view.timeout_ms {
        parts.push(timeout_label(timeout));
    } else if view.mode == WaitMode::All {
        parts.push(text::agent::WAIT_UNTIL_DONE.to_string());
    }
    if view.timed_out {
        parts.push(text::agent::WAIT_TIMED_OUT.to_string());
    }
    if view.agents.iter().any(|agent| agent.stopped_by_user) {
        parts.push(text::agent::WAIT_STOPPED.to_string());
    }
    parts.join(text::agent::SPAWN_ROLE_SEP)
}

/// wait 超时参数的短格式：`30s` / `5m` / `1h 30m`。
fn timeout_label(ms: u64) -> String {
    let seconds = ms / 1_000;
    let minutes = seconds / 60;
    let rest = seconds % 60;
    if minutes >= 60 {
        let hours = minutes / 60;
        let minutes = minutes % 60;
        if minutes == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {minutes}m")
        }
    } else if minutes > 0 && rest == 0 {
        format!("{minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {rest}s")
    } else if seconds > 0 {
        format!("{seconds}s")
    } else {
        format!("{ms}ms")
    }
}

fn find_agent<'a>(
    view: &'a HybridToolDetailView,
    target: &str,
) -> Option<&'a ExternalAgentItemView> {
    view.agents
        .iter()
        .find(|agent| agent.agent_id == target || short_agent_id(&agent.agent_id) == target)
}

/// 目标行节点：`[opencode] Survey lx-tui (completed)`，不含行内彩色 `■`。
fn target_node(view: &HybridToolDetailView, target: &str) -> (Node, String) {
    let matched = find_agent(view, target);
    match matched {
        Some(agent) => {
            let head = format_external_head(
                Some(&agent.provider),
                Some(&agent.title),
                Some(&agent.agent_id),
            );
            let mut spans = vec![Segment::new(head, style::md_read_body())];
            if let Some(suffix) = agent_status_suffix(&agent.status, agent.stopped_by_user) {
                spans.push(Segment::new(suffix, style::agent_step_detail()));
            }
            (Node::new(spans), agent.agent_id.clone())
        }
        None => (
            Node::text(
                single_line(target, TEXT_SAMPLE_CHARS),
                style::md_read_body(),
            ),
            target.to_string(),
        ),
    }
}

/// 展开态报告：`Report:` + 压暗 markdown 正文，整块一个多行节点（与 `subagent.rs` 一致）。
fn report_node(body: &str, width: u16, nested: bool) -> Node {
    let cols = if nested {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(1).max(1);
    let mut lines: Vec<Vec<Segment>> = vec![vec![Segment::new(
        text::agent::REPORT_LABEL,
        style::muted(),
    )]];
    lines.extend(muted_markdown_lines(
        &sample_markdown_source(body),
        body_width,
    ));
    Node::block(lines)
}

fn collect_reports(view: &HybridToolDetailView) -> Vec<&str> {
    if view.action == "wait" {
        let from_agents: Vec<&str> = view
            .agents
            .iter()
            .filter_map(|agent| agent.report.as_deref().filter(|r| !r.trim().is_empty()))
            .collect();
        if !from_agents.is_empty() {
            return from_agents;
        }
    }
    view.report
        .as_deref()
        .filter(|r| !r.trim().is_empty())
        .into_iter()
        .collect()
}

/// 构建结果：节点 + 立即可见的链接（节点下标 → agent_id）+ 一级节点数。
struct Built {
    nodes: Vec<Node>,
    links: Vec<(usize, String)>,
    root_nodes: usize,
}

impl Built {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            links: Vec::new(),
            root_nodes: 1,
        }
    }
}

/// 卡片节点与链接（对齐 `subagent.rs::built`）。
fn built(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> Built {
    let mut built = Built::new();
    match view.action.as_str() {
        "spawn" => {
            if let Some(err) = non_empty_error(call, view) {
                let prefix = external_identity(view.provider.as_deref(), view.agent_id.as_deref());
                built.nodes.push(Node::text(
                    format!("{prefix}{TITLE_SEP}{err}"),
                    style::md_read_body(),
                ));
            } else {
                let head = format_external_head(
                    view.provider.as_deref(),
                    view.title.as_deref(),
                    view.agent_id.as_deref(),
                );
                let mut spans = vec![Segment::new(head, style::md_read_body())];
                if let Some(model) = clean_opt(view.model.as_deref()) {
                    spans.push(Segment::new(
                        format!(" ({model})"),
                        style::agent_step_detail(),
                    ));
                }
                built.nodes.push(Node::new(spans));
            }
            if let Some(agent_id) = clean_opt(view.agent_id.as_deref()) {
                built.links.push((0, agent_id));
            }
            if expanded
                && let Some(report) = view.report.as_deref().filter(|r| !r.trim().is_empty())
            {
                built.nodes.push(report_node(report, width, in_group));
            }
        }
        "wait" => {
            let display_ids: Vec<String> = if !view.all && !view.targets.is_empty() {
                view.targets.clone()
            } else {
                view.agents
                    .iter()
                    .map(|agent| agent.agent_id.clone())
                    .collect()
            };
            if display_ids.is_empty() {
                if let Some(err) = non_empty_error(call, view) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                } else {
                    built
                        .nodes
                        .push(Node::text(WAIT_ALL_EXTERNAL, style::md_read_body()));
                }
            } else {
                for target in &display_ids {
                    let index = built.nodes.len();
                    let (node, link_id) = target_node(view, target);
                    built.nodes.push(node);
                    built.links.push((index, link_id));
                }
                if let Some(err) = non_empty_error(call, view) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                }
            }
            built.root_nodes = built.nodes.len().max(1);
            if expanded {
                for body in collect_reports(view) {
                    built.nodes.push(report_node(body, width, in_group));
                }
            }
        }
        "list" => {
            if view.agents.is_empty() {
                if let Some(err) = non_empty_error(call, view) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                } else {
                    built.nodes.push(Node::text(
                        text::LX_TASK_EXTERNAL_EMPTY,
                        style::agent_step_detail(),
                    ));
                }
            } else {
                for agent in &view.agents {
                    let index = built.nodes.len();
                    let (node, link_id) = target_node(view, &agent.agent_id);
                    built.nodes.push(node);
                    built.links.push((index, link_id));
                }
                if let Some(err) = non_empty_error(call, view) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                }
            }
            built.root_nodes = built.nodes.len().max(1);
        }
        _ => {
            // send / resume / interrupt / close / set_model：目标单行 + 可选 (was ...)/(model) 或指令预览。
            let raw_id = clean_opt(view.agent_id.as_deref());
            let target_head = format_external_head(
                view.provider.as_deref(),
                view.title.as_deref(),
                view.agent_id.as_deref(),
            );
            if let Some(err) = non_empty_error(call, view) {
                let prefix = if view.provider.is_some() {
                    external_identity(view.provider.as_deref(), view.agent_id.as_deref())
                } else {
                    target_head
                };
                let text = if prefix.is_empty() {
                    err
                } else {
                    format!("{prefix}{TITLE_SEP}{err}")
                };
                built.nodes.push(Node::text(text, style::md_read_body()));
                if let Some(agent_id) = raw_id {
                    built.links.push((0, agent_id));
                }
            } else {
                let mut spans = vec![Segment::new(target_head.clone(), style::md_read_body())];
                if matches!(view.action.as_str(), "close" | "interrupt") {
                    if let Some(suffix) = view.status.as_deref().and_then(was_status_suffix) {
                        spans.push(Segment::new(suffix, style::agent_step_detail()));
                    }
                } else if view.action == "set_model"
                    && let Some(model) = clean_opt(view.model.as_deref())
                {
                    spans.push(Segment::new(
                        format!(" ({model})"),
                        style::agent_step_detail(),
                    ));
                }
                built.nodes.push(Node::new(spans));
                if let Some(agent_id) = raw_id.as_ref() {
                    built.links.push((0, agent_id.clone()));
                }
                if view.action == "send"
                    && let Some(msg) = view
                        .message
                        .as_deref()
                        .map(str::trim)
                        .filter(|msg| !msg.is_empty())
                {
                    built
                        .nodes
                        .push(instruction_preview_node(msg, width, expanded, in_group));
                }
                if expanded {
                    if matches!(view.action.as_str(), "send" | "resume")
                        && let Some(report) =
                            view.report.as_deref().filter(|r| !r.trim().is_empty())
                    {
                        built.nodes.push(report_node(report, width, in_group));
                    } else if view.action != "send"
                        && let Some(agent_id) = raw_id
                        && agent_id != target_head
                    {
                        built.nodes.push(Node::text(
                            format!("{} {agent_id}", text::agent::AGENT_ID_LABEL),
                            style::agent_step_detail(),
                        ));
                    }
                }
            }
        }
    }
    built
}

fn layout_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> (tree::Layout, Vec<(usize, String)>, usize) {
    let in_nested = in_group && view.action != "list";
    let built = built(call, view, width, expanded, in_nested);
    let root_nodes = built.root_nodes;
    let layout = if in_nested {
        tree::layout_in_group_final(&[Section::fixed(built.nodes)], width, root_nodes, last)
    } else {
        tree::layout(&[Section::fixed(built.nodes)], width)
    };
    let links = built
        .links
        .into_iter()
        .filter_map(|(node, agent_id)| {
            layout
                .node_rows
                .get(node)
                .map(|row| (row.saturating_add(super::HEADER_ROWS), agent_id))
        })
        .collect();
    (layout, links, root_nodes)
}

/// 标题状态：仅 `wait` 在非失败/中断/取消态显示调用条件；其余全部交由 `header_with_verb` 按 `call.status` 统一着色。
pub(super) fn header_status(call: &ToolCallView, view: &HybridToolDetailView) -> Option<String> {
    match view.action.as_str() {
        "wait"
            if !matches!(
                call.status,
                ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled
            ) =>
        {
            Some(wait_condition(view))
        }
        _ => None,
    }
}

/// 卡片占用总行数（标题 + 树体）。
pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    super::HEADER_ROWS
        + layout_with_group(call, view, width, expanded, in_group, false)
            .0
            .rows
            .len()
}

/// 标题行的文字列区间（与 [`draw`] 同源；帧不影响宽度）。
pub(super) fn header_cols(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let status = header_status(call, view);
    let segments = header_with_verb(call, width, 0, true, verb_for_action(&view.action), status);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let (mut layout, _, _) = layout_with_group(call, view, width, expanded, in_group, last);
    if in_group {
        if view.action != "list" {
            tree::decorate_group_call(&mut layout.rows, call, None, width);
        } else if let Some(item_style) = tree::group_item_error_style(call) {
            tree::tint_first_node(&mut layout.rows, item_style);
        }
    }
    layout.row_cols()
}

/// 展开后行数增加即可展开（报告正文 / send 长指令 / agent_id 详情）。
pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    width > 0
        && rows_with_group(call, view, width, true, in_group)
            > rows_with_group(call, view, width, false, in_group)
}

/// 卡片内外部实例链接的（相对卡片首行偏移, agent_id）。
pub(super) fn external_agent_links_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    in_group: bool,
) -> Vec<(usize, String)> {
    if width == 0 {
        return Vec::new();
    }
    layout_with_group(call, view, width, false, in_group, false).1
}

/// 绘制独立 `hybrid_agent` 工具卡片；推进行数必须与 [`rows_with_group`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &HybridToolDetailView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    let status = header_status(call, view);
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        // wait 卡片不走呼吸动画：保留静态方块（与 `subagent.rs` 一致）。
        let header_animating = animating && view.action != "wait";
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            header_animating,
            verb_for_action(&view.action),
            status,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &layout_with_group(call, view, rect.width, expanded, false, false)
            .0
            .rows,
    );
}

/// 合并组内调用体：跳过标题，失败/中断/取消态只染首节点文字，连接符保持中性。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &HybridToolDetailView,
    _loading_frame: usize,
    expanded: bool,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let in_nested = view.action != "list";
    let (mut layout, _, _) = layout_with_group(call, view, rect.width, expanded, true, last);
    if in_nested {
        tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    } else if let Some(item_style) = tree::group_item_error_style(call) {
        tree::tint_first_node(&mut layout.rows, item_style);
    }
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
