//! `russh` 异步客户端连接、TOFU 校验、认证回退与双向 I/O 泵实现。

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect, MethodKind};
use tokio::sync::mpsc;

use crate::pty::PtyEvent;

use super::{RemoteConnectError, RemoteConnectOutcome, RemoteConnectTarget, RemoteSshSession};

/// SSH 建连 + 认证 + 打开远端 shell 的总超时。
pub const SSH_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 心跳探测间隔（及时发现 Wi-Fi/VPN 静默断网）。
pub const SSH_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);

/// 连续无响应心跳上限（3 × 30s = 90s）。
pub const SSH_KEEPALIVE_MAX: usize = 3;

/// 断开时等待远端通道优雅关闭的宽限时间。
pub const SSH_DISCONNECT_GRACE: Duration = Duration::from_millis(300);

/// `keyboard-interactive` 最大交互轮次，防止错误密码时服务端死循环。
const MAX_KBD_INT_ROUNDS: usize = 4;

/// 发往后台 SSH I/O 泵的控制命令。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RemoteCommand {
    Write(Vec<u8>),
    Resize { cols: u16, rows: u16 },
    Disconnect,
}

/// TOFU 主机指纹校验状态机（纯数据，便于直接单测）。
#[derive(Debug, Default)]
pub(crate) struct HostKeyState {
    expected: Option<String>,
    observed: Option<String>,
    mismatch: Option<(String, String)>,
}

impl HostKeyState {
    pub(crate) fn new(expected: Option<String>) -> Self {
        Self {
            expected,
            observed: None,
            mismatch: None,
        }
    }

    /// 校验观测到的服务器公钥指纹；返回 `true` 放行，`false` 在发送凭据前中止握手。
    pub(crate) fn verify_observed(&mut self, observed: String) -> bool {
        self.observed = Some(observed.clone());
        match self.expected.as_deref() {
            Some(expected) if expected == observed => true,
            Some(expected) => {
                self.mismatch = Some((expected.to_string(), observed));
                false
            }
            None => true,
        }
    }

    /// 仅在首次连接（无 `expected`）且已观测到指纹时返回需持久化的新指纹。
    pub(crate) fn learned_fingerprint(&self) -> Option<String> {
        if self.expected.is_none() {
            self.observed.clone()
        } else {
            None
        }
    }

    pub(crate) fn take_mismatch(&mut self) -> Option<(String, String)> {
        self.mismatch.take()
    }
}

struct SshClientHandler {
    host_key: Arc<Mutex<HostKeyState>>,
}

impl client::Handler for SshClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let observed = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        let mut guard = self
            .host_key
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(guard.verify_observed(observed))
    }
}

/// 异步建立 SSH 交互式 shell 会话，完成后交出受控 `RemoteSshSession` 与可选的 TOFU 指纹。
pub async fn connect_ssh(
    target: RemoteConnectTarget,
    token: u64,
    on_event: impl Fn(PtyEvent) + Send + 'static,
) -> Result<RemoteConnectOutcome, RemoteConnectError> {
    tokio::time::timeout(
        SSH_CONNECT_TIMEOUT,
        connect_ssh_inner(target, token, on_event),
    )
    .await
    .map_err(|_| RemoteConnectError::Timeout)?
}

async fn connect_ssh_inner(
    target: RemoteConnectTarget,
    token: u64,
    on_event: impl Fn(PtyEvent) + Send + 'static,
) -> Result<RemoteConnectOutcome, RemoteConnectError> {
    let config = Arc::new(client::Config {
        inactivity_timeout: None,
        keepalive_interval: Some(SSH_KEEPALIVE_INTERVAL),
        keepalive_max: SSH_KEEPALIVE_MAX,
        nodelay: true,
        ..Default::default()
    });
    let host_key = Arc::new(Mutex::new(HostKeyState::new(
        target.expected_fingerprint.clone(),
    )));
    let handler = SshClientHandler {
        host_key: Arc::clone(&host_key),
    };

    let mut handle = match client::connect(config, target.addr.socket_addr(), handler).await {
        Ok(handle) => handle,
        Err(error) => {
            if let Some((expected, observed)) = host_key
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take_mismatch()
            {
                return Err(RemoteConnectError::HostKeyMismatch { expected, observed });
            }
            return Err(classify_connect_error(error));
        }
    };

    if let Err(error) =
        authenticate_with_password_fallback(&mut handle, &target.username, &target.password).await
    {
        let _ = tokio::time::timeout(
            SSH_DISCONNECT_GRACE,
            handle.disconnect(Disconnect::ByApplication, "", "en"),
        )
        .await;
        return Err(error);
    }

    let cols = target.cols.max(1);
    let rows = target.rows.max(1);
    let channel = match open_interactive_shell(&handle, cols, rows).await {
        Ok(channel) => channel,
        Err(error) => {
            let _ = tokio::time::timeout(
                SSH_DISCONNECT_GRACE,
                handle.disconnect(Disconnect::ByApplication, "", "en"),
            )
            .await;
            return Err(error);
        }
    };

    let learned_fingerprint = host_key
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .learned_fingerprint();

    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let closed = Arc::new(AtomicBool::new(false));
    let pump_closed = Arc::clone(&closed);

    let task = tokio::spawn(async move {
        run_io_pump(handle, channel, cmd_rx, pump_closed, on_event).await;
    });

    Ok(RemoteConnectOutcome {
        session: RemoteSshSession::from_parts(cmd_tx, task, closed, (cols, rows), token),
        learned_fingerprint,
    })
}

fn classify_connect_error(error: russh::Error) -> RemoteConnectError {
    match error {
        russh::Error::IO(io_err) => RemoteConnectError::Unreachable(io_err.to_string()),
        other => RemoteConnectError::Protocol(other.to_string()),
    }
}

/// 先走标准 `password` 认证；若服务端拒绝且允许 `keyboard-interactive`（macOS PAM 常见），自动回退 PAM 问答。
async fn authenticate_with_password_fallback(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    password: &str,
) -> Result<(), RemoteConnectError> {
    let result = handle
        .authenticate_password(username, password)
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
    if result.success() {
        return Ok(());
    }
    let allow_kbd_int = matches!(
        result,
        AuthResult::Failure {
            remaining_methods,
            ..
        } if remaining_methods.contains(&MethodKind::KeyboardInteractive)
    );
    if !allow_kbd_int {
        return Err(RemoteConnectError::AuthFailed);
    }

    let mut response = handle
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;

    for _ in 0..MAX_KBD_INT_ROUNDS {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(RemoteConnectError::AuthFailed);
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers: Vec<String> = prompts.iter().map(|_| password.to_string()).collect();
                response = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
            }
        }
    }
    Err(RemoteConnectError::AuthFailed)
}

async fn open_interactive_shell(
    handle: &client::Handle<SshClientHandler>,
    cols: u16,
    rows: u16,
) -> Result<russh::Channel<client::Msg>, RemoteConnectError> {
    let channel = handle
        .channel_open_session()
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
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
    channel
        .request_shell(true)
        .await
        .map_err(|error| RemoteConnectError::Protocol(error.to_string()))?;
    Ok(channel)
}

async fn run_io_pump(
    handle: client::Handle<SshClientHandler>,
    mut channel: russh::Channel<client::Msg>,
    mut cmd_rx: mpsc::UnboundedReceiver<RemoteCommand>,
    closed: Arc<AtomicBool>,
    on_event: impl Fn(PtyEvent) + Send + 'static,
) {
    loop {
        tokio::select! {
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(RemoteCommand::Write(bytes)) => {
                        if channel.data(&bytes[..]).await.is_err() {
                            break;
                        }
                    }
                    Some(RemoteCommand::Resize { cols, rows }) => {
                        if channel
                            .window_change(u32::from(cols), u32::from(rows), 0, 0)
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(RemoteCommand::Disconnect) | None => break,
                }
            }
            msg = channel.wait() => {
                match msg {
                    Some(ChannelMsg::Data { data })
                    | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        if !closed.load(Ordering::Acquire) && !data.is_empty() {
                            on_event(PtyEvent::Output(data.to_vec()));
                        }
                    }
                    Some(ChannelMsg::Eof | ChannelMsg::Close) | None => break,
                    Some(_) => {}
                }
            }
        }
    }

    let _ = tokio::time::timeout(SSH_DISCONNECT_GRACE, channel.close()).await;
    let _ = tokio::time::timeout(
        SSH_DISCONNECT_GRACE,
        handle.disconnect(Disconnect::ByApplication, "", "en"),
    )
    .await;

    // 仅远端自然退出/断网时通知事件循环；宿主主动 kill/shutdown 已提前置位 closed。
    if !closed.swap(true, Ordering::AcqRel) {
        on_event(PtyEvent::Exited);
    }
}
