//! `command` 类型 Hook 执行器：并发写 stdin + 有界读双流 + 超时与进程树强杀。

use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

use futures::future::try_join3;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;

use super::types::HandlerRunResult;
use crate::platform::{build_hook_shell_command, spawn_hook_command};

/// stdout / stderr 单流读取上限（1 MiB），防止恶意或失控脚本撑爆内存。
const MAX_STREAM_BYTES: usize = 1024 * 1024;

/// 执行一条 `command` 类型 Hook。
///
/// 在同一个超时预算内并发完成 `stdin` 写入（容忍 `BrokenPipe`）与 `stdout`/`stderr` 读取，
/// 并在超时或取消时通过 `HookChildGuard` 强杀整棵后代进程树。
pub async fn run_command(
    command: &str,
    command_windows: Option<&str>,
    timeout_sec: u64,
    input_json: &str,
    cwd: &Path,
    mut cancel: watch::Receiver<bool>,
) -> HandlerRunResult {
    let started = Instant::now();
    if *cancel.borrow() {
        return HandlerRunResult {
            duration_ms: 0,
            error: Some("hook cancelled".to_string()),
            ..HandlerRunResult::default()
        };
    }

    let cmd = build_hook_shell_command(command, command_windows, cwd);
    let (mut child, mut guard) = match spawn_hook_command(cmd) {
        Ok(pair) => pair,
        Err(error) => {
            return HandlerRunResult {
                duration_ms: elapsed_ms(started),
                error: Some(format!("failed to spawn hook command: {error}")),
                ..HandlerRunResult::default()
            };
        }
    };

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let write_stdin = async move {
        if let Some(mut stdin) = stdin {
            if let Err(err) = stdin.write_all(input_json.as_bytes()).await
                && err.kind() != ErrorKind::BrokenPipe
            {
                return Err(format!("failed to write hook stdin: {err}"));
            }
            let _ = stdin.shutdown().await;
        }
        Ok(())
    };

    let read_stdout = read_bounded(stdout, MAX_STREAM_BYTES);
    let read_stderr = read_bounded(stderr, MAX_STREAM_BYTES);

    let budget = Duration::from_secs(timeout_sec.max(1));
    let io_future = async {
        let (_, out_bytes, err_bytes) = try_join3(write_stdin, read_stdout, read_stderr).await?;
        let status = child
            .wait()
            .await
            .map_err(|err| format!("failed to wait for hook process: {err}"))?;
        Ok::<_, String>((status, out_bytes, err_bytes))
    };

    tokio::select! {
        biased;
        _ = wait_cancel(&mut cancel) => {
            guard.terminate_now();
            let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
            HandlerRunResult {
                duration_ms: elapsed_ms(started),
                error: Some("hook cancelled".to_string()),
                ..HandlerRunResult::default()
            }
        }
        timed = tokio::time::timeout(budget, io_future) => {
            match timed {
                Ok(Ok((status, out_bytes, err_bytes))) => {
                    guard.disarm();
                    HandlerRunResult {
                        duration_ms: elapsed_ms(started),
                        exit_code: status.code(),
                        stdout: String::from_utf8_lossy(&out_bytes).into_owned(),
                        stderr: String::from_utf8_lossy(&err_bytes).into_owned(),
                        error: None,
                        llm_verdict: None,
                    }
                }
                Ok(Err(error)) => {
                    guard.terminate_now();
                    let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
                    HandlerRunResult {
                        duration_ms: elapsed_ms(started),
                        error: Some(error),
                        ..HandlerRunResult::default()
                    }
                }
                Err(_) => {
                    guard.terminate_now();
                    let _ = tokio::time::timeout(Duration::from_millis(200), child.wait()).await;
                    HandlerRunResult {
                        duration_ms: elapsed_ms(started),
                        error: Some(format!("hook timed out after {timeout_sec}s")),
                        ..HandlerRunResult::default()
                    }
                }
            }
        }
    }
}

async fn read_bounded<R>(stream: Option<R>, limit: usize) -> Result<Vec<u8>, String>
where
    R: AsyncRead + Unpin,
{
    let Some(mut reader) = stream else {
        return Ok(Vec::new());
    };
    let mut collected = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut chunk)
            .await
            .map_err(|err| format!("failed to read hook output: {err}"))?;
        if n == 0 {
            break;
        }
        let remaining = limit.saturating_sub(collected.len());
        if remaining > 0 {
            let take = n.min(remaining);
            collected.extend_from_slice(&chunk[..take]);
        }
    }
    Ok(collected)
}

async fn wait_cancel(cancel: &mut watch::Receiver<bool>) {
    if *cancel.borrow() {
        return;
    }
    loop {
        match cancel.changed().await {
            Ok(()) => {
                if *cancel.borrow_and_update() {
                    return;
                }
            }
            Err(_) => std::future::pending::<()>().await,
        }
    }
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
