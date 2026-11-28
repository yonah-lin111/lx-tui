//! 跨平台进程组隔离原语：让外部 Agent 及其后代能被整组回收，绝不残留孤儿。
//!
//! OS 专属系统调用只允许出现在本文件，上层一律按 `pid`/`Child` 调用。

/// 为无 PTY 的管道子进程启用平台后台隔离（Windows 附加 `CREATE_NO_WINDOW`，防止子进程读写 TUI 控制台）。
pub fn configure_background_pipe_command(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        // `CREATE_NO_WINDOW` (0x08000000) 让非 ConPTY 管道子进程脱离宿主终端控制台。
        cmd.creation_flags(0x0800_0000);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// 为异步子进程配置独立进程组（Unix `setpgid(0, 0)`；非 Unix 空操作）。
pub fn configure_isolated_process_group(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        // SAFETY: `setpgid(0, 0)` 由 POSIX 保证 async-signal-safe，只作用于刚 fork
        // 出的子进程自身，不触碰父进程的 Rust 堆状态或锁。
        unsafe {
            cmd.pre_exec(|| {
                // SAFETY: 同上，闭包在 fork 后的子进程中执行，仅含该一次系统调用。
                if libc::setpgid(0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
    }
}

/// 向进程组发送 `SIGTERM`（Unix）；`pid` 必须是本进程 spawn 的组长，`0` 被忽略。
pub fn terminate_process_group(pid: u32) {
    signal_process_group(pid, Signal::Term);
}

/// 强制击杀进程组（Unix `SIGKILL`）；`pid` 必须是本进程 spawn 的组长，`0` 被忽略。
pub fn force_kill_process_group_pid(pid: u32) {
    signal_process_group(pid, Signal::Kill);
}

/// 强制击杀子进程所在进程组，并兜底 `Child::start_kill`。
pub fn force_kill_process_group(child: &mut tokio::process::Child) {
    if let Some(pid) = child.id() {
        force_kill_process_group_pid(pid);
    }
    let _ = child.start_kill();
}

/// 待发送的信号。
#[derive(Clone, Copy)]
enum Signal {
    Term,
    Kill,
}

/// 向 `-pid` 进程组发信号：只放行 `pgid > 0`，杜绝 `kill(0, …)` 打到自身进程组。
#[cfg(unix)]
fn signal_process_group(pid: u32, signal: Signal) {
    if let Ok(pgid) = libc::pid_t::try_from(pid)
        && pgid > 0
    {
        let raw = match signal {
            Signal::Term => libc::SIGTERM,
            Signal::Kill => libc::SIGKILL,
        };
        // SAFETY: `kill` 只读取整数参数，仅向已隔离的独立子进程组发送信号。
        unsafe {
            let _ = libc::kill(-pgid, raw);
        }
    }
}

#[cfg(not(unix))]
fn signal_process_group(pid: u32, signal: Signal) {
    let _ = (pid, signal);
}

#[cfg(test)]
mod tests;
