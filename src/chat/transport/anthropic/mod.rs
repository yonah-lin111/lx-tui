//! Anthropic Messages API 适配。
//!
//! `POST /v1/messages`，协议 header（`x-api-key` + `anthropic-version`），
//! `max_tokens` 必填；thinking 经 `content_block_delta.thinking_delta` 独立 part，
//! `signature_delta` 以 `content_block_index` 绑定对应 thinking part 元数据
//! （即使该帧无文本也必须更新）；完成判定 `message_stop`。
//!
//! 工具化字段（来源：Claude Messages API 流式事件与 tool use 文档）：
//! - 请求 `tools: [{"name","description","input_schema"}]`，系统指令走顶层 `system`；
//! - `content_block_start` 且 `content_block.type=="tool_use"` →
//!   `ToolInputStarted{call_id: block.id, name: block.name, ordinal: index}`；
//! - `content_block_delta` 且 `delta.type=="input_json_delta"` →
//!   `ToolInputDelta{chunk: delta.partial_json}`（按 `index` 绑定，不与其他 block 混淆）；
//! - `content_block_stop` → `ToolInputEnded`；
//! - `message_delta.delta.stop_reason=="tool_use"` → `ResponseFinished{ToolCalls}`，
//!   `"end_turn"` → `ResponseFinished{Final}`；
//! - `message_stop` → `Finished{Complete}`；
//! - thinking block 结束时发 `ReasoningEnded{item_id: index}`；
//! - 续传：assistant `tool_use` block 与 user `tool_result` block 相邻，`is_error` 透传。

use serde_json::{Value, json};

use super::super::transport::tools::{
    HistoryBlock, ToolCallBuffer, anthropic_tools, arguments_string, history_blocks,
    normalize_or_defer_arguments, protocol_error,
};
use super::{StreamDecoder, TransportRequest, join_url, json_i64, json_str, reasoning_delta};
use crate::chat::events::{ChatDelta, ChatRequest, ModelStepStop, PartDelta, PartKind, StopReason};

/// Anthropic API 基础 URL。
const ANTHROPIC_BASE: &str = "https://api.anthropic.com";
/// 协议版本 header。
const API_VERSION: &str = "2023-06-01";
/// 默认输出上限（协议必填）。
const DEFAULT_MAX_TOKENS: i64 = 8192;

/// 构造 Messages 请求。
pub fn build(
    base_url: &str,
    api_key: Option<&str>,
    request: &ChatRequest,
) -> Result<TransportRequest, String> {
    let key = api_key.ok_or("missing api key")?;
    let base = if base_url.is_empty() {
        ANTHROPIC_BASE
    } else {
        base_url
    };
    let url = join_url(base, "v1/messages");
    let messages = messages_of(request)?;
    // 系统指令：只有首段进顶层 `system`。多 text block 会被代理拼回一条再判长度，
    // 超过 2000 码元整条替换（实测），因此其余规则合并成一条前置 user 消息
    //（见 [`super::SystemPromptParts`]）。
    let parts = super::SystemPromptParts::split(&request.resolve_system_prompt());
    let has_tail_instructions = parts.tail_message().is_some();
    let mut messages = messages;
    if let Some(tail) = parts.tail_message() {
        messages.insert(0, json!({"role": "user", "content": tail}));
    }
    let unsigned_tool_history = messages_have_unsigned_assistant_tool_use(&messages);
    let mut body = json!({
        "model": request.model.model,
        "system": parts.head,
        "messages": messages,
        "max_tokens": DEFAULT_MAX_TOKENS,
        "stream": true,
    });
    // 摘要请求不声明工具（无工具就无从发起调用）。
    let tool_decls = request.declared_tools();
    if !tool_decls.is_empty() {
        body["tools"] = anthropic_tools(&tool_decls);
    }
    if let Some(params) = &request.variant_params {
        if let Some(thinking) = params.get("thinking").filter(|value| value.is_object()) {
            body["thinking"] = thinking.clone();
            if let Some(budget) = thinking.get("budget_tokens").and_then(Value::as_i64)
                && budget >= DEFAULT_MAX_TOKENS
            {
                body["max_tokens"] = json!(budget.saturating_add(1024));
            }
        }
        // thinking 预算：thinkingBudget（token 数）映射为协议 thinking 结构。
        if let Some(budget) = params.get("thinkingBudget").and_then(Value::as_i64) {
            let clamped = budget.max(1024);
            body["thinking"] = json!({"type": "enabled", "budget_tokens": clamped});
            // 有预算时 max_tokens 必须大于预算（协议约束）。
            if clamped >= DEFAULT_MAX_TOKENS {
                body["max_tokens"] = json!(clamped.saturating_add(1024));
            }
        }
        if let Some(effort) = params
            .get("effort")
            .or_else(|| params.get("reasoningEffort"))
            .and_then(Value::as_str)
            .filter(|effort| !effort.is_empty())
        {
            if effort == "none" {
                body["thinking"] = json!({"type": "disabled"});
            } else if supports_adaptive_thinking(&request.model.model) {
                // 对齐 opencode-dev（variant.ts `anthropicMessages` + anthropic-messages.ts）：
                // Claude 4.6+ / 5.x 使用 adaptive thinking（含 display: summarized）与 output_config.effort。
                body["thinking"] = json!({
                    "type": "adaptive",
                    "display": "summarized",
                });
                body["output_config"] = json!({"effort": effort});
            } else {
                // Claude 3.7/4.0/4.1/4.5 与 MiniMax / Kimi / GLM 等 Anthropic
                // 兼容端点只支持手动 thinking + budget_tokens。
                let budget = match effort {
                    "low" => 4096,
                    "medium" => 8192,
                    "high" => 16000,
                    _ => 31999,
                };
                body["thinking"] = json!({"type": "enabled", "budget_tokens": budget});
                if budget >= DEFAULT_MAX_TOKENS {
                    body["max_tokens"] = json!(budget + 1024);
                }
                if is_opus_4_5(&request.model.model) {
                    body["output_config"] = json!({"effort": effort});
                }
            }
        }
        if let Some(extra) = params.get("requestExtra").and_then(Value::as_object) {
            for (key, value) in extra {
                body[key.as_str()] = value.clone();
            }
        }
    }
    // 手动 thinking 要求 assistant tool_use 历史携带签名 thinking 块；跨厂商
    // 切换不回放 reasoning，因此工具续轮直接省略 thinking，避免 HTTP 400。
    if body
        .get("thinking")
        .and_then(|thinking| thinking.get("type"))
        .and_then(Value::as_str)
        == Some("enabled")
        && unsigned_tool_history
        && let Some(object) = body.as_object_mut()
    {
        object.remove("thinking");
    }
    // 显式断点：最多 4 个（末工具、静态系统指令、最新消息末块），只标非空 text/tool_*。
    if request.cache.explicit_breakpoints
        && !matches!(
            request.purpose,
            crate::chat::events::RequestPurpose::CompactSummary
        )
    {
        apply_cache_control(&mut body, has_tail_instructions);
    }
    let mut headers = vec![
        ("x-api-key".into(), key.to_string()),
        ("anthropic-version".into(), API_VERSION.into()),
    ];
    if body.get("thinking").is_some() || base.contains("anthropic.com") {
        headers.push((
            "anthropic-beta".into(),
            "interleaved-thinking-2025-05-14".into(),
        ));
    }
    Ok(TransportRequest {
        url,
        headers,
        body: serde_json::to_string(&body).map_err(|error| format!("encode body: {error}"))?,
        tools_requested: request.tools_surface().is_some(),
    })
}

/// Anthropic 显式缓存断点：预算上限 4 个，跳过空文本，绝不标记 `thinking` 块。
fn apply_cache_control(body: &mut Value, has_tail_instructions: bool) {
    const CAP: usize = 4;
    let marker = json!({"type": "ephemeral"});
    let mut used = count_cache_control(body);
    if used < CAP
        && let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut)
        && let Some(last) = tools.last_mut().and_then(Value::as_object_mut)
        && !last.contains_key("cache_control")
    {
        last.insert("cache_control".into(), marker.clone());
        used += 1;
    }
    if used < CAP {
        let marked_system = if has_tail_instructions {
            body.get_mut("messages")
                .and_then(Value::as_array_mut)
                .and_then(|messages| messages.first_mut())
                .is_some_and(|first| mark_message_last_block(first, &marker))
        } else {
            mark_system_prompt(body.get_mut("system"), &marker)
        };
        if marked_system {
            used += 1;
        }
    }
    if used < CAP
        && let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut)
        && (!has_tail_instructions || messages.len() >= 2)
        && let Some(last) = messages.last_mut()
    {
        let _ = mark_message_last_block(last, &marker);
    }
}

fn count_cache_control(body: &Value) -> usize {
    let mut count = 0usize;
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        count += tools
            .iter()
            .filter(|tool| tool.get("cache_control").is_some())
            .count();
    }
    if let Some(system) = body.get("system").and_then(Value::as_array) {
        count += system
            .iter()
            .filter(|block| block.get("cache_control").is_some())
            .count();
    }
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for message in messages {
            if let Some(blocks) = message.get("content").and_then(Value::as_array) {
                count += blocks
                    .iter()
                    .filter(|block| block.get("cache_control").is_some())
                    .count();
            }
        }
    }
    count
}

fn mark_system_prompt(system: Option<&mut Value>, marker: &Value) -> bool {
    let Some(system) = system else {
        return false;
    };
    match system {
        Value::String(text) if !text.is_empty() => {
            let text = text.clone();
            *system = json!([{
                "type": "text",
                "text": text,
                "cache_control": marker,
            }]);
            true
        }
        Value::Array(blocks) => {
            for block in blocks.iter_mut().rev() {
                if block.get("type").and_then(Value::as_str) == Some("text")
                    && block
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|text| !text.is_empty())
                {
                    if block.get("cache_control").is_some() {
                        return false;
                    }
                    block["cache_control"] = marker.clone();
                    return true;
                }
            }
            false
        }
        _ => false,
    }
}

fn mark_message_last_block(message: &mut Value, marker: &Value) -> bool {
    let Some(content) = message
        .as_object_mut()
        .and_then(|object| object.get_mut("content"))
    else {
        return false;
    };
    match content {
        Value::String(text) if !text.is_empty() => {
            let text = text.clone();
            *content = json!([{
                "type": "text",
                "text": text,
                "cache_control": marker,
            }]);
            true
        }
        Value::Array(blocks) => {
            for block in blocks.iter_mut().rev() {
                let kind = block
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !matches!(kind, "text" | "tool_result" | "tool_use") {
                    continue;
                }
                if kind == "text"
                    && block
                        .get("text")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)
                {
                    continue;
                }
                if block.get("cache_control").is_some() {
                    return false;
                }
                block["cache_control"] = marker.clone();
                return true;
            }
            false
        }
        _ => false,
    }
}

/// Claude 4.6 / 4.7 / 5.x（含 Fable / Mythos）支持 `type: "adaptive"` +
/// `output_config.effort`；其余 Claude 与 Anthropic 兼容模型走手动 budget。
fn supports_adaptive_thinking(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    if !lower.contains("claude") {
        return false;
    }
    let version_5 = lower.contains("-5")
        && !lower.contains("3-5")
        && !lower.contains("4-5")
        && !lower.contains("4.5");
    lower.contains("4-6")
        || lower.contains("4.6")
        || lower.contains("4-7")
        || lower.contains("4.7")
        || version_5
        || lower.contains("fable")
        || lower.contains("mythos")
}

/// 历史中是否存在不含 thinking 块的 assistant `tool_use` 消息。
fn messages_have_unsigned_assistant_tool_use(messages: &[Value]) -> bool {
    messages.iter().any(|message| {
        if message.get("role").and_then(Value::as_str) != Some("assistant") {
            return false;
        }
        let Some(blocks) = message.get("content").and_then(Value::as_array) else {
            return false;
        };
        let has_tool_use = blocks
            .iter()
            .any(|block| block.get("type").and_then(Value::as_str) == Some("tool_use"));
        let has_thinking = blocks.iter().any(|block| {
            matches!(
                block.get("type").and_then(Value::as_str),
                Some("thinking" | "redacted_thinking")
            )
        });
        has_tool_use && !has_thinking
    })
}

fn is_opus_4_5(model_id: &str) -> bool {
    let lower = model_id.to_ascii_lowercase();
    lower.contains("opus-4-5") || lower.contains("opus-4.5") || lower.contains("4-5-opus")
}

/// 编码 `messages`：`items` 非空时把同一 assistant 的文本与 tool_use 合进一条消息的
/// content block 数组，工具结果作为紧随其后的 user 消息（tool_result block）。
fn messages_of(request: &ChatRequest) -> Result<Vec<Value>, String> {
    if request.items.is_empty() {
        return Ok(request
            .turns
            .iter()
            .map(|turn| json!({"role": turn.role, "content": turn.text}))
            .collect());
    }
    let mut messages: Vec<Value> = Vec::new();
    for block in history_blocks(&request.items)? {
        match block {
            HistoryBlock::Reasoning { .. } => continue,
            HistoryBlock::Text { role, text, .. } => {
                push_block(
                    &mut messages,
                    role.as_str(),
                    json!({"type": "text", "text": text}),
                );
            }
            HistoryBlock::UserContent { text, images } => {
                use base64::Engine;
                if !text.is_empty() {
                    push_block(&mut messages, "user", json!({"type": "text", "text": text}));
                }
                for img in images {
                    let b64 =
                        base64::engine::general_purpose::STANDARD.encode(img.bytes.as_slice());
                    push_block(
                        &mut messages,
                        "user",
                        json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": img.mime,
                                "data": b64,
                            }
                        }),
                    );
                }
            }
            HistoryBlock::ToolCall {
                call_id,
                name,
                input,
                ..
            } => {
                push_block(
                    &mut messages,
                    "assistant",
                    json!({
                        "type": "tool_use",
                        "id": call_id,
                        "name": name,
                        // tool_use.input 是 JSON 对象（与 Chat 的 arguments 字符串不同）。
                        "input": input,
                    }),
                );
            }
            HistoryBlock::ToolResult {
                call_id,
                content,
                is_error,
                images,
                ..
            } => {
                // 工具结果进 user 消息（Anthropic 只有 user/assistant 两种角色）；
                // 有图片时 content 改为 text + image 块数组。
                let content = if images.is_empty() {
                    json!(content)
                } else {
                    use base64::Engine as _;
                    let mut blocks = vec![json!({"type": "text", "text": content})];
                    blocks.extend(images.iter().map(|image| {
                        json!({
                            "type": "image",
                            "source": {
                                "type": "base64",
                                "media_type": image.mime,
                                "data": base64::engine::general_purpose::STANDARD.encode(image.bytes.as_slice()),
                            }
                        })
                    }));
                    Value::Array(blocks)
                };
                push_block(
                    &mut messages,
                    "user",
                    json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "content": content,
                        "is_error": is_error,
                    }),
                );
            }
        }
    }
    Ok(messages)
}

/// 追加一个 content block：相邻同 role 时并入同一条消息的 content 数组。
///
/// 例外：`tool_result` 消息后的普通用户文本不得并入同一条 user 消息——Anthropic
/// 要求 `tool_result` 块位于消息最前，且不能被后续自然语言盖过；新文本另起一条。
fn push_block(messages: &mut Vec<Value>, role: &str, block: Value) {
    let same_role = messages
        .last()
        .and_then(|message| message.get("role"))
        .and_then(Value::as_str)
        == Some(role);
    let is_text = block.get("type").and_then(Value::as_str) == Some("text");
    let blocked_by_tool_result =
        same_role && is_text && messages.last().is_some_and(message_has_tool_result);
    if same_role
        && !blocked_by_tool_result
        && let Some(content) = messages
            .last_mut()
            .and_then(|message| message.get_mut("content"))
            .and_then(Value::as_array_mut)
    {
        content.push(block);
        return;
    }
    messages.push(json!({"role": role, "content": [block]}));
}

/// 消息 content 数组中是否含 `tool_result` 块。
fn message_has_tool_result(message: &Value) -> bool {
    message
        .get("content")
        .and_then(Value::as_array)
        .is_some_and(|blocks| {
            blocks
                .iter()
                .any(|block| block.get("type").and_then(Value::as_str) == Some("tool_result"))
        })
}

/// Messages SSE 解码器。
#[derive(Debug, Default)]
pub struct Decoder {
    finished: bool,
    /// content_block_index -> part 顺序号（signature 绑定用）。
    block_positions: Vec<Option<usize>>,
    /// 跨帧工具参数缓冲（按 content block index 聚合；每响应独立实例）。
    calls: ToolCallBuffer,
    /// 每个 content block index 的类型与生命周期状态（开放 / 已闭合）。
    blocks: Vec<Option<BlockState>>,
    /// 本响应是否已发出 `ResponseFinished`（防重复）。
    response_finished: bool,
    /// 最近一个已闭合、等待后继 block 或允许工具的 `stop_reason` 释放的 `tool_use` 调用（对齐 V2）。
    pending_release: Option<super::ConfirmedToolCall>,
    /// 已通过协议确认边界、可立即进入调度的工具调用队列。
    pending_confirmed: Vec<super::ConfirmedToolCall>,
    /// 若本帧触发上游协议错误，记录提取的尝试级错误分类。
    stream_failure: Option<super::StreamFailure>,
    /// 本帧校验失败时保留的可信 `Usage`（由客户端单次取出落账）。
    failed_frame_usage: Option<crate::db::chat::Usage>,
}

/// `tool_use` block 的生命周期状态（显式与 `BlockKind` 分离）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ToolBlockLifecycle {
    Open,
    Closed { final_args: String },
}

/// content block 的类型与状态（只区分本解码器需要特殊处理的三种）。
#[derive(Debug, Clone, PartialEq, Eq)]
enum BlockState {
    Text,
    Thinking,
    ToolUse(ToolBlockLifecycle),
}

impl Decoder {
    /// 记录一个 content block 的 part 位置。
    fn bind_block(&mut self, index: usize, position: usize) {
        while self.block_positions.len() <= index {
            self.block_positions.push(None);
        }
        self.block_positions[index] = Some(position);
    }

    /// 记录 block 状态。
    fn bind_state(&mut self, index: usize, state: BlockState) {
        while self.blocks.len() <= index {
            self.blocks.push(None);
        }
        self.blocks[index] = Some(state);
    }

    /// 取 block 状态引用（未知时为 None）。
    fn state_at(&self, index: usize) -> Option<&BlockState> {
        self.blocks.get(index).and_then(Option::as_ref)
    }

    /// 是否存在仍处于开放状态的 `tool_use` block。
    fn has_open_tool_block(&self) -> bool {
        self.blocks.iter().any(|slot| {
            matches!(
                slot.as_ref(),
                Some(BlockState::ToolUse(ToolBlockLifecycle::Open))
            )
        })
    }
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
            "message_start" => {
                // usage（input 侧）可能随 message_start 到达。
                if let Some(usage) = value
                    .get("message")
                    .and_then(|message| message.get("usage"))
                {
                    let raw_input = json_i64(usage, "input_tokens");
                    let cache_read = json_i64(usage, "cache_read_input_tokens");
                    let cache_write = json_i64(usage, "cache_creation_input_tokens");
                    let reasoning = usage
                        .get("output_tokens_details")
                        .and_then(|details| json_i64(details, "thinking_tokens"));
                    let reported_cost_nano_usd =
                        super::extract_reported_cost_nano_usd(&value, Some(usage));
                    if raw_input.is_some()
                        || cache_read.is_some()
                        || cache_write.is_some()
                        || reasoning.is_some()
                        || reported_cost_nano_usd.is_some()
                    {
                        // Anthropic 的 input_tokens 只是未命中/未写入缓存的尾部输入；
                        // 完整 Prompt 输入 = 三者之和（对齐 OpenAI/Gemini 的 input 口径）。
                        let input =
                            if raw_input.is_some() || cache_read.is_some() || cache_write.is_some()
                            {
                                Some(
                                    raw_input
                                        .unwrap_or(0)
                                        .saturating_add(cache_read.unwrap_or(0))
                                        .saturating_add(cache_write.unwrap_or(0)),
                                )
                            } else {
                                None
                            };
                        out.push(ChatDelta::Usage(crate::db::chat::Usage {
                            input,
                            output: None,
                            cache_read,
                            cache_write,
                            reasoning,
                            reported_cost_nano_usd,
                        }));
                    }
                }
            }
            "content_block_start" => {
                let block = value.get("content_block");
                let block_type = block
                    .and_then(|block| block.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                match block_type {
                    "tool_use" => {
                        let index =
                            parse_required_block_index(&value, "content_block_start tool_use")?;
                        let call_id = block
                            .and_then(|block| block.get("id"))
                            .and_then(Value::as_str)
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| protocol_error("tool_use block without id"))?;
                        let name = block
                            .and_then(|block| block.get("name"))
                            .and_then(Value::as_str)
                            .filter(|name| !name.is_empty())
                            .ok_or_else(|| protocol_error("tool_use block without name"))?;
                        if matches!(
                            self.state_at(index),
                            Some(BlockState::ToolUse(ToolBlockLifecycle::Closed { .. }))
                        ) {
                            return Err(protocol_error(format!(
                                "content_block_start reused already closed tool_use index {index}"
                            )));
                        }
                        self.calls.identify(index, call_id, name)?;
                        // 后继有效 block 开始时，释放上一个已闭合待确认的 tool_use 调用。
                        if let Some(prev) = self.pending_release.take() {
                            self.pending_confirmed.push(prev);
                        }
                        self.bind_state(index, BlockState::ToolUse(ToolBlockLifecycle::Open));
                        self.bind_block(index, index);
                        if let Some((call_id, name)) = self.calls.take_start(index) {
                            out.push(ChatDelta::ToolInputStarted {
                                call_id,
                                name,
                                ordinal: index,
                            });
                        }
                        // 部分 block 直接在 start 里给完整 input（非流式参数）。
                        if let Some(input) = block.and_then(|block| block.get("input"))
                            && input.as_object().is_some_and(|object| !object.is_empty())
                        {
                            let serialized = arguments_string(input)?;
                            self.calls.push_delta(index, &serialized)?;
                            self.flush_delta(index, &mut out);
                        }
                    }
                    "thinking" => {
                        if let Some(prev) = self.pending_release.take() {
                            self.pending_confirmed.push(prev);
                        }
                        let raw_index = json_i64(&value, "index");
                        let index = raw_index.unwrap_or(0).max(0) as usize;
                        if !(raw_index.is_none()
                            && matches!(self.state_at(0), Some(BlockState::ToolUse(_))))
                        {
                            self.bind_state(index, BlockState::Thinking);
                            self.bind_block(index, index);
                        }
                        if let Some(thinking) = block.and_then(|block| json_str(block, "thinking"))
                        {
                            out.push(reasoning_delta(thinking));
                        }
                        if let Some(signature) =
                            block.and_then(|block| json_str(block, "signature"))
                        {
                            out.push(ChatDelta::Part(PartDelta {
                                kind: PartKind::Reasoning,
                                text: String::new(),
                                metadata: Some(json!({
                                    "signature": signature,
                                    "blockIndex": index,
                                })),
                            }));
                        }
                    }
                    "redacted_thinking" => {
                        if let Some(prev) = self.pending_release.take() {
                            self.pending_confirmed.push(prev);
                        }
                        let raw_index = json_i64(&value, "index");
                        let index = raw_index.unwrap_or(0).max(0) as usize;
                        if !(raw_index.is_none()
                            && matches!(self.state_at(0), Some(BlockState::ToolUse(_))))
                        {
                            self.bind_state(index, BlockState::Thinking);
                            self.bind_block(index, index);
                        }
                        if let Some(data) = block.and_then(|block| json_str(block, "data")) {
                            out.push(ChatDelta::Part(PartDelta {
                                kind: PartKind::Reasoning,
                                text: String::new(),
                                metadata: Some(json!({
                                    "redactedData": data,
                                    "blockIndex": index,
                                })),
                            }));
                        }
                    }
                    // 供应商托管工具（如服务端 web 搜索）不得当成本地文件工具执行。
                    "server_tool_use" | "web_search_tool_result" | "code_execution_tool_result" => {
                        return Err(protocol_error(format!(
                            "hosted tool block is not supported locally: {block_type}"
                        )));
                    }
                    _ => {
                        if let Some(prev) = self.pending_release.take() {
                            self.pending_confirmed.push(prev);
                        }
                        let raw_index = json_i64(&value, "index");
                        let index = raw_index.unwrap_or(0).max(0) as usize;
                        if !(raw_index.is_none()
                            && matches!(self.state_at(0), Some(BlockState::ToolUse(_))))
                        {
                            self.bind_state(index, BlockState::Text);
                            self.bind_block(index, index);
                        }
                    }
                }
            }
            "content_block_delta" => {
                if let Some(delta) = value.get("delta") {
                    let delta_type = delta.get("type").and_then(Value::as_str).unwrap_or("");
                    match delta_type {
                        "text_delta" => {
                            if let Some(text) = json_str(delta, "text") {
                                // 原生结构化思考协议：正文不经过 TagSplitter，避免字面量 `<think>` 误切。
                                out.push(ChatDelta::Part(PartDelta {
                                    kind: PartKind::Text,
                                    text: text.into(),
                                    metadata: None,
                                }));
                            }
                        }
                        "thinking_delta" => {
                            if let Some(thinking) = json_str(delta, "thinking") {
                                out.push(reasoning_delta(thinking));
                            }
                        }
                        "signature_delta" => {
                            let index = json_i64(&value, "index").unwrap_or(0).max(0) as usize;
                            // 签名绑定到对应 thinking part 元数据；无文本帧也生效。
                            if let Some(signature) = json_str(delta, "signature") {
                                out.push(ChatDelta::Part(PartDelta {
                                    kind: PartKind::Reasoning,
                                    text: String::new(),
                                    metadata: Some(json!({
                                        "signature": signature,
                                        "blockIndex": index,
                                    })),
                                }));
                            }
                        }
                        "input_json_delta" => {
                            // 工具输入增量：必须有合法非负整数 index，绝不折叠到 0。
                            let index = parse_required_block_index(&value, "input_json_delta")?;
                            let partial = delta
                                .get("partial_json")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            match self.state_at(index) {
                                Some(BlockState::ToolUse(ToolBlockLifecycle::Open)) => {
                                    self.calls.push_delta(index, partial)?;
                                    self.flush_delta(index, &mut out);
                                }
                                Some(BlockState::ToolUse(ToolBlockLifecycle::Closed {
                                    final_args,
                                })) => {
                                    if partial.is_empty()
                                        || args_semantically_equal(final_args, partial)
                                    {
                                        return Ok(out);
                                    }
                                    return Err(protocol_error(format!(
                                        "late conflicting input_json_delta on closed tool_use block {index}"
                                    )));
                                }
                                _ => {
                                    return Err(protocol_error(format!(
                                        "input_json_delta on non tool_use block {index}"
                                    )));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            "content_block_stop" => {
                let parsed_index = parse_optional_block_index(&value)?;
                let index = match parsed_index {
                    Some(idx) => idx,
                    None if self.has_open_tool_block() => {
                        return Err(protocol_error(
                            "content_block_stop without index while tool_use block is open",
                        ));
                    }
                    None => 0,
                };
                match self.state_at(index) {
                    Some(BlockState::ToolUse(ToolBlockLifecycle::Open)) => {
                        let name = self.calls.name_at(index).map(str::to_string);
                        if let Some((call_id, arguments_json)) = self.calls.end(index) {
                            let arguments_json =
                                normalize_or_defer_arguments(&call_id, arguments_json);
                            self.bind_state(
                                index,
                                BlockState::ToolUse(ToolBlockLifecycle::Closed {
                                    final_args: arguments_json.clone(),
                                }),
                            );
                            if let Some(prev) = self.pending_release.take() {
                                self.pending_confirmed.push(prev);
                            }
                            if let Some(name) = name {
                                self.pending_release = Some(super::ConfirmedToolCall {
                                    call_id: call_id.clone(),
                                    name,
                                    ordinal: index,
                                    arguments_json: arguments_json.clone(),
                                    provider_metadata_json: None,
                                });
                            }
                            out.push(ChatDelta::ToolInputEnded {
                                call_id,
                                arguments_json,
                                provider_metadata_json: None,
                            });
                        }
                    }
                    Some(BlockState::ToolUse(ToolBlockLifecycle::Closed { .. })) => {
                        // 重复 content_block_stop 幂等。
                    }
                    Some(BlockState::Thinking) => {
                        // thinking block 结束：显式关闭对应思考块（item_id = block index）。
                        out.push(ChatDelta::ReasoningEnded {
                            item_id: Some(index.to_string()),
                        });
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                // 结束原因与 output usage。
                let mut frame_usage = None;
                if let Some(usage) = value.get("usage") {
                    let output = json_i64(usage, "output_tokens");
                    let reasoning = usage
                        .get("output_tokens_details")
                        .and_then(|details| json_i64(details, "thinking_tokens"));
                    let reported_cost_nano_usd =
                        super::extract_reported_cost_nano_usd(&value, Some(usage));
                    if output.is_some() || reasoning.is_some() || reported_cost_nano_usd.is_some() {
                        let parsed = crate::db::chat::Usage {
                            input: None,
                            output,
                            cache_read: None,
                            cache_write: None,
                            reasoning,
                            reported_cost_nano_usd,
                        };
                        frame_usage = Some(parsed);
                        out.push(ChatDelta::Usage(parsed));
                    }
                }
                if let Some(reason) = value
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .and_then(Value::as_str)
                    .filter(|reason| !reason.is_empty())
                {
                    tracing::trace!(target: "lx::chat", stop_reason = reason, "tool response stop");
                    match self.finish_response(reason) {
                        Ok(deltas) => out.extend(deltas),
                        Err(err) => {
                            self.failed_frame_usage = frame_usage;
                            return Err(err);
                        }
                    }
                }
            }
            "message_stop" => {
                if self.calls.has_open() {
                    return Err(protocol_error("message_stop with unclosed tool_use block"));
                }
                if !self.response_finished && self.pending_release.is_some() {
                    return Err(protocol_error(
                        "message_stop without message_delta while tool_use block is pending release",
                    ));
                }
                self.finished = true;
                out.push(ChatDelta::Finished {
                    reason: StopReason::Complete,
                });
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
            "ping" | "message_start_ignored" => {}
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
    /// 把缓冲里尚未发出的参数片段作为 `ToolInputDelta` 推出。
    fn flush_delta(&mut self, index: usize, out: &mut Vec<ChatDelta>) {
        let chunk = self.calls.take_emittable(index);
        if chunk.is_empty() {
            return;
        }
        if let Some(call_id) = self.calls.call_id_at(index) {
            out.push(ChatDelta::ToolInputDelta {
                call_id: call_id.to_string(),
                chunk,
            });
        }
    }

    /// `message_delta.stop_reason`：工具阶段和正常完成分开。
    fn finish_response(&mut self, reason: &str) -> Result<Vec<ChatDelta>, String> {
        let mut out = Vec::new();
        if self.response_finished {
            return Ok(out);
        }
        let stop = match reason {
            "tool_use" => ModelStepStop::ToolCalls,
            "max_tokens" if self.calls.has_calls() => {
                // `max_tokens` 在工具调用阶段打断输出：闭合剩余开放块（不补 `{}`）
                // 并声明 `TruncatedToolCalls`，交由 `agent_loop` 零 IO 结算失败。
                for (call_id, arguments_json) in self.calls.end_all_open_truncated()? {
                    tracing::warn!(
                        target: "lx::agent::request",
                        call_id = %call_id,
                        args_bytes = arguments_json.len(),
                        "tool call truncated by anthropic max_tokens"
                    );
                    out.push(ChatDelta::ToolInputEnded {
                        call_id,
                        arguments_json,
                        provider_metadata_json: None,
                    });
                }
                ModelStepStop::TruncatedToolCalls
            }
            "end_turn" | "stop_sequence" | "max_tokens" | "pause_turn" => ModelStepStop::Final,
            other => {
                return Err(protocol_error(format!("unknown stop_reason: {other}")));
            }
        };
        if stop == ModelStepStop::ToolCalls && self.calls.has_open() {
            // 工具阶段仍有未闭合 block：参数不完整，不得执行。
            self.pending_release = None;
            return Err(protocol_error(
                "stop_reason=tool_use with unclosed tool_use block",
            ));
        }
        if stop == ModelStepStop::ToolCalls {
            if let Some(last) = self.pending_release.take() {
                self.pending_confirmed.push(last);
            }
        } else {
            // `max_tokens` / `pause_turn` / `end_turn` / `stop_sequence` 不放行尾项工具调用。
            self.pending_release = None;
        }
        out.push(ChatDelta::ResponseFinished { stop });
        self.response_finished = true;
        Ok(out)
    }
}

/// 解析工具事件必填的非负整数 block index；缺失、负数、字符串或浮点数一律报协议错误。
fn parse_required_block_index(value: &Value, context: &str) -> Result<usize, String> {
    value
        .get("index")
        .and_then(Value::as_u64)
        .map(|idx| idx as usize)
        .ok_or_else(|| protocol_error(format!("{context} missing valid non-negative index")))
}

/// 解析可选的非负整数 block index：缺失或 `null` 返回 `Ok(None)`，非法类型或负数报错。
fn parse_optional_block_index(value: &Value) -> Result<Option<usize>, String> {
    let Some(raw) = value.get("index") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    raw.as_u64()
        .map(|idx| Some(idx as usize))
        .ok_or_else(|| protocol_error("invalid content_block_stop index"))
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
