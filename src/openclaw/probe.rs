//! 一次性短超时 OpenClaw Gateway 探测（供设置页 Test Connection 与 Quick Import 复用，不干扰主连接）。

use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::config::openclaw::OpenClawDeviceIdentity;
use crate::openclaw::client::{
    OpenClawWsStream, connect_ws_handshake_with_fallback, default_runtime_device_identity,
};
use crate::openclaw::protocol::{
    GatewayPolicy, OpenClawDisconnectReason, WireFrame, parse_agents_list, parse_models_list,
};

const PROBE_TOTAL_TIMEOUT: Duration = Duration::from_secs(5);

/// 设置页 `Test Connection` 返回的探测结果与友好的英文引导文案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawProbeResult {
    pub ok: bool,
    pub version: Option<String>,
    pub agents: Vec<String>,
    pub default_model: Option<String>,
    pub max_image_bytes: Option<usize>,
    pub max_attachment_bytes: Option<usize>,
    pub error_kind: Option<String>,
    pub error: Option<String>,
    pub hint: Option<String>,
}

/// 面向多主机 Test Connection 与「Quick Import Remote Host」的结构化探测结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OpenClawProbeOutcome {
    Paired {
        gateway_url: String,
        server_version: Option<String>,
        device_id: String,
        issued_device_token: Option<String>,
        default_agent: Option<String>,
        agents: Vec<String>,
        models_count: usize,
        latency_ms: u64,
    },
    PairingRequired {
        gateway_url: String,
        device_id: String,
        request_id: Option<String>,
        approve_command: String,
        message: String,
    },
    AuthFailed {
        gateway_url: String,
        message: String,
    },
    Unreachable {
        gateway_url: String,
        message: String,
    },
}

struct ProbeFullOutput {
    outcome: OpenClawProbeOutcome,
    policy: Option<GatewayPolicy>,
    default_model: Option<String>,
    disconnect_reason: Option<OpenClawDisconnectReason>,
    invalid_url: bool,
    not_configured: bool,
    timed_out: bool,
}

/// 发起 5 秒总超时的短连接 WS 握手 + `agents.list` + `models.list` 探测。
pub async fn test_connection(gateway_url: &str, auth_token: &str) -> OpenClawProbeResult {
    test_connection_with_auth_mode(gateway_url, auth_token, false).await
}

/// 支持显式指定是否允许空令牌（用于本机 `auth.mode == "none"`）的短连接 WS 探测。
pub async fn test_connection_with_auth_mode(
    gateway_url: &str,
    auth_token: &str,
    allow_empty_token: bool,
) -> OpenClawProbeResult {
    let identity = default_runtime_device_identity();
    let full = run_probe_full(
        gateway_url,
        auth_token,
        "",
        allow_empty_token,
        identity.as_deref(),
    )
    .await;

    if full.invalid_url {
        return failure(
            "invalid_url",
            "Gateway URL must start with ws:// or wss://".to_string(),
            "Enter a valid WebSocket URL such as ws://127.0.0.1:18789.".to_string(),
        );
    }
    if full.not_configured {
        return failure(
            "not_configured",
            "Gateway Auth Token is empty".to_string(),
            "Enter your Gateway Auth Token or click Auto-detect.".to_string(),
        );
    }
    if full.timed_out {
        return failure(
            "timeout",
            "Gateway connection timed out after 5s".to_string(),
            "Make sure the local gateway is running: openclaw gateway start".to_string(),
        );
    }
    if let Some(reason) = full.disconnect_reason {
        return from_disconnect_reason(reason);
    }

    match full.outcome {
        OpenClawProbeOutcome::Paired {
            server_version,
            agents,
            ..
        } => {
            let policy = full.policy.unwrap_or_default();
            OpenClawProbeResult {
                ok: true,
                version: server_version,
                agents,
                default_model: full.default_model,
                max_image_bytes: Some(policy.max_image_bytes),
                max_attachment_bytes: Some(policy.max_attachment_bytes),
                error_kind: None,
                error: None,
                hint: None,
            }
        }
        OpenClawProbeOutcome::PairingRequired {
            device_id,
            approve_command,
            message,
            ..
        } => failure(
            "pairing_required",
            format!("{message} (device {device_id})"),
            format!("Approve this device on the Gateway host: {approve_command}"),
        ),
        OpenClawProbeOutcome::AuthFailed { message, .. } => failure(
            "auth_failed",
            message,
            "Token mismatch. Click Auto-detect to refresh from ~/.openclaw/openclaw.json."
                .to_string(),
        ),
        OpenClawProbeOutcome::Unreachable { message, .. } => failure(
            "gateway_unreachable",
            message,
            "Make sure the local gateway is running: openclaw gateway start".to_string(),
        ),
    }
}

/// 发起 5 秒总超时的结构化单主机探测（返回 `Paired` / `PairingRequired` / `AuthFailed` / `Unreachable`）。
pub async fn probe_gateway(
    gateway_url: &str,
    auth_token: &str,
    device_token: &str,
    allow_empty_token: bool,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> OpenClawProbeOutcome {
    run_probe_full(
        gateway_url,
        auth_token,
        device_token,
        allow_empty_token,
        device_identity,
    )
    .await
    .outcome
}

async fn run_probe_full(
    gateway_url: &str,
    auth_token: &str,
    device_token: &str,
    allow_empty_token: bool,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> ProbeFullOutput {
    let url = gateway_url.trim();
    if !(url.starts_with("ws://") || url.starts_with("wss://")) {
        return ProbeFullOutput {
            outcome: OpenClawProbeOutcome::Unreachable {
                gateway_url: url.to_string(),
                message: "Gateway URL must start with ws:// or wss://".to_string(),
            },
            policy: None,
            default_model: None,
            disconnect_reason: None,
            invalid_url: true,
            not_configured: false,
            timed_out: false,
        };
    }

    let token = auth_token.trim();
    let dev_token = device_token.trim();
    if !allow_empty_token && token.is_empty() && dev_token.is_empty() {
        return ProbeFullOutput {
            outcome: OpenClawProbeOutcome::AuthFailed {
                gateway_url: url.to_string(),
                message: "Gateway Auth Token is empty".to_string(),
            },
            policy: None,
            default_model: None,
            disconnect_reason: None,
            invalid_url: false,
            not_configured: true,
            timed_out: false,
        };
    }

    match tokio::time::timeout(
        PROBE_TOTAL_TIMEOUT,
        execute_probe(url, token, dev_token, device_identity),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => ProbeFullOutput {
            outcome: OpenClawProbeOutcome::Unreachable {
                gateway_url: url.to_string(),
                message: "Gateway connection timed out after 5s".to_string(),
            },
            policy: None,
            default_model: None,
            disconnect_reason: None,
            invalid_url: false,
            not_configured: false,
            timed_out: true,
        },
    }
}

async fn execute_probe(
    gateway_url: &str,
    auth_token: &str,
    device_token: &str,
    device_identity: Option<&OpenClawDeviceIdentity>,
) -> ProbeFullOutput {
    let started = Instant::now();
    let auth_opt = (!auth_token.is_empty()).then_some(auth_token);
    let dev_opt = (!device_token.is_empty()).then_some(device_token);

    let (mut ws, hello_ok) =
        match connect_ws_handshake_with_fallback(gateway_url, auth_opt, dev_opt, device_identity)
            .await
        {
            Ok(pair) => pair,
            Err(reason) => {
                let outcome = outcome_from_disconnect_reason(gateway_url, &reason);
                return ProbeFullOutput {
                    outcome,
                    policy: None,
                    default_model: None,
                    disconnect_reason: Some(reason),
                    invalid_url: false,
                    not_configured: false,
                    timed_out: false,
                };
            }
        };

    let agents_req = WireFrame::Request {
        id: "probe-agents".to_string(),
        method: "agents.list".to_string(),
        params: Some(json!({})),
    };
    let models_req = WireFrame::Request {
        id: "probe-models".to_string(),
        method: "models.list".to_string(),
        params: Some(json!({ "view": "configured" })),
    };

    for frame in [agents_req, models_req] {
        if let Ok(text) = serde_json::to_string(&frame) {
            let _ = ws.send(Message::Text(text.into())).await;
        }
    }

    let (agents, default_agent, default_model, models_count) = collect_probe_catalog(&mut ws).await;
    let _ = ws.close(None).await;

    let latency_ms = started.elapsed().as_millis() as u64;
    let device_id = device_identity
        .map(|id| id.device_id.clone())
        .unwrap_or_default();

    ProbeFullOutput {
        outcome: OpenClawProbeOutcome::Paired {
            gateway_url: gateway_url.to_string(),
            server_version: hello_ok.server_version,
            device_id,
            issued_device_token: hello_ok.device_token,
            default_agent,
            agents,
            models_count,
            latency_ms,
        },
        policy: Some(hello_ok.policy),
        default_model,
        disconnect_reason: None,
        invalid_url: false,
        not_configured: false,
        timed_out: false,
    }
}

async fn collect_probe_catalog(
    ws: &mut OpenClawWsStream,
) -> (Vec<String>, Option<String>, Option<String>, usize) {
    let mut agents_payload: Option<Value> = None;
    let mut models_payload: Option<Value> = None;
    let mut remaining = 2usize;

    while remaining > 0 {
        let Some(Ok(msg)) = ws.next().await else {
            break;
        };
        match msg {
            Message::Text(text) => {
                if let Ok(WireFrame::Response {
                    id, ok, payload, ..
                }) = serde_json::from_str::<WireFrame>(&text)
                {
                    if id == "probe-agents" {
                        if ok {
                            agents_payload = payload;
                        }
                        remaining -= 1;
                    } else if id == "probe-models" {
                        if ok {
                            models_payload = payload;
                        }
                        remaining -= 1;
                    }
                }
            }
            Message::Ping(data) => {
                let _ = ws.send(Message::Pong(data)).await;
            }
            Message::Close(_) => break,
            _ => {}
        }
    }

    let parsed_agents = parse_agents_list(agents_payload.as_ref());
    let default_agent = parsed_agents
        .iter()
        .find(|a| a.is_default)
        .map(|a| a.id.clone())
        .or_else(|| parsed_agents.first().map(|a| a.id.clone()));
    let default_agent_model = parsed_agents
        .iter()
        .find(|a| a.is_default)
        .and_then(|a| a.model.clone())
        .or_else(|| parsed_agents.iter().find_map(|a| a.model.clone()));
    let agents = parsed_agents.into_iter().map(|a| a.id).collect();

    let parsed_models = parse_models_list(models_payload.as_ref());
    let models_count = parsed_models.len();
    let default_model =
        default_agent_model.or_else(|| parsed_models.into_iter().next().map(|m| m.id));

    (agents, default_agent, default_model, models_count)
}

fn format_approve_command(request_id: Option<&str>) -> String {
    match request_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(rid) => format!("openclaw devices approve {rid}"),
        None => "openclaw devices list".to_string(),
    }
}

fn outcome_from_disconnect_reason(
    gateway_url: &str,
    reason: &OpenClawDisconnectReason,
) -> OpenClawProbeOutcome {
    match reason {
        OpenClawDisconnectReason::PairingRequired {
            request_id,
            device_id,
            message,
        } => OpenClawProbeOutcome::PairingRequired {
            gateway_url: gateway_url.to_string(),
            device_id: device_id.clone(),
            request_id: request_id.clone(),
            approve_command: format_approve_command(request_id.as_deref()),
            message: message.clone(),
        },
        OpenClawDisconnectReason::AuthFailed { code, message } => {
            let formatted = if code.trim().is_empty() {
                message.clone()
            } else {
                format!("{code}: {message}")
            };
            OpenClawProbeOutcome::AuthFailed {
                gateway_url: gateway_url.to_string(),
                message: formatted,
            }
        }
        OpenClawDisconnectReason::Disabled => OpenClawProbeOutcome::AuthFailed {
            gateway_url: gateway_url.to_string(),
            message: "OpenClaw integration is disabled".to_string(),
        },
        OpenClawDisconnectReason::NotConfigured => OpenClawProbeOutcome::AuthFailed {
            gateway_url: gateway_url.to_string(),
            message: "Gateway Auth Token is empty".to_string(),
        },
        OpenClawDisconnectReason::GatewayUnreachable { detail, .. } => {
            OpenClawProbeOutcome::Unreachable {
                gateway_url: gateway_url.to_string(),
                message: detail.clone(),
            }
        }
        OpenClawDisconnectReason::ProtocolMismatch { expected } => {
            OpenClawProbeOutcome::Unreachable {
                gateway_url: gateway_url.to_string(),
                message: format!("Gateway protocol mismatch (expected v{expected})"),
            }
        }
        OpenClawDisconnectReason::NetworkError { detail } => OpenClawProbeOutcome::Unreachable {
            gateway_url: gateway_url.to_string(),
            message: detail.clone(),
        },
    }
}

fn from_disconnect_reason(reason: OpenClawDisconnectReason) -> OpenClawProbeResult {
    match reason {
        OpenClawDisconnectReason::Disabled => failure(
            "disabled",
            "OpenClaw integration is disabled".to_string(),
            "Enable OpenClaw integration in Settings to connect.".to_string(),
        ),
        OpenClawDisconnectReason::NotConfigured => failure(
            "not_configured",
            "Gateway Auth Token is empty".to_string(),
            "Enter your Gateway Auth Token or click Auto-detect.".to_string(),
        ),
        OpenClawDisconnectReason::GatewayUnreachable { url, detail } => failure(
            "gateway_unreachable",
            format!("Cannot reach OpenClaw Gateway at {url}: {detail}"),
            "Make sure the local gateway is running: openclaw gateway start".to_string(),
        ),
        OpenClawDisconnectReason::AuthFailed { code, message } => failure(
            "auth_failed",
            format!("Authentication failed ({code}): {message}"),
            "Token mismatch. Click Auto-detect to refresh from ~/.openclaw/openclaw.json."
                .to_string(),
        ),
        OpenClawDisconnectReason::PairingRequired {
            request_id,
            device_id,
            message,
        } => {
            let cmd = format_approve_command(request_id.as_deref());
            failure(
                "pairing_required",
                format!("{message} (device {device_id})"),
                format!("Approve this device on the Gateway host: {cmd}"),
            )
        }
        OpenClawDisconnectReason::ProtocolMismatch { expected } => failure(
            "protocol_mismatch",
            format!("Gateway protocol mismatch (expected v{expected})"),
            "Upgrade OpenClaw Gateway so it supports WebSocket protocol v4.".to_string(),
        ),
        OpenClawDisconnectReason::NetworkError { detail } => failure(
            "network_error",
            format!("Gateway connection error: {detail}"),
            "Check the Gateway URL and verify the OpenClaw Gateway process is healthy.".to_string(),
        ),
    }
}

fn failure(kind: &str, error: String, hint: String) -> OpenClawProbeResult {
    OpenClawProbeResult {
        ok: false,
        version: None,
        agents: Vec::new(),
        default_model: None,
        max_image_bytes: None,
        max_attachment_bytes: None,
        error_kind: Some(kind.to_string()),
        error: Some(error),
        hint: Some(hint),
    }
}
