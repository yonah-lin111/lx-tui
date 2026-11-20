//! 常驻后台 OpenClaw Gateway WebSocket RPC v4 客户端与自动重连状态机。

mod rpc;
mod session;

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::config::openclaw::{OpenClawSettings, resolve_connection_params};
use crate::openclaw::attachments::RpcChatAttachment;
use crate::openclaw::events::OpenClawEvent;
use crate::openclaw::protocol::{
    GatewayPolicy, HelloOkInfo, OpenClawConnStatus, OpenClawDisconnectReason, PROTOCOL_VERSION,
    WireFrame, build_connect_request, parse_hello_ok,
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
    },
    PatchSession {
        key: String,
        label: Option<String>,
        model: Option<String>,
    },
    DeleteSession {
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
    /// 启动常驻后台 WS 任务并返回控制句柄。
    pub fn spawn(
        initial: OpenClawSettings,
        event_tx: mpsc::UnboundedSender<OpenClawEvent>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        tokio::spawn(run_client_loop(initial, cmd_rx, event_tx));
        Self { cmd_tx }
    }

    /// 投递指令到后台任务；若任务已退出则静默忽略。
    pub fn send(&self, cmd: OpenClawCommand) {
        if self.cmd_tx.send(cmd).is_err() {
            tracing::debug!("openclaw background task already stopped; dropping command");
        }
    }
}

/// 建立无 `Origin` 头的 WS 连接并完成 v4 `connect.challenge` -> `connect` -> `hello-ok` 握手。
pub(crate) async fn connect_ws_handshake(
    gateway_url: &str,
    auth_token: &str,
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

    wait_for_challenge(&mut ws, gateway_url).await?;

    let connect_id = "lx-connect-0".to_string();
    let frame = build_connect_request(connect_id.clone(), auth_token);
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

    wait_for_hello_ok(&mut ws, &connect_id)
        .await
        .map(|info| (ws, info))
}

async fn wait_for_challenge(
    ws: &mut OpenClawWsStream,
    gateway_url: &str,
) -> Result<(), OpenClawDisconnectReason> {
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
                if let Ok(WireFrame::Event { event, .. }) = serde_json::from_str::<WireFrame>(&text)
                    && event == "connect.challenge"
                {
                    return Ok(());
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
                    return Err(classify_connect_error(
                        &err.code,
                        &err.message,
                        err.retryable,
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

pub(crate) fn classify_connect_error(
    code: &str,
    message: &str,
    retryable: Option<bool>,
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

async fn run_client_loop(
    mut settings: OpenClawSettings,
    mut cmd_rx: mpsc::UnboundedReceiver<OpenClawCommand>,
    event_tx: mpsc::UnboundedSender<OpenClawEvent>,
) {
    let mut attempt: u32 = 0;

    loop {
        if !settings.enabled {
            emit_conn(
                &event_tx,
                OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::Disabled),
                None,
                GatewayPolicy::default(),
            );
            match wait_until_reconnect(&mut settings, &mut cmd_rx, &event_tx).await {
                WaitControl::Reconnect => {
                    attempt = 0;
                    continue;
                }
                WaitControl::Shutdown => return,
            }
        }

        let resolved = resolve_connection_params(&settings);
        if !resolved.allow_empty_token && resolved.auth_token.trim().is_empty() {
            emit_conn(
                &event_tx,
                OpenClawConnStatus::Disconnected(OpenClawDisconnectReason::NotConfigured),
                None,
                GatewayPolicy::default(),
            );
            match wait_until_reconnect(&mut settings, &mut cmd_rx, &event_tx).await {
                WaitControl::Reconnect => {
                    attempt = 0;
                    continue;
                }
                WaitControl::Shutdown => return,
            }
        }

        let status = if attempt == 0 {
            OpenClawConnStatus::Connecting
        } else {
            OpenClawConnStatus::Reconnecting {
                attempt,
                reason: "Reconnecting to Gateway".to_string(),
            }
        };
        emit_conn(&event_tx, status, None, GatewayPolicy::default());

        match connect_ws_handshake(&resolved.gateway_url, &resolved.auth_token).await {
            Ok((ws, hello_ok)) => {
                let policy = hello_ok.policy.clone();
                emit_conn(
                    &event_tx,
                    OpenClawConnStatus::Connected,
                    hello_ok.server_version.clone(),
                    policy.clone(),
                );

                match run_active_session(ws, &mut settings, &policy, &mut cmd_rx, &event_tx).await {
                    SessionExit::ReconnectImmediate => {
                        attempt = 0;
                    }
                    SessionExit::Disconnected(reason) => {
                        emit_conn(
                            &event_tx,
                            OpenClawConnStatus::Disconnected(reason),
                            hello_ok.server_version,
                            policy,
                        );
                        attempt = 1;
                        match backoff_wait(attempt, &mut settings, &mut cmd_rx, &event_tx).await {
                            BackoffWake::Elapsed => {}
                            BackoffWake::ImmediateReconnect => attempt = 0,
                            BackoffWake::Shutdown => return,
                        }
                    }
                    SessionExit::Shutdown => return,
                }
            }
            Err(reason) => {
                let is_fatal = matches!(
                    reason,
                    OpenClawDisconnectReason::AuthFailed { .. }
                        | OpenClawDisconnectReason::ProtocolMismatch { .. }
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
                            continue;
                        }
                        WaitControl::Shutdown => return,
                    }
                } else {
                    attempt = attempt.saturating_add(1);
                    match backoff_wait(attempt, &mut settings, &mut cmd_rx, &event_tx).await {
                        BackoffWake::Elapsed => {}
                        BackoffWake::ImmediateReconnect => attempt = 0,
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
