//! OpenAI Chat Completions 适配：`openai` 与 `openai-compatible` 共用。
//!
//! 官方 `openai` 走固定 URL；兼容端点用配置 baseURL 安全拼接 `/chat/completions`。
//! thinking：`delta.reasoning_content` / `delta.reasoning` 字段独立 part；
//! 正文内嵌 `<think>` / `<thinking>` 标签由 TagSplitter 增量拆块。
//!
//! 工具化字段全部来自 OpenAI Chat Completions 的流式事件 `chat.completion.chunk`
//! （官方文档字段：`choices[].delta.tool_calls[].{index,id,function.name,
//! function.arguments}`、`choices[].finish_reason ∈ {stop,length,tool_calls,
//! content_filter,function_call}`、末帧 `usage`、流末尾 `data: [DONE]`）：
//! - 请求：`tools: [{"type":"function","function":{name,description,parameters}}]`；
//! - 解码：按 `tool_calls[].index` 合并 id/name/arguments，首片发 `ToolInputStarted`，
//!   每片发 `ToolInputDelta`，`finish_reason="tool_calls"` 时闭合调用并发
//!   `ResponseFinished{ToolCalls}`；
//! - `stop`/`length` 且无工具 → `ResponseFinished{Final}` + `Finished{Complete}`；
//! - `[DONE]` 只代表本次响应流结束，不代表用户轮次结束。

use serde_json::{Value, json};

use super::super::transport::tools::{
    HistoryBlock, Role, ToolCallBuffer, arguments_string, history_blocks,
    normalize_or_defer_arguments, openai_chat_tools, protocol_error,
};
use super::{
    StreamDecoder, TransportRequest, join_url, json_str, openai_usage, reasoning_delta,
    segments_to_deltas,
};
use crate::chat::events::{ChatDelta, ChatRequest, ModelStepStop, StopReason};
use crate::chat::thinking::TagSplitter;

/// 官方 OpenAI API 基础 URL。
const OFFICIAL_BASE: &str = "https://api.openai.com/v1";

/// 构造 Chat Completions 请求。
///
/// 配置了 baseURL 时优先使用（官方预设如 `opencode` / `github-copilot` 也会带
/// 自定义端点）；仅空 baseURL 时回退官方 URL，`compatible` 且为空视为配置缺失。
/// 四工具定义恒发（`tool_choice` 保持默认 auto）；`items` 非空时按 call/result
/// 成对编码历史，为空时沿用纯文本 `turns`（与旧行为逐字等价）。
pub fn build(
    base_url: &str,
    api_key: Option<&str>,
    request: &ChatRequest,
    compatible: bool,
) -> Result<TransportRequest, String> {
    let key = api_key.ok_or("missing api key")?;
    let base = base_url.trim();
    let url = if base.is_empty() {
        if compatible {
            return Err("missing base url".to_string());
        }
        join_url(OFFICIAL_BASE, "chat/completions")
    } else {
        join_url(base, "chat/completions")
    };
    let require_reasoning = requires_reasoning_content(request, base_url);
    let messages = messages_of(request, require_reasoning)?;
    let mut body = json!({
        "model": request.model.model,
        "messages": messages,
        "stream": true,
        // 请求末帧携带 usage。
        "stream_options": {"include_usage": true},
    });
    // 摘要请求不声明工具：模型无从发起调用，也不会把压缩结果写成工具调用。
    let tool_decls = request.declared_tools();
    if !tool_decls.is_empty() {
        body["tools"] = openai_chat_tools(&tool_decls);
    }
    if let Some(params) = &request.variant_params {
        // 已知 variant 字段（reasoningEffort 等）映射为协议字段；不伪造等级。
        if let Some(effort) = params
            .get("reasoningEffort")
            .or_else(|| params.get("effort"))
            .and_then(Value::as_str)
        {
            body["reasoning_effort"] = json!(effort);
        }
        // Alibaba / Qwen 思考开关与预算。
        if let Some(enable) = params.get("enableThinking").and_then(Value::as_bool) {
            body["enable_thinking"] = json!(enable);
        }
        if let Some(budget) = params.get("thinkingBudget").and_then(Value::as_i64) {
            body["thinking_budget"] = json!(budget);
        }
        // DeepSeek V3.2 / Kimi K2.5 / GLM-5 思考开关对象。
        if let Some(thinking) = params.get("thinking").filter(|value| value.is_object()) {
            body["thinking"] = thinking.clone();
        }
        // OpenRouter 统一 reasoning 对象。
        if let Some(reasoning) = params.get("reasoning").filter(|value| value.is_object()) {
            body["reasoning"] = reasoning.clone();
        }
        // 供应商明确配置的附加参数原样并入顶层（仅对象字段）。
        if let Some(extra) = params.get("requestExtra").and_then(Value::as_object) {
            for (key, value) in extra {
                body[key.as_str()] = value.clone();
            }
        }
    }
    // 官方端点支持稳定会话亲和键；第三方兼容端点默认不盲发，除非配置显式开启。
    if (request.cache.force_openai_cache_key
        || (request.cache.send_openai_cache_key && !compatible))
        && let Some(cache_key) = request.cache.cache_key.as_deref()
        && body.get("prompt_cache_key").is_none()
    {
        body["prompt_cache_key"] = json!(cache_key);
    }
    Ok(TransportRequest {
        url,
        headers: vec![("Authorization".into(), format!("Bearer {key}"))],
        body: serde_json::to_string(&body).map_err(|error| format!("encode body: {error}"))?,
        tools_requested: !tool_decls.is_empty(),
    })
}

/// DeepSeek / Kimi / Moonshot / Zhipu 等在开启思考并发起 `tool_calls` 时，
/// 要求历史 assistant 消息必须携带 `reasoning_content` 字段（对齐 opencode-dev `openai-chat.ts`）。
fn requires_reasoning_content(request: &ChatRequest, base_url: &str) -> bool {
    let provider = request.model.provider.to_ascii_lowercase();
    let model = request.model.model.to_ascii_lowercase();
    let url = base_url.to_ascii_lowercase();
    if matches!(
        provider.as_str(),
        "deepseek" | "moonshotai" | "moonshotai-cn" | "kimi-for-coding" | "zai" | "zhipuai"
    ) {
        return true;
    }
    if url.contains("deepseek.com")
        || url.contains("moonshot.ai")
        || url.contains("moonshot.cn")
        || url.contains("kimi.com")
        || url.contains("bigmodel.cn")
        || url.contains("z.ai")
    {
        return true;
    }
    if model.contains("deepseek") || model.contains("kimi") || model.contains("glm-") {
        return true;
    }
    request.variant_params.as_ref().is_some_and(|params| {
        params.get("enableThinking").and_then(Value::as_bool) == Some(true)
            || params
                .get("thinking")
                .or_else(|| {
                    params
                        .get("requestExtra")
                        .and_then(|extra| extra.get("thinking"))
                })
                .and_then(|thinking| thinking.get("type"))
                .and_then(Value::as_str)
                == Some("enabled")
    })
}

/// 编码 `messages`：首段 system + 其余段的前置 user 规则 + 历史；`items` 非空走结构化历史。
///
/// 形状见 [`super::SystemPromptParts`]：首段走 system，其余规则**合并成一条** user
/// 消息前置，避免代理把多条 system 拼回一条后按 2000 码元整条替换。
fn messages_of(request: &ChatRequest, require_reasoning: bool) -> Result<Vec<Value>, String> {
    let parts = super::SystemPromptParts::split(&request.resolve_system_prompt());
    let mut messages: Vec<Value> = vec![json!({"role": "system", "content": parts.head})];
    if let Some(tail) = parts.tail_message() {
        messages.push(json!({"role": "user", "content": tail}));
    }
    if request.items.is_empty() {
        messages.extend(
            request
                .turns
                .iter()
                .map(|turn| json!({"role": turn.role, "content": turn.text})),
        );
        return Ok(messages);
    }
    let mut pending_media: Vec<crate::chat::events::ModelImage> = Vec::new();
    for block in history_blocks(&request.items)? {
        match block {
            HistoryBlock::Reasoning { .. } => continue,
            HistoryBlock::Text { role, text, .. } => {
                flush_tool_media(&mut messages, &mut pending_media);
                let mut message = json!({"role": role.as_str(), "content": text});
                // Kimi / DeepSeek 开启 thinking 时要求所有历史 assistant 消息都带
                // `reasoning_content`，纯文本（无 tool_calls）消息也不例外。
                if require_reasoning && role == Role::Assistant {
                    message["reasoning_content"] = json!("");
                }
                messages.push(message);
            }
            HistoryBlock::UserContent { text, images } => {
                flush_tool_media(&mut messages, &mut pending_media);
                use base64::Engine;
                let mut content_parts: Vec<Value> = Vec::new();
                if !text.is_empty() {
                    content_parts.push(json!({
                        "type": "text",
                        "text": text,
                    }));
                }
                for img in images {
                    let b64 =
                        base64::engine::general_purpose::STANDARD.encode(img.bytes.as_slice());
                    content_parts.push(json!({
                        "type": "image_url",
                        "image_url": {
                            "url": format!("data:{};base64,{}", img.mime, b64)
                        }
                    }));
                }
                if let Some(existing) = messages
                    .last_mut()
                    .filter(|msg| msg.get("role").and_then(Value::as_str) == Some("user"))
                    .and_then(|msg| msg.get_mut("content"))
                    .and_then(Value::as_array_mut)
                {
                    existing.extend(content_parts);
                } else {
                    messages.push(json!({
                        "role": "user",
                        "content": content_parts,
                    }));
                }
            }
            HistoryBlock::ToolCall {
                call_id,
                name,
                input,
                ..
            } => {
                flush_tool_media(&mut messages, &mut pending_media);
                // assistant 的 tool_calls 消息：`arguments` 是 **JSON 字符串**（只序列化一次）。
                // 同一步的前导文本（preamble）与连续 tool_calls 合并进同一条 assistant 消息，
                // 避免历史里出现“只有一句前言、没有 tool_calls 就结束”的孤立 assistant 消息，
                // 诱导模型在后续步骤输出前言后直接以 finish_reason=stop 提前结束回合。
                let call = json!({
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": arguments_string(&input)?,
                    }
                });
                if let Some(last) = messages.last_mut().filter(|message| {
                    message.get("role").and_then(Value::as_str) == Some("assistant")
                }) {
                    if let Some(calls) = last.get_mut("tool_calls").and_then(Value::as_array_mut) {
                        calls.push(call);
                    } else if let Some(object) = last.as_object_mut() {
                        object.insert("tool_calls".into(), json!([call]));
                    }
                    if require_reasoning && let Some(object) = last.as_object_mut() {
                        object
                            .entry("reasoning_content")
                            .or_insert_with(|| json!(""));
                    }
                } else {
                    let mut assistant = json!({
                        "role": "assistant",
                        "content": Value::Null,
                        "tool_calls": [call],
                    });
                    if require_reasoning && let Some(object) = assistant.as_object_mut() {
                        object.insert("reasoning_content".into(), json!(""));
                    }
                    messages.push(assistant);
                }
            }
            HistoryBlock::ToolResult {
                call_id,
                content,
                images,
                ..
            } => {
                // role=tool + tool_call_id；失败结果同样作为 content 回传（wire 无 is_error 字段）。
                // 图片不能放进 tool 消息：先暂存，连续 tool 消息结束后补一条 user 媒体消息。
                let content = if content.is_empty() && !images.is_empty() {
                    "See attached image."
                } else {
                    content.as_str()
                };
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": content,
                }));
                pending_media.extend(images);
            }
        }
    }
    flush_tool_media(&mut messages, &mut pending_media);
    Ok(messages)
}

/// 连续 tool 消息之后补一条 user 媒体消息（Chat Completions 不支持工具结果内嵌图片）。
fn flush_tool_media(messages: &mut Vec<Value>, pending: &mut Vec<crate::chat::events::ModelImage>) {
    if pending.is_empty() {
        return;
    }
    use base64::Engine;
    let mut parts = vec![json!({"type": "text", "text": "Attached media from tool result:"})];
    for image in pending.drain(..) {
        parts.push(json!({
            "type": "image_url",
            "image_url": {
                "url": format!(
                    "data:{};base64,{}",
                    image.mime,
                    base64::engine::general_purpose::STANDARD.encode(image.bytes.as_slice())
                )
            }
        }));
    }
    messages.push(json!({"role": "user", "content": parts}));
}

/// Chat Completions SSE 解码器。
#[derive(Debug, Default)]
pub struct Decoder {
    /// 正文内嵌标签拆分器（仅在未观测到原生结构化推理字段时启用）。
    splitter: TagSplitter,
    /// 本响应是否已收到非空原生结构化推理字段（`reasoning_content`/`reasoning`/`reasoning_text`/`reasoning_details`）。
    /// 一旦置为 `true`，说明上游已采用结构化字段拆分思考，后续 `delta.content` 不再经 `TagSplitter` 二次扫描。
    saw_structured_reasoning: bool,
    /// 已发出的终态（防重复）。
    finished: bool,
    /// 已收到 usage。
    usage: Option<crate::db::chat::Usage>,
    /// 跨帧工具参数缓冲（按本地 ordinal 聚合；每响应独立实例）。
    calls: ToolCallBuffer,
    /// `wire_index -> 当前活跃本地 ordinal` 别名表（兼容网关复用 index 0 承载多个不同 ID 的调用）。
    wire_index_alias: Vec<(usize, usize)>,
    /// 下一个可分配的本地 ordinal（始终大于所有已分配 ordinal）。
    next_local_ordinal: usize,
    /// 按本地 ordinal 记录非空参数分片，仅在闭合常规拼接失败时核对跨分片完整对象。
    slot_chunks: Vec<(usize, Vec<String>)>,
    /// 因同 wire index 被新 ID 复用而已逻辑封口的旧本地 ordinal。
    slot_closed_by_alias: Vec<usize>,
    /// 本响应是否已发出 `ResponseFinished`（防重复）。
    response_finished: bool,
    /// 已通过 `finish_reason=tool_calls` 确认边界、可进入调度的工具调用队列。
    pending_confirmed: Vec<super::ConfirmedToolCall>,
    /// 若终帧校验失败但同帧包含可信 usage，暂存供客户端单次落账。
    failed_frame_usage: Option<crate::db::chat::Usage>,
    /// 若本帧触发上游协议错误，记录提取的尝试级错误分类。
    stream_failure: Option<super::StreamFailure>,
}

impl StreamDecoder for Decoder {
    fn decode_frame(&mut self, frame: &str) -> Result<Vec<ChatDelta>, String> {
        let value: Value =
            serde_json::from_str(frame).map_err(|error| format!("invalid json: {error}"))?;
        let mut out = Vec::new();
        // 错误响应（HTTP 200 但 body 是错误 JSON）。
        if let Some(error) = value.get("error")
            && let Some(message) = json_str(error, "message")
        {
            let status = super::stream_failure::json_http_status(error, "status")
                .or_else(|| super::stream_failure::json_http_status(error, "status_code"))
                .or_else(|| super::stream_failure::json_http_status(error, "code"));
            let error_type = json_str(error, "type");
            let error_code = json_str(error, "code");
            self.stream_failure = Some(super::stream_failure::classify_stream_error(
                status, error_type, error_code, message,
            ));
            return Err(format!("api error: {}", truncate_code(message)));
        }
        // usage：可选字段，可能与 finish_reason 同帧（部分 OpenAI 兼容端点如此），
        // 因此必须先记录、但不提前返回，继续解析 choices 与 finish_reason。
        let mut frame_usage = None;
        if let Some(usage) = openai_usage(&value) {
            if let ChatDelta::Usage(usage_value) = &usage {
                self.usage = Some(*usage_value);
                frame_usage = Some(*usage_value);
            }
            out.push(usage);
        }
        let Some(choices) = value.get("choices").and_then(Value::as_array) else {
            return Ok(out);
        };
        for choice in choices {
            if self.usage.is_none()
                && let Some(usage) = openai_usage(choice)
            {
                if let ChatDelta::Usage(usage_value) = &usage {
                    self.usage = Some(*usage_value);
                    frame_usage = Some(*usage_value);
                }
                out.push(usage);
            }
            let delta = choice.get("delta");
            if let Some(delta) = delta {
                // 原生推理字段：独立 reasoning part（不进标签状态机）。
                // 空串（端点常在每帧回 `reasoning_content:""`）不产出空 part。
                let mut emitted_reasoning = false;
                for key in ["reasoning_content", "reasoning", "reasoning_text"] {
                    if let Some(text) = delta
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                    {
                        if !self.saw_structured_reasoning && !self.splitter.is_in_reasoning() {
                            out.extend(segments_to_deltas(self.splitter.finish()));
                            self.saw_structured_reasoning = true;
                        }
                        out.push(reasoning_delta(text));
                        emitted_reasoning = true;
                    }
                }
                // OpenRouter / Kimi 结构化 `reasoning_details` 数组兼容。
                if !emitted_reasoning
                    && let Some(details) = delta.get("reasoning_details").and_then(Value::as_array)
                {
                    for item in details {
                        let text = item
                            .get("text")
                            .and_then(Value::as_str)
                            .filter(|text| !text.is_empty())
                            .or_else(|| {
                                item.get("summary")
                                    .and_then(Value::as_str)
                                    .filter(|text| !text.is_empty())
                            });
                        if let Some(text) = text {
                            if !self.saw_structured_reasoning && !self.splitter.is_in_reasoning() {
                                out.extend(segments_to_deltas(self.splitter.finish()));
                                self.saw_structured_reasoning = true;
                            }
                            out.push(reasoning_delta(text));
                        }
                    }
                }
                if let Some(text) = delta
                    .get("content")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                {
                    if self.saw_structured_reasoning {
                        out.push(ChatDelta::Part(crate::chat::events::PartDelta {
                            kind: crate::chat::events::PartKind::Text,
                            text: text.into(),
                            metadata: None,
                        }));
                    } else {
                        // 无原生结构化推理字段的旧兼容网关：经 Markdown 感知状态机拆分。
                        out.extend(segments_to_deltas(self.splitter.feed(text)));
                    }
                }
                // 工具调用分片：按 index 合并，跨帧拼接 id/name/arguments。
                if let Some(calls) = delta
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .filter(|calls| !calls.is_empty())
                {
                    for call in calls {
                        self.absorb_tool_call(call, &mut out)?;
                    }
                } else if has_deprecated_function_call(delta) {
                    // 已废弃的 `delta.function_call` 没有 index/ID，无法聚合与续传。
                    return Err(protocol_error(
                        "deprecated function_call delta without tool_calls index",
                    ));
                }
            }
            // finish_reason 可能为 null（进行中）或空串；仅非空值视为本次响应完成信号。
            if let Some(reason) = choice
                .get("finish_reason")
                .and_then(Value::as_str)
                .filter(|reason| !reason.is_empty())
            {
                match self.finish_response(reason) {
                    Ok(finished_deltas) => out.extend(finished_deltas),
                    Err(err) => {
                        self.failed_frame_usage = frame_usage;
                        return Err(err);
                    }
                }
            }
        }
        Ok(out)
    }

    fn finish(&mut self) -> Vec<ChatDelta> {
        // 已切到结构化推理路径时不再有待冲刷标签；否则冲刷半截标签残余。
        if self.saw_structured_reasoning {
            Vec::new()
        } else {
            segments_to_deltas(self.splitter.finish())
        }
    }

    fn has_completion(&self) -> bool {
        // Chat Completions：finish_reason 或 [DONE] 后正常 EOF 均视为完成；
        // 无完成信号且流截断由 client 判定。
        self.finished
    }

    fn mark_done(&mut self) {
        // `[DONE]` 是 OpenAI 兼容流的正常结束标记：只标本次响应流完成。
        self.finished = true;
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
    fn record_chunk(&mut self, ordinal: usize, chunk: &str) {
        if let Some((_, chunks)) = self.slot_chunks.iter_mut().find(|(o, _)| *o == ordinal) {
            chunks.push(chunk.to_string());
        } else {
            self.slot_chunks.push((ordinal, vec![chunk.to_string()]));
        }
    }

    fn chunks_of(&self, ordinal: usize) -> &[String] {
        self.slot_chunks
            .iter()
            .find(|(o, _)| *o == ordinal)
            .map(|(_, chunks)| chunks.as_slice())
            .unwrap_or(&[])
    }

    /// 判断旧调用在 wire index 被新 ID 复用前是否已可独立闭合（具备名称且参数为有效完整对象或空）。
    fn can_close_cleanly(&self, ordinal: usize) -> bool {
        if self.calls.name_at(ordinal).is_none() {
            return false;
        }
        let raw = self.calls.raw_arguments_at(ordinal).unwrap_or("");
        if raw.is_empty() {
            return true;
        }
        if super::tools::normalize_tool_arguments(raw).is_ok() {
            return true;
        }
        matches!(
            resolve_chunk_sequence_objects(self.chunks_of(ordinal)),
            ChunkResolution::Resolved(_)
        )
    }

    fn resolve_local_ordinal(
        &mut self,
        wire_index: Option<usize>,
        id: Option<&str>,
        name: Option<&str>,
    ) -> Result<usize, String> {
        let Some(w_idx) = wire_index else {
            if let Some(cid) = id
                && let Some(existing_ord) = self.calls.ordinal_of_call_id(cid)
            {
                if self.slot_closed_by_alias.contains(&existing_ord) {
                    return Err(protocol_error(format!(
                        "tool_calls fragment targets already closed call {cid}"
                    )));
                }
                return Ok(existing_ord);
            }
            return Err(protocol_error("tool_calls entry without index"));
        };

        if let Some(pos) = self
            .wire_index_alias
            .iter()
            .position(|(wire, _)| *wire == w_idx)
        {
            let cur_ord = self.wire_index_alias[pos].1;
            if let Some(new_id) = id
                && let Some(existing_id) = self.calls.call_id_at(cur_ord)
                && existing_id != new_id
            {
                // 兼容网关以不同 ID 复用同一 wire index（如 index=0）：
                // 仅当新 ID 未占用、有明确工具名、且旧调用可独立闭合时分配新本地 ordinal。
                if self.calls.ordinal_of_call_id(new_id).is_none()
                    && name.is_some()
                    && self.can_close_cleanly(cur_ord)
                {
                    let new_ord = self.next_local_ordinal;
                    self.next_local_ordinal += 1;
                    self.slot_closed_by_alias.push(cur_ord);
                    self.wire_index_alias[pos].1 = new_ord;
                    return Ok(new_ord);
                }
                return Err(protocol_error(format!(
                    "ordinal {cur_ord} changed call id {existing_id} -> {new_id}"
                )));
            }
            return Ok(cur_ord);
        }

        let local_ord = if self.calls.call_id_at(w_idx).is_none()
            && self.calls.name_at(w_idx).is_none()
            && self.calls.raw_arguments_at(w_idx).is_none()
            && !self.wire_index_alias.iter().any(|(_, ord)| *ord == w_idx)
        {
            w_idx
        } else {
            self.next_local_ordinal
        };
        self.next_local_ordinal = self.next_local_ordinal.max(local_ord + 1);
        self.wire_index_alias.push((w_idx, local_ord));
        Ok(local_ord)
    }

    /// 合并一个 `delta.tool_calls[index]` 分片。
    fn absorb_tool_call(&mut self, call: &Value, out: &mut Vec<ChatDelta>) -> Result<(), String> {
        // 纯占位条目（`{}` 或全空字段）没有任何可聚合信息，直接忽略；
        // 兼容网关会在无调用时回这类空条目，不能据此报协议错误。
        if is_placeholder_tool_call(call) {
            return Ok(());
        }
        let wire_index = match call.get("index") {
            None | Some(Value::Null) => None,
            Some(raw) => Some(
                raw.as_u64()
                    .ok_or_else(|| protocol_error("tool_calls entry with invalid index"))?
                    as usize,
            ),
        };
        let id = call
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty());
        let function = call.get("function");
        let name = function
            .and_then(|function| function.get("name"))
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty());
        let ordinal = self.resolve_local_ordinal(wire_index, id, name)?;
        if let Some(id) = id {
            self.calls.bind_call_id(ordinal, id)?;
        }
        if let Some(name) = name {
            self.calls.bind_name(ordinal, name)?;
        }
        if let Some(arguments) = function
            .and_then(|function| function.get("arguments"))
            .and_then(Value::as_str)
            .filter(|arguments| !arguments.is_empty())
        {
            self.calls.push_delta(ordinal, arguments)?;
            self.record_chunk(ordinal, arguments);
        }
        // call ID 与 name 齐备后才能发 Started；此前累计的参数在 Started 后补发。
        if let Some((call_id, name)) = self.calls.take_start(ordinal) {
            out.push(ChatDelta::ToolInputStarted {
                call_id: call_id.clone(),
                name,
                ordinal,
            });
        }
        let chunk = self.calls.take_emittable(ordinal);
        if !chunk.is_empty()
            && let Some(call_id) = self.calls.call_id_at(ordinal)
        {
            out.push(ChatDelta::ToolInputDelta {
                call_id: call_id.to_string(),
                chunk,
            });
        }
        Ok(())
    }

    /// 收到 `finish_reason`：闭合工具并发出 `ResponseFinished`。
    fn finish_response(&mut self, reason: &str) -> Result<Vec<ChatDelta>, String> {
        let mut out = Vec::new();
        if self.response_finished {
            // 重复 finish_reason 帧（部分兼容端点会重发）：幂等忽略。
            return Ok(out);
        }
        match reason {
            "tool_calls" | "function_call" => {
                // 先闭合所有调用：缺 call ID 仍属协议错误；闭合阶段核对跨分片冲突完整对象。
                let ended = self.calls.end_all_open_with_ordinals()?;
                if ended.is_empty() {
                    return Err(protocol_error(format!(
                        "finish_reason={reason} without any tool call"
                    )));
                }
                let mut resolved = Vec::with_capacity(ended.len());
                let mut confirmed = Vec::with_capacity(ended.len());
                for (ordinal, call_id, raw_args) in ended {
                    let final_args = self.resolve_closed_arguments(ordinal, &call_id, raw_args)?;
                    if let Some(name) = self.calls.name_at(ordinal) {
                        confirmed.push(super::ConfirmedToolCall {
                            call_id: call_id.clone(),
                            name: name.to_string(),
                            ordinal,
                            arguments_json: final_args.clone(),
                            provider_metadata_json: None,
                        });
                    }
                    resolved.push((call_id, final_args));
                }
                self.pending_confirmed.extend(confirmed);
                self.emit_ended_tool_calls(resolved, &mut out);
            }
            "length" if self.calls.has_calls() => {
                // 生成被输出上限截断且已出现工具调用：闭合剩余开放调用并声明
                // `TruncatedToolCalls`，交由 `agent_loop` 零 IO 结算失败并提示模型拆分重试。
                let ended = self.calls.end_all_open_truncated()?;
                self.emit_truncated_tool_calls(ended, &mut out);
            }
            "stop" | "length" | "content_filter" => {
                if self.calls.has_calls() {
                    // 端点先发过工具分片却又以 stop 结束：协议不一致，不猜执行。
                    return Err(protocol_error(format!(
                        "finish_reason={reason} after tool call fragments"
                    )));
                }
                out.push(ChatDelta::ResponseFinished {
                    stop: ModelStepStop::Final,
                });
                self.finished = true;
                out.push(ChatDelta::Finished {
                    reason: StopReason::Complete,
                });
            }
            other => {
                return Err(protocol_error(format!("unknown finish_reason: {other}")));
            }
        }
        self.response_finished = true;
        Ok(out)
    }

    /// 闭合阶段核对参数：正常 JSON 优先走 `normalize_tool_arguments`；
    /// 仅当常规拼接失败时，检查不同分片边界收到的完整 JSON 对象序列。
    fn resolve_closed_arguments(
        &self,
        ordinal: usize,
        call_id: &str,
        raw_args: String,
    ) -> Result<String, String> {
        if let Ok(normalized) = super::tools::normalize_tool_arguments(&raw_args) {
            return Ok(normalized);
        }
        match resolve_chunk_sequence_objects(self.chunks_of(ordinal)) {
            ChunkResolution::Resolved(snapshot) => {
                Ok(normalize_or_defer_arguments(call_id, snapshot))
            }
            ChunkResolution::ConflictingObjects => Err(protocol_error(format!(
                "conflicting complete JSON argument objects for call {call_id}"
            ))),
            ChunkResolution::SingleMalformed => Ok(normalize_or_defer_arguments(call_id, raw_args)),
        }
    }

    /// 规范化已闭合的工具调用参数并输出 `ToolInputEnded` + `ResponseFinished{ToolCalls}`。
    fn emit_ended_tool_calls(&mut self, ended: Vec<(String, String)>, out: &mut Vec<ChatDelta>) {
        for (call_id, arguments_json) in ended {
            out.push(ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                provider_metadata_json: None,
            });
        }
        out.push(ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls,
        });
        // `finish_reason` 已声明本次响应流结束：即使端点没补 `[DONE]`，
        // 也不应把整轮判成 "stream ended without completion"。
        self.finished = true;
    }

    /// 输出被截断的剩余开放调用与 `ResponseFinished{TruncatedToolCalls}`（不将空串补成 `{}`）。
    fn emit_truncated_tool_calls(
        &mut self,
        ended: Vec<(String, String)>,
        out: &mut Vec<ChatDelta>,
    ) {
        for (call_id, arguments_json) in ended {
            tracing::warn!(
                target: "lx::agent::request",
                call_id = %call_id,
                args_bytes = arguments_json.len(),
                "tool call truncated by model output limit"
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
        self.finished = true;
    }
}

/// 是否真的带了**已废弃的** `delta.function_call` 调用体。
///
/// 兼容端点的占位形态比想象的多：`null`、`{}`、`{"name":"","arguments":""}`
/// （空字符串占位）、`"tool_calls": []` 等。它们都表示“本帧没有函数调用”。
/// `Value::is_some()` 对 `Value::Null` 为真，`as_str()` 对空字符串为 `Some("")`，
/// 只按“字段存在”判断会把普通对话帧误判成废弃协议，整轮失败
/// （用户实测：`你是谁` 这类纯聊天也失败）。
///
/// 只有 `name` 或 `arguments` 是**非空字符串**时，才算旧式函数调用体。
fn has_deprecated_function_call(delta: &Value) -> bool {
    let Some(call) = delta.get("function_call").and_then(Value::as_object) else {
        return false;
    };
    ["name", "arguments"].iter().any(|key| {
        call.get(*key)
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    })
}

/// 是否为纯占位的 `tool_calls` 条目（无 index/id/name/arguments 任何有效值）。
///
/// 部分兼容网关在没有工具调用时也会回 `"tool_calls":[{}]` 或
/// `{"id":"","function":{"name":"","arguments":""}}` 之类的空壳，不能据此报协议错误。
fn is_placeholder_tool_call(call: &Value) -> bool {
    let non_empty_string = |value: Option<&Value>| {
        value
            .and_then(Value::as_str)
            .is_some_and(|value| !value.is_empty())
    };
    if call.get("index").and_then(Value::as_u64).is_some() {
        return false;
    }
    let function = call.get("function");
    !non_empty_string(call.get("id"))
        && !non_empty_string(function.and_then(|function| function.get("name")))
        && !non_empty_string(function.and_then(|function| function.get("arguments")))
}

/// 闭合阶段对跨分片完整对象序列的核对结论。
enum ChunkResolution {
    /// 语义等价重发或单调字段扩展快照：采用最后一个完整对象。
    Resolved(String),
    /// 存在覆盖旧值、删除旧键或两个相互冲突的独立完整对象：报协议错误。
    ConflictingObjects,
    /// 非多对象冲突（单个畸形 JSON）：交由下游 `malformed_error` 零 IO 自纠。
    SingleMalformed,
}

/// 核对同一调用在多个分片边界上收到的完整 JSON 对象序列。
fn resolve_chunk_sequence_objects(chunks: &[String]) -> ChunkResolution {
    if chunks.len() < 2 {
        return ChunkResolution::SingleMalformed;
    }
    let mut parsed_objects: Vec<(serde_json::Map<String, Value>, String)> = Vec::new();
    let all_individual_objects = chunks.iter().all(|chunk| {
        let trimmed = chunk.trim();
        match serde_json::from_str::<Value>(trimmed) {
            Ok(Value::Object(map)) => {
                parsed_objects.push((map, trimmed.to_string()));
                true
            }
            _ => false,
        }
    });
    if !all_individual_objects {
        parsed_objects.clear();
        let joined: String = chunks.iter().map(String::as_str).collect();
        let iter = serde_json::Deserializer::from_str(joined.trim()).into_iter::<Value>();
        for item in iter {
            match item {
                Ok(Value::Object(map)) => {
                    if let Ok(serialized) = serde_json::to_string(&Value::Object(map.clone())) {
                        parsed_objects.push((map, serialized));
                    } else {
                        return ChunkResolution::SingleMalformed;
                    }
                }
                _ => return ChunkResolution::SingleMalformed,
            }
        }
        if parsed_objects.len() < 2 {
            return ChunkResolution::SingleMalformed;
        }
    }
    // 检查相邻对象是否满足：语义等价（允许键序不同）或严格单调字段扩展（保留全部旧键旧值、仅新增键）。
    for pair in parsed_objects.windows(2) {
        let (prev, _) = &pair[0];
        let (next, _) = &pair[1];
        let monotonic_or_equal = prev.iter().all(|(k, v)| next.get(k) == Some(v));
        if !monotonic_or_equal {
            return ChunkResolution::ConflictingObjects;
        }
    }
    parsed_objects
        .last()
        .map(|(_, raw)| ChunkResolution::Resolved(raw.clone()))
        .unwrap_or(ChunkResolution::SingleMalformed)
}

/// 截断错误码（不含完整响应体）。
fn truncate_code(message: &str) -> String {
    let single: String = message
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    single.chars().take(120).collect()
}

#[cfg(test)]
mod tests;
