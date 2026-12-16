//! 消息尾部 recap 系统事件卡（`◆ Recap`）与生成中占位行。
//!
//! 复用 [`SystemCard`]：标题（`◆ Recap · HH:MM`）+ 单行常显元信息 + 可折叠摘要。
//! 摘要走思考块同款压暗 Markdown；生成中只画一行 `◇ Generating recap... · Ns`。

use crate::app::state::lx::{MessageRecapView, RecapPending};
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 已完成 recap 卡。
pub(super) fn build(recap: &MessageRecapView, width: u16, expanded: bool) -> SystemCard {
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let time_label = crate::platform::local_time_label(recap.created_at_ms);
    let header = vec![
        Segment::new(
            format!("{mark}{}", text::LX_RECAP_TITLE),
            style::chat_system_event(),
        ),
        Segment::new(format!(" · {time_label}"), style::muted()),
    ];
    let next = recap.next_action.trim();
    let model = recap.model_label.trim();
    let fixed = if !next.is_empty() {
        let mut segs = vec![
            Segment::new("next: ", style::muted()),
            Segment::new(next.to_string(), style::chat_tool_param()),
        ];
        if !model.is_empty() {
            segs.push(Segment::new(format!(" ({model})"), style::muted()));
        }
        vec![Node::new(segs)]
    } else if !model.is_empty() {
        vec![Node::text(model.to_string(), style::muted())]
    } else {
        Vec::new()
    };
    let summary = super::tool::muted_markdown_lines(&recap.summary, body_width(width));
    SystemCard::new(width, header, fixed, summary, expanded)
}

/// 生成中占位卡（整行橙黄，支持窄屏折行；`elapsed_ms` 由 tick 每秒更新，菱形随 `loading_frame` 呼吸闪烁）。
pub(super) fn running_card(
    pending: &RecapPending,
    width: u16,
    loading_frame: usize,
    animating: bool,
) -> SystemCard {
    let mark = StepMark::Running.segment(StepKind::System, loading_frame, animating);
    let dur = text::format_duration_seconds(i64::try_from(pending.elapsed_ms).unwrap_or(i64::MAX));
    let header = vec![
        Segment::new(mark, style::chat_step_mark_alive()),
        Segment::new(
            format!("{} · {dur}", text::LX_RECAP_RUNNING),
            style::chat_step_label_alive(),
        ),
    ];
    SystemCard::new(width, header, Vec::new(), Vec::new(), false)
}

/// 生成中占位行占用行数（与绘制共用同一套折行）。
pub(super) fn running_rows(pending: &RecapPending, width: u16) -> usize {
    running_card(pending, width, 0, false).rows()
}

/// 绘制生成中占位行（实时消费 `loading_frame` 与 `animating`，对齐 `compact::draw_running`）。
pub(super) fn draw_running(
    pending: &RecapPending,
    grid: &mut crate::ui::main_content::lx::Grid,
    rect: ratatui::layout::Rect,
    scroll: usize,
    row: &mut usize,
    loading_frame: usize,
    animating: bool,
) {
    let card = running_card(pending, rect.width, loading_frame, animating);
    card.draw(grid, rect, scroll, row);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_card_diamond_blinks_with_loading_frame() {
        let pending = RecapPending {
            message_id: "a-1".into(),
            generation: 1,
            manual: true,
            started_at: std::time::Instant::now(),
            elapsed_ms: 3_000,
        };
        let solid = running_card(&pending, 60, 0, true);
        let hollow = running_card(&pending, 60, text::agent::STEP_BREATH_TICKS, true);
        assert_eq!(solid.rows(), 1);
        assert_eq!(hollow.rows(), 1);
        assert_ne!(
            format!("{solid:?}"),
            format!("{hollow:?}"),
            "running recap diamond must alternate between solid and hollow frames"
        );
    }
}
