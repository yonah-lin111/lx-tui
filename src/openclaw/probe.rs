//! 一次性短超时 OpenClaw Gateway 探测（供设置页 Test Connection 使用，不干扰主连接）。

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::openclaw::client::{OpenClawWsStream, connect_ws_handshake};
use crate::openclaw::protocol::{
    OpenClawDisconnectReason, WireFrame, parse_agents_list, parse_models_list,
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
    let url = gateway_url.trim();
    if !(url.starts_with("ws://") || url.starts_with("wss://")) {
        return failure(
            "invalid_url",
            "Gateway URL must start with ws:// or wss://".to_string(),
            "Enter a valid WebSocket URL such as ws://127.0.0.1:18789.".to_string(),
        );
    }

    let token = auth_token.trim();
    if !allow_empty_token && token.is_empty() {
        return failure(
            "not_configured",
            "Gateway Auth Token is empty".to_string(),
            "Enter your Gateway Auth Token or click Auto-detect.".to_string(),
        );
    }

    match tokio::time::timeout(PROBE_TOTAL_TIMEOUT, run_probe(url, token)).await {
        Ok(result) => result,
        Err(_) => failure(
            "timeout",
            "Gateway connection timed out after 5s".to_string(),
            "Make sure the local gateway is running: openclaw gateway start".to_string(),
        ),
    }
}

async fn run_probe(gateway_url: &str, auth_token: &str) -> OpenClawProbeResult {
    let (mut ws, hello_ok) = match connect_ws_handshake(gateway_url, auth_token).await {
        Ok(pair) => pair,
        Err(reason) => return from_disconnect_reason(reason),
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

    let (agents, default_model) = collect_probe_catalog(&mut ws).await;
    let _ = ws.close(None).await;

    OpenClawProbeResult {
        ok: true,
        version: hello_ok.server_version,
        agents,
        default_model,
        max_image_bytes: Some(hello_ok.policy.max_image_bytes),
        max_attachment_bytes: Some(hello_ok.policy.max_attachment_bytes),
        error_kind: None,
        error: None,
        hint: None,
    }
}

async fn collect_probe_catalog(ws: &mut OpenClawWsStream) -> (Vec<String>, Option<String>) {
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
    let default_agent_model = parsed_agents
        .iter()
        .find(|a| a.is_default)
        .and_then(|a| a.model.clone())
        .or_else(|| parsed_agents.iter().find_map(|a| a.model.clone()));
    let agents = parsed_agents.into_iter().map(|a| a.id).collect();

    let parsed_models = parse_models_list(models_payload.as_ref());
    let default_model =
        default_agent_model.or_else(|| parsed_models.into_iter().next().map(|m| m.id));

    (agents, default_model)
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
