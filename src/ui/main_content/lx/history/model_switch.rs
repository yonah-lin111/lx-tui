//! 模型切换提示（model switch notice）的物理行布局与绘制。
//!
//! 系统事件步骤卡片（与 [`super::compact`] / [`super::rewind`] 共用
//! [`super::system_event::SystemCard`]）：
//! - 标题行：菱形标记 `◆`（`StepKind::System`）+ `Model switched · HH:MM`（标题 `chat_system_event`，时间 `muted`）；
//! - 元信息默认可见：去重合并为单行 `<from> → <to>`（有变更来源时追加 ` (<sources>)`）；
//! - 正文只有注入的系统提示词是折叠项：折叠态保留前
//!   [`super::system_event::CONTENT_PREVIEW_ROWS`] 行 + `… N more lines`，
//!   展开后铺开全部（压暗 Markdown，与工具输出同一套交互）。
//!
//! 快照行数、点击面与绘制数据都从 [`SystemCard`] 取。

use crate::app::state::ModelSwitchNoticeView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 合并区间内去重保序的变更指令源（中间切换的 `core/model` 不能丢）。
fn merged_sources(slice: &[ModelSwitchNoticeView]) -> Vec<String> {
    let mut sources: Vec<String> = Vec::new();
    for notice in slice {
        for source in &notice.updated_sources {
            if !sources.contains(source) {
                sources.push(source.clone());
            }
        }
    }
    sources
}

/// 单行跃迁摘要节点（不随正文折叠）：`<from> → <to>`（或无 `from` 时 `→ <to>`），有指令源时追加 ` (<sources>)`，箭头单独强调着色。
///
/// 连续多次切换合并时只取首条的切换前模型与末条的目标模型，不再累加中间链条；
/// 回环切换（`A → B → A`）如实保留为 `A → A`。
fn transition_node(slice: &[ModelSwitchNoticeView]) -> Option<Node> {
    let last = slice.last()?;
    let first_from = slice
        .first()
        .and_then(|first| first.from_label.as_deref())
        .map(str::trim)
        .filter(|label| !label.is_empty());
    let to = last.target_display_with_variant();
    let mut spans = match first_from {
        Some(prev) => vec![
            Segment::new(prev, style::muted()),
            Segment::new(text::agent::FILE_DIFF_MOVE_SEP, style::chat_system_event()),
            Segment::new(to, style::muted()),
        ],
        None => vec![
            Segment::new("→ ", style::chat_system_event()),
            Segment::new(to, style::muted()),
        ],
    };
    let sources = merged_sources(slice);
    if !sources.is_empty() {
        spans.push(Segment::new(
            format!(" ({})", sources.join(", ")),
            style::muted(),
        ));
    }
    Some(Node::new(spans))
}

/// 最后一次注入的系统提示词（正文折叠项）。
fn injected_prompt(slice: &[ModelSwitchNoticeView]) -> &str {
    slice
        .last()
        .map(|notice| notice.injected_prompt.trim())
        .unwrap_or("")
}

/// 卡片（折叠 / 展开同一构造器）。
pub(super) fn build(slice: &[ModelSwitchNoticeView], width: u16, expanded: bool) -> SystemCard {
    let mark = StepMark::Done.segment(StepKind::System, 0, false);
    let mut header = vec![Segment::new(
        format!("{mark}{}", title(slice.len())),
        style::chat_system_event(),
    )];
    if let Some(last) = slice.last() {
        let time_label = crate::platform::local_time_label(last.created_at_ms);
        header.push(Segment::new(format!(" · {time_label}"), style::muted()));
    }
    let meta: Vec<Node> = transition_node(slice).into_iter().collect();
    let prompt = super::tool::muted_markdown_lines(injected_prompt(slice), body_width(width));
    SystemCard::new(width, header, meta, prompt, expanded)
}

/// 标题（连续多条合并也只显示 `Model switched`）。
pub(super) fn title(_count: usize) -> String {
    text::LX_MODEL_SWITCH_NOTICE_TITLE.to_string()
}
