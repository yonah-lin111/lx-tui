//! ACP 子进程托管与 5 步防孤儿回收状态机。
//!
//! 每个外部 Agent 实例独占一个 ACP 子进程与进程组：
//! - `stdin` / `stdout` / `stderr` 后台循环在 [`io`] 子模块运行；
//! - `shutdown()` 按 5 步顺序清理进程并收割，[`AcpChildGuard`] 在未收割被 Drop 时兜底强杀进程组。

mod io;

use std::collections::{HashMap, VecDeque};
use std::ffi::OsStr;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::Value;
use tokio::process::{Child, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use self::io::{
    PendingMap, SessionRoute, SessionRouters, SharedStderrTail, SharedWriteTx, StdoutReaderCtx,
    dispatch_process_exited, fail_all_pending, read_stderr_tail, run_stderr_reader,
    run_stdout_reader, run_writer,
};
use super::protocol::{self, encode_notification, encode_request};
use super::{AcpCapabilities, AcpEvent, AcpModelConfig};

/// `initialize` 握手超时（秒）。
const INITIALIZE_TIMEOUT: Duration = Duration::from_secs(15);
/// `shutdown` Step 2：`session/close` 最长等待时间。
const SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_millis(800);
/// `shutdown` Step 3：等待 writer 任务关闭 stdin 的上限。
const WRITER_DRAIN_TIMEOUT: Duration = Duration::from_millis(200);
/// `shutdown` Step 4：关闭 stdin 后等待子进程优雅退出的时间。
const GRACEFUL_EXIT_TIMEOUT: Duration = Duration::from_millis(1500);
/// `shutdown` Step 5：发送 SIGTERM 后等待进程组退出的时间。
const SIGTERM_WAIT_TIMEOUT: Duration = Duration::from_millis(300);
/// `shutdown` Step 5：发送 SIGKILL 后等待收割僵尸的兜底时间。
const SIGKILL_REAP_TIMEOUT: Duration = Duration::from_secs(2);

/// Drop 安全网：若子进程未经正常收割便析构，同步强杀其独立进程组防止孤儿进程。
#[derive(Debug)]
pub struct AcpChildGuard {
    /// 隔离进程组组长 PID；`0` 表示已收割或已解除警戒。
    pid: Arc<AtomicU32>,
}

impl AcpChildGuard {
    /// 构造守卫（`None` 表示尚未取得 PID，不触发信号）。
    pub fn new(pid: Option<u32>) -> Self {
        Self {
            pid: Arc::new(AtomicU32::new(pid.unwrap_or(0))),
        }
    }

    /// 供后台收割逻辑共享的 PID 原子句柄（收割后写 `0` 解除警戒）。
    fn shared_pid(&self) -> Arc<AtomicU32> {
        Arc::clone(&self.pid)
    }

    /// 进程已被正常收割后解除警戒，避免 OS PID 复用后误杀。
    pub fn disarm(&self) {
        self.pid.store(0, Ordering::Release);
    }

    /// 读取当前受保护的 PID（已解除返回 `None`）。
    pub fn pid(&self) -> Option<u32> {
        let raw = self.pid.load(Ordering::Acquire);
        (raw != 0).then_some(raw)
    }
}

impl Drop for AcpChildGuard {
    fn drop(&mut self) {
        let pid = self.pid.swap(0, Ordering::AcqRel);
        if pid != 0 {
            crate::platform::force_kill_process_group_pid(pid);
        }
    }
}

/// 清除超时的 pending RPC 条目，避免被 `timeout` 取消后泄漏表项。
struct PendingRequestGuard {
    id: u64,
    pending: PendingMap,
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = self.pending.lock() {
            map.remove(&self.id);
        }
    }
}

/// 面向单个外部 Coding Agent 实例的 ACP 客户端句柄。
pub struct AcpClient {
    child: Arc<AsyncMutex<Option<Child>>>,
    write_tx: SharedWriteTx,
    writer_task: StdMutex<Option<JoinHandle<()>>>,
    reader_tasks: StdMutex<Vec<JoinHandle<()>>>,
    pending: PendingMap,
    next_id: AtomicU64,
    capabilities: AcpCapabilities,
    event_tx: mpsc::UnboundedSender<AcpEvent>,
    session_routers: SessionRouters,
    /// 一旦注册过会话路由即视为多路复用模式（未命中 `session_id` 时不再回退 `event_tx`）。
    multiplexed: Arc<AtomicBool>,
    /// 是否由进程池托管（非池化客户端释放时跳过池槽锁）。
    pooled: AtomicBool,
    /// 进程池租约计数（持有中的会话/在途初始化数量，归零时方可安全回收进程）。
    session_leases: AtomicUsize,
    /// stdout 读端是否已关闭（EOF 瞬间即置位，早于 `exit_emitted` 避免存活误判）。
    stdout_closed: Arc<AtomicBool>,
    /// 串行化共享客户端的 `shutdown()` 调用，防止并发截断优雅关闭流程。
    shutdown_lock: AsyncMutex<()>,
    shutdown_tx: watch::Sender<bool>,
    exit_emitted: Arc<AtomicBool>,
    reaped_exit_code: Arc<StdMutex<Option<Option<i32>>>>,
    stderr_tail: SharedStderrTail,
    guard: AcpChildGuard,
}

impl Drop for AcpClient {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut tx) = self.write_tx.lock() {
            *tx = None;
        }
        if let Ok(mut slot) = self.writer_task.lock()
            && let Some(handle) = slot.take()
        {
            handle.abort();
        }
        if let Ok(mut list) = self.reader_tasks.lock() {
            for handle in list.drain(..) {
                handle.abort();
            }
        }
    }
}

impl AcpClient {
    /// 启动隔离进程组中的 ACP 子进程，拉起读写后台任务并完成 `initialize` 握手。
    pub async fn spawn(
        program: impl AsRef<OsStr>,
        args: &[&str],
        cwd: impl AsRef<Path>,
        event_tx: mpsc::UnboundedSender<AcpEvent>,
    ) -> Result<Self, String> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(cwd.as_ref())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        crate::platform::configure_background_pipe_command(&mut cmd);
        crate::platform::configure_isolated_process_group(&mut cmd);

        let mut child = cmd
            .spawn()
            .map_err(|err| format!("failed to spawn ACP process: {err}"))?;
        let guard = AcpChildGuard::new(child.id());

        let (Some(stdin), Some(stdout), Some(stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            reap_before_init(&mut child, &guard).await;
            return Err("ACP child missing piped stdio".to_string());
        };

        let child_arc = Arc::new(AsyncMutex::new(Some(child)));
        let (tx, rx) = mpsc::unbounded_channel::<String>();
        let write_tx: SharedWriteTx = Arc::new(StdMutex::new(Some(tx)));
        let pending: PendingMap = Arc::new(StdMutex::new(HashMap::new()));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let exit_emitted = Arc::new(AtomicBool::new(false));
        let reaped_exit_code = Arc::new(StdMutex::new(None));
        let stderr_tail: SharedStderrTail = Arc::new(StdMutex::new(VecDeque::new()));
        let session_routers: SessionRouters = Arc::new(StdMutex::new(HashMap::new()));
        let multiplexed = Arc::new(AtomicBool::new(false));
        let stdout_closed = Arc::new(AtomicBool::new(false));

        let writer_handle = tokio::spawn(run_writer(stdin, rx));
        let stderr_handle = tokio::spawn(run_stderr_reader(stderr, Arc::clone(&stderr_tail)));
        let stdout_handle = tokio::spawn(run_stdout_reader(StdoutReaderCtx {
            stdout,
            write_tx: Arc::clone(&write_tx),
            pending: Arc::clone(&pending),
            event_tx: event_tx.clone(),
            session_routers: Arc::clone(&session_routers),
            multiplexed: Arc::clone(&multiplexed),
            stdout_closed: Arc::clone(&stdout_closed),
            shutdown_rx,
            child: Arc::clone(&child_arc),
            guard_pid: guard.shared_pid(),
            exit_emitted: Arc::clone(&exit_emitted),
            reaped_exit_code: Arc::clone(&reaped_exit_code),
            stderr_tail: Arc::clone(&stderr_tail),
        }));

        let mut client = Self {
            child: child_arc,
            write_tx,
            writer_task: StdMutex::new(Some(writer_handle)),
            reader_tasks: StdMutex::new(vec![stdout_handle, stderr_handle]),
            pending,
            next_id: AtomicU64::new(0),
            capabilities: AcpCapabilities::default(),
            event_tx,
            session_routers,
            multiplexed,
            pooled: AtomicBool::new(false),
            session_leases: AtomicUsize::new(0),
            stdout_closed,
            shutdown_lock: AsyncMutex::new(()),
            shutdown_tx,
            exit_emitted,
            reaped_exit_code,
            stderr_tail,
            guard,
        };

        let init_result = match tokio::time::timeout(
            INITIALIZE_TIMEOUT,
            client.request("initialize", protocol::initialize_params()),
        )
        .await
        {
            Ok(Ok(val)) => protocol::parse_initialize_result(&val),
            Ok(Err(err)) => Err(err),
            Err(_) => Err("ACP `initialize` timed out".to_string()),
        };

        match init_result {
            Ok(caps) => {
                client.capabilities = caps;
                Ok(client)
            }
            Err(err) => {
                let tail = read_stderr_tail(&client.stderr_tail);
                client.shutdown(None).await;
                if let Some(tail) = tail {
                    Err(format!("ACP initialize failed: {err} (stderr: {tail})"))
                } else {
                    Err(format!("ACP initialize failed: {err}"))
                }
            }
        }
    }

    /// 协商后的 ACP 能力。
    pub fn capabilities(&self) -> &AcpCapabilities {
        &self.capabilities
    }

    /// 当前托管子进程组 PID（已收割则返回 `None`）。
    pub fn pid(&self) -> Option<u32> {
        self.guard.pid()
    }

    /// 新建 ACP 会话并返回 `sessionId`（丢弃响应中的模型配置，供旧调用方使用）。
    pub async fn session_new(&self, cwd: impl AsRef<Path>) -> Result<String, String> {
        self.session_new_with_config(cwd)
            .await
            .map(|(session_id, _)| session_id)
    }

    /// 新建 ACP 会话，同时返回 `session/new` 响应中的模型配置（如有）。
    pub async fn session_new_with_config(
        &self,
        cwd: impl AsRef<Path>,
    ) -> Result<(String, Option<AcpModelConfig>), String> {
        let cwd_text = cwd.as_ref().to_string_lossy().into_owned();
        let res = self
            .request("session/new", protocol::session_new_params(&cwd_text))
            .await?;
        let session_id = protocol::parse_session_id(&res)?;
        Ok((session_id, protocol::parse_model_config(&res)))
    }

    /// 通过 `session/load` 恢复既有 ACP 会话上下文（丢弃响应中的模型配置）。
    pub async fn session_load(
        &self,
        session_id: &str,
        cwd: impl AsRef<Path>,
    ) -> Result<(), String> {
        self.session_load_with_config(session_id, cwd)
            .await
            .map(|_| ())
    }

    /// 通过 `session/load` 恢复会话，同时返回响应中的模型配置（如有）。
    pub async fn session_load_with_config(
        &self,
        session_id: &str,
        cwd: impl AsRef<Path>,
    ) -> Result<Option<AcpModelConfig>, String> {
        let cwd_text = cwd.as_ref().to_string_lossy().into_owned();
        let res = self
            .request(
                "session/load",
                protocol::session_load_params(session_id, &cwd_text),
            )
            .await?;
        Ok(protocol::parse_model_config(&res))
    }

    /// 切换 ACP 会话模型（`session/set_config_option`），若服务端未实现则回退 `session/set_model`。
    ///
    /// 若 `model` 携带 `#<effort>` 后缀（如 `company/ds#high`），按 OpenCode ACP 协议拆成两步：
    /// 先设 `configId = "model"`（基础模型），再设 `configId = "effort"`（思考等级）。
    /// 若切回无思考等级的模型（或 `#default`）且远端仍携带旧 `#effort`，补发 `"default"` 复位。
    pub async fn session_set_model(
        &self,
        session_id: &str,
        model: &str,
    ) -> Result<Option<AcpModelConfig>, String> {
        let (base_model, effort) = protocol::split_model_and_effort(model);
        let mut config = match self
            .request(
                "session/set_config_option",
                protocol::session_set_model_params(session_id, base_model),
            )
            .await
        {
            Ok(res) => protocol::parse_model_config(&res),
            Err(err) if should_fallback_legacy_set_model(&err) => {
                let legacy_res = self
                    .request(
                        "session/set_model",
                        protocol::session_set_model_legacy_params(session_id, base_model),
                    )
                    .await?;
                Some(
                    protocol::parse_model_config(&legacy_res).unwrap_or(AcpModelConfig {
                        current: Some(base_model.to_string()),
                        options: Vec::new(),
                    }),
                )
            }
            Err(err) => return Err(err),
        };
        if let Some(effort) = effort {
            match self
                .request(
                    "session/set_config_option",
                    protocol::session_set_effort_params(session_id, effort),
                )
                .await
            {
                Ok(effort_res) => {
                    if let Some(updated) = protocol::parse_model_config(&effort_res) {
                        config = Some(updated);
                        if let Some(cfg) = config.as_mut()
                            && let Some(cur) = cfg.current.as_deref()
                            && !cur.contains('#')
                        {
                            cfg.current = Some(format!("{cur}#{effort}"));
                        }
                    } else if let Some(cfg) = config.as_mut()
                        && cfg.current.is_some()
                    {
                        cfg.current = Some(format!("{base_model}#{effort}"));
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        target: "lx::hybrid",
                        acp_session_id = %session_id,
                        model = %base_model,
                        effort = %effort,
                        error = %err,
                        "external ACP session_set_effort returned warning"
                    );
                }
            }
        } else if config
            .as_ref()
            .and_then(|c| c.current.as_deref())
            .is_some_and(|cur| cur.contains('#'))
        {
            match self
                .request(
                    "session/set_config_option",
                    protocol::session_set_effort_params(session_id, "default"),
                )
                .await
            {
                Ok(effort_res) => {
                    if let Some(updated) = protocol::parse_model_config(&effort_res) {
                        config = Some(updated);
                    } else if let Some(cfg) = config.as_mut()
                        && let Some(cur) = cfg.current.as_deref()
                        && let Some((base, _)) = cur.split_once('#')
                    {
                        cfg.current = Some(base.to_string());
                    }
                }
                Err(err) => {
                    tracing::warn!(
                        target: "lx::hybrid",
                        acp_session_id = %session_id,
                        model = %base_model,
                        effort = "default",
                        error = %err,
                        "external ACP session_set_effort reset returned warning"
                    );
                }
            }
        }
        Ok(config)
    }

    /// 向 ACP 会话提交一轮用户输入并等待响应中的 `stopReason`。
    pub async fn session_prompt(&self, session_id: &str, text: &str) -> Result<String, String> {
        let res = self
            .request(
                "session/prompt",
                protocol::session_prompt_params(session_id, text),
            )
            .await?;
        Ok(protocol::parse_stop_reason(&res))
    }

    /// 发送 `session/cancel` 通知打断当前进行中的轮次。
    pub fn session_cancel(&self, session_id: &str) -> Result<(), String> {
        let line = encode_notification(
            "session/cancel",
            protocol::session_cancel_params(session_id),
        )?;
        self.send_line(line)
    }

    /// 请求关闭指定 ACP 会话。
    pub async fn session_close(&self, session_id: &str) -> Result<(), String> {
        let _ = self
            .request("session/close", protocol::session_close_params(session_id))
            .await?;
        Ok(())
    }

    /// 注册单个 ACP 会话的事件路由（用于多会话复用同一 ACP 子进程）；
    /// 进程已退出或 `session_id` 为空时拒绝注册并返回 `false`。
    pub fn register_session(&self, session_id: &str, tx: mpsc::UnboundedSender<AcpEvent>) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() || !self.is_alive() {
            return false;
        }
        self.multiplexed.store(true, Ordering::Release);
        let (cancel_tx, _) = watch::channel(false);
        if let Ok(mut map) = self.session_routers.lock() {
            if !self.is_alive() {
                return false;
            }
            if let Some(prev) = map.insert(
                sid.to_string(),
                SessionRoute {
                    event_tx: tx,
                    cancel_tx,
                },
            ) {
                let _ = prev.cancel_tx.send(true);
            }
            return true;
        }
        false
    }

    /// 注销单个 ACP 会话的事件路由并唤醒其挂起的反向请求协程。
    pub fn unregister_session(&self, session_id: &str) -> bool {
        let sid = session_id.trim();
        if sid.is_empty() {
            return false;
        }
        if let Some(route) = self
            .session_routers
            .lock()
            .ok()
            .and_then(|mut map| map.remove(sid))
        {
            let _ = route.cancel_tx.send(true);
            true
        } else {
            false
        }
    }

    /// 标记本客户端由进程池托管。
    pub fn mark_pooled(&self) {
        self.pooled.store(true, Ordering::Release);
    }

    /// 是否由进程池托管。
    pub fn is_pooled(&self) -> bool {
        self.pooled.load(Ordering::Acquire)
    }

    /// 当前已注册的复用会话数量。
    pub fn active_session_count(&self) -> usize {
        self.session_routers.lock().ok().map_or(0, |map| map.len())
    }

    /// 增加进程池租约计数（由进程池在锁内调用）。
    pub fn acquire_lease(&self) -> usize {
        self.session_leases.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// 减少进程池租约计数（下限为 0），返回释放后的剩余租约数。
    pub fn release_lease(&self) -> usize {
        let mut current = self.session_leases.load(Ordering::Acquire);
        loop {
            if current == 0 {
                return 0;
            }
            match self.session_leases.compare_exchange(
                current,
                current - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return current - 1,
                Err(actual) => current = actual,
            }
        }
    }

    /// 当前进程池租约计数。
    pub fn lease_count(&self) -> usize {
        self.session_leases.load(Ordering::Acquire)
    }

    /// 底层 ACP 子进程是否仍然存活且读写通道可用。
    pub fn is_alive(&self) -> bool {
        !self.stdout_closed.load(Ordering::Acquire)
            && !self.exit_emitted.load(Ordering::Acquire)
            && !*self.shutdown_tx.borrow()
            && self
                .write_tx
                .lock()
                .ok()
                .is_some_and(|g| g.as_ref().is_some_and(|tx| !tx.is_closed()))
    }

    /// 仅关闭单个 ACP 会话而不终止共享子进程（发送 `session/cancel` + 有界 `session/close` 并注销路由）。
    pub async fn close_session_only(&self, session_id: &str) {
        let sid = session_id.trim();
        if sid.is_empty() {
            return;
        }
        self.unregister_session(sid);
        // 让出一次调度，确保该会话挂起的权限/提问协程先发出 `cancelled` 回执。
        tokio::task::yield_now().await;
        if !self.is_alive() {
            return;
        }
        let _ = self.session_cancel(sid);
        let _ = tokio::time::timeout(SHUTDOWN_CLOSE_TIMEOUT, self.session_close(sid)).await;
    }

    /// 5 步防孤儿关闭：
    /// 1. 若有活跃会话先发 `session/cancel` 并唤醒挂起权限回传 `cancelled`；
    /// 2. 800ms 超时内尝试 `session/close`；
    /// 3. 关闭 stdin 写通道并等待 EOF 送达；
    /// 4. 最长等待 1500ms 优雅退出；
    /// 5. 超时则向进程组发 SIGTERM 等 300ms，仍未退出则 SIGKILL 进程组并收割。
    pub async fn shutdown(&self, active_session_id: Option<&str>) {
        let _shutdown_guard = self.shutdown_lock.lock().await;
        let _ = self.shutdown_tx.send(true);
        // 让出一次调度，确保挂起的权限协程有机会先发出 `cancelled` 回执。
        tokio::task::yield_now().await;

        if let Some(session_id) = active_session_id.filter(|s| !s.trim().is_empty()) {
            // Step 1：通知远端取消当前进行中的轮次。
            let _ = self.session_cancel(session_id);
            // Step 2：尽力优雅关闭 ACP 会话，超时或方法不支持时直接进入下一步。
            let _ =
                tokio::time::timeout(SHUTDOWN_CLOSE_TIMEOUT, self.session_close(session_id)).await;
        }

        // Step 3：置空写通道触发 writer 退出并关闭 ChildStdin（EOF）。
        if let Ok(mut tx) = self.write_tx.lock() {
            *tx = None;
        }
        let writer = self
            .writer_task
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        if let Some(handle) = writer {
            let _ = tokio::time::timeout(WRITER_DRAIN_TIMEOUT, handle).await;
        }

        // Step 4 & 5：等待子进程退出，否则按进程组 SIGTERM → SIGKILL 升级清理。
        let mut guard = self.child.lock().await;
        let mut final_exit_code = None;
        if let Some(child) = guard.as_mut() {
            final_exit_code = self.wait_or_escalate_child(child).await;
            if let Some(code) = final_exit_code
                && let Ok(mut slot) = self.reaped_exit_code.lock()
            {
                *slot = Some(code);
            }
            *guard = None;
        }
        drop(guard);

        fail_all_pending(&self.pending, "ACP client shut down");

        // 等待读写任务自然收尾；超时仅中止残余任务。
        let readers = self
            .reader_tasks
            .lock()
            .ok()
            .map(|mut list| std::mem::take(&mut *list))
            .unwrap_or_default();
        for handle in readers {
            let mut handle = handle;
            if tokio::time::timeout(Duration::from_millis(200), &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }

        if !self.exit_emitted.swap(true, Ordering::AcqRel) {
            let exit_code = final_exit_code.flatten().or_else(|| {
                self.reaped_exit_code
                    .lock()
                    .ok()
                    .and_then(|slot| *slot)
                    .flatten()
            });
            let stderr_tail = read_stderr_tail(&self.stderr_tail);
            dispatch_process_exited(
                &self.session_routers,
                &self.event_tx,
                exit_code,
                stderr_tail,
            );
        }
    }

    async fn wait_or_escalate_child(&self, child: &mut Child) -> Option<Option<i32>> {
        if let Ok(Some(status)) = child.try_wait() {
            self.guard.disarm();
            return Some(status.code());
        }

        // Step 4：等待 stdin EOF 后自然退出。
        if let Ok(Ok(status)) = tokio::time::timeout(GRACEFUL_EXIT_TIMEOUT, child.wait()).await {
            self.guard.disarm();
            return Some(status.code());
        }

        // Step 5a：SIGTERM 进程组，留出 300ms 清理时间。
        if let Some(pid) = child.id() {
            crate::platform::terminate_process_group(pid, false);
            if let Ok(Ok(status)) = tokio::time::timeout(SIGTERM_WAIT_TIMEOUT, child.wait()).await {
                self.guard.disarm();
                return Some(status.code());
            }
        }

        // Step 5b：SIGKILL 强制击杀整棵进程树并收割僵尸进程。
        crate::platform::force_kill_process_group(child);
        match tokio::time::timeout(SIGKILL_REAP_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => {
                self.guard.disarm();
                Some(status.code())
            }
            _ => {
                if let Ok(Some(status)) = child.try_wait() {
                    self.guard.disarm();
                    Some(status.code())
                } else {
                    None
                }
            }
        }
    }

    async fn request(&self, method: &str, params: Value) -> Result<Value, String> {
        if self.stdout_closed.load(Ordering::Acquire) {
            return Err(format!("ACP connection closed before `{method}` sent"));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let line = encode_request(id, method, params)?;
        let (tx, rx) = oneshot::channel();
        {
            let mut map = self
                .pending
                .lock()
                .map_err(|_| "ACP pending lock poisoned".to_string())?;
            if self.stdout_closed.load(Ordering::Acquire) {
                return Err(format!("ACP connection closed before `{method}` sent"));
            }
            map.insert(id, tx);
        }
        let _pending_guard = PendingRequestGuard {
            id,
            pending: Arc::clone(&self.pending),
        };
        if self.stdout_closed.load(Ordering::Acquire) {
            return Err(format!("ACP connection closed before `{method}` sent"));
        }
        self.send_line(line)?;
        match rx.await {
            Ok(result) => result,
            Err(_) => Err(format!("ACP connection closed before `{method}` replied")),
        }
    }

    fn send_line(&self, line: String) -> Result<(), String> {
        let sender = self
            .write_tx
            .lock()
            .map_err(|_| "ACP writer lock poisoned".to_string())?
            .clone();
        let Some(sender) = sender else {
            return Err("ACP stdin is closed".to_string());
        };
        sender
            .send(line)
            .map_err(|_| "ACP writer task stopped".to_string())
    }
}

async fn reap_before_init(child: &mut Child, guard: &AcpChildGuard) {
    crate::platform::force_kill_process_group(child);
    let _ = tokio::time::timeout(SIGKILL_REAP_TIMEOUT, child.wait()).await;
    guard.disarm();
}

/// 当 `session/set_config_option` 返回方法不存在或不支持 `configId = "model"` 时，回退 `session/set_model`。
fn should_fallback_legacy_set_model(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("-32601")
        || lower.contains("method not found")
        || lower.contains("not implemented")
        || lower.contains("not supported")
        || lower.contains("unsupported")
        || lower.contains("unknown method")
        || lower.contains("unknown config")
}
