//! Windows 受限令牌子进程启动与 Job Object 进程树管控。
//!
//! 通过 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 在 `CreateProcessAsUserW` 创建瞬间原子入 Job
//! （开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），彻底消除 spawn→assign 竞态窗口，
//! 并保证包装器退出或被停止时内核立即终止整棵沙箱进程树（兼容管道与 ConPTY）。

use std::ffi::c_void;
use std::mem::size_of;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    GetLastError, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::{ReadFile, SYNCHRONIZE, WriteFile};
use windows_sys::Win32::System::Console::{
    COORD, CTRL_C_EVENT, ClosePseudoConsole, CreatePseudoConsole, GetStdHandle, HPCON,
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject,
    TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessAsUserW,
    DeleteProcThreadAttributeList, EVENT_MODIFY_STATE, EXTENDED_STARTUPINFO_PRESENT,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenEventW, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetEvent,
    UpdateProcThreadAttribute, WaitForMultipleObjects, WaitForSingleObject,
};

use super::sid::{path_to_wide_null, to_wide_null};
use super::spec::{WindowsSandboxRequest, build_command_line};
use super::token::OwnedHandle;

/// `PROC_THREAD_ATTRIBUTE_JOB_LIST` / `HANDLE_LIST` / `PSEUDOCONSOLE`。
const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002_000D;
const PROC_THREAD_ATTRIBUTE_HANDLE_LIST: usize = 0x0002_0002;
const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

/// 跨进程优雅停止 Win32 Event 句柄。
#[derive(Debug)]
pub(crate) struct StopEventHandle(OwnedHandle);

// SAFETY: Win32 Event 内核句柄本身可在多线程间安全调用 `SetEvent` 与 `CloseHandle`。
unsafe impl Send for StopEventHandle {}
unsafe impl Sync for StopEventHandle {}

impl StopEventHandle {
    pub(crate) fn create_named() -> Result<(String, Self), String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);

        let pid = std::process::id();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut rand_bytes = [0u8; 8];
        crate::platform::fill_random_bytes(&mut rand_bytes)
            .map_err(|error| format!("generate stop event token: {error}"))?;
        let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
        let name = format!(r"Local\lx-win-sbx-stop-{pid}-{seq}-{rand_hex}");
        let wide = to_wide_null(&name);
        // SAFETY: 创建命名手动重置、初始未触发 Event；不继承给子进程。
        let raw = unsafe { CreateEventW(std::ptr::null(), 1, 0, wide.as_ptr()) };
        let handle = OwnedHandle::new(raw)
            .map_err(|_| format!("CreateEventW failed: {}", unsafe { GetLastError() }))?;
        Ok((name, Self(handle)))
    }

    pub(crate) fn open(name: &str) -> Result<Self, String> {
        let wide = to_wide_null(name);
        // SAFETY: `wide` 为 NUL 终止 UTF-16。
        let raw = unsafe { OpenEventW(SYNCHRONIZE | EVENT_MODIFY_STATE, 0, wide.as_ptr()) };
        let handle = OwnedHandle::new(raw)
            .map_err(|_| format!("OpenEventW failed: {}", unsafe { GetLastError() }))?;
        Ok(Self(handle))
    }

    pub(crate) fn trigger(&self) {
        // SAFETY: `self.0` 为有效 Event 句柄。
        unsafe {
            SetEvent(self.0.raw());
        }
    }

    fn raw(&self) -> HANDLE {
        self.0.raw()
    }
}

/// 包装器在 ConPTY 内运行时屏蔽自身 `CTRL_C_EVENT`，仅让受限子进程处理 `Ctrl+C` 并避免跳过清理。
struct CtrlCHandlerGuard;

impl CtrlCHandlerGuard {
    fn install() -> Self {
        unsafe extern "system" fn ignore_ctrl_c(ctrl_type: u32) -> i32 {
            i32::from(ctrl_type == CTRL_C_EVENT)
        }
        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl_c), 1);
        }
        Self
    }
}

impl Drop for CtrlCHandlerGuard {
    fn drop(&mut self) {
        unsafe extern "system" fn ignore_ctrl_c(ctrl_type: u32) -> i32 {
            i32::from(ctrl_type == CTRL_C_EVENT)
        }
        unsafe {
            SetConsoleCtrlHandler(Some(ignore_ctrl_c), 0);
        }
    }
}

/// RAII Job Object：关闭句柄即杀掉关联进程树，并开启 USER32 UI 隔离。
struct JobObject(OwnedHandle);

impl JobObject {
    fn create_kill_on_close(restrict_desktop_handles: bool) -> Result<Self, String> {
        // SAFETY: 匿名 Job Object，无需安全描述符。
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        let handle = OwnedHandle::new(raw)
            .map_err(|_| format!("CreateJobObjectW failed: {}", unsafe { GetLastError() }))?;
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: `info` 精确匹配 `JobObjectExtendedLimitInformation`。
        let ok = unsafe {
            SetInformationJobObject(
                handle.raw(),
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("SetInformationJobObject(limits) failed: {code}"));
        }

        // ConPTY 模式下若设置 UI 限制，受限令牌子进程初始化 user32/ConDrv 会触发 STATUS_DLL_INIT_FAILED；
        // 仅在无窗口管道模式启用完整 UI 隔离，ConPTY 仍保留 KILL_ON_JOB_CLOSE 进程树管控。
        if restrict_desktop_handles {
            let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
                UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
                    | JOB_OBJECT_UILIMIT_DESKTOP
                    | JOB_OBJECT_UILIMIT_EXITWINDOWS
                    | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                    | JOB_OBJECT_UILIMIT_READCLIPBOARD
                    | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
                    | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                    | JOB_OBJECT_UILIMIT_GLOBALATOMS,
            };
            let ui_ok = unsafe {
                SetInformationJobObject(
                    handle.raw(),
                    JobObjectBasicUIRestrictions,
                    &ui as *const _ as *const c_void,
                    size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
                )
            };
            if ui_ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(format!("SetInformationJobObject(ui) failed: {code}"));
            }
        }
        Ok(Self(handle))
    }

    fn raw(&self) -> HANDLE {
        self.0.raw()
    }

    fn terminate(&self, exit_code: u32) {
        // SAFETY: 尽力清理残留孙进程。
        unsafe {
            TerminateJobObject(self.0.raw(), exit_code);
        }
    }
}

/// RAII `PROC_THREAD_ATTRIBUTE_LIST` 缓冲封装（按 `usize` 对齐并独占可变借用）。
struct ProcThreadAttrList {
    storage: Vec<usize>,
}

impl ProcThreadAttrList {
    fn build(
        job_handle: &mut HANDLE,
        mut handle_list: Option<&mut Vec<HANDLE>>,
        pseudoconsole: Option<HPCON>,
    ) -> Result<Self, String> {
        let has_handles = handle_list.as_ref().is_some_and(|list| !list.is_empty());
        let attr_count: u32 = 1 + u32::from(has_handles) + u32::from(pseudoconsole.is_some());
        let mut size: usize = 0;
        // SAFETY: 首次调用探测所需字节数。
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), attr_count, 0, &mut size);
        }
        if size == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "InitializeProcThreadAttributeList(size) failed: {code}"
            ));
        }
        let words = size.div_ceil(size_of::<usize>()).max(1);
        let mut storage = vec![0usize; words];
        let ptr = storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: `storage` 按指针对齐且长度满足内核报告的 `size`。
        let ok = unsafe { InitializeProcThreadAttributeList(ptr, attr_count, 0, &mut size) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("InitializeProcThreadAttributeList failed: {code}"));
        }
        let mut list = Self { storage };
        // SAFETY: `job_handle` 在 `CreateProcessAsUserW` 期间保持存活；属性表已初始化。
        let ok = unsafe {
            UpdateProcThreadAttribute(
                list.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST,
                job_handle as *mut HANDLE as *const c_void,
                size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "UpdateProcThreadAttribute(JOB_LIST) failed: {code}"
            ));
        }
        if let Some(handles) = handle_list.as_mut()
            && !handles.is_empty()
        {
            let byte_len = handles.len() * size_of::<HANDLE>();
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                    handles.as_mut_ptr() as *const c_void,
                    byte_len,
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(format!(
                    "UpdateProcThreadAttribute(HANDLE_LIST) failed: {code}"
                ));
            }
        }
        if let Some(hpc) = pseudoconsole {
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    list.as_mut_ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                    hpc as *const c_void,
                    size_of::<HPCON>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                let code = unsafe { GetLastError() };
                return Err(format!(
                    "UpdateProcThreadAttribute(PSEUDOCONSOLE) failed: {code}"
                ));
            }
        }
        Ok(list)
    }

    fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }
}

impl Drop for ProcThreadAttrList {
    fn drop(&mut self) {
        // SAFETY: `storage` 经 `InitializeProcThreadAttributeList` 成功初始化。
        unsafe {
            DeleteProcThreadAttributeList(self.as_mut_ptr());
        }
    }
}

struct OwnedConPty(HPCON);

impl Drop for OwnedConPty {
    fn drop(&mut self) {
        if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE as isize {
            // SAFETY: `self.0` 由 `CreatePseudoConsole` 成功创建且由本守卫独占。
            unsafe {
                ClosePseudoConsole(self.0);
            }
        }
    }
}

/// 使用受限令牌在原子 Job Object 内启动目标命令并等待其退出（或响应停止事件），返回退出码。
pub(crate) fn spawn_and_wait(
    token: &OwnedHandle,
    request: &WindowsSandboxRequest,
    env_block: &[u16],
) -> Result<i32, String> {
    let _ctrl_c_guard = CtrlCHandlerGuard::install();
    let stop_handle = request
        .stop_event
        .as_deref()
        .and_then(|name| StopEventHandle::open(name).ok());

    if let Some((cols, rows)) = request.pty {
        return spawn_and_wait_conpty(token, request, env_block, cols, rows, stop_handle.as_ref());
    }

    // 管道模式：仅放行当前包装器的有效 stdio 句柄并附加 `CREATE_NO_WINDOW` 脱离控制台。
    let stdin = inheritable_std_handle(STD_INPUT_HANDLE);
    let stdout = inheritable_std_handle(STD_OUTPUT_HANDLE);
    let stderr = inheritable_std_handle(STD_ERROR_HANDLE);
    let mut handle_list = Vec::with_capacity(3);
    for h in [stdin, stdout, stderr] {
        if is_valid_handle(h) && !handle_list.contains(&h) {
            handle_list.push(h);
        }
    }
    let has_stdio = !handle_list.is_empty();
    let job = JobObject::create_kill_on_close(has_stdio)?;
    let mut job_handle = job.raw();
    let mut attr_list =
        ProcThreadAttrList::build(&mut job_handle, has_stdio.then_some(&mut handle_list), None)?;

    let cmdline = build_command_line(&request.program, &request.args);
    let mut cmdline_wide = to_wide_null(&cmdline);
    let cwd_wide = path_to_wide_null(&request.cwd);
    let resolved_app = resolve_application_name(&request.program);
    let app_wide = resolved_app.as_deref().map(path_to_wide_null);

    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.lpAttributeList = attr_list.as_mut_ptr();

    let mut creation_flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;
    if has_stdio {
        si.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = stdin;
        si.StartupInfo.hStdOutput = stdout;
        si.StartupInfo.hStdError = stderr;
        creation_flags |= CREATE_NO_WINDOW;
    }
    let b_inherit = i32::from(has_stdio);

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: 所有指针（令牌、可写命令行、UTF-16 环境块、cwd、STARTUPINFOEXW）均有效。
    let ok = unsafe {
        CreateProcessAsUserW(
            token.raw(),
            app_wide
                .as_ref()
                .map_or(std::ptr::null(), |wide| wide.as_ptr()),
            cmdline_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            b_inherit,
            creation_flags,
            env_block.as_ptr() as *const c_void,
            cwd_wide.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("CreateProcessAsUserW failed: {code}"));
    }

    let child_proc = OwnedHandle::new(pi.hProcess)?;
    let _child_thread = OwnedHandle::new(pi.hThread)?;

    wait_child_and_settle(&child_proc, &job, stop_handle.as_ref())
}

fn spawn_and_wait_conpty(
    token: &OwnedHandle,
    request: &WindowsSandboxRequest,
    env_block: &[u16],
    cols: u16,
    rows: u16,
    stop_handle: Option<&StopEventHandle>,
) -> Result<i32, String> {
    let mut in_r: HANDLE = std::ptr::null_mut();
    let mut in_w: HANDLE = std::ptr::null_mut();
    let mut out_r: HANDLE = std::ptr::null_mut();
    let mut out_w: HANDLE = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut in_r, &mut in_w, std::ptr::null(), 0) } == 0 {
        return Err(format!("CreatePipe(conpty in) failed: {}", unsafe {
            GetLastError()
        }));
    }
    let in_r = OwnedHandle::new(in_r)?;
    let in_w = OwnedHandle::new(in_w)?;
    if unsafe { CreatePipe(&mut out_r, &mut out_w, std::ptr::null(), 0) } == 0 {
        return Err(format!("CreatePipe(conpty out) failed: {}", unsafe {
            GetLastError()
        }));
    }
    let out_r = OwnedHandle::new(out_r)?;
    let out_w = OwnedHandle::new(out_w)?;

    let mut hpc: HPCON = 0;
    let size = COORD {
        X: cols.clamp(1, i16::MAX as u16) as i16,
        Y: rows.clamp(1, i16::MAX as u16) as i16,
    };
    // 不启用 `PSEUDOCONSOLE_INHERIT_CURSOR`，避免 ConPTY 阻塞等待 DSR 光标应答。
    let hr = unsafe { CreatePseudoConsole(size, in_r.raw(), out_w.raw(), 0, &mut hpc) };
    if hr != 0 {
        return Err(format!("CreatePseudoConsole failed: 0x{hr:08x}"));
    }
    let conpty = OwnedConPty(hpc);
    // ConPTY 已复制或接管管道端；立即关闭本进程侧 `in_r` 与 `out_w`，保证关闭伪控制台时 `out_r` 收到 EOF。
    drop(in_r);
    drop(out_w);

    let job = JobObject::create_kill_on_close(false)?;
    let mut job_handle = job.raw();
    let mut attr_list = ProcThreadAttrList::build(&mut job_handle, None, Some(conpty.0))?;

    let cmdline = build_command_line(&request.program, &request.args);
    let mut cmdline_wide = to_wide_null(&cmdline);
    let cwd_wide = path_to_wide_null(&request.cwd);
    let resolved_app = resolve_application_name(&request.program);
    let app_wide = resolved_app.as_deref().map(path_to_wide_null);

    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
    si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    si.lpAttributeList = attr_list.as_mut_ptr();

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        CreateProcessAsUserW(
            token.raw(),
            app_wide
                .as_ref()
                .map_or(std::ptr::null(), |wide| wide.as_ptr()),
            cmdline_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
            env_block.as_ptr() as *const c_void,
            cwd_wide.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("CreateProcessAsUserW(conpty) failed: {code}"));
    }
    let child_proc = OwnedHandle::new(pi.hProcess)?;
    let _child_thread = OwnedHandle::new(pi.hThread)?;

    let host_stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) } as usize;
    let out_r_raw = out_r.raw() as usize;
    let out_pump = std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        let src = out_r_raw as HANDLE;
        let dst = host_stdout as HANDLE;
        loop {
            let mut n: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    src,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || n == 0 {
                break;
            }
            if is_valid_handle(dst) {
                let mut offset = 0usize;
                let total = n as usize;
                while offset < total {
                    let mut written: u32 = 0;
                    let w_ok = unsafe {
                        WriteFile(
                            dst,
                            buf[offset..total].as_ptr(),
                            (total - offset) as u32,
                            &mut written,
                            std::ptr::null_mut(),
                        )
                    };
                    if w_ok == 0 || written == 0 {
                        break;
                    }
                    offset += written as usize;
                }
            }
        }
    });

    let host_stdin = unsafe { GetStdHandle(STD_INPUT_HANDLE) } as usize;
    let in_w_raw = in_w.raw() as usize;
    let _in_pump = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        let src = host_stdin as HANDLE;
        let dst = in_w_raw as HANDLE;
        if !is_valid_handle(src) {
            return;
        }
        loop {
            let mut n: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    src,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut n,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || n == 0 {
                break;
            }
            let mut offset = 0usize;
            let total = n as usize;
            while offset < total {
                let mut written: u32 = 0;
                let w_ok = unsafe {
                    WriteFile(
                        dst,
                        buf[offset..total].as_ptr(),
                        (total - offset) as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    )
                };
                if w_ok == 0 || written == 0 {
                    return;
                }
                offset += written as usize;
            }
        }
    });

    let res = wait_child_and_settle(&child_proc, &job, stop_handle);
    drop(in_w);
    drop(conpty);
    let _ = out_pump.join();
    drop(out_r);
    res
}

fn wait_child_and_settle(
    child_proc: &OwnedHandle,
    job: &JobObject,
    stop_handle: Option<&StopEventHandle>,
) -> Result<i32, String> {
    // 若携带优雅停止事件，同时等待子进程与停止信号，确保父进程停止/超时时能执行 `AclCleanupGuard::drop`。
    let stopped_by_signal = if let Some(stop) = stop_handle {
        let handles = [child_proc.raw(), stop.raw()];
        let wait_res = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, INFINITE) };
        wait_res == WAIT_OBJECT_0 + 1
    } else {
        unsafe {
            WaitForSingleObject(child_proc.raw(), INFINITE);
        }
        false
    };

    if stopped_by_signal {
        job.terminate(1);
        unsafe {
            WaitForSingleObject(child_proc.raw(), 500);
        }
        return Ok(1);
    }

    let mut exit_code: u32 = 1;
    let got_code = unsafe { GetExitCodeProcess(child_proc.raw(), &mut exit_code) };
    // 子进程退出后主动终止 Job，避免残留后台孙进程拖住管道或继续占用文件。
    job.terminate(exit_code);
    if got_code == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("GetExitCodeProcess failed: {code}"));
    }
    Ok(exit_code as i32)
}

fn resolve_application_name(program: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(program);
    if path.components().count() > 1 || path.is_absolute() {
        return path.is_file().then(|| path.to_path_buf());
    }
    crate::platform::find_executable(&[program]).map(|(_, found)| found)
}

fn inheritable_std_handle(which: u32) -> HANDLE {
    // SAFETY: `GetStdHandle` 返回借用句柄，不应关闭。
    let h = unsafe { GetStdHandle(which) };
    if is_valid_handle(h) {
        unsafe {
            SetHandleInformation(h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
        }
    }
    h
}

fn is_valid_handle(h: HANDLE) -> bool {
    !h.is_null() && h != INVALID_HANDLE_VALUE
}
