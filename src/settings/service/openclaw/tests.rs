//! `/api/openclaw*` 往返、校验、只读本机探测、运行时摘要与短连接探测测试。

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::super::tests::start;
use super::super::tests_helpers::{body, get, request, status, write};
use super::super::{OpenClawRuntimeSummary, SettingsEvent};
use crate::openclaw::protocol::WireFrame;

#[tokio::test]
async fn get_openclaw_returns_defaults_redacts_detected_token_and_exposes_runtime_status() {
    let (service, _events, dir) = start("openclaw-get").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw?token={token}");

    let openclaw_dir = dir.join("root").join(".openclaw");
    std::fs::create_dir_all(&openclaw_dir).expect("mkdir .openclaw");
    std::fs::write(
        openclaw_dir.join("openclaw.json"),
        r#"{
            "gateway": {
                "port": 19123,
                "auth": { "mode": "token", "token": "secret-local-token" }
            },
            "agents": {
                "list": [
                    { "id": "main", "default": true },
                    { "id": "lily" }
                ]
            }
        }"#,
    )
    .expect("write local openclaw.json");

    service.set_openclaw_status(Some(OpenClawRuntimeSummary {
        connected: true,
        status_label: "Connected".to_string(),
        detail: None,
        version: Some("2026.9.3".to_string()),
        agents: vec!["main".to_string(), "lily".to_string()],
        default_model: Some("google/gemini-3.8-flash".to_string()),
        max_image_bytes: 6_291_456,
        max_attachment_bytes: 19_464_192,
    }));

    let resp = request(port, &get(&url)).await;
    assert_eq!(status(&resp), 200, "{resp}");
    let parsed: Value = serde_json::from_str(body(&resp)).expect("json");
    assert_eq!(parsed["config"]["enabled"], true);
    assert_eq!(parsed["config"]["gateway_url"], "ws://127.0.0.1:18789");
    assert_eq!(parsed["detected"]["installed"], true);
    assert_eq!(parsed["detected"]["gateway_url"], "ws://127.0.0.1:19123");
    assert_eq!(parsed["detected"]["auth_mode"], "token");
    assert_eq!(parsed["detected"]["has_token"], true);
    assert_eq!(parsed["detected"]["default_agent"], "main");
    assert_eq!(
        parsed["detected"]["configured_agents"],
        json!(["main", "lily"])
    );
    assert!(
        parsed["detected"].get("auth_token").is_none(),
        "GET /api/openclaw must redact detected auth_token: {parsed}"
    );
    assert_eq!(parsed["runtime_status"]["connected"], true);
    assert_eq!(parsed["runtime_status"]["version"], "2026.9.3");
    assert_eq!(
        parsed["runtime_status"]["default_model"],
        "google/gemini-3.8-flash"
    );

    service.shutdown();
}

#[tokio::test]
async fn put_openclaw_validates_saves_and_emits_event() {
    let (service, mut events, dir) = start("openclaw-put").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let invalid = request(
        port,
        &write(
            "PUT",
            &url,
            r#"{"enabled":true,"gateway_url":"http://127.0.0.1:18789","auth_token":"tok"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&invalid), 400, "{invalid}");
    assert!(
        events.try_recv().is_err(),
        "invalid PUT must not emit SettingsEvent"
    );

    let malformed = request(port, &write("PUT", &url, "{bad-json", Some(&origin))).await;
    assert_eq!(status(&malformed), 400, "{malformed}");

    let valid_body = r#"{
        "enabled": true,
        "gateway_url": "ws://127.0.0.1:19444",
        "auth_token": "my-secret-tok",
        "default_agent": "lily",
        "desktop_notifications": false,
        "in_app_alerts": true,
        "background_connect": false
    }"#;
    let saved = request(port, &write("PUT", &url, valid_body, Some(&origin))).await;
    assert_eq!(status(&saved), 200, "{saved}");
    let parsed: Value = serde_json::from_str(body(&saved)).expect("json");
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["config"]["gateway_url"], "ws://127.0.0.1:19444");
    assert_eq!(parsed["config"]["default_agent"], "lily");
    assert_eq!(parsed["config"]["desktop_notifications"], false);
    assert_eq!(parsed["config"]["background_connect"], false);

    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            assert_eq!(settings.gateway_url, "ws://127.0.0.1:19444");
            assert_eq!(settings.auth_token, "my-secret-tok");
            assert_eq!(settings.default_agent, "lily");
            assert!(!settings.desktop_notifications);
            assert!(settings.in_app_alerts);
            assert!(!settings.background_connect);
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }

    let path = dir.join("root").join("config").join("openclaw.json");
    assert!(path.exists(), "config written to {}", path.display());

    service.shutdown();
}

#[tokio::test]
async fn post_openclaw_detect_handles_missing_and_present_configs() {
    let (service, _events, dir) = start("openclaw-detect").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw/detect?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let missing = request(port, &write("POST", &url, "{}", Some(&origin))).await;
    assert_eq!(status(&missing), 200, "{missing}");
    let parsed_missing: Value = serde_json::from_str(body(&missing)).expect("json");
    assert_eq!(parsed_missing["installed"], false);
    let hint = parsed_missing["hint"].as_str().unwrap_or_default();
    assert!(hint.contains("openclaw onboard"), "missing hint: {hint}");

    let openclaw_dir = dir.join("root").join(".openclaw");
    std::fs::create_dir_all(&openclaw_dir).expect("mkdir .openclaw");
    std::fs::write(
        openclaw_dir.join("openclaw.json"),
        r#"{
            "gateway": {
                "port": 18789,
                "auth": { "mode": "token", "token": "detected-tok-123" }
            },
            "agents": {
                "list": [
                    { "id": "main", "default": true },
                    { "id": "amy" }
                ]
            }
        }"#,
    )
    .expect("write local openclaw.json");

    let found = request(port, &write("POST", &url, "{}", Some(&origin))).await;
    assert_eq!(status(&found), 200, "{found}");
    let parsed_found: Value = serde_json::from_str(body(&found)).expect("json");
    assert_eq!(parsed_found["installed"], true);
    assert_eq!(parsed_found["gateway_url"], "ws://127.0.0.1:18789");
    assert_eq!(parsed_found["auth_mode"], "token");
    assert_eq!(parsed_found["auth_token"], "detected-tok-123");
    assert_eq!(parsed_found["default_agent"], "main");
    assert_eq!(parsed_found["configured_agents"], json!(["main", "amy"]));

    service.shutdown();
}

#[tokio::test]
async fn post_openclaw_test_probes_mock_ws_and_handles_unreachable_port() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let ws_addr = listener.local_addr().expect("local addr");
    let ws_url = format!("ws://{ws_addr}");

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let challenge = json!({
                    "type": "event",
                    "event": "connect.challenge",
                    "payload": { "nonce": "n-1", "ts": 1700000000000i64 }
                });
                let _ = ws.send(Message::Text(challenge.to_string().into())).await;

                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(WireFrame::Request { id, method, params }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    if method == "connect" {
                        let token = params
                            .as_ref()
                            .and_then(|p| p.pointer("/auth/token"))
                            .and_then(|v| v.as_str())
                            .unwrap_or_default();
                        if token != "good-tok" {
                            let err_res = json!({
                                "type": "res",
                                "id": id,
                                "ok": false,
                                "error": { "code": "UNAUTHORIZED", "message": "bad token" }
                            });
                            let _ = ws.send(Message::Text(err_res.to_string().into())).await;
                            break;
                        }
                    }
                    let payload = match method.as_str() {
                        "connect" => json!({
                            "server": { "version": "2026.9.3" },
                            "policy": {
                                "attachments": {
                                    "maxBytes": 19464192,
                                    "maxImageBytes": 6291456
                                }
                            }
                        }),
                        "agents.list" => json!({
                            "agents": [
                                { "id": "main", "model": "google/gemini-3.8-flash", "default": true },
                                { "id": "lucy" }
                            ]
                        }),
                        "models.list" => json!({
                            "models": [{ "id": "google/gemini-3.8-flash" }]
                        }),
                        _ => json!({}),
                    };
                    let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            });
        }
    });

    let (service, _events, _dir) = start("openclaw-test").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw/test?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let ok_resp = request(
        port,
        &write(
            "POST",
            &url,
            &json!({ "gateway_url": ws_url, "auth_token": "good-tok" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&ok_resp), 200, "{ok_resp}");
    let ok_json: Value = serde_json::from_str(body(&ok_resp)).expect("json");
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["version"], "2026.9.3");
    assert_eq!(ok_json["agents"], json!(["main", "lucy"]));
    assert_eq!(ok_json["default_model"], "google/gemini-3.8-flash");
    assert_eq!(ok_json["max_image_bytes"], 6_291_456);
    assert_eq!(ok_json["max_attachment_bytes"], 19_464_192);

    let auth_fail_resp = request(
        port,
        &write(
            "POST",
            &url,
            &json!({ "gateway_url": ws_url, "auth_token": "bad-tok" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&auth_fail_resp), 200, "{auth_fail_resp}");
    let auth_fail_json: Value = serde_json::from_str(body(&auth_fail_resp)).expect("json");
    assert_eq!(auth_fail_json["ok"], false);
    assert_eq!(auth_fail_json["error_kind"], "auth_failed");
    assert!(
        auth_fail_json["hint"]
            .as_str()
            .is_some_and(|h| h.contains("Auto-detect")),
        "expected friendly auth hint: {auth_fail_json}"
    );

    // 分配并立即释放一个空闲端口，保证连接被拒。
    let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
    let dead_port = dead_listener.local_addr().expect("dead addr").port();
    drop(dead_listener);

    let dead_resp = request(
        port,
        &write(
            "POST",
            &url,
            &json!({
                "gateway_url": format!("ws://127.0.0.1:{dead_port}"),
                "auth_token": "good-tok"
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&dead_resp), 200, "{dead_resp}");
    let dead_json: Value = serde_json::from_str(body(&dead_resp)).expect("json");
    assert_eq!(dead_json["ok"], false);
    assert_eq!(dead_json["error_kind"], "gateway_unreachable");
    assert!(
        dead_json["hint"]
            .as_str()
            .is_some_and(|h| h.contains("openclaw gateway start")),
        "expected friendly unreachable hint: {dead_json}"
    );

    server.abort();
    service.shutdown();
}
