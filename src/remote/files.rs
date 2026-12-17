//! 远端磁盘文件浏览与 64 KiB 只读预览命令层（支持 Windows / macOS / Linux）。
//!
//! 严格遵循防 OOM 原则：
//! - 单层非递归枚举（Windows PowerShell `EnumerateFileSystemInfos` / POSIX `python3 os.scandir` + `/bin/sh` 兜底）；
//! - 按行流式接收，每 `FILES_CHUNK_SIZE (500)` 条或 `40ms` 回投一批；
//! - 读到 `FILES_MAX_DIR_ENTRIES + 1 (10_001)` 条、或超过 `2 MiB` / `8s` 立即中止并关闭 SSH 通道。

use std::ops::ControlFlow;
use std::time::{Duration, Instant};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use russh::client;
use tokio::sync::{mpsc, watch};

use crate::app::files::{
    FILES_CHUNK_SIZE, FILES_MAX_DIR_ENTRIES, FILES_PREVIEW_MAX_BYTES, FILES_SEARCH_MAX_ENTRIES,
    FileEntry, FileEntryKind, FilesError, FilesIoEvent, FilesPath, PathStyle, SearchHit,
};
use crate::config::remote::RemoteOs;

use super::client::SshClientHandler;
use super::fs::{RemoteScanError, exec_capture_bytes, exec_stream_lines, posix_single_quote};
use super::shell::{WindowsShellKind, encode_powershell_utf16le};

/// 单次远端目录列举超时上限（8s）。
pub const REMOTE_FILES_TIMEOUT: Duration = Duration::from_secs(8);
/// 单次远端目录列举 stdout 字节上限（2 MiB）。
pub const REMOTE_FILES_MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
/// 单次远端文件预览超时上限（6s）。
pub const REMOTE_PREVIEW_TIMEOUT: Duration = Duration::from_secs(6);
/// 单次远端有界递归搜索超时上限（3s）。
pub const REMOTE_SEARCH_TIMEOUT: Duration = Duration::from_secs(3);
/// 远端 Base64 预览输出上限（65537 字节 Base64 约 88 KiB，预留 128 KiB）。
const REMOTE_PREVIEW_BASE64_CAP: usize = 128 * 1024;
/// 流式分批最大刷新间隔。
const STREAM_FLUSH_INTERVAL: Duration = Duration::from_millis(40);

/// 远端列目录 TSV 协议解析行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteBrowseLine {
    Root(String),
    Entry(FileEntry),
}

/// 构造 Windows 虚拟盘符根列举命令（`[System.IO.DriveInfo]::GetDrives()`）。
pub fn build_windows_drives_command(shell: WindowsShellKind) -> String {
    let exe = shell.executable().unwrap_or("powershell.exe");
    let script = concat!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;\n",
        "[Console]::Out.WriteLine(\"ROOT`tDRIVES\");\n",
        "foreach ($d in [System.IO.DriveInfo]::GetDrives()) {\n",
        "  if ($d.IsReady) {\n",
        "    [Console]::Out.WriteLine(\"V`t-`t-`t0`t$($d.Name)\");\n",
        "  }\n",
        "}"
    );
    let encoded = encode_powershell_utf16le(script);
    format!("{exe} -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// 构造 Windows 单目录惰性流式列举命令（Base64 传参，零注入风险，多枚举 1 条以检测截断）。
pub fn build_windows_browse_command(
    shell: WindowsShellKind,
    dir: Option<&str>,
    limit: usize,
) -> String {
    let exe = shell.executable().unwrap_or("powershell.exe");
    let root_b64 = BASE64.encode(dir.unwrap_or("").trim().as_bytes());
    let cap = limit.saturating_add(1).max(2);
    let script = format!(
        concat!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;\n",
            "$raw = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{root_b64}')).Trim();\n",
            "if ([string]::IsNullOrEmpty($raw)) {{ $raw = $HOME }};\n",
            "if ($raw -eq '~') {{ $raw = $HOME }} elseif ($raw.StartsWith('~/') -or $raw.StartsWith('~\\')) {{ $raw = Join-Path $HOME $raw.Substring(2) }};\n",
            "if ($raw -match '^[A-Za-z]:$') {{ $raw = $raw + '\\' }};\n",
            "if (-not (Test-Path -LiteralPath $raw -PathType Container)) {{ exit 2 }};\n",
            "$di = [System.IO.DirectoryInfo]::new($raw);\n",
            "$root = $di.FullName.TrimEnd('\\','/');\n",
            "if ($root -match '^[A-Za-z]:$') {{ $root = $root + '\\' }};\n",
            "[Console]::Out.WriteLine(\"ROOT`t$($root -replace '\\\\','/')\");\n",
            "$n = 0; $limit = {cap};\n",
            "try {{\n",
            "  foreach ($it in $di.EnumerateFileSystemInfos()) {{\n",
            "    $attrs = $it.Attributes;\n",
            "    $isDir = (($attrs -band [System.IO.FileAttributes]::Directory) -ne 0);\n",
            "    $isLink = (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -ne 0);\n",
            "    $isHid = if ((($attrs -band [System.IO.FileAttributes]::Hidden) -ne 0) -or $it.Name.StartsWith('.')) {{ '1' }} else {{ '0' }};\n",
            "    $kind = if ($isLink -and $isDir) {{ 'LD' }} elseif ($isLink) {{ 'LF' }} elseif ($isDir) {{ 'D' }} else {{ 'F' }};\n",
            "    $size = if ($isDir) {{ '-' }} else {{ try {{ [string]$it.Length }} catch {{ '-' }} }};\n",
            "    $mt = try {{ [string][DateTimeOffset]::new($it.LastWriteTimeUtc).ToUnixTimeSeconds() }} catch {{ '-' }};\n",
            "    $name = $it.Name.Replace('\\', '\\\\').Replace(\"`t\", '\\t').Replace(\"`r\", '\\r').Replace(\"`n\", '\\n');\n",
            "    [Console]::Out.WriteLine(\"$kind`t$size`t$mt`t$isHid`t$name\");\n",
            "    $n++; if ($n -ge $limit) {{ break }};\n",
            "  }}\n",
            "}} catch [System.UnauthorizedAccessException] {{ exit 13 }} catch {{ exit 1 }}"
        ),
        root_b64 = root_b64,
        cap = cap,
    );
    let encoded = encode_powershell_utf16le(&script);
    format!("{exe} -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// 构造 Linux / macOS 通用单目录流式列举命令（`python3 os.scandir` 优先 + 纯 `/bin/sh` 兜底）。
pub fn build_posix_browse_command(dir: Option<&str>, limit: usize) -> String {
    let escaped_root = posix_single_quote(dir.unwrap_or("").trim());
    let cap = limit.saturating_add(1).max(2);
    let py_script = concat!(
        "import os,sys\n",
        "root=sys.argv[1]; lim=int(sys.argv[2])\n",
        "def esc(s): return s.replace('\\\\','\\\\\\\\').replace('\\t','\\\\t').replace('\\r','\\\\r').replace('\\n','\\\\n')\n",
        "try:\n",
        " it=os.scandir(root)\n",
        "except PermissionError:\n",
        " sys.exit(13)\n",
        "except FileNotFoundError:\n",
        " sys.exit(2)\n",
        "n=0\n",
        "with it:\n",
        " for e in it:\n",
        "  is_link=e.is_symlink()\n",
        "  try: is_dir=e.is_dir(follow_symlinks=True)\n",
        "  except OSError: is_dir=False\n",
        "  kind=('LD' if is_dir else 'LF') if is_link else ('D' if is_dir else 'F')\n",
        "  size='-'; mt='-'\n",
        "  try:\n",
        "   st=e.stat(follow_symlinks=not is_link)\n",
        "   if not is_dir: size=str(st.st_size)\n",
        "   mt=str(int(st.st_mtime))\n",
        "  except OSError: pass\n",
        "  hid='1' if e.name.startswith('.') else '0'\n",
        "  sys.stdout.write(f'{kind}\\t{size}\\t{mt}\\t{hid}\\t{esc(e.name)}\\n')\n",
        "  n+=1\n",
        "  if n%500==0: sys.stdout.flush()\n",
        "  if n>=lim: break\n",
        "sys.stdout.flush()\n"
    );
    let inner = format!(
        concat!(
            "root=$1; lim=$2; ",
            "[ -n \"$root\" ] || root=$HOME; ",
            "case \"$root\" in '~') root=$HOME;; '~/'*) root=\"$HOME/${{root#~/}}\";; esac; ",
            "[ -n \"$root\" ] || root=/; ",
            "[ -e \"$root\" ] || exit 2; ",
            "[ -d \"$root\" ] || exit 2; ",
            "abs=$(cd \"$root\" 2>/dev/null && pwd -P) || exit 13; ",
            "printf 'ROOT\\t%s\\n' \"$abs\"; ",
            "if command -v python3 >/dev/null 2>&1; then ",
            "python3 -c {py} \"$abs\" \"$lim\"; exit $?; ",
            "fi; ",
            "n=0; ",
            "ls -1A \"$abs\" 2>/dev/null | while IFS= read -r name; do ",
            "full=\"$abs/$name\"; ",
            "if [ -L \"$full\" ]; then ",
            "if [ -d \"$full\" ]; then k=LD; else k=LF; fi; ",
            "elif [ -d \"$full\" ]; then k=D; else k=F; fi; ",
            "case \"$name\" in .*) h=1;; *) h=0;; esac; ",
            "printf '%s\\t-\\t-\\t%s\\t%s\\n' \"$k\" \"$h\" \"$name\"; ",
            "n=$((n+1)); [ \"$n\" -ge \"$lim\" ] && break; ",
            "done"
        ),
        py = posix_single_quote(py_script),
    );
    format!(
        "/bin/sh -c {} _ {} {}",
        posix_single_quote(&inner),
        escaped_root,
        cap
    )
}

/// 构造 Windows 远端文件 64 KiB Base64 预览命令（多读 1 字节以判定是否截断）。
pub fn build_windows_preview_command(
    shell: WindowsShellKind,
    path: &str,
    max_bytes: usize,
) -> String {
    let exe = shell.executable().unwrap_or("powershell.exe");
    let path_b64 = BASE64.encode(path.as_bytes());
    let read_cap = max_bytes.saturating_add(1);
    let script = format!(
        concat!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;\n",
            "$p = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{path_b64}'));\n",
            "if (-not (Test-Path -LiteralPath $p -PathType Leaf)) {{ exit 2 }};\n",
            "$buf = New-Object byte[] {read_cap}; $total = 0;\n",
            "try {{\n",
            "  $fs = [System.IO.File]::OpenRead($p);\n",
            "  try {{\n",
            "    while ($total -lt $buf.Length) {{\n",
            "      $read = $fs.Read($buf, $total, $buf.Length - $total);\n",
            "      if ($read -le 0) {{ break }}\n",
            "      $total += $read;\n",
            "    }}\n",
            "  }} finally {{ $fs.Dispose() }}\n",
            "}} catch [System.UnauthorizedAccessException] {{ exit 13 }} catch {{ exit 1 }}\n",
            "if ($total -gt 0) {{\n",
            "  [Console]::Out.Write([Convert]::ToBase64String($buf, 0, $total));\n",
            "}}"
        ),
        path_b64 = path_b64,
        read_cap = read_cap,
    );
    let encoded = encode_powershell_utf16le(&script);
    format!("{exe} -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// 构造 POSIX 远端文件 64 KiB 原始字节预览命令（兼容 macOS BSD `head` 与 Linux GNU `head`）。
pub fn build_posix_preview_command(path: &str, max_bytes: usize) -> String {
    let read_cap = max_bytes.saturating_add(1);
    let inner = "p=$1; cap=$2; [ -f \"$p\" ] || exit 2; [ -r \"$p\" ] || exit 13; head -c \"$cap\" -- \"$p\"";
    format!(
        "/bin/sh -c {} _ {} {}",
        posix_single_quote(inner),
        posix_single_quote(path),
        read_cap
    )
}

/// 反转义 TSV 文件名字段中的 `\\` / `\t` / `\r` / `\n`。
fn unescape_tsv_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('n') => out.push('\n'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// 解析远端列目录单行 TSV 输出。
pub fn parse_remote_browse_line(line: &str) -> Option<RemoteBrowseLine> {
    let line = line.trim_end_matches('\r');
    if line.is_empty() {
        return None;
    }
    if let Some(root) = line.strip_prefix("ROOT\t") {
        let root = root.trim();
        if root.is_empty() {
            return None;
        }
        return Some(RemoteBrowseLine::Root(root.to_string()));
    }
    let mut parts = line.splitn(5, '\t');
    let kind_raw = parts.next()?;
    let size_raw = parts.next()?;
    let mtime_raw = parts.next()?;
    let hidden_raw = parts.next()?;
    let name_raw = parts.next()?;
    let name = unescape_tsv_name(name_raw);
    if name.is_empty() {
        return None;
    }
    let kind = match kind_raw {
        "V" => FileEntryKind::Drive,
        "D" => FileEntryKind::Directory,
        "LD" => FileEntryKind::SymlinkDir,
        "F" => FileEntryKind::File,
        "LF" => FileEntryKind::SymlinkFile,
        _ => return None,
    };
    let size = if size_raw == "-" {
        None
    } else {
        size_raw.parse::<u64>().ok()
    };
    let modified_secs = if mtime_raw == "-" {
        None
    } else {
        mtime_raw.parse::<i64>().ok()
    };
    let is_hidden = hidden_raw == "1";
    Some(RemoteBrowseLine::Entry(FileEntry {
        name,
        kind,
        size,
        modified_secs,
        is_hidden,
        is_dummy: false,
    }))
}

/// 通过已存活 SSH Handle 流式读取远端单目录，按批回投 `FilesIoEvent` 到主循环。
pub async fn stream_remote_dir(
    ticket: u64,
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    windows_shell: Option<WindowsShellKind>,
    dir: Option<&FilesPath>,
    cancel: watch::Receiver<bool>,
    tx: &mpsc::UnboundedSender<FilesIoEvent>,
) {
    let is_windows = os == Some(RemoteOs::Windows) || windows_shell.is_some();
    let style = if is_windows {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };
    let command = if is_windows {
        let shell = windows_shell.unwrap_or(WindowsShellKind::WindowsPowerShell);
        match dir {
            Some(FilesPath::WindowsDrives) => build_windows_drives_command(shell),
            other => {
                let native = other.and_then(FilesPath::as_native_str);
                build_windows_browse_command(shell, native.as_deref(), FILES_MAX_DIR_ENTRIES)
            }
        }
    } else {
        let native = dir.and_then(FilesPath::as_native_str);
        build_posix_browse_command(native.as_deref(), FILES_MAX_DIR_ENTRIES)
    };

    let mut resolved_dir: Option<FilesPath> = dir.cloned();
    let mut batch: Vec<FileEntry> = Vec::with_capacity(FILES_CHUNK_SIZE);
    let mut total_emitted = 0usize;
    let mut truncated_entries = false;
    let mut last_flush = Instant::now();

    let result = exec_stream_lines(
        handle,
        &command,
        REMOTE_FILES_TIMEOUT,
        REMOTE_FILES_MAX_OUTPUT_BYTES,
        cancel,
        |line| {
            let Some(parsed) = parse_remote_browse_line(line) else {
                return ControlFlow::Continue(());
            };
            match parsed {
                RemoteBrowseLine::Root(raw_root) => {
                    if let Some(fp) = FilesPath::parse(&raw_root, style) {
                        resolved_dir = Some(fp.clone());
                        let _ = tx.send(FilesIoEvent::Resolved { ticket, dir: fp });
                    }
                }
                RemoteBrowseLine::Entry(entry) => {
                    if total_emitted >= FILES_MAX_DIR_ENTRIES {
                        truncated_entries = true;
                        return ControlFlow::Break(());
                    }
                    batch.push(entry);
                    total_emitted += 1;
                    if batch.len() >= FILES_CHUNK_SIZE
                        || last_flush.elapsed() >= STREAM_FLUSH_INTERVAL
                    {
                        let entries = std::mem::take(&mut batch);
                        let _ = tx.send(FilesIoEvent::Part { ticket, entries });
                        last_flush = Instant::now();
                    }
                }
            }
            ControlFlow::Continue(())
        },
    )
    .await;

    if !batch.is_empty() {
        let _ = tx.send(FilesIoEvent::Part {
            ticket,
            entries: batch,
        });
    }

    match result {
        Ok(summary) => {
            if summary.cancelled {
                return;
            }
            if !summary.stopped_early && !summary.truncated_bytes {
                match summary.exit_status {
                    Some(2) => {
                        let p = dir.map(FilesPath::display).unwrap_or_default();
                        let _ = tx.send(FilesIoEvent::Fail {
                            ticket,
                            error: FilesError::NotFound(p),
                        });
                        return;
                    }
                    Some(13) => {
                        let p = dir.map(FilesPath::display).unwrap_or_default();
                        let _ = tx.send(FilesIoEvent::Fail {
                            ticket,
                            error: FilesError::PermissionDenied(p),
                        });
                        return;
                    }
                    Some(code) if code != 0 && resolved_dir.is_none() => {
                        let detail = if summary.stderr.trim().is_empty() {
                            format!("remote command exited with status {code}")
                        } else {
                            summary.stderr.trim().to_string()
                        };
                        let _ = tx.send(FilesIoEvent::Fail {
                            ticket,
                            error: FilesError::Other(detail),
                        });
                        return;
                    }
                    _ => {}
                }
            }
            let final_dir = resolved_dir.unwrap_or_else(|| {
                if is_windows {
                    FilesPath::WindowsDrives
                } else {
                    FilesPath::Posix("/".to_string())
                }
            });
            let _ = tx.send(FilesIoEvent::Done {
                ticket,
                resolved_dir: final_dir,
                truncated: truncated_entries || summary.truncated_bytes,
            });
        }
        Err(RemoteScanError::Timeout) => {
            let _ = tx.send(FilesIoEvent::Fail {
                ticket,
                error: FilesError::Timeout,
            });
        }
        Err(RemoteScanError::Disconnected) => {
            let _ = tx.send(FilesIoEvent::Fail {
                ticket,
                error: FilesError::RemoteDisconnected(String::new()),
            });
        }
        Err(RemoteScanError::NotFound) => {
            let p = dir.map(FilesPath::display).unwrap_or_default();
            let _ = tx.send(FilesIoEvent::Fail {
                ticket,
                error: FilesError::NotFound(p),
            });
        }
        Err(RemoteScanError::Failed(msg)) => {
            let _ = tx.send(FilesIoEvent::Fail {
                ticket,
                error: FilesError::Other(msg),
            });
        }
    }
}

/// 读取远端文件前 `64 KiB + 1` 字节用于只读预览。
pub async fn read_remote_file_preview(
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    windows_shell: Option<WindowsShellKind>,
    path: &FilesPath,
    cancel: watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    let Some(native) = path.as_native_str() else {
        return Err("cannot preview virtual root".to_string());
    };
    let is_windows = os == Some(RemoteOs::Windows) || windows_shell.is_some();
    if is_windows {
        let shell = windows_shell.unwrap_or(WindowsShellKind::WindowsPowerShell);
        let cmd = build_windows_preview_command(shell, &native, FILES_PREVIEW_MAX_BYTES);
        let out = exec_capture_bytes(
            handle,
            &cmd,
            REMOTE_PREVIEW_TIMEOUT,
            REMOTE_PREVIEW_BASE64_CAP,
            cancel,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        if out.exit_status == Some(2) {
            return Err(format!("File not found: {}", path.display()));
        }
        if out.exit_status == Some(13) {
            return Err(format!("Permission denied: {}", path.display()));
        }
        let cleaned: String = String::from_utf8_lossy(&out.stdout)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        if out.exit_status.is_some_and(|code| code != 0) && cleaned.is_empty() {
            let detail = out.stderr.trim();
            return Err(if detail.is_empty() {
                format!(
                    "remote preview exited with status {}",
                    out.exit_status.unwrap_or(1)
                )
            } else {
                detail.to_string()
            });
        }
        if cleaned.is_empty() {
            return Ok(Vec::new());
        }
        BASE64
            .decode(cleaned)
            .map_err(|e| format!("failed to decode remote preview payload: {e}"))
    } else {
        let cmd = build_posix_preview_command(&native, FILES_PREVIEW_MAX_BYTES);
        let out = exec_capture_bytes(
            handle,
            &cmd,
            REMOTE_PREVIEW_TIMEOUT,
            FILES_PREVIEW_MAX_BYTES + 1,
            cancel,
        )
        .await
        .map_err(|e| format!("{e:?}"))?;
        match out.exit_status {
            Some(2) => Err(format!("File not found: {}", path.display())),
            Some(13) => Err(format!("Permission denied: {}", path.display())),
            Some(code) if code != 0 => {
                let detail = out.stderr.trim();
                Err(if detail.is_empty() {
                    format!("remote preview exited with status {code}")
                } else {
                    detail.to_string()
                })
            }
            _ => Ok(out.stdout),
        }
    }
}

/// 构造 Windows 有界子目录 BFS 搜索命令（深度 ≤ `max_depth`，上限 `limit + 1`）。
pub fn build_windows_recursive_search_command(
    shell: WindowsShellKind,
    root: &str,
    max_depth: u8,
    limit: usize,
    include_hidden: bool,
) -> String {
    let exe = shell.executable().unwrap_or("powershell.exe");
    let root_b64 = BASE64.encode(root.trim().as_bytes());
    let depth = max_depth.max(1);
    let cap = limit.saturating_add(1).max(2);
    let inc_hid = if include_hidden { "$true" } else { "$false" };
    let script = format!(
        concat!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8;\n",
            "$raw = [System.Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{root_b64}')).Trim();\n",
            "if ($raw -match '^[A-Za-z]:$') {{ $raw = $raw + '\\' }};\n",
            "if (-not (Test-Path -LiteralPath $raw -PathType Container)) {{ exit 2 }};\n",
            "$di = [System.IO.DirectoryInfo]::new($raw);\n",
            "$rootFull = $di.FullName.TrimEnd('\\','/');\n",
            "if ($rootFull -match '^[A-Za-z]:$') {{ $rootFull = $rootFull + '\\' }};\n",
            "[Console]::Out.WriteLine(\"ROOT`t$($rootFull -replace '\\\\','/')\");\n",
            "$q = [System.Collections.Generic.Queue[object]]::new();\n",
            "$q.Enqueue(@($rootFull, '', 0));\n",
            "$n = 0; $lim = {cap}; $maxD = {depth}; $incHid = {inc_hid};\n",
            "while ($q.Count -gt 0 -and $n -lt $lim) {{\n",
            "  $cur = $q.Dequeue(); $dir = $cur[0]; $rel = $cur[1]; $d = [int]$cur[2];\n",
            "  try {{\n",
            "    foreach ($it in [System.IO.DirectoryInfo]::new($dir).EnumerateFileSystemInfos()) {{\n",
            "      if ($n -ge $lim) {{ break }};\n",
            "      $attrs = $it.Attributes;\n",
            "      $isDir = (($attrs -band [System.IO.FileAttributes]::Directory) -ne 0);\n",
            "      $isLink = (($attrs -band [System.IO.FileAttributes]::ReparsePoint) -ne 0);\n",
            "      $isHid = ((($attrs -band [System.IO.FileAttributes]::Hidden) -ne 0) -or $it.Name.StartsWith('.'));\n",
            "      if (-not $incHid -and $isHid) {{ continue }};\n",
            "      $p = if ($rel) {{ \"$rel/$($it.Name)\" }} else {{ $it.Name }};\n",
            "      $kind = if ($isLink -and $isDir) {{ 'LD' }} elseif ($isLink) {{ 'LF' }} elseif ($isDir) {{ 'D' }} else {{ 'F' }};\n",
            "      $size = if ($isDir) {{ '-' }} else {{ try {{ [string]$it.Length }} catch {{ '-' }} }};\n",
            "      $h = if ($isHid) {{ '1' }} else {{ '0' }};\n",
            "      $esc = $p.Replace('\\', '\\\\').Replace(\"`t\", '\\t').Replace(\"`r\", '\\r').Replace(\"`n\", '\\n');\n",
            "      [Console]::Out.WriteLine(\"$kind`t$size`t-`t$h`t$esc\");\n",
            "      $n++;\n",
            "      if ($isDir -and -not $isLink -and ($d + 1 -lt $maxD)) {{ $q.Enqueue(@($it.FullName, $p, $d + 1)) }};\n",
            "    }}\n",
            "  }} catch {{ continue }};\n",
            "}}"
        ),
        root_b64 = root_b64,
        cap = cap,
        depth = depth,
        inc_hid = inc_hid,
    );
    let encoded = encode_powershell_utf16le(&script);
    format!("{exe} -NoProfile -NonInteractive -EncodedCommand {encoded}")
}

/// 构造 POSIX 有界子目录 BFS 搜索命令（`python3 os.scandir` BFS 优先 + `find -maxdepth` 兜底）。
pub fn build_posix_recursive_search_command(
    root: &str,
    max_depth: u8,
    limit: usize,
    include_hidden: bool,
) -> String {
    let escaped_root = posix_single_quote(root.trim());
    let depth = max_depth.max(1);
    let cap = limit.saturating_add(1).max(2);
    let hid_flag = if include_hidden { "1" } else { "0" };
    let py_script = concat!(
        "import os,sys\n",
        "from collections import deque\n",
        "root=sys.argv[1]; max_d=int(sys.argv[2]); lim=int(sys.argv[3]); inc_h=(sys.argv[4]=='1')\n",
        "def esc(s): return s.replace('\\\\','\\\\\\\\').replace('\\t','\\\\t').replace('\\r','\\\\r').replace('\\n','\\\\n')\n",
        "q=deque([(root,'',0)]); n=0\n",
        "while q and n<lim:\n",
        " dpath,rel,d=q.popleft()\n",
        " try: it=os.scandir(dpath)\n",
        " except OSError: continue\n",
        " with it:\n",
        "  for e in it:\n",
        "   if n>=lim: break\n",
        "   p=f'{rel}/{e.name}' if rel else e.name\n",
        "   hid=p.startswith('.') or '/.' in p\n",
        "   if not inc_h and hid: continue\n",
        "   is_link=e.is_symlink()\n",
        "   try: is_dir=e.is_dir(follow_symlinks=True)\n",
        "   except OSError: is_dir=False\n",
        "   kind=('LD' if is_dir else 'LF') if is_link else ('D' if is_dir else 'F')\n",
        "   size='-'\n",
        "   if not is_dir:\n",
        "    try: size=str(e.stat(follow_symlinks=True).st_size)\n",
        "    except OSError: pass\n",
        "   sys.stdout.write(f'{kind}\\t{size}\\t-\\t{\"1\" if hid else \"0\"}\\t{esc(p)}\\n')\n",
        "   n+=1\n",
        "   if n%200==0: sys.stdout.flush()\n",
        "   if is_dir and not is_link and d+1<max_d: q.append((e.path,p,d+1))\n",
        "sys.stdout.flush()\n"
    );
    let inner = format!(
        concat!(
            "root=$1; maxd=$2; lim=$3; inch=$4; ",
            "[ -d \"$root\" ] || exit 2; ",
            "abs=$(cd \"$root\" 2>/dev/null && pwd -P) || exit 13; ",
            "printf 'ROOT\\t%s\\n' \"$abs\"; ",
            "if command -v python3 >/dev/null 2>&1; then ",
            "python3 -c {py} \"$abs\" \"$maxd\" \"$lim\" \"$inch\"; exit $?; ",
            "fi; ",
            "find \"$abs\" -mindepth 1 -maxdepth \"$maxd\" 2>/dev/null | while IFS= read -r full; do ",
            "rel=\"${{full#$abs/}}\"; ",
            "case \"$rel\" in .*|*/.*) hid=1;; *) hid=0;; esac; ",
            "[ \"$inch\" = 0 ] && [ \"$hid\" = 1 ] && continue; ",
            "if [ -L \"$full\" ]; then if [ -d \"$full\" ]; then k=LD; else k=LF; fi; elif [ -d \"$full\" ]; then k=D; else k=F; fi; ",
            "printf '%s\\t-\\t-\\t%s\\t%s\\n' \"$k\" \"$hid\" \"$rel\"; ",
            "done | head -n \"$lim\""
        ),
        py = posix_single_quote(py_script),
    );
    format!(
        "/bin/sh -c {} _ {} {} {} {}",
        posix_single_quote(&inner),
        escaped_root,
        depth,
        cap,
        hid_flag
    )
}

/// 远端路径直达单层搜索（支持 `~`、绝对路径、盘符路径）。
pub async fn stream_remote_path_search(
    ticket: u64,
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    windows_shell: Option<WindowsShellKind>,
    raw_dir: &str,
    cancel: watch::Receiver<bool>,
    tx: &mpsc::UnboundedSender<FilesIoEvent>,
) {
    let is_windows = os == Some(RemoteOs::Windows) || windows_shell.is_some();
    let style = if is_windows {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };
    let command = if is_windows {
        let shell = windows_shell.unwrap_or(WindowsShellKind::WindowsPowerShell);
        build_windows_browse_command(shell, Some(raw_dir), FILES_SEARCH_MAX_ENTRIES)
    } else {
        build_posix_browse_command(Some(raw_dir), FILES_SEARCH_MAX_ENTRIES)
    };
    stream_remote_search_common(ticket, handle, &command, style, raw_dir, cancel, tx).await;
}

/// 远端有界子目录 BFS 搜索。
#[allow(clippy::too_many_arguments)]
pub async fn stream_remote_recursive_search(
    ticket: u64,
    handle: &client::Handle<SshClientHandler>,
    os: Option<RemoteOs>,
    windows_shell: Option<WindowsShellKind>,
    root: &FilesPath,
    max_depth: u8,
    include_hidden: bool,
    cancel: watch::Receiver<bool>,
    tx: &mpsc::UnboundedSender<FilesIoEvent>,
) {
    let Some(native) = root.as_native_str() else {
        let _ = tx.send(FilesIoEvent::SearchDone {
            ticket,
            resolved_dir: Some(root.clone()),
            truncated: false,
        });
        return;
    };
    let is_windows = os == Some(RemoteOs::Windows) || windows_shell.is_some();
    let style = if is_windows {
        PathStyle::Windows
    } else {
        PathStyle::Posix
    };
    let command = if is_windows {
        let shell = windows_shell.unwrap_or(WindowsShellKind::WindowsPowerShell);
        build_windows_recursive_search_command(
            shell,
            &native,
            max_depth,
            FILES_SEARCH_MAX_ENTRIES,
            include_hidden,
        )
    } else {
        build_posix_recursive_search_command(
            &native,
            max_depth,
            FILES_SEARCH_MAX_ENTRIES,
            include_hidden,
        )
    };
    let target_label = root.display();
    stream_remote_search_common(ticket, handle, &command, style, &target_label, cancel, tx).await;
}

/// 将远端搜索命令的非零退出码映射为可读错误；已解析出 ROOT 前缀的普通截断/提前停止不算失败。
fn remote_search_exit_error(
    exit_status: Option<u32>,
    has_resolved_dir: bool,
    target_label: &str,
    stderr: &str,
) -> Option<String> {
    match exit_status {
        Some(2) => Some(format!("Path not found: {target_label}")),
        Some(13) => Some(format!("Permission denied: {target_label}")),
        Some(code) if code != 0 && !has_resolved_dir => {
            let detail = stderr.trim();
            Some(if detail.is_empty() {
                format!("remote search exited with status {code}")
            } else {
                detail.to_string()
            })
        }
        _ => None,
    }
}

async fn stream_remote_search_common(
    ticket: u64,
    handle: &client::Handle<SshClientHandler>,
    command: &str,
    style: PathStyle,
    target_label: &str,
    cancel: watch::Receiver<bool>,
    tx: &mpsc::UnboundedSender<FilesIoEvent>,
) {
    let mut resolved_dir: Option<FilesPath> = None;
    let mut batch: Vec<SearchHit> = Vec::with_capacity(200);
    let mut total = 0usize;
    let mut truncated = false;
    let mut last_flush = Instant::now();

    let result = exec_stream_lines(
        handle,
        command,
        REMOTE_SEARCH_TIMEOUT,
        REMOTE_FILES_MAX_OUTPUT_BYTES,
        cancel,
        |line| {
            let Some(parsed) = parse_remote_browse_line(line) else {
                return ControlFlow::Continue(());
            };
            match parsed {
                RemoteBrowseLine::Root(raw_root) => {
                    resolved_dir = FilesPath::parse(&raw_root, style);
                }
                RemoteBrowseLine::Entry(entry) => {
                    if total >= FILES_SEARCH_MAX_ENTRIES {
                        truncated = true;
                        return ControlFlow::Break(());
                    }
                    let base = resolved_dir.as_ref();
                    let full_path = base
                        .map(|b| b.join(&entry.name))
                        .unwrap_or_else(|| FilesPath::Posix(entry.name.clone()));
                    let leaf_name = entry
                        .name
                        .rsplit('/')
                        .next()
                        .unwrap_or(&entry.name)
                        .to_string();
                    batch.push(SearchHit {
                        rel_path: entry.name,
                        full_path,
                        name: leaf_name,
                        kind: entry.kind,
                        size: entry.size,
                        is_hidden: entry.is_hidden,
                    });
                    total += 1;
                    if batch.len() >= 200 || last_flush.elapsed() >= STREAM_FLUSH_INTERVAL {
                        let _ = tx.send(FilesIoEvent::SearchPart {
                            ticket,
                            hits: std::mem::take(&mut batch),
                        });
                        last_flush = Instant::now();
                    }
                }
            }
            ControlFlow::Continue(())
        },
    )
    .await;

    if !batch.is_empty() {
        let _ = tx.send(FilesIoEvent::SearchPart {
            ticket,
            hits: batch,
        });
    }

    match result {
        Ok(summary) if summary.cancelled => {}
        Ok(summary) => {
            if !summary.stopped_early
                && !summary.truncated_bytes
                && let Some(error) = remote_search_exit_error(
                    summary.exit_status,
                    resolved_dir.is_some(),
                    target_label,
                    &summary.stderr,
                )
            {
                let _ = tx.send(FilesIoEvent::SearchFail { ticket, error });
                return;
            }
            let _ = tx.send(FilesIoEvent::SearchDone {
                ticket,
                resolved_dir,
                truncated: truncated || summary.truncated_bytes,
            });
        }
        Err(err) => {
            let _ = tx.send(FilesIoEvent::SearchFail {
                ticket,
                error: format!("{err:?}"),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_ps(cmd: &str) -> String {
        let b64 = cmd
            .rsplit("-EncodedCommand ")
            .next()
            .expect("encoded command");
        let bytes = BASE64.decode(b64).expect("base64");
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect();
        String::from_utf16(&units).expect("utf16")
    }

    #[test]
    fn windows_browse_command_encodes_tricky_path_safely() {
        let tricky = "D:\\my dir\\$(whoami); 'x'";
        let cmd = build_windows_browse_command(WindowsShellKind::Pwsh, Some(tricky), 10_000);
        assert!(cmd.starts_with("pwsh -NoProfile -NonInteractive -EncodedCommand "));
        let script = decode_ps(&cmd);
        assert!(script.contains(&BASE64.encode(tricky.as_bytes())));
        assert!(!script.contains(tricky));
        assert!(script.contains("EnumerateFileSystemInfos()"));
        assert!(script.contains("$limit = 10001"));
    }

    #[test]
    fn windows_drives_command_emits_root_drives() {
        let cmd = build_windows_drives_command(WindowsShellKind::WindowsPowerShell);
        let script = decode_ps(&cmd);
        assert!(script.contains("ROOT`tDRIVES"));
        assert!(script.contains("DriveInfo]::GetDrives()"));
    }

    #[test]
    fn posix_browse_command_quotes_tricky_path_and_has_fallback() {
        let cmd = build_posix_browse_command(Some("/tmp/a'b/$(id)"), 10_000);
        assert!(cmd.contains("'/tmp/a'\\''b/$(id)'"));
        assert!(cmd.contains("python3"));
        assert!(cmd.contains("os.scandir"));
        assert!(cmd.contains("ls -1A"));
        assert!(cmd.contains("10001"));
    }

    #[test]
    fn parse_remote_browse_line_handles_root_entries_and_escapes() {
        assert_eq!(
            parse_remote_browse_line("ROOT\t/Users/yonah"),
            Some(RemoteBrowseLine::Root("/Users/yonah".into()))
        );
        assert_eq!(
            parse_remote_browse_line("ROOT\tDRIVES\r"),
            Some(RemoteBrowseLine::Root("DRIVES".into()))
        );
        let entry = match parse_remote_browse_line("F\t2048\t1700000000\t1\t.env\\tlocal\\\\1") {
            Some(RemoteBrowseLine::Entry(e)) => e,
            other => panic!("expected entry, got {other:?}"),
        };
        assert_eq!(entry.kind, FileEntryKind::File);
        assert_eq!(entry.size, Some(2048));
        assert_eq!(entry.modified_secs, Some(1_700_000_000));
        assert!(entry.is_hidden);
        assert_eq!(entry.name, ".env\tlocal\\1");

        let drive = match parse_remote_browse_line("V\t-\t-\t0\tC:\\") {
            Some(RemoteBrowseLine::Entry(e)) => e,
            other => panic!("expected drive, got {other:?}"),
        };
        assert_eq!(drive.kind, FileEntryKind::Drive);
        assert_eq!(drive.name, "C:\\");
    }

    #[test]
    fn windows_preview_reads_full_cap_and_maps_permission_errors() {
        let cmd = build_windows_preview_command(
            WindowsShellKind::WindowsPowerShell,
            "C:\\folder\\a.txt",
            65_536,
        );
        let script = decode_ps(&cmd);
        assert!(script.contains("while ($total -lt $buf.Length)"));
        assert!(script.contains("UnauthorizedAccessException"));
        assert!(script.contains("exit 13"));
    }

    #[test]
    fn posix_recursive_search_follows_symlink_dirs_and_filters_hidden_fallback() {
        let cmd = build_posix_recursive_search_command("/tmp", 4, 2_000, false);
        assert!(cmd.contains("follow_symlinks=True"));
        assert!(cmd.contains("case \"$rel\" in .*|*/.*) hid=1"));
        assert!(cmd.contains("done | head -n \"$lim\""));
    }

    #[test]
    fn remote_search_exit_error_surfaces_not_found_permission_and_generic_failure() {
        assert_eq!(
            remote_search_exit_error(Some(2), false, "/missing", ""),
            Some("Path not found: /missing".to_string())
        );
        assert_eq!(
            remote_search_exit_error(Some(13), false, "/root", ""),
            Some("Permission denied: /root".to_string())
        );
        assert_eq!(
            remote_search_exit_error(Some(1), false, "/x", "boom"),
            Some("boom".to_string())
        );
        assert_eq!(remote_search_exit_error(Some(1), true, "/x", "err"), None);
        assert_eq!(remote_search_exit_error(None, false, "/x", ""), None);
    }
}
