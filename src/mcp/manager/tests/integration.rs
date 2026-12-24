//! 真实 stdio MCP server 的集成测试：懒启动、工具发现、调用、取消、超时与退出清理。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::config::mcp::McpScope;

fn python_available() -> bool {
    std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("mcp_echo.py")
}

fn server(name: &str, extra_env: BTreeMap<String, String>, startup_sec: u64) -> EffectiveServer {
    EffectiveServer {
        name: name.into(),
        scope: McpScope::User,
        config: McpServerConfig {
            enabled: true,
            transport: McpTransportConfig::Stdio {
                command: "python3".into(),
                args: vec![fixture().display().to_string()],
                cwd: None,
                env: extra_env,
                env_vars: Vec::new(),
            },
            startup_timeout_sec: Some(startup_sec),
            tool_timeout_sec: Some(30),
            enabled_tools: None,
            disabled_tools: Vec::new(),
            always_load: false,
        },
        shadowed_user: false,
    }
}

fn temp_pid_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "lx-mcp-test-{}-{}-{}.pid",
        name,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    ))
}

#[tokio::test]
async fn stdio_server_lists_and_calls_tools_then_shuts_down() {
    if !python_available() {
        return;
    }
    let pid_file = temp_pid_file("echo");
    let manager = Arc::new(McpManager::new());
    let project = std::env::temp_dir();
    let (tx, rx) = watch::channel(false);
    let snapshot = manager
        .snapshot_for(&project, &[server("echo", BTreeMap::new(), 10)], rx)
        .await;
    assert!(
        snapshot.tool("mcp__echo__echo").is_some(),
        "tools: {:?}",
        snapshot.tools()
    );
    let outcome = manager
        .call_tool(
            &snapshot,
            "sess-test",
            "mcp__echo__echo",
            json!({"text": "hello"}),
            watch::channel(false).1,
        )
        .await;
    match outcome {
        McpCallOutcome::Success { text, .. } => assert_eq!(text, "echo:hello"),
        other => panic!("unexpected {other:?}"),
    }
    let _ = pid_file;
    manager.shutdown().await;
    assert!(manager.statuses(&project).await.is_empty());
    drop(tx);
}

#[tokio::test]
async fn startup_timeout_marks_failed_and_does_not_retry() {
    let manager = McpManager::new();
    let project = std::env::temp_dir();
    let mut broken = server("broken", BTreeMap::new(), 1);
    broken.config.transport = McpTransportConfig::Stdio {
        command: "sleep".into(),
        args: vec!["10".into()],
        cwd: None,
        env: BTreeMap::new(),
        env_vars: Vec::new(),
    };
    let started = std::time::Instant::now();
    let _ = manager
        .snapshot_for(&project, &[broken.clone()], watch::channel(false).1)
        .await;
    assert!(started.elapsed() < Duration::from_secs(3));
    let statuses = manager.statuses(&project).await;
    assert!(
        matches!(statuses[0].1, ServerStatus::Failed { .. }),
        "{statuses:?}"
    );
    // 第二次 snapshot 不重新启动（Failed 不自动重试）：必须立即返回。
    let again = std::time::Instant::now();
    let _ = manager
        .snapshot_for(&project, &[broken], watch::channel(false).1)
        .await;
    assert!(again.elapsed() < Duration::from_millis(500));
    manager.shutdown().await;
}

#[tokio::test]
async fn cancelled_call_returns_without_waiting_for_server() {
    if !python_available() {
        return;
    }
    let manager = Arc::new(McpManager::new());
    let project = std::env::temp_dir();
    let snapshot = Arc::new(
        manager
            .snapshot_for(
                &project,
                &[server("echo", BTreeMap::new(), 10)],
                watch::channel(false).1,
            )
            .await,
    );
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let call_manager = manager.clone();
    let call_snapshot = snapshot.clone();
    let task = tokio::spawn(async move {
        call_manager
            .call_tool(
                &call_snapshot,
                "sess-test",
                "mcp__echo__sleep",
                json!({"seconds": 10}),
                cancel_rx,
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    cancel_tx.send(true).expect("cancel");
    let outcome = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("cancel must not wait for the server")
        .expect("join");
    assert_eq!(outcome, McpCallOutcome::Cancelled);
    manager.shutdown().await;
}

#[tokio::test]
async fn shutdown_terminates_the_stdio_process_group() {
    if !python_available() {
        return;
    }
    let pid_file = temp_pid_file("shutdown");
    let mut env = BTreeMap::new();
    env.insert("MCP_PID_FILE".to_string(), pid_file.display().to_string());
    let manager = McpManager::new();
    let project = std::env::temp_dir();
    let _ = manager
        .snapshot_for(
            &project,
            &[server("echo", env.clone(), 10)],
            watch::channel(false).1,
        )
        .await;
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid file")
        .trim()
        .parse()
        .expect("pid");
    assert!(crate::platform::process_group_has_members(pid));
    manager.shutdown().await;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while crate::platform::process_group_has_members(pid) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid),
        "child process group must be gone"
    );
    let _ = std::fs::remove_file(pid_file);
}

#[tokio::test]
async fn fingerprint_change_restarts_only_the_changed_server() {
    if !python_available() {
        return;
    }
    let project = std::env::temp_dir();
    let pid_a = temp_pid_file("a");
    let pid_b = temp_pid_file("b");
    let mut env_a = BTreeMap::new();
    env_a.insert("MCP_PID_FILE".into(), pid_a.display().to_string());
    let mut env_b = BTreeMap::new();
    env_b.insert("MCP_PID_FILE".into(), pid_b.display().to_string());
    let server_a = server("a", env_a, 10);
    let mut server_b = server("b", env_b, 10);
    let manager = McpManager::new();
    let _ = manager
        .snapshot_for(
            &project,
            &[server_a.clone(), server_b.clone()],
            watch::channel(false).1,
        )
        .await;
    let first_a: u32 = std::fs::read_to_string(&pid_a)
        .expect("a pid")
        .trim()
        .parse()
        .expect("a");
    let first_b: u32 = std::fs::read_to_string(&pid_b)
        .expect("b pid")
        .trim()
        .parse()
        .expect("b");
    server_b.config.disabled_tools = vec!["sleep".into()];
    let _ = manager
        .snapshot_for(&project, &[server_a, server_b], watch::channel(false).1)
        .await;
    let second_a: u32 = std::fs::read_to_string(&pid_a)
        .expect("a pid")
        .trim()
        .parse()
        .expect("a");
    let second_b: u32 = std::fs::read_to_string(&pid_b)
        .expect("b pid")
        .trim()
        .parse()
        .expect("b");
    assert_eq!(first_a, second_a, "unchanged server keeps its connection");
    assert_ne!(first_b, second_b, "changed server is restarted");
    manager.shutdown().await;
    let _ = std::fs::remove_file(pid_a);
    let _ = std::fs::remove_file(pid_b);
}

#[tokio::test]
async fn resources_are_listed_and_read_from_the_fixture_server() {
    if !python_available() {
        return;
    }
    let manager = Arc::new(McpManager::new());
    let project = std::env::temp_dir();
    let snapshot = Arc::new(
        manager
            .snapshot_for(
                &project,
                &[server("echo", BTreeMap::new(), 10)],
                watch::channel(false).1,
            )
            .await,
    );
    assert!(snapshot.has_resources());
    let listed = manager
        .list_resources(&snapshot, None, None, watch::channel(false).1)
        .await;
    match listed {
        McpCallOutcome::Success { text, .. } => {
            assert!(text.contains("echo://doc"), "{text}");
        }
        other => panic!("unexpected {other:?}"),
    }
    let read = manager
        .read_resource(
            &snapshot,
            "sess-test",
            "echo",
            "echo://doc",
            watch::channel(false).1,
        )
        .await;
    match read {
        McpCallOutcome::Success { text, .. } => {
            assert!(text.contains("resource-body"), "{text}");
        }
        other => panic!("unexpected {other:?}"),
    }
    // 慢资源读取在收到取消信号时必须立即返回 Cancelled，不挂死轮次。
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let call_manager = manager.clone();
    let call_snapshot = snapshot.clone();
    let task = tokio::spawn(async move {
        call_manager
            .read_resource(
                &call_snapshot,
                "sess-test",
                "echo",
                "echo://slow",
                cancel_rx,
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    cancel_tx.send(true).expect("cancel");
    let cancelled = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("resource read cancellation must not hang")
        .expect("join");
    assert_eq!(cancelled, McpCallOutcome::Cancelled);
    manager.shutdown().await;
}

#[tokio::test]
async fn rpc_error_from_tool_call_keeps_server_ready() {
    if !python_available() {
        return;
    }
    let manager = McpManager::new();
    let project = std::env::temp_dir();
    let snapshot = manager
        .snapshot_for(
            &project,
            &[server("echo", BTreeMap::new(), 10)],
            watch::channel(false).1,
        )
        .await;
    let failed = manager
        .call_tool(
            &snapshot,
            "sess-test",
            "mcp__echo__echo",
            json!({"text": "__rpc_error__"}),
            watch::channel(false).1,
        )
        .await;
    assert!(matches!(
        failed,
        McpCallOutcome::Failure {
            kind: McpFailureKind::Server,
            ..
        }
    ));
    let statuses = manager.statuses(&project).await;
    assert!(
        matches!(statuses[0].1, ServerStatus::Ready { .. }),
        "JSON-RPC error must not mark connection Failed: {statuses:?}"
    );
    let recovered = manager
        .call_tool(
            &snapshot,
            "sess-test",
            "mcp__echo__echo",
            json!({"text": "still-alive"}),
            watch::channel(false).1,
        )
        .await;
    assert!(matches!(
        recovered,
        McpCallOutcome::Success { ref text, .. } if text == "echo:still-alive"
    ));
    manager.shutdown().await;
}

#[tokio::test]
async fn tool_list_changed_replaces_the_connection_tools_for_later_snapshots() {
    if !python_available() {
        return;
    }
    let project = std::env::temp_dir();
    let tools_file = temp_pid_file("tools").with_extension("json");
    std::fs::write(
        &tools_file,
        r#"[{"name":"ping","description":"Ping","inputSchema":{"type":"object","properties":{}}}]"#,
    )
    .expect("tools file");
    let mut env = BTreeMap::new();
    env.insert(
        "MCP_TOOLS_FILE".to_string(),
        tools_file.display().to_string(),
    );
    let manager = McpManager::new();
    let first = manager
        .snapshot_for(
            &project,
            &[server("echo", env.clone(), 10)],
            watch::channel(false).1,
        )
        .await;
    assert!(first.tool("mcp__echo__ping").is_some());
    assert!(first.tool("mcp__echo__pong").is_none());
    // 更新工具列表文件并模拟 server 发送 notifications/tools/list_changed 后的回调。
    std::fs::write(
        &tools_file,
        r#"[{"name":"pong","description":"Pong","inputSchema":{"type":"object","properties":{}}}]"#,
    )
    .expect("updated tools file");
    let key = (normalize_root(&project), "echo".to_string());
    let connection = {
        let slots = manager.slots.lock().await;
        slots
            .get(&key)
            .and_then(|slot| slot.connection.clone())
            .expect("connection")
    };
    connection.tools_changed.store(true, Ordering::SeqCst);
    let second = manager
        .snapshot_for(
            &project,
            &[server("echo", env.clone(), 10)],
            watch::channel(false).1,
        )
        .await;
    assert!(
        first.tool("mcp__echo__ping").is_some(),
        "frozen first snapshot must not mutate"
    );
    assert!(second.tool("mcp__echo__pong").is_some());
    assert!(second.tool("mcp__echo__ping").is_none());
    // 缓存快照同样同步更新。
    let cached = manager.cached_snapshot(&project);
    assert!(cached.tool("mcp__echo__pong").is_some());
    assert!(cached.tool("mcp__echo__ping").is_none());
    manager.shutdown().await;
    let _ = std::fs::remove_file(tools_file);
}

#[tokio::test]
async fn retain_roots_keeps_active_root_and_terminates_orphaned_root() {
    if !python_available() {
        return;
    }
    let base = temp_pid_file("retain-roots");
    let project_a = base.join("project-a");
    let project_b = base.join("project-b");
    std::fs::create_dir_all(&project_a).expect("create project_a");
    std::fs::create_dir_all(&project_b).expect("create project_b");

    let pid_file_a = temp_pid_file("retain-a");
    let pid_file_b = temp_pid_file("retain-b");
    let mut env_a = BTreeMap::new();
    env_a.insert("MCP_PID_FILE".into(), pid_file_a.display().to_string());
    let mut env_b = BTreeMap::new();
    env_b.insert("MCP_PID_FILE".into(), pid_file_b.display().to_string());

    let manager = McpManager::new();
    let _ = manager
        .snapshot_for(
            &project_a,
            &[server("echo", env_a, 10)],
            watch::channel(false).1,
        )
        .await;
    let _ = manager
        .snapshot_for(
            &project_b,
            &[server("echo", env_b, 10)],
            watch::channel(false).1,
        )
        .await;

    let pid_a: u32 = std::fs::read_to_string(&pid_file_a)
        .expect("pid_a")
        .trim()
        .parse()
        .expect("parse pid_a");
    let pid_b: u32 = std::fs::read_to_string(&pid_file_b)
        .expect("pid_b")
        .trim()
        .parse()
        .expect("parse pid_b");
    assert!(crate::platform::process_group_has_members(pid_a));
    assert!(crate::platform::process_group_has_members(pid_b));

    manager.retain_roots(std::slice::from_ref(&project_a)).await;

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while crate::platform::process_group_has_members(pid_b) && std::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid_b),
        "orphaned project_b process group must be terminated"
    );
    assert!(manager.statuses(&project_b).await.is_empty());
    let cleared_snapshot = manager.cached_snapshot(&project_b);
    assert!(cleared_snapshot.tools().is_empty());
    assert!(cleared_snapshot.servers().is_empty());
    {
        let totals = manager.startup_totals.lock().expect("startup_totals");
        assert!(!totals.contains_key(&normalize_root(&project_b)));
        assert!(totals.contains_key(&normalize_root(&project_a)));
    }

    // 仍在使用的 project_a 连接、状态、快照与子进程组保持存活。
    assert!(crate::platform::process_group_has_members(pid_a));
    let statuses_a = manager.statuses(&project_a).await;
    assert!(
        matches!(statuses_a.as_slice(), [(name, ServerStatus::Ready { .. })] if name == "echo"),
        "project_a status must remain ready: {statuses_a:?}"
    );
    let snapshot_a = manager.cached_snapshot(&project_a);
    assert!(snapshot_a.tool("mcp__echo__echo").is_some());
    let outcome = manager
        .call_tool(
            &snapshot_a,
            "sess-retain",
            "mcp__echo__echo",
            json!({"text": "alive"}),
            watch::channel(false).1,
        )
        .await;
    assert!(matches!(
        outcome,
        McpCallOutcome::Success { ref text, .. } if text == "echo:alive"
    ));

    manager.shutdown().await;
    let _ = std::fs::remove_file(pid_file_a);
    let _ = std::fs::remove_file(pid_file_b);
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn retain_roots_keeps_server_alive_when_sharing_same_canonical_root() {
    if !python_available() {
        return;
    }
    let base = temp_pid_file("retain-canonical");
    let project = base.join("repo");
    std::fs::create_dir_all(project.join("nested")).expect("create nested dir");
    let alias = project.join("nested").join("..");
    assert_ne!(project, alias);
    assert_eq!(
        crate::git::canonical_or_raw(&project),
        crate::git::canonical_or_raw(&alias)
    );

    let pid_file = temp_pid_file("retain-alias-pid");
    let mut env = BTreeMap::new();
    env.insert("MCP_PID_FILE".into(), pid_file.display().to_string());

    let manager = McpManager::new();
    let _ = manager
        .snapshot_for(
            &project,
            &[server("echo", env, 10)],
            watch::channel(false).1,
        )
        .await;
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid")
        .trim()
        .parse()
        .expect("parse pid");
    assert!(crate::platform::process_group_has_members(pid));

    // 以等价的规范化别名传入 active_roots 时，共享同一仓库根的 server 不应被误杀。
    manager.retain_roots(&[alias]).await;

    assert!(crate::platform::process_group_has_members(pid));
    let statuses = manager.statuses(&project).await;
    assert!(
        matches!(statuses.as_slice(), [(name, ServerStatus::Ready { .. })] if name == "echo"),
        "{statuses:?}"
    );
    let snapshot = manager.cached_snapshot(&project);
    assert!(snapshot.tool("mcp__echo__echo").is_some());
    let outcome = manager
        .call_tool(
            &snapshot,
            "sess-alias",
            "mcp__echo__echo",
            json!({"text": "shared"}),
            watch::channel(false).1,
        )
        .await;
    assert!(matches!(
        outcome,
        McpCallOutcome::Success { ref text, .. } if text == "echo:shared"
    ));

    manager.shutdown().await;
    let _ = std::fs::remove_file(pid_file);
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn stale_retain_roots_does_not_evict_newer_prewarm_and_aborts_closed_prewarm() {
    if !python_available() {
        return;
    }
    let base = temp_pid_file("retain-epoch-race");
    let project_a = base.join("project-a");
    let project_b = base.join("project-b");
    let project_c = base.join("project-c");
    let project_d = base.join("project-d");
    for dir in [&project_a, &project_b, &project_c, &project_d] {
        std::fs::create_dir_all(dir).expect("create project dir");
    }

    let pid_file_a = temp_pid_file("race-a");
    let pid_file_b = temp_pid_file("race-b");
    let pid_file_c = temp_pid_file("race-c");
    let pid_file_d = temp_pid_file("race-d");
    let env_for = |path: &PathBuf| {
        let mut env = BTreeMap::new();
        env.insert("MCP_PID_FILE".to_string(), path.display().to_string());
        env
    };

    let manager = Arc::new(McpManager::new());
    let _ = manager
        .snapshot_for(
            &project_a,
            &[server("echo", env_for(&pid_file_a), 10)],
            watch::channel(false).1,
        )
        .await;
    let _ = manager
        .snapshot_for(
            &project_b,
            &[server("echo", env_for(&pid_file_b), 10)],
            watch::channel(false).1,
        )
        .await;
    let pid_b: u32 = std::fs::read_to_string(&pid_file_b)
        .expect("pid_b")
        .trim()
        .parse()
        .expect("parse pid_b");
    assert!(crate::platform::process_group_has_members(pid_b));

    // 先派发 `schedule_retain_roots([A])` 关闭 B，随后同帧立即 `prewarm(C)`：
    // 旧的异步 retain 任务不得误杀后注册的新工作区 C。
    manager.schedule_retain_roots(vec![project_a.clone()]);
    manager.prewarm(
        project_c.clone(),
        vec![server("echo", env_for(&pid_file_c), 10)],
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        let b_gone = !crate::platform::process_group_has_members(pid_b)
            && manager.statuses(&project_b).await.is_empty();
        let c_ready = manager
            .statuses(&project_c)
            .await
            .iter()
            .any(|(name, st)| name == "echo" && matches!(st, ServerStatus::Ready { .. }));
        if b_gone && c_ready {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid_b),
        "closed project_b must be terminated"
    );
    assert!(
        manager
            .statuses(&project_c)
            .await
            .iter()
            .any(|(name, st)| name == "echo" && matches!(st, ServerStatus::Ready { .. })),
        "newly prewarmed project_c must survive older retain_roots"
    );
    assert!(
        manager
            .cached_snapshot(&project_c)
            .tool("mcp__echo__echo")
            .is_some()
    );

    // 反向竞态：先派发 `prewarm(D)`，立即在同帧执行 `schedule_retain_roots([A, C])` 关闭 D，
    // prewarm 任务启动前即识别已出局，不得拉起或残留 D 的连接与快照。
    manager.prewarm(
        project_d.clone(),
        vec![server("echo", env_for(&pid_file_d), 10)],
    );
    manager.schedule_retain_roots(vec![project_a.clone(), project_c.clone()]);
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(manager.statuses(&project_d).await.is_empty());
    assert!(manager.cached_snapshot(&project_d).tools().is_empty());
    assert!(!pid_file_d.exists());

    manager.shutdown().await;
    for path in [&pid_file_a, &pid_file_b, &pid_file_c, &pid_file_d] {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(base);
}

#[tokio::test]
async fn finish_start_kills_orphaned_connection_when_slot_removed_mid_startup() {
    if !python_available() {
        return;
    }
    let base = temp_pid_file("orphan-finish-start");
    let project = base.join("proj");
    std::fs::create_dir_all(&project).expect("create project");
    let pid_file = temp_pid_file("orphan-pid");

    let script = base.join("slow_init.py");
    std::fs::write(
        &script,
        format!(
            r#"import json, os, sys, time
with open({pid_file:?}, "w") as f:
    f.write(str(os.getpid()))
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    if msg.get("method") == "initialize":
        time.sleep(0.25)
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":msg.get("id"),"result":{{"protocolVersion":"2025-06-18","capabilities":{{"tools":{{}}}},"serverInfo":{{"name":"slow","version":"0.0.1"}}}}}}) + "\n")
        sys.stdout.flush()
    elif msg.get("method") == "tools/list":
        sys.stdout.write(json.dumps({{"jsonrpc":"2.0","id":msg.get("id"),"result":{{"tools":[]}}}}) + "\n")
        sys.stdout.flush()
    elif msg.get("method") == "notifications/initialized":
        continue
"#,
            pid_file = pid_file.display().to_string()
        ),
    )
    .expect("write slow_init.py");

    let mut slow_server = server("slow", BTreeMap::new(), 10);
    slow_server.config.transport = McpTransportConfig::Stdio {
        command: "python3".into(),
        args: vec![script.display().to_string()],
        cwd: None,
        env: BTreeMap::new(),
        env_vars: Vec::new(),
    };

    let manager = Arc::new(McpManager::new());
    let (cancel_tx, cancel_rx) = watch::channel(false);
    let snap_mgr = manager.clone();
    let snap_proj = project.clone();
    let snap_srv = slow_server.clone();
    let task = tokio::spawn(async move {
        snap_mgr
            .snapshot_for(&snap_proj, &[snap_srv], cancel_rx)
            .await
    });

    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while !pid_file.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid written")
        .trim()
        .parse()
        .expect("parse pid");
    assert!(crate::platform::process_group_has_members(pid));

    // 取消 snapshot_for 等待并用 retain_roots(&[]) 在启动完成前移除 slot，
    // 随后后台 finish_start 完成时必须触发 stop() + kill_group() 清理孤儿进程组。
    let _ = cancel_tx.send(true);
    let _ = task.await;
    manager.retain_roots(&[]).await;

    let kill_deadline = std::time::Instant::now() + Duration::from_secs(3);
    while crate::platform::process_group_has_members(pid)
        && std::time::Instant::now() < kill_deadline
    {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !crate::platform::process_group_has_members(pid),
        "orphaned starting MCP process group {pid} must be killed when finish_start drops slot"
    );
    assert!(manager.statuses(&project).await.is_empty());

    let _ = std::fs::remove_file(pid_file);
    let _ = std::fs::remove_dir_all(base);
}

#[cfg(unix)]
#[tokio::test]
async fn deleted_symlink_root_normalizes_keys_and_is_reconciled() {
    if !python_available() {
        return;
    }
    let base = temp_pid_file("deleted-symlink");
    let real_dir = base.join("real");
    let link_dir = base.join("link");
    std::fs::create_dir_all(&real_dir).expect("create real_dir");
    std::os::unix::fs::symlink(&real_dir, &link_dir).expect("create symlink");

    let pid_file = temp_pid_file("symlink-pid");
    let mut env = BTreeMap::new();
    env.insert("MCP_PID_FILE".to_string(), pid_file.display().to_string());

    let manager = McpManager::new();
    let _ = manager
        .snapshot_for(
            &link_dir,
            &[server("echo", env, 10)],
            watch::channel(false).1,
        )
        .await;
    let pid: u32 = std::fs::read_to_string(&pid_file)
        .expect("pid")
        .trim()
        .parse()
        .expect("parse pid");
    assert!(crate::platform::process_group_has_members(pid));

    // 删除符号链接目录本身：入表时已按 canonical_or_raw 规范化为 real_dir，
    // 以 real_dir 保活时连接存活，清空 active_roots 时能正常回收。
    std::fs::remove_file(&link_dir).expect("remove symlink");
    manager.retain_roots(std::slice::from_ref(&real_dir)).await;
    assert!(crate::platform::process_group_has_members(pid));
    assert!(!manager.statuses(&real_dir).await.is_empty());

    manager.retain_roots(&[]).await;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while crate::platform::process_group_has_members(pid) && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!crate::platform::process_group_has_members(pid));
    assert!(manager.statuses(&real_dir).await.is_empty());

    let _ = std::fs::remove_file(pid_file);
    let _ = std::fs::remove_dir_all(base);
}
