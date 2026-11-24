//! ACP (Agent Client Protocol) v1 双向 JSON-RPC 2.0 客户端引擎。
//!
//! 通过 stdio NDJSON 与外部 Coding Agent（首期 `opencode acp`）通信：
//! - 独立进程组启动与 5 步防孤儿清理；
//! - 双向请求/响应与流式 `session/update` 事件推送；
//! - `session/request_permission` 权限回调桥接与未知服务端方法 `-32601` 兜底。

pub mod client;
pub mod protocol;

#[cfg(test)]
mod tests;

pub use client::{AcpChildGuard, AcpClient};

/// `initialize` 握手协商后的外部 Agent 能力快照。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AcpCapabilities {
    pub protocol_version: u64,
    pub load_session: bool,
    pub supports_close: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}

/// 外部 Agent 权限请求中提供的单个审批选项。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AcpPermissionOption {
    pub option_id: String,
    pub name: String,
    pub kind: String,
}

/// 外部 Agent 发起的 `session/request_permission` 反向请求载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpPermissionRequest {
    pub rpc_id: serde_json::Value,
    pub session_id: String,
    pub tool_call_id: Option<String>,
    pub tool_title: String,
    pub tool_kind: Option<String>,
    pub command_preview: Option<String>,
    pub raw_input: Option<serde_json::Value>,
    pub options: Vec<AcpPermissionOption>,
}

/// 宿主对 `session/request_permission` 做出的裁决。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpPermissionDecision {
    Selected(String),
    Cancelled,
}

/// ACP 客户端向宿主事件循环回推的异步事件。
#[derive(Debug)]
pub enum AcpEvent {
    ThoughtChunk {
        session_id: String,
        text: String,
    },
    TextChunk {
        session_id: String,
        text: String,
    },
    ToolCallStart {
        session_id: String,
        tool_call_id: String,
        title: String,
        kind: Option<String>,
        status: String,
    },
    ToolCallUpdate {
        session_id: String,
        tool_call_id: String,
        title: Option<String>,
        kind: Option<String>,
        status: Option<String>,
        output: Option<String>,
    },
    RetryNotice {
        session_id: String,
        message: String,
        attempt: Option<u32>,
        next_ms: Option<u64>,
    },
    PermissionAsked {
        request: AcpPermissionRequest,
        reply: tokio::sync::oneshot::Sender<AcpPermissionDecision>,
    },
    ProcessExited {
        exit_code: Option<i32>,
        stderr_tail: Option<String>,
    },
}
