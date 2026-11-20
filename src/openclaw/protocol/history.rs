//! OpenClaw `chat.history` 分页、消息块与共享 JSON 防御性取值辅助。

use serde_json::Value;

use super::parsers::parse_usage;
use super::{
    OpenClawHistoryAttachment, OpenClawHistoryMessage, OpenClawHistoryPage, OpenClawHistoryTool,
    OpenClawInFlightRun,
};

/// 解析 `chat.history` 分页历史。
pub fn parse_chat_history(session_key: &str, payload: Option<&Value>) -> OpenClawHistoryPage {
    let resolved_key = payload
        .and_then(|p| first_str(p, &["sessionKey", "key"]))
        .unwrap_or_else(|| session_key.to_string());

    let messages = extract_array(payload, &["messages", "items"])
        .into_iter()
        .enumerate()
        .map(|(idx, msg)| parse_history_message(idx, msg))
        .collect();

    let in_flight_run = payload
        .and_then(|p| p.get("inFlightRun").or_else(|| p.get("in_flight_run")))
        .and_then(parse_in_flight_run);

    let session_info = payload.and_then(|p| p.get("sessionInfo").or_else(|| p.get("session")));
    let model = payload
        .and_then(|p| extract_model_id(p.get("model")))
        .or_else(|| session_info.and_then(|s| extract_model_id(s.get("model"))));
    let context_tokens = payload
        .and_then(|p| first_u64(p, &["contextTokens", "context_tokens"]))
        .or_else(|| session_info.and_then(|s| first_u64(s, &["contextTokens", "context_tokens"])));
    let context_window = payload
        .and_then(|p| first_u64(p, &["contextWindow", "context_window"]))
        .or_else(|| session_info.and_then(|s| first_u64(s, &["contextWindow", "context_window"])));
    let has_more = payload
        .and_then(|p| first_bool(p, &["hasMore", "has_more"]))
        .unwrap_or(false);

    OpenClawHistoryPage {
        session_key: resolved_key,
        messages,
        in_flight_run,
        model,
        context_tokens,
        context_window,
        has_more,
    }
}

/// 解析 Plan 步骤列表。
pub fn parse_plan_steps(val: &Value) -> Vec<(String, String)> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let step = first_str(item, &["step", "title", "label", "text"])?;
                    let status =
                        first_str(item, &["status", "state"]).unwrap_or_else(|| "pending".into());
                    Some((step, status))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_in_flight_run(val: &Value) -> Option<OpenClawInFlightRun> {
    let run_id = first_str(val, &["runId", "run_id", "id"])?;
    let text = first_raw_str(val, &["text", "content"])
        .or_else(|| val.get("message").and_then(extract_text_from_value))
        .unwrap_or_default();
    let thinking = first_raw_str(val, &["thinking", "reasoning"]);
    let status = first_str(val, &["status", "phase"]);
    let plan = val.get("plan");
    let plan_explanation = plan
        .and_then(|p| first_str(p, &["explanation", "summary"]))
        .or_else(|| first_str(val, &["planExplanation", "plan_explanation"]));
    let plan_steps = plan
        .and_then(|p| p.get("steps"))
        .or_else(|| val.get("planSteps"))
        .map(parse_plan_steps)
        .unwrap_or_default();

    Some(OpenClawInFlightRun {
        run_id,
        text,
        thinking,
        status,
        plan_explanation,
        plan_steps,
    })
}

fn parse_history_message(idx: usize, val: &Value) -> OpenClawHistoryMessage {
    let meta = val.get("__openclaw");
    let entry_id = meta
        .and_then(|m| first_str(m, &["id", "entryId"]))
        .or_else(|| first_str(val, &["entryId", "entry_id", "id"]));
    let id = first_str(val, &["id"])
        .or_else(|| entry_id.clone())
        .unwrap_or_else(|| format!("msg-{idx}"));
    let seq = meta
        .and_then(|m| first_u64(m, &["seq"]))
        .or_else(|| first_u64(val, &["seq"]));
    let role = first_str(val, &["role"]).unwrap_or_else(|| "assistant".to_string());
    let timestamp_ms = first_i64(val, &["timestampMs", "timestamp", "createdAtMs", "ts"]);
    let raw_kind = meta
        .and_then(|m| first_str(m, &["kind", "type"]))
        .or_else(|| first_str(val, &["kind", "type"]));

    let is_compaction = first_bool(val, &["isCompaction", "is_compaction"])
        .or_else(|| meta.and_then(|m| first_bool(m, &["compaction", "isCompaction"])))
        .unwrap_or_else(|| raw_kind.as_deref() == Some("compaction"));
    let is_reset = first_bool(val, &["isReset", "is_reset"])
        .or_else(|| meta.and_then(|m| first_bool(m, &["reset", "isReset"])))
        .unwrap_or_else(|| raw_kind.as_deref() == Some("reset"));

    let kind = raw_kind.unwrap_or_else(|| {
        if is_compaction {
            "compaction".to_string()
        } else if is_reset {
            "reset".to_string()
        } else {
            role.clone()
        }
    });

    let mut text = String::new();
    let mut thinking_buf = String::new();
    let mut tools: Vec<OpenClawHistoryTool> = Vec::new();
    let mut attachments: Vec<OpenClawHistoryAttachment> = Vec::new();

    if let Some(content) = val.get("content") {
        collect_content_blocks(
            content,
            &mut text,
            &mut thinking_buf,
            &mut tools,
            &mut attachments,
        );
    }
    if text.is_empty()
        && let Some(t) = first_raw_str(val, &["text", "summary"])
    {
        text = t;
    }
    if thinking_buf.is_empty()
        && let Some(t) = first_raw_str(val, &["thinking", "reasoning"])
    {
        thinking_buf = t;
    }

    if let Some(arr) = val
        .get("attachments")
        .or_else(|| val.get("media"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(att) = parse_history_attachment(item) {
                attachments.push(att);
            }
        }
    }

    let provider = first_str(val, &["provider", "modelProvider", "model_provider"]);
    let model =
        extract_model_id(val.get("model")).or_else(|| first_str(val, &["modelId", "model_id"]));
    let usage = val.get("usage").and_then(parse_usage);
    let duration_ms = first_i64(
        val,
        &["durationMs", "duration_ms", "elapsedMs", "elapsed_ms"],
    );
    let agent_id = first_str(val, &["agentId", "agent_id"])
        .or_else(|| meta.and_then(|m| first_str(m, &["agentId", "agent_id"])));

    OpenClawHistoryMessage {
        id,
        entry_id,
        seq,
        role,
        timestamp_ms,
        kind,
        text,
        thinking: (!thinking_buf.is_empty()).then_some(thinking_buf),
        tools,
        attachments,
        is_compaction,
        is_reset,
        model,
        provider,
        usage,
        duration_ms,
        agent_id,
    }
}

fn collect_content_blocks(
    content: &Value,
    text: &mut String,
    thinking: &mut String,
    tools: &mut Vec<OpenClawHistoryTool>,
    attachments: &mut Vec<OpenClawHistoryAttachment>,
) {
    if let Some(s) = content.as_str() {
        text.push_str(s);
        return;
    }
    let Some(blocks) = content.as_array() else {
        return;
    };
    for block in blocks {
        let block_type = first_str(block, &["type"]).unwrap_or_else(|| "text".to_string());
        match block_type.as_str() {
            "text" | "output_text" | "input_text" => {
                if let Some(part) = first_raw_str(block, &["text", "content"]) {
                    if !text.is_empty() && !part.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&part);
                }
            }
            "thinking" | "reasoning" => {
                if let Some(part) = first_raw_str(block, &["thinking", "text", "content"]) {
                    if !thinking.is_empty() && !part.is_empty() {
                        thinking.push('\n');
                    }
                    thinking.push_str(&part);
                }
            }
            "toolCall" | "tool_use" | "tool_call" => {
                let call_id = first_str(block, &["id", "callId", "toolCallId"])
                    .unwrap_or_else(|| format!("call-{}", tools.len()));
                let name = first_str(block, &["name", "toolName"]).unwrap_or_else(|| "tool".into());
                let args_json = block
                    .get("arguments")
                    .or_else(|| block.get("args"))
                    .or_else(|| block.get("input"))
                    .map(stringify_json_compact);
                tools.push(OpenClawHistoryTool {
                    call_id,
                    name,
                    args_json,
                    result_text: None,
                    is_error: false,
                });
            }
            "toolResult" | "tool_result" => {
                let call_id = first_str(block, &["toolCallId", "tool_use_id", "callId", "id"])
                    .unwrap_or_default();
                let result_text = block
                    .get("content")
                    .or_else(|| block.get("result"))
                    .or_else(|| block.get("output"))
                    .or_else(|| block.get("text"))
                    .and_then(extract_text_from_value);
                let is_error = first_bool(block, &["isError", "is_error"]).unwrap_or(false);
                if let Some(existing) = tools
                    .iter_mut()
                    .find(|t| !call_id.is_empty() && t.call_id == call_id)
                {
                    existing.result_text = result_text;
                    existing.is_error = is_error;
                } else {
                    let name =
                        first_str(block, &["name", "toolName"]).unwrap_or_else(|| "tool".into());
                    tools.push(OpenClawHistoryTool {
                        call_id,
                        name,
                        args_json: None,
                        result_text,
                        is_error,
                    });
                }
            }
            "image" | "audio" | "video" | "file" | "media" => {
                if let Some(att) = parse_history_attachment(block) {
                    attachments.push(att);
                }
            }
            _ => {}
        }
    }
}

fn parse_history_attachment(val: &Value) -> Option<OpenClawHistoryAttachment> {
    let kind = first_str(val, &["type", "kind"]).unwrap_or_else(|| "file".to_string());
    let url = first_str(val, &["url", "path", "filePath", "uri"]).or_else(|| {
        val.get("source")
            .and_then(|s| first_str(s, &["url", "path"]))
    })?;
    let file_name = first_str(val, &["fileName", "file_name", "name"]);
    let mime_type = first_str(val, &["mimeType", "mime_type", "mediaType"]);
    Some(OpenClawHistoryAttachment {
        kind,
        url,
        file_name,
        mime_type,
    })
}

pub(crate) fn extract_model_id(val: Option<&Value>) -> Option<String> {
    let val = val?;
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    first_str(val, &["primary", "id", "model"])
}

pub(crate) fn extract_text_from_value(val: &Value) -> Option<String> {
    if let Some(s) = val.as_str() {
        return Some(s.to_string());
    }
    if let Some(arr) = val.as_array() {
        let joined: Vec<String> = arr.iter().filter_map(extract_text_from_value).collect();
        return (!joined.is_empty()).then(|| joined.join("\n"));
    }
    if let Some(obj) = val.as_object() {
        for key in ["text", "delta", "preview", "summary"] {
            if let Some(s) = obj.get(key).and_then(Value::as_str) {
                return Some(s.to_string());
            }
        }
        if let Some(content) = obj.get("content") {
            let extracted = extract_text_from_value(content);
            if extracted.as_deref().is_some_and(|s| !s.is_empty()) {
                return extracted;
            }
            if let Some(display) = obj
                .get("openclawDisplayContent")
                .and_then(extract_text_from_value)
                .filter(|s| !s.is_empty())
            {
                return Some(display);
            }
            if extracted.is_some() && obj.get("message").is_none() {
                return extracted;
            }
        } else if let Some(display) = obj
            .get("openclawDisplayContent")
            .and_then(extract_text_from_value)
            .filter(|s| !s.is_empty())
        {
            return Some(display);
        }
        if let Some(msg) = obj.get("message") {
            return extract_text_from_value(msg);
        }
    }
    None
}

fn stringify_json_compact(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    serde_json::to_string(val).unwrap_or_default()
}

pub(crate) fn extract_array<'a>(payload: Option<&'a Value>, keys: &[&str]) -> Vec<&'a Value> {
    let Some(val) = payload else {
        return Vec::new();
    };
    if let Some(arr) = val.as_array() {
        return arr.iter().collect();
    }
    for key in keys {
        if let Some(arr) = val.get(*key).and_then(Value::as_array) {
            return arr.iter().collect();
        }
    }
    Vec::new()
}

pub(crate) fn extract_string_list(val: &Value) -> Vec<String> {
    val.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item.as_str().map(str::trim).filter(|s| !s.is_empty()))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn first_str(val: &Value, keys: &[&str]) -> Option<String> {
    let obj = val.as_object()?;
    first_str_obj(obj, keys)
}

/// 保留原始空白字符的文本读取（用于流式增量与消息正文，不裁切空格）。
pub(crate) fn first_raw_str(val: &Value, keys: &[&str]) -> Option<String> {
    let obj = val.as_object()?;
    for key in keys {
        if let Some(s) = obj.get(*key).and_then(Value::as_str) {
            return Some(s.to_string());
        }
    }
    None
}

pub(crate) fn first_str_obj(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
    for key in keys {
        if let Some(s) = obj.get(*key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

pub(crate) fn first_bool(val: &Value, keys: &[&str]) -> Option<bool> {
    let obj = val.as_object()?;
    for key in keys {
        if let Some(b) = obj.get(*key).and_then(Value::as_bool) {
            return Some(b);
        }
    }
    None
}

pub(crate) fn first_u64(val: &Value, keys: &[&str]) -> Option<u64> {
    let obj = val.as_object()?;
    first_u64_obj(obj, keys)
}

pub(crate) fn first_u64_obj(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<u64> {
    for key in keys {
        if let Some(n) = obj.get(*key).and_then(Value::as_u64) {
            return Some(n);
        }
    }
    None
}

pub(crate) fn first_usize(val: &Value, keys: &[&str]) -> Option<usize> {
    first_u64(val, keys).and_then(|n| usize::try_from(n).ok())
}

pub(crate) fn first_i64(val: &Value, keys: &[&str]) -> Option<i64> {
    let obj = val.as_object()?;
    for key in keys {
        if let Some(n) = obj.get(*key).and_then(Value::as_i64) {
            return Some(n);
        }
    }
    None
}
