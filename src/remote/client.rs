//! `russh` 异步客户端连接、TOFU 校验、认证回退与双向 I/O 泵实现。

use std::io;
use std::pin::Pin;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse, Prompt};
use russh::keys::{Algorithm, HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect, MethodKind};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};

use crate::pty::PtyEvent;

use super::{
    RemoteAuth, RemoteConnectError, RemoteConnectOutcome, RemoteConnectTarget, RemoteSshSession,
};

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
    learned: bool,
}

impl HostKeyState {
    pub(crate) fn new(expected: Option<String>) -> Self {
        Self {
            expected,
            observed: None,
            mismatch: None,
            learned: false,
        }
    }

    /// 校验观测到的服务器公钥指纹；返回 `true` 放行，`false` 在发送凭据前中止握手。
    /// 首次 TOFU 观测后立即锁定为本次会话的 `expected`，确保后续 SSH rekey 仍受同钥约束。
    pub(crate) fn verify_observed(&mut self, observed: String) -> bool {
        self.observed = Some(observed.clone());
        match self.expected.as_deref() {
            Some(expected) if expected == observed => true,
            Some(expected) => {
                self.mismatch = Some((expected.to_string(), observed));
                false
            }
            None => {
                self.expected = Some(observed);
                self.learned = true;
                true
            }
        }
    }

    /// 仅在首次连接学习到指纹（`learned == true`）时返回需持久化的新指纹。
    pub(crate) fn learned_fingerprint(&self) -> Option<String> {
        if self.learned {
            self.observed.clone()
        } else {
            None
        }
    }

    pub(crate) fn take_mismatch(&mut self) -> Option<(String, String)> {
        self.mismatch.take()
    }
}

#[derive(Default)]
struct AbortWakers {
    read: Option<Waker>,
    write: Option<Waker>,
}

/// 建连取消信号：用于在 KEX / 认证 / 打开 shell 超时或任务取消时立即唤醒并中止底层流，
/// 防止 `russh` 内部 `Session::run` 任务与 TCP socket 泄漏。
#[derive(Default)]
pub(crate) struct AbortSignal {
    aborted: AtomicBool,
    disarmed: AtomicBool,
    wakers: Mutex<AbortWakers>,
}

impl AbortSignal {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub(crate) fn is_aborted(&self) -> bool {
        self.aborted.load(Ordering::Acquire)
    }

    pub(crate) fn abort(&self) {
        let (read_waker, write_waker) = {
            let mut wakers = self
                .wakers
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            self.aborted.store(true, Ordering::Release);
            (wakers.read.take(), wakers.write.take())
        };
        if let Some(waker) = read_waker {
            waker.wake();
        }
        if let Some(waker) = write_waker {
            waker.wake();
        }
    }

    pub(crate) fn disarm(&self) {
        self.disarmed.store(true, Ordering::Release);
        let mut wakers = self
            .wakers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        wakers.read = None;
        wakers.write = None;
    }

    fn register_read_waker(&self, waker: &Waker) -> bool {
        if self.disarmed.load(Ordering::Acquire) {
            return self.is_aborted();
        }
        let mut wakers = self
            .wakers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.aborted.load(Ordering::Acquire) {
            return true;
        }
        if !wakers
            .read
            .as_ref()
            .is_some_and(|existing| existing.will_wake(waker))
        {
            wakers.read = Some(waker.clone());
        }
        false
    }

    fn register_write_waker(&self, waker: &Waker) -> bool {
        if self.disarmed.load(Ordering::Acquire) {
            return self.is_aborted();
        }
        let mut wakers = self
            .wakers
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.aborted.load(Ordering::Acquire) {
            return true;
        }
        if !wakers
            .write
            .as_ref()
            .is_some_and(|existing| existing.will_wake(waker))
        {
            wakers.write = Some(waker.clone());
        }
        false
    }
}

fn abort_io_error() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "ssh connect cancelled")
}

/// 可外部取消的异步字节流包装（兼容 `russh::client::connect_stream`）。
pub(crate) struct AbortableStream<S> {
    inner: S,
    signal: Arc<AbortSignal>,
}

impl<S> AbortableStream<S> {
    pub(crate) fn new(inner: S, signal: Arc<AbortSignal>) -> Self {
        Self { inner, signal }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for AbortableStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.signal.is_aborted() {
            return Poll::Ready(Err(abort_io_error()));
        }
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Pending => {
                if self.signal.register_read_waker(cx.waker()) {
                    Poll::Ready(Err(abort_io_error()))
                } else {
                    Poll::Pending
                }
            }
            ready => ready,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for AbortableStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.signal.is_aborted() {
            return Poll::Ready(Err(abort_io_error()));
        }
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Pending => {
                if self.signal.register_write_waker(cx.waker()) {
                    Poll::Ready(Err(abort_io_error()))
                } else {
                    Poll::Pending
                }
            }
            ready => ready,
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.signal.is_aborted() {
            return Poll::Ready(Err(abort_io_error()));
        }
        match Pin::new(&mut self.inner).poll_flush(cx) {
            Poll::Pending => {
                if self.signal.register_write_waker(cx.waker()) {
                    Poll::Ready(Err(abort_io_error()))
                } else {
                    Poll::Pending
                }
            }
            ready => ready,
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.signal.is_aborted() {
            return Poll::Ready(Err(abort_io_error()));
        }
        match Pin::new(&mut self.inner).poll_shutdown(cx) {
            Poll::Pending => {
                if self.signal.register_write_waker(cx.waker()) {
                    Poll::Ready(Err(abort_io_error()))
                } else {
                    Poll::Pending
                }
            }
            ready => ready,
        }
    }
}

struct ConnectAbortGuard {
    signal: Arc<AbortSignal>,
    armed: bool,
}

impl ConnectAbortGuard {
    fn new(signal: Arc<AbortSignal>) -> Self {
        Self {
            signal,
            armed: true,
        }
    }

    fn disarm(mut self) {
        self.armed = false;
        self.signal.disarm();
    }
}

impl Drop for ConnectAbortGuard {
    fn drop(&mut self) {
        if self.armed {
            self.signal.abort();
        }
    }
}

pub struct SshClientHandler {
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
    // 若为公钥认证，建连前在阻塞池加载并解密本机私钥，缺失或口令错误可立即失败。
    let prepared_auth = prepare_auth(&target.auth).await?;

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

    let socket = tokio::net::TcpStream::connect(target.addr.socket_addr())
        .await
        .map_err(|error| RemoteConnectError::Unreachable(error.to_string()))?;
    if config.nodelay
        && let Err(error) = socket.set_nodelay(true)
    {
        tracing::warn!(%error, "set_nodelay() failed on SSH TCP stream");
    }

    let abort_signal = AbortSignal::new();
    let abort_guard = ConnectAbortGuard::new(Arc::clone(&abort_signal));
    let stream = AbortableStream::new(socket, abort_signal);

    let mut handle = match client::connect_stream(config, stream, handler).await {
        Ok(handle) => handle,
        Err(error) => {
            drop(abort_guard);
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

    let auth_result = match prepared_auth {
        PreparedAuth::Password(password) => {
            authenticate_with_password_fallback(&mut handle, &target.username, &password).await
        }
        PreparedAuth::PublicKey(key) => {
            authenticate_with_publickey(&mut handle, &target.username, key).await
        }
    };
    if let Err(error) = auth_result {
        let _ = tokio::time::timeout(
            SSH_DISCONNECT_GRACE,
            handle.disconnect(Disconnect::ByApplication, "", "en"),
        )
        .await;
        return Err(error);
    }

    let cols = target.cols.max(1);
    let rows = target.rows.max(1);
    let (channel, early_output, windows_shell) =
        match super::shell::open_interactive_shell(&handle, target.os, cols, rows).await {
            Ok(result) => result,
            Err(error) => {
                let _ = tokio::time::timeout(
                    SSH_DISCONNECT_GRACE,
                    handle.disconnect(Disconnect::ByApplication, "", "en"),
                )
                .await;
                return Err(error);
            }
        };

    // 建连、认证与交互式 shell 均已就绪，解除建连阶段的中止守卫，交由会话泵接管生命周期。
    abort_guard.disarm();

    let learned_fingerprint = host_key
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .learned_fingerprint();

    let handle = Arc::new(handle);
    let pump_handle = Arc::clone(&handle);
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (start_tx, start_rx) = oneshot::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let pump_closed = Arc::clone(&closed);

    let task = tokio::spawn(async move {
        run_io_pump(
            pump_handle,
            channel,
            early_output,
            start_rx,
            cmd_rx,
            pump_closed,
            on_event,
        )
        .await;
    });

    Ok(RemoteConnectOutcome {
        session: RemoteSshSession::from_parts_with_start_gate(
            cmd_tx,
            start_tx,
            task,
            closed,
            (cols, rows),
            token,
            Some(handle),
            windows_shell,
        ),
        learned_fingerprint,
    })
}

fn classify_connect_error(error: russh::Error) -> RemoteConnectError {
    match error {
        russh::Error::IO(io_err) => RemoteConnectError::Unreachable(io_err.to_string()),
        other => RemoteConnectError::Protocol(other.to_string()),
    }
}

fn map_auth_error(error: russh::Error) -> RemoteConnectError {
    match error {
        russh::Error::RecvError | russh::Error::Disconnect => RemoteConnectError::AuthFailed,
        other => RemoteConnectError::Protocol(other.to_string()),
    }
}

/// 仅当服务端明确未提供 `password`（`remaining_methods` 不含 `Password` 且含 `KeyboardInteractive`），
/// 且并非多因子认证中间态（`partial_success == false`）时，才回退 `keyboard-interactive`。
pub(crate) fn should_fallback_to_kbd_int(result: &AuthResult) -> bool {
    matches!(
        result,
        AuthResult::Failure {
            remaining_methods,
            partial_success: false,
        } if remaining_methods.contains(&MethodKind::KeyboardInteractive)
            && !remaining_methods.contains(&MethodKind::Password)
    )
}

/// 生成单轮 `keyboard-interactive` 应答：
/// - 空提示列表回传空向量并继续等待下一轮；
/// - 仅对首个非回显单提示发送一次密码；
/// - 出现回显提示、多提示或重复非空提示时立即拒绝，避免把密码发给 OTP/MFA 或重复尝试。
pub(crate) fn build_kbd_int_answers(
    prompts: &[Prompt],
    password: &str,
    password_sent: &mut bool,
) -> Result<Vec<String>, RemoteConnectError> {
    if prompts.is_empty() {
        return Ok(Vec::new());
    }
    if *password_sent || prompts.len() > 1 || prompts.iter().any(|prompt| prompt.echo) {
        return Err(RemoteConnectError::AuthFailed);
    }
    *password_sent = true;
    Ok(vec![password.to_string()])
}

enum PreparedAuth {
    Password(String),
    PublicKey(Arc<PrivateKey>),
}

async fn prepare_auth(auth: &RemoteAuth) -> Result<PreparedAuth, RemoteConnectError> {
    match auth {
        RemoteAuth::Password(password) => Ok(PreparedAuth::Password(password.clone())),
        RemoteAuth::PublicKey {
            private_key_path,
            passphrase,
        } => {
            let path = private_key_path.clone();
            let pass = passphrase.clone();
            let key = tokio::task::spawn_blocking(move || {
                load_private_key_blocking(&path, pass.as_deref())
            })
            .await
            .map_err(|error| RemoteConnectError::PrivateKeyInvalid(error.to_string()))??;
            Ok(PreparedAuth::PublicKey(key))
        }
    }
}

/// 私钥文件读取大小上限（1 MiB），防止误配超大文件或设备导致 OOM/阻塞。
const MAX_PRIVATE_KEY_BYTES: u64 = 1024 * 1024;

/// 同步读取并解码本机私钥文件（供 `spawn_blocking` 与单元测试调用）。
pub(crate) fn load_private_key_blocking(
    raw_path: &str,
    passphrase: Option<&str>,
) -> Result<Arc<PrivateKey>, RemoteConnectError> {
    use std::io::Read as _;

    let trimmed = raw_path.trim();
    let expanded = crate::config::remote::expand_private_key_path(trimmed)
        .map_err(RemoteConnectError::PrivateKeyInvalid)?;
    let meta = match std::fs::metadata(&expanded) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RemoteConnectError::PrivateKeyNotFound(trimmed.to_string()));
        }
        Err(error) => {
            return Err(RemoteConnectError::PrivateKeyInvalid(error.to_string()));
        }
    };
    if meta.is_dir() {
        return Err(RemoteConnectError::PrivateKeyInvalid(
            "path is a directory".into(),
        ));
    }
    if !meta.is_file() {
        return Err(RemoteConnectError::PrivateKeyInvalid(
            "path is not a regular file".into(),
        ));
    }
    if meta.len() > MAX_PRIVATE_KEY_BYTES {
        return Err(RemoteConnectError::PrivateKeyInvalid(
            "private key file is too large".into(),
        ));
    }
    let file = match std::fs::File::open(&expanded) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(RemoteConnectError::PrivateKeyNotFound(trimmed.to_string()));
        }
        Err(error) => {
            return Err(RemoteConnectError::PrivateKeyInvalid(error.to_string()));
        }
    };
    let mut bytes = Vec::new();
    file.take(MAX_PRIVATE_KEY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| RemoteConnectError::PrivateKeyInvalid(error.to_string()))?;
    if bytes.len() as u64 > MAX_PRIVATE_KEY_BYTES {
        return Err(RemoteConnectError::PrivateKeyInvalid(
            "private key file is too large".into(),
        ));
    }
    let content = String::from_utf8(bytes).map_err(|_| {
        RemoteConnectError::PrivateKeyInvalid("private key is not valid UTF-8".into())
    })?;
    if content.trim().is_empty() {
        return Err(RemoteConnectError::PrivateKeyInvalid(
            "private key file is empty".into(),
        ));
    }
    let secret = russh::keys::decode_secret_key(&content, passphrase)
        .map_err(|error| map_key_decode_error(&content, error, passphrase.is_some()))?;
    Ok(Arc::new(secret))
}

fn map_key_decode_error(
    content: &str,
    error: russh::keys::Error,
    had_passphrase: bool,
) -> RemoteConnectError {
    if matches!(error, russh::keys::Error::KeyIsEncrypted) {
        return RemoteConnectError::PrivateKeyPassphraseRequired;
    }
    // 传入口令但解码失败时，用无口令探测确认文件本身是否为合法加密私钥：
    // 精确覆盖 OpenSSH (SshKey::Crypto) 与 PKCS#5 (Unpad) 错口令，且不误判损坏私钥。
    if had_passphrase
        && matches!(
            russh::keys::decode_secret_key(content, None),
            Err(russh::keys::Error::KeyIsEncrypted)
        )
    {
        return RemoteConnectError::PrivateKeyPassphraseRequired;
    }
    RemoteConnectError::PrivateKeyInvalid(error.to_string())
}

/// 使用已解码的本机私钥执行 `publickey` 认证；RSA 私钥自动协商服务端最佳 SHA-2 算法。
async fn authenticate_with_publickey(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    key: Arc<PrivateKey>,
) -> Result<(), RemoteConnectError> {
    let hash_alg = if matches!(key.algorithm(), Algorithm::Rsa { .. }) {
        handle
            .best_supported_rsa_hash()
            .await
            .map_err(classify_connect_error)?
            .flatten()
    } else {
        None
    };
    let key_with_hash = PrivateKeyWithHashAlg::new(key, hash_alg);
    let result = handle
        .authenticate_publickey(username, key_with_hash)
        .await
        .map_err(map_auth_error)?;
    if result.success() {
        Ok(())
    } else {
        Err(RemoteConnectError::AuthFailed)
    }
}

/// 先走标准 `password` 认证；若服务端不支持 `password` 且允许 `keyboard-interactive`（macOS PAM 常见），自动回退 PAM 问答。
async fn authenticate_with_password_fallback(
    handle: &mut client::Handle<SshClientHandler>,
    username: &str,
    password: &str,
) -> Result<(), RemoteConnectError> {
    let result = handle
        .authenticate_password(username, password)
        .await
        .map_err(map_auth_error)?;
    if result.success() {
        return Ok(());
    }
    if !should_fallback_to_kbd_int(&result) {
        return Err(RemoteConnectError::AuthFailed);
    }

    let mut response = handle
        .authenticate_keyboard_interactive_start(username, None)
        .await
        .map_err(map_auth_error)?;
    let mut password_sent = false;

    for _ in 0..MAX_KBD_INT_ROUNDS {
        match response {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(RemoteConnectError::AuthFailed);
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = build_kbd_int_answers(&prompts, password, &mut password_sent)?;
                response = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await
                    .map_err(map_auth_error)?;
            }
        }
    }
    Err(RemoteConnectError::AuthFailed)
}

/// 建连阶段请求确认前允许缓存的早期输出字节上限（256 KiB），避免异常服务端打满内存。
const EARLY_OUTPUT_MAX_BYTES: usize = 256 * 1024;

pub(crate) async fn wait_channel_request_success(
    channel: &mut russh::Channel<client::Msg>,
    request_name: &str,
    early_output: &mut Vec<Vec<u8>>,
) -> Result<(), RemoteConnectError> {
    let mut buffered_bytes: usize = early_output.iter().map(Vec::len).sum();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure) => {
                return Err(RemoteConnectError::Protocol(format!(
                    "remote server rejected {request_name} request"
                )));
            }
            Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                if !data.is_empty() && buffered_bytes < EARLY_OUTPUT_MAX_BYTES {
                    let take = data.len().min(EARLY_OUTPUT_MAX_BYTES - buffered_bytes);
                    early_output.push(data[..take].to_vec());
                    buffered_bytes += take;
                }
            }
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                return Err(RemoteConnectError::Protocol(format!(
                    "remote channel closed while waiting for {request_name} confirmation"
                )));
            }
            Some(_) => {}
        }
    }
}

/// 等待宿主调用 [`RemoteSshSession::start`] 放行事件投递；若 `start_tx` 在启动前被丢弃则返回 `false`。
pub(crate) async fn wait_start_gate(
    start_rx: oneshot::Receiver<()>,
    early_output: Vec<Vec<u8>>,
    closed: &AtomicBool,
    on_event: impl Fn(PtyEvent),
) -> bool {
    if start_rx.await.is_err() {
        return false;
    }
    for chunk in early_output {
        if !closed.load(Ordering::Acquire) && !chunk.is_empty() {
            on_event(PtyEvent::Output(chunk));
        }
    }
    true
}

async fn run_io_pump(
    handle: Arc<client::Handle<SshClientHandler>>,
    channel: russh::Channel<client::Msg>,
    early_output: Vec<Vec<u8>>,
    start_rx: oneshot::Receiver<()>,
    mut cmd_rx: mpsc::UnboundedReceiver<RemoteCommand>,
    closed: Arc<AtomicBool>,
    on_event: impl Fn(PtyEvent) + Send + 'static,
) {
    let on_event = Mutex::new(on_event);
    let emit = |event: PtyEvent| {
        let cb = on_event
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        cb(event);
    };

    let (mut read_half, write_half) = channel.split();
    let started = wait_start_gate(start_rx, early_output, &closed, &emit).await;

    if started {
        let read_closed = Arc::clone(&closed);
        let read_loop = async {
            while let Some(msg) = read_half.wait().await {
                match msg {
                    ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }
                        if !read_closed.load(Ordering::Acquire) && !data.is_empty() =>
                    {
                        emit(PtyEvent::Output(data.to_vec()));
                    }
                    ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => {}
                }
            }
        };

        let write_loop = async {
            while let Some(cmd) = cmd_rx.recv().await {
                match cmd {
                    RemoteCommand::Write(bytes) => {
                        if write_half.data(&bytes[..]).await.is_err() {
                            break;
                        }
                    }
                    RemoteCommand::Resize { cols, rows } => {
                        if write_half
                            .window_change(u32::from(cols), u32::from(rows), 0, 0)
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    RemoteCommand::Disconnect => break,
                }
            }
        };

        tokio::select! {
            () = read_loop => {}
            () = write_loop => {}
        }
    }

    drop(read_half);
    let _ = tokio::time::timeout(SSH_DISCONNECT_GRACE, write_half.close()).await;
    let _ = tokio::time::timeout(
        SSH_DISCONNECT_GRACE,
        handle.disconnect(Disconnect::ByApplication, "", "en"),
    )
    .await;

    // 仅在已启动且为远端自然退出/断网时通知事件循环；宿主主动 kill/shutdown 或未启动即丢弃均不发退出事件。
    if started && !closed.swap(true, Ordering::AcqRel) {
        emit(PtyEvent::Exited);
    }
}
