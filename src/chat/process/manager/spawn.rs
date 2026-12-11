//! 进程 spawn 与 supervisor：管道两路 drain、PTY 读写线程、stdin 写入任务与停止升级。
//!
//! 拆成独立子模块的原因：这部分只与 OS/子进程句柄打交道，和「管理器状态与生命周期」
//! 是两类职责；单文件行数上限也要求分开。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, oneshot};

use crate::platform::sandbox::SandboxSpec;

use super::super::output::OutputSource;
use super::super::{ExecArgs, ProcessState};
use super::{
    PTY_COLS, PTY_ROWS, ProcessError, ProcessHandle, ProcessManager, STOP_GRACE, StdinRequest,
    StopReason, StopWaiter, exit_state, lock, spawn_pipe_reader,
};

/// 收尾一个「还没交给 supervisor」的 PTY 子进程：kill + wait，不留僵尸。
///
/// portable-pty 的 `Child` 没有 `kill_on_drop`，spawn 成功后任何一步失败都必须
/// 显式收尾，否则 shell 会以 lx 子进程的身份残留到 lx 退出。
fn reap_unmanaged_pty_child(child: &mut (dyn portable_pty::Child + Send + Sync)) {
    let _ = child.kill();
    let _ = child.wait();
}

/// 注册停止通道；抢锁失败时兜底直接终止进程组并记日志。
///
/// `try_lock` 失败只可能发生在 spawn 与 stop 撞车的极窄窗口里。此时若只是丢弃
/// sender，supervisor 就再也收不到停止请求——宁可立刻按进程组终止，也不能留下
/// 一个"停不掉的进程"。
fn register_stop_channel(
    handle: &Arc<ProcessHandle>,
    sender: oneshot::Sender<StopReason>,
    pid: Option<u32>,
) {
    match handle.stop.try_lock() {
        Ok(mut guard) => *guard = Some(sender),
        Err(_) => {
            tracing::warn!(
                target: "lx::agent",
                session_id = handle.session_id,
                "stop channel busy at spawn; terminating immediately instead of dropping it"
            );
            if let Some(pid) = pid {
                crate::platform::terminate_process_group(pid, true);
            }
            drop(sender);
            handle.settle(ProcessState::Interrupted);
        }
    }
}

impl ProcessManager {
    /// 普通管道 spawn：两路 drain + supervisor（非交互模式关闭 stdin，防止读 stdin 永久挂起）。
    pub(super) fn spawn_pipe(
        &self,
        handle: &Arc<ProcessHandle>,
        shell: &str,
        args: &ExecArgs,
        cwd: &Path,
        sandbox: Option<&SandboxSpec<'_>>,
    ) -> Result<(), ProcessError> {
        let target = spawn_command(shell, args, cwd, sandbox, None)?;
        self.spawn_pipe_target(handle, target, cwd, OutputSource::Stdout, false)
    }

    fn spawn_pipe_target(
        &self,
        handle: &Arc<ProcessHandle>,
        target: SpawnTarget,
        cwd: &Path,
        stdout_source: OutputSource,
        pipe_stdin: bool,
    ) -> Result<(), ProcessError> {
        let mut command = tokio::process::Command::new(target.program);
        // shell 参数由 platform 决定（POSIX `-l -c` / Windows `/C`）：在 chat/ 里
        // 硬编码 `-l`/`-c` 会让 Windows 上的 exec_command 全部启动失败。
        command
            .args(target.args)
            .current_dir(cwd)
            .stdin(if pipe_stdin {
                std::process::Stdio::piped()
            } else {
                std::process::Stdio::null()
            })
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0); // OS 专属：见 `platform::SUPPORTS_PROCESS_GROUP`
        crate::platform::configure_background_pipe_command(&mut command);
        let mut child = command.spawn().map_err(|error| {
            cleanup_spawn_artifacts(&target.synthetic_targets, target.spec_file.as_deref());
            ProcessError::new("spawn_failed", format!("failed to start shell: {error}"))
        })?;
        let pid = child.id();
        // 记下组长 pid：shell 退出后要靠它探测进程组里是否还有后台作业。
        if let Some(pid) = pid {
            handle.set_pid(pid);
        }
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(stdin) = stdin {
            self.spawn_stdin_task(handle, stdin);
        }
        if let Some(stdout) = stdout {
            spawn_pipe_reader(Arc::clone(handle), stdout, stdout_source);
        }
        if let Some(stderr) = stderr {
            spawn_pipe_reader(Arc::clone(handle), stderr, OutputSource::Stderr);
        }
        self.spawn_pipe_supervisor(
            handle,
            child,
            pid,
            target.synthetic_targets,
            target.spec_file,
            target.stop_signal,
        );
        Ok(())
    }

    /// PTY spawn：固定 120×40，输出合流，独立读线程 + wait 线程。
    pub(super) fn spawn_pty(
        &self,
        handle: &Arc<ProcessHandle>,
        shell: &str,
        args: &ExecArgs,
        cwd: &Path,
        sandbox: Option<&SandboxSpec<'_>>,
    ) -> Result<(), ProcessError> {
        // Windows 沙箱下直接由 `__windows-sandbox` 包装器内部创建 ConPTY 并挂载 `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`，
        // 外层用管道透传 stdio，彻底避免嵌套 ConPTY 与限制令牌写 ConDrv 权限问题。
        if sandbox.is_some() && crate::platform::sandbox::PTY_USES_WRAPPER_PIPES {
            let target = spawn_command(shell, args, cwd, sandbox, Some((PTY_COLS, PTY_ROWS)))?;
            return self.spawn_pipe_target(handle, target, cwd, OutputSource::Pty, true);
        }

        use portable_pty::{CommandBuilder, PtySize, native_pty_system};

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: PTY_ROWS,
                cols: PTY_COLS,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| {
                ProcessError::new("spawn_failed", format!("failed to open pty: {error}"))
            })?;
        let target = spawn_command(shell, args, cwd, sandbox, None)?;
        let mut builder = CommandBuilder::new(target.program);
        builder.env("TERM", "xterm-256color");
        builder.cwd(cwd);
        for arg in target.args {
            builder.arg(arg);
        }
        let mut child = pair.slave.spawn_command(builder).map_err(|error| {
            cleanup_spawn_artifacts(&target.synthetic_targets, target.spec_file.as_deref());
            ProcessError::new("spawn_failed", format!("failed to start shell: {error}"))
        })?;
        drop(pair.slave);
        // 从这里往下的每一步失败都必须先 kill+wait：portable-pty 的 `Child` 没有
        // `kill_on_drop` 语义，直接 `?` 返回会把 shell 变成 lx 的僵尸子进程
        // （pipe 分支有 `kill_on_drop(true)`，两条路径必须一致）。
        let reader = match pair.master.try_clone_reader() {
            Ok(reader) => reader,
            Err(error) => {
                reap_unmanaged_pty_child(child.as_mut());
                cleanup_spawn_artifacts(&target.synthetic_targets, target.spec_file.as_deref());
                return Err(ProcessError::new(
                    "spawn_failed",
                    format!("failed to read pty: {error}"),
                ));
            }
        };
        let writer = match pair.master.take_writer() {
            Ok(writer) => writer,
            Err(error) => {
                reap_unmanaged_pty_child(child.as_mut());
                cleanup_spawn_artifacts(&target.synthetic_targets, target.spec_file.as_deref());
                return Err(ProcessError::new(
                    "spawn_failed",
                    format!("failed to write pty: {error}"),
                ));
            }
        };
        self.spawn_pty_stdin_task(handle, writer);
        // PTY 读线程：持续 drain，避免子进程因满管道阻塞；Windows ConPTY 启动时回应 `\x1b[6n`。
        let reader_thread = {
            let handle = Arc::clone(handle);
            let spawned = std::thread::Builder::new()
                .name(format!("lx-pty-read-{}", handle.session_id))
                .spawn(move || {
                    let mut reader = reader;
                    let mut buffer = [0u8; 8192];
                    let mut replied_dsr = !crate::platform::PTY_NEEDS_DSR_REPLY;
                    loop {
                        match std::io::Read::read(&mut reader, &mut buffer) {
                            Ok(0) => break,
                            Ok(read) => {
                                let chunk = &buffer[..read];
                                if !replied_dsr && chunk.windows(4).any(|w| w == b"\x1b[6n") {
                                    replied_dsr = true;
                                    let sender = lock(&handle.stdin_slot).clone();
                                    if let Some(sender) = sender {
                                        let (reply, _) = oneshot::channel();
                                        let _ = sender.send(StdinRequest {
                                            bytes: b"\x1b[1;1R".to_vec(),
                                            reply,
                                        });
                                    }
                                }
                                handle.push_output(OutputSource::Pty, chunk);
                            }
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                            Err(_) => break,
                        }
                    }
                })
                .map_err(|error| {
                    ProcessError::new("spawn_failed", format!("failed to spawn reader: {error}"))
                });
            match spawned {
                Ok(join) => join,
                Err(error) => {
                    reap_unmanaged_pty_child(child.as_mut());
                    cleanup_spawn_artifacts(&target.synthetic_targets, target.spec_file.as_deref());
                    return Err(error);
                }
            }
        };
        // 必须把 `pair.master` 交给 supervisor 持有至子进程结束：Windows ConPTY 下它是唯一持有 `HPCON` 的对象，
        // 提前 drop 会立即触发 `ClosePseudoConsole` 杀死受管子进程并截断输出。
        self.spawn_pty_supervisor(
            handle,
            child,
            PtySpawnContext {
                master: pair.master,
                reader_thread,
                synthetic_targets: target.synthetic_targets,
                spec_file: target.spec_file,
                stop_signal: target.stop_signal,
            },
        );
        Ok(())
    }

    /// 管道 stdin 写入任务：拥有 `ChildStdin`，按请求写入并回报结果。
    fn spawn_stdin_task(&self, handle: &Arc<ProcessHandle>, stdin: tokio::process::ChildStdin) {
        let (sender, mut receiver) = mpsc::unbounded_channel::<StdinRequest>();
        let handle = Arc::clone(handle);
        // 同步登记：spawn 后立即调用，写线程稍后才可能需要它。
        let slot_handle = Arc::clone(&handle);
        *lock(&handle.stdin_slot) = Some(sender);
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(request) = receiver.recv().await {
                // 不自动补换行：模型显式给出 `\n` 才算提交。
                let result = match stdin.write_all(&request.bytes).await {
                    Ok(()) => stdin.flush().await,
                    Err(error) => Err(error),
                };
                let failed = result.is_err();
                let reported = result.map_err(|error| {
                    if error.kind() == std::io::ErrorKind::BrokenPipe {
                        format!("broken pipe: {error}")
                    } else {
                        error.to_string()
                    }
                });
                let _ = request.reply.send(reported);
                if failed {
                    // 写端已坏：后续请求立即失败，不再排队等待。
                    *lock(&slot_handle.stdin_slot) = None;
                    break;
                }
            }
            *lock(&slot_handle.stdin_slot) = None;
            let _ = handle.session_id;
        });
    }

    /// PTY stdin 写入任务：阻塞写放在专用线程，半写/BrokenPipe 回报。
    fn spawn_pty_stdin_task(
        &self,
        handle: &Arc<ProcessHandle>,
        writer: Box<dyn std::io::Write + Send>,
    ) {
        let (sender, mut receiver) = mpsc::unbounded_channel::<StdinRequest>();
        let handle_for_task = Arc::clone(handle);
        *lock(&handle.stdin_slot) = Some(sender);
        std::thread::Builder::new()
            .name(format!("lx-pty-write-{}", handle.session_id))
            .spawn(move || {
                let mut writer = writer;
                while let Some(request) = receiver.blocking_recv() {
                    let result = std::io::Write::write_all(&mut writer, &request.bytes)
                        .and_then(|()| std::io::Write::flush(&mut writer));
                    let failed = result.is_err();
                    let reported = result.map_err(|error| {
                        if error.kind() == std::io::ErrorKind::BrokenPipe {
                            format!("broken pipe: {error}")
                        } else {
                            error.to_string()
                        }
                    });
                    let _ = request.reply.send(reported);
                    if failed {
                        break;
                    }
                }
                let _ = handle_for_task.session_id;
            })
            .ok();
    }

    /// 管道 supervisor：等待退出或停止请求，按需温和/强制终止并 reap。
    fn spawn_pipe_supervisor(
        &self,
        handle: &Arc<ProcessHandle>,
        mut child: tokio::process::Child,
        pid: Option<u32>,
        synthetic_targets: Vec<PathBuf>,
        spec_file: Option<PathBuf>,
        stop_signal: Option<crate::platform::sandbox::SandboxStopSignal>,
    ) {
        // 注册停止通道：**绝不能静默丢弃** sender。丢弃后 supervisor 永远等不到
        // 停止请求，而 `stop_handle` 会因 `None` 落 `Interrupted` 却不杀进程 ——
        // 进程跑到自然结束（长时间服务即永久泄漏），UI 却显示已停止。
        let (stop_sender, mut stop_receiver) = oneshot::channel::<StopReason>();
        register_stop_channel(handle, stop_sender, pid);
        let handle = Arc::clone(handle);
        tokio::spawn(async move {
            tokio::select! {
                status = child.wait() => {
                    let next = exit_state(status.ok().and_then(|status| status.code()));
                    cleanup_spawn_artifacts(&synthetic_targets, spec_file.as_deref());
                    handle.settle(next);
                }
                reason = &mut stop_receiver => {
                    let reason = reason.unwrap_or(StopReason::Stopped);
                    // Windows 包装器优先通过命名停止事件优雅终止 Job 并回收临时 ACL / 占位文件。
                    let mut exited = false;
                    if let Some(signal) = &stop_signal {
                        signal.trigger();
                        exited = tokio::time::timeout(STOP_GRACE, child.wait()).await.is_ok();
                    }
                    if !exited {
                        if let Some(pid) = pid {
                            crate::platform::terminate_process_group(pid, false);
                        }
                        let waited = tokio::time::timeout(STOP_GRACE, child.wait()).await;
                        if waited.is_err() {
                            if let Some(pid) = pid {
                                crate::platform::terminate_process_group(pid, true);
                            }
                            let _ = child.start_kill();
                            let _ = child.wait().await;
                        }
                    }
                    cleanup_spawn_artifacts(&synthetic_targets, spec_file.as_deref());
                    handle.settle(match reason {
                        StopReason::Stopped => ProcessState::Stopped,
                        StopReason::TimedOut => ProcessState::TimedOut,
                    });
                }
            }
        });
    }

    /// PTY supervisor：专用线程 `wait` 取真实退出状态，停止走优雅信号或 ChildKiller。
    fn spawn_pty_supervisor(
        &self,
        handle: &Arc<ProcessHandle>,
        mut child: Box<dyn portable_pty::Child + Send + Sync>,
        ctx: PtySpawnContext,
    ) {
        let PtySpawnContext {
            master,
            reader_thread,
            synthetic_targets,
            spec_file,
            stop_signal,
        } = ctx;
        let killer = child.clone_killer();
        let mut killer_for_err = child.clone_killer();
        let synthetic_targets_for_err = synthetic_targets.clone();
        let spec_file_for_err = spec_file.clone();
        let (stop_sender, mut stop_receiver) = oneshot::channel::<StopReason>();
        register_stop_channel(handle, stop_sender, None);
        let handle = Arc::clone(handle);
        let handle_for_err = Arc::clone(&handle);
        if let Err(error) = std::thread::Builder::new()
            .name(format!("lx-pty-wait-{}", handle.session_id))
            .spawn(move || {
                let mut waiter = StopWaiter::new(&mut stop_receiver);
                // 轮询 `try_wait` 以便同时响应停止请求（`wait` 不可中断）。
                loop {
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let code = i32::try_from(status.exit_code()).ok();
                            // Windows ConPTY 下子进程刚退出时 `conhost` 可能尚未把末帧刷到输出管道，
                            // 立即调用 `ClosePseudoConsole` 会截断尾部输出，短暂等待后再关闭。
                            if crate::platform::PTY_NEEDS_DSR_REPLY {
                                std::thread::sleep(Duration::from_millis(50));
                            }
                            drop(master);
                            *lock(&handle.stdin_slot) = None;
                            for _ in 0..20 {
                                if reader_thread.is_finished() {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            cleanup_spawn_artifacts(&synthetic_targets, spec_file.as_deref());
                            handle.settle(exit_state(code));
                            return;
                        }
                        Ok(None) => {}
                        Err(_) => {
                            drop(master);
                            *lock(&handle.stdin_slot) = None;
                            cleanup_spawn_artifacts(&synthetic_targets, spec_file.as_deref());
                            handle.settle(ProcessState::Interrupted);
                            return;
                        }
                    }
                    if let Some(reason) = waiter.poll() {
                        let mut exited = false;
                        if let Some(signal) = &stop_signal {
                            signal.trigger();
                            for _ in 0..100 {
                                match child.try_wait() {
                                    Ok(Some(_)) => {
                                        exited = true;
                                        break;
                                    }
                                    Ok(None) => std::thread::sleep(Duration::from_millis(15)),
                                    Err(_) => break,
                                }
                            }
                        }
                        if !exited {
                            let mut killer = killer;
                            let _ = killer.kill();
                            // 尽力 reap，避免僵尸进程；未确认时保留真实状态。
                            for _ in 0..100 {
                                match child.try_wait() {
                                    Ok(Some(_)) => break,
                                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                                    Err(_) => break,
                                }
                            }
                        }
                        drop(master);
                        *lock(&handle.stdin_slot) = None;
                        let state = match reason {
                            StopReason::Stopped => ProcessState::Stopped,
                            StopReason::TimedOut => ProcessState::TimedOut,
                        };
                        cleanup_spawn_artifacts(&synthetic_targets, spec_file.as_deref());
                        handle.settle(state);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            })
        {
            tracing::error!(
                session_id = handle_for_err.session_id,
                %error,
                "failed to spawn pty supervisor thread"
            );
            let _ = killer_for_err.kill();
            *lock(&handle_for_err.stdin_slot) = None;
            if let Ok(mut guard) = handle_for_err.stop.try_lock() {
                *guard = None;
            }
            cleanup_spawn_artifacts(&synthetic_targets_for_err, spec_file_for_err.as_deref());
            handle_for_err.settle(ProcessState::Failed {
                code: "supervisor_spawn_failed".to_string(),
            });
        }
    }
}

struct PtySpawnContext {
    master: Box<dyn portable_pty::MasterPty + Send>,
    reader_thread: std::thread::JoinHandle<()>,
    synthetic_targets: Vec<PathBuf>,
    spec_file: Option<PathBuf>,
    stop_signal: Option<crate::platform::sandbox::SandboxStopSignal>,
}

struct SpawnTarget {
    program: OsString,
    args: Vec<OsString>,
    synthetic_targets: Vec<PathBuf>,
    spec_file: Option<PathBuf>,
    stop_signal: Option<crate::platform::sandbox::SandboxStopSignal>,
}

/// 解析实际启动的程序与参数：需要沙箱时用解析后的命令 `cwd` 交给平台后端包装，否则直接启动 shell。
fn spawn_command(
    shell: &str,
    args: &ExecArgs,
    cwd: &Path,
    sandbox: Option<&SandboxSpec<'_>>,
    pty: Option<(u16, u16)>,
) -> Result<SpawnTarget, ProcessError> {
    let shell_args = crate::platform::shell_arguments(args.login, &args.cmd);
    match sandbox {
        None => Ok(SpawnTarget {
            program: OsString::from(shell),
            args: shell_args,
            synthetic_targets: Vec::new(),
            spec_file: None,
            stop_signal: None,
        }),
        Some(spec) => {
            let mut command_spec = *spec;
            command_spec.cwd = cwd;
            let wrapped = match pty {
                Some((cols, rows)) => crate::platform::sandbox::wrap_pty(
                    &command_spec,
                    OsStr::new(shell),
                    &shell_args,
                    cols,
                    rows,
                ),
                None => {
                    crate::platform::sandbox::wrap(&command_spec, OsStr::new(shell), &shell_args)
                }
            }
            .map_err(|error| ProcessError::new("sandbox_unavailable", error.to_string()))?;
            Ok(SpawnTarget {
                program: wrapped.program.into_os_string(),
                args: wrapped.args,
                synthetic_targets: wrapped.synthetic_targets,
                spec_file: wrapped.spec_file,
                stop_signal: wrapped.stop_signal,
            })
        }
    }
}

/// 清理 `bwrap` 为缺失只读/拒绝挂载点创建的 0 字节占位文件与 Windows 规格临时文件，避免宿主机残留。
fn cleanup_spawn_artifacts(targets: &[PathBuf], spec_file: Option<&Path>) {
    for path in targets {
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            continue;
        };
        if !metadata.file_type().is_symlink() && metadata.is_file() && metadata.len() == 0 {
            let _ = std::fs::remove_file(path);
        }
    }
    if let Some(path) = spec_file {
        let _ = std::fs::remove_file(path);
    }
}
