//! ACP v1 JSON-RPC 2.0 NDJSON 帧编解码与 `opencode v2.2.7` 线协议解析。
//!
//! 纯数据转换，不执行任何进程或 IO 操作，便于在无子进程时单独测试边界样例。

use serde_json::{Value, json};

use super::{
    AcpCapabilities, AcpEvent, AcpModelConfig, AcpModelOption, AcpPermissionDecision,
    AcpPermissionOption, AcpPermissionRequest,
};

/// 预览文本的最大字符数，防止过长参数污染权限弹窗。
const MAX_PREVIEW_CHARS: usize = 240;
/// `diff` 预览的最大字符数。
const MAX_DIFF_PREVIEW_CHARS: usize = 400;

/// 已解析的一条来自外部 Agent 的 NDJSON 行消息。
#[derive(Debug, Clone, PartialEq)]
pub enum IncomingMessage {
    /// 对我方客户端请求的响应（有有效整数 `id` 且无 `method`）。
    Response {
        id: u64,
        result: Result<Value, String>,
    },
    /// 服务端主动发起的反向请求（同时有非空 `id` 与 `method`）。
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// 服务端单向通知（有 `method` 且无有效 `id`）。
    Notification { method: String, params: Value },
}

/// 编码 Client → Agent JSON-RPC 请求行（不含末尾 `\n`）。
pub fn encode_request(id: u64, method: &str, params: Value) -> Result<String, String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    }))
    .map_err(|err| format!("failed to serialize ACP request `{method}`: {err}"))
}

/// 编码 Client → Agent JSON-RPC 通知行（不含末尾 `\n`）。
pub fn encode_notification(method: &str, params: Value) -> Result<String, String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "method": method,
        "params": params,
    }))
    .map_err(|err| format!("failed to serialize ACP notification `{method}`: {err}"))
}

/// 编码 Client → Agent 成功回执（用于 `session/request_permission` 等反向请求）。
pub fn encode_response_ok(id: &Value, result: Value) -> Result<String, String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    }))
    .map_err(|err| format!("failed to serialize ACP response: {err}"))
}

/// 编码 Client → Agent 错误回执（如未知方法返回 `-32601`）。
pub fn encode_response_error(id: &Value, code: i64, message: &str) -> Result<String, String> {
    serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        }
    }))
    .map_err(|err| format!("failed to serialize ACP error response: {err}"))
}

/// 将权限裁决编码为 ACP `session/request_permission` 回执行。
pub fn encode_permission_outcome(
    id: &Value,
    decision: &AcpPermissionDecision,
) -> Result<String, String> {
    let outcome = match decision {
        AcpPermissionDecision::Selected(option_id) => json!({
            "outcome": {
                "outcome": "selected",
                "optionId": option_id,
            }
        }),
        AcpPermissionDecision::Cancelled => json!({
            "outcome": {
                "outcome": "cancelled",
            }
        }),
    };
    encode_response_ok(id, outcome)
}

/// 构造 `initialize` 请求参数。
pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": 1,
        "clientCapabilities": {
            "fs": {
                "readTextFile": false,
                "writeTextFile": false
            },
            "terminal": false,
            "elicitation": {
                "form": {},
                "url": {}
            }
        },
        "clientInfo": {
            "name": "lx-tui",
            "version": env!("CARGO_PKG_VERSION")
        }
    })
}

/// 构造 `session/new` 请求参数。
pub fn session_new_params(cwd: &str) -> Value {
    json!({
        "cwd": cwd,
        "mcpServers": []
    })
}

/// 构造 `session/load` 请求参数。
pub fn session_load_params(session_id: &str, cwd: &str) -> Value {
    json!({
        "sessionId": session_id,
        "cwd": cwd,
        "mcpServers": []
    })
}

/// 拆分 `provider/model#effort` 形式为 `(基础模型 ID, 可选思考等级)`。
///
/// 尾部空 `#`（如 `provider/model#`）或 `#default`（大小写不敏感）均归一为 `(基础模型, None)`。
pub fn split_model_and_effort(model: &str) -> (&str, Option<&str>) {
    let trimmed = model.trim();
    match trimmed.split_once('#') {
        Some((base, effort)) => {
            let base = base.trim();
            let effort = effort.trim();
            if base.is_empty() {
                (trimmed, None)
            } else if effort.is_empty() || effort.eq_ignore_ascii_case("default") {
                (base, None)
            } else {
                (base, Some(effort))
            }
        }
        None => (trimmed, None),
    }
}

/// 构造 `session/set_config_option` 切模型参数。
pub fn session_set_model_params(session_id: &str, model: &str) -> Value {
    json!({
        "sessionId": session_id,
        "configId": "model",
        "value": model
    })
}

/// 构造 `session/set_model` 兼容回退切模型参数（部分 ACP 适配器仅实现 `session/set_model`）。
pub fn session_set_model_legacy_params(session_id: &str, model_id: &str) -> Value {
    json!({
        "sessionId": session_id,
        "modelId": model_id
    })
}

/// 构造 `session/set_config_option` 切思考等级参数（OpenCode ACP `configId = "effort"`）。
pub fn session_set_effort_params(session_id: &str, effort: &str) -> Value {
    json!({
        "sessionId": session_id,
        "configId": "effort",
        "value": effort
    })
}

/// 构造 `session/prompt` 请求参数。
pub fn session_prompt_params(session_id: &str, text: &str) -> Value {
    json!({
        "sessionId": session_id,
        "prompt": [{
            "type": "text",
            "text": text
        }]
    })
}

/// 构造 `session/cancel` 通知参数。
pub fn session_cancel_params(session_id: &str) -> Value {
    json!({ "sessionId": session_id })
}

/// 构造 `session/close` 请求参数。
pub fn session_close_params(session_id: &str) -> Value {
    json!({ "sessionId": session_id })
}

/// 解析 `initialize` 成功响应中的 ACP 能力信息。
pub fn parse_initialize_result(result: &Value) -> Result<AcpCapabilities, String> {
    let obj = result
        .as_object()
        .ok_or_else(|| "ACP `initialize` result must be an object".to_string())?;
    let protocol_version = obj
        .get("protocolVersion")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    let agent_caps = obj
        .get("agentCapabilities")
        .or_else(|| obj.get("agent_capabilities"));
    let load_session = agent_caps
        .and_then(|c| c.get("loadSession").or_else(|| c.get("load_session")))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let supports_close = agent_caps
        .and_then(|c| {
            c.get("sessionCapabilities")
                .or_else(|| c.get("session_capabilities"))
        })
        .and_then(|s| s.get("close"))
        .is_some_and(|v| !v.is_null());
    let agent_info = obj.get("agentInfo");
    let agent_name = agent_info
        .and_then(|i| i.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let agent_version = agent_info
        .and_then(|i| i.get("version"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Ok(AcpCapabilities {
        protocol_version,
        load_session,
        supports_close,
        agent_name,
        agent_version,
    })
}

/// 解析 `session/new` 返回的 `sessionId`。
pub fn parse_session_id(result: &Value) -> Result<String, String> {
    trimmed_str(result.get("sessionId"))
        .ok_or_else(|| "ACP `session/new` response missing non-empty `sessionId`".to_string())
}

/// 解析 `session/prompt` 返回的 `stopReason`。
pub fn parse_stop_reason(result: &Value) -> String {
    trimmed_str(result.get("stopReason")).unwrap_or_else(|| "end_turn".to_string())
}

/// 解析 `configOptions` 或 ACP `models` 中的模型选择项。
///
/// 优先解析标准 `configOptions`（`category` 或 `id` 为 `model`，兼容扁平与分组 `options`）；
/// 若未提供，回退解析 ACP `models`（`currentModelId` + `availableModels`）。
pub fn parse_model_config(result: &Value) -> Option<AcpModelConfig> {
    if let Some(items) = result.get("configOptions").and_then(Value::as_array)
        && let Some(entry) = items.iter().find(|option| {
            option.get("category").and_then(Value::as_str) == Some("model")
                || option.get("id").and_then(Value::as_str) == Some("model")
        })
    {
        let mut current = trimmed_str(entry.get("currentValue"))
            .or_else(|| trimmed_str(entry.get("current_value")));
        let effort = items
            .iter()
            .find(|option| {
                option.get("id").and_then(Value::as_str) == Some("effort")
                    || option.get("category").and_then(Value::as_str) == Some("thought_level")
            })
            .and_then(|option| {
                trimmed_str(option.get("currentValue"))
                    .or_else(|| trimmed_str(option.get("current_value")))
            })
            .filter(|val| !val.eq_ignore_ascii_case("default"));
        if let (Some(base), Some(eff)) = (&current, effort)
            && !base.contains('#')
        {
            current = Some(format!("{base}#{eff}"));
        }
        return Some(AcpModelConfig {
            current,
            options: parse_model_options(entry.get("options")),
        });
    }
    let models = result.get("models").and_then(Value::as_object)?;
    let current = trimmed_str(models.get("currentModelId"))
        .or_else(|| trimmed_str(models.get("current_model_id")));
    let mut options = Vec::new();
    if let Some(available) = models
        .get("availableModels")
        .or_else(|| models.get("available_models"))
        .and_then(Value::as_array)
    {
        for item in available {
            let Some(value) = trimmed_str(item.get("modelId"))
                .or_else(|| trimmed_str(item.get("model_id")))
                .or_else(|| trimmed_str(item.get("value")))
            else {
                continue;
            };
            if options
                .iter()
                .any(|existing: &AcpModelOption| existing.value == value)
            {
                continue;
            }
            let name = trimmed_str(item.get("name")).unwrap_or_else(|| value.clone());
            options.push(AcpModelOption {
                value,
                name,
                description: trimmed_str(item.get("description")),
            });
        }
    }
    Some(AcpModelConfig { current, options })
}

/// 解析模型 `options`：扁平数组或分组数组（分组项自身携带 `options`）。
fn parse_model_options(value: Option<&Value>) -> Vec<AcpModelOption> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        match item.get("options").and_then(Value::as_array) {
            Some(nested) => {
                for option in nested {
                    push_model_option(&mut out, option);
                }
            }
            None => push_model_option(&mut out, item),
        }
    }
    out
}

fn push_model_option(out: &mut Vec<AcpModelOption>, item: &Value) {
    let Some(value) = trimmed_str(item.get("value")) else {
        return;
    };
    if out.iter().any(|existing| existing.value == value) {
        return;
    }
    let name = trimmed_str(item.get("name")).unwrap_or_else(|| value.clone());
    out.push(AcpModelOption {
        value,
        name,
        description: trimmed_str(item.get("description")),
    });
}

/// 解析来自外部 Agent stdout 的单行 JSON-RPC 2.0 消息。
pub fn parse_incoming_line(line: &str) -> Result<IncomingMessage, String> {
    let value: Value =
        serde_json::from_str(line).map_err(|err| format!("invalid ACP JSON line: {err}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "ACP JSON message must be an object".to_string())?;

    let method = obj
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    let id = obj.get("id").filter(|v| !v.is_null()).cloned();

    match (method, id) {
        (Some(method), Some(id)) => Ok(IncomingMessage::Request {
            id,
            method,
            params: obj.get("params").cloned().unwrap_or(Value::Null),
        }),
        (Some(method), None) => Ok(IncomingMessage::Notification {
            method,
            params: obj.get("params").cloned().unwrap_or(Value::Null),
        }),
        (None, Some(id)) => {
            let numeric_id = id
                .as_u64()
                .ok_or_else(|| "ACP response has non-integer `id`".to_string())?;
            if let Some(error) = obj.get("error").filter(|v| !v.is_null()) {
                let code = error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                let message = error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown ACP error");
                let detail = error
                    .get("data")
                    .and_then(extract_error_data)
                    .map(|d| format!(": {d}"))
                    .unwrap_or_default();
                Ok(IncomingMessage::Response {
                    id: numeric_id,
                    result: Err(format!("ACP error ({code}): {message}{detail}")),
                })
            } else {
                Ok(IncomingMessage::Response {
                    id: numeric_id,
                    result: Ok(obj.get("result").cloned().unwrap_or(Value::Null)),
                })
            }
        }
        (None, None) => Err("ACP JSON-RPC message missing both `method` and `id`".to_string()),
    }
}

/// 解析 `session/update` 通知体为宿主异步事件；未知更新类型返回 `None` 以兼容后续协议扩展。
pub fn parse_session_update(params: &Value) -> Option<AcpEvent> {
    let session_id = str_or(params.get("sessionId"), "");
    let update = params.get("update")?;
    let kind = update.get("sessionUpdate").and_then(Value::as_str)?;

    match kind {
        "agent_thought_chunk" => {
            let text = extract_content_text(update.get("content").or_else(|| update.get("text")))?;
            (!text.is_empty()).then_some(AcpEvent::ThoughtChunk { session_id, text })
        }
        "agent_message_chunk" => {
            let text = extract_content_text(update.get("content").or_else(|| update.get("text")))?;
            (!text.is_empty()).then_some(AcpEvent::TextChunk { session_id, text })
        }
        "tool_call" => {
            let tool_kind = opt_str(update.get("kind"));
            let title = trimmed_str(update.get("title"))
                .or_else(|| tool_kind.clone())
                .unwrap_or_else(|| "tool".to_string());
            Some(AcpEvent::ToolCallStart {
                session_id,
                tool_call_id: str_or(update.get("toolCallId"), ""),
                title,
                kind: tool_kind,
                status: str_or(update.get("status"), "pending"),
            })
        }
        "tool_call_update" => Some(AcpEvent::ToolCallUpdate {
            session_id,
            tool_call_id: str_or(update.get("toolCallId"), ""),
            title: trimmed_str(update.get("title")),
            kind: opt_str(update.get("kind")),
            status: opt_str(update.get("status")),
            output: extract_tool_call_output(update),
        }),
        "session_info_update" => parse_retry_notice(&session_id, params, update),
        "config_option_update" => {
            let config = parse_model_config(update)?;
            Some(AcpEvent::ModelConfigUpdated { session_id, config })
        }
        _ => None,
    }
}

/// 解析 `session/request_permission` 反向请求（兼容 ACP v1 `toolCall` 与 v2 `title`/`description`/`subject`）。
pub fn parse_permission_request(rpc_id: Value, params: &Value) -> AcpPermissionRequest {
    let session_id = str_or(params.get("sessionId"), "");
    let subject = params.get("subject");
    let subject_type = subject.and_then(|s| s.get("type")).and_then(Value::as_str);
    let tool_call = params.get("toolCall").or_else(|| {
        if subject_type == Some("tool_call") {
            subject.and_then(|s| s.get("toolCall").or(Some(s)))
        } else {
            None
        }
    });

    let tool_call_id =
        opt_str(tool_call.and_then(|t| t.get("toolCallId").or_else(|| t.get("tool_call_id"))));
    let tool_kind = opt_str(tool_call.and_then(|t| t.get("kind")))
        .or_else(|| (subject_type == Some("command")).then(|| "execute".to_string()));
    let tool_title = trimmed_str(params.get("title"))
        .or_else(|| trimmed_str(tool_call.and_then(|t| t.get("title"))))
        .or_else(|| trimmed_str(subject.and_then(|s| s.get("title"))))
        .or_else(|| tool_kind.clone())
        .unwrap_or_else(|| "Permission request".to_string());
    let description = trimmed_str(params.get("description"))
        .or_else(|| trimmed_str(subject.and_then(|s| s.get("description"))))
        .or_else(|| trimmed_str(tool_call.and_then(|t| t.get("description"))))
        .map(|d| clip_preview(&d));
    let raw_input = tool_call
        .and_then(|t| t.get("rawInput").or_else(|| t.get("raw_input")))
        .filter(|v| !v.is_null())
        .cloned()
        .or_else(|| {
            (subject_type == Some("command"))
                .then(|| subject.cloned())
                .flatten()
        });
    let command_preview = if subject_type == Some("command") {
        let cmd = subject.and_then(|s| trimmed_str(s.get("command").or_else(|| s.get("cmd"))));
        let cwd = subject.and_then(|s| trimmed_str(s.get("cwd")));
        match (cmd, cwd) {
            (Some(c), Some(w)) => Some(clip_preview(&format!("{c} (cwd: {w})"))),
            (Some(c), None) => Some(clip_preview(&c)),
            (None, Some(w)) => Some(clip_preview(&format!("cwd: {w}"))),
            (None, None) => build_command_preview(raw_input.as_ref(), tool_call, &tool_title),
        }
    } else {
        build_command_preview(raw_input.as_ref(), tool_call, &tool_title)
    };
    let diff_preview = extract_diff_preview(
        tool_call
            .and_then(|t| t.get("content"))
            .or_else(|| params.get("content")),
    );
    let options = params
        .get("options")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(parse_permission_option).collect())
        .unwrap_or_default();

    AcpPermissionRequest {
        rpc_id,
        session_id,
        tool_call_id,
        tool_title,
        tool_kind,
        description,
        command_preview,
        diff_preview,
        raw_input,
        options,
    }
}

fn parse_permission_option(item: &Value) -> Option<AcpPermissionOption> {
    let option_id = item
        .get("optionId")
        .or_else(|| item.get("option_id"))
        .and_then(Value::as_str)?
        .to_string();
    let name = str_or(item.get("name"), &option_id);
    let kind = str_or(item.get("kind"), "allow_once");
    Some(AcpPermissionOption {
        option_id,
        name,
        kind,
    })
}

fn parse_retry_notice(session_id: &str, params: &Value, update: &Value) -> Option<AcpEvent> {
    let retry = update
        .get("_meta")
        .and_then(|m| m.get("opencode/retry"))
        .or_else(|| params.get("_meta").and_then(|m| m.get("opencode/retry")))?;

    match retry {
        Value::Object(map) => {
            let message =
                trimmed_str(map.get("message")).unwrap_or_else(|| "Retrying request".to_string());
            let attempt = map
                .get("attempt")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok());
            let next_ms = map
                .get("next")
                .or_else(|| map.get("delayMs"))
                .or_else(|| map.get("nextMs"))
                .and_then(Value::as_u64);
            Some(AcpEvent::RetryNotice {
                session_id: session_id.to_string(),
                message,
                attempt,
                next_ms,
            })
        }
        Value::String(msg) if !msg.trim().is_empty() => Some(AcpEvent::RetryNotice {
            session_id: session_id.to_string(),
            message: msg.trim().to_string(),
            attempt: None,
            next_ms: None,
        }),
        Value::Bool(true) => Some(AcpEvent::RetryNotice {
            session_id: session_id.to_string(),
            message: "Retrying request".to_string(),
            attempt: None,
            next_ms: None,
        }),
        _ => None,
    }
}

fn trimmed_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn opt_str(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

fn str_or(value: Option<&Value>, default: &str) -> String {
    value.and_then(Value::as_str).unwrap_or(default).to_string()
}

fn extract_content_text(value: Option<&Value>) -> Option<String> {
    let value = value?;
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Object(obj) => obj.get("text").and_then(Value::as_str).map(str::to_string),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                if let Some(chunk) = extract_content_text(Some(item)) {
                    out.push_str(&chunk);
                }
            }
            (!out.is_empty()).then_some(out)
        }
        _ => None,
    }
}

fn extract_tool_call_output(update: &Value) -> Option<String> {
    if let Some(content) = update.get("content")
        && let Some(text) = extract_tool_content_value(content)
    {
        return Some(text);
    }
    let raw_output = update.get("rawOutput").filter(|v| !v.is_null())?;
    match raw_output {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(map) => map
            .get("output")
            .or_else(|| map.get("text"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| serde_json::to_string(raw_output).ok()),
        other => serde_json::to_string(other).ok(),
    }
}

fn extract_tool_content_value(value: &Value) -> Option<String> {
    match value {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Object(obj) => obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| extract_content_text(obj.get("content"))),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                if let Some(text) = extract_tool_content_value(item) {
                    if !text.is_empty() {
                        parts.push(text);
                    }
                } else if let Some(path) = item.get("path").and_then(Value::as_str) {
                    parts.push(format!("diff: {path}"));
                }
            }
            (!parts.is_empty()).then(|| parts.join("\n"))
        }
        _ => None,
    }
}

fn build_command_preview(
    raw_input: Option<&Value>,
    tool_call: Option<&Value>,
    fallback_title: &str,
) -> Option<String> {
    if let Some(raw) = raw_input {
        let preview = match raw {
            Value::String(s) => s.trim().to_string(),
            Value::Object(map) => {
                let candidate = [
                    "command",
                    "cmd",
                    "path",
                    "filePath",
                    "file_path",
                    "pattern",
                    "url",
                ]
                .iter()
                .find_map(|key| map.get(*key).and_then(Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
                candidate.unwrap_or_else(|| serde_json::to_string(raw).unwrap_or_default())
            }
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        let trimmed = preview.trim();
        if !trimmed.is_empty() {
            return Some(clip_preview(trimmed));
        }
    }
    if let Some(loc_path) = tool_call
        .and_then(|t| t.get("locations"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|loc| loc.get("path"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(clip_preview(loc_path));
    }
    let title = fallback_title.trim();
    (!title.is_empty()).then(|| clip_preview(title))
}

fn clip_preview(text: &str) -> String {
    let single_line = text.lines().next().unwrap_or(text).trim();
    if single_line.chars().count() <= MAX_PREVIEW_CHARS {
        return single_line.to_string();
    }
    let end = single_line
        .char_indices()
        .nth(MAX_PREVIEW_CHARS)
        .map_or(single_line.len(), |(idx, _)| idx);
    format!("{}...", &single_line[..end])
}

fn clip_multiline(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let end = text
        .char_indices()
        .nth(max_chars)
        .map_or(text.len(), |(idx, _)| idx);
    format!("{}...", &text[..end])
}

fn extract_diff_preview(content: Option<&Value>) -> Option<String> {
    let content = content?;
    let items: Vec<&Value> = match content {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(_) => vec![content],
        _ => return None,
    };

    let mut previews = Vec::new();
    for item in items {
        if item.get("type").and_then(Value::as_str) != Some("diff") {
            continue;
        }
        let path = trimmed_str(item.get("path"));
        let diff_text = trimmed_str(item.get("diff"));
        let old_text = item
            .get("oldText")
            .or_else(|| item.get("old_text"))
            .and_then(Value::as_str);
        let new_text = item
            .get("newText")
            .or_else(|| item.get("new_text"))
            .and_then(Value::as_str);

        let mut lines = Vec::new();
        if let Some(p) = path {
            lines.push(p);
        }
        if let Some(d) = diff_text {
            for line in d.lines().take(4) {
                let trimmed = line.trim_end();
                if !trimmed.is_empty() {
                    lines.push(trimmed.to_string());
                }
            }
        } else {
            if let Some(old) = old_text {
                for line in old.lines().filter(|l| !l.trim().is_empty()).take(2) {
                    lines.push(format!("- {}", line.trim_end()));
                }
            }
            if let Some(new) = new_text {
                for line in new.lines().filter(|l| !l.trim().is_empty()).take(2) {
                    lines.push(format!("+ {}", line.trim_end()));
                }
            }
        }

        if !lines.is_empty() {
            previews.push(lines.join("\n"));
        }
        if previews.len() >= 2 {
            break;
        }
    }

    (!previews.is_empty())
        .then(|| clip_multiline(&previews.join("\n---\n"), MAX_DIFF_PREVIEW_CHARS))
}

fn extract_error_data(data: &Value) -> Option<String> {
    match data {
        Value::String(s) if !s.trim().is_empty() => Some(clip_preview(s)),
        Value::Object(map) => map
            .get("details")
            .or_else(|| map.get("message"))
            .and_then(Value::as_str)
            .map(clip_preview),
        _ => None,
    }
}
