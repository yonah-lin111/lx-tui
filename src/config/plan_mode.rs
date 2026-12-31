//! Plan 模式工具与 MCP 开放策略配置（`~/.lx-t[-dev]/config/plan_mode.json`）。
//!
//! 职责：
//! - 管理 Plan 模式下可选内置只读/协作工具开关（必需核心工具恒开、高危写/Shell 工具硬锁禁止）；
//! - 管理无 shell 只读命令工具 `inspect_command` 允许的程序白名单；
//! - 管理 MCP Server 级与单工具级的三态覆写规则（`default` / `allow` / `deny`）；
//! - 提供 0600 临时文件原子落盘与进程内 RMW 互斥锁。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// Plan 模式必需内置工具（不可关闭，保证 Plan 基本运转与审批闭环）。
pub const PLAN_REQUIRED_BUILTIN_TOOLS: &[&str] =
    &["read", "search", "glob", "bind_plan_docs", "request_build"];

/// Plan 模式可由用户开关的非写类内置工具：`(&str 名称, 默认启用, 英文说明)`。
pub const PLAN_CONFIGURABLE_BUILTIN_TOOLS: &[(&str, bool, &str)] = &[
    ("web_search", true, "Search the web during planning"),
    (
        "inspect_command",
        true,
        "Run structured read-only commands without a shell",
    ),
    ("ask", true, "Ask clarifying questions during planning"),
    ("curr_time", true, "Query current date and time"),
    (
        "spawn_agent",
        true,
        "Spawn read-only explorer subagents (includes agent lifecycle controls)",
    ),
    ("mcp_resources", true, "List and read MCP resources"),
    (
        "change_directory",
        true,
        "Switch session cwd to inspect another worktree or directory (subject to user approval)",
    ),
];

/// Plan 模式硬禁止的高危/写代码工具（服务端与准入闸门双层强制拒绝，页面只读锁定展示）。
pub const PLAN_LOCKED_FORBIDDEN_TOOLS: &[(&str, &str)] = &[
    (
        "exec_command",
        "Arbitrary shell execution is always blocked in Plan mode",
    ),
    (
        "write_stdin",
        "Interactive shell input is always blocked in Plan mode",
    ),
    (
        "edit / write / apply_patch (non-plan files)",
        "Only explicitly bound .md/.txt plan documents may be edited in Plan mode",
    ),
    (
        "hybrid_agent",
        "External writable agent delegation is always blocked in Plan mode",
    ),
    (
        "update_todo",
        "Build execution checklist is disabled in Plan mode",
    ),
    (
        "send_input / resume_agent",
        "Writable subagent continuation is disabled in Plan mode",
    ),
];

/// 不可出现在 `enabled_builtin_tools` 中的硬禁工具精确名集合（校验防御用）。
const FORBIDDEN_BUILTIN_NAMES: &[&str] = &[
    "exec_command",
    "write_stdin",
    "update_todo",
    "update_plan",
    "hybrid_agent",
    "send_input",
    "resume_agent",
    "edit",
    "write",
    "apply_patch",
];

/// `inspect_command` 支持的全部受控只读程序及默认开放状态。
pub const INSPECT_PROGRAMS_CATALOG: &[(&str, bool)] = &[
    ("rg", true),
    ("git", true),
    ("wc", true),
    ("ls", true),
    ("stat", true),
    ("file", true),
    ("diff", true),
    ("find", true),
];

/// MCP 在 Plan 模式下的三态覆写策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanMcpRule {
    /// 跟随内置只读安全策略（`read_only_hint` + 审计白名单 + `index_repository` 条件放行）。
    #[default]
    Default,
    /// 在 Plan 模式放行（仍需遵守 MCP 自身启用状态；参数级安全核验如 Cypher/persistence 仍生效）。
    Allow,
    /// 在 Plan 模式强制禁止（最高优先级）。
    Deny,
}

fn default_enabled_builtin_tools() -> BTreeSet<String> {
    PLAN_CONFIGURABLE_BUILTIN_TOOLS
        .iter()
        .filter(|(_, enabled, _)| *enabled)
        .map(|(name, _, _)| (*name).to_string())
        .collect()
}

fn default_inspect_programs() -> BTreeSet<String> {
    INSPECT_PROGRAMS_CATALOG
        .iter()
        .filter(|(_, enabled)| *enabled)
        .map(|(name, _)| (*name).to_string())
        .collect()
}

/// Plan 模式工具与 MCP 开放配置（持久化至 `config/plan_mode.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanModeConfig {
    /// 启用的可选内置工具集合（仅限 `PLAN_CONFIGURABLE_BUILTIN_TOOLS` 子集）。
    #[serde(default = "default_enabled_builtin_tools")]
    pub enabled_builtin_tools: BTreeSet<String>,
    /// `inspect_command` 允许的只读程序集合（仅限 `INSPECT_PROGRAMS_CATALOG` 子集）。
    #[serde(default = "default_inspect_programs")]
    pub inspect_programs: BTreeSet<String>,
    /// 按 MCP Server 名的三态覆写（`Default` 在归一化时清除以保持文件精简）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_server_rules: BTreeMap<String, PlanMcpRule>,
    /// 按 `<server>/<raw_name>` 键的单工具三态覆写（优先级高于 server 级）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mcp_tool_rules: BTreeMap<String, PlanMcpRule>,
}

impl Default for PlanModeConfig {
    fn default() -> Self {
        Self {
            enabled_builtin_tools: default_enabled_builtin_tools(),
            inspect_programs: default_inspect_programs(),
            mcp_server_rules: BTreeMap::new(),
            mcp_tool_rules: BTreeMap::new(),
        }
    }
}

impl PlanModeConfig {
    /// 清理首尾空白并移除 `PlanMcpRule::Default` 冗余项。
    pub fn normalize(&mut self) {
        self.enabled_builtin_tools = self
            .enabled_builtin_tools
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        self.inspect_programs = self
            .inspect_programs
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        self.mcp_server_rules = self
            .mcp_server_rules
            .iter()
            .filter_map(|(k, &v)| {
                let key = k.trim();
                (!key.is_empty() && v != PlanMcpRule::Default).then(|| (key.to_string(), v))
            })
            .collect();
        self.mcp_tool_rules = self
            .mcp_tool_rules
            .iter()
            .filter_map(|(k, &v)| {
                let key = k.trim();
                (!key.is_empty() && v != PlanMcpRule::Default).then(|| (key.to_string(), v))
            })
            .collect();
    }

    /// 严格校验字段合法性：拒绝硬禁写/Shell 工具、未知内置工具、未知只读程序及非法 MCP 键。
    pub fn validate(&self) -> Result<(), ConfigError> {
        for name in &self.enabled_builtin_tools {
            if FORBIDDEN_BUILTIN_NAMES.contains(&name.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "tool '{name}' is permanently blocked in Plan mode and cannot be enabled"
                )));
            }
            if !PLAN_CONFIGURABLE_BUILTIN_TOOLS
                .iter()
                .any(|(allowed, _, _)| allowed == name)
            {
                return Err(ConfigError::Invalid(format!(
                    "unknown configurable Plan mode tool '{name}'"
                )));
            }
        }
        for prog in &self.inspect_programs {
            if !INSPECT_PROGRAMS_CATALOG
                .iter()
                .any(|(allowed, _)| allowed == prog)
            {
                return Err(ConfigError::Invalid(format!(
                    "unknown inspect_command program '{prog}'"
                )));
            }
        }
        for key in self.mcp_server_rules.keys() {
            if key.is_empty() || key.chars().any(char::is_control) {
                return Err(ConfigError::Invalid(format!(
                    "invalid MCP server rule key '{key}'"
                )));
            }
        }
        for key in self.mcp_tool_rules.keys() {
            let Some((server, tool)) = key.split_once('/') else {
                return Err(ConfigError::Invalid(format!(
                    "invalid MCP tool rule key '{key}' (expected '<server>/<tool>')"
                )));
            };
            if server.trim().is_empty()
                || tool.trim().is_empty()
                || key.chars().any(char::is_control)
            {
                return Err(ConfigError::Invalid(format!(
                    "invalid MCP tool rule key '{key}'"
                )));
            }
        }
        Ok(())
    }

    /// 查询可选内置工具是否在 Plan 模式下开放。
    pub fn is_builtin_enabled(&self, name: &str) -> bool {
        if PLAN_REQUIRED_BUILTIN_TOOLS.contains(&name) {
            return true;
        }
        self.enabled_builtin_tools.contains(name)
    }

    /// 查询某个 `inspect_command` 程序是否在 Plan 模式下开放。
    pub fn is_inspect_program_allowed(&self, program: &str) -> bool {
        self.inspect_programs.contains(program)
    }

    /// 查询单个 MCP 工具的覆写裁决（`None` 表示回落默认只读策略）。
    ///
    /// 优先级：`Tool Deny > Tool Allow > Server Deny > Server Allow > Default`。
    pub fn mcp_rule_for(&self, server: &str, raw_name: &str) -> PlanMcpRule {
        let tool_key = format!("{server}/{raw_name}");
        if let Some(&rule) = self.mcp_tool_rules.get(&tool_key)
            && rule != PlanMcpRule::Default
        {
            return rule;
        }
        if let Some(&rule) = self.mcp_server_rules.get(server)
            && rule != PlanMcpRule::Default
        {
            return rule;
        }
        PlanMcpRule::Default
    }

    /// 查询是否显式命中单工具级 `Allow`（区别于 Server 级 `Allow`）。
    pub fn is_explicit_tool_allow(&self, server: &str, raw_name: &str) -> bool {
        let tool_key = format!("{server}/{raw_name}");
        self.mcp_tool_rules.get(&tool_key) == Some(&PlanMcpRule::Allow)
    }
}

/// 进程内 `config/plan_mode.json` 读写锁。
pub fn plan_mode_config_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// `config/plan_mode.json` 默认路径（`~/.lx-t[-dev]/config/plan_mode.json`）。
pub fn plan_mode_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("plan_mode.json"))
}

/// 载入默认路径的 `config/plan_mode.json`；文件缺失或 HOME 不可用时返回默认配置。
pub fn load_plan_mode() -> Result<PlanModeConfig, ConfigError> {
    let path = match plan_mode_config_path() {
        Ok(path) => path,
        Err(ConfigError::HomeMissing) => return Ok(PlanModeConfig::default()),
        Err(error) => return Err(error),
    };
    load_plan_mode_or_default(&path)
}

/// 从指定路径载入 Plan 模式配置；文件不存在返回 `Ok(None)`。
pub fn load_plan_mode_from(path: &Path) -> Result<Option<PlanModeConfig>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ConfigError::Io(error)),
    };
    let mut config: PlanModeConfig = serde_json::from_str(&text)
        .map_err(|error| ConfigError::Invalid(format!("malformed json: {error}")))?;
    config.normalize();
    config.validate()?;
    Ok(Some(config))
}

/// 从指定路径载入 Plan 模式配置；文件缺失返回默认配置，损坏/非法返回 `Err`。
pub fn load_plan_mode_or_default(path: &Path) -> Result<PlanModeConfig, ConfigError> {
    Ok(load_plan_mode_from(path)?.unwrap_or_default())
}

/// 校验并原子保存 Plan 模式配置到指定路径（0600 临时文件 + 原子替换）。
pub fn save_plan_mode_to(path: &Path, config: &PlanModeConfig) -> Result<(), ConfigError> {
    let mut normalized = config.clone();
    normalized.normalize();
    normalized.validate()?;
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    super::openclaw::write_private_file_atomic(path, &format!("{body}\n"))
}

#[cfg(test)]
mod tests;
