//! 远端 Windows 交互式 Shell 探测与 PowerShell `OSC 9;9` / `OSC 7` 目录上报引导。

use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use russh::client;

use crate::config::remote::RemoteOs;

use super::RemoteConnectError;
use super::client::SshClientHandler;
use super::fs::exec_capture;

/// 探测远端 Windows PowerShell 的单次超时。
const SHELL_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
/// 探测 `where.exe` 输出的最大字节数。
const SHELL_PROBE_MAX_BYTES: usize = 4 * 1024;

/// 远端 Windows 可用壳类型（建连时探测一次，交互 shell 与 `@` 远程扫描共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsShellKind {
    /// PowerShell 7+ (`pwsh`)
    Pwsh,
    /// Windows 内置 PowerShell 5.1 (`powershell.exe`)
    WindowsPowerShell,
    /// 兜底：原生 `request_shell`（通常为 `cmd.exe`）
    Cmd,
}

impl WindowsShellKind {
    /// 返回用于 SSH `exec` 启动的可执行文件名；`Cmd` 无须经 `exec` 包装。
    pub fn executable(self) -> Option<&'static str> {
        match self {
            Self::Pwsh => Some("pwsh"),
            Self::WindowsPowerShell => Some("powershell.exe"),
            Self::Cmd => None,
        }
    }
}

/// 将 PowerShell 脚本文本编码为 UTF-16LE Base64，供 `-EncodedCommand` 参数使用，
/// 完全规避远程 shell 引号与转义解析差异。
pub fn encode_powershell_utf16le(script: &str) -> String {
    let mut bytes = Vec::with_capacity(script.len().saturating_mul(2));
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    BASE64.encode(bytes)
}

/// 构造 Windows 交互式 PowerShell 启动命令：
/// - `-NoLogo -NoExit` 保持干净首屏并进入交互循环；
/// - 保留已有 `$function:prompt`（兼容 Starship / oh-my-posh 等自定义提示符）；
/// - 仅在 `FileSystem` provider 下通过 `[Console]::Write` 发出 `OSC 9;9;<ProviderPath>`
///   与 `OSC 7;file:///<slash-path>`，避免 `HKLM:\` / `Env:` 等非文件系统驱动器污染 `remote_cwd`。
pub fn build_windows_interactive_ps_command(shell: WindowsShellKind) -> Option<String> {
    let exe = shell.executable()?;
    let script = concat!(
        "$__lxPrevPrompt = $function:prompt; ",
        "function global:prompt { ",
        "$loc = Get-Location; ",
        "if ($loc.Provider.Name -eq 'FileSystem') { ",
        "$p = $loc.ProviderPath; ",
        "$e = [char]27; $b = [char]7; ",
        "$u = ($p -replace '\\\\','/') -replace '%','%25'; ",
        "[Console]::Write(\"$e]9;9;$p$b$e]7;file:///$u$b\"); ",
        "}; ",
        "if ($__lxPrevPrompt) { & $__lxPrevPrompt } else { \"PS $($loc.ProviderPath)> \" } ",
        "}"
    );
    let encoded = encode_powershell_utf16le(script);
    Some(format!("{exe} -NoLogo -NoExit -EncodedCommand {encoded}"))
}

/// 在已认证的 SSH Handle 上探测远端 Windows 可用的 PowerShell 可执行文件。
/// 优先 `pwsh`，其次 `powershell.exe`，均不可用或探测失败时安全回退 `WindowsShellKind::Cmd`。
///
/// 必须使用带 `.exe` 后缀的 `where.exe`：若远端默认壳已是 PowerShell，`where` 会解析为
/// `Where-Object` 别名而非系统命令 `where.exe`。
pub async fn probe_windows_shell(handle: &client::Handle<SshClientHandler>) -> WindowsShellKind {
    for (cmd, kind) in [
        ("where.exe pwsh", WindowsShellKind::Pwsh),
        (
            "where.exe powershell.exe",
            WindowsShellKind::WindowsPowerShell,
        ),
    ] {
        if let Ok(output) =
            exec_capture(handle, cmd, SHELL_PROBE_TIMEOUT, SHELL_PROBE_MAX_BYTES).await
            && output.exit_status == Some(0)
            && !output.stdout.trim().is_empty()
        {
            return kind;
        }
    }
    WindowsShellKind::Cmd
}

/// 按远端操作系统打开交互式 PTY 会话通道：
/// - `os == Some(RemoteOs::Windows)`：探测并拉起交互式 PowerShell（`pwsh` → `powershell.exe`），
///   若无 PowerShell 或 `exec` 被拒绝则无损回退原生 `request_shell`（`cmd.exe`）；
/// - Linux / macOS / 未指定：保持原生 `request_shell`，零额外往返。
pub(super) async fn open_interactive_shell(
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    cols: u16,
    rows: u16,
) -> Result<
    (
        russh::Channel<client::Msg>,
        Vec<Vec<u8>>,
        Option<WindowsShellKind>,
    ),
    RemoteConnectError,
> {
    if os == Some(RemoteOs::Windows) {
        let win_shell = probe_windows_shell(handle).await;
        if let Some(cmd) = build_windows_interactive_ps_command(win_shell) {
            let mut channel = open_pty_channel(handle, cols, rows).await?;
            let mut early_output = Vec::new();
            if channel.exec(true, cmd.as_bytes()).await.is_ok()
                && super::client::wait_channel_request_success(
                    &mut channel,
                    "exec",
                    &mut early_output,
                )
                .await
                .is_ok()
            {
                return Ok((channel, early_output, Some(win_shell)));
            }
            let _ = channel.close().await;
        }
        let (channel, early_output) = open_plain_shell(handle, cols, rows).await?;
        return Ok((channel, early_output, Some(WindowsShellKind::Cmd)));
    }

    let (channel, early_output) = open_plain_shell(handle, cols, rows).await?;
    Ok((channel, early_output, None))
}

async fn open_pty_channel(
    handle: &client::Handle<SshClientHandler>,
    cols: u16,
    rows: u16,
) -> Result<russh::Channel<client::Msg>, RemoteConnectError> {
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
    let mut pty_early = Vec::new();
    // 传空 terminal_modes 兼顾 Linux/macOS POSIX sshd 与 Windows ConPTY OpenSSH Server。
    channel
        .request_pty(
            true,
            "xterm-256color",
            u32::from(cols),
            u32::from(rows),
            0,
            0,
            &[],
        )
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
    super::client::wait_channel_request_success(&mut channel, "pty", &mut pty_early).await?;
    Ok(channel)
}

async fn open_plain_shell(
    handle: &client::Handle<SshClientHandler>,
    cols: u16,
    rows: u16,
) -> Result<(russh::Channel<client::Msg>, Vec<Vec<u8>>), RemoteConnectError> {
    let mut channel = open_pty_channel(handle, cols, rows).await?;
    let mut early_output = Vec::new();
    channel
        .request_shell(true)
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
    super::client::wait_channel_request_success(&mut channel, "shell", &mut early_output).await?;
    Ok((channel, early_output))
}
