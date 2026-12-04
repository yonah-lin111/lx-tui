//! 外部 ACP Coding Agent 适配器注册表与本机可用性探测。
//!
//! 覆盖左侧栏全部 4 个外部 Agent：`opencode`（原生 ACP）、`codex`（`codex-acp`）、
//! `claude`（`claude-agent-acp`）与 `agy`（原生 ACP）；新增其他 ACP Agent 时仅需向
//! [`EXTERNAL_AGENT_SPECS`] 追加静态条目。

use std::path::PathBuf;

use crate::detect::AgentKind;

use super::AcpModelOption;

/// 外部 ACP Agent 静态规格。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalAgentSpec {
    /// 稳定 ID（工具参数、DB `provider`、引用语法 `@[refer-external](<id>)` 共用）。
    pub id: &'static str,
    /// 面向用户的英文展示名。
    pub display_name: &'static str,
    /// 一句话英文能力说明（用于 `@` 面板副行与工具描述）。
    pub description: &'static str,
    /// 对应 `detect::AgentKind`，用于检测 CLI 本体是否在 PATH。
    pub detect_kind: AgentKind,
    /// 启动 ACP 服务器的 PATH 可执行文件候选名（优先命中第一个）。
    pub acp_launch_names: &'static [&'static str],
    /// 启动 ACP 服务器的固定参数。
    pub acp_args: &'static [&'static str],
    /// 若需额外 ACP 适配器，给出对应 npm 包名；原生 ACP 为 `None`。
    pub adapter_package: Option<&'static str>,
    /// 是否原生支持 ACP `session/load` 恢复历史会话。
    pub supports_load_session: bool,
}

/// 已注册的外部 ACP Agent 列表（覆盖左侧栏全部 4 个外部 Agent）。
pub const EXTERNAL_AGENT_SPECS: &[ExternalAgentSpec] = &[
    ExternalAgentSpec {
        id: "opencode",
        display_name: "OpenCode",
        description: "OpenCode coding agent via native ACP",
        detect_kind: AgentKind::OpenCode,
        acp_launch_names: &["opencode", "opencode2", "open-code"],
        acp_args: &["acp"],
        adapter_package: None,
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "codex",
        display_name: "Codex",
        description: "OpenAI Codex coding agent via codex-acp",
        detect_kind: AgentKind::Codex,
        acp_launch_names: &["codex-acp"],
        acp_args: &[],
        adapter_package: Some("@agentclientprotocol/codex-acp"),
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "claude",
        display_name: "Claude Code",
        description: "Anthropic Claude Code via claude-agent-acp",
        detect_kind: AgentKind::Claude,
        acp_launch_names: &["claude-agent-acp"],
        acp_args: &[],
        adapter_package: Some("@agentclientprotocol/claude-agent-acp"),
        supports_load_session: true,
    },
    ExternalAgentSpec {
        id: "agy",
        display_name: "Antigravity",
        description: "Google Antigravity CLI via native ACP",
        detect_kind: AgentKind::Antigravity,
        acp_launch_names: &["agy", "antigravity", "antigravity-cli"],
        acp_args: &["acp"],
        adapter_package: None,
        supports_load_session: true,
    },
];

/// 本机探测后的外部 Agent 目录条目（纯数据，供 `LxMention` 与工具描述共用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentCatalogEntry {
    pub id: String,
    pub display_name: String,
    pub description: String,
    /// ACP 启动命令是否已在本地 PATH 就绪（不隐式走 `npx -y`）。
    pub installed: bool,
    /// 对应 Agent CLI 本体是否在本地 PATH 安装。
    pub cli_installed: bool,
    /// 是否需要独立 ACP 适配器（如 `codex-acp`、`claude-agent-acp`）。
    pub requires_adapter: bool,
    pub command: Option<String>,
    pub binary_path: Option<PathBuf>,
    /// 生效默认模型：优先 lx 侧 `hybrid.json` 覆盖，其次外部 Agent 自身配置/状态默认模型。
    pub default_model: Option<String>,
    /// 是否已在 lx 侧 `config/hybrid.json` 持久化过默认模型（用于区分初次选择与日常复用）。
    pub has_configured_default: bool,
    /// 后台探测缓存的可用模型列表（如 `opencode models` 输出）。
    pub available_models: Vec<AcpModelOption>,
    /// 按模型 ID（`provider/model`）缓存的可选思考等级列表（如 `opencode.json` 的 `variants`）。
    pub model_variants: std::collections::BTreeMap<String, Vec<String>>,
}

/// 按 ID（ASCII 大小写不敏感）查找静态规格。
pub fn find_spec(id: &str) -> Option<&'static ExternalAgentSpec> {
    let key = id.trim();
    if key.is_empty() {
        return None;
    }
    EXTERNAL_AGENT_SPECS
        .iter()
        .find(|spec| spec.id.eq_ignore_ascii_case(key))
}

/// 探测当前环境中已注册外部 Agent 的可用性。
pub fn discover_catalog() -> Vec<ExternalAgentCatalogEntry> {
    discover_catalog_with(crate::platform::find_executable)
}

/// 纯函数探测骨架（便于单测注入 mock PATH 查找回调）。
pub fn discover_catalog_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, PathBuf)>,
) -> Vec<ExternalAgentCatalogEntry> {
    EXTERNAL_AGENT_SPECS
        .iter()
        .map(|spec| {
            let cli_installed = find(crate::detect::launch_names(spec.detect_kind)).is_some();
            let found = find(spec.acp_launch_names);
            ExternalAgentCatalogEntry {
                id: spec.id.to_string(),
                display_name: spec.display_name.to_string(),
                description: spec.description.to_string(),
                installed: found.is_some(),
                cli_installed,
                requires_adapter: spec.adapter_package.is_some(),
                command: found.as_ref().map(|(cmd, _)| cmd.clone()),
                binary_path: found.map(|(_, path)| path),
                default_model: None,
                has_configured_default: false,
                available_models: Vec::new(),
                model_variants: std::collections::BTreeMap::new(),
            }
        })
        .collect()
}
