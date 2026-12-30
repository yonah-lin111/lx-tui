//! OpenAI Responses API 适配（模型级 `openai-responses` transport）。
//!
//! `POST /responses`，`input` 数组承载消息；reasoning 经
//! `response.reasoning_summary_text.delta` 与 raw reasoning text 事件分流，
//! summary/raw 用元数据区分；完成判定 `response.completed` / `response.failed`。
//!
//! 工具化字段（来源：OpenAI Responses 流式事件文档）：
//! - 请求 `tools: [{"type":"function","name","description","parameters"}]`（**扁平**，
//!   与 Chat Completions 的 `function` 包装不同），系统指令走顶层 `instructions`；
//! - `response.output_item.added` 且 `item.type=="function_call"` →
//!   `ToolInputStarted{call_id: item.call_id, name: item.name, ordinal: output_index}`；
//! - `response.function_call_arguments.delta` → `ToolInputDelta`；
//! - `response.function_call_arguments.done` → `ToolInputEnded`；
//! - `response.completed` → 先闭合所有未闭合调用，再发 `ResponseFinished{stop}`
//!   （有调用则 `ToolCalls`，否则 `Final`）与 `Finished{Complete}`；
//! - 续传：`{"type":"function_call","call_id","name","arguments"}` +
//!   `{"type":"function_call_output","call_id","output"}`；
//! - hosted tool 项（`item.type` 不是 `function_call` 的调用类输出项）不得当成本地执行，
//!   按协议错误结束。

use serde_json::{Value, json};

use super::super::transport::tools::{
    HistoryBlock, ToolCallBuffer, arguments_string, history_blocks, normalize_or_defer_arguments,
    openai_responses_tools, protocol_error,
};
use super::{StreamDecoder, TransportRequest, join_url, json_i64, json_str};
use crate::chat::events::{ChatDelta, ChatRequest, ModelStepStop, PartDelta, PartKind, StopReason};

/// 官方 Responses API 基础 URL。
const OFFICIAL_BASE: &str = "https://api.openai.com/v1";

/// Responses 输出项里属于**供应商托管**（非本地四工具）的类型：不得当本地调用执行。
const HOSTED_TOOL_ITEM_TYPES: [&str; 9] = [
    "web_search_call",
    "file_search_call",
    "code_interpreter_call",
    "image_generation_call",
    "mcp_call",
    "mcp_list_tools",
    "mcp_approval_request",
    "computer_call",
    "local_shell_call",
];

/// 构造 Responses 请求：`input` 数组（不沿用 Chat 的 messages 形状）。
pub fn build(
    base_url: &str,
    api_key: Option<&str>,
    request: &ChatRequest,
) -> Result<TransportRequest, String> {
    let key = api_key.ok_or("missing api key")?;
    let url = if base_url.is_empty() {
        join_url(OFFICIAL_BASE, "responses")
    } else {
        join_url(base_url, "responses")
    };
    let input = input_of(request)?;
    // 系统指令：`instructions` 只放首段，其余段改为前置 user 项。
    //
    // 形状见 [`super::SystemPromptParts`]：多个 system input 项会被代理拼回一条再按
    // 2000 判长度，超限整条替换（实测）；合并成一条前置 user 项后三种 transport 一致。
    let parts = super::SystemPromptParts::split(&request.resolve_system_prompt());
    let mut input = input;
    if let Some(tail) = parts.tail_message() {
        input.insert(0, json!({"role": "user", "content": tail}));
    }
    let mut body = json!({
        "model": request.model.model,
        "instructions": parts.head,
        "input": input,
        "stream": true,
    });
    // ChatGPT Codex 后端禁止服务端持久化响应，必须显式关闭 store。
    let chatgpt_backend = base_url.contains("chatgpt.com/backend-api");
    if chatgpt_backend {
        body["store"] = json!(false);
    }
    // 官方 Responses 支持会话亲和缓存键；ChatGPT 后端默认不发，显式开启时除外。
    if (request.cache.force_openai_cache_key
        || (request.cache.send_openai_cache_key && !chatgpt_backend))
        && let Some(cache_key) = request.cache.cache_key.as_deref()
        && body.get("prompt_cache_key").is_none()
    {
        body["prompt_cache_key"] = json!(cache_key);
    }
    // 摘要请求不声明工具（无工具就无从发起调用）。
    let tool_decls = request.declared_tools();
    if !tool_decls.is_empty() {
        body["tools"] = openai_responses_tools(&tool_decls);
    }
    if let Some(params) = &request.variant_params {
        let mut reasoning = serde_json::Map::new();
        if let Some(effort) = params
            .get("reasoningEffort")
            .or_else(|| params.get("effort"))
            .and_then(Value::as_str)
        {
            reasoning.insert("effort".into(), json!(effort));
        }
        if let Some(summary) = params.get("reasoningSummary").and_then(Value::as_str) {
            reasoning.insert("summary".into(), json!(summary));
        } else if reasoning
            .get("effort")
            .and_then(Value::as_str)
            .is_some_and(|effort| effort != "none")
        {
            // 对齐 opencode-dev（variant.ts `responsesEffort`）：
            // Responses API 必须显式请求 `summary: "auto"` 才会在流中下发思考摘要块。
            reasoning.insert("summary".into(), json!("auto"));
        }
        if !reasoning.is_empty() {
            body["reasoning"] = Value::Object(reasoning);
        }
        if let Some(include) = params.get("include").and_then(Value::as_array) {
            body["include"] = json!(include);
        } else if body.get("reasoning").is_some() {
            body["include"] = json!(["reasoning.encrypted_content"]);
        }
        if let Some(extra) = params.get("requestExtra").and_then(Value::as_object) {
            for (key, value) in extra {
                body[key.as_str()] = value.clone();
            }
        }
    }
    Ok(TransportRequest {
        url,
        headers: vec![("Authorization".into(), format!("Bearer {key}"))],
        body: serde_json::to_string(&body).map_err(|error| format!("encode body: {error}"))?,
        tools_requested: !tool_decls.is_empty(),
    })
}

/// 编码 `input`：`items` 非空走结构化历史（function_call / function_call_output），
/// 为空时沿用纯文本 turns（与旧行为逐字等价）。
fn input_of(request: &ChatRequest) -> Result<Vec<Value>, String> {
    if request.items.is_empty() {
        return Ok(request
            .turns
            .iter()
            .map(|turn| json!({"role": turn.role, "content": turn.text}))
            .collect());
    }
    let mut input: Vec<Value> = Vec::with_capacity(request.items.len());
    for block in history_blocks(&request.items)? {
        match block {
            HistoryBlock::Reasoning { .. } => continue,
            HistoryBlock::Text { role, text, .. } => {
                input.push(json!({"role": role.as_str(), "content": text}));
            }
            HistoryBlock::UserContent { text, images } => {
                use base64::Engine;
                let mut content_parts: Vec<Value> = Vec::new();
                if !text.is_empty() {
                    content_parts.push(json!({
                        "type": "input_text",
                        "text": text,
                    }));
                }
                for img in images {
                    let b64 =
                        base64::engine::general_purpose::STANDARD.encode(img.bytes.as_slice());
                    content_parts.push(json!({
                        "type": "input_image",
                        "image_url": format!("data:{};base64,{}", img.mime, b64),
                    }));
                }
                if let Some(existing) = input
                    .last_mut()
                    .filter(|msg| msg.get("role").and_then(Value::as_str) == Some("user"))
                    .and_then(|msg| msg.get_mut("content"))
                    .and_then(Value::as_array_mut)
                {
                    existing.extend(content_parts);
                } else {
                    input.push(json!({
                        "role": "user",
                        "content": content_parts,
                    }));
                }
            }
            HistoryBlock::ToolCall {
                call_id,
                name,
                input: arguments,
                ..
            } => {
                // 函数调用输出项：arguments 仍是 JSON 字符串（与 Chat 一致）。
                input.push(json!({
                    "type": "function_call",
                    "call_id": call_id,
                    "name": name,
                    "arguments": arguments_string(&arguments)?,
                }));
            }
            HistoryBlock::ToolResult {
                call_id,
                content,
                images,
                ..
            } => {
                // 函数调用结果输入项：只用 call_id 关联，不重复 name；
                // 有图片时 output 改为 input_text + input_image 数组。
                let output = if images.is_empty() {
                    json!(content)
                } else {
                    use base64::Engine as _;
                    let mut parts = vec![json!({"type": "input_text", "text": content})];
                    parts.extend(images.iter().map(|image| {
                        json!({
                            "type": "input_image",
                            "image_url": format!(
                                "data:{};base64,{}",
                                image.mime,
                                base64::engine::general_purpose::STANDARD.encode(image.bytes.as_slice())
                            ),
                        })
                    }));
                    Value::Array(parts)
                };
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": output,
                }));
            }
        }
    }
    Ok(input)
}

/// 单个 Responses `function_call` 槽位的完整身份与生命周期记录（按响应隔离）。
#[derive(Debug, Clone)]
struct ResponseSlot {
    /// 供 `ToolCallBuffer` 与下游排序使用的本地 ordinal。
    ordinal: usize,
    /// 上游显式给出的 `output_index`；缺省注册时为 `None`，首次明确观测到且无冲突时补绑定。
    output_index: Option<usize>,
    /// 已验证归属本槽的 `item.id` 列表（含受控别名）。
    item_ids: Vec<String>,
    call_id: String,
    name: String,
    args_done: bool,
    item_done: bool,
    confirmed_emitted: bool,
    confirmed_args: Option<String>,
}

/// Responses SSE 解码器。
#[derive(Debug, Default)]
pub struct Decoder {
    finished: bool,
    /// 跨帧工具参数缓冲（按本地 `ordinal` 聚合；每响应独立实例）。
    calls: ToolCallBuffer,
    /// 本响应是否已发出 `ResponseFinished`（防重复）。
    response_finished: bool,
    /// 本响应内已登记的 `function_call` 槽位。
    slots: Vec<ResponseSlot>,
    /// 非工具 output item（如 `reasoning`/`message`）占用的显式 `output_index`。
    non_tool_indices: Vec<usize>,
    /// 本帧已确认可执行的工具调用队列（仅在 `output_item.done` 或 `completed` 核对后释放）。
    pending_confirmed: Vec<super::ConfirmedToolCall>,
    /// 若终帧校验失败但包含可信 usage，暂存供客户端单次落账。
    failed_frame_usage: Option<crate::db::chat::Usage>,
    /// 若本帧触发上游协议错误，记录提取的尝试级错误分类。
    stream_failure: Option<super::StreamFailure>,
}

impl StreamDecoder for Decoder {
    fn decode_frame(&mut self, frame: &str) -> Result<Vec<ChatDelta>, String> {
        let value: Value =
            serde_json::from_str(frame).map_err(|error| format!("invalid json: {error}"))?;
        let mut out = Vec::new();
        let event = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match event {
            "response.output_text.delta" => {
                if let Some(text) = json_str(&value, "delta") {
                    // 原生结构化思考协议：正文不经过 TagSplitter，避免字面量 `<think>` 误切。
                    out.push(ChatDelta::Part(PartDelta {
                        kind: PartKind::Text,
                        text: text.into(),
                        metadata: None,
                    }));
                }
            }
            // summary reasoning：独立 reasoning part，带 summary 来源元数据。
            "response.reasoning_summary_text.delta" => {
                if let Some(text) = json_str(&value, "delta") {
                    out.push(ChatDelta::Part(PartDelta {
                        kind: PartKind::Reasoning,
                        text: text.into(),
                        metadata: Some(json!({"source": "summary"})),
                    }));
                }
            }
            // raw reasoning text：独立 reasoning part，带 raw 来源元数据。
            "response.reasoning_text.delta" => {
                if let Some(text) = json_str(&value, "delta") {
                    out.push(ChatDelta::Part(PartDelta {
                        kind: PartKind::Reasoning,
                        text: text.into(),
                        metadata: Some(json!({"source": "raw"})),
                    }));
                }
            }
            // output item 开始：只有 `function_call` 才是本地工具调用。
            "response.output_item.added" => {
                let Some(item) = value.get("item") else {
                    return Ok(out);
                };
                let output_index = parse_optional_output_index(&value)?;
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                if HOSTED_TOOL_ITEM_TYPES.contains(&item_type) {
                    // 供应商托管的工具（web_search/file_search/...）不能当成本地执行。
                    return Err(protocol_error(format!(
                        "hosted tool item is not supported locally: {item_type}"
                    )));
                }
                if item_type != "function_call" {
                    // reasoning / message 等普通输出项：记录占位，避免与工具索引冲突。
                    if let Some(idx) = output_index {
                        self.record_non_tool_index(idx)?;
                    }
                    return Ok(out);
                }
                let call_id = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| protocol_error("function_call item without call_id"))?;
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| protocol_error("function_call item without name"))?;
                let item_id = json_str(item, "id");
                let (slot_idx, is_new) =
                    self.register_or_verify_added(output_index, item_id, call_id, name)?;
                if !is_new {
                    // 同一注册快照重发：不再次追加 arguments。
                    return Ok(out);
                }
                let ordinal = self.slots[slot_idx].ordinal;
                self.calls.identify(ordinal, call_id, name)?;
                if let Some((call_id, name)) = self.calls.take_start(ordinal) {
                    out.push(ChatDelta::ToolInputStarted {
                        call_id,
                        name,
                        ordinal,
                    });
                }
                // 少数实现会在 added 里直接给完整 arguments：一并累计。
                if let Some(arguments) = item
                    .get("arguments")
                    .and_then(Value::as_str)
                    .filter(|arguments| !arguments.is_empty())
                {
                    self.calls.push_delta(ordinal, arguments)?;
                    self.flush_delta(ordinal, &mut out);
                }
            }
            "response.function_call_arguments.delta" => {
                let output_index = parse_optional_output_index(&value)?;
                let item_id = json_str(&value, "item_id")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "id")));
                let call_id = json_str(&value, "call_id")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "call_id")));
                let name = json_str(&value, "name")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "name")));
                let slot_idx = self.resolve_slot(output_index, item_id, call_id, name)?;
                let delta = value.get("delta").and_then(Value::as_str).unwrap_or("");
                if self.slots[slot_idx].args_done || self.slots[slot_idx].item_done {
                    if !delta.is_empty() {
                        return Err(protocol_error(
                            "function_call_arguments.delta after call arguments already finalized",
                        ));
                    }
                    return Ok(out);
                }
                let ordinal = self.slots[slot_idx].ordinal;
                if !delta.is_empty() {
                    self.calls.push_delta(ordinal, delta)?;
                }
                self.flush_delta(ordinal, &mut out);
            }
            "response.function_call_arguments.done" => {
                let output_index = parse_optional_output_index(&value)?;
                let item_id = json_str(&value, "item_id")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "id")));
                let call_id = json_str(&value, "call_id")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "call_id")));
                let name = json_str(&value, "name")
                    .or_else(|| value.get("item").and_then(|item| json_str(item, "name")));
                let slot_idx = self.resolve_slot(output_index, item_id, call_id, name)?;
                let incoming_args = value.get("arguments").and_then(Value::as_str);
                self.finalize_slot_arguments(slot_idx, incoming_args, false, &mut out)?;
            }
            "response.output_item.done" => {
                let Some(item) = value.get("item") else {
                    return Ok(out);
                };
                let output_index = parse_optional_output_index(&value)?;
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                if HOSTED_TOOL_ITEM_TYPES.contains(&item_type) {
                    return Err(protocol_error(format!(
                        "hosted tool item is not supported locally: {item_type}"
                    )));
                }
                if item_type != "function_call" {
                    if let Some(idx) = output_index {
                        self.record_non_tool_index(idx)?;
                    }
                    return Ok(out);
                }
                let item_id = json_str(item, "id").or_else(|| json_str(&value, "item_id"));
                let call_id = json_str(item, "call_id");
                let name = json_str(item, "name");
                let incoming_args = item.get("arguments").and_then(Value::as_str);
                let slot_idx = match self.find_matching_slot_for_item_done(
                    output_index,
                    item_id,
                    call_id,
                    name,
                )? {
                    Some(idx) => idx,
                    None => {
                        // 无 added 时：仅当显式位置、完整身份、完整参数且无冲突才独立建项。
                        let idx = output_index.ok_or_else(|| {
                            protocol_error("standalone output_item.done without output_index")
                        })?;
                        let cid = call_id.ok_or_else(|| {
                            protocol_error("standalone output_item.done without call_id")
                        })?;
                        let tool_name = name.ok_or_else(|| {
                            protocol_error("standalone output_item.done without name")
                        })?;
                        let args = incoming_args.ok_or_else(|| {
                            protocol_error("standalone output_item.done without arguments")
                        })?;
                        let (new_idx, _) =
                            self.register_or_verify_added(Some(idx), item_id, cid, tool_name)?;
                        let ordinal = self.slots[new_idx].ordinal;
                        self.calls.identify(ordinal, cid, tool_name)?;
                        if let Some((cid_s, name_s)) = self.calls.take_start(ordinal) {
                            out.push(ChatDelta::ToolInputStarted {
                                call_id: cid_s,
                                name: name_s,
                                ordinal,
                            });
                        }
                        self.finalize_slot_arguments(new_idx, Some(args), true, &mut out)?;
                        return Ok(out);
                    }
                };
                self.finalize_slot_arguments(slot_idx, incoming_args, true, &mut out)?;
            }
            "response.completed" => {
                // usage 必须先于终态发出：`Finished` 之后不再允许任何增量。
                let usage = value
                    .get("response")
                    .and_then(|response| response.get("usage"));
                let reported_cost_nano_usd = super::extract_reported_cost_nano_usd(&value, usage);
                let input = usage.and_then(|u| json_i64(u, "input_tokens"));
                let output = usage.and_then(|u| json_i64(u, "output_tokens"));
                let cache_read = usage.and_then(|u| {
                    u.get("input_tokens_details")
                        .and_then(|details| json_i64(details, "cached_tokens"))
                });
                let cache_write = usage.and_then(|u| {
                    u.get("input_tokens_details")
                        .and_then(|details| json_i64(details, "cache_write_tokens"))
                });
                let reasoning = usage.and_then(|u| {
                    u.get("output_tokens_details")
                        .and_then(|details| json_i64(details, "reasoning_tokens"))
                });
                let mut frame_usage = None;
                if input.is_some()
                    || output.is_some()
                    || cache_read.is_some()
                    || cache_write.is_some()
                    || reasoning.is_some()
                    || reported_cost_nano_usd.is_some()
                {
                    let parsed_usage = crate::db::chat::Usage {
                        input,
                        output,
                        cache_read,
                        cache_write,
                        reasoning,
                        reported_cost_nano_usd,
                    };
                    frame_usage = Some(parsed_usage);
                    out.push(ChatDelta::Usage(parsed_usage));
                }
                let output_field = value
                    .get("response")
                    .and_then(|response| response.get("output"));
                match self.complete(output_field) {
                    Ok(completed_deltas) => out.extend(completed_deltas),
                    Err(err) => {
                        self.failed_frame_usage = frame_usage;
                        return Err(err);
                    }
                }
            }
            "response.failed" => {
                self.finished = true;
                let error_obj = value
                    .get("response")
                    .and_then(|response| response.get("error"));
                let message = error_obj
                    .and_then(|error| json_str(error, "message"))
                    .unwrap_or("response failed");
                let status = error_obj.and_then(|error| {
                    super::stream_failure::json_http_status(error, "status")
                        .or_else(|| super::stream_failure::json_http_status(error, "status_code"))
                        .or_else(|| super::stream_failure::json_http_status(error, "code"))
                });
                let error_type = error_obj.and_then(|error| json_str(error, "type"));
                let error_code = error_obj.and_then(|error| json_str(error, "code"));
                self.stream_failure = Some(super::stream_failure::classify_stream_error(
                    status, error_type, error_code, message,
                ));
                out.push(ChatDelta::Finished {
                    reason: StopReason::Failed {
                        code: truncate(message),
                    },
                });
            }
            "response.incomplete" => {
                out.extend(self.incomplete()?);
            }
            "error" => {
                self.finished = true;
                let error_obj = value
                    .get("error")
                    .filter(|v| v.is_object())
                    .unwrap_or(&value);
                let message = json_str(error_obj, "message")
                    .or_else(|| json_str(&value, "message"))
                    .unwrap_or("stream error");
                let status = super::stream_failure::json_http_status(error_obj, "status")
                    .or_else(|| super::stream_failure::json_http_status(error_obj, "status_code"))
                    .or_else(|| super::stream_failure::json_http_status(error_obj, "code"));
                let error_type = json_str(error_obj, "type").filter(|t| *t != "error");
                let error_code = json_str(error_obj, "code");
                self.stream_failure = Some(super::stream_failure::classify_stream_error(
                    status, error_type, error_code, message,
                ));
                return Err(format!("api error: {}", truncate(message)));
            }
            // 其余事件（created/in_progress 等）忽略。
            _ => {}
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

    fn take_confirmed_tool_calls(&mut self) -> Vec<super::ConfirmedToolCall> {
        std::mem::take(&mut self.pending_confirmed)
    }

    fn take_failed_frame_usage(&mut self) -> Option<crate::db::chat::Usage> {
        self.failed_frame_usage.take()
    }
}

impl Decoder {
    fn slot_by_output_index(&self, idx: usize) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.output_index == Some(idx))
    }

    fn slot_by_item_id(&self, item_id: &str) -> Option<usize> {
        self.slots
            .iter()
            .position(|slot| slot.item_ids.iter().any(|id| id == item_id))
    }

    fn slot_by_call_id(&self, call_id: &str) -> Option<usize> {
        self.slots.iter().position(|slot| slot.call_id == call_id)
    }

    fn record_non_tool_index(&mut self, idx: usize) -> Result<(), String> {
        if self.slot_by_output_index(idx).is_some() {
            return Err(protocol_error(format!(
                "non-tool output_index {idx} conflicts with function_call slot"
            )));
        }
        if !self.non_tool_indices.contains(&idx) {
            self.non_tool_indices.push(idx);
        }
        Ok(())
    }

    fn allocate_ordinal(&self, preferred: Option<usize>) -> usize {
        if let Some(idx) = preferred
            && !self.slots.iter().any(|slot| slot.ordinal == idx)
        {
            return idx;
        }
        (0..)
            .find(|candidate| !self.slots.iter().any(|slot| slot.ordinal == *candidate))
            .unwrap_or(self.slots.len())
    }

    fn register_or_verify_added(
        &mut self,
        output_index: Option<usize>,
        item_id: Option<&str>,
        call_id: &str,
        name: &str,
    ) -> Result<(usize, bool), String> {
        if let Some(idx) = output_index
            && self.non_tool_indices.contains(&idx)
        {
            return Err(protocol_error(format!(
                "function_call output_index {idx} conflicts with non-tool item"
            )));
        }
        let by_idx = output_index.and_then(|idx| self.slot_by_output_index(idx));
        let by_item = item_id.and_then(|id| self.slot_by_item_id(id));
        let by_call = self.slot_by_call_id(call_id);

        let mut matched: Option<usize> = None;
        for candidate in [by_idx, by_item, by_call].into_iter().flatten() {
            if let Some(existing) = matched
                && existing != candidate
            {
                return Err(protocol_error(
                    "conflicting output_index / item_id / call_id binding on output_item.added",
                ));
            }
            matched = Some(candidate);
        }

        if let Some(slot_idx) = matched {
            let slot = &mut self.slots[slot_idx];
            if slot.call_id != call_id || slot.name != name {
                return Err(protocol_error(format!(
                    "conflicting call_id or name on existing slot for {call_id}"
                )));
            }
            if let Some(idx) = output_index {
                if let Some(existing_idx) = slot.output_index
                    && existing_idx != idx
                {
                    return Err(protocol_error(format!(
                        "conflicting output_index {idx} for existing call {call_id}"
                    )));
                }
                slot.output_index = Some(idx);
            }
            if let Some(id) = item_id
                && !slot.item_ids.iter().any(|existing| existing == id)
            {
                slot.item_ids.push(id.to_string());
            }
            return Ok((slot_idx, false));
        }

        let ordinal = self.allocate_ordinal(output_index);
        let mut item_ids = Vec::new();
        if let Some(id) = item_id {
            item_ids.push(id.to_string());
        }
        self.slots.push(ResponseSlot {
            ordinal,
            output_index,
            item_ids,
            call_id: call_id.to_string(),
            name: name.to_string(),
            args_done: false,
            item_done: false,
            confirmed_emitted: false,
            confirmed_args: None,
        });
        Ok((self.slots.len() - 1, true))
    }

    /// 交叉校验所有可用身份字段并定位唯一槽位；矛盾或歧义时立即报错。
    fn resolve_slot(
        &mut self,
        output_index: Option<usize>,
        item_id: Option<&str>,
        call_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<usize, String> {
        if let Some(idx) = output_index
            && self.non_tool_indices.contains(&idx)
        {
            return Err(protocol_error(format!(
                "function_call event targets non-tool output_index {idx}"
            )));
        }
        let by_idx = output_index.and_then(|idx| self.slot_by_output_index(idx));
        let by_item = item_id.and_then(|id| self.slot_by_item_id(id));
        let by_call = call_id.and_then(|id| self.slot_by_call_id(id));

        let mut matched: Option<usize> = None;
        for candidate in [by_idx, by_item, by_call].into_iter().flatten() {
            if let Some(existing) = matched
                && existing != candidate
            {
                return Err(protocol_error(
                    "conflicting output_index / item_id / call_id binding",
                ));
            }
            matched = Some(candidate);
        }

        let Some(slot_idx) = matched else {
            return Err(protocol_error(
                "function call event references unknown output_index or item_id",
            ));
        };

        let slot = &mut self.slots[slot_idx];
        if let Some(cid) = call_id
            && slot.call_id != cid
        {
            return Err(protocol_error(format!(
                "conflicting call_id {cid} for slot {}",
                slot.call_id
            )));
        }
        if let Some(tool_name) = name
            && slot.name != tool_name
        {
            return Err(protocol_error(format!(
                "conflicting tool name {tool_name} for slot {}",
                slot.call_id
            )));
        }
        if let Some(idx) = output_index {
            match slot.output_index {
                Some(existing_idx) if existing_idx != idx => {
                    return Err(protocol_error(format!(
                        "conflicting output_index {idx} for item bound to {existing_idx}"
                    )));
                }
                None => slot.output_index = Some(idx),
                _ => {}
            }
        }
        if let Some(id) = item_id
            && !slot.item_ids.iter().any(|existing| existing == id)
        {
            // 已知索引上出现未见过的 item_id：若槽尚无 item_id，或有完整一致的 call_id + name 佐证才允许绑定。
            let has_corroboration =
                slot.item_ids.is_empty() || (call_id.is_some() && name.is_some());
            if !has_corroboration {
                return Err(protocol_error(format!(
                    "ambiguous unseen item_id {id} for output slot {}",
                    slot.call_id
                )));
            }
            slot.item_ids.push(id.to_string());
        }
        Ok(slot_idx)
    }

    fn find_matching_slot_for_item_done(
        &mut self,
        output_index: Option<usize>,
        item_id: Option<&str>,
        call_id: Option<&str>,
        name: Option<&str>,
    ) -> Result<Option<usize>, String> {
        let has_any_existing = output_index
            .and_then(|idx| self.slot_by_output_index(idx))
            .is_some()
            || item_id.and_then(|id| self.slot_by_item_id(id)).is_some()
            || call_id.and_then(|id| self.slot_by_call_id(id)).is_some();
        if !has_any_existing {
            return Ok(None);
        }
        self.resolve_slot(output_index, item_id, call_id, name)
            .map(Some)
    }

    fn finalize_slot_arguments(
        &mut self,
        slot_idx: usize,
        incoming_args: Option<&str>,
        is_item_done: bool,
        out: &mut Vec<ChatDelta>,
    ) -> Result<(), String> {
        let ordinal = self.slots[slot_idx].ordinal;
        if let Some(existing_final) = self.slots[slot_idx].confirmed_args.clone() {
            if let Some(incoming) = incoming_args {
                let normalized_incoming = normalize_or_defer_arguments(
                    &self.slots[slot_idx].call_id,
                    incoming.to_string(),
                );
                if !args_semantically_equal(&existing_final, &normalized_incoming) {
                    return Err(protocol_error(format!(
                        "conflicting arguments on duplicate done for call {}",
                        self.slots[slot_idx].call_id
                    )));
                }
            }
            if is_item_done {
                self.slots[slot_idx].item_done = true;
                self.emit_confirmed_if_needed(slot_idx);
            } else {
                self.slots[slot_idx].args_done = true;
            }
            return Ok(());
        }
        if let Some(arguments) = incoming_args {
            self.calls.replace_arguments(ordinal, arguments)?;
        }
        self.flush_delta(ordinal, out);
        if let Some((call_id, arguments_json)) = self.calls.end(ordinal) {
            let arguments_json = normalize_or_defer_arguments(&call_id, arguments_json);
            self.slots[slot_idx].confirmed_args = Some(arguments_json.clone());
            out.push(ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                provider_metadata_json: None,
            });
        }
        if is_item_done {
            self.slots[slot_idx].item_done = true;
            self.slots[slot_idx].args_done = true;
            self.emit_confirmed_if_needed(slot_idx);
        } else {
            self.slots[slot_idx].args_done = true;
        }
        Ok(())
    }

    fn emit_confirmed_if_needed(&mut self, _slot_idx: usize) {
        // 按 ordinal 升序释放：若更小 ordinal 的已登记函数调用尚未 item_done，后来的调用暂缓释放。
        let mut order: Vec<usize> = (0..self.slots.len()).collect();
        order.sort_by_key(|&idx| self.slots[idx].ordinal);
        for idx in order {
            if self.slots[idx].confirmed_emitted {
                continue;
            }
            if !self.slots[idx].item_done {
                break;
            }
            let Some(arguments_json) = self.slots[idx].confirmed_args.clone() else {
                break;
            };
            self.slots[idx].confirmed_emitted = true;
            self.pending_confirmed.push(super::ConfirmedToolCall {
                call_id: self.slots[idx].call_id.clone(),
                name: self.slots[idx].name.clone(),
                ordinal: self.slots[idx].ordinal,
                arguments_json,
                provider_metadata_json: None,
            });
        }
    }

    /// 把缓冲里尚未发出的参数片段作为 `ToolInputDelta` 推出。
    fn flush_delta(&mut self, ordinal: usize, out: &mut Vec<ChatDelta>) {
        let chunk = self.calls.take_emittable(ordinal);
        if chunk.is_empty() {
            return;
        }
        if let Some(call_id) = self.calls.call_id_at(ordinal) {
            out.push(ChatDelta::ToolInputDelta {
                call_id: call_id.to_string(),
                chunk,
            });
        }
    }

    /// `response.completed`：核对可选 `output` 快照，闭合所有调用，发 `ResponseFinished` 与 `Finished`。
    fn complete(&mut self, output_field: Option<&Value>) -> Result<Vec<ChatDelta>, String> {
        let mut out = Vec::new();
        if self.response_finished {
            return Ok(out);
        }
        if let Some(output_value) = output_field
            && !output_value.is_null()
        {
            let items = output_value
                .as_array()
                .ok_or_else(|| protocol_error("response.completed output is not an array"))?;
            let mut matched_slots = vec![false; self.slots.len()];
            let mut pending_close: Vec<(usize, Option<String>)> = Vec::new();
            for item in items {
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                if HOSTED_TOOL_ITEM_TYPES.contains(&item_type) {
                    return Err(protocol_error(format!(
                        "hosted tool item is not supported locally: {item_type}"
                    )));
                }
                if item_type != "function_call" {
                    continue;
                }
                let call_id = item
                    .get("call_id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| {
                        protocol_error("response.completed function_call without call_id")
                    })?;
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty())
                    .ok_or_else(|| {
                        protocol_error("response.completed function_call without name")
                    })?;
                let item_id = json_str(item, "id");
                let Some(slot_idx) = self.slots.iter().enumerate().find_map(|(idx, slot)| {
                    (!matched_slots[idx] && slot.call_id == call_id && slot.name == name)
                        .then_some(idx)
                }) else {
                    return Err(protocol_error(format!(
                        "response.completed contains unknown or duplicate function_call: {call_id}"
                    )));
                };
                if let Some(iid) = item_id
                    && let Some(owner) = self.slot_by_item_id(iid)
                    && owner != slot_idx
                {
                    return Err(protocol_error(format!(
                        "response.completed item_id {iid} conflicts with another slot"
                    )));
                }
                let item_args = item.get("arguments").and_then(Value::as_str);
                if let Some(existing_final) = self.slots[slot_idx].confirmed_args.as_deref()
                    && let Some(args) = item_args
                {
                    let normalized = normalize_or_defer_arguments(call_id, args.to_string());
                    if !args_semantically_equal(existing_final, &normalized) {
                        return Err(protocol_error(format!(
                            "response.completed arguments mismatch for call {call_id}"
                        )));
                    }
                }
                matched_slots[slot_idx] = true;
                if self.slots[slot_idx].confirmed_args.is_none() {
                    pending_close.push((slot_idx, item_args.map(str::to_string)));
                }
            }
            if matched_slots.iter().any(|matched| !*matched) {
                return Err(protocol_error(
                    "response.completed output is missing registered function_call",
                ));
            }
            for (slot_idx, item_args) in pending_close {
                self.finalize_slot_arguments(slot_idx, item_args.as_deref(), true, &mut out)?;
            }
        }
        // 先闭合所有未闭合调用，再宣告本次响应结束（顺序与设计一致）。
        for (call_id, arguments_json) in self.calls.end_all_open()? {
            let arguments_json = normalize_or_defer_arguments(&call_id, arguments_json);
            if let Some(slot_idx) = self.slot_by_call_id(&call_id) {
                self.slots[slot_idx].confirmed_args = Some(arguments_json.clone());
                self.slots[slot_idx].args_done = true;
                self.slots[slot_idx].item_done = true;
            }
            out.push(ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                provider_metadata_json: None,
            });
        }
        // `response.completed` 核对通过后，释放尚未由 `output_item.done` 释放的剩余有效调用。
        let mut slot_order: Vec<usize> = (0..self.slots.len()).collect();
        slot_order.sort_by_key(|&idx| self.slots[idx].ordinal);
        for slot_idx in slot_order {
            self.emit_confirmed_if_needed(slot_idx);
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
        Ok(out)
    }

    /// `response.incomplete`：存在工具调用时闭合剩余开放调用并发 `TruncatedToolCalls`，否则按 `Final` 完成。
    fn incomplete(&mut self) -> Result<Vec<ChatDelta>, String> {
        let mut out = Vec::new();
        if self.response_finished {
            return Ok(out);
        }
        if self.calls.has_calls() {
            for (call_id, arguments_json) in self.calls.end_all_open_truncated()? {
                tracing::warn!(
                    target: "lx::agent::request",
                    call_id = %call_id,
                    args_bytes = arguments_json.len(),
                    "tool call truncated by response.incomplete"
                );
                out.push(ChatDelta::ToolInputEnded {
                    call_id,
                    arguments_json,
                    provider_metadata_json: None,
                });
            }
            out.push(ChatDelta::ResponseFinished {
                stop: ModelStepStop::TruncatedToolCalls,
            });
        } else {
            out.push(ChatDelta::ResponseFinished {
                stop: ModelStepStop::Final,
            });
        }
        self.response_finished = true;
        self.finished = true;
        out.push(ChatDelta::Finished {
            reason: StopReason::Complete,
        });
        Ok(out)
    }
}

/// 解析可选的 `output_index`：缺失或 `null` 返回 `Ok(None)`，非负整数返回 `Ok(Some(idx))`，其余类型/负数报错。
fn parse_optional_output_index(value: &Value) -> Result<Option<usize>, String> {
    let Some(raw) = value.get("output_index") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_u64()
        .map(|idx| Some(idx as usize))
        .ok_or_else(|| protocol_error("invalid output_index: expected non-negative integer"))
}

/// 比较两段工具参数 JSON 是否语义等价（忽略对象键序差异）。
fn args_semantically_equal(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (
        serde_json::from_str::<Value>(a),
        serde_json::from_str::<Value>(b),
    ) {
        (Ok(va), Ok(vb)) => va == vb,
        _ => false,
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
