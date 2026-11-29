//! `change_directory` 工具卡片：`■ Change directory` + 直角树体直接展示 `reason` / `from` / `to`。
//!
//! ```text
//! ■ Change directory
//!   ├─ reason: fix workspace test
//!   ├─ from: ~/projects/lx-tui
//!   └─ to: ~/projects/opencode-v2
//! ```
//!
//! - 不纳入折叠摘要组、不参与同名合并分组，也不折叠隐藏详情；
//! - 标题行只保留方块、动词与可选状态（`· already in directory` / `· running` / `· failed`）；
//! - 工具名称下方首行优先展示 `reason:`（若存在），仅 `reason` 行使用浅黄 `style::chat_tool_param()`，
//!   `from:` 与 `to:` 使用 `style::muted()`，由 [`tree::layout`] 统一处理宽字符折行与连接符。

use std::path::Path;

use ratatui::layout::Rect;

use crate::app::state::{ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, header_with_verb, put_segments,
    single_line, title_rows,
};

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

fn header_status(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        ToolStatus::InputStreaming
            | ToolStatus::Pending
            | ToolStatus::Running
            | ToolStatus::Cancelled
            | ToolStatus::Failed
            | ToolStatus::Interrupted
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    if let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref()
        && !view.changed
    {
        return Some(text::agent::CWD_TOOL_UNCHANGED.to_string());
    }
    None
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

fn body_nodes(call: &ToolCallView) -> Vec<Node> {
    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        return call
            .error
            .as_deref()
            .map(|error| single_line(error, TEXT_SAMPLE_CHARS))
            .filter(|error| !error.is_empty())
            .map(|error| Node::text(error, style::text()))
            .into_iter()
            .collect();
    }
    if let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref() {
        let mut nodes = Vec::with_capacity(3);
        if let Some(reason) = view
            .reason
            .as_deref()
            .map(|text| single_line(text, TEXT_SAMPLE_CHARS))
            .filter(|text| !text.is_empty())
        {
            nodes.push(Node::text(
                format!("{} {reason}", text::agent::CWD_TOOL_REASON_LABEL),
                style::chat_tool_param(),
            ));
        }
        nodes.push(Node::text(
            format!(
                "{} {}",
                text::agent::CWD_TOOL_FROM_LABEL,
                abbreviate_str(&view.from)
            ),
            style::muted(),
        ));
        nodes.push(Node::text(
            format!(
                "{} {}",
                text::agent::CWD_TOOL_TO_LABEL,
                abbreviate_str(&view.to)
            ),
            style::muted(),
        ));
        return nodes;
    }

    let mut nodes = Vec::with_capacity(2);
    if let Some(reason) = raw_arg_field(&call.arguments_json, "reason") {
        nodes.push(Node::text(
            format!("{} {reason}", text::agent::CWD_TOOL_REASON_LABEL),
            style::chat_tool_param(),
        ));
    }
    if let Some(target) = raw_arg_field(&call.arguments_json, "directory")
        .or_else(|| {
            call.summary
                .as_deref()
                .and_then(|summary| summary.path.as_deref())
                .map(|path| single_line(path, TEXT_SAMPLE_CHARS))
                .filter(|path| !path.is_empty())
        })
        .map(|path| abbreviate_str(&path))
        .filter(|path| !path.is_empty())
    {
        nodes.push(Node::text(
            format!("{} {target}", text::agent::CWD_TOOL_TO_LABEL),
            style::muted(),
        ));
    }
    nodes
}

fn tree_layout(call: &ToolCallView, width: u16) -> tree::Layout {
    let nodes = body_nodes(call);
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
