//! 复用存活 SSH 会话的 `exec` 通道执行受控命令与远端目录扫描（支持 Windows / Linux / macOS）。

use std::collections::HashSet;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use russh::{ChannelMsg, client};

use crate::config::remote::RemoteOs;
use crate::terminal::normalize_remote_cwd;

use super::client::SshClientHandler;
use super::shell::{WindowsShellKind, encode_powershell_utf16le};

/// 单次远端目录扫描超时。
pub const REMOTE_SCAN_TIMEOUT: Duration = Duration::from_secs(5);
/// 单次远端目录扫描返回的条目硬上限。
pub const REMOTE_SCAN_LIMIT: usize = 2_000;
/// 单次远端目录扫描原始 stdout 字节上限（1 MiB）。
pub const REMOTE_SCAN_MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// stderr 捕获上限（仅用于失败诊断）。
const REMOTE_EXEC_STDERR_CAP: usize = 16 * 1024;

/// 远端 `exec` 通道捕获输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteExecOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_status: Option<u32>,
    pub truncated: bool,
}

/// 远端目录扫描条目（`path` 已统一为 `/` 分隔并包含挂载前缀）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteScanEntry {
    pub path: String,
    pub is_directory: bool,
}

/// 远端目录扫描结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteScanResult {
    pub resolved_root: String,
    pub entries: Vec<RemoteScanEntry>,
    pub truncated: bool,
}

/// 远端命令/扫描失败分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteScanError {
    Timeout,
    NotFound,
    Disconnected,
    Failed(String),
}

/// 确保超时或任务被 `abort()` 时仍向远端发送 `CHANNEL_CLOSE`，避免滞留会话通道耗尽 `MaxSessions`。
struct CloseChannelOnDrop(Option<russh::ChannelWriteHalf<client::Msg>>);

impl CloseChannelOnDrop {
    async fn close_now(&mut self) {
        if let Some(write_half) = self.0.take() {
            let _ = write_half.close().await;
        }
    }
}

impl Drop for CloseChannelOnDrop {
    fn drop(&mut self) {
        if let Some(write_half) = self.0.take() {
            tokio::spawn(async move {
                let _ = write_half.close().await;
            });
        }
    }
}

/// 在已认证的 SSH Handle 上新开独立 `exec` 通道执行命令并受控捕获 stdout/stderr。
/// 通道在退出、超时或取消后均会发送 `CHANNEL_CLOSE`，绝不干扰同一连接上的交互式终端通道。
pub(crate) async fn exec_capture(
    handle: &client::Handle<SshClientHandler>,
    command: &str,
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<RemoteExecOutput, RemoteScanError> {
    tokio::time::timeout(timeout, async {
        let channel = handle
            .channel_open_session()
            .await
            .map_err(map_channel_error)?;
        channel
            .exec(true, command.as_bytes())
            .await
            .map_err(map_channel_error)?;
        let (mut read_half, write_half) = channel.split();
        let mut close_guard = CloseChannelOnDrop(Some(write_half));

        let mut stdout_bytes = Vec::new();
        let mut stderr_bytes = Vec::new();
        let mut exit_status = None;
        let mut truncated = false;

        while let Some(msg) = read_half.wait().await {
            match msg {
                ChannelMsg::Failure => {
                    close_guard.close_now().await;
                    return Err(RemoteScanError::Failed(
                        "remote exec request rejected".to_string(),
                    ));
                }
                ChannelMsg::Data { data } => {
                    let remaining = max_stdout_bytes.saturating_sub(stdout_bytes.len());
                    if data.len() > remaining {
                        stdout_bytes.extend_from_slice(&data[..remaining]);
                        truncated = true;
                        break;
                    }
                    stdout_bytes.extend_from_slice(&data);
                }
                ChannelMsg::ExtendedData { data, .. } => {
                    let remaining = REMOTE_EXEC_STDERR_CAP.saturating_sub(stderr_bytes.len());
                    if remaining > 0 {
                        let take = data.len().min(remaining);
                        stderr_bytes.extend_from_slice(&data[..take]);
                    }
                }
                ChannelMsg::ExitStatus {
                    exit_status: status,
                } => {
                    exit_status = Some(status);
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }

        close_guard.close_now().await;
        Ok(RemoteExecOutput {
            stdout: String::from_utf8_lossy(&stdout_bytes).into_owned(),
            stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
            exit_status,
            truncated,
        })
    })
    .await
    .map_err(|_| RemoteScanError::Timeout)?
}

fn map_channel_error(error: russh::Error) -> RemoteScanError {
    match error {
        russh::Error::Disconnect | russh::Error::IO(_) => RemoteScanError::Disconnected,
        other => RemoteScanError::Failed(other.to_string()),
    }
}

/// 根据目标远端目录特征选择扫描深度：
/// - 盘符根（`C:/`、`D:/`）或 POSIX 根（`/`）：`depth = 1`；
/// - 未知目录（回退远端家目录）、钻入补扫或典型家目录：`depth = 2`；
/// - 普通项目/子目录：`depth = 3`。
pub fn choose_remote_scan_depth(base_dir: Option<&str>, is_drilldown: bool) -> u8 {
    let Some(dir) = base_dir.map(str::trim).filter(|d| !d.is_empty()) else {
        return 2;
    };
    if is_remote_filesystem_root(dir) {
        return 1;
    }
    if is_drilldown || is_likely_home_dir(dir) {
        return 2;
    }
    3
}

/// 路径是否为文件系统根目录（`/` 或 `C:/`）。
pub fn is_remote_filesystem_root(dir: &str) -> bool {
    let normalized = dir.trim().replace('\\', "/");
    if normalized == "/" {
        return true;
    }
    let bytes = normalized.as_bytes();
    (bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        || (bytes.len() == 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'/')
}

/// 路径是否形如远端用户主目录（`C:/Users/<name>`、`/Users/<name>`、`/home/<name>`、`/root`）。
pub fn is_likely_home_dir(dir: &str) -> bool {
    let Some(norm) = normalize_remote_cwd(dir) else {
        return false;
    };
    if norm == "/root" {
        return true;
    }
    if let Some(rest) = norm.strip_prefix("/Users/") {
        return !rest.is_empty() && !rest.contains('/');
    }
    if let Some(rest) = norm.strip_prefix("/home/") {
        return !rest.is_empty() && !rest.contains('/');
    }
    let bytes = norm.as_bytes();
    if bytes.len() > 9
        && bytes[0].is_ascii_alphabetic()
        && norm[1..9].eq_ignore_ascii_case(":/Users/")
    {
        let rest = &norm[9..];
        return !rest.is_empty() && !rest.contains('/');
    }
    false
}

/// 构造 Windows PowerShell 受限深度 BFS 目录列举命令。
///
/// 路径参数经 UTF-8 Base64 传入并在脚本内解码，彻底杜绝引号/空格/`$()`/分号注入；
/// skip 列表全部采用单引号字面量，防止 `"$RECYCLE.BIN"` 变量展开失效。
pub fn build_windows_list_command(
    shell: WindowsShellKind,
    base_dir: Option<&str>,
    max_depth: u8,
    limit: usize,
) -> String {
    let exe = shell.executable().unwrap_or("powershell.exe");
    let root_b64 = BASE64.encode(base_dir.unwrap_or("").trim().as_bytes());
    let depth = max_depth.max(1);
    let cap = limit.max(1);

    let script = format!(
        concat!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;\n",
            "$raw = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{root_b64}')).Trim();\n",
            "if ([string]::IsNullOrEmpty($raw)) {{ $raw = $HOME }};\n",
            "if ($raw -match '^[A-Za-z]:$') {{ $raw = $raw + '\\' }};\n",
            "if (-not (Test-Path -LiteralPath $raw -PathType Container)) {{ exit 2 }};\n",
            "$rootItem = Get-Item -LiteralPath $raw -Force -ErrorAction Stop;\n",
            "$rootFull = $rootItem.FullName.TrimEnd('\\','/');\n",
            "if ($rootFull -match '^[A-Za-z]:$') {{ $rootFull = $rootFull + '\\' }};\n",
            "$rootNorm = $rootFull -replace '\\\\','/';\n",
            "[Console]::Out.WriteLine(\"ROOT`t$rootNorm\");\n",
            "$skip = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase);\n",
            "foreach ($s in @('.git','node_modules','target','dist','build','coverage','.next','.nuxt','AppData','$RECYCLE.BIN','System Volume Information','.cargo','.rustup','.cache','.npm','.pnpm-store','Windows')) {{ $null = $skip.Add($s) }};\n",
            "$q = [System.Collections.Generic.Queue[object]]::new();\n",
            "$q.Enqueue(@($rootFull, '', 0));\n",
            "$count = 0; $limit = {cap}; $maxDepth = {depth};\n",
            "while ($q.Count -gt 0 -and $count -lt $limit) {{\n",
            "  $cur = $q.Dequeue(); $dir = $cur[0]; $rel = $cur[1]; $d = [int]$cur[2];\n",
            "  try {{\n",
            "    $items = [System.IO.DirectoryInfo]::new($dir).EnumerateFileSystemInfos();\n",
            "    foreach ($it in $items) {{\n",
            "      if ($count -ge $limit) {{ break }};\n",
            "      $attrs = $it.Attributes;\n",
            "      if (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) {{ continue }};\n",
            "      $name = $it.Name;\n",
            "      if ($name.StartsWith('.') -or $skip.Contains($name)) {{ continue }};\n",
            "      $p = if ($rel) {{ \"$rel/$name\" }} else {{ $name }};\n",
            "      if (($attrs -band [System.IO.FileAttributes]::Directory) -ne 0) {{\n",
            "        [Console]::Out.WriteLine(\"D`t$p\"); $count++;\n",
            "        if ($d + 1 -lt $maxDepth) {{ $q.Enqueue(@($it.FullName, $p, $d + 1)) }};\n",
            "      }} else {{\n",
            "        [Console]::Out.WriteLine(\"F`t$p\"); $count++;\n",
            "      }}\n",
            "    }}\n",
            "  }} catch {{ continue }};\n",
            "}}"
        ),
        root_b64 = root_b64,
        cap = cap,
        depth = depth,
    );
    let encoded = encode_powershell_utf16le(&script);
    format!("{exe} -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// POSIX 单引号安全转义（将 `'` 替换为 `'\''` 并包裹在 `'...'` 中）。
pub fn posix_single_quote(value: &str) -> String {
    let mut quoted = String::with_capacity(value.len() + 2);
    quoted.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            quoted.push_str("'\\''");
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('\'');
    quoted
}

/// 构造 Linux / macOS 通用 `/bin/sh` + `find` 受限深度目录列举命令（兼容 BSD 与 GNU `find`）。
pub fn build_posix_list_command(base_dir: Option<&str>, max_depth: u8, limit: usize) -> String {
    let escaped_root = posix_single_quote(base_dir.unwrap_or("").trim());
    let depth = max_depth.max(1);
    let cap = limit.max(1);
    let inner = concat!(
        "root=$1; ",
        "[ -n \"$root\" ] || root=$HOME; ",
        "[ -n \"$root\" ] || root=/; ",
        "[ -d \"$root\" ] || exit 2; ",
        "abs=$(cd \"$root\" 2>/dev/null && pwd -P) || exit 2; ",
        "printf 'ROOT\\t%s\\n' \"$abs\"; ",
        "find -H \"$abs\" -mindepth 1 -maxdepth \"$2\" ",
        "\\( -type d \\( -name '.*' -o -name node_modules -o -name target -o -name dist -o -name build -o -name coverage -o -name .next -o -name .nuxt -o -name .cargo -o -name .rustup -o -name .cache \\) -prune \\) ",
        "-o \\( -type d -exec printf 'D\\t%s\\n' {} + \\) ",
        "-o \\( -type f -exec printf 'F\\t%s\\n' {} + \\) 2>/dev/null | head -n \"$3\""
    );
    format!(
        "/bin/sh -c {} _ {} {} {}",
        posix_single_quote(inner),
        escaped_root,
        depth,
        cap
    )
}

/// 解析远端列举命令输出的 `ROOT\t...` 与 `D\t...` / `F\t...` TSV 行，归一化并按 `mount_prefix` 挂载。
pub fn parse_remote_scan_output(
    stdout: &str,
    mount_prefix: &str,
    truncated_io: bool,
) -> Result<RemoteScanResult, RemoteScanError> {
    let mut lines = stdout.lines();
    let Some(first_line) = lines.next().map(|l| l.trim_end_matches('\r')) else {
        return Err(RemoteScanError::Failed(
            "empty remote directory output".to_string(),
        ));
    };
    let Some(raw_root) = first_line.strip_prefix("ROOT\t") else {
        return Err(RemoteScanError::Failed(
            "missing ROOT header in remote directory output".to_string(),
        ));
    };
    let resolved_root =
        normalize_remote_cwd(raw_root).unwrap_or_else(|| raw_root.trim().replace('\\', "/"));
    let mount = normalize_mount_prefix(mount_prefix);

    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    let mut truncated = truncated_io;

    let remaining_lines: Vec<&str> = lines.collect();
    let last_idx = remaining_lines.len().saturating_sub(1);
    let incomplete_tail = truncated_io && !stdout.ends_with('\n');
    for (idx, raw_line) in remaining_lines.into_iter().enumerate() {
        if incomplete_tail && idx == last_idx {
            continue;
        }
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let Some((kind, raw_path)) = line.split_once('\t') else {
            continue;
        };
        let is_directory = match kind {
            "D" => true,
            "F" => false,
            _ => continue,
        };
        let Some(rel) = strip_root_to_relative(raw_path, &resolved_root) else {
            continue;
        };
        if entries.len() >= REMOTE_SCAN_LIMIT {
            truncated = true;
            break;
        }
        let full_path = if mount.is_empty() {
            rel
        } else {
            format!("{mount}{rel}")
        };
        if seen.insert(full_path.clone()) {
            entries.push(RemoteScanEntry {
                path: full_path,
                is_directory,
            });
        }
    }

    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(RemoteScanResult {
        resolved_root,
        entries,
        truncated,
    })
}

fn normalize_mount_prefix(mount_prefix: &str) -> String {
    let replaced = mount_prefix.trim().replace('\\', "/");
    if replaced.is_empty() {
        return String::new();
    }
    if replaced == "/" {
        return "/".to_string();
    }
    let trimmed = replaced.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".to_string()
    } else {
        format!("{trimmed}/")
    }
}

fn strip_root_to_relative(raw_path: &str, resolved_root: &str) -> Option<String> {
    let mut path = raw_path.trim().replace('\\', "/");
    // 兼容 `find` 在 `/` 根下可能产出的 `//Users/...` 前缀。
    while path.starts_with("//") {
        path.remove(0);
    }
    let rel = if resolved_root == "/" {
        path.strip_prefix('/').unwrap_or(&path)
    } else if let Some(stripped) = path.strip_prefix(resolved_root)
        && (stripped.is_empty() || stripped.starts_with('/'))
    {
        stripped.trim_start_matches('/')
    } else {
        path.trim_start_matches('/')
    };
    let clean = rel.trim_matches('/');
    if clean.is_empty() {
        None
    } else {
        Some(clean.to_string())
    }
}

/// 通过存活 SSH Handle 扫描远端目录（自动按 OS 选择 PowerShell 或 POSIX `find`）。
pub async fn scan_remote_dir(
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    windows_shell: Option<WindowsShellKind>,
    base_dir: Option<&str>,
    mount_prefix: &str,
    max_depth: u8,
) -> Result<RemoteScanResult, RemoteScanError> {
    if base_dir.map(str::trim).is_none_or(str::is_empty) && !mount_prefix.is_empty() {
        return Err(RemoteScanError::Failed(
            "cannot scan relative mount prefix without resolved base directory".to_string(),
        ));
    }
    let is_windows = os == Some(RemoteOs::Windows) || windows_shell.is_some();
    let command = if is_windows {
        let shell = match windows_shell {
            Some(WindowsShellKind::Cmd) | None => WindowsShellKind::WindowsPowerShell,
            Some(other) => other,
        };
        build_windows_list_command(shell, base_dir, max_depth, REMOTE_SCAN_LIMIT)
    } else {
        build_posix_list_command(base_dir, max_depth, REMOTE_SCAN_LIMIT)
    };

    let output = exec_capture(
        handle,
        &command,
        REMOTE_SCAN_TIMEOUT,
        REMOTE_SCAN_MAX_OUTPUT_BYTES,
    )
    .await?;

    if output.exit_status == Some(2) {
        return Err(RemoteScanError::NotFound);
    }
    if output.exit_status.is_some_and(|code| code != 0) && output.stdout.trim().is_empty() {
        let detail = output.stderr.trim();
        return Err(RemoteScanError::Failed(if detail.is_empty() {
            format!(
                "remote scan exited with status {}",
                output.exit_status.unwrap_or(1)
            )
        } else {
            detail.to_string()
        }));
    }

    parse_remote_scan_output(&output.stdout, mount_prefix, output.truncated)
}
