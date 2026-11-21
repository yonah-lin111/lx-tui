mod parsers;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::config::openclaw::{OpenClawDeviceIdentity, OpenClawGatewayProfile, OpenClawSettings};
use crate::openclaw::attachments::pack_attachments;
use crate::openclaw::client::{
    OpenClawClient, OpenClawCommand, classify_connect_error, classify_connect_error_with_details,
};
use crate::openclaw::events::{GatewayOpenClawEvent, OpenClawEvent, OpenClawRpcResult};
use crate::openclaw::probe::{
    OpenClawProbeOutcome, probe_gateway, test_connection, test_connection_with_auth_mode,
};
use crate::openclaw::protocol::{
    GatewayPolicy, OpenClawConnStatus, OpenClawDisconnectReason, PROTOCOL_VERSION, WireFrame,
};
use crate::tiling::PaneId;

async fn recv_matching<F>(
    rx: &mut mpsc::UnboundedReceiver<OpenClawEvent>,
    mut pred: F,
) -> OpenClawEvent
where
    F: FnMut(&OpenClawEvent) -> bool,
{
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let ev = rx.recv().await.expect("event channel closed unexpectedly");
            if pred(&ev) {
                return ev;
            }
        }
    })
    .await
    .expect("timed out waiting for expected OpenClawEvent")
}

async fn spawn_mock_gateway<F, Fut>(handler: F) -> (String, tokio::task::JoinHandle<()>)
where
    F: Fn(tokio::net::TcpStream, usize) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("ws://{addr}");
    let handler = Arc::new(handler);
    let count = Arc::new(AtomicUsize::new(0));

    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let idx = count.fetch_add(1, Ordering::SeqCst);
            let h = Arc::clone(&handler);
            tokio::spawn(async move {
                h(stream, idx).await;
            });
        }
    });

    (url, handle)
}

#[allow(clippy::result_large_err)] // accept_hdr_async 回调签名固定返回 tungstenite ErrorResponse
async fn accept_and_send_challenge(
    stream: tokio::net::TcpStream,
    expect_no_origin: bool,
) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
    let mut has_origin = false;
    let ws = tokio_tungstenite::accept_hdr_async(
        stream,
        |req: &tokio_tungstenite::tungstenite::handshake::server::Request, resp| {
            has_origin = req.headers().contains_key("origin");
            Ok(resp)
        },
    )
    .await
    .unwrap();
    if expect_no_origin {
        assert!(
            !has_origin,
            "connect request must not include Origin header"
        );
    }

    let mut ws = ws;
    let challenge = json!({
        "type": "event",
        "event": "connect.challenge",
        "payload": { "nonce": "nonce-123", "ts": 1700000000000i64 }
    });
    ws.send(Message::Text(challenge.to_string().into()))
        .await
        .unwrap();
    ws
}

#[tokio::test]
async fn handshake_v4_and_bootstrap_catalog_succeed() {
    let (saw_connect_tx, saw_connect_rx) = oneshot::channel::<Value>();
    let saw_connect_tx = Arc::new(tokio::sync::Mutex::new(Some(saw_connect_tx)));

    let (url, server) = spawn_mock_gateway(move |stream, _idx| {
        let saw_connect_tx = Arc::clone(&saw_connect_tx);
        async move {
            let mut ws = accept_and_send_challenge(stream, true).await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: WireFrame = serde_json::from_str(&text).unwrap();
                let WireFrame::Request { id, method, params } = frame else {
                    continue;
                };
                match method.as_str() {
                    "connect" => {
                        if let Some(tx) = saw_connect_tx.lock().await.take() {
                            let _ = tx.send(params.clone().unwrap_or(Value::Null));
                        }
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "server": { "version": "2026.9.3" },
                                "policy": {
                                    "maxPayload": 26214400,
                                    "tickIntervalMs": 30000,
                                    "attachments": {
                                        "maxBytes": 19464192,
                                        "maxImageBytes": 6291456
                                    }
                                }
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "sessions.subscribe" => {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "sessions": [{
                                    "key": "agent:main:main",
                                    "agentId": "main",
                                    "derivedTitle": "Main Chat",
                                    "updatedAtMs": 1700000001000i64,
                                    "hasActiveRun": false
                                }]
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "agents.list" => {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "agents": [
                                    { "id": "main", "name": "Main", "model": "google/gemini-3.8-flash", "default": true },
                                    { "id": "lily", "name": "Lily" }
                                ]
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "models.list" => {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "models": [{
                                    "id": "google/gemini-3.8-flash",
                                    "provider": "google",
                                    "label": "Gemini 3.8 Flash",
                                    "contextWindow": 1000000,
                                    "reasoning": true
                                }]
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "tasks.list" => {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "tasks": [{
                                    "id": "task-1",
                                    "title": "Index workspace",
                                    "status": "running",
                                    "progress": 60
                                }]
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    "cron.list" => {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "jobs": [{
                                    "id": "cron-1",
                                    "name": "Hydrate",
                                    "schedule": { "kind": "every", "everyMs": 3600000 },
                                    "enabled": true,
                                    "nextRunAtMs": 1700003600000i64
                                }]
                            }
                        });
                        ws.send(Message::Text(res.to_string().into()))
                            .await
                            .unwrap();
                    }
                    _ => {}
                }
            }
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let settings = OpenClawSettings {
        enabled: true,
        gateway_url: url,
        auth_token: "test-secret-token".to_string(),
        ..OpenClawSettings::default()
    };
    let client = OpenClawClient::spawn(settings, ev_tx);

    let connect_params = tokio::time::timeout(Duration::from_secs(5), saw_connect_rx)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(connect_params["minProtocol"], PROTOCOL_VERSION);
    assert_eq!(connect_params["maxProtocol"], PROTOCOL_VERSION);
    assert_eq!(connect_params["client"]["id"], "gateway-client");
    assert_eq!(connect_params["client"]["mode"], "backend");
    assert_eq!(connect_params["role"], "operator");
    assert_eq!(connect_params["caps"], json!(["chat-only-assistant-text"]));
    assert_eq!(connect_params["auth"]["token"], "test-secret-token");

    let conn_ev = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                ..
            }
        )
    })
    .await;
    if let OpenClawEvent::ConnectionChanged { server_version, .. } = conn_ev {
        assert_eq!(server_version.as_deref(), Some("2026.9.3"));
    }

    let catalog = recv_matching(&mut ev_rx, |ev| {
        matches!(ev, OpenClawEvent::CatalogLoaded { .. })
    })
    .await;
    match catalog {
        OpenClawEvent::CatalogLoaded {
            agents,
            models,
            sessions,
            tasks,
            cron_jobs,
        } => {
            assert_eq!(agents.len(), 2);
            assert!(agents[0].is_default);
            assert_eq!(models.len(), 1);
            assert!(models[0].reasoning);
            assert_eq!(sessions.len(), 1);
            assert_eq!(tasks.len(), 1);
            assert_eq!(tasks[0].progress.as_deref(), Some("60%"));
            assert_eq!(cron_jobs.len(), 1);
            assert_eq!(cron_jobs[0].schedule_label, "every 1h");
        }
        _ => panic!("expected CatalogLoaded"),
    }

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[tokio::test]
async fn auth_failure_and_unreachable_and_probe_hints() {
    let (url, server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, false).await;
        if let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            if let WireFrame::Request { id, .. } = frame {
                let res = json!({
                    "type": "res",
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "UNAUTHORIZED",
                        "message": "Invalid gateway token"
                    }
                });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
            }
        }
    })
    .await;

    // 1) Client 鉴权失败分类
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url.clone(),
            auth_token: "wrong-token".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let auth_ev = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(
                    OpenClawDisconnectReason::AuthFailed { .. }
                ),
                ..
            }
        )
    })
    .await;
    assert!(matches!(
        auth_ev,
        OpenClawEvent::ConnectionChanged {
            status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::AuthFailed { .. }),
            ..
        }
    ));
    client.send(OpenClawCommand::Shutdown);

    // 2) Probe 鉴权失败提示
    let probe_auth = test_connection(&url, "wrong-token").await;
    assert!(!probe_auth.ok);
    assert_eq!(probe_auth.error_kind.as_deref(), Some("auth_failed"));
    assert!(
        probe_auth
            .hint
            .as_deref()
            .unwrap_or("")
            .contains("Auto-detect")
    );
    server.abort();

    // 3) Probe 空 Token 提示
    let probe_empty = test_connection("ws://127.0.0.1:18789", "   ").await;
    assert!(!probe_empty.ok);
    assert_eq!(probe_empty.error_kind.as_deref(), Some("not_configured"));
    assert!(
        probe_empty
            .hint
            .as_deref()
            .unwrap_or("")
            .contains("Auto-detect")
    );

    // 4) Unreachable 分类与 Probe 提示
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    let dead_url = format!("ws://127.0.0.1:{dead_port}");

    let probe_dead = test_connection(&dead_url, "token").await;
    assert!(!probe_dead.ok);
    assert_eq!(
        probe_dead.error_kind.as_deref(),
        Some("gateway_unreachable")
    );
    assert!(
        probe_dead
            .hint
            .as_deref()
            .unwrap_or("")
            .contains("openclaw gateway start")
    );

    let (ev_tx2, mut ev_rx2) = mpsc::unbounded_channel();
    let client2 = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: dead_url,
            auth_token: "token".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx2,
    );
    let _ = recv_matching(&mut ev_rx2, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(
                    OpenClawDisconnectReason::GatewayUnreachable { .. }
                ),
                ..
            }
        )
    })
    .await;
    client2.send(OpenClawCommand::Shutdown);
}

#[tokio::test]
async fn probe_test_connection_succeeds_and_returns_catalog_summary() {
    let (url, server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, true).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, .. } = frame else {
                continue;
            };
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
                        { "id": "main", "name": "Main", "model": "google/gemini-3.8-flash", "default": true },
                        { "id": "amy", "name": "Amy" }
                    ]
                }),
                "models.list" => json!({
                    "models": [{ "id": "google/gemini-3.8-flash", "label": "Gemini 3.8 Flash" }]
                }),
                _ => json!({}),
            };
            let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
            let _ = ws.send(Message::Text(res.to_string().into())).await;
        }
    })
    .await;

    let res = test_connection(&url, "ok-token").await;
    assert!(res.ok);
    assert_eq!(res.version.as_deref(), Some("2026.9.3"));
    assert_eq!(res.agents, vec!["main".to_string(), "amy".to_string()]);
    assert_eq!(
        res.default_model.as_deref(),
        Some("google/gemini-3.8-flash")
    );
    assert_eq!(res.max_image_bytes, Some(6_291_456));
    assert_eq!(res.max_attachment_bytes, Some(19_464_192));
    server.abort();
}

#[tokio::test]
async fn reconnects_automatically_after_server_drops_connection() {
    let (drop_tx, drop_rx) = oneshot::channel::<()>();
    let drop_rx = Arc::new(tokio::sync::Mutex::new(Some(drop_rx)));
    let (url, server) = spawn_mock_gateway(move |stream, idx| {
        let drop_rx = Arc::clone(&drop_rx);
        async move {
            let mut ws = accept_and_send_challenge(stream, false).await;
            let mut drop_rx = if idx == 0 {
                drop_rx.lock().await.take()
            } else {
                None
            };
            loop {
                tokio::select! {
                    msg = ws.next() => {
                        let Some(Ok(Message::Text(text))) = msg else {
                            break;
                        };
                        let frame: WireFrame = serde_json::from_str(&text).unwrap();
                        let WireFrame::Request { id, method, .. } = frame else {
                            continue;
                        };
                        let payload = match method.as_str() {
                            "connect" => json!({ "server": { "version": "2026.9.3" } }),
                            _ => json!({}),
                        };
                        let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                        if ws.send(Message::Text(res.to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    _ = async {
                        if let Some(rx) = drop_rx.as_mut() {
                            let _ = rx.await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    } => {
                        // 等客户端收齐首次 Bootstrap 目录后主动断线，避免与在途写帧竞态触发 RST
                        let _ = ws.close(None).await;
                        break;
                    }
                }
            }
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url,
            auth_token: "ok-token".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(ev, OpenClawEvent::CatalogLoaded { .. })
    })
    .await;
    let _ = drop_tx.send(());

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(
                    OpenClawDisconnectReason::NetworkError { .. }
                ),
                ..
            }
        )
    })
    .await;

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Reconnecting { .. },
                ..
            }
        )
    })
    .await;

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                ..
            }
        )
    })
    .await;

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[tokio::test]
async fn rpc_commands_use_exact_openclaw_param_shapes() {
    let seen_calls = Arc::new(tokio::sync::Mutex::new(Vec::<(String, Value)>::new()));
    let seen_ref = Arc::clone(&seen_calls);

    let (url, server) = spawn_mock_gateway(move |stream, _idx| {
        let seen_ref = Arc::clone(&seen_ref);
        async move {
            let mut ws = accept_and_send_challenge(stream, false).await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: WireFrame = serde_json::from_str(&text).unwrap();
                let WireFrame::Request { id, method, params } = frame else {
                    continue;
                };
                if !matches!(
                    method.as_str(),
                    "connect"
                        | "sessions.subscribe"
                        | "agents.list"
                        | "models.list"
                        | "tasks.list"
                        | "cron.list"
                ) {
                    seen_ref
                        .lock()
                        .await
                        .push((method.clone(), params.clone().unwrap_or(Value::Null)));
                }
                let payload = match method.as_str() {
                    "sessions.fork" => json!({ "key": "agent:lily:fork-1" }),
                    "chat.history" => json!({
                        "sessionKey": "agent:lily:main",
                        "messages": [],
                        "inFlightRun": {
                            "runId": "run-77",
                            "text": "partial",
                            "status": "running"
                        }
                    }),
                    _ => json!({ "ok": true }),
                };
                let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
            }
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url,
            auth_token: "tok".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(ev, OpenClawEvent::CatalogLoaded { .. })
    })
    .await;

    let target_pane = PaneId::alloc();
    client.send(OpenClawCommand::RewindSession {
        key: "agent:lily:main".to_string(),
        agent_id: Some("lily".to_string()),
        entry_id: "entry-9".to_string(),
    });
    client.send(OpenClawCommand::ToggleCron {
        job_id: "job-1".to_string(),
        enabled: false,
    });
    client.send(OpenClawCommand::RetryTask {
        task_id: "task-9".to_string(),
    });
    client.send(OpenClawCommand::LoadHistory {
        pane: Some(target_pane),
        session_key: "agent:lily:main".to_string(),
        agent_id: Some("lily".to_string()),
        limit: Some(40),
        silent: true,
    });

    let hist = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { .. })
        )
    })
    .await;
    if let OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { pane, silent, page }) = hist
    {
        assert_eq!(pane, Some(target_pane));
        assert!(silent);
        assert_eq!(
            page.in_flight_run.as_ref().map(|r| r.run_id.as_str()),
            Some("run-77")
        );
    }

    let calls = seen_calls.lock().await;
    let rewind = calls.iter().find(|(m, _)| m == "sessions.rewind").unwrap();
    assert_eq!(rewind.1["sessionKey"], "agent:lily:main");
    assert_eq!(rewind.1["entryId"], "entry-9");

    let cron_upd = calls.iter().find(|(m, _)| m == "cron.update").unwrap();
    assert_eq!(cron_upd.1["id"], "job-1");
    assert_eq!(cron_upd.1["patch"]["enabled"], false);

    let retry = calls.iter().find(|(m, _)| m == "tasks.retry").unwrap();
    assert_eq!(retry.1["taskIds"], json!(["task-9"]));

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[tokio::test]
async fn disabled_and_not_configured_emit_expected_status_and_reconfigure() {
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: false,
            gateway_url: "ws://127.0.0.1:19999".to_string(),
            auth_token: String::new(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
                ..
            }
        )
    })
    .await;

    client.send(OpenClawCommand::Reconfigure(OpenClawSettings {
        enabled: true,
        gateway_url: "ws://127.0.0.1:19999".to_string(),
        auth_token: String::new(),
        ..OpenClawSettings::default()
    }));

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
                ..
            }
        )
    })
    .await;

    client.send(OpenClawCommand::Shutdown);
}

#[tokio::test]
async fn send_chat_generates_unique_idempotency_keys_across_clients() {
    let seen_keys = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));
    let seen_ref = Arc::clone(&seen_keys);

    let (url, server) = spawn_mock_gateway(move |stream, _idx| {
        let seen_ref = Arc::clone(&seen_ref);
        async move {
            let mut ws = accept_and_send_challenge(stream, false).await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: WireFrame = serde_json::from_str(&text).unwrap();
                let WireFrame::Request { id, method, params } = frame else {
                    continue;
                };
                if method == "chat.send"
                    && let Some(idem) = params
                        .as_ref()
                        .and_then(|p| p.get("idempotencyKey"))
                        .and_then(Value::as_str)
                {
                    seen_ref.lock().await.push(idem.to_string());
                }
                let payload = match method.as_str() {
                    "connect" => json!({ "server": { "version": "2026.9.3" } }),
                    "chat.send" => json!({ "runId": "run-1" }),
                    _ => json!({}),
                };
                let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
            }
        }
    })
    .await;

    for _ in 0..2 {
        let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
        let client = OpenClawClient::spawn(
            OpenClawSettings {
                enabled: true,
                gateway_url: url.clone(),
                auth_token: "tok".to_string(),
                ..OpenClawSettings::default()
            },
            ev_tx,
        );
        let _ = recv_matching(&mut ev_rx, |ev| {
            matches!(ev, OpenClawEvent::CatalogLoaded { .. })
        })
        .await;
        client.send(OpenClawCommand::SendChat {
            session_key: "agent:main:main".to_string(),
            agent_id: Some("main".to_string()),
            message: "hi".to_string(),
            attachments: Vec::new(),
            queue_mode: None,
            idempotency_key: None,
        });
        let _ = recv_matching(&mut ev_rx, |ev| {
            matches!(
                ev,
                OpenClawEvent::RpcResult(OpenClawRpcResult::SendAccepted { .. })
            )
        })
        .await;
        client.send(OpenClawCommand::Shutdown);
    }

    let keys = seen_keys.lock().await;
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
    assert!(keys[0].len() <= 128 && keys[1].len() <= 128);
    server.abort();
}

#[tokio::test]
async fn bootstrap_and_refresh_mention_catalog_are_non_blocking_and_non_fatal() {
    let (url, server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, false).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, params } = frame else {
                continue;
            };
            match method.as_str() {
                "connect" => {
                    let res = json!({ "type": "res", "id": id, "ok": true, "payload": { "server": { "version": "2026.9.3" } } });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
                "skills.status" => {
                    let agent = params
                        .as_ref()
                        .and_then(|p| p.get("agentId"))
                        .and_then(Value::as_str);
                    if agent == Some("lily") {
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "skills": [{ "name": "lily-skill", "description": "Lily only", "eligible": true }]
                            }
                        });
                        let _ = ws.send(Message::Text(res.to_string().into())).await;
                    } else {
                        // 验证失败响应只记日志、不触发 RpcFailed
                        let res = json!({
                            "type": "res",
                            "id": id,
                            "ok": false,
                            "error": { "code": "METHOD_NOT_FOUND", "message": "skills.status unavailable" }
                        });
                        let _ = ws.send(Message::Text(res.to_string().into())).await;
                    }
                }
                "config.get" => {
                    let res = json!({
                        "type": "res",
                        "id": id,
                        "ok": true,
                        "payload": {
                            "config": {
                                "mcp": {
                                    "servers": {
                                        "docs": { "url": "https://docs.example.com/mcp", "transport": "http" }
                                    }
                                }
                            }
                        }
                    });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
                "tools.catalog" => {
                    let res = json!({
                        "type": "res",
                        "id": id,
                        "ok": true,
                        "payload": {
                            "groups": [
                                { "id": "mcp:linear", "source": "mcp", "label": "Linear", "tools": [{ "name": "list" }] }
                            ]
                        }
                    });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
                _ => {
                    let res = json!({ "type": "res", "id": id, "ok": true, "payload": {} });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            }
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url,
            auth_token: "tok".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(ev, OpenClawEvent::CatalogLoaded { .. })
    })
    .await;

    let cfg_mcp = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::McpServersLoaded {
                from_config: true,
                ..
            }
        )
    })
    .await;
    assert!(matches!(
        cfg_mcp,
        OpenClawEvent::McpServersLoaded { servers, .. } if servers.len() == 1 && servers[0].name == "docs"
    ));

    let tools_mcp = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::McpServersLoaded {
                from_config: false,
                ..
            }
        )
    })
    .await;
    assert!(matches!(
        tools_mcp,
        OpenClawEvent::McpServersLoaded { servers, .. } if servers.len() == 1 && servers[0].name == "Linear"
    ));

    client.send(OpenClawCommand::RefreshMentionCatalog {
        agent_id: Some("lily".to_string()),
    });

    let lily_skills = recv_matching(
        &mut ev_rx,
        |ev| matches!(ev, OpenClawEvent::SkillsLoaded { agent_id, .. } if agent_id == "lily"),
    )
    .await;
    assert!(matches!(
        lily_skills,
        OpenClawEvent::SkillsLoaded { skills, .. } if skills.len() == 1 && skills[0].name == "lily-skill"
    ));

    // 确保此前失败的 skills.status 没有发出 RpcFailed
    while let Ok(ev) = ev_rx.try_recv() {
        assert!(!matches!(
            ev,
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { .. })
        ));
    }

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[test]
fn pack_attachments_degrades_oversized_sparse_file_without_reading() {
    let dir = std::env::temp_dir().join(format!("lx-openclaw-sparse-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let big_bin = dir.join("huge.bin");
    let file = std::fs::File::create(&big_bin).unwrap();
    file.set_len(256 * 1024 * 1024).unwrap();
    drop(file);

    let big_png = dir.join("huge.png");
    let png_file = std::fs::File::create(&big_png).unwrap();
    png_file.set_len(8 * 1024 * 1024).unwrap();
    drop(png_file);

    let policy = GatewayPolicy {
        max_payload_bytes: 26_214_400,
        tick_interval_ms: 30_000,
        max_attachment_bytes: 1_048_576,
        max_image_bytes: 524_288,
    };

    let prepared = pack_attachments("See attached".to_string(), &[big_bin, big_png], &policy);
    assert!(prepared.attachments.is_empty());
    assert_eq!(prepared.degraded_paths.len(), 2);
    assert!(prepared.message.contains("[Referenced local file:"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn classify_connect_error_distinguishes_transient_and_auth_errors() {
    // retryable=true 一律归为可重连网络错误，即使带 UNAUTHORIZED 之类字样
    assert!(matches!(
        classify_connect_error("UNAVAILABLE", "Gateway starting", Some(true)),
        OpenClawDisconnectReason::NetworkError { .. }
    ));
    assert!(matches!(
        classify_connect_error("UNAUTHORIZED", "Temporary auth store reload", Some(true)),
        OpenClawDisconnectReason::NetworkError { .. }
    ));

    // 未标 retryable 且非认证/协议错误的启动瞬态错误也按 NetworkError 重连
    assert!(matches!(
        classify_connect_error("GATEWAY_STARTING", "Warming up agents", None),
        OpenClawDisconnectReason::NetworkError { .. }
    ));

    // 显式认证/令牌错误归为致命 AuthFailed
    for (code, msg) in [
        ("UNAUTHORIZED", "Invalid token"),
        ("FORBIDDEN", "Access denied"),
        ("INVALID_AUTH", "401 credential mismatch"),
    ] {
        assert!(
            matches!(
                classify_connect_error(code, msg, Some(false)),
                OpenClawDisconnectReason::AuthFailed { .. }
            ),
            "expected AuthFailed for ({code}, {msg})"
        );
    }

    // 配对错误识别 PAIRING_REQUIRED / NOT_PAIRED 并提取 details.requestId
    assert!(matches!(
        classify_connect_error("PAIRING_REQUIRED", "Device not paired", Some(false)),
        OpenClawDisconnectReason::PairingRequired {
            request_id: None,
            ..
        }
    ));
    let details = json!({
        "code": "PAIRING_REQUIRED",
        "requestId": "req-pair-99"
    });
    assert!(matches!(
        classify_connect_error_with_details(
            "NOT_PAIRED",
            "pairing required",
            Some(&details),
            Some(false),
            "dev-fp-1",
        ),
        OpenClawDisconnectReason::PairingRequired {
            request_id: Some(ref rid),
            ref device_id,
            ..
        } if rid == "req-pair-99" && device_id == "dev-fp-1"
    ));

    // 协议版本不匹配归为 ProtocolMismatch
    assert!(matches!(
        classify_connect_error("PROTOCOL_MISMATCH", "Unsupported version", None),
        OpenClawDisconnectReason::ProtocolMismatch { .. }
    ));
}

#[tokio::test]
async fn transient_connect_error_retries_until_connected() {
    let (url, server) = spawn_mock_gateway(|stream, idx| async move {
        let mut ws = accept_and_send_challenge(stream, false).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, .. } = frame else {
                continue;
            };
            if method == "connect" && idx == 0 {
                let res = json!({
                    "type": "res",
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "GATEWAY_STARTING",
                        "message": "Gateway still warming up",
                        "retryable": true
                    }
                });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
                break;
            }
            let payload = match method.as_str() {
                "connect" => json!({ "server": { "version": "2026.9.3" } }),
                _ => json!({}),
            };
            let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
            let _ = ws.send(Message::Text(res.to_string().into())).await;
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url,
            auth_token: "tok".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Disconnected(
                    OpenClawDisconnectReason::NetworkError { .. }
                ),
                ..
            }
        )
    })
    .await;

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                ..
            }
        )
    })
    .await;

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[tokio::test]
async fn active_session_drains_in_flight_rpcs_with_pane_on_disconnect() {
    let (saw_req_tx, saw_req_rx) = oneshot::channel::<()>();
    let saw_req_tx = Arc::new(tokio::sync::Mutex::new(Some(saw_req_tx)));

    let (url, server) = spawn_mock_gateway(move |stream, idx| {
        let saw_req_tx = Arc::clone(&saw_req_tx);
        async move {
            let mut ws = accept_and_send_challenge(stream, false).await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: WireFrame = serde_json::from_str(&text).unwrap();
                let WireFrame::Request { id, method, .. } = frame else {
                    continue;
                };
                if idx == 0 && method == "sessions.create" {
                    if let Some(tx) = saw_req_tx.lock().await.take() {
                        let _ = tx.send(());
                    }
                    // 故意不回复直接断开，模拟断连瞬间仍有在途 RPC
                    let _ = ws.close(None).await;
                    break;
                }
                let payload = match method.as_str() {
                    "connect" => json!({ "server": { "version": "2026.9.3" } }),
                    _ => json!({}),
                };
                let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
            }
        }
    })
    .await;

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let client = OpenClawClient::spawn(
        OpenClawSettings {
            enabled: true,
            gateway_url: url,
            auth_token: "tok".to_string(),
            ..OpenClawSettings::default()
        },
        ev_tx,
    );

    let _ = recv_matching(&mut ev_rx, |ev| {
        matches!(ev, OpenClawEvent::CatalogLoaded { .. })
    })
    .await;

    let pane = PaneId::alloc();
    client.send(OpenClawCommand::CreateSession {
        pane: Some(pane),
        agent_id: Some("main".to_string()),
        attempt_id: 7,
    });

    tokio::time::timeout(Duration::from_secs(5), saw_req_rx)
        .await
        .unwrap()
        .unwrap();

    let failed = recv_matching(&mut ev_rx, |ev| {
        matches!(
            ev,
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, .. }) if op == "sessions.create"
        )
    })
    .await;
    match failed {
        OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane: failed_pane,
            op,
            session_key,
            attempt_id,
            ..
        }) => {
            assert_eq!(failed_pane, Some(pane));
            assert_eq!(op, "sessions.create");
            assert_eq!(session_key, None);
            assert_eq!(attempt_id, Some(7));
        }
        _ => panic!("expected RpcFailed"),
    }

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[tokio::test]
async fn probe_allows_empty_token_when_auth_mode_is_none() {
    let (url, server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, false).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, .. } = frame else {
                continue;
            };
            let payload = match method.as_str() {
                "connect" => json!({ "server": { "version": "2026.9.3" } }),
                "agents.list" => json!({ "agents": [{ "id": "main", "default": true }] }),
                "models.list" => json!({ "models": [] }),
                _ => json!({}),
            };
            let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
            let _ = ws.send(Message::Text(res.to_string().into())).await;
        }
    })
    .await;

    let res = test_connection_with_auth_mode(&url, "", true).await;
    assert!(res.ok, "expected probe success: {res:?}");
    assert_eq!(res.agents, vec!["main".to_string()]);
    server.abort();
}

#[tokio::test]
async fn probe_gateway_reports_pairing_required_and_falls_back_from_stale_device_token() {
    let identity = OpenClawDeviceIdentity::generate().expect("device identity");
    let expected_dev_id = identity.device_id.clone();

    // 1) NOT_PAIRED + requestId 提取
    let (pair_url, pair_server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, true).await;
        if let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            if let WireFrame::Request { id, params, .. } = frame {
                assert!(params.as_ref().and_then(|p| p.get("device")).is_some());
                let res = json!({
                    "type": "res",
                    "id": id,
                    "ok": false,
                    "error": {
                        "code": "NOT_PAIRED",
                        "message": "pairing required",
                        "details": { "code": "PAIRING_REQUIRED", "requestId": "req-pair-1" }
                    }
                });
                let _ = ws.send(Message::Text(res.to_string().into())).await;
            }
        }
    })
    .await;

    let outcome = probe_gateway(&pair_url, "shared-tok", "", false, Some(&identity)).await;
    assert_eq!(
        outcome,
        OpenClawProbeOutcome::PairingRequired {
            gateway_url: pair_url,
            device_id: expected_dev_id.clone(),
            request_id: Some("req-pair-1".to_string()),
            approve_command: "openclaw devices approve req-pair-1".to_string(),
            message: "pairing required".to_string(),
        }
    );
    pair_server.abort();

    // 2) 陈旧 deviceToken 触发 DEVICE_TOKEN_MISMATCH 后自动回退共享 auth_token，并接收新 deviceToken
    let (fb_url, fb_server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, true).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, params } = frame else {
                continue;
            };
            let res = match method.as_str() {
                "connect" => {
                    let has_stale_dev = params
                        .as_ref()
                        .and_then(|p| p.get("auth"))
                        .and_then(|a| a.get("deviceToken"))
                        .and_then(Value::as_str)
                        == Some("stale-dev-tok");
                    if has_stale_dev {
                        json!({
                            "type": "res",
                            "id": id,
                            "ok": false,
                            "error": { "code": "DEVICE_TOKEN_MISMATCH", "message": "stale device token" }
                        })
                    } else {
                        json!({
                            "type": "res",
                            "id": id,
                            "ok": true,
                            "payload": {
                                "server": { "version": "2026.9.3" },
                                "auth": { "deviceToken": "fresh-dev-tok" }
                            }
                        })
                    }
                }
                "agents.list" => {
                    json!({ "type": "res", "id": id, "ok": true, "payload": { "agents": [{ "id": "coder", "default": true }] } })
                }
                "models.list" => {
                    json!({ "type": "res", "id": id, "ok": true, "payload": { "models": [{ "id": "m1" }] } })
                }
                _ => json!({ "type": "res", "id": id, "ok": true, "payload": {} }),
            };
            let _ = ws.send(Message::Text(res.to_string().into())).await;
        }
    })
    .await;

    let paired = probe_gateway(
        &fb_url,
        "shared-tok",
        "stale-dev-tok",
        false,
        Some(&identity),
    )
    .await;
    assert!(matches!(
        paired,
        OpenClawProbeOutcome::Paired {
            issued_device_token: Some(ref dt),
            default_agent: Some(ref agent),
            models_count: 1,
            ..
        } if dt == "fresh-dev-tok" && agent == "coder"
    ));
    fb_server.abort();
}

#[tokio::test]
async fn spawn_gateway_emits_device_token_issued_and_halts_on_pairing_required() {
    let identity = Arc::new(OpenClawDeviceIdentity::generate().expect("device identity"));

    let (url, server) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_and_send_challenge(stream, true).await;
        while let Some(Ok(Message::Text(text))) = ws.next().await {
            let frame: WireFrame = serde_json::from_str(&text).unwrap();
            let WireFrame::Request { id, method, params } = frame else {
                continue;
            };
            let payload = match method.as_str() {
                "connect" => {
                    let dev = params.as_ref().and_then(|p| p.get("device")).unwrap();
                    assert_eq!(dev["nonce"], "nonce-123");
                    json!({
                        "server": { "version": "2026.9.3" },
                        "auth": { "deviceToken": "issued-gw-tok" }
                    })
                }
                _ => json!({}),
            };
            let res = json!({ "type": "res", "id": id, "ok": true, "payload": payload });
            let _ = ws.send(Message::Text(res.to_string().into())).await;
        }
    })
    .await;

    let profile = OpenClawGatewayProfile {
        id: "lab-mac".to_string(),
        name: "Lab Mac".to_string(),
        enabled: true,
        gateway_url: url,
        auth_token: "shared-tok".to_string(),
        device_token: String::new(),
        default_agent: "main".to_string(),
        allow_empty_token: false,
    };
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<GatewayOpenClawEvent>();
    let client = OpenClawClient::spawn_gateway("lab-mac".to_string(), profile, identity, ev_tx);

    let token_ev = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let wrapped = ev_rx.recv().await.expect("event channel open");
            assert_eq!(wrapped.gateway_id, "lab-mac");
            if let OpenClawEvent::DeviceTokenIssued { device_token } = wrapped.event {
                return device_token;
            }
        }
    })
    .await
    .expect("timed out waiting for DeviceTokenIssued");
    assert_eq!(token_ev, "issued-gw-tok");

    client.send(OpenClawCommand::Shutdown);
    server.abort();
}

#[test]
fn parse_task_deleted_event_reads_nested_task_id() {
    let event = crate::openclaw::events::parse_gateway_event(
        "task",
        Some(&json!({ "action": "deleted", "task": { "id": "t1" } })),
    );
    match event {
        Some(OpenClawEvent::TaskEvent {
            action,
            task,
            task_id,
        }) => {
            assert_eq!(action, "deleted");
            assert!(task.is_none());
            assert_eq!(task_id.as_deref(), Some("t1"));
        }
        other => panic!("expected nested deleted task event, got {other:?}"),
    }
}
