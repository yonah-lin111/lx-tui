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

/// 生成中占位卡（整行橙黄，支持窄屏折行；`elapsed_ms` 由 tick 每秒更新）。
pub(super) fn running_card(pending: &RecapPending, width: u16) -> SystemCard {
    // 强制空心相：占位行不是「已完成」，不能画实心菱形。
    let mark = StepMark::Running.segment(StepKind::System, text::agent::STEP_BREATH_TICKS, true);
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
