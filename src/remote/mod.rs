//! 内置纯 Rust SSH 2.0 客户端（唯一依赖 `russh` 的模块）。
//!
//! 职责：
//! - 通过 IP/端口 + 用户名/密码连接 Windows / Linux / macOS OpenSSH Server；
//! - TOFU 主机公钥 SHA-256 指纹校验（在发送密码前拦截变动）；
//! - 自动兼容标准 `password` 与 macOS/PAM `keyboard-interactive` 认证；
//! - 申请 `xterm-256color` 远端 PTY 与交互式 shell，驱动双向字节泵并严格释放连接与任务。

mod client;
pub mod files;
pub mod fs;
pub mod shell;

use std::fmt;
use std::io;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use tokio::sync::{mpsc, oneshot};

use crate::config::remote::{ParsedRemoteAddr, RemoteOs};
use crate::pty::PtyEvent;

pub(crate) use client::{RemoteCommand, SshClientHandler};
pub use client::{
    SSH_CONNECT_TIMEOUT, SSH_DISCONNECT_GRACE, SSH_KEEPALIVE_INTERVAL, SSH_KEEPALIVE_MAX,
    connect_ssh,
};
pub use fs::{
    REMOTE_SCAN_LIMIT, REMOTE_SCAN_MAX_OUTPUT_BYTES, REMOTE_SCAN_TIMEOUT, RemoteExecOutput,
    RemoteScanEntry, RemoteScanError, RemoteScanResult, choose_remote_scan_depth, scan_remote_dir,
};
pub use shell::WindowsShellKind;

/// SSH 连接认证载荷（自定义 Debug 脱敏密码与私钥口令）。
#[derive(Clone, PartialEq, Eq)]
pub enum RemoteAuth {
    Password(String),
    PublicKey {
        private_key_path: String,
        passphrase: Option<String>,
    },
}

impl RemoteAuth {
    /// 由持久化的主机配置构造运行时认证载荷。
    pub fn from_host(host: &crate::config::remote::RemoteHostConfig) -> Self {
        match host.auth_type {
            crate::config::remote::RemoteAuthType::Password => {
                Self::Password(host.password.clone())
            }
            crate::config::remote::RemoteAuthType::Publickey => Self::PublicKey {
                private_key_path: host.private_key_path.clone(),
                passphrase: (!host.passphrase.is_empty()).then(|| host.passphrase.clone()),
            },
        }
    }
}

impl fmt::Debug for RemoteAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.debug_tuple("Password").field(&"[REDACTED]").finish(),
            Self::PublicKey {
                private_key_path,
                passphrase,
            } => f
                .debug_struct("PublicKey")
                .field("private_key_path", private_key_path)
                .field("passphrase", &passphrase.as_ref().map(|_| "[REDACTED]"))
                .finish(),
        }
    }
}

/// 发起 SSH 连接所需的目标参数（自定义 Debug 脱敏认证凭据）。
#[derive(Clone, PartialEq, Eq)]
pub struct RemoteConnectTarget {
    pub addr: ParsedRemoteAddr,
    pub username: String,
    pub auth: RemoteAuth,
    /// 已持久化的 TOFU 主机指纹；`None` 表示首次连接将学习并记录。
    pub expected_fingerprint: Option<String>,
    /// 远端系统类型（用于 Windows 交互式 shell 自动升级 PowerShell）。
    pub os: Option<RemoteOs>,
    pub cols: u16,
    pub rows: u16,
}

impl fmt::Debug for RemoteConnectTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteConnectTarget")
            .field("addr", &self.addr)
            .field("username", &self.username)
            .field("auth", &self.auth)
            .field("expected_fingerprint", &self.expected_fingerprint)
            .field("os", &self.os)
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .finish()
    }
}

/// SSH 连接建立后的返回载荷。
pub struct RemoteConnectOutcome {
    pub session: RemoteSshSession,
    /// 若本次为 TOFU 首次信任，携带需落盘的远端公钥 SHA-256 指纹。
    pub learned_fingerprint: Option<String>,
}

/// SSH 连接失败分类（不携带任何密码或口令文本）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteConnectError {
    Timeout,
    Unreachable(String),
    HostKeyMismatch { expected: String, observed: String },
    AuthFailed,
    PrivateKeyNotFound(String),
    PrivateKeyPassphraseRequired,
    PrivateKeyInvalid(String),
    Protocol(String),
}

impl RemoteConnectError {
    /// 用于 Toast 的精简英文原因。
    pub fn short_reason(&self) -> String {
        match self {
            Self::Timeout => "connection timed out".into(),
            Self::Unreachable(detail) => format!("unreachable ({detail})"),
            Self::HostKeyMismatch { .. } => "host key changed; reset it in Web Settings".into(),
            Self::AuthFailed => "authentication failed".into(),
            Self::PrivateKeyNotFound(path) => format!("private key not found: {path}"),
            Self::PrivateKeyPassphraseRequired => {
                "private key passphrase required or incorrect".into()
            }
            Self::PrivateKeyInvalid(detail) => format!("invalid private key ({detail})"),
            Self::Protocol(detail) => format!("ssh error ({detail})"),
        }
    }
}

impl fmt::Display for RemoteConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.short_reason())
    }
}

impl std::error::Error for RemoteConnectError {}

/// 单个窗格的远端 SSH 会话句柄。
///
/// 写入与尺寸调整均经无界 channel 异步送往独占 Tokio 泵任务，不阻塞 TUI 事件循环；
/// 构造后泵任务会等待 [`RemoteSshSession::start`] 放行再向上层投递输出与退出事件，
/// 避免会话尚未安装到窗格时丢弃首屏输出或提前收到退出通知；
/// `kill` / `shutdown` / `Drop` 均会置位 `closed` 阻断迟到事件并终止后台任务，防止泄漏。
pub type RemoteExecHandle = russh::client::Handle<SshClientHandler>;

pub struct RemoteSshSession {
    cmd_tx: Option<mpsc::UnboundedSender<RemoteCommand>>,
    start_tx: Mutex<Option<oneshot::Sender<()>>>,
    task: Option<tokio::task::JoinHandle<()>>,
    closed: Arc<AtomicBool>,
    size: (u16, u16),
    token: u64,
    exec_handle: Option<Arc<RemoteExecHandle>>,
    windows_shell: Option<WindowsShellKind>,
}

impl RemoteSshSession {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn from_parts(
        cmd_tx: mpsc::UnboundedSender<RemoteCommand>,
        task: tokio::task::JoinHandle<()>,
        closed: Arc<AtomicBool>,
        size: (u16, u16),
        token: u64,
    ) -> Self {
        Self {
            cmd_tx: Some(cmd_tx),
            start_tx: Mutex::new(None),
            task: Some(task),
            closed,
            size,
            token,
            exec_handle: None,
            windows_shell: None,
        }
    }

    #[allow(clippy::too_many_arguments)] // 内部构造门控：一次性交接连接态与 exec 复用句柄。
    pub(crate) fn from_parts_with_start_gate(
        cmd_tx: mpsc::UnboundedSender<RemoteCommand>,
        start_tx: oneshot::Sender<()>,
        task: tokio::task::JoinHandle<()>,
        closed: Arc<AtomicBool>,
        size: (u16, u16),
        token: u64,
        exec_handle: Option<Arc<RemoteExecHandle>>,
        windows_shell: Option<WindowsShellKind>,
    ) -> Self {
        Self {
            cmd_tx: Some(cmd_tx),
            start_tx: Mutex::new(Some(start_tx)),
            task: Some(task),
            closed,
            size,
            token,
            exec_handle,
            windows_shell,
        }
    }

    /// 供同连接多路复用 `exec` 通道使用的存活 SSH Handle；连接已关闭时返回 `None`。
    pub fn exec_handle(&self) -> Option<Arc<RemoteExecHandle>> {
        if self.closed.load(Ordering::Acquire) {
            return None;
        }
        self.exec_handle.as_ref().map(Arc::clone)
    }

    /// 远端 Windows 建连时探测到的交互壳类型（非 Windows 主机为 `None`）。
    pub fn windows_shell(&self) -> Option<WindowsShellKind> {
        self.windows_shell
    }

    /// 会话是否已标记关闭。
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// 放行后台 I/O 泵开始向上层投递输出与退出事件（幂等，重复调用静默忽略）。
    pub fn start(&self) {
        let mut guard = self
            .start_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(tx) = guard.take() {
            let _ = tx.send(());
        }
    }

    fn drop_start_gate(&self) {
        let mut guard = self
            .start_tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = guard.take();
    }

    /// 会话代次令牌（与本地 `PtySession::token` 共用递增序列，丢弃旧会话迟到事件）。
    pub fn token(&self) -> u64 {
        self.token
    }

    /// 向远端 SSH 通道写入键盘/粘贴/终端响应字节。
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let Some(tx) = self.cmd_tx.as_ref() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "remote ssh session closed",
            ));
        };
        tx.send(RemoteCommand::Write(bytes.to_vec()))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "remote ssh task exited"))
    }

    /// 调整远端 PTY 尺寸；尺寸未变化时静默跳过。
    pub fn resize(&mut self, cols: u16, rows: u16) -> io::Result<()> {
        let next = (cols.max(1), rows.max(1));
        if self.size == next {
            return Ok(());
        }
        self.size = next;
        if let Some(tx) = self.cmd_tx.as_ref() {
            let _ = tx.send(RemoteCommand::Resize {
                cols: next.0,
                rows: next.1,
            });
        }
        Ok(())
    }

    /// 非阻塞触发断开：置位 `closed` 阻断后续输出/退出回调，通知泵任务优雅断开并在超时后强制 abort。
    pub fn kill(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.exec_handle = None;
        self.drop_start_gate();
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(mut task) = self.task.take() {
            if let Ok(rt) = tokio::runtime::Handle::try_current() {
                rt.spawn(async move {
                    if tokio::time::timeout(SSH_DISCONNECT_GRACE, &mut task)
                        .await
                        .is_err()
                    {
                        task.abort();
                    }
                });
            } else {
                task.abort();
            }
        }
    }

    /// 退出 `lx-tui` 时的同步受控关闭：限时等待优雅发完 `SSH_MSG_DISCONNECT`，超时立即 abort。
    pub async fn shutdown(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.exec_handle = None;
        self.drop_start_gate();
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(mut task) = self.task.take()
            && tokio::time::timeout(SSH_DISCONNECT_GRACE, &mut task)
                .await
                .is_err()
        {
            task.abort();
        }
    }

    /// 仅用于测试观察后台任务是否已结束。
    #[cfg(test)]
    pub(crate) fn is_task_finished(&self) -> bool {
        self.task
            .as_ref()
            .is_none_or(tokio::task::JoinHandle::is_finished)
    }
}

impl fmt::Debug for RemoteSshSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteSshSession")
            .field("size", &self.size)
            .field("token", &self.token)
            .field("closed", &self.closed.load(Ordering::Relaxed))
            .finish()
    }
}

impl Drop for RemoteSshSession {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        self.exec_handle = None;
        self.drop_start_gate();
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(RemoteCommand::Disconnect);
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// 仅用于事件回调类型约束重导出，保持签名清晰。
pub type RemoteEventCallback = Box<dyn Fn(PtyEvent) + Send + 'static>;

#[cfg(test)]
mod tests;
