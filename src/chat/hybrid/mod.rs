//! Hybrid 外部 Coding Agent 领域模型与契约层。
//!
//! 本模块保持纯数据与无 UI/App/DB 状态依赖：
//! - 常量与稳定错误码；
//! - `ExternalAgentStatus`、`HybridOp`、`HybridOutcome`、`ExternalTranscriptItem`、`ExternalAgentItemView`；
//! - 适配器注册表（[`adapters`]）、严格工具 Schema（[`schema`]）、参数校验（[`parse`]）与 ACP 客户端（[`acp`]）。

pub mod acp;
pub mod adapters;
mod outcome;
pub mod parse;
pub mod probe;
pub mod schema;

#[cfg(test)]
mod tests;

use crate::chat::agent::WaitMode;

pub use acp::{
    AcpCapabilities, AcpChildGuard, AcpClient, AcpEvent, AcpModelConfig, AcpModelOption,
    AcpPermissionDecision, AcpPermissionOption, AcpPermissionRequest,
};
pub use adapters::{
    EXTERNAL_AGENT_SPECS, ExternalAgentCatalogEntry, ExternalAgentSpec, discover_catalog,
    discover_catalog_with, find_spec,
};
pub use outcome::HybridOutcome;
pub use parse::parse_hybrid_op;
pub use probe::{
    ExternalProviderProbe, detect_opencode_default_model, detect_opencode_model_variants,
    detect_provider_default_model, detect_provider_model_variants, detect_provider_models_sync,
    probe_provider_models_async,
};
pub use schema::{enrich_hybrid_tool_decl, hybrid_agent_spec};

/// Hybrid 专有外部 Agent 编排工具名（稳定契约）。
pub const HYBRID_TOOL_NAME: &str = "hybrid_agent";

/// 单会话同时运行中的外部 Agent 实例上限（一实例一 ACP 进程隔离）。
pub const MAX_CONCURRENT_EXTERNAL_AGENTS: usize = 4;

/// `wait` 默认超时（毫秒）。
pub const DEFAULT_EXTERNAL_WAIT_TIMEOUT_MS: u64 = 30_000;

/// `wait` 最大超时（毫秒）。
pub const MAX_EXTERNAL_WAIT_TIMEOUT_MS: u64 = 300_000;

/// 单次 `wait` 允许指定或汇总的最多目标数。
pub const MAX_EXTERNAL_WAIT_TARGETS: usize = 16;

/// `title` 长度上限（字符）。
pub const MAX_EXTERNAL_TITLE_CHARS: usize = 120;

/// `task` 与 `message` 长度上限（字符）。
pub const MAX_EXTERNAL_TASK_CHARS: usize = 64_000;

/// 最终汇报正文回传给主模型的字符上限（防撑爆主上下文）。
pub const MAX_EXTERNAL_REPORT_CHARS: usize = 24_000;

/// 截断尾部显式提示标记。
const TRUNCATED_SUFFIX: &str = "\n[truncated]";

/// 稳定错误码（英文，供模型与测试断言）。
pub const ERR_UNAVAILABLE: &str = "external_agent_unavailable";
pub const ERR_UNKNOWN_PROVIDER: &str = "unknown_external_agent";
pub const ERR_NOT_INSTALLED: &str = "external_agent_not_installed";
pub const ERR_LIMIT_REACHED: &str = "external_agent_limit_reached";
pub const ERR_NOT_FOUND: &str = "external_agent_not_found";
pub const ERR_NOT_ACTIVE: &str = "external_agent_not_active";
pub const ERR_BUSY: &str = "external_agent_busy";
pub const ERR_ACP_PROTOCOL: &str = "external_agent_protocol_error";
pub const ERR_UNKNOWN_MODEL: &str = "unknown_external_model";

/// 外部 Agent 生命周期状态（与原生 `AgentStatus` 语义对齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExternalAgentStatus {
    Running,
    Idle,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

impl ExternalAgentStatus {
    /// 稳定小写字符串值（工具输出 / DB / UI 共用）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Idle => "idle",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
            Self::Cancelled => "cancelled",
        }
    }

    /// 由稳定字符串解析状态；未知字符串返回 `None`。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "running" => Some(Self::Running),
            "idle" => Some(Self::Idle),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    /// 实例当前是否仍持有活跃上下文（`running` 或 `idle`）。
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::Idle)
    }

    /// 实例当前是否正在执行轮次。
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }
}

/// `hybrid_agent` 动作请求（解析与参数校验后进入宿主事件循环）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HybridOp {
    Spawn {
        provider: String,
        title: String,
        task: String,
        model: Option<String>,
        cwd: Option<String>,
    },
    Send {
        target: String,
        message: String,
        interrupt: bool,
    },
    /// 工具边界软切换注入（`action="send", delivery="steer"`）：无在途工具时立即软切换，
    /// 有在途工具时等待当前工具完成事件一到即 `session/cancel` + 续发 `session/prompt`。
    Steer {
        target: String,
        message: String,
    },
    Wait {
        targets: Vec<String>,
        mode: WaitMode,
        timeout_ms: u64,
    },
    Interrupt {
        target: String,
    },
    Resume {
        target: String,
    },
    Close {
        target: String,
    },
    SetModel {
        target: String,
        model: String,
    },
    List,
}

/// 外部 Agent 执行步骤快照（用于 `TaskPage::External` 详情流与 DB 持久化）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExternalTranscriptItem {
    User {
        text: String,
    },
    Thought {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        started_at_ms: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ended_at_ms: Option<i64>,
    },
    Text {
        text: String,
    },
    ToolCall {
        tool_call_id: String,
        title: String,
        #[serde(rename = "tool_kind")]
        kind: Option<String>,
        status: String,
        output: Option<String>,
    },
    Notice {
        text: String,
    },
}

/// `list` 与 `wait` 返回的外部 Agent 单条摘要视图。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ExternalAgentItemView {
    pub agent_id: String,
    pub provider: String,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_session_id: Option<String>,
    #[serde(default)]
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 该外部实例是否被用户主动停止（同子 agent 的 `stopped_by_user`：终态，禁止模型自动重试/恢复）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped_by_user: bool,
}

/// 按字符数安全截断外部 Agent 汇报正文至 [`MAX_EXTERNAL_REPORT_CHARS`] 以内（严禁切破 UTF-8）。
pub fn truncate_report(text: &str) -> String {
    if text.chars().count() <= MAX_EXTERNAL_REPORT_CHARS {
        return text.to_string();
    }
    let keep = MAX_EXTERNAL_REPORT_CHARS.saturating_sub(TRUNCATED_SUFFIX.chars().count());
    let end = text
        .char_indices()
        .nth(keep)
        .map_or(text.len(), |(idx, _)| idx);
    format!("{}{TRUNCATED_SUFFIX}", &text[..end])
}
