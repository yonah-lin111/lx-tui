//! `hybrid_agent` 外部 ACP Agent 工具卡片（对齐 `subagent.rs` 视觉与交互）。
//!
//! ```text
//! ■ Spawn external · running
//!   └─ opencode · Survey lx-tui with OpenCode · opencode-go/hungerg-free
//!
//! ■ Wait external · 1 target · all · until done
//!   └─ ■ opencode · Survey lx-tui with OpenCode
//! ```
//!
//! - 动词由 `HybridToolDetailView.action`（或 `arguments_json` 回退）决定；
//! - `spawn` 标题方块跟外部实例状态走（运行/空闲/完成均绿实心），状态词在标题右侧；
//! - `wait` 标题不呼吸，目标行使用静态绿/黄/红方块，不展示实时内部活动；
//! - 目标行是链接，点击打开 `TaskTab::External` 并定位；
//! - 展开态追加报告（`Report:` + 压暗 markdown 正文）或 close/interrupt 详情。

use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use crate::app::state::lx::hybrid::short_agent_id;
use crate::app::state::{HybridToolDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::chat::agent::WaitMode;
use crate::chat::hybrid::ExternalAgentItemView;
use crate::ui::{style, text};

use super::super::{Grid, StepMark, visible_row};
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, header_with_mark, header_with_verb,
    mark_of, muted_markdown_lines, put_segments, sample_markdown_source, single_line,
};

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

/// `provider · title [· model]`；无 provider/title 时回退 `agent_id`，不铺长 ID 或实时活动。
fn agent_line(view: &HybridToolDetailView) -> String {
    let provider = clean_opt(view.provider.as_deref()).unwrap_or_default();
    let title = clean_opt(view.title.as_deref()).unwrap_or_default();
    let agent_id = clean_opt(view.agent_id.as_deref()).unwrap_or_default();
    let name = if !provider.is_empty() {
        provider
    } else if !agent_id.is_empty() {
        agent_id
    } else {
        text::agent::AGENTS_LABEL.to_string()
    };
    let mut parts = vec![name];
    if !title.is_empty() {
        parts.push(title);
    }
    if let Some(model) = clean_opt(view.model.as_deref()) {
        parts.push(model);
    }
    parts.join(text::agent::SPAWN_ROLE_SEP)
}

/// wait 目标状态色：只保留绿 / 黄 / 红三档，不使用呼吸动画（与 `subagent.rs` 一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WaitColor {
    Green,
    Yellow,
    Red,
}

impl WaitColor {
    fn style(self) -> Style {
        match self {
            Self::Green => style::chat_step_mark_done(),
            Self::Yellow => style::agent_warn(),
            Self::Red => style::agent_fail(),
        }
    }
}

/// 目标状态 → 静态颜色（绿=完成/空闲，黄=运行/等待/中断/取消，红=失败）。
fn status_color(status: &str) -> WaitColor {
    match status.trim() {
        "completed" | "idle" => WaitColor::Green,
        "failed" => WaitColor::Red,
        _ => WaitColor::Yellow,
    }
}

fn is_done_status(status: &str) -> bool {
    matches!(status.trim(), "completed" | "idle")
}

/// 全部等待时的一行：全部完成/空闲才绿；有失败红；其余黄。
fn all_color(view: &HybridToolDetailView, call_status: ToolStatus) -> WaitColor {
    if view.agents.is_empty() {
        match call_status {
            ToolStatus::Completed => WaitColor::Green,
            ToolStatus::Failed => WaitColor::Red,
            ToolStatus::InputStreaming
            | ToolStatus::Pending
            | ToolStatus::Running
            | ToolStatus::Interrupted
            | ToolStatus::Cancelled => WaitColor::Yellow,
        }
    } else if view.agents.iter().any(|agent| agent.status == "failed") {
        WaitColor::Red
    } else if view
        .agents
        .iter()
        .all(|agent| is_done_status(&agent.status))
        || (view.mode == WaitMode::Any
            && view
                .agents
                .iter()
                .any(|agent| is_done_status(&agent.status)))
    {
        WaitColor::Green
    } else {
        WaitColor::Yellow
    }
}

/// wait 头部展示的停止参数：范围 + 模式 + 等待时间（与 `subagent.rs` 一致）。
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
    if view.mode == WaitMode::All {
        parts.push(text::agent::WAIT_UNTIL_DONE.to_string());
    } else if let Some(timeout) = view.timeout_ms {
        parts.push(timeout_label(timeout));
    }
    if view.timed_out {
        parts.push(text::agent::WAIT_TIMED_OUT.to_string());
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

/// 目标行节点：`■ opencode · title`（静态状态色，无实时内部活动）。
fn target_node(view: &HybridToolDetailView, target: &str) -> (Node, String) {
    let matched = find_agent(view, target);
    let color = matched.map_or(WaitColor::Yellow, |agent| status_color(&agent.status));
    let (body, link_id) = match matched {
        Some(agent) => {
            let provider = single_line(&agent.provider, TEXT_SAMPLE_CHARS);
            let title = single_line(&agent.title, TEXT_SAMPLE_CHARS);
            let mut parts = Vec::new();
            if !provider.is_empty() {
                parts.push(provider);
            }
            if !title.is_empty() {
                parts.push(title);
            }
            let text = if parts.is_empty() {
                single_line(&agent.agent_id, TEXT_SAMPLE_CHARS)
            } else {
                parts.join(text::agent::SPAWN_ROLE_SEP)
            };
            (text, agent.agent_id.clone())
        }
        None => (single_line(target, TEXT_SAMPLE_CHARS), target.to_string()),
    };
    let node = Node::new(vec![
        Segment::new(format!("{} ", text::agent::STEP_MARK_FILLED), color.style()),
        Segment::new(body, style::text()),
    ]);
    (node, link_id)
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

/// 失败/中断原因节点：工具结算异常或外部实例失败时补一行原因。
fn error_node(call: &ToolCallView, view: &HybridToolDetailView) -> Option<Node> {
    let is_error_call = matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted);
    let is_failed_agent = view.status.as_deref() == Some("failed");
    let raw_error = call
        .error
        .as_deref()
        .or(view.error.as_deref())
        .map(str::trim)
        .filter(|error| !error.is_empty());
    if !is_error_call && !is_failed_agent && raw_error.is_none() {
        return None;
    }
    let interrupted =
        call.status == ToolStatus::Interrupted || view.status.as_deref() == Some("interrupted");
    let err_style = if interrupted {
        style::agent_warn()
    } else {
        style::agent_fail()
    };
    let text = raw_error
        .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| text::tool_status_label(call.status).to_string());
    Some(Node::text(text, err_style))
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
            built
                .nodes
                .push(Node::text(agent_line(view), style::text()));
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
                let color = all_color(view, call.status);
                built.nodes.push(Node::new(vec![
                    Segment::new(format!("{} ", text::agent::STEP_MARK_FILLED), color.style()),
                    Segment::new(text::agent::WAIT_ALL.to_string(), style::text()),
                ]));
            } else {
                for target in &display_ids {
                    let index = built.nodes.len();
                    let (node, link_id) = target_node(view, target);
                    built.nodes.push(node);
                    built.links.push((index, link_id));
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
                built.nodes.push(Node::text(
                    text::LX_TASK_EXTERNAL_EMPTY,
                    style::agent_step_detail(),
                ));
            } else {
                for agent in &view.agents {
                    let index = built.nodes.len();
                    let (node, link_id) = target_node(view, &agent.agent_id);
                    built.nodes.push(node);
                    built.links.push((index, link_id));
                }
            }
            built.root_nodes = built.nodes.len().max(1);
        }
        _ => {
            // send / resume / interrupt / close / set_model：目标行 + 可选状态 + 展开详情。
            let target = if view.provider.is_some() || view.title.is_some() || view.model.is_some()
            {
                agent_line(view)
            } else {
                clean_opt(view.agent_id.as_deref()).unwrap_or_default()
            };
            built
                .nodes
                .push(Node::text(target, style::chat_tool_param()));
            if let Some(agent_id) = clean_opt(view.agent_id.as_deref()) {
                built.links.push((0, agent_id));
            }
            if view.action == "close"
                && let Some(prev) = clean_opt(view.status.as_deref())
            {
                built.nodes.push(Node::text(
                    format!("{} {prev}", text::agent::PREVIOUS_STATUS_LABEL),
                    style::agent_step_detail(),
                ));
            }
            if expanded {
                if matches!(view.action.as_str(), "send" | "resume")
                    && let Some(report) = view.report.as_deref().filter(|r| !r.trim().is_empty())
                {
                    built.nodes.push(report_node(report, width, in_group));
                } else if let Some(agent_id) = clean_opt(view.agent_id.as_deref()) {
                    built.nodes.push(Node::text(
                        format!("{} {agent_id}", text::agent::AGENT_ID_LABEL),
                        style::agent_step_detail(),
                    ));
                }
            }
        }
    }
    if let Some(node) = error_node(call, view) {
        built.nodes.push(node);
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

/// `spawn` 标题方块跟外部实例状态走（对齐 `subagent.rs::agent_mark`）。
fn agent_mark(view: &HybridToolDetailView, call: &ToolCallView, loading_frame: usize) -> StepMark {
    match view.status.as_deref() {
        Some("completed" | "idle" | "running" | "pending") => StepMark::Done,
        Some("interrupted") => StepMark::Interrupted,
        Some("failed") => StepMark::Failed,
        Some("cancelled" | "stopped") => StepMark::Cancelled,
        _ => mark_of(call.status, loading_frame),
    }
}

/// 标题状态：spawn/send/resume 显示状态；wait 显示调用条件；其余无（对齐 `subagent.rs`）。
pub(super) fn header_status(call: &ToolCallView, view: &HybridToolDetailView) -> Option<String> {
    match view.action.as_str() {
        "spawn" | "send" | "resume" => Some(
            view.status
                .clone()
                .unwrap_or_else(|| text::tool_status_label(call.status).to_string()),
        ),
        "wait" => Some(wait_condition(view)),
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
    let segments = if view.action == "spawn" {
        header_with_mark(
            call,
            width,
            0,
            true,
            verb_for_action(&view.action),
            status,
            agent_mark(view, call, 0),
        )
    } else {
        header_with_verb(call, width, 0, true, verb_for_action(&view.action), status)
    };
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
        let status = header_status(call, view);
        tree::decorate_group_call(&mut layout.rows, call, status, width);
    }
    layout.row_cols()
}

/// 展开后行数增加即可展开（报告正文 / close 详情）。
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
        // wait 卡片不走呼吸动画：内部目标只用静态绿/黄/红状态色（与 `subagent.rs` 一致）。
        let header_animating = animating && view.action != "wait";
        let segments = if view.action == "spawn" {
            header_with_mark(
                call,
                rect.width,
                loading_frame,
                header_animating,
                verb_for_action(&view.action),
                status,
                agent_mark(view, call, loading_frame),
            )
        } else {
            header_with_verb(
                call,
                rect.width,
                loading_frame,
                header_animating,
                verb_for_action(&view.action),
                status,
            )
        };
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

/// 合并组内调用体：跳过标题，状态追加到首个树节点尾部。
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
    let (mut layout, _, root_nodes) =
        layout_with_group(call, view, rect.width, expanded, true, last);
    if in_nested {
        tree::decorate_group_call(
            &mut layout.rows,
            call,
            header_status(call, view),
            rect.width,
        );
        if root_nodes == 1 {
            tree::apply_group_connector(&mut layout.rows, last);
        }
    } else if let Some(item_style) = tree::group_item_error_style(call) {
        tree::tint_first_node(&mut layout.rows, item_style);
    }
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
