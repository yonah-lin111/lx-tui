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

/// 异步获取本轮冻结 MCP 快照：若当前缓存为空且存在启用的 server，
/// 冷启动异步短等预算（仅在同步缓存为空且目标根配置了启用 MCP server 时触发）。
pub(crate) const COLD_START_WAIT_BUDGET: Duration = Duration::from_millis(1500);

/// 供 `tokio::spawn` 异步启动阶段使用的 MCP 短等上下文（提前在主线程采集非 `Send` 配置）。
pub(crate) struct PendingMcpWait {
    pub root: PathBuf,
    pub servers: Vec<EffectiveServer>,
    pub disabled: BTreeSet<String>,
}

/// 若目标根配置了启用 MCP server 且当前缓存快照为空，则返回异步短等上下文。
pub(crate) fn pending_wait_spec(
    persistence: &Persistence,
    root: Option<&Path>,
    disabled_servers: &BTreeSet<String>,
) -> Option<PendingMcpWait> {
    let root = root?;
    let cached = global_manager()
        .cached_snapshot(root)
        .without_servers(disabled_servers);
    if !cached.servers().is_empty() || !cached.tools().is_empty() {
        return None;
    }
    let servers = effective_for_root(persistence, root);
    let has_enabled = servers
        .iter()
        .any(|server| server.config.enabled && !disabled_servers.contains(&server.name));
    has_enabled.then(|| PendingMcpWait {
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
    if !cached.servers().is_empty() || !cached.tools().is_empty() {
        manager.prewarm(root.to_path_buf(), servers);
        return cached;
    }
    let has_enabled = servers
        .iter()
        .any(|server| server.config.enabled && !disabled_servers.contains(&server.name));
    if !has_enabled {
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
    if filtered.servers().is_empty() {
        // 若此前已有 `prewarm` 在途，第一次 `snapshot_for` 会立即返回空快照；
        // 在剩余预算内短轮询至预热落地或不再处于 Starting。
        while tokio::time::Instant::now() < deadline {
            let still_starting = manager.statuses(root).await.iter().any(|(name, status)| {
                !disabled_servers.contains(name) && matches!(status, ServerStatus::Starting)
            });
            if !still_starting {
                break;
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }
            tokio::time::sleep(remaining.min(Duration::from_millis(25))).await;
            let current = manager
                .cached_snapshot(root)
                .without_servers(disabled_servers);
            if !current.servers().is_empty() {
                filtered = current;
                break;
            }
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
mod tests {
    use super::*;
    use crate::app::state::{Workspace, WorkspaceRemote};
    use crate::config::mcp::{McpServerConfig, McpTransportConfig};
    use crate::mcp::{McpToolEntry, ServerSnapshot};
    use std::collections::BTreeMap;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let dir = std::env::temp_dir().join(format!(
            "lx-mcp-event-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn test_tool(server: &str, raw_name: &str) -> McpToolEntry {
        McpToolEntry {
            qualified: format!("mcp__{server}__{raw_name}"),
            server: server.into(),
            raw_name: raw_name.into(),
            description: format!("{server} {raw_name}"),
            parameters: serde_json::json!({"type": "object"}),
            read_only_hint: true,
        }
    }

    fn test_server_snap(name: &str) -> ServerSnapshot {
        ServerSnapshot {
            name: name.into(),
            instructions: Some(format!("use {name}")),
            has_resources: false,
        }
    }

    fn echo_server(name: &str, command: &str, args: Vec<String>) -> EffectiveServer {
        EffectiveServer {
            name: name.into(),
            scope: McpScope::Project,
            config: McpServerConfig {
                enabled: true,
                transport: McpTransportConfig::Stdio {
                    command: command.into(),
                    args,
                    cwd: None,
                    env: BTreeMap::new(),
                    env_vars: Vec::new(),
                },
                startup_timeout_sec: Some(10),
                tool_timeout_sec: Some(30),
                enabled_tools: None,
                disabled_tools: Vec::new(),
            },
            shadowed_user: false,
        }
    }

    #[test]
    fn project_roots_and_views_exclude_remote_workspaces() {
        let mut state = AppState::demo();
        let local_root = state.workspaces[0].repo_key().map(Path::to_path_buf);
        state.workspaces.push(Workspace::single_remote(
            "prod-box".into(),
            WorkspaceRemote {
                host_id: "remote-1".into(),
                display_target: "prod-box".into(),
                scope_key: PathBuf::from("remote://remote-1"),
                host_available: true,
            },
        ));

        let roots = project_roots(&state);
        assert!(
            roots.iter().all(|root| !root.starts_with("remote://")),
            "remote logical key must not leak into project_roots: {roots:?}"
        );
        if let Some(local) = local_root.as_ref() {
            assert!(roots.contains(local));
        }

        let persistence = Persistence::without_database();
        let views = project_views(&state, &persistence);
        assert!(
            views.iter().all(|view| !view.root.starts_with("remote://")),
            "remote logical key must not leak into project_views: {views:?}"
        );
        if let Some(local) = local_root.as_ref() {
            assert!(views.iter().any(|view| &view.root == local));
        }
    }

    #[test]
    fn snapshot_for_cwd_or_workspace_falls_back_to_warmed_workspace_for_worktree() {
        let base = temp_dir("worktree-fallback");
        let workspace = base.join("repo");
        let worktree = workspace.join(".worktrees").join("wt-1");
        std::fs::create_dir_all(&worktree).expect("mkdir worktree");

        global_manager().store_test_snapshot(
            workspace.clone(),
            vec![test_server_snap("codegraph")],
            vec![test_tool("codegraph", "explore")],
        );

        let persistence = Persistence::without_database();
        let snap = snapshot_for_cwd_or_workspace_with_disabled(
            &persistence,
            Some(&worktree),
            Some(&workspace),
            &BTreeSet::new(),
        );
        assert!(
            snap.tool("mcp__codegraph__explore").is_some(),
            "worktree must inherit warmed workspace MCP tools: {:?}",
            snap.tools()
        );
        assert_eq!(
            snap.project(),
            Some(crate::git::canonical_or_raw(&workspace).as_path())
        );

        let disabled = BTreeSet::from(["codegraph".to_string()]);
        let filtered = snapshot_for_cwd_or_workspace_with_disabled(
            &persistence,
            Some(&worktree),
            Some(&workspace),
            &disabled,
        );
        assert!(filtered.tools().is_empty());
        assert!(filtered.servers().is_empty());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshot_for_cwd_or_workspace_prefers_child_when_cached_or_project_configured() {
        let base = temp_dir("child-override");
        let workspace = base.join("repo");
        let child = workspace.join(".worktrees").join("wt-custom");
        let cold_child = workspace.join(".worktrees").join("wt-proj");
        std::fs::create_dir_all(&child).expect("mkdir child");
        std::fs::create_dir_all(&cold_child).expect("mkdir cold_child");

        let manager = Arc::new(McpManager::new());
        manager.store_test_snapshot(
            workspace.clone(),
            vec![test_server_snap("ws_srv")],
            vec![test_tool("ws_srv", "ping")],
        );
        manager.store_test_snapshot(
            child.clone(),
            vec![test_server_snap("child_srv")],
            vec![test_tool("child_srv", "inspect")],
        );

        let persistence = Persistence::without_database();
        // 1. child 已有独立缓存快照时优先使用 child。
        let child_snap = resolve_cwd_or_workspace_snapshot(
            &manager,
            &persistence,
            Some(&child),
            Some(&workspace),
            &BTreeSet::new(),
            |_| false,
        );
        assert!(child_snap.tool("mcp__child_srv__inspect").is_some());
        assert!(child_snap.tool("mcp__ws_srv__ping").is_none());

        // 2. child 唯一缓存的 server 被禁用且无项目级配置时，回退到 workspace 快照。
        let disabled_child = BTreeSet::from(["child_srv".to_string()]);
        let fallback = resolve_cwd_or_workspace_snapshot(
            &manager,
            &persistence,
            Some(&child),
            Some(&workspace),
            &disabled_child,
            |_| false,
        );
        assert!(fallback.tool("mcp__ws_srv__ping").is_some());

        // 3. child 有独立项目级配置时，即使缓存尚未就绪也锚定到 child 目录而非 workspace。
        let configured = resolve_cwd_or_workspace_snapshot(
            &manager,
            &persistence,
            Some(&cold_child),
            Some(&workspace),
            &BTreeSet::new(),
            |_| true,
        );
        assert_eq!(
            configured.project(),
            Some(crate::git::canonical_or_raw(&cold_child).as_path())
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[tokio::test]
    async fn snapshot_for_turn_with_wait_bounds_cold_start_and_collects_ready_server() {
        let base = temp_dir("wait-bound");
        let persistence = Persistence::without_database();

        // None root 立即返回空快照。
        let none_snap = snapshot_for_turn_with_wait(
            &persistence,
            None,
            &BTreeSet::new(),
            Duration::from_secs(2),
        )
        .await;
        assert!(none_snap.tools().is_empty());

        // 空配置或全部禁用时立即返回，不消耗 wait_budget。
        let manager = Arc::new(McpManager::new());
        let slow = echo_server("slow", "sleep", vec!["10".into()]);
        let disabled = BTreeSet::from(["slow".to_string()]);
        let started = std::time::Instant::now();
        let skipped = snapshot_for_manager_with_wait(
            &manager,
            &base,
            vec![slow.clone()],
            &disabled,
            Duration::from_secs(2),
        )
        .await;
        assert!(skipped.tools().is_empty());
        assert!(started.elapsed() < Duration::from_millis(200));

        // 慢 server 冷启动受 wait_budget 有界约束并回退空缓存。
        let slow_start = std::time::Instant::now();
        let timed_out = snapshot_for_manager_with_wait(
            &manager,
            &base,
            vec![slow],
            &BTreeSet::new(),
            Duration::from_millis(60),
        )
        .await;
        assert!(timed_out.servers().is_empty());
        assert!(slow_start.elapsed() < Duration::from_millis(800));
        manager.shutdown().await;

        // 真实 stdio echo server：在 wait_budget 内就绪并返回工具；prewarm 在途也能等到。
        let python_ok = std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_ok_and(|out| out.status.success());
        if python_ok {
            let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("mcp_echo.py");
            let echo = echo_server("echo", "python3", vec![fixture.display().to_string()]);

            let cold_mgr = Arc::new(McpManager::new());
            let ready = snapshot_for_manager_with_wait(
                &cold_mgr,
                &base,
                vec![echo.clone()],
                &BTreeSet::new(),
                Duration::from_secs(5),
            )
            .await;
            assert!(
                ready.tool("mcp__echo__echo").is_some(),
                "expected mcp__echo__echo after bounded wait: {:?}",
                ready.tools()
            );
            cold_mgr.shutdown().await;

            let prewarm_mgr = Arc::new(McpManager::new());
            prewarm_mgr.prewarm(base.clone(), vec![echo.clone()]);
            let waited_prewarm = snapshot_for_manager_with_wait(
                &prewarm_mgr,
                &base,
                vec![echo],
                &BTreeSet::new(),
                Duration::from_secs(5),
            )
            .await;
            assert!(
                waited_prewarm.tool("mcp__echo__echo").is_some(),
                "expected mcp__echo__echo when prewarm was already running: {:?}",
                waited_prewarm.tools()
            );
            prewarm_mgr.shutdown().await;
        }

        let _ = std::fs::remove_dir_all(&base);
    }
}
