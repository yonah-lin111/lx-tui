//! `update_todo` 历史工具卡片：默认仅一行标题，点击展开该次提交的完整快照。
//!
//! ```text
//! ■ Todo · 1/3 completed
//!   └─ [x] Implement command tools
//!      [~] Verify process cleanup
//!      [ ] Review terminal display
//! ```
//!
//! - 默认折叠只保留标题（完成计数仍在标题上），展开后按原顺序铺开全部步骤；
//! - 三态 ASCII 标记 `[ ]` / `[~]` / `[x]`，长步骤按显示列折行，续行 4 列悬挂缩进；
//! - 空清单显示 `Todo cleared` 单行，不登记点击面；
//! - 连续调用的快照组合并只显示最新一条；折叠态在组内保留一行 `Show steps` 点击入口；
//! - 常驻 Todo 区由 [`super::super::super::todo`] 负责展示最新快照，本卡片用于历史审计。

use ratatui::layout::Rect;

use crate::app::state::{PlanSnapshotView, ToolCallView};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{Segment, header_with_verb, put_segments, single_line, title_rows};
use crate::ui::main_content::lx::todo::{step_styles, wrap_step_text};

/// 错误/步骤取样的单行字符上限。
const TEXT_SAMPLE_CHARS: usize = 512;
/// 三态标记列宽：`"[x] "` / `"[~] "` / `"[ ] "` 均为 4 列。
const MARKER_COLS: usize = 4;
/// 启用悬挂缩进时正文至少保留的列数（与 `markdown_render::wrap` 对齐）。
const MIN_HANG_BODY_WIDTH: usize = 4;

/// 展开态：全部步骤按原顺序完整折行并应用 4 列悬挂缩进。
fn expanded_nodes(view: &PlanSnapshotView, width: u16) -> Vec<Node> {
    let body_width = tree::content_width(width);
    let can_hang = body_width >= MARKER_COLS + MIN_HANG_BODY_WIDTH;
    let text_width = body_width.saturating_sub(MARKER_COLS).max(1);
    let hang_pad = " ".repeat(MARKER_COLS);

    let mut lines: Vec<Vec<Segment>> = Vec::new();
    for (step, status) in &view.steps {
        let marker = text::agent::plan_marker(*status);
        let (marker_style, step_style) = step_styles(*status);
        let cleaned = single_line(step, TEXT_SAMPLE_CHARS);
        if !can_hang {
            lines.push(vec![
                Segment::new(format!("{marker} "), marker_style),
                Segment::new(cleaned, step_style),
            ]);
            continue;
        }
        let wrapped = wrap_step_text(&cleaned, text_width);
        for (idx, chunk) in wrapped.into_iter().enumerate() {
            if idx == 0 {
                lines.push(vec![
                    Segment::new(format!("{marker} "), marker_style),
                    Segment::new(chunk, step_style),
                ]);
            } else {
                lines.push(vec![
                    Segment::new(hang_pad.clone(), style::text()),
                    Segment::new(chunk, step_style),
                ]);
            }
        }
    }
    vec![Node::block(lines)]
}

/// 清空态节点（单行 `Todo cleared`）。
fn cleared_nodes() -> Vec<Node> {
    vec![Node::text(
        text::agent::TODO_CLEARED,
        style::agent_step_detail(),
    )]
}

/// 存在可展开的完整快照（非空清单）。
pub(super) fn has_more(view: &PlanSnapshotView, width: u16) -> bool {
    width > 0 && !view.is_empty()
}

/// 标题逐行文字列（点击面用）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(
        call,
        width,
        0,
        true,
        text::agent::VERB_UPDATE_TODO,
        status_of(call),
    );
    super::super::text_cols::segment_cols(&segments)
}

/// 树体逐行文字列（点击面用）；折叠态返回单行占位供快照组合并组注册点击入口。
pub(super) fn body_cols(
    view: &PlanSnapshotView,
    width: u16,
    expanded: bool,
) -> Vec<Option<(u16, u16)>> {
    if view.is_empty() {
        return tree::layout(&[Section::fixed(cleared_nodes())], width).row_cols();
    }
    if expanded {
        return tree::layout(&[Section::fixed(expanded_nodes(view, width))], width).row_cols();
    }
    vec![Some((0, width))]
}

/// 单卡行数；折叠态非空清单只有标题一行。
pub(super) fn rows(call: &ToolCallView, width: u16, expanded: bool) -> usize {
    rows_with_group(call, width, expanded, false)
}

/// 组内行数；快照组合并组的折叠态保留一行 `Show steps` 点击入口。
pub(super) fn rows_with_group(
    call: &ToolCallView,
    width: u16,
    expanded: bool,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    if let Some(crate::app::state::ToolDetailView::Plan(view)) = call.detail.as_deref() {
        if view.is_empty() {
            return title_rows()
                + tree::layout(&[Section::fixed(cleared_nodes())], width)
                    .rows
                    .len();
        }
        if expanded {
            return title_rows()
                + tree::layout(&[Section::fixed(expanded_nodes(view, width))], width)
                    .rows
                    .len();
        }
        return title_rows() + usize::from(in_group);
    }
    if let Some(err_nodes) = fallback_error_nodes(call) {
        return title_rows() + tree::layout(&[Section::fixed(err_nodes)], width).rows.len();
    }
    title_rows()
}

/// 标题状态：运行/流式期显示等待状态；结算后显示 `1/3 completed`（空清单不写）。
pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return Some(text::tool_status_label(call.status).to_string());
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => view,
        _ => return None,
    };
    (!view.is_empty()).then(|| text::agent::plan_progress(view.completed(), view.steps.len()))
}

/// 未结算但已失败/中断时的单行错误节点（绝不暴露裸 JSON）。
fn fallback_error_nodes(call: &ToolCallView) -> Option<Vec<Node>> {
    if matches!(
        call.status,
        crate::app::state::ToolStatus::InputStreaming
            | crate::app::state::ToolStatus::Pending
            | crate::app::state::ToolStatus::Running
    ) {
        return None;
    }
    let err = call
        .error
        .as_deref()
        .map(|s| single_line(s, TEXT_SAMPLE_CHARS))
        .filter(|s| !s.is_empty())?;
    let item_style = match call.status {
        crate::app::state::ToolStatus::Failed => style::agent_fail(),
        _ => style::agent_step_detail(),
    };
    Some(vec![Node::text(err, item_style)])
}

/// 绘制历史 Todo 卡片；推进行数必须与 [`rows`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    loading_frame: usize,
    animating: bool,
    expanded: bool,
) {
    let width = rect.width;
    if width == 0 {
        return;
    }
    let view = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => Some(view),
        _ => None,
    };
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            width,
            loading_frame,
            animating,
            text::agent::VERB_UPDATE_TODO,
            status_of(call),
        );
        put_segments(grid, rect.x, y, width, &segments);
    }
    *row_index += 1;
    let body_nodes = if let Some(view) = view {
        if view.is_empty() {
            cleared_nodes()
        } else if expanded {
            expanded_nodes(view, width)
        } else {
            return;
        }
    } else if let Some(err_nodes) = fallback_error_nodes(call) {
        err_nodes
    } else {
        return;
    };
    tree::draw(
        grid,
        rect,
        scroll,
        row_index,
        &tree::layout(&[Section::fixed(body_nodes)], width).rows,
    );
}

/// 快照合并调用体：跳过标题，展开绘制最新完整快照；折叠态只有一行 `Show steps` 点击入口。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    _loading_frame: usize,
    _animating: bool,
    expanded: bool,
    _last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let body_nodes = match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Plan(view)) => {
            if view.is_empty() {
                cleared_nodes()
            } else if expanded {
                expanded_nodes(view, rect.width)
            } else {
                vec![Node::text(
                    text::agent::TODO_SHOW_STEPS,
                    style::agent_step_detail(),
                )]
            }
        }
        _ => fallback_error_nodes(call).unwrap_or_else(|| {
            vec![Node::text(
                text::tool_status_label(call.status),
                style::agent_step_detail(),
            )]
        }),
    };
    let mut layout = tree::layout(&[Section::fixed(body_nodes)], rect.width);
    tree::decorate_group_call(&mut layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &layout.rows);
}

#[cfg(test)]
mod tests;
