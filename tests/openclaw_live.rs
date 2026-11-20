//! 真实本机 OpenClaw 2026.9.3 Gateway 端到端集成测试（需显式 `--ignored` 运行）。
//!
//! 严禁在代码或输出中写入任何真实 Token 或密钥；连接参数一律通过 `detect_local_openclaw()` 只读探测。

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use tokio::sync::{Mutex, mpsc};

use lx_tui::config::openclaw::{OpenClawSettings, detect_local_openclaw};
use lx_tui::openclaw::attachments::pack_attachments;
use lx_tui::openclaw::client::{OpenClawClient, OpenClawCommand};
use lx_tui::openclaw::events::{ChatTerminalOutcome, OpenClawEvent, OpenClawRpcResult};
use lx_tui::openclaw::probe::test_connection;
use lx_tui::openclaw::protocol::{
    GatewayPolicy, OpenClawCommandSource, OpenClawConnStatus, OpenClawDisconnectReason,
};

const EVENT_TIMEOUT: Duration = Duration::from_secs(30);
const CHAT_TURN_TIMEOUT: Duration = Duration::from_secs(60);

async fn recv_until<T, F>(
    rx: &mut mpsc::UnboundedReceiver<OpenClawEvent>,
    timeout: Duration,
    label: &str,
    mut matcher: F,
) -> Result<T, String>
where
    F: FnMut(OpenClawEvent) -> Result<Option<T>, String>,
{
    tokio::time::timeout(timeout, async {
        loop {
            let Some(ev) = rx.recv().await else {
                return Err(format!("event channel closed while waiting for {label}"));
            };
            if let Some(val) = matcher(ev)? {
                return Ok(val);
            }
        }
    })
    .await
    .map_err(|_| format!("timed out after {timeout:?} waiting for {label}"))?
}

fn create_temp_png(dir: &std::path::Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create temp dir failed: {e}"))?;
    let path = dir.join("tiny-1x1.png");
    let img = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
    img.save(&path)
        .map_err(|e| format!("save 1x1 png failed: {e}"))?;
    Ok(path)
}

async fn send_chat_and_collect_reply(
    client: &OpenClawClient,
    ev_rx: &mut mpsc::UnboundedReceiver<OpenClawEvent>,
    session_key: &str,
    agent_id: &str,
    message: String,
    attachments: Vec<lx_tui::openclaw::RpcChatAttachment>,
) -> Result<String, String> {
    client.send(OpenClawCommand::SendChat {
        session_key: session_key.to_string(),
        agent_id: Some(agent_id.to_string()),
        message,
        attachments,
        queue_mode: None,
        idempotency_key: None,
    });

    let mut accepted = false;
    let mut accumulated = String::new();
    let mut terminal_reached = false;

    tokio::time::timeout(CHAT_TURN_TIMEOUT, async {
        while !(accepted && terminal_reached) {
            let Some(ev) = ev_rx.recv().await else {
                return Err("event channel closed during chat turn".to_string());
            };
            match ev {
                OpenClawEvent::RpcResult(OpenClawRpcResult::SendAccepted {
                    session_key: sk,
                    run_id,
                }) if sk == session_key => {
                    eprintln!("[live] SendAccepted session={sk} run_id={run_id:?}");
                    accepted = true;
                }
                OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                    op,
                    session_key: sk,
                    message,
                }) if op == "chat.send" && sk.as_deref() == Some(session_key) => {
                    return Err(format!("chat.send failed for {session_key}: {message}"));
                }
                OpenClawEvent::ChatDelta {
                    session_key: sk,
                    delta_text,
                    replace,
                    phase_status,
                    ..
                } if sk == session_key => {
                    if let Some(status) = phase_status {
                        eprintln!("[live] ChatDelta status={status}");
                    }
                    if replace {
                        accumulated = delta_text;
                    } else {
                        accumulated.push_str(&delta_text);
                    }
                }
                OpenClawEvent::ChatTerminal {
                    session_key: sk,
                    outcome,
                    usage,
                    ..
                } if sk == session_key => {
                    eprintln!("[live] ChatTerminal outcome={outcome:?} usage={usage:?}");
                    match outcome {
                        ChatTerminalOutcome::Final => {
                            terminal_reached = true;
                        }
                        ChatTerminalOutcome::Aborted => {
                            return Err(format!("chat turn aborted for {session_key}"));
                        }
                        ChatTerminalOutcome::Error { message, kind } => {
                            return Err(format!(
                                "chat turn error for {session_key}: {message} (kind={kind:?})"
                            ));
                        }
                    }
                }
                other => {
                    eprintln!("[live] other event during chat turn: {other:?}");
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| format!("timed out waiting for chat turn completion on {session_key}"))??;

    Ok(accumulated)
}

async fn delete_session_best_effort(
    client: &OpenClawClient,
    ev_rx: &mut mpsc::UnboundedReceiver<OpenClawEvent>,
    key: &str,
) -> Result<(), String> {
    eprintln!("[live] cleanup deleting session={key}");
    client.send(OpenClawCommand::DeleteSession {
        key: key.to_string(),
    });
    recv_until(
        ev_rx,
        EVENT_TIMEOUT,
        &format!("SessionDeleted({key})"),
        |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionDeleted { key: k }) if k == key => {
                Ok(Some(()))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                op,
                session_key,
                message,
            }) if op == "sessions.delete" && session_key.as_deref() == Some(key) => {
                Err(format!("sessions.delete failed for {key}: {message}"))
            }
            _ => Ok(None),
        },
    )
    .await
}

#[tokio::test]
#[ignore = "requires local running OpenClaw Gateway"]
async fn live_e2e_openclaw_gateway_roundtrip() {
    // 1) detect_local_openclaw()
    let detected = detect_local_openclaw()
        .expect("detect_local_openclaw() must succeed on local OpenClaw machine");
    assert!(detected.installed, "OpenClaw must be detected as installed");
    assert_eq!(detected.gateway_url, "ws://127.0.0.1:18789");
    let token = detected
        .auth_token
        .clone()
        .expect("local OpenClaw auth_token must be present");
    assert!(!token.trim().is_empty(), "auth_token must be non-empty");
    for expected_agent in ["main", "lily", "lucy", "amy"] {
        assert!(
            detected
                .configured_agents
                .iter()
                .any(|a| a == expected_agent),
            "expected agent `{expected_agent}` in configured_agents: {:?}",
            detected.configured_agents
        );
    }
    eprintln!(
        "[live] detect_local_openclaw ok: url={} agents={:?} default={:?}",
        detected.gateway_url, detected.configured_agents, detected.default_agent
    );

    // 2) probe::test_connection()
    let probe = test_connection(&detected.gateway_url, &token).await;
    assert!(
        probe.ok,
        "test_connection failed: kind={:?} err={:?} hint={:?}",
        probe.error_kind, probe.error, probe.hint
    );
    assert_eq!(probe.version.as_deref(), Some("2026.9.3"));
    assert!(
        probe.agents.iter().any(|a| a == "main"),
        "probe agents must include main: {:?}",
        probe.agents
    );
    assert!(
        probe
            .default_model
            .as_deref()
            .is_some_and(|m| m.contains("gemini-3.8-flash")),
        "expected default_model to contain gemini-3.8-flash, got {:?}",
        probe.default_model
    );
    eprintln!(
        "[live] test_connection ok: version={:?} agents={:?} default_model={:?}",
        probe.version, probe.agents, probe.default_model
    );

    // 3) OpenClawClient::spawn() + WS v4 connect + CatalogLoaded
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel();
    let settings = OpenClawSettings {
        enabled: true,
        gateway_url: detected.gateway_url.clone(),
        auth_token: token,
        default_agent: "main".to_string(),
        ..OpenClawSettings::default()
    };
    let client = OpenClawClient::spawn(settings, ev_tx);

    let created_keys: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let temp_dir = std::env::temp_dir().join(format!("lx-openclaw-live-{}", std::process::id()));

    let flow_res = AssertUnwindSafe(async {
        let policy: GatewayPolicy = recv_until(
            &mut ev_rx,
            EVENT_TIMEOUT,
            "ConnectionChanged(Connected)",
            |ev| match ev {
                OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    server_version,
                    policy,
                } => {
                    assert_eq!(server_version.as_deref(), Some("2026.9.3"));
                    Ok(Some(policy))
                }
                OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Disconnected(reason),
                    ..
                } if !matches!(reason, OpenClawDisconnectReason::Disabled) => Err(format!(
                    "unexpected disconnect before Connected: {reason:?}"
                )),
                _ => Ok(None),
            },
        )
        .await?;
        eprintln!("[live] connected with policy={policy:?}");

        recv_until(&mut ev_rx, EVENT_TIMEOUT, "CatalogLoaded", |ev| match ev {
            OpenClawEvent::CatalogLoaded {
                agents,
                models,
                commands,
                sessions,
                tasks,
                cron_jobs,
            } => {
                eprintln!(
                    "[live] CatalogLoaded: agents={} models={} commands={} sessions={} tasks={} cron_jobs={}",
                    agents.len(),
                    models.len(),
                    commands.len(),
                    sessions.len(),
                    tasks.len(),
                    cron_jobs.len()
                );
                if agents.is_empty() || !agents.iter().any(|a| a.id == "main") {
                    return Err(format!("unexpected agents catalog: {agents:?}"));
                }
                if models.is_empty() {
                    return Err("models catalog must be non-empty".to_string());
                }
                let has_native = commands
                    .iter()
                    .any(|c| c.source == OpenClawCommandSource::Native);
                let has_skill_or_plugin = commands.iter().any(|c| {
                    matches!(
                        c.source,
                        OpenClawCommandSource::Skill | OpenClawCommandSource::Plugin
                    )
                });
                if !has_native {
                    return Err(format!("expected native commands in catalog: {commands:?}"));
                }
                if !has_skill_or_plugin {
                    return Err(format!(
                        "expected skill/plugin commands in catalog: {commands:?}"
                    ));
                }
                if sessions.is_empty() {
                    return Err("expected at least one existing session in catalog".to_string());
                }
                Ok(Some(()))
            }
            _ => Ok(None),
        })
        .await?;

        // 4a) CreateSession
        client.send(OpenClawCommand::CreateSession {
            agent_id: Some("main".to_string()),
        });
        let temp_key = recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionCreated", |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated { key, session }) => {
                eprintln!("[live] SessionCreated key={key} session={session:?}");
                if key.trim().is_empty() {
                    return Err("SessionCreated returned empty key".to_string());
                }
                Ok(Some(key))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, message, .. })
                if op == "sessions.create" =>
            {
                Err(format!("sessions.create failed: {message}"))
            }
            _ => Ok(None),
        })
        .await?;
        created_keys.lock().await.push(temp_key.clone());

        // 4b) SendChat
        let reply = send_chat_and_collect_reply(
            &client,
            &mut ev_rx,
            &temp_key,
            "main",
            "Reply with exactly: LX_OPENCLAW_OK".to_string(),
            Vec::new(),
        )
        .await?;
        eprintln!("[live] reply text: {reply:?}");
        if !reply.contains("LX_OPENCLAW_OK") {
            return Err(format!(
                "expected reply to contain LX_OPENCLAW_OK, got: {reply:?}"
            ));
        }

        // 4c) PatchSession
        client.send(OpenClawCommand::PatchSession {
            key: temp_key.clone(),
            label: Some("lx-e2e-renamed".to_string()),
            model: None,
        });
        recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionPatched", |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionPatched { key, label, .. })
                if key == temp_key =>
            {
                eprintln!("[live] SessionPatched key={key} label={label:?}");
                Ok(Some(()))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                op,
                session_key,
                message,
            }) if op == "sessions.patch" && session_key.as_deref() == Some(temp_key.as_str()) => {
                Err(format!("sessions.patch failed: {message}"))
            }
            _ => Ok(None),
        })
        .await?;

        // 4d) LoadHistory
        client.send(OpenClawCommand::LoadHistory {
            session_key: temp_key.clone(),
            agent_id: Some("main".to_string()),
            limit: Some(20),
        });
        let user_entry_id =
            recv_until(&mut ev_rx, EVENT_TIMEOUT, "HistoryLoaded", |ev| match ev {
                OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded { page })
                    if page.session_key == temp_key =>
                {
                    eprintln!(
                        "[live] HistoryLoaded count={} model={:?}",
                        page.messages.len(),
                        page.model
                    );
                    for m in &page.messages {
                        eprintln!(
                            "[live]   msg role={} id={} entry_id={:?} text={:?}",
                            m.role, m.id, m.entry_id, m.text
                        );
                    }
                    if page.messages.len() < 2 {
                        return Err(format!(
                            "expected >= 2 history messages, got {}",
                            page.messages.len()
                        ));
                    }
                    let user_msg = page
                        .messages
                        .iter()
                        .find(|m| m.role == "user")
                        .ok_or_else(|| "no user message found in history".to_string())?;
                    let entry_id = user_msg.entry_id.clone().ok_or_else(|| {
                        format!("user message missing entry_id: {user_msg:?}")
                    })?;
                    Ok(Some(entry_id))
                }
                OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                    op,
                    session_key,
                    message,
                }) if op == "chat.history"
                    && session_key.as_deref() == Some(temp_key.as_str()) =>
                {
                    Err(format!("chat.history failed: {message}"))
                }
                _ => Ok(None),
            })
            .await?;

        // 4e) Wait briefly for Gateway run admission to settle (has_active_run == false), then ForkSession
        // (OpenClaw 2026.9.3 requires entryId)
        let _ = recv_until(
            &mut ev_rx,
            Duration::from_secs(3),
            "SessionChanged(idle)",
            |ev| match ev {
                OpenClawEvent::SessionChanged {
                    session_key,
                    row: Some(row),
                    ..
                } if session_key == temp_key && !row.has_active_run => {
                    eprintln!("[live] session settled idle: key={session_key}");
                    Ok(Some(()))
                }
                _ => Ok(None),
            },
        )
        .await;

        client.send(OpenClawCommand::ForkSession {
            key: temp_key.clone(),
            agent_id: Some("main".to_string()),
            entry_id: Some(user_entry_id.clone()),
        });
        let forked_key =
            recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionForked", |ev| match ev {
                OpenClawEvent::RpcResult(OpenClawRpcResult::SessionForked {
                    source_key,
                    new_key,
                }) if source_key == temp_key => {
                    eprintln!("[live] SessionForked source={source_key} new_key={new_key}");
                    if new_key.trim().is_empty() {
                        return Err("sessions.fork returned empty new_key".to_string());
                    }
                    Ok(Some(new_key))
                }
                OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                    op,
                    session_key,
                    message,
                }) if op == "sessions.fork"
                    && session_key.as_deref() == Some(temp_key.as_str()) =>
                {
                    Err(format!("sessions.fork failed: {message}"))
                }
                _ => Ok(None),
            })
            .await?;
        created_keys.lock().await.push(forked_key.clone());

        // 4f) RewindSession (rewind temp_key back to user_entry_id)
        client.send(OpenClawCommand::RewindSession {
            key: temp_key.clone(),
            agent_id: Some("main".to_string()),
            entry_id: user_entry_id.clone(),
        });
        recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionRewound", |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionRewound { key, .. })
                if key == temp_key =>
            {
                eprintln!("[live] SessionRewound key={key}");
                Ok(Some(()))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                op,
                session_key,
                message,
            }) if op == "sessions.rewind"
                && session_key.as_deref() == Some(temp_key.as_str()) =>
            {
                Err(format!("sessions.rewind failed: {message}"))
            }
            _ => Ok(None),
        })
        .await?;

        // 4g) ResetSession
        client.send(OpenClawCommand::ResetSession {
            key: temp_key.clone(),
            agent_id: Some("main".to_string()),
        });
        recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionReset", |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionReset { key })
                if key == temp_key =>
            {
                eprintln!("[live] SessionReset key={key}");
                Ok(Some(()))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                op,
                session_key,
                message,
            }) if op == "sessions.reset" && session_key.as_deref() == Some(temp_key.as_str()) => {
                Err(format!("sessions.reset failed: {message}"))
            }
            _ => Ok(None),
        })
        .await?;

        // 5) Image attachment test (1x1 PNG packed via pack_attachments on a temp session)
        let png_path = create_temp_png(&temp_dir)?;
        let prepared = pack_attachments(
            "Reply with exactly: LX_IMG_OK".to_string(),
            &[png_path],
            &policy,
        );
        if prepared.attachments.len() != 1 || !prepared.degraded_paths.is_empty() {
            return Err(format!("unexpected pack_attachments result: {prepared:?}"));
        }

        client.send(OpenClawCommand::CreateSession {
            agent_id: Some("main".to_string()),
        });
        let img_key = recv_until(&mut ev_rx, EVENT_TIMEOUT, "SessionCreated(img)", |ev| match ev {
            OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated { key, .. }) => {
                if key.trim().is_empty() {
                    return Err("SessionCreated(img) returned empty key".to_string());
                }
                Ok(Some(key))
            }
            OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, message, .. })
                if op == "sessions.create" =>
            {
                Err(format!("sessions.create(img) failed: {message}"))
            }
            _ => Ok(None),
        })
        .await?;
        created_keys.lock().await.push(img_key.clone());

        let img_reply = send_chat_and_collect_reply(
            &client,
            &mut ev_rx,
            &img_key,
            "main",
            prepared.message,
            prepared.attachments,
        )
        .await?;
        eprintln!("[live] image reply text: {img_reply:?}");
        if !img_reply.contains("LX_IMG_OK") {
            return Err(format!(
                "expected image reply to contain LX_IMG_OK, got: {img_reply:?}"
            ));
        }

        Ok::<(), String>(())
    })
    .catch_unwind()
    .await;

    // 4h) Unconditional cleanup of ALL created/forked sessions
    let keys_to_delete: Vec<String> = created_keys.lock().await.clone();
    let mut cleanup_errors = Vec::new();
    for key in keys_to_delete {
        if let Err(err) = delete_session_best_effort(&client, &mut ev_rx, &key).await {
            cleanup_errors.push(err);
        }
    }

    client.send(OpenClawCommand::Shutdown);
    let _ = std::fs::remove_dir_all(&temp_dir);

    match flow_res {
        Ok(Ok(())) => {}
        Ok(Err(err)) => panic!("live E2E failed: {err} (cleanup_errors={cleanup_errors:?})"),
        Err(panic_payload) => {
            let msg = panic_payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| panic_payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            panic!("live E2E panicked: {msg} (cleanup_errors={cleanup_errors:?})");
        }
    }

    assert!(
        cleanup_errors.is_empty(),
        "session cleanup failed: {cleanup_errors:?}"
    );
}
