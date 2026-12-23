//! 已注册 Skill 加载卡片（方案 B：标准两行工具树身份卡）：
//!
//! ```text
//! ■ Skill
//!   └─ lx-grill (system · 31 lines)
//! ```
//!
//! - 标题保持纯净 `■ Skill`（运行中 `□ Skill` 呼吸，失败/中断/取消由 `header_with_verb` 附带）；
//! - 折叠态单体与合并组统一为单行 `<name> (<source> · <lines>)`（运行态 `(loading…)`、
//!   失败态 `— <error>`、取消态 `(cancelled)`）；
//! - 点击卡片切换 `folds.body`，展开后在下方依次追加简介、缩短路径与压暗 Markdown 正文预览
//!   （正文内容列铺展开态灰底 `chat_expanded_bg()`，树连接符不铺底色，上限 24 行）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{SkillDetailView, ToolCallView, ToolStatus};
use crate::ui::{style, text};

use super::super::{Grid, visible_row};
use super::tree::{self, Node, Section};
use super::{
    Folds, Segment, TEXT_SAMPLE_CHARS, header_with_verb, muted_markdown_lines, put_segments,
    sample_markdown_source, segments_cols, single_line,
};

/// 展开态正文 Markdown 预览最大显示行数（超出部分附带 `… N more lines` 续行）。
pub(super) const DETAIL_MAX_ROWS: usize = 24;

/// Skill 卡片的排版结果。
pub(super) struct SkillLayout {
    layout: tree::Layout,
    preview_node_index: Option<usize>,
}

fn source_tag(view: &SkillDetailView) -> &str {
    match view.source.as_str() {
        "system" => "system",
        "agents" => "agents",
        "lx" => {
            if view.scope == "project" {
                "project"
            } else {
                "user"
            }
        }
        other if !other.is_empty() => other,
        _ => "user",
    }
}

fn is_full_file_range(range: &str, total_lines: Option<usize>) -> bool {
    let Some(total) = total_lines else {
        return false;
    };
    range == format!("1-{total}")
}

fn lines_meta_label(view: &SkillDetailView) -> Option<String> {
    let read_lines = view.read_lines?;
    let unit = if read_lines == 1 { "line" } else { "lines" };
    let mut text = match view.range.as_deref() {
        Some(range) if !range.is_empty() && !is_full_file_range(range, view.total_lines) => {
            format!("{range}, {read_lines} {unit}")
        }
        _ => format!("{read_lines} {unit}"),
    };
    if view.truncated {
        text.push_str(", truncated");
    }
    Some(text)
}

fn shorten_home_path(path: &str) -> String {
    let home = std::env::var("HOME")
        .ok()
        .or_else(|| std::env::var("USERPROFILE").ok());
    if let Some(home) = home.filter(|h| !h.is_empty()) {
        if path == home {
            return "~".to_string();
        }
        if let Some(rest) = path
            .strip_prefix(&home)
            .filter(|r| r.starts_with('/') || r.starts_with('\\'))
        {
            return format!("~{rest}");
        }
    }
    path.to_string()
}

/// 单行身份节点（单体与合并组同形）：
/// - 完成：`lx-grill (system · 31 lines)`
/// - 切片：`codebase-memory (user · 1-63, 63 lines)`
/// - 运行：`lx-grill (loading…)`
/// - 失败/中断：`lx-grill — <single-line error>`
/// - 取消：`lx-grill (cancelled)`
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
            format!(" ({})", text::tool_status_label(ToolStatus::Cancelled)),
            style::agent_step_detail(),
        ));
        return Node::new(spans);
    }

    if matches!(
        call.status,
        ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
    ) || view.read_lines.is_none()
    {
        spans.push(Segment::new(" (loading…)", style::agent_step_detail()));
        return Node::new(spans);
    }

    let source = source_tag(view);
    let meta = match lines_meta_label(view) {
        Some(lines) => format!(" ({source} · {lines})"),
        None => format!(" ({source})"),
    };
    spans.push(Segment::new(meta, style::agent_step_detail()));
    Node::new(spans)
}

fn description_section(view: &SkillDetailView) -> Option<Section> {
    let desc = single_line(&view.description, TEXT_SAMPLE_CHARS);
    if desc.is_empty() {
        return None;
    }
    Some(Section::fixed(vec![Node::new(vec![Segment::new(
        desc,
        style::muted(),
    )])]))
}

fn path_section(view: &SkillDetailView) -> Option<Section> {
    let trimmed = view.path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let shortened = shorten_home_path(trimmed);
    let display = match view.range.as_deref() {
        Some(range) if !range.is_empty() => format!("{shortened}:{range}"),
        _ => shortened,
    };
    Some(Section::fixed(vec![Node::new(vec![Segment::new(
        display,
        style::muted(),
    )])]))
}

fn preview_section(view: &SkillDetailView, width: u16, in_group: bool) -> Option<Section> {
    if view.preview_lines.is_empty() {
        return None;
    }
    let cols = if in_group {
        tree::nested_content_width(width)
    } else {
        tree::content_width(width)
    };
    let body_width = u16::try_from(cols).unwrap_or(u16::MAX);
    let raw_source = sample_markdown_source(&view.preview_lines.join("\n"));
    let mut lines = muted_markdown_lines(&raw_source, body_width);
    if lines.is_empty() {
        return None;
    }
    let extra_omitted = lines.len().saturating_sub(DETAIL_MAX_ROWS);
    if extra_omitted > 0 {
        lines.truncate(DETAIL_MAX_ROWS);
    }
    let omitted = view.preview_more.saturating_add(extra_omitted);
    Some(Section::fixed(vec![Node::block(lines)]).with_omitted(omitted))
}

fn expanded_child_sections(
    view: &SkillDetailView,
    width: u16,
    in_group: bool,
) -> (Vec<Section>, bool) {
    let mut children = Vec::with_capacity(3);
    if let Some(desc) = description_section(view) {
        children.push(desc);
    }
    if let Some(path) = path_section(view) {
        children.push(path);
    }
    let has_preview = if let Some(preview) = preview_section(view, width, in_group) {
        children.push(preview);
        true
    } else {
        false
    };
    (children, has_preview)
}

pub(super) fn layout_with_group(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    folds: Folds,
    in_group: bool,
    last: bool,
) -> SkillLayout {
    let mut sections = Vec::with_capacity(4);
    sections.push(Section::fixed(vec![identity_node(call, view, width)]));
    let mut preview_node_index = None;
    if folds.body {
        let (children, has_preview) = expanded_child_sections(view, width, in_group);
        sections.extend(children);
        if has_preview {
            preview_node_index = Some(sections.len().saturating_sub(1));
        }
    }
    SkillLayout {
        layout: if in_group {
            tree::layout_in_group_final(&sections, width, 1, last)
        } else {
            tree::layout(&sections, width)
        },
        preview_node_index,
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

/// 展开后是否真的多出可显示内容（存在简介、路径或正文预览）。
pub(super) fn has_more_with_group(
    _call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    in_group: bool,
) -> bool {
    if width == 0 {
        return false;
    }
    let (children, _) = expanded_child_sections(view, width, in_group);
    !children.is_empty()
}

/// 标题行的文字列区间（与 [`draw`] 同文案）。
pub(super) fn header_cols(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    let segments = header_with_verb(call, width, 0, true, text::agent::VERB_SKILL, None);
    super::super::text_cols::segment_cols(&segments)
}

/// 正文逐行文字列区间（不含标题行）。
pub(super) fn body_cols(
    call: &ToolCallView,
    view: &SkillDetailView,
    width: u16,
    expanded: bool,
    in_group: bool,
    last: bool,
) -> Vec<Option<(u16, u16)>> {
    let mut layout = layout_with_group(
        call,
        view,
        width,
        Folds {
            body: expanded,
            output: false,
        },
        in_group,
        last,
    )
    .layout;
    if in_group {
        tree::decorate_group_call(&mut layout.rows, call, None, width);
    }
    layout.row_cols()
}

/// 绘制树体行并为展开的正文 Markdown 预览内容列铺上 `chat_expanded_bg()`（树连接符列不铺底色）。
fn draw_rows_with_preview_bg(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    rows: &[tree::Row],
    preview_node_index: Option<usize>,
) {
    let start_row = *row_index;
    tree::draw(grid, rect, scroll, row_index, rows);
    let Some(preview_idx) = preview_node_index else {
        return;
    };
    let bg = style::chat_expanded_bg();
    for (offset, row) in rows.iter().enumerate() {
        if row.node_index() != Some(preview_idx) {
            continue;
        }
        let abs_row = start_row.saturating_add(offset);
        let Some(y) = visible_row(rect, scroll, abs_row) else {
            continue;
        };
        let prefix_cols = u16::try_from(row.prefix.width()).unwrap_or(u16::MAX);
        let content_width = rect.width.saturating_sub(prefix_cols);
        if content_width > 0 {
            grid.tint_row_bg(rect.x.saturating_add(prefix_cols), y, content_width, bg);
        }
    }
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
    draw_rows_with_preview_bg(
        grid,
        rect,
        scroll,
        row_index,
        &built.layout.rows,
        built.preview_node_index,
    );
}

/// 合并组内调用体：跳过标题，默认单行 `<name> (<source> · <lines>)`，展开后嵌套二级子树。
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
    draw_rows_with_preview_bg(
        grid,
        rect,
        scroll,
        row_index,
        &built.layout.rows,
        built.preview_node_index,
    );
}

#[cfg(test)]
mod tests;
