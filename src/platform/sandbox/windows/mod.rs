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
use std::sync::OnceLock;

#[cfg(target_os = "windows")]
use crate::platform::sandbox::{SandboxError, SandboxSpec, Wrapped};

#[cfg(target_os = "windows")]
static AVAILABLE: OnceLock<bool> = OnceLock::new();

/// 探测当前 Windows 主机是否支持创建受限令牌（结果按进程生命周期缓存）。
#[cfg(target_os = "windows")]
pub(super) fn is_available() -> bool {
    *AVAILABLE.get_or_init(token::probe_token_creation)
}

/// 将目标命令包装为 `lx-tui __windows-sandbox --spec-b64 ...`。
#[cfg(target_os = "windows")]
pub(super) fn wrap(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<Wrapped, SandboxError> {
    if !is_available() {
        return Err(SandboxError::Unavailable(
            "Windows restricted-token sandbox is unavailable on this host; switch to danger-full-access"
                .into(),
        ));
    }
    let request = spec::build_request(spec, program, args)?;
    let exe = resolve_wrapper_exe()?;
    let wrapper_args = spec::encode_wrapper_args(&request)?;
    Ok(Wrapped {
        program: exe,
        args: wrapper_args,
        synthetic_targets: Vec::new(),
    })
}

/// 定位包含 `__windows-sandbox` 入口的 `lx-tui.exe`：
/// - 生产环境直接使用 `current_exe()`；
/// - `cargo test` 下 `current_exe()` 位于 `target/.../deps/`（libtest 入口），自动回退到同级 `../lx-tui.exe`。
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
    if in_cargo_deps && let Some(target_dir) = exe.parent().and_then(|dir| dir.parent()) {
        for candidate in ["lx-tui.exe", "lx.exe"] {
            let path = target_dir.join(candidate);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    Ok(exe)
}

/// 隐藏子命令 `__windows-sandbox` 执行入口。
#[cfg(target_os = "windows")]
pub(super) fn run_wrapper(args: &[OsString]) -> i32 {
    match run_wrapper_inner(args) {
        Ok(code) => code,
        Err(message) => {
            if message.starts_with(spec::LAUNCHER_ERROR_PREFIX) {
                eprintln!("{message}");
            } else {
                eprintln!("{} {message}", spec::LAUNCHER_ERROR_PREFIX);
            }
            1
        }
    }
}

#[cfg(target_os = "windows")]
fn run_wrapper_inner(args: &[OsString]) -> Result<i32, String> {
    let request = spec::decode_wrapper_args(args)?;
    let store_path = sid::default_store_path()?;
    let mut store = sid::CapSidStore::load_or_init(&store_path);
    let mut cleanup = acl::AclCleanupGuard::default();

    // (root_path, sid_bytes, is_ephemeral)
    let mut active_roots: Vec<(PathBuf, Vec<u8>, bool)> = Vec::new();
    let mut capability_sids: Vec<Vec<u8>> = Vec::new();

    for root in &request.persistent_writable_roots {
        if !root.exists() {
            continue;
        }
        let sid_str = store.sid_for_root(root);
        let sid_bytes = sid::sid_string_to_bytes(&sid_str)?;
        acl::ensure_allow_write_ace(root, &sid_bytes)?;
        active_roots.push((root.clone(), sid_bytes.clone(), false));
        capability_sids.push(sid_bytes);
    }
    // 持久化新分配的基线写根 SID（只读路径不变时不写盘）。
    store.save_if_dirty(&store_path)?;

    for root in &request.ephemeral_writable_roots {
        if !root.exists() {
            continue;
        }
        let sid_str = sid::generate_ephemeral_sid()?;
        let sid_bytes = sid::sid_string_to_bytes(&sid_str)?;
        let added = acl::ensure_allow_write_ace(root, &sid_bytes)?;
        if added {
            cleanup.record_revoke(root.clone(), sid_bytes.clone());
        }
        active_roots.push((root.clone(), sid_bytes.clone(), true));
        capability_sids.push(sid_bytes);
    }

    if capability_sids.is_empty() {
        // `read-only` 模式（或所有写根均不存在）：仅挂只读能力 SID，零写权限。
        let readonly_bytes = sid::sid_string_to_bytes(&store.readonly)?;
        capability_sids.push(readonly_bytes);
    } else {
        apply_read_only_carveouts(
            &active_roots,
            &request.persistent_read_only_paths,
            false,
            &mut cleanup,
        )?;
        apply_read_only_carveouts(
            &active_roots,
            &request.ephemeral_read_only_paths,
            true,
            &mut cleanup,
        )?;
    }

    for cap_sid in &capability_sids {
        acl::allow_null_device(cap_sid);
    }

    let restricted_token = token::create_restricted_token(&capability_sids)?;
    let child_env = env::build_child_env(std::env::vars(), request.network_access);
    let env_block = env::encode_utf16_env_block(&child_env);
    let exit_code = process::spawn_and_wait(&restricted_token, &request, &env_block)?;
    drop(cleanup);
    Ok(exit_code)
}

#[cfg(target_os = "windows")]
fn apply_read_only_carveouts(
    active_roots: &[(PathBuf, Vec<u8>, bool)],
    read_only_paths: &[PathBuf],
    path_is_ephemeral: bool,
    cleanup: &mut acl::AclCleanupGuard,
) -> Result<(), String> {
    let temp_key = spec::path_identity_key(&std::env::temp_dir());
    for ro_path in read_only_paths {
        let matching: Vec<&(PathBuf, Vec<u8>, bool)> = active_roots
            .iter()
            .filter(|(root, _, _)| is_within_root(ro_path, root))
            .collect();
        if matching.is_empty() {
            continue;
        }
        let target = if ro_path.exists() {
            ro_path.clone()
        } else {
            // 系统临时目录下的自动 `.git` 不创建占位文件，避免污染共享 `%TEMP%`。
            if is_temp_auto_git(ro_path, &temp_key) {
                continue;
            }
            let Some(placeholder) = create_missing_placeholder(ro_path)? else {
                continue;
            };
            cleanup.record_placeholder(placeholder.clone());
            placeholder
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
    let r_trimmed = r.trim_end_matches(['\\', '/']);
    if p == r_trimmed || p == r {
        return true;
    }
    let Some(rest) = p.strip_prefix(r_trimmed) else {
        return false;
    };
    rest.starts_with('\\') || rest.starts_with('/')
}

#[cfg(target_os = "windows")]
fn is_temp_auto_git(path: &Path, temp_key: &str) -> bool {
    let is_git = path
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(".git"));
    if !is_git {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let parent_key = spec::path_identity_key(parent);
    parent_key.trim_end_matches(['\\', '/']) == temp_key.trim_end_matches(['\\', '/'])
}

#[cfg(target_os = "windows")]
fn create_missing_placeholder(path: &Path) -> Result<Option<PathBuf>, String> {
    // 找第一个尚不存在的祖先分量，在父目录已存在时创建 0 字节占位并禁止写/删。
    let mut current = path.to_path_buf();
    let mut first_missing: Option<PathBuf> = None;
    while !current.exists() {
        first_missing = Some(current.clone());
        let Some(parent) = current.parent() else {
            break;
        };
        if parent == current {
            break;
        }
        current = parent.to_path_buf();
    }
    let Some(target) = first_missing else {
        return Ok(None);
    };
    if target.parent().is_none_or(|parent| !parent.exists()) {
        return Ok(None);
    }
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
    {
        Ok(_) => Ok(Some(target)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(error) => Err(format!(
            "create read-only placeholder {}: {error}",
            target.display()
        )),
    }
}
