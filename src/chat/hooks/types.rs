//! Hook 运行时共享纯数据类型（供 `chat::hooks`、`agent_loop`、`app`、`event`、`exec` 共用）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::hooks::{HookEventName, HookSource};
use crate::config::sandbox::SandboxMode;

/// Hook 处理器类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookHandlerType {
    Command,
    McpTool,
    Prompt,
    Agent,
}

impl HookHandlerType {
    /// 稳定字符串标识（与数据库 `handler_type` 列一致）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::McpTool => "mcp_tool",
            Self::Prompt => "prompt",
            Self::Agent => "agent",
        }
    }

    /// 解析稳定字符串标识。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "command" => Some(Self::Command),
            "mcp_tool" => Some(Self::McpTool),
            "prompt" => Some(Self::Prompt),
            "agent" => Some(Self::Agent),
            _ => None,
        }
    }
}

/// Hook 执行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookExecutionMode {
    Sync,
    Async,
}

impl HookExecutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sync => "sync",
            Self::Async => "async",
        }
    }
}

/// Hook 事件的作用域（轮次内 / 会话级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookScope {
    Turn,
    Session,
}

impl HookScope {
    /// 依据事件名推导作用域。
    pub const fn for_event(event: HookEventName) -> Self {
        match event {
            HookEventName::SessionStart | HookEventName::SessionEnd => Self::Session,
            _ => Self::Turn,
        }
    }
}

/// 单条 Hook 运行终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookRunStatus {
    Completed,
    Failed,
    Blocked,
    Stopped,
}

impl HookRunStatus {
    /// 稳定字符串标识（与数据库 `status` 列一致）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Blocked => "blocked",
            Self::Stopped => "stopped",
        }
    }

    /// 解析稳定字符串标识。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "blocked" => Some(Self::Blocked),
            "stopped" => Some(Self::Stopped),
            _ => None,
        }
    }
}

/// Hook 输出条目类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookOutputEntryKind {
    Context,
    Warning,
    Error,
    Feedback,
    Stop,
}

/// 单条 Hook 输出条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookOutputEntry {
    pub kind: HookOutputEntryKind,
    pub text: String,
}

/// 单次 Hook 执行的观测摘要（驱动 TUI 卡片、JSONL 事件与 SQLite 落库）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HookRunSummary {
    pub run_id: String,
    pub event_name: HookEventName,
    pub handler_type: HookHandlerType,
    pub execution_mode: HookExecutionMode,
    pub scope: HookScope,
    pub source: HookSource,
    pub source_label: String,
    pub display_order: i64,
    pub status: HookRunStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_message: Option<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub entries: Vec<HookOutputEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl HookRunSummary {
    /// 是否需要在 TUI 历史区保留可见卡片：仅当产出/注入了实际内容，或处于阻断/失败/停止态时显示。
    pub fn should_show_card(&self) -> bool {
        self.status != HookRunStatus::Completed
            || self
                .entries
                .iter()
                .any(|entry| !entry.text.trim().is_empty())
    }

    /// 合并所有 `Context` 条目作为持久化的注入上下文。
    pub fn merged_context(&self) -> Option<String> {
        let parts: Vec<&str> = self
            .entries
            .iter()
            .filter(|entry| entry.kind == HookOutputEntryKind::Context && !entry.text.is_empty())
            .map(|entry| entry.text.as_str())
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    /// 用于数据库卡片正文与折叠预览的展示摘要（跳过内部 Context）。
    pub fn display_summary_text(&self) -> String {
        let parts: Vec<&str> = self
            .entries
            .iter()
            .filter(|entry| entry.kind != HookOutputEntryKind::Context && !entry.text.is_empty())
            .map(|entry| entry.text.as_str())
            .collect();
        parts.join("\n")
    }
}

/// 注入到模型上下文的一段 Hook 上下文片段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookContextPayload {
    pub event_name: HookEventName,
    pub text: String,
}

/// 异步 Hook 完成后投递回事件层的消息。
#[derive(Debug, Clone)]
pub struct AsyncHookCompletion {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub summary: HookRunSummary,
    pub contexts: Vec<HookContextPayload>,
}

/// 会话与轮次的公共上下文快照，用于构建所有 14 个事件的 stdin JSON。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookContextCommon {
    pub session_id: String,
    pub turn_id: Option<String>,
    pub cwd: PathBuf,
    pub workspace_root: PathBuf,
    pub model: String,
    pub provider: String,
    pub permission_mode: String,
    pub agent_id: Option<String>,
    pub agent_type: Option<String>,
}

/// 将 `SandboxMode` 与全放行开关映射为标准 `permission_mode` 协议值。
pub fn permission_mode_str(mode: SandboxMode, allow_all: bool) -> &'static str {
    if allow_all {
        return "bypassPermissions";
    }
    match mode {
        SandboxMode::ReadOnly => "readOnly",
        SandboxMode::WorkspaceWrite => "default",
        SandboxMode::DangerFullAccess => "bypassPermissions",
    }
}

/// `agent_loop` 通过 `AgentHostRequest::RunHook` 请求事件层执行的 Hook 载荷。
#[derive(Debug, Clone)]
pub enum HookDispatchRequest {
    PreToolUse {
        tool_name: String,
        tool_input: Value,
        tool_use_id: String,
    },
    PermissionRequest {
        tool_name: String,
        tool_input: Value,
        tool_use_id: Option<String>,
    },
    PostToolUse {
        tool_name: String,
        tool_input: Value,
        tool_response: Value,
        tool_use_id: String,
    },
    PreCompact {
        trigger: String,
    },
    PostCompact {
        trigger: String,
        summary_chars: usize,
    },
    Stop {
        stop_hook_active: bool,
        last_assistant_message: Option<String>,
        is_subagent: bool,
    },
    Interrupt,
    PreModelRequest {
        request_id: String,
        attempt_number: u32,
        kind: String,
    },
    PostModelRequest {
        request_id: String,
        attempt_number: u32,
        kind: String,
        status: String,
        error: Option<String>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
    },
}

/// `PermissionRequest` Hook 返回的审批决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookPermissionDecision {
    Allow,
    Deny { message: String },
}

/// 单个 handler 执行器返回的原始结果。
#[derive(Debug, Clone, Default)]
pub struct HandlerRunResult {
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error: Option<String>,
    /// `prompt` / `agent` 执行器直接产出的结构化判定。
    pub llm_verdict: Option<LlmHookVerdict>,
}

/// `prompt` / `agent` Hook 统一返回的结构化判定契约。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LlmHookVerdict {
    pub ok: bool,
    #[serde(default)]
    pub reason: Option<String>,
}

/// 事件层回传给 `agent_loop` 的折叠后控制结果。
#[derive(Debug, Clone, Default)]
pub struct HookDispatchResponse {
    pub should_stop: bool,
    pub stop_reason: Option<String>,
    pub should_block: bool,
    pub block_reason: Option<String>,
    pub updated_input: Option<Value>,
    pub permission_decision: Option<HookPermissionDecision>,
    pub feedback_message: Option<String>,
    pub continuation_prompt: Option<String>,
    pub additional_contexts: Vec<HookContextPayload>,
}
