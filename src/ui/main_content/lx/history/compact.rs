//! 上下文压缩提示（compact checkpoint）的物理行布局与绘制。
//!
//! 系统事件步骤卡片（与 [`super::model_switch`] / [`super::rewind`] 共用
//! [`super::system_event::SystemCard`]）：
//! - 标题行：菱形标记 `◆`（`StepKind::System`）+ `Context compacted · HH:MM`（标题 `chat_system_event`，时间 `muted`）；
//! - 元信息默认可见：`  ├─ gpt-5 · covered sequence 0–7`（report 为 `  ├─ gpt-5`）；
//! - 正文只有压缩摘要是折叠项：折叠态保留前
//!   [`super::system_event::CONTENT_PREVIEW_ROWS`] 行 + `… N more lines`，
//!   展开后铺开全部（压暗 Markdown，与工具输出同一套交互）；
//! - 运行中仍是单行状态：`◇ Compacting context... · 3s`（整行橙黄）。
//!
//! 快照行数、点击面与绘制数据都从 [`SystemCard`] 取，绝不各算一份。

use ratatui::layout::Rect;

use crate::app::state::{CompactNoticeKind, CompactNoticeView, LxCompact};
use crate::ui::main_content::lx::Grid;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};
use super::visible_row;

/// 已完成检查点/自动压缩/轻量清理的卡片（折叠 / 展开同一构造器）。
///
/// - 手动 `/compact` 与 `/report` 保持原有「标题 + 常显元信息 + 2 行预览」样式；
/// - 其余自动压缩与清理（`AutoCompletedPrefix` / `AutoInTurn` / `ContextTrimmed`）走 Style A：
///   折叠态严格 1 行（`◆ <Title> · <meta> · HH:MM`），点击整行展开树体，再点收起。
pub(super) fn build(
    notice: &CompactNoticeView,
    count: usize,
    width: u16,
    expanded: bool,
) -> SystemCard {
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let time_label = crate::platform::local_time_label(notice.created_at_ms);
    match notice.kind {
        CompactNoticeKind::Manual | CompactNoticeKind::Report => {
            let header = vec![
                Segment::new(
                    format!("{mark}{}", notice_title(notice, count)),
                    style::chat_system_event(),
                ),
                Segment::new(format!(" · {time_label}"), style::muted()),
            ];
            let meta = description(notice);
            let fixed = if meta.is_empty() {
                Vec::new()
            } else {
                vec![Node::text(meta, style::muted())]
            };
            let summary = super::tool::muted_markdown_lines(&notice.summary, body_width(width));
            SystemCard::new(width, header, fixed, summary, expanded)
        }
        CompactNoticeKind::AutoCompletedPrefix => {
            let short_meta = notice
                .header_meta
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or_else(|| notice.short_range_label(), str::to_string);
            let header = vec![
                Segment::new(
                    format!("{mark}{}", text::LX_AUTO_COMPACT_TITLE),
                    style::chat_system_event(),
                ),
                Segment::new(format!(" · {short_meta} · {time_label}"), style::muted()),
            ];
            let meta = notice
                .detail_meta
                .clone()
                .unwrap_or_else(|| description(notice));
            let mut nodes = Vec::new();
            if !meta.is_empty() {
                nodes.push(Node::text(meta, style::muted()));
            }
            let summary = super::tool::muted_markdown_lines(&notice.summary, body_width(width));
            if !summary.is_empty() {
                nodes.push(Node::block(summary));
            }
            SystemCard::collapsible_sections(width, header, nodes, expanded)
        }
        CompactNoticeKind::AutoInTurn => {
            let short_meta = notice
                .header_meta
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or_else(|| text::LX_IN_TURN_SHORT_RANGE.to_string(), str::to_string);
            let header = vec![
                Segment::new(
                    format!("{mark}{}", text::LX_IN_TURN_COMPACT_TITLE),
                    style::chat_system_event(),
                ),
                Segment::new(format!(" · {short_meta} · {time_label}"), style::muted()),
            ];
            let meta = notice.detail_meta.clone().unwrap_or_else(|| {
                let model = notice.model_label.trim();
                if model.is_empty() {
                    text::LX_IN_TURN_ONLY_LABEL.to_string()
                } else {
                    format!("{model} · {}", text::LX_IN_TURN_ONLY_LABEL)
                }
            });
            let mut nodes = Vec::new();
            if !meta.is_empty() {
                nodes.push(Node::text(meta, style::muted()));
            }
            let summary = super::tool::muted_markdown_lines(&notice.summary, body_width(width));
            if !summary.is_empty() {
                nodes.push(Node::block(summary));
            }
            SystemCard::collapsible_sections(width, header, nodes, expanded)
        }
        CompactNoticeKind::ContextTrimmed => {
            let mut header = vec![Segment::new(
                format!("{mark}{}", text::LX_CONTEXT_TRIMMED_TITLE),
                style::chat_system_event(),
            )];
            if let Some(short_meta) = notice.header_meta.as_deref().filter(|s| !s.is_empty()) {
                header.push(Segment::new(
                    format!(" · {short_meta} · {time_label}"),
                    style::muted(),
                ));
            } else {
                header.push(Segment::new(format!(" · {time_label}"), style::muted()));
            }
            let mut nodes = Vec::new();
            if let Some(meta) = notice.detail_meta.as_deref().filter(|s| !s.is_empty()) {
                nodes.push(Node::text(meta.to_string(), style::muted()));
            }
            let detail_width = usize::from(body_width(width)).max(1);
            let mut lines: Vec<Vec<Segment>> = Vec::new();
            for raw in notice.summary.lines().filter(|l| !l.trim().is_empty()) {
                let wrapped = super::tool::wrap_spans(
                    &[Segment::new(raw.to_string(), style::muted())],
                    detail_width,
                );
                lines.extend(wrapped);
            }
            if !lines.is_empty() {
                nodes.push(Node::block(lines));
            }
            SystemCard::collapsible_sections(width, header, nodes, expanded)
        }
    }
}

/// 运行中压缩请求的单行分段（整行同色橙黄）。
fn running_header_segments(
    compact: &LxCompact,
    loading_frame: usize,
    animating: bool,
) -> Vec<Segment> {
    let mark = StepMark::Running.segment(StepKind::System, loading_frame, animating);
    let title = if compact.running_report {
        text::chat::REPORTING_LABEL
    } else {
        text::chat::COMPACTING_LABEL
    };
    let mut segments = vec![
        Segment::new(mark, style::chat_step_mark_alive()),
        Segment::new(title, style::chat_step_label_alive()),
    ];
    if let Some(elapsed) = compact.elapsed_ms.filter(|&ms| ms > 0) {
        let dur = text::format_duration_seconds(elapsed);
        segments.push(Segment::new(
            format!(" · {dur}"),
            style::chat_step_label_alive(),
        ));
    }
    segments
}

/// 运行中压缩占用的行数（与 [`draw_running`] 同口径）。
pub(super) fn running_rows(compact: &LxCompact, width: u16) -> usize {
    let segments = running_header_segments(compact, 0, false);
    super::tool::wrap_spans(&segments, usize::from(width)).len()
}

/// 标题（连续多条合并为 `Context compacted xN` / `Report xN`）。
pub(super) fn title(count: usize) -> String {
    text::compact_notice_title(count)
}

/// 按条目类型取标题。
fn notice_title(notice: &CompactNoticeView, count: usize) -> String {
    if notice.report {
        text::report_notice_title(count)
    } else {
        title(count)
    }
}

/// 单行元信息：`<model> · <range>`（report 仅 `<model>`）；已撤销条目追加 ` · reverted`。
pub(super) fn description(notice: &CompactNoticeView) -> String {
    let mut parts: Vec<String> = Vec::new();
    let model = notice.model_label.trim();
    if !model.is_empty() {
        parts.push(model.to_string());
    }
    if !notice.report {
        parts.push(range_line(notice));
    }
    if !notice.active {
        parts.push("reverted".to_string());
    }
    parts.join(" · ")
}

/// 覆盖范围行。
fn range_line(notice: &CompactNoticeView) -> String {
    let range = if notice.auto && notice.start_sequence == 0 && notice.end_sequence == 0 {
        text::LX_COMPACT_AUTO_RANGE.to_string()
    } else {
        notice.range_label()
    };
    format!("{} {range}", text::LX_COMPACT_RANGE_LABEL)
}

/// 绘制正在运行的压缩提示并推进行号。
pub(super) fn draw_running(
    grid: &mut Grid,
    compact: &LxCompact,
    content: Rect,
    scroll: usize,
    row_index: &mut usize,
    loading_frame: usize,
    animating: bool,
) {
    let segments = running_header_segments(compact, loading_frame, animating);
    for line in super::tool::wrap_spans(&segments, usize::from(content.width)) {
        if let Some(y) = visible_row(content, scroll, *row_index) {
            super::tool::put_segments(grid, content.x, y, content.width, &line);
        }
        *row_index += 1;
    }
}
