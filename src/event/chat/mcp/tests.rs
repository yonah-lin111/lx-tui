//! 单元测试；仅测试构建编译。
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
        destructive_hint: false,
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
            always_load: false,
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
    let none_snap =
        snapshot_for_turn_with_wait(&persistence, None, &BTreeSet::new(), Duration::from_secs(2))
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

#[tokio::test]
async fn pending_wait_spec_waits_when_one_server_ready_and_another_still_connecting() {
    let base = temp_dir("partial-ready");
    let manager = Arc::new(McpManager::new());

    // 模拟 fast 已就绪（在 cached_snapshot 中），slow 尚未结算（未就绪也未失败）。
    let fast = echo_server("fast", "echo", vec![]);
    let slow = echo_server("slow", "sleep", vec!["10".into()]);
    manager.store_test_snapshot(
        base.clone(),
        vec![ServerSnapshot {
            name: "fast".into(),
            instructions: None,
            has_resources: false,
        }],
        vec![McpToolEntry {
            server: "fast".into(),
            raw_name: "ping".into(),
            qualified: "mcp__fast__ping".into(),
            description: "ping".into(),
            parameters: serde_json::json!({"type": "object"}),
            read_only_hint: true,
            destructive_hint: false,
        }],
    );

    // 1. 当 fast 已就绪但 slow 尚未结算时，pending_wait_spec_for_manager 必须返回 Some。
    let wait = pending_wait_spec_for_manager(
        &manager,
        &base,
        vec![fast.clone(), slow.clone()],
        &BTreeSet::new(),
    );
    assert!(
        wait.is_some(),
        "one ready server must not short-circuit waiting for unsettled slow server"
    );

    // 2. 若 slow 被禁用，则所有启用 server 均已结算，不再需要等待。
    let disabled_slow = BTreeSet::from(["slow".to_string()]);
    assert!(
        pending_wait_spec_for_manager(
            &manager,
            &base,
            vec![fast.clone(), slow.clone()],
            &disabled_slow,
        )
        .is_none(),
        "disabled slow server should not trigger wait"
    );

    // 3. 若 slow 进入失败终态（启动命令不存在），则不再阻塞后续轮次等待。
    let missing = echo_server("missing", "definitely-nonexistent-mcp-binary-xyz", vec![]);
    let _ = snapshot_for_manager_with_wait(
        &manager,
        &base,
        vec![missing.clone()],
        &BTreeSet::new(),
        Duration::from_secs(2),
    )
    .await;
    assert!(
        !manager.has_unsettled_enabled_servers(&base, &[missing], &BTreeSet::new()),
        "failed server is settled and must not re-trigger cold start wait"
    );

    manager.shutdown().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn cold_start_wait_budget_is_3000ms_and_snapshot_root_prevents_worktree_relaunch() {
    assert_eq!(COLD_START_WAIT_BUDGET, Duration::from_millis(3000));
    let base = temp_dir("worktree-root-bind");
    let workspace = base.join("main-repo");
    let worktree = base.join("worktree-feat");
    std::fs::create_dir_all(&workspace).expect("ws");
    std::fs::create_dir_all(&worktree).expect("wt");

    let manager = Arc::new(McpManager::new());
    let cbm = echo_server("codebase-memory-mcp", "echo", vec![]);
    let cg = echo_server("codegraph", "echo", vec![]);
    manager.store_test_snapshot(
        workspace.clone(),
        vec![
            ServerSnapshot {
                name: "codebase-memory-mcp".into(),
                instructions: None,
                has_resources: false,
            },
            ServerSnapshot {
                name: "codegraph".into(),
                instructions: None,
                has_resources: false,
            },
        ],
        vec![],
    );

    let persistence = Persistence::without_database();
    let snap = resolve_cwd_or_workspace_snapshot(
        &manager,
        &persistence,
        Some(&worktree),
        Some(&workspace),
        &BTreeSet::new(),
        |_| false,
    );
    // 无独立项目级 MCP 的 worktree 必须解析回主仓 workspace，且对主仓而言所有启用 server 已就绪无需再等。
    let effective = snap.project().expect("effective project root");
    assert_eq!(
        effective,
        crate::git::canonical_or_raw(&workspace).as_path()
    );
    assert!(
        pending_wait_spec_for_manager(&manager, effective, vec![cbm, cg], &BTreeSet::new(),)
            .is_none(),
        "继承主仓已就绪快照时不得对 worktree 重复触发冷启动等待"
    );
    let _ = std::fs::remove_dir_all(&base);
}
