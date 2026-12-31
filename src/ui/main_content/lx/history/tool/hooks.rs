//! 工具卡片形态 3（标题行 Hook 徽标 + 异常紧凑外露 + 点击展开 Hook 子树）。
//!
//! - 标题行尾部追加 `· 1 hook` / `· N hooks`（`style::muted()`）或 `· 1 hook blocked` / `· N hooks (1 failed)`
//!   （`style::agent_warn()` / `style::agent_fail()`）；
//! - 全部正常且未展开时 **0 额外行**；
//! - 存在异常 Hook 且未展开时在工具树体底部默认露出 1 行紧凑异常提示（`└─ hook blocked · PreToolUse · <summary>`）；
//! - 展开态在工具树体底部追加 `└─ hooks · N calls (<dur>)` 子树，按行展示每个 Hook
//!   （`• <Event> · <dur> (<source>, <type>): <summary>`），并将此前末尾分支的 `└─` 转换为 `├─`
//!   且为其续行补齐 `│`（`└─` 子树续行使用等宽留白、压暗 markdown 渲染）。

use ratatui::layout::Rect;
use unicode_width::UnicodeWidthStr;

use crate::app::state::{HookEventView, ToolCallView, ToolDetailView};
use crate::chat::hooks::HookRunStatus;
use crate::ui::{style, text};

use super::super::super::Grid;
use super::super::{CardCols, truncate_with_ellipsis, visible_row};
use super::tree::{self, Node, Section};
use super::{
    Segment, TREE_COLS, header_with_verb, muted_markdown_lines, put_segments,
    sample_markdown_source, segments_cols, wrap_spans,
};

/// 工具卡片挂载 Hook 的可点击区域（相对卡片首行偏移）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HookClickRegion {
    pub(crate) offset: usize,
    pub(crate) rows: usize,
    pub(crate) cols: CardCols,
}

struct HookBodyLayout {
    layout: tree::Layout,
    /// 仅当 `!expanded && has_anomalous` 时为 `Some(cols)`，用于绑定 1 行紧凑异常点击区。
    alert_cols: Option<Option<(u16, u16)>>,
}

/// 计算指定工具调用在当前宽度下的纯标题行文本列区间（不含 Hook 徽标）。
fn header_cols_of(call: &ToolCallView, width: u16) -> Option<(u16, u16)> {
    if width == 0 {
        return None;
    }
    match call.detail.as_deref() {
        Some(ToolDetailView::Command(_)) => {
            let segs = header_with_verb(call, width, 0, true, text::agent::VERB_EXEC_COMMAND, None);
            super::super::text_cols::segment_cols(&segs)
        }
        Some(ToolDetailView::Interaction(view)) => {
            let segs = header_with_verb(
                call,
                width,
                0,
                true,
                text::agent::interaction_verb(view.action),
                None,
            );
            super::super::text_cols::segment_cols(&segs)
        }
        Some(ToolDetailView::Plan(_)) => {
            let segs = header_with_verb(
                call,
                width,
                0,
                true,
                text::agent::VERB_UPDATE_TODO,
                super::plan::status_of(call),
            );
            super::super::text_cols::segment_cols(&segs)
        }
        Some(ToolDetailView::Ask(_)) => {
            let segs = header_with_verb(
                call,
                width,
                0,
                true,
                text::agent::VERB_TOOL_ASK,
                super::ask::status_of(call),
            );
            super::super::text_cols::segment_cols(&segs)
        }
        Some(ToolDetailView::Subagent(_)) => super::subagent::header_cols(call, width),
        Some(ToolDetailView::Hybrid(view)) => super::hybrid::header_cols(call, view, width),
        Some(ToolDetailView::External(view)) => super::external::header_cols(call, view, width),
        Some(ToolDetailView::Search(view)) => super::search::header_cols(call, view, width),
        Some(ToolDetailView::Mcp(_)) => super::mcp::header_cols(call, width),
        Some(ToolDetailView::Skill(_)) => super::skill::header_cols(call, width),
        Some(ToolDetailView::WebSearch(view)) => super::web_search::header_cols(call, view, width),
        Some(ToolDetailView::Cwd(_)) => super::cwd::header_cols(call, width),
        Some(ToolDetailView::WorkMode(_)) => super::work_mode::header_cols(call, width),
        Some(ToolDetailView::File(_)) if super::file_diff::is_card(call) => {
            super::file_diff::header_cols(call, width)
        }
        None if call.name == "change_directory" => super::cwd::header_cols(call, width),
        None if super::work_mode::is_work_mode_tool_name(&call.name) => {
            super::work_mode::header_cols(call, width)
        }
        Some(ToolDetailView::File(_)) | None => super::file_summary::header_cols(call, width),
    }
}

/// 计算工具标题行尾部的 Hook 徽标分段与可点击列区间 `(base_end, click_start, click_end, segments)`。
fn header_badge(
    call: &ToolCallView,
    hooks: &[&HookEventView],
    width: u16,
) -> Option<(u16, u16, u16, Vec<Segment>)> {
    if hooks.is_empty() || width == 0 {
        return None;
    }
    let (_, base_end) = header_cols_of(call, width)?;
    let remaining = usize::from(width).saturating_sub(usize::from(base_end));
    if remaining < 2 {
        return None;
    }
    let total = hooks.len();
    let blocked = hooks
        .iter()
        .filter(|e| e.status == HookRunStatus::Blocked)
        .count();
    let failed = hooks
        .iter()
        .filter(|e| e.status == HookRunStatus::Failed)
        .count();
    let stopped = hooks
        .iter()
        .filter(|e| e.status == HookRunStatus::Stopped)
        .count();
    let anomalous = blocked + failed + stopped > 0;
    let badge_style = if failed > 0 || stopped > 0 {
        style::agent_fail()
    } else if blocked > 0 {
        style::agent_warn()
    } else {
        style::muted()
    };
    let raw_label = if anomalous {
        text::hooks::tool_hook_badge_anomalous(total, blocked, failed, stopped)
    } else {
        text::hooks::summary_hooks_label(total)
    };
    let full = format!("· {raw_label}");
    let avail = remaining - 1;
    let fitted = if full.width() <= avail {
        full
    } else if avail >= 5 {
        truncate_with_ellipsis(&full, avail)
    } else {
        return None;
    };
    let fitted_w = u16::try_from(fitted.width()).unwrap_or(u16::MAX);
    if fitted_w == 0 {
        return None;
    }
    let click_start = base_end.saturating_add(1);
    let click_end = click_start.saturating_add(fitted_w).min(width);
    if click_end <= click_start {
        return None;
    }
    let mut segs = vec![Segment::new(" ", style::muted())];
    if let Some(rest) = fitted.strip_prefix("· ") {
        segs.push(Segment::new("· ", style::muted()));
        segs.push(Segment::new(rest.to_string(), badge_style));
    } else {
        segs.push(Segment::new(fitted, badge_style));
    }
    Some((base_end, click_start, click_end, segs))
}

fn primary_anomalous_hook<'a>(hooks: &[&'a HookEventView]) -> Option<&'a HookEventView> {
    hooks
        .iter()
        .copied()
        .find(|e| matches!(e.status, HookRunStatus::Failed | HookRunStatus::Stopped))
        .or_else(|| hooks.iter().copied().find(|e| e.is_anomalous()))
}

fn hook_compact_summary(event: &HookEventView) -> Option<String> {
    let raw = [
        event.summary_text.as_str(),
        event.executed_content.as_str(),
        event.status_message.as_deref().unwrap_or(""),
        event.target_summary.as_deref().unwrap_or(""),
        event.trigger_detail.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .map(str::trim)
    .find(|s| !s.is_empty())?;
    let collapsed: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!collapsed.is_empty()).then_some(collapsed)
}

fn hook_expanded_summary(event: &HookEventView) -> Option<&str> {
    [
        event.executed_content.as_str(),
        event.summary_text.as_str(),
        event.status_message.as_deref().unwrap_or(""),
        event.target_summary.as_deref().unwrap_or(""),
        event.trigger_detail.as_deref().unwrap_or(""),
    ]
    .into_iter()
    .map(str::trim)
    .find(|s| !s.is_empty())
}

fn build_body_layout(hooks: &[&HookEventView], width: u16, expanded: bool) -> HookBodyLayout {
    if hooks.is_empty() || width == 0 {
        return HookBodyLayout {
            layout: tree::layout(&[], 0),
            alert_cols: None,
        };
    }

    if !expanded {
        let Some(alert) = primary_anomalous_hook(hooks) else {
            return HookBodyLayout {
                layout: tree::layout(&[], 0),
                alert_cols: None,
            };
        };
        let body_w = tree::content_width(width);
        let alert_style = match alert.status {
            HookRunStatus::Blocked => style::agent_warn(),
            _ => style::agent_fail(),
        };
        let head = format!(
            "{}{}{}",
            text::hooks::tool_hook_alert_prefix(alert.status),
            text::LX_CHAT_TOOL_STATUS_SEP,
            alert.event_name.pascal_name()
        );
        let head_w = head.width();
        let spans = if head_w >= body_w {
            vec![Segment::new(
                truncate_with_ellipsis(&head, body_w),
                alert_style,
            )]
        } else if let Some(summary) = hook_compact_summary(alert) {
            let sep = text::LX_CHAT_TOOL_STATUS_SEP;
            let sep_w = sep.width();
            let avail = body_w.saturating_sub(head_w + sep_w);
            if avail >= 2 {
                vec![
                    Segment::new(head, alert_style),
                    Segment::new(sep, style::muted()),
                    Segment::new(truncate_with_ellipsis(&summary, avail), style::muted()),
                ]
            } else {
                vec![Segment::new(head, alert_style)]
            }
        } else {
            vec![Segment::new(head, alert_style)]
        };
        let layout = tree::layout(&[Section::fixed(vec![Node::new(spans)])], width);
        let alert_cols = layout.row_cols().into_iter().next().unwrap_or(None);
        return HookBodyLayout {
            layout,
            alert_cols: Some(alert_cols),
        };
    }

    let total_dur_ms: u64 = hooks
        .iter()
        .map(|h| h.duration_ms)
        .fold(0u64, u64::saturating_add);
    let header_text = text::hooks::tool_hook_subtree_header(hooks.len(), total_dur_ms);
    let body_w = tree::content_width(width);
    let body_w_u16 = u16::try_from(body_w).unwrap_or(u16::MAX).max(1);
    let mut lines: Vec<Vec<Segment>> =
        wrap_spans(&[Segment::new(header_text, style::muted())], body_w);

    for event in hooks {
        let (meta_style, status_tag) = match event.status {
            HookRunStatus::Completed => (style::muted(), None),
            HookRunStatus::Blocked => (style::agent_warn(), Some("blocked")),
            HookRunStatus::Failed => (style::agent_fail(), Some("failed")),
            HookRunStatus::Stopped => (style::agent_fail(), Some("stopped")),
        };
        let dur = text::agent::duration_label(event.duration_ms);
        let meta = if let Some(tag) = status_tag {
            format!(
                "• {} · {dur} ({}, {}, {tag})",
                event.event_name.pascal_name(),
                event.source_label,
                event.handler_type.as_str()
            )
        } else {
            format!(
                "• {} · {dur} ({}, {})",
                event.event_name.pascal_name(),
                event.source_label,
                event.handler_type.as_str()
            )
        };
        let Some(summary_raw) = hook_expanded_summary(event) else {
            lines.extend(wrap_spans(&[Segment::new(meta, meta_style)], body_w));
            continue;
        };
        let md_w = body_w_u16.saturating_sub(2).max(1);
        let md_lines = muted_markdown_lines(&sample_markdown_source(summary_raw), md_w);
        if md_lines.is_empty() {
            lines.extend(wrap_spans(&[Segment::new(meta, meta_style)], body_w));
        } else if md_lines.len() == 1
            && meta
                .width()
                .saturating_add(2)
                .saturating_add(segments_cols(&md_lines[0]))
                <= body_w
        {
            let mut row = Vec::with_capacity(1 + md_lines[0].len());
            row.push(Segment::new(format!("{meta}: "), meta_style));
            row.extend(md_lines.into_iter().next().unwrap_or_default());
            lines.push(row);
        } else {
            lines.extend(wrap_spans(
                &[Segment::new(format!("{meta}:"), meta_style)],
                body_w,
            ));
            for md_line in md_lines {
                let mut row = Vec::with_capacity(1 + md_line.len());
                row.push(Segment::new("  ", style::muted()));
                row.extend(md_line);
                lines.push(row);
            }
        }
    }

    HookBodyLayout {
        layout: tree::layout(&[Section::fixed(vec![Node::block(lines)])], width),
        alert_cols: None,
    }
}

/// 返回工具卡片挂载 Hook 所需的额外物理行数与 `CardTarget::ToolHooks` 点击区域。
pub(crate) fn hooks_rows_and_regions(
    call: &ToolCallView,
    hooks: &[&HookEventView],
    width: u16,
    base_rows: usize,
    expanded: bool,
) -> (usize, Vec<HookClickRegion>) {
    if hooks.is_empty() || width == 0 || base_rows == 0 {
        return (0, Vec::new());
    }
    let mut regions = Vec::with_capacity(2);
    if let Some((_, click_start, click_end, _)) = header_badge(call, hooks, width) {
        regions.push(HookClickRegion {
            offset: 0,
            rows: 1,
            cols: CardCols::Text(vec![Some((click_start, click_end))]),
        });
    }
    let body = build_body_layout(hooks, width, expanded);
    let extra_rows = body.layout.rows.len();
    if let Some(alert_cols) = body.alert_cols
        && extra_rows > 0
    {
        regions.push(HookClickRegion {
            offset: base_rows,
            rows: 1,
            cols: CardCols::Text(vec![alert_cols]),
        });
    }
    (extra_rows, regions)
}

/// 在已绘制的工具标题行尾部追加 `· N hooks` / 异常徽标。
pub(super) fn draw_header_badge(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    header_row: usize,
    call: &ToolCallView,
    hooks: &[&HookEventView],
) {
    let Some(y) = visible_row(rect, scroll, header_row) else {
        return;
    };
    let Some((base_end, _, _, segs)) = header_badge(call, hooks, rect.width) else {
        return;
    };
    let x = rect.x.saturating_add(base_end);
    let avail = rect.width.saturating_sub(base_end);
    if avail > 0 {
        put_segments(grid, x, y, avail, &segs);
    }
}

/// 若底部存在挂载 Hook 分支，将原工具树末梢的 `└─` 转换为 `├─` 并为其续行补齐 `│`，随后绘制 Hook 树体。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_body_hooks(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    row_index: &mut usize,
    base_start: usize,
    base_end: usize,
    call: &ToolCallView,
    hooks: &[&HookEventView],
    expanded: bool,
) {
    let body = build_body_layout(hooks, rect.width, expanded);
    if body.layout.rows.is_empty() {
        return;
    }
    patch_trailing_branch_connectors(grid, rect, scroll, base_start, base_end, call);
    tree::draw(grid, rect, scroll, row_index, &body.layout.rows);
}

fn patch_trailing_branch_connectors(
    grid: &mut Grid,
    rect: Rect,
    scroll: usize,
    base_start: usize,
    base_end: usize,
    call: &ToolCallView,
) {
    if usize::from(rect.width) <= TREE_COLS || base_end <= base_start.saturating_add(1) {
        return;
    }
    let body_has_tree =
        !super::file_diff::is_card(call) || super::file_diff::uses_body_tree(call, rect.width);
    let conn_style = style::chat_notice_connector();
    for r in (base_start + 1)..base_end {
        let Some(y) = visible_row(rect, scroll, r) else {
            continue;
        };
        let c2 = grid.cell(rect.x.saturating_add(2), y).ch;
        let c3 = grid.cell(rect.x.saturating_add(3), y).ch;
        if c2 == '└' && c3 == '─' {
            let existing = grid.cell(rect.x.saturating_add(2), y).style;
            grid.set(rect.x.saturating_add(2), y, '├', existing);
        } else if body_has_tree
            && (0..5u16).all(|dx| grid.cell(rect.x.saturating_add(dx), y).ch == ' ')
        {
            grid.set(rect.x.saturating_add(2), y, '│', conn_style);
        }
    }
}
