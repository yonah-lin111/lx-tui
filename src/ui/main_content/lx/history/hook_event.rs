//! 运行时 Hook 卡片（`LiveHookRun` 呼吸态与 `HookEventView` 终态持久化卡片）的布局与绘制。
//!
//! - 运行中（>300ms 露出 / 600ms quiet linger）：`◇ Hook running · <Event>` + `  └─ <status_message>`
//! - 终态留卡（阻塞 / 失败 / 停止 / SystemMessage 提示）：复用 [`SystemCard`]，
//!   点击正文超过 [`CONTENT_PREVIEW_ROWS`] 时展开/折叠。

use std::collections::BTreeSet;

use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::state::{HookEventView, LxHooksState};
use crate::chat::hooks::HookRunStatus;
use crate::ui::main_content::lx::Grid;
use crate::ui::main_content::lx::history::tool::tree::{self, Node, Preview, Section};
use crate::ui::main_content::lx::history::tool::{Segment, put_segments, wrap_spans};
use crate::ui::main_content::lx::history::{StepKind, StepMark, truncate_with_ellipsis};
use crate::ui::{style, text};

use super::system_event::{ClickSpan, SystemCard, body_width};
use super::visible_row;

const META_SAMPLE_CHARS: usize = 120;
/// 折叠态 `└─` 执行内容仅展示首行（超出时显示 `… N more lines` 可点击展开）。
const HOOK_PREVIEW_ROWS: usize = 1;

fn hook_title_meta(status: HookRunStatus) -> (StepMark, &'static str, Style) {
    match status {
        HookRunStatus::Blocked => (
            StepMark::Interrupted,
            text::LX_HOOK_BLOCKED_TITLE,
            style::agent_warn(),
        ),
        HookRunStatus::Failed => (
            StepMark::Failed,
            text::LX_HOOK_FAILED_TITLE,
            style::agent_fail(),
        ),
        HookRunStatus::Stopped => (
            StepMark::Failed,
            text::LX_HOOK_STOPPED_TITLE,
            style::agent_fail(),
        ),
        HookRunStatus::Completed => (StepMark::Done, text::LX_HOOK_NOTICE_TITLE, style::accent()),
    }
}

/// 组装至多一行 `├─` 目标摘要节点（参考 `Run command`：单行展示执行的命令/MCP/Prompt，超宽截断为单行，不堆叠冗余状态行）。
fn hook_meta_nodes_for_width(event: &HookEventView, max_cols: usize) -> Vec<Node> {
    let candidate = event
        .target_summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            event
                .trigger_detail
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            event
                .status_message
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let Some(raw) = candidate else {
        return Vec::new();
    };
    let single: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let limit = max_cols.max(8);
    vec![Node::text(
        truncate_with_ellipsis(&single, limit),
        style::chat_tool_param(),
    )]
}

/// 构建一条已持久化 Hook 事件的 [`SystemCard`]（来源/类型/耗时置于标题后缀，树体至多一行 `├─` 与一行折叠 `└─` 执行内容）。
pub(super) fn build(event: &HookEventView, width: u16, expanded: bool) -> SystemCard {
    let (mark, title_prefix, title_style) = hook_title_meta(event.status);
    let glyph = mark.segment(StepKind::System, 0, false);
    let event_name = event.event_name.pascal_name();
    let duration = format_hook_duration(event.duration_ms);
    let header = vec![
        Segment::new(format!("{glyph}{title_prefix} · {event_name}"), title_style),
        Segment::new(
            format!(
                " · {} · {} · {duration}",
                event.source_label,
                event.handler_type.as_str()
            ),
            style::muted(),
        ),
    ];

    let single_line_limit = tree::content_width(width).min(META_SAMPLE_CHARS);
    let meta = hook_meta_nodes_for_width(event, single_line_limit);
    let body_text = event.executed_content.trim();
    let content = if body_text.is_empty() {
        Vec::new()
    } else {
        super::tool::muted_markdown_lines(body_text, body_width(width))
    };

    SystemCard::new_with_preview(width, header, meta, content, expanded, HOOK_PREVIEW_ROWS)
}

/// 将连续多条 Hook 事件合并为一张分组卡片（`◆ Hooks · N calls · total_ms`），
/// 组内每条保留各自 `├─ <Event> · <source> · <type> · <duration>`、至多两行嵌套 `├─` 元信息与独立折叠 `└─` 执行内容。
pub(super) fn build_group(
    events: &[&HookEventView],
    width: u16,
    expanded_ids: &BTreeSet<String>,
) -> SystemCard {
    if events.len() == 1 {
        let event = events[0];
        return build(event, width, expanded_ids.contains(&event.id));
    }
    let worst = events
        .iter()
        .map(|e| e.status)
        .max_by_key(|status| match status {
            HookRunStatus::Completed => 0,
            HookRunStatus::Blocked => 1,
            HookRunStatus::Stopped => 2,
            HookRunStatus::Failed => 3,
        })
        .unwrap_or(HookRunStatus::Completed);
    let (mark, _, title_style) = hook_title_meta(worst);
    let glyph = mark.segment(StepKind::System, 0, false);
    let total_ms: u64 = events.iter().map(|e| e.duration_ms).sum();
    let blocked_count = events
        .iter()
        .filter(|e| e.status == HookRunStatus::Blocked)
        .count();
    let stopped_count = events
        .iter()
        .filter(|e| e.status == HookRunStatus::Stopped)
        .count();
    let failed_count = events
        .iter()
        .filter(|e| e.status == HookRunStatus::Failed)
        .count();

    let mut suffix = format!(
        " · {} calls · {}",
        events.len(),
        format_hook_duration(total_ms)
    );
    if blocked_count > 0 {
        suffix.push_str(&format!(" · {blocked_count} blocked"));
    }
    if stopped_count > 0 {
        suffix.push_str(&format!(" · {stopped_count} stopped"));
    }
    if failed_count > 0 {
        suffix.push_str(&format!(" · {failed_count} failed"));
    }
    let header = vec![
        Segment::new(format!("{glyph}Hooks"), title_style),
        Segment::new(suffix, style::muted()),
    ];
    let header_rows = wrap_spans(&header, usize::from(width)).len();

    let nested_width = u16::try_from(tree::nested_content_width(width)).unwrap_or(u16::MAX);
    let mut all_rows: Vec<tree::Row> = Vec::new();
    let mut extra_clicks: Vec<(String, bool, ClickSpan)> = Vec::new();

    for (idx, event) in events.iter().enumerate() {
        let is_last = idx + 1 == events.len();
        let expanded = expanded_ids.contains(&event.id);
        let (_, _, item_style) = hook_title_meta(event.status);
        let title_style = if event.status == HookRunStatus::Completed {
            style::text()
        } else {
            item_style
        };
        let status_tag = match event.status {
            HookRunStatus::Completed => "",
            HookRunStatus::Blocked => " · blocked",
            HookRunStatus::Stopped => " · stopped",
            HookRunStatus::Failed => " · failed",
        };
        let item_title = vec![
            Segment::new(event.event_name.pascal_name().to_string(), title_style),
            Segment::new(
                format!(
                    " · {} · {} · {}{}",
                    event.source_label,
                    event.handler_type.as_str(),
                    format_hook_duration(event.duration_ms),
                    status_tag
                ),
                style::muted(),
            ),
        ];

        let meta =
            hook_meta_nodes_for_width(event, usize::from(nested_width).min(META_SAMPLE_CHARS));
        let mut fixed_nodes = vec![Node::new(item_title)];
        let fixed_count = 1 + meta.len();
        fixed_nodes.extend(meta);

        let mut sections = vec![Section::fixed(fixed_nodes)];
        let body_text = event.executed_content.trim();
        let content_lines = if body_text.is_empty() {
            Vec::new()
        } else {
            super::tool::muted_markdown_lines(body_text, nested_width)
        };
        let foldable = content_lines.len() > HOOK_PREVIEW_ROWS;
        if !content_lines.is_empty() {
            sections.push(Section::new(
                vec![Node::block(content_lines)],
                (!expanded).then(|| Preview::head(HOOK_PREVIEW_ROWS)),
            ));
        }

        let layout = tree::layout_in_group_final(&sections, width, 1, is_last);
        let item_base_row = header_rows + all_rows.len();
        if foldable
            && let Some(&first) = layout.node_rows.get(fixed_count)
            && layout.rows.len() > first
        {
            let cols = layout.row_cols().get(first..).unwrap_or(&[]).to_vec();
            let span = ClickSpan {
                offset: item_base_row + first,
                rows: layout.rows.len().saturating_sub(first),
                cols,
            };
            if span.rows > 0 {
                extra_clicks.push((event.id.clone(), expanded, span));
            }
        }
        all_rows.extend(layout.rows);
        if !is_last {
            all_rows.push(tree::Row::connector_spacer());
        }
    }

    SystemCard::from_group_rows(width, header, all_rows, extra_clicks)
}

/// 计算内存中所有历史区可见的运行态 Hook 条目占用总行数。
pub(super) fn live_runs_rows(hooks: &LxHooksState, width: u16) -> usize {
    let mut rows = 0usize;
    let visible: Vec<_> = hooks
        .live_runs
        .iter()
        .filter(|run| run.is_history_visible())
        .collect();
    for (idx, run) in visible.iter().enumerate() {
        if idx > 0 {
            rows += 1;
        }
        let header = live_header_text(run.event_name.pascal_name());
        let header_lines = wrap_spans(
            &[Segment::new(
                format!("◇ {header}"),
                style::chat_step_mark_alive(),
            )],
            usize::from(width),
        );
        rows += header_lines.len();
        if let Some(msg) = live_detail_text(run.status_message.as_deref()) {
            let tree_layout = tree::layout(
                &[Section::fixed(vec![Node::text(msg, style::muted())])],
                width,
            );
            rows += tree_layout.rows.len();
        }
    }
    rows
}

/// 绘制内存中所有历史区可见的运行态 Hook 条目（呼吸态 `◇ Hook running · <Event>`）。
pub(super) fn draw_live_runs(
    grid: &mut Grid,
    hooks: &LxHooksState,
    content: Rect,
    scroll: usize,
    row_index: &mut usize,
    loading_frame: usize,
    animating: bool,
) {
    let visible: Vec<_> = hooks
        .live_runs
        .iter()
        .filter(|run| run.is_history_visible())
        .collect();
    for (idx, run) in visible.iter().enumerate() {
        if idx > 0 {
            *row_index += 1;
        }
        let mark = StepMark::Running.segment(StepKind::System, loading_frame, animating);
        let title_style: Style = StepMark::Running.style(StepKind::System, false);
        let header = format!("{mark}{}", live_header_text(run.event_name.pascal_name()));
        let lines = wrap_spans(
            &[Segment::new(header, title_style)],
            usize::from(content.width),
        );
        for line in &lines {
            if let Some(y) = visible_row(content, scroll, *row_index) {
                put_segments(grid, content.x, y, content.width, line);
            }
            *row_index += 1;
        }
        if let Some(msg) = live_detail_text(run.status_message.as_deref()) {
            let tree_layout = tree::layout(
                &[Section::fixed(vec![Node::text(msg, style::muted())])],
                content.width,
            );
            tree::draw(grid, content, scroll, row_index, &tree_layout.rows);
        }
    }
}

fn live_header_text(event_name: &str) -> String {
    format!("{} · {event_name}", text::LX_HOOK_RUNNING_TITLE)
}

fn live_detail_text(status_message: Option<&str>) -> Option<String> {
    status_message
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn format_hook_duration(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        format!("{duration_ms}ms")
    } else {
        super::format_duration(i64::try_from(duration_ms).unwrap_or(i64::MAX))
    }
}
