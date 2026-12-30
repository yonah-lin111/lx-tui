//! Responses API 适配测试：请求形状（tools/instructions/历史）、reasoning、工具事件、hosted 拒绝。

use serde_json::{Value, json};

use super::*;
use crate::chat::events::{
    ChatDelta, ChatRequest, ChatTurn, MAX_TOOL_ARGUMENTS_BYTES, ModelItem, ModelStepStop, PartKind,
    StopReason, TOOL_ARGUMENTS_TOO_LARGE_CODE,
};
use crate::chat::transport::tools::{TOOL_INPUT_TRUNCATED_CODE, TOOL_PROTOCOL_ERROR_CODE};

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
        ],
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "example".into(),
            model: "grok".into(),
            variant: Some("high".into()),
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::Chat,
        system_prompt: None,
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    }
}

/// 带工具调用的结构化历史。
fn tool_request() -> ChatRequest {
    let mut req = request();
    req.turns = Vec::new();
    req.items = vec![
        ModelItem::UserText("读 src/main.rs".into()),
        ModelItem::AssistantToolCall {
            call_id: "call_a".into(),
            name: "read".into(),
            input: json!({"path": "src/main.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "call_a".into(),
            content: "1: fn main() {}".into(),
            is_error: false,
            images: Vec::new(),
        },
    ];
    req
}

fn body_of(req: &ChatRequest) -> Value {
    let built = super::build("https://api.example.com/v1", Some("key"), req).expect("build ok");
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

/// 把 delta 收敛成紧凑形式（工具事件 + 响应终态）。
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

#[test]
fn body_uses_input_not_messages() {
    let built =
        super::build("https://api.example.com/v1", Some("key"), &request()).expect("build ok");
    assert_eq!(built.url, "https://api.example.com/v1/responses");
    let body: Value = serde_json::from_str(&built.body).expect("json");
    assert!(body.get("input").is_some(), "Responses 用 input");
    assert!(body.get("messages").is_none(), "不沿用 messages 形状");
    assert_eq!(body["stream"], true);
    assert_eq!(body["model"], "grok");
    // 系统指令：首段进顶层 instructions，其余规则合并成一条前置 user 项。
    let parts =
        crate::chat::transport::SystemPromptParts::split(&crate::chat::prompt::system_prompt());
    assert_eq!(body["instructions"], json!(parts.head));
    assert_eq!(system_rule_prefix(&body), 1);
}

/// ChatGPT Codex 后端要求 `store: false`；普通 OpenAI 兼容端点不携带该字段。
#[test]
fn chatgpt_backend_requires_store_false() {
    let built = super::build(
        "https://chatgpt.com/backend-api/codex",
        Some("key"),
        &request(),
    )
    .expect("build ok");
    let body: Value = serde_json::from_str(&built.body).expect("json");
    assert_eq!(body["store"], false);

    let body = body_of(&request());
    assert!(body.get("store").is_none());
}

/// 前置系统规则项的条数（`role=user` 且以 `<system-instructions>` 开头）。
fn system_rule_prefix(body: &Value) -> usize {
    body["input"]
        .as_array()
        .map(|input| {
            input
                .iter()
                .take_while(|item| {
                    item["role"] == "user"
                        && item["content"]
                            .as_str()
                            .is_some_and(|text| text.starts_with("<system-instructions>"))
                })
                .count()
        })
        .unwrap_or(0)
}

/// `tools` 是扁平函数项（不套 `function`），schema 与 `available_tools()` 一致。
#[test]
fn tools_are_flat_function_items() {
    let body = body_of(&request());
    let tools = body["tools"].as_array().expect("tools array");
    let specs = crate::chat::tools::tools_for(crate::chat::agent::ToolSurface::Main);
    assert_eq!(tools.len(), specs.len());
    for (wire, spec) in tools.iter().zip(specs) {
        assert_eq!(wire["type"], "function");
        assert!(
            wire.get("function").is_none(),
            "Responses 不套 function 包装"
        );
        assert_eq!(wire["name"], spec.name);
        if spec.name == "spawn_agent" {
            assert_eq!(wire["strict"], false);
            assert_eq!(
                wire["parameters"]["required"],
                serde_json::json!(["role", "title", "items"])
            );
            assert!(wire["parameters"]["properties"].get("task").is_none());
        } else if spec.name == "send_input" {
            assert_eq!(wire["strict"], false);
            assert_eq!(
                wire["parameters"]["required"],
                serde_json::json!(["target", "items"])
            );
            assert!(wire["parameters"]["properties"].get("message").is_none());
            assert!(wire["parameters"]["properties"].get("interrupt").is_none());
        } else {
            assert_eq!(wire["description"], spec.description);
            assert_eq!(wire["parameters"], spec.parameters());
        }
    }
}

/// 纯文本回退：input 与旧行为逐字一致。
#[test]
fn plain_text_input_is_unchanged() {
    let body = body_of(&request());
    // 系统规则段作为前置 user 项；去掉它们之后，编码与旧行为逐字一致。
    let input = body["input"].as_array().expect("input");
    let tail: Vec<&Value> = input.iter().skip(system_rule_prefix(&body)).collect();
    assert_eq!(
        tail,
        vec![
            &json!({"role": "user", "content": "问"}),
            &json!({"role": "assistant", "content": "答"}),
        ]
    );
}

/// 结构化历史：function_call 输出项 + function_call_output 输入项成对编码。
#[test]
fn tool_history_encodes_function_call_items() {
    let body = body_of(&tool_request());
    let input = body["input"].as_array().expect("input");
    // 系统规则段前置（首段已进 instructions），其后才是历史项。
    let offset = system_rule_prefix(&body);
    assert_eq!(input.len(), offset + 3);
    assert_eq!(input[offset]["role"], "user");
    // function_call：call_id/name/arguments（JSON 字符串，只序列化一次）。
    assert_eq!(input[offset + 1]["type"], "function_call");
    assert_eq!(input[offset + 1]["call_id"], "call_a");
    assert_eq!(input[offset + 1]["name"], "read");
    let arguments = input[offset + 1]["arguments"]
        .as_str()
        .expect("arguments string");
    assert_eq!(
        serde_json::from_str::<Value>(arguments).expect("parse"),
        json!({"path": "src/main.rs"})
    );
    // function_call_output：只用 call_id 关联。
    assert_eq!(input[offset + 2]["type"], "function_call_output");
    assert_eq!(input[offset + 2]["call_id"], "call_a");
    assert_eq!(input[offset + 2]["output"], "1: fn main() {}");
    assert!(input[offset + 2].get("name").is_none());
}

#[test]
fn variant_maps_reasoning_structure() {
    let mut req = request();
    req.variant_params = Some(json!({
        "reasoningEffort": "high",
    }));
    let body = body_of(&req);
    assert_eq!(body["reasoning"]["effort"], "high");
    assert_eq!(
        body["reasoning"]["summary"], "auto",
        "reasoningEffort must default summary to auto"
    );
    assert_eq!(
        body["include"],
        json!(["reasoning.encrypted_content"]),
        "reasoning must default include to reasoning.encrypted_content"
    );
}

#[test]
fn no_variant_sends_no_reasoning() {
    assert!(body_of(&request()).get("reasoning").is_none());
}

// ---------------------------------------------------------------- 解码

#[test]
fn summary_and_raw_reasoning_kept_separate_with_metadata() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_text.delta","delta":"正文"}"#,
            r#"{"type":"response.reasoning_summary_text.delta","delta":"摘要"}"#,
            r#"{"type":"response.reasoning_text.delta","delta":"原始"}"#,
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":5,"output_tokens":2}}}"#,
        ],
    );
    // 正文不混入 reasoning；summary/raw 各自独立 part 且带来源。
    let parts: Vec<(PartKind, String, Option<String>)> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Part(part) => Some((
                part.kind,
                part.text.clone(),
                part.metadata
                    .as_ref()
                    .and_then(|metadata| metadata.get("source"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        parts,
        vec![
            (PartKind::Text, "正文".into(), None),
            (PartKind::Reasoning, "摘要".into(), Some("summary".into())),
            (PartKind::Reasoning, "原始".into(), Some("raw".into())),
        ]
    );
    assert!(deltas.iter().any(|delta| matches!(
        delta,
        ChatDelta::Usage(usage) if usage.input == Some(5) && usage.output == Some(2)
    )));
    // 无工具：ResponseFinished{Final} + Finished。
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

/// 单工具调用：output_item.added → arguments delta(s) → done → completed。
#[test]
fn single_function_call_full_sequence() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.delta","item_id":"item-1","output_index":0,"delta":"{\"path\":"}"#,
            r#"{"type":"response.function_call_arguments.delta","item_id":"item-1","output_index":0,"delta":"\"a.rs\"}"}"#,
            r#"{"type":"response.function_call_arguments.done","item_id":"item-1","output_index":0,"arguments":"{\"path\":\"a.rs\"}"}"#,
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":7,"output_tokens":3}}}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:call_a:read:0".to_string(),
            "delta:call_a:{\"path\":".to_string(),
            "delta:call_a:\"a.rs\"}".to_string(),
            "ended:call_a:{\"path\":\"a.rs\"}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// 同响应两个工具：ordinal = output_index，收尾按 ordinal 顺序。
#[test]
fn two_function_calls_keep_output_index_order() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":1,"item":{"id":"item-2","type":"function_call","call_id":"call_b","name":"write","arguments":""}}"#,
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{\"path\":\"a\"}"}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":1,"arguments":"{\"path\":\"b\",\"content\":\"\"}"}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    // 两个 done 都到达后 completed 不再重复发 Ended。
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
            ("call_a".to_string(), "{\"path\":\"a\"}".to_string()),
            (
                "call_b".to_string(),
                "{\"path\":\"b\",\"content\":\"\"}".to_string()
            ),
        ]
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::ToolCalls
    }));
}

/// reasoning → tool → reasoning → text 交错（summary/raw 两种 reasoning）。
#[test]
fn reasoning_tool_reasoning_text_interleaving() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.reasoning_summary_text.delta","delta":"先想"}"#,
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{\"path\":\"a\"}"}"#,
            r#"{"type":"response.reasoning_text.delta","delta":"再想"}"#,
            r#"{"type":"response.output_text.delta","delta":"正文"}"#,
            r#"{"type":"response.completed","response":{}}"#,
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
            "started:call_a",
            "ended:call_a",
            "part:Reasoning:再想",
            "part:Text:正文",
            "response:ToolCalls",
            "finished:complete",
        ]
    );
}

/// `arguments.done` 缺 delta 也能闭合；EOF 前未闭合属于截断。
#[test]
fn done_without_deltas_closes_call() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{}"}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:call_a:read:0".to_string(),
            "ended:call_a:{}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// `response.completed` 时仍有未闭合调用：先补 Ended 再 ResponseFinished（设计 §17）。
#[test]
fn completed_closes_open_calls_then_finishes() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{}"}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:call_a:read:0".to_string(),
            "delta:call_a:{}".to_string(),
            "ended:call_a:{}".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
}

/// hosted tool（web_search_call 等）不得当成本地调用执行。
#[test]
fn hosted_tool_item_is_rejected() {
    let mut decoder = Decoder::default();
    let error = decoder
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"ws-1","type":"web_search_call","status":"completed"}}"#,
        )
        .expect_err("hosted tool rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
    assert!(error.contains("web_search_call"), "{error}");
}

/// 普通输出项（message / reasoning）被忽略，不影响工具流程。
#[test]
fn non_call_output_items_are_ignored() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"msg-1","type":"message","role":"assistant","content":[]}}"#,
            r#"{"type":"response.output_item.added","output_index":1,"item":{"id":"rs-1","type":"reasoning","summary":[]}}"#,
            r#"{"type":"response.output_text.delta","delta":"ok"}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    assert_eq!(
        deltas
            .iter()
            .filter(|delta| matches!(delta, ChatDelta::ToolInputStarted { .. }))
            .count(),
        0
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::Final
    }));
}

/// 协议闭合时畸形 JSON：`arguments.done` 不杀流，发出 `ToolInputEnded` 交由 `agent_loop` 纠错；
/// 围栏/重复拼接的合法 JSON 对象在发出前无损修复。
#[test]
fn malformed_arguments_defer_on_done_and_wrapped_json_normalizes() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{\"path\":"}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:call_a:read:0".to_string(),
            "ended:call_a:{\"path\":".to_string(),
            "response:ToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );

    let mut normalized = Decoder::default();
    let deltas = decode_all(
        &mut normalized,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_b","name":"read","arguments":""}}"#,
            r#"{"type":"response.output_item.done","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_b","name":"read","arguments":"{\"path\":\"a.rs\"}{\"path\":\"a.rs\"}"}}"#,
            r#"{"type":"response.completed","response":{}}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ToolInputEnded {
        call_id: "call_b".into(),
        arguments_json: r#"{"path":"a.rs"}"#.into(),
        provider_metadata_json: None,
    }));
}

/// 参数超限：delta 累计超限立即失败。
#[test]
fn oversized_arguments_fail_with_too_large_code() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"write","arguments":""}}"#,
        )
        .expect("added frame");
    let big = "x".repeat(MAX_TOOL_ARGUMENTS_BYTES + 1);
    let frame = format!(
        r#"{{"type":"response.function_call_arguments.delta","output_index":0,"delta":"{big}"}}"#
    );
    let error = decoder
        .decode_frame(&frame)
        .expect_err("too large rejected");
    assert_eq!(error, TOOL_ARGUMENTS_TOO_LARGE_CODE);
}

/// function_call 项缺 call_id：协议错误（不合成假 ID）。
#[test]
fn function_call_without_call_id_is_protocol_error() {
    let mut decoder = Decoder::default();
    let error = decoder
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","name":"read","arguments":""}}"#,
        )
        .expect_err("missing call_id rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// EOF 时未闭合：`has_open_tool_input` 为真（client 报截断）。
#[test]
fn eof_with_open_tool_input_is_reported() {
    let mut decoder = Decoder::default();
    decoder
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"read","arguments":""}}"#,
        )
        .expect("added frame");
    assert!(decoder.has_open_tool_input());
    assert_eq!(TOOL_INPUT_TRUNCATED_CODE, "tool input truncated");
}

#[test]
fn response_failed_maps_to_failed_stop() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[r#"{"type":"response.failed","response":{"error":{"message":"server busy"}}}"#],
    );
    assert!(matches!(
        deltas.last(),
        Some(ChatDelta::Finished {
            reason: StopReason::Failed { code }
        }) if code.contains("server busy")
    ));
}

#[test]
fn eof_without_completed_is_protocol_error() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[r#"{"type":"response.output_text.delta","delta":"x"}"#],
    );
    assert_eq!(
        deltas.last(),
        Some(&ChatDelta::Finished {
            reason: StopReason::Failed {
                code: "stream ended without completion".into()
            }
        })
    );
}

/// `response.incomplete` 且存在工具调用：闭合剩余开放调用（不补 `{}`）并发 `TruncatedToolCalls`；
/// 无工具调用时保持 `Final`。
#[test]
fn incomplete_with_calls_emits_truncated_tool_calls_and_without_calls_emits_final() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_a","name":"curr_time","arguments":""}}"#,
            r#"{"type":"response.output_item.added","output_index":1,"item":{"id":"item-2","type":"function_call","call_id":"call_b","name":"write","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"path\":\"cut"}"#,
            r#"{"type":"response.incomplete","response":{}}"#,
        ],
    );
    assert_eq!(
        trace(&deltas),
        vec![
            "started:call_a:curr_time:0".to_string(),
            "started:call_b:write:1".to_string(),
            "delta:call_b:{\"path\":\"cut".to_string(),
            "ended:call_a:".to_string(),
            "ended:call_b:{\"path\":\"cut".to_string(),
            "response:TruncatedToolCalls".to_string(),
            "finished:complete".to_string(),
        ]
    );
    assert!(decoder.has_completion());
    assert!(!decoder.has_open_tool_input());

    // 无工具调用时 `response.incomplete` 仍发 `Final` + `Complete`。
    let mut text_only = Decoder::default();
    let deltas = decode_all(
        &mut text_only,
        &[
            r#"{"type":"response.output_text.delta","delta":"partial"}"#,
            r#"{"type":"response.incomplete","response":{}}"#,
        ],
    );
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
fn api_error_event_is_rejected() {
    let mut decoder = Decoder::default();
    let error = decoder
        .decode_frame(r#"{"type":"error","message":"bad request"}"#)
        .expect_err("error event rejected");
    assert!(error.contains("bad request"));
}

#[test]
fn model_level_transport_overrides_provider_type() {
    // 请求构造入口由 transport 字符串决定（模型级 openai-responses 覆盖 provider type）。
    let request = super::super::build_request(
        "openai-responses",
        "https://api.example.com/v1",
        Some("key"),
        &request(),
    );
    assert!(request.is_ok());
    assert!(request.expect("ok").url.ends_with("/responses"));
}

/// 用量只报**本响应**的实际值：两次采样各自解码，由上层累加。
#[test]
fn usage_is_reported_per_response_only() {
    let mut first = Decoder::default();
    let first_deltas = decode_all(
        &mut first,
        &[
            r#"{"type":"response.output_text.delta","delta":"a"}"#,
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":10,"output_tokens":2}}}"#,
        ],
    );
    let mut second = Decoder::default();
    let second_deltas = decode_all(
        &mut second,
        &[
            r#"{"type":"response.output_text.delta","delta":"b"}"#,
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":40,"output_tokens":5}}}"#,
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

// ------------------------------------------------- G8 核查：原生 ID 跨响应唯一

/// **G8 核查**：Responses 的 call ID 来自 `item.call_id`，解码器不自造 ID；
/// 两次响应（两个解码器）都直接用供应商给的 ID。
#[test]
fn call_ids_come_from_item_call_id_not_from_the_decoder() {
    let frames = &[
        r#"{"type":"response.output_item.added","output_index":0,"item":{"id":"item-1","type":"function_call","call_id":"call_srv_1","name":"read","arguments":""}}"#,
        r#"{"type":"response.function_call_arguments.done","output_index":0,"arguments":"{\"path\":\"a\"}"}"#,
        r#"{"type":"response.completed","response":{}}"#,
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
    assert_eq!(ids_of(frames), vec!["call_srv_1".to_string()]);
    // 同一份 wire 帧进两个解码器 → 同一个供应商 ID（解码器不参与生成）。
    assert_eq!(ids_of(frames), ids_of(frames));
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
fn multimodal_user_content_encodes_input_text_and_input_image() {
    let mut req = request();
    req.turns = Vec::new();
    let image_bytes = vec![1, 2, 3];
    req.items = vec![ModelItem::UserContent {
        text: "Examine this".into(),
        images: vec![crate::chat::events::ModelImage {
            mime: "image/png".into(),
            bytes: std::sync::Arc::new(image_bytes),
        }],
    }];
    let body = body_of(&req);
    let input = body["input"].as_array().expect("input");
    let user_item = input
        .iter()
        .find(|item| item["role"] == "user" && item["content"].is_array())
        .expect("user item with array content");
    let content = user_item["content"].as_array().expect("content parts");
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], "input_text");
    assert_eq!(content[0]["text"], "Examine this");
    assert_eq!(content[1]["type"], "input_image");
    let url = content[1]["image_url"].as_str().expect("image_url");
    assert!(url.starts_with("data:image/png;base64,"));
}

#[test]
fn tool_result_images_are_encoded_as_input_image_parts() {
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
    let output = body["input"]
        .as_array()
        .expect("input")
        .iter()
        .find(|item| item["type"] == "function_call_output")
        .expect("output item");
    assert_eq!(output["output"][0]["type"], "input_text");
    assert_eq!(output["output"][1]["type"], "input_image");
    assert!(
        output["output"][1]["image_url"]
            .as_str()
            .is_some_and(|url| url.starts_with("data:image/png;base64,"))
    );
}

#[test]
fn native_responses_text_with_think_tags_never_splits_into_reasoning() {
    let mut decoder = Decoder::default();
    let deltas = decode_all(
        &mut decoder,
        &[
            r#"{"type":"response.output_text.delta","delta":"Literal `<think>` and <thinking> stay text."}"#,
            r#"{"type":"response.completed","response":{"status":"completed"}}"#,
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

/// W5a：Responses 协议解析 `input_tokens_details.cache_write_tokens` 及四端同价夹具（G / O1 / O2 / A）。
#[test]
fn responses_parses_cache_write_tokens_and_four_provider_fixtures_close_exactly() {
    use crate::chat::transport::StreamDecoder;

    // 1. O2 (OpenAI Responses): input=12000, cached=10000, cache_write=500, output=400 -> $0.014000
    let mut o2_dec = Decoder::default();
    let o2_deltas = decode_all(
        &mut o2_dec,
        &[
            r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":12000,"output_tokens":400,"input_tokens_details":{"cached_tokens":10000,"cache_write_tokens":500}}}}"#,
        ],
    );
    let o2_usage = o2_deltas
        .iter()
        .find_map(|d| match d {
            ChatDelta::Usage(u) => Some(*u),
            _ => None,
        })
        .expect("O2 usage");
    assert_eq!(o2_usage.input, Some(12_000));
    assert_eq!(o2_usage.cache_read, Some(10_000));
    assert_eq!(o2_usage.cache_write, Some(500));
    assert_eq!(o2_usage.output, Some(400));

    // 2. G (Google): prompt=12000, cached=10000, candidates=300, thoughts=100 -> $0.013500
    let mut g_dec = crate::chat::transport::google::Decoder::default();
    let g_deltas = g_dec
        .decode_frame(
            r#"{"candidates":[{"content":{"parts":[{"text":"ok"}],"role":"model"},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":12000,"cachedContentTokenCount":10000,"candidatesTokenCount":300,"thoughtsTokenCount":100}}"#,
        )
        .expect("google frame");
    let g_usage = g_deltas
        .iter()
        .find_map(|d| match d {
            ChatDelta::Usage(u) => Some(*u),
            _ => None,
        })
        .expect("G usage");
    assert_eq!(g_usage.input, Some(12_000));
    assert_eq!(g_usage.cache_read, Some(10_000));
    assert_eq!(g_usage.cache_write, None);
    assert_eq!(g_usage.output, Some(400));

    // 3. O1 (OpenAI Chat): prompt=12000, cached=10000, completion=400, reasoning=100 -> $0.013500
    let mut o1_dec = crate::chat::transport::openai::Decoder::default();
    let o1_deltas = o1_dec
        .decode_frame(
            r#"{"choices":[],"usage":{"prompt_tokens":12000,"completion_tokens":400,"prompt_tokens_details":{"cached_tokens":10000},"completion_tokens_details":{"reasoning_tokens":100}}}"#,
        )
        .expect("openai chat frame");
    let o1_usage = o1_deltas
        .iter()
        .find_map(|d| match d {
            ChatDelta::Usage(u) => Some(*u),
            _ => None,
        })
        .expect("O1 usage");
    assert_eq!(o1_usage.input, Some(12_000));
    assert_eq!(o1_usage.cache_read, Some(10_000));
    assert_eq!(o1_usage.output, Some(400));

    // 4. A (Anthropic): input=1500, cache_read=10000, cache_creation=500, output=400 -> I=12000, $0.014000
    let mut a_dec = crate::chat::transport::anthropic::Decoder::default();
    let mut a_deltas = a_dec
        .decode_frame(
            r#"{"type":"message_start","message":{"usage":{"input_tokens":1500,"cache_read_input_tokens":10000,"cache_creation_input_tokens":500,"output_tokens":0}}}"#,
        )
        .expect("anthropic start");
    a_deltas.extend(
        a_dec
            .decode_frame(
                r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":400}}"#,
            )
            .expect("anthropic delta"),
    );
    let mut a_input = None;
    let mut a_read = None;
    let mut a_write = None;
    let mut a_out = None;
    for d in &a_deltas {
        if let ChatDelta::Usage(u) = d {
            if u.input.is_some() {
                a_input = u.input;
            }
            if u.cache_read.is_some() {
                a_read = u.cache_read;
            }
            if u.cache_write.is_some() {
                a_write = u.cache_write;
            }
            if u.output.is_some() {
                a_out = u.output;
            }
        }
    }
    let a_usage = crate::db::chat::Usage {
        input: a_input,
        output: a_out,
        cache_read: a_read,
        cache_write: a_write,
        reasoning: None,
        reported_cost_nano_usd: None,
    };
    assert_eq!(a_usage.input, Some(12_000));
    assert_eq!(a_usage.cache_read, Some(10_000));
    assert_eq!(a_usage.cache_write, Some(500));
    assert_eq!(a_usage.output, Some(400));

    // 统一同价复算（通过生产计价函数 UsageRates::compute_with_reported：pF=3, pR=0.15, pW=4, pO=15 USD/M）：
    let pricing = crate::config::ai::ModelPricing {
        input: Some(3.0),
        output: Some(15.0),
        cache_read: Some(0.15),
        cache_write: Some(4.0),
        tiers: Vec::new(),
    };
    let price = |u: &crate::db::chat::Usage| -> f64 {
        crate::db::usage::UsageRates::compute_with_reported(
            u.input.unwrap_or(0),
            u.output.unwrap_or(0),
            u.cache_read.unwrap_or(0),
            u.cache_write.unwrap_or(0),
            Some(&pricing),
            u.reported_cost_nano_usd,
        )
        .total_cost_usd
        .expect("priced fixture")
    };
    assert!((price(&g_usage) - 0.0135).abs() < 1e-12);
    assert!((price(&o1_usage) - 0.0135).abs() < 1e-12);
    assert!((price(&o2_usage) - 0.0140).abs() < 1e-12);
    assert!((price(&a_usage) - 0.0140).abs() < 1e-12);
}

// ------------------------------------------------- B5.1 / R1–R4 绑定与终帧核对回归

/// R1 / B5.1：`arguments.done` 的 `output_index` 与 `item_id` 互换必须在发出错误 `Ended` 前拒绝；
/// `output_item.done` 改写 `call_id` 或工具名同样拒绝；重复一致的 `done` 保持幂等。
#[test]
fn r1_swapped_index_and_item_id_or_mutated_done_is_rejected_and_duplicate_done_is_idempotent() {
    let mut dec = Decoder::default();
    dec.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
    )
    .expect("added a");
    dec.decode_frame(
        r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":""}}"#,
    )
    .expect("added b");
    let err = dec
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":1,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
        )
        .expect_err("swapped output_index and item_id must fail");
    assert!(err.contains("protocol error"), "{err}");

    // output_item.done 改写 call_id 或工具名必须报错。
    let mut dec2 = Decoder::default();
    dec2.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
    )
    .expect("added a");
    let err2 = dec2
        .decode_frame(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"other","name":"read","arguments":"{\"path\":\"a\"}"}}"#,
        )
        .expect_err("mutated call_id in output_item.done must fail");
    assert!(err2.contains("protocol error"), "{err2}");

    // 重复且一致的 done 保持幂等，只发一次 Ended。
    let mut dec3 = Decoder::default();
    let d1 = dec3
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
        )
        .expect("added");
    assert_eq!(d1.len(), 1);
    let d2 = dec3
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\",\"offset\":1}"}"#,
        )
        .expect("first done");
    assert_eq!(
        d2.iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputEnded { .. }))
            .count(),
        1
    );
    let d3 = dec3
        .decode_frame(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"offset\":1,\"path\":\"a\"}"}}"#,
        )
        .expect("duplicate semantically equal done is idempotent");
    assert_eq!(
        d3.iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputEnded { .. }))
            .count(),
        0
    );
    // 重复 done 改写参数必须报错。
    let err_conflict = dec3
        .decode_frame(
            r#"{"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"path\":\"b\"}"}}"#,
        )
        .expect_err("conflicting arguments on duplicate done must fail");
    assert!(err_conflict.contains("protocol error"), "{err_conflict}");
}

/// R2：缺索引 added 随后补索引、同 item 跨槽冲突、孤立无身份 done。
#[test]
fn r2_missing_index_backfill_cross_slot_item_conflict_and_orphan_done() {
    // 缺索引 added 随后首次补齐 output_index。
    let mut dec = Decoder::default();
    dec.decode_frame(
        r#"{"type":"response.output_item.added","item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
    )
    .expect("added without output_index");
    let deltas = dec
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":2,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
        )
        .expect("backfill output_index via unique item_id");
    assert_eq!(
        deltas
            .iter()
            .filter(|d| matches!(d, ChatDelta::ToolInputEnded { call_id, .. } if call_id == "a"))
            .count(),
        1
    );

    // 同一 item.id 绑定到两个不同槽必须拒绝。
    let mut dec2 = Decoder::default();
    dec2.decode_frame(
        r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"dup","call_id":"a","name":"read","arguments":""}}"#,
    )
    .expect("added 0");
    let err = dec2
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"dup","call_id":"b","name":"read","arguments":""}}"#,
        )
        .expect_err("duplicate item_id across slots must fail");
    assert!(err.contains("protocol error"), "{err}");

    // 孤立无身份 output_item.done 必须显式报错（不得静默忽略）。
    let mut dec3 = Decoder::default();
    let err_orphan = dec3
        .decode_frame(
            r#"{"type":"response.output_item.done","item":{"type":"function_call","id":"ghost","arguments":"{\"path\":\"x\"}"}}"#,
        )
        .expect_err("orphan output_item.done without output_index/call_id must fail");
    assert!(err_orphan.contains("protocol error"), "{err_orphan}");
}

/// R3：`response.completed` 的 `output` 缺失 / null / `[]` / 仅 message / 遗漏或多余函数 / 不同顺序。
#[test]
fn r3_completed_output_set_verification_cases() {
    // 1. output 缺失与 null 均跳过集合校验。
    for completed in [
        r#"{"type":"response.completed","response":{"status":"completed"}}"#,
        r#"{"type":"response.completed","response":{"status":"completed","output":null}}"#,
    ] {
        let mut dec = Decoder::default();
        let deltas = decode_all(
            &mut dec,
            &[
                r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
                r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
                completed,
            ],
        );
        assert!(deltas.contains(&ChatDelta::ResponseFinished {
            stop: ModelStepStop::ToolCalls
        }));
    }

    // 2. output 为 [] 但已登记函数 -> 报缺项错误。
    let mut dec_empty = Decoder::default();
    dec_empty
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
        )
        .expect("added");
    dec_empty
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
        )
        .expect("done");
    let err_empty = dec_empty
        .decode_frame(
            r#"{"type":"response.completed","response":{"status":"completed","output":[]}}"#,
        )
        .expect_err("empty output array with registered call must fail");
    assert!(err_empty.contains("protocol error"), "{err_empty}");

    // 3. output 列出 a/b 而增量只收到 a -> 识别未知/漏项。
    let mut dec_missing = Decoder::default();
    dec_missing
        .decode_frame(
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
        )
        .expect("added");
    dec_missing
        .decode_frame(
            r#"{"type":"response.function_call_arguments.done","output_index":0,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
        )
        .expect("done");
    let err_extra = dec_missing
        .decode_frame(
            r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"path\":\"a\"}"},{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":"{\"path\":\"b\"}"}]}}"#,
        )
        .expect_err("unknown function_call in completed output must fail");
    assert!(err_extra.contains("protocol error"), "{err_extra}");

    // 4. output 含非函数项（message）且函数顺序重排：通过校验且不改变已确定调用归属。
    let mut dec_reordered = Decoder::default();
    let deltas = decode_all(
        &mut dec_reordered,
        &[
            r#"{"type":"response.output_item.added","output_index":0,"item":{"type":"message","id":"msg1"}}"#,
            r#"{"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":""}}"#,
            r#"{"type":"response.output_item.added","output_index":2,"item":{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":""}}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":1,"item_id":"ita","arguments":"{\"path\":\"a\"}"}"#,
            r#"{"type":"response.function_call_arguments.done","output_index":2,"item_id":"itb","arguments":"{\"path\":\"b\"}"}"#,
            r#"{"type":"response.completed","response":{"status":"completed","output":[{"type":"message","id":"msg1"},{"type":"function_call","id":"itb","call_id":"b","name":"read","arguments":"{\"path\":\"b\"}"},{"type":"function_call","id":"ita","call_id":"a","name":"read","arguments":"{\"path\":\"a\"}"}]}}"#,
        ],
    );
    assert!(deltas.contains(&ChatDelta::ResponseFinished {
        stop: ModelStepStop::ToolCalls
    }));
}
