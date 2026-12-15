//! `preview` 工具的参数模型、校验与结果构造（纯函数，无副作用）。
//!
//! 用于向右侧 `Preview` Tab 写入格式化交互内容并挂起等待用户确认提交；
//! 本期支持 `format = "grill_me"`（Matt Pocock Frontier 多题轮次），预留格式扩展枚举。

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::types::{ToolErrorCode, ToolExecutionResult, ToolFailure, ToolResult};

/// 稳定工具名。
pub const PREVIEW_TOOL: &str = "preview";

/// 支持的格式名（首期 `grill_me`）。
pub const FORMAT_GRILL_ME: &str = "grill_me";

/// 轮次标题字符上限。
pub const MAX_PREVIEW_TITLE_CHARS: usize = 120;
/// 单轮最多题数。
pub const MAX_GRILL_QUESTIONS: usize = 12;
/// 题号标识字符上限。
pub const MAX_GRILL_ID_CHARS: usize = 32;
/// 单题标题字符上限。
pub const MAX_GRILL_TITLE_CHARS: usize = 160;
/// 单题正文字符上限。
pub const MAX_GRILL_BODY_CHARS: usize = 4_000;
/// 推荐答案字符上限。
pub const MAX_GRILL_REC_CHARS: usize = 1_500;
/// 示例文本字符上限。
pub const MAX_GRILL_EXAMPLE_CHARS: usize = 2_000;
/// 单题预设选项数量上限。
pub const MAX_GRILL_OPTIONS: usize = 6;
/// 单个选项字符上限。
pub const MAX_GRILL_OPTION_CHARS: usize = 240;
/// 单题用户回答字符上限。
pub const MAX_ANSWER_CHARS: usize = 4_000;

/// 可扩展的 Preview 内容载荷（按 `format` 区分）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum PreviewPayload {
    GrillMe(GrillMeRoundPayload),
}

impl PreviewPayload {
    pub const fn format_name(&self) -> &'static str {
        match self {
            Self::GrillMe(_) => FORMAT_GRILL_ME,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::GrillMe(round) => round.title.as_str(),
        }
    }
}

/// `grill_me` 单轮问题集（当前 frontier 的全部问题）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeRoundPayload {
    /// 可选轮次标题（为空时 UI 展示 `Round N`）。
    #[serde(default)]
    pub title: String,
    /// 当前 frontier 问题列表（1..=12）。
    pub questions: Vec<GrillMeQuestion>,
}

/// `grill_me` 单道问题（严格对齐 Matt Pocock `grill-me` 协议）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeQuestion {
    pub id: String,
    pub title: String,
    pub body: String,
    pub recommended: String,
    #[serde(default)]
    pub example: Option<String>,
    #[serde(default)]
    pub options: Vec<String>,
}

/// 单题用户作答结果。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GrillMeAnswer {
    pub id: String,
    pub accepted_recommended: bool,
    pub answer: String,
}

/// 非阻塞发布结果：立即返回给模型，提示其先结束本轮并等待 `<preview-result>` 汇报唤醒。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewPublished {
    pub format: String,
    pub round_index: u32,
    pub question_count: usize,
}

/// 用户确认提交后的整轮回执（锁库只读并作为 `<preview-result>` 汇报唤醒主会话）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PreviewSubmission {
    pub format: String,
    pub round_index: u32,
    pub answers: Vec<GrillMeAnswer>,
    /// 本轮底部可选补充说明（面向主 Agent；空值不序列化，兼容旧版 `answers_json`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

fn invalid(msg: impl Into<String>) -> ToolFailure {
    ToolFailure::new(ToolErrorCode::InvalidArguments, msg)
}

fn check_len(value: &str, max: usize, label: &str) -> ToolResult<()> {
    if value.chars().count() > max {
        return Err(invalid(format!("{label} exceeds {max} characters")));
    }
    Ok(())
}

/// 严格校验并解析 `preview` 工具参数 JSON。
pub fn parse_arguments(arguments_json: &str) -> ToolResult<PreviewPayload> {
    let value: Value = serde_json::from_str(arguments_json)
        .map_err(|err| invalid(format!("invalid JSON arguments: {err}")))?;
    let object = value
        .as_object()
        .ok_or_else(|| invalid("arguments must be a JSON object"))?;

    let format = object
        .get("format")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("missing required string field `format`"))?;

    match format {
        FORMAT_GRILL_ME => parse_grill_me(object),
        other => Err(invalid(format!(
            "unsupported preview format \"{other}\"; supported formats: \"{FORMAT_GRILL_ME}\""
        ))),
    }
}

fn parse_grill_me(object: &serde_json::Map<String, Value>) -> ToolResult<PreviewPayload> {
    for key in object.keys() {
        if !matches!(key.as_str(), "format" | "title" | "questions") {
            return Err(invalid(format!("unknown field \"{key}\"")));
        }
    }

    let title = match object.get("title") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            check_len(trimmed, MAX_PREVIEW_TITLE_CHARS, "title")?;
            trimmed.to_string()
        }
        Some(_) => return Err(invalid("field `title` must be a string")),
    };

    let raw_questions = object
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("missing required array field `questions`"))?;
    if raw_questions.is_empty() {
        return Err(invalid("`questions` must contain at least 1 question"));
    }
    if raw_questions.len() > MAX_GRILL_QUESTIONS {
        return Err(invalid(format!(
            "`questions` exceeds maximum of {MAX_GRILL_QUESTIONS} items"
        )));
    }

    let mut seen_ids = HashSet::with_capacity(raw_questions.len());
    let mut questions = Vec::with_capacity(raw_questions.len());
    for (idx, item) in raw_questions.iter().enumerate() {
        let num = idx + 1;
        let q_obj = item
            .as_object()
            .ok_or_else(|| invalid(format!("question {num} must be an object")))?;
        for key in q_obj.keys() {
            if !matches!(
                key.as_str(),
                "id" | "title" | "body" | "recommended" | "example" | "options"
            ) {
                return Err(invalid(format!("question {num}: unknown field \"{key}\"")));
            }
        }

        let id = req_str(q_obj, "id", num)?;
        check_len(id, MAX_GRILL_ID_CHARS, &format!("question {num} id"))?;
        if !seen_ids.insert(id.to_string()) {
            return Err(invalid(format!("question {num}: duplicate id \"{id}\"")));
        }

        let q_title = req_str(q_obj, "title", num)?;
        check_len(
            q_title,
            MAX_GRILL_TITLE_CHARS,
            &format!("question {num} title"),
        )?;

        let body = req_str(q_obj, "body", num)?;
        check_len(body, MAX_GRILL_BODY_CHARS, &format!("question {num} body"))?;

        let recommended = req_str(q_obj, "recommended", num)?;
        check_len(
            recommended,
            MAX_GRILL_REC_CHARS,
            &format!("question {num} recommended"),
        )?;

        let example = match q_obj.get("example") {
            None | Some(Value::Null) => None,
            Some(Value::String(raw)) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    check_len(
                        trimmed,
                        MAX_GRILL_EXAMPLE_CHARS,
                        &format!("question {num} example"),
                    )?;
                    Some(trimmed.to_string())
                }
            }
            Some(_) => {
                return Err(invalid(format!(
                    "question {num}: field `example` must be a string"
                )));
            }
        };

        let options = match q_obj.get("options") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(arr)) => {
                if arr.len() > MAX_GRILL_OPTIONS {
                    return Err(invalid(format!(
                        "question {num}: `options` exceeds maximum of {MAX_GRILL_OPTIONS}"
                    )));
                }
                let mut opts = Vec::with_capacity(arr.len());
                for (opt_idx, opt_val) in arr.iter().enumerate() {
                    let s = opt_val
                        .as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            invalid(format!(
                                "question {num}: option {} must be a non-empty string",
                                opt_idx + 1
                            ))
                        })?;
                    check_len(
                        s,
                        MAX_GRILL_OPTION_CHARS,
                        &format!("question {num} option {}", opt_idx + 1),
                    )?;
                    opts.push(s.to_string());
                }
                opts
            }
            Some(_) => {
                return Err(invalid(format!(
                    "question {num}: field `options` must be an array of strings"
                )));
            }
        };

        questions.push(GrillMeQuestion {
            id: id.to_string(),
            title: q_title.to_string(),
            body: body.to_string(),
            recommended: recommended.to_string(),
            example,
            options,
        });
    }

    Ok(PreviewPayload::GrillMe(GrillMeRoundPayload {
        title,
        questions,
    }))
}

fn req_str<'a>(
    obj: &'a serde_json::Map<String, Value>,
    key: &str,
    num: usize,
) -> ToolResult<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(format!("question {num}: missing required string `{key}`")))
}

/// 将非阻塞发布结果包装为统一 `ToolExecutionResult::Preview`。
pub fn published_result(published: PreviewPublished) -> ToolExecutionResult {
    ToolExecutionResult::Preview(published)
}

/// 格式化非阻塞发布回执给模型消费：明确要求模型先停止本轮，等待用户提交后的 `<preview-result>` 自动唤醒。
pub fn format_published_for_model(published: &PreviewPublished) -> String {
    format!(
        "Preview round {} ({}, {} question(s)) has been published to the right-panel Preview tab.\n\
         Stop your turn now without repeating the questions in chat. You will be automatically \
         woken up with a <preview-result> report once the user submits their answers.",
        published.round_index, published.format, published.question_count
    )
}

/// 格式化用户提交后的 `<preview-result>` 汇报文本（用于自动唤醒空闲主 Agent）。
pub fn format_wakeup_report(submission: &PreviewSubmission) -> String {
    let mut out = format!(
        "<preview-result round=\"{}\" format=\"{}\" status=\"submitted\">\n",
        submission.round_index, submission.format
    );
    for ans in &submission.answers {
        let tag = if ans.accepted_recommended {
            " [accepted recommended]"
        } else {
            ""
        };
        out.push_str(&format!("- {}{tag}: {}\n", ans.id, ans.answer));
    }
    if let Some(notes) = submission
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str("<notes>\n");
        out.push_str(notes);
        out.push_str("\n</notes>\n");
    }
    out.push_str("</preview-result>");
    out
}

/// 格式化展示在 lx 主消息流 `Preview report` 卡片中的可读 Markdown 摘要。
///
/// 省略冗余轮次头、带出题目标题并按编号分段缩进，保证折叠态前 2 行即直读第 1 题标题与答案。
pub fn format_report_for_ui(
    submission: &PreviewSubmission,
    questions: Option<&[GrillMeQuestion]>,
) -> String {
    let mut blocks = Vec::with_capacity(submission.answers.len() + 1);
    for (idx, ans) in submission.answers.iter().enumerate() {
        let title = questions
            .and_then(|qs| qs.iter().find(|q| q.id == ans.id))
            .map(|q| q.title.trim())
            .filter(|t| !t.is_empty());
        let heading = match title {
            Some(t) => format!("{}. **{}**", idx + 1, t),
            None => format!("{}. **Question {}**", idx + 1, idx + 1),
        };
        let raw_ans = ans.answer.trim();
        let answer_lines: Vec<String> = if raw_ans.is_empty() {
            vec!["   (empty)".to_string()]
        } else {
            let suffix = if ans.accepted_recommended {
                " *(Recommended)*"
            } else {
                ""
            };
            raw_ans
                .lines()
                .enumerate()
                .map(|(li, line)| {
                    if li == 0 {
                        format!("   ✓ {}{suffix}", line.trim_end())
                    } else {
                        format!("     {}", line.trim_end())
                    }
                })
                .collect()
        };
        blocks.push(format!("{heading}\n{}", answer_lines.join("\n")));
    }
    if let Some(notes) = submission
        .notes
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let note_lines: Vec<String> = notes
            .lines()
            .map(|line| format!("   {}", line.trim_end()))
            .collect();
        blocks.push(format!("**Additional notes**\n{}", note_lines.join("\n")));
    }
    blocks.join("\n\n")
}

#[cfg(test)]
mod tests;
