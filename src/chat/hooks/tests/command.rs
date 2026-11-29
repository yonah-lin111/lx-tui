//! `command_runner` 单元测试：stdin 读写、BrokenPipe 容忍、超时与取消清理进程树。

use std::time::Duration;

use tokio::sync::watch;

use crate::chat::hooks::command_runner::run_command;

#[tokio::test]
async fn command_runner_reads_stdout_stderr_and_handles_broken_pipe() {
    let dir = std::env::temp_dir();
    let (_tx, cancel) = watch::channel(false);

    // 1. 正常读 stdin 并回显
    let res = run_command(
        "cat && printf 'warn' >&2",
        None,
        5,
        r#"{"ok":true}"#,
        &dir,
        cancel.clone(),
    )
    .await;
    assert_eq!(res.exit_code, Some(0));
    assert_eq!(res.stdout, r#"{"ok":true}"#);
    assert_eq!(res.stderr, "warn");
    assert!(res.error.is_none());

    // 2. 不读 stdin 立即退出 -> 容忍 BrokenPipe
    let large_payload = "x".repeat(256 * 1024);
    let fast = run_command("exit 0", None, 5, &large_payload, &dir, cancel).await;
    assert_eq!(fast.exit_code, Some(0));
    assert!(fast.error.is_none());
}

#[tokio::test]
async fn command_runner_times_out_and_cancels_cleanly() {
    let dir = std::env::temp_dir();
    let (_tx, cancel) = watch::channel(false);
    let timed_out = run_command("sleep 10", None, 1, "{}", &dir, cancel).await;
    assert!(
        timed_out
            .error
            .as_deref()
            .is_some_and(|msg| msg.contains("timed out"))
    );

    let (tx, cancel_rx) = watch::channel(false);
    let fut = run_command("sleep 10", None, 30, "{}", &dir, cancel_rx);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = tx.send(true);
    });
    let cancelled = fut.await;
    assert_eq!(cancelled.error.as_deref(), Some("hook cancelled"));
}
