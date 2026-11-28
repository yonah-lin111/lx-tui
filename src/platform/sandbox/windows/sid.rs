//! Windows 沙箱能力 SID 派生、持久化存储与二进制 SID 编解码。
//!
//! - 持久化能力 SID 存于 `<user_data_root>/sandbox/win_caps.json`：按写根确定性复用，
//!   避免大型仓库每次执行都重新触发 NTFS ACL 继承传播；
//! - `additional_permissions` 临时写根使用一次性随机 SID，退出时由 RAII 立即回收。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::spec::path_identity_key;

/// 能力 SID 映射文件名（存于 `<user_data_root>/sandbox/`）。
const CAPS_FILE_NAME: &str = "win_caps.json";
const CAPS_LOCK_FILE_NAME: &str = "win_caps.lock";

/// 4 字节对齐的 Win32 二进制 `SID` 缓冲，满足 ARM64 / 严格对齐架构下 `PSID` 的 `DWORD` 对齐要求。
#[cfg(target_os = "windows")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AlignedSid {
    words: Vec<u32>,
    byte_len: usize,
}

#[cfg(target_os = "windows")]
impl AlignedSid {
    pub(crate) fn from_byte_len(byte_len: usize) -> Self {
        let word_len = byte_len.div_ceil(std::mem::size_of::<u32>()).max(1);
        Self {
            words: vec![0u32; word_len],
            byte_len,
        }
    }

    pub(crate) fn as_mut_ptr(&mut self) -> *mut std::ffi::c_void {
        self.words.as_mut_ptr() as *mut std::ffi::c_void
    }

    pub(crate) fn as_ptr(&self) -> *const std::ffi::c_void {
        self.words.as_ptr() as *const std::ffi::c_void
    }

    pub(crate) fn truncate(&mut self, byte_len: usize) {
        self.byte_len = byte_len.min(self.words.len() * std::mem::size_of::<u32>());
    }
}

/// 持久化能力 SID 存储（只读模式 + 按写根隔离的能力 SID）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapSidStore {
    /// `read-only` 模式专用能力 SID（无任何写根 ACE）。
    pub readonly: String,
    /// 基线可写根 → 专属能力 SID（键为大小写归一化且去 `\\?\` 前缀的路径）。
    #[serde(default)]
    pub roots: BTreeMap<String, String>,
    #[serde(skip)]
    dirty: bool,
}

impl CapSidStore {
    /// 加载或初始化能力 SID 存储；缺失或内容损坏时重建，IO 错误直接返回 Err 避免静默丢状态。
    pub fn load_or_init(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => {
                if let Ok(parsed) = serde_json::from_slice::<Self>(&bytes)
                    && is_valid_synthetic_sid(&parsed.readonly)
                {
                    return Ok(parsed);
                }
                Ok(Self {
                    readonly: derive_deterministic_sid(b"readonly"),
                    roots: BTreeMap::new(),
                    dirty: true,
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                readonly: derive_deterministic_sid(b"readonly"),
                roots: BTreeMap::new(),
                dirty: true,
            }),
            Err(error) => Err(format!("read cap sid store {}: {error}", path.display())),
        }
    }

    /// 获取或创建某个基线写根对应的持久化能力 SID。
    pub fn sid_for_root(&mut self, root: &Path) -> String {
        let key = path_identity_key(root);
        if let Some(existing) = self.roots.get(&key)
            && is_valid_synthetic_sid(existing)
        {
            return existing.clone();
        }
        let sid = derive_deterministic_sid(key.as_bytes());
        self.roots.insert(key, sid.clone());
        self.dirty = true;
        sid
    }

    /// 仅在发生变更时原子写回磁盘（带序号临时文件 + 重试 rename，绝不做非原子截断覆盖）。
    pub fn save_if_dirty(&mut self, path: &Path) -> Result<(), String> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

        if !self.dirty {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                format!("create sandbox state dir {}: {error}", parent.display())
            })?;
        }
        let json = serde_json::to_vec_pretty(self)
            .map_err(|error| format!("serialize cap sid store: {error}"))?;
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("json.tmp.{}.{seq}", std::process::id()));
        std::fs::write(&tmp, &json)
            .map_err(|error| format!("write temp cap sid store {}: {error}", tmp.display()))?;

        let mut last_err = None;
        for attempt in 0..5 {
            match std::fs::rename(&tmp, path) {
                Ok(()) => {
                    self.dirty = false;
                    return Ok(());
                }
                Err(error) => {
                    last_err = Some(error);
                    if attempt < 4 {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&tmp);
        Err(format!(
            "persist cap sid store {}: {}",
            path.display(),
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unknown error".into())
        ))
    }
}

/// 在跨进程独占锁下执行 `win_caps.json` 的读取与写回，防止并行子进程互相覆盖。
pub fn with_store_lock<T>(
    store_path: &Path,
    body: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let dir = store_path
        .parent()
        .ok_or_else(|| "invalid cap sid store path".to_string())?;
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("create sandbox state dir {}: {error}", dir.display()))?;
    let lock_path = dir.join(CAPS_LOCK_FILE_NAME);
    let lock_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("open cap store lock {}: {error}", lock_path.display()))?;
    lock_file
        .lock()
        .map_err(|error| format!("lock cap store {}: {error}", lock_path.display()))?;
    let result = body();
    let _ = lock_file.unlock();
    result
}

/// 解析 `<user_data_root>/sandbox`。
pub fn default_sandbox_dir() -> Result<PathBuf, String> {
    let root = crate::config::user_data_root()
        .map_err(|error| format!("resolve user data root: {error}"))?;
    Ok(root.join("sandbox"))
}

/// 解析默认能力 SID 持久化文件路径：`<user_data_root>/sandbox/win_caps.json`。
pub fn default_store_path() -> Result<PathBuf, String> {
    Ok(default_sandbox_dir()?.join(CAPS_FILE_NAME))
}

/// 解析私有规格文件目录：`<user_data_root>/sandbox/specs`。
pub fn default_specs_dir() -> Result<PathBuf, String> {
    Ok(default_sandbox_dir()?.join("specs"))
}

/// 解析缺失占位协调锁目录：`<user_data_root>/sandbox/placeholders`。
pub fn default_placeholders_lock_dir() -> Result<PathBuf, String> {
    Ok(default_sandbox_dir()?.join("placeholders"))
}

/// 基于 SHA-256 派生确定性合成 SID：`S-1-5-21-<a>-<b>-<c>-<d>`。
pub fn derive_deterministic_sid(seed: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"lx-win-sandbox-cap-v1:");
    hasher.update(seed);
    let digest = hasher.finalize();
    format_sid_from_16_bytes(&digest[..16])
}

/// 使用加密安全随机源生成一次性临时能力 SID（供 `additional_permissions` 临时写根使用）。
pub fn generate_ephemeral_sid() -> Result<String, String> {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes)
        .map_err(|_| "failed to generate random bytes for ephemeral capability SID".to_string())?;
    Ok(format_sid_from_16_bytes(&bytes))
}

/// 校验字符串是否为本模块格式的 `S-1-5-21-<a>-<b>-<c>-<d>` SID。
pub fn is_valid_synthetic_sid(sid: &str) -> bool {
    let Some(rest) = sid.strip_prefix("S-1-5-21-") else {
        return false;
    };
    let mut parts = rest.split('-');
    let mut count = 0usize;
    for part in &mut parts {
        if part.is_empty() || part.parse::<u32>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn format_sid_from_16_bytes(bytes: &[u8]) -> String {
    let a = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let b = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let c = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let d = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
    format!("S-1-5-21-{a}-{b}-{c}-{d}")
}

/// 将 UTF-8 字符串编码为 NUL 终止 UTF-16 缓冲（供 Win32 `*W` API 使用）。
#[cfg(target_os = "windows")]
pub(crate) fn to_wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 将 `Path` 编码为 NUL 终止 UTF-16 缓冲。
#[cfg(target_os = "windows")]
pub(crate) fn path_to_wide_null(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 将 `S-1-5-21-...` 文本 SID 转换为 4 字节对齐的自持有 Win32 二进制 `SID` 缓冲。
#[cfg(target_os = "windows")]
pub(crate) fn sid_string_to_bytes(sid_str: &str) -> Result<AlignedSid, String> {
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{GetLastError, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertStringSidToSidW;
    use windows_sys::Win32::Security::{CopySid, GetLengthSid, IsValidSid, PSID};

    let wide = to_wide_null(sid_str);
    let mut raw_psid: PSID = std::ptr::null_mut();
    // SAFETY: `wide` 是 NUL 终止 UTF-16，`raw_psid` 由系统通过 LocalAlloc 分配并在下方释放。
    let ok = unsafe { ConvertStringSidToSidW(wide.as_ptr(), &mut raw_psid) };
    if ok == 0 || raw_psid.is_null() {
        let code = unsafe { GetLastError() };
        return Err(format!("ConvertStringSidToSidW({sid_str}) failed: {code}"));
    }
    let result = (|| -> Result<AlignedSid, String> {
        // SAFETY: `raw_psid` 刚由 `ConvertStringSidToSidW` 成功返回。
        if unsafe { IsValidSid(raw_psid) } == 0 {
            return Err(format!("converted SID is invalid: {sid_str}"));
        }
        let len = unsafe { GetLengthSid(raw_psid) } as usize;
        if len == 0 || len > 68 {
            return Err(format!("unexpected SID byte length {len} for {sid_str}"));
        }
        let mut buf = AlignedSid::from_byte_len(len);
        let copied = unsafe { CopySid(len as u32, buf.as_mut_ptr(), raw_psid) };
        if copied == 0 {
            let code = unsafe { GetLastError() };
            return Err(format!("CopySid({sid_str}) failed: {code}"));
        }
        Ok(buf)
    })();
    // SAFETY: `raw_psid` 来自 `ConvertStringSidToSidW`，文档要求用 `LocalFree` 释放。
    unsafe {
        LocalFree(raw_psid as *mut c_void);
    }
    result
}
