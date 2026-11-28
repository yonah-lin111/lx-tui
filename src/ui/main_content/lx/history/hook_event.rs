//! 运行时 Hook 卡片（`LiveHookRun` 呼吸态与 `HookEventView` 终态持久化卡片）的布局与绘制。
//!
//! - 运行中（>300ms 露出 / 600ms quiet linger）：`◇ Hook running · <Event>` + `  └─ <status_message>`
//! - 终态留卡（阻塞 / 失败 / 停止 / SystemMessage 提示）：复用 [`SystemCard`]，
//!   点击正文超过 [`CONTENT_PREVIEW_ROWS`] 时展开/折叠。

use ratatui::layout::Rect;
use ratatui::style::Style;

use crate::app::state::{HookEventView, LxHooksState};
use crate::chat::hooks::HookRunStatus;
use crate::ui::main_content::lx::Grid;
use crate::ui::main_content::lx::history::tool::tree::{self, Node, Section};
use crate::ui::main_content::lx::history::tool::{Segment, put_segments, wrap_spans};
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};
use super::visible_row;

/// 构建一条已持久化 Hook 事件的 [`SystemCard`]（折叠 / 展开共用同一构造器）。
pub(super) fn build(event: &HookEventView, width: u16, expanded: bool) -> SystemCard {
    let (mark, title_prefix, title_style) = match event.status {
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
    };
    let glyph = mark.segment(StepKind::System, 0, false);
    let event_name = event.event_name.pascal_name();
    let header = vec![Segment::new(
        format!("{glyph}{title_prefix} · {event_name}"),
        title_style,
    )];

    let duration = format_hook_duration(event.duration_ms);
    let meta_line = format!(
        "source: {} · {} · {}",
        event.source_label,
        event.handler_type.as_str(),
        duration
    );
    let meta = vec![Node::text(meta_line, style::muted())];

    let body_text = event.summary_text.trim();
    let content = if body_text.is_empty() {
        Vec::new()
    } else {
        super::tool::muted_markdown_lines(body_text, body_width(width))
    };

    SystemCard::new(width, header, meta, content, expanded)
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
