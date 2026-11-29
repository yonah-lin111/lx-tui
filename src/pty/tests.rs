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
