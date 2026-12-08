//! 进程目录、启动时刻、进程组控制与前台主进程（含 argv）探测。

/// PTY 前台进程组主进程快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv: Vec<String>,
}

/// 读取进程当前工作目录；平台不支持、进程已退出或无权限时返回 None。
///
/// macOS 用 `proc_pidinfo(PROC_PIDVNODEPATHINFO)`，Linux 读 `/proc/<pid>/cwd`。
pub fn process_cwd(pid: u32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "macos")]
    {
        macos::process_cwd(pid)
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = pid;
        None
    }
}

/// 进程启动时刻（用于「这个 pid 还是我 spawn 的那个吗」的校验）。
///
/// 只靠 pid 认进程是不安全的：pid 会被内核回收再分配。`(pid, start_time)` 才是
/// 稳定身份——杀一个「shell 已退出的进程组」之前必须比对，否则可能误杀无关进程组。
///
/// 返回 `None` 表示无法判定（进程已不存在、平台不支持、或读不到）。
pub fn process_start_time(pid: u32) -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        // /proc/<pid>/stat 的第 22 个字段是 starttime（开机以来的 tick 数）。
        // 字段用空格分隔，但 comm 可能含空格与括号，因此从最后一个 ')' 之后再切。
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let tail = stat.rsplit_once(')').map(|(_, tail)| tail)?;
        tail.split_whitespace().nth(19)?.parse().ok()
    }
    #[cfg(target_os = "macos")]
    {
        // macOS 没有 /proc：用 `ps -o lstart=` 的文本作为身份指纹（精度足够区分
        // 「同一个 pid 被复用」，且无需额外 crate）。
        let output = std::process::Command::new("ps")
            .args(["-o", "lstart=", "-p", &pid.to_string()])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        (!text.is_empty()).then(|| {
            // 稳定哈希：只要同一个进程两次读到相同文本就行。
            text.bytes().fold(0u64, |hash, byte| {
                hash.wrapping_mul(31).wrapping_add(u64::from(byte))
            })
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        let _ = pid;
        None
    }
}

/// 该进程组是否仍有存活成员（组长已退出但后台作业还在时为 true）。
///
/// 用于回答「shell 退了，它拉起的后台任务还在吗」这个问题：lx spawn 时用
/// `process_group(0)` 让 shell 当组长，shell 里 `nohup cmd &` 的作业留在同一个
/// 进程组里。组长退出后组仍可能存活，单看组长状态会误判成"什么都没在跑"。
///
/// `pgid` 必须是 lx 自己 spawn 的 shell pid（组长），不是任意进程。
pub fn process_group_has_members(pgid: u32) -> bool {
    if pgid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        // signal 0 只做权限与存在性检查，不发信号。
        // SAFETY: `kill` 只读整数参数，失败返回 -1，不产生未定义行为。
        unsafe { libc::kill(-(pgid as libc::pid_t), 0) == 0 }
    }
    #[cfg(not(unix))]
    {
        let _ = pgid;
        false
    }
}

/// 判断指定 PID 的进程当前是否存活（用于 Daemon 失活快速清理）。
pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let Ok(pid) = i32::try_from(pid) else {
            return false;
        };
        if pid <= 0 {
            return false;
        }
        // SAFETY: `kill(pid, 0)` 仅做存在性与权限检测，不发送信号。
        let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if rc == 0 {
            return true;
        }
        // EPERM 说明进程存在但属其他用户；ESRCH 表示已退出。
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        // SAFETY: 仅查询进程退出码并立即关闭句柄。
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code) != 0;
            CloseHandle(handle);
            ok && exit_code == STILL_ACTIVE as u32
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// 脱离当前终端与标准流拉起后台 Daemon 子进程，返回子进程 PID。
///
/// Unix 下独立进程组并重定向标准流到空设备，防止宿主终端退出（SIGHUP）误杀守护进程；
/// Windows 下启用 `CREATE_NO_WINDOW | DETACHED_PROCESS`。
pub fn spawn_detached_daemon(
    exe: &std::path::Path,
    args: &[std::ffi::OsString],
) -> std::io::Result<u32> {
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW);
    }
    let child = cmd.spawn()?;
    Ok(child.id())
}

/// 将本地凭证/服务描述文件限制为仅当前用户可读写（Unix `0600`；非 Unix 静默成功）。
pub fn set_owner_only_permissions(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// 按进程组终止命令启动的进程树：`force=false` 先温和（SIGTERM），
/// `force=true` 强制（SIGKILL）。Windows 走 `taskkill /T`。
///
/// 调用方必须随后 `wait` 取真实退出状态：发送信号不等于进程已消失。
/// 显式脱离进程组的守护进程不保证被完整追踪，这里只尽力而为。
pub fn terminate_process_group(pid: u32, force: bool) {
    if pid == 0 {
        return;
    }
    #[cfg(unix)]
    {
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        // 负数 pid = 以该 pid 为组长的整个进程组（spawn 时用 process_group(0) 建立）。
        // SAFETY: `kill` 只读取整数参数，失败返回 -1，不产生未定义行为。
        let result = unsafe { libc::kill(-(pid as libc::pid_t), signal) };
        if result != 0 {
            // 进程组已不存在或权限不足：单发给组长进程兜底（通常已退出）。
            // SAFETY: 同上。
            unsafe {
                libc::kill(pid as libc::pid_t, signal);
            }
        }
    }
    #[cfg(windows)]
    {
        let mut command = std::process::Command::new("taskkill");
        command.arg("/PID").arg(pid.to_string()).arg("/T");
        if force {
            command.arg("/F");
        }
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let _ = command.status();
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (pid, force);
    }
}

/// 读取 PTY 子进程的前台进程组主进程展示名；无前台进程、读不到或平台不支持时返回 None。
pub fn foreground_process_name(child_pid: u32) -> Option<String> {
    foreground_process_info(child_pid).map(|info| info.name)
}

/// 读取 PTY 子进程的前台进程组主进程信息（PID、归一化名称与 argv）。
///
/// macOS 用 `proc_pidinfo(PROC_PIDTBSDINFO)` 取 `e_tpgid` 与 `comm`、
/// `sysctl(KERN_PROCARGS2)` 取 argv；Linux 读 `/proc/<pid>/stat` 的 tpgid 与
/// `/proc/<tpgid>/comm`；主进程是 node/bun/python/shell 等包装运行时（如
/// `node .../codex.js`）时回退到脚本参数基名，未知程序返回其自身名字。
pub fn foreground_process_info(child_pid: u32) -> Option<ForegroundProcess> {
    #[cfg(target_os = "macos")]
    {
        macos::foreground_process_info(child_pid)
    }
    #[cfg(target_os = "linux")]
    {
        linux::foreground_process_info(child_pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = child_pid;
        None
    }
}

/// 前台主进程展示名归一化：
/// 1. argv0 基名（`process.title` / `exec -a` / nix 包装脚本的展示名）非通用运行时时优先；
/// 2. 否则取非通用运行时的 comm；
/// 3. 通用运行时（node/bun/python/shell）取脚本参数基名（去 `.js` 等扩展名）；
/// 4. 最后回退 comm 或 argv0 基名。
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) fn resolve_process_name(comm: &str, argv: &[String]) -> Option<String> {
    let comm = comm.trim();
    if let Some(name) = argv0_name(argv) {
        return Some(name);
    }
    if !comm.is_empty() && !is_generic_runtime(comm) {
        return Some(comm.to_string());
    }
    if let Some(script) = script_arg(argv) {
        let name = script_basename(script);
        if !name.is_empty() {
            return Some(name);
        }
    }
    if !comm.is_empty() {
        return Some(comm.to_string());
    }
    let argv0 = argv.first()?;
    let name = script_basename(argv0.trim_start_matches('-'));
    (!name.is_empty()).then_some(name)
}

/// argv0 的非通用展示名；空名、通用运行时名（node/sh 等）或登录 shell 的 `-zsh` 返回 None。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn argv0_name(argv: &[String]) -> Option<String> {
    let argv0 = argv.first()?;
    let name = script_basename(argv0.trim_start_matches('-'));
    (!name.is_empty() && !is_generic_runtime(&name)).then_some(name)
}

/// 通用运行时的脚本参数：跳过选项与单值选项参数；`-e`/`-c`/`-p` 等求值标志无脚本文件，返回 None。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn script_arg(argv: &[String]) -> Option<&String> {
    let mut skip_next = false;
    for arg in argv.iter().skip(1) {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(arg.as_str(), "-e" | "--eval" | "-p" | "--print" | "-c") {
            return None;
        }
        if matches!(
            arg.as_str(),
            "-r" | "--require" | "-m" | "--import" | "--loader" | "-W"
        ) {
            skip_next = true;
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        return Some(arg);
    }
    None
}

/// 通用运行时/shell：Agent 身份藏在它们的脚本参数里。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_generic_runtime(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(
        name,
        "sh" | "bash" | "zsh" | "fish" | "dash" | "ksh" | "env" | "node" | "bun" | "deno"
    ) || is_python_runtime(name)
}

/// `python` / `python3` / `python3.12` 等版本化解释器。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_python_runtime(name: &str) -> bool {
    name == "python"
        || name.strip_prefix("python").is_some_and(|version| {
            !version.is_empty()
                && version
                    .split('.')
                    .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()))
        })
}

/// 路径基名并去脚本扩展名；`~/.nvm/bin/codex.js` → `codex`。
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn script_basename(path: &str) -> String {
    let basename = path
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path);
    let mut name = basename.trim().to_string();
    for suffix in [".js", ".mjs", ".cjs", ".exe", ".cmd", ".bat", ".ps1"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.to_string();
            break;
        }
    }
    name
}

/// macOS 专属实现：proc_pidinfo 读取进程 vnode 路径与前台进程组信息。
#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use std::ffi::CStr;
    use std::path::PathBuf;

    use super::ForegroundProcess;

    /// 进程当前目录路径；调用失败返回 None。
    pub(super) fn process_cwd(pid: u32) -> Option<PathBuf> {
        // 零值初始化后由 proc_pidinfo 填充；失败时字段不会被读取。
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        // SAFETY: 传入本函数栈上、尺寸正确的结构体指针，pid 由调用方提供。
        let written = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                (&raw mut info).cast(),
                size,
            )
        };
        if written != size {
            return None;
        }
        // SAFETY: 成功后 vip_path 是 NUL 结尾的 C 字符串。
        let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        path.to_str().ok().map(PathBuf::from)
    }

    /// 前台进程组主进程信息：读取控制终端的 `e_tpgid`，取组长进程的 pid/comm/argv。
    pub(super) fn foreground_process_info(child_pid: u32) -> Option<ForegroundProcess> {
        if child_pid == 0 {
            return None;
        }
        let info = process_bsdinfo(child_pid)?;
        let foreground = info.e_tpgid;
        if foreground == 0 {
            return None;
        }
        let leader = process_bsdinfo(foreground)?;
        let comm = comm_from_bsdinfo(&leader).unwrap_or_default();
        let argv = process_argv(foreground);
        let name = super::resolve_process_name(&comm, &argv)?;
        Some(ForegroundProcess {
            pid: foreground,
            name,
            argv,
        })
    }

    /// 读取进程 bsdinfo；尺寸不符（进程退出或无权限）返回 None。
    fn process_bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: 传入本函数栈上、尺寸正确的结构体指针，pid 由调用方提供。
        let written = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                (&raw mut info).cast(),
                size,
            )
        };
        (written == size).then_some(info)
    }

    /// bsdinfo 中的进程名（固定长度、可能被截断）；空名返回 None。
    fn comm_from_bsdinfo(info: &libc::proc_bsdinfo) -> Option<String> {
        // SAFETY: pbi_comm 是 [c_char; 16] 的定长缓冲。
        let bytes = unsafe {
            std::slice::from_raw_parts(info.pbi_comm.as_ptr().cast::<u8>(), info.pbi_comm.len())
        };
        CStr::from_bytes_until_nul(bytes)
            .ok()
            .and_then(|name| name.to_str().ok())
            .map(str::to_string)
            .filter(|name| !name.is_empty())
    }

    /// 进程 argv（KERN_PROCARGS2）；读取失败返回空表。
    fn process_argv(pid: u32) -> Vec<String> {
        kern_procargs2(pid)
            .as_deref()
            .map(parse_procargs2)
            .unwrap_or_default()
    }

    /// 读取 KERN_PROCARGS2 原始缓冲。
    fn kern_procargs2(pid: u32) -> Option<Vec<u8>> {
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as libc::c_int];
        let mut size: libc::size_t = 0;
        // SAFETY: 查询缓冲区尺寸；mib 指向本函数栈上数组，sysctl 只写 size。
        let probe = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if probe != 0 || size == 0 {
            return None;
        }
        let mut buffer = vec![0u8; size];
        // SAFETY: buffer 容量为 size；sysctl 写回实际读取长度并截断到 size。
        let read = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buffer.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if read != 0 {
            return None;
        }
        buffer.truncate(size);
        Some(buffer)
    }

    /// 解析 KERN_PROCARGS2 缓冲：`[argc][exec_path\0][padding][argv0\0][argv1\0]…`。
    pub(crate) fn parse_procargs2(buffer: &[u8]) -> Vec<String> {
        if buffer.len() < 4 {
            return Vec::new();
        }
        let argc = i32::from_ne_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]);
        if argc < 1 {
            return Vec::new();
        }
        let rest = &buffer[4..];
        let Some(exec_end) = rest.iter().position(|byte| *byte == 0) else {
            return Vec::new();
        };
        let mut position = exec_end;
        while position < rest.len() && rest[position] == 0 {
            position += 1;
        }
        let mut argv = Vec::with_capacity(argc as usize);
        let mut remaining = &rest[position..];
        while argv.len() < argc as usize {
            let Some(end) = remaining.iter().position(|byte| *byte == 0) else {
                break;
            };
            argv.push(String::from_utf8_lossy(&remaining[..end]).into_owned());
            if end + 1 >= remaining.len() {
                break;
            }
            remaining = &remaining[end + 1..];
        }
        argv
    }
}

/// Linux 专属实现：读取 `/proc` 获取前台进程组与进程名。
#[cfg(target_os = "linux")]
pub(crate) mod linux {
    use super::ForegroundProcess;

    /// 前台进程组主进程信息：`/proc/<pid>/stat` 的 tpgid + `/proc/<tpgid>/comm` + `cmdline`。
    pub(super) fn foreground_process_info(child_pid: u32) -> Option<ForegroundProcess> {
        if child_pid == 0 {
            return None;
        }
        let stat = std::fs::read_to_string(format!("/proc/{child_pid}/stat")).ok()?;
        let foreground = parse_tpgid(&stat)?;
        let comm = process_comm(foreground).unwrap_or_default();
        let argv = process_argv(foreground);
        let name = super::resolve_process_name(&comm, &argv)?;
        Some(ForegroundProcess {
            pid: foreground,
            name,
            argv,
        })
    }

    /// 解析 `/proc/<pid>/stat` 的第 8 字段 tpgid；comm 含空格时取最后一个 `)` 之后。
    pub(crate) fn parse_tpgid(stat: &str) -> Option<u32> {
        let rest = &stat[stat.rfind(')')? + 1..];
        let tpgid: i32 = rest.split_whitespace().nth(5)?.parse().ok()?;
        (tpgid > 0).then_some(tpgid as u32)
    }

    /// `/proc/<pid>/comm`：进程名（最长 15 字符）。
    fn process_comm(pid: u32) -> Option<String> {
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
    }

    /// `/proc/<pid>/cmdline`：NUL 分隔的 argv；保留中间合法空串，仅裁去末尾 NUL 产生的空尾项。
    fn process_argv(pid: u32) -> Vec<String> {
        let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else {
            return Vec::new();
        };
        let mut parts: Vec<String> = raw
            .split(|byte| *byte == 0)
            .map(|part| String::from_utf8_lossy(part).into_owned())
            .collect();
        while parts.last().is_some_and(String::is_empty) {
            parts.pop();
        }
        parts
    }
}
