use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use base64::Engine;
use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::app::effects::Effect;
use crate::app::state::AppState;
use crate::app::toast::ToastKind;
use crate::config::openclaw::{LOCAL_GATEWAY_ID, OpenClawGatewayProfile, OpenClawSettings};
use crate::db::Database;
use crate::db::service::Persistence;
use crate::openclaw::protocol::{
    GatewayPolicy, OpenClawAgentInfo, OpenClawConnStatus, OpenClawDisconnectReason,
    OpenClawModelInfo, WireFrame,
};
use crate::openclaw::{GatewayOpenClawEvent, OpenClawEvent, OpenClawRpcResult};
use crate::tiling::PaneId;

async fn recv_app_event<F>(rx: &mut mpsc::UnboundedReceiver<AppEvent>, mut pred: F) -> AppEvent
where
    F: FnMut(&AppEvent) -> bool,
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
    .expect("timed out waiting for expected AppEvent")
}

async fn spawn_mock_gateway<F, Fut>(handler: F) -> (String, tokio::task::JoinHandle<()>)
where
    F: Fn(tokio::net::TcpStream, usize) -> Fut + Send + Sync + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local addr");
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

async fn accept_handshake_and_bootstrap(
    stream: tokio::net::TcpStream,
    version: &str,
) -> tokio_tungstenite::WebSocketStream<tokio::net::TcpStream> {
    let mut ws = tokio_tungstenite::accept_async(stream)
        .await
        .expect("accept ws");
    let challenge = json!({
        "type": "event",
        "event": "connect.challenge",
        "payload": { "nonce": "nonce-bridge-test", "ts": 1700000000000i64 }
    });
    ws.send(Message::Text(challenge.to_string().into()))
        .await
        .expect("send challenge");

    while let Some(Ok(Message::Text(text))) = ws.next().await {
        let frame: WireFrame = serde_json::from_str(&text).expect("parse wire frame");
        let WireFrame::Request { id, method, .. } = frame else {
            continue;
        };
        let payload = match method.as_str() {
            "connect" => json!({
                "server": { "version": version },
                "policy": {
                    "maxPayload": 26214400,
                    "tickIntervalMs": 30000,
                    "attachments": {
                        "maxBytes": 19464192,
                        "maxImageBytes": 6291456
                    }
                }
            }),
            "sessions.subscribe" => json!({ "sessions": [] }),
            "agents.list" => json!({
                "agents": [{
                    "id": "main",
                    "name": "Main",
                    "model": "google/gemini-3.8-flash",
                    "default": true
                }]
            }),
            "models.list" => json!({ "models": [] }),
            "commands.list" => json!({ "commands": [] }),
            "tasks.list" => json!({ "tasks": [] }),
            "cron.list" => json!({ "jobs": [] }),
            _ => break,
        };
        let res = json!({
            "type": "res",
            "id": id,
            "ok": true,
            "payload": payload,
        });
        ws.send(Message::Text(res.to_string().into()))
            .await
            .expect("send bootstrap response");
        if method == "cron.list" {
            break;
        }
    }
    ws
}

struct TempTestDir {
    root: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "lx-openclaw-bridge-{}-{label}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).expect("create temp test dir");
        Self { root }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn is_openclaw_effect_filters_all_openclaw_effects_from_sqlite_persistence() {
    let pane = PaneId::alloc();
    let gw = LOCAL_GATEWAY_ID.to_string();
    let openclaw_effects = vec![
        Effect::OpenClawSend {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: "main".into(),
            message: "hi".into(),
            attachment_paths: Vec::new(),
            queue_mode: None,
            idempotency_key: "k1".into(),
        },
        Effect::OpenClawCreateSession {
            gateway_id: gw.clone(),
            pane,
            agent_id: "main".into(),
            attempt_id: 1,
        },
        Effect::OpenClawAbort {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            run_id: Some("r1".into()),
        },
        Effect::OpenClawListSessions {
            gateway_id: gw.clone(),
            pane,
            agent_id: None,
        },
        Effect::OpenClawLoadHistory {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: Some("main".into()),
            silent: false,
            fallback_new_session_on_missing: false,
        },
        Effect::OpenClawPatchSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            label: Some("Title".into()),
            model: None,
        },
        Effect::OpenClawDeleteSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:tmp".into(),
        },
        Effect::OpenClawResetSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: Some("main".into()),
        },
        Effect::OpenClawCompactSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
        },
        Effect::OpenClawRewindSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: Some("main".into()),
            entry_id: "e1".into(),
            refill_text: "edit".into(),
        },
        Effect::OpenClawForkSession {
            gateway_id: gw.clone(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: Some("main".into()),
            entry_id: None,
            refill_text: None,
        },
        Effect::OpenClawRefreshTasksAndCron {
            gateway_id: gw.clone(),
        },
        Effect::OpenClawLoadCronRuns {
            gateway_id: gw.clone(),
            job_id: "c1".into(),
        },
        Effect::OpenClawCancelTask {
            gateway_id: gw.clone(),
            task_id: "t1".into(),
        },
        Effect::OpenClawRetryTask {
            gateway_id: gw.clone(),
            task_id: "t1".into(),
        },
        Effect::OpenClawDismissTask {
            gateway_id: gw.clone(),
            task_id: "t1".into(),
        },
        Effect::OpenClawRunCronNow {
            gateway_id: gw.clone(),
            job_id: "c1".into(),
        },
        Effect::OpenClawToggleCron {
            gateway_id: gw.clone(),
            job_id: "c1".into(),
            enabled: false,
        },
        Effect::OpenClawRemoveCron {
            gateway_id: gw.clone(),
            job_id: "c1".into(),
        },
        Effect::OpenClawResolveApproval {
            gateway_id: gw.clone(),
            id: "ap1".into(),
            decision: "allow-once".into(),
        },
        Effect::OpenClawResolveQuestion {
            gateway_id: gw.clone(),
            id: "q1".into(),
            answers: json!({}),
        },
        Effect::OpenClawAutoDetect {
            gateway_id: gw.clone(),
            pane,
        },
        Effect::OpenClawReconnect {
            gateway_id: gw.clone(),
        },
        Effect::PersistOpenClawDeviceToken {
            gateway_id: gw,
            device_token: "dt-1".into(),
        },
        Effect::OpenOpenClawSettings,
        Effect::SendDesktopNotification {
            title: "OpenClaw".into(),
            body: "Hydrate".into(),
        },
    ];

    for effect in &openclaw_effects {
        assert!(
            is_openclaw_effect(effect),
            "expected is_openclaw_effect=true for {effect:?}"
        );
    }
    assert!(!is_openclaw_effect(&Effect::LoadWorkspaceHistory));
    assert!(!is_openclaw_effect(&Effect::CopyToClipboard {
        text: "abc".into(),
        anchor: None,
    }));

    // 验证 Persistence::pump 不会消费或落库任何 OpenClaw 效应，全部原样留给事件层。
    let mut state = AppState::demo_lx();
    let total = openclaw_effects.len();
    state.effects = openclaw_effects;
    let db = Database::open_in_memory().expect("open in-memory db");
    let mut persistence = Persistence::with_database(db);
    let _ = persistence.pump(&mut state);
    assert_eq!(
        state.effects.len(),
        total,
        "Persistence::pump must defer every OpenClaw effect without touching SQLite"
    );
}

#[tokio::test]
async fn bridge_connects_packs_attachments_in_blocking_pool_and_reconfigures() {
    let (chat_send_tx, chat_send_rx) = oneshot::channel::<Value>();
    let chat_send_tx = Arc::new(tokio::sync::Mutex::new(Some(chat_send_tx)));

    let (url1, server1) = spawn_mock_gateway(move |stream, _idx| {
        let chat_send_tx = Arc::clone(&chat_send_tx);
        async move {
            let mut ws = accept_handshake_and_bootstrap(stream, "2026.9.3").await;
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let frame: WireFrame = serde_json::from_str(&text).expect("parse frame");
                if let WireFrame::Request { id, method, params } = frame
                    && method == "chat.send"
                {
                    if let Some(tx) = chat_send_tx.lock().await.take() {
                        let _ = tx.send(params.unwrap_or(Value::Null));
                    }
                    let res = json!({
                        "type": "res",
                        "id": id,
                        "ok": true,
                        "payload": { "runId": "run-bridge-1" }
                    });
                    let _ = ws.send(Message::Text(res.to_string().into())).await;
                }
            }
        }
    })
    .await;

    let (url2, server2) = spawn_mock_gateway(|stream, _idx| async move {
        let _ws = accept_handshake_and_bootstrap(stream, "2026.10.1").await;
        tokio::time::sleep(Duration::from_secs(1)).await;
    })
    .await;

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let settings1 = OpenClawSettings {
        enabled: true,
        background_connect: true,
        gateway_url: url1,
        auth_token: "bridge-test-token".to_string(),
        ..OpenClawSettings::default()
    }
    .normalize();
    let bridge = OpenClawBridge::spawn_with_activation(settings1, HashSet::new(), app_tx);

    let conn_ev = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                gateway_id,
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    ..
                },
            }) if gateway_id == LOCAL_GATEWAY_ID
        )
    })
    .await;
    match conn_ev {
        AppEvent::OpenClaw(GatewayOpenClawEvent {
            event: OpenClawEvent::ConnectionChanged { server_version, .. },
            ..
        }) => {
            assert_eq!(server_version.as_deref(), Some("2026.9.3"));
        }
        other => panic!("unexpected event: {other:?}"),
    }

    let _catalog_ev = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                event: OpenClawEvent::CatalogLoaded { .. },
                ..
            })
        )
    })
    .await;

    // 创建真实临时文件，验证 spawn_blocking 打包 base64 附件与超限文件降级提示。
    let dir = TempTestDir::new("send-attach");
    let small_path = dir.root.join("note.txt");
    std::fs::write(&small_path, b"hello openclaw").expect("write small file");
    let missing_path = dir.root.join("missing.bin");

    let mut state = AppState::demo_lx();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).policy = GatewayPolicy::default();
    let pane = state.active_tab().layout.focus();
    let send_effect = Effect::OpenClawSend {
        gateway_id: LOCAL_GATEWAY_ID.into(),
        pane,
        session_key: "agent:main:main".into(),
        agent_id: "main".into(),
        message: "check attachment".into(),
        attachment_paths: vec![small_path, missing_path],
        queue_mode: Some("steer".into()),
        idempotency_key: "idem-bridge-1".into(),
    };
    bridge.dispatch(&state, &send_effect);

    let toast_ev = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClawToast {
                kind: ToastKind::Warning,
                ..
            }
        )
    })
    .await;
    assert!(matches!(
        toast_ev,
        AppEvent::OpenClawToast {
            pane: p,
            kind: ToastKind::Warning,
            ..
        } if p == pane
    ));

    let send_params = tokio::time::timeout(Duration::from_secs(5), chat_send_rx)
        .await
        .expect("wait chat.send")
        .expect("chat.send params");
    assert_eq!(send_params["sessionKey"], "agent:main:main");
    assert_eq!(send_params["agentId"], "main");
    assert_eq!(send_params["queueMode"], "steer");
    assert_eq!(send_params["idempotencyKey"], "idem-bridge-1");
    assert!(
        send_params["message"]
            .as_str()
            .unwrap_or("")
            .contains("[Referenced local file:"),
        "missing attachment should degrade to path reference: {send_params}"
    );
    assert_eq!(send_params["attachments"][0]["type"], "file");
    assert_eq!(send_params["attachments"][0]["mimeType"], "text/plain");
    assert_eq!(send_params["attachments"][0]["fileName"], "note.txt");
    assert_eq!(
        send_params["attachments"][0]["content"],
        base64::engine::general_purpose::STANDARD.encode(b"hello openclaw")
    );

    // 验证 reconfigure 触发切换到第二个 Gateway。
    let settings2 = OpenClawSettings {
        enabled: true,
        background_connect: true,
        gateway_url: url2,
        auth_token: "bridge-test-token-2".to_string(),
        ..OpenClawSettings::default()
    }
    .normalize();
    bridge.reconfigure(settings2);

    let reconnected = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    server_version: Some(ver),
                    ..
                },
                ..
            }) if ver == "2026.10.1"
        )
    })
    .await;
    assert!(matches!(
        reconnected,
        AppEvent::OpenClaw(GatewayOpenClawEvent {
            event: OpenClawEvent::ConnectionChanged {
                status: OpenClawConnStatus::Connected,
                ..
            },
            ..
        })
    ));

    bridge.shutdown();
    server1.abort();
    server2.abort();
}

#[test]
fn build_runtime_summary_reflects_connected_and_disconnected_states() {
    let mut state = AppState::demo_lx();
    state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID).status =
        OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::GatewayUnreachable {
            url: "ws://127.0.0.1:18789".into(),
            detail: "connection refused".into(),
        });
    let offline = build_runtime_summary(&state);
    assert!(!offline.connected);
    assert_eq!(offline.status_label, "Gateway unreachable");
    assert_eq!(
        offline.detail.as_deref(),
        Some("ws://127.0.0.1:18789: connection refused")
    );
    assert!(offline.agents.is_empty());

    state.openclaw_config.default_agent = "lily".into();
    if let Some(gw_cfg) = state.openclaw_config.gateway_mut(LOCAL_GATEWAY_ID) {
        gw_cfg.default_agent = "lily".into();
    }
    {
        let gw = state.openclaw.ensure_gateway(LOCAL_GATEWAY_ID);
        gw.status = OpenClawConnStatus::Connected;
        gw.server_version = Some("2026.9.3".into());
        gw.policy = GatewayPolicy {
            max_payload_bytes: 26_214_400,
            tick_interval_ms: 30_000,
            max_attachment_bytes: 19_464_192,
            max_image_bytes: 6_291_456,
        };
        gw.agents = vec![
            OpenClawAgentInfo {
                id: "main".into(),
                name: "Main".into(),
                model: Some("google/gemini-3.8-flash".into()),
                is_default: true,
            },
            OpenClawAgentInfo {
                id: "lily".into(),
                name: "Lily".into(),
                model: Some("openai/gpt-5.4".into()),
                is_default: false,
            },
        ];
        gw.models = vec![OpenClawModelInfo {
            id: "google/gemini-3.8-flash".into(),
            provider: Some("google".into()),
            label: "Gemini 3.8 Flash".into(),
            context_window: Some(1_000_000),
            reasoning: true,
        }];
    }

    let online = build_runtime_summary(&state);
    assert!(online.connected);
    assert_eq!(online.status_label, "Connected");
    assert_eq!(online.detail, None);
    assert_eq!(online.version.as_deref(), Some("2026.9.3"));
    assert_eq!(online.agents, vec!["main".to_string(), "lily".to_string()]);
    assert_eq!(online.default_model.as_deref(), Some("openai/gpt-5.4"));
    assert_eq!(online.max_image_bytes, 6_291_456);
    assert_eq!(online.max_attachment_bytes, 19_464_192);
}

#[tokio::test]
async fn sync_activation_enforces_background_connect_and_automation_pane_presence() {
    let connections = Arc::new(AtomicUsize::new(0));
    let connections_cb = Arc::clone(&connections);
    let (url, server) = spawn_mock_gateway(move |stream, _idx| {
        connections_cb.fetch_add(1, Ordering::SeqCst);
        async move {
            let mut ws = accept_handshake_and_bootstrap(stream, "2026.10.2").await;
            while let Some(Ok(_)) = ws.next().await {}
        }
    })
    .await;

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let settings = OpenClawSettings {
        enabled: true,
        background_connect: false,
        gateway_url: url,
        auth_token: "sync-activation-token".to_string(),
        ..OpenClawSettings::default()
    }
    .normalize();

    let empty_active = HashSet::new();
    let local_active: HashSet<String> = [LOCAL_GATEWAY_ID.to_string()].into_iter().collect();

    // 1. enabled=true, background_connect=false, active_gateways={} => 保持不建连
    let mut bridge =
        OpenClawBridge::spawn_with_activation(settings.clone(), empty_active.clone(), app_tx);
    bridge.sync_activation(&settings, &empty_active);
    tokio::time::sleep(Duration::from_millis(40)).await;
    assert!(!bridge.is_client_spawned());
    assert!(!bridge.is_effective_enabled());
    assert_eq!(connections.load(Ordering::SeqCst), 0);

    // 2. 进入 Automation 窗格 (active_gateways={"local"}) => 立即启动并建连
    bridge.sync_activation(&settings, &local_active);
    let _ = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                gateway_id,
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    ..
                },
            }) if gateway_id == LOCAL_GATEWAY_ID
        )
    })
    .await;
    assert!(bridge.is_client_spawned_for(LOCAL_GATEWAY_ID));
    assert!(bridge.is_effective_enabled_for(LOCAL_GATEWAY_ID));
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    // 3. 离开 Automation 窗格且 background_connect=false => 断开 WS 并进入 Disabled
    bridge.sync_activation(&settings, &empty_active);
    let _ = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                gateway_id,
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
                    ..
                },
            }) if gateway_id == LOCAL_GATEWAY_ID
        )
    })
    .await;
    assert!(!bridge.is_effective_enabled());

    // 4. 开启 background_connect=true => 即使无 Automation 窗格也保持激活重连
    let bg_settings = OpenClawSettings {
        background_connect: true,
        ..settings
    };
    bridge.sync_activation(&bg_settings, &empty_active);
    let _ = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    ..
                },
                ..
            })
        )
    })
    .await;
    assert!(bridge.is_effective_enabled());
    assert_eq!(connections.load(Ordering::SeqCst), 2);

    bridge.shutdown();
    server.abort();
}

#[tokio::test]
async fn multi_host_bridge_connects_concurrently_and_rejects_invalid_remote_attachments() {
    let (url_a, server_a) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_handshake_and_bootstrap(stream, "2026.9.3").await;
        while let Some(Ok(_)) = ws.next().await {}
    })
    .await;
    let (url_b, server_b) = spawn_mock_gateway(|stream, _idx| async move {
        let mut ws = accept_handshake_and_bootstrap(stream, "2026.10.5").await;
        while let Some(Ok(_)) = ws.next().await {}
    })
    .await;

    let settings = OpenClawSettings {
        enabled: true,
        background_connect: true,
        default_gateway: LOCAL_GATEWAY_ID.into(),
        gateways: vec![
            OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.into(),
                name: "Local".into(),
                enabled: true,
                gateway_url: url_a,
                auth_token: "tok-a".into(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: false,
            },
            OpenClawGatewayProfile {
                id: "lab-b".into(),
                name: "Lab B".into(),
                enabled: true,
                gateway_url: url_b,
                auth_token: "tok-b".into(),
                device_token: String::new(),
                default_agent: "coder".into(),
                allow_empty_token: false,
            },
            OpenClawGatewayProfile {
                id: "remote-lan".into(),
                name: "Remote LAN".into(),
                enabled: true,
                gateway_url: "ws://192.0.2.55:18789".into(),
                auth_token: "tok-lan".into(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: false,
            },
        ],
        ..OpenClawSettings::default()
    };

    let (app_tx, mut app_rx) = mpsc::unbounded_channel();
    let bridge = OpenClawBridge::spawn_with_activation(settings.clone(), HashSet::new(), app_tx);

    let _ = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                gateway_id,
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    ..
                },
            }) if gateway_id == LOCAL_GATEWAY_ID
        )
    })
    .await;
    let _ = recv_app_event(&mut app_rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                gateway_id,
                event: OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    ..
                },
            }) if gateway_id == "lab-b"
        )
    })
    .await;

    // 远程主机缺失文件必须走 Remote 管线并回投 OpenClawRemoteAttachmentRejected（绝不发本机路径）
    let mut state = AppState::demo_lx();
    state.openclaw_config = settings;
    let pane = state.active_tab().layout.focus();
    let missing_remote_path = PathBuf::from("/nonexistent-remote-check/missing.bin");
    bridge.dispatch(
        &state,
        &Effect::OpenClawSend {
            gateway_id: "remote-lan".into(),
            pane,
            session_key: "agent:main:main".into(),
            agent_id: "main".into(),
            message: "check @[refer-file](/nonexistent-remote-check/missing.bin)".into(),
            attachment_paths: vec![missing_remote_path],
            queue_mode: None,
            idempotency_key: "idem-remote-reject".into(),
        },
    );

    let rejected = recv_app_event(&mut app_rx, |ev| {
        matches!(ev, AppEvent::OpenClawRemoteAttachmentRejected { .. })
    })
    .await;
    assert!(matches!(
        rejected,
        AppEvent::OpenClawRemoteAttachmentRejected { pane: p, .. } if p == pane
    ));

    bridge.shutdown();
    server_a.abort();
    server_b.abort();
}

#[test]
fn active_automation_gateways_connects_all_enabled_hosts_only_when_automation_pane_exists() {
    let mut state = AppState::demo_lx();
    state.openclaw_config = OpenClawSettings {
        enabled: true,
        background_connect: false,
        default_gateway: LOCAL_GATEWAY_ID.into(),
        gateways: vec![
            OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.into(),
                name: "Local".into(),
                enabled: true,
                gateway_url: "ws://127.0.0.1:18789".into(),
                auth_token: String::new(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: true,
            },
            OpenClawGatewayProfile {
                id: "lan-host".into(),
                name: "LAN Host".into(),
                enabled: true,
                gateway_url: "ws://192.168.1.50:18789".into(),
                auth_token: "tok".into(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: false,
            },
            OpenClawGatewayProfile {
                id: "disabled-host".into(),
                name: "Disabled".into(),
                enabled: false,
                gateway_url: "ws://192.168.1.99:18789".into(),
                auth_token: "tok".into(),
                device_token: String::new(),
                default_agent: "main".into(),
                allow_empty_token: false,
            },
        ],
        ..OpenClawSettings::default()
    };

    let pane = state.active_tab().layout.focus();
    // 初始为 Native 入口：不激活任何 OpenClaw 主机
    assert!(
        active_automation_gateways(&state).is_empty(),
        "未打开 Automation 窗格时必须零连接"
    );

    // 切到 Automation 入口：激活全部已启用主机（含局域网主机），排除已禁用主机
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = crate::app::state::LxEntry::Automation;
    let active = active_automation_gateways(&state);
    assert!(active.contains(LOCAL_GATEWAY_ID));
    assert!(active.contains("lan-host"));
    assert!(!active.contains("disabled-host"));

    // 切回 Native 入口：再次回到空集，断开全部主机
    state.pane_mut_anywhere(pane).expect("pane").lx.entry = crate::app::state::LxEntry::Native;
    assert!(active_automation_gateways(&state).is_empty());
}

#[tokio::test]
async fn dispatch_without_live_client_emits_rpc_failed_for_create_session() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let settings = OpenClawSettings {
        enabled: true,
        background_connect: false,
        gateways: vec![OpenClawGatewayProfile {
            id: "offline-lab".into(),
            name: "Offline Lab".into(),
            enabled: true,
            gateway_url: "ws://192.0.2.10:18789".into(),
            auth_token: "tok".into(),
            device_token: String::new(),
            default_agent: "main".into(),
            allow_empty_token: false,
        }],
        ..OpenClawSettings::default()
    };
    let bridge = OpenClawBridge::spawn_with_activation(settings, HashSet::new(), tx);
    assert!(
        !bridge.is_client_spawned_for("offline-lab"),
        "background_connect=false 且无激活窗格时不得建连"
    );
    let pane = PaneId::alloc();
    let state = AppState::demo_lx();
    bridge.dispatch(
        &state,
        &Effect::OpenClawCreateSession {
            gateway_id: "offline-lab".into(),
            pane,
            agent_id: "main".into(),
            attempt_id: 3,
        },
    );

    let event = recv_app_event(&mut rx, |ev| {
        matches!(
            ev,
            AppEvent::OpenClaw(GatewayOpenClawEvent {
                event: OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, .. }),
                ..
            }) if op == "sessions.create"
        )
    })
    .await;
    let AppEvent::OpenClaw(GatewayOpenClawEvent {
        gateway_id,
        event:
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                pane: failed_pane,
                op,
                session_key,
                attempt_id,
                message,
            }),
    }) = event
    else {
        panic!("expected OpenClaw RpcFailed event");
    };
    assert_eq!(gateway_id, "offline-lab");
    assert_eq!(failed_pane, Some(pane));
    assert_eq!(op, "sessions.create");
    assert_eq!(session_key, None);
    assert_eq!(attempt_id, Some(3));
    assert_eq!(message, "Gateway is not connected");
}
