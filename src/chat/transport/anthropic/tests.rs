//! Anthropic Messages 适配测试：请求形状（tools/system/历史）、签名绑定、工具事件序列。

use serde_json::{Value, json};

use super::*;
use crate::chat::events::{
    ChatDelta, ChatRequest, ChatTurn, MAX_TOOL_ARGUMENTS_BYTES, ModelItem, ModelStepStop, PartKind,
    StopReason, TOOL_ARGUMENTS_TOO_LARGE_CODE,
};
use crate::chat::transport::tools::{TOOL_INPUT_TRUNCATED_CODE, TOOL_PROTOCOL_ERROR_CODE};

fn request() -> ChatRequest {
    ChatRequest {
        turns: vec![ChatTurn {
            role: "user".into(),
            text: "你好".into(),
            reasoning_metadata: None,
        }],
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "anthropic".into(),
            model: "claude".into(),
            variant: None,
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::Chat,
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    }
}

/// 前置系统规则段的数量（`role=user` 且内容是 `<system-instructions>` 包裹）。
fn system_rule_prefix(body: &Value) -> usize {
    body["messages"]
        .as_array()
        .map(|messages| {
            messages
                .iter()
                .take_while(|message| {
                    message["role"] == "user"
                        && message["content"]
                            .as_str()
                            .or_else(|| message["content"][0]["text"].as_str())
                            .is_some_and(|text| text.starts_with("<system-instructions>"))
                })
                .count()
        })
        .unwrap_or(0)
}

/// 带工具调用的结构化历史（一次成功、一次失败结果）。
fn tool_request() -> ChatRequest {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读 src/main.rs".into()),
        ModelItem::AssistantText("先读一下".into()),
        ModelItem::AssistantToolCall {
            call_id: "toolu_a".into(),
            name: "read".into(),
            input: json!({"path": "src/main.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "toolu_a".into(),
            content: "1: fn main() {}".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::AssistantToolCall {
            call_id: "toolu_b".into(),
            name: "write".into(),
            input: json!({"path": "out.rs", "content": ""}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "toolu_b".into(),
            content: "permission_denied".into(),
            is_error: true,
            images: Vec::new(),
        },
    ];
    req
}

fn body_of(req: &ChatRequest) -> Value {
    let built = super::build("https://api.example.com", Some("key"), req).expect("build ok");
    serde_json::from_str(&built.body).expect("json")
}

fn decode_frames(decoder: &mut dyn super::super::StreamDecoder, frames: &[&str]) -> Vec<ChatDelta> {
    let mut out = Vec::new();
    for frame in frames {
        out.extend(decoder.decode_frame(frame).expect("frame decodes"));
    }
    out.extend(decoder.finish());
    out
}

fn decode_all(decoder: &mut dyn super::super::StreamDecoder, frames: &[&str]) -> Vec<ChatDelta> {
    let mut out = decode_frames(decoder, frames);
    if !out
        .iter()
        .any(|delta| matches!(delta, ChatDelta::Finished { .. }))
    {
        out.push(ChatDelta::Finished {
            reason: if decoder.has_completion() {
                StopReason::Complete
            } else {
                StopReason::Failed {
                    code: "stream ended without completion".into(),
                }
            },
        });
    }
    out
}

/// 把 delta 收敛成便于断言的紧凑形式（只保留工具/思考结束/响应终态）。
fn trace(deltas: &[ChatDelta]) -> Vec<String> {
    deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputStarted {
                call_id,
                name,
                ordinal,
            } => Some(format!("started:{call_id}:{name}:{ordinal}")),
            ChatDelta::ToolInputDelta { call_id, chunk } => {
                Some(format!("delta:{call_id}:{chunk}"))
            }
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                ..
            } => Some(format!("ended:{call_id}:{arguments_json}")),
            ChatDelta::ReasoningEnded { item_id } => Some(format!("reasoning-ended:{item_id:?}")),
            ChatDelta::ResponseFinished { stop } => Some(format!("response:{stop:?}")),
            ChatDelta::Finished { reason } => Some(format!("finished:{}", reason.as_str())),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- 请求编码

#[test]
fn body_has_max_tokens_messages_and_protocol_headers() {
    let secret = "sk-anthropic-test-secret";
    let built =
        super::build("https://api.example.com", Some(secret), &request()).expect("build ok");
    assert_eq!(built.url, "https://api.example.com/v1/messages");
    let body: Value = serde_json::from_str(&built.body).expect("json");
    assert!(body.get("max_tokens").is_some(), "max_tokens 必填");
    assert!(body.get("messages").is_some());
    assert_eq!(body["stream"], true);
    // 协议 header：x-api-key（不是 Bearer）+ anthropic-version。
    let headers: Vec<String> = built
        .headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    assert!(
        headers
            .iter()
            .any(|header| header.eq_ignore_ascii_case(&format!("x-api-key: {secret}")))
    );
    assert!(
        headers
            .iter()
            .any(|header| header.eq_ignore_ascii_case("anthropic-version: 2023-06-01"))
    );
    // Key 不进 URL/body。
    assert!(!built.url.contains(secret));
    assert!(!built.body.contains(secret));
}

/// 纯文本回退：去掉前置的规则段后，messages 与旧行为逐字一致。
#[test]
fn plain_text_history_is_unchanged() {
    let body = body_of(&request());
    let messages = body["messages"].as_array().expect("messages");
    // 首段之外的系统规则合并成一条 `user` 消息前置（见 `SystemPromptParts`），先跳过它。
    let prefix = system_rule_prefix(&body);
    assert_eq!(
        &messages[prefix..],
        &[json!({"role": "user", "content": "你好"})],
        "真实历史必须与旧行为逐字一致"
    );
    // 系统指令只有首段：顶层 system 是字符串；其余规则合并成一条前置 user 消息。
    let parts =
        crate::chat::transport::SystemPromptParts::split(&crate::chat::prompt::system_prompt());
    assert_eq!(body["system"], json!(parts.head));
    assert_eq!(prefix, 1, "其余规则只发一条前置消息");
    assert!(parts.tail_message().is_some());
}

/// `tools` 用 `input_schema` 承载四工具 schema。
#[test]
fn tools_use_input_schema() {
    let body = body_of(&request());
    let tools = body["tools"].as_array().expect("tools array");
    let specs = crate::chat::tools::tools_for(crate::chat::agent::ToolSurface::Main);
    assert_eq!(tools.len(), specs.len());
    for (wire, spec) in tools.iter().zip(specs) {
        assert_eq!(wire["name"], spec.name);
        assert_eq!(wire["description"], spec.description);
        assert_eq!(wire["input_schema"], spec.parameters());
    }
}

/// 结构化历史：assistant 的文本与 tool_use 合进同一条消息；tool_result 进下一条 user。
#[test]
fn tool_history_encodes_tool_use_and_tool_result_blocks() {
    let body = body_of(&tool_request());
    let messages = body["messages"].as_array().expect("messages");
    // 跳过前置的系统规则段：真实历史从第一条用户消息开始。
    let base = system_rule_prefix(&body);
    // user → assistant(text+tool_use_a) → user(tool_result_a) → assistant(tool_use_b) → user(tool_result_b)
    assert_eq!(messages.len() - base, 5, "call 与 result 必须成对相邻");
    // 第 1 条：user 文本。
    assert_eq!(messages[base]["role"], "user");
    assert_eq!(messages[base]["content"][0]["text"], "读 src/main.rs");
    // 第 2 条：assistant 的 text 与 tool_use 合进同一条消息的 content 数组。
    assert_eq!(messages[base + 1]["role"], "assistant");
    let blocks = messages[base + 1]["content"].as_array().expect("blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["type"], "text");
    assert_eq!(blocks[0]["text"], "先读一下");
    assert_eq!(blocks[1]["type"], "tool_use");
    assert_eq!(blocks[1]["id"], "toolu_a");
    assert_eq!(blocks[1]["name"], "read");
    // tool_use.input 是 JSON 对象（不是字符串）。
    assert_eq!(blocks[1]["input"], json!({"path": "src/main.rs"}));
    // 第 3 条：紧邻的 user tool_result（成功）。
    assert_eq!(messages[base + 2]["role"], "user");
    let results = messages[base + 2]["content"].as_array().expect("results");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["type"], "tool_result");
    assert_eq!(results[0]["tool_use_id"], "toolu_a");
    assert_eq!(results[0]["content"], "1: fn main() {}");
    assert_eq!(results[0]["is_error"], json!(false));
    // 第 4/5 条：第二次调用与失败结果（is_error 透传）。
    assert_eq!(messages[base + 3]["role"], "assistant");
    assert_eq!(messages[base + 3]["content"][0]["type"], "tool_use");
    assert_eq!(
        messages[base + 3]["content"][0]["input"],
        json!({"path": "out.rs", "content": ""})
    );
    assert_eq!(messages[base + 4]["role"], "user");
    assert_eq!(messages[base + 4]["content"][0]["tool_use_id"], "toolu_b");
    assert_eq!(messages[base + 4]["content"][0]["is_error"], json!(true));
    assert_eq!(
        messages[base + 4]["content"][0]["content"],
        "permission_denied"
    );
}

/// `tool_result` 之后的用户文本必须另起一条 user 消息，不得并入含结果的块数组。
#[test]
fn user_text_after_tool_result_starts_new_user_message() {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读 src/main.rs".into()),
        ModelItem::AssistantToolCall {
            call_id: "toolu_a".into(),
            name: "read".into(),
            input: json!({"path": "src/main.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "toolu_a".into(),
            content: "1: fn main() {}".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::UserText("继续".into()),
    ];
    let body = body_of(&req);
    let messages = body["messages"].as_array().expect("messages");
    let base = system_rule_prefix(&body);
    assert_eq!(messages.len() - base, 4);
    let result_message = &messages[base + 2];
    assert_eq!(result_message["role"], "user");
    assert_eq!(
        result_message["content"].as_array().expect("blocks").len(),
        1
    );
    assert_eq!(result_message["content"][0]["type"], "tool_result");
    let text_message = &messages[base + 3];
    assert_eq!(text_message["role"], "user");
    assert_eq!(text_message["content"][0]["type"], "text");
    assert_eq!(text_message["content"][0]["text"], "继续");
}

/// 多个连续 `tool_result` 仍合并在同一条 user 消息内。
#[test]
fn consecutive_tool_results_stay_in_one_user_message() {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读两个文件".into()),
        ModelItem::AssistantToolCall {
            call_id: "toolu_a".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::AssistantToolCall {
            call_id: "toolu_b".into(),
            name: "read".into(),
            input: json!({"path": "b.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "toolu_a".into(),
            content: "a".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::ToolResult {
            call_id: "toolu_b".into(),
            content: "b".into(),
            is_error: false,
            images: Vec::new(),
        },
    ];
    let body = body_of(&req);
    let messages = body["messages"].as_array().expect("messages");
    let base = system_rule_prefix(&body);
    let results = messages[base + 2]["content"].as_array().expect("results");
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["tool_use_id"], "toolu_a");
    assert_eq!(results[1]["tool_use_id"], "toolu_b");
}

#[test]
fn thinking_budget_maps_to_thinking_structure() {
    let mut req = request();
    req.variant_params = Some(json!({"thinkingBudget": 4096}));
    let body = body_of(&req);
    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["thinking"]["budget_tokens"], 4096);
    assert!(body["max_tokens"].as_i64().unwrap_or(0) > 4096);
}

#[test]
fn effort_maps_to_adaptive_thinking_and_output_config() {
    let mut req = request();
    req.model.model = "claude-sonnet-4-6".into();
    req.variant_params = Some(json!({"effort": "high"}));
    let body = body_of(&req);
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["thinking"]["display"], "summarized");
    assert_eq!(body["output_config"]["effort"], "high");

    req.model.model = "claude-sonnet-4-5".into();
    req.variant_params = Some(json!({"effort": "high"}));
    let body = body_of(&req);
    assert_eq!(body["thinking"]["type"], "enabled");
    assert_eq!(body["thinking"]["budget_tokens"], 16000);
    assert!(body["max_tokens"].as_i64().unwrap_or(0) > 16000);
}

#[test]
fn manual_thinking_is_omitted_for_unsigned_tool_continuation() {
    let mut req = tool_request();
    req.model.model = "claude-sonnet-4-5".into();
    req.variant_params = Some(json!({"effort": "high"}));
    let body = body_of(&req);
    assert!(
        body.get("thinking").is_none(),
        "无签名 thinking 的 tool_use 历史不得继续发送手动 thinking"
    );

    req.model.model = "claude-sonnet-4-6".into();
    let body = body_of(&req);
    assert_eq!(body["thinking"]["type"], "adaptive");
    assert_eq!(body["thinking"]["display"], "summarized");
    assert_eq!(body["output_config"]["effort"], "high");
}

// ---------------------------------------------------------------- 解码：thinking

#[test]
fn thinking_and_signature_deltas_bound_to_part_metadata() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":50}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"想法"}}"#,
            // 独立帧的 signature_delta：无文本也必须绑定到对应 thinking part。
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig-9"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"回复"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    // 签名 delta：kind=reasoning、text 空、metadata 带 signature 与 blockIndex。
    let signature = deltas
        .iter()
        .find_map(|delta| match delta {
            ChatDelta::Part(part) if part.metadata.is_some() => Some(part),
            _ => None,
        })
        .expect("signature delta exists");
    assert_eq!(signature.kind, PartKind::Reasoning);
    assert_eq!(signature.text, "", "空文本帧不生成正文");
    assert_eq!(
        signature
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.get("signature"))
            .and_then(Value::as_str),
        Some("sig-9")
    );
    // thinking 文本与正文分离。
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Part(part) if part.kind == PartKind::Reasoning && part.text == "想法"
    )));
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Part(part) if part.kind == PartKind::Text && part.text == "回复"
    )));
    // thinking block 结束时明确发出 ReasoningEnded（item_id = block index）。
    assert!(deltas.contains(&ChatDelta::ReasoningEnded {
        item_id: Some("0".into())
    }));
    // 正常完成：ResponseFinished{Final} + 一个 Finished。
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::Final
    }));
    assert_eq!(
        deltas.last(),
        Some(&ChatDelta::Finished {
            reason: StopReason::Complete
        })
    );
}

#[test]
fn ping_and_block_stop_are_ignored() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"ping"}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let text: String = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) if part.kind == PartKind::Text => Some(part.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "ok");
}

#[test]
fn usage_from_message_start_and_delta() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":50,"cache_read_input_tokens":7,"cache_creation_input_tokens":3}}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    // 完整 Prompt 输入 = 未缓存尾部 + 缓存读取 + 缓存写入（与 OpenAI/Gemini 口径一致）。
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Usage(usage)
            if usage.input == Some(60)
                && usage.cache_read == Some(7)
                && usage.cache_write == Some(3)
    )));
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Usage(usage) if usage.output == Some(9)
    )));
}

// ---------------------------------------------------------------- 解码：工具

/// 单工具调用：Started → Delta(s) → Ended → ResponseFinished{ToolCalls} → Finished。
#[test]
fn single_tool_use_full_sequence() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":20}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"src/main.rs\"}"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":12}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:toolu_a:read:0".to_string(),
            "delta:toolu_a:{\"path\":".to_string(),
            "delta:toolu_a:\"src/main.rs\"}".to_string(),
            "ended:toolu_a:{\"path\":\"src/main.rs\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// 同响应两个 tool_use block：按 block index 顺序、互不混淆。
#[test]
fn two_tool_use_blocks_keep_block_index_order() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_b","name":"write","input":{}}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b\",\"content\":\"x\"}"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:toolu_a:read:0".to_string(),
            "delta:toolu_a:{\"path\":\"a\"}".to_string(),
            "ended:toolu_a:{\"path\":\"a\"}".to_string(),
            "started:toolu_b:write:1".to_string(),
            "delta:toolu_b:{\"path\":\"b\",\"content\":\"x\"}".to_string(),
            "ended:toolu_b:{\"path\":\"b\",\"content\":\"x\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// 交错 block：两个 tool_use 的 `input_json_delta` 交替到达，参数不得串味。
#[test]
fn interleaved_tool_use_deltas_do_not_mix() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_b","name":"search","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"pattern\":"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"a.rs\"}"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"fn main\"}"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let ended: Vec<(String, String)> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                ..
            } => Some((call_id.clone(), arguments_json.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        ended,
        vec![
            ("toolu_a".to_string(), "{\"path\":\"a.rs\"}".to_string()),
            (
                "toolu_b".to_string(),
                "{\"pattern\":\"fn main\"}".to_string()
            ),
        ]
    );
}

/// reasoning → tool → reasoning → text 交错：思考结束按 block index 绑定。
#[test]
fn reasoning_tool_reasoning_text_interleaving() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"先想"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
            r#"{"type":"content_block_stop","index":1}"#,
            r#"{"type":"content_block_start","index":2,"content_block":{"type":"thinking"}}"#,
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"thinking_delta","thinking":"再想"}}"#,
            r#"{"type":"content_block_stop","index":2}"#,
            r#"{"type":"content_block_start","index":3,"content_block":{"type":"text"}}"#,
            r#"{"type":"content_block_delta","index":3,"delta":{"type":"text_delta","text":"正文"}}"#,
            r#"{"type":"content_block_stop","index":3}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let trace: Vec<String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) => Some(format!("part:{:?}:{}", part.kind, part.text)),
            ChatDelta::ToolInputStarted { call_id, .. } => Some(format!("started:{call_id}")),
            ChatDelta::ToolInputEnded { call_id, .. } => Some(format!("ended:{call_id}")),
            ChatDelta::ReasoningEnded { item_id } => Some(format!("reasoning-ended:{item_id:?}")),
            ChatDelta::ResponseFinished { stop } => Some(format!("response:{stop:?}")),
            ChatDelta::Finished { reason } => Some(format!("finished:{}", reason.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        trace,
        vec![
            "part:Reasoning:先想",
            "reasoning-ended:Some(\"0\")",
            "started:toolu_a",
            "ended:toolu_a",
            "part:Reasoning:再想",
            "reasoning-ended:Some(\"2\")",
            "part:Text:正文",
            "response:ToolCalls",
            "finished:complete",
        ]
    );
}

/// `content_block_start` 直接给完整 input（非流式参数）也能形成可执行调用。
#[test]
fn tool_use_with_complete_input_in_start_frame() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"write","input":{"path":"a","content":"x"}}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:toolu_a:write:0".to_string(),
            "delta:toolu_a:{\"content\":\"x\",\"path\":\"a\"}".to_string(),
            "ended:toolu_a:{\"content\":\"x\",\"path\":\"a\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// `input_json_delta` 出现在非 tool_use block 上：协议错误，不执行。
#[test]
fn input_json_delta_on_non_tool_block_is_protocol_error() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#)
        .expect("start frame");
    let error = decoder
        .decode_frame(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        )
        .expect_err("misplaced tool delta rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// 协议闭合时畸形 JSON：`content_block_stop` 不杀流，透传 `ToolInputEnded` 交由 `agent_loop` 自纠；
/// 若是双重序列化 / 代码围栏包装的合法对象则无损修复。
#[test]
fn malformed_tool_arguments_defer_on_block_stop_and_wrapped_json_normalizes() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:toolu_a:read:0".to_string(),
            "delta:toolu_a:{\"path\":".to_string(),
            "ended:toolu_a:{\"path\":".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );

    let mut wrapped = Decoder::default();
    let deltas = decode_all(
        &mut wrapped,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_b","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"{\\\"path\\\":\\\"a.rs\\\"}\""}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ToolInputEnded {
        call_id: "toolu_b".into(),
        arguments_json: r#"{"path":"a.rs"}"#.into(),
        provider_metadata_json: None,
    }));
}

/// 参数超限：立即失败，不进入结束阶段。
#[test]
fn oversized_tool_arguments_fail_with_too_large_code() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"write","input":{}}}"#,
        )
        .expect("start frame");
    let big = "x".repeat(MAX_TOOL_ARGUMENTS_BYTES + 1);
    let frame = format!(
        r#"{{"type":"content_block_delta","index":0,"delta":{{"type":"input_json_delta","partial_json":"{big}"}}}}"#
    );
    let error = decoder
        .decode_frame(&frame)
        .expect_err("too large rejected");
    assert_eq!(error, TOOL_ARGUMENTS_TOO_LARGE_CODE);
}

/// `stop_reason=tool_use` 但 block 未闭合：协议错误，不执行。
#[test]
fn tool_use_stop_with_open_block_is_protocol_error() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
        )
        .expect("start frame");
    decoder
        .decode_frame(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        )
        .expect("delta frame");
    let error = decoder
        .decode_frame(r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#)
        .expect_err("unclosed block rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// 同 call ID 出现在另一个 block index：协议错误。
#[test]
fn duplicate_call_id_across_blocks_is_protocol_error() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
        )
        .expect("first block");
    let error = decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
        )
        .expect_err("duplicate id rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// `message_stop` 时仍有未闭合工具：协议错误（client 也会用 `has_open_tool_input` 兜底）。
#[test]
fn message_stop_with_open_tool_use_is_protocol_error() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_a","name":"read","input":{}}}"#,
        )
        .expect("start frame");
    assert!(decoder.has_open_tool_input());
    let error = decoder
        .decode_frame(r#"{"type":"message_stop"}"#)
        .expect_err("open block rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
    assert_eq!(TOOL_INPUT_TRUNCATED_CODE, "tool input truncated");
}

/// 未知 stop_reason：明确协议错误。
#[test]
fn unknown_stop_reason_is_protocol_error() {
    let mut decoder = Decoder::default();
    let error = decoder
        .decode_frame(r#"{"type":"message_delta","delta":{"stop_reason":"refusal"}}"#)
        .expect_err("unknown reason rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

#[test]
fn eof_without_message_stop_is_protocol_error() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(&mut decoder, &[r#"{"type":"ping"}"#]);
    assert!(matches!(
        deltas.last(),
        Some(ChatDelta::Finished {
            reason: StopReason::Failed { .. }
        })
    ));
}

/// 供应商托管工具 block（服务端 web 搜索等）不得当成本地执行。
#[test]
fn hosted_tool_blocks_are_rejected() {
    let mut decoder = Decoder::default();
    let error = decoder
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"server_tool_use","id":"srvtoolu_1","name":"web_search"}}"#,
        )
        .expect_err("hosted tool rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
    assert!(error.contains("server_tool_use"), "{error}");
}

/// 用量只报**本响应**的实际值：两次采样各自解码，由上层取最后一次响应。
#[test]
fn usage_is_reported_per_response_only() {
    let mut first = Decoder::default();
    let first_deltas = decode_all(
        &mut first,
        &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":10}}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":2}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let mut second = Decoder::default();
    let second_deltas = decode_all(
        &mut second,
        &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":40}}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let usages = |deltas: &[ChatDelta]| {
        deltas
            .iter()
            .filter_map(|delta| match delta {
                ChatDelta::Usage(usage) => Some((usage.input, usage.output)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        usages(&first_deltas),
        vec![(Some(10), None), (None, Some(2))]
    );
    assert_eq!(
        usages(&second_deltas),
        vec![(Some(40), None), (None, Some(5))]
    );
}

// ------------------------------------------------- G8 核查：原生 ID 跨响应唯一

/// **G8 核查**：Anthropic 的 call ID 来自 `content_block_start(tool_use).id`，
/// 解码器不自造 ID；两次响应（两个解码器）都直接用供应商给的 ID。
#[test]
fn call_ids_come_from_block_id_not_from_the_decoder() {
    let frames = &[
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"read","input":{}}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
        r#"{"type":"message_stop"}"#,
    ];
    let ids_of = |frames: &[&str]| {
        decode_frames(&mut Decoder::default(), frames)
            .into_iter()
            .filter_map(|delta| match delta {
                ChatDelta::ToolInputStarted { call_id, .. } => Some(call_id),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(ids_of(frames), vec!["toolu_1".to_string()]);
    // 不同采样拿到不同供应商 ID 时不撞库。
    let second = &[
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_2","name":"read","input":{}}}"#,
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
        r#"{"type":"content_block_stop","index":0}"#,
        r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"}}"#,
        r#"{"type":"message_stop"}"#,
    ];
    assert_ne!(ids_of(frames)[0], ids_of(second)[0]);
}

/// 摘要请求：不声明工具，系统提示使用请求覆写值（四协议同口径）。
#[test]
fn compact_request_omits_tools_and_overrides_the_system_prompt() {
    let request = crate::chat::events::ChatRequest {
        turns: vec![crate::chat::events::ChatTurn {
            role: "user".into(),
            text: "compress the transcript".into(),
            reasoning_metadata: None,
        }],
        items: vec![crate::chat::events::ModelItem::UserText(
            "compress the transcript".into(),
        )],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::CompactSummary,
        system_prompt: Some("COMPACT INSTRUCTIONS".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };
    let built = super::build("https://api.example.invalid", Some("key"), &request).expect("build");
    let body: serde_json::Value = serde_json::from_str(&built.body).expect("json");
    assert!(!built.tools_requested, "摘要请求不得声明工具能力");
    assert!(
        !built.body.contains("\"tools\""),
        "body 不得含 tools：{body}"
    );
    let prompt = serde_json::to_string(&body).expect("json");
    assert!(prompt.contains("COMPACT INSTRUCTIONS"), "系统提示被覆写");
}

#[test]
fn multimodal_user_content_encodes_text_and_image_source() {
    let mut req = request();
    req.turns = Vec::new();
    let image_bytes = vec![4, 5, 6];
    req.items = vec![ModelItem::UserContent {
        text: "Analyze image".into(),
        images: vec![crate::chat::events::ModelImage {
            mime: "image/jpeg".into(),
            bytes: std::sync::Arc::new(image_bytes),
        }],
    }];
    let body = body_of(&req);
    let messages = body["messages"].as_array().expect("messages");
    let user_msg = messages
        .iter()
        .find(|m| m["role"] == "user" && m["content"].is_array())
        .expect("user message with array content");
    let content = user_msg["content"].as_array().expect("content");
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], "text");
    assert_eq!(content[0]["text"], "Analyze image");
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["source"]["type"], "base64");
    assert_eq!(content[1]["source"]["media_type"], "image/jpeg");
    assert!(!content[1]["source"]["data"].as_str().unwrap().is_empty());
}

#[test]
fn tool_result_images_are_encoded_as_blocks() {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("look".into()),
        ModelItem::AssistantToolCall {
            call_id: "call_img".into(),
            name: "mcp__x__screenshot".into(),
            input: json!({}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "call_img".into(),
            content: "ok".into(),
            is_error: false,
            images: vec![crate::chat::events::ModelImage {
                mime: "image/png".into(),
                bytes: std::sync::Arc::new(vec![1, 2, 3]),
            }],
        },
    ];
    let body = body_of(&req);
    let message = body["messages"]
        .as_array()
        .expect("messages")
        .last()
        .expect("last");
    let blocks = message["content"].as_array().expect("blocks");
    assert_eq!(blocks[0]["type"], "tool_result");
    assert_eq!(blocks[0]["content"][1]["type"], "image");
    assert_eq!(blocks[0]["content"][1]["source"]["media_type"], "image/png");
}

/// 显式缓存断点：≤4 个、只落在 tools/system/text 块，绝不标记 thinking。
#[test]
fn explicit_cache_breakpoints_are_capped_and_never_mark_thinking() {
    let mut request = request();
    request.system_prompt = Some("system prompt".into());
    request.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
        crate::chat::agent::ToolSurface::Main,
    ));
    request.variant_params = Some(json!({"thinking": {"type": "enabled", "budget_tokens": 4096}}));
    request.items = vec![
        ModelItem::UserText("question".into()),
        ModelItem::AssistantText("visible".into()),
        ModelItem::AssistantToolCall {
            call_id: "call-1".into(),
            name: "read".into(),
            input: json!({"path": "a"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "call-1".into(),
            content: "file".into(),
            is_error: false,
            images: Vec::new(),
        },
    ];
    request.cache = crate::chat::events::PromptCacheOptions {
        cache_key: None,
        explicit_breakpoints: true,
        send_openai_cache_key: false,
        force_openai_cache_key: false,
    };
    let built = build("", Some("key"), &request).expect("build");
    let body: Value = serde_json::from_str(&built.body).expect("json");
    let mut markers = 0usize;
    if body["tools"].as_array().is_some_and(|tools| {
        tools
            .last()
            .is_some_and(|tool| tool.get("cache_control").is_some())
    }) {
        markers += 1;
    }
    if body["system"].as_array().is_some_and(|blocks| {
        blocks
            .iter()
            .any(|block| block.get("cache_control").is_some())
    }) {
        markers += 1;
    }
    for message in body["messages"].as_array().expect("messages") {
        if let Some(blocks) = message["content"].as_array() {
            for block in blocks {
                if block.get("cache_control").is_some() {
                    assert!(
                        matches!(
                            block["type"].as_str(),
                            Some("text" | "tool_result" | "tool_use")
                        ),
                        "cache_control 不得标记 {:?}",
                        block["type"]
                    );
                    markers += 1;
                }
            }
        }
    }
    assert!((2..=4).contains(&markers), "断点数量 {markers}");

    // 关闭开关：零断点。
    request.cache.explicit_breakpoints = false;
    let built = build("", Some("key"), &request).expect("build");
    assert!(!built.body.contains("cache_control"), "关闭后不得发送断点");
}

#[test]
fn native_anthropic_text_with_think_tags_never_splits_into_reasoning() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Literal `<think>` and <thinking> stay text."}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    let reasoning: String = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::Part(p) if p.kind == PartKind::Reasoning => Some(p.text.as_str()),
            _ => None,
        })
        .collect();
    let text: String = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::Part(p) if p.kind == PartKind::Text => Some(p.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        reasoning.is_empty(),
        "expected no reasoning, got: {reasoning}"
    );
    assert_eq!(text, "Literal `<think>` and <thinking> stay text.");
}

#[test]
fn cache_control_marks_system_instructions_and_skips_empty_blocks() {
    let mut req = request();
    // 长系统提示触发 `<system-instructions>` 拆分：断点落在 messages[0] 而非短 system。
    req.system_prompt = Some(crate::chat::prompt::system_prompt());
    req.tools = std::sync::Arc::new(crate::chat::tools::builtin_tools(
        crate::chat::agent::ToolSurface::Main,
    ));
    req.turns = Vec::new();
    req.items = vec![ModelItem::UserText("hello".into())];
    req.cache = crate::chat::events::PromptCacheOptions {
        cache_key: None,
        explicit_breakpoints: true,
        send_openai_cache_key: false,
        force_openai_cache_key: false,
    };
    let built = build("", Some("key"), &req).expect("build");
    let body: Value = serde_json::from_str(&built.body).expect("json");
    assert!(
        body["system"].is_string(),
        "长系统提示时断点应落在 messages[0] 静态尾段，而非短 system"
    );
    assert!(
        body["messages"][0]["content"][0]
            .get("cache_control")
            .is_some(),
        "messages[0] (<system-instructions>) 必须带 cache_control"
    );
    assert!(
        body["messages"][1]["content"][0]
            .get("cache_control")
            .is_some(),
        "末条用户消息必须带 cache_control"
    );

    // 空 system 与空消息文本不得被强行加上 cache_control。
    let mut empty_req = request();
    empty_req.purpose = crate::chat::events::RequestPurpose::Report;
    empty_req.system_prompt = Some(String::new());
    empty_req.turns = vec![ChatTurn {
        role: "user".into(),
        text: String::new(),
        reasoning_metadata: None,
    }];
    empty_req.cache = crate::chat::events::PromptCacheOptions {
        cache_key: None,
        explicit_breakpoints: true,
        send_openai_cache_key: false,
        force_openai_cache_key: false,
    };
    let built = build("", Some("key"), &empty_req).expect("build");
    assert!(
        !built.body.contains("cache_control"),
        "空 system 与空文本消息不得加 cache_control"
    );
}

/// P0-2：`stop_reason="max_tokens"` 在工具调用阶段打断时，闭合剩余开放 block（含空串）
/// 并发 `ResponseFinished{TruncatedToolCalls}`；无工具调用时仍发 `Final`。
#[test]
fn max_tokens_with_tool_calls_emits_truncated_tool_calls_and_without_calls_emits_final() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_done","name":"read","input":{}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a.rs\"}"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_cut","name":"write","input":{}}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:toolu_done:read:0".to_string(),
            "delta:toolu_done:{\"path\":\"a.rs\"}".to_string(),
            "ended:toolu_done:{\"path\":\"a.rs\"}".to_string(),
            "started:toolu_cut:write:1".to_string(),
            "delta:toolu_cut:{\"path\":\"b".to_string(),
            "ended:toolu_cut:{\"path\":\"b".to_string(),
            "response:TruncatedToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
    assert!(!decoder.has_open_tool_input());

    // 无工具调用时的 `max_tokens` 仍按 `Final` 收尾。
    let mut text_only = Decoder::default();
    let deltas = decode_all(
        &mut text_only,
        &[
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"text"}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"partial"}}"#,
            r#"{"type":"content_block_stop","index":0}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
            r#"{"type":"message_stop"}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::Final
    }));
}

// ------------------------------------------------- B5.1 / A1–A2 索引与生命周期回归

/// B5.1 / A1：`tool_use` 的 start/delta/stop 缺少索引、负数、字符串均报错；
/// 显式 0 合法；`ping` 与 `message_*` 无索引保持正常。
#[test]
fn a1_tool_use_index_validation_and_non_tool_events_without_index() {
    // B5.1 最小复现：block 1 的 input_json_delta 省略 index 必须报错，不再静默落入 0 导致空对象。
    let mut dec = Decoder::default();
    dec.decode_frame(r#"{"type":"message_start","message":{"role":"assistant","content":[]}}"#)
        .expect("message_start without index");
    dec.decode_frame(r#"{"type":"ping"}"#)
        .expect("ping without index");
    dec.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    )
    .expect("explicit index 0 is valid");
    dec.decode_frame(
        r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"a\"}"}}"#,
    )
    .expect("delta 0");
    dec.decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop 0");
    dec.decode_frame(
        r#"{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"b","name":"read","input":{}}}"#,
    )
    .expect("start 1");
    let err = dec
        .decode_frame(
            r#"{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"path\":\"b\"}"}}"#,
        )
        .expect_err("missing index on input_json_delta must fail");
    assert!(err.contains("protocol error"), "{err}");

    // tool_use start 缺索引、负数、字符串均报错。
    for bad_start in [
        r#"{"type":"content_block_start","content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
        r#"{"type":"content_block_start","index":-1,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
        r#"{"type":"content_block_start","index":"0","content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
    ] {
        let mut d = Decoder::default();
        let err = d
            .decode_frame(bad_start)
            .expect_err("invalid tool_use start index must fail");
        assert!(err.contains("protocol error"), "{err}");
    }

    // 有开放工具时 content_block_stop 缺索引不得猜测闭合对象。
    let mut dec_stop = Decoder::default();
    dec_stop
        .decode_frame(
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"read","input":{}}}"#,
        )
        .expect("start 0");
    let err_stop = dec_stop
        .decode_frame(r#"{"type":"content_block_stop"}"#)
        .expect_err("missing index on content_block_stop with open tool must fail");
    assert!(err_stop.contains("protocol error"), "{err_stop}");
}

/// A2：空参数工具无 delta 合法；重复 stop、迟到空 delta、语义等价完整重发幂等；
/// 已关闭块的冲突非空迟到增量报错。
#[test]
fn a2_empty_args_duplicate_stop_late_deltas_and_conflict() {
    let mut dec = Decoder::default();
    dec.decode_frame(
        r#"{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"a","name":"list","input":{}}}"#,
    )
    .expect("start empty args tool");
    let ended = dec
        .decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("stop without delta produces empty object");
    assert!(ended.iter().any(|d| matches!(
        d,
        ChatDelta::ToolInputEnded { call_id, arguments_json, .. }
            if call_id == "a" && arguments_json == "{}"
    )));
    // 重复 stop 幂等。
    let dup_stop = dec
        .decode_frame(r#"{"type":"content_block_stop","index":0}"#)
        .expect("duplicate stop is idempotent");
    assert!(dup_stop.is_empty());
    // 已关闭块的空 delta 幂等。
    let late_empty = dec
        .decode_frame(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":""}}"#,
        )
        .expect("late empty delta is idempotent");
    assert!(late_empty.is_empty());
    // 已关闭块的语义等价完整重发幂等。
    let late_same = dec
        .decode_frame(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{}"}}"#,
        )
        .expect("late identical full json is idempotent");
    assert!(late_same.is_empty());
    // 已关闭块的冲突非空增量必须报错。
    let err_late = dec
        .decode_frame(
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"path\":\"x\"}"}}"#,
        )
        .expect_err("late conflicting delta on closed block must fail");
    assert!(err_late.contains("protocol error"), "{err_late}");
}
