//! 统一资源释放编排：窗格/标签/工作区关闭回收与应用完全退出全链路清理。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use crate::app::effects::{Effect, ReleasedPane};
use crate::app::state::AppState;
use crate::db::service::Persistence;
use crate::pty::PtySession;
use crate::settings::service::SettingsService;
use crate::tiling::PaneId;
use crate::ui;

use super::agent_session::AgentSessionTracker;
use super::chat::{self, ChatStreams};

/// 退出阶段并行等待 PTY 进程组 `SIGTERM` 收尾的最大时间预算。
const PTY_SIGTERM_GRACE: Duration = Duration::from_millis(200);
/// 退出阶段并行等待 `SessionRuntime` 停止全部后台进程的总预算。
const RUNTIMES_EXIT_BUDGET: Duration = Duration::from_secs(3);
/// 退出阶段触发剩余会话 `SessionEnd` Hook 的最大等待预算。
const HOOKS_EXIT_BUDGET: Duration = Duration::from_millis(500);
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
pub(crate) fn apply_cleanup_effects(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    tracker: &mut AgentSessionTracker,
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
        prune_pane_caches(state, tracker, cache);
    }
    if let Some(active_roots) = mcp_roots {
        spawn_reconcile_mcp_roots(active_roots);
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
        spawn_reconcile_mcp_roots(active_roots);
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
    let surviving_sessions: HashSet<String> = state
        .all_pane_ids()
        .into_iter()
        .filter_map(|id| state.pane_anywhere(id))
        .filter_map(|pane| pane.lx.chat.session_id.clone())
        .collect();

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

        // 2. 只有当没有任何存活窗格继续持有该会话时，才释放该会话的子代理树与外部 ACP 实例。
        //    BTW 支线按既有设计保留在途运行直到自然落库。
        if let Some(session_id) = item.session_id.as_deref()
            && !surviving_sessions.contains(session_id)
        {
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
    changed
}

fn spawn_reconcile_mcp_roots(active_roots: Vec<PathBuf>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    tokio::spawn(async move {
        crate::mcp::global_manager()
            .retain_roots(&active_roots)
            .await;
    });
}

/// 应用完全退出全链路清理：确保活跃流、子代理、BTW、AI Web、ACP、PTY 进程组、
/// 后台进程管理器、Hooks、MCP、本地服务与数据库全部有序收尾。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn shutdown_for_exit(
    state: &mut AppState,
    sessions: Option<&mut HashMap<PaneId, PtySession>>,
    chat_streams: &mut ChatStreams,
    persistence: &mut Persistence,
    settings_service: Option<&SettingsService>,
    openclaw_bridge: Option<&mut chat::openclaw::OpenClawBridge>,
) {
    // 1. 取消全部在途 LLM 流（含主轮、Subagents、BTW、AI Web）并唤醒挂起交互。
    let has_web = chat_streams.has_active_web_runs();
    for key in chat_streams.cancel_keys() {
        chat_streams.cancel_stream(&key);
        let _ = chat::ask::cancel(state, chat_streams, &key);
        let _ = chat::approval::cancel(state, chat_streams, &key);
        chat::hybrid::wait::cancel_waits_for_key(chat_streams, &key);
    }
    if has_web {
        tokio::time::sleep(WEB_CANCEL_GRACE).await;
    }

    // 2. 并行回收所有外部 ACP 子进程（含 2.5s 超时与整组 SIGKILL 兜底）。
    chat::hybrid::shutdown_all_for_exit(chat_streams).await;

    // 3. 批量优雅退出全部 PTY 终端进程组，200ms 超时后强制整组 SIGKILL 并收割。
    if let Some(sessions) = sessions {
        shutdown_all_ptys(sessions).await;
    }

    // 4. 并发停杀全部会话后台 Shell `ProcessManager`（统一 3s 总预算），随后落库终态。
    shutdown_all_runtimes(chat_streams, persistence).await;

    // 5. 触发仍在运行的会话 `SessionEnd(exit)` Hook 并关闭异步 Hook 池。
    let _ = tokio::time::timeout(
        HOOKS_EXIT_BUDGET,
        chat::hooks::shutdown_for_exit(chat_streams),
    )
    .await;

    // 6. 关闭全部项目级 MCP 子进程（3s 预算，内部含 2s 优雅退出 + 整组 SIGKILL）。
    let _ = tokio::time::timeout(
        Duration::from_secs(3),
        crate::mcp::global_manager().shutdown(),
    )
    .await;

    // 7. 关闭本地设置 Web 服务与 OpenClaw Gateway 桥接。
    if let Some(service) = settings_service {
        service.shutdown();
    }
    if let Some(bridge) = openclaw_bridge {
        bridge.shutdown();
    }

    // 8. 提交编辑器草稿与布局快照并关闭数据库连接。
    persistence.shutdown(state);
}

async fn shutdown_all_ptys(sessions: &mut HashMap<PaneId, PtySession>) {
    if sessions.is_empty() {
        return;
    }
    for session in sessions.values() {
        session.send_group_sigterm();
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
        session.terminate(true);
    }
    sessions.clear();
}

async fn shutdown_all_runtimes(chat_streams: &mut ChatStreams, persistence: &Persistence) {
    let session_ids = chat_streams.runtimes.sessions();
    if session_ids.is_empty() {
        return;
    }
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
}
