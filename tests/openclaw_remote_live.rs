//! 局域网远程 OpenClaw Gateway 端到端集成测试（需显式 `--ignored` + 环境变量运行）。
//!
//! 严禁在代码中硬编码任何真实 IP、Token 或密码；全部通过环境变量注入：
//! - `LX_OPENCLAW_REMOTE_URL`（如 `ws://192.168.x.x:18789`）
//! - `LX_OPENCLAW_REMOTE_TOKEN`
//! - `LX_OPENCLAW_REMOTE_DEVICE_PATH`（临时测试设备身份文件路径）
//! - `LX_OPENCLAW_EXPECT_PAIRED`（可选，`1` 表示期望已批准配对）
//! - `LX_OPENCLAW_REMOTE_AGENT`（可选，默认 `atlas`，不可用时回退列表首项）

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use lx_tui::config::openclaw::OpenClawGatewayProfile;
use lx_tui::config::openclaw::device::load_or_create_device_identity_in;
use lx_tui::openclaw::attachments::pack_remote_attachments;
use lx_tui::openclaw::client::{OpenClawClient, OpenClawCommand};
use lx_tui::openclaw::events::{
    ChatTerminalOutcome, GatewayOpenClawEvent, OpenClawEvent, OpenClawRpcResult,
};
use lx_tui::openclaw::probe::{OpenClawProbeOutcome, probe_gateway};
use lx_tui::openclaw::protocol::{GatewayPolicy, OpenClawConnStatus};

const EVENT_TIMEOUT: Duration = Duration::from_secs(30);
const CHAT_TIMEOUT: Duration = Duration::from_secs(60);

fn required_env(key: &str) -> String {
    std::env::var(key)
        .unwrap_or_else(|_| panic!("missing required env var {key} for live remote test"))
}

#[tokio::test]
#[ignore]
async fn live_remote_lan_probe_pairing_check() {
    let url = required_env("LX_OPENCLAW_REMOTE_URL");
    let token = required_env("LX_OPENCLAW_REMOTE_TOKEN");
    let device_path = PathBuf::from(required_env("LX_OPENCLAW_REMOTE_DEVICE_PATH"));
    let expect_paired = std::env::var("LX_OPENCLAW_EXPECT_PAIRED").as_deref() == Ok("1");

    let identity =
        load_or_create_device_identity_in(&device_path).expect("load/create test device identity");
    eprintln!("[remote-live] device_id={}", identity.device_id);

    let outcome = probe_gateway(&url, &token, "", false, Some(&identity)).await;
    match &outcome {
        OpenClawProbeOutcome::Paired {
            server_version,
            device_id,
            issued_device_token,
            default_agent,
            agents,
            models_count,
            latency_ms,
            ..
        } => {
            eprintln!(
                "[remote-live] STATUS=PAIRED version={server_version:?} device_id={device_id} \
                 has_device_token={} default_agent={default_agent:?} agents={agents:?} \
                 models={models_count} latency_ms={latency_ms}",
                issued_device_token
                    .as_deref()
                    .is_some_and(|t| !t.trim().is_empty())
            );
            assert!(
                !agents.is_empty(),
                "paired remote gateway must expose agents"
            );
        }
        OpenClawProbeOutcome::PairingRequired {
            device_id,
            request_id,
            approve_command,
            message,
            ..
        } => {
            eprintln!(
                "[remote-live] STATUS=PAIRING_REQUIRED device_id={device_id} \
                 request_id={request_id:?} approve_command={approve_command} message={message}"
            );
            assert!(
                !expect_paired,
                "expected Paired after approval, got PairingRequired: {message}"
            );
            assert!(
                request_id.as_deref().is_some_and(|id| !id.is_empty()),
                "PairingRequired from remote OpenClaw should include request_id"
            );
        }
        OpenClawProbeOutcome::AuthFailed { message, .. } => {
            panic!("unexpected AuthFailed: {message}");
        }
        OpenClawProbeOutcome::Unreachable { message, .. } => {
            panic!("unexpected Unreachable: {message}");
        }
    }
}

#[tokio::test]
#[ignore]
async fn live_remote_lan_gateway_connect_and_attachments_chat() {
    let url = required_env("LX_OPENCLAW_REMOTE_URL");
    let token = required_env("LX_OPENCLAW_REMOTE_TOKEN");
    let device_path = PathBuf::from(required_env("LX_OPENCLAW_REMOTE_DEVICE_PATH"));
    let target_agent_pref =
        std::env::var("LX_OPENCLAW_REMOTE_AGENT").unwrap_or_else(|_| "atlas".to_string());

    let identity =
        load_or_create_device_identity_in(&device_path).expect("load paired test device identity");

    // 1. 先探测确保已配对并拿到远端颁发的 device_token（如有）。
    let probe = probe_gateway(&url, &token, "", false, Some(&identity)).await;
    let (issued_device_token, probed_agents) = match probe {
        OpenClawProbeOutcome::Paired {
            issued_device_token,
            agents,
            ..
        } => (issued_device_token.unwrap_or_default(), agents),
        other => panic!("remote host must be paired before chat test, got: {other:?}"),
    };
    let agent_id = if probed_agents.iter().any(|a| a == &target_agent_pref) {
        target_agent_pref
    } else {
        probed_agents
            .first()
            .cloned()
            .unwrap_or_else(|| "main".to_string())
    };
    eprintln!("[remote-live] using agent={agent_id} probed_agents={probed_agents:?}");

    // 2. 通过多主机 spawn_gateway 建立长连接并验证 bootstrap 目录与 gateway_id 标记。
    let profile = OpenClawGatewayProfile {
        id: "lan-test".to_string(),
        name: "LAN Test".to_string(),
        enabled: true,
        gateway_url: url,
        auth_token: token,
        device_token: issued_device_token,
        default_agent: agent_id.clone(),
        allow_empty_token: false,
    };
    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<GatewayOpenClawEvent>();
    let client =
        OpenClawClient::spawn_gateway("lan-test".to_string(), profile, Arc::new(identity), ev_tx);

    let mut connected = false;
    let mut catalog_loaded = false;
    let mut policy = GatewayPolicy::default();

    tokio::time::timeout(EVENT_TIMEOUT, async {
        while !(connected && catalog_loaded) {
            let ev = ev_rx.recv().await.expect("event channel open");
            assert_eq!(ev.gateway_id, "lan-test");
            match ev.event {
                OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Connected,
                    policy: p,
                    server_version,
                } => {
                    eprintln!("[remote-live] Connected version={server_version:?}");
                    policy = p;
                    connected = true;
                }
                OpenClawEvent::ConnectionChanged {
                    status: OpenClawConnStatus::Disconnected(reason),
                    ..
                } => {
                    panic!("remote gateway disconnected unexpectedly: {reason:?}");
                }
                OpenClawEvent::CatalogLoaded { agents, models, .. } => {
                    let agent_ids: Vec<&str> = agents.iter().map(|a| a.id.as_str()).collect();
                    let model_ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
                    eprintln!(
                        "[remote-live] CatalogLoaded agents={agent_ids:?} models={model_ids:?}"
                    );
                    assert!(!agents.is_empty(), "remote catalog should contain agents");
                    catalog_loaded = true;
                }
                OpenClawEvent::DeviceTokenIssued { .. } => {
                    eprintln!("[remote-live] DeviceTokenIssued received");
                }
                _ => {}
            }
        }
    })
    .await
    .expect("bootstrap remote gateway");

    // 3. 准备远程附件：普通文件 + @folder + 图片，验证 pack_remote_attachments 改写本机路径。
    let tmp = std::env::temp_dir().join(format!("lx-remote-live-{}", std::process::id()));
    let folder = tmp.join("demo_pkg");
    std::fs::create_dir_all(&folder).expect("create demo_pkg");
    let note_file = tmp.join("secret_code.txt");
    std::fs::write(&note_file, "REMOTE_FILE_MARKER=ALPHA_7749\n").expect("write note");
    std::fs::write(
        folder.join("lib.rs"),
        "pub const FOLDER_MARKER: &str = \"BETA_9921\";\n",
    )
    .expect("write folder file");
    let png_path = tmp.join("pixel.png");
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 128, 255, 255]));
    img.save(&png_path).expect("write png");

    let raw_prompt = format!(
        "Reply in one short line containing the exact two marker values found in \
         @[refer-file]({}) and @[refer-folder]({}), plus confirm you received @[refer-image]({}).",
        note_file.display(),
        folder.display(),
        png_path.display(),
    );
    let packed = pack_remote_attachments(
        raw_prompt,
        &[note_file.clone(), folder.clone(), png_path.clone()],
        &policy,
    )
    .expect("pack_remote_attachments succeeds");

    assert_eq!(packed.attachments.len(), 3);
    assert!(
        !packed.message.contains(&tmp.display().to_string()),
        "outgoing remote message must NOT leak local absolute paths: {}",
        packed.message
    );
    assert!(packed.message.contains("[Attached file: secret_code.txt]"));
    assert!(
        packed
            .message
            .contains("[Attached folder bundle: demo_pkg.bundle.txt (1 files)]")
    );
    assert!(packed.message.contains("[Attached image: pixel.png]"));
    eprintln!(
        "[remote-live] packed {} attachments, rewritten message={}",
        packed.attachments.len(),
        packed.message
    );

    // 4. 在远端创建临时会话、发带附件消息并验证 Gemini 3.8 Flash 真实回复。
    client.send(OpenClawCommand::CreateSession {
        pane: None,
        agent_id: Some(agent_id.clone()),
        attempt_id: 1,
    });
    let session_key = tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            let ev = ev_rx.recv().await.expect("event channel open");
            if let OpenClawEvent::RpcResult(OpenClawRpcResult::SessionCreated { key, .. }) =
                ev.event
            {
                return key;
            }
            if let OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, message, .. }) =
                ev.event
            {
                panic!("RPC failed during CreateSession ({op}): {message}");
            }
        }
    })
    .await
    .expect("create remote session");
    eprintln!("[remote-live] Created remote session={session_key}");

    client.send(OpenClawCommand::SendChat {
        session_key: session_key.clone(),
        agent_id: Some(agent_id.clone()),
        message: packed.message,
        attachments: packed.attachments,
        queue_mode: None,
        idempotency_key: None,
    });

    let reply = tokio::time::timeout(CHAT_TIMEOUT, async {
        let mut accepted = false;
        let mut acc = String::new();
        let mut final_text = None;
        loop {
            let ev = ev_rx.recv().await.expect("event channel open");
            match ev.event {
                OpenClawEvent::RpcResult(OpenClawRpcResult::SendAccepted {
                    session_key: sk,
                    ..
                }) if sk == session_key => {
                    accepted = true;
                }
                OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed { op, message, .. })
                    if op == "chat.send" =>
                {
                    panic!("remote chat.send failed: {message}");
                }
                OpenClawEvent::ChatDelta {
                    session_key: sk,
                    delta_text,
                    replace,
                    ..
                } if sk == session_key => {
                    if replace {
                        acc = delta_text;
                    } else {
                        acc.push_str(&delta_text);
                    }
                }
                OpenClawEvent::ChatTerminal {
                    session_key: sk,
                    outcome,
                    final_text: terminal_text,
                    ..
                } if sk == session_key => match outcome {
                    ChatTerminalOutcome::Final => {
                        final_text = Some(terminal_text.unwrap_or_else(|| acc.clone()));
                        if accepted {
                            break;
                        }
                    }
                    ChatTerminalOutcome::Error { message, .. } => {
                        panic!("remote chat terminal error: {message}");
                    }
                    ChatTerminalOutcome::Aborted => {
                        panic!("remote chat aborted unexpectedly");
                    }
                },
                _ => {}
            }
            if accepted && final_text.is_some() {
                break;
            }
        }
        final_text.unwrap_or(acc)
    })
    .await
    .expect("receive remote Gemini 3.8 Flash reply");

    eprintln!("[remote-live] Reply from remote {agent_id}: {reply}");
    assert!(
        reply.contains("ALPHA_7749"),
        "remote model should read uploaded file marker ALPHA_7749, got: {reply}"
    );
    assert!(
        reply.contains("BETA_9921"),
        "remote model should read uploaded folder bundle marker BETA_9921, got: {reply}"
    );

    // 5. 清理远端临时会话与本地临时文件。
    client.send(OpenClawCommand::DeleteSession {
        pane: None,
        key: session_key.clone(),
    });
    let _ = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let Some(ev) = ev_rx.recv().await else {
                break;
            };
            if matches!(
                ev.event,
                OpenClawEvent::RpcResult(OpenClawRpcResult::SessionDeleted { .. })
            ) {
                break;
            }
        }
    })
    .await;
    client.send(OpenClawCommand::Shutdown);
    let _ = std::fs::remove_dir_all(&tmp);
}
