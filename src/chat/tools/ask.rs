//! `ask` 工具的参数模型、校验与结果构造（纯函数，无副作用）。
//!
//! 参数校验沿用 [`super::plan_args`] 的口径：手工逐字段、字段白名单、未知字段直接
//! 拒绝，错误消息是稳定英文并带题号/字段名，方便模型自我修正。**整次拒绝**：任何一条
//! 不合法都不产生部分结果。
//!
//! 校验顺序固定为 结构 → 数量 → 字符上限/控制字符 → 重复 → preview 限额。先比字符数
//! 再逐字符扫描，因此 1 MiB 级别输入不会在控制字符检查上做无用遍历。

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::types::{ToolExecutionResult, ToolFailure, ToolResult};

/// 稳定工具名。
pub const ASK_TOOL: &str = "ask";

/// 异步提问工具名：立即返回 `{"accepted":true}`，不阻塞当前轮。
pub const ASK_ASYNC_TOOL: &str = "ask_async";

/// 单次 `ask` 允许的最大题目数（对齐主流 Agent `1..=4`）。
pub const MAX_ASK_QUESTIONS: usize = 4;
/// 每题最多选项数（0 合法：纯自由输入题）。
pub const MAX_ASK_OPTIONS: usize = 4;
/// `header` 防 DoS 字符上限；提示词软引导 <= 16 字符，UI 按显示宽度截断加 `…`。
pub const MAX_ASK_HEADER_CHARS: usize = 200;
/// 题干防 DoS 字符上限。
pub const MAX_ASK_QUESTION_CHARS: usize = 8000;
/// 选项标签防 DoS 字符上限；UI 支持自动折行。
pub const MAX_ASK_LABEL_CHARS: usize = 1000;
/// 选项说明防 DoS 字符上限；UI 支持自动折行。
pub const MAX_ASK_DESC_CHARS: usize = 4000;
/// `id` 字符上限。
pub const MAX_ASK_ID_CHARS: usize = 64;
/// 单个 preview 字节上限（16 KiB，仅作防 DoS 护栏，不对行数/单行宽做硬拒绝）。
pub const MAX_ASK_PREVIEW_BYTES: usize = 16 * 1024;
/// 整次调用所有 preview 合计字节上限（64 KiB）。
pub const MAX_ASK_PREVIEW_TOTAL_BYTES: usize = 64 * 1024;
/// 单题手写文本字节上限（选项标签另有字符上限，答案总量因此天然有界）。
pub const MAX_ASK_CUSTOM_BYTES: usize = 8192;

/// 一道提问（已校验的模型参数）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AskQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub multi_select: bool,
    pub options: Vec<AskOption>,
}

/// 一个选项。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AskOption {
    pub label: String,
    pub description: String,
    /// 纯文本等宽草图；渲染时逐字保留（含前导空格）。
    pub preview: Option<String>,
}

/// 一道题的作答记录：勾选项在前，手写文本在最后，另可带该题备注。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnsweredQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    pub answers: Vec<String>,
    /// Submit Tab 中该题的可选备注（已 trim，空字符串归一化为 None）。
    pub note: Option<String>,
}

/// 按题目 `id` 汇总的答案（客户端把同题勾选与手写文本放进同一数组）。
pub type AskAnswers = BTreeMap<String, Vec<String>>;

/// 一轮 `ask` / `ask_async` 提交的完整用户作答载荷。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AskSubmission {
    /// 按题目 `id` 索引的选项/自由文本答案。
    pub answers: AskAnswers,
    /// 按题目 `id` 索引的可选单题备注（仅保留非空 trim 文本）。
    pub notes: BTreeMap<String, String>,
    /// 本轮 QA 底部的可选总备注（仅保留非空 trim 文本）。
    pub overall_note: Option<String>,
}

impl AskSubmission {
    /// 由旧式答案表构造（无备注）。
    pub fn from_answers(answers: AskAnswers) -> Self {
        Self {
            answers,
            notes: BTreeMap::new(),
            overall_note: None,
        }
    }
}

/// `ask` 工具执行结果：按提问顺序的作答记录 + 本轮总备注。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskResult {
    pub questions: Vec<AnsweredQuestion>,
    pub overall_note: Option<String>,
}

/// 结构阶段的中间表示：借用参数 JSON 的字符串，避免逐字段提前复制。
struct RawQuestion<'a> {
    id: Option<&'a str>,
    header: &'a str,
    question: &'a str,
    multi_select: bool,
    options: Vec<RawOption<'a>>,
}

/// 结构阶段的选项中间表示。
struct RawOption<'a> {
    label: &'a str,
    description: &'a str,
    preview: Option<&'a str>,
}

/// 题目字段白名单。
const QUESTION_FIELDS: [&str; 5] = ["id", "header", "question", "multi_select", "options"];
/// 选项字段白名单。
const OPTION_FIELDS: [&str; 3] = ["label", "description", "preview"];

/// 校验 `ask` / `ask_async` 参数并构造题目列表。
///
/// 失败返回 [`ToolFailure`]（`invalid_arguments`），不产生任何部分结果。
pub fn parse_arguments(arguments_json: &str) -> ToolResult<Vec<AskQuestion>> {
    let trimmed = arguments_json.trim();
    if trimmed.is_empty() {
        return Err(invalid("arguments must be a JSON object"));
    }
    let value: Value = serde_json::from_str(trimmed)
        .map_err(|error| invalid(format!("arguments are not valid JSON: {error}")))?;
    let Value::Object(object) = value else {
        return Err(invalid("arguments must be a JSON object"));
    };
    if let Some(unknown) = object.keys().find(|key| key.as_str() != "questions") {
        return Err(invalid(format!(
            "unknown argument '{unknown}'; allowed: questions"
        )));
    }

    // 数量先于逐题结构：超量题目的字段不值得再校验。
    let entries = object
        .get("questions")
        .ok_or_else(|| invalid("missing required argument 'questions'"))?
        .as_array()
        .ok_or_else(|| invalid("'questions' must be an array"))?;
    if entries.is_empty() || entries.len() > MAX_ASK_QUESTIONS {
        return Err(invalid(format!(
            "ask requires 1 to {MAX_ASK_QUESTIONS} questions"
        )));
    }

    let raw = parse_structure(entries)?;
    check_character_limits(&raw)?;
    let resolved_ids = resolve_and_check_duplicates(&raw)?;
    check_previews(&raw)?;

    Ok(raw
        .into_iter()
        .zip(resolved_ids)
        .map(|(question, id)| AskQuestion {
            id,
            header: question.header.to_string(),
            question: question.question.to_string(),
            multi_select: question.multi_select,
            options: question
                .options
                .into_iter()
                .map(|option| AskOption {
                    label: option.label.to_string(),
                    description: option.description.to_string(),
                    preview: option.preview.map(str::to_string),
                })
                .collect(),
        })
        .collect())
}

/// 校验 `ask_async` 参数并构造题目列表（与 `ask` 共用全部结构与上限校验）。
pub fn parse_async_arguments(arguments_json: &str) -> ToolResult<Vec<AskQuestion>> {
    let questions = parse_arguments(arguments_json)?;
    Ok(questions)
}

/// `ask_async` 的立即回执：模型只见 `{"accepted":true}`，落库 JSON 自包含待答题目。
pub fn async_accepted_result(questions: &[AskQuestion], call_id: &str) -> ToolExecutionResult {
    ToolExecutionResult::AskAsyncAccepted {
        call_id: call_id.to_string(),
        questions: questions.to_vec(),
    }
}

/// 结构阶段：对象形状、字段白名单、必填字段与类型、选项数量。
fn parse_structure(entries: &[Value]) -> ToolResult<Vec<RawQuestion<'_>>> {
    let mut raw = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let number = index + 1;
        let object = entry
            .as_object()
            .ok_or_else(|| invalid(format!("question {number} must be an object")))?;
        if let Some(unknown) = object
            .keys()
            .find(|key| !QUESTION_FIELDS.contains(&key.as_str()))
        {
            return Err(invalid(format!(
                "question {number}: unknown field '{unknown}'; allowed: {}",
                QUESTION_FIELDS.join(", ")
            )));
        }
        let id = optional_field(object, "id", number, None)?.and_then(|text| {
            let trimmed = text.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        });
        let header = required_text(object, "header", number)?;
        let question = required_text(object, "question", number)?;
        let multi_select = match object.get("multi_select") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                return Err(invalid(format!(
                    "question {number}: \"multi_select\" must be a boolean"
                )));
            }
        };
        let options = match object.get("options") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => {
                if items.len() > MAX_ASK_OPTIONS {
                    return Err(invalid(format!(
                        "question {number}: at most {MAX_ASK_OPTIONS} options"
                    )));
                }
                parse_options(items, number)?
            }
            Some(_) => {
                return Err(invalid(format!(
                    "question {number}: \"options\" must be an array"
                )));
            }
        };
        raw.push(RawQuestion {
            id,
            header,
            question,
            multi_select,
            options,
        });
    }
    Ok(raw)
}

/// 选项结构：字段白名单、必填字段与类型（`description` 与 `preview` 均可选）。
fn parse_options<'a>(items: &'a [Value], number: usize) -> ToolResult<Vec<RawOption<'a>>> {
    let mut options = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let option_number = index + 1;
        let object = item.as_object().ok_or_else(|| {
            invalid(format!(
                "question {number}: option {option_number} must be an object"
            ))
        })?;
        if let Some(unknown) = object
            .keys()
            .find(|key| !OPTION_FIELDS.contains(&key.as_str()))
        {
            return Err(invalid(format!(
                "question {number}: option {option_number}: unknown field '{unknown}'; allowed: {}",
                OPTION_FIELDS.join(", ")
            )));
        }
        let label = required_field(object, "label", number, Some(option_number))?;
        let description =
            optional_field(object, "description", number, Some(option_number))?.unwrap_or("");
        let preview = optional_field(object, "preview", number, Some(option_number))?;
        options.push(RawOption {
            label,
            description,
            preview,
        });
    }
    Ok(options)
}

/// 字符上限、`id` 格式与控制字符。
///
/// 先比字符数再逐字符扫描：超长输入在长度检查就被拒，不会做无用的遍历。
fn check_character_limits(raw: &[RawQuestion<'_>]) -> ToolResult<()> {
    for (index, question) in raw.iter().enumerate() {
        let number = index + 1;
        if let Some(id) = question.id {
            check_field("id", id, number, None, MAX_ASK_ID_CHARS)?;
            check_id_format(id, number)?;
        }
        check_field(
            "header",
            question.header,
            number,
            None,
            MAX_ASK_HEADER_CHARS,
        )?;
        if question.header.chars().any(char::is_control) {
            return Err(invalid(format!(
                "question {number}: \"header\" contains a control character"
            )));
        }
        check_field(
            "question",
            question.question,
            number,
            None,
            MAX_ASK_QUESTION_CHARS,
        )?;
        for (option_index, option) in question.options.iter().enumerate() {
            let option_number = option_index + 1;
            check_field(
                "label",
                option.label,
                number,
                Some(option_number),
                MAX_ASK_LABEL_CHARS,
            )?;
            check_field(
                "description",
                option.description,
                number,
                Some(option_number),
                MAX_ASK_DESC_CHARS,
            )?;
        }
    }
    Ok(())
}

/// 显式 `id` 允许 ASCII 字母、数字、下划线与连字符（避免轻微命名差异触发无意义重试）。
fn check_id_format(id: &str, number: usize) -> ToolResult<()> {
    if !id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(invalid(format!(
            "question {number}: \"id\" must use ASCII letters, digits, underscores, or hyphens"
        )));
    }
    Ok(())
}

/// 单个文本字段：字符上限 → 控制字符。
fn check_field(
    name: &str,
    text: &str,
    number: usize,
    option: Option<usize>,
    limit: usize,
) -> ToolResult<()> {
    if text.chars().count() > limit {
        return Err(invalid(format!(
            "{} \"{name}\" is longer than {limit} characters",
            question_prefix(number, option)
        )));
    }
    if has_control(text) {
        return Err(invalid(format!(
            "{} \"{name}\" contains a control character",
            question_prefix(number, option)
        )));
    }
    Ok(())
}

/// 补全省略的 `id`（自动分配不冲突的 `q1`..`qN`）并校验跨题 `id` 与题内 `label` 去重。
fn resolve_and_check_duplicates(raw: &[RawQuestion<'_>]) -> ToolResult<Vec<String>> {
    let mut explicit_ids: HashSet<String> = HashSet::with_capacity(raw.len());
    for (index, question) in raw.iter().enumerate() {
        let number = index + 1;
        if let Some(id) = question.id
            && !explicit_ids.insert(id.to_string())
        {
            return Err(invalid(format!(
                "question {number}: duplicate question id \"{id}\""
            )));
        }
        let mut labels: HashSet<&str> = HashSet::with_capacity(question.options.len());
        for option in &question.options {
            let trimmed_label = option.label.trim();
            if !labels.insert(trimmed_label) {
                return Err(invalid(format!(
                    "question {number}: duplicate option label \"{trimmed_label}\""
                )));
            }
        }
    }
    let mut used = explicit_ids;
    let mut next_auto = 1usize;
    let mut resolved = Vec::with_capacity(raw.len());
    for question in raw {
        if let Some(id) = question.id {
            resolved.push(id.to_string());
        } else {
            let mut candidate = format!("q{next_auto}");
            while !used.insert(candidate.clone()) {
                next_auto += 1;
                candidate = format!("q{next_auto}");
            }
            next_auto += 1;
            resolved.push(candidate);
        }
    }
    Ok(resolved)
}

/// preview：单条字节、控制字符以及整次合计字节（不对行数或单行宽硬拒绝）。
fn check_previews(raw: &[RawQuestion<'_>]) -> ToolResult<()> {
    let mut total = 0usize;
    for (index, question) in raw.iter().enumerate() {
        let number = index + 1;
        for (option_index, option) in question.options.iter().enumerate() {
            let option_number = option_index + 1;
            let Some(preview) = option.preview else {
                continue;
            };
            if preview.len() > MAX_ASK_PREVIEW_BYTES {
                return Err(invalid(format!(
                    "question {number}: option {option_number}: preview exceeds {MAX_ASK_PREVIEW_BYTES} bytes"
                )));
            }
            if has_control(preview) {
                return Err(invalid(format!(
                    "question {number}: option {option_number} preview contains a control character"
                )));
            }
            total = total.saturating_add(preview.len());
            if total > MAX_ASK_PREVIEW_TOTAL_BYTES {
                return Err(invalid(format!(
                    "ask previews exceed {MAX_ASK_PREVIEW_TOTAL_BYTES} bytes in total"
                )));
            }
        }
    }
    Ok(())
}

/// 按题目顺序组装作答结果。
///
/// 缺失的 `id` 视为空数组（事件层保证全答，这里只做防御）；答案按首次出现去重，
/// 手写文本由客户端约定放在数组最后，因此顺序天然保留在末尾。
pub fn answered_result(
    questions: &[AskQuestion],
    submission: &AskSubmission,
) -> ToolExecutionResult {
    let answered = questions
        .iter()
        .map(|question| AnsweredQuestion {
            id: question.id.clone(),
            header: question.header.clone(),
            question: question.question.clone(),
            answers: dedupe(
                submission
                    .answers
                    .get(&question.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            ),
            note: submission
                .notes
                .get(&question.id)
                .map(|note| note.trim())
                .filter(|note| !note.is_empty())
                .map(str::to_string),
        })
        .collect();
    let overall_note = submission
        .overall_note
        .as_deref()
        .map(str::trim)
        .filter(|note| !note.is_empty())
        .map(str::to_string);
    ToolExecutionResult::Ask(AskResult {
        questions: answered,
        overall_note,
    })
}

/// 去重并保留首次出现顺序。
fn dedupe(answers: &[String]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(answers.len());
    answers
        .iter()
        .filter(|answer| seen.insert(answer.as_str()))
        .cloned()
        .collect()
}

/// 必填字符串字段（题目层）。
fn required_text<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    number: usize,
) -> ToolResult<&'a str> {
    required_field(object, key, number, None)
}

/// 必填字符串字段（题目层或选项层；拒绝空串或全空白）。
fn required_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    number: usize,
    option: Option<usize>,
) -> ToolResult<&'a str> {
    match object.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text),
        Some(Value::String(_)) => Err(invalid(format!(
            "{} \"{key}\" must not be empty",
            question_prefix(number, option)
        ))),
        Some(_) => Err(invalid(format!(
            "{} \"{key}\" must be a string",
            question_prefix(number, option)
        ))),
        None => Err(invalid(format!(
            "{} missing required field \"{key}\"",
            question_prefix(number, option)
        ))),
    }
}

/// 可选字符串字段（题目层或选项层；缺失或 `null` 返回 `Ok(None)`）。
fn optional_field<'a>(
    object: &'a serde_json::Map<String, Value>,
    key: &str,
    number: usize,
    option: Option<usize>,
) -> ToolResult<Option<&'a str>> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(invalid(format!(
            "{} \"{key}\" must be a string",
            question_prefix(number, option)
        ))),
    }
}

/// `question {n}` 或 `question {n}: option {m}` 前缀。
fn question_prefix(number: usize, option: Option<usize>) -> String {
    match option {
        Some(option) => format!("question {number}: option {option}:"),
        None => format!("question {number}:"),
    }
}

/// 是否含不可见控制字符（`\n` 与 `\t` 允许）。
fn has_control(text: &str) -> bool {
    text.chars()
        .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
}

/// 参数非法（消息只描述字段与期望，不回显参数正文）。
fn invalid(message: impl Into<String>) -> ToolFailure {
    ToolFailure::invalid(message)
}

#[cfg(test)]
mod tests;
