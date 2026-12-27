//! 进程管理器测试：短命令、非零退出、等待窗口、跨轮复用、stdin、停止与限额。
//!
//! 全部用真实子进程（`sh -c`），但命令都是「立刻结束/短暂运行」的小命令：
//! 不依赖网络、不读写用户文件、不启动开发服务器。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::chat::process::{
    ExecArgs, MAX_STDIN_BYTES, ProcessManager, ProcessOwner, ProcessState, ProcessUiEvent,
    StdinArgs, preview_input,
};

/// 测试用的独立临时目录（进程 cwd 落在这里，drop 时删除）。
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let sequence = std::sync::atomic::AtomicU64::new(0);
        let id = sequence.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lx-process-{}-{label}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// 构造一个绑定到临时工作区的管理器。
fn manager(dir: &TempDir) -> Arc<ProcessManager> {
    Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: dir.path.clone(),
            chat_session_id: "chat-1".into(),
            runtime_epoch: "epoch-1".into(),
        },
        None,
    ))
}

/// 命令行参数（Unix 用 `/bin/sh`，Windows 走默认 shell `cmd.exe`）。
fn exec(cmd: &str, yield_ms: u64) -> ExecArgs {
    ExecArgs {
        cmd: cmd.to_string(),
        workdir: None,
        shell: if cfg!(windows) {
            None
        } else {
            Some("/bin/sh".to_string())
        },
        login: false,
        tty: false,
        background: false,
        yield_time_ms: yield_ms,
        timeout_ms: Some(yield_ms.max(1)),
        max_output_tokens: MAX_OUTPUT_TOKENS,
    }
}

/// 交互参数（空写即只读输出）。
fn read_stdin(session_id: u64, yield_ms: u64) -> StdinArgs {
    StdinArgs {
        session_id,
        chars: String::new(),
        terminate: false,
        yield_time_ms: yield_ms,
        max_output_tokens: MAX_OUTPUT_TOKENS,
    }
}

#[tokio::test]
async fn short_command_returns_real_exit_code_and_output() {
    let dir = TempDir::new("short");
    let manager = manager(&dir);
    let result = manager
        .exec(exec("echo hello", 5_000), &dir.path, "call-1")
        .await
        .expect("exec");
    // ID 由**进程内全局**计数器分配（跨会话唯一），所以不可能是固定值 1；
    // 这里只断言它确实是个「管理器分配的小整数」而不是 OS PID。
    assert!(
        result.session_id < 10_000,
        "进程会话 ID 是管理器分配的序号，不是 OS PID：{}",
        result.session_id
    );
    assert_eq!(result.state, ProcessState::Exited { code: Some(0) });
    assert_eq!(result.exit_code, Some(0));
    assert!(!result.is_failure(), "退出码 0 不是失败");
    assert!(
        result.output.contains("hello"),
        "output: {:?}",
        result.output
    );
    assert!(result.command.contains("echo hello"));
}

/// 非零退出**不是**失败：命令跑完并给出了结果，退出码本身就是结果的一部分。
///
/// 真实案例：`pgrep -af ... ; ... | grep -c ...` 的 `grep -c` 在没有匹配时返回 1，
/// 这是"没找到"这个答案的正常表达，把它标成失败会让界面显示红叉。
#[cfg(target_os = "macos")]
#[tokio::test]
async fn exec_observed_wraps_commands_in_seatbelt() {
    let dir = TempDir::new("seatbelt");
    let manager = manager(&dir);
    let root = std::fs::canonicalize(&dir.path).expect("canonical workspace");
    let outside = std::env::temp_dir().join(format!(
        "lx-seatbelt-outside-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let spec = crate::platform::sandbox::SandboxSpec {
        cwd: &root,
        writable_roots: std::slice::from_ref(&root),
        ephemeral_writable_roots: &[],
        read_only_paths: &[],
        ephemeral_read_only_paths: &[],
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 16,
        network_access: false,
    };
    let script = format!("echo ok > inside.txt; echo bad > '{}'", outside.display());
    let result = manager
        .exec_observed(
            exec(&script, 5_000),
            &dir.path,
            "call-sandbox",
            Some(&spec),
            &|_| {},
        )
        .await
        .expect("exec");
    assert!(dir.path.join("inside.txt").exists());
    assert!(!outside.exists());
    assert_ne!(result.exit_code, Some(0));
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn pty_commands_are_also_sandboxed() {
    let dir = TempDir::new("seatbelt-pty");
    let manager = manager(&dir);
    let root = std::fs::canonicalize(&dir.path).expect("canonical workspace");
    let outside = std::env::temp_dir().join(format!(
        "lx-seatbelt-pty-outside-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    let spec = crate::platform::sandbox::SandboxSpec {
        cwd: &root,
        writable_roots: std::slice::from_ref(&root),
        ephemeral_writable_roots: &[],
        read_only_paths: &[],
        ephemeral_read_only_paths: &[],
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 16,
        network_access: false,
    };
    let mut args = exec(
        &format!("echo bad > '{}'; exit 3", outside.display()),
        5_000,
    );
    args.tty = true;
    let result = manager
        .exec_observed(args, &dir.path, "call-pty", Some(&spec), &|_| {})
        .await
        .expect("exec");
    assert!(!outside.exists());
    assert_ne!(result.exit_code, Some(0));
}

#[tokio::test]
async fn non_zero_exit_is_a_result_not_a_failure() {
    let dir = TempDir::new("nonzero");
    let manager = manager(&dir);
    let result = manager
        .exec(exec("echo boom; exit 3", 5_000), &dir.path, "call-1")
        .await
        .expect("exec");
    assert_eq!(result.state, ProcessState::Exited { code: Some(3) });
    assert_eq!(result.exit_code, Some(3));
    assert!(!result.is_failure(), "非零退出不是工具失败");
    assert!(result.output.contains("boom"), "输出仍要如实返回");
    assert!(
        result.failure_message().is_none(),
        "非零退出不编造失败原因（退出码自己就是答案）"
    );
}

#[tokio::test]
async fn long_command_returns_running_session_and_stays_alive() {
    let dir = TempDir::new("long");
    let manager = manager(&dir);
    let result = manager
        .exec(
            exec("echo started; sleep 5; echo done", 300),
            &dir.path,
            "call-1",
        )
        .await
        .expect("exec");
    assert_eq!(result.state, ProcessState::Running, "等待窗口到期仍运行");
    assert!(result.output.contains("started"), "已产生的输出先返回");
    let session_id = result.session_id;
    // 等待窗口到期**不杀进程**：它仍在管理器里运行。
    let snapshot = manager.snapshot(session_id).expect("still tracked");
    assert!(!snapshot.state.is_terminal());
    manager.shutdown().await;
    let snapshot = manager.snapshot(session_id).expect("still tracked");
    assert!(snapshot.state.is_terminal(), "关闭后落终态");
}

#[tokio::test]
async fn same_session_id_can_be_read_across_turns() {
    let dir = TempDir::new("cross");
    let manager = manager(&dir);
    let first = manager
        .exec(
            exec("echo first; sleep 1; echo second", 200),
            &dir.path,
            "call-1",
        )
        .await
        .expect("exec");
    let session_id = first.session_id;
    // 第二轮：同一实例、同一 ID 读取后续输出；不重复启动命令。
    let second = manager
        .interact(read_stdin(session_id, 3_000))
        .await
        .expect("read further output");
    assert_eq!(second.session_id, session_id);
    assert!(
        second.output.contains("second"),
        "后续输出必须可读：{:?}",
        second.output
    );
    assert!(second.output_start >= first.output_end, "游标连续推进");
    manager.shutdown().await;
}

#[tokio::test]
async fn stdout_and_stderr_are_both_drained() {
    let dir = TempDir::new("both");
    let manager = manager(&dir);
    // 大量双流输出：任一管道不 drain 就会阻塞。
    let result = manager
        .exec(
            exec(
                "i=0; while [ $i -lt 200 ]; do echo out-$i; echo err-$i >&2; i=$((i+1)); done",
                10_000,
            ),
            &dir.path,
            "call-1",
        )
        .await
        .expect("exec");
    assert_eq!(result.state, ProcessState::Exited { code: Some(0) });
    assert!(result.output.contains("out-0"), "stdout 已 drain");
    assert!(result.output.contains("err-0"), "stderr 已 drain");
}

#[tokio::test]
async fn tty_false_closes_stdin_so_read_exits_immediately() {
    let dir = TempDir::new("stdin-eof");
    let manager = manager(&dir);
    let result = manager
        .exec(
            exec("read line; echo \"eof:$?\"", 3_000),
            &dir.path,
            "call-eof",
        )
        .await
        .expect("exec");
    assert!(
        result.state.is_terminal(),
        "tty: false 必须关闭 stdin 令读输入命令立刻 EOF 退出，而非阻塞挂起：{:?}",
        result.state
    );

    // 对运行中的非 TTY 进程调用 write_stdin 必须返回 stdin_unavailable 而非误报 process_exited。
    let mut bg = exec("sleep 10", 100);
    bg.background = true;
    let running = manager
        .exec(bg, &dir.path, "call-bg-nontty")
        .await
        .expect("bg");
    let mut write_args = read_stdin(running.session_id, 200);
    write_args.chars = "hello\n".to_string();
    let err = manager
        .interact(write_args)
        .await
        .expect_err("non-tty write_stdin should fail");
    assert_eq!(err.code, "stdin_unavailable");
    let _ = manager.stop(running.session_id).await;
}

#[tokio::test]
async fn stdin_write_is_delivered_verbatim_without_newline() {
    let dir = TempDir::new("stdin");
    let manager = manager(&dir);
    let mut interactive = exec("read line; echo \"got:$line\"", 200);
    interactive.tty = true;
    let started = manager
        .exec(interactive, &dir.path, "call-1")
        .await
        .expect("exec");
    assert_eq!(started.state, ProcessState::Running, "等待输入");
    let mut args = read_stdin(started.session_id, 5_000);
    args.chars = "answer\n".to_string();
    let result = manager.interact(args).await.expect("write stdin");
    assert_eq!(result.state, ProcessState::Exited { code: Some(0) });
    assert!(
        result.output.contains("got:answer"),
        "stdin 内容必须送达：{:?}",
        result.output
    );
    assert!(result.wrote_input, "非空 chars 视为写入");
    assert!(result.input.is_some(), "交互视图保留输入预览");
}

#[tokio::test]
async fn terminate_stops_a_running_process_and_is_idempotent() {
    let dir = TempDir::new("terminate");
    let manager = manager(&dir);
    let started = manager
        .exec(exec("echo up; sleep 30", 200), &dir.path, "call-1")
        .await
        .expect("exec");
    let session_id = started.session_id;
    let mut args = read_stdin(session_id, 200);
    args.terminate = true;
    let stopped = manager.interact(args).await.expect("terminate");
    assert_eq!(stopped.state, ProcessState::Stopped);
    assert!(stopped.terminate);
    assert!(stopped.output.contains("up"), "停止也返回已产生的输出");
    // 重复停止：只返回已知终态，不重发信号、不报错。
    let again = manager
        .interact(read_stdin(session_id, 100))
        .await
        .expect("again");
    assert_eq!(again.state, ProcessState::Stopped);
    manager.shutdown().await;
}

#[tokio::test]
async fn unknown_session_id_is_a_clear_error() {
    let dir = TempDir::new("unknown");
    let manager = manager(&dir);
    let error = manager
        .interact(read_stdin(999, 100))
        .await
        .expect_err("unknown id");
    assert_eq!(error.code, "process_not_found");
    manager.shutdown().await;
}

#[tokio::test]
async fn explicit_timeout_stops_the_command() {
    let dir = TempDir::new("timeout");
    let manager = manager(&dir);
    let mut args = exec("echo before; sleep 30", 20);
    args.background = true;
    args.timeout_ms = Some(150);
    let result = manager.exec(args, &dir.path, "call-1").await.expect("exec");
    assert!(result.backgrounded, "显式后台启动立刻返回 running");
    // 后台命令寿命（150ms）到期后由后台清理。
    tokio::time::sleep(Duration::from_millis(400)).await;
    let snapshot = manager.snapshot(result.session_id).expect("tracked");
    assert_eq!(snapshot.state, ProcessState::TimedOut, "后台超时后清理进程");
    let after = manager
        .interact(read_stdin(result.session_id, 100))
        .await
        .expect("read timed out process");
    assert!(after.is_failure(), "超时进程继续交互仍报失败状态");
    manager.shutdown().await;
}

#[tokio::test]
async fn empty_chars_only_reads_new_output() {
    let dir = TempDir::new("emptyread");
    let manager = manager(&dir);
    let started = manager
        .exec(exec("sleep 1; echo later", 100), &dir.path, "call-1")
        .await
        .expect("exec");
    let mut args = read_stdin(started.session_id, 3_000);
    args.chars = String::new();
    let result = manager.interact(args).await.expect("read");
    assert!(!result.wrote_input, "空写不写 stdin");
    assert!(result.input.is_none(), "空写没有输入预览");
    assert!(result.output.contains("later"), "仍能读到后续输出");
    manager.shutdown().await;
}

#[tokio::test]
async fn tty_mode_runs_in_a_dedicated_pty() {
    let dir = TempDir::new("pty");
    let manager = manager(&dir);
    let mut args = exec("echo pty-ok; exit 0", 5_000);
    args.tty = true;
    let result = manager
        .exec(args, &dir.path, "call-1")
        .await
        .expect("pty exec");
    assert!(result.tty);
    assert!(
        result.output.contains("pty-ok"),
        "output: {:?}",
        result.output
    );
    assert_eq!(result.exit_code, Some(0), "真实退出码来自 wait");
}

#[tokio::test]
async fn workdir_resolves_against_the_workspace() {
    let dir = TempDir::new("workdir");
    std::fs::create_dir_all(dir.path.join("sub")).expect("mkdir");
    let manager = manager(&dir);
    let mut args = exec("pwd", 5_000);
    args.workdir = Some("sub".to_string());
    let result = manager.exec(args, &dir.path, "call-1").await.expect("exec");
    assert!(
        result.output.contains("sub"),
        "cwd 必须落到子目录：{:?}",
        result.output
    );
    assert!(result.cwd.ends_with("sub"));
}

#[tokio::test]
async fn missing_workdir_is_rejected_before_spawning() {
    let dir = TempDir::new("badworkdir");
    let manager = manager(&dir);
    let mut args = exec("echo should-not-run", 100);
    args.workdir = Some("does-not-exist".to_string());
    let error = manager
        .exec(args, &dir.path, "call-1")
        .await
        .expect_err("bad workdir");
    assert_eq!(error.code, "invalid_arguments");
    assert_eq!(manager.running_count(), 0, "校验失败不产生进程");
}

#[tokio::test]
async fn running_limit_returns_resource_limit_without_killing_services() {
    let dir = TempDir::new("limit");
    let manager = Arc::new(ProcessManager::with_limits(
        ProcessOwner {
            workspace: dir.path.clone(),
            chat_session_id: "chat-limit".into(),
            runtime_epoch: "epoch-limit".into(),
        },
        None,
        ProcessLimits {
            max_running: 1,
            global_max_running: 32,
            max_finished: 32,
        },
    ));
    let _first = manager
        .exec(exec("sleep 30", 100), &dir.path, "call-1")
        .await
        .expect("first");
    let error = manager
        .exec(exec("echo second", 100), &dir.path, "call-1")
        .await
        .expect_err("limit");
    assert_eq!(error.code, "resource_limit");
    assert_eq!(manager.running_count(), 1, "已有服务不被自动杀掉");
    manager.shutdown().await;
}

#[test]
fn tail_text_aligns_leading_partial_line_when_truncated() {
    use super::handle::ProcessHandle;
    use crate::chat::process::output::{MAX_MODEL_OUTPUT_BYTES, OutputSource};

    let handle = ProcessHandle::new(
        1,
        "call-tail".into(),
        "cargo test".into(),
        "/tmp".into(),
        false,
        1_000,
        None,
    );
    // 写入超过 50 KiB 的多行输出，保证尾部切片起点落在某一行中间。
    let mut payload = String::new();
    for i in 0..2_000 {
        payload.push_str(&format!("referenced from: line-{i:04}-padding-content\n"));
    }
    assert!(payload.len() > MAX_MODEL_OUTPUT_BYTES + 4096);
    handle.push_output(OutputSource::Stdout, payload.as_bytes());

    let (tail, start, end, dropped) = handle.tail_text();
    assert!(start > 0, "tail window should skip prefix bytes");
    assert_eq!(end, payload.len() as u64);
    assert_eq!(dropped, 0, "below 256 KiB ring capacity, dropped stays 0");
    assert!(
        tail.starts_with("referenced from: line-"),
        "must not start with mid-line fragment like 'nced from:', got: {:?}",
        tail.lines().next()
    );

    // P1-3: 超长单行末尾带空行 `\n\n` 时不得把整条 50 KiB 内容行丢弃。
    let long_handle = ProcessHandle::new(
        2,
        "call-long-single".into(),
        "echo long".into(),
        "/tmp".into(),
        false,
        1_000,
        None,
    );
    let mut long_line = "x".repeat(MAX_MODEL_OUTPUT_BYTES + 2048);
    long_line.push_str("\n\n");
    long_handle.push_output(OutputSource::Stdout, long_line.as_bytes());
    let (long_tail, long_start, long_end, _) = long_handle.tail_text();
    assert!(long_start > 0);
    assert_eq!(long_end, long_line.len() as u64);
    assert!(
        long_tail.trim().len() > 1000,
        "overlong single line with trailing blank line must not be dropped: len={}",
        long_tail.len()
    );

    // P1-3: 含 ANSI 转义序列时，`start` 必须推进真实原始字节偏移而非清洗后文本下标。
    let ansi_handle = ProcessHandle::new(
        3,
        "call-ansi".into(),
        "cargo test".into(),
        "/tmp".into(),
        false,
        1_000,
        None,
    );
    let mut ansi_payload = String::new();
    for i in 0..2_000 {
        ansi_payload.push_str(&format!("\x1b[31mline-{i:04}-payload-content\x1b[0m\n"));
    }
    assert!(ansi_payload.len() > MAX_MODEL_OUTPUT_BYTES + 4096);
    ansi_handle.push_output(OutputSource::Stdout, ansi_payload.as_bytes());
    let (ansi_tail, ansi_start, ansi_end, _) = ansi_handle.tail_text();
    assert_eq!(ansi_end, ansi_payload.len() as u64);
    assert!(
        ansi_payload.as_bytes()[ansi_start as usize - 1] == b'\n',
        "raw start offset must land right after a raw newline byte"
    );
    assert!(
        ansi_tail.starts_with("line-"),
        "ansi-stripped aligned line must start cleanly, got: {:?}",
        ansi_tail.lines().next()
    );
}

#[tokio::test]
async fn output_events_fire_once_per_process_until_acknowledged() {
    let dir = TempDir::new("events");
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<ProcessUiEvent>();
    let manager = Arc::new(ProcessManager::new(
        ProcessOwner {
            workspace: dir.path.clone(),
            chat_session_id: "chat-events".into(),
            runtime_epoch: "epoch-events".into(),
        },
        Some(sender),
    ));
    let started = manager
        .exec(exec("echo tick; sleep 2", 150), &dir.path, "call-1")
        .await
        .expect("exec");
    let mut output_events = 0;
    while let Ok(event) = receiver.try_recv() {
        match event {
            ProcessUiEvent::Output { .. } => output_events += 1,
            ProcessUiEvent::Exited { .. } => {}
        }
    }
    assert_eq!(output_events, 1, "未确认前同类输出事件合并为一个");
    manager.acknowledge_output(started.session_id);
    let _ = manager
        .interact(read_stdin(started.session_id, 100))
        .await
        .expect("read");
    manager.shutdown().await;
}

#[tokio::test]
async fn stdin_limit_is_enforced_before_writing() {
    let dir = TempDir::new("stdinlimit");
    let manager = manager(&dir);
    let started = manager
        .exec(exec("cat", 100), &dir.path, "call-1")
        .await
        .expect("exec");
    let mut args = read_stdin(started.session_id, 100);
    args.chars = "x".repeat(MAX_STDIN_BYTES + 1);
    let error = manager.interact(args).await.expect_err("too large");
    assert_eq!(error.code, "too_large");
    manager.shutdown().await;
}

#[test]
fn input_preview_escapes_control_characters() {
    assert_eq!(preview_input("a\nb\tc\\d"), "a\\nb\\tc\\\\d");
    assert_eq!(preview_input("\u{3}"), "\\u{3}");
    let long = preview_input(&"x".repeat(200));
    assert!(long.ends_with('…'), "超长输入被截止并标记");
}

#[tokio::test]
async fn shutdown_reaps_every_process() {
    let dir = TempDir::new("shutdown");
    let manager = manager(&dir);
    let first = manager
        .exec(exec("sleep 30", 100), &dir.path, "call-1")
        .await
        .expect("first");
    let second = manager
        .exec(exec("sleep 30", 100), &dir.path, "call-1")
        .await
        .expect("second");
    assert_eq!(manager.running_count(), 2);
    manager.shutdown().await;
    for id in [first.session_id, second.session_id] {
        let snapshot = manager.snapshot(id).expect("tracked");
        assert!(snapshot.state.is_terminal(), "关闭后必须落终态");
    }
    assert_eq!(manager.running_count(), 0);
}

#[tokio::test]
async fn wait_window_does_not_kill_the_process() {
    let dir = TempDir::new("nowait");
    let manager = manager(&dir);
    let started = manager
        .exec(exec("sleep 3; echo done", 50), &dir.path, "call-1")
        .await
        .expect("exec");
    assert_eq!(started.state, ProcessState::Running);
    tokio::time::sleep(Duration::from_millis(120)).await;
    let snapshot = manager.snapshot(started.session_id).expect("tracked");
    assert!(!snapshot.state.is_terminal(), "等待窗口到期不杀进程");
    manager.shutdown().await;
}

/// 回归：`grep -c` / `pgrep` 无匹配返回 1，这是**答案**，不是失败。
///
/// 真实案例（design §14.7）：模型为确认"测试进程是否全部停止"执行
/// `pgrep -af "IFS= read" ; echo ---; ps -ef | grep -c "[r]ead -r line"`，
/// 输出 `35293 / --- / 0`，退出码 1（`pgrep` 无匹配）。界面把它渲染成红色
/// `exit 1` 失败卡片，而模型自己读懂了"退出码 1 表示未找到"。
#[tokio::test]
async fn no_match_grep_exit_code_one_is_a_normal_result() {
    let dir = TempDir::new("grep-no-match");
    let manager = manager(&dir);
    let result = manager
        .exec(
            exec("grep -c nomatch /dev/null; exit 1", 5_000),
            &dir.path,
            "call-1",
        )
        .await
        .expect("exec");
    assert_eq!(result.exit_code, Some(1), "退出码如实记录");
    assert!(
        !result.is_failure(),
        "grep 无匹配的 exit 1 是正常结果，不能标成失败"
    );
    assert!(result.failure_message().is_none(), "不编造失败原因");
    // 输出（这里是 `0`）照常返回给模型。
    assert_eq!(result.output.trim(), "0");
}

// ===== 后台任务：shell 退了但作业还活着，必须仍算「在跑」 =====

/// 复刻用户真实场景：`nohup bash script &`，shell 立刻退出，后台作业继续跑。
///
/// 修复前：`snapshot.state` 是 `exited`，面板按「非终态」过滤 → 显示
/// `no running processes`，而任务其实活着（PID 还在、日志还在写）。
/// 修复后：`background_alive` 为 true，面板能列出它，`stop` 能停掉它。
#[tokio::test]
async fn detached_background_job_stays_visible_and_stoppable() {
    let dir = TempDir::new("detached-bg");
    let manager = manager(&dir);
    let script = dir.path.join("bg.sh");
    std::fs::write(&script, "#!/bin/bash\nwhile true; do sleep 5; done\n").expect("write script");
    let log = dir.path.join("bg.log");
    let args = ExecArgs {
        cmd: format!(
            "nohup bash {} > {} 2>&1 & echo LAUNCHED",
            script.display(),
            log.display()
        ),
        workdir: None,
        shell: Some("/bin/sh".to_string()),
        login: false,
        tty: false,
        background: false,
        yield_time_ms: 1500,
        timeout_ms: None,
        max_output_tokens: 1000,
    };
    let out = manager
        .exec(args, &dir.path, "call-detached")
        .await
        .expect("exec");
    // shell 自己退出了：这是 `nohup ... &` 的正常结果。
    assert_eq!(out.state, ProcessState::Exited { code: Some(0) });

    // 给后台作业一点时间去写日志并落稳。
    tokio::time::sleep(Duration::from_millis(600)).await;

    // 关键断言：快照必须报告「组里还有活体」。
    let snapshots = manager.snapshots();
    assert_eq!(snapshots.len(), 1);
    assert!(
        snapshots[0].background_alive,
        "shell 已退出但后台作业仍在跑，background_alive 必须为 true：{:?}",
        snapshots[0]
    );

    // 面板的准入条件（与 list_session_processes 同一判据）。
    let listed = snapshots
        .iter()
        .filter(|snapshot| !snapshot.state.is_terminal() || snapshot.background_alive)
        .count();
    assert_eq!(listed, 1, "后台任务必须出现在面板里");

    // 停止必须真的杀掉后台作业，尽管 lx 的直接子进程早已退出。
    manager.stop(snapshots[0].session_id).await.expect("stop");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        !manager.snapshots()[0].background_alive,
        "stop 之后进程组不该再有存活成员"
    );
}

/// 纯前景命令不该被误判成「还有后台作业」。
#[tokio::test]
async fn plain_foreground_command_reports_no_living_group() {
    let dir = TempDir::new("fg-only");
    let manager = manager(&dir);
    let args = ExecArgs {
        cmd: "echo done".to_string(),
        workdir: None,
        shell: Some("/bin/sh".to_string()),
        login: false,
        tty: false,
        background: false,
        yield_time_ms: 2000,
        timeout_ms: None,
        max_output_tokens: 1000,
    };
    let out = manager
        .exec(args, &dir.path, "call-fg")
        .await
        .expect("exec");
    assert_eq!(out.state, ProcessState::Exited { code: Some(0) });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let snapshots = manager.snapshots();
    assert!(
        !snapshots[0].background_alive,
        "前景命令结束后进程组应已空：{:?}",
        snapshots[0]
    );
    manager.shutdown().await;
}

// ===== review 回归：生命周期与计数的所有权 =====

#[tokio::test]
async fn failed_spawn_never_underflows_the_global_running_counter() {
    // 真实缺陷：spawn 失败时 settle() 无条件递减 GLOBAL_RUNNING，而该 handle 从未
    // fetch_add 过 → u64 下溢成 u64::MAX → 此后所有 exec_command 都返回
    // resource_limit，且整个进程生命周期内不可恢复。
    let dir = TempDir::new("bad-shell");
    let manager = manager(&dir);
    let mut args = exec("echo hi", 1_000);
    args.shell = Some("/definitely/not/a/shell".to_string());
    assert!(manager.exec(args, &dir.path, "call-bad").await.is_err());
    // 下溢的唯一症状是计数变成一个巨大的数（u64::MAX 附近）。
    assert!(
        crate::chat::process::manager::global_running() < u64::MAX / 2,
        "全局运行计数被下溢了：{}",
        crate::chat::process::manager::global_running()
    );
}

#[tokio::test]
async fn a_short_lived_command_never_stays_running() {
    // 真实缺陷：登记后无条件写回 `Running`，会把 supervisor 已落定的 `Exited`
    // 覆盖掉 —— 进程永远显示运行中、全局计数永久 +1。秒退命令最容易撞上。
    let dir = TempDir::new("instant");
    let manager = manager(&dir);
    for _ in 0..20 {
        let result = manager
            .exec(exec("true", 5_000), &dir.path, "call-fast")
            .await
            .expect("exec");
        assert!(
            result.state.is_terminal(),
            "秒退命令必须是终态，实际 {:?}",
            result.state
        );
        // 快照也必须收敛（面板与卡片读的是它）。
        let snapshot = manager.snapshot(result.session_id).expect("snapshot");
        assert!(
            snapshot.state.is_terminal(),
            "快照状态也必须终态，实际 {:?}",
            snapshot.state
        );
    }
}

#[tokio::test]
async fn process_ids_are_unique_across_managers() {
    // 真实缺陷：id 每管理器从 1 起算，两个并存会话的第一个进程都叫 1，
    // 事件层按 id 反查归属时会串台（并用别人的 epoch 写坏库里的行）。
    let dir = TempDir::new("ids");
    let first = manager(&dir);
    let second = manager(&dir);
    let left = first
        .exec(exec("true", 5_000), &dir.path, "a")
        .await
        .expect("exec");
    let right = second
        .exec(exec("true", 5_000), &dir.path, "b")
        .await
        .expect("exec");
    assert_ne!(
        left.session_id, right.session_id,
        "不同管理器的进程 id 必须互不相同"
    );
}

#[tokio::test]
async fn background_true_returns_immediately_and_claims_report_once() {
    let dir = TempDir::new("bg-explicit");
    let manager = manager(&dir);
    let mut args = exec("sleep 0.2 && echo bg_done", 5_000);
    args.background = true;
    args.timeout_ms = None;
    let out = manager
        .exec(args, &dir.path, "call-bg")
        .await
        .expect("exec");
    assert!(out.backgrounded, "background: true 必须立即标记为后台");
    assert_eq!(out.background_reason, Some(BackgroundReason::Explicit));
    assert!(manager.is_backgrounded(out.session_id));
    assert!(manager.try_claim_background_report(out.session_id));
    assert!(
        !manager.try_claim_background_report(out.session_id),
        "每进程至多认领一次后台汇报"
    );
    let _ = manager.stop(out.session_id).await;
}

#[tokio::test]
async fn foreground_timeout_moves_to_background_without_killing() {
    let dir = TempDir::new("fg-timeout-bg");
    let manager = manager(&dir);
    let mut args = exec("sleep 1 && echo alive", 150);
    args.background = false;
    args.timeout_ms = Some(150);
    let out = manager
        .exec(args, &dir.path, "call-fg-timeout")
        .await
        .expect("exec");
    assert_eq!(out.state, ProcessState::Running);
    assert!(out.backgrounded, "前台超时必须转为后台而不杀进程");
    assert_eq!(out.background_reason, Some(BackgroundReason::Timeout));
    let snapshot = manager.snapshot(out.session_id).expect("snapshot");
    assert_eq!(snapshot.state, ProcessState::Running);
    let _ = manager.stop(out.session_id).await;
}

#[tokio::test]
async fn ctrl_b_background_foreground_processes_wakes_waiter_without_killing() {
    let dir = TempDir::new("ctrl-b-bg");
    let manager = std::sync::Arc::new(manager(&dir));
    let mut args = exec("sleep 2 && echo still_running", 5_000);
    args.background = false;
    args.timeout_ms = Some(5_000);
    let bg_manager = std::sync::Arc::clone(&manager);
    let bg_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        bg_manager.background_foreground_processes()
    });
    let out = manager
        .exec(args, &dir.path, "call-ctrl-b")
        .await
        .expect("exec");
    let moved = bg_task.await.expect("join");
    assert_eq!(moved, vec![out.session_id]);
    assert_eq!(out.state, ProcessState::Running);
    assert!(out.backgrounded);
    assert_eq!(out.background_reason, Some(BackgroundReason::UserShortcut));
    let _ = manager.stop(out.session_id).await;
}

#[tokio::test]
async fn tail_snapshot_tracks_the_newest_output_past_the_budget() {
    // 真实缺陷：tail_text() 从保留区间**起点**读 64 KiB，输出超过预算后
    // 卡片与面板预览永远停在最早那一段。
    let dir = TempDir::new("tail");
    let manager = manager(&dir);
    // 输出量超过 64 KiB 预算，末尾放一个可识别的标记。
    let result = manager
        .exec(
            exec(
                "yes 0123456789abcdef | head -c 80000; echo TAIL-MARKER",
                30_000,
            ),
            &dir.path,
            "call-tail",
        )
        .await
        .expect("exec");
    // 输出量超过 token 预算时 `exec_command` 会先返回 `running`（设计如此），
    // 因此这里只轮询快照收敛，不断言终态。
    let _ = result;
    // 读端 drain 与快照读取之间没有强序：重试到快照收敛为止。
    let mut tail = String::new();
    for _ in 0..200 {
        tail = manager.snapshot(result.session_id).expect("snapshot").tail;
        if tail.contains("TAIL-MARKER") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        tail.contains("TAIL-MARKER"),
        "快照必须是最新输出的尾部，实际尾部 {:?}",
        &tail[tail.len().saturating_sub(48)..]
    );
}

#[tokio::test]
async fn exec_observed_with_sandbox_uses_resolved_workdir_and_cleans_synthetic_git() {
    if !crate::platform::sandbox::support().supports_process_sandbox() {
        return;
    }
    let dir = TempDir::new("sandbox-workdir");
    let root = crate::platform::sandbox::roots::normalize_path(
        &std::fs::canonicalize(&dir.path).expect("canonical root"),
    );
    let sub = root.join("sub");
    std::fs::create_dir_all(&sub).expect("sub");
    let missing_git = root.join(".git");
    let spec = crate::platform::sandbox::SandboxSpec {
        cwd: &root,
        writable_roots: std::slice::from_ref(&root),
        ephemeral_writable_roots: &[],
        read_only_paths: std::slice::from_ref(&missing_git),
        ephemeral_read_only_paths: &[],
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 16,
        network_access: false,
    };
    let manager = manager(&dir);
    let mut args = exec(if cfg!(windows) { "cd" } else { "pwd" }, 5_000);
    args.workdir = Some("sub".to_string());
    let result = manager
        .exec_observed(args, &root, "call-sandbox-workdir", Some(&spec), &|_| {})
        .await
        .expect("exec");
    assert_eq!(result.exit_code, Some(0));
    assert!(
        result.output.trim().to_ascii_lowercase().ends_with("sub"),
        "沙箱内工作目录必须切换到 workdir=sub: {:?}",
        result.output
    );
    assert!(result.cwd.to_ascii_lowercase().ends_with("sub"));
    assert!(
        std::fs::symlink_metadata(&missing_git).is_err(),
        "进程退出后工作区不得残留 0 字节 .git 占位文件"
    );
}

#[cfg(target_os = "windows")]
#[tokio::test]
async fn exec_observed_wraps_commands_in_windows_restricted_token_pipe_and_pty() {
    let dir = TempDir::new("win-sandbox-exec");
    let outside_dir = TempDir::new("win-sandbox-outside");
    let root = crate::platform::sandbox::roots::normalize_path(
        &std::fs::canonicalize(&dir.path).expect("canonical workspace"),
    );
    let outside_file = crate::platform::sandbox::roots::normalize_path(
        &std::fs::canonicalize(&outside_dir.path).expect("canonical outside"),
    )
    .join("escape.txt");

    let spec = crate::platform::sandbox::SandboxSpec {
        cwd: &root,
        writable_roots: std::slice::from_ref(&root),
        ephemeral_writable_roots: &[],
        read_only_paths: &[],
        ephemeral_read_only_paths: &[],
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 16,
        network_access: false,
    };
    let manager = manager(&dir);

    // 管道模式：工作区内可写，工作区外被拒。
    let pipe_script = format!(
        "echo ok > inside.txt && echo bad > \"{}\"",
        outside_file.display()
    );
    let pipe_res = manager
        .exec_observed(
            exec(&pipe_script, 10_000),
            &root,
            "call-win-pipe",
            Some(&spec),
            &|_| {},
        )
        .await
        .expect("pipe exec");
    assert!(root.join("inside.txt").exists());
    assert!(!outside_file.exists());
    assert_ne!(pipe_res.exit_code, Some(0));

    // ConPTY 模式：同样经包装器受限令牌隔离，且工作区内写入与输出回读均正常工作。
    let mut pty_ok_args = exec(
        "echo conpty-ok > conpty_inside.txt && type conpty_inside.txt",
        10_000,
    );
    pty_ok_args.tty = true;
    let pty_ok_res = manager
        .exec_observed(pty_ok_args, &root, "call-win-pty-ok", Some(&spec), &|_| {})
        .await
        .expect("pty ok exec");
    assert_eq!(
        pty_ok_res.exit_code,
        Some(0),
        "ConPTY 工作区内写入应成功: {pty_ok_res:?}"
    );
    assert!(root.join("conpty_inside.txt").exists());
    assert!(
        pty_ok_res.output.contains("conpty-ok"),
        "ConPTY 输出必须回传: {pty_ok_res:?}"
    );

    let mut pty_args = exec(
        &format!("echo bad > \"{}\"", outside_file.display()),
        10_000,
    );
    pty_args.tty = true;
    let pty_res = manager
        .exec_observed(pty_args, &root, "call-win-pty", Some(&spec), &|_| {})
        .await
        .expect("pty exec");
    assert!(!outside_file.exists());
    assert_ne!(pty_res.exit_code, Some(0));

    // 停止运行中的沙箱进程时应通过优雅停止事件回收临时 carveout ACE。
    let sealed = root.join("sealed");
    std::fs::create_dir_all(&sealed).expect("mkdir sealed");
    std::fs::write(sealed.join("data.txt"), "orig").expect("write orig");
    let carveout_spec = crate::platform::sandbox::SandboxSpec {
        cwd: &root,
        writable_roots: std::slice::from_ref(&root),
        ephemeral_writable_roots: &[],
        read_only_paths: std::slice::from_ref(&sealed),
        ephemeral_read_only_paths: std::slice::from_ref(&sealed),
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 16,
        network_access: false,
    };
    let mut long_args = exec("ping -n 30 127.0.0.1 > NUL", 5_000);
    long_args.timeout_ms = Some(250);
    let timed_out = manager
        .exec_observed(
            long_args,
            &root,
            "call-win-stop-cleanup",
            Some(&carveout_spec),
            &|_| {},
        )
        .await
        .expect("timed out exec");
    assert_eq!(
        timed_out.state,
        crate::chat::process::ProcessState::TimedOut
    );

    // 超时终止后，临时 read carveout 不得锁死普通 workspace-write 对 sealed 的写入。
    let after = manager
        .exec_observed(
            exec(r"echo recovered > sealed\data.txt", 10_000),
            &root,
            "call-win-after-stop",
            Some(&spec),
            &|_| {},
        )
        .await
        .expect("after stop exec");
    assert_eq!(
        after.exit_code,
        Some(0),
        "优雅停止后临时 carveout ACE 必须已回收: {:?}",
        after.output
    );
}
