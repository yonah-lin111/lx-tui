//! Google Gemini 适配。
//!
//! `models/{model}:streamGenerateContent?alt=sse`，`contents` 数组 + `generationConfig`；
//! Key 只按该协议放置在查询参数（`?key=`）；`thought=true` 的 part 独立为
//! reasoning；usage 来自 `usageMetadata`。
//!
//! 工具化字段（来源：Gemini API function calling / streamGenerateContent 文档）：
//! - 请求 `tools: [{"functionDeclarations":[{name,description,parameters}]}]`，
//!   系统指令走 `systemInstruction.parts[0].text`；
//! - 解码：candidate `parts[].functionCall{name,args}` → `ToolInputStarted` +
//!   `ToolInputEnded`（args 已是**完整对象**，序列化为 JSON 字符串）；
//! - 续传：model `functionCall` part 与 user `functionResponse` part 相邻；
//! - `finishReason=="STOP"` 时若本轮有 functionCall → `ResponseFinished{ToolCalls}`，
//!   否则 `Final`；随后 `Finished{Complete}`。
//!
//! 两个 Gemini 特有约束：
//! 1. 流帧可能给**累计候选快照**：同一 `(candidate index, part index, name, args)`
//!    重复出现只执行一次（[`ToolCallBuffer`] 按 ordinal 去重）。
//! 2. 协议没有原生 call ID：内部合成
//!    `gemini-{response seq}-{candidate}-{part}-{name}`，只用在本进程的去重与 DB
//!    主键上，**绝不**写进发送给供应商的字段（`functionResponse` 只带 `name`，
//!    不带伪造 ID）。`response seq` 来自 [`super::next_response_seq`]：解码器实例
//!    按**一次模型响应**创建，同一用户轮次的第 2 次及之后的采样必须换一个序号，
//!    否则同名调用会与上一步的 call ID 相同，撞上 `UNIQUE(session_id, call_id)`。

use serde_json::{Value, json};

use super::super::transport::tools::{
    HistoryBlock, Role, ToolCallBuffer, arguments_string, google_tools, history_blocks,
    normalize_or_defer_arguments, protocol_error,
};
use super::{StreamDecoder, TransportRequest, json_i64, json_str};
use crate::chat::events::{ChatDelta, ChatRequest, ModelStepStop, PartDelta, PartKind, StopReason};

/// Gemini API 基础 URL。
const GOOGLE_BASE: &str = "https://generativelanguage.googleapis.com/v1beta";

/// Google 官方文档规定的历史 `functionCall` 重放哨兵签名（原始 `thoughtSignature` 未落库时使用）。
const SKIP_THOUGHT_SIGNATURE_VALIDATOR: &str = "skip_thought_signature_validator";

/// Gemini 2.5 Flash-Lite 等模型要求的最小正思考预算（对齐 opencode-v2）。
const MIN_THINKING_BUDGET: i64 = 512;

/// 构造 Google 命名空间元数据 JSON 值：`{"google":{"thoughtSignature":"..."}}`。
pub(crate) fn encode_google_signature_value(signature: &str) -> Option<Value> {
    let trimmed = signature.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(json!({
        "google": { "thoughtSignature": trimmed }
    }))
}

/// 构造落库用的 Google 命名空间元数据字符串：`{"google":{"thoughtSignature":"..."}}`。
#[cfg(test)]
pub(crate) fn encode_google_signature(signature: &str) -> Option<String> {
    encode_google_signature_value(signature).map(|value| value.to_string())
}

/// 从 `provider_metadata_json` 提取 `google.thoughtSignature`；非法 JSON、空白串或其他供应商元数据返回 `None`。
pub(crate) fn extract_google_signature(metadata_json: Option<&str>) -> Option<String> {
    let raw = metadata_json?;
    let value: Value = serde_json::from_str(raw).ok()?;
    value
        .get("google")
        .and_then(|google| google.get("thoughtSignature"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|sig| !sig.is_empty())
        .map(ToOwned::to_owned)
}

/// 按 `max_tokens / 2` 限幅思考预算（对齐 opencode-v2 `shared.ts:196-197` 并增加小窗口上界保护）。
/// - `budget <= 0`（关闭或动态 `-1`）或未设置 `max_tokens` 时原样透传；
/// - `max_tokens <= MIN_THINKING_BUDGET` 时返回 `0`（无法同时满足最小思考预算与留出可见输出预算）；
/// - 其余情况夹在 `[MIN_THINKING_BUDGET, max_tokens - 1]` 且绝不反超请求 `budget`。
pub(crate) fn fit_thinking_budget(budget: i64, max_tokens: Option<u64>) -> i64 {
    if budget <= 0 {
        return budget;
    }
    let Some(max_tokens) = max_tokens else {
        return budget;
    };
    if max_tokens <= MIN_THINKING_BUDGET as u64 {
        return 0;
    }
    let half = (max_tokens / 2) as i64;
    let upper = (max_tokens - 1) as i64;
    if budget <= half {
        budget
    } else {
        half.max(MIN_THINKING_BUDGET).min(upper).min(budget)
    }
}

/// 构造 streamGenerateContent 请求。
pub fn build(
    base_url: &str,
    api_key: Option<&str>,
    request: &ChatRequest,
) -> Result<TransportRequest, String> {
    let key = api_key.ok_or("missing api key")?;
    let base = if base_url.is_empty() {
        GOOGLE_BASE
    } else {
        base_url
    };
    let model = request.model.model.trim_start_matches("models/");
    let url = format!(
        "{}/models/{}:streamGenerateContent?alt=sse&key={}",
        base.trim_end_matches('/'),
        model,
        key
    );
    let contents = contents_of(request)?;
    // 系统指令：只有首段进 `systemInstruction`；其余段改为前置 user content
    // （形状见 [`super::SystemPromptParts`]：代理会把多 part 拼回一条再按 2000 判长度）。
    let parts = super::SystemPromptParts::split(&request.resolve_system_prompt());
    let mut contents = contents;
    if let Some(tail) = parts.tail_message() {
        contents.insert(0, json!({"role": "user", "parts": [{"text": tail}]}));
    }
    let mut body = json!({
        "contents": contents,
        "systemInstruction": {"parts": [{"text": parts.head}]},
    });
    // 摘要请求不声明工具（无工具就无从发起调用）。
    let tool_decls = request.declared_tools();
    if !tool_decls.is_empty() {
        body["tools"] = google_tools(&tool_decls);
    }
    let mut generation_config = serde_json::Map::new();
    if let Some(params) = &request.variant_params {
        let mut thinking_config = serde_json::Map::new();
        let max_tokens = params
            .get("maxOutputTokens")
            .or_else(|| params.get("maxTokens"))
            .and_then(Value::as_u64);
        if let Some(budget) = params.get("thinkingBudget").and_then(Value::as_i64) {
            thinking_config.insert(
                "thinkingBudget".into(),
                json!(fit_thinking_budget(budget, max_tokens)),
            );
        }
        if let Some(include) = params.get("includeThoughts").and_then(Value::as_bool) {
            thinking_config.insert("includeThoughts".into(), json!(include));
        }
        if let Some(level) = params
            .get("thinkingLevel")
            .or_else(|| params.get("reasoningEffort"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|level| !level.is_empty())
        {
            if legacy_tool_media_model(model) {
                if !thinking_config.contains_key("thinkingBudget") {
                    let budget = match level {
                        "minimal" => 512,
                        "low" => 2048,
                        "medium" => 8192,
                        "high" => 16000,
                        "xhigh" | "max" => 24576,
                        _ => 16000,
                    };
                    thinking_config.insert(
                        "thinkingBudget".into(),
                        json!(fit_thinking_budget(budget, max_tokens)),
                    );
                }
            } else {
                // 透传 xhigh / max 等上游新增等级，对齐 opencode-v2 gemini 协议。
                thinking_config.insert("thinkingLevel".into(), json!(level));
            }
        }
        // 对齐 opencode-dev（packages/ai/src/protocols/gemini.ts）：
        // 只要启用了思考（thinkingLevel 或非零 thinkingBudget）且未显式指定 includeThoughts，
        // 默认设为 true，否则 Gemini 只在后台思考而不返回 `thought: true` 思考块。
        let has_active_thinking = thinking_config.contains_key("thinkingLevel")
            || thinking_config
                .get("thinkingBudget")
                .and_then(Value::as_i64)
                .is_some_and(|budget| budget != 0);
        if has_active_thinking && !thinking_config.contains_key("includeThoughts") {
            thinking_config.insert("includeThoughts".into(), json!(true));
        }
        if !thinking_config.is_empty() {
            generation_config.insert("thinkingConfig".into(), Value::Object(thinking_config));
        }
    }
    if !generation_config.is_empty() {
        body["generationConfig"] = Value::Object(generation_config);
    }
    Ok(TransportRequest {
        url,
        headers: Vec::new(),
        body: serde_json::to_string(&body).map_err(|error| format!("encode body: {error}"))?,
        tools_requested: !tool_decls.is_empty(),
    })
}

/// 编码 `contents`：`items` 非空时按 call/result 成对编码，否则沿用纯文本 `turns`。
fn contents_of(request: &ChatRequest) -> Result<Vec<Value>, String> {
    if request.items.is_empty() {
        // contents：role user/model + parts[{text}]；assistant 历史 role 为 model。
        return Ok(request
            .turns
            .iter()
            .map(|turn| {
                let role = if turn.role == "assistant" {
                    "model"
                } else {
                    "user"
                };
                json!({"role": role, "parts": [{"text": turn.text}]})
            })
            .collect());
    }
    let mut contents: Vec<Value> = Vec::new();
    // 对齐 opencode-v2 `gemini.ts:334`：同一 model turn 中并发调用首个带真实签名时，
    // 后续无签名兄弟调用合法，不再重复补哨兵；遇到 user 消息/工具结果时重置。
    let mut has_signed_tool_call = false;
    for block in history_blocks(&request.items)? {
        match block {
            HistoryBlock::Reasoning {
                text,
                provider_metadata_json,
            } => {
                let sig = extract_google_signature(provider_metadata_json.as_deref());
                // 无 Google 签名的空块或携带其他供应商元数据的思考块不发给 Gemini。
                if sig.is_none() && (text.is_empty() || provider_metadata_json.is_some()) {
                    continue;
                }
                let mut part = json!({"text": text, "thought": true});
                if let Some(sig) = sig {
                    part["thoughtSignature"] = json!(sig);
                }
                push_parts(&mut contents, "model", part);
            }
            HistoryBlock::Text {
                role,
                text,
                provider_metadata_json,
            } => {
                if role == Role::User {
                    has_signed_tool_call = false;
                }
                let mut part = json!({"text": text});
                if role == Role::Assistant
                    && let Some(sig) = extract_google_signature(provider_metadata_json.as_deref())
                {
                    part["thoughtSignature"] = json!(sig);
                }
                push_parts(&mut contents, google_role(role), part);
            }
            HistoryBlock::UserContent { text, images } => {
                has_signed_tool_call = false;
                use base64::Engine;
                if !text.is_empty() {
                    push_parts(&mut contents, "user", json!({"text": text}));
                }
                for img in images {
                    let b64 =
                        base64::engine::general_purpose::STANDARD.encode(img.bytes.as_slice());
                    push_parts(
                        &mut contents,
                        "user",
                        json!({
                            "inlineData": {
                                "mimeType": img.mime,
                                "data": b64,
                            }
                        }),
                    );
                }
            }
            HistoryBlock::ToolCall {
                call_id: _,
                name,
                input,
                provider_metadata_json,
            } => {
                // model functionCall part：args 是 JSON 对象。
                // 内部合成的 call ID 不写进供应商字段（Gemini 无原生 ID）。
                // 对齐 opencode-v2 `gemini.ts:362-368`：优先使用真实 thoughtSignature；
                // 同 turn 尚无带签名工具调用时兜底官方哨兵 `skip_thought_signature_validator`。
                let real_sig = extract_google_signature(provider_metadata_json.as_deref());
                let effective_sig = match real_sig {
                    Some(sig) => {
                        has_signed_tool_call = true;
                        Some(sig)
                    }
                    None if !has_signed_tool_call => {
                        Some(SKIP_THOUGHT_SIGNATURE_VALIDATOR.to_string())
                    }
                    None => None,
                };
                let mut part = json!({
                    "functionCall": {"name": name, "args": input},
                });
                if let Some(sig) = effective_sig {
                    part["thoughtSignature"] = json!(sig);
                }
                push_parts(&mut contents, "model", part);
            }
            HistoryBlock::ToolResult {
                call_id: _,
                name,
                content,
                is_error,
                images,
            } => {
                has_signed_tool_call = false;
                // user functionResponse part：`response` 包装携带结构化结果。
                // 失败结果用 `error` 键显式标注（不与成功结果混淆）。
                let response = if is_error {
                    json!({"error": content})
                } else {
                    json!({"result": content})
                };
                if images.is_empty() {
                    push_parts(
                        &mut contents,
                        "user",
                        json!({"functionResponse": {"name": name, "response": response}}),
                    );
                } else if legacy_tool_media_model(&request.model.model) {
                    // Gemini 1/2 不认 functionResponse.parts：先回结果，再补一条 user 媒体消息。
                    push_parts(
                        &mut contents,
                        "user",
                        json!({"functionResponse": {"name": name, "response": response}}),
                    );
                    push_parts(
                        &mut contents,
                        "user",
                        json!({"text": "Attached media from tool result:"}),
                    );
                    for image in images {
                        use base64::Engine as _;
                        push_parts(
                            &mut contents,
                            "user",
                            json!({
                                "inlineData": {
                                    "mimeType": image.mime,
                                    "data": base64::engine::general_purpose::STANDARD.encode(image.bytes.as_slice()),
                                }
                            }),
                        );
                    }
                } else {
                    use base64::Engine as _;
                    let parts: Vec<Value> = images
                        .iter()
                        .map(|image| {
                            json!({
                                "inlineData": {
                                    "mimeType": image.mime,
                                    "data": base64::engine::general_purpose::STANDARD.encode(image.bytes.as_slice()),
                                }
                            })
                        })
                        .collect();
                    push_parts(
                        &mut contents,
                        "user",
                        json!({
                            "functionResponse": {
                                "name": name,
                                "response": response,
                                "parts": parts,
                            }
                        }),
                    );
                }
            }
        }
    }
    Ok(contents)
}

/// Gemini 1/2 不支持 `functionResponse.parts`，工具图片改走后补 user 消息。
fn legacy_tool_media_model(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.starts_with("gemini-1") || model.starts_with("gemini-2")
}

/// 历史角色映射：Gemini 用 `model` 表示 assistant。
fn google_role(role: Role) -> &'static str {
    match role {
        Role::Assistant => "model",
        Role::User => "user",
    }
}

/// 追加 parts：相邻同 role 的 content 合并为一帧的 parts 数组。
///
/// `functionResponse` 与普通 `text` / `inlineData` 不能混在同一条 user
/// `Content` 里（Gemini 要求工具结果单独成帧）；仅两侧都是纯
/// `functionResponse` 或两侧都不含 `functionResponse` 时才合并。
fn push_parts(contents: &mut Vec<Value>, role: &str, part: Value) {
    let same_role = contents
        .last()
        .and_then(|content| content.get("role"))
        .and_then(Value::as_str)
        == Some(role);
    if same_role
        && let Some(parts) = contents
            .last_mut()
            .and_then(|content| content.get_mut("parts"))
            .and_then(Value::as_array_mut)
        && (role != "user" || user_parts_mergeable(parts, &part))
    {
        parts.push(part);
        return;
    }
    contents.push(json!({"role": role, "parts": [part]}));
}

/// user `Content` 的 parts 是否可与新 part 合并（禁止 functionResponse 与文本混排）。
fn user_parts_mergeable(existing: &[Value], next: &Value) -> bool {
    let existing_has_response = existing.iter().any(is_function_response);
    let existing_all_responses = !existing.is_empty() && existing.iter().all(is_function_response);
    let next_is_response = is_function_response(next);
    (!existing_has_response && !next_is_response) || (existing_all_responses && next_is_response)
}

fn is_function_response(part: &Value) -> bool {
    part.get("functionResponse").is_some_and(Value::is_object)
}

/// Gemini SSE 解码器：每帧是一个完整 JSON（非事件流），含 candidates parts。
#[derive(Debug, Default)]
pub struct Decoder {
    finished: bool,
    /// 本次模型响应的进程内唯一序号（并进合成 call ID，保证跨响应唯一）。
    response_seq: u64,
    /// 跨帧工具缓冲（按内部 ordinal 去重；每响应独立实例）。
    calls: ToolCallBuffer,
    /// `(candidate index, part index) -> 内部 ordinal`，保证同一 part 只有一条调用。
    part_slots: Vec<(usize, usize, usize)>,
    /// 已去重登记的 `(candidate, part, name, args)` 快照键。
    seen: Vec<(usize, usize, String, String)>,
    /// 本响应是否已发出 `ResponseFinished`（防重复）。
    response_finished: bool,
    /// 若本帧触发上游协议错误，记录提取的尝试级错误分类。
    stream_failure: Option<super::StreamFailure>,
}

impl Decoder {
    /// 按响应序号构造解码器（ID 只在本次响应内稳定，跨响应不同）。
    pub fn new(response_seq: u64) -> Self {
        Self {
            response_seq,
            ..Self::default()
        }
    }

    /// 取或创建 `(candidate, part)` 对应的内部 ordinal。
    fn slot_of(&mut self, candidate: usize, part: usize) -> usize {
        if let Some((_, _, ordinal)) = self
            .part_slots
            .iter()
            .find(|(c, p, _)| *c == candidate && *p == part)
        {
            return *ordinal;
        }
        let ordinal = self.part_slots.len();
        self.part_slots.push((candidate, part, ordinal));
        ordinal
    }

    /// 处理一个 `functionCall` part：去重后一次性发出 Started + Ended（携带可选 `thoughtSignature` 元数据）。
    fn absorb_function_call(
        &mut self,
        candidate: usize,
        part: usize,
        call: &Value,
        provider_metadata_json: Option<String>,
        out: &mut Vec<ChatDelta>,
    ) -> Result<(), String> {
        let name = call
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .ok_or_else(|| protocol_error("functionCall without name"))?;
        // Gemini 的 `functionCall.args` 缺省按空对象处理；若是非对象（含双重编码字符串），
        // 统一序列化后交由 `normalize_or_defer_arguments` 解包或延迟到工具结算层自纠。
        let args = call.get("args").cloned().unwrap_or_else(|| json!({}));
        let arguments_json = arguments_string(&args)?;
        let key = (candidate, part, name.to_string(), arguments_json.clone());
        // 累计快照重复给同一 functionCall：只执行一次。
        if self.seen.contains(&key) {
            return Ok(());
        }
        self.seen.push(key);
        // 合成稳定内部 call ID：(response seq, candidate, part, name)，不含时间戳。
        // 响应序号保证同一轮第 2 次采样不会与第 1 次同名调用撞 ID。
        let ordinal = self.slot_of(candidate, part);
        let synthesized_id = format!("gemini-{}-{candidate}-{part}-{name}", self.response_seq);
        let Some((call_id, arguments_json)) =
            self.calls
                .start_complete(ordinal, &synthesized_id, name, &arguments_json)?
        else {
            return Ok(());
        };
        let arguments_json = normalize_or_defer_arguments(&call_id, arguments_json);
        out.push(ChatDelta::ToolInputStarted {
            call_id: call_id.clone(),
            name: name.to_string(),
            ordinal,
        });
        out.push(ChatDelta::ToolInputEnded {
            call_id,
            arguments_json,
            provider_metadata_json,
        });
        Ok(())
    }

    /// `finishReason` 到达：有 functionCall 则工具阶段，否则正常完成。
    fn finish_response(&mut self) -> Vec<ChatDelta> {
        let mut out = Vec::new();
        if self.response_finished {
            return out;
        }
        let stop = if self.calls.has_calls() {
            ModelStepStop::ToolCalls
        } else {
            ModelStepStop::Final
        };
        out.push(ChatDelta::ResponseFinished { stop });
        self.response_finished = true;
        self.finished = true;
        out.push(ChatDelta::Finished {
            reason: StopReason::Complete,
        });
        out
    }
}

impl StreamDecoder for Decoder {
    fn decode_frame(&mut self, frame: &str) -> Result<Vec<ChatDelta>, String> {
        let value: Value =
            serde_json::from_str(frame).map_err(|error| format!("invalid json: {error}"))?;
        let mut out = Vec::new();
        // 错误响应。
        if let Some(error) = value.get("error")
            && let Some(message) = json_str(error, "message")
        {
            let status = super::stream_failure::json_http_status(error, "code")
                .or_else(|| super::stream_failure::json_http_status(error, "status_code"));
            let error_type = json_str(error, "status");
            let error_code = json_str(error, "code");
            self.stream_failure = Some(super::stream_failure::classify_stream_error(
                status, error_type, error_code, message,
            ));
            return Err(format!("api error: {}", truncate(message)));
        }
        // usageMetadata（每帧可重复，取最后一次为准的事件层合并）。
        // 对齐 opencode-dev（protocols/gemini.ts）：
        // - output = candidatesTokenCount（可见输出）+ thoughtsTokenCount（思考输出）
        // - cache_read 优先读取顶层 cachedContentTokenCount，兼容 promptTokensDetails.cachedTokens。
        if let Some(usage) = value.get("usageMetadata") {
            let input = json_i64(usage, "promptTokenCount");
            let visible = json_i64(usage, "candidatesTokenCount");
            let thoughts = json_i64(usage, "thoughtsTokenCount");
            let output = match (visible, thoughts) {
                (Some(v), Some(t)) => Some(v.saturating_add(t)),
                (Some(v), None) => Some(v),
                (None, Some(t)) => Some(t),
                (None, None) => None,
            };
            let cache_read = json_i64(usage, "cachedContentTokenCount").or_else(|| {
                usage
                    .get("promptTokensDetails")
                    .and_then(|details| json_i64(details, "cachedTokens"))
            });
            let reported_cost_nano_usd = super::extract_reported_cost_nano_usd(&value, Some(usage));
            if input.is_some()
                || output.is_some()
                || cache_read.is_some()
                || reported_cost_nano_usd.is_some()
            {
                out.push(ChatDelta::Usage(crate::db::chat::Usage {
                    input,
                    output,
                    cache_read,
                    cache_write: None,
                    reasoning: thoughts.filter(|value| *value > 0),
                    reported_cost_nano_usd,
                }));
            }
        }
        // candidates：parts 数组逐项保持顺序（同帧可多 part）。
        if let Some(candidates) = value.get("candidates").and_then(Value::as_array) {
            for (candidate_index, candidate) in candidates.iter().enumerate() {
                let parts = candidate
                    .get("content")
                    .and_then(|content| content.get("parts"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                for (part_index, part) in parts.iter().enumerate() {
                    let sig_value = part
                        .get("thoughtSignature")
                        .and_then(Value::as_str)
                        .and_then(encode_google_signature_value);
                    // 只有**非 null 对象**才是 functionCall 调用体；部分端点/网关会在
                    // 纯文本 part 里带 `"functionCall": null` 占位，不能据此报协议错误。
                    if let Some(call) = part.get("functionCall").filter(|call| call.is_object()) {
                        let sig_json = sig_value.map(|value| value.to_string());
                        self.absorb_function_call(
                            candidate_index,
                            part_index,
                            call,
                            sig_json,
                            &mut out,
                        )?;
                        continue;
                    }
                    let thought = part
                        .get("thought")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let text = part.get("text").and_then(Value::as_str).unwrap_or("");
                    if text.is_empty() && sig_value.is_none() {
                        continue;
                    }
                    // 对齐 opencode-v2：原生 Gemini 仅以 `part.thought` 布尔值区分思考与正文，
                    // 不经过 TagSplitter，避免正文中的 `<think>` / `<thinking>` 误切进思考块。
                    let kind = if thought {
                        PartKind::Reasoning
                    } else {
                        PartKind::Text
                    };
                    out.push(ChatDelta::Part(PartDelta {
                        kind,
                        text: text.to_string(),
                        metadata: sig_value,
                    }));
                }
                // finishReason：正常完成 / 安全拦截 / 未知（等待客户端兜底）。
                if let Some(reason) = json_str(candidate, "finishReason") {
                    match reason {
                        "STOP" | "MAX_TOKENS" | "OTHER" | "FINISH_REASON_UNSPECIFIED" => {
                            out.extend(self.finish_response());
                        }
                        "SAFETY"
                        | "RECITATION"
                        | "PROHIBITED_CONTENT"
                        | "BLOCKLIST"
                        | "SPII"
                        | "IMAGE_SAFETY"
                        | "MALFORMED_FUNCTION_CALL" => {
                            return Err(protocol_error(format!("generation stopped: {reason}")));
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<ChatDelta> {
        Vec::new()
    }

    fn has_completion(&self) -> bool {
        self.finished
    }

    fn has_open_tool_input(&self) -> bool {
        self.calls.has_open()
    }

    fn stream_failure(&self) -> Option<super::StreamFailure> {
        self.stream_failure
    }
}

/// 截断稳定错误码。
fn truncate(message: &str) -> String {
    let single: String = message
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    single.chars().take(120).collect()
}

#[cfg(test)]
mod tests;
