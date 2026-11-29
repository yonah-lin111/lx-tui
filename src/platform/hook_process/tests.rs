//! `platform::hook_process` 单元测试：进程树隔离强杀、disarm 语义与 PowerShell 包装检查。

use std::path::Path;
use std::time::Duration;

use super::*;

#[test]
fn powershell_detection_and_exit_wrapper() {
    assert!(is_powershell_path("pwsh.exe"));
    assert!(is_powershell_path(
        "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"
    ));
    assert!(!is_powershell_path("cmd.exe"));

    let wrapped = wrap_powershell_exit_code("echo ok");
    assert!(wrapped.contains("$LASTEXITCODE"));

    let named = wrap_powershell_exit_code("process { $_ }");
    assert_eq!(named, "process { $_ }");
}

#[cfg(unix)]
fn group_alive(pgid: u32) -> bool {
    // SAFETY: signal 0 只检查进程组是否仍有存活成员。
    unsafe { libc::kill(-(pgid as libc::pid_t), 0) == 0 }
}

#[cfg(unix)]
async fn wait_group_gone(pgid: u32, timeout: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < deadline {
        if !group_alive(pgid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    !group_alive(pgid)
}

#[cfg(unix)]
#[tokio::test]
async fn dropping_guard_kills_child_and_descendants() {
    let dir = std::env::temp_dir();
    let cmd = build_hook_shell_command("sleep 30 & sleep 30", None, &dir);
    let (mut child, guard) = spawn_hook_command(cmd).expect("spawn hook");
    let pid = child.id().expect("pid");

    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(group_alive(pid), "hook 进程组应已运行");

    drop(guard);
    let _ = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    assert!(
        wait_group_gone(pid, Duration::from_secs(3)).await,
        "Drop guard 必须回收孙子进程"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn disarm_allows_clean_completion_and_reads_output() {
    let dir = Path::new("/tmp");
    let cmd = build_hook_shell_command("printf 'hook-ok'", None, dir);
    let (child, mut guard) = spawn_hook_command(cmd).expect("spawn hook");
    let output = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("timeout")
        .expect("wait_with_output");
    guard.disarm();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hook-ok");
}
