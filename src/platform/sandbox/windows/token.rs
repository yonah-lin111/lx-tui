//! Windows 受限令牌构造（对齐 Codex `windows-sandbox-rs/src/token.rs` 非提权核心）。
//!
//! 关键不变量：
//! - 标志固定为 `DISABLE_MAX_PRIVILEGE | LUA_TOKEN | WRITE_RESTRICTED`；
//! - 限制 SID 顺序固定为 `[capability_sids..., logon_sid, world_sid]`，属性位均为 `0`；
//! - 令牌默认 DACL 仅授 `logon_sid` `GENERIC_ALL` 与 `S-1-3-4` (`OWNER RIGHTS`) `READ_CONTROL`；
//! - 启用 `SeChangeNotifyPrivilege` 并显式检查 `GetLastError() == ERROR_SUCCESS`。

use std::ffi::c_void;
use std::mem::{offset_of, size_of};

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, GetLastError, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN,
    TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, AdjustTokenPrivileges, CopySid, CreateRestrictedToken, CreateWellKnownSid,
    DISABLE_MAX_PRIVILEGE, EqualSid, GetLengthSid, GetTokenInformation, IsValidSid, LUA_TOKEN,
    LookupPrivilegeValueW, PSID, SE_PRIVILEGE_ENABLED, SID_AND_ATTRIBUTES, SetTokenInformation,
    TOKEN_ADJUST_DEFAULT, TOKEN_ADJUST_PRIVILEGES, TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_LINKED_TOKEN, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
    TokenDefaultDacl, TokenGroups, TokenLinkedToken, TokenUser, WRITE_RESTRICTED, WinWorldSid,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::sid::{AlignedSid, sid_string_to_bytes, to_wide_null};

const GENERIC_ALL_MASK: u32 = 0x1000_0000;
const READ_CONTROL_MASK: u32 = 0x0002_0000;
const SE_GROUP_LOGON_ID_MASK: u32 = 0xC000_0000;
const MAX_TOKEN_GROUPS_BYTES: usize = 256 * 1024;
const MAX_SID_BYTES: usize = 68;

/// RAII Win32 `HANDLE` 包装，确保任何错误返回路径都不泄漏内核句柄。
#[derive(Debug)]
pub(crate) struct OwnedHandle(HANDLE);

impl OwnedHandle {
    pub(crate) fn new(raw: HANDLE) -> Result<Self, String> {
        if raw.is_null() || raw == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            return Err("received invalid Win32 handle".to_string());
        }
        Ok(Self(raw))
    }

    pub(crate) fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` 由 `OwnedHandle` 独占所有权。
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// 自检当前主机/进程令牌是否允许创建受限令牌（供 `platform::sandbox::support()` 缓存）。
pub(crate) fn probe_token_creation() -> bool {
    let Ok(sid) = sid_string_to_bytes(&super::sid::derive_deterministic_sid(b"probe")) else {
        return false;
    };
    create_restricted_token(&[sid]).is_ok()
}

/// 基于当前进程令牌构造带能力 SID 限制的主受限令牌。
pub(crate) fn create_restricted_token(
    capability_sids: &[AlignedSid],
) -> Result<OwnedHandle, String> {
    if capability_sids.is_empty() {
        return Err("no capability SIDs provided for restricted token".to_string());
    }

    let base = open_current_token()?;
    let mut logon_sid = get_logon_sid_bytes(base.raw())?;
    let mut world_sid = world_sid_bytes()?;
    reject_real_token_sid_collision(base.raw(), capability_sids)?;

    // 拷贝一份可变 SID 缓冲，确保传给 Win32 的指针在整个调用期稳定有效且 4 字节对齐。
    let mut cap_bufs: Vec<AlignedSid> = capability_sids.to_vec();
    let mut entries: Vec<SID_AND_ATTRIBUTES> = Vec::with_capacity(cap_bufs.len() + 2);
    for buf in &mut cap_bufs {
        entries.push(SID_AND_ATTRIBUTES {
            Sid: buf.as_mut_ptr() as PSID,
            Attributes: 0,
        });
    }
    entries.push(SID_AND_ATTRIBUTES {
        Sid: logon_sid.as_mut_ptr() as PSID,
        Attributes: 0,
    });
    entries.push(SID_AND_ATTRIBUTES {
        Sid: world_sid.as_mut_ptr() as PSID,
        Attributes: 0,
    });

    let mut new_token: HANDLE = std::ptr::null_mut();
    let flags = DISABLE_MAX_PRIVILEGE | LUA_TOKEN | WRITE_RESTRICTED;
    // SAFETY: `base` 有效，`entries` 指向的 SID 缓冲均在本次调用期间存活。
    let ok = unsafe {
        CreateRestrictedToken(
            base.raw(),
            flags,
            0,
            std::ptr::null(),
            0,
            std::ptr::null(),
            entries.len() as u32,
            entries.as_ptr(),
            &mut new_token,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("CreateRestrictedToken failed: {code}"));
    }

    let restricted = OwnedHandle::new(new_token)?;
    set_default_dacl(restricted.raw(), &mut logon_sid)?;
    enable_single_privilege(restricted.raw(), "SeChangeNotifyPrivilege")?;
    Ok(restricted)
}

fn open_current_token() -> Result<OwnedHandle, String> {
    let desired = TOKEN_DUPLICATE
        | TOKEN_QUERY
        | TOKEN_ASSIGN_PRIMARY
        | TOKEN_ADJUST_DEFAULT
        | TOKEN_ADJUST_SESSIONID
        | TOKEN_ADJUST_PRIVILEGES;
    let mut handle: HANDLE = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess()` 返回伪句柄，无需关闭。
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), desired, &mut handle) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("OpenProcessToken failed: {code}"));
    }
    OwnedHandle::new(handle)
}

fn reject_real_token_sid_collision(
    token: HANDLE,
    capability_sids: &[AlignedSid],
) -> Result<(), String> {
    let mut user_needed: u32 = 0;
    unsafe {
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut user_needed);
    }
    if user_needed as usize >= size_of::<TOKEN_USER>() && (user_needed as usize) <= 4096 {
        let mut buf = vec![0u32; (user_needed as usize).div_ceil(size_of::<u32>())];
        if unsafe {
            GetTokenInformation(
                token,
                TokenUser,
                buf.as_mut_ptr() as *mut c_void,
                user_needed,
                &mut user_needed,
            )
        } != 0
        {
            let user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
            for cap in capability_sids {
                if unsafe { EqualSid(cap.as_ptr() as PSID, user.User.Sid) != 0 } {
                    return Err("capability SID collides with current TokenUser".to_string());
                }
            }
        }
    }

    let mut grp_needed: u32 = 0;
    unsafe {
        GetTokenInformation(token, TokenGroups, std::ptr::null_mut(), 0, &mut grp_needed);
    }
    let grp_size = grp_needed as usize;
    if grp_size >= offset_of!(TOKEN_GROUPS, Groups) && grp_size <= MAX_TOKEN_GROUPS_BYTES {
        let mut buf = vec![0u32; grp_size.div_ceil(size_of::<u32>())];
        if unsafe {
            GetTokenInformation(
                token,
                TokenGroups,
                buf.as_mut_ptr() as *mut c_void,
                grp_needed,
                &mut grp_needed,
            )
        } != 0
        {
            let byte_ptr = buf.as_ptr() as *const u8;
            let count = unsafe { std::ptr::read_unaligned(byte_ptr as *const u32) } as usize;
            let groups_offset = offset_of!(TOKEN_GROUPS, Groups);
            let entry_size = size_of::<SID_AND_ATTRIBUTES>();
            let max_entries = (grp_size - groups_offset) / entry_size;
            for idx in 0..count.min(max_entries) {
                let ptr = unsafe { byte_ptr.add(groups_offset + idx * entry_size) };
                let entry = unsafe { std::ptr::read_unaligned(ptr as *const SID_AND_ATTRIBUTES) };
                if entry.Sid.is_null() || unsafe { IsValidSid(entry.Sid) } == 0 {
                    continue;
                }
                for cap in capability_sids {
                    if unsafe { EqualSid(cap.as_ptr() as PSID, entry.Sid) != 0 } {
                        return Err("capability SID collides with real TokenGroups SID".to_string());
                    }
                }
            }
        }
    }
    Ok(())
}

fn get_logon_sid_bytes(token: HANDLE) -> Result<AlignedSid, String> {
    if let Some(sid) = find_logon_sid_in_token(token)? {
        return Ok(sid);
    }
    // UAC 提权令牌有时把 Logon SID 放在关联令牌中，尝试从 TokenLinkedToken 回退提取。
    let mut linked = TOKEN_LINKED_TOKEN {
        LinkedToken: std::ptr::null_mut(),
    };
    let mut needed: u32 = 0;
    // SAFETY: `linked` 大小精确匹配 `TOKEN_LINKED_TOKEN`。
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenLinkedToken,
            &mut linked as *mut _ as *mut c_void,
            size_of::<TOKEN_LINKED_TOKEN>() as u32,
            &mut needed,
        )
    };
    if ok != 0 && !linked.LinkedToken.is_null() {
        let linked_handle = OwnedHandle::new(linked.LinkedToken)?;
        if let Some(sid) = find_logon_sid_in_token(linked_handle.raw())? {
            return Ok(sid);
        }
    }
    Err("Logon SID not present on process token".to_string())
}

fn find_logon_sid_in_token(token: HANDLE) -> Result<Option<AlignedSid>, String> {
    let mut needed: u32 = 0;
    // SAFETY: 首次调用探测缓冲长度。
    unsafe {
        GetTokenInformation(token, TokenGroups, std::ptr::null_mut(), 0, &mut needed);
    }
    let size = needed as usize;
    if size == 0 || size > MAX_TOKEN_GROUPS_BYTES {
        return Err(format!("invalid TokenGroups buffer size: {size}"));
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` 长度不少于内核报告的 `needed`。
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenGroups,
            buf.as_mut_ptr() as *mut c_void,
            size as u32,
            &mut needed,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("GetTokenInformation(TokenGroups) failed: {code}"));
    }

    let groups_offset = offset_of!(TOKEN_GROUPS, Groups);
    if size < groups_offset {
        return Err("TokenGroups buffer shorter than header".to_string());
    }
    // SAFETY: `buf` 至少包含 `TOKEN_GROUPS` 头部，按未对齐方式读取 GroupCount。
    let count = unsafe { std::ptr::read_unaligned(buf.as_ptr() as *const u32) } as usize;
    let entry_size = size_of::<SID_AND_ATTRIBUTES>();
    let max_entries = (size - groups_offset) / entry_size;
    let count = count.min(max_entries);

    for idx in 0..count {
        let ptr = unsafe { buf.as_ptr().add(groups_offset + idx * entry_size) };
        let entry = unsafe { std::ptr::read_unaligned(ptr as *const SID_AND_ATTRIBUTES) };
        if (entry.Attributes & SE_GROUP_LOGON_ID_MASK) == SE_GROUP_LOGON_ID_MASK
            && !entry.Sid.is_null()
            && unsafe { IsValidSid(entry.Sid) } != 0
        {
            let sid_len = unsafe { GetLengthSid(entry.Sid) } as usize;
            if sid_len == 0 || sid_len > MAX_SID_BYTES {
                return Err(format!("unexpected Logon SID length: {sid_len}"));
            }
            let mut out = AlignedSid::from_byte_len(sid_len);
            let copied = unsafe { CopySid(sid_len as u32, out.as_mut_ptr(), entry.Sid) };
            if copied == 0 {
                let code = unsafe { GetLastError() };
                return Err(format!("CopySid(Logon) failed: {code}"));
            }
            return Ok(Some(out));
        }
    }
    Ok(None)
}

pub(crate) fn world_sid_bytes() -> Result<AlignedSid, String> {
    let mut size: u32 = MAX_SID_BYTES as u32;
    let mut buf = AlignedSid::from_byte_len(MAX_SID_BYTES);
    // SAFETY: `buf` 足以容纳标准 World SID (`S-1-1-0`)。
    let ok = unsafe {
        CreateWellKnownSid(
            WinWorldSid,
            std::ptr::null_mut(),
            buf.as_mut_ptr() as PSID,
            &mut size,
        )
    };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("CreateWellKnownSid(WinWorldSid) failed: {code}"));
    }
    buf.truncate(size as usize);
    Ok(buf)
}

/// 为受限令牌设置隔离默认 DACL：仅 `logon_sid` 具备 `GENERIC_ALL`，
/// 并显式以 `S-1-3-4` (`OWNER RIGHTS` = `READ_CONTROL`) 抑制同账户其他会话的隐式 `WRITE_DAC`。
fn set_default_dacl(token: HANDLE, logon_sid: &mut AlignedSid) -> Result<(), String> {
    let mut owner_rights = sid_string_to_bytes("S-1-3-4")?;
    let entries = [
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: GENERIC_ALL_MASK,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: logon_sid.as_mut_ptr() as *mut u16,
            },
        },
        EXPLICIT_ACCESS_W {
            grfAccessPermissions: READ_CONTROL_MASK,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: 0,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: owner_rights.as_mut_ptr() as *mut u16,
            },
        },
    ];

    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `entries` 中 SID 缓冲有效，`new_dacl` 由系统分配并在下方 `LocalFree`。
    let status = unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            std::ptr::null(),
            &mut new_dacl,
        )
    };
    if status != ERROR_SUCCESS || new_dacl.is_null() {
        return Err(format!("SetEntriesInAclW(default DACL) failed: {status}"));
    }

    #[repr(C)]
    struct TokenDefaultDaclInfo {
        default_dacl: *mut ACL,
    }
    let info = TokenDefaultDaclInfo {
        default_dacl: new_dacl,
    };
    // SAFETY: `TokenDefaultDacl` 接受 `TOKEN_DEFAULT_DACL` 布局的单指针结构体。
    let ok = unsafe {
        SetTokenInformation(
            token,
            TokenDefaultDacl,
            &info as *const _ as *const c_void,
            size_of::<TokenDefaultDaclInfo>() as u32,
        )
    };
    let err_code = if ok == 0 {
        unsafe { GetLastError() }
    } else {
        ERROR_SUCCESS
    };
    // SAFETY: `new_dacl` 来自 `SetEntriesInAclW`，必须用 `LocalFree` 释放。
    unsafe {
        LocalFree(new_dacl as *mut c_void);
    }
    if ok == 0 {
        return Err(format!(
            "SetTokenInformation(TokenDefaultDacl) failed: {err_code}"
        ));
    }
    Ok(())
}

fn enable_single_privilege(token: HANDLE, name: &str) -> Result<(), String> {
    let wide_name = to_wide_null(name);
    let mut luid = windows_sys::Win32::Foundation::LUID {
        LowPart: 0,
        HighPart: 0,
    };
    // SAFETY: `wide_name` 是 NUL 终止 UTF-16。
    let ok = unsafe { LookupPrivilegeValueW(std::ptr::null(), wide_name.as_ptr(), &mut luid) };
    if ok == 0 {
        let code = unsafe { GetLastError() };
        return Err(format!("LookupPrivilegeValueW({name}) failed: {code}"));
    }

    let mut tp = TOKEN_PRIVILEGES {
        PrivilegeCount: 1,
        Privileges: [windows_sys::Win32::Security::LUID_AND_ATTRIBUTES {
            Luid: luid,
            Attributes: SE_PRIVILEGE_ENABLED,
        }],
    };
    // SAFETY: `tp` 包含单个特权项；必须同时检查返回值与 `GetLastError()`。
    let ok = unsafe {
        AdjustTokenPrivileges(
            token,
            0,
            &mut tp,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    let last_err = unsafe { GetLastError() };
    if ok == 0 || last_err != ERROR_SUCCESS {
        return Err(format!(
            "AdjustTokenPrivileges({name}) failed: ok={ok}, err={last_err}"
        ));
    }
    Ok(())
}
