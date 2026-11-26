//! ACP `elicitation/create`（Form 与 URL 模式）及 `elicitation/complete` 协议解析与编解码。
//!
//! 职责：
//! - 校验并解析 `elicitation/create` 的 `form` 与 `url` 模式参数（URL 强制仅允许 `http://` / `https://`）；
//! - 将受限 JSON Schema `requestedSchema` 映射为原生 `AskQuestion` 列表（含 OpenCode `<key>_custom` 合并）；
//! - 将 `AskAnswers` 反向编码回 ACP `content` JSON 对象（按映射还原选项常量与 `<key>_custom`）；
//! - 编码 `AcpElicitationDecision` 为 JSON-RPC 2.0 响应行，并解析 `elicitation/complete` 通知。

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::chat::tools::ask::{AskAnswers, AskOption, AskQuestion};

use super::protocol::encode_response_ok;

/// 题目短标签最大字符数。
const MAX_ELICITATION_HEADER_CHARS: usize = 24;

/// 宿主对 `elicitation/create` 做出的最终裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpElicitationDecision {
    Accept { content: Option<Value> },
    Decline,
    Cancel,
}

/// 已解析的 `form` 模式提问表单及双向字段映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedElicitationForm {
    pub questions: Vec<AskQuestion>,
    pub fields: Vec<ElicitationFieldMapping>,
    pub required: Vec<bool>,
}

/// 单个选项展示标签到原始 JSON 常量值的映射。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElicitationOptionValue {
    pub label: String,
    pub value: Value,
}

/// 单个表单字段的输入与编码形态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitationFieldKind {
    SingleSelect {
        options: Vec<ElicitationOptionValue>,
    },
    MultiSelect {
        options: Vec<ElicitationOptionValue>,
    },
    Boolean,
    FreeText,
    Integer,
    Number,
}

/// 单题 `AskQuestion` 与源 JSON Schema 属性间的映射规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElicitationFieldMapping {
    pub question_id: String,
    pub property_key: Option<String>,
    pub custom_field: Option<String>,
    pub kind: ElicitationFieldKind,
}

/// `elicitation/create` 的两种协议模式载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpElicitationMode {
    Form {
        message: String,
        requested_schema: Value,
        form: ParsedElicitationForm,
    },
    Url {
        elicitation_id: String,
        url: String,
        host: String,
        message: String,
    },
}

/// 外部 Agent 发起的 `elicitation/create` 反向请求载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpElicitationRequest {
    pub rpc_id: Value,
    pub session_id: Option<String>,
    pub tool_call_id: Option<String>,
    pub mode: AcpElicitationMode,
}

impl ParsedElicitationForm {
    /// 将用户在 `Ask` 面板的作答还原为 ACP `elicitation/create` `content` 对象。
    pub fn encode_answers(&self, answers: &AskAnswers) -> Value {
        let mut content = Map::new();
        for mapping in &self.fields {
            let Some(key) = mapping.property_key.as_deref() else {
                continue;
            };
            let Some(vals) = answers.get(&mapping.question_id) else {
                continue;
            };
            if vals.is_empty() {
                continue;
            }

            match &mapping.kind {
                ElicitationFieldKind::SingleSelect { options } => {
                    let Some(chosen) = vals.first() else {
                        continue;
                    };
                    if let Some(matched) = options.iter().find(|opt| opt.label == *chosen) {
                        content.insert(key.to_string(), matched.value.clone());
                    } else if let Some(custom_key) = &mapping.custom_field {
                        content.insert(custom_key.clone(), Value::String(chosen.clone()));
                    } else {
                        content.insert(key.to_string(), Value::String(chosen.clone()));
                    }
                }
                ElicitationFieldKind::MultiSelect { options } => {
                    let mut selected_vals = Vec::new();
                    let mut custom_texts = Vec::new();
                    for val in vals {
                        if let Some(matched) = options.iter().find(|opt| opt.label == *val) {
                            selected_vals.push(matched.value.clone());
                        } else {
                            custom_texts.push(val.clone());
                        }
                    }
                    if let Some(custom_key) = &mapping.custom_field {
                        content.insert(key.to_string(), Value::Array(selected_vals));
                        if !custom_texts.is_empty() {
                            content
                                .insert(custom_key.clone(), Value::String(custom_texts.join(", ")));
                        }
                    } else {
                        for custom in custom_texts {
                            selected_vals.push(Value::String(custom));
                        }
                        content.insert(key.to_string(), Value::Array(selected_vals));
                    }
                }
                ElicitationFieldKind::Boolean => {
                    let Some(chosen) = vals.first() else {
                        continue;
                    };
                    match chosen.trim().to_ascii_lowercase().as_str() {
                        "yes" | "true" | "1" | "y" => {
                            content.insert(key.to_string(), Value::Bool(true));
                        }
                        "no" | "false" | "0" | "n" => {
                            content.insert(key.to_string(), Value::Bool(false));
                        }
                        _ => {
                            content.insert(key.to_string(), Value::String(chosen.clone()));
                        }
                    }
                }
                ElicitationFieldKind::FreeText => {
                    content.insert(key.to_string(), Value::String(vals.join("\n")));
                }
                ElicitationFieldKind::Integer => {
                    let raw = vals.first().map_or("", String::as_str);
                    let trimmed = raw.trim();
                    if let Ok(parsed) = trimmed.parse::<i64>() {
                        content.insert(key.to_string(), Value::Number(parsed.into()));
                    } else {
                        content.insert(key.to_string(), Value::String(raw.to_string()));
                    }
                }
                ElicitationFieldKind::Number => {
                    let raw = vals.first().map_or("", String::as_str);
                    let trimmed = raw.trim();
                    if let Ok(parsed) = trimmed.parse::<f64>()
                        && let Some(num) = serde_json::Number::from_f64(parsed)
                    {
                        content.insert(key.to_string(), Value::Number(num));
                    } else {
                        content.insert(key.to_string(), Value::String(raw.to_string()));
                    }
                }
            }
        }
        Value::Object(content)
    }
}

/// 解析 `elicitation/create`（及 `session/create_elicitation`）反向请求参数。
///
/// 未知模式、非法 schema 或非 `http://`/`https://` 的不安全 URL 会返回英文错误描述，
/// 由调用方回传 JSON-RPC `-32602`（Invalid params）。
pub fn parse_elicitation_request(
    rpc_id: Value,
    params: &Value,
) -> Result<AcpElicitationRequest, String> {
    let obj = params
        .as_object()
        .ok_or_else(|| "elicitation params must be a JSON object".to_string())?;
    let session_id =
        trimmed_str(obj.get("sessionId")).or_else(|| trimmed_str(obj.get("session_id")));
    let tool_call_id =
        trimmed_str(obj.get("toolCallId")).or_else(|| trimmed_str(obj.get("tool_call_id")));
    let message = trimmed_str(obj.get("message")).unwrap_or_default();

    let mode_name = match obj.get("mode") {
        Some(Value::String(m)) => m.trim().to_string(),
        Some(_) => return Err("elicitation `mode` must be a string".to_string()),
        None if obj.contains_key("requestedSchema") => "form".to_string(),
        None if obj.contains_key("url") => "url".to_string(),
        None => return Err("missing elicitation `mode`".to_string()),
    };

    let mode = match mode_name.as_str() {
        "form" => {
            let requested_schema = match obj.get("requestedSchema") {
                None | Some(Value::Null) => json!({}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => return Err("`requestedSchema` must be a JSON object".to_string()),
            };
            let form = parse_elicitation_form(&message, &requested_schema)?;
            AcpElicitationMode::Form {
                message,
                requested_schema,
                form,
            }
        }
        "url" => {
            let raw_url = obj
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing `url` for url elicitation".to_string())?;
            let (url, host) = validate_and_extract_host(raw_url)?;
            let elicitation_id = trimmed_str(obj.get("elicitationId"))
                .or_else(|| trimmed_str(obj.get("elicitation_id")))
                .unwrap_or_else(|| rpc_id_to_string(&rpc_id));
            AcpElicitationMode::Url {
                elicitation_id,
                url,
                host,
                message,
            }
        }
        other => return Err(format!("unsupported elicitation mode `{other}`")),
    };

    Ok(AcpElicitationRequest {
        rpc_id,
        session_id,
        tool_call_id,
        mode,
    })
}

/// 解析 `elicitation/complete` 通知，提取非空 `elicitationId`。
pub fn parse_elicitation_complete(params: &Value) -> Option<String> {
    trimmed_str(params.get("elicitationId")).or_else(|| trimmed_str(params.get("elicitation_id")))
}

/// 将宿主 elicitation 裁决编码为 JSON-RPC 2.0 成功响应行（不含末尾 `\n`）。
pub fn encode_elicitation_decision(
    id: &Value,
    decision: &AcpElicitationDecision,
) -> Result<String, String> {
    let result = match decision {
        AcpElicitationDecision::Accept {
            content: Some(content),
        } => json!({
            "action": "accept",
            "content": content,
        }),
        AcpElicitationDecision::Accept { content: None } => json!({
            "action": "accept",
        }),
        AcpElicitationDecision::Decline => json!({
            "action": "decline",
        }),
        AcpElicitationDecision::Cancel => json!({
            "action": "cancel",
        }),
    };
    encode_response_ok(id, result)
}

/// 严格校验外部 URL：仅接受无空白/控制字符的 `http://` 或 `https://`，并提取非空 `host`。
pub fn validate_and_extract_host(raw_url: &str) -> Result<(String, String), String> {
    if raw_url.is_empty()
        || raw_url
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control())
    {
        return Err("elicitation URL must be non-empty without whitespace or control chars".into());
    }

    let rest = if raw_url.len() >= 8
        && raw_url.is_char_boundary(8)
        && raw_url[..8].eq_ignore_ascii_case("https://")
    {
        &raw_url[8..]
    } else if raw_url.len() >= 7
        && raw_url.is_char_boundary(7)
        && raw_url[..7].eq_ignore_ascii_case("http://")
    {
        &raw_url[7..]
    } else {
        return Err("elicitation URL must use http:// or https://".into());
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('\\') {
        return Err("elicitation URL missing valid host".into());
    }
    if authority.contains('@') {
        return Err("elicitation URL must not contain userinfo (`@`)".into());
    }

    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, after_close)) = after_open.split_once(']') else {
            return Err("elicitation URL has malformed IPv6 host".into());
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return Err("elicitation URL has invalid IPv6 host".into());
        }
        if let Some(port_part) = after_close.strip_prefix(':') {
            if !is_valid_port(port_part) {
                return Err("elicitation URL has invalid port".into());
            }
        } else if !after_close.is_empty() {
            return Err("elicitation URL has malformed IPv6 authority".into());
        }
        format!("[{ipv6}]")
    } else {
        let (host_only, port_opt) = match authority.split_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (authority, None),
        };
        if let Some(port) = port_opt
            && !is_valid_port(port)
        {
            return Err("elicitation URL has invalid port".into());
        }
        if host_only.is_empty() || host_only.starts_with('.') || host_only.contains(':') {
            return Err("elicitation URL missing valid host".into());
        }
        host_only.to_string()
    };

    Ok((raw_url.to_string(), host))
}

fn is_valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|p| p > 0)
}

/// 将 `requestedSchema` 解析为 `AskQuestion` 列表与字段映射。
pub fn parse_elicitation_form(
    message: &str,
    requested_schema: &Value,
) -> Result<ParsedElicitationForm, String> {
    let empty_map = Map::new();
    let properties = requested_schema
        .get("properties")
        .and_then(Value::as_object)
        .unwrap_or(&empty_map);
    let required: HashSet<&str> = requested_schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    // 先识别 `<key>_custom` 伴生字段，避免为它单独生成题目。
    let mut custom_siblings: HashMap<String, String> = HashMap::new();
    let mut absorbed_custom_keys: HashSet<String> = HashSet::new();
    for (key, prop) in properties {
        if !is_choice_property(prop) {
            continue;
        }
        let custom_key = format!("{key}_custom");
        if let Some(custom_prop) = properties.get(&custom_key)
            && !required.contains(custom_key.as_str())
            && is_optional_custom_string(custom_prop)
        {
            custom_siblings.insert(key.clone(), custom_key.clone());
            absorbed_custom_keys.insert(custom_key);
        }
    }

    let usable_count = properties
        .keys()
        .filter(|key| !absorbed_custom_keys.contains(*key))
        .count();

    let mut questions = Vec::new();
    let mut fields = Vec::new();
    let mut required_flags = Vec::new();
    let mut used_ids = HashSet::new();

    for (key, prop) in properties {
        if absorbed_custom_keys.contains(key) {
            continue;
        }
        let Some(prop_obj) = prop.as_object() else {
            continue;
        };

        let question_id = unique_question_id(key, &mut used_ids);
        let header_src = trimmed_str(prop_obj.get("title")).unwrap_or_else(|| key.clone());
        let header = clip_header(&header_src);
        let question_text = build_question_text(message, key, prop_obj, usable_count == 1);
        let custom_field = custom_siblings.get(key).cloned();

        let (multi_select, options, kind) = parse_property_kind(prop);

        questions.push(AskQuestion {
            id: question_id.clone(),
            header,
            question: question_text,
            multi_select,
            options,
        });
        fields.push(ElicitationFieldMapping {
            question_id,
            property_key: Some(key.clone()),
            custom_field,
            kind,
        });
        required_flags.push(required.contains(key.as_str()));
    }

    if questions.is_empty() {
        let fallback_text = if message.trim().is_empty() {
            "Please provide a response".to_string()
        } else {
            message.trim().to_string()
        };
        questions.push(AskQuestion {
            id: "response".to_string(),
            header: "Input".to_string(),
            question: fallback_text,
            multi_select: false,
            options: Vec::new(),
        });
        fields.push(ElicitationFieldMapping {
            question_id: "response".to_string(),
            property_key: None,
            custom_field: None,
            kind: ElicitationFieldKind::FreeText,
        });
        required_flags.push(false);
    }

    Ok(ParsedElicitationForm {
        questions,
        fields,
        required: required_flags,
    })
}

fn schema_primary_type(prop: &Value) -> Option<&str> {
    match prop.get("type") {
        Some(Value::String(s)) => Some(s.as_str()),
        Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).find(|s| *s != "null"),
        _ => None,
    }
}

fn parse_property_kind(prop: &Value) -> (bool, Vec<AskOption>, ElicitationFieldKind) {
    let prop_type = schema_primary_type(prop);

    if prop_type == Some("array")
        && let Some(items) = prop.get("items")
    {
        let (ask_opts, opt_vals) = extract_choice_options(items);
        if !ask_opts.is_empty() {
            return (
                true,
                ask_opts,
                ElicitationFieldKind::MultiSelect { options: opt_vals },
            );
        }
    }

    if prop_type != Some("array") {
        let (ask_opts, opt_vals) = extract_choice_options(prop);
        if !ask_opts.is_empty() {
            return (
                false,
                ask_opts,
                ElicitationFieldKind::SingleSelect { options: opt_vals },
            );
        }
    }

    match prop_type {
        Some("boolean") => (
            false,
            vec![
                AskOption {
                    label: "Yes".to_string(),
                    description: String::new(),
                    preview: None,
                },
                AskOption {
                    label: "No".to_string(),
                    description: String::new(),
                    preview: None,
                },
            ],
            ElicitationFieldKind::Boolean,
        ),
        Some("integer") => (false, Vec::new(), ElicitationFieldKind::Integer),
        Some("number") => (false, Vec::new(), ElicitationFieldKind::Number),
        _ => (false, Vec::new(), ElicitationFieldKind::FreeText),
    }
}

fn is_choice_property(prop: &Value) -> bool {
    let prop_type = schema_primary_type(prop);
    if prop_type == Some("array") {
        return prop
            .get("items")
            .is_some_and(|items| !extract_choice_options(items).0.is_empty());
    }
    !extract_choice_options(prop).0.is_empty()
}

fn is_optional_custom_string(prop: &Value) -> bool {
    schema_primary_type(prop) == Some("string")
        && prop.get("enum").is_none()
        && prop.get("oneOf").is_none()
        && prop.get("anyOf").is_none()
}

fn unique_choice_label(base: &str, seen: &mut HashSet<String>) -> String {
    if seen.insert(base.to_string()) {
        return base.to_string();
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base} ({suffix})");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn extract_choice_options(schema: &Value) -> (Vec<AskOption>, Vec<ElicitationOptionValue>) {
    let mut ask_opts = Vec::new();
    let mut opt_vals = Vec::new();
    let mut seen_labels = HashSet::new();

    if let Some(items) = schema.get("enum").and_then(Value::as_array) {
        for item in items {
            let base = json_value_label(item);
            if base.is_empty() {
                continue;
            }
            let label = unique_choice_label(&base, &mut seen_labels);
            ask_opts.push(AskOption {
                label: label.clone(),
                description: String::new(),
                preview: None,
            });
            opt_vals.push(ElicitationOptionValue {
                label,
                value: item.clone(),
            });
        }
        return (ask_opts, opt_vals);
    }

    let branches = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array);
    if let Some(branches) = branches {
        for branch in branches {
            let Some(val) = branch.get("const").or_else(|| {
                branch
                    .get("enum")
                    .and_then(Value::as_array)
                    .and_then(|arr| (arr.len() == 1).then(|| arr.first()).flatten())
            }) else {
                continue;
            };
            let base = trimmed_str(branch.get("title"))
                .or_else(|| trimmed_str(branch.get("label")))
                .unwrap_or_else(|| json_value_label(val));
            if base.is_empty() {
                continue;
            }
            let label = unique_choice_label(&base, &mut seen_labels);
            let description = trimmed_str(branch.get("description")).unwrap_or_default();
            ask_opts.push(AskOption {
                label: label.clone(),
                description,
                preview: None,
            });
            opt_vals.push(ElicitationOptionValue {
                label,
                value: val.clone(),
            });
        }
    }

    (ask_opts, opt_vals)
}

fn json_value_label(val: &Value) -> String {
    match val {
        Value::String(s) => s.trim().to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "null".to_string(),
        other => other.to_string(),
    }
}

fn build_question_text(
    message: &str,
    key: &str,
    prop_obj: &Map<String, Value>,
    is_single_question: bool,
) -> String {
    let prop_text =
        trimmed_str(prop_obj.get("description")).or_else(|| trimmed_str(prop_obj.get("title")));
    let msg = message.trim();

    if is_single_question {
        return match prop_text {
            Some(pt) if msg.is_empty() || pt == msg || pt.contains(msg) => pt,
            Some(pt) if msg.contains(&pt) => msg.to_string(),
            Some(pt) if pt.chars().count() <= 120 => format!("{msg}\n{pt}"),
            Some(pt) => pt,
            None if !msg.is_empty() => msg.to_string(),
            None => key.to_string(),
        };
    }

    prop_text.unwrap_or_else(|| key.to_string())
}

fn unique_question_id(key: &str, used: &mut HashSet<String>) -> String {
    let mut base: String = key
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if base.is_empty() {
        base = "question".to_string();
    }
    if used.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}_{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn clip_header(raw: &str) -> String {
    let single_line = raw.lines().next().unwrap_or(raw).trim();
    let base = if single_line.is_empty() {
        "Question"
    } else {
        single_line
    };
    if base.chars().count() <= MAX_ELICITATION_HEADER_CHARS {
        return base.to_string();
    }
    let end = base
        .char_indices()
        .nth(MAX_ELICITATION_HEADER_CHARS.saturating_sub(1))
        .map_or(base.len(), |(idx, _)| idx);
    format!("{}…", &base[..end])
}

fn trimmed_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn rpc_id_to_string(rpc_id: &Value) -> String {
    match rpc_id {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}
