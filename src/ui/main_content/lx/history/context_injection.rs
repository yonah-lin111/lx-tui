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
        ("reviews", "Code review"),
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
        "reviews" => !body.trim().is_empty(),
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
            "Code review" => "reviews",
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
        "Code review" => !line.is_empty(),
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
        "Code review" => {
            let id = extract_token(line, "id=")?;
            Some(format!("review:{id}"))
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

/// 构造菱形 `◆ Context injected`（单项 `/review` 时直出 `◆ Code review` + 常显 `└─` 委派行）系统事件卡片：
/// - 单项 `Code review` 参考 `spawn_agent` 卡片展示 `Turing (reviewer) · <title>`，不暴露原始 XML 且常显不隐藏；
/// - 其余 `Context injected` 默认折叠为单行标题，点击整卡任意行展开/收起树体详情。
pub(super) fn build(sections: &[InjectedSection], width: u16, expanded: bool) -> SystemCard {
    let glyph = StepMark::Done.segment(StepKind::System, 0, false);
    if let [single] = sections
        && single.label == "Code review"
    {
        let header = vec![Segment::new(
            format!("{glyph}Code review"),
            style::chat_system_event(),
        )];
        let fixed = build_review_nodes(&single.body);
        return SystemCard::new(width, header, fixed, Vec::new(), false);
    }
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
                let cleaned = super::system_event::strip_protocol_xml_tags(&section.body);
                if !cleaned.trim().is_empty() {
                    lines.extend(super::tool::muted_markdown_lines(&cleaned, content_w));
                }
                Node::block(lines)
            })
            .collect()
    } else if !sections.is_empty() {
        vec![Node::text("", style::muted())]
    } else {
        Vec::new()
    };
    SystemCard::collapsible_sections(width, header, nodes, expanded)
}

#[cfg(test)]
mod tests;

/// 提取单项 `Code review` 卡片中每行对应的 `agent_id`（用于绑定 `CardKind::AgentLink` 点击直达后台面板）。
pub(super) fn review_agent_links(sections: &[InjectedSection]) -> Vec<String> {
    let [single] = sections else {
        return Vec::new();
    };
    if single.label != "Code review" {
        return Vec::new();
    }
    single
        .body
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != "<reviews>" && *line != "</reviews>")
        .filter_map(|line| extract_token(line, "id=").map(str::to_string))
        .collect()
}

/// 将 `<reviews>` 内每条记录解析为与 `spawn_agent` 卡片完全对齐的常显树节点：
/// `Curie [reviewer] — Review: uncommitted changes (model#variant)`。
fn build_review_nodes(body: &str) -> Vec<Node> {
    let mut nodes = Vec::new();
    for raw_line in body.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line == "<reviews>" || line == "</reviews>" {
            continue;
        }
        let meta = strip_review_title(line);
        let reviewer = extract_token(&meta, "reviewer=");
        let role = extract_token(&meta, "role=").unwrap_or("reviewer");
        let identity = crate::chat::agent::format_agent_identity(reviewer, role);
        let mut head = if identity.is_empty() {
            role.to_string()
        } else {
            identity
        };
        if let Some(title) = extract_review_title(line) {
            head.push_str(" — ");
            head.push_str(&title);
        }
        let mut spans = vec![Segment::new(head, style::md_read_body())];
        if let Some(model) = extract_token(&meta, "model=") {
            spans.push(Segment::new(
                format!(" ({model})"),
                style::agent_step_detail(),
            ));
        }
        nodes.push(Node::new(spans));
    }
    if nodes.is_empty() {
        nodes.push(Node::new(vec![Segment::new(
            "reviewer",
            style::md_read_body(),
        )]));
    }
    nodes
}

fn strip_review_title(body: &str) -> String {
    let Some(start) = body.find("title=\"") else {
        return body.to_string();
    };
    let after = &body[start + "title=\"".len()..];
    if let Some(end) = after.find('"') {
        let mut out = String::with_capacity(body.len());
        out.push_str(&body[..start]);
        out.push_str(&after[end + 1..]);
        out
    } else {
        body[..start].to_string()
    }
}

fn extract_review_title(body: &str) -> Option<String> {
    let start = body.find("title=\"")? + "title=\"".len();
    let rest = &body[start..];
    let end = rest.find('"')?;
    let title = rest[..end].trim();
    (!title.is_empty()).then(|| title.to_string())
}
