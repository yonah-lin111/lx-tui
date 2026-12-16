//! 每轮发给模型的提示词注入（`<turn_context>`、静默 `hook_contexts`、`@` 引用展开块）
//! 聚合系统卡片：位于用户消息上方，默认折叠为 1 行菱形 `◆` 摘要，点击展开查看完整注入块。

use std::hash::{Hash, Hasher};

use unicode_width::UnicodeWidthStr;

use super::system_event::SystemCard;
use super::{HistorySource, StepKind, StepMark};
use crate::app::state::ChatMessageView;
use crate::db::chat::MessageAttachmentKind;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::{self, Node};
use crate::ui::style;

/// 单轮聚合后的一个注入分组（标签 + 原始注入文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InjectedSection {
    pub(super) label: String,
    pub(super) body: String,
}

/// 收集一条用户消息关联的全部提示词注入（`<turn_context>` + 静默 hook + `@` 引用块）。
pub(super) fn collect_sections(
    message: &ChatMessageView,
    source: HistorySource<'_>,
) -> Vec<InjectedSection> {
    let mut sections = Vec::new();
    // 1. `<turn_context>`（已持久化在 `agent_message.turn_context`）
    if let Some(turn_ctx) = message
        .turn_context
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        sections.push(InjectedSection {
            label: turn_context_label(turn_ctx),
            body: turn_ctx.to_string(),
        });
    }
    // 2. 静默 hook 注入（`visible == false && has_injected_context`）
    if let Some(hooks) = source.hooks {
        for event in &hooks.events {
            if event.visible
                || !event.has_injected_context
                || event.message_id.as_deref() != Some(message.id.as_str())
            {
                continue;
            }
            let body = event.executed_content.trim();
            if body.is_empty() {
                continue;
            }
            sections.push(InjectedSection {
                label: format!("hook:{}", event.event_name.pascal_name()),
                body: body.to_string(),
            });
        }
    }
    // 3. `@` 引用展开块：优先取当轮内存实际发送的原文，重启回放时由已落库附件重建。
    if let Some(live_blocks) = source.chat.injected_blocks.get(&message.id) {
        for block in live_blocks {
            let trimmed = block.trim();
            if trimmed.is_empty() {
                continue;
            }
            sections.push(InjectedSection {
                label: reference_block_label(trimmed),
                body: trimmed.to_string(),
            });
        }
    } else if !message.attachments.is_empty() {
        if let Some(refs_block) =
            crate::chat::prepare::render_user_references_block(&message.attachments)
        {
            sections.push(InjectedSection {
                label: "references".to_string(),
                body: refs_block,
            });
        }
        for remote_block in crate::chat::prepare::remote_reference_blocks(&message.attachments) {
            sections.push(InjectedSection {
                label: "remote".to_string(),
                body: remote_block,
            });
        }
        for att in &message.attachments {
            let (label, summary) = match att.kind {
                MessageAttachmentKind::Skill => {
                    ("skill", format!("<skill name=\"{}\" />", att.label))
                }
                MessageAttachmentKind::Subagent => (
                    "subagent_ref",
                    format!("<subagent_reference target=\"{}\" />", att.label),
                ),
                MessageAttachmentKind::External => (
                    "external_ref",
                    format!("<external_agent_reference target=\"{}\" />", att.label),
                ),
                MessageAttachmentKind::File
                | MessageAttachmentKind::Folder
                | MessageAttachmentKind::Image
                | MessageAttachmentKind::Mcp
                | MessageAttachmentKind::Remote => continue,
            };
            sections.push(InjectedSection {
                label: label.to_string(),
                body: summary,
            });
        }
    }
    sections
}

/// 生成缓存签名（与 `sections` 内容与 `expanded` 状态一一对应）。
pub(super) fn block_signature(sections: &[InjectedSection], expanded: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    expanded.hash(&mut hasher);
    sections.len().hash(&mut hasher);
    for section in sections {
        section.label.hash(&mut hasher);
        section.body.hash(&mut hasher);
    }
    hasher.finish()
}

/// 构造菱形 `◆ Context injected` 可折叠系统事件卡片。
pub(super) fn build(sections: &[InjectedSection], width: u16, expanded: bool) -> SystemCard {
    let glyph = StepMark::Done.segment(StepKind::System, 0, false);
    let summary_tags = dedup_labels(sections).join(", ");
    let mut header = vec![
        Segment::new(
            format!("{glyph}Context injected"),
            style::chat_system_event(),
        ),
        Segment::new(format!(" · {summary_tags}"), style::muted()),
    ];
    if !expanded {
        let used: usize = header.iter().map(|seg| seg.text.width()).sum();
        if usize::from(width) > used + 3 {
            header.push(Segment::new(" ▸", style::muted()));
        }
    }

    let body_width = u16::try_from(tree::content_width(width))
        .unwrap_or(u16::MAX)
        .max(1);
    let nodes = if expanded {
        sections
            .iter()
            .map(|section| {
                let mut lines = vec![vec![Segment::new(
                    section.label.clone(),
                    style::chat_tool_param(),
                )]];
                lines.extend(super::tool::muted_markdown_lines(&section.body, body_width));
                Node::block(lines)
            })
            .collect()
    } else {
        Vec::new()
    };

    SystemCard::collapsible_sections(width, header, nodes, expanded)
}

fn turn_context_label(xml: &str) -> String {
    let mut tags = Vec::new();
    if xml.contains("<environment_context") {
        tags.push("environment");
    }
    if xml.contains("<previews>") {
        tags.push("previews");
    }
    if xml.contains("<subagents>") {
        tags.push("subagents");
    }
    if xml.contains("<external_agents>") {
        tags.push("external_agents");
    }
    if xml.contains("<multi_agent_mode") {
        tags.push("mode");
    }
    if xml.contains("[local runtime]") || xml.contains("<runtime_context>") && tags.is_empty() {
        tags.push("runtime");
    }
    if tags.is_empty() {
        "context".to_string()
    } else {
        tags.join(", ")
    }
}

fn reference_block_label(xml: &str) -> String {
    if xml.starts_with("<user_references") {
        "references".to_string()
    } else if xml.starts_with("<remote_reference") {
        "remote".to_string()
    } else if xml.starts_with("<skill") {
        "skill".to_string()
    } else if xml.starts_with("<subagent_reference") {
        "subagent_ref".to_string()
    } else if xml.starts_with("<external_agent_reference") {
        "external_ref".to_string()
    } else {
        "injected".to_string()
    }
}

fn dedup_labels(sections: &[InjectedSection]) -> Vec<String> {
    let mut out = Vec::new();
    for section in sections {
        for part in section.label.split(", ") {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_context_label_extracts_preview_and_subagent_tags() {
        let xml = "<turn_context>\n<runtime_context>\n<previews>\n- round=1 status=cancelled\n</previews>\n<subagents>\n- id=a1 status=cancelled\n</subagents>\n</runtime_context>\n</turn_context>";
        assert_eq!(turn_context_label(xml), "previews, subagents");
    }

    #[test]
    fn collapsed_card_is_single_clickable_diamond_line_and_expands_into_tree() {
        let sections = vec![InjectedSection {
            label: "previews".into(),
            body: "<previews>\n- round=1 format=grill_me status=cancelled\n</previews>".into(),
        }];
        let collapsed = build(&sections, 80, false);
        assert_eq!(collapsed.rows(), 1);
        assert!(collapsed.click_span().is_some());

        let expanded = build(&sections, 80, true);
        assert!(expanded.rows() > 1);
        assert!(expanded.click_span().is_some());
    }
}
