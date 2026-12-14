//! PTY 会话单元测试：启动目录与回退。

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::*;

fn temp_dir(name: &str) -> PathBuf {
    let unique = format!(
        "lx-tui-pty-tests-{}-{}-{}",
        name,
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or_default()
    );
    let path = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&path).expect("temp dir");
    path
}

/// 启动会话、写入命令并收集输出，直到出现期望文本或超时。
fn run_command(
    session: &mut PtySession,
    receiver: &mpsc::Receiver<PtyEvent>,
    command: &str,
    needle: &str,
) -> String {
    session.write(command.as_bytes()).expect("pty write");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut output = String::new();
    while Instant::now() < deadline {
        match receiver.recv_timeout(Duration::from_millis(200)) {
            Ok(PtyEvent::Output(bytes)) => {
                output.push_str(&String::from_utf8_lossy(&bytes));
                if output.contains(needle) {
                    break;
                }
            }
            Ok(PtyEvent::Exited) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    output
}

#[test]
fn spawn_starts_shell_in_requested_cwd() {
    let dir = temp_dir("cwd");
    std::fs::write(dir.join("lx-tui-marker"), "lx-tui-marker-ok").expect("marker file");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, Some(dir.clone()), move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let output = run_command(
        &mut session,
        &receiver,
        "cat lx-tui-marker\n",
        "lx-tui-marker-ok",
    );
    session.kill();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(
        output.contains("lx-tui-marker-ok"),
        "shell did not start in requested cwd: {output:?}"
    );
}

#[test]
fn spawn_falls_back_to_process_cwd_when_none() {
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, None, move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let output = run_command(&mut session, &receiver, "cat Cargo.toml\n", "[package]");
    session.kill();
    assert!(
        output.contains("[package]"),
        "shell did not fall back to process cwd: {output:?}"
    );
}

#[test]
fn resolve_host_lx_exe_prefers_fresh_executable_sibling_and_falls_back_to_current_exe() {
    let dir = temp_dir("host-exe");
    let lx_tui_bin = dir.join("lx-tui");
    std::fs::write(&lx_tui_bin, b"tui").expect("write lx-tui");
    assert_eq!(
        resolve_host_lx_exe(Some(lx_tui_bin.clone())),
        Some(lx_tui_bin.clone())
    );

    let sibling_name = if cfg!(windows) { "lx.exe" } else { "lx" };
    let lx_bin = dir.join(sibling_name);
    std::fs::write(&lx_bin, b"lx").expect("write lx");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // 1. 无可执行权限的 sibling `lx` 必须回退 current_exe
        std::fs::set_permissions(&lx_bin, std::fs::Permissions::from_mode(0o644)).expect("chmod");
        assert_eq!(
            resolve_host_lx_exe(Some(lx_tui_bin.clone())),
            Some(lx_tui_bin.clone())
        );
        std::fs::set_permissions(&lx_bin, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    // 2. 可执行且不早于 lx-tui 时优先同目录 `lx`
    assert_eq!(
        resolve_host_lx_exe(Some(lx_tui_bin.clone())),
        Some(lx_bin.clone())
    );

    // 3. 若 lx-tui 比同目录残留 `lx` 更新（例如 `cargo run` 只重编了 lx-tui），回退 lx-tui
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(&lx_tui_bin, b"tui-newer").expect("rewrite lx-tui");
    assert_eq!(
        resolve_host_lx_exe(Some(lx_tui_bin.clone())),
        Some(lx_tui_bin)
    );
    let _ = lx_bin;
    assert_eq!(resolve_host_lx_exe(None), None);
    let empty_dir = temp_dir("host-exe-empty");
    assert_eq!(resolve_host_lx_exe(Some(empty_dir.join("missing"))), None);

    std::fs::remove_dir_all(&dir).expect("cleanup");
    std::fs::remove_dir_all(&empty_dir).expect("cleanup");
}

#[test]
fn spawn_with_host_injects_pane_host_env_vars() {
    let dir = temp_dir("host-env");
    let fake_exe = dir.join("fake-lx");
    let fake_db = dir.join("host.db");
    std::fs::write(&fake_exe, b"bin").expect("write fake exe");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn_with_host(
        PaneId::alloc(),
        80,
        24,
        Some(dir.clone()),
        PtyHostContext {
            host_exe: Some(fake_exe.clone()),
            host_db: Some(fake_db.clone()),
            host_manifest_dir: Some(dir.clone()),
        },
        move |event| {
            let _ = sender.send(event);
        },
    )
    .expect("pty spawns");
    let output = run_command(
        &mut session,
        &receiver,
        "printf 'PANE=%s EXE=%s DB=%s MANIFEST=%s DONE_%s\\n' \"$LX_TUI_PANE\" \"$LX_TUI_HOST_EXE\" \"$LX_TUI_HOST_DB\" \"$LX_TUI_HOST_MANIFEST_DIR\" \"OK\"\n",
        "DONE_OK",
    );
    session.kill();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(
        output.contains("PANE=1"),
        "expected LX_TUI_PANE=1 in {output:?}"
    );
    assert!(
        output.contains(&fake_exe.display().to_string()),
        "expected LX_TUI_HOST_EXE in {output:?}"
    );
    assert!(
        output.contains(&fake_db.display().to_string()),
        "expected LX_TUI_HOST_DB in {output:?}"
    );
    assert!(
        output.contains(&dir.display().to_string()),
        "expected LX_TUI_HOST_MANIFEST_DIR in {output:?}"
    );
}

/// 从 `PIDS=<sh_pid>:<sleep_pid>:<tag>` 格式输出中提取两个进程 PID。
fn parse_pids(output: &str, tag: &str) -> Option<(u32, u32)> {
    let tag_pos = output.rfind(tag)?;
    let prefix = &output[..tag_pos];
    let marker_pos = prefix.rfind("PIDS=")?;
    let body = prefix[marker_pos + "PIDS=".len()..].trim_end_matches(':');
    let (sh_raw, sleep_raw) = body.split_once(':')?;
    let sh_pid = sh_raw.trim().parse().ok()?;
    let sleep_pid = sleep_raw.trim().parse().ok()?;
    Some((sh_pid, sleep_pid))
}

#[test]
fn terminate_kills_grandchild_process_group_and_reaps_without_zombie() {
    let dir = temp_dir("terminate-group");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, Some(dir.clone()), move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let pty_pid = session.process_id().expect("pty child pid");

    let output = run_command(
        &mut session,
        &receiver,
        "sh -c 'sleep 30 & printf \"PIDS=%s:%s:GRND_%s\\n\" \"$$\" \"$!\" \"OK\"; wait'\n",
        "GRND_OK",
    );
    let (sh_pid, sleep_pid) =
        parse_pids(&output, "GRND_OK").unwrap_or_else(|| panic!("missing PIDS in {output:?}"));
    let sleep_start = crate::platform::process_start_time(sleep_pid);
    assert!(
        sleep_start.is_some(),
        "grandchild sleep({sleep_pid}) should be alive before terminate"
    );
    assert!(
        crate::platform::process_group_has_members(pty_pid),
        "pty process group {pty_pid} should have members before terminate"
    );
    assert!(
        crate::platform::process_group_has_members(sh_pid),
        "subshell process group {sh_pid} should have members before terminate"
    );

    session.terminate(true);
    // 幂等重复调用不应 panic 或出错
    session.terminate(true);
    session.kill();
    assert!(session.closed.load(Ordering::Acquire));
    assert!(session.killed);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut reaped = session.try_reap();
    while Instant::now() < deadline {
        reaped = reaped || session.try_reap();
        let pty_alive = crate::platform::process_group_has_members(pty_pid);
        let sh_alive = crate::platform::process_group_has_members(sh_pid);
        let sleep_alive = crate::platform::process_start_time(sleep_pid) == sleep_start;
        if reaped && !pty_alive && !sh_alive && !sleep_alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(reaped, "pty direct child {pty_pid} should be reaped");
    assert!(
        !crate::platform::process_group_has_members(pty_pid),
        "pty process group {pty_pid} should have no remaining members"
    );
    assert!(
        !crate::platform::process_group_has_members(sh_pid),
        "subshell process group {sh_pid} should have no remaining members"
    );
    assert_ne!(
        crate::platform::process_start_time(sleep_pid),
        sleep_start,
        "grandchild sleep({sleep_pid}) should be terminated"
    );
}

#[test]
fn send_group_sigterm_and_kill_terminates_process_group_and_stops_reader() {
    let dir = temp_dir("sigterm-kill");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, Some(dir.clone()), move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let pty_pid = session.process_id().expect("pty child pid");

    let output = run_command(
        &mut session,
        &receiver,
        "sh -c 'sleep 30 & printf \"PIDS=%s:%s:SIG_%s\\n\" \"$$\" \"$!\" \"OK\"; wait'\n",
        "SIG_OK",
    );
    let (sh_pid, sleep_pid) =
        parse_pids(&output, "SIG_OK").unwrap_or_else(|| panic!("missing PIDS in {output:?}"));
    let sleep_start = crate::platform::process_start_time(sleep_pid);
    assert!(sleep_start.is_some());

    session.send_group_sigterm();
    session.kill();
    assert!(session.closed.load(Ordering::Acquire));

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut reaped = session.try_reap();
    while Instant::now() < deadline {
        reaped = reaped || session.try_reap();
        let pty_alive = crate::platform::process_group_has_members(pty_pid);
        let sh_alive = crate::platform::process_group_has_members(sh_pid);
        let sleep_alive = crate::platform::process_start_time(sleep_pid) == sleep_start;
        if reaped && !pty_alive && !sh_alive && !sleep_alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(reaped, "pty direct child {pty_pid} should be reaped");
    assert!(!crate::platform::process_group_has_members(pty_pid));
    assert!(!crate::platform::process_group_has_members(sh_pid));
    assert_ne!(crate::platform::process_start_time(sleep_pid), sleep_start);
}

#[test]
fn try_reap_followed_by_terminate_is_idempotent_and_skips_signals() {
    let dir = temp_dir("reap-then-terminate");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, Some(dir.clone()), move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let pty_pid = session.process_id().expect("pty child pid");

    session.write(b"exit 0\n").expect("write exit");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if session.try_reap() {
            break;
        }
        let _ = receiver.recv_timeout(Duration::from_millis(20));
    }
    assert!(session.try_reap(), "shell should have exited and reaped");
    assert!(session.reaped);
    assert!(!session.is_own_group(pty_pid));

    // 已收割后无论调用 send_group_sigterm、terminate(false) 还是 terminate(true) 都必须安全幂等、
    // 跳过信号发送并完成关闭句柄清理。
    session.send_group_sigterm();
    session.terminate(true);
    session.terminate(false);
    session.kill();
    assert!(session.closed.load(Ordering::Acquire));
    assert!(session.killed);
    assert!(session.master.is_none());
    assert!(session.writer.is_none());
    assert!(session.try_reap());

    std::fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn is_own_group_rejects_reaped_session() {
    let current_pid = std::process::id();
    let current_start = crate::platform::process_start_time(current_pid);
    assert!(!PtySession::is_own_group_parts(
        current_pid,
        current_start,
        true
    ));
    if !cfg!(windows) {
        assert!(PtySession::is_own_group_parts(
            current_pid,
            current_start,
            false
        ));
    } else {
        assert!(PtySession::is_own_group_parts(current_pid, None, false));
    }
}

#[test]
fn kill_immediately_followed_by_drop_terminates_grandchild_without_blocking() {
    let dir = temp_dir("kill-drop-grace");
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn(PaneId::alloc(), 80, 24, Some(dir.clone()), move |event| {
        let _ = sender.send(event);
    })
    .expect("pty spawns");
    let pty_pid = session.process_id().expect("pty child pid");
    let output = run_command(
        &mut session,
        &receiver,
        "sh -c 'sleep 30 & printf \"PIDS=%s:%s:KD_%s\\n\" \"$$\" \"$!\" \"OK\"; wait'\n",
        "KD_OK",
    );
    let (sh_pid, sleep_pid) =
        parse_pids(&output, "KD_OK").unwrap_or_else(|| panic!("missing PIDS in {output:?}"));
    let sleep_start = crate::platform::process_start_time(sleep_pid);
    assert!(sleep_start.is_some());

    let start = Instant::now();
    session.kill();
    drop(session);
    // 非阻塞：主线程不应同步 sleep 200ms 才返回。
    assert!(
        start.elapsed() < Duration::from_millis(150),
        "kill + drop should hand off grace/reap to background thread"
    );

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let pty_alive = crate::platform::process_group_has_members(pty_pid);
        let sh_alive = crate::platform::process_group_has_members(sh_pid);
        let sleep_alive = crate::platform::process_start_time(sleep_pid) == sleep_start;
        if !pty_alive && !sh_alive && !sleep_alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }

    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(!crate::platform::process_group_has_members(pty_pid));
    assert!(!crate::platform::process_group_has_members(sh_pid));
    assert_ne!(crate::platform::process_start_time(sleep_pid), sleep_start);
}

#[test]
fn prepend_dir_to_path_env_prepends_and_deduplicates_priority() {
    let dir_a = PathBuf::from("/usr/local/bin");
    let dir_b = PathBuf::from("/tmp/lx-shim-bin");
    let dir_c = PathBuf::from("/opt/bin");

    // 空 PATH 直接写入。
    let from_empty = prepend_dir_to_path_env(None, &dir_b).expect("prepend empty");
    assert_eq!(
        std::env::split_paths(&from_empty).collect::<Vec<_>>(),
        vec![dir_b.clone()]
    );

    // 未包含时前置到头部，压过已有外部 PATH。
    let joined = std::env::join_paths([dir_a.clone(), dir_c.clone()]).expect("join");
    let updated = prepend_dir_to_path_env(Some(joined.as_os_str()), &dir_b).expect("prepended");
    let parts: Vec<PathBuf> = std::env::split_paths(&updated).collect();
    assert_eq!(parts, vec![dir_b.clone(), dir_a.clone(), dir_c.clone()]);

    // 已在头部时返回 None，避免冗余重写。
    assert_eq!(
        prepend_dir_to_path_env(Some(updated.as_os_str()), &dir_b),
        None
    );

    // 已存在但位于靠后位置时提升到头部并去重。
    let trailing =
        std::env::join_paths([dir_a.clone(), dir_b.clone(), dir_c.clone()]).expect("join trailing");
    let promoted = prepend_dir_to_path_env(Some(trailing.as_os_str()), &dir_b).expect("promoted");
    assert_eq!(
        std::env::split_paths(&promoted).collect::<Vec<_>>(),
        vec![dir_b, dir_a, dir_c]
    );
}

#[cfg(unix)]
#[test]
fn write_pane_lxc_shim_dispatches_host_exe_and_enforces_lx_pane() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("lxc-shim");
    let fake_host = dir.join("lx-tui");
    std::fs::write(&fake_host, "#!/bin/sh\nprintf 'MOCK_HOST:%s\\n' \"$*\"\n")
        .expect("write fake host");
    std::fs::set_permissions(&fake_host, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let shim_dir = dir.join("bin");
    let shim = write_pane_lxc_shim(&shim_dir, Some(&fake_host)).expect("write shim");
    assert!(shim.is_file());

    // 外部终端（未设置 LX_TUI_PANE 或空白/常见假值）启动交互窗口必须报错退出。
    for pane_val in [
        None,
        Some(""),
        Some("   "),
        Some("0"),
        Some("false"),
        Some("FALSE"),
        Some("no"),
        Some("off"),
    ] {
        let mut cmd = std::process::Command::new(&shim);
        cmd.env("LX_TUI_HOST_EXE", &fake_host);
        match pane_val {
            Some(v) => {
                cmd.env(LX_TUI_PANE_ENV, v);
            }
            None => {
                cmd.env_remove(LX_TUI_PANE_ENV);
            }
        }
        let out = cmd.output().expect("run shim outside pane");
        assert!(
            !out.status.success(),
            "shim must fail outside lx pane (LX_TUI_PANE={pane_val:?})"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("can only be launched inside an lx terminal pane"),
            "unexpected stderr: {stderr:?}"
        );
    }

    // 外部终端下 `--help` / `-h` / `help`（含 `chat --help` / `agent -h` / `-s s1 --help`）与 `--version` 照常放行。
    for (args, expected) in [
        (&["--version"][..], "MOCK_HOST:--version"),
        (&["-V"][..], "MOCK_HOST:-V"),
        (&["version"][..], "MOCK_HOST:version"),
        (&["--help"][..], "MOCK_HOST:chat --help"),
        (&["-h"][..], "MOCK_HOST:chat --help"),
        (&["help"][..], "MOCK_HOST:chat --help"),
        (&["chat", "--help"][..], "MOCK_HOST:chat --help"),
        (&["agent", "-h"][..], "MOCK_HOST:chat --help"),
        (&["-s", "ses_1", "--help"][..], "MOCK_HOST:chat --help"),
    ] {
        let out = std::process::Command::new(&shim)
            .args(args)
            .env("LX_TUI_HOST_EXE", &fake_host)
            .env_remove(LX_TUI_PANE_ENV)
            .output()
            .expect("run shim help/version");
        assert!(
            out.status.success(),
            "shim help/version failed for {args:?}: {out:?}"
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    }

    // 内部窗格（LX_TUI_PANE=1）下分派：无参 / `-s s1` 自动前置 `chat`，`chat`/`agent` 直传。
    let run_shim = |args: &[&str]| -> String {
        let out = std::process::Command::new(&shim)
            .args(args)
            .env(LX_TUI_PANE_ENV, "1")
            .env("LX_TUI_HOST_EXE", &fake_host)
            .output()
            .expect("run shim");
        assert!(out.status.success(), "shim failed: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(run_shim(&[]), "MOCK_HOST:chat");
    assert_eq!(run_shim(&["-s", "ses_1"]), "MOCK_HOST:chat -s ses_1");
    assert_eq!(
        run_shim(&["chat", "-s", "ses_2"]),
        "MOCK_HOST:chat -s ses_2"
    );
    assert_eq!(
        run_shim(&["agent", "-s", "ses_3"]),
        "MOCK_HOST:agent -s ses_3"
    );
    assert_eq!(run_shim(&["--version"]), "MOCK_HOST:--version");
    assert_eq!(run_shim(&["--help"]), "MOCK_HOST:chat --help");

    // 当子环境清空 `LX_TUI_HOST_EXE` 时，shim 必须回退到写入时固化的宿主路径而非直接 exit 127。
    let fallback_out = std::process::Command::new(&shim)
        .args(["-s", "ses_fallback"])
        .env(LX_TUI_PANE_ENV, "1")
        .env_remove("LX_TUI_HOST_EXE")
        .output()
        .expect("run shim without LX_TUI_HOST_EXE");
    assert!(
        fallback_out.status.success(),
        "shim fallback failed: {fallback_out:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&fallback_out.stdout).trim(),
        "MOCK_HOST:chat -s ses_fallback"
    );

    // 当 `LX_TUI_HOST_EXE` 与固化回退路径同时存在时，`LX_TUI_HOST_EXE` 优先；且带单引号路径安全转义。
    let quoted_dir = dir.join("it's a dir");
    std::fs::create_dir_all(&quoted_dir).expect("quoted dir");
    let quoted_fallback = quoted_dir.join("lx-tui");
    std::fs::write(
        &quoted_fallback,
        "#!/bin/sh\nprintf 'QUOTED_FALLBACK:%s\\n' \"$*\"\n",
    )
    .expect("write quoted fallback");
    std::fs::set_permissions(&quoted_fallback, std::fs::Permissions::from_mode(0o755))
        .expect("chmod");
    let quoted_shim_dir = dir.join("quoted-bin");
    let quoted_shim =
        write_pane_lxc_shim(&quoted_shim_dir, Some(&quoted_fallback)).expect("write quoted shim");
    let quoted_fallback_out = std::process::Command::new(&quoted_shim)
        .args(["-s", "ses_q"])
        .env(LX_TUI_PANE_ENV, "1")
        .env_remove("LX_TUI_HOST_EXE")
        .output()
        .expect("run quoted fallback");
    assert!(
        quoted_fallback_out.status.success(),
        "quoted fallback failed: {quoted_fallback_out:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&quoted_fallback_out.stdout).trim(),
        "QUOTED_FALLBACK:chat -s ses_q"
    );
    let env_override_out = std::process::Command::new(&quoted_shim)
        .args(["-s", "ses_override"])
        .env(LX_TUI_PANE_ENV, "1")
        .env("LX_TUI_HOST_EXE", &fake_host)
        .output()
        .expect("run env override");
    assert!(
        env_override_out.status.success(),
        "env override failed: {env_override_out:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&env_override_out.stdout).trim(),
        "MOCK_HOST:chat -s ses_override"
    );

    // 端到端验证：在新建的内部 PTY 窗格里直接执行裸 `lxc` 不报 command not found。
    let (sender, receiver) = mpsc::channel();
    let mut session = PtySession::spawn_with_host(
        PaneId::alloc(),
        80,
        24,
        Some(dir.clone()),
        PtyHostContext {
            host_exe: Some(fake_host.clone()),
            host_db: None,
            host_manifest_dir: None,
        },
        move |event| {
            let _ = sender.send(event);
        },
    )
    .expect("pty spawns");
    let output = run_command(
        &mut session,
        &receiver,
        "lxc --session ses_new && printf 'LXC_DONE_%s\\n' OK\n",
        "LXC_DONE_OK",
    );
    session.kill();
    std::fs::remove_dir_all(&dir).expect("cleanup");
    assert!(
        output.contains("MOCK_HOST:chat --session ses_new") && output.contains("LXC_DONE_OK"),
        "expected lxc to work inside newly spawned PTY without manual PATH setup: {output:?}"
    );
}

#[cfg(unix)]
#[test]
fn ensure_pane_lxc_bin_dir_always_uses_user_data_bin_never_sibling_dir() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("lxc-bin-isolation");
    let host_exe = dir.join("lx-tui");
    std::fs::write(&host_exe, "#!/bin/sh\nprintf 'HOST:%s\\n' \"$*\"\n").expect("write host");
    std::fs::set_permissions(&host_exe, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let bin_dir = ensure_pane_lxc_bin_dir(&PtyHostContext {
        host_exe: Some(host_exe.clone()),
        host_db: None,
        host_manifest_dir: None,
    })
    .expect("bin dir");

    let expected_bin = crate::config::user_data_root()
        .expect("user_data_root")
        .join("bin");
    assert_eq!(
        bin_dir, expected_bin,
        "must return <user_data_root>/bin instead of leaking host exe directory"
    );
    assert_ne!(bin_dir, dir, "must never return sibling build directory");
    assert!(bin_dir.join("lxc").is_file(), "shim file should exist");

    let isolated_bin = dir.join("isolated-bin");
    let shim = write_pane_lxc_shim(&isolated_bin, Some(&host_exe)).expect("write isolated shim");
    let out = std::process::Command::new(&shim)
        .env(LX_TUI_PANE_ENV, "1")
        .env_remove("LX_TUI_HOST_EXE")
        .output()
        .expect("run isolated shim");
    assert!(out.status.success(), "isolated shim failed: {out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "HOST:chat");

    std::fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn lx_tui_pane_value_parses_truthy_and_falsy_values() {
    use std::ffi::OsStr;

    for falsy in ["", " ", "\t\n", "0", " 0 ", "false", "FALSE", "no", "Off"] {
        assert!(
            !is_lx_tui_pane_value(OsStr::new(falsy)),
            "{falsy:?} must be treated as inactive"
        );
    }
    for truthy in ["1", " 1 ", "true", "yes"] {
        assert!(
            is_lx_tui_pane_value(OsStr::new(truthy)),
            "{truthy:?} must be treated as active"
        );
    }
}

#[test]
fn render_pane_lxc_shim_windows_contains_guard_fallback_and_help_scan() {
    let script = render_pane_lxc_shim_windows(r"C:\Program Files\LX!App\lx-tui.exe");
    assert!(script.contains("setlocal DisableDelayedExpansion"));
    assert!(script.contains(
        r#"if not exist "%LX_SHIM_HOST%" set "LX_SHIM_HOST=C:\Program Files\LX!App\lx-tui.exe""#
    ));
    assert!(script.contains("for %%A in (%*) do ("));
    assert!(script.contains("if not defined LX_TUI_PANE goto :outside_pane"));
    assert!(script.contains("if /I \"%LX_PANE%\"==\"false\" goto :outside_pane"));
    assert!(script.contains("can only be launched inside an lx terminal pane"));
    assert!(!script.contains("lxc.exe"));
}
