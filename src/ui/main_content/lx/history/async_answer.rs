//! 异步提问答案回注的系统事件卡片（`◆ Async answer`）：
//!
//! ```text
//! ◆ Async answer · 2 questions · 16:05
//!   ├─ Q1: Choose layout?
//!   │  A1: Two columns
//!   └─ Q2: Theme?
//!      A2: Dark
//! ```
//!
//! - 与 `◆ Build approved` / `◆ Working directory` 共用 [`SystemCard`]；
//! - 使用菱形系统事件标记 `◆`（`StepKind::System`）与 `style::chat_system_event()`，绝不渲染成
//!   `> ` 用户消息，也不被置顶行当成用户输入钉住。

use std::hash::{Hash, Hasher};

use crate::app::state::ChatMessageView;
use crate::ui::main_content::lx::history::tool::tree::Node;
use crate::ui::main_content::lx::history::tool::{Segment, single_line};
use crate::ui::main_content::lx::history::{StepKind, StepMark};
use crate::ui::{style, text};

use super::system_event::{SystemCard, body_width};

/// 单行文本取样上限（限住超长答案的每帧成本）。
const SAMPLE_CHARS: usize = 512;

/// 识别 `<user_answer call_id="...">...</user_answer>` 异步答案注入信封。
pub(crate) fn is_async_answer_envelope(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with("<user_answer ")
        && trimmed.ends_with("</user_answer>")
        && !extract_call_ids(trimmed).is_empty()
}

/// 从一个或多个 `<user_answer call_id="...">...</user_answer>` 段中提取全部 `call_id`（保序去重）。
pub(crate) fn extract_call_ids(raw: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = raw;
    while let Some(open) = rest.find("<user_answer ") {
        rest = &rest[open + "<user_answer ".len()..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        let attrs = &rest[..gt];
        if let Some(pos) = attrs.find("call_id=\"") {
            let after_key = &attrs[pos + "call_id=\"".len()..];
            if let Some(end_quote) = after_key.find('"') {
                let id = &after_key[..end_quote];
                if !id.is_empty() && !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_string());
                }
            }
        }
        rest = &rest[gt + 1..];
    }
    ids
}

struct QaItem {
    question: String,
    answers: Vec<String>,
}

/// 从一个或多个 `<user_answer call_id="...">json</user_answer>` 段中提取问答对。
fn parse_qa_items(raw: &str) -> Vec<QaItem> {
    let mut items = Vec::new();
    let mut rest = raw;
    while let Some(open) = rest.find("<user_answer ") {
        rest = &rest[open..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        let after_open = &rest[gt + 1..];
        let Some(close) = after_open.find("</user_answer>") else {
            break;
        };
        let payload = after_open[..close].trim();
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(payload)
            && let Some(questions) = value.get("questions").and_then(|v| v.as_array())
        {
            for entry in questions {
                let prompt = entry
                    .get("question")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| entry.get("header").and_then(|v| v.as_str()))
                    .unwrap_or("")
                    .to_string();
                let answers = entry
                    .get("answers")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                items.push(QaItem {
                    question: prompt,
                    answers,
                });
            }
        }
        rest = &after_open[close + "</user_answer>".len()..];
    }
    items
}

/// 为 `◆ Async answer` 卡片计算稳定内容指纹（供二级块缓存失效判定）。
pub(super) fn block_signature(message: &ChatMessageView, created_at_ms: Option<i64>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "async_answer_card".hash(&mut hasher);
    message.id.hash(&mut hasher);
    created_at_ms.hash(&mut hasher);
    message.text().hash(&mut hasher);
    hasher.finish()
}

/// 构造 `◆ Async answer` 系统事件卡片。
pub(super) fn build(
    message: &ChatMessageView,
    created_at_ms: Option<i64>,
    width: u16,
) -> SystemCard {
    let raw = message.text();
    let items = parse_qa_items(&raw);
    let mark = StepMark::Done.segment(StepKind::System, 0, false);

    let mut header = vec![Segment::new(
        format!("{mark}{}", text::agent::ASK_ASYNC_ANSWER_TITLE),
        style::chat_system_event(),
    )];
    if !items.is_empty() {
        header.push(Segment::new(
            format!(" · {}", text::agent::ask_question_count(items.len())),
            style::muted(),
        ));
    }
    if let Some(ts) = created_at_ms
        && ts > 0
    {
        let time_label = crate::platform::local_time_label(ts);
        header.push(Segment::new(format!(" · {time_label}"), style::muted()));
    }

    if !items.is_empty() {
        let fixed = items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let (answers, answer_style) = if item.answers.is_empty() {
                    (
                        text::agent::ASK_NO_ANSWER.to_string(),
                        style::chat_ask_no_answer(),
                    )
                } else {
                    (
                        item.answers
                            .iter()
                            .map(|ans| single_line(ans, SAMPLE_CHARS))
                            .collect::<Vec<_>>()
                            .join(", "),
                        style::chat_ask_answer_text(),
                    )
                };
                Node::block(vec![
                    vec![
                        Segment::new(
                            text::agent::ask_question_prefix(index),
                            style::chat_ask_question_prefix(),
                        ),
                        Segment::new(
                            single_line(&item.question, SAMPLE_CHARS),
                            style::chat_ask_question_text(),
                        ),
                    ],
                    vec![
                        Segment::new(
                            text::agent::ask_answer_prefix(index),
                            style::chat_ask_answer_prefix(),
                        ),
                        Segment::new(answers, answer_style),
                    ],
                ])
            })
            .collect();
        return SystemCard::new(width, header, fixed, Vec::new(), true);
    }

    let fallback = super::tool::muted_markdown_lines(raw.trim(), body_width(width));
    SystemCard::new(width, header, Vec::new(), fallback, true)
}

#[cfg(test)]
mod tests;
