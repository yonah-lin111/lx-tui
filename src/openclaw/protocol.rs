//! OpenClaw Gateway WebSocket RPC v4 协议帧、握手构建与强类型领域模型。

mod history;
mod parsers;

pub use history::parse_chat_history;
pub(crate) use history::{
    extract_text_from_value, first_bool, first_i64, first_raw_str, first_str, first_u64,
    parse_plan_steps,
};
pub use parsers::{
    extract_pairing_error_details, infer_agent_from_session_key, parse_agents_list,
    parse_approval_request, parse_cron_list, parse_cron_runs, parse_hello_ok,
    parse_mcp_servers_from_config, parse_mcp_servers_from_tools_catalog, parse_models_list,
    parse_question_request, parse_session_row, parse_sessions_list, parse_skills_status,
    parse_task_row, parse_tasks_list, parse_usage,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::openclaw::device::ConnectDeviceProof;

/// OpenClaw Gateway 主机标识别名。
pub type GatewayId = String;

/// OpenClaw Gateway WebSocket 协议固定版本。
pub const PROTOCOL_VERSION: u32 = 4;

/// `connect` 握手申请的 operator 权限集合（与设备 v3 签名载荷保持唯一真源）。
pub const CONNECT_SCOPES: [&str; 5] = [
    "operator.admin",
    "operator.read",
    "operator.write",
    "operator.approvals",
    "operator.questions",
];

/// Gateway WS 上行/下行统一帧信封。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WireFrame {
    /// 客户端发起的 RPC 请求帧。
    #[serde(rename = "req")]
    Request {
        id: String,
        method: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        params: Option<Value>,
    },
    /// 服务端返回的 RPC 响应帧。
    #[serde(rename = "res")]
    Response {
        id: String,
        ok: bool,
        #[serde(default)]
        payload: Option<Value>,
        #[serde(default)]
        error: Option<RpcError>,
    },
    /// 服务端主动推送的事件帧。
    #[serde(rename = "event")]
    Event {
        event: String,
        #[serde(default)]
        payload: Option<Value>,
        #[serde(default)]
        seq: Option<u64>,
    },
}

/// Gateway RPC 错误结构。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub details: Option<Value>,
    #[serde(default)]
    pub retryable: Option<bool>,
}

/// 握手后缓存的附件与传输策略（来自 `hello-ok.policy`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GatewayPolicy {
    pub max_payload_bytes: usize,
    pub tick_interval_ms: u64,
    pub max_attachment_bytes: usize,
    pub max_image_bytes: usize,
}

impl Default for GatewayPolicy {
    fn default() -> Self {
        Self {
            max_payload_bytes: 26_214_400,
            tick_interval_ms: 30_000,
            max_attachment_bytes: 19_464_192,
            max_image_bytes: 6_291_456,
        }
    }
}

/// OpenClaw 断连与未就绪诊断分类。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenClawDisconnectReason {
    Disabled,
    NotConfigured,
    GatewayUnreachable {
        url: String,
        detail: String,
    },
    AuthFailed {
        code: String,
        message: String,
    },
    PairingRequired {
        request_id: Option<String>,
        device_id: String,
        message: String,
    },
    ProtocolMismatch {
        expected: u32,
    },
    NetworkError {
        detail: String,
    },
}

/// OpenClaw 后台连接状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpenClawConnStatus {
    Disconnected(OpenClawDisconnectReason),
    Connecting,
    Reconnecting { attempt: u32, reason: String },
    Connected,
}

/// `hello-ok` 握手响应解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelloOkInfo {
    pub server_version: Option<String>,
    pub policy: GatewayPolicy,
    pub methods: Vec<String>,
    pub scopes: Vec<String>,
    pub device_token: Option<String>,
}

/// OpenClaw Agent 信息（`agents.list`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawAgentInfo {
    pub id: String,
    pub name: String,
    pub model: Option<String>,
    pub is_default: bool,
}

/// OpenClaw 模型信息（`models.list`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawModelInfo {
    pub id: String,
    pub provider: Option<String>,
    pub label: String,
    pub context_window: Option<u64>,
    pub reasoning: bool,
}

/// OpenClaw 技能条目（`skills.status`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawSkillInfo {
    pub name: String,
    pub description: String,
    pub file_path: Option<String>,
    pub source: Option<String>,
    pub eligible: bool,
    pub disabled: bool,
}

/// OpenClaw MCP 服务条目（`config.get` / `tools.catalog`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawMcpServerInfo {
    pub name: String,
    pub detail: String,
    pub transport: Option<String>,
    pub enabled: bool,
}

/// OpenClaw 会话摘要行（`sessions.list` / `sessions.changed` / `sessions.create`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawSessionRow {
    pub key: String,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub label: Option<String>,
    pub derived_title: Option<String>,
    pub last_message: Option<String>,
    pub updated_at_ms: Option<i64>,
    pub has_active_run: bool,
    pub active_run_ids: Vec<String>,
    pub spawned_by: Option<String>,
    pub model: Option<String>,
}

/// 历史消息中的工具调用条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawHistoryTool {
    pub call_id: String,
    pub name: String,
    pub args_json: Option<String>,
    pub result_text: Option<String>,
    pub is_error: bool,
}

/// 历史消息中的附件/媒体引用。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawHistoryAttachment {
    pub kind: String,
    pub url: String,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
}

/// 历史消息条目（`chat.history`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawHistoryMessage {
    pub id: String,
    pub entry_id: Option<String>,
    pub seq: Option<u64>,
    pub role: String,
    pub timestamp_ms: Option<i64>,
    pub kind: String,
    pub text: String,
    pub thinking: Option<String>,
    pub tools: Vec<OpenClawHistoryTool>,
    pub attachments: Vec<OpenClawHistoryAttachment>,
    pub is_compaction: bool,
    pub is_reset: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub usage: Option<OpenClawUsage>,
    pub duration_ms: Option<i64>,
    pub agent_id: Option<String>,
}

/// 运行中轮次恢复快照（`chat.history.inFlightRun`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawInFlightRun {
    pub run_id: String,
    pub text: String,
    pub thinking: Option<String>,
    pub status: Option<String>,
    pub plan_explanation: Option<String>,
    pub plan_steps: Vec<(String, String)>,
}

/// 会话历史分页结果（`chat.history`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawHistoryPage {
    pub session_key: String,
    pub messages: Vec<OpenClawHistoryMessage>,
    pub in_flight_run: Option<OpenClawInFlightRun>,
    pub model: Option<String>,
    pub context_tokens: Option<u64>,
    pub context_window: Option<u64>,
    pub has_more: bool,
}

/// 后台任务行（`tasks.list` / `task` 事件）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawTaskRow {
    pub id: String,
    pub title: String,
    pub status: String,
    pub agent_id: Option<String>,
    pub session_key: Option<String>,
    pub summary: Option<String>,
    pub progress: Option<String>,
    pub started_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub can_cancel: bool,
    pub can_retry: bool,
}

/// 定时任务行（`cron.list`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawCronJob {
    pub id: String,
    pub name: String,
    pub schedule_label: String,
    pub enabled: bool,
    pub agent_id: Option<String>,
    pub session_key: Option<String>,
    pub next_run_at_ms: Option<i64>,
    pub last_run_at_ms: Option<i64>,
    pub last_status: Option<String>,
    pub last_summary: Option<String>,
}

/// 定时任务单次运行历史（`cron.runs`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawCronRunRow {
    pub id: String,
    pub started_at_ms: Option<i64>,
    pub finished_at_ms: Option<i64>,
    pub status: String,
    pub summary: Option<String>,
}

/// 敏感命令审批请求（`exec.approval.requested`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawApprovalRequest {
    pub id: String,
    pub session_key: Option<String>,
    pub agent_id: Option<String>,
    pub command: String,
    pub cwd: Option<String>,
    pub reason: Option<String>,
    pub expires_at_ms: Option<i64>,
}

/// 提问选项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawQuestionOption {
    pub label: String,
    pub description: String,
}

/// 单个交互提问项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawQuestionItem {
    pub id: String,
    pub header: String,
    pub question: String,
    pub multi_select: bool,
    pub options: Vec<OpenClawQuestionOption>,
}

/// Agent 交互提问请求（`question.requested`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawQuestionRequest {
    pub id: String,
    pub session_key: Option<String>,
    pub agent_id: Option<String>,
    pub questions: Vec<OpenClawQuestionItem>,
}

/// 模型调用 Token 用量统计。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenClawUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub total_tokens: u64,
}

/// 构造兼容无设备签名的 `connect` 握手请求帧。
pub fn build_connect_request(id: String, token: &str) -> WireFrame {
    build_connect_request_with_device(id, Some(token), None, None)
}

/// 构造携带可选 Ed25519 设备证明与 `auth.token` / `auth.deviceToken` 的 `connect` 握手请求帧。
pub fn build_connect_request_with_device(
    id: String,
    auth_token: Option<&str>,
    device_token: Option<&str>,
    device: Option<&ConnectDeviceProof>,
) -> WireFrame {
    let auth = if let Some(dt) = device_token.filter(|s| !s.is_empty()) {
        serde_json::json!({ "deviceToken": dt })
    } else {
        serde_json::json!({ "token": auth_token.unwrap_or("") })
    };
    let mut params = serde_json::json!({
        "minProtocol": PROTOCOL_VERSION,
        "maxProtocol": PROTOCOL_VERSION,
        "client": {
            "id": "gateway-client",
            "displayName": "lx-tui",
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "deviceFamily": "desktop",
            "mode": "backend"
        },
        "role": "operator",
        "scopes": CONNECT_SCOPES,
        "caps": ["chat-only-assistant-text"],
        "commands": [],
        "permissions": {},
        "auth": auth,
        "locale": "en-US",
        "userAgent": format!("lx-tui/{}", env!("CARGO_PKG_VERSION"))
    });
    if let (Some(map), Some(proof)) = (params.as_object_mut(), device)
        && let Ok(val) = serde_json::to_value(proof)
    {
        map.insert("device".to_string(), val);
    }
    WireFrame::Request {
        id,
        method: "connect".to_string(),
        params: Some(params),
    }
}
