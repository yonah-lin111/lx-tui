//! Windows 受限令牌子进程启动与 Job Object 进程树管控。
//!
//! 通过 `PROC_THREAD_ATTRIBUTE_JOB_LIST` 在 `CreateProcessAsUserW` 创建瞬间原子入 Job
//! （开启 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），彻底消除 spawn→assign 竞态窗口，
//! 并保证包装器退出或被停止时内核立即终止整棵沙箱进程树（兼容管道与 ConPTY）。

use std::ffi::c_void;
use std::mem::size_of;

use windows_sys::Win32::Foundation::{
    GetLastError, HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    UpdateProcThreadAttribute, WaitForSingleObject,
};

use super::sid::{path_to_wide_null, to_wide_null};
use super::spec::{WindowsSandboxRequest, build_command_line};
use super::token::OwnedHandle;

/// `PROC_THREAD_ATTRIBUTE_JOB_LIST`（Win32 宏展开值）。
const PROC_THREAD_ATTRIBUTE_JOB_LIST: usize = 0x0002_000D;

/// RAII Job Object：关闭句柄即杀掉关联进程树。
struct JobObject(OwnedHandle);

impl JobObject {
    fn create_kill_on_close() -> Result<Self, String> {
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
            return Err(format!("SetInformationJobObject failed: {code}"));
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

/// RAII `PROC_THREAD_ATTRIBUTE_LIST` 缓冲封装。
struct ProcThreadAttrList {
    storage: Vec<u8>,
}

impl ProcThreadAttrList {
    fn with_job(job_handle: &mut HANDLE) -> Result<Self, String> {
        let mut size: usize = 0;
        // SAFETY: 首次调用探测所需字节数。
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size);
        }
        if size == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!(
                "InitializeProcThreadAttributeList(size) failed: {code}"
            ));
        }
        let mut storage = vec![0u8; size];
        let ptr = storage.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST;
        // SAFETY: `storage` 长度精确满足内核报告的 `size`。
        let ok = unsafe { InitializeProcThreadAttributeList(ptr, 1, 0, &mut size) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("InitializeProcThreadAttributeList failed: {code}"));
        }
        let list = Self { storage };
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
        Ok(list)
    }

    fn as_mut_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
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

/// 使用受限令牌在原子 Job Object 内启动目标命令并等待其退出，返回精确退出码。
pub(crate) fn spawn_and_wait(
    token: &OwnedHandle,
    request: &WindowsSandboxRequest,
    env_block: &[u16],
) -> Result<i32, String> {
    let job = JobObject::create_kill_on_close()?;
    let mut job_handle = job.raw();
    let attr_list = ProcThreadAttrList::with_job(&mut job_handle)?;

    let cmdline = build_command_line(&request.program, &request.args);
    let mut cmdline_wide = to_wide_null(&cmdline);
    let cwd_wide = path_to_wide_null(&request.cwd);

    let mut si: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.lpAttributeList = attr_list.as_mut_ptr();

    // 继承当前包装器的 stdio 句柄（管道模式下为父进程管道，ConPTY 下为伪控制台句柄）。
    let stdin = inheritable_std_handle(STD_INPUT_HANDLE);
    let stdout = inheritable_std_handle(STD_OUTPUT_HANDLE);
    let stderr = inheritable_std_handle(STD_ERROR_HANDLE);
    if is_valid_handle(stdin) || is_valid_handle(stdout) || is_valid_handle(stderr) {
        si.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = stdin;
        si.StartupInfo.hStdOutput = stdout;
        si.StartupInfo.hStdError = stderr;
    }

    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let creation_flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;

    // SAFETY: 所有指针（令牌、可写命令行、UTF-16 环境块、cwd、STARTUPINFOEXW）均有效。
    let ok = unsafe {
        CreateProcessAsUserW(
            token.raw(),
            std::ptr::null(),
            cmdline_wide.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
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

    // SAFETY: 等待子进程退出；若包装器自身被父进程终止，JobObject 关闭会连带杀掉整棵树。
    unsafe {
        WaitForSingleObject(child_proc.raw(), INFINITE);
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
