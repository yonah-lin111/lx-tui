//! 文件工具沙箱闸门：所有写工具在落盘前调用同一判定。
//!
//! 只读 `ToolContext` 的策略快照，不访问全局状态；策略在 turn 起点冻结。
//! 有效权限由 [`crate::chat::sandbox::permissions::FileSystemPolicy`] 解析
//! （`Deny > Write > Read`，字面路径按组件边界优先）。

use std::path::Path;

use crate::chat::sandbox::FileSystemAccessMode;
use crate::config::sandbox::SandboxMode;
use crate::platform::sandbox::roots;

use super::types::{ToolContext, ToolErrorCode, ToolFailure};

/// 校验多个逻辑目标可写（任一失败即整体拒绝）。
pub(crate) fn ensure_writable(ctx: &ToolContext, targets: &[&Path]) -> Result<(), ToolFailure> {
    if ctx.sandbox.mode == SandboxMode::ReadOnly {
        return Err(read_only());
    }
    for target in targets {
        let resolved = super::path::write_target(target);
        ensure_writable_resolved(ctx, target, &resolved)?;
    }
    Ok(())
}

/// 逻辑路径（父目录规范化、不跟随末段符号链接）与解析后目标双重判定。
pub(crate) fn ensure_writable_resolved(
    ctx: &ToolContext,
    logical: &Path,
    resolved: &Path,
) -> Result<(), ToolFailure> {
    if ctx.sandbox.mode == SandboxMode::ReadOnly {
        return Err(read_only());
    }
    if roots::has_reserved_component(logical) || roots::has_reserved_component(resolved) {
        return Err(outside(logical));
    }
    // D1：所有可写模式（WorkspaceWrite 与 DangerFullAccess）均严格执行单焦点工作区边界；
    // 禁止绕过 change_directory 直接写入嵌套独立 git checkout / worktree 或其他工作区目录。
    if !ctx.cwd.as_os_str().is_empty() && ctx.cwd.is_absolute() {
        for candidate in [logical, resolved] {
            if let super::cwd::WorkspaceWriteCheck::NeedsSwitch {
                suggested_root,
                nested_git_checkout,
            } = super::cwd::check_write_workspace_boundary(&ctx.cwd, candidate)
            {
                return Err(needs_cwd_switch(
                    ctx.sandbox.mode,
                    candidate,
                    &ctx.cwd,
                    &suggested_root,
                    nested_git_checkout,
                ));
            }
        }
    }
    if ctx.sandbox.mode == SandboxMode::DangerFullAccess {
        return ensure_danger_full_access_writable(ctx, logical, resolved);
    }
    let logical_entry =
        roots::canonical_parent_or_ancestor(logical).ok_or_else(|| outside(logical))?;
    ensure_path(ctx, &logical_entry)?;
    let resolved_target = roots::resolve_write_target(resolved).ok_or_else(|| outside(resolved))?;
    if resolved_target != logical_entry {
        ensure_path(ctx, &resolved_target)?;
    }
    Ok(())
}

/// `danger-full-access` 下仍强制「不同工作目录必须先切换 `change_directory` 再写文件」：
/// 只放行当前 `ctx.cwd`、系统临时目录及显式 `Write` 策略条目（同时尊重 `Deny`）。
fn ensure_danger_full_access_writable(
    ctx: &ToolContext,
    logical: &Path,
    resolved: &Path,
) -> Result<(), ToolFailure> {
    let logical_entry = roots::canonical_parent_or_ancestor(logical)
        .ok_or_else(|| outside_cwd(logical, &ctx.cwd))?;
    ensure_danger_path(ctx, &logical_entry)?;
    let resolved_target =
        roots::resolve_write_target(resolved).ok_or_else(|| outside_cwd(resolved, &ctx.cwd))?;
    if resolved_target != logical_entry {
        ensure_danger_path(ctx, &resolved_target)?;
    }
    Ok(())
}

fn ensure_danger_path(ctx: &ToolContext, path: &Path) -> Result<(), ToolFailure> {
    match ctx.sandbox.policy.access_for(path) {
        FileSystemAccessMode::Deny => {
            return Err(ToolFailure::new(
                ToolErrorCode::SandboxDenied,
                format!(
                    "path \"{}\" is denied by the current sandbox policy.",
                    path.display()
                ),
            ));
        }
        FileSystemAccessMode::Write => return Ok(()),
        FileSystemAccessMode::Read => {}
    }
    if !ctx.cwd.as_os_str().is_empty() && ctx.cwd.is_absolute() {
        let allowed_roots = roots::writable_roots(&ctx.cwd, &[]);
        if allowed_roots
            .iter()
            .any(|root| roots::path_starts_with(path, root))
        {
            return Ok(());
        }
    }
    Err(outside_cwd(path, &ctx.cwd))
}

fn ensure_path(ctx: &ToolContext, path: &Path) -> Result<(), ToolFailure> {
    match ctx.sandbox.policy.access_for(path) {
        FileSystemAccessMode::Write => Ok(()),
        FileSystemAccessMode::Deny => Err(ToolFailure::new(
            ToolErrorCode::SandboxDenied,
            format!(
                "path \"{}\" is denied by the current sandbox policy.",
                path.display()
            ),
        )),
        FileSystemAccessMode::Read => match ctx.sandbox.policy.explain(path) {
            // 基准 `(/, Read)` 之外的命中是显式 read carveout / 保护路径。
            Some((_, crate::chat::sandbox::FileSystemPath::Path(entry)))
                if entry != Path::new("/") =>
            {
                Err(ToolFailure::new(
                    ToolErrorCode::SandboxDenied,
                    format!(
                        "path \"{}\" is read-only in the current sandbox policy.",
                        path.display()
                    ),
                ))
            }
            _ => Err(outside(path)),
        },
    }
}

fn read_only() -> ToolFailure {
    ToolFailure::new(
        ToolErrorCode::SandboxDenied,
        "sandbox mode \"read-only\" blocks file writes; switch mode with /permission or ask the user to change it.",
    )
}

fn outside(path: &Path) -> ToolFailure {
    ToolFailure::new(
        ToolErrorCode::SandboxDenied,
        format!(
            "path \"{}\" is outside the writable roots of the current sandbox mode. Call change_directory to switch the working directory before modifying files there.",
            path.display()
        ),
    )
}

fn outside_cwd(path: &Path, cwd: &Path) -> ToolFailure {
    ToolFailure::new(
        ToolErrorCode::SandboxDenied,
        format!(
            "path \"{}\" is outside the current working directory \"{}\". Call change_directory to switch the working directory before modifying files there.",
            path.display(),
            cwd.display()
        ),
    )
}

fn needs_cwd_switch(
    mode: SandboxMode,
    target: &Path,
    cwd: &Path,
    suggested_root: &Path,
    nested_git_checkout: bool,
) -> ToolFailure {
    let message = if nested_git_checkout {
        match mode {
            SandboxMode::DangerFullAccess => format!(
                "path \"{}\" is outside the current working directory checkout \"{}\"; target belongs to nested git checkout \"{}\". Call change_directory to switch to \"{}\" before modifying files there.",
                target.display(),
                cwd.display(),
                suggested_root.display(),
                suggested_root.display(),
            ),
            SandboxMode::WorkspaceWrite | SandboxMode::ReadOnly => format!(
                "path \"{}\" is outside the writable roots of the active checkout \"{}\"; target belongs to nested git checkout \"{}\". Call change_directory to switch to \"{}\" before modifying files there.",
                target.display(),
                cwd.display(),
                suggested_root.display(),
                suggested_root.display(),
            ),
        }
    } else {
        match mode {
            SandboxMode::DangerFullAccess => format!(
                "path \"{}\" is outside the current working directory \"{}\"; target belongs to workspace \"{}\". Call change_directory to switch to \"{}\" before modifying files there.",
                target.display(),
                cwd.display(),
                suggested_root.display(),
                suggested_root.display(),
            ),
            SandboxMode::WorkspaceWrite | SandboxMode::ReadOnly => format!(
                "path \"{}\" is outside the writable roots of the current sandbox mode (active cwd: \"{}\"); target belongs to workspace \"{}\". Call change_directory to switch to \"{}\" before modifying files there.",
                target.display(),
                cwd.display(),
                suggested_root.display(),
                suggested_root.display(),
            ),
        }
    };
    ToolFailure::new(ToolErrorCode::SandboxDenied, message)
}

#[cfg(test)]
mod tests;
