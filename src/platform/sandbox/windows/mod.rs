//! Windows 进程级沙箱后端（Restricted Token + Job Object + 自托管包装器）。
//!
//! 跨平台纯逻辑（`spec`、`env`）在所有平台编译以保证单测覆盖；Win32 令牌、ACL 与进程
//! 管控实现按 `#[cfg(target_os = "windows")]` 门控。

pub mod env;
pub mod spec;

#[cfg(test)]
mod tests;

#[cfg(target_os = "windows")]
use std::ffi::{OsStr, OsString};

#[cfg(target_os = "windows")]
use crate::platform::sandbox::{SandboxError, SandboxSpec, Wrapped};

/// 当前 Windows 主机是否可启用受限令牌进程沙箱（Task 2 接入真实能力探测）。
#[cfg(target_os = "windows")]
pub(super) fn is_available() -> bool {
    false
}

/// 将目标命令包装为 `lx-tui __windows-sandbox --spec-b64 ...`（Task 2 接入完整实现）。
#[cfg(target_os = "windows")]
pub(super) fn wrap(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<Wrapped, SandboxError> {
    let request = spec::build_request(spec, program, args)?;
    let exe = std::env::current_exe().map_err(|error| {
        SandboxError::Unavailable(format!("cannot locate current executable: {error}"))
    })?;
    let wrapper_args = spec::encode_wrapper_args(&request)?;
    Ok(Wrapped {
        program: exe,
        args: wrapper_args,
        synthetic_targets: Vec::new(),
    })
}

/// 隐藏子命令 `__windows-sandbox` 执行入口（Task 2 替换为受限令牌 + Job Object 启动）。
#[cfg(target_os = "windows")]
pub(super) fn run_wrapper(args: &[OsString]) -> i32 {
    match spec::decode_wrapper_args(args) {
        Ok(_) => {
            eprintln!(
                "{} restricted-token runtime not wired yet",
                spec::LAUNCHER_ERROR_PREFIX
            );
            1
        }
        Err(message) => {
            eprintln!("{message}");
            1
        }
    }
}
