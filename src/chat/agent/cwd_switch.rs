//! 会话中途切换工作目录（`change_directory` / `/cd`）时的 `<system-update>` 英文提示词构建。

use std::path::Path;

use crate::config::sandbox::{SandboxMode, SandboxSettings};

/// 构造主会话切换工作目录时注入模型的英文更新文本（不含外层 `<system-update>` 包裹）。
pub fn render_cwd_switch_update(
    from: &Path,
    to: &Path,
    sandbox: &SandboxSettings,
    startup_workspace: Option<&Path>,
) -> String {
    let xml = crate::chat::prompt::sandbox_context_xml(sandbox, startup_workspace, Some(to));
    let mut lines = vec![format!(
        "Working directory switched from {} to {}.",
        from.display(),
        to.display(),
    )];
    if let Some(workspace) = startup_workspace {
        lines.push(format!("Startup workspace root: {}.", workspace.display()));
    }
    lines.push(
        "Relative paths in file and command tools now resolve against the new working directory."
            .to_string(),
    );
    match sandbox.mode {
        SandboxMode::WorkspaceWrite => {
            lines.push(
                "In workspace-write mode, file edits, file writes, and sandboxed commands follow the active sandbox boundaries below; the previous directory is no longer writable unless listed in writable_root or switched back."
                    .to_string(),
            );
        }
        SandboxMode::ReadOnly => {
            lines.push(
                "Current sandbox mode is read-only; file writes remain blocked unless switched."
                    .to_string(),
            );
        }
        SandboxMode::DangerFullAccess => {
            lines.push(
                "Current sandbox mode is danger-full-access; file writes (write/edit) still require the target path to be inside the active working directory (switch with change_directory if needed)."
                    .to_string(),
            );
        }
    }
    lines.push(String::new());
    lines.push(xml);
    lines.join("\n")
}

/// 构造 `/move` 跨工作区迁移会话时注入模型的英文更新文本（不含外层 `<system-update>` 包裹）。
pub fn render_session_move_update(
    old_workspace: &Path,
    new_workspace: &Path,
    old_cwd: &Path,
    new_cwd: &Path,
) -> String {
    [
        "The user moved this session to another workspace.".to_string(),
        format!("Previous workspace: {}", old_workspace.display()),
        format!("Current workspace: {}", new_workspace.display()),
        format!("Previous working directory: {}", old_cwd.display()),
        format!("Current working directory: {}", new_cwd.display()),
        "Use the current workspace and working directory for all subsequent file operations, searches, and commands.".to_string(),
    ]
    .join("\n")
}
