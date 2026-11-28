//! Hook 配置模型（`hooks.json` 与 `hooks_state.json`）与规范化 SHA-256 哈希计算。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

/// 全部 14 个 Hook 生命周期事件（PascalCase 对应 `hooks.json` 键名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum HookEventName {
    SessionStart,
    SessionEnd,
    UserPromptSubmit,
    PreToolUse,
    PermissionRequest,
    PostToolUse,
    PreCompact,
    PostCompact,
    SubagentStart,
    SubagentStop,
    Stop,
    Interrupt,
    PreModelRequest,
    PostModelRequest,
}

impl HookEventName {
    /// 全部 14 个事件（按 UI/文档固定展示顺序）。
    pub const ALL: [Self; 14] = [
        Self::SessionStart,
        Self::SessionEnd,
        Self::UserPromptSubmit,
        Self::PreToolUse,
        Self::PermissionRequest,
        Self::PostToolUse,
        Self::PreCompact,
        Self::PostCompact,
        Self::SubagentStart,
        Self::SubagentStop,
        Self::Stop,
        Self::Interrupt,
        Self::PreModelRequest,
        Self::PostModelRequest,
    ];

    /// 9 个支持 `matcher` 过滤的事件；其余 5 个忽略 `matcher` 并产生发现期警告。
    pub const fn supports_matcher(self) -> bool {
        matches!(
            self,
            Self::PreToolUse
                | Self::PermissionRequest
                | Self::PostToolUse
                | Self::PreCompact
                | Self::PostCompact
                | Self::SessionStart
                | Self::SessionEnd
                | Self::SubagentStart
                | Self::SubagentStop
        )
    }

    /// 5 个支持把 `additionalContext` 注入会话上下文的事件。
    pub const fn supports_additional_context(self) -> bool {
        matches!(
            self,
            Self::SessionStart
                | Self::SubagentStart
                | Self::UserPromptSubmit
                | Self::PreToolUse
                | Self::PostToolUse
        )
    }

    /// 是否支持同步阻断/终止控制（`SessionEnd`/`PostCompact`/`Interrupt`/`PostModelRequest` 为纯观测）。
    pub const fn supports_blocking(self) -> bool {
        !matches!(
            self,
            Self::SessionEnd | Self::PostCompact | Self::Interrupt | Self::PostModelRequest
        )
    }

    /// 是否允许 `async: true` 后台执行（`SessionEnd`/`Interrupt` 必须同步短超时完成）。
    pub const fn supports_async(self) -> bool {
        !matches!(self, Self::SessionEnd | Self::Interrupt)
    }

    /// 持久化 key、数据库与日志使用的稳定 `snake_case` 标签。
    pub const fn label(self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::SessionEnd => "session_end",
            Self::UserPromptSubmit => "user_prompt_submit",
            Self::PreToolUse => "pre_tool_use",
            Self::PermissionRequest => "permission_request",
            Self::PostToolUse => "post_tool_use",
            Self::PreCompact => "pre_compact",
            Self::PostCompact => "post_compact",
            Self::SubagentStart => "subagent_start",
            Self::SubagentStop => "subagent_stop",
            Self::Stop => "stop",
            Self::Interrupt => "interrupt",
            Self::PreModelRequest => "pre_model_request",
            Self::PostModelRequest => "post_model_request",
        }
    }

    /// JSON 键名与 TUI/Web 展示使用的 `PascalCase` 名称。
    pub const fn pascal_name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::SessionEnd => "SessionEnd",
            Self::UserPromptSubmit => "UserPromptSubmit",
            Self::PreToolUse => "PreToolUse",
            Self::PermissionRequest => "PermissionRequest",
            Self::PostToolUse => "PostToolUse",
            Self::PreCompact => "PreCompact",
            Self::PostCompact => "PostCompact",
            Self::SubagentStart => "SubagentStart",
            Self::SubagentStop => "SubagentStop",
            Self::Stop => "Stop",
            Self::Interrupt => "Interrupt",
            Self::PreModelRequest => "PreModelRequest",
            Self::PostModelRequest => "PostModelRequest",
        }
    }

    /// 从 `PascalCase` 或 `snake_case` 文本解析事件名。
    pub fn parse_name(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        Self::ALL
            .into_iter()
            .find(|event| event.pascal_name() == trimmed || event.label() == trimmed)
    }
}

/// Hook 配置来源层级（低 → 高叠加）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookSource {
    User,
    ProjectLocal,
    Repo,
}

impl HookSource {
    /// 稳定字符串标识（数据库 `agent_hook_event.source` 与 Web API 共用）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::ProjectLocal => "project_local",
            Self::Repo => "repo",
        }
    }

    /// TUI 展示的英文短标签。
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::ProjectLocal => "project",
            Self::Repo => "repo",
        }
    }
}

/// 仓库 Hook 的信任状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookTrustStatus {
    /// 用户级、项目本机级或哈希已批准的仓库级 Hook。
    Trusted,
    /// 仓库中首次出现、尚未经用户审查批准。
    Untrusted,
    /// 仓库中已修改（当前规范化哈希与已批准哈希不一致）。
    Modified,
}

impl HookTrustStatus {
    /// 稳定字符串标识。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trusted => "trusted",
            Self::Untrusted => "untrusted",
            Self::Modified => "modified",
        }
    }
}

/// `hooks.json` 顶层结构（严格拒绝未知字段）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HooksFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_root: Option<PathBuf>,
    #[serde(default)]
    pub hooks: HookEventsConfig,
}

/// 14 个事件的 `MatcherGroup` 列表。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct HookEventsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_start: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_end: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_prompt_submit: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_tool_use: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_request: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_tool_use: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_compact: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_compact: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagent_start: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagent_stop: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interrupt: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pre_model_request: Vec<MatcherGroup>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub post_model_request: Vec<MatcherGroup>,
}

impl HookEventsConfig {
    /// 获取指定事件的 matcher 组切片。
    pub fn groups_for(&self, event: HookEventName) -> &[MatcherGroup] {
        match event {
            HookEventName::SessionStart => &self.session_start,
            HookEventName::SessionEnd => &self.session_end,
            HookEventName::UserPromptSubmit => &self.user_prompt_submit,
            HookEventName::PreToolUse => &self.pre_tool_use,
            HookEventName::PermissionRequest => &self.permission_request,
            HookEventName::PostToolUse => &self.post_tool_use,
            HookEventName::PreCompact => &self.pre_compact,
            HookEventName::PostCompact => &self.post_compact,
            HookEventName::SubagentStart => &self.subagent_start,
            HookEventName::SubagentStop => &self.subagent_stop,
            HookEventName::Stop => &self.stop,
            HookEventName::Interrupt => &self.interrupt,
            HookEventName::PreModelRequest => &self.pre_model_request,
            HookEventName::PostModelRequest => &self.post_model_request,
        }
    }

    /// 获取指定事件的可变 matcher 组列表。
    pub fn groups_for_mut(&mut self, event: HookEventName) -> &mut Vec<MatcherGroup> {
        match event {
            HookEventName::SessionStart => &mut self.session_start,
            HookEventName::SessionEnd => &mut self.session_end,
            HookEventName::UserPromptSubmit => &mut self.user_prompt_submit,
            HookEventName::PreToolUse => &mut self.pre_tool_use,
            HookEventName::PermissionRequest => &mut self.permission_request,
            HookEventName::PostToolUse => &mut self.post_tool_use,
            HookEventName::PreCompact => &mut self.pre_compact,
            HookEventName::PostCompact => &mut self.post_compact,
            HookEventName::SubagentStart => &mut self.subagent_start,
            HookEventName::SubagentStop => &mut self.subagent_stop,
            HookEventName::Stop => &mut self.stop,
            HookEventName::Interrupt => &mut self.interrupt,
            HookEventName::PreModelRequest => &mut self.pre_model_request,
            HookEventName::PostModelRequest => &mut self.post_model_request,
        }
    }
}

/// 同一 matcher 下的 Hook handler 组。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MatcherGroup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matcher: Option<String>,
    #[serde(default)]
    pub hooks: Vec<HookHandlerConfig>,
}

/// 同步 Hook 执行失败/非零退出时的默认策略。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HookFailurePolicy {
    /// 失败不阻断主流程（fail-open，默认）。
    #[default]
    Continue,
    /// 失败视为阻断/停止（fail-closed，需显式配置且事件/模式支持）。
    Block,
}

/// 单条 Hook handler 配置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HookHandlerConfig {
    Command {
        command: String,
        #[serde(
            default,
            rename = "commandWindows",
            alias = "command_windows",
            skip_serializing_if = "Option::is_none"
        )]
        command_windows: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "async")]
        is_async: bool,
        #[serde(
            default,
            rename = "statusMessage",
            skip_serializing_if = "Option::is_none"
        )]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
        #[serde(
            default,
            rename = "additionalContextLimit",
            skip_serializing_if = "Option::is_none"
        )]
        additional_context_limit: Option<usize>,
    },
    McpTool {
        server: String,
        tool: String,
        #[serde(default)]
        input: Map<String, Value>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "async")]
        is_async: bool,
        #[serde(
            default,
            rename = "statusMessage",
            skip_serializing_if = "Option::is_none"
        )]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
        #[serde(
            default,
            rename = "additionalContextLimit",
            skip_serializing_if = "Option::is_none"
        )]
        additional_context_limit: Option<usize>,
    },
    Prompt {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(
            default,
            rename = "statusMessage",
            skip_serializing_if = "Option::is_none"
        )]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
    },
    Agent {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, rename = "timeout", skip_serializing_if = "Option::is_none")]
        timeout_sec: Option<u64>,
        #[serde(default, rename = "maxSteps", skip_serializing_if = "Option::is_none")]
        max_steps: Option<usize>,
        #[serde(
            default,
            rename = "statusMessage",
            skip_serializing_if = "Option::is_none"
        )]
        status_message: Option<String>,
        #[serde(default, rename = "onFailure", skip_serializing_if = "Option::is_none")]
        on_failure: Option<HookFailurePolicy>,
    },
}

impl HookHandlerConfig {
    /// 稳定类型标识（与数据库 `handler_type` 列一致）。
    pub const fn handler_type_str(&self) -> &'static str {
        match self {
            Self::Command { .. } => "command",
            Self::McpTool { .. } => "mcp_tool",
            Self::Prompt { .. } => "prompt",
            Self::Agent { .. } => "agent",
        }
    }

    /// 是否配置了异步执行。
    pub const fn is_async(&self) -> bool {
        match self {
            Self::Command { is_async, .. } | Self::McpTool { is_async, .. } => *is_async,
            Self::Prompt { .. } | Self::Agent { .. } => false,
        }
    }

    /// 配置的超时秒数（未配置时返回 `None`）。
    pub const fn timeout_sec(&self) -> Option<u64> {
        match self {
            Self::Command { timeout_sec, .. }
            | Self::McpTool { timeout_sec, .. }
            | Self::Prompt { timeout_sec, .. }
            | Self::Agent { timeout_sec, .. } => *timeout_sec,
        }
    }

    /// 展示在 `chat_bar` 的实时状态文案。
    pub fn status_message(&self) -> Option<&str> {
        match self {
            Self::Command { status_message, .. }
            | Self::McpTool { status_message, .. }
            | Self::Prompt { status_message, .. }
            | Self::Agent { status_message, .. } => status_message.as_deref(),
        }
    }

    /// 失败策略（缺省 `Continue`）。
    pub fn on_failure(&self) -> HookFailurePolicy {
        match self {
            Self::Command { on_failure, .. }
            | Self::McpTool { on_failure, .. }
            | Self::Prompt { on_failure, .. }
            | Self::Agent { on_failure, .. } => on_failure.unwrap_or_default(),
        }
    }

    /// TUI/Web 列表展示用的一行目标摘要。
    pub fn summary_text(&self) -> String {
        match self {
            Self::Command { command, .. } => command.trim().to_string(),
            Self::McpTool { server, tool, .. } => format!("{server}/{tool}"),
            Self::Prompt { prompt, .. } | Self::Agent { prompt, .. } => prompt.trim().to_string(),
        }
    }
}

/// 持久化在 `~/.lx-t[-dev]/config/hooks_state.json` 的启停与信任记录。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HooksStateFile {
    #[serde(default)]
    pub hooks: BTreeMap<String, HookEntryState>,
}

/// 单条 Hook 的用户本地状态。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HookEntryState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// 仓库级 Hook 的规范化内容 SHA-256 十六进制摘要。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trusted_hash: Option<String>,
}

/// 计算单条 Hook 的规范化内容 SHA-256 十六进制哈希。
///
/// 对 `event`、`matcher` 与 handler 全部字段做确定性 JSON 规范化序列化后取 SHA-256，
/// 任何关键字段改动（命令、参数、超时、失败策略、matcher 等）都会产生新哈希。
pub fn compute_hook_hash(
    event: HookEventName,
    matcher: Option<&str>,
    handler: &HookHandlerConfig,
) -> String {
    #[derive(Serialize)]
    struct NormalizedIdentity<'a> {
        event: &'static str,
        matcher: Option<&'a str>,
        handler: Value,
    }

    let normalized_matcher = matcher.map(str::trim).filter(|text| !text.is_empty());
    let handler_value = serde_json::to_value(handler)
        .map(canonicalize_json_value)
        .unwrap_or(Value::Null);
    let payload = NormalizedIdentity {
        event: event.pascal_name(),
        matcher: normalized_matcher,
        handler: handler_value,
    };
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let digest = Sha256::digest(bytes);
    hex_lower(&digest)
}

/// 递归对 JSON Object 键按字典序重排，确保跨平台/feature 下序列化字节序列恒定。
fn canonicalize_json_value(value: Value) -> Value {
    match value {
        Value::Array(items) => {
            Value::Array(items.into_iter().map(canonicalize_json_value).collect())
        }
        Value::Object(map) => {
            let sorted: BTreeMap<String, Value> = map
                .into_iter()
                .map(|(key, val)| (key, canonicalize_json_value(val)))
                .collect();
            let mut out = Map::with_capacity(sorted.len());
            for (key, val) in sorted {
                out.insert(key, val);
            }
            Value::Object(out)
        }
        other => other,
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}
