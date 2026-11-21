//! 常驻后台 OpenClaw Gateway WebSocket RPC v4 客户端与自动重连状态机。

mod rpc;
mod session;

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::config::openclaw::{
    OpenClawDeviceIdentity, OpenClawGatewayProfile, OpenClawSettings, detect_local_openclaw,
    is_loopback_gateway_url, load_or_create_device_identity, resolve_connection_params_for_profile,
};
use crate::openclaw::attachments::RpcChatAttachment;
use crate::openclaw::device::sign_connect_challenge_for_identity;
use crate::openclaw::events::{GatewayOpenClawEvent, OpenClawEvent};
use crate::openclaw::protocol::{
    CONNECT_SCOPES, GatewayPolicy, HelloOkInfo, OpenClawConnStatus, OpenClawDisconnectReason,
    PROTOCOL_VERSION, WireFrame, build_connect_request_with_device, extract_pairing_error_details,
    first_str, parse_hello_ok,
};

use rpc::emit_disconnected_rpc_error;
use session::{SessionExit, run_active_session};

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const RECONNECT_BACKOFF_SECS: [u64; 5] = [1, 2, 4, 8, 15];

pub(crate) type OpenClawWsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// 主事件循环发送给后台 OpenClaw 客户端的控制与 RPC 指令。
#[derive(Debug, Clone)]
pub enum OpenClawCommand {
    Reconfigure(OpenClawSettings),
    ReconnectNow,
    SendChat {
        session_key: String,
        agent_id: Option<String>,
        message: String,
        attachments: Vec<RpcChatAttachment>,
        queue_mode: Option<String>,
        idempotency_key: Option<String>,
    },
    AbortChat {
        session_key: String,
        run_id: Option<String>,
    },
    LoadHistory {
        pane: Option<crate::tiling::PaneId>,
        session_key: String,
        agent_id: Option<String>,
        limit: Option<u32>,
        silent: bool,
    },
    ListSessions {
        pane: Option<crate::tiling::PaneId>,
        agent_id: Option<String>,
    },
    CreateSession {
        pane: Option<crate::tiling::PaneId>,
        agent_id: Option<String>,
        attempt_id: u64,
    },
    PatchSession {
        pane: Option<crate::tiling::PaneId>,
        key: String,
        label: Option<String>,
        model: Option<String>,
    },
    DeleteSession {
        pane: Option<crate::tiling::PaneId>,
        key: String,
    },
    ResetSession {
        key: String,
        agent_id: Option<String>,
    },
    CompactSession {
        key: String,
    },
    RewindSession {
        key: String,
        agent_id: Option<String>,
        entry_id: String,
    },
    ForkSession {
        pane: Option<crate::tiling::PaneId>,
        key: String,
        agent_id: Option<String>,
        entry_id: Option<String>,
    },
    RefreshMentionCatalog {
        agent_id: Option<String>,
    },
    RefreshTasksAndCron,
    LoadCronRuns {
        job_id: String,
    },
    CancelTask {
        task_id: String,
    },
    RetryTask {
        task_id: String,
    },
    DismissTask {
        task_id: String,
    },
    RunCronNow {
        job_id: String,
    },
    ToggleCron {
        job_id: String,
        enabled: bool,
    },
    RemoveCron {
        job_id: String,
    },
    ResolveApproval {
        id: String,
        decision: String,
    },
    ResolveQuestion {
        id: String,
        answers: Value,
    },
    Shutdown,
}

/// OpenClaw Gateway 后台客户端句柄（纯异步消息投递，无阻塞）。
#[derive(Debug, Clone)]
pub struct OpenClawClient {
    cmd_tx: mpsc::UnboundedSender<OpenClawCommand>,
}

impl OpenClawClient {
    /// 启动常驻后台 WS 任务并返回控制句柄（兼容单机调用方，连接默认主机）。
    pub fn spawn(
        initial: OpenClawSettings,
        event_tx: mpsc::UnboundedSender<OpenClawEvent>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let identity = default_runtime_device_identity();
        tokio::spawn(run_client_loop(None, initial, identity, cmd_rx, event_tx));
        Self { cmd_tx }
    }

    /// 启动指定主机的常驻后台 WS 任务，并将所有上行事件包装为 `GatewayOpenClawEvent`。
    pub fn spawn_gateway(
        gateway_id: String,
        initial: OpenClawGatewayProfile,
        device_identity: Arc<OpenClawDeviceIdentity>,
        event_tx: mpsc::UnboundedSender<GatewayOpenClawEvent>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel();
        let forward_id = gateway_id.clone();
        tokio::spawn(async move {
            while let Some(event) = raw_rx.recv().await {
                if event_tx
                    .send(GatewayOpenClawEvent {
                        gateway_id: forward_id.clone(),
                        event,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });

        let settings = OpenClawSettings {
            enabled: initial.enabled,
            default_gateway: gateway_id.clone(),
            gateways: vec![initial],
            ..OpenClawSettings::default()
        }
        .normalize();
        tokio::spawn(run_client_loop(
            Some(gateway_id),
            settings,
            Some(device_identity),
            cmd_rx,
            raw_tx,
        ));
        Self { cmd_tx }
    }

    /// 投递指令到后台任务；若任务已退出则静默忽略。
    /// 投递控制/RPC 指令；返回 `false` 表示后台任务已停止、指令未被接收。
    pub fn send(&self, cmd: OpenClawCommand) -> bool {
        if self.cmd_tx.send(cmd).is_err() {
            tracing::debug!("openclaw background task already stopped; dropping command");
            return false;
        }
        true
    }
}

pub(crate) fn default_runtime_device_identity() -> Option<Arc<OpenClawDeviceIdentity>> {
    #[cfg(test)]
    if crate::platform::test_home_override().is_none() {
        return OpenClawDeviceIdentity::generate().ok().map(Arc::new);
    }
    load_or_create_device_identity()
        .or_else(|err| {
            tracing::warn!(
                %err,
                "failed to load persisted OpenClaw device identity; falling back to ephemeral keypair"
            );
            OpenClawDeviceIdentity::generate()
        })
        .ok()
        .map(Arc::new)
}

/// 建立无 `Origin` 头的 WS 连接并完成 v4 `connect.challenge` -> `connect` -> `hello-ok` 握手。
#[cfg(test)]
#[allow(dead_code)] // 保留给单机探测辅助或旧版内部调用的精简入口
pub(crate) async fn connect_ws_handshake(
    gateway_url: &str,
    auth_token: &str,
) -> Result<(OpenClawWsStream, HelloOkInfo), OpenClawDisconnectReason> {
    let token = (!auth_token.trim().is_empty()).then_some(auth_token.trim());
    connect_ws_handshake_with_device(gateway_url, token, None, None).await
}

/// 携带 `device_token` 优先策略与失效回退共享 `auth_token` 的 WS 握手。
pub(crate) async fn connect_ws_handshake_with_fallback(
    gateway_url: &str,
    auth_token: Option<&str>,
    device_token: Option<&str>,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> Result<(OpenClawWsStream, HelloOkInfo), OpenClawDisconnectReason> {
    connect_ws_handshake_with_fallback_tracked(
        gateway_url,
        auth_token,
        device_token,
        device_identity,
    )
    .await
    .map(|(ws, hello_ok, _)| (ws, hello_ok))
}

/// 同 [`connect_ws_handshake_with_fallback`]，并报告本次是否走共享令牌回退。
pub(crate) async fn connect_ws_handshake_with_fallback_tracked(
    gateway_url: &str,
    auth_token: Option<&str>,
    device_token: Option<&str>,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> Result<(OpenClawWsStream, HelloOkInfo, bool), OpenClawDisconnectReason> {
    let auth_trimmed = auth_token.map(str::trim).filter(|s| !s.is_empty());
    let device_trimmed = device_token.map(str::trim).filter(|s| !s.is_empty());
    match connect_ws_handshake_with_device(
        gateway_url,
        auth_trimmed,
        device_trimmed,
        device_identity,
    )
    .await
    {
        Ok((ws, hello_ok)) => Ok((ws, hello_ok, false)),
        Err(OpenClawDisconnectReason::AuthFailed { code, message })
            if device_trimmed.is_some()
                && auth_trimmed.is_some()
                && is_device_token_mismatch(&code, &message) =>
        {
            tracing::info!(
                code = %code,
                "stored openclaw deviceToken rejected; falling back once to shared auth_token"
            );
            connect_ws_handshake_with_device(gateway_url, auth_trimmed, None, device_identity)
                .await
                .map(|(ws, hello_ok)| (ws, hello_ok, true))
        }
        Err(err) => Err(err),
    }
}

/// 建立无 `Origin` 头的 WS 连接并完成携带 Ed25519 设备签名的 v4 握手。
pub(crate) async fn connect_ws_handshake_with_device(
    gateway_url: &str,
    auth_token: Option<&str>,
    device_token: Option<&str>,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> Result<(OpenClawWsStream, HelloOkInfo), OpenClawDisconnectReason> {
    let mut request = gateway_url.into_client_request().map_err(|error| {
        OpenClawDisconnectReason::GatewayUnreachable {
            url: gateway_url.to_string(),
            detail: error.to_string(),
        }
    })?;
    // 移除 Origin 头以命中本地 loopback `shouldSkipLocalBackendSelfPairing()` 免配对通道
    request.headers_mut().remove("origin");

    let (mut ws, _) =
        tokio::time::timeout(HANDSHAKE_TIMEOUT, tokio_tungstenite::connect_async(request))
            .await
            .map_err(|_| OpenClawDisconnectReason::GatewayUnreachable {
                url: gateway_url.to_string(),
                detail: "Connection timed out".to_string(),
            })?
            .map_err(|error| OpenClawDisconnectReason::GatewayUnreachable {
                url: gateway_url.to_string(),
                detail: error.to_string(),
            })?;

    let challenge_nonce = wait_for_challenge(&mut ws, gateway_url).await?;

    let (sent_auth_token, sent_device_token, signature_token) =
        if let Some(dt) = device_token.map(str::trim).filter(|s| !s.is_empty()) {
            (None, Some(dt), dt)
        } else if let Some(at) = auth_token.map(str::trim).filter(|s| !s.is_empty()) {
            (Some(at), None, at)
        } else {
            (Some(""), None, "")
        };

    let device_proof = match (device_identity, challenge_nonce.as_deref()) {
        (Some(identity), Some(nonce)) if !nonce.trim().is_empty() => {
            let signed_at_ms = current_unix_ms();
            Some(sign_connect_challenge_for_identity(
                identity,
                nonce,
                signed_at_ms,
                signature_token,
                &CONNECT_SCOPES,
            ))
        }
        _ => None,
    };

    let connect_id = "lx-connect-0".to_string();
    let frame = build_connect_request_with_device(
        connect_id.clone(),
        sent_auth_token,
        sent_device_token,
        device_proof.as_ref(),
    );
    let payload =
        serde_json::to_string(&frame).map_err(|error| OpenClawDisconnectReason::NetworkError {
            detail: error.to_string(),
        })?;
    tokio::time::timeout(HANDSHAKE_TIMEOUT, ws.send(Message::Text(payload.into())))
        .await
        .map_err(|_| OpenClawDisconnectReason::NetworkError {
            detail: "Timed out sending connect request".to_string(),
        })?
        .map_err(|error| OpenClawDisconnectReason::NetworkError {
            detail: error.to_string(),
        })?;

    let device_id = device_identity
        .map(|id| id.device_id.as_str())
        .unwrap_or("");
    wait_for_hello_ok(&mut ws, &connect_id, device_id)
        .await
        .map(|info| (ws, info))
}

async fn wait_for_challenge(
    ws: &mut OpenClawWsStream,
    gateway_url: &str,
) -> Result<Option<String>, OpenClawDisconnectReason> {
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .map_err(|_| OpenClawDisconnectReason::GatewayUnreachable {
                url: gateway_url.to_string(),
                detail: "Timed out waiting for connect.challenge".to_string(),
            })?;
        match msg {
            Some(Ok(Message::Text(text))) => {
                if let Ok(WireFrame::Event { event, payload, .. }) =
                    serde_json::from_str::<WireFrame>(&text)
                    && event == "connect.challenge"
                {
                    let nonce = payload.as_ref().and_then(|p| first_str(p, &["nonce"]));
                    return Ok(nonce);
                }
            }
            Some(Ok(Message::Ping(data))) => {
                let _ = ws.send(Message::Pong(data)).await;
            }
            Some(Ok(Message::Close(frame))) => {
                let reason = frame
                    .map(|f| f.reason.to_string())
                    .unwrap_or_else(|| "connection closed".to_string());
                return Err(OpenClawDisconnectReason::NetworkError { detail: reason });
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                return Err(OpenClawDisconnectReason::NetworkError {
                    detail: error.to_string(),
                });
            }
            None => {
                return Err(OpenClawDisconnectReason::NetworkError {
                    detail: "Gateway closed connection before connect.challenge".to_string(),
                });
            }
        }
    }
}

async fn wait_for_hello_ok(
    ws: &mut OpenClawWsStream,
    connect_id: &str,
    device_id: &str,
) -> Result<HelloOkInfo, OpenClawDisconnectReason> {
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .map_err(|_| OpenClawDisconnectReason::NetworkError {
                detail: "Timed out waiting for hello-ok".to_string(),
            })?;
        match msg {
            Some(Ok(Message::Text(text))) => {
                let Ok(frame) = serde_json::from_str::<WireFrame>(&text) else {
                    continue;
                };
                if let WireFrame::Response {
                    id,
                    ok,
                    payload,
                    error,
                } = frame
                    && id == connect_id
                {
                    if ok {
                        return Ok(parse_hello_ok(payload.as_ref()));
                    }
                    let err = error.unwrap_or(crate::openclaw::protocol::RpcError {
                        code: "CONNECT_FAILED".to_string(),
                        message: "Handshake rejected by Gateway".to_string(),
                        details: None,
                        retryable: None,
                    });
                    return Err(classify_connect_error_with_details(
                        &err.code,
                        &err.message,
                        err.details.as_ref(),
                        err.retryable,
                        device_id,
                    ));
                }
            }
            Some(Ok(Message::Ping(data))) => {
                let _ = ws.send(Message::Pong(data)).await;
            }
            Some(Ok(Message::Close(frame))) => {
                let reason = frame
                    .map(|f| format!("{}: {}", f.code, f.reason))
                    .unwrap_or_else(|| "Connection closed during handshake".to_string());
                return Err(classify_close_reason(&reason));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => {
                return Err(OpenClawDisconnectReason::NetworkError {
                    detail: error.to_string(),
                });
            }
            None => {
                return Err(OpenClawDisconnectReason::NetworkError {
                    detail: "Gateway closed connection during handshake".to_string(),
                });
            }
        }
    }
}

#[cfg(test)]
pub(crate) fn classify_connect_error(
    code: &str,
    message: &str,
    retryable: Option<bool>,
) -> OpenClawDisconnectReason {
    classify_connect_error_with_details(code, message, None, retryable, "")
}

pub(crate) fn classify_connect_error_with_details(
    code: &str,
    message: &str,
    details: Option<&Value>,
    retryable: Option<bool>,
    device_id: &str,
) -> OpenClawDisconnectReason {
    let combined = format!("{code} {message}").to_ascii_lowercase();
    if combined.contains("protocol") || combined.contains("version") {
        return OpenClawDisconnectReason::ProtocolMismatch {
            expected: PROTOCOL_VERSION,
        };
    }
    if retryable == Some(true) {
        return OpenClawDisconnectReason::NetworkError {
            detail: format_connect_error_detail(code, message),
        };
    }

    let (detail_code, request_id) = extract_pairing_error_details(details);
    if is_pairing_required_error(code, message, detail_code.as_deref()) {
        return OpenClawDisconnectReason::PairingRequired {
            request_id,
            device_id: device_id.to_string(),
            message: if message.trim().is_empty() {
                "Device pairing required".to_string()
            } else {
                message.to_string()
            },
        };
    }

    if is_auth_connect_error(&combined) {
        return OpenClawDisconnectReason::AuthFailed {
            code: if code.is_empty() {
                "AUTH_FAILED".to_string()
            } else {
                code.to_string()
            },
            message: if message.is_empty() {
                "Authentication failed".to_string()
            } else {
                message.to_string()
            },
        };
    }
    OpenClawDisconnectReason::NetworkError {
        detail: format_connect_error_detail(code, message),
    }
}

fn is_pairing_required_error(code: &str, message: &str, detail_code: Option<&str>) -> bool {
    let upper_code = code.trim().to_ascii_uppercase();
    let upper_detail = detail_code.unwrap_or("").trim().to_ascii_uppercase();
    let lower_msg = message.to_ascii_lowercase();
    upper_code == "NOT_PAIRED"
        || upper_code == "PAIRING_REQUIRED"
        || upper_detail == "NOT_PAIRED"
        || upper_detail == "PAIRING_REQUIRED"
        || lower_msg.contains("pairing required")
        || lower_msg.contains("not paired")
}

fn is_device_token_mismatch(code: &str, message: &str) -> bool {
    let combined = format!("{code} {message}").to_ascii_lowercase();
    combined.contains("device_token_mismatch")
        || combined.contains("auth_device_token_mismatch")
        || combined.contains("device token mismatch")
}

fn is_auth_connect_error(lower_combined: &str) -> bool {
    [
        "auth",
        "token",
        "unauthorized",
        "forbidden",
        "pairing",
        "credential",
        "invalid_auth",
        "401",
        "403",
    ]
    .iter()
    .any(|kw| lower_combined.contains(kw))
}

fn format_connect_error_detail(code: &str, message: &str) -> String {
    match (code.trim(), message.trim()) {
        ("", "") => "Handshake rejected by Gateway".to_string(),
        (c, "") => c.to_string(),
        ("", m) => m.to_string(),
        (c, m) => format!("{c}: {m}"),
    }
}

fn classify_close_reason(reason: &str) -> OpenClawDisconnectReason {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("protocol") || lower.contains("version") {
        OpenClawDisconnectReason::ProtocolMismatch {
            expected: PROTOCOL_VERSION,
        }
    } else if lower.contains("auth")
        || lower.contains("token")
        || lower.contains("unauthorized")
        || lower.contains("1008")
        || lower.contains("4001")
    {
        OpenClawDisconnectReason::AuthFailed {
            code: "AUTH_FAILED".to_string(),
            message: reason.to_string(),
        }
    } else {
        OpenClawDisconnectReason::NetworkError {
            detail: reason.to_string(),
        }
    }
}

fn select_target_profile(
    gateway_id: Option<&str>,
    settings: &OpenClawSettings,
) -> OpenClawGatewayProfile {
    if let Some(gid) = gateway_id {
        if let Some(profile) = settings.gateway(gid) {
            return profile.clone();
        }
        if settings.gateways.len() == 1 {
            return settings.gateways[0].clone();
        }
    }
    settings.primary_profile()
}

async fn run_client_loop(
    gateway_id: Option<String>,
    mut settings: OpenClawSettings,
    device_identity: Option<Arc<OpenClawDeviceIdentity>>,
    mut cmd_rx: mpsc::UnboundedReceiver<OpenClawCommand>,
    event_tx: mpsc::UnboundedSender<OpenClawEvent>,
) {
    let mut attempt: u32 = 0;
    let mut cached_device_token: Option<String> = None;

    loop {
        let mut profile = select_target_profile(gateway_id.as_deref(), &settings);
        if !settings.enabled || !profile.enabled {
            emit_conn(
                &event_tx,
                OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
                None,
                GatewayPolicy::default(),
            );
            match wait_until_reconnect(&mut settings, &mut cmd_rx, &event_tx).await {
                WaitControl::Reconnect => {
                    attempt = 0;
                    cached_device_token = None;
                    continue;
                }
                WaitControl::Shutdown => return,
            }
        }

        if profile.device_token.trim().is_empty()
            && let Some(ref cached) = cached_device_token
        {
            profile.device_token = cached.clone();
        }

        let detected = if is_loopback_gateway_url(&profile.gateway_url)
            && profile.auth_token.trim().is_empty()
            && profile.device_token.trim().is_empty()
        {
            detect_local_openclaw()
        } else {
            None
        };
        let Some(resolved) = resolve_connection_params_for_profile(&profile, detected.as_ref())
        else {
            emit_conn(
                &event_tx,
                OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
                None,
                GatewayPolicy::default(),
            );
            match wait_until_reconnect(&mut settings, &mut cmd_rx, &event_tx).await {
                WaitControl::Reconnect => {
                    attempt = 0;
                    cached_device_token = None;
                    continue;
                }
                WaitControl::Shutdown => return,
            }
        };

        let status = if attempt == 0 {
            OpenClawConnStatus::Connecting
        } else {
            OpenClawConnStatus::Reconnecting {
                attempt,
                reason: "Reconnecting to Gateway".to_string(),
            }
        };
        emit_conn(&event_tx, status, None, GatewayPolicy::default());

        let auth_opt = (!resolved.auth_token.is_empty()).then_some(resolved.auth_token.as_str());
        let dev_opt = (!resolved.device_token.is_empty()).then_some(resolved.device_token.as_str());

        match connect_ws_handshake_with_fallback_tracked(
            &resolved.gateway_url,
            auth_opt,
            dev_opt,
            device_identity.as_deref(),
        )
        .await
        {
            Ok((ws, hello_ok, used_auth_fallback)) => {
                let policy = hello_ok.policy.clone();
                emit_conn(
                    &event_tx,
                    OpenClawConnStatus::Connected,
                    hello_ok.server_version.clone(),
                    policy.clone(),
                );
                if used_auth_fallback && hello_ok.device_token.is_none() {
                    // 旧 device_token 已被网关拒绝：清空缓存并通知上层清除磁盘值。
                    cached_device_token = None;
                    let _ = event_tx.send(OpenClawEvent::DeviceTokenIssued {
                        device_token: String::new(),
                    });
                } else if let Some(ref issued_token) = hello_ok.device_token
                    && !issued_token.is_empty()
                    && issued_token != &resolved.device_token
                {
                    cached_device_token = Some(issued_token.clone());
                    let _ = event_tx.send(OpenClawEvent::DeviceTokenIssued {
                        device_token: issued_token.clone(),
                    });
                }

                settings.default_agent = profile.default_agent.clone();
                let session_started = Instant::now();
                match run_active_session(ws, &mut settings, &policy, &mut cmd_rx, &event_tx).await {
                    SessionExit::ReconnectImmediate => {
                        attempt = 0;
                        cached_device_token = None;
                    }
                    SessionExit::Disconnected(reason) => {
                        emit_conn(
                            &event_tx,
                            OpenClawConnStatus::Disconnected(reason),
                            hello_ok.server_version,
                            policy,
                        );
                        // 短命会话继续退避，避免网关反复断开时 1 秒热循环重连。
                        attempt = if session_started.elapsed() >= Duration::from_secs(60) {
                            1
                        } else {
                            attempt.saturating_add(1)
                        };
                        match backoff_wait(attempt, &mut settings, &mut cmd_rx, &event_tx).await {
                            BackoffWake::Elapsed => {}
                            BackoffWake::ImmediateReconnect => {
                                attempt = 0;
                                cached_device_token = None;
                            }
                            BackoffWake::Shutdown => return,
                        }
                    }
                    SessionExit::Shutdown => return,
                }
            }
            Err(reason) => {
                // PairingRequired 同样暂停自动重连，避免高频轮询触发远端 AUTH_RATE_LIMITED
                let is_fatal = matches!(
                    reason,
                    OpenClawDisconnectReason::AuthFailed { .. }
                        | OpenClawDisconnectReason::ProtocolMismatch { .. }
                        | OpenClawDisconnectReason::PairingRequired { .. }
                );
                emit_conn(
                    &event_tx,
                    OpenClawConnStatus::Disconnected(reason),
                    None,
                    GatewayPolicy::default(),
                );
                if is_fatal {
                    match wait_until_reconnect(&mut settings, &mut cmd_rx, &event_tx).await {
                        WaitControl::Reconnect => {
                            attempt = 0;
                            cached_device_token = None;
                            continue;
                        }
                        WaitControl::Shutdown => return,
                    }
                } else {
                    attempt = attempt.saturating_add(1);
                    match backoff_wait(attempt, &mut settings, &mut cmd_rx, &event_tx).await {
                        BackoffWake::Elapsed => {}
                        BackoffWake::ImmediateReconnect => {
                            attempt = 0;
                            cached_device_token = None;
                        }
                        BackoffWake::Shutdown => return,
                    }
                }
            }
        }
    }
}

enum WaitControl {
    Reconnect,
    Shutdown,
}

async fn wait_until_reconnect(
    settings: &mut OpenClawSettings,
    cmd_rx: &mut mpsc::UnboundedReceiver<OpenClawCommand>,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) -> WaitControl {
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            OpenClawCommand::Reconfigure(next) => {
                *settings = next;
                return WaitControl::Reconnect;
            }
            OpenClawCommand::ReconnectNow => return WaitControl::Reconnect,
            OpenClawCommand::Shutdown => return WaitControl::Shutdown,
            other => emit_disconnected_rpc_error(event_tx, other),
        }
    }
    WaitControl::Shutdown
}

enum BackoffWake {
    Elapsed,
    ImmediateReconnect,
    Shutdown,
}

async fn backoff_wait(
    attempt: u32,
    settings: &mut OpenClawSettings,
    cmd_rx: &mut mpsc::UnboundedReceiver<OpenClawCommand>,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) -> BackoffWake {
    let idx = (attempt.saturating_sub(1) as usize).min(RECONNECT_BACKOFF_SECS.len() - 1);
    let delay = Duration::from_secs(RECONNECT_BACKOFF_SECS[idx]);
    let sleep = tokio::time::sleep(delay);
    tokio::pin!(sleep);

    loop {
        tokio::select! {
            _ = &mut sleep => return BackoffWake::Elapsed,
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    return BackoffWake::Shutdown;
                };
                match cmd {
                    OpenClawCommand::Reconfigure(next) => {
                        *settings = next;
                        return BackoffWake::ImmediateReconnect;
                    }
                    OpenClawCommand::ReconnectNow => return BackoffWake::ImmediateReconnect,
                    OpenClawCommand::Shutdown => return BackoffWake::Shutdown,
                    other => emit_disconnected_rpc_error(event_tx, other),
                }
            }
        }
    }
}

fn emit_conn(
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
    status: OpenClawConnStatus,
    server_version: Option<String>,
    policy: GatewayPolicy,
) {
    let _ = event_tx.send(OpenClawEvent::ConnectionChanged {
        status,
        server_version,
        policy,
    });
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
