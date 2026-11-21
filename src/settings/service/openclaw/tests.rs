//! `/api/openclaw*` 多主机往返、脱敏、校验、只读本机探测、配对与局域网一键导入探测测试。

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::super::tests::start;
use super::super::tests_helpers::{body, get, request, status, write};
use super::super::{OpenClawGatewayRuntimeSummary, OpenClawRuntimeSummary, SettingsEvent};
use crate::openclaw::protocol::WireFrame;

#[tokio::test]
async fn get_openclaw_returns_defaults_redacts_tokens_and_exposes_runtime_status() {
    let (service, _events, dir) = start("openclaw-get").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw?token={token}");

    let cfg_dir = dir.join("root").join("config");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir config");
    std::fs::write(
        cfg_dir.join("openclaw.json"),
        json!({
            "enabled": true,
            "default_gateway": "local",
            "gateways": [
                {
                    "id": "local",
                    "name": "Local",
                    "enabled": true,
                    "gateway_url": "ws://127.0.0.1:18789",
                    "auth_token": "saved-local-tok",
                    "device_token": "saved-local-dt",
                    "default_agent": "main"
                },
                {
                    "id": "lab-mac",
                    "name": "Lab Mac",
                    "enabled": true,
                    "gateway_url": "ws://192.168.1.50:18789",
                    "auth_token": "saved-remote-tok",
                    "device_token": "saved-remote-dt",
                    "default_agent": "coder"
                }
            ]
        })
        .to_string(),
    )
    .expect("write saved openclaw.json");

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
        gateways: vec![
            OpenClawGatewayRuntimeSummary {
                gateway_id: "local".to_string(),
                name: "Local".to_string(),
                gateway_url: "ws://127.0.0.1:18789".to_string(),
                enabled: true,
                connected: true,
                status_label: "Connected".to_string(),
                version: Some("2026.9.3".to_string()),
                agents: vec!["main".to_string(), "lily".to_string()],
                default_model: Some("google/gemini-3.8-flash".to_string()),
                max_image_bytes: 6_291_456,
                max_attachment_bytes: 19_464_192,
                ..Default::default()
            },
            OpenClawGatewayRuntimeSummary {
                gateway_id: "lab-mac".to_string(),
                name: "Lab Mac".to_string(),
                gateway_url: "ws://192.168.1.50:18789".to_string(),
                enabled: true,
                connected: false,
                status_label: "Pairing required".to_string(),
                pairing_required: true,
                pairing_request_id: Some("req-mac-1".to_string()),
                device_id: Some("dev-abc".to_string()),
                approve_command: Some("openclaw devices approve req-mac-1".to_string()),
                ..Default::default()
            },
        ],
    }));

    let resp = request(port, &get(&url)).await;
    assert_eq!(status(&resp), 200, "{resp}");
    let raw_body = body(&resp);
    for secret in [
        "saved-local-tok",
        "saved-local-dt",
        "saved-remote-tok",
        "saved-remote-dt",
        "secret-local-token",
    ] {
        assert!(
            !raw_body.contains(secret),
            "GET /api/openclaw must never return plaintext secret {secret}: {raw_body}"
        );
    }

    let parsed: Value = serde_json::from_str(raw_body).expect("json");
    assert_eq!(parsed["config"]["enabled"], true);
    assert_eq!(parsed["config"]["gateway_url"], "ws://127.0.0.1:18789");
    assert_eq!(parsed["config"]["auth_token"], "");
    assert_eq!(parsed["config"]["has_token"], true);
    assert_eq!(parsed["config"]["token_preview"], "sa...ok");
    let gateways = parsed["config"]["gateways"].as_array().expect("gateways");
    assert_eq!(gateways.len(), 2);
    assert_eq!(gateways[0]["auth_token"], "");
    assert_eq!(gateways[0]["device_token"], "");
    assert_eq!(gateways[0]["has_token"], true);
    assert_eq!(gateways[0]["has_device_token"], true);
    assert_eq!(gateways[1]["id"], "lab-mac");
    assert_eq!(gateways[1]["auth_token"], "");
    assert_eq!(gateways[1]["device_token"], "");
    assert_eq!(gateways[1]["has_token"], true);
    assert_eq!(gateways[1]["has_device_token"], true);
    assert_eq!(gateways[1]["token_preview"], "save...-tok");

    let dev_id = parsed["device_id"].as_str().unwrap_or_default();
    assert_eq!(dev_id.len(), 64, "expected sha256 hex device_id: {parsed}");
    assert!(
        cfg_dir.join("openclaw_device.json").is_file(),
        "device identity persisted"
    );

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
    let rt_gateways = parsed["runtime_gateways"]
        .as_array()
        .expect("runtime_gateways");
    assert_eq!(rt_gateways.len(), 2);
    assert_eq!(rt_gateways[1]["pairing_required"], true);
    assert_eq!(rt_gateways[1]["pairing_request_id"], "req-mac-1");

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
    let saved_body = body(&saved);
    assert!(
        !saved_body.contains("my-secret-tok"),
        "PUT /api/openclaw must never return plaintext auth_token: {saved_body}"
    );
    let parsed: Value = serde_json::from_str(saved_body).expect("json");
    assert_eq!(parsed["ok"], true);
    assert_eq!(parsed["config"]["gateway_url"], "ws://127.0.0.1:19444");
    assert_eq!(parsed["config"]["auth_token"], "");
    assert_eq!(parsed["config"]["has_token"], true);
    assert_eq!(parsed["config"]["token_preview"], "my...ok");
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

    // 空 auth_token 且无 clear_token 时保留磁盘已有令牌
    let preserve_body = r#"{
        "enabled": true,
        "gateway_url": "ws://127.0.0.1:19444",
        "auth_token": "",
        "default_agent": "main",
        "desktop_notifications": true,
        "in_app_alerts": true,
        "background_connect": true
    }"#;
    let preserved = request(port, &write("PUT", &url, preserve_body, Some(&origin))).await;
    assert_eq!(status(&preserved), 200, "{preserved}");
    let preserved_body = body(&preserved);
    assert!(!preserved_body.contains("my-secret-tok"));
    let preserved_json: Value = serde_json::from_str(preserved_body).expect("json");
    assert_eq!(preserved_json["config"]["auth_token"], "");
    assert_eq!(preserved_json["config"]["has_token"], true);
    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            assert_eq!(settings.auth_token, "my-secret-tok");
            assert_eq!(settings.default_agent, "main");
        }
        other => panic!("expected OpenClawChanged preserving token, got {other:?}"),
    }

    // 显式 clear_token: true 时清空令牌
    let clear_body = r#"{
        "enabled": true,
        "gateway_url": "ws://127.0.0.1:19444",
        "auth_token": "",
        "clear_token": true,
        "default_agent": "main",
        "desktop_notifications": true,
        "in_app_alerts": true,
        "background_connect": true
    }"#;
    let cleared = request(port, &write("PUT", &url, clear_body, Some(&origin))).await;
    assert_eq!(status(&cleared), 200, "{cleared}");
    let cleared_json: Value = serde_json::from_str(body(&cleared)).expect("json");
    assert_eq!(cleared_json["config"]["auth_token"], "");
    assert_eq!(cleared_json["config"]["has_token"], false);
    assert_eq!(cleared_json["config"]["token_preview"], Value::Null);
    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            assert_eq!(settings.auth_token, "");
        }
        other => panic!("expected OpenClawChanged clearing token, got {other:?}"),
    }

    let path = dir.join("root").join("config").join("openclaw.json");
    assert!(path.exists(), "config written to {}", path.display());

    service.shutdown();
}

#[tokio::test]
async fn put_openclaw_multi_host_preserves_and_clears_tokens_and_device_token_on_url_change() {
    let (service, mut events, dir) = start("openclaw-put-multi").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let cfg_dir = dir.join("root").join("config");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir config");
    std::fs::write(
        cfg_dir.join("openclaw.json"),
        json!({
            "enabled": true,
            "default_gateway": "lab-mac",
            "gateways": [
                {
                    "id": "local",
                    "name": "Local",
                    "enabled": true,
                    "gateway_url": "ws://127.0.0.1:18789",
                    "auth_token": "local-tok",
                    "device_token": "local-dev-tok"
                },
                {
                    "id": "lab-mac",
                    "name": "Lab Mac",
                    "enabled": true,
                    "gateway_url": "ws://192.168.1.50:18789",
                    "auth_token": "lab-shared-tok",
                    "device_token": "lab-dev-tok",
                    "default_agent": "coder"
                }
            ]
        })
        .to_string(),
    )
    .expect("write initial openclaw.json");

    // 1) 同 URL 保存：保留 auth_token 与 device_token
    let keep_body = json!({
        "enabled": true,
        "default_gateway": "lab-mac",
        "desktop_notifications": true,
        "in_app_alerts": true,
        "background_connect": true,
        "gateways": [
            {
                "id": "local",
                "name": "Local",
                "enabled": true,
                "gateway_url": "ws://127.0.0.1:18789",
                "auth_token": "",
                "clear_token": false,
                "default_agent": "",
                "allow_empty_token": false
            },
            {
                "id": "lab-mac",
                "name": "Lab Mac Mini",
                "enabled": true,
                "gateway_url": "ws://192.168.1.50:18789",
                "auth_token": "",
                "clear_token": false,
                "default_agent": "coder",
                "allow_empty_token": false
            }
        ]
    });
    let resp = request(
        port,
        &write("PUT", &url, &keep_body.to_string(), Some(&origin)),
    )
    .await;
    assert_eq!(status(&resp), 200, "{resp}");
    let raw = body(&resp);
    assert!(!raw.contains("lab-shared-tok") && !raw.contains("lab-dev-tok"));
    let parsed: Value = serde_json::from_str(raw).expect("json");
    assert_eq!(parsed["config"]["gateways"][1]["has_token"], true);
    assert_eq!(parsed["config"]["gateways"][1]["has_device_token"], true);

    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            let lab = settings.gateway("lab-mac").expect("lab-mac");
            assert_eq!(lab.name, "Lab Mac Mini");
            assert_eq!(lab.auth_token, "lab-shared-tok");
            assert_eq!(lab.device_token, "lab-dev-tok");
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }

    // 2) 旧版单机 PUT 不破坏现有远程主机
    let legacy_local = json!({
        "enabled": true,
        "gateway_url": "ws://127.0.0.1:18790",
        "auth_token": "",
        "default_agent": "main"
    });
    let legacy_resp = request(
        port,
        &write("PUT", &url, &legacy_local.to_string(), Some(&origin)),
    )
    .await;
    assert_eq!(status(&legacy_resp), 200, "{legacy_resp}");
    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            assert_eq!(
                settings.gateway("local").expect("local").gateway_url,
                "ws://127.0.0.1:18790"
            );
            assert!(
                settings.gateway("lab-mac").is_some(),
                "legacy PUT must preserve remote profiles"
            );
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }

    // 3) 变更远端 URL 必须清空旧 device_token；clear_token 清空 auth_token
    let url_changed_body = json!({
        "enabled": true,
        "default_gateway": "local",
        "gateways": [
            {
                "id": "local",
                "name": "Local",
                "enabled": true,
                "gateway_url": "ws://127.0.0.1:18790",
                "auth_token": ""
            },
            {
                "id": "lab-mac",
                "name": "Lab Mac Mini",
                "enabled": true,
                "gateway_url": "ws://192.168.1.99:18789",
                "auth_token": "",
                "clear_token": true,
                "allow_empty_token": true
            }
        ]
    });
    let changed_resp = request(
        port,
        &write("PUT", &url, &url_changed_body.to_string(), Some(&origin)),
    )
    .await;
    assert_eq!(status(&changed_resp), 200, "{changed_resp}");
    let changed_json: Value = serde_json::from_str(body(&changed_resp)).expect("json");
    assert_eq!(changed_json["config"]["gateways"][1]["has_token"], false);
    assert_eq!(
        changed_json["config"]["gateways"][1]["has_device_token"],
        false
    );
    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            let lab = settings.gateway("lab-mac").expect("lab-mac");
            assert_eq!(lab.gateway_url, "ws://192.168.1.99:18789");
            assert_eq!(lab.auth_token, "");
            assert_eq!(lab.device_token, "");
            assert!(lab.allow_empty_token);
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }

    // 4) 非法 default_gateway 被 400 拒绝
    let bad_default = request(
        port,
        &write(
            "PUT",
            &url,
            &json!({
                "enabled": true,
                "default_gateway": "missing-host",
                "gateways": [{ "id": "local", "name": "Local", "gateway_url": "ws://127.0.0.1:18789" }]
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_default), 400, "{bad_default}");

    service.shutdown();
}

#[tokio::test]
async fn post_openclaw_detect_handles_missing_and_present_configs() {
    let (service, _events, dir) = start("openclaw-detect").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw/detect?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let cfg_dir = dir.join("root").join("config");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir config");
    std::fs::write(
        cfg_dir.join("openclaw.json"),
        json!({
            "enabled": true,
            "default_gateway": "local",
            "gateways": [
                { "id": "local", "name": "Local", "gateway_url": "ws://127.0.0.1:18789" },
                { "id": "remote-1", "name": "Remote", "gateway_url": "ws://192.168.1.50:18789", "auth_token": "keep-me" }
            ]
        })
        .to_string(),
    )
    .expect("write multi-host openclaw.json");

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

    // 只读 detect 绝不覆盖 config/openclaw.json 中的远程主机
    let after_disk = std::fs::read_to_string(cfg_dir.join("openclaw.json")).expect("read disk");
    assert!(
        after_disk.contains("remote-1") && after_disk.contains("keep-me"),
        "detect must not overwrite remote gateways: {after_disk}"
    );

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
                            "auth": { "deviceToken": "issued-secret-dt" }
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
    let ok_raw = body(&ok_resp);
    assert!(
        !ok_raw.contains("issued-secret-dt"),
        "POST /api/openclaw/test must never leak issued_device_token: {ok_raw}"
    );
    let ok_json: Value = serde_json::from_str(ok_raw).expect("json");
    assert_eq!(ok_json["ok"], true);
    assert_eq!(ok_json["status"], "paired");
    assert_eq!(ok_json["version"], "2026.9.3");
    assert_eq!(ok_json["server_version"], "2026.9.3");
    assert_eq!(ok_json["default_agent"], "main");
    assert_eq!(ok_json["agents"], json!(["main", "lucy"]));
    assert_eq!(ok_json["models_count"], 1);
    assert!(ok_json["latency_ms"].is_u64());
    assert_eq!(
        ok_json["device_id"].as_str().unwrap_or_default().len(),
        64,
        "expected device_id: {ok_json}"
    );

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
    assert_eq!(auth_fail_json["status"], "auth_failed");
    assert_eq!(auth_fail_json["error_kind"], "auth_failed");
    assert!(
        auth_fail_json["hint"]
            .as_str()
            .is_some_and(|h| h.contains("Auto-detect")),
        "expected friendly auth hint: {auth_fail_json}"
    );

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
    assert_eq!(dead_json["status"], "unreachable");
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

#[tokio::test]
async fn post_openclaw_test_empty_token_falls_back_to_saved_detected_and_auth_none() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
    let ws_addr = listener.local_addr().expect("local addr");
    let ws_port = ws_addr.port();
    let ws_url = format!("ws://{ws_addr}");

    let require_token = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let require_token_srv = std::sync::Arc::clone(&require_token);
    let pairing_mode = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let pairing_mode_srv = std::sync::Arc::clone(&pairing_mode);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let require_token_conn = std::sync::Arc::clone(&require_token_srv);
            let pairing_mode_conn = std::sync::Arc::clone(&pairing_mode_srv);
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
                        if pairing_mode_conn.load(std::sync::atomic::Ordering::SeqCst) {
                            let pair_res = json!({
                                "type": "res",
                                "id": id,
                                "ok": false,
                                "error": {
                                    "code": "NOT_PAIRED",
                                    "message": "device pairing required",
                                    "details": { "code": "PAIRING_REQUIRED", "requestId": "req-test-1" }
                                }
                            });
                            let _ = ws.send(Message::Text(pair_res.to_string().into())).await;
                            break;
                        }
                        if require_token_conn.load(std::sync::atomic::Ordering::SeqCst) {
                            let token = params
                                .as_ref()
                                .and_then(|p| p.pointer("/auth/token"))
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();
                            let dev_token = params
                                .as_ref()
                                .and_then(|p| p.pointer("/auth/deviceToken"))
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();
                            if token != "saved-tok"
                                && token != "local-tok"
                                && dev_token != "dev-tok-99"
                            {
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
                    }
                    let payload = match method.as_str() {
                        "connect" => json!({ "server": { "version": "2026.9.3" } }),
                        "agents.list" => json!({ "agents": [{ "id": "main", "default": true }] }),
                        "models.list" => json!({ "models": [] }),
                        _ => json!({}),
                    };
                    let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            });
        }
    });

    let (service, _events, dir) = start("openclaw-test-fallback").await;
    let port = service.port();
    let token = service.token().to_string();
    let test_url = format!("/api/openclaw/test?token={token}");
    let put_url = format!("/api/openclaw?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    // 1) 保存磁盘令牌后，空 auth_token 测试回退到已保存令牌
    let put_resp = request(
        port,
        &write(
            "PUT",
            &put_url,
            &json!({ "enabled": true, "gateway_url": ws_url, "auth_token": "saved-tok" })
                .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&put_resp), 200, "{put_resp}");

    let test_saved = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({ "gateway_url": ws_url, "auth_token": "" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&test_saved), 200, "{test_saved}");
    let saved_json: Value = serde_json::from_str(body(&test_saved)).expect("json");
    assert_eq!(saved_json["ok"], true, "{saved_json}");

    // 2) 清空磁盘令牌后，回退本机 ~/.openclaw/openclaw.json 探测令牌
    let clear_resp = request(
        port,
        &write(
            "PUT",
            &put_url,
            &json!({
                "enabled": true,
                "gateway_url": ws_url,
                "auth_token": "",
                "clear_token": true
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&clear_resp), 200, "{clear_resp}");

    let openclaw_dir = dir.join("root").join(".openclaw");
    std::fs::create_dir_all(&openclaw_dir).expect("mkdir .openclaw");
    std::fs::write(
        openclaw_dir.join("openclaw.json"),
        json!({
            "gateway": {
                "port": ws_port,
                "auth": { "mode": "token", "token": "local-tok" }
            }
        })
        .to_string(),
    )
    .expect("write local token openclaw.json");

    let test_detected = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({ "gateway_url": ws_url, "auth_token": "" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&test_detected), 200, "{test_detected}");
    let detected_json: Value = serde_json::from_str(body(&test_detected)).expect("json");
    assert_eq!(detected_json["ok"], true, "{detected_json}");

    // 3) 按 gateway_id 回退已保存 device_token
    let cfg_path = dir.join("root").join("config").join("openclaw.json");
    std::fs::write(
        &cfg_path,
        json!({
            "enabled": true,
            "default_gateway": "local",
            "gateways": [
                {
                    "id": "local",
                    "name": "Local",
                    "enabled": true,
                    "gateway_url": "ws://127.0.0.1:18789",
                    "auth_token": ""
                },
                {
                    "id": "lab-node",
                    "name": "Lab Node",
                    "enabled": true,
                    "gateway_url": ws_url,
                    "auth_token": "",
                    "device_token": "dev-tok-99"
                }
            ]
        })
        .to_string(),
    )
    .expect("write lab-node device_token");

    let test_by_id = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({ "gateway_id": "lab-node", "gateway_url": ws_url, "auth_token": "" })
                .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&test_by_id), 200, "{test_by_id}");
    let by_id_json: Value = serde_json::from_str(body(&test_by_id)).expect("json");
    assert_eq!(by_id_json["ok"], true, "{by_id_json}");
    assert_eq!(by_id_json["status"], "paired");

    // 4) PairingRequired 返回结构化 request_id 与 approve_command
    pairing_mode.store(true, std::sync::atomic::Ordering::SeqCst);
    let test_pair = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({ "gateway_id": "lab-node", "gateway_url": ws_url, "auth_token": "" })
                .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&test_pair), 200, "{test_pair}");
    let pair_json: Value = serde_json::from_str(body(&test_pair)).expect("json");
    assert_eq!(pair_json["ok"], false);
    assert_eq!(pair_json["status"], "pairing_required");
    assert_eq!(pair_json["request_id"], "req-test-1");
    assert_eq!(
        pair_json["approve_command"],
        "openclaw devices approve req-test-1"
    );
    pairing_mode.store(false, std::sync::atomic::Ordering::SeqCst);

    // 5) 本机 auth.mode == "none" 时允许空令牌直连测试
    require_token.store(false, std::sync::atomic::Ordering::SeqCst);
    std::fs::write(
        openclaw_dir.join("openclaw.json"),
        json!({
            "gateway": {
                "port": ws_port,
                "auth": { "mode": "none" }
            }
        })
        .to_string(),
    )
    .expect("write local none-auth openclaw.json");

    let test_none = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({ "gateway_url": ws_url, "auth_token": "" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&test_none), 200, "{test_none}");
    let none_json: Value = serde_json::from_str(body(&test_none)).expect("json");
    assert_eq!(none_json["ok"], true, "{none_json}");

    server.abort();
    service.shutdown();
}

#[tokio::test]
async fn post_openclaw_import_probe_handles_paired_auto_save_and_pairing_required() {
    // Mock 1: 已配对成功并颁发 deviceToken
    let paired_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind paired");
    let paired_port = paired_listener.local_addr().expect("paired addr").port();
    let paired_server = tokio::spawn(async move {
        while let Ok((stream, _)) = paired_listener.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let challenge = json!({
                    "type": "event",
                    "event": "connect.challenge",
                    "payload": { "nonce": "n-import-1", "ts": 1700000000000i64 }
                });
                let _ = ws.send(Message::Text(challenge.to_string().into())).await;
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(WireFrame::Request { id, method, params }) = serde_json::from_str(&text)
                    else {
                        continue;
                    };
                    if method == "connect" {
                        let tok = params
                            .as_ref()
                            .and_then(|p| p.pointer("/auth/token"))
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if tok != "shared-lan-tok" {
                            let err = json!({
                                "type": "res",
                                "id": id,
                                "ok": false,
                                "error": { "code": "UNAUTHORIZED", "message": "bad token" }
                            });
                            let _ = ws.send(Message::Text(err.to_string().into())).await;
                            break;
                        }
                    }
                    let payload = match method.as_str() {
                        "connect" => json!({
                            "server": { "version": "2026.9.3" },
                            "auth": { "deviceToken": "imported-dt-777" }
                        }),
                        "agents.list" => json!({
                            "agents": [
                                { "id": "main" },
                                { "id": "coder", "default": true }
                            ]
                        }),
                        "models.list" => json!({ "models": [{ "id": "m1" }] }),
                        _ => json!({}),
                    };
                    let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            });
        }
    });

    // Mock 2: 连通但等待配对审批
    let pair_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind pair");
    let pair_port = pair_listener.local_addr().expect("pair addr").port();
    let pair_server = tokio::spawn(async move {
        while let Ok((stream, _)) = pair_listener.accept().await {
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                let challenge = json!({
                    "type": "event",
                    "event": "connect.challenge",
                    "payload": { "nonce": "n-pair-2", "ts": 1700000000000i64 }
                });
                let _ = ws.send(Message::Text(challenge.to_string().into())).await;
                if let Some(Ok(Message::Text(text))) = ws.next().await
                    && let Ok(WireFrame::Request { id, .. }) = serde_json::from_str(&text)
                {
                    let res = json!({
                        "type": "res",
                        "id": id,
                        "ok": false,
                        "error": {
                            "code": "NOT_PAIRED",
                            "message": "device not paired",
                            "details": { "code": "PAIRING_REQUIRED", "requestId": "req-lan-42" }
                        }
                    });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            });
        }
    });

    let (service, mut events, dir) = start("openclaw-import").await;
    let port = service.port();
    let token = service.token().to_string();
    let import_url = format!("/api/openclaw/import-probe?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    // 安全门禁：无 token 与跨源写入均被 403 拒绝
    let no_tok = request(
        port,
        &write(
            "POST",
            "/api/openclaw/import-probe",
            r#"{"host":"127.0.0.1"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&no_tok), 403);
    let bad_origin = request(
        port,
        &write(
            "POST",
            &import_url,
            r#"{"host":"127.0.0.1"}"#,
            Some("https://evil.example"),
        ),
    )
    .await;
    assert_eq!(status(&bad_origin), 403);

    // 1) Paired + auto_save: true 原子落盘并广播 OpenClawChanged，绝不回传明文令牌
    let paired_resp = request(
        port,
        &write(
            "POST",
            &import_url,
            &json!({
                "host": "127.0.0.1",
                "port": paired_port,
                "scheme": "ws",
                "auth_token": "shared-lan-tok",
                "name": "Lab Mini",
                "auto_save": true
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&paired_resp), 200, "{paired_resp}");
    let paired_raw = body(&paired_resp);
    assert!(
        !paired_raw.contains("shared-lan-tok") && !paired_raw.contains("imported-dt-777"),
        "import-probe must never leak tokens: {paired_raw}"
    );
    let paired_json: Value = serde_json::from_str(paired_raw).expect("json");
    assert_eq!(paired_json["ok"], true);
    assert_eq!(paired_json["status"], "paired");
    assert_eq!(paired_json["saved"], true);
    assert_eq!(paired_json["gateway_id"], "lab-mini");
    assert_eq!(paired_json["gateway_name"], "Lab Mini");
    assert_eq!(paired_json["server_version"], "2026.9.3");
    assert_eq!(paired_json["default_agent"], "coder");
    assert_eq!(paired_json["agents"], json!(["main", "coder"]));
    assert_eq!(paired_json["models_count"], 1);
    assert_eq!(
        paired_json["state"]["config"]["gateways"][1]["id"],
        "lab-mini"
    );
    assert_eq!(
        paired_json["state"]["config"]["gateways"][1]["has_token"],
        true
    );
    assert_eq!(
        paired_json["state"]["config"]["gateways"][1]["has_device_token"],
        true
    );

    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            let lab = settings.gateway("lab-mini").expect("lab-mini saved");
            assert_eq!(lab.auth_token, "shared-lan-tok");
            assert_eq!(lab.device_token, "imported-dt-777");
            assert_eq!(lab.default_agent, "coder");
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }

    // 2) PairingRequired 返回 request_id 与 approve_command，且不落盘
    let pair_resp = request(
        port,
        &write(
            "POST",
            &import_url,
            &json!({
                "host": format!("ws://127.0.0.1:{pair_port}"),
                "auth_token": "shared-lan-tok",
                "name": "Studio Mac",
                "auto_save": true
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&pair_resp), 200, "{pair_resp}");
    let pair_json: Value = serde_json::from_str(body(&pair_resp)).expect("json");
    assert_eq!(pair_json["ok"], false);
    assert_eq!(pair_json["status"], "pairing_required");
    assert_eq!(pair_json["saved"], false);
    assert_eq!(pair_json["request_id"], "req-lan-42");
    assert_eq!(
        pair_json["approve_command"],
        "openclaw devices approve req-lan-42"
    );
    assert_eq!(
        pair_json["device_id"].as_str().unwrap_or_default().len(),
        64
    );
    assert!(
        events.try_recv().is_err(),
        "pairing_required must not emit OpenClawChanged"
    );
    let saved_disk = std::fs::read_to_string(dir.join("root").join("config").join("openclaw.json"))
        .expect("read openclaw.json");
    assert!(
        !saved_disk.contains("studio-mac"),
        "pairing_required must not persist host"
    );

    // 3) 非法 scheme 返回 400；裸 IPv6 自动包裹 `[...]`
    let bad_scheme = request(
        port,
        &write(
            "POST",
            &import_url,
            r#"{"host":"http://192.168.1.50:18789","auth_token":"tok"}"#,
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&bad_scheme), 400, "{bad_scheme}");

    let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
    let dead_port = dead_listener.local_addr().expect("dead addr").port();
    drop(dead_listener);
    let ipv6_resp = request(
        port,
        &write(
            "POST",
            &import_url,
            &json!({ "host": "::1", "port": dead_port, "auth_token": "tok" }).to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&ipv6_resp), 200, "{ipv6_resp}");
    let ipv6_json: Value = serde_json::from_str(body(&ipv6_resp)).expect("json");
    assert_eq!(ipv6_json["status"], "unreachable");
    assert_eq!(ipv6_json["gateway_url"], format!("ws://[::1]:{dead_port}"));

    paired_server.abort();
    pair_server.abort();
    service.shutdown();
}

#[tokio::test]
async fn put_openclaw_changed_url_does_not_inherit_previous_auth_token() {
    let (service, mut events, dir) = start("openclaw-put-url-gate").await;
    let port = service.port();
    let token = service.token().to_string();
    let url = format!("/api/openclaw?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let cfg_dir = dir.join("root").join("config");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir config");
    std::fs::write(
        cfg_dir.join("openclaw.json"),
        json!({
            "enabled": true,
            "default_gateway": "lab-mac",
            "gateways": [
                { "id": "local", "name": "Local", "enabled": true, "gateway_url": "ws://127.0.0.1:18789" },
                {
                    "id": "lab-mac",
                    "name": "Lab Mac",
                    "enabled": true,
                    "gateway_url": "ws://192.168.1.50:18789",
                    "auth_token": "old-host-token",
                    "device_token": "old-host-device"
                }
            ]
        })
        .to_string(),
    )
    .expect("write openclaw.json");

    let put_body = json!({
        "enabled": true,
        "default_gateway": "lab-mac",
        "gateways": [
            {
                "id": "local",
                "name": "Local",
                "enabled": true,
                "gateway_url": "ws://127.0.0.1:18789",
                "auth_token": ""
            },
            {
                "id": "lab-mac",
                "name": "Lab Mac",
                "enabled": true,
                "gateway_url": "ws://192.168.1.77:18789",
                "auth_token": ""
            }
        ]
    });
    let resp = request(
        port,
        &write("PUT", &url, &put_body.to_string(), Some(&origin)),
    )
    .await;
    assert_eq!(status(&resp), 200, "{resp}");
    let parsed: Value = serde_json::from_str(body(&resp)).expect("json");
    assert_eq!(parsed["config"]["gateways"][1]["has_token"], false);
    assert_eq!(parsed["config"]["gateways"][1]["has_device_token"], false);

    match events.try_recv() {
        Ok(SettingsEvent::OpenClawChanged(settings)) => {
            let lab = settings.gateway("lab-mac").expect("lab-mac");
            assert_eq!(lab.gateway_url, "ws://192.168.1.77:18789");
            assert_eq!(lab.auth_token, "");
            assert_eq!(lab.device_token, "");
        }
        other => panic!("expected OpenClawChanged, got {other:?}"),
    }
    service.shutdown();
}

#[tokio::test]
async fn post_openclaw_test_changed_url_does_not_inherit_saved_auth_token() {
    let (service, _events, dir) = start("openclaw-test-url-gate").await;
    let port = service.port();
    let token = service.token().to_string();
    let test_url = format!("/api/openclaw/test?token={token}");
    let origin = format!("http://127.0.0.1:{port}");

    let cfg_dir = dir.join("root").join("config");
    std::fs::create_dir_all(&cfg_dir).expect("mkdir config");
    std::fs::write(
        cfg_dir.join("openclaw.json"),
        json!({
            "enabled": true,
            "default_gateway": "lab-node",
            "gateways": [
                {
                    "id": "lab-node",
                    "name": "Lab Node",
                    "enabled": true,
                    "gateway_url": "ws://192.168.1.50:18789",
                    "auth_token": "old-host-token"
                }
            ]
        })
        .to_string(),
    )
    .expect("write openclaw.json");

    let resp = request(
        port,
        &write(
            "POST",
            &test_url,
            &json!({
                "gateway_id": "lab-node",
                "gateway_url": "ws://127.0.0.1:19999",
                "auth_token": ""
            })
            .to_string(),
            Some(&origin),
        ),
    )
    .await;
    assert_eq!(status(&resp), 200, "{resp}");
    let parsed: Value = serde_json::from_str(body(&resp)).expect("json");
    assert_eq!(parsed["status"], "auth_failed");
    assert!(
        parsed["message"]
            .as_str()
            .is_some_and(|message| message.contains("empty")),
        "changed URL must not inherit saved auth_token: {parsed}"
    );
    service.shutdown();
}
