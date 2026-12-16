//! 重要运行时状态提示词注入（Preview / Subagent / External 状态变化）聚合系统卡片：
//! 作为独立时间线条目（与 `/compact` 同级）出现在消息流对应位置，默认折叠为 1 行菱形 `◆` 摘要，
//! 点击展开查看注入详情。底层系统快照（`<environment_context>`、进程/计划、静默 hook 与已有引用树的
//! `@` 附件）不展示，避免消息列表顶部出现噪音。

use std::hash::{Hash, Hasher};

use unicode_width::UnicodeWidthStr;

use crate::app::state::ChatMessageView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::{self, Node};
use crate::ui::style;

use super::system_event::SystemCard;
use super::{StepKind, StepMark};

/// 单轮聚合后的一个重要状态注入分组（标签 + 原始块文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InjectedSection {
    pub(super) label: &'static str,
    pub(super) body: String,
}

/// 从用户消息的 `turn_context` 中仅提取常见且重要的状态注入块：
/// `<previews>`、`<subagents>`、`<external_agents>`。
pub(super) fn collect_sections(message: &ChatMessageView) -> Vec<InjectedSection> {
    let Some(turn_ctx) = message
        .turn_context
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Vec::new();
    };
    let mut sections = Vec::new();
    for (tag, label) in [
        ("previews", "previews"),
        ("subagents", "subagents"),
        ("external_agents", "external_agents"),
    ] {
        if let Some(body) = extract_xml_block(turn_ctx, tag) {
            sections.push(InjectedSection { label, body });
        }
    }
    sections
}

fn extract_xml_block(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)?;
    let end_rel = text[start..].find(&close)?;
    let end = start + end_rel + close.len();
    Some(text[start..end].trim().to_string())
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
    let summary_tags: Vec<&str> = sections.iter().map(|s| s.label).collect();
    let mut header = vec![
        Segment::new(
            format!("{glyph}Context injected"),
            style::chat_system_event(),
        ),
        Segment::new(format!(" · {}", summary_tags.join(", ")), style::muted()),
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
                    section.label.to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn user_msg(turn_context: Option<&str>) -> ChatMessageView {
        ChatMessageView {
            id: "u-1".into(),
            role: "user".into(),
            kind: "chat".into(),
            status: "complete".into(),
            sequence: 1,
            turn_index: 1,
            shell: None,
            steps: Vec::new(),
            model_label: None,
            error_code: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            turn_output_tokens: None,
            decode_ms: None,
            duration_ms: None,
            reports: Vec::new(),
            attachments: Vec::new(),
            turn_context: turn_context.map(str::to_string),
        }
    }

    #[test]
    fn ignores_system_environment_and_runtime_only_turn_context() {
        let msg = user_msg(Some(
            "<turn_context>\n<environment_context><cwd>/repo</cwd></environment_context>\n<runtime_context>\n[local runtime] plan\n<multi_agent_mode>auto</multi_agent_mode>\n</runtime_context>\n</turn_context>",
        ));
        assert!(collect_sections(&msg).is_empty());
    }

    #[test]
    fn extracts_only_preview_subagent_and_external_blocks() {
        let msg = user_msg(Some(
            "<turn_context>\n<environment_context><cwd>/repo</cwd></environment_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled\n</previews>\n<subagents>\n- id=a1 status=cancelled stopped_by_user=true\n</subagents>\n<external_agents>\n- id=e1 status=cancelled stopped_by_user=true\n</external_agents>\n</runtime_context>\n</turn_context>",
        ));
        let sections = collect_sections(&msg);
        let labels: Vec<&str> = sections.iter().map(|s| s.label).collect();
        assert_eq!(labels, vec!["previews", "subagents", "external_agents"]);
        assert!(sections[0].body.starts_with("<previews>"));
        assert!(!sections[0].body.contains("<environment_context>"));
    }

    #[test]
    fn collapsed_card_is_single_clickable_diamond_line_and_expands_into_tree() {
        let sections = vec![InjectedSection {
            label: "previews",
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
