//! `change_directory` 工具的参数解析、目录解析与 D3 分层授权判定。
//!
//! 边界：纯逻辑模块，零 UI/app/event 依赖；`abbreviate_home` 只读环境变量，不执行磁盘 IO。

use std::path::{Path, PathBuf};

use crate::config::sandbox::SandboxMode;
use crate::platform::sandbox::roots::{normalize_path, path_starts_with, paths_equal};

use super::args::Args;
use super::types::{ToolErrorCode, ToolFailure};

/// `change_directory` 工具的已校验参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDirectoryArgs {
    /// 目标目录路径（已去首尾空白且保证非空）。
    pub directory: String,
    /// 可选的切换理由（需要审批时展示给用户）。
    pub reason: Option<String>,
}

/// 严格解析 `change_directory` 参数 JSON（要求非空 `directory`，拒绝未知字段）。
pub fn parse_change_directory_args(
    arguments_json: &str,
) -> Result<ChangeDirectoryArgs, ToolFailure> {
    let args = Args::parse(arguments_json, &["directory", "reason"])?;
    let directory = args.required_str("directory")?.trim().to_string();
    let reason = args
        .optional_str("reason")?
        .map(|text| text.trim().to_string());
    Ok(ChangeDirectoryArgs { directory, reason })
}

/// 把原始目录字符串（支持 `~`、相对路径、绝对路径）解析并规范化为真实存在的目录路径。
pub fn resolve_target_directory(current_cwd: &Path, raw: &str) -> Result<PathBuf, ToolFailure> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(ToolFailure::invalid("directory path cannot be empty"));
    }

    let expanded = match crate::platform::expand_tilde_path(trimmed) {
        Some(Ok(path)) => path,
        Some(Err(())) => {
            return Err(ToolFailure::new(
                ToolErrorCode::PathUnresolvable,
                "home directory unavailable; cannot expand '~'",
            ));
        }
        None => PathBuf::from(trimmed),
    };

    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        if current_cwd.as_os_str().is_empty() || !current_cwd.is_absolute() {
            return Err(ToolFailure::new(
                ToolErrorCode::PathUnresolvable,
                "current working directory is not an absolute path",
            ));
        }
        current_cwd.join(expanded)
    };

    let metadata = std::fs::metadata(&candidate).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => ToolFailure::new(
            ToolErrorCode::NotFound,
            format!("directory does not exist: {}", candidate.display()),
        ),
        std::io::ErrorKind::PermissionDenied => ToolFailure::new(
            ToolErrorCode::PermissionDenied,
            format!("directory is not accessible: {}", candidate.display()),
        ),
        _ => ToolFailure::new(
            ToolErrorCode::Io,
            format!("failed to inspect directory {}: {err}", candidate.display()),
        ),
    })?;

    if !metadata.is_dir() {
        return Err(ToolFailure::invalid(format!(
            "path is not a directory: {}",
            candidate.display()
        )));
    }

    std::fs::canonicalize(&candidate)
        .map(|canonical| normalize_path(&canonical))
        .map_err(|err| {
            ToolFailure::new(
                ToolErrorCode::Io,
                format!("failed to resolve directory {}: {err}", candidate.display()),
            )
        })
}

/// 尽量规范化路径；路径不存在或无法解析时退回规范化后的自身。
pub fn canonical_or_self(path: &Path) -> PathBuf {
    match std::fs::canonicalize(path) {
        Ok(canonical) => normalize_path(&canonical),
        Err(_) => normalize_path(path),
    }
}

/// 按规范化后的平台路径语义判断两个路径是否指向同一位置。
pub fn paths_same(a: &Path, b: &Path) -> bool {
    paths_equal(&canonical_or_self(a), &canonical_or_self(b))
}

/// D3 分层目录切换授权结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CwdAuthorization {
    /// 与当前目录相同，无需切换。
    Unchanged,
    /// 命中内部/白名单/已批准条件，免审批直接放行。
    AutoAllowed,
    /// 外部目录，需要用户审批。
    RequiresApproval,
}

/// D3 目录切换授权判定上下文。
#[derive(Debug, Clone, Copy)]
pub struct CwdAuthContext<'a> {
    pub current_cwd: &'a Path,
    pub startup_cwd: Option<&'a Path>,
    pub sibling_worktrees: &'a [PathBuf],
    pub session_approved_dirs: &'a [PathBuf],
    pub extra_writable_roots: &'a [PathBuf],
    pub sandbox_mode: SandboxMode,
    pub sandbox_allow_all: bool,
}

/// 按 D3 规则判定目标目录是否需要用户审批（统一规范化以防止软链/别名绕过）。
pub fn classify_cwd_target(target: &Path, ctx: &CwdAuthContext<'_>) -> CwdAuthorization {
    let target = canonical_or_self(target);
    let current = canonical_or_self(ctx.current_cwd);
    if paths_equal(&target, &current) {
        return CwdAuthorization::Unchanged;
    }
    if ctx.sandbox_mode == SandboxMode::DangerFullAccess || ctx.sandbox_allow_all {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .startup_cwd
        .is_some_and(|root| path_starts_with(&target, &canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .sibling_worktrees
        .iter()
        .any(|wt| path_starts_with(&target, &canonical_or_self(wt)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .session_approved_dirs
        .iter()
        .any(|dir| path_starts_with(&target, &canonical_or_self(dir)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    if ctx
        .extra_writable_roots
        .iter()
        .any(|root| path_starts_with(&target, &canonical_or_self(root)))
    {
        return CwdAuthorization::AutoAllowed;
    }
    CwdAuthorization::RequiresApproval
}

/// 展示用路径缩写：把 `$HOME` 前缀替换为 `~`（纯函数，无磁盘 IO）。
pub fn abbreviate_home(path: &Path) -> String {
    abbreviate_home_with(path, crate::platform::home_dir().as_deref())
}

fn abbreviate_home_with(path: &Path, home: Option<&Path>) -> String {
    if let Some(home) = home
        && let Ok(relative) = path.strip_prefix(home)
    {
        if relative.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", relative.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests;
