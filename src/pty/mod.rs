//! PTY 会话：spawn 子进程、读写与尺寸同步；每个窗格一个会话。

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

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
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    size: PtySize,
    token: u64,
}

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

        let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
        let writer = pair.master.take_writer().map_err(io::Error::other)?;

        std::thread::Builder::new()
            .name(format!("pty-{}", id.raw()))
            .spawn(move || {
                let mut buffer = [0u8; 8192];
                loop {
                    match reader.read(&mut buffer) {
                        Ok(0) => break,
                        Ok(read) => on_event(PtyEvent::Output(buffer[..read].to_vec())),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                on_event(PtyEvent::Exited);
            })
            .map_err(io::Error::other)?;

        Ok(Self {
            master: pair.master,
            writer,
            child,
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
        self.writer.write_all(bytes)?;
        self.writer.flush()
    }

    /// 子进程标识；用于读取其当前工作目录。
    pub fn process_id(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// 同步 PTY 窗口尺寸。
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let size = to_pty_size(cols, rows);
        if size.rows == self.size.rows && size.cols == self.size.cols {
            return Ok(());
        }
        self.master.resize(size).map_err(io::Error::other)?;
        self.size = size;
        Ok(())
    }

    /// 终止子进程；重复调用安全。
    pub fn kill(&mut self) {
        let _ = self.child.kill();
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.kill();
    }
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
