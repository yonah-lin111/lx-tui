//! `enter_plan` / `bind_plan_docs` / `request_build` 系统工具卡片：
//!
//! ```text
//! ◆ Enter plan
//!   ├─ docs: lx-verify/docs/design.md, lx-verify/docs/task.md
//!   └─ reason: Plan first and confirm boundaries before editing code
//!
//! ◆ Request build · v:57be78a1
//!   ├─ lx-verify 增加 --version 并补充 README
//!   └─ docs: lx-verify/docs/design.md, lx-verify/docs/task.md
//! ```
//!
//! - 使用与 `/compact`、`/model`、`/permission` 一致的菱形系统事件标记 `◆`/`◇`（`StepKind::System`）；
//! - 不纳入折叠摘要组、不参与同名合并分组，直接作为一等系统事件卡片展示；
//! - 绝不在 `└─` 中裸露 JSON 参数：优先读取 `ToolDetailView::WorkMode`，
//!   流式期或旧历史缺 `detail` 时从 `arguments_json` 抽取结构化字段兜底；
//! - 纯文本 `proposal` 采用思考块同款的压暗 Markdown 排版（`muted_markdown_lines`），
//!   超过 3 行自动折叠并支持点击展开。

use ratatui::layout::Rect;
use serde_json::Value;

use crate::app::state::{ToolCallView, ToolDetailView, ToolStatus, WorkModeToolDetailView};
use crate::chat::work_mode::{BIND_PLAN_DOCS_TOOL, ENTER_PLAN_TOOL, REQUEST_BUILD_TOOL};
use crate::ui::main_content::lx::history::{StepKind, StepMark, truncate_with_ellipsis};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::header::mark_of;
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, file_summary, muted_markdown_lines,
    put_segments, sample_markdown_source, segments_cols, single_line, title_rows,
};

/// 提案正文折叠态最多展示的物理行数（与普通工具输出默认 3 行一致）。
const COLLAPSED_PROPOSAL_LINES: usize = 3;

/// 判断工具名是否为模式切换 / 绑文档 / 实施提审系统工具。
pub(super) fn is_work_mode_tool_name(name: &str) -> bool {
    matches!(
        name,
        ENTER_PLAN_TOOL | BIND_PLAN_DOCS_TOOL | REQUEST_BUILD_TOOL
    )
}

/// 模式工具卡片的标题动词。
pub(super) fn verb_for(call: &ToolCallView) -> &'static str {
    if call.name == BIND_PLAN_DOCS_TOOL {
        return text::agent::VERB_BIND_PLAN_DOCS;
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::WorkMode(WorkModeToolDetailView::EnterPlan { .. })) => {
            text::agent::VERB_ENTER_PLAN
        }
        Some(ToolDetailView::WorkMode(WorkModeToolDetailView::RequestBuild { .. })) => {
            text::agent::VERB_REQUEST_BUILD
        }
        _ if call.name == REQUEST_BUILD_TOOL => text::agent::VERB_REQUEST_BUILD,
        _ => text::agent::VERB_ENTER_PLAN,
    }
}

fn header_status(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    if call.status == ToolStatus::Completed
        && let Some(ToolDetailView::WorkMode(WorkModeToolDetailView::RequestBuild {
            content_version: Some(ver),
            ..
        })) = call.detail.as_deref()
    {
        let short: String = ver.chars().take(8).collect();
        if !short.is_empty() {
            return Some(format!("v:{short}"));
        }
    }
    None
}

fn header_segments(
    call: &ToolCallView,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    let limit = usize::from(width);
    let mark = mark_of(call.status, loading_frame);
    let (tint, fallback_status) = match mark {
        StepMark::Failed => (
            Some(style::agent_fail()),
            Some(text::tool_status_label(ToolStatus::Failed).to_string()),
        ),
        StepMark::Interrupted => (
            Some(style::agent_warn()),
            Some(text::tool_status_label(ToolStatus::Interrupted).to_string()),
        ),
        StepMark::Cancelled => (
            Some(style::muted()),
            Some(text::tool_status_label(ToolStatus::Cancelled).to_string()),
        ),
        StepMark::Running | StepMark::Alive | StepMark::Done => (None, None),
    };
    let running = matches!(mark, StepMark::Running | StepMark::Alive);
    let lead_style = tint.unwrap_or_else(|| {
        if running {
            style::chat_step_mark_alive()
        } else {
            style::chat_system_event()
        }
    });
    let verb_style = tint.unwrap_or_else(|| {
        if running {
            style::chat_step_label_alive()
        } else {
            style::chat_system_event()
        }
    });
    let lead = Segment::new(
        mark.segment(StepKind::System, loading_frame, animating),
        lead_style,
    );
    if segments_cols(std::slice::from_ref(&lead)) > limit {
        return vec![lead];
    }
    let verb = Segment::new(verb_for(call), verb_style);
    let mut segments = vec![lead, verb];
    while segments_cols(&segments) > limit && segments.len() > 1 {
        let remaining = limit.saturating_sub(segments[0].cols());
        let text = truncate_with_ellipsis(&segments[1].text, remaining);
        if text.is_empty() {
            segments.truncate(1);
        } else {
            segments[1] = Segment::new(text, segments[1].style);
        }
    }
    if let Some(status) = header_status(call).or(fallback_status)
        && segments.len() == 2
    {
        let status_style = tint.unwrap_or_else(|| {
            if running {
                style::chat_step_label_alive()
            } else {
                style::muted()
            }
        });
        let tail = Segment::new(
            format!("{}{status}", text::LX_CHAT_TOOL_STATUS_SEP),
            status_style,
        );
        if segments_cols(&segments) + tail.cols() <= limit {
            segments.push(tail);
        }
    }
    segments
}

pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_segments(call, width, 0, true);
    super::super::text_cols::segment_cols(&segments)
}

fn parse_args_object(arguments_json: &str) -> Option<serde_json::Map<String, Value>> {
    if arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    match serde_json::from_str::<Value>(arguments_json).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

fn str_list(map: &serde_json::Map<String, Value>, key: &str) -> Vec<String> {
    map.get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn opt_str(map: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    map.get(key)
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 解析或回退推导结构化视图（绝不把原始 JSON 直接塞进树节点）。
fn effective_detail(call: &ToolCallView) -> WorkModeToolDetailView {
    if let Some(ToolDetailView::WorkMode(view)) = call.detail.as_deref() {
        return view.clone();
    }
    let map = parse_args_object(&call.arguments_json);
    if call.name == REQUEST_BUILD_TOOL {
        let title = map
            .as_ref()
            .and_then(|m| opt_str(m, "title"))
            .unwrap_or_default();
        let files = map
            .as_ref()
            .map(|m| str_list(m, "files"))
            .unwrap_or_default();
        let proposal = map.as_ref().and_then(|m| opt_str(m, "proposal"));
        WorkModeToolDetailView::RequestBuild {
            title,
            files,
            proposal,
            content_version: None,
        }
    } else if call.name == BIND_PLAN_DOCS_TOOL {
        let bound_docs = map
            .as_ref()
            .map(|m| {
                let files = str_list(m, "files");
                if files.is_empty() {
                    str_list(m, "bound_docs")
                } else {
                    files
                }
            })
            .unwrap_or_default();
        WorkModeToolDetailView::EnterPlan {
            bound_docs,
            reason: None,
        }
    } else {
        let bound_docs = map
            .as_ref()
            .map(|m| str_list(m, "bound_docs"))
            .unwrap_or_default();
        let reason = map.as_ref().and_then(|m| opt_str(m, "reason"));
        WorkModeToolDetailView::EnterPlan { bound_docs, reason }
    }
}

fn build_sections(call: &ToolCallView, width: u16, expanded: bool) -> Vec<Section> {
    let detail = effective_detail(call);
    if matches!(call.status, ToolStatus::Cancelled) {
        return vec![Section::fixed(vec![Node::text(
            "Cancelled before completion",
            style::muted(),
        )])];
    }
    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        let target = match &detail {
            WorkModeToolDetailView::RequestBuild { title, .. } if !title.trim().is_empty() => {
                Some(single_line(title, TEXT_SAMPLE_CHARS))
            }
            WorkModeToolDetailView::EnterPlan { bound_docs, .. } if !bound_docs.is_empty() => {
                Some(bound_docs.join(", "))
            }
            _ => None,
        };
        let error = call
            .error
            .as_deref()
            .map(|err| single_line(err, TEXT_SAMPLE_CHARS))
            .filter(|err| !err.is_empty());
        let body_width = tree::content_width(width);
        let nodes = match (target, error) {
            (Some(target), Some(err)) => {
                vec![file_summary::target_error_node(
                    &target, &err, body_width, true,
                )]
            }
            (None, Some(err)) => vec![Node::text(err, style::md_read_body())],
            (Some(target), None) => vec![Node::text(target, style::chat_tool_param())],
            (None, None) => Vec::new(),
        };
        return if nodes.is_empty() {
            Vec::new()
        } else {
            vec![Section::fixed(nodes)]
        };
    }

    match detail {
        WorkModeToolDetailView::EnterPlan { bound_docs, reason } => {
            let mut nodes = Vec::with_capacity(2);
            if !bound_docs.is_empty() {
                let docs = bound_docs
                    .iter()
                    .map(|p| single_line(p, TEXT_SAMPLE_CHARS))
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                if !docs.is_empty() {
                    nodes.push(Node::new(vec![
                        Segment::new(
                            format!("{} ", text::agent::WORK_MODE_DOCS_LABEL),
                            style::muted(),
                        ),
                        Segment::new(docs, style::chat_tool_param()),
                    ]));
                }
            } else if call.name != BIND_PLAN_DOCS_TOOL {
                nodes.push(Node::text(
                    text::agent::WORK_MODE_READ_ONLY,
                    style::agent_step_detail(),
                ));
            }
            if let Some(reason) = reason
                .as_deref()
                .map(|r| single_line(r, TEXT_SAMPLE_CHARS))
                .filter(|r| !r.is_empty())
            {
                nodes.push(Node::text(
                    format!("{} {reason}", text::agent::WORK_MODE_REASON_LABEL),
                    style::muted(),
                ));
            }
            if nodes.is_empty() {
                Vec::new()
            } else {
                vec![Section::fixed(nodes)]
            }
        }
        WorkModeToolDetailView::RequestBuild {
            title,
            files,
            proposal,
            ..
        } => {
            let mut sections = Vec::with_capacity(2);
            let mut header_nodes = Vec::with_capacity(2);
            let clean_title = single_line(&title, TEXT_SAMPLE_CHARS);
            if !clean_title.is_empty() {
                header_nodes.push(Node::text(clean_title, style::chat_tool_param()));
            }
            if !files.is_empty() {
                let joined = files
                    .iter()
                    .map(|p| single_line(p, TEXT_SAMPLE_CHARS))
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                if !joined.is_empty() {
                    header_nodes.push(Node::new(vec![
                        Segment::new(
                            format!("{} ", text::agent::WORK_MODE_DOCS_LABEL),
                            style::muted(),
                        ),
                        Segment::new(joined, style::muted()),
                    ]));
                }
            }
            if !header_nodes.is_empty() {
                sections.push(Section::fixed(header_nodes));
            }
            if let Some(proposal) = proposal.as_deref() {
                let sampled = sample_markdown_source(proposal);
                let body_width = tree::content_width(width).max(1) as u16;
                let lines = muted_markdown_lines(&sampled, body_width);
                if !lines.is_empty() {
                    let preview =
                        (!expanded).then_some(tree::Preview::head(COLLAPSED_PROPOSAL_LINES));
                    sections.push(Section::new(vec![Node::block(lines)], preview));
                }
            }
            sections
        }
    }
}

fn tree_layout(call: &ToolCallView, width: u16, expanded: bool) -> tree::Layout {
    let sections = build_sections(call, width, expanded);
    tree::layout(&sections, width)
}

/// 卡片占用总行数（标题 + 树体）。
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    title_rows() + tree_layout(call, width, expanded).rows.len()
}

/// 是否存在可展开的折叠提案内容。
pub(super) fn has_more(call: &ToolCallView, width: u16) -> bool {
    if width == 0 {
        return false;
    }
    tree_layout(call, width, false).hidden > 0
}

/// 树体逐行文字覆盖列范围（供点击面精确对齐文字）。
pub(super) fn body_cols(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
) -> Vec<Option<(u16, u16)>> {
    tree_layout(call, width, expanded).row_cols()
}

/// 绘制 `enter_plan` / `request_build` 工具卡片；推进行数与 [`rows`] 严格相等。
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
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_segments(call, rect.width, loading_frame, animating);
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;

    let layout = tree_layout(call, rect.width, expanded);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

/// 合并组兜底接口（`is_groupable` 已排除模式工具，此处仅保证全变体完备）。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    expanded: bool,
    _last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let layout = tree_layout(call, rect.width, expanded);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}
