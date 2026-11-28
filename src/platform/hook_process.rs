//! Hook 子进程跨平台生命周期封装：shell 构造、独立进程组/JobObject 与整树回收。
//!
//! OS 专属系统调用与 `#[cfg]` 门控只允许出现在本文件。

use std::path::Path;
use std::process::Stdio;

/// 构造 Hook `command` 处理器要执行的异步子进程命令。
///
/// - Unix：取 `$SHELL`（回退 `/bin/sh`）并以 `-lc <command>` 执行，同时创建新会话脱离控制终端；
/// - Windows：优先使用 `command_windows`，否则回退 `command`，走 `%COMSPEC% /C` 并隐藏控制台窗口。
pub fn build_hook_shell_command(
    command: &str,
    command_windows: Option<&str>,
    cwd: &Path,
) -> tokio::process::Command {
    let mut cmd = build_platform_shell(command, command_windows);
    cmd.current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    super::configure_background_pipe_command(&mut cmd);
    configure_hook_session(&mut cmd);
    cmd
}

#[cfg(not(windows))]
fn build_platform_shell(command: &str, _command_windows: Option<&str>) -> tokio::process::Command {
    let shell = super::default_shell();
    let mut cmd = tokio::process::Command::new(shell);
    cmd.arg("-lc").arg(command);
    cmd
}

#[cfg(windows)]
fn build_platform_shell(command: &str, command_windows: Option<&str>) -> tokio::process::Command {
    let effective = command_windows
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(command);
    let shell = super::default_shell();
    let mut cmd = tokio::process::Command::new(&shell);
    if is_powershell_path(&shell) {
        cmd.arg("-NoProfile")
            .arg("-Command")
            .arg(wrap_powershell_exit_code(effective));
    } else {
        cmd.arg("/C").raw_arg(format!("\"{effective}\""));
    }
    cmd
}

/// 判断 shell 可执行文件是否为 PowerShell。
#[cfg(any(windows, test))]
fn is_powershell_path(shell: &str) -> bool {
    let name = shell
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(shell)
        .to_ascii_lowercase();
    matches!(
        name.as_str(),
        "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
    )
}

/// PowerShell `-Command` 会把原生命令失败折算成 1；追加退出码保真后缀（跳过含命名块脚本）。
#[cfg(any(windows, test))]
fn wrap_powershell_exit_code(command_line: &str) -> String {
    let mut script = command_line.trim_start();
    while let Some((_, rest)) = if script.starts_with('#') {
        script.split_once('\n')
    } else if script.starts_with("<#") {
        script.split_once("#>")
    } else {
        None
    } {
        script = rest.trim_start();
    }
    let mut words =
        script.split(|c: char| c.is_whitespace() || matches!(c, '{' | '(' | ')' | ';' | '<' | '>'));
    let first = words.next().unwrap_or_default();
    let is_named_block = |word: &str| {
        ["begin", "process", "end", "clean", "dynamicparam"]
            .iter()
            .any(|name| word.eq_ignore_ascii_case(name))
    };
    let has_decl = first.eq_ignore_ascii_case("param")
        || first.eq_ignore_ascii_case("using")
        || script.starts_with('[');
    if script.contains('{') && (is_named_block(first) || (has_decl && words.any(is_named_block))) {
        return command_line.to_string();
    }
    format!(
        "{command_line}\nif ($?) {{ exit 0 }}\nif ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\nexit 1"
    )
}

/// Unix 下在 fork 后创建独立会话（`setsid`，失败时回退 `setpgid(0, 0)`），使 Hook 脱离 TUI tty。
#[cfg(unix)]
fn configure_hook_session(cmd: &mut tokio::process::Command) {
    // SAFETY: `setsid` / `setpgid` 均为 POSIX async-signal-safe 系统调用，仅作用于子进程自身。
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 && libc::setpgid(0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(not(unix))]
fn configure_hook_session(_cmd: &mut tokio::process::Command) {}

/// Hook 子进程树守卫：超时、取消或异常退出时自动回收整棵后代进程树。
///
/// 正常完成且允许保留后台辅助进程时调用 `disarm()` 解除清理。
pub struct HookChildGuard {
    pid: Option<u32>,
    #[cfg(windows)]
    job: Option<windows_job::JobHandle>,
}

impl HookChildGuard {
    /// 解除退出自动强杀（仅在子进程已干净结束时调用）。
    pub fn disarm(&mut self) {
        self.pid = None;
        #[cfg(windows)]
        if let Some(job) = self.job.as_ref() {
            job.allow_descendants_on_close();
        }
    }

    /// 立即强杀被托管的进程树。
    pub fn terminate_now(&mut self) {
        let Some(pid) = self.pid.take() else {
            return;
        };
        #[cfg(unix)]
        {
            super::force_kill_process_group_pid(pid);
        }
        #[cfg(windows)]
        {
            if let Some(job) = self.job.take() {
                job.terminate();
            } else {
                super::terminate_process_group(pid, true);
            }
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = pid;
        }
    }
}

impl Drop for HookChildGuard {
    fn drop(&mut self) {
        self.terminate_now();
    }
}

/// 启动 Hook 子进程并返回对应的进程树守卫。
pub fn spawn_hook_command(
    mut cmd: tokio::process::Command,
) -> std::io::Result<(tokio::process::Child, HookChildGuard)> {
    #[cfg(windows)]
    {
        windows_job::spawn_with_job(cmd)
    }
    #[cfg(not(windows))]
    {
        let child = cmd.spawn()?;
        let guard = HookChildGuard { pid: child.id() };
        Ok((child, guard))
    }
}

#[cfg(windows)]
mod windows_job {
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    use super::HookChildGuard;

    pub(super) struct JobHandle(HANDLE);

    // SAFETY: Win32 Job Object 句柄可在线程间传递并在 Drop 时关闭。
    unsafe impl Send for JobHandle {}

    impl JobHandle {
        fn create_kill_on_close() -> Option<Self> {
            // SAFETY: 匿名 Job Object。
            let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if raw.is_null() || raw == INVALID_HANDLE_VALUE {
                return None;
            }
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            // SAFETY: 结构体与枚举精确匹配 Win32 API。
            let ok = unsafe {
                SetInformationJobObject(
                    raw,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                // SAFETY: 关闭失效句柄。
                unsafe { CloseHandle(raw) };
                return None;
            }
            Some(Self(raw))
        }

        pub(super) fn allow_descendants_on_close(&self) {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = 0;
            // SAFETY: 取消 close-on-kill 标记。
            unsafe {
                SetInformationJobObject(
                    self.0,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const c_void,
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
        }

        pub(super) fn terminate(&self) {
            // SAFETY: 终止 Job 内全部后代进程。
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for JobHandle {
        fn drop(&mut self) {
            // SAFETY: 释放 Job 句柄。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub(super) fn spawn_with_job(
        mut cmd: tokio::process::Command,
    ) -> std::io::Result<(tokio::process::Child, HookChildGuard)> {
        let job = JobHandle::create_kill_on_close();
        let child = cmd.spawn()?;
        let pid = child.id();
        if let (Some(job_ref), Some(raw_proc)) = (job.as_ref(), child.raw_handle()) {
            // SAFETY: 将刚启动的子进程绑定到 Job Object。
            unsafe {
                AssignProcessToJobObject(job_ref.0, raw_proc as HANDLE);
            }
        }
        Ok((child, HookChildGuard { pid, job }))
    }
}

#[cfg(test)]
mod tests;
