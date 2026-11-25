//! `hybrid_agent` 外部 ACP Agent 工具卡片：`■ Spawn external · opencode · <title>` 与可折叠树体。
//!
//! - 动词由 `HybridToolDetailView.action`（或 `arguments_json` 回退）决定；
//! - 运行态方块按帧呼吸（`StepMark::Running` / `StepMark::Alive`），终态恒实心；
//! - 树体严格遵守 `├─` 续行保留 `│`、`└─` 续行等宽留白（无 `│`），汇报正文在折叠与
//!   展开态统一使用思考块同款压暗 markdown（`muted_markdown_lines`）。

use ratatui::layout::Rect;
use ratatui::style::Style;
use serde_json::Value;

use crate::app::state::{HybridToolDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::chat::hybrid::ExternalAgentItemView;
use crate::ui::{style, text};

use super::super::{Grid, StepMark, visible_row};
use super::tree::{self, Node, Preview, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, header_with_mark, mark_of,
    muted_markdown_lines, put_segments, sample_markdown_source, single_line, title_rows,
};

/// 汇报正文折叠态最多显示的物理行数。
const REPORT_PREVIEW_ROWS: usize = 3;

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

/// 标题右侧单行参数摘要：
/// - `spawn`: `<provider> · <title>`
/// - `send`/`interrupt`/`resume`/`close`: `<agent_id>`
/// - `wait`: `<targets | all>`（超时附 `timed out`）
/// - `list`: `<N agents>`
fn header_param(call: &ToolCallView, view: &HybridToolDetailView) -> Option<String> {
    match view.action.as_str() {
        "spawn" => {
            let provider = clean_opt(view.provider.as_deref());
            let title = clean_opt(view.title.as_deref());
            match (provider, title) {
                (Some(p), Some(t)) => Some(format!("{p}{}{t}", text::LX_CHAT_TOOL_STATUS_SEP)),
                (Some(p), None) => Some(p),
                (None, Some(t)) => Some(t),
                (None, None) => None,
            }
        }
        "send" | "interrupt" | "resume" | "close" => clean_opt(view.agent_id.as_deref()),
        "wait" => {
            let targets: Vec<String> = view
                .targets
                .iter()
                .map(|target| single_line(target, TEXT_SAMPLE_CHARS))
                .filter(|target| !target.is_empty())
                .collect();
            let scope = if targets.is_empty() {
                text::agent::WAIT_SCOPE_ALL.to_string()
            } else {
                targets.join(", ")
            };
            if view.timed_out {
                Some(format!(
                    "{scope}{}{}",
                    text::LX_CHAT_TOOL_STATUS_SEP,
                    text::agent::WAIT_TIMED_OUT
                ))
            } else {
                Some(scope)
            }
        }
        "list" => {
            if matches!(
                call.status,
                ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
            ) && view.agents.is_empty()
            {
                None
            } else {
                Some(agent_count_label(view.agents.len()))
            }
        }
        _ => clean_opt(view.agent_id.as_deref()).or_else(|| clean_opt(view.provider.as_deref())),
    }
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
}

fn agent_count_label(count: usize) -> String {
    if count == 1 {
        "1 agent".to_string()
    } else {
        format!("{count} {}", text::agent::AGENTS_LABEL)
    }
}

/// 标题方块标记：调用运行中或外部实例仍在后台运行（`spawn`/`send`/`resume`）时按帧呼吸。
fn hybrid_mark(call: &ToolCallView, view: &HybridToolDetailView, loading_frame: usize) -> StepMark {
    if matches!(
        call.status,
        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled
    ) {
        return mark_of(call.status, loading_frame);
    }
    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        return StepMark::Running;
    }
    if matches!(view.action.as_str(), "spawn" | "send" | "resume") {
        return match view.status.as_deref() {
            Some("running" | "pending") => StepMark::Alive,
            Some("failed") => StepMark::Failed,
            Some("interrupted") => StepMark::Interrupted,
            Some("cancelled") => StepMark::Cancelled,
            _ => StepMark::Done,
        };
    }
    StepMark::Done
}

/// 组内调用体尾部状态文字。
fn group_status(call: &ToolCallView, view: &HybridToolDetailView) -> Option<String> {
    if matches!(
        call.status,
        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    clean_opt(view.status.as_deref())
}

fn status_style(status: &str) -> Style {
    match status.trim() {
        "running" | "pending" => style::chat_step_label_alive(),
        "completed" => style::chat_step_mark_done(),
        "idle" => style::accent(),
        "failed" => style::agent_fail(),
        "interrupted" => style::agent_warn(),
        _ => style::agent_step_detail(),
    }
}

fn agent_row_node(agent: &ExternalAgentItemView) -> Node {
    let id = single_line(&agent.agent_id, TEXT_SAMPLE_CHARS);
    let provider = single_line(&agent.provider, TEXT_SAMPLE_CHARS);
    let status = single_line(&agent.status, TEXT_SAMPLE_CHARS);
    let mut spans = vec![Segment::new(id, style::text())];
    if !provider.is_empty() {
        spans.push(Segment::new(format!(" [{provider}]"), style::muted()));
    }
    if !status.is_empty() {
        spans.push(Segment::new(
            text::LX_CHAT_TOOL_STATUS_SEP,
            style::agent_step_detail(),
        ));
        spans.push(Segment::new(status, status_style(&agent.status)));
    }
    if agent.status == "running"
        && let Some(activity) = clean_opt(agent.live_activity.as_deref())
    {
        spans.push(Segment::new(
            text::LX_CHAT_TOOL_STATUS_SEP,
            style::agent_step_detail(),
        ));
        spans.push(Segment::new(activity, style::muted()));
    }
    Node::new(spans)
}

fn running_activity_text(call: &ToolCallView, view: &HybridToolDetailView) -> String {
    clean_opt(view.live_activity.as_deref())
        .or_else(|| clean_opt(view.status.as_deref()))
        .unwrap_or_else(|| text::tool_status_label(call.status).to_string())
}

/// 外部实例身份行：`ext... [provider] · model · status`（用于卡片链接）。
fn identity_text(view: &HybridToolDetailView) -> Option<String> {
    let agent_id = clean_opt(view.agent_id.as_deref())?;
    let mut parts = vec![agent_id];
    if let Some(provider) = clean_opt(view.provider.as_deref()) {
        parts.push(format!("[{provider}]"));
    }
    if let Some(model) = clean_opt(view.model.as_deref()) {
        parts.push(model);
    }
    Some(parts.join(" · "))
}

fn identity_node(view: &HybridToolDetailView) -> Option<Node> {
    let agent_id = clean_opt(view.agent_id.as_deref())?;
    let mut spans = vec![Segment::new(agent_id, style::text())];
    if let Some(provider) = clean_opt(view.provider.as_deref()) {
        spans.push(Segment::new(format!(" [{provider}]"), style::muted()));
    }
    if let Some(model) = clean_opt(view.model.as_deref()) {
        spans.push(Segment::new(
            format!("{}{model}", text::LX_CHAT_TOOL_STATUS_SEP),
            style::muted(),
        ));
    }
    if let Some(status) = clean_opt(view.status.as_deref()) {
        spans.push(Segment::new(
            text::LX_CHAT_TOOL_STATUS_SEP,
            style::agent_step_detail(),
        ));
        spans.push(Segment::new(status.clone(), status_style(&status)));
    }
    Some(Node::new(spans))
}

fn links_identity_action(action: &str) -> bool {
    matches!(
        action,
        "spawn" | "send" | "resume" | "interrupt" | "close" | "set_model"
    )
}

fn error_node(call: &ToolCallView, view: &HybridToolDetailView, error_text: Option<&str>) -> Node {
    let interrupted =
        call.status == ToolStatus::Interrupted || view.status.as_deref() == Some("interrupted");
    let err_style = if interrupted {
        style::agent_warn()
    } else {
        style::agent_fail()
    };
    let text =
        clean_opt(error_text).unwrap_or_else(|| text::tool_status_label(call.status).to_string());
    Node::text(text, err_style)
}

fn collect_reports(view: &HybridToolDetailView) -> Vec<(Option<&str>, &str)> {
    if view.action == "wait" {
        let from_agents: Vec<(&str, &str)> = view
            .agents
            .iter()
            .filter_map(|agent| {
                agent
                    .report
                    .as_deref()
                    .filter(|r| !r.trim().is_empty())
                    .map(|r| (agent.agent_id.as_str(), r))
            })
            .collect();
        if from_agents.is_empty() {
            return view
                .report
                .as_deref()
                .filter(|r| !r.trim().is_empty())
                .map(|r| vec![(None, r)])
                .unwrap_or_default();
        }
        if from_agents.len() == 1 && view.agents.len() <= 1 {
            return vec![(None, from_agents[0].1)];
        }
        return from_agents
            .into_iter()
            .map(|(id, r)| (Some(id), r))
            .collect();
    }
    if matches!(view.action.as_str(), "spawn" | "send" | "resume") {
        return view
            .report
            .as_deref()
            .filter(|r| !r.trim().is_empty())
            .map(|r| vec![(None, r)])
            .unwrap_or_default();
    }
    Vec::new()
}

fn report_sections(view: &HybridToolDetailView, body_width: u16, expanded: bool) -> Vec<Section> {
    let mut out = Vec::new();
    for (label, report) in collect_reports(view) {
        let mut lines = Vec::new();
        if let Some(agent_id) = label {
            let id = single_line(agent_id, TEXT_SAMPLE_CHARS);
            if !id.is_empty() {
                lines.push(vec![Segment::new(format!("{id}:"), style::muted())]);
            }
        }
        lines.extend(muted_markdown_lines(
            &sample_markdown_source(report),
            body_width,
        ));
        if !lines.is_empty() {
            out.push(Section::new(
                vec![Node::block(lines)],
                (!expanded).then(|| Preview::head(REPORT_PREVIEW_ROWS)),
            ));
        }
    }
    out
}

fn body_sections(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_nested: bool,
) -> Vec<Section> {
    let cols = if in_nested {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX).max(1);
    let mut sections = Vec::new();

    if in_nested {
        let root_label = identity_text(view)
            .or_else(|| header_param(call, view))
            .unwrap_or_else(|| verb_for_action(&view.action).to_string());
        sections.push(Section::fixed(vec![Node::text(
            root_label,
            style::chat_tool_param(),
        )]));
    } else if links_identity_action(&view.action)
        && let Some(node) = identity_node(view)
    {
        sections.push(Section::fixed(vec![node]));
    }

    let is_running_call = matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    );
    let is_running_bg = matches!(view.action.as_str(), "spawn" | "send" | "resume")
        && matches!(view.status.as_deref(), Some("running" | "pending"));
    let is_error_call = matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted);
    let error_text = call
        .error
        .as_deref()
        .or(view.error.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    match view.action.as_str() {
        "wait" | "list" => {
            if !view.agents.is_empty() {
                let agent_nodes: Vec<Node> = view.agents.iter().map(agent_row_node).collect();
                sections.push(Section::fixed(agent_nodes));
            } else if view.action == "list" && !is_running_call && !is_error_call {
                sections.push(Section::fixed(vec![Node::text(
                    text::LX_TASK_EXTERNAL_EMPTY,
                    style::muted(),
                )]));
            } else if (is_running_call || view.live_activity.is_some()) && !is_error_call {
                sections.push(Section::fixed(vec![Node::text(
                    running_activity_text(call, view),
                    style::muted(),
                )]));
            }

            if view.action == "wait" {
                sections.extend(report_sections(view, body_width, expanded));
            }
            if is_error_call || error_text.is_some() {
                sections.push(Section::fixed(vec![error_node(call, view, error_text)]));
            }
        }
        "spawn" | "send" | "resume" => {
            if is_error_call || view.status.as_deref() == Some("failed") || error_text.is_some() {
                sections.extend(report_sections(view, body_width, expanded));
                sections.push(Section::fixed(vec![error_node(call, view, error_text)]));
            } else if is_running_call || is_running_bg {
                sections.push(Section::fixed(vec![Node::text(
                    running_activity_text(call, view),
                    style::muted(),
                )]));
            } else {
                let reports = report_sections(view, body_width, expanded);
                if !reports.is_empty() {
                    sections.extend(reports);
                } else if let Some(status) = clean_opt(view.status.as_deref()) {
                    sections.push(Section::fixed(vec![Node::text(status, style::muted())]));
                } else if call.status == ToolStatus::Cancelled {
                    sections.push(Section::fixed(vec![Node::text(
                        text::tool_status_label(ToolStatus::Cancelled),
                        style::muted(),
                    )]));
                }
            }
        }
        _ => {
            if is_error_call || error_text.is_some() {
                sections.push(Section::fixed(vec![error_node(call, view, error_text)]));
            } else if is_running_call {
                sections.push(Section::fixed(vec![Node::text(
                    running_activity_text(call, view),
                    style::muted(),
                )]));
            } else if view.action == "close" {
                let label = match clean_opt(view.status.as_deref()) {
                    Some(prev) => format!("{} {prev}", text::agent::PREVIOUS_STATUS_LABEL),
                    None => text::tool_status_label(call.status).to_string(),
                };
                sections.push(Section::fixed(vec![Node::text(label, style::muted())]));
            } else if let Some(status) = clean_opt(view.status.as_deref()) {
                sections.push(Section::fixed(vec![Node::text(status, style::muted())]));
            } else if call.status == ToolStatus::Cancelled {
                sections.push(Section::fixed(vec![Node::text(
                    text::tool_status_label(ToolStatus::Cancelled),
                    style::muted(),
                )]));
            }
        }
    }

    sections
}

fn layout_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> tree::Layout {
    let in_nested = in_group && view.action != "list";
    let sections = body_sections(call, view, width, expanded, in_nested);
    if in_nested {
        tree::layout_in_group_final(&sections, width, 1, last)
    } else {
        tree::layout(&sections, width)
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
    title_rows()
        + layout_with_group(call, view, width, expanded, in_group, false)
            .rows
            .len()
}

/// 标题行的文字列区间（与 [`draw`] 同源；帧不影响宽度）。
pub(super) fn header_cols(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
) -> Option<(u16, u16)> {
    let segments = header_with_mark(
        call,
        width,
        0,
        true,
        verb_for_action(&view.action),
        header_param(call, view),
        hybrid_mark(call, view, 0),
    );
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
    let in_nested = in_group && view.action != "list";
    let mut layout = layout_with_group(call, view, width, expanded, in_group, last);
    if in_nested {
        tree::decorate_group_call(&mut layout.rows, call, group_status(call, view), width);
    }
    layout.row_cols()
}

/// 汇报区折叠后确有隐藏行时才可点击展开。
pub(super) fn has_more_with_group(
    call: &ToolCallView,
    view: &HybridToolDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    layout_with_group(call, view, width, false, in_group, false).hidden > 0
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
    let identity = clean_opt(view.agent_id.as_deref());
    let mut links = Vec::new();
    if matches!(view.action.as_str(), "wait" | "list") {
        let layout = layout_with_group(call, view, width, false, in_group, false);
        for (index, agent) in view.agents.iter().enumerate() {
            if let Some(row) = layout.node_rows.get(index) {
                links.push((
                    row.saturating_add(super::HEADER_ROWS),
                    agent.agent_id.clone(),
                ));
            }
        }
        return links;
    }
    if links_identity_action(&view.action)
        && let Some(agent_id) = identity
    {
        let layout = layout_with_group(call, view, width, false, in_group, false);
        if let Some(row) = layout.node_rows.first() {
            links.push((row.saturating_add(super::HEADER_ROWS), agent_id));
        }
    }
    links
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
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_mark(
            call,
            rect.width,
            loading_frame,
            animating,
            verb_for_action(&view.action),
            header_param(call, view),
            hybrid_mark(call, view, loading_frame),
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let layout = layout_with_group(call, view, rect.width, expanded, false, false);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 合并组内调用体：跳过标题行，状态追加到首节点尾部。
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
    let mut layout = layout_with_group(call, view, rect.width, expanded, true, last);
    if in_nested {
        tree::decorate_group_call(&mut layout.rows, call, group_status(call, view), rect.width);
        tree::apply_group_connector(&mut layout.rows, last);
    }
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
