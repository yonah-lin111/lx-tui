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

/// 构造写工具（`write` / `edit`）自动切换工作目录时注入模型与系统卡片的英文更新文本（不含外层 `<system-update>` 包裹）。
pub fn render_auto_cwd_switch_update(
    from: &Path,
    to: &Path,
    tool_name: &str,
    sandbox: &SandboxSettings,
    startup_workspace: Option<&Path>,
) -> String {
    let xml = crate::chat::prompt::sandbox_context_xml(sandbox, startup_workspace, Some(to));
    let mut lines = vec![format!(
        "Automatically switched the session working directory from \"{}\" to \"{}\" before running `{tool_name}`.",
        from.display(),
        to.display(),
    )];
    if let Some(workspace) = startup_workspace {
        lines.push(format!("Startup workspace root: {}.", workspace.display()));
    }
    lines.push(format!(
        "Relative paths now resolve against \"{}\". File writes are permitted in \"{}\" and no longer permitted in \"{}\" unless switched back.",
        to.display(),
        to.display(),
        from.display(),
    ));
    match sandbox.mode {
        SandboxMode::WorkspaceWrite => {
            lines.push(
                "In workspace-write mode, file edits, file writes, and sandboxed commands follow the active sandbox boundaries below."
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
                "Current sandbox mode is danger-full-access; file writes (write/edit) still require the target path to belong to the active working directory."
                    .to_string(),
            );
        }
    }
    lines.push(String::new());
    lines.push(xml);
    lines.join("\n")
}
