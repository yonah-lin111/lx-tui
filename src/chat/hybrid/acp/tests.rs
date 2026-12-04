//! ACP JSON-RPC 2.0 线协议解析与真实子进程客户端集成单测。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use super::protocol::{
    IncomingMessage, encode_permission_outcome, encode_request, parse_incoming_line,
    parse_initialize_result, parse_model_config, parse_permission_request, parse_session_update,
    split_model_and_effort,
};
use super::{AcpClient, AcpEvent, AcpPermissionDecision};

mod elicitation;

static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard {
    dir: PathBuf,
}

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lx-hybrid-acp-test-{}-{}-{}",
            std::process::id(),
            label,
            seq
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        Self { dir }
    }

    fn write_script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.dir.join(name);
        std::fs::write(&path, body).expect("write mock script");
        path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn protocol_parses_real_opencode_v2_2_7_wire_formats() {
    // 实测 opencode v2.2.7 `initialize` 响应。
    let init_result = json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "loadSession": true,
            "mcpCapabilities": { "http": true, "sse": false },
            "promptCapabilities": { "embeddedContext": true, "image": true },
            "sessionCapabilities": {
                "close": {},
                "resume": {}
            }
        },
        "agentInfo": { "name": "OpenCode", "version": "2.2.7" }
    });
    let caps = parse_initialize_result(&init_result).expect("parse init");
    assert_eq!(caps.protocol_version, 1);
    assert!(caps.load_session);
    assert!(caps.supports_close);
    assert_eq!(caps.agent_name.as_deref(), Some("OpenCode"));
    assert_eq!(caps.agent_version.as_deref(), Some("2.2.7"));

    // 思考、文本、工具开始、工具更新、retry 与未知通知。
    let thought = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "agent_thought_chunk",
            "content": { "type": "text", "text": "thinking..." }
        }
    }))
    .expect("thought");
    assert!(matches!(
        thought,
        AcpEvent::ThoughtChunk { session_id, text } if session_id == "ses_1" && text == "thinking..."
    ));

    let text = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "agent_message_chunk",
            "content": { "type": "text", "text": "Done!" }
        }
    }))
    .expect("text");
    assert!(matches!(
        text,
        AcpEvent::TextChunk { session_id, text } if session_id == "ses_1" && text == "Done!"
    ));

    let start = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "tool_call",
            "toolCallId": "tc_1",
            "title": "Edit src/main.rs",
            "kind": "edit",
            "status": "in_progress"
        }
    }))
    .expect("tool_call");
    assert!(matches!(
        start,
        AcpEvent::ToolCallStart {
            tool_call_id,
            title,
            kind: Some(kind),
            status,
            ..
        } if tool_call_id == "tc_1" && title == "Edit src/main.rs" && kind == "edit" && status == "in_progress"
    ));

    let update = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "tool_call_update",
            "toolCallId": "tc_1",
            "status": "completed",
            "content": [
                { "type": "content", "content": { "type": "text", "text": "updated 3 lines" } }
            ]
        }
    }))
    .expect("tool_call_update");
    assert!(matches!(
        update,
        AcpEvent::ToolCallUpdate {
            tool_call_id,
            status: Some(status),
            output: Some(output),
            ..
        } if tool_call_id == "tc_1" && status == "completed" && output == "updated 3 lines"
    ));

    let retry = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "session_info_update",
            "_meta": {
                "opencode/retry": {
                    "attempt": 2,
                    "message": "rate limited",
                    "next": 5000
                }
            }
        }
    }))
    .expect("retry");
    assert!(matches!(
        retry,
        AcpEvent::RetryNotice {
            session_id,
            message,
            attempt: Some(2),
            next_ms: Some(5000)
        } if session_id == "ses_1" && message == "rate limited"
    ));

    // 普通 session_info_update 或 available_commands_update 应被忽略。
    assert!(
        parse_session_update(&json!({
            "sessionId": "ses_1",
            "update": { "sessionUpdate": "available_commands_update", "availableCommands": [] }
        }))
        .is_none()
    );
    assert!(
        parse_session_update(&json!({
            "sessionId": "ses_1",
            "update": { "sessionUpdate": "session_info_update", "title": "Renamed" }
        }))
        .is_none()
    );

    // 反向权限请求解码与决策编码。
    let perm = parse_permission_request(
        json!("perm_7"),
        &json!({
            "sessionId": "ses_1",
            "toolCall": {
                "toolCallId": "tc_2",
                "title": "Run shell command",
                "kind": "execute",
                "rawInput": { "command": "cargo test" }
            },
            "options": [
                { "optionId": "once", "name": "Allow once", "kind": "allow_once" },
                { "optionId": "reject", "name": "Reject", "kind": "reject_once" }
            ]
        }),
    );
    assert_eq!(perm.rpc_id, json!("perm_7"));
    assert_eq!(perm.tool_title, "Run shell command");
    assert_eq!(perm.tool_kind.as_deref(), Some("execute"));
    assert_eq!(perm.command_preview.as_deref(), Some("cargo test"));
    assert_eq!(perm.options.len(), 2);

    let selected_line = encode_permission_outcome(
        &json!("perm_7"),
        &AcpPermissionDecision::Selected("once".into()),
    )
    .expect("encode selected");
    let selected_val: serde_json::Value =
        serde_json::from_str(&selected_line).expect("json selected");
    assert_eq!(selected_val["id"], "perm_7");
    assert_eq!(selected_val["result"]["outcome"]["outcome"], "selected");
    assert_eq!(selected_val["result"]["outcome"]["optionId"], "once");

    let cancelled_line = encode_permission_outcome(&json!(9), &AcpPermissionDecision::Cancelled)
        .expect("encode cancelled");
    let cancelled_val: serde_json::Value =
        serde_json::from_str(&cancelled_line).expect("json cancelled");
    assert_eq!(cancelled_val["id"], 9);
    assert_eq!(cancelled_val["result"]["outcome"]["outcome"], "cancelled");

    // IncomingMessage 分发与错误回执。
    let req_line = encode_request(4, "session/new", json!({"cwd": "."})).expect("req");
    assert!(matches!(
        parse_incoming_line(&req_line).expect("parsed req"),
        IncomingMessage::Request { method, .. } if method == "session/new"
    ));
    let err_resp = r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32601,"message":"not found"}}"#;
    assert!(matches!(
        parse_incoming_line(err_resp).expect("parsed err"),
        IncomingMessage::Response { id: 4, result: Err(msg) } if msg.contains("-32601")
    ));
}

#[test]
fn protocol_parses_model_config_flat_grouped_and_config_updates() {
    let flat = json!({
        "configOptions": [
            {
                "id": "mode",
                "name": "Mode",
                "type": "select",
                "currentValue": "build",
                "options": []
            },
            {
                "id": "model",
                "name": "Model",
                "category": "model",
                "type": "select",
                "currentValue": " openai/gpt-5 ",
                "options": [
                    { "value": " openai/gpt-5 ", "name": "GPT-5", "description": "flagship" },
                    { "value": "openai/gpt-5-mini", "name": "GPT-5 mini" },
                    { "value": "openai/gpt-5", "name": "Duplicate" },
                    { "value": "   ", "name": "Blank" },
                    { "name": "No value" },
                    "not-an-object"
                ]
            }
        ]
    });
    let config = parse_model_config(&flat).expect("flat model config");
    assert_eq!(config.current.as_deref(), Some("openai/gpt-5"));
    assert_eq!(config.options.len(), 2);
    assert_eq!(config.options[0].value, "openai/gpt-5");
    assert_eq!(config.options[0].name, "GPT-5");
    assert_eq!(config.options[0].description.as_deref(), Some("flagship"));
    assert_eq!(config.options[1].name, "GPT-5 mini");
    assert_eq!(config.current_or_first(), Some("openai/gpt-5"));

    let grouped = json!({
        "configOptions": [{
            "id": "model",
            "name": "Model",
            "type": "select",
            "currentValue": "anthropic/claude-sonnet-4",
            "options": [
                {
                    "group": "anthropic",
                    "name": "Anthropic",
                    "options": [
                        { "value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4" }
                    ]
                },
                {
                    "group": "openai",
                    "name": "OpenAI",
                    "options": [
                        { "value": "openai/gpt-5", "name": "GPT-5" }
                    ]
                }
            ]
        }]
    });
    let grouped_config = parse_model_config(&grouped).expect("grouped model config");
    assert_eq!(grouped_config.options.len(), 2);
    assert_eq!(
        grouped_config.current_or_first(),
        Some("anthropic/claude-sonnet-4")
    );

    // 未找到模型项 / 非数组输入返回 None。
    assert!(
        parse_model_config(&json!({ "configOptions": [{ "id": "mode", "name": "Mode" }] }))
            .is_none()
    );
    assert!(parse_model_config(&json!({ "sessionId": "ses_1" })).is_none());
    assert!(parse_model_config(&json!({ "configOptions": "model" })).is_none());

    // 空 options 的配置仍然解析，由调用方按 `is_empty` 决定是否覆盖既有列表。
    let empty = parse_model_config(&json!({
        "configOptions": [{
            "id": "model",
            "name": "Model",
            "type": "select",
            "currentValue": "",
            "options": []
        }]
    }))
    .expect("empty model config");
    assert!(empty.is_empty());
    assert_eq!(empty.current, None);
    assert_eq!(empty.current_or_first(), None);

    // `config_option_update` 会话更新解析为领域事件。
    let event = parse_session_update(&json!({
        "sessionId": "ses_1",
        "update": {
            "sessionUpdate": "config_option_update",
            "configOptions": [{
                "id": "model",
                "name": "Model",
                "type": "select",
                "currentValue": "openai/gpt-5",
                "options": [{ "value": "openai/gpt-5", "name": "GPT-5" }]
            }]
        }
    }))
    .expect("config option update");
    match event {
        AcpEvent::ModelConfigUpdated { session_id, config } => {
            assert_eq!(session_id, "ses_1");
            assert_eq!(config.current.as_deref(), Some("openai/gpt-5"));
            assert_eq!(config.options.len(), 1);
        }
        other => panic!("unexpected event {other:?}"),
    }

    // 兼容 ACP `models` 对象形态（`currentModelId` + `availableModels`）。
    let models_fallback = parse_model_config(&json!({
        "sessionId": "ses_2",
        "models": {
            "currentModelId": "opencode-go/deepseek-v4.1-flash",
            "availableModels": [
                { "modelId": "opencode-go/deepseek-v4.1-flash", "name": "DeepSeek Flash" },
                { "modelId": "openai/gpt-5", "name": "GPT-5", "description": "flagship" },
                { "modelId": "openai/gpt-5", "name": "Duplicate ignored" }
            ]
        }
    }))
    .expect("models fallback");
    assert_eq!(
        models_fallback.current.as_deref(),
        Some("opencode-go/deepseek-v4.1-flash")
    );
    assert_eq!(models_fallback.options.len(), 2);
    assert_eq!(models_fallback.options[0].name, "DeepSeek Flash");
    assert_eq!(
        models_fallback.options[1].description.as_deref(),
        Some("flagship")
    );

    // 非模型更新或缺少 configOptions 的更新被忽略。
    assert!(
        parse_session_update(&json!({
            "sessionId": "ses_1",
            "update": { "sessionUpdate": "config_option_update" }
        }))
        .is_none()
    );
}

#[test]
fn protocol_split_model_and_effort_and_parse_effort_config_options() {
    assert_eq!(
        split_model_and_effort("openai/gpt-5"),
        ("openai/gpt-5", None)
    );
    assert_eq!(
        split_model_and_effort(" openai/gpt-5 # high "),
        ("openai/gpt-5", Some("high"))
    );
    assert_eq!(
        split_model_and_effort("openai/gpt-5#"),
        ("openai/gpt-5", None)
    );
    assert_eq!(
        split_model_and_effort("openai/gpt-5#default"),
        ("openai/gpt-5", None)
    );
    assert_eq!(
        split_model_and_effort("openai/gpt-5#DEFAULT"),
        ("openai/gpt-5", None)
    );
    assert_eq!(split_model_and_effort("#high"), ("#high", None));

    // `configOptions` 同时上报 `model` 与 `effort`（或 `category == "thought_level"`）时合并 `#effort`。
    let with_effort = parse_model_config(&json!({
        "configOptions": [
            {
                "id": "model",
                "category": "model",
                "currentValue": "openai/gpt-5",
                "options": [{ "value": "openai/gpt-5", "name": "GPT-5" }]
            },
            {
                "id": "effort",
                "category": "thought_level",
                "currentValue": "high",
                "options": []
            }
        ]
    }))
    .expect("model + effort config");
    assert_eq!(with_effort.current.as_deref(), Some("openai/gpt-5#high"));

    // 仅通过 `category == "thought_level"` 识别时也必须合并。
    let by_category = parse_model_config(&json!({
        "configOptions": [
            {
                "id": "model",
                "currentValue": "google/gemini-4",
                "options": []
            },
            {
                "id": "reasoning",
                "category": "thought_level",
                "currentValue": "medium",
                "options": []
            }
        ]
    }))
    .expect("thought_level category config");
    assert_eq!(
        by_category.current.as_deref(),
        Some("google/gemini-4#medium")
    );

    // `effort` 为 `"default"`（不区分大小写）或空串时保持裸模型 ID。
    let default_effort = parse_model_config(&json!({
        "configOptions": [
            { "id": "model", "currentValue": "openai/gpt-5", "options": [] },
            { "id": "effort", "currentValue": "Default", "options": [] }
        ]
    }))
    .expect("default effort ignored");
    assert_eq!(default_effort.current.as_deref(), Some("openai/gpt-5"));

    // `model` 自身已带 `#` 时不重复拼接。
    let already_tagged = parse_model_config(&json!({
        "configOptions": [
            { "id": "model", "currentValue": "openai/gpt-5#low", "options": [] },
            { "id": "effort", "currentValue": "high", "options": [] }
        ]
    }))
    .expect("already tagged");
    assert_eq!(already_tagged.current.as_deref(), Some("openai/gpt-5#low"));
}

#[tokio::test]
async fn acp_client_full_lifecycle_streaming_permissions_cancel_and_close() {
    let temp = TempDirGuard::new("lifecycle");
    let script = temp.write_script(
        "mock_acp.py",
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

active_prompt_id = None

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"close": {}}
                },
                "agentInfo": {"name": "MockOpenCode", "version": "2.2.7"}
            }
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"sessionId": "ses_mock_1"}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
    elif method == "session/set_config_option":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
    elif method == "session/prompt":
        sid = params.get("sessionId", "")
        text = params.get("prompt", [{}])[0].get("text", "")
        if text == "cancel_me":
            active_prompt_id = rpc_id
            continue
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_thought_chunk",
                    "content": {"type": "text", "text": "planning fix"}
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call",
                    "toolCallId": "tc_1",
                    "title": "Edit app.rs",
                    "kind": "edit",
                    "status": "in_progress"
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "tool_call_update",
                    "toolCallId": "tc_1",
                    "status": "completed",
                    "content": [{"type": "content", "content": {"type": "text", "text": "ok"}}]
                }
            }
        })
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "session_info_update",
                    "_meta": {"opencode/retry": {"attempt": 1, "message": "transient retry", "next": 1200}}
                }
            }
        })
        # 校验客户端对未知服务端反向请求必须回复 -32601，否则对端会卡死。
        send({"jsonrpc": "2.0", "id": "srv_unknown_1", "method": "unknown/ping", "params": {}})
        unk_resp = json.loads(sys.stdin.readline())
        assert unk_resp["id"] == "srv_unknown_1"
        assert unk_resp["error"]["code"] == -32601

        # 校验权限双向请求/响应闭环。
        send({
            "jsonrpc": "2.0",
            "id": "perm_req_1",
            "method": "session/request_permission",
            "params": {
                "sessionId": sid,
                "toolCall": {
                    "toolCallId": "tc_2",
                    "title": "Run tests",
                    "kind": "execute",
                    "rawInput": {"command": "cargo test"}
                },
                "options": [
                    {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"}
                ]
            }
        })
        perm_resp = json.loads(sys.stdin.readline())
        chosen = perm_resp["result"]["outcome"].get("optionId", "none")
        send({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": f"final:{chosen}"}
                }
            }
        })
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/cancel":
        if active_prompt_id is not None:
            send({"jsonrpc": "2.0", "id": active_prompt_id, "result": {"stopReason": "cancelled"}})
            active_prompt_id = None
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str], &temp.dir, tx)
        .await
        .expect("spawn mock acp");

    assert_eq!(client.capabilities().protocol_version, 1);
    assert!(client.capabilities().load_session);
    assert!(client.capabilities().supports_close);
    assert_eq!(
        client.capabilities().agent_name.as_deref(),
        Some("MockOpenCode")
    );
    assert!(client.pid().is_some());

    let sid = client.session_new(&temp.dir).await.expect("session_new");
    assert_eq!(sid, "ses_mock_1");
    client
        .session_set_model(&sid, "openai/gpt-5")
        .await
        .expect("set_model");
    client
        .session_load(&sid, &temp.dir)
        .await
        .expect("session_load");

    let prompt_handle = tokio::spawn({
        let sid = sid.clone();
        async move {
            // 同步等待事件流中的权限询问并作出选择。
            let mut saw_thought = false;
            let mut saw_tool_start = false;
            let mut saw_tool_update = false;
            let mut saw_retry = false;
            let mut texts = Vec::new();
            let prompt_fut = client.session_prompt(&sid, "run task");
            tokio::pin!(prompt_fut);

            let mut stop_reason = None;
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    tokio::select! {
                        res = &mut prompt_fut, if stop_reason.is_none() => {
                            stop_reason = Some(res.expect("prompt ok"));
                        }
                        ev = rx.recv() => {
                            let Some(ev) = ev else {
                                break;
                            };
                            match ev {
                                AcpEvent::ThoughtChunk { text, .. } => {
                                    if text == "planning fix" { saw_thought = true; }
                                }
                                AcpEvent::ToolCallStart { tool_call_id, .. } => {
                                    if tool_call_id == "tc_1" { saw_tool_start = true; }
                                }
                                AcpEvent::ToolCallUpdate { tool_call_id, output, .. } => {
                                    if tool_call_id == "tc_1" && output.as_deref() == Some("ok") {
                                        saw_tool_update = true;
                                    }
                                }
                                AcpEvent::RetryNotice { message, attempt, .. } => {
                                    if message == "transient retry" && attempt == Some(1) {
                                        saw_retry = true;
                                    }
                                }
                                AcpEvent::PermissionAsked { request, reply } => {
                                    assert_eq!(request.tool_title, "Run tests");
                                    assert_eq!(request.command_preview.as_deref(), Some("cargo test"));
                                    let _ = reply.send(AcpPermissionDecision::Selected("allow_once".into()));
                                }
                                AcpEvent::TextChunk { text, .. } => {
                                    texts.push(text);
                                }
                                AcpEvent::ProcessExited { .. } => {}
                                AcpEvent::ModelConfigUpdated { .. } => {}
                                AcpEvent::ElicitationAsked { .. }
                                | AcpEvent::ElicitationCompleted { .. } => {}
                            }
                        }
                    }
                    if stop_reason.is_some() && texts.iter().any(|t| t == "final:allow_once") {
                        break;
                    }
                }
            })
            .await
            .expect("first prompt phase timeout");
            assert_eq!(stop_reason.as_deref(), Some("end_turn"));
            assert!(saw_thought);
            assert!(saw_tool_start);
            assert!(saw_tool_update);
            assert!(saw_retry);

            // 测试 session/cancel 打断进行中的 prompt。
            let cancel_fut = client.session_prompt(&sid, "cancel_me");
            tokio::pin!(cancel_fut);
            let mut cancel_sent = false;
            let cancel_reason = tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    tokio::select! {
                        res = &mut cancel_fut => break res.expect("cancel prompt result"),
                        _ = tokio::time::sleep(Duration::from_millis(30)), if !cancel_sent => {
                            client.session_cancel(&sid).expect("session_cancel");
                            cancel_sent = true;
                        }
                    }
                }
            })
            .await
            .expect("cancel phase timeout");
            assert_eq!(cancel_reason, "cancelled");

            tokio::time::timeout(Duration::from_secs(2), client.session_close(&sid))
                .await
                .expect("session_close timeout")
                .expect("session_close");
            tokio::time::timeout(Duration::from_secs(4), client.shutdown(Some(&sid)))
                .await
                .expect("shutdown timeout");
            assert!(client.pid().is_none());

            let exited = tokio::time::timeout(Duration::from_secs(2), async {
                while let Some(ev) = rx.recv().await {
                    if let AcpEvent::ProcessExited { exit_code, .. } = ev {
                        return exit_code;
                    }
                }
                None
            })
            .await
            .expect("process exited event");
            assert_eq!(exited, Some(0));
        }
    });

    tokio::time::timeout(Duration::from_secs(10), prompt_handle)
        .await
        .expect("lifecycle timeout")
        .expect("lifecycle task");
}

#[tokio::test]
async fn session_config_options_expose_model_list_and_switched_model() {
    let temp = TempDirGuard::new("config-options");
    let script = temp.write_script(
        "config_acp.py",
        r#"import json, sys

MODELS = [
    {"value": "openai/gpt-5", "name": "GPT-5"},
    {"value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4"},
]

def model_config(current):
    return {
        "id": "model",
        "name": "Model",
        "category": "model",
        "type": "select",
        "currentValue": current,
        "options": MODELS,
    }

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

current_model = ""
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    params = msg.get("params") or {}

    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {
                    "loadSession": True,
                    "sessionCapabilities": {"close": {}}
                }
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {"sessionId": "ses_cfg_1", "configOptions": [model_config("")]}
        })
    elif method == "session/load":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {"configOptions": [model_config("openai/gpt-5")]}
        })
    elif method == "session/set_config_option":
        cid = params.get("configId", "")
        value = params.get("value", "")
        if cid == "model":
            if chr(35) in value:
                send({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "error": {"code": -32602, "message": f"Invalid params: model not found: {value}"}
                })
            else:
                current_model = value
                send({
                    "jsonrpc": "2.0",
                    "id": rpc_id,
                    "result": {"configOptions": [model_config(current_model)]}
                })
        elif cid == "effort":
            send({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {"configOptions": [model_config(current_model)]}
            })
        else:
            send({
                "jsonrpc": "2.0",
                "id": rpc_id,
                "result": {"configOptions": [model_config(value)]}
            })
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str], &temp.dir, tx)
        .await
        .expect("spawn config mock");

    let (sid, config) = client
        .session_new_with_config(&temp.dir)
        .await
        .expect("session/new with config");
    assert_eq!(sid, "ses_cfg_1");
    let config = config.expect("session/new model config");
    assert_eq!(config.options.len(), 2);
    assert_eq!(config.current, None);

    let updated = client
        .session_set_model(&sid, "anthropic/claude-sonnet-4")
        .await
        .expect("set model")
        .expect("updated model config");
    assert_eq!(
        updated.current.as_deref(),
        Some("anthropic/claude-sonnet-4")
    );
    assert_eq!(updated.options.len(), 2);

    // 带 `#effort` 后缀必须拆为 `configId="model"` 与 `configId="effort"` 两次请求，避免 `-32602`。
    let with_effort = client
        .session_set_model(&sid, "anthropic/claude-sonnet-4#high")
        .await
        .expect("set model + effort")
        .expect("updated model config with effort");
    assert_eq!(
        with_effort.current.as_deref(),
        Some("anthropic/claude-sonnet-4#high")
    );

    let loaded = client
        .session_load_with_config(&sid, &temp.dir)
        .await
        .expect("session/load with config")
        .expect("loaded model config");
    assert_eq!(loaded.current.as_deref(), Some("openai/gpt-5"));

    tokio::time::timeout(Duration::from_secs(4), client.shutdown(Some(&sid)))
        .await
        .expect("shutdown config mock");
}

#[tokio::test]
async fn session_set_model_resets_stale_effort_when_switching_to_bare_or_default() {
    let temp = TempDirGuard::new("reset-effort");
    let log_file = temp.dir.join("effort_calls.log");
    let script = temp.write_script(
        "effort_acp.py",
        r#"import json, sys

log_file = sys.argv[1]
current_model = "openai/gpt-5"
current_effort = "default"

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def config_options():
    return [
        {
            "id": "model",
            "category": "model",
            "type": "select",
            "currentValue": current_model,
            "options": [
                {"value": "openai/gpt-5", "name": "GPT-5"},
                {"value": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4"},
            ],
        },
        {
            "id": "effort",
            "category": "thought_level",
            "type": "select",
            "currentValue": current_effort,
            "options": [],
        },
    ]

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"sessionId": "ses_eff", "configOptions": config_options()}})
    elif method == "session/set_config_option":
        cid = params.get("configId", "")
        val = params.get("value", "")
        with open(log_file, "a") as f:
            f.write(f"{cid}={val}\n")
        if cid == "model":
            current_model = val
        elif cid == "effort":
            current_effort = val
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"configOptions": config_options()}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let log_str = log_file.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str, &log_str], &temp.dir, tx)
        .await
        .expect("spawn effort mock");
    let (sid, _) = client
        .session_new_with_config(&temp.dir)
        .await
        .expect("session/new");

    // 1. 设带 `#high` 模型 -> 远端上报合并后的 `anthropic/claude-sonnet-4#high`。
    let high = client
        .session_set_model(&sid, "anthropic/claude-sonnet-4#high")
        .await
        .expect("set high")
        .expect("config");
    assert_eq!(
        high.current.as_deref(),
        Some("anthropic/claude-sonnet-4#high")
    );

    // 2. 切回无后缀裸模型 -> 客户端检测到旧 effort 残留，必须自动补发 `effort=default` 复位。
    let bare = client
        .session_set_model(&sid, "openai/gpt-5")
        .await
        .expect("set bare")
        .expect("config");
    assert_eq!(bare.current.as_deref(), Some("openai/gpt-5"));

    // 3. 设 `#medium` 后再用 `#default` 切回，同样复位为裸模型。
    let med = client
        .session_set_model(&sid, "anthropic/claude-sonnet-4#medium")
        .await
        .expect("set med")
        .expect("config");
    assert_eq!(
        med.current.as_deref(),
        Some("anthropic/claude-sonnet-4#medium")
    );
    let reset = client
        .session_set_model(&sid, "anthropic/claude-sonnet-4#default")
        .await
        .expect("set #default")
        .expect("config");
    assert_eq!(reset.current.as_deref(), Some("anthropic/claude-sonnet-4"));

    let calls = std::fs::read_to_string(&log_file).expect("read call log");
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        vec![
            "model=anthropic/claude-sonnet-4",
            "effort=high",
            "model=openai/gpt-5",
            "effort=default",
            "model=anthropic/claude-sonnet-4",
            "effort=medium",
            "model=anthropic/claude-sonnet-4",
            "effort=default",
        ]
    );

    tokio::time::timeout(Duration::from_secs(4), client.shutdown(Some(&sid)))
        .await
        .expect("shutdown effort mock");
}

#[tokio::test]
async fn shutdown_kills_stubborn_process_and_grandchild_group() {
    let temp = TempDirGuard::new("stubborn");
    let script = temp.write_script(
        "stubborn_acp.py",
        r#"import json, signal, subprocess, sys, time

signal.signal(signal.SIGTERM, signal.SIG_IGN)

subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])

for raw in sys.stdin:
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        sys.stdout.write(json.dumps({
            "jsonrpc": "2.0",
            "id": msg["id"],
            "result": {"protocolVersion": 1, "agentCapabilities": {}}
        }) + "\n")
        sys.stdout.flush()
    # 故意忽略后续 stdin 与 EOF，模拟卡死的子进程。
while True:
    time.sleep(1)
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str], &temp.dir, tx)
        .await
        .expect("spawn stubborn");

    let parent_pid = client.pid().expect("parent pid");
    assert!(crate::platform::process_group_has_members(parent_pid));

    // shutdown 必须在优雅超时 + SIGTERM 超时后强杀整组并收割。
    tokio::time::timeout(Duration::from_secs(5), client.shutdown(None))
        .await
        .expect("shutdown stubborn child");
    assert!(client.pid().is_none());

    // `process_group_has_members(parent_pid)` 通过 `kill(-pgid, 0)` 验证组长与孙进程全部退出。
    for _ in 0..20 {
        if !crate::platform::process_group_has_members(parent_pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!crate::platform::process_group_has_members(parent_pid));

    let saw_exit = tokio::time::timeout(Duration::from_secs(2), async {
        while let Some(ev) = rx.recv().await {
            if matches!(ev, AcpEvent::ProcessExited { .. }) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    assert!(saw_exit);
}

#[tokio::test]
async fn dropping_unshutdown_client_kills_process_group() {
    let temp = TempDirGuard::new("drop-guard");
    let script = temp.write_script(
        "hang_acp.py",
        r#"import json, subprocess, sys, time

subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])
line = sys.stdin.readline()
msg = json.loads(line)
sys.stdout.write(json.dumps({
    "jsonrpc": "2.0",
    "id": msg["id"],
    "result": {"protocolVersion": 1, "agentCapabilities": {}}
}) + "\n")
sys.stdout.flush()
while True:
    time.sleep(1)
"#,
    );
    let script_str = script.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str], &temp.dir, tx)
        .await
        .expect("spawn hang");
    let pid = client.pid().expect("pid");
    assert!(crate::platform::process_group_has_members(pid));

    // 不调用 shutdown() 直接 Drop：AcpChildGuard 必须强杀整组防孤儿。
    drop(client);
    for _ in 0..25 {
        if !crate::platform::process_group_has_members(pid) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!crate::platform::process_group_has_members(pid));
}

#[tokio::test]
async fn failed_initialize_reports_stderr_and_cleans_up() {
    let temp = TempDirGuard::new("init-fail");
    let script = temp.write_script(
        "fail_init.py",
        r#"import sys
sys.stderr.write("startup boom\n")
sys.stderr.flush()
sys.exit(2)
"#,
    );
    let script_str = script.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::unbounded_channel();
    let err = match AcpClient::spawn("python3", &["-u", &script_str], &temp.dir, tx).await {
        Ok(_) => panic!("expected initialize error"),
        Err(err) => err,
    };
    assert!(err.contains("startup boom"), "unexpected error: {err}");
}

#[tokio::test]
async fn shutdown_wakes_pending_permission_with_cancelled() {
    let temp = TempDirGuard::new("perm-cancel");
    let outcome_file = temp.dir.join("perm_outcome.txt");
    let script = temp.write_script(
        "perm_cancel_acp.py",
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

outcome_file = sys.argv[1]

while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    msg = json.loads(raw.strip())
    method = msg.get("method")
    rpc_id = msg.get("id")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"sessionId": "ses_perm"}})
    elif method == "session/prompt":
        send({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "session/request_permission",
            "params": {
                "sessionId": "ses_perm",
                "toolCall": {"title": "Write file", "kind": "edit"},
                "options": [{"optionId": "allow_once", "name": "Allow", "kind": "allow_once"}]
            }
        })
        resp = json.loads(sys.stdin.readline())
        with open(outcome_file, "w") as f:
            f.write(resp["result"]["outcome"]["outcome"])
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"stopReason": "cancelled"}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let outcome_str = outcome_file.to_string_lossy().into_owned();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str, &outcome_str], &temp.dir, tx)
        .await
        .expect("spawn");
    let sid = client.session_new(&temp.dir).await.expect("session_new");

    let prompt_fut = client.session_prompt(&sid, "edit");
    tokio::pin!(prompt_fut);

    // 收到权限询问但不立即回复，直接触发 `shutdown(Some(&sid))`。
    let _held_perm = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            tokio::select! {
                _ = &mut prompt_fut => panic!("prompt ended unexpectedly"),
                ev = rx.recv() => {
                    if let Some(perm @ AcpEvent::PermissionAsked { .. }) = ev {
                        return perm;
                    }
                }
            }
        }
    })
    .await
    .expect("permission asked");

    tokio::time::timeout(Duration::from_secs(3), client.shutdown(Some(&sid)))
        .await
        .expect("shutdown while permission pending");
    let recorded = std::fs::read_to_string(&outcome_file).expect("read recorded outcome");
    assert_eq!(recorded, "cancelled");
}

#[tokio::test]
#[ignore = "真实外部二进制冒烟：依赖本机 PATH 中已安装 opencode（cargo test --lib real_opencode_acp_smoke -- --ignored）"]
async fn real_opencode_acp_smoke_handshake_and_clean_shutdown() {
    let catalog = crate::chat::hybrid::adapters::discover_catalog();
    let opencode = catalog
        .iter()
        .find(|entry| entry.id == "opencode")
        .expect("opencode adapter registered");
    assert!(opencode.installed, "opencode must be installed in PATH");
    let program = opencode
        .binary_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| opencode.command.clone())
        .expect("opencode command");

    let cwd = std::env::current_dir().expect("cwd");
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn(&program, &["acp"], &cwd, tx)
        .await
        .expect("spawn real opencode acp");
    assert!(
        client.capabilities().load_session,
        "opencode acp should advertise loadSession"
    );

    let sid = client
        .session_new(&cwd)
        .await
        .expect("real opencode session/new");
    assert!(!sid.trim().is_empty(), "sessionId must be non-empty");

    tokio::time::timeout(Duration::from_secs(5), client.shutdown(Some(&sid)))
        .await
        .expect("real opencode acp shutdown within 5s");
}

#[test]
fn parse_initialize_result_accepts_snake_case_and_old_agent_version() {
    let payload = json!({
        "protocolVersion": 1,
        "agentCapabilities": {
            "load_session": true,
            "session_capabilities": { "close": {} }
        },
        "agentInfo": {
            "name": "agy",
            "version": "1.5.9"
        }
    });
    let caps = parse_initialize_result(&payload).expect("parse init");
    assert_eq!(caps.protocol_version, 1);
    assert!(caps.load_session);
    assert!(caps.supports_close);
    assert_eq!(caps.agent_name.as_deref(), Some("agy"));
    assert_eq!(caps.agent_version.as_deref(), Some("1.5.9"));
}

#[tokio::test]
async fn session_set_model_falls_back_to_legacy_rpc_when_config_option_unsupported() {
    let temp = TempDirGuard::new("legacy-set-model");
    let log_file = temp.dir.join("legacy_calls.log");
    let script = temp.write_script(
        "legacy_model_acp.py",
        r#"import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

log_file = sys.argv[1]
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    line = raw.strip()
    if not line:
        continue
    msg = json.loads(line)
    method = msg.get("method")
    rpc_id = msg.get("id")
    params = msg.get("params") or {}
    if method == "initialize":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": True, "sessionCapabilities": {"close": {}}}
            }
        })
    elif method == "session/new":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {
                "sessionId": "ses_legacy_1",
                "models": {
                    "currentModelId": "gpt-5",
                    "availableModels": [{"modelId": "gpt-5", "name": "GPT-5"}]
                }
            }
        })
    elif method == "session/set_config_option":
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "error": {"code": -32601, "message": "Method not found"}
        })
    elif method == "session/set_model":
        with open(log_file, "a") as f:
            f.write(f"{params.get('sessionId')}:{params.get('modelId')}\n")
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let log_str = log_file.to_string_lossy().into_owned();
    let (tx, _rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str, &log_str], &temp.dir, tx)
        .await
        .expect("spawn legacy mock");
    let (sid, initial) = client
        .session_new_with_config(&temp.dir)
        .await
        .expect("session/new");
    assert_eq!(initial.and_then(|c| c.current).as_deref(), Some("gpt-5"));

    let switched = client
        .session_set_model(&sid, "claude-opus-4")
        .await
        .expect("legacy session/set_model fallback")
        .expect("model config");
    assert_eq!(switched.current.as_deref(), Some("claude-opus-4"));

    let logged = std::fs::read_to_string(&log_file).expect("read log");
    assert_eq!(logged.trim(), "ses_legacy_1:claude-opus-4");

    tokio::time::timeout(Duration::from_secs(4), client.shutdown(Some(&sid)))
        .await
        .expect("shutdown legacy mock");
}
