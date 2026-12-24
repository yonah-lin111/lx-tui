//! 已注册 Skill 加载卡片（固定两行工具树身份卡，不展开正文）：
//!
//! ```text
//! ■ Skill
//!   └─ lx-guide · system
//! ```
//!
//! - 标题保持纯净 `■ Skill`（运行中 `□ Skill` 呼吸，失败/中断/取消由 `header_with_verb` 附带）；
//! - 树体固定单行 `<name> · <source>`（失败为 `<name> — <error>`，取消为 `<name> · cancelled`）；
//! - 不可点击展开，合并组内直接按单行节点紧排。

use ratatui::layout::Rect;

use crate::app::state::{SkillDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    Folds, Segment, TEXT_SAMPLE_CHARS, header_with_verb, put_segments, segments_cols, single_line,
};

/// Skill 卡片的排版结果。
pub(super) struct SkillLayout {
    layout: tree::Layout,
}

fn source_tag(view: &SkillDetailView) -> &str {
    match view.source.as_str() {
        "system" => "system",
        "agents" => "agents",
        "lx" if view.scope == "project" => "project",
        "lx" => "user",
        other if !other.is_empty() => other,
        _ => "user",
    }
}

/// 单行身份节点（单体与合并组同形）：
/// - 正常/运行：`lx-guide · system`
/// - 失败/中断：`lx-guide — <single-line error>`
/// - 取消：`lx-guide · cancelled`
fn identity_node(call: &ToolCallView, view: &SkillDetailView, width: u16) -> Node {
    let name = single_line(&view.name, TEXT_SAMPLE_CHARS);
    let mut spans = vec![Segment::new(name, style::chat_tool_param())];

    if matches!(call.status, ToolStatus::Failed | ToolStatus::Interrupted) {
        let error = call
            .error
            .as_deref()
            .map(|reason| single_line(reason, TEXT_SAMPLE_CHARS))
            .filter(|reason| !reason.is_empty());
        if let Some(err) = error {
            let body_width = tree::content_width(width);
            let id_cols = segments_cols(&spans);
            let err_text = if body_width > id_cols.saturating_add(4) {
                super::super::truncate_with_ellipsis(
                    &err,
                    body_width.saturating_sub(id_cols.saturating_add(3)),
                )
            } else {
                err
            };
            spans.push(Segment::new(" — ", style::agent_step_detail()));
            spans.push(Segment::new(err_text, style::md_read_body()));
        }
        return Node::new(spans);
    }

    if call.status == ToolStatus::Cancelled {
        spans.push(Segment::new(
            format!(" · {}", text::tool_status_label(ToolStatus::Cancelled)),
            style::agent_step_detail(),
        ));
        return Node::new(spans);
    }

    spans.push(Segment::new(
        format!(" · {}", source_tag(view)),
        style::agent_step_detail(),
    ));
    Node::new(spans)
}

pub(super) fn layout_with_group(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    _folds: Folds,
    in_group: bool,
    last: bool,
) -> SkillLayout {
    let sections = [Section::fixed(vec![identity_node(call, view, width)])];
    SkillLayout {
        layout: if in_group {
            tree::layout_in_group_final(&sections, width, 1, last)
        } else {
            tree::layout(&sections, width)
        },
    }
}

/// 卡片行数（含标题行）。
#[cfg(test)]
pub(super) fn rows(call: &ToolCallView, view: &SkillDetailView, width: u16, folds: Folds) -> usize {
    rows_with_group(call, view, width, folds, false)
}

pub(super) fn rows_with_group(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
) -> usize {
    if width == 0 {
        return 0;
    }
    1 + layout_with_group(call, view, width, folds, in_group, false)
        .layout
        .rows
        .len()
}

/// Skill 卡片固定两行，不提供展开内容。
pub(super) fn has_more_with_group(
    _call: &ToolCallView,
    _view: &SkillDetailView,
    _width: u16,
    _in_group: bool,
) -> bool {
    false
}

/// 标题行的文字列区间（与 [`draw`] 同文案）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, text::agent::VERB_SKILL, None);
    super::super::text_cols::segment_cols(&segments)
}

/// 绘制 Skill 卡片；推进行数必须与 [`rows_with_group`] 严格相等。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SkillDetailView,
    loading_frame: usize,
    folds: Folds,
    animating: bool,
) {
    if rect.width == 0 {
        return;
    }
    if let Some(y) = visible_row(rect, scroll, *row_index) {
        let segments = header_with_verb(
            call,
            rect.width,
            loading_frame,
            animating,
            text::agent::VERB_SKILL,
            None,
        );
        put_segments(grid, rect.x, y, rect.width, &segments);
    }
    *row_index += 1;
    let built = layout_with_group(call, view, rect.width, folds, false, false);
    tree::draw(grid, rect, scroll, row_index, &built.layout.rows);
}

/// 合并组内调用体：跳过标题，固定单行 `<name> · <source>`。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    call: &ToolCallView,
    view: &SkillDetailView,
    _loading_frame: usize,
    folds: Folds,
    _animating: bool,
    last: bool,
) {
    if rect.width == 0 {
        return;
    }
    let mut built = layout_with_group(call, view, rect.width, folds, true, last);
    tree::decorate_group_call(&mut built.layout.rows, call, None, rect.width);
    tree::draw(grid, rect, scroll, row_index, &built.layout.rows);
}

#[cfg(test)]
mod tests;
