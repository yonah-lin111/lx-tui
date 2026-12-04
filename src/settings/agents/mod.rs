//! Web Settings `Agents` 页后端管理：本机状态探测、远端新版异步检测与可取消后台安装/更新任务。

pub mod detect;
pub mod jobs;
pub mod remote;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

pub use crate::platform::AgentInstallTarget as InstallTargetId;
pub use jobs::{AgentJobManager, JobStartError};

/// 卡片级外部 Agent 标识（与左侧栏 4 个外部 Agent 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ManagedAgentId {
    OpenCode,
    Codex,
    Claude,
    Agy,
}

impl ManagedAgentId {
    pub const ALL: [Self; 4] = [Self::OpenCode, Self::Codex, Self::Claude, Self::Agy];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Agy => "agy",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Agy => "Antigravity",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode coding CLI with built-in ACP server.",
            Self::Codex => "OpenAI Codex CLI; Hybrid delegation uses official codex-acp adapter.",
            Self::Claude => {
                "Anthropic Claude Code CLI; Hybrid delegation uses official claude-agent-acp adapter."
            }
            Self::Agy => "Google Antigravity CLI with built-in ACP server.",
        }
    }

    pub const fn cli_target(self) -> InstallTargetId {
        match self {
            Self::OpenCode => InstallTargetId::OpenCode,
            Self::Codex => InstallTargetId::Codex,
            Self::Claude => InstallTargetId::Claude,
            Self::Agy => InstallTargetId::Agy,
        }
    }

    pub const fn adapter_target(self) -> Option<InstallTargetId> {
        match self {
            Self::OpenCode | Self::Agy => None,
            Self::Codex => Some(InstallTargetId::CodexAcp),
            Self::Claude => Some(InstallTargetId::ClaudeAgentAcp),
        }
    }

    pub const fn acp_mode(self) -> &'static str {
        if self.adapter_target().is_some() {
            "adapter"
        } else {
            "native"
        }
    }

    pub const fn acp_type_label(self) -> &'static str {
        match self {
            Self::OpenCode => "Built-in ACP (opencode acp)",
            Self::Codex => "External ACP Adapter (codex-acp)",
            Self::Claude => "External ACP Adapter (claude-agent-acp)",
            Self::Agy => "Built-in ACP (agy acp)",
        }
    }

    pub const fn acp_type_detail(self) -> &'static str {
        match self {
            Self::OpenCode => "Native ACP server bundled in OpenCode CLI; no extra adapter needed.",
            Self::Codex => {
                "Connects via @agentclientprotocol/codex-acp over stdio ACP; requires Codex CLI and codex-acp."
            }
            Self::Claude => {
                "Connects via @agentclientprotocol/claude-agent-acp over stdio ACP; requires Claude Code CLI and claude-agent-acp."
            }
            Self::Agy => "Native ACP server bundled in Antigravity CLI; no extra adapter needed.",
        }
    }
}

/// 支持的安装/更新动作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentActionKind {
    Install,
    Update,
}

impl AgentActionKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Update => "update",
        }
    }
}

/// 单张 Agent 卡片视图（含 CLI 与可选 Hybrid ACP 适配器行）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCardView {
    pub id: &'static str,
    pub display_name: &'static str,
    pub description: &'static str,
    pub acp_mode: &'static str,
    pub acp_type_label: &'static str,
    pub acp_type_detail: &'static str,
    pub hybrid_ready: bool,
    pub cli: ComponentStatusView,
    pub adapter: Option<ComponentStatusView>,
}

/// 单个可管理组件（CLI 本体或 ACP 适配器）的本机与远端状态视图。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComponentStatusView {
    pub target_id: &'static str,
    pub label: &'static str,
    pub installed: bool,
    pub command: Option<String>,
    pub binary_path: Option<String>,
    pub install_source: Option<&'static str>,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub remote_status: &'static str,
    pub remote_error: Option<String>,
    pub install_command: String,
    pub update_command: String,
    pub active_job_id: Option<String>,
}

/// 后台安装/更新任务轮询视图。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentJobView {
    pub id: String,
    pub target_id: &'static str,
    pub action: &'static str,
    pub command_display: String,
    pub status: &'static str,
    pub exit_code: Option<i32>,
    pub error: Option<String>,
    pub log_lines: Vec<String>,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub elapsed_ms: i64,
}
