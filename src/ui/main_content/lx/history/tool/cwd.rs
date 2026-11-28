//! `change_directory` 工具卡片：`■ Change directory <abbreviated_to>` + 可展开元信息树。
//!
//! ```text
//! ■ Change directory ~/projects/opencode-v2
//!
//! 展开态：
//! ■ Change directory ~/projects/opencode-v2
//!   ├─ from: ~/projects/lx-tui
//!   ├─ to: ~/projects/opencode-v2
//!   └─ reason: fix workspace test
//! ```
//!
//! - 不纳入折叠摘要组、不参与同名合并分组，确保路径边界切换在时间线中醒目可见；
//! - 默认折叠为简洁 1 行标题（`changed == false` 时尾部附压暗 `· already in directory`）；
//! - 运行中展示 `□ Change directory <raw_dir> · running`；失败/中断展示错误单行；
//! - 展开态树体全部使用 `style::muted()`，由 [`tree::layout`] 统一处理宽字符折行与连接符。

use std::path::Path;

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{ToolCallView, ToolDetailView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, StepKind, StepMark, truncate_with_ellipsis, visible_row};
use super::tree::{self, Node, Section};
use super::{
    MAX_FALLBACK_PARSE_BYTES, Segment, TEXT_SAMPLE_CHARS, header_with_verb, mark_of, put_segments,
    segments_cols, single_line, title_rows,
};

fn abbreviate_str(raw: &str) -> String {
    let cleaned = single_line(raw, TEXT_SAMPLE_CHARS);
    if cleaned.is_empty() {
        return String::new();
    }
    crate::chat::tools::cwd::abbreviate_home(Path::new(&cleaned))
}

fn raw_dir_from_args(arguments_json: &str) -> Option<String> {
    if arguments_json.len() > MAX_FALLBACK_PARSE_BYTES {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(arguments_json).ok()?;
    let dir = value.get("directory").and_then(serde_json::Value::as_str)?;
    let cleaned = single_line(dir, TEXT_SAMPLE_CHARS);
    (!cleaned.is_empty()).then_some(cleaned)
}

fn header_path_and_status(call: &ToolCallView) -> (Option<String>, Option<String>) {
    if let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref() {
        let to = abbreviate_str(&view.to);
        let path = (!to.is_empty()).then_some(to);
        let status = if call.status == ToolStatus::Cancelled {
            Some(text::tool_status_label(ToolStatus::Cancelled).to_string())
        } else if !view.changed {
            Some(text::agent::CWD_TOOL_UNCHANGED.to_string())
        } else {
            None
        };
        return (path, status);
    }
    let path = raw_dir_from_args(&call.arguments_json).or_else(|| {
        call.summary
            .as_deref()
            .and_then(|summary| summary.path.as_deref())
            .map(|path| single_line(path, TEXT_SAMPLE_CHARS))
            .filter(|path| !path.is_empty())
    });
    let status = match call.status {
        ToolStatus::InputStreaming
        | ToolStatus::Pending
        | ToolStatus::Running
        | ToolStatus::Cancelled => Some(text::tool_status_label(call.status).to_string()),
        ToolStatus::Completed | ToolStatus::Failed | ToolStatus::Interrupted => None,
    };
    (path, status)
}

fn header_segments(
    call: &ToolCallView,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    if width == 0 {
        return Vec::new();
    }
    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        return header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            text::agent::VERB_CHANGE_DIR,
            Some(text::tool_status_label(call.status).to_string()),
        );
    }

    let limit = usize::from(width);
    let mark = mark_of(call.status, loading_frame);
    let running = matches!(mark, StepMark::Running | StepMark::Alive);
    let lead = Segment::new(
        mark.segment(StepKind::Tool, loading_frame, animating),
        mark.style(StepKind::Tool, false),
    );
    if segments_cols(std::slice::from_ref(&lead)) > limit {
        return vec![lead];
    }
    let verb = Segment::new(
        text::agent::VERB_CHANGE_DIR,
        if running {
            style::chat_tool_verb_running()
        } else {
            style::chat_tool_verb()
        },
    );
    let mut segments = vec![lead, verb];
    if segments_cols(&segments) > limit {
        let remaining = limit.saturating_sub(segments[0].cols());
        let clipped = truncate_with_ellipsis(&segments[1].text, remaining);
        if clipped.is_empty() {
            segments.truncate(1);
        } else {
            segments[1] = Segment::new(clipped, segments[1].style);
        }
        return segments;
    }

    let remaining = limit.saturating_sub(segments_cols(&segments));
    let (path_opt, status_opt) = header_path_and_status(call);
    let status_style = if running {
        style::chat_step_label_alive()
    } else {
        style::agent_step_detail()
    };
    let status_text = status_opt.map(|status| format!("{}{status}", text::LX_CHAT_TOOL_STATUS_SEP));
    let status_w = status_text.as_deref().map_or(0, UnicodeWidthStr::width);

    match path_opt {
        Some(path) => {
            let path_w = path.width();
            if 1 + path_w + status_w <= remaining {
                segments.push(Segment::new(" ", style::text()));
                segments.push(Segment::new(path, style::chat_tool_param()));
                if let Some(status) = status_text {
                    segments.push(Segment::new(status, status_style));
                }
            } else if status_w > 0 && remaining >= status_w + 5 {
                let budget = remaining - status_w - 1;
                segments.push(Segment::new(" ", style::text()));
                segments.push(Segment::new(
                    text::ellipsize_middle(&path, budget),
                    style::chat_tool_param(),
                ));
                if let Some(status) = status_text {
                    segments.push(Segment::new(status, status_style));
                }
            } else if remaining >= 3 {
                let budget = remaining - 1;
                segments.push(Segment::new(" ", style::text()));
                segments.push(Segment::new(
                    text::ellipsize_middle(&path, budget),
                    style::chat_tool_param(),
                ));
            } else if let Some(status) = status_text
                && status_w <= remaining
            {
                segments.push(Segment::new(status, status_style));
            }
        }
        None => {
            if let Some(status) = status_text
                && status_w <= remaining
            {
                segments.push(Segment::new(status, status_style));
            }
        }
    }
    segments
}

fn body_nodes(call: &ToolCallView, expanded: bool) -> Vec<Node> {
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
    if !expanded {
        return Vec::new();
    }
    let Some(ToolDetailView::Cwd(view)) = call.detail.as_deref() else {
        return Vec::new();
    };
    let mut nodes = vec![
        Node::text(
            format!(
                "{} {}",
                text::agent::CWD_TOOL_FROM_LABEL,
                abbreviate_str(&view.from)
            ),
            style::muted(),
        ),
        Node::text(
            format!(
                "{} {}",
                text::agent::CWD_TOOL_TO_LABEL,
                abbreviate_str(&view.to)
            ),
            style::muted(),
        ),
    ];
    if !view.changed {
        nodes.push(Node::text(text::agent::CWD_TOOL_UNCHANGED, style::muted()));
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
    nodes
}

fn tree_layout(call: &ToolCallView, width: u16, expanded: bool) -> tree::Layout {
    let nodes = body_nodes(call, expanded);
    if nodes.is_empty() {
        tree::layout(&[], width)
    } else {
        tree::layout(&[Section::fixed(nodes)], width)
    }
}

/// 卡片占用总行数（标题 + 树体）。
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    if width == 0 {
        return 0;
    }
    title_rows() + tree_layout(call, width, expanded).rows.len()
}

/// 标题行的文字列区间（与 [`draw`] 同文案）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_segments(call, width, 0, true);
    super::super::text_cols::segment_cols(&segments)
}

/// 树体逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
) -> Vec<Option<(u16, u16)>> {
    tree_layout(call, width, expanded).row_cols()
}

/// 展开后是否能看到更多内容。
pub(super) fn has_more(call: &ToolCallView, width: u16) -> bool {
    if width == 0 || matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        return false;
    }
    matches!(call.detail.as_deref(), Some(ToolDetailView::Cwd(_)))
        && !tree_layout(call, width, true).rows.is_empty()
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
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree_layout(call, rect.width, expanded).rows,
    );
}

/// `change_directory` 不参与同名合并；保留入口供 `group.rs` 穷尽分派。
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    expanded: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut layout = tree_layout(call, rect.width, expanded);
    tree::apply_group_connector(&mut layout.rows, last);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}
