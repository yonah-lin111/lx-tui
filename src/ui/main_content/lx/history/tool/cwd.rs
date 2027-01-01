//! `change_directory` 工具卡片：`■ Change directory` + 直角树体展示 `from → to` 与可选 `reason`。
//!
//! ```text
//! ■ Change directory
//!   ├─ ~/projects/lx-tui → ~/projects/opencode-v2
//!   └─ reason: fix workspace test
//! ```
//!
//! - 不纳入折叠摘要组、不参与同名合并分组，也不折叠隐藏详情；
//! - 标题保持纯净 `■ Change directory`（运行中附 `· running`、失败/中断/取消由 `header_with_mark` 附带状态）；
//! - 正常变更：`├─ ~/from → ~/to`（`chat_tool_param()`）+ 可选 `└─ reason: <reason>`（`muted()`）；
//! - 未变更：`└─ ~/to (already in directory)`（+ 可选 `reason:`）；
//! - 失败/中断：`└─ ~/to — <error>`（若目标已知）或 `└─ <error>`；
//! - 详情就绪前兜底：`└─ → ~/target`（+ 可选 `reason:`）。

use std::path::Path;

use ratatui::layout::Rect;

use crate::app::state::{
    AssistantStepView, ChatMessageView, ToolCallView, ToolDetailView, ToolStatus,
};
use crate::ui::{style, text};

use super::super::system_event::{ChangeLine, SystemCard, context_update_card};
use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, file_summary, header_with_verb,
    put_segments, single_line, title_rows,
};

/// 判断一条 `change_directory` 工具步骤是否应原位替换为统一 `Context update` 卡片（D4 / design §4.2-4.3）：
/// - 仅当 `status == Completed` 且 `changed == true`；
/// - 显式切换需具备可信的 `context_update_text`（旧缺损记录保留原工具摘要，绝不捏造）；
/// - 写前自动切换（`auto-cd:`）确认真实移动后即可原位展示摘要，待父工具保存反馈后再补同卡 `Prompt`。
pub(in crate::ui::main_content::lx::history) fn is_context_update_card(
    call: &ToolCallView,
) -> bool {
    crate::app::state::lx::chat::is_context_update_cwd_call(call)
}

/// 取得该 Agent 目录切换卡片确认已送达模型的可展开提示词片段：
/// - 显式切换：取 `CwdToolDetailView.context_update_text`；
/// - 写前自动切换：仅在同 assistant 消息内找到携带匹配 `synthetic_call_id` 的父工具 `auto_cwd_update` 时返回。
pub(in crate::ui::main_content::lx::history) fn resolve_context_update_prompt(
    message: &ChatMessageView,
    call: &ToolCallView,
) -> Option<String> {
    if crate::chat::tools::cwd::auto_switch_parent_call_id(&call.call_id).is_some() {
        for step in &message.steps {
            if let AssistantStepView::Tool { call: sibling, .. } = step
                && sibling.call_id != call.call_id
                && let Some((syn_id, text)) =
                    crate::app::state::lx::chat::tool_view::parse_auto_cwd_update(
                        sibling.result_json.as_deref(),
                    )
                && syn_id == call.call_id
            {
                return Some(text);
            }
        }
        return None;
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::Cwd(view)) => view.context_update_text.clone(),
        _ => None,
    }
}

/// 构建 Agent 成功切目录的原位 `Context update` 卡片（`Directory · Agent`）。
pub(in crate::ui::main_content::lx::history) fn build_context_update_card(
    message: &ChatMessageView,
    call: &ToolCallView,
    width: u16,
    expanded: bool,
) -> SystemCard {
    let (from, to) = match call.detail.as_deref() {
        Some(ToolDetailView::Cwd(view)) => (abbreviate_str(&view.from), abbreviate_str(&view.to)),
        _ => (String::new(), target_fallback(call).unwrap_or_default()),
    };
    let prompt = resolve_context_update_prompt(message, call);
    let changes = [ChangeLine {
        label: text::CONTEXT_UPDATE_DIR_AGENT,
        from: (!from.trim().is_empty()).then_some(from.as_str()),
        to: to.as_str(),
    }];
    context_update_card(width, &changes, prompt.as_deref(), expanded)
}

fn abbreviate_str(raw: &str) -> String {
    let cleaned = single_line(raw, TEXT_SAMPLE_CHARS);
    if cleaned.is_empty() {
        return String::new();
    }
    crate::chat::tools::cwd::abbreviate_home(Path::new(&cleaned))
}

fn raw_arg_field(arguments_json: &str, key: &str) -> Option<String> {
    if arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(arguments_json).ok()?;
    let raw = value.get(key).and_then(serde_json::Value::as_str)?;
    let cleaned = single_line(raw, TEXT_SAMPLE_CHARS);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn target_fallback(call: &ToolCallView) -> Option<String> {
    if let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref() {
        let to = abbreviate_str(&view.to);
        if !to.is_empty() {
            return Some(to);
        }
    }
    raw_arg_field(&call.arguments_json, "directory")
        .or_else(|| {
            call.summary
                .as_deref()
                .and_then(|summary| summary.path.as_deref())
                .map(|path| single_line(path, TEXT_SAMPLE_CHARS))
                .filter(|path| !path.is_empty())
        })
        .map(|path| abbreviate_str(&path))
        .filter(|path| !path.is_empty())
}

fn header_status(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    None
}

pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_segments(call, width, 0, true);
    super::super::text_cols::segment_cols(&segments)
}

fn header_segments(
    call: &ToolCallView,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    header_with_verb(
        call,
        width,
        loading_frame,
        animating,
        text::agent::VERB_CHANGE_DIR,
        header_status(call),
    )
}

fn body_nodes(call: &ToolCallView, width: u16) -> Vec<Node> {
    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        let target = target_fallback(call);
        let error = call
            .error
            .as_deref()
            .map(|error| single_line(error, TEXT_SAMPLE_CHARS))
            .filter(|error| !error.is_empty());
        let body_width = tree::content_width(width);
        return match (target, error) {
            (Some(target), Some(err)) => {
                vec![file_summary::target_error_node(
                    &target, &err, body_width, true,
                )]
            }
            (None, Some(err)) => vec![Node::text(err, style::md_read_body())],
            (Some(target), None) => vec![Node::text(target, style::chat_tool_param())],
            (None, None) => Vec::new(),
        };
    }

    if let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref() {
        let mut nodes = Vec::with_capacity(2);
        if view.changed {
            nodes.push(Node::new(vec![
                Segment::new(abbreviate_str(&view.from), style::chat_tool_param()),
                Segment::new(text::agent::FILE_DIFF_MOVE_SEP, style::chat_system_event()),
                Segment::new(abbreviate_str(&view.to), style::chat_tool_param()),
            ]));
        } else {
            nodes.push(Node::new(vec![
                Segment::new(abbreviate_str(&view.to), style::chat_tool_param()),
                Segment::new(
                    format!(" ({})", text::agent::CWD_TOOL_UNCHANGED),
                    style::agent_step_detail(),
                ),
            ]));
        }
        if let Some(reason) = view
            .reason
            .as_deref()
            .map(|text| single_line(text, TEXT_SAMPLE_CHARS))
            .filter(|text| !text.is_empty())
        {
            nodes.push(Node::text(
                format!("{} {reason}", text::agent::CWD_TOOL_REASON_LABEL),
                style::muted(),
            ));
        }
        return nodes;
    }

    let mut nodes = Vec::with_capacity(2);
    if let Some(target) = target_fallback(call) {
        nodes.push(Node::new(vec![
            Segment::new(
                format!("{} ", text::agent::FILE_DIFF_MOVE_SEP.trim()),
                style::chat_system_event(),
            ),
            Segment::new(target, style::chat_tool_param()),
        ]));
    }
    if let Some(reason) = raw_arg_field(&call.arguments_json, "reason") {
        nodes.push(Node::text(
            format!("{} {reason}", text::agent::CWD_TOOL_REASON_LABEL),
            style::muted(),
        ));
    }
    nodes
}

fn tree_layout(call: &ToolCallView, width: u16) -> tree::Layout {
    let nodes = body_nodes(call, width);
    if nodes.is_empty() {
        tree::layout(&[], width)
    } else {
        tree::layout(&[Section::fixed(nodes)], width)
    }
}

/// 卡片占用总行数（标题 + 树体）。
pub(super) fn rows(call: &ToolCallView, width: u16, _expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    title_rows() + tree_layout(call, width).rows.len()
}

/// 卡片已直接完整展示，无需再折叠/展开。
pub(super) fn has_more(_call: &ToolCallView, _width: u16) -> bool {
    false
}

/// 绘制 `change_directory` 工具卡片；推进行数与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    _expanded: bool,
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
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree_layout(call, rect.width).rows,
    );
}

/// `change_directory` 不参与同名合并；保留入口供 `group.rs` 穷尽分派。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _expanded: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = tree_layout(call, rect.width);
    tree::apply_group_connector(&mut layout.rows, last);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}
