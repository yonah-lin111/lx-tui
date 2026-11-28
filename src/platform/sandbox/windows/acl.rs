//! Windows NTFS DACL 管理：幂等写入/拒绝写 ACE、设备 `\Device\Null` 放行与退出 RAII 回收。
//!
//! 设计要点（对齐 Codex `windows-sandbox-rs/src/acl.rs`）：
//! - 写根允许掩码故意不包含 `FILE_DELETE_CHILD`，避免父目录删子项权限绕过 `.git` 拒绝写 ACE；
//! - 每次写 ACE 前先检查现有 DACL，已命中则直接跳过 `SetNamedSecurityInfoW`，避免大仓库递归重算；
//! - `revoke_sid_aces` 遇到 `NULL DACL` 直接返回且先比对 `AceCount`，杜绝破坏全放行目录或无效传播。

use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, GetLastError, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    DENY_ACCESS, EXPLICIT_ACCESS_W, GetSecurityInfo, SE_FILE_OBJECT, SE_KERNEL_OBJECT, SET_ACCESS,
    SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACCESS_DENIED_ACE, ACE_HEADER, ACL, ACL_REVISION, ACL_REVISION_INFORMATION,
    ACL_SIZE_INFORMATION, AclRevisionInformation, AclSizeInformation, AddAce,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GENERIC_MAPPING, GetAce,
    GetAclInformation, INHERIT_ONLY_ACE, INHERITED_ACE, InitializeAcl, MapGenericMask,
    OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, PSID,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ALL_ACCESS, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DELETE_CHILD,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_EXECUTE,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FILE_WRITE_EA, GetFileInformationByHandle,
    OPEN_EXISTING, READ_CONTROL, WRITE_DAC,
};

use super::sid::{AlignedSid, path_to_wide_null, to_wide_null};
use super::token::OwnedHandle;

const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
const ACCESS_DENIED_ACE_TYPE: u8 = 1;
const GENERIC_WRITE_MASK: u32 = 0x4000_0000;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;

/// 写根允许掩码：不含 `FILE_DELETE_CHILD`，防止通过父目录绕过子项（如 `.git`）的拒绝写 ACE。
const WRITE_ALLOW_MASK: u32 =
    FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE | DELETE;

/// 保护路径拒绝写掩码：仅含写/删权限位（不含 `FILE_GENERIC_WRITE` 附带的 `READ_CONTROL`/`SYNCHRONIZE`）。
const WRITE_DENY_MASK: u32 = FILE_WRITE_DATA
    | FILE_APPEND_DATA
    | FILE_WRITE_EA
    | FILE_WRITE_ATTRIBUTES
    | GENERIC_WRITE_MASK
    | DELETE
    | FILE_DELETE_CHILD;

/// `LocalFree` RAII 守卫，释放 Win32 安全 API 返回的缓冲（SecurityDescriptor / ACL）。
struct LocalBuf(*mut c_void);

impl Drop for LocalBuf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: 指针由 Win32 安全 API 通过 LocalAlloc 分配。
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

/// 临时 ACL 与占位文件 RAII 清理守卫：子进程退出或优雅停止时撤销本次临时权限。
#[derive(Default)]
pub(crate) struct AclCleanupGuard {
    aces_to_revoke: Vec<(PathBuf, AlignedSid)>,
    placeholders_to_remove: Vec<(PathBuf, PathBuf, std::fs::File)>,
}

impl AclCleanupGuard {
    pub(crate) fn record_revoke(&mut self, path: PathBuf, sid: AlignedSid) {
        self.aces_to_revoke.push((path, sid));
    }

    pub(crate) fn record_placeholder(
        &mut self,
        placeholder: PathBuf,
        lock_path: PathBuf,
        shared_lock: std::fs::File,
    ) {
        self.placeholders_to_remove
            .push((placeholder, lock_path, shared_lock));
    }
}

impl Drop for AclCleanupGuard {
    fn drop(&mut self) {
        // 先按逆序释放共享锁并协调删除无人再占用的 0 字节占位，再撤销临时 ACE。
        for (placeholder, lock_path, shared_lock) in self.placeholders_to_remove.drain(..).rev() {
            let _ = shared_lock.unlock();
            drop(shared_lock);
            if let Ok(lock_file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&lock_path)
                && lock_file.try_lock().is_ok()
            {
                if let Ok(meta) = std::fs::symlink_metadata(&placeholder)
                    && !meta.file_type().is_symlink()
                    && !is_reparse_meta(&meta)
                    && meta.is_file()
                    && meta.len() == 0
                {
                    let _ = std::fs::remove_file(&placeholder);
                }
                let _ = lock_file.unlock();
            }
        }
        for (path, sid) in self.aces_to_revoke.iter().rev() {
            let _ = revoke_sid_aces(path, sid);
        }
    }
}

fn is_reparse_meta(meta: &std::fs::Metadata) -> bool {
    (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

/// 校验路径自身（存在时）及可写父链不存在符号链接 / Junction 重解析点。
pub(crate) fn ensure_not_reparse_point(path: &Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || is_reparse_meta(&meta))
    {
        return Err(format!(
            "refusing sandbox ACL on symlink/reparse point {}",
            path.display()
        ));
    }
    Ok(())
}

/// 幂等地为 `path` 授予 `sid` 读写执行与删除权（可继承）；若已存在或为 `NULL DACL` 则返回 `Ok(false)`。
pub(crate) fn ensure_allow_write_ace(path: &Path, sid: &AlignedSid) -> Result<bool, String> {
    ensure_not_reparse_point(path)?;
    let wide = path_to_wide_null(path);
    let handle = match open_path_for_acl(&wide, READ_CONTROL | WRITE_DAC) {
        Ok(h) => h,
        Err(write_err) => {
            if let Ok(ro) = open_path_for_acl(&wide, READ_CONTROL)
                && let Ok(true) = handle_has_write_allow(ro.raw(), sid)
            {
                return Ok(false);
            }
            return Err(format!(
                "open {} for allow-write ACL failed: {write_err}",
                path.display()
            ));
        }
    };

    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` 有效且包含 `READ_CONTROL`。
    let status = unsafe {
        GetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "GetSecurityInfo(allow, {}) failed: {status}",
            path.display()
        ));
    }
    let _sd_guard = LocalBuf(p_sd);
    // NULL DACL 表示全放行；绝不可替换成仅含单一能力 SID 的受限 ACL。
    if p_dacl.is_null() {
        return Ok(false);
    }

    if unsafe { dacl_has_write_allow_for_sid(p_dacl, sid) } {
        return Ok(false);
    }

    let mut sid_copy = sid.clone();
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: WRITE_ALLOW_MASK,
        grfAccessMode: SET_ACCESS,
        grfInheritance: CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid_copy.as_mut_ptr() as *mut u16,
        },
    };
    let mut p_new_dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `ea` 与 `p_dacl` 均有效，`p_new_dacl` 由 `_acl_guard` 释放。
    let status = unsafe { SetEntriesInAclW(1, &ea, p_dacl, &mut p_new_dacl) };
    if status != ERROR_SUCCESS || p_new_dacl.is_null() {
        return Err(format!(
            "SetEntriesInAclW(allow, {}) failed: {status}",
            path.display()
        ));
    }
    let _acl_guard = LocalBuf(p_new_dacl as *mut c_void);

    // SAFETY: `handle` 包含 `WRITE_DAC`。
    let status = unsafe {
        SetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            p_new_dacl,
            std::ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "SetSecurityInfo(allow, {}) failed: {status}",
            path.display()
        ));
    }
    Ok(true)
}

/// 幂等地为 `path` 添加 `sid` 的拒绝写 ACE（可继承）；若已存在则返回 `Ok(false)`。
pub(crate) fn ensure_deny_write_ace(path: &Path, sid: &AlignedSid) -> Result<bool, String> {
    ensure_not_reparse_point(path)?;
    let wide = path_to_wide_null(path);
    let handle = match open_path_for_acl(&wide, READ_CONTROL | WRITE_DAC) {
        Ok(h) => h,
        Err(write_err) => {
            // 无 WRITE_DAC 时先用只读句柄检查拒绝写 ACE 是否已存在，已存在则直接成功返回。
            if let Ok(ro) = open_path_for_acl(&wide, READ_CONTROL)
                && let Ok(true) = handle_has_write_deny(ro.raw(), sid)
            {
                return Ok(false);
            }
            return Err(format!(
                "open {} for deny-write ACL failed: {write_err}",
                path.display()
            ));
        }
    };

    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` 有效且包含 `READ_CONTROL`。
    let status = unsafe {
        GetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "GetSecurityInfo({}) failed: {status}",
            path.display()
        ));
    }
    let _sd_guard = LocalBuf(p_sd);
    // NULL DACL 上不可直接调用 SetEntriesInAclW(DENY, NULL)，否则会摧毁全部 ALLOW ACE。
    if p_dacl.is_null() {
        return Err(format!(
            "refusing to apply deny-write ACL to NULL DACL object {}",
            path.display()
        ));
    }

    if unsafe { dacl_has_write_deny_for_sid(p_dacl, sid) } {
        return Ok(false);
    }

    let mut sid_copy = sid.clone();
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: WRITE_DENY_MASK,
        grfAccessMode: DENY_ACCESS,
        grfInheritance: CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid_copy.as_mut_ptr() as *mut u16,
        },
    };
    let mut p_new_dacl: *mut ACL = std::ptr::null_mut();
    // SAFETY: `ea` 与 `p_dacl` 有效，`SetEntriesInAclW` 自动把 DENY 排在 ALLOW 之前。
    let status = unsafe { SetEntriesInAclW(1, &ea, p_dacl, &mut p_new_dacl) };
    if status != ERROR_SUCCESS || p_new_dacl.is_null() {
        return Err(format!(
            "SetEntriesInAclW(deny, {}) failed: {status}",
            path.display()
        ));
    }
    let _acl_guard = LocalBuf(p_new_dacl as *mut c_void);

    // SAFETY: `handle` 包含 `WRITE_DAC`。
    let status = unsafe {
        SetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            p_new_dacl,
            std::ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "SetSecurityInfo(deny, {}) failed: {status}",
            path.display()
        ));
    }
    Ok(true)
}

/// 撤销 `path` 上属于 `sid` 的所有显式 ACE（同时涵盖 ALLOW 与 DENY）。
pub(crate) fn revoke_sid_aces(path: &Path, sid: &AlignedSid) -> Result<(), String> {
    let wide = path_to_wide_null(path);
    let handle = match open_path_for_acl_code(&wide, READ_CONTROL | WRITE_DAC) {
        Ok(h) => h,
        Err((ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND, _)) => return Ok(()),
        Err((_, msg)) => {
            return Err(format!(
                "open {} for revoke ACL failed: {msg}",
                path.display()
            ));
        }
    };

    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `handle` 有效且包含 `READ_CONTROL`。
    let status = unsafe {
        GetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "GetSecurityInfo(revoke, {}) failed: {status}",
            path.display()
        ));
    }
    let _sd_guard = LocalBuf(p_sd);
    // NULL DACL 表示无限制访问；绝不可将其替换为空 ACL（全拒绝）。
    if p_dacl.is_null() {
        return Ok(());
    }

    let mut info = ACL_SIZE_INFORMATION {
        AceCount: 0,
        AclBytesInUse: 0,
        AclBytesFree: 0,
    };
    if unsafe {
        GetAclInformation(
            p_dacl,
            &mut info as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return Err(format!(
            "GetAclInformation(size, {}) failed: {}",
            path.display(),
            unsafe { GetLastError() }
        ));
    }

    let mut rev_info = ACL_REVISION_INFORMATION {
        AclRevision: ACL_REVISION,
    };
    if unsafe {
        GetAclInformation(
            p_dacl,
            &mut rev_info as *mut _ as *mut c_void,
            size_of::<ACL_REVISION_INFORMATION>() as u32,
            AclRevisionInformation,
        )
    } == 0
    {
        rev_info.AclRevision = ACL_REVISION;
    }
    let acl_revision = rev_info.AclRevision.max(ACL_REVISION);

    let target_psid = sid.as_ptr() as PSID;
    let min_sid_ace_size = size_of::<ACE_HEADER>() + size_of::<u32>() + 8;
    let mut kept_aces: Vec<(*const c_void, u32)> = Vec::with_capacity(info.AceCount as usize);
    let mut removed = 0usize;
    let mut new_bytes: usize = size_of::<ACL>();
    for idx in 0..info.AceCount {
        let mut p_ace: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(p_dacl, idx, &mut p_ace) } == 0 || p_ace.is_null() {
            return Err(format!(
                "GetAce(revoke, {}, idx={idx}) failed: {}",
                path.display(),
                unsafe { GetLastError() }
            ));
        }
        let header = unsafe { &*(p_ace as *const ACE_HEADER) };
        let is_inherited = (header.AceFlags as u32 & INHERITED_ACE) != 0;
        let is_target_explicit = !is_inherited
            && matches!(
                header.AceType,
                ACCESS_ALLOWED_ACE_TYPE | ACCESS_DENIED_ACE_TYPE
            )
            && usize::from(header.AceSize) >= min_sid_ace_size
            && {
                let ace_sid = unsafe {
                    (p_ace as *const u8).add(size_of::<ACE_HEADER>() + size_of::<u32>()) as PSID
                };
                unsafe { EqualSid(ace_sid, target_psid) != 0 }
            };
        if is_target_explicit {
            removed += 1;
            continue;
        }
        let ace_len = header.AceSize as u32;
        kept_aces.push((p_ace as *const c_void, ace_len));
        new_bytes = new_bytes.saturating_add(ace_len as usize);
    }

    if removed == 0 {
        return Ok(());
    }

    // 4 字节对齐并按 u32 缓冲分配，满足 `ACL` 结构体对齐要求。
    let word_count = new_bytes.div_ceil(size_of::<u32>()).max(2);
    let mut new_acl_buf = vec![0u32; word_count];
    let new_acl_ptr = new_acl_buf.as_mut_ptr() as *mut ACL;
    let new_acl_len = (word_count * size_of::<u32>()) as u32;
    // SAFETY: `new_acl_buf` 4 字节对齐且长度足够容纳 `ACL` 头部与所有保留 ACE。
    if unsafe { InitializeAcl(new_acl_ptr, new_acl_len, acl_revision) } == 0 {
        return Err(format!(
            "InitializeAcl(revoke, {}) failed: {}",
            path.display(),
            unsafe { GetLastError() }
        ));
    }
    for (ace_ptr, ace_len) in kept_aces {
        // SAFETY: `ace_ptr` 指向 `_sd_guard` 存活期间内的合法 ACE。
        if unsafe { AddAce(new_acl_ptr, acl_revision, u32::MAX, ace_ptr, ace_len) } == 0 {
            return Err(format!(
                "AddAce(revoke, {}) failed: {}",
                path.display(),
                unsafe { GetLastError() }
            ));
        }
    }

    let status = unsafe {
        SetSecurityInfo(
            handle.raw(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            new_acl_ptr,
            std::ptr::null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!(
            "SetSecurityInfo(revoke, {}) failed: {status}",
            path.display()
        ));
    }
    Ok(())
}

/// 尽力放行 `\\.\NUL` 设备给持久化能力 SID；若 `NULL DACL` 或 `Everyone` 已放行则不动全局设备。
pub(crate) fn allow_null_device(sid: &AlignedSid, world_sid: &AlignedSid) {
    let wide = to_wide_null(r"\\.\NUL");
    // SAFETY: 打开系统 NUL 设备句柄以调整其内核对象 DACL。
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            std::ptr::null_mut(),
        )
    };
    let Ok(handle) = OwnedHandle::new(raw) else {
        return;
    };
    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle.raw(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return;
    }
    let _sd_guard = LocalBuf(p_sd);
    // NULL DACL 或 `Everyone` 已具备读写权时绝不修改系统全局 `\Device\Null`。
    if p_dacl.is_null()
        || unsafe { dacl_has_write_allow_for_sid(p_dacl, world_sid) }
        || unsafe { dacl_has_write_allow_for_sid(p_dacl, sid) }
    {
        return;
    }

    let mut sid_copy = sid.clone();
    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_WRITE | FILE_GENERIC_EXECUTE,
        grfAccessMode: SET_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid_copy.as_mut_ptr() as *mut u16,
        },
    };
    let mut p_new_dacl: *mut ACL = std::ptr::null_mut();
    let status = unsafe { SetEntriesInAclW(1, &ea, p_dacl, &mut p_new_dacl) };
    if status != ERROR_SUCCESS || p_new_dacl.is_null() {
        return;
    }
    let _acl_guard = LocalBuf(p_new_dacl as *mut c_void);
    let _ = unsafe {
        SetSecurityInfo(
            handle.raw(),
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            p_new_dacl,
            std::ptr::null_mut(),
        )
    };
}

fn open_path_for_acl(wide: &[u16], access: u32) -> Result<OwnedHandle, String> {
    open_path_for_acl_code(wide, access).map_err(|(_, msg)| msg)
}

fn open_path_for_acl_code(wide: &[u16], access: u32) -> Result<OwnedHandle, (u32, String)> {
    // SAFETY: `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT` 统一打开目录/文件自身而非重解析目标。
    let raw = unsafe {
        CreateFileW(
            wide.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            std::ptr::null_mut(),
        )
    };
    let handle = OwnedHandle::new(raw).map_err(|_| {
        let code = unsafe { GetLastError() };
        (code, format!("os error {code}"))
    })?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(handle.raw(), &mut info) } == 0 {
        let code = unsafe { GetLastError() };
        return Err((code, format!("GetFileInformationByHandle failed: {code}")));
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err((
            0,
            "target is a symlink/reparse point; refusing ACL operation".to_string(),
        ));
    }
    Ok(handle)
}

fn handle_has_write_allow(
    handle: windows_sys::Win32::Foundation::HANDLE,
    sid: &AlignedSid,
) -> Result<bool, u32> {
    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let _sd_guard = LocalBuf(p_sd);
    Ok(p_dacl.is_null() || unsafe { dacl_has_write_allow_for_sid(p_dacl, sid) })
}

fn handle_has_write_deny(
    handle: windows_sys::Win32::Foundation::HANDLE,
    sid: &AlignedSid,
) -> Result<bool, u32> {
    let mut p_dacl: *mut ACL = std::ptr::null_mut();
    let mut p_sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut p_dacl,
            std::ptr::null_mut(),
            &mut p_sd,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(status);
    }
    let _sd_guard = LocalBuf(p_sd);
    Ok(unsafe { dacl_has_write_deny_for_sid(p_dacl, sid) })
}

unsafe fn dacl_has_write_allow_for_sid(p_dacl: *mut ACL, sid: &AlignedSid) -> bool {
    if p_dacl.is_null() {
        return false;
    }
    let mut info = ACL_SIZE_INFORMATION {
        AceCount: 0,
        AclBytesInUse: 0,
        AclBytesFree: 0,
    };
    if unsafe {
        GetAclInformation(
            p_dacl,
            &mut info as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return false;
    }
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };
    let target_psid = sid.as_ptr() as PSID;
    let min_sid_ace_size = size_of::<ACE_HEADER>() + size_of::<u32>() + 8;
    let mut allowed = false;
    for idx in 0..info.AceCount {
        let mut p_ace: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(p_dacl, idx, &mut p_ace) } == 0 || p_ace.is_null() {
            continue;
        }
        let header = unsafe { &*(p_ace as *const ACE_HEADER) };
        if (header.AceFlags as u32 & INHERIT_ONLY_ACE) != 0
            || usize::from(header.AceSize) < min_sid_ace_size
        {
            continue;
        }
        let ace_sid =
            unsafe { (p_ace as *const u8).add(size_of::<ACE_HEADER>() + size_of::<u32>()) as PSID };
        if unsafe { EqualSid(ace_sid, target_psid) } == 0 {
            continue;
        }
        if header.AceType == ACCESS_DENIED_ACE_TYPE {
            // 若该 SID 存在未清理的显式 DENY ACE，不得跳过 SetEntriesInAclW。
            return false;
        }
        if header.AceType == ACCESS_ALLOWED_ACE_TYPE {
            let ace = unsafe { &*(p_ace as *const ACCESS_ALLOWED_ACE) };
            let mut mapped = ace.Mask;
            unsafe {
                MapGenericMask(&mut mapped, &mapping);
            }
            if (mapped & WRITE_ALLOW_MASK) == WRITE_ALLOW_MASK && (mapped & FILE_DELETE_CHILD) == 0
            {
                allowed = true;
            }
        }
    }
    allowed
}

unsafe fn dacl_has_write_deny_for_sid(p_dacl: *mut ACL, sid: &AlignedSid) -> bool {
    if p_dacl.is_null() {
        return false;
    }
    let mut info = ACL_SIZE_INFORMATION {
        AceCount: 0,
        AclBytesInUse: 0,
        AclBytesFree: 0,
    };
    if unsafe {
        GetAclInformation(
            p_dacl,
            &mut info as *mut _ as *mut c_void,
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    } == 0
    {
        return false;
    }
    let mapping = GENERIC_MAPPING {
        GenericRead: FILE_GENERIC_READ,
        GenericWrite: FILE_GENERIC_WRITE,
        GenericExecute: FILE_GENERIC_EXECUTE,
        GenericAll: FILE_ALL_ACCESS,
    };
    let target_psid = sid.as_ptr() as PSID;
    let min_sid_ace_size = size_of::<ACE_HEADER>() + size_of::<u32>() + 8;
    for idx in 0..info.AceCount {
        let mut p_ace: *mut c_void = std::ptr::null_mut();
        if unsafe { GetAce(p_dacl, idx, &mut p_ace) } == 0 || p_ace.is_null() {
            continue;
        }
        let header = unsafe { &*(p_ace as *const ACE_HEADER) };
        if header.AceType != ACCESS_DENIED_ACE_TYPE
            || (header.AceFlags as u32 & INHERIT_ONLY_ACE) != 0
            || usize::from(header.AceSize) < min_sid_ace_size
        {
            continue;
        }
        let ace = unsafe { &*(p_ace as *const ACCESS_DENIED_ACE) };
        let ace_sid =
            unsafe { (p_ace as *const u8).add(size_of::<ACE_HEADER>() + size_of::<u32>()) as PSID };
        if unsafe { EqualSid(ace_sid, target_psid) } != 0 {
            let mut mapped = ace.Mask;
            unsafe {
                MapGenericMask(&mut mapped, &mapping);
            }
            if (mapped & FILE_WRITE_DATA) != 0 && (mapped & DELETE) != 0 {
                return true;
            }
        }
    }
    false
}
