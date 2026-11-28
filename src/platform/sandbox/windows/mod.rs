//! Windows 进程级沙箱后端（Restricted Token + Job Object + 自托管包装器）。
//!
//! 跨平台纯逻辑（`spec`、`env`、`sid`）在所有平台编译以保证单测覆盖；
//! Win32 令牌、NTFS DACL 与 Job Object 进程管控按 `#[cfg(target_os = "windows")]` 门控。

pub mod env;
pub mod sid;
pub mod spec;

#[cfg(target_os = "windows")]
mod acl;
#[cfg(target_os = "windows")]
mod process;
#[cfg(target_os = "windows")]
mod token;

#[cfg(test)]
mod tests;

#[cfg(target_os = "windows")]
use std::ffi::{OsStr, OsString};
#[cfg(target_os = "windows")]
use std::path::{Path, PathBuf};
#[cfg(target_os = "windows")]
use std::sync::{Arc, OnceLock};

#[cfg(target_os = "windows")]
pub(crate) use process::StopEventHandle;

#[cfg(target_os = "windows")]
use crate::platform::sandbox::{SandboxError, SandboxSpec, SandboxStopSignal, Wrapped};

#[cfg(target_os = "windows")]
static AVAILABLE: OnceLock<bool> = OnceLock::new();

/// 探测当前 Windows 主机是否支持创建受限令牌且用户状态路径可用（结果按进程生命周期缓存）。
#[cfg(target_os = "windows")]
pub(super) fn is_available() -> bool {
    *AVAILABLE.get_or_init(|| token::probe_token_creation() && sid::default_store_path().is_ok())
}

/// 将目标命令包装为 `lx-tui __windows-sandbox --spec-b64 ...`。
#[cfg(target_os = "windows")]
pub(super) fn wrap(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<Wrapped, SandboxError> {
    wrap_with_pty(spec, program, args, None)
}

/// 将目标命令包装为 Windows 沙箱包装器（可选由包装器自身托管 ConPTY）。
#[cfg(target_os = "windows")]
pub(super) fn wrap_with_pty(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
    pty: Option<(u16, u16)>,
) -> Result<Wrapped, SandboxError> {
    if !is_available() {
        return Err(SandboxError::Unavailable(
            "Windows restricted-token sandbox is unavailable on this host; switch to danger-full-access"
                .into(),
        ));
    }
    let mut request = spec::build_request(spec, program, args)?;
    let exe = resolve_wrapper_exe()?;
    let (stop_name, stop_handle) =
        process::StopEventHandle::create_named().map_err(SandboxError::Unavailable)?;
    request.stop_event = Some(stop_name);
    request.pty = pty;
    let encoded = spec::encode_wrapper_args(&request)?;
    Ok(Wrapped {
        program: exe,
        args: encoded.args,
        synthetic_targets: Vec::new(),
        spec_file: encoded.spec_file,
        stop_signal: Some(SandboxStopSignal::from_handle(Arc::new(stop_handle))),
    })
}

/// 定位包含 `__windows-sandbox` 入口的 `lx-tui.exe`：
/// - 生产环境直接使用 `current_exe()`；
/// - `cargo test` 下 `current_exe()` 位于 `target/.../deps/`（libtest 入口），查找同级 `../lx-tui.exe`；
///   找不到时报错而不静默回退到 libtest 测试可执行文件。
#[cfg(target_os = "windows")]
fn resolve_wrapper_exe() -> Result<PathBuf, SandboxError> {
    if let Some(override_exe) = std::env::var_os("LX_WINDOWS_SANDBOX_HELPER") {
        let path = PathBuf::from(override_exe);
        if path.is_file() {
            return Ok(path);
        }
    }
    let exe = std::env::current_exe().map_err(|error| {
        SandboxError::Unavailable(format!("cannot locate current executable: {error}"))
    })?;
    let in_cargo_deps = exe
        .parent()
        .and_then(|dir| dir.file_name())
        .is_some_and(|name| name.eq_ignore_ascii_case("deps"));
    if in_cargo_deps {
        if let Some(target_dir) = exe.parent().and_then(|dir| dir.parent()) {
            for candidate in ["lx-tui.exe", "lx.exe"] {
                let path = target_dir.join(candidate);
                if path.is_file() {
                    return Ok(path);
                }
            }
        }
        return Err(SandboxError::Unavailable(
            "lx-tui.exe sandbox helper binary not found next to cargo test deps; run `cargo build --bin lx-tui` or set LX_WINDOWS_SANDBOX_HELPER"
                .into(),
        ));
    }
    Ok(exe)
}

/// 隐藏子命令 `__windows-sandbox` 执行入口。
#[cfg(target_os = "windows")]
pub(super) fn run_wrapper(args: &[OsString]) -> i32 {
    match run_wrapper_inner(args) {
        Ok(code) => code,
        Err(message) => {
            let formatted = if message.starts_with(spec::LAUNCHER_ERROR_PREFIX) {
                message
            } else {
                format!("{} {message}", spec::LAUNCHER_ERROR_PREFIX)
            };
            // 包装器早于 tracing 初始化运行，且此诊断须通过 stderr / ConPTY 透传回父进程模型输出。
            if !write_conout_if_no_stderr(&formatted) {
                eprintln!("{formatted}");
            }
            1
        }
    }
}

#[cfg(target_os = "windows")]
fn write_conout_if_no_stderr(message: &str) -> bool {
    use std::io::Write;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};

    let h = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if !h.is_null() && h != INVALID_HANDLE_VALUE {
        return false;
    }
    if let Ok(mut conout) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
        let _ = writeln!(conout, "{message}\r");
        let _ = conout.flush();
        return true;
    }
    false
}

#[cfg(target_os = "windows")]
fn run_wrapper_inner(args: &[OsString]) -> Result<i32, String> {
    let request = spec::decode_wrapper_args(args)?;
    let store_path = sid::default_store_path()?;
    let sandbox_dir = sid::default_sandbox_dir()?;
    let mut cleanup = acl::AclCleanupGuard::default();

    // (root_path, sid_bytes, is_ephemeral)
    let mut active_roots: Vec<(PathBuf, sid::AlignedSid, bool)> = Vec::new();
    let mut capability_sids: Vec<(sid::AlignedSid, bool)> = Vec::new();

    // 为保证并发安全：若某持久化写根命中本次临时 read carveout，该根本次改用一次性随机 SID，
    // 绝不在共享持久化能力 SID 上挂载临时 DENY ACE。
    let mut persistent_roots_needing_shared_sid = Vec::new();
    let mut roots_forced_ephemeral = Vec::new();
    for root in &request.persistent_writable_roots {
        if !root.exists() {
            continue;
        }
        acl::ensure_not_reparse_point(root)?;
        let touched_by_ephemeral_ro = request
            .ephemeral_read_only_paths
            .iter()
            .any(|ro| is_within_root(ro, root));
        if touched_by_ephemeral_ro {
            roots_forced_ephemeral.push(root.clone());
        } else {
            persistent_roots_needing_shared_sid.push(root.clone());
        }
    }

    let readonly_sid_str = sid::with_store_lock(&store_path, || {
        let mut store = sid::CapSidStore::load_or_init(&store_path)?;
        for root in &persistent_roots_needing_shared_sid {
            let sid_str = store.sid_for_root(root);
            let sid_bytes = sid::sid_string_to_bytes(&sid_str)?;
            acl::ensure_allow_write_ace(root, &sid_bytes)?;
            active_roots.push((root.clone(), sid_bytes.clone(), false));
            capability_sids.push((sid_bytes, false));
        }
        store.save_if_dirty(&store_path)?;
        Ok(store.readonly.clone())
    })?;

    for root in roots_forced_ephemeral
        .iter()
        .chain(request.ephemeral_writable_roots.iter())
    {
        if !root.exists() {
            continue;
        }
        acl::ensure_not_reparse_point(root)?;
        let sid_str = sid::generate_ephemeral_sid()?;
        let sid_bytes = sid::sid_string_to_bytes(&sid_str)?;
        let added = acl::ensure_allow_write_ace(root, &sid_bytes)?;
        if added {
            cleanup.record_revoke(root.clone(), sid_bytes.clone());
        }
        active_roots.push((root.clone(), sid_bytes.clone(), true));
        capability_sids.push((sid_bytes, true));
    }

    if capability_sids.is_empty() {
        // `read-only` 模式（或所有写根均不存在）：仅挂只读能力 SID，零写权限。
        let readonly_bytes = sid::sid_string_to_bytes(&readonly_sid_str)?;
        capability_sids.push((readonly_bytes, false));
    } else {
        // 自动保护 `<user_data_root>/sandbox`（含 `win_caps.json` 与私有 `specs/`）不被写根放行。
        let mut persistent_ro = request.persistent_read_only_paths.clone();
        if active_roots
            .iter()
            .any(|(root, _, _)| is_within_root(&sandbox_dir, root))
        {
            persistent_ro.push(sandbox_dir);
        }
        apply_read_only_carveouts(&active_roots, &persistent_ro, false, &mut cleanup)?;
        apply_read_only_carveouts(
            &active_roots,
            &request.ephemeral_read_only_paths,
            true,
            &mut cleanup,
        )?;
    }

    let world_sid = token::world_sid_bytes()?;
    for (cap_sid, is_ephemeral) in &capability_sids {
        if !is_ephemeral {
            acl::allow_null_device(cap_sid, &world_sid);
        }
    }

    let raw_caps: Vec<sid::AlignedSid> = capability_sids.into_iter().map(|(s, _)| s).collect();
    let restricted_token = token::create_restricted_token(&raw_caps)?;
    let child_env = env::build_child_env_os(std::env::vars_os(), request.network_access);
    let env_block = env::encode_utf16_env_block(&child_env);
    let exit_code = process::spawn_and_wait(&restricted_token, &request, &env_block)?;
    drop(cleanup);
    Ok(exit_code)
}

#[cfg(target_os = "windows")]
fn canonical_temp_keys() -> Vec<String> {
    let mut keys = Vec::new();
    let mut push_temp = |path: PathBuf| {
        let resolved = std::fs::canonicalize(&path).unwrap_or(path);
        let key = spec::path_identity_key(&resolved);
        if !keys.contains(&key) {
            keys.push(key);
        }
    };
    push_temp(std::env::temp_dir());
    for var in ["TEMP", "TMP"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(val);
            if p.is_absolute() {
                push_temp(p);
            }
        }
    }
    keys
}

#[cfg(target_os = "windows")]
fn apply_read_only_carveouts(
    active_roots: &[(PathBuf, sid::AlignedSid, bool)],
    read_only_paths: &[PathBuf],
    path_is_ephemeral: bool,
    cleanup: &mut acl::AclCleanupGuard,
) -> Result<(), String> {
    let temp_keys = canonical_temp_keys();
    for ro_path in read_only_paths {
        let matching: Vec<&(PathBuf, sid::AlignedSid, bool)> = active_roots
            .iter()
            .filter(|(root, _, _)| is_within_root(ro_path, root))
            .collect();
        if matching.is_empty() {
            continue;
        }
        let target = match std::fs::symlink_metadata(ro_path) {
            Ok(_) => {
                acl::ensure_not_reparse_point(ro_path)?;
                ro_path.clone()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // 系统临时目录下的自动 `.git` 不创建占位文件，避免污染共享 `%TEMP%`。
                if is_temp_auto_git(ro_path, &temp_keys) {
                    continue;
                }
                let Some(placeholder) = create_missing_placeholder(ro_path, cleanup)? else {
                    continue;
                };
                placeholder
            }
            Err(error) => {
                return Err(format!(
                    "inspect read-only carveout {}: {error}",
                    ro_path.display()
                ));
            }
        };

        for (_, sid_bytes, root_is_ephemeral) in matching {
            let added = acl::ensure_deny_write_ace(&target, sid_bytes)?;
            if added && (path_is_ephemeral || *root_is_ephemeral) {
                cleanup.record_revoke(target.clone(), sid_bytes.clone());
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_within_root(path: &Path, root: &Path) -> bool {
    let p = spec::path_identity_key(path);
    let r = spec::path_identity_key(root);
    if p == r {
        return true;
    }
    if r.ends_with('\\') {
        return p.starts_with(&r);
    }
    let Some(rest) = p.strip_prefix(&r) else {
        return false;
    };
    rest.starts_with('\\')
}

#[cfg(target_os = "windows")]
fn is_temp_auto_git(path: &Path, temp_keys: &[String]) -> bool {
    let is_git = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(".git"));
    if !is_git {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let resolved_parent = std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    let parent_key = spec::path_identity_key(&resolved_parent);
    temp_keys.iter().any(|k| k == &parent_key)
}

#[cfg(target_os = "windows")]
fn create_missing_placeholder(
    path: &Path,
    cleanup: &mut acl::AclCleanupGuard,
) -> Result<Option<PathBuf>, String> {
    use sha2::{Digest, Sha256};

    // 找第一个尚不存在的祖先分量，在父目录为真实目录时创建 0 字节占位并禁止写/删。
    let mut current = path.to_path_buf();
    let mut first_missing: Option<PathBuf> = None;
    loop {
        match std::fs::symlink_metadata(&current) {
            Ok(_) => {
                acl::ensure_not_reparse_point(&current)?;
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                first_missing = Some(current.clone());
                let Some(parent) = current.parent() else {
                    break;
                };
                if parent == current {
                    break;
                }
                current = parent.to_path_buf();
            }
            Err(error) => {
                return Err(format!(
                    "inspect missing placeholder ancestor {}: {error}",
                    current.display()
                ));
            }
        }
    }
    let Some(target) = first_missing else {
        return Ok(None);
    };
    // 只有父目录是真实存在目录（非文件、非重解析点）时才可创建占位。
    let Some(parent) = target.parent() else {
        return Ok(None);
    };
    let Ok(parent_meta) = std::fs::symlink_metadata(parent) else {
        return Ok(None);
    };
    if !parent_meta.is_dir() {
        return Ok(None);
    }
    acl::ensure_not_reparse_point(parent)?;

    let lock_dir = sid::default_placeholders_lock_dir()?;
    std::fs::create_dir_all(&lock_dir).map_err(|error| {
        format!(
            "create placeholder lock dir {}: {error}",
            lock_dir.display()
        )
    })?;
    let mut hasher = Sha256::new();
    hasher.update(spec::path_identity_key(&target).as_bytes());
    let hash_hex: String = hasher
        .finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect();
    let lock_path = lock_dir.join(format!("{hash_hex}.lock"));
    let shared_lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|error| format!("open placeholder lock {}: {error}", lock_path.display()))?;
    shared_lock
        .lock_shared()
        .map_err(|error| format!("lock placeholder {}: {error}", lock_path.display()))?;

    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(_) => {
            cleanup.record_placeholder(target.clone(), lock_path, shared_lock);
            Ok(Some(target))
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            acl::ensure_not_reparse_point(&target)?;
            // 并发进程刚抢先创建了占位文件：同样持有共享锁并登记协调清理，确保先退出者不会提前删空保护。
            if let Ok(meta) = std::fs::symlink_metadata(&target)
                && meta.is_file()
                && meta.len() == 0
            {
                cleanup.record_placeholder(target.clone(), lock_path, shared_lock);
            } else {
                let _ = shared_lock.unlock();
            }
            Ok(Some(target))
        }
        Err(error) => {
            let _ = shared_lock.unlock();
            Err(format!(
                "create read-only placeholder {}: {error}",
                target.display()
            ))
        }
    }
}
