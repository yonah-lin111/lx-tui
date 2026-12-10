//! Daemon 发现、按 `db_path` 隔离目录、CSPRNG 令牌、版本漂移检测与按需拉起。

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};

use super::protocol::{
    ActiveSessionsResponse, DAEMON_PROTOCOL_VERSION, HealthResponse, ServiceInfo,
    SessionSnapshotResponse, ShutdownRequest,
};

/// `service.json` 文件名。
pub const SERVICE_FILE_NAME: &str = "service.json";
/// 进程级独占锁文件名。
pub const DAEMON_LOCK_FILE_NAME: &str = "daemon.lock";
/// 健康探测超时（短超时避免阻塞 TUI 启动）。
const HEALTH_TIMEOUT: Duration = Duration::from_millis(500);
/// 拉起新 Daemon 后等待就绪的总上限。
const SPAWN_READY_TIMEOUT: Duration = Duration::from_secs(3);
/// 等待旧 Daemon 释放锁并退出的上限。
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);
/// 轮询间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// `ensure_daemon` 的连接结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnsureOutcome {
    pub info: ServiceInfo,
    pub health: HealthResponse,
    /// 为真表示连接到了旧版本指纹的活跃 Daemon（不强杀、已下发 drain）。
    pub version_drift: bool,
    /// 为真表示本次调用实际拉起了新 Daemon；为假表示复用了已在运行的 Daemon。
    pub spawned: bool,
}

fn resolve_home_dir() -> io::Result<PathBuf> {
    crate::platform::home_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))
}

/// Daemon 运行时根目录：`~/.lx-t[-dev]/daemon/`。
pub fn daemon_root_dir() -> io::Result<PathBuf> {
    let home = resolve_home_dir()?;
    Ok(daemon_root_dir_in(
        &home,
        crate::platform::dev_environment(),
    ))
}

/// 可注入 `home` 与 `is_dev` 的 Daemon 根目录路径。
pub fn daemon_root_dir_in(home: &Path, is_dev: bool) -> PathBuf {
    let root = if is_dev { ".lx-t-dev" } else { ".lx-t" };
    home.join(root).join("daemon")
}

/// 按数据库路径计算隔离的 Daemon 运行时目录：
/// `~/.lx-t[-dev]/daemon/db-<fnv1a64(canonical_db_path)>/`。
pub fn daemon_dir_for_db(db_path: &Path) -> io::Result<PathBuf> {
    let home = resolve_home_dir()?;
    Ok(daemon_dir_for_db_in(
        &home,
        crate::platform::dev_environment(),
        db_path,
    ))
}

/// 可注入 `home` 与 `is_dev` 的路径映射（供单测与显式隔离）。
pub fn daemon_dir_for_db_in(home: &Path, is_dev: bool, db_path: &Path) -> PathBuf {
    let key = canonical_db_key(db_path);
    daemon_root_dir_in(home, is_dev).join(format!("db-{:016x}", fnv1a64(key.as_bytes())))
}

/// 稳定数据库路径键：优先规范化文件本身，文件尚未创建时规范化父目录。
pub fn canonical_db_key(db_path: &Path) -> String {
    if let Ok(canon) = std::fs::canonicalize(db_path) {
        return canon.to_string_lossy().into_owned();
    }
    if let (Some(parent), Some(name)) = (db_path.parent(), db_path.file_name())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name).to_string_lossy().into_owned();
    }
    db_path.to_string_lossy().into_owned()
}

/// 计算当前可执行文件指纹：`<pkg_version>-<len>-<mtime_ns>`。
///
/// 开发期 `cargo run` 重新编译后可执行文件尺寸或修改时间必然变化，据此识别版本漂移。
pub fn binary_fingerprint() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let Ok(exe) = std::env::current_exe() else {
        return format!("{version}-unknown");
    };
    let Ok(meta) = std::fs::metadata(&exe) else {
        return format!("{version}-unknown");
    };
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{version}-{}-{mtime_ns}", meta.len())
}

/// 生成 32 字节（64 位十六进制）CSPRNG Bearer Token。
pub fn generate_bearer_token() -> Result<String, String> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 32];
    rng.fill(&mut bytes)
        .map_err(|_| "failed to generate random daemon token".to_string())?;
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

/// 原子写入 `service.json` 并设置仅当前用户可读写（Unix `0600`）。
pub fn write_service_info_atomic(dir: &Path, info: &ServiceInfo) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(SERVICE_FILE_NAME);
    let data = serde_json::to_vec_pretty(info)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    crate::platform::write_file_atomic(&path, &data)?;
    crate::platform::set_owner_only_permissions(&path)?;
    Ok(())
}

/// 读取 `service.json`；缺失、损坏或 PID 已死时返回 `None`。
pub fn read_service_info(dir: &Path) -> Option<ServiceInfo> {
    let path = dir.join(SERVICE_FILE_NAME);
    let raw = std::fs::read(&path).ok()?;
    let info: ServiceInfo = serde_json::from_slice(&raw).ok()?;
    if info.port == 0 || info.token.is_empty() || !crate::platform::is_process_alive(info.pid) {
        return None;
    }
    Some(info)
}

/// 清理 `service.json`（Daemon 正常退出时调用）。
pub fn remove_service_info(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(SERVICE_FILE_NAME));
}

/// 构造 Daemon 基础 URL。
pub fn base_url(info: &ServiceInfo) -> String {
    format!("http://127.0.0.1:{}", info.port)
}

/// 探测指定 `ServiceInfo` 的 `/health` 接口。
pub async fn health_check(
    http: &reqwest::Client,
    info: &ServiceInfo,
) -> Result<HealthResponse, String> {
    let url = format!("{}/health", base_url(info));
    let resp = http
        .get(&url)
        .bearer_auth(&info.token)
        .timeout(HEALTH_TIMEOUT)
        .send()
        .await
        .map_err(|err| format!("daemon health request failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!("daemon health returned HTTP {}", resp.status()));
    }
    resp.json::<HealthResponse>()
        .await
        .map_err(|err| format!("daemon health decode failed: {err}"))
}

/// 向正在运行的 Daemon 发送 `drain`（标记待活跃任务归零后立即退出）。
pub async fn request_drain(http: &reqwest::Client, info: &ServiceInfo) -> Result<(), String> {
    let url = format!("{}/api/daemon/drain", base_url(info));
    let resp = http
        .post(&url)
        .bearer_auth(&info.token)
        .timeout(HEALTH_TIMEOUT)
        .send()
        .await
        .map_err(|err| format!("daemon drain request failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!("daemon drain returned HTTP {}", resp.status()));
    }
    Ok(())
}

/// 向 Daemon 发送关停请求；`only_if_idle == true` 且存在活跃任务时返回 `Ok(false)`。
pub async fn request_shutdown(
    http: &reqwest::Client,
    info: &ServiceInfo,
    only_if_idle: bool,
) -> Result<bool, String> {
    let url = format!("{}/api/daemon/shutdown", base_url(info));
    let resp = http
        .post(&url)
        .bearer_auth(&info.token)
        .json(&ShutdownRequest { only_if_idle })
        .timeout(HEALTH_TIMEOUT)
        .send()
        .await
        .map_err(|err| format!("daemon shutdown request failed: {err}"))?;
    if resp.status() == reqwest::StatusCode::CONFLICT {
        return Ok(false);
    }
    if !resp.status().is_success() {
        return Err(format!("daemon shutdown returned HTTP {}", resp.status()));
    }
    Ok(true)
}

/// 发现正在运行的同库 Daemon（不做拉起）。
pub async fn discover_daemon(
    http: &reqwest::Client,
    db_path: &Path,
) -> Result<Option<(ServiceInfo, HealthResponse)>, String> {
    let dir = daemon_dir_for_db(db_path).map_err(|e| e.to_string())?;
    let Some(info) = read_service_info(&dir) else {
        return Ok(None);
    };
    match health_check(http, &info).await {
        Ok(health) if health.ok => Ok(Some((info, health))),
        _ => Ok(None),
    }
}

/// 扫描当前环境（dev/prod）下全部运行中的 Daemon（含主 checkout 与各 linked worktree 隔离库）。
pub async fn discover_all_daemons(
    http: &reqwest::Client,
) -> Result<Vec<(ServiceInfo, HealthResponse)>, String> {
    let root = daemon_root_dir().map_err(|e| e.to_string())?;
    Ok(discover_all_daemons_in(http, &root).await)
}

/// 扫描指定 Daemon 根目录下全部存活且健康检查通过的实例（按 `db_path` 排序）。
pub async fn discover_all_daemons_in(
    http: &reqwest::Client,
    root_dir: &Path,
) -> Vec<(ServiceInfo, HealthResponse)> {
    let Ok(entries) = std::fs::read_dir(root_dir) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(info) = read_service_info(&path) else {
            continue;
        };
        if let Ok(health) = health_check(http, &info).await
            && health.ok
        {
            found.push((info, health));
        }
    }
    found.sort_by(|a, b| {
        a.1.db_path
            .cmp(&b.1.db_path)
            .then_with(|| a.0.pid.cmp(&b.0.pid))
    });
    found
}

/// 停止当前环境下全部运行中的 Daemon，返回每个实例的 `(info, health, stopped)`。
pub async fn stop_all_daemons(
    http: &reqwest::Client,
    only_if_idle: bool,
) -> Result<Vec<(ServiceInfo, HealthResponse, bool)>, String> {
    let running = discover_all_daemons(http).await?;
    let mut results = Vec::with_capacity(running.len());
    for (info, health) in running {
        let stopped = request_shutdown(http, &info, only_if_idle)
            .await
            .unwrap_or(false);
        if stopped {
            wait_for_exit(info.pid, SHUTDOWN_WAIT_TIMEOUT).await;
        }
        results.push((info, health, stopped));
    }
    Ok(results)
}

/// 只读拉取指定运行中 Daemon 的活跃会话摘要（绝不触发拉起）。
pub async fn fetch_active_sessions(
    http: &reqwest::Client,
    info: &ServiceInfo,
) -> Result<ActiveSessionsResponse, String> {
    let url = format!("{}/api/sessions/active", base_url(info));
    let resp = http
        .get(&url)
        .bearer_auth(&info.token)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|err| format!("daemon active sessions request failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "daemon active sessions returned HTTP {}",
            resp.status()
        ));
    }
    resp.json::<ActiveSessionsResponse>()
        .await
        .map_err(|err| format!("daemon active sessions decode failed: {err}"))
}

/// 只读拉取指定运行中 Daemon 的单个会话实时投影快照（绝不触发拉起）。
pub async fn fetch_session_snapshot(
    http: &reqwest::Client,
    info: &ServiceInfo,
    session_id: &str,
) -> Result<SessionSnapshotResponse, String> {
    let url = format!("{}/api/sessions/{session_id}/snapshot", base_url(info));
    let resp = http
        .get(&url)
        .bearer_auth(&info.token)
        .timeout(Duration::from_secs(3))
        .send()
        .await
        .map_err(|err| format!("daemon session snapshot request failed: {err}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "daemon session snapshot returned HTTP {}",
            resp.status()
        ));
    }
    resp.json::<SessionSnapshotResponse>()
        .await
        .map_err(|err| format!("daemon session snapshot decode failed: {err}"))
}

/// 发现或按需拉起同库 Daemon，并处理版本漂移（空闲热替、活跃不强杀 + drain）。
/// 对已存活且健康的 Daemon 执行版本/协议协商：
/// - `Ok(Some(outcome))`：直接复用或带 `version_drift` 降载复用；
/// - `Ok(None)`：旧实例已优雅退出，调用方可继续拉起新 Daemon；
/// - `Err(_)`：协议不兼容且忙碌，无法自动接管。
async fn negotiate_existing_daemon(
    http: &reqwest::Client,
    info: ServiceInfo,
    health: HealthResponse,
    local_fp: &str,
) -> Result<Option<EnsureOutcome>, String> {
    if health.binary_fingerprint == local_fp && health.protocol_version == DAEMON_PROTOCOL_VERSION {
        return Ok(Some(EnsureOutcome {
            info,
            health,
            version_drift: false,
            spawned: false,
        }));
    }
    let is_busy =
        health.active_turns > 0 || health.active_processes > 0 || health.active_subagents > 0;
    if !is_busy {
        // 空闲旧 Daemon：尝试优雅关停后热替为新版。
        if request_shutdown(http, &info, true).await.unwrap_or(false) {
            wait_for_exit(info.pid, SHUTDOWN_WAIT_TIMEOUT).await;
            return Ok(None);
        }
        // 竞态窗口：探活到关停之间新轮次已启动导致返回 409/false。
        // 若旧实例仍在健康服务，按兼容协议回退为 drain 连接，避免重复拉起并误报 spawned。
        if let Ok(latest_health) = health_check(http, &info).await
            && latest_health.ok
        {
            if latest_health.protocol_version == DAEMON_PROTOCOL_VERSION {
                let _ = request_drain(http, &info).await;
                return Ok(Some(EnsureOutcome {
                    info,
                    health: latest_health,
                    version_drift: true,
                    spawned: false,
                }));
            }
            return Err(format!(
                "incompatible daemon protocol v{} is busy with {} active turn(s); wait for completion or run 'lx daemon restart'",
                latest_health.protocol_version, latest_health.active_turns
            ));
        }
        return Ok(None);
    }
    if health.protocol_version == DAEMON_PROTOCOL_VERSION {
        // 有活跃任务且协议兼容：不强杀，发 drain 标记并带 version_drift 连接。
        let _ = request_drain(http, &info).await;
        return Ok(Some(EnsureOutcome {
            info,
            health,
            version_drift: true,
            spawned: false,
        }));
    }
    Err(format!(
        "incompatible daemon protocol v{} is busy with {} active turn(s); wait for completion or run 'lx daemon restart'",
        health.protocol_version, health.active_turns
    ))
}

pub async fn ensure_daemon(
    http: &reqwest::Client,
    db_path: &Path,
) -> Result<EnsureOutcome, String> {
    let dir = daemon_dir_for_db(db_path).map_err(|e| e.to_string())?;
    let local_fp = binary_fingerprint();

    if let Some(info) = read_service_info(&dir)
        && let Ok(health) = health_check(http, &info).await
        && health.ok
        && let Some(outcome) = negotiate_existing_daemon(http, info, health, &local_fp).await?
    {
        return Ok(outcome);
    }

    spawn_and_wait_ready(http, db_path, &dir).await
}

/// 停止同库 Daemon；返回是否实际停止了一个运行中实例。
pub async fn stop_daemon(
    http: &reqwest::Client,
    db_path: &Path,
    only_if_idle: bool,
) -> Result<bool, String> {
    let Some((info, _)) = discover_daemon(http, db_path).await? else {
        return Ok(false);
    };
    let stopped = request_shutdown(http, &info, only_if_idle).await?;
    if stopped {
        wait_for_exit(info.pid, SHUTDOWN_WAIT_TIMEOUT).await;
    }
    Ok(stopped)
}

async fn spawn_and_wait_ready(
    http: &reqwest::Client,
    db_path: &Path,
    dir: &Path,
) -> Result<EnsureOutcome, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot locate current binary: {e}"))?;
    let args = vec![
        OsString::from("daemon"),
        OsString::from("run"),
        OsString::from("--db"),
        db_path.as_os_str().to_os_string(),
    ];
    crate::platform::spawn_detached_daemon(&exe, &args)
        .map_err(|e| format!("failed to spawn daemon process: {e}"))?;

    let deadline = Instant::now() + SPAWN_READY_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(info) = read_service_info(dir)
            && let Ok(health) = health_check(http, &info).await
            && health.ok
        {
            let version_drift = health.binary_fingerprint != binary_fingerprint();
            return Ok(EnsureOutcome {
                info,
                health,
                version_drift,
                spawned: true,
            });
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    Err("timed out waiting for lx daemon to become ready".to_string())
}

/// TUI 启动前同步探活/按需拉起同库 Daemon（供控制台提示复用）。
pub fn ensure_daemon_for_console_startup(db_path: &Path) -> Result<EnsureOutcome, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("failed to build daemon probe runtime: {e}"))?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(|e| format!("failed to build daemon http client: {e}"))?;
    rt.block_on(ensure_daemon(&http, db_path))
}

/// 格式化进入 TUI 前打印在控制台的一行 Daemon 启动/连接提示（全英文）。
pub fn format_daemon_startup_notice(outcome: &Result<EnsureOutcome, String>) -> String {
    match outcome {
        Ok(out) if out.spawned => format!(
            "lx daemon: started (pid {}, port {})",
            out.info.pid, out.info.port
        ),
        Ok(out) if out.version_drift => format!(
            "lx daemon: connected to previous version (pid {}, port {}, active turns: {} — will upgrade when idle)",
            out.info.pid, out.info.port, out.health.active_turns
        ),
        Ok(out) => format!(
            "lx daemon: connected to running daemon (pid {}, port {}, active turns: {}, clients: {})",
            out.info.pid, out.info.port, out.health.active_turns, out.health.connected_clients
        ),
        Err(err) => format!("lx daemon: unavailable ({err}); continuing in local mode"),
    }
}

/// 格式化退出摘要中 `Daemon` 一行的状态文案（与 `Activity` / `lx usage` / `Released` 同款 `·` 分隔）。
pub fn format_daemon_exit_status(
    found: Option<&(ServiceInfo, HealthResponse)>,
    remaining_clients: usize,
) -> String {
    let Some((info, health)) = found else {
        return "stopped".to_string();
    };
    let mut parts = vec![
        "running".to_string(),
        format!("pid {}", info.pid),
        format!("port {}", info.port),
    ];
    let has_work =
        health.active_turns > 0 || health.active_processes > 0 || health.active_subagents > 0;
    if has_work {
        if health.active_turns > 0 {
            let unit = if health.active_turns == 1 {
                "active turn"
            } else {
                "active turns"
            };
            parts.push(format!("{} {unit}", health.active_turns));
        }
        if health.active_processes > 0 {
            let unit = if health.active_processes == 1 {
                "process"
            } else {
                "processes"
            };
            parts.push(format!("{} {unit}", health.active_processes));
        }
        if health.active_subagents > 0 {
            let unit = if health.active_subagents == 1 {
                "subagent"
            } else {
                "subagents"
            };
            parts.push(format!("{} {unit}", health.active_subagents));
        }
    } else {
        parts.push(format!(
            "idle (auto-exits in {}s)",
            super::protocol::DAEMON_IDLE_TIMEOUT_SECS
        ));
    }
    if remaining_clients > 0 {
        let unit = if remaining_clients == 1 {
            "client"
        } else {
            "clients"
        };
        parts.push(format!("{remaining_clients} {unit}"));
    }
    parts.join(" · ")
}

async fn wait_for_exit(pid: u32, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !crate::platform::is_process_alive(pid) {
            return;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// FNV-1a 64 位稳定哈希（与 `platform::lock` 口径一致）。
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut value: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        value ^= u64::from(*byte);
        value = value.wrapping_mul(0x0000_0100_0000_01b3);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_dir_isolates_distinct_db_paths_and_env() {
        let home = Path::new("/tmp/lx-home");
        let a_dev = daemon_dir_for_db_in(home, true, Path::new("/tmp/ws1/lx.db"));
        let b_dev = daemon_dir_for_db_in(home, true, Path::new("/tmp/ws2/lx.db"));
        let a_prod = daemon_dir_for_db_in(home, false, Path::new("/tmp/ws1/lx.db"));
        assert_ne!(a_dev, b_dev);
        assert_ne!(a_dev, a_prod);
        assert!(a_dev.to_string_lossy().contains(".lx-t-dev"));
        assert!(a_prod.to_string_lossy().contains(".lx-t/daemon"));
    }

    #[test]
    fn service_info_round_trips_atomically_and_filters_dead_pid() {
        let dir = std::env::temp_dir().join(format!("lx-daemon-disc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let token = generate_bearer_token().expect("token");
        assert_eq!(token.len(), 64);

        let alive = ServiceInfo {
            pid: std::process::id(),
            port: 43210,
            token: token.clone(),
            db_path: "/tmp/test.db".into(),
            binary_fingerprint: binary_fingerprint(),
            protocol_version: DAEMON_PROTOCOL_VERSION,
            started_at_ms: 1_700_000_000_000,
        };
        write_service_info_atomic(&dir, &alive).expect("write");
        assert_eq!(read_service_info(&dir), Some(alive.clone()));

        // PID 为 0（非存活）应被 read_service_info 过滤。
        let dead = ServiceInfo { pid: 0, ..alive };
        write_service_info_atomic(&dir, &dead).expect("write dead");
        assert_eq!(read_service_info(&dir), None);

        remove_service_info(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn negotiate_falls_back_to_drain_when_idle_shutdown_conflicts() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let drained = Arc::new(AtomicBool::new(false));
        let drained_srv = Arc::clone(&drained);

        let srv = tokio::spawn(async move {
            // 预期依次处理：POST /api/daemon/shutdown (409) -> GET /health (200 busy) -> POST /api/daemon/drain (200)
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if req.starts_with("POST /api/daemon/shutdown ") {
                    ("409 Conflict", r#"{"error":"busy"}"#.to_string())
                } else if req.starts_with("GET /health ") {
                    let h = HealthResponse {
                        ok: true,
                        pid: std::process::id(),
                        protocol_version: DAEMON_PROTOCOL_VERSION,
                        binary_fingerprint: "old-fp".into(),
                        db_path: "/tmp/test.db".into(),
                        active_turns: 1,
                        active_processes: 0,
                        active_subagents: 0,
                        connected_clients: 0,
                        draining: false,
                        current_seq: 1,
                    };
                    ("200 OK", serde_json::to_string(&h).expect("json"))
                } else if req.starts_with("POST /api/daemon/drain ") {
                    drained_srv.store(true, Ordering::SeqCst);
                    ("200 OK", r#"{"draining":true}"#.to_string())
                } else {
                    ("404 Not Found", "{}".to_string())
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("http");
        let info = ServiceInfo {
            pid: std::process::id(),
            port,
            token: "test-token".into(),
            db_path: "/tmp/test.db".into(),
            binary_fingerprint: "old-fp".into(),
            protocol_version: DAEMON_PROTOCOL_VERSION,
            started_at_ms: 1_700_000_000_000,
        };
        let initial_idle_health = HealthResponse {
            ok: true,
            pid: info.pid,
            protocol_version: DAEMON_PROTOCOL_VERSION,
            binary_fingerprint: "old-fp".into(),
            db_path: "/tmp/test.db".into(),
            active_turns: 0,
            active_processes: 0,
            active_subagents: 0,
            connected_clients: 0,
            draining: false,
            current_seq: 0,
        };

        let outcome = negotiate_existing_daemon(&http, info, initial_idle_health, "new-fp")
            .await
            .expect("negotiate")
            .expect("should reuse busy daemon with drain");

        assert!(outcome.version_drift);
        assert!(!outcome.spawned);
        assert_eq!(outcome.health.active_turns, 1);
        assert!(drained.load(Ordering::SeqCst));
        let _ = srv.await;
    }
}
