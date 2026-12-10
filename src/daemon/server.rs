//! Daemon Loopback HTTP/1.1 + SSE 服务器与空闲/降载监管循环。

mod routes;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::net::TcpListener;
use tokio::sync::watch;

use super::bus::EventFeed;
use super::coordinator::{SessionCoordinator, engine};
use super::discovery::{
    DAEMON_LOCK_FILE_NAME, binary_fingerprint, daemon_dir_for_db, generate_bearer_token,
    read_service_info, remove_service_info, write_service_info_atomic,
};
use super::protocol::{
    DAEMON_IDLE_TIMEOUT_SECS, DAEMON_PROTOCOL_VERSION, SSE_HEARTBEAT_INTERVAL_SECS, ServiceInfo,
};

/// 退出收尾期间等待无头引擎线程完成子进程/MCP/持久化清理的上限。
const ENGINE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(8);
/// 前任 Daemon 正在退出收尾（无存活 `service.json`）时获取 `daemon.lock` 的短暂重试上限。
const LOCK_RETRY_TIMEOUT: Duration = Duration::from_secs(2);
const LOCK_RETRY_INTERVAL: Duration = Duration::from_millis(50);

/// 启动配置（生产使用默认 120s 空闲与 15s 心跳；测试可注入极短超时与临时目录）。
#[derive(Debug, Clone)]
pub struct DaemonServerConfig {
    pub db_path: PathBuf,
    pub daemon_dir: PathBuf,
    pub idle_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub supervisor_tick: Duration,
    pub attach_engine: bool,
}

impl DaemonServerConfig {
    pub fn for_db(db_path: &Path) -> Result<Self, String> {
        let daemon_dir = daemon_dir_for_db(db_path).map_err(|e| e.to_string())?;
        Ok(Self {
            db_path: db_path.to_path_buf(),
            daemon_dir,
            idle_timeout: Duration::from_secs(DAEMON_IDLE_TIMEOUT_SECS),
            heartbeat_interval: Duration::from_secs(SSE_HEARTBEAT_INTERVAL_SECS),
            supervisor_tick: Duration::from_secs(5),
            attach_engine: true,
        })
    }
}

/// 供路由与连接任务共享的服务上下文。
pub(super) struct ServerContext {
    pub token: String,
    pub coordinator: SessionCoordinator,
    pub heartbeat_interval: Duration,
    pub shutdown_tx: watch::Sender<bool>,
}

/// 已绑定并进入服务态的 Daemon 句柄（供测试与 `run_daemon_server` 使用）。
pub struct RunningServer {
    pub info: ServiceInfo,
    pub coordinator: SessionCoordinator,
    pub shutdown_tx: watch::Sender<bool>,
    pub task: tokio::task::JoinHandle<()>,
}

/// 启动 Daemon HTTP + SSE 服务（持有 `daemon.lock` 并原子写出 `service.json`）。
///
/// 若另一个并发进程已抢先持有 `daemon.lock`，返回 `Ok(None)`（调用方静默退出即可）。
pub async fn start_server(config: DaemonServerConfig) -> Result<Option<RunningServer>, String> {
    std::fs::create_dir_all(&config.daemon_dir)
        .map_err(|e| format!("failed to create daemon dir: {e}"))?;
    let lock_path = config.daemon_dir.join(DAEMON_LOCK_FILE_NAME);
    let Some(lock_guard) = acquire_daemon_lock(&lock_path, &config.daemon_dir).await? else {
        return Ok(None);
    };

    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("failed to bind daemon loopback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("failed to read local addr: {e}"))?
        .port();
    let token = generate_bearer_token()?;

    let bus = EventFeed::default();
    let coordinator = SessionCoordinator::new(config.db_path.clone(), bus);
    let engine_handle = if config.attach_engine {
        let handle = engine::spawn_headless_engine(config.db_path.clone(), coordinator.clone())?;
        coordinator.attach_engine(handle.tx.clone());
        Some(handle)
    } else {
        None
    };

    let info = ServiceInfo {
        pid: std::process::id(),
        port,
        token: token.clone(),
        db_path: config.db_path.to_string_lossy().into_owned(),
        binary_fingerprint: binary_fingerprint(),
        protocol_version: DAEMON_PROTOCOL_VERSION,
        started_at_ms: crate::db::now_ms(),
    };
    write_service_info_atomic(&config.daemon_dir, &info)
        .map_err(|e| format!("failed to write service.json: {e}"))?;

    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let ctx = Arc::new(ServerContext {
        token,
        coordinator: coordinator.clone(),
        heartbeat_interval: config.heartbeat_interval,
        shutdown_tx: shutdown_tx.clone(),
    });

    let daemon_dir = config.daemon_dir.clone();
    let idle_timeout = config.idle_timeout;
    let supervisor_tick = config.supervisor_tick;
    let task = tokio::spawn(async move {
        let _lock = lock_guard;
        let mut tick = tokio::time::interval(supervisor_tick);
        let mut idle_since: Option<Instant> = None;

        loop {
            tokio::select! {
                accepted = listener.accept() => {
                    match accepted {
                        Ok((stream, _)) => {
                            let conn_ctx = Arc::clone(&ctx);
                            let conn_shutdown = ctx.shutdown_tx.subscribe();
                            tokio::spawn(async move {
                                let _ = routes::handle_connection(stream, conn_ctx, conn_shutdown).await;
                            });
                        }
                        Err(err) => {
                            tracing::warn!(%err, "daemon accept failed");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    }
                }
                _ = shutdown_rx.changed() => {
                    if *shutdown_rx.borrow() {
                        break;
                    }
                }
                _ = tick.tick() => {
                    let work_idle = ctx.coordinator.is_work_idle();
                    if ctx.coordinator.is_draining() && work_idle {
                        tracing::info!("daemon draining complete; exiting");
                        let _ = ctx.shutdown_tx.send(true);
                        break;
                    }
                    let clients = ctx.coordinator.bus().subscriber_count();
                    if clients == 0 && work_idle {
                        let start = *idle_since.get_or_insert_with(Instant::now);
                        if start.elapsed() >= idle_timeout {
                            tracing::info!(?idle_timeout, "daemon idle timeout reached; exiting");
                            let _ = ctx.shutdown_tx.send(true);
                            break;
                        }
                    } else {
                        idle_since = None;
                    }
                }
            }
        }

        // 立即停收连接并摘除 `service.json`，避免退出收尾期间新客户端探测旧端口。
        drop(listener);
        remove_service_info(&daemon_dir);
        if let Some(handle) = engine_handle {
            let _ = handle.tx.send(engine::EngineCommand::Shutdown);
            let _ = tokio::time::timeout(
                ENGINE_SHUTDOWN_TIMEOUT,
                tokio::task::spawn_blocking(move || {
                    let _ = handle.join.join();
                }),
            )
            .await;
        }
        drop(_lock);
    });

    Ok(Some(RunningServer {
        info,
        coordinator,
        shutdown_tx,
        task,
    }))
}

async fn acquire_daemon_lock(
    lock_path: &Path,
    daemon_dir: &Path,
) -> Result<Option<crate::platform::FileGuard>, String> {
    let deadline = Instant::now() + LOCK_RETRY_TIMEOUT;
    loop {
        if let Some(guard) = crate::platform::try_lock_at_path(lock_path)
            .map_err(|e| format!("failed to open daemon lock: {e}"))?
        {
            return Ok(Some(guard));
        }
        // 若已有存活 `service.json`，说明另一个正常运行的 Daemon 持有锁，当前进程直接让出。
        if read_service_info(daemon_dir).is_some() || Instant::now() >= deadline {
            return Ok(None);
        }
        tokio::time::sleep(LOCK_RETRY_INTERVAL).await;
    }
}

async fn wait_for_termination_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let mut sigint = signal(SignalKind::interrupt()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
            _ = async {
                if let Some(ref mut s) = sigint {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// 生产入口：`lx daemon run --db <PATH>` 前景运行直到空闲退出或收到关停信号。
pub async fn run_daemon_server(db_path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let config = DaemonServerConfig::for_db(db_path)?;
    let Some(running) = start_server(config).await? else {
        // 另一个并发拉起的 Daemon 已胜出并持锁，当前进程静默正常退出。
        return Ok(());
    };
    let RunningServer {
        info,
        shutdown_tx,
        mut task,
        ..
    } = running;
    tracing::info!(
        pid = info.pid,
        port = info.port,
        db = %db_path.display(),
        "lx daemon listening"
    );
    tokio::select! {
        _ = &mut task => {}
        _ = wait_for_termination_signal() => {
            tracing::info!(
                pid = info.pid,
                "lx daemon received termination signal; shutting down"
            );
            let _ = shutdown_tx.send(true);
            let _ = task.await;
        }
    }
    Ok(())
}
