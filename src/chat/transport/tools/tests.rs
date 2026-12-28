//! 共用工具请求定义与参数缓冲测试（离线：不访问任何真实 API）。

use crate::chat::agent::ToolSurface;
use serde_json::{Value, json};

use super::*;
use crate::chat::events::{ModelItem, TOOL_ARGUMENTS_TOO_LARGE_CODE};
use crate::chat::tools::available_tools;

/// 四种 wire 形状都必须与 `available_tools()`（`ToolSurface::HybridMain`）一一对应，且 schema 逐字一致。
#[test]
fn chat_tools_wrap_function_and_match_schema() {
    let tools = openai_chat_tools(&crate::chat::tools::builtin_tools(ToolSurface::HybridMain));
    let tools = tools.as_array().expect("array");
    assert_eq!(tools.len(), available_tools().len());
    for (wire, spec) in tools.iter().zip(available_tools()) {
        assert_eq!(wire["type"], "function");
        assert_eq!(wire["function"]["name"], spec.name);
        assert_eq!(wire["function"]["description"], spec.description);
        assert_eq!(wire["function"]["parameters"], spec.parameters());
    }
}

#[test]
fn responses_tools_are_flat() {
    let tools = openai_responses_tools(&crate::chat::tools::builtin_tools(ToolSurface::HybridMain));
    let tools = tools.as_array().expect("array");
    assert_eq!(tools.len(), available_tools().len());
    for (wire, spec) in tools.iter().zip(available_tools()) {
        assert_eq!(wire["type"], "function");
        // Responses 是扁平形状：name/description 在顶层，没有 function 包装。
        assert!(wire.get("function").is_none());
        assert_eq!(wire["name"], spec.name);
        if spec.name == "spawn_agent" {
            assert_eq!(wire["strict"], false);
            let params = &wire["parameters"];
            assert_eq!(
                params["required"],
                serde_json::json!(["role", "title", "items"])
            );
            assert!(
                params["properties"].get("task").is_none(),
                "C-01: Responses 不平铺 task"
            );
            assert!(
                params["properties"]["items"]["items"]["anyOf"].is_array(),
                "C-01: items.items 必须使用 anyOf 三分支"
            );
            assert_eq!(
                params["properties"]["thoroughness"]["enum"],
                serde_json::json!(["quick", "medium", "very_thorough", null])
            );
        } else if spec.name == "send_input" {
            assert_eq!(wire["strict"], false);
            let params = &wire["parameters"];
            assert_eq!(params["required"], serde_json::json!(["target", "items"]));
            assert!(
                params["properties"].get("message").is_none(),
                "C-01: Responses 不平铺 message"
            );
            assert!(
                params["properties"].get("interrupt").is_none(),
                "C-01: Responses 只用 delivery"
            );
            assert_eq!(
                params["properties"]["delivery"]["enum"],
                serde_json::json!(["steer", "queue", "interrupt", null])
            );
        } else {
            assert_eq!(wire["parameters"], spec.parameters());
        }
    }
}

#[test]
fn responses_spawn_preserves_enriched_roles_and_does_not_mutate_frozen_decl() {
    let mut subagents = crate::config::subagents::SubagentsSection::default();
    subagents
        .roles
        .push(crate::config::subagents::CustomRoleConfig {
            name: "auditor".into(),
            base_role: crate::config::subagents::BaseRole::Explorer,
            description: "Security auditor".into(),
            system_prompt: "Audit code.".into(),
            model: None,
            lock_model: false,
            capabilities: Default::default(),
            nickname_candidates: Vec::new(),
            is_project_scoped: false,
        });
    let mut decls = crate::chat::tools::builtin_tools(ToolSurface::Main);
    for decl in &mut decls {
        crate::chat::tools::enrich_spawn_tool_decl(decl, &subagents);
    }
    let frozen_before = decls.clone();

    let responses_wire = openai_responses_tools(&decls);
    let chat_wire = openai_chat_tools(&decls);
    assert_eq!(
        decls, frozen_before,
        "C-09: 序列化不得就地修改冻结 ToolDecl"
    );

    let spawn_resp = responses_wire
        .as_array()
        .expect("array")
        .iter()
        .find(|t| t["name"] == "spawn_agent")
        .expect("spawn_agent");
    assert_eq!(spawn_resp["strict"], false);
    assert!(
        spawn_resp["description"]
            .as_str()
            .expect("desc")
            .contains("`auditor`"),
        "C-09: 动态角色说明必须保留"
    );
    let role_enum = spawn_resp["parameters"]["properties"]["role"]["enum"]
        .as_array()
        .expect("role enum");
    assert!(
        role_enum.iter().any(|v| v == "auditor"),
        "C-09: 自定义角色枚举必须保留"
    );
    // 非 Responses 协议仍保留旧声明（含 task）。
    let spawn_chat = chat_wire
        .as_array()
        .expect("array")
        .iter()
        .find(|t| t["function"]["name"] == "spawn_agent")
        .expect("spawn_agent");
    assert!(
        spawn_chat["function"]["parameters"]["properties"]
            .get("task")
            .is_some(),
        "C-08/C-09: 非 Responses 协议不受影响"
    );
}

#[test]
fn anthropic_tools_use_input_schema() {
    let tools = anthropic_tools(&crate::chat::tools::builtin_tools(ToolSurface::HybridMain));
    let tools = tools.as_array().expect("array");
    assert_eq!(tools.len(), available_tools().len());
    for (wire, spec) in tools.iter().zip(available_tools()) {
        assert_eq!(wire["name"], spec.name);
        assert_eq!(wire["input_schema"], spec.parameters());
        assert!(wire.get("parameters").is_none());
    }
}

#[test]
fn google_tools_use_function_declarations() {
    let tools = google_tools(&crate::chat::tools::builtin_tools(ToolSurface::HybridMain));
    let declarations = tools[0]["functionDeclarations"]
        .as_array()
        .expect("declarations");
    assert_eq!(declarations.len(), available_tools().len());
    for (wire, spec) in declarations.iter().zip(available_tools()) {
        assert_eq!(wire["name"], spec.name);
        assert_eq!(
            wire["parameters"],
            crate::mcp::trim_for_gemini(&spec.parameters())
        );
        assert!(
            !wire["parameters"]
                .to_string()
                .contains("additionalProperties"),
            "{} leaked additionalProperties: {}",
            spec.name,
            wire["parameters"]
        );
    }
}

/// 能力类 4xx/501 才归类为“不支持工具”；认证/限流/冲突/超时保持原错误。
#[test]
fn only_capability_statuses_count_as_tools_unsupported() {
    for status in [400_u16, 404, 405, 415, 422, 501] {
        assert!(is_tools_unsupported_status(status), "status {status}");
    }
    for status in [401_u16, 403, 408, 409, 429, 500, 502, 503] {
        assert!(!is_tools_unsupported_status(status), "status {status}");
    }
}

/// 参数跨帧累计、结束补 `{}`、超限立即失败。
#[test]
fn buffer_accumulates_cross_frame_arguments() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_a", "read").expect("identify");
    assert_eq!(
        buffer.take_start(0),
        Some(("call_a".to_string(), "read".to_string()))
    );
    assert_eq!(buffer.take_start(0), None, "Started 只发一次");
    assert!(buffer.push_delta(0, "{\"path\":").is_ok());
    assert_eq!(buffer.take_emittable(0), "{\"path\":");
    assert!(buffer.push_delta(0, "\"a.rs\"}").is_ok());
    assert_eq!(buffer.take_emittable(0), "\"a.rs\"}");
    assert_eq!(buffer.take_emittable(0), "");
    let (call_id, arguments) = buffer.end(0).expect("end");
    assert_eq!(call_id, "call_a");
    assert_eq!(arguments, "{\"path\":\"a.rs\"}");
    assert!(!buffer.has_open());
    assert!(buffer.has_calls());
}

#[test]
fn buffer_empty_arguments_become_empty_object() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(1, "call_b", "search").expect("identify");
    let (_, arguments) = buffer.end(1).expect("end");
    assert_eq!(arguments, "{}");
}

#[test]
fn buffer_rejects_duplicate_call_id_on_another_ordinal() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_a", "read").expect("identify");
    let error = buffer
        .identify(1, "call_a", "read")
        .expect_err("duplicate id rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
}

/// 缺 call ID 的未闭合调用不能在完成事件里被“补齐”一个假 ID。
#[test]
fn buffer_rejects_unclosed_call_without_id() {
    let mut buffer = ToolCallBuffer::default();
    buffer.bind_name(0, "read").expect("name bound");
    buffer.push_delta(0, "{}").expect("delta");
    let error = buffer.end_all_open().expect_err("missing id rejected");
    assert!(error.contains("no call id"), "{error}");
}

#[test]
fn buffer_rejects_changed_name_for_same_call() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_a", "read").expect("identify");
    let error = buffer
        .identify(0, "call_a", "write")
        .expect_err("name change rejected");
    assert!(error.contains("changed name"), "{error}");
}

#[test]
fn buffer_fails_fast_when_arguments_exceed_limit() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_a", "write").expect("identify");
    let chunk = "x".repeat(MAX_TOOL_ARGUMENTS_BYTES);
    let error = buffer
        .push_delta(0, &chunk)
        .and_then(|()| buffer.push_delta(0, "x"))
        .expect_err("limit enforced");
    assert_eq!(error, TOOL_ARGUMENTS_TOO_LARGE_CODE);
}

/// Gemini 的完整对象调用：同 ordinal 重复快照只登记一次（去重）。
#[test]
fn buffer_start_complete_dedupes_repeated_snapshot() {
    let mut buffer = ToolCallBuffer::default();
    let first = buffer
        .start_complete(0, "gemini-0-0-read", "read", "{\"path\":\"a\"}")
        .expect("start")
        .expect("first call");
    assert_eq!(first.0, "gemini-0-0-read");
    assert!(
        buffer
            .start_complete(0, "gemini-0-0-read", "read", "{\"path\":\"a\"}")
            .expect("dedupe")
            .is_none()
    );
}

/// `end_all_open` 按 ordinal 升序收尾（供应商响应内顺序，不是哈希顺序）。
#[test]
fn buffer_end_all_open_is_ordered_by_ordinal() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(2, "call_c", "write").expect("identify");
    buffer.identify(0, "call_a", "read").expect("identify");
    buffer.identify(1, "call_b", "search").expect("identify");
    let ended = buffer.end_all_open().expect("end all");
    let ids: Vec<&str> = ended.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, vec!["call_a", "call_b", "call_c"]);
}

/// Responses 的 `arguments.done`：以权威完整串为准，且不再重发已发片段。
#[test]
fn buffer_replace_arguments_wins_over_deltas() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_a", "read").expect("identify");
    buffer.take_start(0);
    buffer.push_delta(0, "{\"path\"").expect("delta");
    assert_eq!(buffer.take_emittable(0), "{\"path\"");
    buffer
        .replace_arguments(0, "{\"path\":\"a.rs\"}")
        .expect("replace");
    assert_eq!(buffer.take_emittable(0), "", "done 后不再补发");
    let (_, arguments) = buffer.end(0).expect("end");
    assert_eq!(arguments, "{\"path\":\"a.rs\"}");
}

/// 历史归并：纯文本 items 与 turns 顺序一致，call/result 成对保留。
#[test]
fn history_blocks_preserve_order_and_pairs() {
    let items = vec![
        ModelItem::UserText("读一下".into()),
        ModelItem::AssistantToolCall {
            call_id: "c1".into(),
            name: "read".into(),
            input: json!({"path": "a.rs"}),
            provider_metadata_json: None,
        },
        ModelItem::ToolResult {
            call_id: "c1".into(),
            content: "1: x".into(),
            is_error: false,
            images: Vec::new(),
        },
        ModelItem::AssistantText("读完了".into()),
    ];
    let blocks = history_blocks(&items).expect("blocks");
    assert_eq!(blocks.len(), 4);
    assert_eq!(
        blocks[0],
        HistoryBlock::Text {
            role: Role::User,
            text: "读一下".into(),
            provider_metadata_json: None,
        }
    );
    assert!(matches!(&blocks[1], HistoryBlock::ToolCall { call_id, .. } if call_id == "c1"));
    // 工具结果的 name 由配对调用解析（Gemini 的 functionResponse 需要它）。
    assert!(
        matches!(&blocks[2], HistoryBlock::ToolResult { call_id, name, .. } if call_id == "c1" && name == "read")
    );
}

/// 孤儿工具结果（没有对应调用）不得进入请求。
#[test]
fn history_blocks_reject_orphan_result() {
    let items = vec![ModelItem::ToolResult {
        call_id: "missing".into(),
        content: "x".into(),
        is_error: false,
        images: Vec::new(),
    }];
    let error = history_blocks(&items).expect_err("orphan rejected");
    assert!(error.contains("without a preceding call"), "{error}");
}

/// 非对象参数在编码前即失败（四工具参数都是 JSON object）。
#[test]
fn history_blocks_reject_non_object_arguments() {
    let items = vec![ModelItem::AssistantToolCall {
        call_id: "c1".into(),
        name: "read".into(),
        input: json!("not-an-object"),
        provider_metadata_json: None,
    }];
    let error = history_blocks(&items).expect_err("non-object rejected");
    assert!(error.contains("not a JSON object"), "{error}");
}

/// 四种 wire 形状的名称集合必须等于工具面（`Main` 19 项，`HybridMain` 20 项 = `available_tools()`）。
#[test]
fn all_wire_shapes_expose_the_tool_names() {
    let expected: Vec<String> = crate::chat::tools::builtin_tools(ToolSurface::Main)
        .iter()
        .map(|decl| decl.name.clone())
        .collect();
    let expected_refs: Vec<&str> = expected.iter().map(String::as_str).collect();
    let mut available: Vec<&str> = available_tools().iter().map(|spec| spec.name).collect();
    let mut hybrid: Vec<&str> = ToolSurface::HybridMain.names().to_vec();
    available.sort_unstable();
    hybrid.sort_unstable();
    assert_eq!(hybrid, available);

    let chat: Vec<String> =
        openai_chat_tools(&crate::chat::tools::builtin_tools(ToolSurface::Main))
            .as_array()
            .expect("array")
            .iter()
            .map(|tool| {
                tool["function"]["name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
    let responses: Vec<String> =
        openai_responses_tools(&crate::chat::tools::builtin_tools(ToolSurface::Main))
            .as_array()
            .expect("array")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
            .collect();
    let anthropic: Vec<String> =
        anthropic_tools(&crate::chat::tools::builtin_tools(ToolSurface::Main))
            .as_array()
            .expect("array")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
            .collect();
    let google: Vec<String> = google_tools(&crate::chat::tools::builtin_tools(ToolSurface::Main))
        [0]["functionDeclarations"]
        .as_array()
        .expect("declarations")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(expected_refs.len(), expected.len());
    assert_eq!(chat, expected);
    assert_eq!(responses, expected);
    assert_eq!(anthropic, expected);
    assert_eq!(google, expected);
}

/// schema 里必须保留 `additionalProperties: false`（模型可见契约的一部分）。
#[test]
fn emitted_schemas_keep_additional_properties_false() {
    for spec in available_tools() {
        let schema: Value = spec.parameters();
        assert_eq!(
            schema["additionalProperties"],
            json!(false),
            "工具 {} 的 schema 必须禁止未定义字段",
            spec.name
        );
    }
}

/// 四协议 × 三工具面：名称集合与数量逐字一致。
#[test]
fn every_wire_shape_respects_tool_surface() {
    let surfaces = [
        ToolSurface::Main,
        ToolSurface::Explorer,
        ToolSurface::Executor,
    ];
    for surface in surfaces {
        let expected: Vec<String> = crate::chat::tools::builtin_tools(surface)
            .iter()
            .map(|decl| decl.name.clone())
            .collect();
        let names = |tools: &Value| -> Vec<String> {
            tools
                .as_array()
                .expect("array")
                .iter()
                .map(|tool| {
                    tool.get("function")
                        .and_then(|function| function.get("name"))
                        .or_else(|| tool.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string()
                })
                .collect()
        };
        assert_eq!(
            names(&openai_chat_tools(&crate::chat::tools::builtin_tools(
                surface
            ))),
            expected,
            "{surface:?}"
        );
        assert_eq!(
            names(&openai_responses_tools(&crate::chat::tools::builtin_tools(
                surface
            ))),
            expected,
            "{surface:?}"
        );
        assert_eq!(
            names(&anthropic_tools(&crate::chat::tools::builtin_tools(
                surface
            ))),
            expected,
            "{surface:?}"
        );
        assert_eq!(
            names(
                &google_tools(&crate::chat::tools::builtin_tools(surface))[0]["functionDeclarations"]
            ),
            expected,
            "{surface:?}"
        );
    }
}

/// exec 轮次：工具面为 18 项主工具（无交互式 `ask`），四协议一致。
#[test]
fn exec_turn_declares_main_tools_without_ask() {
    use crate::chat::events::RequestPurpose;
    assert_eq!(
        RequestPurpose::ExecTurn.tools_surface(),
        Some(ToolSurface::ExecMain)
    );
    let tools = crate::chat::tools::builtin_tools(ToolSurface::ExecMain);
    assert_eq!(tools.len(), 17);
    let names = |tools: &Value| -> Vec<String> {
        tools
            .as_array()
            .expect("array")
            .iter()
            .map(|tool| {
                tool.get("function")
                    .and_then(|function| function.get("name"))
                    .or_else(|| tool.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    };
    let expected: Vec<String> = ToolSurface::ExecMain
        .names()
        .iter()
        .map(|name| (*name).to_string())
        .collect();
    assert!(!expected.iter().any(|name| name == "ask"));
    assert!(expected.iter().any(|name| name == "change_directory"));
    for names in [
        names(&openai_chat_tools(&tools)),
        names(&openai_responses_tools(&tools)),
        names(&anthropic_tools(&tools)),
        names(&google_tools(&tools)[0]["functionDeclarations"]),
    ] {
        assert_eq!(names.len(), 17);
        assert_eq!(names, expected);
    }
}

/// explorer 的工具面里不存在任何写工具 schema。
#[test]
fn explorer_surface_has_no_mutating_tools() {
    let tools = anthropic_tools(&crate::chat::tools::builtin_tools(ToolSurface::Explorer));
    let json = tools.to_string();
    for forbidden in [
        "\"edit\"",
        "\"write\"",
        "\"exec_command\"",
        "\"write_stdin\"",
        "\"change_directory\"",
    ] {
        assert!(!json.contains(forbidden), "{forbidden}");
    }
}

/// 主工具面声明三个控制工具。
#[test]
fn main_surface_declares_control_tools() {
    let tools = anthropic_tools(&crate::chat::tools::builtin_tools(ToolSurface::Main));
    let json = tools.to_string();
    for name in crate::chat::tools::SUBAGENT_TOOL_NAMES {
        assert!(json.contains(&format!("\"{name}\"")), "{name}");
    }
}

/// 摘要请求（`CompactSummary`）不声明任何工具——与子 agent 工具面互不影响。
#[test]
fn compact_summary_declares_no_tools() {
    use crate::chat::events::RequestPurpose;
    assert_eq!(RequestPurpose::CompactSummary.tools_surface(), None);
    assert!(!RequestPurpose::CompactSummary.includes_tools());
    assert_eq!(
        RequestPurpose::Subagent(crate::chat::agent::AgentRole::Executor).tools_surface(),
        Some(ToolSurface::Executor)
    );
}

/// 四类协议均保持交错 `UserContent`（文本 → 图片 → 文本）的原始顺序。
#[test]
fn all_four_transports_preserve_interleaved_user_content_order() {
    use crate::chat::events::{ChatRequest, ModelImage, ModelItem, RequestPurpose};
    use crate::chat::transport::build_request;
    use std::sync::Arc;

    let req = ChatRequest {
        turns: Vec::new(),
        items: vec![
            ModelItem::UserContent {
                text: "BEFORE_IMAGE_MARKER".into(),
                images: Vec::new(),
            },
            ModelItem::UserContent {
                text: String::new(),
                images: vec![ModelImage {
                    mime: "image/png".into(),
                    bytes: Arc::new(vec![137, 80, 78, 71]),
                }],
            },
            ModelItem::UserContent {
                text: "AFTER_IMAGE_MARKER".into(),
                images: Vec::new(),
            },
        ],
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        system_prompt: Some("explorer".into()),
        tools: std::sync::Arc::new(Vec::new()),
        cache: Default::default(),
    };

    for (transport, img_marker) in [
        ("openai", "image_url"),
        ("openai-responses", "input_image"),
        ("anthropic", "media_type"),
        ("google", "inlineData"),
    ] {
        let built =
            build_request(transport, "https://example.com/v1", Some("k"), &req).expect(transport);
        let pos_before = built.body.find("BEFORE_IMAGE_MARKER").expect("before");
        let pos_img = built.body.find(img_marker).expect("image");
        let pos_after = built.body.find("AFTER_IMAGE_MARKER").expect("after");
        assert!(
            pos_before < pos_img && pos_img < pos_after,
            "{transport} must preserve text -> image -> text order: {}",
            built.body
        );
    }
}

/// 兼容网关在末帧重复重发完全相同的 JSON 对象：幂等忽略，绝不拼成 `{...}{...}`。
#[test]
fn buffer_ignores_duplicate_complete_object_snapshot_resend() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_dup", "read").expect("identify");
    buffer.take_start(0);
    let snapshot = r#"{"path":"src/main.rs"}"#;
    buffer.push_delta(0, snapshot).expect("first");
    assert_eq!(buffer.take_emittable(0), snapshot);
    // 末帧重发完全相同的对象：幂等忽略且不再补发重复 delta。
    buffer.push_delta(0, snapshot).expect("duplicate ignored");
    assert_eq!(buffer.take_emittable(0), "");
    let (call_id, arguments) = buffer.end(0).expect("end");
    assert_eq!(call_id, "call_dup");
    assert_eq!(arguments, snapshot);
}

/// 兼容网关重发完整累计前缀快照（如 `{"a":` 后重发 `{"a":1}`）：流中照常拼接（避免误覆盖合法嵌套 JSON），闭合时回退为累计快照。
#[test]
fn buffer_replaces_cumulative_prefix_snapshot_without_panic() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(0, "call_cum", "read").expect("identify");
    buffer.take_start(0);
    buffer.push_delta(0, r#"{"a":"#).expect("prefix");
    assert_eq!(buffer.take_emittable(0), r#"{"a":"#);
    buffer.push_delta(0, r#"{"a":1}"#).expect("cumulative");
    assert_eq!(buffer.take_emittable(0), r#"{"a":1}"#);
    assert_eq!(buffer.take_emittable(0), "");
    let (_, arguments) = buffer.end(0).expect("end");
    assert_eq!(arguments, r#"{"a":1}"#);
}

/// P0-1：外层键名与内层对象前缀重合的合法嵌套 JSON（`{"filter":{"filter":true}}`）绝不被流中途误覆写。
#[test]
fn buffer_preserves_valid_nested_json_with_matching_prefix() {
    let mut buffer = ToolCallBuffer::default();
    buffer
        .identify(0, "call_nested", "search")
        .expect("identify");
    buffer.take_start(0);
    buffer.push_delta(0, r#"{"filter":"#).expect("chunk 1");
    buffer.push_delta(0, r#"{"filter":true}"#).expect("chunk 2");
    buffer.push_delta(0, "").expect("empty delta");
    buffer.push_delta(0, "}").expect("chunk 3");
    let (_, arguments) = buffer.end(0).expect("end");
    assert_eq!(arguments, r#"{"filter":{"filter":true}}"#);

    let mut multi = ToolCallBuffer::default();
    multi.identify(0, "call_data", "write").expect("identify");
    multi.push_delta(0, r#"{"data":"#).expect("chunk 1");
    multi.push_delta(0, r#"{"data":1}"#).expect("chunk 2");
    multi.push_delta(0, r#","ok":true}"#).expect("chunk 3");
    let (_, arguments) = multi.end(0).expect("end");
    assert_eq!(arguments, r#"{"data":{"data":1},"ok":true}"#);
}

/// P3-1：`end_all_open` / `end_all_open_truncated` 同样拒绝缺少工具名或 call ID 的开放调用。
#[test]
fn buffer_end_all_open_rejects_missing_name() {
    let mut buffer = ToolCallBuffer::default();
    buffer.bind_call_id(0, "call_only_id").expect("id bound");
    buffer.push_delta(0, "{}").expect("delta");
    let error = buffer.end_all_open().expect_err("missing name rejected");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
    assert!(error.contains("no name"), "{error}");

    let mut trunc = ToolCallBuffer::default();
    trunc.bind_call_id(0, "call_only_id").expect("id bound");
    let error = trunc
        .end_all_open_truncated()
        .expect_err("missing name rejected in truncated close");
    assert!(error.contains(TOOL_PROTOCOL_ERROR_CODE), "{error}");
    assert!(error.contains("no name"), "{error}");
}

/// P0-2：`end_all_open_truncated` 保留空串与残缺片段，绝不补 `{}` 且丢弃累计快照候选。
#[test]
fn buffer_end_all_open_truncated_preserves_empty_and_partial_arguments() {
    let mut buffer = ToolCallBuffer::default();
    buffer.identify(2, "call_closed", "read").expect("id 2");
    buffer.push_delta(2, r#"{"path":"a"}"#).expect("delta 2");
    let _ = buffer.end(2).expect("closed earlier");

    buffer.identify(0, "call_empty", "curr_time").expect("id 0");
    buffer.identify(1, "call_cut", "write").expect("id 1");
    buffer.push_delta(1, r#"{"path":"#).expect("prefix");
    buffer.push_delta(1, r#"{"path":"a"}"#).expect("snapshot");

    let ended = buffer.end_all_open_truncated().expect("truncated close");
    assert_eq!(
        ended,
        vec![
            ("call_empty".to_string(), "".to_string()),
            (
                "call_cut".to_string(),
                r#"{"path":{"path":"a"}"#.to_string()
            ),
        ]
    );
    assert!(!buffer.has_open());
}

#[test]
fn normalize_tool_arguments_handles_padding_fences_double_string_and_identical_concat() {
    assert_eq!(normalize_tool_arguments("").expect("empty"), "{}");
    assert_eq!(
        normalize_tool_arguments(" \u{feff}\n\0\t ").expect("bom/nul/ws"),
        "{}"
    );
    assert_eq!(
        normalize_tool_arguments("```json\n\n```").expect("empty json fence"),
        "{}"
    );
    assert_eq!(
        normalize_tool_arguments("```json\n```").expect("compact empty json fence"),
        "{}"
    );
    assert_eq!(
        normalize_tool_arguments("```\n  \n```").expect("whitespace fence"),
        "{}"
    );
    assert_eq!(
        normalize_tool_arguments("```json\n{\"path\":\"a.rs\"}\n```").expect("json fence"),
        r#"{"path":"a.rs"}"#
    );
    assert_eq!(
        normalize_tool_arguments("```\r\n{\"path\":\"b.rs\"}\r\n```").expect("bare fence crlf"),
        r#"{"path":"b.rs"}"#
    );
    assert_eq!(
        normalize_tool_arguments(r#""{\"path\":\"c.rs\"}""#).expect("double-stringified"),
        r#"{"path":"c.rs"}"#
    );
    assert_eq!(
        normalize_tool_arguments(r#"{"path":"d.rs"}{"path":"d.rs"}{"path":"d.rs"}"#)
            .expect("identical concat"),
        r#"{"path":"d.rs"}"#
    );
}

#[test]
fn normalize_tool_arguments_rejects_distinct_concat_non_object_and_malformed_without_echo() {
    // 不同 JSON 对象串联不得静默丢弃其中一个。
    let distinct = normalize_tool_arguments(r#"{"path":"a.rs"}{"path":"b.rs"}"#)
        .expect_err("distinct objects must not be merged");
    assert!(!distinct.contains("a.rs"), "{distinct}");
    assert!(!distinct.contains("b.rs"), "{distinct}");

    for mixed in [r#"{"path":"a.rs"}[1,2]"#, r#"{"path":"a.rs"}{bad"#] {
        let err = normalize_tool_arguments(mixed).expect_err(mixed);
        assert!(!err.contains("a.rs"), "{err}");
    }

    for non_object in [
        "[1,2,3]",
        "42",
        "true",
        "null",
        r#""[1,2,3]""#,
        r#""hello""#,
    ] {
        let err = normalize_tool_arguments(non_object).expect_err(non_object);
        assert_eq!(err, "arguments must be a JSON object");
    }

    let raw_secret = r#"{"secret_token":"SENSITIVE_PAYLOAD_123""#;
    let err = normalize_tool_arguments(raw_secret).expect_err("malformed");
    assert!(!err.contains("secret_token"), "{err}");
    assert!(!err.contains("SENSITIVE_PAYLOAD_123"), "{err}");
}

use crate::chat::events::{ChatRequest, ChatTurn};

fn request() -> ChatRequest {
    ChatRequest {
        turns: vec![ChatTurn {
            role: "user".into(),
            text: "hi".into(),
            reasoning_metadata: None,
        }],
        items: Vec::new(),
        model: crate::db::chat::ModelSnapshot {
            provider: "p".into(),
            model: "m".into(),
            variant: None,
        },
        variant_params: None,
        purpose: crate::chat::events::RequestPurpose::Chat,
        system_prompt: Some("system".into()),
        tools: std::sync::Arc::new(vec![ToolDecl {
            name: "read".into(),
            description: "Read a file".into(),
            parameters: serde_json::json!({"type": "object", "properties": {}}),
        }]),
        cache: Default::default(),
    }
}

/// 无图片请求的逐字节回归样本：任何 transport 改动都必须保持这些 body 不变。
#[test]
fn no_image_wire_bytes_are_stable() {
    let request = request();
    let anthropic = crate::chat::transport::anthropic::build("", Some("key"), &request).expect("a");
    assert_eq!(
        anthropic.body,
        r#"{"max_tokens":8192,"messages":[{"content":"hi","role":"user"}],"model":"m","stream":true,"system":"system","tools":[{"description":"Read a file","input_schema":{"properties":{},"type":"object"},"name":"read"}]}"#
    );
    let responses = crate::chat::transport::responses::build("", Some("key"), &request).expect("r");
    assert_eq!(
        responses.body,
        r#"{"input":[{"content":"hi","role":"user"}],"instructions":"system","model":"m","stream":true,"tools":[{"description":"Read a file","name":"read","parameters":{"properties":{},"type":"object"},"type":"function"}]}"#
    );
    let openai =
        crate::chat::transport::openai::build("", Some("key"), &request, false).expect("o");
    assert_eq!(
        openai.body,
        r#"{"messages":[{"content":"system","role":"system"},{"content":"hi","role":"user"}],"model":"m","stream":true,"stream_options":{"include_usage":true},"tools":[{"function":{"description":"Read a file","name":"read","parameters":{"properties":{},"type":"object"}},"type":"function"}]}"#
    );
    let google = crate::chat::transport::google::build("", Some("key"), &request).expect("g");
    assert_eq!(
        google.body,
        r#"{"contents":[{"parts":[{"text":"hi"}],"role":"user"}],"systemInstruction":{"parts":[{"text":"system"}]},"tools":[{"functionDeclarations":[{"description":"Read a file","name":"read","parameters":{"properties":{},"type":"object"}}]}]}"#
    );
}
