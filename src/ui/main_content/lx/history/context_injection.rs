//! 重要运行时状态提示词注入（Preview / Subagent / External 状态变化）聚合系统卡片：
//! 作为独立时间线条目（与 `/compact` 同级）出现在消息流对应位置。
//! 默认折叠为单行标题（不展示 `├─`/`└─`、不加折叠图标）：
//! - 单项：`◆ Context injected · Preview`（或 `Subagent` / `External`）
//! - 多项：`◆ Context injected · 2 updates`
//!
//! 点击整卡任意行展开/收起树体详情。

use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use crate::app::state::ChatMessageView;
use crate::ui::main_content::lx::history::tool::Segment;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::style;

use super::system_event::{SystemCard, body_width};
use super::{StepKind, StepMark};

/// 单轮聚合后的一个重要状态注入分组（标签 + 原始块文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InjectedSection {
    pub(super) label: &'static str,
    pub(super) body: String,
}

/// 从 `<turn_context>` 或单段注入文本中仅提取用户侧/异常状态注入块：
/// - `<previews>`：仅当包含 `status=cancelled` 或 `status=pending` 时展示；
/// - `<subagents>`：仅当包含 `stopped_by_user=true` 时展示（常规运行/完成名册不弹卡片）；
/// - `<external_agents>`：仅当包含 `stopped_by_user=true` 时展示。
pub(super) fn collect_sections_from_text(raw: &str) -> Vec<InjectedSection> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut sections = Vec::new();
    for (tag, label) in [
        ("previews", "Preview"),
        ("subagents", "Subagent"),
        ("external_agents", "External"),
    ] {
        if let Some(body) = extract_xml_block(trimmed, tag)
            && is_user_visible_section(tag, &body)
        {
            sections.push(InjectedSection { label, body });
        }
    }
    sections
}

/// 从用户消息的 `turn_context` 中提取需要展示 `◆ Context injected` 卡片的状态块。
#[cfg(test)]
pub(super) fn collect_sections(message: &ChatMessageView) -> Vec<InjectedSection> {
    message
        .turn_context
        .as_deref()
        .map(collect_sections_from_text)
        .unwrap_or_default()
}

fn is_user_visible_section(tag: &str, body: &str) -> bool {
    match tag {
        "previews" => body.contains("status=cancelled") || body.contains("status=pending"),
        "subagents" | "external_agents" => body.contains("stopped_by_user=true"),
        _ => false,
    }
}

/// 提取一段上下文注入文本中所有用户可见状态事件的稳定去重键：
/// - `<previews>`：`preview:<round>:<status>`（仅 `cancelled` / `pending`）
/// - `<subagents>`：`subagent:<id>`（仅 `stopped_by_user=true`）
/// - `<external_agents>`：`external:<id>`（仅 `stopped_by_user=true`）
pub(super) fn record_announced_event_keys(raw: &str, announced: &mut HashSet<String>) {
    for section in collect_sections_from_text(raw) {
        collect_section_event_keys(&section, announced);
    }
}

/// 从注入文本中逐行过滤掉已在 `announced` 中展示过的用户侧事件，仅保留新增未展示的分组与行。
pub(super) fn collect_unannounced_sections_from_text(
    raw: &str,
    announced: &HashSet<String>,
) -> Vec<InjectedSection> {
    let mut filtered = Vec::new();
    for section in collect_sections_from_text(raw) {
        let tag = match section.label {
            "Preview" => "previews",
            "Subagent" => "subagents",
            "External" => "external_agents",
            _ => continue,
        };
        let mut kept_lines = Vec::new();
        for line in section.body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with(&format!("<{tag}")) || trimmed == format!("</{tag}>") {
                continue;
            }
            if let Some(key) = line_event_key(section.label, trimmed) {
                if !announced.contains(&key) {
                    kept_lines.push(line);
                }
            } else if is_user_visible_line(section.label, trimmed) {
                kept_lines.push(line);
            }
        }
        if !kept_lines.is_empty() {
            filtered.push(InjectedSection {
                label: section.label,
                body: format!("<{tag}>\n{}\n</{tag}>", kept_lines.join("\n")),
            });
        }
    }
    filtered
}

/// 判断用户消息的 `turn_context` 中是否包含尚未在更早的轮中/独立注入卡片中展示过的用户侧事件。
pub(super) fn has_unannounced_sections(
    message: &ChatMessageView,
    announced: &HashSet<String>,
) -> bool {
    message
        .turn_context
        .as_deref()
        .is_some_and(|raw| !collect_unannounced_sections_from_text(raw, announced).is_empty())
}

fn is_user_visible_line(label: &str, line: &str) -> bool {
    match label {
        "Preview" => line.contains("status=cancelled") || line.contains("status=pending"),
        "Subagent" | "External" => line.contains("stopped_by_user=true"),
        _ => false,
    }
}

fn line_event_key(label: &str, line: &str) -> Option<String> {
    match label {
        "Preview" => {
            let status = extract_token(line, "status=")?;
            if matches!(status, "cancelled" | "pending") {
                let round = extract_token(line, "round=")?;
                Some(format!("preview:{round}:{status}"))
            } else {
                None
            }
        }
        "Subagent" if line.contains("stopped_by_user=true") => {
            let id = extract_token(line, "id=")?;
            Some(format!("subagent:{id}"))
        }
        "External" if line.contains("stopped_by_user=true") => {
            let id = extract_token(line, "id=")?;
            Some(format!("external:{id}"))
        }
        _ => None,
    }
}

fn collect_section_event_keys(section: &InjectedSection, out: &mut HashSet<String>) {
    for line in section.body.lines() {
        if let Some(key) = line_event_key(section.label, line.trim()) {
            out.insert(key);
        }
    }
}

fn extract_token<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let start = line.find(prefix)? + prefix.len();
    let rest = &line[start..];
    let token = rest.split_whitespace().next()?;
    (!token.is_empty()).then_some(token)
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

/// 标题后缀文案：单项显示类型名（`Preview` / `Subagent` / `External`），多项显示 `N updates`。
fn header_suffix(sections: &[InjectedSection]) -> String {
    match sections {
        [single] => single.label.to_string(),
        many => format!("{} updates", many.len()),
    }
}

/// 构造菱形 `◆ Context injected` 可折叠系统事件卡片：
/// 默认仅展示单行标题（无 `├─`/`└─`、无 `▸`），点击整卡任意行展开/收起树体详情。
pub(super) fn build(sections: &[InjectedSection], width: u16, expanded: bool) -> SystemCard {
    let glyph = StepMark::Done.segment(StepKind::System, 0, false);
    let suffix = header_suffix(sections);
    let header = vec![
        Segment::new(
            format!("{glyph}Context injected"),
            style::chat_system_event(),
        ),
        Segment::new(format!(" · {suffix}"), style::muted()),
    ];
    let nodes = if expanded {
        let content_w = body_width(width);
        let multi = sections.len() > 1;
        sections
            .iter()
            .map(|section| {
                let mut lines = Vec::new();
                if multi {
                    lines.push(vec![Segment::new(
                        section.label.to_string(),
                        style::chat_tool_param(),
                    )]);
                }
                lines.extend(super::tool::muted_markdown_lines(&section.body, content_w));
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
    fn extracts_only_preview_subagent_and_external_blocks_and_formats_header_suffix() {
        let single_msg = user_msg(Some(
            "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled\n</previews>\n</runtime_context>\n</turn_context>",
        ));
        let single = collect_sections(&single_msg);
        assert_eq!(header_suffix(&single), "Preview");

        let multi_msg = user_msg(Some(
            "<turn_context>\n<environment_context><cwd>/repo</cwd></environment_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled\n</previews>\n<subagents>\n- id=a1 status=cancelled stopped_by_user=true\n</subagents>\n<external_agents>\n- id=e1 status=cancelled stopped_by_user=true\n</external_agents>\n</runtime_context>\n</turn_context>",
        ));
        let multi = collect_sections(&multi_msg);
        let labels: Vec<&str> = multi.iter().map(|s| s.label).collect();
        assert_eq!(labels, vec!["Preview", "Subagent", "External"]);
        assert_eq!(header_suffix(&multi), "3 updates");
    }

    #[test]
    fn ignores_routine_roster_and_submitted_preview_in_ui_card() {
        let msg = user_msg(Some(
            "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=submitted\n</previews>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=completed\n</subagents>\n<external_agents>\n- id=e1 provider=opencode status=running cwd=/repo\n</external_agents>\n</runtime_context>\n</turn_context>",
        ));
        assert!(
            collect_sections(&msg).is_empty(),
            "常规名册与已提交 Preview 不应弹出 ◆ Context injected 卡片"
        );
    }

    #[test]
    fn collapsed_shows_single_header_line_without_tree_and_expands_on_click() {
        let sections = vec![InjectedSection {
            label: "Preview",
            body: "<previews>\n- round=1 format=grill_me status=cancelled\n</previews>".into(),
        }];
        let collapsed = build(&sections, 80, false);
        assert_eq!(collapsed.rows(), 1, "默认折叠仅显示单行标题，不显示 ├─/└─");
        assert!(collapsed.click_span().is_some());

        let expanded = build(&sections, 80, true);
        assert!(expanded.rows() > 1, "展开后显示树体详情");
        assert_eq!(
            expanded.click_span().map(|s| (s.offset, s.rows)),
            Some((0, expanded.rows())),
            "展开态整卡任意行均可点击收起"
        );
    }

    #[test]
    fn mid_turn_xml_extracts_multiple_user_stopped_and_preview_cancelled() {
        let xml = "<turn_context>\n<runtime_context>\n<previews>\n- round=1 format=grill_me status=cancelled note=\"cancelled; do not wait for submission\"\n</previews>\n<subagents>\n- path=/root/a1 id=a1 nickname=a1 role=explorer status=stopped stopped_by_user=true\n- path=/root/a2 id=a2 nickname=a2 role=executor status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
        let sections = collect_sections_from_text(xml);
        assert_eq!(sections.len(), 2);
        assert_eq!(header_suffix(&sections), "2 updates");
    }

    #[test]
    fn dedupes_already_announced_subagent_stop_across_mid_turn_and_next_turn() {
        let mid_turn = "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>";
        let mut announced = HashSet::new();
        record_announced_event_keys(mid_turn, &mut announced);

        let next_turn_same = user_msg(Some(
            "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true · 分析 src/ui 目录\n</subagents>\n</runtime_context>\n</turn_context>",
        ));
        assert!(
            !has_unannounced_sections(&next_turn_same, &announced),
            "已在上一轮轮中内联注入展示过的同一个 subagent 停止事件，下一轮不得重复弹卡"
        );

        let next_turn_new_subagent = user_msg(Some(
            "<turn_context>\n<runtime_context>\n<subagents>\n- path=/root/turing id=sub-18f1b756c547b138-a8 nickname=Turing role=explorer status=stopped stopped_by_user=true\n- path=/root/ada id=sub-2 nickname=Ada role=executor status=stopped stopped_by_user=true\n</subagents>\n</runtime_context>\n</turn_context>",
        ));
        assert!(
            has_unannounced_sections(&next_turn_new_subagent, &announced),
            "出现新的未展示停止事件时应正常展示"
        );
        let filtered = collect_unannounced_sections_from_text(
            next_turn_new_subagent.turn_context.as_deref().unwrap_or(""),
            &announced,
        );
        assert_eq!(filtered.len(), 1);
        assert!(
            !filtered[0].body.contains("sub-18f1b756c547b138-a8"),
            "已展示过的旧事件行不得再次渲染"
        );
        assert!(
            filtered[0].body.contains("id=sub-2"),
            "仅保留新出现的未展示事件行"
        );
    }
}
