//! PTY 会话：spawn 子进程、读写与尺寸同步；每个窗格一个会话。

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::tiling::PaneId;

/// 标记当前 shell 运行在 lx-tui 窗格终端内：无参数执行 `lx` 时进入独立单窗口模式，
/// 避免在工作区窗格里再套一层工作区 TUI。
pub const LX_TUI_PANE_ENV: &str = "LX_TUI_PANE";
/// 外层 lx-tui 注入的同源可执行文件路径：窗格内执行 `lx` 直接复用，避免被其他 worktree 源码触发重编。
pub const LX_TUI_HOST_EXE_ENV: &str = "LX_TUI_HOST_EXE";
/// 外层 lx-tui 注入的数据库路径：仅在嵌套窗格（`LX_TUI_PANE=1`）且同源无环境覆写时生效。
pub const LX_TUI_HOST_DB_ENV: &str = "LX_TUI_HOST_DB";
/// 外层 lx-tui 编译来源目录（`CARGO_MANIFEST_DIR`）：用于识别跨 worktree 编译出的二进制。
pub const LX_TUI_HOST_MANIFEST_ENV: &str = "LX_TUI_HOST_MANIFEST_DIR";

/// 判断 `LX_TUI_PANE` 环境变量值是否处于激活态：
/// 裁剪首尾空白后，排除空串及常见假值（`0` / `false` / `no` / `off`，大小写不敏感）。
pub fn is_lx_tui_pane_value(value: &std::ffi::OsStr) -> bool {
    let raw = value.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    !matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// 当前进程是否运行在 `lx-tui` 内部终端窗格中（统一读取 `LX_TUI_PANE`）。
pub fn is_lx_tui_pane_env_active() -> bool {
    std::env::var_os(LX_TUI_PANE_ENV).is_some_and(|val| is_lx_tui_pane_value(&val))
}

/// 窗格 PTY 继承的宿主隔离上下文。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PtyHostContext {
    pub host_exe: Option<PathBuf>,
    pub host_db: Option<PathBuf>,
    pub host_manifest_dir: Option<PathBuf>,
}

impl PtyHostContext {
    /// 从当前宿主机进程推导可执行文件路径，并附带宿主数据库路径与编译来源目录。
    pub fn from_current_process(host_db: Option<PathBuf>) -> Self {
        Self {
            host_exe: resolve_host_lx_exe(std::env::current_exe().ok()),
            host_db,
            host_manifest_dir: Some(PathBuf::from(env!("CARGO_MANIFEST_DIR"))),
        }
    }
}

/// 推导宿主内部 `lx` 可执行文件：若当前可执行文件同目录下存在可执行 `lx`（Windows 为 `lx.exe`）
/// 且修改时间不早于 `current_exe`（避免 `cargo run` 命中残留旧 `lx`），优先使用它以保持进程 `comm = lx`；
/// 否则回退 `current_exe()`（`detect` 同时识别 `lx` 与 `lx-tui`）。
pub fn resolve_host_lx_exe(current_exe: Option<PathBuf>) -> Option<PathBuf> {
    let exe = current_exe?;
    let sibling_name = if cfg!(windows) { "lx.exe" } else { "lx" };
    if let Some(dir) = exe.parent() {
        let sibling = dir.join(sibling_name);
        if is_executable_file(&sibling) && !is_older_than(&sibling, &exe) {
            return Some(sibling);
        }
    }
    exe.is_file().then_some(exe)
}

/// 为内部终端 PTY 准备内置 `lxc` shim 目录：
/// 始终使用 `<user_data_root>/bin/` 承载唯一入口 `lxc` shim，绝不把 `current_exe.parent()`
/// （如开发态 `target/debug`）整目录暴露给子 shell `PATH`。
/// shim 运行期优先使用 `LX_TUI_HOST_EXE`，当该变量被清空时回退到写入时固化的宿主路径，
/// 且仅允许在 `LX_TUI_PANE=1` 内部窗格中启动交互对话窗口。
pub(crate) fn ensure_pane_lxc_bin_dir(host: &PtyHostContext) -> Option<PathBuf> {
    let fallback_host_exe = host.host_exe.as_ref()?;
    let bin_dir = crate::config::user_data_root().ok()?.join("bin");
    if let Err(error) = write_pane_lxc_shim(&bin_dir, Some(fallback_host_exe)) {
        tracing::warn!(
            target: "lx::pty",
            %error,
            dir = %bin_dir.display(),
            "failed to write pane lxc shim"
        );
        return None;
    }
    Some(bin_dir)
}

#[cfg_attr(windows, allow(dead_code))]
fn posix_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg_attr(not(windows), allow(dead_code))]
fn cmd_escape_set_value(value: &str) -> String {
    value.replace('"', "").replace('%', "%%")
}

/// 生成 Unix（POSIX `/bin/sh`）内置 `lxc` shim 脚本文本（纯函数，供跨平台单测直接校验）。
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn render_pane_lxc_shim_unix(fallback_raw: &str) -> String {
    let quoted_fallback = posix_single_quote(fallback_raw);
    format!(
        concat!(
            "#!/bin/sh\n",
            "set -eu\n",
            "host_exe=\"${{LX_TUI_HOST_EXE:-}}\"\n",
            "if [ \"$host_exe\" = \"\" ] || [ ! -x \"$host_exe\" ]; then\n",
            "    host_exe={fallback}\n",
            "fi\n",
            "if [ \"$host_exe\" = \"\" ] || [ ! -x \"$host_exe\" ]; then\n",
            "    echo \"lxc: host executable unavailable\" >&2\n",
            "    exit 127\n",
            "fi\n",
            "case \"${{1:-}}\" in\n",
            "-V | --version | version)\n",
            "    exec \"$host_exe\" \"$@\"\n",
            "    ;;\n",
            "help)\n",
            "    exec \"$host_exe\" chat --help\n",
            "    ;;\n",
            "esac\n",
            "for arg in \"$@\"; do\n",
            "    case \"$arg\" in\n",
            "    -h | --help)\n",
            "        exec \"$host_exe\" chat --help\n",
            "        ;;\n",
            "    esac\n",
            "done\n",
            "pane_norm=$(printf '%s' \"${{LX_TUI_PANE:-}}\" | tr -d '[:space:]' | tr '[:upper:]' '[:lower:]')\n",
            "case \"$pane_norm\" in\n",
            "\"\" | 0 | false | no | off)\n",
            "    echo \"lxc: lxc can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI\" >&2\n",
            "    exit 1\n",
            "    ;;\n",
            "esac\n",
            "case \"${{1:-}}\" in\n",
            "chat | agent)\n",
            "    exec \"$host_exe\" \"$@\"\n",
            "    ;;\n",
            "*)\n",
            "    exec \"$host_exe\" chat \"$@\"\n",
            "    ;;\n",
            "esac\n",
        ),
        fallback = quoted_fallback
    )
}

/// 生成 Windows（`cmd.exe`）内置 `lxc.cmd` shim 脚本文本（纯函数，供跨平台单测直接校验）。
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn render_pane_lxc_shim_windows(fallback_raw: &str) -> String {
    let escaped_fallback = cmd_escape_set_value(fallback_raw);
    format!(
        concat!(
            "@echo off\r\n",
            "setlocal DisableDelayedExpansion\r\n",
            "set \"LX_SHIM_HOST=%LX_TUI_HOST_EXE%\"\r\n",
            "if \"%LX_SHIM_HOST%\"==\"\" set \"LX_SHIM_HOST={fallback}\"\r\n",
            "if not exist \"%LX_SHIM_HOST%\" set \"LX_SHIM_HOST={fallback}\"\r\n",
            "if \"%LX_SHIM_HOST%\"==\"\" exit /b 127\r\n",
            "if not exist \"%LX_SHIM_HOST%\" exit /b 127\r\n",
            "if /I \"%~1\"==\"-V\" goto :direct\r\n",
            "if /I \"%~1\"==\"--version\" goto :direct\r\n",
            "if /I \"%~1\"==\"version\" goto :direct\r\n",
            "if /I \"%~1\"==\"help\" goto :chat_help\r\n",
            "for %%A in (%*) do (\r\n",
            "  if /I \"%%~A\"==\"-h\" goto :chat_help\r\n",
            "  if /I \"%%~A\"==\"--help\" goto :chat_help\r\n",
            ")\r\n",
            "if not defined LX_TUI_PANE goto :outside_pane\r\n",
            "set \"LX_PANE=%LX_TUI_PANE: =%\"\r\n",
            "set \"LX_PANE=%LX_PANE:\"= %\"\r\n",
            "set \"LX_PANE=%LX_PANE: =%\"\r\n",
            "if \"%LX_PANE%\"==\"\" goto :outside_pane\r\n",
            "if /I \"%LX_PANE%\"==\"0\" goto :outside_pane\r\n",
            "if /I \"%LX_PANE%\"==\"false\" goto :outside_pane\r\n",
            "if /I \"%LX_PANE%\"==\"no\" goto :outside_pane\r\n",
            "if /I \"%LX_PANE%\"==\"off\" goto :outside_pane\r\n",
            "if /I \"%~1\"==\"chat\" goto :direct\r\n",
            "if /I \"%~1\"==\"agent\" goto :direct\r\n",
            "\"%LX_SHIM_HOST%\" chat %*\r\n",
            "exit /b %ERRORLEVEL%\r\n",
            ":chat_help\r\n",
            "\"%LX_SHIM_HOST%\" chat --help\r\n",
            "exit /b %ERRORLEVEL%\r\n",
            ":direct\r\n",
            "\"%LX_SHIM_HOST%\" %*\r\n",
            "exit /b %ERRORLEVEL%\r\n",
            ":outside_pane\r\n",
            "echo lxc: lxc can only be launched inside an lx terminal pane; run 'lx' to start the workspace TUI 1>&2\r\n",
            "exit /b 1\r\n",
        ),
        fallback = escaped_fallback
    )
}

/// 在指定目录内原子写入内置 `lxc` shim（内容一致时跳过写盘）；供内部 PTY 前置到 `PATH` 头部。
/// `fallback_host_exe` 作为子环境未设置或清空 `LX_TUI_HOST_EXE` 时的宿主可执行路径回退。
pub(crate) fn write_pane_lxc_shim(
    bin_dir: &Path,
    fallback_host_exe: Option<&Path>,
) -> io::Result<PathBuf> {
    std::fs::create_dir_all(bin_dir)?;
    let fallback_raw = fallback_host_exe
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default();
    #[cfg(windows)]
    let (name, content) = ("lxc.cmd", render_pane_lxc_shim_windows(&fallback_raw));
    #[cfg(not(windows))]
    let (name, content) = ("lxc", render_pane_lxc_shim_unix(&fallback_raw));
    let path = bin_dir.join(name);
    let same = std::fs::read_to_string(&path)
        .map(|existing| existing == content)
        .unwrap_or(false);
    if !same {
        crate::platform::write_file_atomic(&path, content.as_bytes())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path)?.permissions().mode();
        if mode & 0o111 != 0o111 {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(path)
}

/// 将内置 shim 目录 `bin_dir` 前置到 `PATH` 头部（已在头部时返回 `None`；
/// 若存在于靠后位置则提升到头部并去重，确保内部终端手敲 `lxc` 始终优先命中当前宿主 shim）。
pub(crate) fn prepend_dir_to_path_env(
    existing_path: Option<&std::ffi::OsStr>,
    bin_dir: &Path,
) -> Option<std::ffi::OsString> {
    let existing: Vec<PathBuf> = existing_path
        .map(std::env::split_paths)
        .into_iter()
        .flatten()
        .collect();
    if existing.first().is_some_and(|first| first == bin_dir) {
        return None;
    }
    let mut entries = Vec::with_capacity(existing.len() + 1);
    entries.push(bin_dir.to_path_buf());
    entries.extend(existing.into_iter().filter(|entry| entry != bin_dir));
    std::env::join_paths(entries).ok()
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn is_older_than(candidate: &Path, reference: &Path) -> bool {
    if candidate == reference {
        return false;
    }
    let Ok(cand_mtime) = std::fs::metadata(candidate).and_then(|m| m.modified()) else {
        return false;
    };
    let Ok(ref_mtime) = std::fs::metadata(reference).and_then(|m| m.modified()) else {
        return false;
    };
    cand_mtime < ref_mtime
}

/// PTY 侧事件：读线程经回调交给事件循环。
#[derive(Debug)]
pub enum PtyEvent {
    /// 子进程输出。
    Output(Vec<u8>),
    /// 子进程退出或输出流关闭。
    Exited,
}

/// 单个窗格的 PTY 会话。
pub struct PtySession {
    master: Option<Box<dyn MasterPty + Send>>,
    writer: Option<Box<dyn Write + Send>>,
    child: Option<Box<dyn Child + Send + Sync>>,
    child_pid: Option<u32>,
    child_start_time: Option<u64>,
    closed: Arc<AtomicBool>,
    killed: bool,
    reaped: bool,
    reaper_reaped: Option<Arc<AtomicBool>>,
    size: PtySize,
    token: u64,
}

/// 常规关闭路径的温和退出宽限：在后台线程等待后再升级 `SIGKILL`。
const PTY_TERMINATE_GRACE: std::time::Duration = std::time::Duration::from_millis(200);

impl PtySession {
    /// 启动 `$SHELL`；`cwd` 为工作目录（None 回退进程当前目录）；
    /// 输出由专属读线程经 `on_event` 回传。
    pub fn spawn(
        id: PaneId,
        cols: u16,
        rows: u16,
        cwd: Option<PathBuf>,
        on_event: impl Fn(PtyEvent) + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn_with_host(id, cols, rows, cwd, PtyHostContext::default(), on_event)
    }

    /// 启动 `$SHELL` 并注入外层宿主隔离上下文（`LX_TUI_HOST_EXE` / `LX_TUI_HOST_DB`）。
    pub fn spawn_with_host(
        id: PaneId,
        cols: u16,
        rows: u16,
        cwd: Option<PathBuf>,
        host: PtyHostContext,
        on_event: impl Fn(PtyEvent) + Send + 'static,
    ) -> io::Result<Self> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(to_pty_size(cols, rows))
            .map_err(io::Error::other)?;

        let shell = crate::platform::default_shell();
        let mut command = CommandBuilder::new(shell);
        command.env("TERM", "xterm-256color");
        command.env(LX_TUI_PANE_ENV, "1");
        // 将宿主生成的轻量 `lxc` shim 目录前置到子 shell `PATH` 头部，
        // 确保内部终端手敲 `lxc` 始终优先命中当前宿主版本、不被系统残留的旧 `lxc` 遮蔽。
        if let Some(bin_dir) = ensure_pane_lxc_bin_dir(&host)
            && let Some(next_path) =
                prepend_dir_to_path_env(std::env::var_os("PATH").as_deref(), &bin_dir)
        {
            command.env("PATH", next_path);
        }
        if let Some(host_exe) = host.host_exe {
            command.env(LX_TUI_HOST_EXE_ENV, host_exe);
        } else {
            command.env_remove(LX_TUI_HOST_EXE_ENV);
        }
        if let Some(host_db) = host.host_db {
            command.env(LX_TUI_HOST_DB_ENV, host_db);
        } else {
            command.env_remove(LX_TUI_HOST_DB_ENV);
        }
        if let Some(host_manifest) = host.host_manifest_dir {
            command.env(LX_TUI_HOST_MANIFEST_ENV, host_manifest);
        } else {
            command.env_remove(LX_TUI_HOST_MANIFEST_ENV);
        }
        if let Some(cwd) = cwd.or_else(|| std::env::current_dir().ok()) {
            command.cwd(cwd);
        }
        let child = pair
            .slave
            .spawn_command(command)
            .map_err(io::Error::other)?;
        drop(pair.slave);
        let child_pid = child.process_id();
        let child_start_time = child_pid.and_then(crate::platform::process_start_time);
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = Arc::clone(&closed);

        let mut reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                cleanup_failed_spawn(child, pair.master, None, child_pid, child_start_time);
                return Err(io::Error::other(error));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                drop(reader);
                cleanup_failed_spawn(child, pair.master, None, child_pid, child_start_time);
                return Err(io::Error::other(error));
            }
        };

        // 读线程阻塞边界：`portable_pty::MasterPty::try_clone_reader` 只提供阻塞式 `Read`
        // （无跨平台 `AsRawFd`/非阻塞轮询接口）。常规 shell 进程组被终结并关闭主端后
        // `read` 会立刻收到 EOF/EIO 退出；若存在已 `setsid`/脱组且仍持有 slave fd 的
        // 孙进程，读线程可能继续阻塞在 `read`，但 `closed` 标志会立即阻断输出与 `Exited` 投递。
        if let Err(error) = std::thread::Builder::new()
            .name(format!("pty-{}", id.raw()))
            .spawn(move || {
                let mut buffer = [0u8; 8192];
                loop {
                    if reader_closed.load(Ordering::Acquire) {
                        break;
                    }
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => {
                            if reader_closed.load(Ordering::Acquire) {
                                break;
                            }
                            on_event(PtyEvent::Output(buffer[..read].to_vec()));
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                if !reader_closed.load(Ordering::Acquire) {
                    on_event(PtyEvent::Exited);
                }
            })
        {
            cleanup_failed_spawn(
                child,
                pair.master,
                Some(writer),
                child_pid,
                child_start_time,
            );
            return Err(io::Error::other(error));
        }

        Ok(Self {
            master: Some(pair.master),
            writer: Some(writer),
            child: Some(child),
            child_pid,
            child_start_time,
            closed,
            killed: false,
            reaped: false,
            reaper_reaped: None,
            size: to_pty_size(cols, rows),
            token: 0,
        })
    }

    /// 绑定当前会话代号（用于在重启 PTY 时丢弃旧会话的迟到 EOF 事件）。
    pub fn set_token(&mut self, token: u64) {
        self.token = token;
    }

    /// 当前会话代号。
    pub fn token(&self) -> u64 {
        self.token
    }

    /// 写入按键/粘贴字节。
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Some(writer) = self.writer.as_mut() else {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pty closed"));
        };
        writer.write_all(bytes)?;
        writer.flush()
    }

    /// 子进程标识；用于读取其当前工作目录。
    pub fn process_id(&self) -> Option<u32> {
        self.child.as_ref().and_then(|child| child.process_id())
    }

    /// 同步 PTY 窗口尺寸。
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let size = to_pty_size(cols, rows);
        if size.rows == self.size.rows && size.cols == self.size.cols {
            return Ok(());
        }
        let Some(master) = self.master.as_ref() else {
            return Ok(());
        };
        master.resize(size).map_err(io::Error::other)?;
        self.size = size;
        Ok(())
    }

    /// 校验当前 `pid` 是否仍对应本会话所启动的直接子进程或其未回收进程组成员。
    fn is_own_group(&self, pid: u32) -> bool {
        Self::is_own_group_parts(pid, self.child_start_time, self.reaped)
    }

    fn is_own_group_parts(pid: u32, child_start_time: Option<u64>, reaped: bool) -> bool {
        if reaped {
            return false;
        }
        if cfg!(windows) {
            // Windows 下无 `process_start_time` / `process_group_has_members`：只要子进程未收割，
            // 即允许走 `taskkill /PID /T [/F]` 清理整棵进程树。
            return true;
        }
        let still_same_leader = child_start_time.is_some()
            && crate::platform::process_start_time(pid) == child_start_time;
        still_same_leader || crate::platform::process_group_has_members(pid)
    }

    /// 向终端会话进程组及前台进程组发送温和退出信号（`SIGTERM`），供批量优雅退出使用。
    pub fn send_group_sigterm(&self) {
        let Some(pid) = self.child_pid else {
            return;
        };
        if !self.is_own_group(pid) {
            return;
        }
        // 交互式 shell 往往把前台命令放进独立的 tpgid，需同步通知前台进程组。
        if let Some(fg) = crate::platform::foreground_process_info(pid)
            && fg.pid != pid
        {
            crate::platform::terminate_process_group(fg.pid, false);
        }
        crate::platform::terminate_process_group(pid, false);
    }

    /// 非阻塞尝试收割直接子进程；已退出或先前已收割返回 `true`。
    pub fn try_reap(&mut self) -> bool {
        if self.reaped {
            return true;
        }
        if let Some(done) = &self.reaper_reaped {
            if done.load(Ordering::Acquire) {
                self.reaped = true;
                return true;
            }
            return false;
        }
        if let Some(child) = self.child.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.reaped = true;
            self.child = None;
            return true;
        }
        false
    }

    /// 终止终端会话及其整个进程组，尽量收割直接子进程并标记读线程停投；幂等。
    ///
    /// - `force_immediate = false`：先发 `SIGTERM` 并关闭主端（`SIGHUP`），未立即退出则由后台线程
    ///   等待短暂宽限后再升级 `SIGKILL` 并 `wait()` 收割，既不阻塞事件循环也不留僵尸进程；
    /// - `force_immediate = true`：直接整组 `SIGKILL` 并立即尝试/后台收割。
    pub fn terminate(&mut self, force_immediate: bool) {
        if self.killed {
            return;
        }
        self.killed = true;
        self.closed.store(true, Ordering::Release);
        // 已被 `try_reap` 收割时 PID 已归还 OS：只释放主端/写端句柄，严禁再按 PID 发信号或 kill。
        if self.reaped {
            drop(self.writer.take());
            drop(self.master.take());
            return;
        }

        // 发信号前先抓取前台进程组，避免外层 shell 退出后丢失 tpgid。
        let owned_pid = self.child_pid.filter(|&pid| self.is_own_group(pid));
        let fg_pid = owned_pid.and_then(|pid| {
            crate::platform::foreground_process_info(pid)
                .map(|fg| fg.pid)
                .filter(|&fg_pid| fg_pid != pid)
        });

        if force_immediate {
            if let Some(pid) = owned_pid {
                if let Some(fg_pid) = fg_pid {
                    crate::platform::terminate_process_group(fg_pid, true);
                }
                crate::platform::terminate_process_group(pid, true);
            }
            if let Some(child) = self.child.as_mut() {
                let _ = child.kill();
            }
            // 关闭主端 fd，避免读线程退出后未读输出阻塞内核 ttywait（如 macOS ?Es 状态）。
            drop(self.writer.take());
            drop(self.master.take());
            if let Some(child) = self.child.as_mut()
                && matches!(child.try_wait(), Ok(Some(_)))
            {
                self.reaped = true;
                self.child = None;
                return;
            }
            if let Some(child) = self.child.take() {
                let done = Arc::new(AtomicBool::new(false));
                let reaper_done = Arc::clone(&done);
                let child_slot = Arc::new(std::sync::Mutex::new(Some(child)));
                let worker_slot = Arc::clone(&child_slot);
                let name = format!("pty-reap-{}", self.child_pid.unwrap_or(0));
                if std::thread::Builder::new()
                    .name(name)
                    .spawn(move || {
                        let taken = worker_slot.lock().ok().and_then(|mut guard| guard.take());
                        if let Some(mut child) = taken {
                            let _ = child.wait();
                        }
                        reaper_done.store(true, Ordering::Release);
                    })
                    .is_ok()
                {
                    self.reaper_reaped = Some(done);
                } else if let Some(mut child) =
                    child_slot.lock().ok().and_then(|mut guard| guard.take())
                {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        self.reaped = true;
                    } else {
                        self.child = Some(child);
                    }
                }
            }
            return;
        }

        if let Some(pid) = owned_pid {
            if let Some(fg_pid) = fg_pid {
                crate::platform::terminate_process_group(fg_pid, false);
            }
            crate::platform::terminate_process_group(pid, false);
        }
        // 关闭主端 fd：同步触发 `SIGHUP` 并避免读线程阻塞 ttywait。
        drop(self.writer.take());
        drop(self.master.take());
        if let Some(child) = self.child.as_mut()
            && matches!(child.try_wait(), Ok(Some(_)))
        {
            self.reaped = true;
            self.child = None;
            return;
        }
        if let Some(child) = self.child.take() {
            let done = Arc::new(AtomicBool::new(false));
            let reaper_done = Arc::clone(&done);
            let child_slot = Arc::new(std::sync::Mutex::new(Some(child)));
            let worker_slot = Arc::clone(&child_slot);
            let child_pid = self.child_pid;
            let child_start_time = self.child_start_time;
            let name = format!("pty-reap-{}", child_pid.unwrap_or(0));
            if std::thread::Builder::new()
                .name(name)
                .spawn(move || {
                    let taken = worker_slot.lock().ok().and_then(|mut guard| guard.take());
                    let Some(mut child) = taken else {
                        reaper_done.store(true, Ordering::Release);
                        return;
                    };
                    let deadline = std::time::Instant::now() + PTY_TERMINATE_GRACE;
                    loop {
                        if matches!(child.try_wait(), Ok(Some(_))) {
                            reaper_done.store(true, Ordering::Release);
                            return;
                        }
                        if std::time::Instant::now() >= deadline {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    if let Some(pid) = child_pid
                        && Self::is_own_group_parts(pid, child_start_time, false)
                    {
                        if let Some(fg_pid) = fg_pid {
                            crate::platform::terminate_process_group(fg_pid, true);
                        }
                        crate::platform::terminate_process_group(pid, true);
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    reaper_done.store(true, Ordering::Release);
                })
                .is_ok()
            {
                self.reaper_reaped = Some(done);
            } else if let Some(mut child) =
                child_slot.lock().ok().and_then(|mut guard| guard.take())
            {
                // 极端线程耗尽回退：直接强杀并尝试非阻塞收割，避免残留活进程。
                if let Some(pid) = child_pid
                    && Self::is_own_group_parts(pid, child_start_time, false)
                {
                    if let Some(fg_pid) = fg_pid {
                        crate::platform::terminate_process_group(fg_pid, true);
                    }
                    crate::platform::terminate_process_group(pid, true);
                }
                let _ = child.kill();
                if matches!(child.try_wait(), Ok(Some(_))) {
                    self.reaped = true;
                } else {
                    self.child = Some(child);
                }
            }
        }
    }

    /// 终止子进程及所属进程组；重复调用安全。
    pub fn kill(&mut self) {
        self.terminate(false);
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.terminate(true);
    }
}

/// `spawn_with_host` 在子进程已拉起后失败时的兜底清理：强杀进程组、关闭句柄并同步收割。
fn cleanup_failed_spawn(
    mut child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    writer: Option<Box<dyn Write + Send>>,
    child_pid: Option<u32>,
    child_start_time: Option<u64>,
) {
    if let Some(pid) = child_pid
        && PtySession::is_own_group_parts(pid, child_start_time, false)
    {
        if let Some(fg_pid) = crate::platform::foreground_process_info(pid)
            .map(|fg| fg.pid)
            .filter(|&fg_pid| fg_pid != pid)
        {
            crate::platform::terminate_process_group(fg_pid, true);
        }
        crate::platform::terminate_process_group(pid, true);
    }
    let _ = child.kill();
    drop(writer);
    drop(master);
    let _ = child.wait();
}

fn to_pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows: rows.max(1),
        cols: cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

#[cfg(test)]
mod tests;
