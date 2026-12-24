//! 每轮冻结 MCP 快照：读配置、合并作用域、后台预热、取最近一次缓存。
//!
//! 首轮若 server 尚未就绪，本轮不带 MCP 工具；后台启动完成后下一轮即可用。
//! 快照本身在 turn 起点读取，同一 turn 的多次采样复用同一份。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::app::state::AppState;
use crate::config::mcp::{
    EffectiveServer, McpScope, effective_servers, load_mcp, project_mcp_path, user_mcp_path,
};
use crate::db::service::Persistence;
use crate::mcp::{McpManager, McpToolSnapshot, ServerStatus, global_manager};
use crate::settings::service::ProjectView;

/// 读磁盘配置并合并出某个项目的生效 server 列表。
pub(crate) fn effective_for_root(persistence: &Persistence, root: &Path) -> Vec<EffectiveServer> {
    let user = user_mcp_path()
        .ok()
        .and_then(|path| load_mcp(&path).ok().flatten());
    let project = project_mcp_path(root)
        .ok()
        .and_then(|path| load_mcp(&path).ok().flatten());
    let trusted = persistence.is_trusted(root);
    let threshold = crate::config::mcp::effective_defer_threshold(
        user.as_ref(),
        project.as_ref(),
        trusted,
        Some(root),
    );
    global_manager().set_defer_threshold(root, threshold);
    effective_servers(user.as_ref(), project.as_ref(), trusted, Some(root))
}

/// 后台预热一个项目；事件层在配置变化 / 登录后调用。
pub(crate) fn prewarm_root(persistence: &Persistence, root: &Path) {
    let servers = effective_for_root(persistence, root);
    global_manager().prewarm(root.to_path_buf(), servers);
}

/// 取本轮冻结的 MCP 快照。
pub(crate) fn snapshot_for_turn(
    persistence: &Persistence,
    workspace_root: Option<&Path>,
) -> Arc<McpToolSnapshot> {
    let Some(root) = workspace_root else {
        return Arc::new(McpToolSnapshot::default());
    };
    let servers = effective_for_root(persistence, root);
    let manager = global_manager();
    manager.prewarm(root.to_path_buf(), servers);
    manager.cached_snapshot(root)
}

/// 取本轮冻结且排除了当前窗格已禁用 server 的 MCP 快照。
pub(crate) fn snapshot_for_turn_with_disabled(
    persistence: &Persistence,
    workspace_root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Arc<McpToolSnapshot> {
    snapshot_for_turn(persistence, workspace_root).without_servers(disabled_servers)
}

/// 解析子代理的 MCP 快照：若 `child_cwd` 与 `workspace_root` 不同且拥有独立的
/// 已信任项目级 MCP 配置或非空缓存快照，则优先使用 `child_cwd`；否则回退 `workspace_root`
/// （确保 linked worktree 内的子代理零阻塞继承主仓已预热的 MCP 快照）。
pub(crate) fn snapshot_for_cwd_or_workspace_with_disabled(
    persistence: &Persistence,
    child_cwd: Option<&Path>,
    workspace_root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Arc<McpToolSnapshot> {
    resolve_cwd_or_workspace_snapshot(
        global_manager(),
        persistence,
        child_cwd,
        workspace_root,
        disabled_servers,
        |root| has_project_mcp_config(persistence, root, disabled_servers),
    )
}

/// 异步获取本轮冻结 MCP 快照：若存在尚未结算的启用 server，在有界预算内等待结算
/// （3000ms 覆盖常见 `npx` 冷启动 server ~2s；全部就绪会立刻提前返回，热启动 0ms）。
pub(crate) const COLD_START_WAIT_BUDGET: Duration = Duration::from_millis(3000);

/// 供 `tokio::spawn` 异步启动阶段使用的 MCP 短等上下文（提前在主线程采集非 `Send` 配置）。
pub(crate) struct PendingMcpWait {
    pub root: PathBuf,
    pub servers: Vec<EffectiveServer>,
    pub disabled: BTreeSet<String>,
}

/// 若目标根存在尚未结算（未进入就绪缓存也未进入失败/登录终态）的启用 MCP server，则返回异步短等上下文。
pub(crate) fn pending_wait_spec(
    persistence: &Persistence,
    root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Option<PendingMcpWait> {
    let root = root?;
    let servers = effective_for_root(persistence, root);
    pending_wait_spec_for_manager(global_manager(), root, servers, disabled_servers)
}

/// 严格按已解析冻结快照 `snapshot.project()`（缺失时回退 `fallback_root`）判定是否需要异步短等，
/// 避免 linked worktree 无独立 `.mcp.json` 时误对 `cwd` 重复拉起一套 MCP 覆盖主仓快照。
pub(crate) fn pending_wait_spec_for_snapshot(
    persistence: &Persistence,
    snapshot: &McpToolSnapshot,
    fallback_root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Option<PendingMcpWait> {
    let effective_root = snapshot.project().or(fallback_root)?;
    pending_wait_spec(persistence, Some(effective_root), disabled_servers)
}

pub(crate) fn pending_wait_spec_for_manager(
    manager: &McpManager,
    root: &Path,
    servers: Vec<EffectiveServer>,
    disabled_servers: &BTreeSet<String>,
) -> Option<PendingMcpWait> {
    manager
        .has_unsettled_enabled_servers(root, &servers, disabled_servers)
        .then(|| PendingMcpWait {
            root: root.to_path_buf(),
            servers,
            disabled: disabled_servers.clone(),
        })
}

/// 在 `wait_budget` 上限内有界等待冷启动或进行中预热完成，超时则回退当前缓存。
#[cfg(test)]
pub(crate) async fn snapshot_for_turn_with_wait(
    persistence: &Persistence,
    root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
    wait_budget: Duration,
) -> Arc<McpToolSnapshot> {
    let Some(root) = root else {
        return Arc::new(McpToolSnapshot::default());
    };
    let servers = effective_for_root(persistence, root);
    snapshot_for_manager_with_wait(
        global_manager(),
        root,
        servers,
        disabled_servers,
        wait_budget,
    )
    .await
}

pub(crate) async fn snapshot_for_manager_with_wait(
    manager: &Arc<McpManager>,
    root: &Path,
    servers: Vec<EffectiveServer>,
    disabled_servers: &BTreeSet<String>,
    wait_budget: Duration,
) -> Arc<McpToolSnapshot> {
    let cached = manager
        .cached_snapshot(root)
        .without_servers(disabled_servers);
    if !manager.has_unsettled_enabled_servers(root, &servers, disabled_servers) {
        manager.prewarm(root.to_path_buf(), servers);
        return cached;
    }
    if wait_budget.is_zero() {
        manager.prewarm(root.to_path_buf(), servers);
        return manager
            .cached_snapshot(root)
            .without_servers(disabled_servers);
    }

    // 通过 watch cancel 有界取消等待，让 `snapshot_for` 把未完成任务移交后台而非直接 abort。
    let deadline = tokio::time::Instant::now() + wait_budget;
    let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
    let timer = tokio::spawn(async move {
        tokio::time::sleep_until(deadline).await;
        let _ = cancel_tx.send(true);
    });
    let snapshot = match tokio::time::timeout(
        wait_budget.saturating_add(Duration::from_millis(50)),
        manager.snapshot_for(root, &servers, cancel_rx),
    )
    .await
    {
        Ok(snapshot) => Arc::new(snapshot),
        Err(_) => manager.cached_snapshot(root),
    };
    timer.abort();

    let mut filtered = snapshot.without_servers(disabled_servers);
    if manager.has_unsettled_enabled_servers(root, &servers, disabled_servers) {
        // 若此前已有 `prewarm` 在途，第一次 `snapshot_for` 可能只带回已先就绪的子集；
        // 在剩余预算内短轮询至所有启用 server 结算或不再处于 Starting。
        while tokio::time::Instant::now() < deadline {
            let still_starting = manager.statuses(root).await.iter().any(|(name, status)| {
                !disabled_servers.contains(name) && matches!(status, ServerStatus::Starting)
            });
            let current = manager
                .cached_snapshot(root)
                .without_servers(disabled_servers);
            filtered = filtered.merge_monotonic(&current);
            if !still_starting
                || !manager.has_unsettled_enabled_servers(root, &servers, disabled_servers)
            {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(25))).await;
        }
    }
    filtered
}

fn has_project_mcp_config(
    persistence: &Persistence,
    root: &Path,
    disabled_servers: &BTreeSet<String>,
) -> bool {
    effective_for_root(persistence, root)
        .into_iter()
        .any(|server| {
            server.scope == McpScope::Project
                && server.config.enabled
                && !disabled_servers.contains(&server.name)
        })
}

fn snapshot_for_root_with_manager(
    manager: &Arc<McpManager>,
    persistence: &Persistence,
    root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Arc<McpToolSnapshot> {
    let Some(root) = root else {
        return Arc::new(McpToolSnapshot::default());
    };
    let servers = effective_for_root(persistence, root);
    manager.prewarm(root.to_path_buf(), servers);
    manager
        .cached_snapshot(root)
        .without_servers(disabled_servers)
}

fn resolve_cwd_or_workspace_snapshot(
    manager: &Arc<McpManager>,
    persistence: &Persistence,
    child_cwd: Option<&Path>,
    workspace_root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
    has_child_project_config: impl FnOnce(&Path) -> bool,
) -> Arc<McpToolSnapshot> {
    let Some(child) = child_cwd else {
        return snapshot_for_root_with_manager(
            manager,
            persistence,
            workspace_root,
            disabled_servers,
        );
    };
    let Some(workspace) = workspace_root else {
        return snapshot_for_root_with_manager(manager, persistence, Some(child), disabled_servers);
    };
    if crate::git::canonical_or_raw(child) == crate::git::canonical_or_raw(workspace) {
        return snapshot_for_root_with_manager(
            manager,
            persistence,
            Some(workspace),
            disabled_servers,
        );
    }
    let child_cached = manager
        .cached_snapshot(child)
        .without_servers(disabled_servers);
    if !child_cached.servers().is_empty() || !child_cached.tools().is_empty() {
        if has_child_project_config(child) {
            manager.prewarm(child.to_path_buf(), effective_for_root(persistence, child));
        }
        return child_cached;
    }
    if has_child_project_config(child) {
        return snapshot_for_root_with_manager(manager, persistence, Some(child), disabled_servers);
    }
    snapshot_for_root_with_manager(manager, persistence, Some(workspace), disabled_servers)
}

/// 当前打开工作区的仓库根（去重、保持稳定顺序；跳过逻辑远程工作区）。
pub(crate) fn project_roots(state: &AppState) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    for workspace in &state.workspaces {
        if workspace.is_remote() {
            continue;
        }
        if let Some(root) = workspace.repo_key() {
            seen.insert(root.to_path_buf());
        }
        for tab in &workspace.tabs {
            for id in tab.layout.pane_ids() {
                if let Some(override_root) = tab
                    .pane(id)
                    .and_then(|pane| pane.lx.session_workspace_override.as_ref())
                {
                    seen.insert(override_root.clone());
                }
            }
        }
    }
    seen.into_iter().collect()
}

/// 推送给设置页的项目视图（跳过逻辑远程工作区）。
pub(crate) fn project_views(state: &AppState, persistence: &Persistence) -> Vec<ProjectView> {
    state
        .workspaces
        .iter()
        .filter(|workspace| !workspace.is_remote())
        .filter_map(|workspace| workspace.repo_key())
        .map(|root| {
            let name = root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("workspace")
                .to_string();
            ProjectView {
                scope: crate::platform::path_text::scope_dir_name(root)
                    .unwrap_or_else(|| "workspace".into()),
                root: root.to_path_buf(),
                name,
                trusted: persistence.is_trusted(root),
            }
        })
        .fold(Vec::new(), |mut views, view| {
            if !views
                .iter()
                .any(|existing: &ProjectView| existing.root == view.root)
            {
                views.push(view);
            }
            views
        })
}

/// 配置变化后重新预热全部打开项目。
pub(crate) fn prewarm_projects(persistence: &Persistence, roots: &[PathBuf]) {
    for root in roots {
        prewarm_root(persistence, root);
    }
}

/// 强制重启某个 server（`None` = 全部）在所有打开项目里的连接。
pub(crate) fn restart_projects(persistence: &Persistence, roots: &[PathBuf], server: Option<&str>) {
    if tokio::runtime::Handle::try_current().is_err() {
        return;
    }
    let jobs: Vec<(PathBuf, Vec<EffectiveServer>)> = roots
        .iter()
        .map(|root| (root.clone(), effective_for_root(persistence, root)))
        .collect();
    let server = server.map(str::to_string);
    tokio::spawn(async move {
        let manager = global_manager().clone();
        for (root, servers) in jobs {
            manager.restart(&root, server.as_deref()).await;
            manager.prewarm(root, servers);
        }
    });
}

#[cfg(test)]
mod tests;
