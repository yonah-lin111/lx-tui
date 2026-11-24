//! 进程组隔离原语的 Unix 行为测试：整组回收、后台作业连带清理与 `pid = 0` 保护。

#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use super::*;

/// 进程组是否仍有存活成员（signal 0 只做存在性检查）。
#[cfg(unix)]
fn group_alive(pgid: u32) -> bool {
    // SAFETY: `kill` 只读取整数参数，signal 0 不发送任何信号。
    unsafe { libc::kill(-(pgid as libc::pid_t), 0) == 0 }
}

/// 轮询等待进程组消失（孤儿进程被 init 回收需要短暂时间）。
#[cfg(unix)]
fn wait_group_gone(pgid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !group_alive(pgid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    !group_alive(pgid)
}

/// spawn 一个独立进程组内的 shell：前台与后台各一个长睡眠。
#[cfg(unix)]
fn spawn_isolated_shell() -> (tokio::process::Child, u32) {
    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c")
        .arg("sleep 30 & sleep 30")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    configure_isolated_process_group(&mut cmd);
    let child = cmd.spawn().expect("spawn sh");
    let pgid = child.id().expect("child id");
    (child, pgid)
}

/// 强制击杀必须带走组内全部成员（含 shell 拉起的后台作业）。
#[cfg(unix)]
#[tokio::test]
async fn force_kill_reaps_whole_isolated_group() {
    let (mut child, pgid) = spawn_isolated_shell();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(group_alive(pgid), "独立进程组应已建立");

    force_kill_process_group(&mut child);
    child.wait().await.expect("wait shell");
    assert!(
        wait_group_gone(pgid, Duration::from_secs(3)),
        "后台 sleep 未被整组回收"
    );
}

/// SIGTERM 也应终止整组，子进程能被正常 `wait` 收尸。
#[cfg(unix)]
#[tokio::test]
async fn terminate_group_stops_shell_and_background_job() {
    let (mut child, pgid) = spawn_isolated_shell();
    tokio::time::sleep(Duration::from_millis(300)).await;

    terminate_process_group(pgid);
    let reaped = tokio::time::timeout(Duration::from_secs(3), child.wait()).await;
    assert!(reaped.is_ok(), "SIGTERM 后 shell 应及时退出");

    assert!(
        wait_group_gone(pgid, Duration::from_secs(3)),
        "后台 sleep 未被 SIGTERM 回收"
    );
}

/// `pid = 0` 必须被忽略：若守卫失效，`kill(0, …)` 会打死测试进程自身。
#[cfg(unix)]
#[test]
fn pid_zero_is_ignored() {
    terminate_process_group(0);
    force_kill_process_group_pid(0);

    // SAFETY: signal 0 只检查当前进程是否存在。
    let alive = unsafe { libc::kill(std::process::id() as libc::pid_t, 0) == 0 };
    assert!(alive, "pid 0 必须被忽略，不能波及当前进程");
}
