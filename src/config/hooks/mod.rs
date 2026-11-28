//! Agent 运行时 Hook 配置发现、路径解析、读写与哈希信任状态。

pub mod discovery;
pub mod schema;

use std::fmt;
use std::path::{Path, PathBuf};

pub use discovery::{
    AGENT_DEFAULT_MAX_STEPS, AGENT_DEFAULT_TIMEOUT_SEC, AGENT_MAX_STEPS_LIMIT,
    AGENT_MAX_TIMEOUT_SEC, DEFAULT_ADDITIONAL_CONTEXT_LIMIT, DEFAULT_HOOK_TIMEOUT_SEC,
    DiscoveredHook, DiscoveryReport, HookDiscoveryPaths, HookListEntry,
    MAX_MCP_ADDITIONAL_CONTEXT_LIMIT, NormalizedHandlerSpec, PROMPT_DEFAULT_TIMEOUT_SEC,
    PROMPT_MAX_TIMEOUT_SEC, SHORT_EVENT_DEFAULT_TIMEOUT_SEC, SHORT_EVENT_MAX_TIMEOUT_SEC,
    discover_hooks_for_workspace, discover_hooks_from_paths, is_simple_matcher_pattern,
    validate_hooks_file,
};
pub use schema::{
    HookEntryState, HookEventName, HookEventsConfig, HookFailurePolicy, HookHandlerConfig,
    HookSource, HookTrustStatus, HooksFile, HooksStateFile, MatcherGroup, compute_hook_hash,
};

use super::ConfigError;

/// Hook 配置读写与校验错误。
#[derive(Debug)]
pub enum HooksConfigError {
    HomeMissing,
    Io(std::io::Error),
    Invalid(String),
}

impl fmt::Display for HooksConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HomeMissing => write!(formatter, "home directory unavailable"),
            Self::Io(error) => write!(formatter, "io error: {error}"),
            Self::Invalid(message) => write!(formatter, "invalid hooks config: {message}"),
        }
    }
}

impl std::error::Error for HooksConfigError {}

impl From<std::io::Error> for HooksConfigError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ConfigError> for HooksConfigError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::HomeMissing => Self::HomeMissing,
            ConfigError::Io(error) => Self::Io(error),
            ConfigError::Invalid(message) => Self::Invalid(message),
        }
    }
}

/// 用户全局 Hook 配置文件路径：`~/.lx-t[-dev]/config/hooks.json`。
pub fn user_hooks_path() -> Result<PathBuf, HooksConfigError> {
    Ok(super::user_data_root()?.join("config").join("hooks.json"))
}

/// 项目本机 Hook 配置文件路径：`~/.lx-t[-dev]/config/hooks/projects/<scope>.json`。
pub fn project_local_hooks_path(repo_root: &Path) -> Result<PathBuf, HooksConfigError> {
    let scope = crate::platform::path_text::scope_dir_name(repo_root).ok_or_else(|| {
        HooksConfigError::Invalid(format!(
            "cannot derive a scope name from '{}'",
            repo_root.display()
        ))
    })?;
    Ok(super::user_data_root()?
        .join("config")
        .join("hooks")
        .join("projects")
        .join(format!("{scope}.json")))
}

/// 仓库共享 Hook 配置文件路径：`<repo_root>/.lx/hooks.json`。
pub fn repo_hooks_path(repo_root: &Path) -> PathBuf {
    repo_root.join(".lx").join("hooks.json")
}

/// Hook 用户启停与信任状态文件路径：`~/.lx-t[-dev]/config/hooks_state.json`。
pub fn hooks_state_path() -> Result<PathBuf, HooksConfigError> {
    Ok(super::user_data_root()?
        .join("config")
        .join("hooks_state.json"))
}

/// 把工作区路径（含 linked worktree）归位到主 checkout 仓库根；非 git 仓库返回尽力规范化路径。
pub fn resolve_repo_root(workspace_cwd: &Path) -> PathBuf {
    let canonical =
        std::fs::canonicalize(workspace_cwd).unwrap_or_else(|_| workspace_cwd.to_path_buf());
    if let Some(list) = crate::git::list_worktrees(&canonical) {
        return std::fs::canonicalize(&list.repo_root).unwrap_or(list.repo_root);
    }
    canonical
}

/// 读取 `hooks.json`；文件不存在返回 `Ok(None)`，JSON 损坏返回错误。
pub fn load_hooks_file(path: &Path) -> Result<Option<HooksFile>, HooksConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(HooksConfigError::Io(error)),
    };
    parse_hooks_file(&text).map(Some)
}

/// 解析 `hooks.json` 文本。
pub fn parse_hooks_file(text: &str) -> Result<HooksFile, HooksConfigError> {
    serde_json::from_str(text)
        .map_err(|error| HooksConfigError::Invalid(format!("malformed json: {error}")))
}

/// 原子保存 `hooks.json`（创建父目录、收紧目录/文件权限至 0700/0600）。
pub fn save_hooks_file(path: &Path, file: &HooksFile) -> Result<(), HooksConfigError> {
    if let Some(project_root) = &file.project_root
        && !project_root.is_absolute()
    {
        return Err(HooksConfigError::Invalid(
            "project_root must be an absolute path".into(),
        ));
    }
    let body = serde_json::to_string_pretty(file)
        .map_err(|error| HooksConfigError::Invalid(format!("serialize failed: {error}")))?;
    let body = format!("{body}\n");
    write_private_json(path, body.as_bytes())
}

/// 读取 `hooks_state.json`；文件不存在返回空状态，损坏返回错误。
pub fn load_hooks_state(path: &Path) -> Result<HooksStateFile, HooksConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HooksStateFile::default());
        }
        Err(error) => return Err(HooksConfigError::Io(error)),
    };
    serde_json::from_str(&text)
        .map_err(|error| HooksConfigError::Invalid(format!("malformed hooks_state json: {error}")))
}

/// 原子保存 `hooks_state.json`（0600 权限）。
pub fn save_hooks_state(path: &Path, state: &HooksStateFile) -> Result<(), HooksConfigError> {
    let body = serde_json::to_string_pretty(state)
        .map_err(|error| HooksConfigError::Invalid(format!("serialize failed: {error}")))?;
    let body = format!("{body}\n");
    write_private_json(path, body.as_bytes())
}

fn write_private_json(path: &Path, bytes: &[u8]) -> Result<(), HooksConfigError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
        crate::platform::restrict_dir_permissions(parent)?;
    }
    crate::platform::write_file_atomic(path, bytes)?;
    crate::platform::restrict_file_permissions(path)?;
    Ok(())
}

#[cfg(test)]
mod tests;
