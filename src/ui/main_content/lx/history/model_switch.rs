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

/// 从 `from_label` 剥离尾部 ` (variant)` 后缀，提取纯模型展示名（供 `Context update` 的 `Model` 摘要行使用）。
fn base_model_label(label: Option<&str>, fallback_model: Option<&str>) -> Option<String> {
    if let Some(raw) = label.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((head, tail)) = raw.rsplit_once(" (")
            && tail.ends_with(')')
            && !head.trim().is_empty()
        {
            return Some(head.trim().to_string());
        }
        return Some(raw.to_string());
    }
    fallback_model
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 卡片（折叠 / 展开同一构造器）：
/// - 带用户锚点（`after_user_sequence.is_some()`）的新记录统一采用 `Context update` 卡片；
/// - 无锚点的旧独立记录维持原 `Model switched` 卡片与合并规则。
pub(super) fn build(slice: &[ModelSwitchNoticeView], width: u16, expanded: bool) -> SystemCard {
    if slice.len() == 1 && slice[0].after_user_sequence.is_some() {
        let notice = &slice[0];
        let model_changed = !notice.is_variant_only();
        let variant_changed = notice.from_variant != notice.to_variant;

        let mut from_model_text =
            base_model_label(notice.from_label.as_deref(), notice.from_model.as_deref());
        let mut to_model_text = notice.to_label.clone();
        // 展示名相同但 provider 不同时补 provider 消歧（design §4.1）。
        if model_changed
            && from_model_text.as_deref() == Some(to_model_text.as_str())
            && notice.from_provider.as_deref() != Some(notice.to_provider.as_str())
        {
            if let (Some(prev), Some(fp)) = (&from_model_text, notice.from_provider.as_deref()) {
                from_model_text = Some(format!("{prev} ({fp})"));
            }
            to_model_text = format!("{to_model_text} ({})", notice.to_provider);
        }

        let from_reasoning = notice
            .from_variant
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(text::CONTEXT_UPDATE_DEFAULT_REASONING);
        let to_reasoning = notice
            .to_variant
            .as_deref()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or(text::CONTEXT_UPDATE_DEFAULT_REASONING);

        let (kind, summary) = if model_changed && variant_changed {
            let to_full = format!("{to_model_text} ({to_reasoning})");
            let text_line = match from_model_text.as_deref().filter(|s| !s.is_empty()) {
                Some(prev) => format!("{prev} ({from_reasoning}) -> {to_full}"),
                None => format!("-> {to_full}"),
            };
            (text::CONTEXT_UPDATE_MODEL, text_line)
        } else if model_changed {
            let text_line = match from_model_text.as_deref().filter(|s| !s.is_empty()) {
                Some(prev) => format!("{prev} -> {to_model_text}"),
                None => format!("-> {to_model_text}"),
            };
            (text::CONTEXT_UPDATE_MODEL, text_line)
        } else if variant_changed {
            (
                text::CONTEXT_UPDATE_REASONING,
                format!("{from_reasoning} -> {to_reasoning}"),
            )
        } else {
            let text_line = match from_model_text.as_deref().filter(|s| !s.is_empty()) {
                Some(prev) => format!("{prev} -> {to_model_text}"),
                None => format!("-> {to_model_text}"),
            };
            (text::CONTEXT_UPDATE_MODEL, text_line)
        };

        let raw_prompt = notice.injected_prompt.trim();
        let prompt = (!raw_prompt.is_empty()).then_some(raw_prompt);
        return super::system_event::context_update_card(width, kind, &summary, prompt, expanded);
    }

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
