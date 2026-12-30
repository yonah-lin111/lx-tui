//! Google Gemini 适配测试：请求形状（contents/tools/systemInstruction/Key 位置）、
//! thought part、functionCall 去重与合成 call ID、usage。

use serde_json::{Value, json};

use super::*;
use crate::chat::events::{
    ChatDelta, ChatRequest, ChatTurn, ModelItem, ModelStepStop, PartKind, StopReason,
};
use crate::chat::transport::tools::TOOL_PROTOCOL_ERROR_CODE;

fn request() -> ChatRequest {
    ChatRequest {
        turns: vec![
            ChatTurn {
                role: "user".into(),
                text: "问".into(),
                reasoning_metadata: None,
            },
            ChatTurn {
                role: "assistant".into(),
                text: "答".into(),
                reasoning_metadata: None,
            },
            ChatTurn {
                role: "user".into(),
                text: "续问".into(),
                reasoning_metadata: None,
            },
        ],
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "gemini".into(),
            model: "gemini-flash".into(),
            variant: None,
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::Chat,
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    }
}

/// 带工具调用的结构化历史（成功 + 失败各一次）。
fn tool_request() -> ChatRequest {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读 a.rs".into()),
        ModelItem::AssistantToolCall {
            call_id: "gemini-7-0-0-read".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "gemini-7-0-0-read".into(),
            content: "1: fn main() {}".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::AssistantToolCall {
            call_id: "gemini-7-0-1-write".into(),
            name: "write".into(),
            input: json!({"path": "b.rs", "content": ""}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "gemini-7-0-1-write".into(),
            content: "permission_denied".into(),
            is_error: true,
            images: Vec::new(),
        },
    ];
    req
}

fn body_of(req: &ChatRequest) -> Value {
    let built = super::build("https://example.invalid", Some("g-key"), req).expect("build ok");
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
            ChatDelta::ResponseFinished { stop } => Some(format!("response:{stop:?}")),
            ChatDelta::Finished { reason } => Some(format!("finished:{}", reason.as_str())),
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- 请求编码

/// 前置系统规则段的条数（`user` content 以 `<system-instructions>` 开头）。
fn system_rule_prefix(body: &Value) -> usize {
    body["contents"]
        .as_array()
        .map(|contents| {
            contents
                .iter()
                .take_while(|content| {
                    content["role"] == "user"
                        && content["parts"][0]["text"]
                            .as_str()
                            .is_some_and(|text| text.starts_with("<system-instructions>"))
                })
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn url_places_key_in_query_and_body_uses_contents() {
    let built =
        super::build("https://example.invalid", Some("g-key"), &request()).expect("build ok");
    assert!(
        built
            .url
            .ends_with("/models/gemini-flash:streamGenerateContent?alt=sse&key=g-key"),
        "Key 只按该协议放置在查询参数：{}",
        built.url
    );
    // 模型名重复 models/ 前缀去重。
    let built = super::build("https://example.invalid", Some("g-key"), &{
        let mut req = request();
        req.model.model = "models/gemini-flash".into();
        req
    })
    .expect("build ok");
    assert!(built.url.contains("/models/gemini-flash:"));
    assert!(!built.url.contains("models/models/"));
    let body: Value = serde_json::from_str(&built.body).expect("json");
    let contents = body
        .get("contents")
        .and_then(Value::as_array)
        .expect("contents");
    // 跳过前置的系统规则段，真实历史仍是 3 条。
    let base = system_rule_prefix(&body);
    assert_eq!(contents.len() - base, 3);
    // assistant 历史 role 映射为 model。
    assert_eq!(contents[base]["role"], "user");
    assert_eq!(contents[base + 1]["role"], "model");
    assert_eq!(contents[base + 2]["role"], "user");
    // Key 不进 body。
    assert!(!built.body.contains("g-key"));
}

/// 系统指令：`systemInstruction` 只有首段，其余段作为前置 user content。
#[test]
fn system_instruction_carries_lx_prompt() {
    let body = body_of(&request());
    let split =
        crate::chat::transport::SystemPromptParts::split(&crate::chat::prompt::system_prompt());
    let parts = body["systemInstruction"]["parts"]
        .as_array()
        .expect("parts");
    assert_eq!(parts.len(), 1, "只发首段，避免被代理拼回后整条替换");
    assert_eq!(parts[0]["text"], json!(split.head));

    // 其余规则合并成一条前置 user content。
    assert_eq!(system_rule_prefix(&body), 1);
    let contents = body["contents"].as_array().expect("contents");
    let tail = contents[0]["parts"][0]["text"].as_str().expect("rule text");
    assert!(tail.starts_with("<system-instructions>"));
}

/// `tools[0].functionDeclarations` 与 `available_tools()` 一一对应，且内置工具也做 Gemini schema 裁剪。
#[test]
fn tools_use_function_declarations() {
    let body = body_of(&request());
    let declarations = body["tools"][0]["functionDeclarations"]
        .as_array()
        .expect("declarations");
    let specs = crate::chat::tools::tools_for(crate::chat::agent::ToolSurface::Main);
    assert_eq!(declarations.len(), specs.len());
    for (wire, spec) in declarations.iter().zip(specs) {
        assert_eq!(wire["name"], spec.name);
        assert_eq!(wire["description"], spec.description);
        assert_eq!(
            wire["parameters"],
            crate::mcp::trim_for_gemini(&spec.parameters())
        );
        assert!(
            wire["parameters"].get("additionalProperties").is_none(),
            "{} parameters still contains additionalProperties: {}",
            spec.name,
            wire["parameters"]
        );
    }
}

/// 结构化历史：model functionCall part 与 user functionResponse part 相邻成对。
#[test]
fn tool_history_encodes_function_call_and_response_parts() {
    let body = body_of(&tool_request());
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    assert_eq!(
        contents.len() - base,
        5,
        "user → model → user → model → user"
    );
    assert_eq!(contents[base]["parts"][0]["text"], "读 a.rs");
    // model functionCall：args 是对象，不写入合成 call ID，携带官方重放哨兵 thoughtSignature。
    let call_part = &contents[base + 1]["parts"][0];
    let call = &call_part["functionCall"];
    assert_eq!(contents[base + 1]["role"], "model");
    assert_eq!(call["name"], "read");
    assert_eq!(call["args"], json!({"path": "a.rs"}));
    assert!(call.get("id").is_none(), "不得把合成 ID 写进供应商字段");
    assert_eq!(
        call_part["thoughtSignature"],
        "skip_thought_signature_validator"
    );
    // user functionResponse：name 由配对调用解析，response 包装结构化结果。
    assert_eq!(contents[base + 2]["role"], "user");
    let response = &contents[base + 2]["parts"][0]["functionResponse"];
    assert_eq!(response["name"], "read");
    assert_eq!(response["response"]["result"], "1: fn main() {}");
    // 失败结果用 error 键标注，不与成功结果混淆。
    let failed = &contents[base + 4]["parts"][0]["functionResponse"];
    assert_eq!(failed["name"], "write");
    assert_eq!(failed["response"]["error"], "permission_denied");
}

/// `functionResponse` 之后的用户文本必须另起一条 user `Content`，不能混排。
#[test]
fn user_text_after_function_response_starts_new_content() {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读 a.rs".into()),
        ModelItem::AssistantToolCall {
            call_id: "gemini-1-0-0-read".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "gemini-1-0-0-read".into(),
            content: "1: fn main() {}".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::UserText("继续".into()),
    ];
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    assert_eq!(contents.len() - base, 4, "user → model → user → user");
    let result_content = &contents[base + 2];
    assert_eq!(result_content["role"], "user");
    let result_parts = result_content["parts"].as_array().expect("parts");
    assert_eq!(result_parts.len(), 1);
    assert!(result_parts[0].get("functionResponse").is_some());
    let text_content = &contents[base + 3];
    assert_eq!(text_content["role"], "user");
    assert_eq!(text_content["parts"][0]["text"], "继续");
    assert!(text_content["parts"][0].get("functionResponse").is_none());
}

/// 多个连续 `functionResponse` 仍合并在同一条 user `Content` 内。
#[test]
fn consecutive_function_responses_stay_in_one_content() {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读两个文件".into()),
        ModelItem::AssistantToolCall {
            call_id: "gemini-1-0-0-read".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::AssistantToolCall {
            call_id: "gemini-1-0-1-read".into(),
            name: "read".into(),
            input: json!({"path": "b.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "gemini-1-0-0-read".into(),
            content: "a".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::ToolResult {
            call_id: "gemini-1-0-1-read".into(),
            content: "b".into(),
            is_error: false,
            images: Vec::new(),
        },
    ];
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    let parts = contents[base + 2]["parts"].as_array().expect("parts");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["functionResponse"]["name"], "read");
    assert_eq!(parts[1]["functionResponse"]["name"], "read");
}

/// **不污染请求**：`functionResponse` 只含 `name` / `response`，
/// 合成 call ID（含响应序号）不得出现在发送给供应商的任何字段里。
#[test]
fn synthesized_call_ids_never_reach_the_wire() {
    let mut req = tool_request();
    // 用真实合成形状（含响应序号）的历史，确保序号也不会泄漏到请求体。
    req.items[1] = ModelItem::AssistantToolCall {
        call_id: "gemini-42-0-0-read".into(),
        name: "read".into(),
        input: json!({"path": "a.rs"}),
        provider_metadata_json: None,
    };
    req.items[2] = ModelItem::ToolResult {
        call_id: "gemini-42-0-0-read".into(),
        content: "1: fn main() {}".into(),
        is_error: false,
        images: Vec::new(),
    };
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    // functionCall：只有 name / args 两个键。
    let call = contents[base + 1]["parts"][0]["functionCall"]
        .as_object()
        .expect("functionCall object");
    let mut call_keys: Vec<&str> = call.keys().map(String::as_str).collect();
    call_keys.sort_unstable();
    assert_eq!(call_keys, vec!["args", "name"], "functionCall 不得带 id");
    // functionResponse：只有 name / response 两个键。
    for index in [base + 2, base + 4] {
        let response = contents[index]["parts"][0]["functionResponse"]
            .as_object()
            .expect("functionResponse object");
        let mut keys: Vec<&str> = response.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            vec!["name", "response"],
            "functionResponse 只能带 name/response：{response:?}"
        );
    }
    // 整个请求体里不得出现合成 ID 的任何痕迹。
    assert!(
        !body.to_string().contains("gemini-42"),
        "合成 call ID 泄漏进请求体：{body}"
    );
    assert!(!body["contents"].to_string().contains("call_id"));
}

#[test]
fn thinking_budget_maps_to_generation_config() {
    let mut req = request();
    req.variant_params = Some(json!({"thinkingBudget": 1024}));
    let body = body_of(&req);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        1024
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"], true,
        "non-zero thinkingBudget must default includeThoughts to true"
    );

    req.variant_params = Some(json!({"reasoningEffort": "high"}));
    let body = body_of(&req);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"], true,
        "reasoningEffort/thinkingLevel must default includeThoughts to true"
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "high"
    );
}

// ---------------------------------------------------------------- 解码

/// 测试用响应序号：ID 内容随序号变化，断言固定序号下的完整形状。
const SEQ: u64 = 7;

/// 构造一个使用固定响应序号的解码器。
fn decoder() -> Decoder {
    Decoder::new(SEQ)
}

#[test]
fn thought_part_is_reasoning_and_order_preserved() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"思考内容","thought":true},{"text":"正文"}],"role":"model"},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12,"candidatesTokenCount":3}}"#,
        ],
    );
    let parts: Vec<(PartKind, String)> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) => Some((part.kind, part.text.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        parts,
        vec![
            (PartKind::Reasoning, "思考内容".into()),
            (PartKind::Text, "正文".into()),
        ]
    );
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Usage(usage) if usage.input == Some(12) && usage.output == Some(3)
    )));
    // 无 functionCall：ResponseFinished{Final} + Finished。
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
fn usage_metadata_sums_thoughts_tokens_and_reads_cached_content_token_count() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"ok"}],"role":"model"},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":20,"thoughtsTokenCount":80,"cachedContentTokenCount":60}}"#,
        ],
    );
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Usage(usage)
            if usage.input == Some(100)
                && usage.output == Some(100)
                && usage.cache_read == Some(60)
    )));
}

/// 单 functionCall：Started + Ended（args 已是完整对象）+ ResponseFinished{ToolCalls}。
#[test]
fn single_function_call_emits_started_and_ended() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a.rs"}}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            // 合成 ID 用 (response seq, candidate, part, name)，不含时间戳。
            "started:gemini-7-0-0-read:read:0".to_string(),
            "ended:gemini-7-0-0-read:{\"path\":\"a.rs\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// 累计快照重复给同一 functionCall：只执行一次。
#[test]
fn repeated_cumulative_snapshot_is_deduped() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            // 第一帧只有 thought + functionCall。
            r#"{"candidates":[{"content":{"parts":[{"text":"想","thought":true},{"functionCall":{"name":"read","args":{"path":"a.rs"}}}],"role":"model"},"index":0}]}"#,
            // 第二帧是累计快照：thought 全文 + 同一个 functionCall（重复）。
            r#"{"candidates":[{"content":{"parts":[{"text":"想要读文件","thought":true},{"functionCall":{"name":"read","args":{"path":"a.rs"}}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    let lines = trace(&deltas);
    let started: Vec<&String> = lines
        .iter()
        .filter(|line| line.starts_with("started:"))
        .collect();
    assert_eq!(started.len(), 1, "同一 functionCall 只执行一次：{deltas:?}");
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("ended:"))
            .count(),
        1
    );
}

/// 同一帧两个 functionCall：按 part index 顺序，ID 各自稳定。
#[test]
fn two_function_calls_in_one_frame_keep_part_order() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a"}}},{"functionCall":{"name":"write","args":{"path":"b","content":""}}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:gemini-7-0-0-read:read:0".to_string(),
            "ended:gemini-7-0-0-read:{\"path\":\"a\"}".to_string(),
            "started:gemini-7-0-1-write:write:1".to_string(),
            "ended:gemini-7-0-1-write:{\"content\":\"\",\"path\":\"b\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// reasoning → tool → reasoning → text 交错：thought part 与 functionCall 顺序保持。
#[test]
fn reasoning_tool_reasoning_text_interleaving() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"先想","thought":true}],"role":"model"},"index":0}]}"#,
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}],"role":"model"},"index":0}]}"#,
            r#"{"candidates":[{"content":{"parts":[{"text":"再想","thought":true},{"text":"正文"}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    let trace: Vec<String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) => Some(format!("part:{:?}:{}", part.kind, part.text)),
            ChatDelta::ToolInputStarted { call_id, .. } => Some(format!("started:{call_id}")),
            ChatDelta::ToolInputEnded { call_id, .. } => Some(format!("ended:{call_id}")),
            ChatDelta::ResponseFinished { stop } => Some(format!("response:{stop:?}")),
            ChatDelta::Finished { reason } => Some(format!("finished:{}", reason.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        trace,
        vec![
            "part:Reasoning:先想",
            "started:gemini-7-0-0-read",
            "ended:gemini-7-0-0-read",
            "part:Reasoning:再想",
            "part:Text:正文",
            "response:ToolCalls",
            "finished:complete",
        ]
    );
}

/// 缺 args 的 functionCall：按空对象处理（协议允许无参调用）。
#[test]
fn function_call_without_args_uses_empty_object() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"search"}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:gemini-7-0-0-search:search:0".to_string(),
            "ended:gemini-7-0-0-search:{}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// 缺 name 的 functionCall：协议错误，不执行。
#[test]
fn function_call_without_name_is_protocol_error() {
    let mut decoder = decoder();
    let error = decoder
        .decode_frame(
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"args":{"path":"a"}}}],"role":"model"},"index":0}]}"#,
        )
        .expect_err("missing name rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// 回归：纯文本 part 带 `"functionCall": null` 占位时属于普通正文，
/// 不能被当成“缺 name 的调用”误判成协议错误。
#[test]
fn null_function_call_placeholder_in_text_part_is_not_an_error() {
    let mut decoder = decoder();
    let deltas = decoder
        .decode_frame(
            r#"{"candidates":[{"content":{"parts":[{"text":"我是 lx。","functionCall":null}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        )
        .expect("null placeholder is not a call");
    let text: String = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) if part.kind == PartKind::Text => Some(part.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "我是 lx。");
    assert!(
        !deltas
            .iter()
            .any(|delta| matches!(delta, ChatDelta::ToolInputStarted { .. })),
        "null 占位不得造出工具调用"
    );
}

/// 非对象类型的 `args`：序列化后透传给 `agent_loop` 纠错（不再杀流）；
/// 若是双重序列化 JSON 对象字符串则无损解包。
#[test]
fn function_call_with_non_object_args_defers_and_double_string_unwraps() {
    let mut dec = decoder();
    let deltas = decode_all(
        &mut dec,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":"not-an-object"}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:gemini-7-0-0-read:read:0".to_string(),
            "ended:gemini-7-0-0-read:\"not-an-object\"".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );

    let mut unwrapped = decoder();
    let deltas = decode_all(
        &mut unwrapped,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":"{\"path\":\"a.rs\"}"}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ToolInputEnded {
        call_id: "gemini-7-0-0-read".into(),
        arguments_json: r#"{"path":"a.rs"}"#.into(),
        provider_metadata_json: None,
    }));
}

/// 真正未知的 finishReason 不产生终态，EOF 由 client 判失败。
#[test]
fn unknown_finish_reason_waits_for_client() {
    let mut decoder = decoder();
    let deltas = decode_frames(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"x"}],"role":"model"},"finishReason":"UNRECOGNIZED_REASON"}]}"#,
        ],
    );
    assert!(!decoder.has_completion());
    assert!(
        !deltas
            .iter()
            .any(|delta| matches!(delta, ChatDelta::Finished { .. }))
    );
}

/// `OTHER` / `FINISH_REASON_UNSPECIFIED` 表示响应正常结束（内容可能不完整但仍算完成）。
#[test]
fn other_and_unspecified_finish_reasons_complete_response() {
    for reason in ["OTHER", "FINISH_REASON_UNSPECIFIED"] {
        let mut decoder = decoder();
        let frame = format!(
            r#"{{"candidates":[{{"content":{{"parts":[{{"text":"x"}}],"role":"model"}},"finishReason":"{reason}"}}]}}"#
        );
        let deltas = decode_all(&mut decoder, &[&frame]);
        assert!(deltas.contains(&ChatDelta::ResponseFinished {
            stop: ModelStepStop::Final
        }));
        assert!(deltas.contains(&ChatDelta::Finished {
            reason: StopReason::Complete
        }));
    }
}

/// 安全 / 内容拦截类 finishReason 必须报协议错误，不能伪装成正常完成。
#[test]
fn blocked_finish_reasons_are_protocol_errors() {
    for reason in [
        "SAFETY",
        "RECITATION",
        "PROHIBITED_CONTENT",
        "BLOCKLIST",
        "SPII",
        "IMAGE_SAFETY",
        "MALFORMED_FUNCTION_CALL",
    ] {
        let mut decoder = decoder();
        let frame = format!(
            r#"{{"candidates":[{{"content":{{"parts":[{{"text":"x"}}],"role":"model"}},"finishReason":"{reason}"}}]}}"#
        );
        let error = decoder
            .decode_frame(&frame)
            .expect_err("blocked reason rejected");
        assert!(error.contains("generation stopped"), "{error}");
        assert!(error.contains(reason), "{error}");
    }
}

/// `MAX_TOKENS` 也视为本次响应结束（内容已截断但响应本身完成）。
#[test]
fn max_tokens_finish_reason_completes_response() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"x"}],"role":"model"},"finishReason":"MAX_TOKENS"}]}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::Final
    }));
    assert!(deltas.contains(&ChatDelta::Finished {
        reason: StopReason::Complete
    }));
}

#[test]
fn error_response_is_rejected() {
    let mut decoder = decoder();
    let error = decoder
        .decode_frame(r#"{"error":{"message":"quota exceeded"}}"#)
        .expect_err("error rejected");
    assert!(error.contains("quota exceeded"));
}

/// W2a：单条 Google 响应携带多个独立 functionCall 时，全部解码为唯一 call_id 并保持原顺序。
#[test]
fn multiple_independent_function_calls_decode_with_unique_ids_and_order() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a.rs"}}},{"functionCall":{"name":"read","args":{"path":"b.rs"}}},{"functionCall":{"name":"search","args":{"pattern":"foo"}}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    let started: Vec<(String, String)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputStarted { call_id, name, .. } => {
                Some((call_id.clone(), name.clone()))
            }
            _ => None,
        })
        .collect();
    let ended: Vec<String> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputEnded { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 3);
    assert_eq!(ended.len(), 3);
    let unique_ids: std::collections::HashSet<&str> =
        started.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(unique_ids.len(), 3, "every call must get a unique call_id");
    assert_eq!(
        started.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>(),
        vec!["read", "read", "search"]
    );
    assert_eq!(
        started
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        ended.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::ToolCalls
    }));
}

#[test]
fn eof_without_stop_finish_reason_is_protocol_error() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[r#"{"candidates":[{"content":{"parts":[{"text":"x"}],"role":"model"}}]}"#],
    );
    assert!(matches!(
        deltas.last(),
        Some(ChatDelta::Finished {
            reason: StopReason::Failed { .. }
        })
    ));
}

#[test]
fn empty_base_url_uses_official_endpoint() {
    let built = super::build("", Some("g-key"), &request()).expect("build ok");
    assert!(
        built
            .url
            .starts_with("https://generativelanguage.googleapis.com/v1beta/")
    );
}

/// 用量只报**本响应**的实际值：两次采样各自解码，由上层累加。
#[test]
fn usage_is_reported_per_response_only() {
    let mut first = Decoder::default();
    let first_deltas = decode_all(
        &mut first,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"a"}],"role":"model"},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":10,"candidatesTokenCount":2}}"#,
        ],
    );
    let mut second = Decoder::default();
    let second_deltas = decode_all(
        &mut second,
        &[
            r#"{"candidates":[{"content":{"parts":[{"text":"b"}],"role":"model"},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":40,"candidatesTokenCount":5}}"#,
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
    assert_eq!(usages(&first_deltas), vec![(Some(10), Some(2))]);
    assert_eq!(usages(&second_deltas), vec![(Some(40), Some(5))]);
}

#[test]
fn google_transport_passes_through_xhigh_and_maps_legacy_budget() {
    let mut req = request();
    req.model.model = "gemini-4-neon".into();
    req.variant_params = Some(json!({
        "includeThoughts": true,
        "thinkingLevel": "xhigh"
    }));
    let body = body_of(&req);
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingLevel"],
        "xhigh"
    );
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["includeThoughts"],
        true
    );

    let mut legacy = request();
    legacy.model.model = "gemini-2.5-pro".into();
    legacy.variant_params = Some(json!({
        "thinkingLevel": "xhigh"
    }));
    let legacy_body = body_of(&legacy);
    assert_eq!(
        legacy_body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        24576
    );
}

// ------------------------------------------------- 跨响应 call ID 唯一性（G8 回归）

/// 一次响应只含一个 `read` 调用的真实帧（G8 缺陷的最小复现素材）。
const ONE_READ_FRAME: &str = r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a.rs"}}}],"role":"model"},"finishReason":"STOP"}]}"#;

/// 提取一帧解码出的全部 `ToolInputStarted.call_id`。
fn started_ids(decoder: &mut dyn super::super::StreamDecoder, frame: &str) -> Vec<String> {
    decoder
        .decode_frame(frame)
        .expect("frame decodes")
        .into_iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputStarted { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect()
}

/// **G8 回归**：同一用户轮次的第 2 次及之后的模型采样，同一个 `read` 调用
/// 必须拿到**不同**的 call ID。
///
/// 缺陷根因：解码器实例按“一次模型响应”创建，旧 ID 只用
/// `(candidate, part, name)`，于是每次采样都合成出同一个
/// `gemini-0-0-read`，撞上 DB 的 `UNIQUE(session_id, call_id)`，
/// 多步工具链（read → edit → read）在第 2 次同名调用时整轮失败。
#[test]
fn call_ids_are_unique_across_model_responses() {
    let mut ids = Vec::new();
    for _ in 0..3 {
        // 每次采样都由 client 新建一个解码器（序号来自进程内计数器）。
        let seq = super::super::next_response_seq();
        let mut decoder = super::super::decoder_for("google", seq);
        let started = started_ids(decoder.as_mut(), ONE_READ_FRAME);
        assert_eq!(started.len(), 1, "每帧一个 functionCall");
        ids.extend(started);
    }
    assert_eq!(ids.len(), 3);
    for (index, id) in ids.iter().enumerate() {
        assert!(!id.is_empty(), "合成 ID 不得为空");
        assert_eq!(id, id.trim(), "合成 ID 不得含空白：{id:?}");
        // 不含时间戳：只由序号与位置/工具名组成。
        assert_eq!(
            id.split('-').count(),
            5,
            "ID 形状应为 gemini-{{seq}}-{{candidate}}-{{part}}-{{name}}：{id}"
        );
        for other in ids.iter().skip(index + 1) {
            assert_ne!(id, other, "跨响应同名调用必须拿到不同 call ID");
        }
    }
}

/// 显式序号也能保证跨响应唯一，且同一序号下结果**确定**（无随机、无时钟）。
#[test]
fn explicit_response_seq_is_deterministic_and_distinct() {
    let first = started_ids(&mut Decoder::new(1), ONE_READ_FRAME);
    let first_again = started_ids(&mut Decoder::new(1), ONE_READ_FRAME);
    let second = started_ids(&mut Decoder::new(2), ONE_READ_FRAME);
    assert_eq!(first, first_again, "同一序号必须得到同一 ID");
    assert_ne!(first, second, "不同序号必须得到不同 ID");
    assert_eq!(first, vec!["gemini-1-0-0-read".to_string()]);
    assert_eq!(second, vec!["gemini-2-0-0-read".to_string()]);
}

/// `next_response_seq` 严格单调：同一进程内连续两次响应不会拿到同一序号。
#[test]
fn response_seq_is_strictly_increasing() {
    let first = super::super::next_response_seq();
    let second = super::super::next_response_seq();
    let third = super::super::next_response_seq();
    assert!(first < second, "{first} < {second}");
    assert!(second < third, "{second} < {third}");
}

/// **同响应去重不变**：同一 decoder 连续喂入同一累计快照两帧，
/// 仍只产生一次 Started/Ended，且 ID 与序号绑定（不会被第二帧改写）。
#[test]
fn cumulative_snapshot_still_dedupes_within_one_response() {
    let mut decoder = Decoder::new(SEQ);
    let deltas = decode_all(
        &mut decoder,
        &[
            ONE_READ_FRAME,
            // 累计快照：完全相同的 functionCall 再来一次。
            ONE_READ_FRAME,
        ],
    );
    let started: Vec<&String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputStarted { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    let ended: Vec<&String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputEnded { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    assert_eq!(started, vec!["gemini-7-0-0-read"], "去重后只执行一次");
    assert_eq!(ended, started, "Started/Ended 成对且 ID 一致");
    assert_eq!(
        deltas
            .iter()
            .filter(|delta| matches!(delta, ChatDelta::ResponseFinished { .. }))
            .count(),
        1,
        "重复 finishReason 幂等"
    );
}

/// **同响应多调用唯一**：一帧内两个 functionCall（不同 part）ID 互不相同，
/// 且候选之间存在区别（不同 candidate 也不撞）。
#[test]
fn multiple_calls_in_one_response_get_distinct_ids() {
    let mut decoder = Decoder::new(SEQ);
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"content":{"parts":[{"functionCall":{"name":"read","args":{"path":"a"}}},{"functionCall":{"name":"read","args":{"path":"b"}}}],"role":"model"},"finishReason":"STOP","index":0}]}"#,
        ],
    );
    let ids: Vec<&String> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::ToolInputStarted { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1], "同响应不同 part 不得共用 call ID");
    // 同一工具名的两次调用靠 part 区分（不是靠名字）。
    assert!(ids[0].ends_with("-0-read"), "{:?}", ids[0]);
    assert!(ids[1].ends_with("-1-read"), "{:?}", ids[1]);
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
fn multimodal_user_content_encodes_text_and_inline_data() {
    let mut req = request();
    req.turns = Vec::new();
    let image_bytes = vec![7, 8, 9];
    req.items = vec![ModelItem::UserContent {
        text: "Examine graphic".into(),
        images: vec![crate::chat::events::ModelImage {
            mime: "image/png".into(),
            bytes: std::sync::Arc::new(image_bytes),
        }],
    }];
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let user_content = contents
        .iter()
        .rfind(|c| c["role"] == "user")
        .expect("user content");
    let parts = user_content["parts"].as_array().expect("parts");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0]["text"], "Examine graphic");
    assert_eq!(parts[1]["inlineData"]["mimeType"], "image/png");
    assert!(!parts[1]["inlineData"]["data"].as_str().unwrap().is_empty());
}

#[test]
fn tool_result_images_use_function_response_parts() {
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
    let part = body["contents"]
        .as_array()
        .expect("contents")
        .iter()
        .flat_map(|content| content["parts"].as_array().expect("parts"))
        .find(|part| part["functionResponse"].is_object())
        .expect("function response");
    assert_eq!(
        part["functionResponse"]["parts"][0]["inlineData"]["mimeType"],
        "image/png"
    );
}

#[test]
fn google_tools_trims_unsupported_json_schema_keywords_for_mcp_tools() {
    let mut req = request();
    req.tools = std::sync::Arc::new(vec![crate::chat::tools::ToolDecl {
        name: "mcp__github__search".into(),
        description: "Search issues".into(),
        parameters: json!({
            "type": "object",
            "additionalProperties": false,
            "$ref": "#/defs/query",
            "properties": {
                "q": {
                    "type": "string",
                    "minLength": 1,
                    "description": "query"
                }
            },
            "required": ["q"]
        }),
    }]);
    let body = body_of(&req);
    let decl = &body["tools"][0]["functionDeclarations"][0]["parameters"];
    assert!(decl.get("additionalProperties").is_none(), "{decl}");
    assert!(decl.get("$ref").is_none(), "{decl}");
    assert!(decl["properties"]["q"].get("minLength").is_none(), "{decl}");
    assert_eq!(decl["properties"]["q"]["type"], "string");
}

#[test]
fn native_google_text_with_think_tags_never_splits_into_reasoning() {
    let mut decoder = decoder();
    let frame = json!({
        "candidates": [{
            "content": {
                "parts": [{
                    "text": "Conclusion: opencode-v2 never strips `<think>` or <thinking> tags from Gemini text."
                }]
            },
            "finishReason": "STOP"
        }]
    })
    .to_string();
    let deltas = decode_all(&mut decoder, &[&frame]);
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
    assert_eq!(
        text,
        "Conclusion: opencode-v2 never strips `<think>` or <thinking> tags from Gemini text."
    );
}

#[test]
fn decode_frame_captures_thought_signature_on_reasoning_text_empty_part_and_function_call() {
    let mut decoder = decoder();
    let frame1 = json!({
        "candidates": [{
            "content": {
                "parts": [
                    {"text": "thinking...", "thought": true, "thoughtSignature": "sig-reason"},
                    {"text": "", "thought": true, "thoughtSignature": "sig-reason-tail"},
                    {"text": "answer", "thoughtSignature": "sig-text"},
                    {"functionCall": {"name": "read", "args": {"path": "a.rs"}}, "thoughtSignature": "sig-call"}
                ]
            },
            "finishReason": "STOP"
        }]
    })
    .to_string();
    let deltas = decode_all(&mut decoder, &[&frame1]);
    let part_metas: Vec<(PartKind, String, Option<String>)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::Part(p) => Some((
                p.kind,
                p.text.clone(),
                p.metadata
                    .as_ref()
                    .and_then(|v| v.get("google"))
                    .and_then(|g| g.get("thoughtSignature"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        part_metas,
        vec![
            (
                PartKind::Reasoning,
                "thinking...".into(),
                Some("sig-reason".into())
            ),
            (
                PartKind::Reasoning,
                "".into(),
                Some("sig-reason-tail".into())
            ),
            (PartKind::Text, "answer".into(), Some("sig-text".into())),
        ]
    );
    let call_meta = deltas.iter().find_map(|d| match d {
        ChatDelta::ToolInputEnded {
            provider_metadata_json,
            ..
        } => provider_metadata_json.clone(),
        _ => None,
    });
    assert_eq!(
        extract_google_signature(call_meta.as_deref()).as_deref(),
        Some("sig-call")
    );
}

#[test]
fn contents_of_replays_thought_signatures_and_parallel_call_fallback_parity() {
    let mut req = request();
    req.turns = Vec::new();
    let sig_r = encode_google_signature("sig-r").expect("sig");
    let sig_t = encode_google_signature("sig-t").expect("sig");
    let sig_c1 = encode_google_signature("sig-c1").expect("sig");
    req.items = vec![
        ModelItem::UserText("go".into()),
        ModelItem::AssistantReasoning {
            text: "plan".into(),
            provider_metadata_json: Some(sig_r),
        },
        ModelItem::AssistantSignedText {
            text: "calling tools".into(),
            provider_metadata_json: sig_t,
        },
        ModelItem::AssistantToolCall {
            call_id: "c1".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: Some(sig_c1),
        },
        ModelItem::AssistantToolCall {
            call_id: "c2".into(),
            name: "read".into(),
            input: json!({"path": "b.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "c1".into(),
            content: "ok1".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::ToolResult {
            call_id: "c2".into(),
            content: "ok2".into(),
            is_error: false,
            images: Vec::new(),
        },
        // 下一轮无签名 tool call：应兜底 skip_thought_signature_validator。
        ModelItem::AssistantToolCall {
            call_id: "c3".into(),
            name: "read".into(),
            input: json!({"path": "c.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "c3".into(),
            content: "ok3".into(),
            is_error: false,
            images: Vec::new(),
        },
    ];
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    let model_parts = contents[base + 1]["parts"].as_array().expect("model parts");
    assert_eq!(model_parts.len(), 4);
    assert_eq!(model_parts[0]["thought"], true);
    assert_eq!(model_parts[0]["thoughtSignature"], "sig-r");
    assert_eq!(model_parts[1]["text"], "calling tools");
    assert_eq!(model_parts[1]["thoughtSignature"], "sig-t");
    assert_eq!(model_parts[2]["thoughtSignature"], "sig-c1");
    assert!(
        model_parts[3].get("thoughtSignature").is_none(),
        "sibling unsigned call after signed call must omit sentinel"
    );
    let next_model_parts = contents[base + 3]["parts"]
        .as_array()
        .expect("next model parts");
    assert_eq!(
        next_model_parts[0]["thoughtSignature"],
        SKIP_THOUGHT_SIGNATURE_VALIDATOR
    );
}

#[test]
fn fit_thinking_budget_clamps_to_half_max_tokens_with_512_floor() {
    assert_eq!(fit_thinking_budget(0, Some(1024)), 0);
    assert_eq!(fit_thinking_budget(-1, Some(1024)), -1);
    assert_eq!(fit_thinking_budget(16_000, None), 16_000);
    assert_eq!(fit_thinking_budget(4_000, Some(10_000)), 4_000);
    assert_eq!(fit_thinking_budget(16_000, Some(10_000)), 5_000);
    assert_eq!(fit_thinking_budget(16_000, Some(600)), 512);
    assert_eq!(fit_thinking_budget(300, Some(600)), 300);
    assert_eq!(fit_thinking_budget(16_000, Some(512)), 0);
    assert_eq!(fit_thinking_budget(300, Some(500)), 0);
}

#[test]
fn contents_of_skips_empty_or_foreign_provider_reasoning_blocks() {
    let mut req = request();
    req.turns = Vec::new();
    let google_sig = encode_google_signature("sig-g").expect("sig");
    req.items = vec![
        ModelItem::UserText("hi".into()),
        ModelItem::AssistantReasoning {
            text: String::new(),
            provider_metadata_json: None,
        },
        ModelItem::AssistantReasoning {
            text: "claude thought".into(),
            provider_metadata_json: Some(r#"{"signature":"anth-sig"}"#.into()),
        },
        ModelItem::AssistantReasoning {
            text: String::new(),
            provider_metadata_json: Some(google_sig),
        },
        ModelItem::AssistantText("ok".into()),
    ];
    let body = body_of(&req);
    let contents = body["contents"].as_array().expect("contents");
    let base = system_rule_prefix(&body);
    let model_parts = contents[base + 1]["parts"].as_array().expect("model parts");
    assert_eq!(model_parts.len(), 2, "only google-signed reasoning + text");
    assert_eq!(model_parts[0]["thought"], true);
    assert_eq!(model_parts[0]["thoughtSignature"], "sig-g");
    assert_eq!(model_parts[1]["text"], "ok");
}

// ------------------------------------------------- 跨帧多调用与身份回归（B1.3 / B1.4 / G1–G3）

/// B1.3 最小失败样本：两帧各自携带一个 `part_index=0` 的不同 `read` 调用。
#[test]
fn separate_frames_with_part_zero_function_calls_keep_both_calls() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    let started: Vec<(String, String, usize)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputStarted {
                call_id,
                name,
                ordinal,
            } => Some((call_id.clone(), name.clone(), *ordinal)),
            _ => None,
        })
        .collect();
    let ended: Vec<(String, String)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputEnded {
                call_id,
                arguments_json,
                ..
            } => Some((call_id.clone(), arguments_json.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        started.len(),
        2,
        "must decode both cross-frame calls: {deltas:?}"
    );
    assert_eq!(ended.len(), 2);
    assert_ne!(started[0].0, started[1].0);
    assert_eq!(vec![started[0].2, started[1].2], vec![0, 1]);
    assert_eq!(
        ended[0],
        (started[0].0.clone(), r#"{"path":"a"}"#.to_string())
    );
    assert_eq!(
        ended[1],
        (started[1].0.clone(), r#"{"path":"b"}"#.to_string())
    );
    assert_eq!(
        deltas
            .iter()
            .filter(|d| matches!(
                d,
                ChatDelta::ResponseFinished {
                    stop: ModelStepStop::ToolCalls
                }
            ))
            .count(),
        1
    );
    assert_eq!(
        deltas
            .iter()
            .filter(|d| matches!(
                d,
                ChatDelta::Finished {
                    reason: StopReason::Complete
                }
            ))
            .count(),
        1
    );
}

/// G1：文本占 part 0、首函数在 part 1（带 thoughtSignature），下一帧从 part 0 开始。
#[test]
fn g1_text_part_zero_then_cross_frame_part_zero_uses_monotonic_slot_and_preserves_signature() {
    let mut decoder = decoder();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"text":"checking"},{"functionCall":{"name":"read","args":{"path":"a"}},"thoughtSignature":"sig-first"}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    let started: Vec<(String, usize)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputStarted {
                call_id, ordinal, ..
            } => Some((call_id.clone(), *ordinal)),
            _ => None,
        })
        .collect();
    let ended: Vec<(String, Option<String>)> = deltas
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputEnded {
                call_id,
                provider_metadata_json,
                ..
            } => Some((call_id.clone(), provider_metadata_json.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 2);
    assert_eq!(started[0], ("gemini-7-0-1-read".to_string(), 0));
    assert_eq!(started[1], ("gemini-7-0-2-read".to_string(), 1));
    assert_eq!(
        extract_google_signature(ended[0].1.as_deref()).as_deref(),
        Some("sig-first")
    );
    assert!(
        ended[1].1.is_none(),
        "sibling must not inherit first signature"
    );
}

/// G2：同帧两个兄弟复用 `f1` 各自保留独立本地 ID；后续帧不得靠歧义 `f1` 猜测。
#[test]
fn g2_same_frame_duplicate_wire_id_keeps_both_and_rejects_ambiguous_followup() {
    let mut decoder = decoder();
    let first = decoder
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}},{"functionCall":{"id":"f1","name":"read","args":{"path":"b"}}}]}}]}"#,
        )
        .expect("same-frame duplicate wire id gets independent local slots");
    let started: Vec<String> = first
        .iter()
        .filter_map(|d| match d {
            ChatDelta::ToolInputStarted { call_id, .. } => Some(call_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 2);
    assert_ne!(started[0], started[1]);

    // 跨帧补发同 ID 同名但无法唯一定位（参数不同）必须报错，不能启动第三次。
    let err = decoder
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"c"}}}]},"finishReason":"STOP"}]}"#,
        )
        .expect_err("ambiguous duplicate wire id followup must fail");
    assert!(err.contains("protocol error"), "{err}");
}

/// G3：无 ID 的 `write(path=a)` 后续同位置追加 `content` 必须报冲突（不能二次写入）；
/// 独立 `read(a)`、`read(b)` 跨帧保留两项。
#[test]
fn g3_no_id_growing_write_snapshot_conflicts_while_independent_reads_keep_both() {
    let mut write_decoder = decoder();
    let first = write_decoder
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"write","args":{"path":"a"}}}]}}]}"#,
        )
        .expect("first write ok");
    assert_eq!(
        first
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        1
    );
    let err = write_decoder
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"write","args":{"path":"a","content":"hello"}}}]},"finishReason":"STOP"}]}"#,
        )
        .expect_err("growing write snapshot without id must fail");
    assert!(err.contains("protocol error"), "{err}");

    let mut read_decoder = decoder();
    let deltas = decode_all(
        &mut read_decoder,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    assert_eq!(
        deltas
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        2
    );
}

/// B1.3 原生 ID 回归：不同 ID 同参保留两项、同 ID 同参幂等、同 ID 异参冲突、混合 ID 回填与丢失 ID。
#[test]
fn native_wire_id_dedup_conflict_backfill_and_lost_id() {
    // 1. 不同 ID 同参：保留两项。
    let mut d1 = decoder();
    let deltas1 = decode_all(
        &mut d1,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"a"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    assert_eq!(
        deltas1
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        2
    );

    // 2. 同 ID 同参（含不同 JSON 键序）：幂等。
    let mut d2 = decoder();
    let deltas2 = decode_all(
        &mut d2,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a","offset":1}}}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"offset":1,"path":"a"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    assert_eq!(
        deltas2
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        1
    );

    // 3. 无 ID -> 补发 f1 -> 再用 f1 改参：第 2 帧回填不重发，第 3 帧报冲突。
    let mut d3 = decoder();
    let f1 = d3
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}]}}]}"#,
        )
        .expect("frame 1");
    assert_eq!(
        f1.iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        1
    );
    let f2 = d3
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
        )
        .expect("frame 2 backfill");
    assert_eq!(
        f2.iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        0,
        "backfill must not emit duplicate call"
    );
    let err3 = d3
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        )
        .expect_err("mutated args for backfilled id must conflict");
    assert!(err3.contains("protocol error"), "{err3}");

    // 4. 反向丢失 ID 不抹掉原有绑定：f1 -> 无 ID 重发 -> f1 改参仍冲突。
    let mut d4 = decoder();
    d4.decode_frame(
        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
    )
    .expect("frame 1");
    let replay = d4
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}}]}}]}"#,
        )
        .expect("frame 2 lost id replay");
    assert_eq!(
        replay
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        0
    );
    let err4 = d4
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        )
        .expect_err("existing id binding must survive lost-id replay");
    assert!(err4.contains("protocol error"), "{err4}");
}

/// B1.4 验收：重建 10 组实测跨帧布局（2+2+3+3+4 × 2 = 28 调用），全部保留且顺序/路径/签名一致；
/// 同帧 `[a,b,c,d]` 与拆帧 `[a,b] [c,d]` 结果等价。
#[test]
fn b1_4_reconstructed_28_calls_and_split_frame_parity() {
    let layouts: [&[&str]; 10] = [
        &["a.env", "b.env"],
        &["a.env", "b.env"],
        &["east.txt", "west.txt"],
        &["east.txt", "west.txt"],
        &["red.cfg", "green.cfg", "blue.cfg"],
        &["red.cfg", "green.cfg", "blue.cfg"],
        &["lib/one.ini", "lib/two.ini", "lib/three.ini"],
        &["lib/one.ini", "lib/two.ini", "lib/three.ini"],
        &["p.txt", "q.txt", "r.txt", "s.txt"],
        &["p.txt", "q.txt", "r.txt", "s.txt"],
    ];
    let mut total_calls = 0usize;
    let mut total_stops = 0usize;
    for (idx, paths) in layouts.iter().enumerate() {
        let mut dec = Decoder::new(100 + idx as u64);
        let frames: Vec<String> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let mut part = json!({
                    "functionCall": {
                        "id": format!("f{}", i + 1),
                        "name": "read",
                        "args": {"path": p}
                    }
                });
                if i == 0 {
                    part["thoughtSignature"] = json!("sig-0");
                }
                let mut cand = json!({
                    "index": 0,
                    "content": {"role": "model", "parts": [part]}
                });
                if i + 1 == paths.len() {
                    cand["finishReason"] = json!("STOP");
                }
                json!({"candidates": [cand]}).to_string()
            })
            .collect();
        let frame_refs: Vec<&str> = frames.iter().map(String::as_str).collect();
        let deltas = decode_all(&mut dec, &frame_refs);
        let ended_paths: Vec<String> = deltas
            .iter()
            .filter_map(|d| match d {
                ChatDelta::ToolInputEnded { arguments_json, .. } => {
                    let v: Value = serde_json::from_str(arguments_json).ok()?;
                    v.get("path").and_then(Value::as_str).map(str::to_string)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            ended_paths,
            paths.iter().map(|s| s.to_string()).collect::<Vec<_>>()
        );
        total_calls += ended_paths.len();
        total_stops += deltas
            .iter()
            .filter(|d| {
                matches!(
                    d,
                    ChatDelta::ResponseFinished {
                        stop: ModelStepStop::ToolCalls
                    }
                )
            })
            .count();
    }
    assert_eq!(total_calls, 28);
    assert_eq!(total_stops, 10);

    // 同帧 [a,b,c,d] 与拆帧 [a,b] [c,d] 均得 4 个有序调用。
    let mut single = Decoder::new(201);
    let d_single = decode_all(
        &mut single,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}},{"functionCall":{"name":"read","args":{"path":"b"}}},{"functionCall":{"name":"read","args":{"path":"c"}}},{"functionCall":{"name":"read","args":{"path":"d"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    let mut split = Decoder::new(202);
    let d_split = decode_all(
        &mut split,
        &[
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a"}}},{"functionCall":{"name":"read","args":{"path":"b"}}}]}}]}"#,
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"c"}}},{"functionCall":{"name":"read","args":{"path":"d"}}}]},"finishReason":"STOP"}]}"#,
        ],
    );
    let args_of = |deltas: &[ChatDelta]| -> Vec<String> {
        deltas
            .iter()
            .filter_map(|d| match d {
                ChatDelta::ToolInputEnded { arguments_json, .. } => Some(arguments_json.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(args_of(&d_single).len(), 4);
    assert_eq!(args_of(&d_single), args_of(&d_split));
}

/// 单帧原子校验：同帧后一个兄弟冲突时，整帧报错且不提交同帧前一个合法兄弟。
#[test]
fn same_frame_sibling_conflict_is_atomic() {
    let mut dec = decoder();
    dec.decode_frame(
        r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f1","name":"read","args":{"path":"a"}}}]}}]}"#,
    )
    .expect("frame 1");
    let err = dec
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}},{"functionCall":{"id":"f1","name":"read","args":{"path":"conflict"}}}]}}]}"#,
        )
        .expect_err("conflicting sibling must reject entire frame");
    assert!(err.contains("protocol error"), "{err}");
    // 确认 f2 未被提前写入状态：后续合法帧仍可正常接收 f2。
    let next = dec
        .decode_frame(
            r#"{"candidates":[{"index":0,"content":{"role":"model","parts":[{"functionCall":{"id":"f2","name":"read","args":{"path":"b"}}}]},"finishReason":"STOP"}]}"#,
        )
        .expect("f2 should still be accepted after rejected frame");
    assert_eq!(
        next.iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputStarted { .. }))
            .count(),
        1
    );
}
