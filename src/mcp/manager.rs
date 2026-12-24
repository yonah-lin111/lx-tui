//! 全局 MCP 连接管理器：按项目根 + server 名缓存，懒启动，失败不自动重试。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, OnceLock};
use std::time::Duration;

use rmcp::model::{CallToolRequest, CallToolRequestParams, ClientRequest, ServerResult};
use rmcp::service::{
    NotificationContext, PeerRequestOptions, RunningService, RunningServiceCancellationToken,
};
use rmcp::{ClientHandler, RoleClient, ServiceExt};
use tokio::sync::{Mutex, watch};

use crate::config::mcp::{EffectiveServer, McpHttpAuth, McpServerConfig, McpTransportConfig};
use crate::platform::path_text::bytes_hash;

use super::naming::{McpToolEntry, qualified_name};

mod connect;
mod resources;
use super::result::{McpCallOutcome, McpFailureKind, convert_result};
use super::schema::{SCHEMA_OMITTED_NOTE, sanitize_json_schema};
use connect::{StartError, build_entries, start_connection};

mod snapshot;
pub use snapshot::{McpToolSnapshot, ServerSnapshot};

mod status;
pub use status::{McpEvent, ServerStatus};

struct ServerSlot {
    fingerprint: u64,
    status: ServerStatus,
    connection: Option<Arc<Connection>>,
    /// 已有一个启动任务在途：防止同一 server 被每轮预热重复 spawn。
    starting: bool,
}

struct Connection {
    client: RunningService<RoleClient, LxClientHandler>,
    cancel: StdMutex<Option<RunningServiceCancellationToken>>,
    /// `tools/list_changed` 后原地替换；快照读取时克隆，已冻结的旧快照不受影响。
    tools: StdMutex<Vec<McpToolEntry>>,
    instructions: Option<String>,
    has_resources: bool,
    tools_changed: Arc<AtomicBool>,
    scope: crate::config::mcp::McpScope,
    config: McpServerConfig,
    /// stdio 子进程 pid（进程组组长）；HTTP 为 None。
    pid: Option<u32>,
    /// OAuth 凭据键；非 OAuth 为 None。
    credential_key: Option<String>,
}

impl Connection {
    fn stop(&self) {
        if let Ok(mut cancel) = self.cancel.lock()
            && let Some(cancel) = cancel.take()
        {
            cancel.cancel();
        }
    }

    /// 强制终止 stdio 进程组（优雅关闭超时后的兜底）。
    fn kill_group(&self) {
        if let Some(pid) = self.pid {
            crate::platform::terminate_process_group(pid, true);
        }
    }
}

#[derive(Clone, Default)]
pub(super) struct LxClientHandler {
    project: PathBuf,
    tools_changed: Arc<AtomicBool>,
}

impl LxClientHandler {
    pub(super) fn new(project: PathBuf) -> Self {
        Self {
            project,
            tools_changed: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl ClientHandler for LxClientHandler {
    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.tools_changed.store(true, Ordering::SeqCst);
        let project = self.project.clone();
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::spawn(async move {
                let _ = manager().refresh_cached_snapshot(&project).await;
            });
        }
    }
}

fn normalize_root(path: &Path) -> PathBuf {
    crate::git::canonical_or_raw(path)
}

#[derive(Default)]
struct RootCoordinator {
    /// 单调根变更代次，防止旧 `retain_roots` 与后续 `prewarm` 乱序互踩。
    epoch: u64,
    /// 最近一次由 `retain_roots` / `schedule_retain_roots` 声明的存活规范化根集合；
    /// `None` 表示尚未执行全量根收敛。
    active_roots: Option<HashSet<PathBuf>>,
    /// 每个规范化项目根最近一次激活（`prewarm` / `snapshot_for`）的代次。
    root_epochs: HashMap<PathBuf, u64>,
}

/// 全局 MCP 连接管理器：
///
/// 字段全部是共享句柄，`Clone` 只复制指针：后台任务（取消后仍在启动的 server）
/// 需要持有管理器继续结算，而不是丢弃任务。
#[derive(Clone)]
pub struct McpManager {
    slots: Arc<Mutex<HashMap<(PathBuf, String), ServerSlot>>>,
    snapshot_cache: Arc<StdMutex<HashMap<PathBuf, Arc<McpToolSnapshot>>>>,
    events: Arc<StdMutex<Option<tokio::sync::mpsc::UnboundedSender<McpEvent>>>>,
    credentials_revision: Arc<AtomicU64>,
    /// 当前启动批次的总数（进度事件按项目记账）。
    startup_totals: Arc<StdMutex<HashMap<PathBuf, usize>>>,
    /// 根集合与代次协调器（同步短锁，严禁跨 `.await` 持有）。
    roots: Arc<StdMutex<RootCoordinator>>,
    /// 串行化 `retain_roots` 的 slot 摘除与关停，避免并发收敛交错。
    retain_lock: Arc<Mutex<()>>,
    /// 已结算进入终态（`Failed` / `NeedsLogin`）的 server 集合（按规范化项目根索引，同步短锁）。
    settled_terminal: Arc<StdMutex<HashMap<PathBuf, HashSet<String>>>>,
    /// 每个项目根的生效延迟加载阈值（来自 user/project `mcp.json`）。
    defer_thresholds: Arc<StdMutex<HashMap<PathBuf, Option<usize>>>>,
    /// 每个 `(项目根, server)` 最新配置的 `always_load` 标志（切换该开关不触发重连，仅刷新快照）。
    always_load_overrides: Arc<StdMutex<HashMap<(PathBuf, String), bool>>>,
}

impl McpManager {
    pub fn new() -> Self {
        Self {
            slots: Arc::new(Mutex::new(HashMap::new())),
            snapshot_cache: Arc::new(StdMutex::new(HashMap::new())),
            events: Arc::new(StdMutex::new(None)),
            credentials_revision: Arc::new(AtomicU64::new(0)),
            startup_totals: Arc::new(StdMutex::new(HashMap::new())),
            roots: Arc::new(StdMutex::new(RootCoordinator::default())),
            retain_lock: Arc::new(Mutex::new(())),
            settled_terminal: Arc::new(StdMutex::new(HashMap::new())),
            defer_thresholds: Arc::new(StdMutex::new(HashMap::new())),
            always_load_overrides: Arc::new(StdMutex::new(HashMap::new())),
        }
    }

    /// 设置指定项目根的生效 `defer_threshold`（来自合并后的 `mcp.json`）。
    pub fn set_defer_threshold(&self, project_root: &Path, threshold: Option<usize>) {
        let norm = normalize_root(project_root);
        if let Ok(mut map) = self.defer_thresholds.lock() {
            map.insert(norm, threshold);
        }
    }

    fn set_settled_terminal(&self, norm_root: &Path, server: &str, terminal: bool) {
        if let Ok(mut map) = self.settled_terminal.lock() {
            if terminal {
                map.entry(norm_root.to_path_buf())
                    .or_default()
                    .insert(server.to_string());
            } else if let Some(set) = map.get_mut(norm_root) {
                set.remove(server);
                if set.is_empty() {
                    map.remove(norm_root);
                }
            }
        }
    }

    /// 检查指定项目是否存在尚未结算（既未进入 `cached_snapshot` 就绪，也未进入 `Failed`/`NeedsLogin` 终态）的启用 MCP server。
    pub fn has_unsettled_enabled_servers(
        &self,
        project_root: &Path,
        servers: &[EffectiveServer],
        disabled: &std::collections::BTreeSet<String>,
    ) -> bool {
        let norm = normalize_root(project_root);
        let cached = self.cached_snapshot(&norm);
        let terminal = self
            .settled_terminal
            .lock()
            .ok()
            .and_then(|map| map.get(&norm).cloned())
            .unwrap_or_default();
        servers.iter().any(|server| {
            server.config.enabled
                && !disabled.contains(&server.name)
                && cached.server(&server.name).is_none()
                && !terminal.contains(&server.name)
        })
    }

    fn lock_roots(&self) -> std::sync::MutexGuard<'_, RootCoordinator> {
        self.roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn register_root_epoch(&self, normalized_root: &Path) -> u64 {
        let mut coord = self.lock_roots();
        coord.epoch = coord.epoch.saturating_add(1);
        let epoch = coord.epoch;
        coord
            .root_epochs
            .insert(normalized_root.to_path_buf(), epoch);
        if let Some(active) = coord.active_roots.as_mut() {
            active.insert(normalized_root.to_path_buf());
        }
        epoch
    }

    fn is_root_active_at(&self, normalized_root: &Path, launch_epoch: Option<u64>) -> bool {
        let coord = self.lock_roots();
        let in_active = coord
            .active_roots
            .as_ref()
            .is_none_or(|active| active.contains(normalized_root));
        let epoch_ok = launch_epoch.is_none_or(|epoch| {
            coord
                .root_epochs
                .get(normalized_root)
                .is_some_and(|&current| current >= epoch)
        });
        in_active && epoch_ok
    }

    fn declare_active_roots(&self, active_roots: &[PathBuf]) -> u64 {
        let active: HashSet<PathBuf> = active_roots
            .iter()
            .map(|root| normalize_root(root))
            .collect();
        let mut coord = self.lock_roots();
        coord.epoch = coord.epoch.saturating_add(1);
        let target_epoch = coord.epoch;
        coord.root_epochs.retain(|root, _| active.contains(root));
        coord.active_roots = Some(active);
        target_epoch
    }

    /// 设置状态事件通道（事件层启动时注入）。
    pub fn set_events(&self, sender: tokio::sync::mpsc::UnboundedSender<McpEvent>) {
        if let Ok(mut slot) = self.events.lock() {
            *slot = Some(sender);
        }
    }

    /// OAuth 凭据变化：递增 revision，下一次指纹比较触发重连。
    pub fn bump_credentials(&self) {
        self.credentials_revision.fetch_add(1, Ordering::SeqCst);
    }

    /// 最近一次成功构建的冻结快照（同步读取，供 turn 起点使用）。
    pub fn cached_snapshot(&self, project_root: &Path) -> Arc<McpToolSnapshot> {
        let norm = normalize_root(project_root);
        if let Ok(cache) = self.snapshot_cache.lock()
            && let Some(snapshot) = cache.get(&norm)
        {
            return snapshot.clone();
        }
        Arc::new(McpToolSnapshot {
            project: Some(norm),
            ..McpToolSnapshot::default()
        })
    }

    /// 后台预热：启动缺失的 server 并更新缓存。每个 server 受启动超时约束。
    pub fn prewarm(self: &Arc<Self>, project_root: PathBuf, servers: Vec<EffectiveServer>) {
        // 同步测试/非运行时调用：不启动后台任务，本轮按空快照继续。
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let norm = normalize_root(&project_root);
        let launch_epoch = self.register_root_epoch(&norm);
        let manager = self.clone();
        tokio::spawn(async move {
            if !manager.is_root_active_at(&norm, Some(launch_epoch)) {
                return;
            }
            let (_tx, cancel) = watch::channel(false);
            let snapshot = manager
                .snapshot_for_with_epoch(&project_root, &servers, cancel, Some(launch_epoch))
                .await;
            manager.store_snapshot(snapshot);
        });
    }

    /// 配置变化：比较指纹，只重启变化 / 新增 / 删除的 server，并更新缓存。
    pub async fn reconcile(&self, project_root: &Path, servers: &[EffectiveServer]) {
        let (_tx, cancel) = watch::channel(false);
        let snapshot = self.snapshot_for(project_root, servers, cancel).await;
        self.store_snapshot(snapshot);
    }

    fn store_snapshot(&self, mut snapshot: McpToolSnapshot) {
        let Some(project) = snapshot.project.clone() else {
            return;
        };
        let norm = normalize_root(&project);
        if !self.is_root_active_at(&norm, None) {
            return;
        }
        snapshot.project = Some(norm.clone());
        if let Ok(mut cache) = self.snapshot_cache.lock() {
            cache.insert(norm, Arc::new(snapshot));
        }
    }

    /// 测试辅助：向进程级缓存写入指定项目的冻结快照。
    #[cfg(test)]
    pub(crate) fn store_test_snapshot(
        &self,
        project_root: PathBuf,
        servers: Vec<ServerSnapshot>,
        tools: Vec<McpToolEntry>,
    ) {
        self.store_snapshot(McpToolSnapshot {
            project: Some(project_root),
            tools,
            servers,
            ..McpToolSnapshot::default()
        });
    }

    /// 确保所有生效 server 已启动，返回冻结快照。
    pub async fn snapshot_for(
        &self,
        project_root: &Path,
        servers: &[EffectiveServer],
        cancel: watch::Receiver<bool>,
    ) -> McpToolSnapshot {
        let norm = normalize_root(project_root);
        if let Ok(mut map) = self.always_load_overrides.lock() {
            for server in servers {
                map.insert(
                    (norm.clone(), server.name.clone()),
                    server.config.always_load,
                );
            }
        }
        let launch_epoch = self.register_root_epoch(&norm);
        self.snapshot_for_with_epoch(project_root, servers, cancel, Some(launch_epoch))
            .await
    }

    async fn snapshot_for_with_epoch(
        &self,
        project_root: &Path,
        servers: &[EffectiveServer],
        mut cancel: watch::Receiver<bool>,
        launch_epoch: Option<u64>,
    ) -> McpToolSnapshot {
        let norm = normalize_root(project_root);
        let mut starts: Vec<(EffectiveServer, u64)> = Vec::new();
        let mut starting: Vec<String> = Vec::new();
        let mut replaced_connections: Vec<Arc<Connection>> = Vec::new();
        let mut total = 0usize;
        {
            let mut slots = self.slots.lock().await;
            if !self.is_root_active_at(&norm, launch_epoch) {
                return McpToolSnapshot {
                    project: Some(norm),
                    ..McpToolSnapshot::default()
                };
            }
            for server in servers {
                if !server.config.enabled {
                    continue;
                }
                total = total.saturating_add(1);
                let fingerprint = self.fingerprint(server);
                let key = (norm.clone(), server.name.clone());
                let existed = slots.contains_key(&key);
                let entry = slots.entry(key).or_insert_with(|| ServerSlot {
                    fingerprint,
                    status: ServerStatus::Starting,
                    connection: None,
                    starting: false,
                });
                if !existed {
                    starting.push(server.name.clone());
                }
                if entry.fingerprint != fingerprint {
                    if let Some(connection) = entry.connection.take() {
                        replaced_connections.push(connection);
                    }
                    entry.fingerprint = fingerprint;
                    entry.status = ServerStatus::Starting;
                    entry.starting = false;
                    self.set_settled_terminal(&norm, &server.name, false);
                    starting.push(server.name.clone());
                }
                if matches!(entry.status, ServerStatus::Starting)
                    && entry.connection.is_none()
                    && !entry.starting
                {
                    entry.starting = true;
                    starts.push((server.clone(), fingerprint));
                }
            }
            // 已移除的 server：停止并释放连接。
            let active: HashSet<(PathBuf, String)> = servers
                .iter()
                .filter(|server| server.config.enabled)
                .map(|server| (norm.clone(), server.name.clone()))
                .collect();
            let removed: Vec<(PathBuf, String)> = slots
                .keys()
                .filter(|key| key.0 == norm && !active.contains(*key))
                .cloned()
                .collect();
            for key in removed {
                self.set_settled_terminal(&key.0, &key.1, false);
                if let Some(slot) = slots.remove(&key)
                    && let Some(connection) = slot.connection
                {
                    replaced_connections.push(connection);
                }
            }
        }
        for connection in replaced_connections {
            stop_connection_gracefully(connection);
        }
        for name in starting {
            self.emit(McpEvent::Status {
                project: project_root.to_path_buf(),
                server: name,
                status: ServerStatus::Starting,
            });
        }

        if !starts.is_empty() {
            if let Ok(mut totals) = self.startup_totals.lock() {
                totals.insert(norm.clone(), total);
            }
            self.emit_progress_with_event_project(&norm, project_root)
                .await;
            let mut tasks = tokio::task::JoinSet::new();
            for (server, fingerprint) in starts {
                let project = norm.clone();
                tasks.spawn(async move {
                    let name = server.name.clone();
                    let timeout = Duration::from_secs(server.config.startup_timeout_sec());
                    let result =
                        tokio::time::timeout(timeout, start_connection(&server, &project)).await;
                    let outcome = match result {
                        Ok(Ok(connection)) => Ok(connection),
                        Ok(Err(error)) => Err(error),
                        Err(_) => Err(StartError::Failed(format!(
                            "MCP server \"{name}\" startup timed out after {}s",
                            server.config.startup_timeout_sec()
                        ))),
                    };
                    (name, fingerprint, outcome)
                });
            }
            loop {
                tokio::select! {
                    joined = tasks.join_next() => {
                        let Some(joined) = joined else { break };
                        if let Ok((name, fingerprint, outcome)) = joined {
                            self.finish_start(project_root, &name, fingerprint, outcome).await;
                        }
                    }
                    _ = cancel.changed() => {
                        // 用户取消：已就绪的立即返回，未完成的继续在后台启动。
                        break;
                    }
                }
            }
            // 剩余任务转入后台，避免取消时丢弃已经发出的 initialize。
            let manager = self.clone();
            let project = project_root.to_path_buf();
            tokio::spawn(async move {
                while let Some(joined) = tasks.join_next().await {
                    if let Ok((name, fingerprint, outcome)) = joined {
                        manager
                            .finish_start(&project, &name, fingerprint, outcome)
                            .await;
                    }
                }
            });
        }

        self.refresh_cached_snapshot(&norm).await
    }

    /// 从当前已就绪连接汇总快照并写入 `snapshot_cache`。
    async fn refresh_cached_snapshot(&self, project_root: &Path) -> McpToolSnapshot {
        let norm = normalize_root(project_root);
        let defer_threshold = self
            .defer_thresholds
            .lock()
            .ok()
            .and_then(|map| map.get(&norm).copied().flatten());
        let mut snapshot = McpToolSnapshot {
            project: Some(norm.clone()),
            defer_threshold,
            ..McpToolSnapshot::default()
        };
        let slots = self.slots.lock().await;
        let mut ready: Vec<(String, Arc<Connection>)> = Vec::new();
        for ((root, name), slot) in slots.iter() {
            if root != &norm {
                continue;
            }
            if let Some(connection) = &slot.connection {
                ready.push((name.clone(), connection.clone()));
            }
        }
        drop(slots);
        ready.sort_by(|left, right| left.0.cmp(&right.0));
        let always_load_map = self
            .always_load_overrides
            .lock()
            .ok()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        let mut taken = HashSet::new();
        for (name, connection) in ready {
            let is_always_load = always_load_map
                .get(&(norm.clone(), name.clone()))
                .copied()
                .unwrap_or(connection.config.always_load);
            if is_always_load {
                snapshot.always_load_servers.insert(name.clone());
            }
            if connection.tools_changed.swap(false, Ordering::SeqCst) {
                match connection.client.list_all_tools().await {
                    Ok(tools) => {
                        let rebuilt = build_entries(&name, &tools, &connection.config, &mut taken);
                        // 原地替换连接的工具列表；下一轮快照读到的也是新列表。
                        if let Ok(mut current) = connection.tools.lock() {
                            *current = rebuilt.clone();
                        }
                        snapshot.servers.push(ServerSnapshot {
                            name: name.clone(),
                            instructions: connection.instructions.clone(),
                            has_resources: connection.has_resources,
                        });
                        snapshot.tools.extend(rebuilt);
                        continue;
                    }
                    Err(error) => {
                        tracing::warn!(target: "lx::mcp", %error, server = %name, "tool list refresh failed");
                    }
                }
            }
            if let Ok(tools) = connection.tools.lock() {
                for tool in tools.iter() {
                    taken.insert(tool.qualified.clone());
                }
                snapshot.tools.extend(tools.clone());
            }
            snapshot.servers.push(ServerSnapshot {
                name,
                instructions: connection.instructions.clone(),
                has_resources: connection.has_resources,
            });
        }
        snapshot.tools.sort_by(|left, right| {
            left.server
                .cmp(&right.server)
                .then(left.raw_name.cmp(&right.raw_name))
                .then(left.qualified.cmp(&right.qualified))
        });
        self.store_snapshot(snapshot.clone());
        snapshot
    }

    async fn finish_start(
        &self,
        project_root: &Path,
        name: &str,
        fingerprint: u64,
        outcome: Result<Connection, StartError>,
    ) {
        let norm = normalize_root(project_root);
        let key = (norm.clone(), name.to_string());
        let mut slots = self.slots.lock().await;
        let Some(slot) = slots.get_mut(&key) else {
            if let Ok(connection) = outcome {
                connection.stop();
                connection.kill_group();
            }
            return;
        };
        if slot.fingerprint != fingerprint {
            // 启动期间配置又变了：这次结果属于旧配置，丢弃并强杀子进程组。
            if let Ok(connection) = outcome {
                connection.stop();
                connection.kill_group();
            }
            return;
        }
        slot.starting = false;
        match outcome {
            Ok(connection) => {
                let tool_count = connection
                    .tools
                    .lock()
                    .map(|tools| tools.len())
                    .unwrap_or(0);
                slot.status = ServerStatus::Ready { tools: tool_count };
                if let Some(old) = slot.connection.replace(Arc::new(connection)) {
                    old.stop();
                    old.kill_group();
                }
            }
            Err(StartError::NeedsLogin) => {
                slot.status = ServerStatus::NeedsLogin;
                tracing::warn!(target: "lx::mcp", server = %name, "MCP server needs login");
            }
            Err(error) => {
                let error = error.message(name);
                slot.status = ServerStatus::Failed {
                    error: error.clone(),
                };
                tracing::warn!(target: "lx::mcp", server = %name, %error, "MCP server failed to start");
            }
        }
        let status = slot.status.clone();
        self.set_settled_terminal(
            &norm,
            name,
            matches!(
                status,
                ServerStatus::Failed { .. } | ServerStatus::NeedsLogin
            ),
        );
        drop(slots);
        let _ = self.refresh_cached_snapshot(&norm).await;
        self.emit(McpEvent::Status {
            project: project_root.to_path_buf(),
            server: name.to_string(),
            status,
        });
        self.emit_progress_with_event_project(&norm, project_root)
            .await;
    }

    /// 结算当前项目的启动进度（Ready / Failed / NeedsLogin 都算完成）。
    async fn emit_progress_with_event_project(&self, norm_root: &Path, event_project: &Path) {
        let total = self
            .startup_totals
            .lock()
            .ok()
            .and_then(|totals| totals.get(norm_root).copied())
            .unwrap_or(0);
        if total == 0 {
            return;
        }
        let done = {
            let slots = self.slots.lock().await;
            slots
                .iter()
                .filter(|((root, _), _)| root == norm_root)
                .filter(|(_, slot)| {
                    matches!(
                        slot.status,
                        ServerStatus::Ready { .. }
                            | ServerStatus::Failed { .. }
                            | ServerStatus::NeedsLogin
                    )
                })
                .count()
        };
        self.emit(McpEvent::StartupProgress {
            project: event_project.to_path_buf(),
            done: done.min(total),
            total,
        });
    }

    fn emit(&self, event: McpEvent) {
        if let Ok(events) = self.events.lock()
            && let Some(sender) = events.as_ref()
        {
            let _ = sender.send(event);
        }
    }

    fn fingerprint(&self, server: &EffectiveServer) -> u64 {
        // `always_load` 纯属工具声明展示策略，不影响底层 MCP 连接本身，排除在指纹外避免误重启。
        let mut cfg = server.config.clone();
        cfg.always_load = false;
        let config = serde_json::to_vec(&cfg).unwrap_or_default();
        let mut seed = config;
        // 凭据写入（登录/登出/刷新）会推进 credentials.json 的 revision；
        // 内存计数让测试与「尚未落盘」的变更同样能触发重连。
        let revision = self
            .credentials_revision
            .load(Ordering::SeqCst)
            .wrapping_add(super::oauth::revision());
        seed.extend_from_slice(&revision.to_le_bytes());
        bytes_hash(&seed)
    }

    /// 调用一个 MCP 工具；快照里没有该工具时返回明确失败。
    pub async fn call_tool(
        &self,
        snapshot: &McpToolSnapshot,
        session_id: &str,
        qualified: &str,
        arguments: serde_json::Value,
        cancel: watch::Receiver<bool>,
    ) -> McpCallOutcome {
        let Some(entry) = snapshot.tool(qualified) else {
            return McpCallOutcome::Failure {
                kind: McpFailureKind::ToolMissing,
                text: format!("mcp tool no longer available: {qualified}"),
            };
        };
        let Some(project) = snapshot.project() else {
            return McpCallOutcome::Failure {
                kind: McpFailureKind::ToolMissing,
                text: format!("mcp tool no longer available: {qualified}"),
            };
        };
        let connection = {
            let norm = normalize_root(project);
            let slots = self.slots.lock().await;
            slots
                .get(&(norm, entry.server.clone()))
                .and_then(|slot| slot.connection.clone())
        };
        let Some(connection) = connection else {
            return McpCallOutcome::Failure {
                kind: McpFailureKind::ToolMissing,
                text: format!("mcp tool no longer available: {qualified}"),
            };
        };
        let Some(arguments) = arguments.as_object().cloned() else {
            return McpCallOutcome::Failure {
                kind: McpFailureKind::InvalidArguments,
                text: format!("arguments of {qualified} are not a JSON object"),
            };
        };
        let params = CallToolRequestParams::new(entry.raw_name.clone()).with_arguments(arguments);
        let request = ClientRequest::CallToolRequest(CallToolRequest::new(params));
        match self
            .send_cancellable(
                project,
                &entry.server,
                &connection,
                request,
                cancel,
                "mcp tool call",
            )
            .await
        {
            Ok(ServerResult::CallToolResult(result)) => convert_result(&result, session_id),
            Ok(other) => McpCallOutcome::Failure {
                kind: McpFailureKind::Server,
                text: format!("mcp tool call returned unexpected response: {other:?}"),
            },
            Err(outcome) => outcome,
        }
    }

    /// 发送可取消且受 `tool_timeout_sec` 约束的 MCP 请求。
    ///
    /// 区分 JSON-RPC 业务错误（`ServiceError::McpError`，连接仍健康）与传输断开错误
    /// （调用 `mark_failed` 关闭连接并更新状态）。
    async fn send_cancellable(
        &self,
        project: &Path,
        server: &str,
        connection: &Connection,
        request: ClientRequest,
        mut cancel: watch::Receiver<bool>,
        label: &str,
    ) -> Result<ServerResult, McpCallOutcome> {
        let mut handle = match connection
            .client
            .peer()
            .send_cancellable_request(request, PeerRequestOptions::no_options())
            .await
        {
            Ok(handle) => handle,
            Err(error) => {
                let text = format!("{label} failed: {error}");
                return Err(self
                    .fail_transport(project, server, connection, &text)
                    .await);
            }
        };
        let timeout_sec = connection.config.tool_timeout_sec();
        let timeout = tokio::time::sleep(Duration::from_secs(timeout_sec));
        tokio::pin!(timeout);
        tokio::select! {
            response = &mut handle.rx => match response {
                Ok(Ok(result)) => Ok(result),
                Ok(Err(rmcp::ServiceError::McpError(error))) => Err(McpCallOutcome::Failure {
                    kind: McpFailureKind::Server,
                    text: format!("{label} failed: {error}"),
                }),
                Ok(Err(error)) => {
                    let text = format!("{label} failed: {error}");
                    Err(self
                        .fail_transport(project, server, connection, &text)
                        .await)
                }
                Err(_) => {
                    let text = format!("{label} failed: connection closed");
                    Err(self
                        .fail_transport(project, server, connection, &text)
                        .await)
                }
            },
            _ = cancel.changed() => {
                let _ = handle.cancel(Some("user cancelled".into())).await;
                Err(McpCallOutcome::Cancelled)
            }
            _ = &mut timeout => {
                let _ = handle.cancel(Some("tool timeout".into())).await;
                Err(McpCallOutcome::Failure {
                    kind: McpFailureKind::Timeout,
                    text: format!("mcp tool timed out after {timeout_sec}s"),
                })
            }
        }
    }

    async fn fail_transport(
        &self,
        project: &Path,
        server: &str,
        connection: &Connection,
        text: &str,
    ) -> McpCallOutcome {
        let needs_login = self.mark_failed(project, server, connection, text).await;
        if needs_login {
            McpCallOutcome::Failure {
                kind: McpFailureKind::AuthRequired,
                text: format!("mcp auth required: {server}"),
            }
        } else {
            McpCallOutcome::Failure {
                kind: McpFailureKind::Server,
                text: text.to_string(),
            }
        }
    }

    /// 传输层失败：OAuth server 先尝试刷新 token 并重连；刷新或重连失败标记
    /// `NeedsLogin` / `Failed`（不自动重试），并同步更新 `snapshot_cache`。
    async fn mark_failed(
        &self,
        project: &Path,
        server: &str,
        connection: &Connection,
        error: &str,
    ) -> bool {
        let mut status = ServerStatus::Failed {
            error: error.to_string(),
        };
        let mut reconnected: Option<Connection> = None;
        if let (Some(key), McpTransportConfig::Http { url, .. }) =
            (&connection.credential_key, &connection.config.transport)
        {
            if super::oauth::refresh(key, url).await {
                let effective = EffectiveServer {
                    name: server.to_string(),
                    scope: connection.scope,
                    config: connection.config.clone(),
                    shadowed_user: false,
                };
                let timeout = Duration::from_secs(connection.config.startup_timeout_sec());
                match tokio::time::timeout(timeout, start_connection(&effective, project)).await {
                    Ok(Ok(next)) => {
                        let tools = next.tools.lock().map(|tools| tools.len()).unwrap_or(0);
                        status = ServerStatus::Ready { tools };
                        reconnected = Some(next);
                    }
                    Ok(Err(StartError::NeedsLogin)) => {
                        status = ServerStatus::NeedsLogin;
                    }
                    Ok(Err(err)) => {
                        status = ServerStatus::Failed {
                            error: err.message(server),
                        };
                    }
                    Err(_) => {
                        status = ServerStatus::Failed {
                            error: format!(
                                "MCP server \"{server}\" startup timed out after {}s",
                                connection.config.startup_timeout_sec()
                            ),
                        };
                    }
                }
            } else {
                status = ServerStatus::NeedsLogin;
            }
        }
        let norm = normalize_root(project);
        let key = (norm.clone(), server.to_string());
        let needs_login = matches!(status, ServerStatus::NeedsLogin);
        let mut slots = self.slots.lock().await;
        let Some(slot) = slots.get_mut(&key) else {
            if let Some(next) = reconnected {
                next.stop();
                next.kill_group();
            }
            return needs_login;
        };
        if let Some(old) = slot.connection.take() {
            old.stop();
            old.kill_group();
        }
        slot.connection = reconnected.map(Arc::new);
        slot.starting = false;
        slot.status = status.clone();
        self.set_settled_terminal(
            &norm,
            server,
            matches!(
                status,
                ServerStatus::Failed { .. } | ServerStatus::NeedsLogin
            ),
        );
        drop(slots);
        let _ = self.refresh_cached_snapshot(&norm).await;
        self.emit(McpEvent::Status {
            project: norm,
            server: server.to_string(),
            status,
        });
        needs_login
    }

    /// 设置页「测试连接」：一次性启动、列举工具、立即关闭。
    pub async fn probe(
        &self,
        server: &EffectiveServer,
        project_root: &Path,
    ) -> Result<Vec<String>, String> {
        let name = &server.name;
        let timeout = Duration::from_secs(server.config.startup_timeout_sec());
        let connection = tokio::time::timeout(timeout, start_connection(server, project_root))
            .await
            .map_err(|_| format!("MCP server \"{name}\" startup timed out"))?
            .map_err(|error| error.message(name))?;
        let tools: Vec<String> = connection
            .tools
            .lock()
            .map(|tools| tools.iter().map(|tool| tool.raw_name.clone()).collect())
            .unwrap_or_default();
        connection.stop();
        Ok(tools)
    }

    /// 关闭全部连接：先取消，2 秒内优雅退出；随后强制终止 stdio 进程组；返回释放的连接数。
    pub async fn shutdown(&self) -> usize {
        let connections: Vec<Arc<Connection>> = {
            let mut slots = self.slots.lock().await;
            if let Ok(mut terminal) = self.settled_terminal.lock() {
                terminal.clear();
            }
            slots
                .drain()
                .filter_map(|(_, slot)| slot.connection)
                .collect()
        };
        let count = connections.len();
        wait_and_kill(&connections, Duration::from_secs(2)).await;
        count
    }

    /// 在事件循环同步更新目标根集合代次，并派发后台异步收敛任务。
    pub fn schedule_retain_roots(self: &Arc<Self>, active_roots: Vec<PathBuf>) {
        let target_epoch = self.declare_active_roots(&active_roots);
        if tokio::runtime::Handle::try_current().is_err() {
            return;
        }
        let manager = self.clone();
        tokio::spawn(async move {
            manager.retain_roots_at(target_epoch).await;
        });
    }

    /// 停止并移除不在 `active_roots` 中的全部项目级 MCP 连接、启动计数与快照缓存。
    pub async fn retain_roots(&self, active_roots: &[PathBuf]) {
        let target_epoch = self.declare_active_roots(active_roots);
        self.retain_roots_at(target_epoch).await;
    }

    async fn retain_roots_at(&self, target_epoch: u64) {
        let _retain_guard = self.retain_lock.lock().await;
        let stopped: Vec<Arc<Connection>> = {
            let mut slots = self.slots.lock().await;
            let coord = self.lock_roots();
            let is_live = |root: &Path| -> bool {
                let norm = normalize_root(root);
                coord
                    .active_roots
                    .as_ref()
                    .is_none_or(|active| active.contains(&norm))
                    || coord
                        .root_epochs
                        .get(&norm)
                        .is_some_and(|&epoch| epoch > target_epoch)
            };
            let stale_keys: Vec<(PathBuf, String)> = slots
                .keys()
                .filter(|(root, _)| !is_live(root))
                .cloned()
                .collect();
            let mut removed = Vec::new();
            for key in stale_keys {
                if let Some(slot) = slots.remove(&key)
                    && let Some(conn) = slot.connection
                {
                    removed.push(conn);
                }
            }
            if let Ok(mut totals) = self.startup_totals.lock() {
                totals.retain(|root, _| is_live(root));
            }
            if let Ok(mut cache) = self.snapshot_cache.lock() {
                cache.retain(|root, _| is_live(root));
            }
            if let Ok(mut terminal) = self.settled_terminal.lock() {
                terminal.retain(|root, _| is_live(root));
            }
            removed
        };
        if !stopped.is_empty() {
            wait_and_kill(&stopped, Duration::from_millis(800)).await;
        }
    }

    /// 强制重启一个（或全部）server：释放连接后下一次预热重新启动。
    pub async fn restart(&self, project_root: &Path, server: Option<&str>) {
        let norm = normalize_root(project_root);
        let mut stopped = Vec::new();
        {
            let mut slots = self.slots.lock().await;
            let keys: Vec<(PathBuf, String)> = slots
                .keys()
                .filter(|(root, name)| root == &norm && server.is_none_or(|server| name == server))
                .cloned()
                .collect();
            for key in keys {
                self.set_settled_terminal(&key.0, &key.1, false);
                if let Some(slot) = slots.remove(&key)
                    && let Some(connection) = slot.connection
                {
                    stopped.push(connection);
                }
            }
        }
        for connection in stopped {
            stop_connection_gracefully(connection);
        }
        let _ = self.refresh_cached_snapshot(&norm).await;
    }

    /// 当前状态（设置页 / 启动进度）。
    pub async fn statuses(&self, project_root: &Path) -> Vec<(String, ServerStatus)> {
        let norm = normalize_root(project_root);
        let slots = self.slots.lock().await;
        let mut out: Vec<(String, ServerStatus)> = slots
            .iter()
            .filter(|((root, _), _)| root == &norm)
            .map(|((_, name), slot)| (name.clone(), slot.status.clone()))
            .collect();
        out.sort_by(|left, right| left.0.cmp(&right.0));
        out
    }
}

async fn wait_and_kill(connections: &[Arc<Connection>], budget: Duration) {
    for connection in connections {
        connection.stop();
    }
    let deadline = tokio::time::Instant::now() + budget;
    for connection in connections {
        while !connection.client.is_closed() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // 直接子进程退出不等于它拉起的子进程树退出：整组兜底。
        connection.kill_group();
    }
}

fn stop_connection_gracefully(connection: Arc<Connection>) {
    if tokio::runtime::Handle::try_current().is_err() {
        connection.stop();
        connection.kill_group();
        return;
    }
    tokio::spawn(async move {
        wait_and_kill(&[connection], Duration::from_millis(500)).await;
    });
}

impl Default for McpManager {
    fn default() -> Self {
        Self::new()
    }
}

/// 进程级单例。
pub fn manager() -> &'static Arc<McpManager> {
    static MANAGER: OnceLock<Arc<McpManager>> = OnceLock::new();
    MANAGER.get_or_init(|| Arc::new(McpManager::new()))
}

#[cfg(test)]
mod tests;
