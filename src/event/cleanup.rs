//! 统一资源释放编排：窗格/标签/工作区关闭回收与应用完全退出全链路清理。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::app::effects::{Effect, ReleasedPane};
use crate::app::state::AppState;
use crate::db::service::Persistence;
use crate::settings::service::SettingsService;
use crate::tiling::PaneId;
use crate::ui;

use super::agent_session::AgentSessionTracker;
use super::chat::{self, ChatStreams};
use super::remote::{PaneSession, RemoteConnectManager};

/// 退出阶段并行等待 PTY 进程组 `SIGTERM` 收尾的最大时间预算。
const PTY_SIGTERM_GRACE: Duration = Duration::from_millis(200);
/// 退出阶段并行等待 `SessionRuntime` 停止全部后台进程的总预算。
const RUNTIMES_EXIT_BUDGET: Duration = Duration::from_secs(3);
/// 退出阶段触发剩余会话 `SessionEnd` Hook 并回收异步池的最大等待预算。
const HOOKS_EXIT_BUDGET: Duration = Duration::from_millis(800);
/// 退出阶段等待在途 AI Web 子进程收到取消信号并 `kill().await` 的短预算。
const WEB_CANCEL_GRACE: Duration = Duration::from_millis(400);

/// 按当前存活窗格与工作目录裁剪进程追踪映射与历史渲染缓存。
pub(crate) fn prune_pane_caches(
    state: &AppState,
    tracker: &mut AgentSessionTracker,
    cache: &mut ui::RenderCache,
) {
    let mut alive_vec = state.all_pane_ids();
    if !alive_vec.contains(&state.right_web_id) {
        alive_vec.push(state.right_web_id);
    }
    let live_panes: HashSet<PaneId> = alive_vec.iter().copied().collect();
    let mut live_cwds = HashSet::new();
    for ws in &state.workspaces {
        if let Some(cwd) = ws.cwd.as_deref() {
            live_cwds.insert(crate::db::external_agents::normalize_fs_path(cwd));
        }
        for tab in &ws.tabs {
            for pane_id in tab.layout.pane_ids() {
                if let Some(cwd) = tab.pane(pane_id).and_then(|pane| pane.cwd.as_deref()) {
                    live_cwds.insert(crate::db::external_agents::normalize_fs_path(cwd));
                }
            }
        }
    }
    tracker.retain_panes(&live_panes, &live_cwds);
    cache.retain_panes(&alive_vec);
}

/// 处理主 TUI 队列中的 `ReleasePanes` 与 `ReconcileMcpRoots` 效应。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_cleanup_effects(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    tracker: &mut AgentSessionTracker,
    cache: &mut ui::RenderCache,
) -> bool {
    apply_cleanup_effects_with_remote(state, streams, persistence, tracker, cache, None)
}

/// 处理主 TUI 队列中的 `ReleasePanes` 与 `ReconcileMcpRoots` 效应，并同步取消已关闭窗格的在途远程连接。
pub(crate) fn apply_cleanup_effects_with_remote(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    tracker: &mut AgentSessionTracker,
    cache: &mut ui::RenderCache,
    mut remote_mgr: Option<&mut RemoteConnectManager>,
) -> bool {
    let mut released = Vec::new();
    let mut mcp_roots: Option<Vec<PathBuf>> = None;
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in std::mem::take(&mut state.effects) {
        match effect {
            Effect::ReleasePanes(items) => released.extend(items),
            Effect::ReconcileMcpRoots { active_roots } => mcp_roots = Some(active_roots),
            other => remaining.push(other),
        }
    }
    state.effects = remaining;

    let mut changed = false;
    if !released.is_empty() {
        if let Some(ref mut mgr) = remote_mgr {
            for item in &released {
                mgr.cancel(item.pane);
            }
        }
        changed |= release_panes(state, streams, persistence, &released);
        prune_pane_caches(state, tracker, cache);
    }
    if let Some(active_roots) = mcp_roots {
        super::inventory::retain_workspaces(state, &active_roots);
        spawn_reconcile_mcp_roots(active_roots);
    } else if !released.is_empty() {
        let live_roots: Vec<PathBuf> = state
            .workspaces
            .iter()
            .filter_map(|ws| ws.repo_key().map(Path::to_path_buf))
            .collect();
        super::inventory::retain_workspaces(state, &live_roots);
    }
    changed
}

/// 独立窗口模式下的窗格释放清理（无 PTY 与侧栏追踪器）。
pub(crate) fn apply_standalone_cleanup_effects(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    cache: &mut ui::RenderCache,
) -> bool {
    let mut released = Vec::new();
    let mut mcp_roots: Option<Vec<PathBuf>> = None;
    let mut remaining = Vec::with_capacity(state.effects.len());
    for effect in std::mem::take(&mut state.effects) {
        match effect {
            Effect::ReleasePanes(items) => released.extend(items),
            Effect::ReconcileMcpRoots { active_roots } => mcp_roots = Some(active_roots),
            other => remaining.push(other),
        }
    }
    state.effects = remaining;

    let mut changed = false;
    if !released.is_empty() {
        changed |= release_panes(state, streams, persistence, &released);
        let mut alive = state.all_pane_ids();
        if !alive.contains(&state.right_web_id) {
            alive.push(state.right_web_id);
        }
        cache.retain_panes(&alive);
    }
    if let Some(active_roots) = mcp_roots {
        super::inventory::retain_workspaces(state, &active_roots);
        spawn_reconcile_mcp_roots(active_roots);
    } else if !released.is_empty() {
        let live_roots: Vec<PathBuf> = state
            .workspaces
            .iter()
            .filter_map(|ws| ws.repo_key().map(Path::to_path_buf))
            .collect();
        super::inventory::retain_workspaces(state, &live_roots);
    }
    changed
}

/// 对已关闭窗格执行资源释放（不取消后台继续完成的 BTW 支线问答）。
pub(crate) fn release_panes(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    released: &[ReleasedPane],
) -> bool {
    let mut changed = false;
    let mut surviving_session_panes: HashMap<String, PaneId> = HashMap::new();
    for id in state.all_pane_ids() {
        if let Some(session_id) = state
            .pane_anywhere(id)
            .and_then(|pane| pane.lx.chat.session_id.clone())
        {
            surviving_session_panes.entry(session_id).or_insert(id);
        }
    }

    for item in released {
        // 1. 立即取消该窗格上的主轮流与 AI Web 流，并清理本窗格的用户本地命令。
        let pane_keys: Vec<_> = streams
            .cancel_keys()
            .into_iter()
            .filter(|key| {
                key.pane == item.pane
                    && !streams.subagents.contains_key(&key.session)
                    && !streams.btw.runs.contains_key(key)
            })
            .collect();
        for key in pane_keys {
            changed |= streams.cancel_stream(&key);
            changed |= chat::ask::cancel(state, streams, &key);
            changed |= chat::approval::cancel(state, streams, &key);
            chat::hybrid::wait::cancel_waits_for_key(streams, &key);
            chat::stop_turn_processes(streams, &key);
        }
        changed |= chat::user_shell::cancel(state, streams, item.pane);

        // 2. 只有当没有任何存活窗格继续持有该会话时，才释放该会话的子代理树与外部 ACP 实例；
        //    若仍有其他存活窗格共享该会话，则把外部 ACP 句柄重锚定到存活窗格以维持事件路由。
        if let Some(session_id) = item.session_id.as_deref() {
            if let Some(&surviving_pane) = surviving_session_panes.get(session_id) {
                for handle in streams.hybrid.runs.values_mut() {
                    if handle.parent_session == session_id && handle.parent_pane == item.pane {
                        handle.parent_pane = surviving_pane;
                        changed = true;
                    }
                }
                for (entry_pane, parent_session) in streams.hybrid.pending_spawns.values_mut() {
                    if parent_session == session_id && *entry_pane == item.pane {
                        *entry_pane = surviving_pane;
                        changed = true;
                    }
                }
                for (entry_pane, parent_session) in streams.hybrid.pending_resumes.values_mut() {
                    if parent_session == session_id && *entry_pane == item.pane {
                        *entry_pane = surviving_pane;
                        changed = true;
                    }
                }
            } else {
                let stopped = chat::subagent::stop_all_subagents_for_session(
                    state,
                    streams,
                    persistence,
                    item.workspace_cwd.as_deref(),
                    session_id,
                );
                if stopped > 0 {
                    changed = true;
                }
                chat::subagent::sweep_session_subagent_state(
                    streams,
                    persistence,
                    item.workspace_cwd.as_deref(),
                    session_id,
                );
                changed |= chat::hybrid::handle_cancel_external_agents(
                    state,
                    streams,
                    persistence,
                    None,
                    session_id,
                    None,
                );
            }
        }
    }
    changed
}

fn spawn_reconcile_mcp_roots(active_roots: Vec<PathBuf>) {
    crate::mcp::global_manager()
        .clone()
        .schedule_retain_roots(active_roots);
}

/// 应用完全退出时各子系统释放的资源统计（供恢复终端后打印给用户）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ExitCleanupReport {
    pub standalone: bool,
    pub cancelled_streams: usize,
    pub external_acp_runs: usize,
    pub pty_sessions: usize,
    pub runtime_sessions: usize,
    pub background_processes: usize,
    pub hook_sessions: usize,
    pub hook_engines: usize,
    pub mcp_servers: usize,
    pub settings_web: bool,
    pub openclaw_clients: usize,
    pub database_flushed: bool,
}

impl ExitCleanupReport {
    /// 格式化退出后终端展示的资源释放摘要（全英文）。
    pub(crate) fn format_terminal_summary(&self) -> String {
        let app = if self.standalone { "lx" } else { "lx-tui" };
        let mut items = Vec::new();
        if self.cancelled_streams > 0 {
            items.push(format!("  - active streams: {}", self.cancelled_streams));
        }
        if self.external_acp_runs > 0 {
            items.push(format!(
                "  - external ACP agents: {}",
                self.external_acp_runs
            ));
        }
        if self.pty_sessions > 0 {
            items.push(format!("  - PTY terminal sessions: {}", self.pty_sessions));
        }
        if self.background_processes > 0 || self.runtime_sessions > 0 {
            items.push(format!(
                "  - background processes: {} ({} session{})",
                self.background_processes,
                self.runtime_sessions,
                if self.runtime_sessions == 1 { "" } else { "s" }
            ));
        }
        if self.hook_sessions > 0 || self.hook_engines > 0 {
            items.push(format!(
                "  - hooks: {} session{}, {} engine{}",
                self.hook_sessions,
                if self.hook_sessions == 1 { "" } else { "s" },
                self.hook_engines,
                if self.hook_engines == 1 { "" } else { "s" }
            ));
        }
        if self.mcp_servers > 0 {
            items.push(format!("  - MCP servers: {}", self.mcp_servers));
        }
        if self.settings_web {
            items.push("  - settings web server: stopped".to_string());
        }
        if self.openclaw_clients > 0 {
            items.push(format!(
                "  - openclaw gateway clients: {}",
                self.openclaw_clients
            ));
        }
        if self.database_flushed {
            items.push("  - database & layouts: flushed".to_string());
        }
        if items.is_empty() {
            return format!("{app} exited (no active resources to release).");
        }
        format!("{app} exited; released resources:\n{}", items.join("\n"))
    }
}

/// 应用完全退出全链路清理：确保活跃流、子代理、BTW、AI Web、ACP、PTY 进程组、
/// 后台进程管理器、Hooks、MCP、本地服务与数据库全部有序收尾，并将摘要写入 `state.exit_cleanup_summary`。
// 退出清理需集中协调应用状态、PTY 集合、流运行时、持久层与可选外部服务句柄，保持显式参数。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn shutdown_for_exit(
    state: &mut AppState,
    sessions: Option<&mut HashMap<PaneId, PaneSession>>,
    chat_streams: &mut ChatStreams,
    persistence: &mut Persistence,
    settings_service: Option<&SettingsService>,
    openclaw_bridge: Option<&mut chat::openclaw::OpenClawBridge>,
) -> ExitCleanupReport {
    let mut report = ExitCleanupReport {
        standalone: state.standalone_lx,
        ..ExitCleanupReport::default()
    };

    // 1. 取消全部在途 LLM 流（含主轮、Subagents、BTW、AI Web）并唤醒挂起交互。
    let has_web = chat_streams.has_active_web_runs();
    let cancel_keys = chat_streams.cancel_keys();
    for key in &cancel_keys {
        if chat_streams.cancel_stream(key) {
            report.cancelled_streams += 1;
        }
        let _ = chat::ask::cancel(state, chat_streams, key);
        let _ = chat::approval::cancel(state, chat_streams, key);
        chat::hybrid::wait::cancel_waits_for_key(chat_streams, key);
    }
    if has_web {
        tokio::time::sleep(WEB_CANCEL_GRACE).await;
    }

    // 2. 并行回收所有外部 ACP 子进程（含 2.5s 超时与整组 SIGKILL 兜底）。
    report.external_acp_runs = chat::hybrid::shutdown_all_for_exit(chat_streams).await;

    // 3. 批量优雅退出全部 PTY 终端进程组，200ms 超时后强制整组 SIGKILL 并收割。
    if let Some(sessions) = sessions {
        report.pty_sessions = shutdown_all_ptys(sessions).await;
    }

    // 4. 并发停杀全部会话后台 Shell `ProcessManager`（统一 3s 总预算），随后落库终态。
    let (runtime_sessions, background_processes) =
        shutdown_all_runtimes(chat_streams, persistence).await;
    report.runtime_sessions = runtime_sessions;
    report.background_processes = background_processes;

    // 5. 触发仍在运行的会话 `SessionEnd(exit)` Hook 并关闭异步 Hook 池。
    if let Ok((hook_sessions, hook_engines)) = tokio::time::timeout(
        HOOKS_EXIT_BUDGET,
        chat::hooks::shutdown_for_exit(chat_streams),
    )
    .await
    {
        report.hook_sessions = hook_sessions;
        report.hook_engines = hook_engines;
    }

    // 6. 关闭全部项目级 MCP 子进程（3s 预算，内部含 2s 优雅退出 + 整组 SIGKILL）。
    if let Ok(mcp_servers) = tokio::time::timeout(
        Duration::from_secs(3),
        crate::mcp::global_manager().shutdown(),
    )
    .await
    {
        report.mcp_servers = mcp_servers;
    }

    // 7. 关闭本地设置 Web 服务与 OpenClaw Gateway 桥接。
    if let Some(service) = settings_service {
        service.shutdown();
        report.settings_web = true;
    }
    if let Some(bridge) = openclaw_bridge {
        report.openclaw_clients = bridge.shutdown();
    }

    // 8. 提交编辑器草稿与布局快照并关闭数据库连接。
    report.database_flushed = persistence.has_database();
    persistence.shutdown(state);
    state.exit_cleanup_summary = Some(report.format_terminal_summary());
    report
}

async fn shutdown_all_ptys(sessions: &mut HashMap<PaneId, PaneSession>) -> usize {
    let count = sessions.len();
    if count == 0 {
        return 0;
    }
    // 先通知本地 PTY 进程组优雅退出，再并发限时优雅断开所有远端 SSH 会话。
    for session in sessions.values() {
        session.send_group_sigterm();
    }
    {
        let remote_shutdowns: Vec<_> = sessions
            .values_mut()
            .filter(|s| s.is_remote())
            .map(PaneSession::shutdown_remote)
            .collect();
        if !remote_shutdowns.is_empty() {
            futures::future::join_all(remote_shutdowns).await;
        }
    }
    let deadline = tokio::time::Instant::now() + PTY_SIGTERM_GRACE;
    while tokio::time::Instant::now() < deadline {
        let mut all_reaped = true;
        for session in sessions.values_mut() {
            if !session.try_reap() {
                all_reaped = false;
            }
        }
        if all_reaped {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    for session in sessions.values_mut() {
        if !session.try_reap() {
            session.terminate(true);
        }
    }
    sessions.clear();
    count
}

async fn shutdown_all_runtimes(
    chat_streams: &mut ChatStreams,
    persistence: &Persistence,
) -> (usize, usize) {
    let session_ids = chat_streams.runtimes.sessions();
    let runtime_count = session_ids.len();
    if runtime_count == 0 {
        return (0, 0);
    }
    let mut process_count = 0usize;
    let mut set = tokio::task::JoinSet::new();
    for session in session_ids {
        if let Some(runtime) = chat_streams.runtimes.take(&session) {
            let manager = runtime.manager().clone();
            let workspace = manager.owner().workspace.clone();
            let epoch = runtime.epoch.clone();
            set.spawn(async move {
                manager.shutdown().await;
                (workspace, epoch, manager.snapshots())
            });
        }
    }
    let _ = tokio::time::timeout(RUNTIMES_EXIT_BUDGET, async {
        while let Some(res) = set.join_next().await {
            if let Ok((workspace, epoch, snapshots)) = res {
                process_count += snapshots.len();
                for snap in &snapshots {
                    chat_streams.clear_process_snapshot(snap.session_id);
                }
                chat::persist_terminal_snapshots(persistence, &workspace, &epoch, &snapshots);
                chat::user_shell::persist_reaped(
                    persistence,
                    &mut chat_streams.user_shell,
                    &snapshots,
                );
            }
        }
    })
    .await;
    set.abort_all();
    (runtime_count, process_count)
}
