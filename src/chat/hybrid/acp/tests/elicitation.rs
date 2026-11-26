//! ACP `elicitation/create`（Form + URL）、`elicitation/complete` 与 v1/v2 权限解析单测。

use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use super::super::elicitation::{
    AcpElicitationDecision, AcpElicitationMode, encode_elicitation_decision,
    parse_elicitation_complete, parse_elicitation_request,
};
use super::super::protocol::{initialize_params, parse_permission_request};
use super::super::{AcpClient, AcpEvent};
use super::TempDirGuard;
use crate::chat::tools::ask::AskAnswers;

#[test]
fn initialize_params_advertises_form_and_url_elicitation_capabilities() {
    let params = initialize_params();
    assert_eq!(
        params["clientCapabilities"]["elicitation"]["form"],
        json!({})
    );
    assert_eq!(
        params["clientCapabilities"]["elicitation"]["url"],
        json!({})
    );
}

#[test]
fn form_schema_parsing_and_encode_answers_round_trip() {
    let req = parse_elicitation_request(
        json!("el_1"),
        &json!({
            "sessionId": "ses_1",
            "toolCallId": "tc_ask",
            "mode": "form",
            "message": "Configure target",
            "requestedSchema": {
                "type": "object",
                "required": ["env"],
                "properties": {
                    "env": {
                        "type": "string",
                        "title": "Environment",
                        "description": "Pick deployment target",
                        "enum": ["staging", "production"]
                    },
                    "env_custom": {
                        "type": "string",
                        "description": "Custom environment"
                    },
                    "strategy": {
                        "type": "string",
                        "title": "Rollout Strategy",
                        "oneOf": [
                            { "const": "fast", "title": "Fast", "description": "Immediate rollout" },
                            { "const": "canary", "title": "Canary", "description": "Gradual rollout" }
                        ]
                    },
                    "features": {
                        "type": "array",
                        "title": "Features",
                        "items": {
                            "oneOf": [
                                { "const": "metrics", "title": "Metrics" },
                                { "const": "tracing", "title": "Tracing" }
                            ]
                        }
                    },
                    "features_custom": {
                        "type": "string"
                    },
                    "dry_run": {
                        "type": "boolean",
                        "title": "Dry Run"
                    },
                    "retries": {
                        "type": "integer",
                        "title": "Retry Count"
                    },
                    "ratio": {
                        "type": "number",
                        "title": "Canary Ratio"
                    },
                    "notes": {
                        "type": "string",
                        "title": "Notes"
                    }
                }
            }
        }),
    )
    .expect("parse complex form");

    assert_eq!(req.session_id.as_deref(), Some("ses_1"));
    assert_eq!(req.tool_call_id.as_deref(), Some("tc_ask"));

    let AcpElicitationMode::Form { form, .. } = req.mode else {
        panic!("expected form mode");
    };

    // `<key>_custom` 不得生成独立题目，应合并进对应题目的 `custom_field`。
    assert_eq!(form.questions.len(), 7);
    let ids: Vec<&str> = form.questions.iter().map(|q| q.id.as_str()).collect();
    assert!(!ids.contains(&"env_custom"));
    assert!(!ids.contains(&"features_custom"));

    let env_q = form
        .questions
        .iter()
        .find(|q| q.id == "env")
        .expect("env question");
    assert_eq!(env_q.header, "Environment");
    assert_eq!(env_q.question, "Pick deployment target");
    assert!(!env_q.multi_select);
    assert_eq!(env_q.options.len(), 2);

    let strat_q = form
        .questions
        .iter()
        .find(|q| q.id == "strategy")
        .expect("strategy question");
    assert_eq!(strat_q.options[0].label, "Fast");
    assert_eq!(strat_q.options[0].description, "Immediate rollout");

    let feat_q = form
        .questions
        .iter()
        .find(|q| q.id == "features")
        .expect("features question");
    assert!(feat_q.multi_select);
    assert_eq!(feat_q.options.len(), 2);

    let bool_q = form
        .questions
        .iter()
        .find(|q| q.id == "dry_run")
        .expect("dry_run question");
    assert_eq!(bool_q.options.len(), 2);
    assert_eq!(bool_q.options[0].label, "Yes");
    assert_eq!(bool_q.options[1].label, "No");

    let retries_q = form
        .questions
        .iter()
        .find(|q| q.id == "retries")
        .expect("retries question");
    assert!(retries_q.options.is_empty());

    // 1) 标准选中 + multi-select + custom + boolean + numeric + free-text
    let mut answers = AskAnswers::new();
    answers.insert("env".into(), vec!["production".into()]);
    answers.insert("strategy".into(), vec!["Canary".into()]);
    answers.insert(
        "features".into(),
        vec!["Metrics".into(), "audit-log".into()],
    );
    answers.insert("dry_run".into(), vec!["Yes".into()]);
    answers.insert("retries".into(), vec!["3".into()]);
    answers.insert("ratio".into(), vec!["0.25".into()]);
    answers.insert("notes".into(), vec!["deploy carefully".into()]);

    let encoded = form.encode_answers(&answers);
    assert_eq!(encoded["env"], json!("production"));
    assert!(encoded.get("env_custom").is_none());
    assert_eq!(encoded["strategy"], json!("canary"));
    assert_eq!(encoded["features"], json!(["metrics"]));
    assert_eq!(encoded["features_custom"], json!("audit-log"));
    assert_eq!(encoded["dry_run"], json!(true));
    assert_eq!(encoded["retries"], json!(3));
    assert_eq!(encoded["ratio"], json!(0.25));
    assert_eq!(encoded["notes"], json!("deploy carefully"));

    // 2) OpenCode `<key>_custom` 手写覆盖单选枚举
    let mut custom_answers = AskAnswers::new();
    custom_answers.insert("env".into(), vec!["sandbox-eu".into()]);
    custom_answers.insert("dry_run".into(), vec!["No".into()]);
    custom_answers.insert("retries".into(), vec!["not-a-num".into()]);
    let custom_encoded = form.encode_answers(&custom_answers);
    assert!(custom_encoded.get("env").is_none());
    assert_eq!(custom_encoded["env_custom"], json!("sandbox-eu"));
    assert_eq!(custom_encoded["dry_run"], json!(false));
    assert_eq!(custom_encoded["retries"], json!("not-a-num"));
}

#[test]
fn form_empty_schema_fallback_and_header_truncation() {
    let empty_req = parse_elicitation_request(
        json!(1),
        &json!({
            "mode": "form",
            "message": "Provide extra context",
            "requestedSchema": { "type": "object", "properties": {} }
        }),
    )
    .expect("empty schema fallback");
    let AcpElicitationMode::Form { form, .. } = empty_req.mode else {
        panic!("expected form");
    };
    assert_eq!(form.questions.len(), 1);
    assert!(form.questions[0].options.is_empty());
    assert_eq!(form.questions[0].question, "Provide extra context");
    assert_eq!(form.required, vec![false]);
    assert_eq!(form.encode_answers(&AskAnswers::new()), json!({}));

    let long_title_req = parse_elicitation_request(
        json!(2),
        &json!({
            "mode": "form",
            "message": "Pick option",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "target_environment_name": {
                        "type": "string",
                        "title": "Very Long Property Header Title That Exceeds Limit",
                        "description": "Short detail"
                    }
                }
            }
        }),
    )
    .expect("single prop header truncation");
    let AcpElicitationMode::Form { form, .. } = long_title_req.mode else {
        panic!("expected form");
    };
    assert!(form.questions[0].header.chars().count() <= 24);
    assert_eq!(form.questions[0].question, "Pick option\nShort detail");
}

#[test]
fn url_mode_validation_and_decision_encoding() {
    let valid = parse_elicitation_request(
        json!(42),
        &json!({
            "sessionId": "ses_u",
            "mode": "url",
            "elicitationId": "oauth_1",
            "url": "HTTPS://auth.example.com:8443/oauth/authorize?code=1",
            "message": "Complete login in browser"
        }),
    )
    .expect("valid https url");
    match valid.mode {
        AcpElicitationMode::Url {
            elicitation_id,
            url,
            host,
            message,
        } => {
            assert_eq!(elicitation_id, "oauth_1");
            assert_eq!(url, "HTTPS://auth.example.com:8443/oauth/authorize?code=1");
            assert_eq!(host, "auth.example.com");
            assert_eq!(message, "Complete login in browser");
        }
        other => panic!("unexpected {other:?}"),
    }

    // 合法 IPv6 + 端口解析。
    let valid_ipv6 = parse_elicitation_request(
        json!(43),
        &json!({
            "mode": "url",
            "url": "https://[2001:db8::1]:8443/cb",
            "message": "IPv6 callback"
        }),
    )
    .expect("valid ipv6 url");
    assert!(matches!(
        valid_ipv6.mode,
        AcpElicitationMode::Url { host, .. } if host == "[2001:db8::1]"
    ));

    // 缺少 elicitationId 时回退 rpc_id 字符串。
    let fallback_id = parse_elicitation_request(
        json!(99),
        &json!({
            "mode": "url",
            "url": "http://localhost:3000/callback",
            "message": "Authorize"
        }),
    )
    .expect("fallback elicitationId");
    assert!(matches!(
        fallback_id.mode,
        AcpElicitationMode::Url { elicitation_id, host, .. }
            if elicitation_id == "99" && host == "localhost"
    ));

    // 拒绝危险或非法 URL（含 `@` userinfo 欺骗、无效 IPv6、非法端口）与未知模式。
    for bad_url in [
        "file:///etc/passwd",
        "javascript:alert(1)",
        "data:text/html,hi",
        "https:///no-host",
        "https://bad host.com/a",
        "https://evil.com\\@good.com",
        "https://accounts.google.com@evil.com/oauth",
        "https://user@example.com",
        "https://@evil.com",
        "https://a@b@evil.com",
        "https://[evil.com]/",
        "https://[:::1]/",
        "https://example.com:0/a",
        "https://example.com:99999999/a",
        "https://example.com:abc/a",
        "https://[::1]:0/a",
        "https://[::1]:99999999/a",
        "",
    ] {
        assert!(
            parse_elicitation_request(
                json!(1),
                &json!({ "mode": "url", "url": bad_url, "message": "x" })
            )
            .is_err(),
            "expected error for bad url `{bad_url}`"
        );
    }
    assert!(
        parse_elicitation_request(json!(1), &json!({ "mode": "custom_ui", "message": "x" }))
            .is_err()
    );

    assert_eq!(
        parse_elicitation_complete(&json!({ "elicitationId": "oauth_1" })).as_deref(),
        Some("oauth_1")
    );
    assert_eq!(parse_elicitation_complete(&json!({})), None);

    // 响应编码格式。
    let accept_line = encode_elicitation_decision(
        &json!("e1"),
        &AcpElicitationDecision::Accept {
            content: Some(json!({"env": "prod"})),
        },
    )
    .expect("encode accept");
    let accept_json: serde_json::Value = serde_json::from_str(&accept_line).expect("json");
    assert_eq!(
        accept_json["result"],
        json!({"action": "accept", "content": {"env": "prod"}})
    );

    let accept_url_line =
        encode_elicitation_decision(&json!(2), &AcpElicitationDecision::Accept { content: None })
            .expect("encode url accept");
    let accept_url_json: serde_json::Value = serde_json::from_str(&accept_url_line).expect("json");
    assert_eq!(accept_url_json["result"], json!({"action": "accept"}));

    let decline_line =
        encode_elicitation_decision(&json!(3), &AcpElicitationDecision::Decline).expect("decline");
    let decline_json: serde_json::Value = serde_json::from_str(&decline_line).expect("json");
    assert_eq!(decline_json["result"], json!({"action": "decline"}));

    let cancel_line =
        encode_elicitation_decision(&json!(4), &AcpElicitationDecision::Cancel).expect("cancel");
    let cancel_json: serde_json::Value = serde_json::from_str(&cancel_line).expect("json");
    assert_eq!(cancel_json["result"], json!({"action": "cancel"}));
}

#[test]
fn permission_request_parses_v1_diff_and_v2_title_description_subject() {
    let v1_diff = parse_permission_request(
        json!(10),
        &json!({
            "sessionId": "ses_1",
            "toolCall": {
                "toolCallId": "tc_edit",
                "title": "Edit src/main.rs",
                "kind": "edit",
                "description": "Update greeting message",
                "content": [
                    {
                        "type": "diff",
                        "path": "src/main.rs",
                        "oldText": "println!(\"hi\");",
                        "newText": "println!(\"hello\");"
                    }
                ]
            },
            "options": [{ "optionId": "allow", "name": "Allow", "kind": "allow_once" }]
        }),
    );
    assert_eq!(
        v1_diff.description.as_deref(),
        Some("Update greeting message")
    );
    let diff_preview = v1_diff.diff_preview.expect("diff preview");
    assert!(diff_preview.contains("src/main.rs"));
    assert!(diff_preview.contains("- println!(\"hi\");"));
    assert!(diff_preview.contains("+ println!(\"hello\");"));

    let v2_cmd = parse_permission_request(
        json!(11),
        &json!({
            "sessionId": "ses_2",
            "title": "Run workspace tests",
            "description": "Verify unit suite before finishing",
            "subject": {
                "type": "command",
                "command": "cargo test --lib",
                "cwd": "/tmp/worktree"
            },
            "options": [{ "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" }]
        }),
    );
    assert_eq!(v2_cmd.tool_title, "Run workspace tests");
    assert_eq!(v2_cmd.tool_kind.as_deref(), Some("execute"));
    assert_eq!(
        v2_cmd.description.as_deref(),
        Some("Verify unit suite before finishing")
    );
    assert_eq!(
        v2_cmd.command_preview.as_deref(),
        Some("cargo test --lib (cwd: /tmp/worktree)")
    );

    let v2_tool_call = parse_permission_request(
        json!(12),
        &json!({
            "sessionId": "ses_2",
            "title": "Patch config",
            "description": "Add elicitation key",
            "subject": {
                "type": "tool_call",
                "toolCallId": "tc_v2",
                "kind": "edit",
                "content": [{ "type": "diff", "path": "config.toml", "diff": "+elicitation = true" }]
            },
            "options": []
        }),
    );
    assert_eq!(v2_tool_call.tool_call_id.as_deref(), Some("tc_v2"));
    assert_eq!(v2_tool_call.tool_title, "Patch config");
    assert_eq!(
        v2_tool_call.diff_preview.as_deref(),
        Some("config.toml\n+elicitation = true")
    );
}

#[tokio::test]
async fn acp_io_handles_elicitation_form_url_invalid_params_complete_and_shutdown_cancel() {
    let temp = TempDirGuard::new("elicitation-io");
    let record_file = temp.dir.join("records.jsonl");
    let script = temp.write_script(
        "elicitation_acp.py",
        r#"import json, sys

record_file = sys.argv[1]

def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def record(item):
    with open(record_file, "a") as f:
        f.write(json.dumps(item) + "\n")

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
        record({"init_caps": params.get("clientCapabilities", {}).get("elicitation")})
        send({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}
        })
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"sessionId": "ses_el"}})
    elif method == "session/prompt":
        prompt_text = params.get("prompt", [{}])[0].get("text", "")
        if prompt_text == "shutdown_pending":
            send({
                "jsonrpc": "2.0",
                "id": "el_pending",
                "method": "elicitation/create",
                "params": {
                    "sessionId": "ses_el",
                    "mode": "form",
                    "message": "Will cancel on shutdown",
                    "requestedSchema": {"type": "object", "properties": {"x": {"type": "string"}}}
                }
            })
            resp = json.loads(sys.stdin.readline())
            record({"pending_resp": resp})
            send({"jsonrpc": "2.0", "id": rpc_id, "result": {"stopReason": "cancelled"}})
            continue

        # 1. 非法 URL -> 必须返回 -32602
        send({
            "jsonrpc": "2.0",
            "id": "el_bad_url",
            "method": "elicitation/create",
            "params": {"sessionId": "ses_el", "mode": "url", "url": "javascript:alert(1)", "message": "bad"}
        })
        record({"bad_url": json.loads(sys.stdin.readline())})

        # 2. 未知 mode -> 必须返回 -32602
        send({
            "jsonrpc": "2.0",
            "id": "el_bad_mode",
            "method": "elicitation/create",
            "params": {"sessionId": "ses_el", "mode": "unknown", "message": "bad"}
        })
        record({"bad_mode": json.loads(sys.stdin.readline())})

        # 3. 合法 form 请求
        send({
            "jsonrpc": "2.0",
            "id": "el_form",
            "method": "elicitation/create",
            "params": {
                "sessionId": "ses_el",
                "mode": "form",
                "message": "Choose target",
                "requestedSchema": {
                    "type": "object",
                    "properties": {"target": {"type": "string", "enum": ["dev", "prod"]}}
                }
            }
        })
        record({"form_resp": json.loads(sys.stdin.readline())})

        # 4. 合法 url 请求 + elicitation/complete 通知
        send({
            "jsonrpc": "2.0",
            "id": "el_url",
            "method": "elicitation/create",
            "params": {
                "sessionId": "ses_el",
                "mode": "url",
                "elicitationId": "oauth_9",
                "url": "https://example.com/auth",
                "message": "Sign in"
            }
        })
        record({"url_resp": json.loads(sys.stdin.readline())})
        send({
            "jsonrpc": "2.0",
            "method": "elicitation/complete",
            "params": {"elicitationId": "oauth_9"}
        })
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {"stopReason": "end_turn"}})
    elif method == "session/close":
        send({"jsonrpc": "2.0", "id": rpc_id, "result": {}})
"#,
    );

    let script_str = script.to_string_lossy().into_owned();
    let record_str = record_file.to_string_lossy().into_owned();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let client = AcpClient::spawn("python3", &["-u", &script_str, &record_str], &temp.dir, tx)
        .await
        .expect("spawn elicitation mock");
    let sid = client.session_new(&temp.dir).await.expect("session_new");

    let prompt_fut = client.session_prompt(&sid, "run");
    tokio::pin!(prompt_fut);
    let mut stop_reason = None;
    let mut saw_completed = false;

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            tokio::select! {
                res = &mut prompt_fut, if stop_reason.is_none() => {
                    stop_reason = Some(res.expect("prompt ok"));
                }
                ev = rx.recv() => {
                    let Some(ev) = ev else { break };
                    match ev {
                        AcpEvent::ElicitationAsked { request, reply } => match request.mode {
                            AcpElicitationMode::Form { form, .. } => {
                                let mut ans = AskAnswers::new();
                                ans.insert("target".into(), vec!["prod".into()]);
                                let content = form.encode_answers(&ans);
                                let _ = reply.send(AcpElicitationDecision::Accept {
                                    content: Some(content),
                                });
                            }
                            AcpElicitationMode::Url { host, .. } => {
                                assert_eq!(host, "example.com");
                                let _ = reply.send(AcpElicitationDecision::Accept { content: None });
                            }
                        },
                        AcpEvent::ElicitationCompleted { elicitation_id }
                            if elicitation_id == "oauth_9" =>
                        {
                            saw_completed = true;
                        }
                        AcpEvent::ElicitationCompleted { .. } => {}
                        _ => {}
                    }
                }
            }
            if stop_reason.is_some() && saw_completed {
                break;
            }
        }
    })
    .await
    .expect("elicitation prompt phase");
    assert_eq!(stop_reason.as_deref(), Some("end_turn"));

    // 第二轮：触发挂起 elicitation 并立即 shutdown，验证自动回复 cancel。
    let pending_fut = client.session_prompt(&sid, "shutdown_pending");
    tokio::pin!(pending_fut);
    let _held = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            tokio::select! {
                _ = &mut pending_fut => panic!("pending prompt ended early"),
                ev = rx.recv() => {
                    if let Some(req @ AcpEvent::ElicitationAsked { .. }) = ev {
                        return req;
                    }
                }
            }
        }
    })
    .await
    .expect("held elicitation");

    tokio::time::timeout(Duration::from_secs(3), client.shutdown(Some(&sid)))
        .await
        .expect("shutdown while elicitation pending");

    let recorded_raw = std::fs::read_to_string(&record_file).expect("read records");
    let lines: Vec<serde_json::Value> = recorded_raw
        .lines()
        .map(|l| serde_json::from_str(l).expect("parse record line"))
        .collect();

    assert_eq!(lines[0]["init_caps"], json!({"form": {}, "url": {}}));
    assert_eq!(lines[1]["bad_url"]["error"]["code"], -32602);
    assert_eq!(lines[2]["bad_mode"]["error"]["code"], -32602);
    assert_eq!(
        lines[3]["form_resp"]["result"],
        json!({"action": "accept", "content": {"target": "prod"}})
    );
    assert_eq!(lines[4]["url_resp"]["result"], json!({"action": "accept"}));
    assert_eq!(
        lines[5]["pending_resp"]["result"],
        json!({"action": "cancel"})
    );
}

#[test]
fn form_nullable_type_arrays_required_flags_and_duplicate_choice_labels() {
    let req = parse_elicitation_request(
        json!("el_nullable"),
        &json!({
            "mode": "form",
            "message": "Nullable & duplicate choices",
            "requestedSchema": {
                "type": "object",
                "required": ["confirm", "region"],
                "properties": {
                    "confirm": {
                        "type": ["boolean", "null"],
                        "title": "Confirm"
                    },
                    "tags": {
                        "type": ["array", "null"],
                        "title": "Tags",
                        "items": {
                            "oneOf": [
                                { "const": "api", "title": "API" },
                                { "const": "ui", "title": "UI" }
                            ]
                        }
                    },
                    "tags_custom": {
                        "type": ["string", "null"]
                    },
                    "count": {
                        "type": ["null", "integer"],
                        "title": "Count"
                    },
                    "region": {
                        "type": ["string", "null"],
                        "title": "Region",
                        "oneOf": [
                            { "const": "us-east-1", "title": "Default", "description": "US East" },
                            { "const": "eu-west-1", "title": "Default", "description": "EU West" }
                        ]
                    }
                }
            }
        }),
    )
    .expect("parse nullable & duplicate choice form");

    let AcpElicitationMode::Form { form, .. } = req.mode else {
        panic!("expected form mode");
    };

    // `tags_custom: ["string", "null"]` 应被吸收而不生成独立题目。
    assert_eq!(form.questions.len(), 4);
    let ids: Vec<&str> = form.questions.iter().map(|q| q.id.as_str()).collect();
    assert!(!ids.contains(&"tags_custom"));

    // 校验 `required` 与题目顺序一一对应。
    let expected_required: Vec<bool> = form
        .questions
        .iter()
        .map(|q| matches!(q.id.as_str(), "confirm" | "region"))
        .collect();
    assert_eq!(form.required, expected_required);

    let confirm_q = form
        .questions
        .iter()
        .find(|q| q.id == "confirm")
        .expect("confirm");
    assert_eq!(confirm_q.options.len(), 2);
    assert_eq!(confirm_q.options[0].label, "Yes");

    let tags_q = form
        .questions
        .iter()
        .find(|q| q.id == "tags")
        .expect("tags");
    assert!(tags_q.multi_select);
    assert_eq!(tags_q.options.len(), 2);

    let region_q = form
        .questions
        .iter()
        .find(|q| q.id == "region")
        .expect("region");
    assert_eq!(region_q.options.len(), 2);
    assert_eq!(region_q.options[0].label, "Default");
    assert_eq!(region_q.options[1].label, "Default (2)");

    let mut answers = AskAnswers::new();
    answers.insert("confirm".into(), vec!["Yes".into()]);
    answers.insert("tags".into(), vec!["API".into(), "ops".into()]);
    answers.insert("count".into(), vec!["7".into()]);
    answers.insert("region".into(), vec!["Default (2)".into()]);

    let encoded = form.encode_answers(&answers);
    assert_eq!(encoded["confirm"], json!(true));
    assert_eq!(encoded["tags"], json!(["api"]));
    assert_eq!(encoded["tags_custom"], json!("ops"));
    assert_eq!(encoded["count"], json!(7));
    assert_eq!(encoded["region"], json!("eu-west-1"));
}
