//! 委派卡片：`spawn_agent` / `wait_agent` / `close_agent` 等工具行。
//!
//! ```text
//! ■ Wait agents · 2 targets · all · 8s
//!   ├─ Turing [explorer] — 调查事件流 (completed)
//!   └─ Curie [explorer] — 检查存储层 (running)
//! ```
//!
//! - 颜色严格冻结到本次 `call.status`：一旦工具结算完成（如 `spawn_agent`），标题与方块
//!   永久保持完成态绿色，不随子代理事后状态回写变色；
//! - `wait_agent` 调用条件（目标数、等待模式、超时）在标题右侧，用 ` · ` 分隔；
//! - 目标行不再画行内彩色 `■`，改用纯文本 `Nickname [role] — title (status)`；
//! - 目标行是链接，点击打开 Agents 面板并定位；行偏移由同一份树体布局给出；
//! - `send_input` 折叠态附一行引号压暗预览，展开态渲染完整压暗 Markdown 指令；
//! - 行数只有一个来源（[`layout`]），`rows` / `draw` / 链接几何共用。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{SubagentDetailView, ToolCallView, ToolDetailView, ToolStatus};
use crate::chat::agent::WaitMode;
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    Segment, TEXT_SAMPLE_CHARS, header_with_verb, muted_markdown_lines, put_segments,
    sample_markdown_source, single_line,
};

const TITLE_SEP: &str = " — ";
const WAIT_ALL_SUBAGENTS: &str = "All subagents";

/// 标题动词（按工具名）。
pub(super) fn verb(name: &str) -> &'static str {
    match name {
        "spawn_agent" => text::agent::VERB_TOOL_SPAWN_AGENT,
        "send_input" => text::agent::VERB_TOOL_SEND_INPUT,
        "interrupt_agent" => text::agent::VERB_TOOL_INTERRUPT_AGENT,
        "resume_agent" => text::agent::VERB_TOOL_RESUME_AGENT,
        "wait_agent" => text::agent::VERB_TOOL_WAIT_AGENTS,
        "close_agent" => text::agent::VERB_TOOL_CLOSE_AGENT,
        "list_agents" => text::agent::VERB_TOOL_LIST_AGENTS,
        "cancel_agent_input" => text::agent::VERB_TOOL_CANCEL_AGENT_INPUT,
        _ => text::agent::VERB_TOOL_SPAWN_AGENT,
    }
}

/// 取详情视图（非委派卡片返回 None）。
fn view(call: &ToolCallView) -> Option<&SubagentDetailView> {
    match call.detail.as_deref()? {
        ToolDetailView::Subagent(view) => Some(view),
        _ => None,
    }
}

fn clean_opt(raw: Option<&str>) -> Option<String> {
    raw.map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
}

fn non_empty_error(call: &ToolCallView) -> Option<String> {
    if !matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        return None;
    }
    call.error
        .as_deref()
        .map(|err| single_line(err, TEXT_SAMPLE_CHARS))
        .filter(|err| !err.is_empty())
}

fn resolve_identity(view: &SubagentDetailView) -> String {
    let role = view.role.map_or("", |role| role.as_str());
    let identity = crate::chat::agent::format_agent_identity(view.nickname.as_deref(), role);
    if !identity.is_empty() {
        return identity;
    }
    clean_opt(view.agent_id.as_deref()).unwrap_or_else(|| text::agent::AGENTS_LABEL.to_string())
}

fn identity_and_title(identity: String, title: Option<&str>) -> String {
    match clean_opt(title) {
        Some(title) => format!("{identity}{TITLE_SEP}{title}"),
        None => identity,
    }
}

fn spawn_meta_suffix(view: &SubagentDetailView) -> Option<String> {
    let mut meta = Vec::new();
    if let Some(model) = view
        .model_label
        .as_deref()
        .and_then(crate::app::state::lx::chat::subagent_view::normalize_spawn_model_label)
        .map(|s| single_line(&s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())
    {
        meta.push(model);
    }
    if view.fork_context {
        meta.push(text::agent::FORKED_CONTEXT_TAG.to_string());
    }
    (!meta.is_empty()).then(|| format!(" ({})", meta.join(", ")))
}

fn spawn_node(call: &ToolCallView, view: &SubagentDetailView) -> Node {
    let identity = resolve_identity(view);
    if let Some(err) = non_empty_error(call) {
        return Node::text(format!("{identity}{TITLE_SEP}{err}"), style::md_read_body());
    }
    let head = identity_and_title(identity, view.title.as_deref());
    let mut spans = vec![Segment::new(head, style::md_read_body())];
    if let Some(meta) = spawn_meta_suffix(view) {
        spans.push(Segment::new(meta, style::agent_step_detail()));
    }
    Node::new(spans)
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

/// wait 头部展示的停止参数：范围 + 模式 + 超时时间（仅无显式 timeout 且 all 模式时显示 until done）。
fn wait_condition(view: &SubagentDetailView) -> String {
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

/// 目标行节点：`Turing [explorer] — 排查事件流 (completed)`，不含行内彩色 `■`。
fn target_node(view: &SubagentDetailView, agent_id: &str) -> (Node, String) {
    let matched = view.agents.iter().find(|agent| {
        crate::chat::agent::matches_agent_target(
            &agent.agent_id,
            agent.nickname.as_deref(),
            agent.agent_path.as_deref(),
            crate::chat::agent::ROOT_AGENT_PATH,
            agent_id,
        )
    });
    match matched {
        Some(agent) => {
            let raw_identity = crate::chat::agent::format_agent_identity(
                agent.nickname.as_deref(),
                agent.role.as_str(),
            );
            let identity = if raw_identity.is_empty() {
                single_line(&agent.agent_id, TEXT_SAMPLE_CHARS)
            } else {
                raw_identity
            };
            let head = identity_and_title(identity, Some(&agent.title));
            let mut spans = vec![Segment::new(head, style::md_read_body())];
            if let Some(suffix) = agent_status_suffix(&agent.status, agent.stopped_by_user) {
                spans.push(Segment::new(suffix, style::agent_step_detail()));
            }
            (Node::new(spans), agent.agent_id.clone())
        }
        None => (
            Node::text(
                single_line(agent_id, TEXT_SAMPLE_CHARS),
                style::md_read_body(),
            ),
            agent_id.to_string(),
        ),
    }
}

/// 展开态报告：`Report:` + 压暗 markdown 正文，整块一个多行节点。
fn report_node(body: &str, changed_paths: &[String], width: u16, nested: bool) -> Node {
    let cols = if nested {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(1);
    let mut lines: Vec<Vec<Segment>> = vec![vec![Segment::new(
        text::agent::REPORT_LABEL,
        style::muted(),
    )]];
    if !changed_paths.is_empty() {
        lines.push(vec![Segment::new(
            format!(
                "{} {}",
                text::agent::CHANGED_FILES_LABEL,
                changed_paths.join(", ")
            ),
            style::muted(),
        )]);
    }
    lines.extend(muted_markdown_lines(body, body_width));
    Node::block(lines)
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

/// 卡片节点与链接。
fn built(call: &ToolCallView, width: u16, expanded: bool, in_group: bool) -> Built {
    let Some(view) = view(call) else {
        let mut built = Built::new();
        if let Some(err) = non_empty_error(call) {
            built.nodes.push(Node::text(err, style::md_read_body()));
        }
        return built;
    };
    let mut built = Built::new();
    match call.name.as_str() {
        "spawn_agent" => {
            built.nodes.push(spawn_node(call, view));
            if let Some(agent_id) = clean_opt(view.agent_id.as_deref()) {
                built.links.push((0, agent_id));
            }
            if expanded && let Some(report) = &view.report {
                built.nodes.push(report_node(
                    &report.body,
                    &report.changed_paths,
                    width,
                    in_group,
                ));
            }
        }
        "wait_agent" => {
            let display_ids: Vec<String> = if !view.all && !view.targets.is_empty() {
                view.targets.clone()
            } else {
                view.agents
                    .iter()
                    .map(|agent| agent.agent_id.clone())
                    .collect()
            };
            if display_ids.is_empty() {
                if let Some(err) = non_empty_error(call) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                } else {
                    built
                        .nodes
                        .push(Node::text(WAIT_ALL_SUBAGENTS, style::md_read_body()));
                }
            } else {
                for target in &display_ids {
                    let index = built.nodes.len();
                    let (node, link_id) = target_node(view, target);
                    built.nodes.push(node);
                    built.links.push((index, link_id));
                }
                if let Some(err) = non_empty_error(call) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                }
            }
            built.root_nodes = built.nodes.len().max(1);
            if expanded {
                for agent in view.agents.iter().filter(|agent| {
                    agent
                        .report
                        .as_deref()
                        .is_some_and(|b| !b.trim().is_empty())
                }) {
                    if let Some(body) = agent.report.as_deref() {
                        built.nodes.push(report_node(body, &[], width, in_group));
                    }
                }
            }
        }
        "list_agents" => {
            if view.agents.is_empty() {
                if let Some(err) = non_empty_error(call) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                } else if let Some(note) = view.unchanged_note.as_deref() {
                    built.nodes.push(Node::text(
                        single_line(note, TEXT_SAMPLE_CHARS),
                        style::agent_step_detail(),
                    ));
                } else {
                    built.nodes.push(Node::text(
                        text::LX_TASK_AGENTS_EMPTY,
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
                if let Some(err) = non_empty_error(call) {
                    built.nodes.push(Node::text(err, style::md_read_body()));
                }
            }
            built.root_nodes = built.nodes.len().max(1);
        }
        "cancel_agent_input" => {
            let submission_id = clean_opt(view.agent_id.as_deref()).unwrap_or_default();
            let line = match non_empty_error(call) {
                Some(err) if submission_id.is_empty() => err,
                Some(err) => format!("{submission_id}{TITLE_SEP}{err}"),
                None => submission_id,
            };
            built.nodes.push(Node::text(line, style::md_read_body()));
        }
        _ => {
            // close_agent / interrupt_agent / resume_agent / send_input：目标单行 + 可选 (was ...) / 指令预览。
            let has_identity =
                view.role.is_some() || view.nickname.is_some() || view.title.is_some();
            let raw_id = clean_opt(view.agent_id.as_deref());
            let target_head = if has_identity {
                identity_and_title(resolve_identity(view), view.title.as_deref())
            } else {
                raw_id.clone().unwrap_or_default()
            };
            if let Some(err) = non_empty_error(call) {
                let prefix = if has_identity {
                    resolve_identity(view)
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
                if matches!(call.name.as_str(), "close_agent" | "interrupt_agent")
                    && let Some(suffix) = view.closed_status.as_deref().and_then(was_status_suffix)
                {
                    spans.push(Segment::new(suffix, style::agent_step_detail()));
                }
                built.nodes.push(Node::new(spans));
                if let Some(agent_id) = raw_id.as_ref() {
                    built.links.push((0, agent_id.clone()));
                }
                if call.name == "send_input"
                    && let Some(instruction) = view
                        .task
                        .as_deref()
                        .map(str::trim)
                        .filter(|task| !task.is_empty())
                {
                    built.nodes.push(instruction_preview_node(
                        instruction,
                        width,
                        expanded,
                        in_group,
                    ));
                }
                if expanded
                    && call.name != "send_input"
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
    built
}

/// 排版（无折叠）：`rows`、`draw`、链接几何共用。
#[cfg(test)]
fn layout(call: &ToolCallView, width: u16, expanded: bool) -> (tree::Layout, Vec<(usize, String)>) {
    let (layout, links, _) = layout_with_group(call, width, expanded, false, false);
    (layout, links)
}

fn layout_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> (tree::Layout, Vec<(usize, String)>, usize) {
    let in_nested_group = in_group && call.name != "list_agents";
    let built = built(call, width, expanded, in_nested_group);
    let root_nodes = built.root_nodes;
    let layout = if in_nested_group {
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

/// 行数（宽度 0 时为 0）。
#[cfg(test)]
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    rows_with_group(call, width, expanded, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    super::HEADER_ROWS
        + layout_with_group(call, width, expanded, in_group, false)
            .0
            .rows
            .len()
}

/// 标题行的文字列区间（与 [`draw`] 同一分支；帧不影响宽度，固定传 0/true）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let status = view(call).and_then(|view| header_status(call, view));
    let segments = header_with_verb(call, width, 0, true, verb(&call.name), status);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let (mut layout, _, _) = layout_with_group(call, width, expanded, in_group, last);
    if in_group {
        if call.name != "list_agents" {
            // 状态尾巴与 draw_body 同源：先追加再取列。
            super::tree::decorate_group_call(&mut layout.rows, call, None, width);
        } else if let Some(item_style) = super::tree::group_item_error_style(call) {
            super::tree::tint_first_node(&mut layout.rows, item_style);
        }
    }
    layout.row_cols()
}

/// 展开后行数增加即可展开（报告正文 / send_input 长指令 / 解析后的 agent_id 详情）。
pub(super) fn has_more_with_group(call: &ToolCallView, width: u16, in_group: bool) -> bool {
    width > 0
        && rows_with_group(call, width, true, in_group)
            > rows_with_group(call, width, false, in_group)
}

/// 卡片内 agent 链接的（相对卡片首行偏移, agent_id）。
#[cfg(test)]
pub(super) fn agent_links(call: &ToolCallView, width: u16) -> Vec<(usize, String)> {
    agent_links_with_group(call, width, false)
}

pub(super) fn agent_links_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> Vec<(usize, String)> {
    if width == 0 {
        return Vec::new();
    }
    layout_with_group(call, width, false, in_group, false).1
}

/// 标题状态：仅 `wait_agent` 在非失败/中断/取消态显示调用条件；其余全部交由 `header_with_verb` 按 `call.status` 统一着色。
pub(super) fn header_status(call: &ToolCallView, view: &SubagentDetailView) -> Option<String> {
    match call.name.as_str() {
        "wait_agent"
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

/// 绘制标题与树体。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    expanded: bool,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    let status = view(call).and_then(|view| header_status(call, view));
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        // wait 卡片不走呼吸动画：保留静态方块。
        let header_animating = animating && call.name != "wait_agent";
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            header_animating,
            verb(&call.name),
            status,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let (layout, _, _) = layout_with_group(call, rect.width, expanded, false, false);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 合并组内调用体：跳过标题，失败/中断/取消态只染首节点文字，连接符保持中性。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    expanded: bool,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let in_nested_group = call.name != "list_agents";
    let (mut layout, _, _) = layout_with_group(call, rect.width, expanded, in_nested_group, last);
    if in_nested_group {
        tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    } else if let Some(item_style) = tree::group_item_error_style(call) {
        tree::tint_first_node(&mut layout.rows, item_style);
    }
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
