//! 平台沙箱后端与共享根解析。OS 专属实现按 `#[cfg]` 门控在本模块内。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub mod glob;
pub mod roots;
pub mod windows;

#[cfg(target_os = "linux")]
pub mod bwrap;
#[cfg(target_os = "macos")]
pub mod seatbelt;

/// 包装一次命令所需的沙箱规格。
#[derive(Debug, Clone, Copy)]
pub struct SandboxSpec<'a> {
    /// 命令工作目录（已解析为绝对路径）。
    pub cwd: &'a Path,
    /// 可写根（已规范化）。
    pub writable_roots: &'a [PathBuf],
    /// 本次提权临时追加的可写根（子集，用于 Windows 退出后回收一次性 SID 的 ACE）。
    pub ephemeral_writable_roots: &'a [PathBuf],
    /// 写根内的只读保护路径（`.git` 等 + `read` carveout）。
    pub read_only_paths: &'a [PathBuf],
    /// 本次提权临时追加的只读 carveout（子集，用于 Windows 退出后回收新增拒绝写 ACE）。
    pub ephemeral_read_only_paths: &'a [PathBuf],
    /// 显式拒绝的字面路径（读写都禁止）。
    pub deny_paths: &'a [PathBuf],
    /// 显式拒绝的 glob（读写都禁止）。
    pub deny_globs: &'a [String],
    /// glob 扫描深度上限。
    pub glob_scan_max_depth: usize,
    /// 是否允许网络。
    pub network_access: bool,
}

/// 沙箱进程优雅停止信号（Windows 触发命名 Win32 Event 使包装器终止 Job 并执行 RAII ACL 清理；其他平台为 no-op）。
#[derive(Debug, Clone)]
pub struct SandboxStopSignal {
    #[cfg(target_os = "windows")]
    inner: std::sync::Arc<windows::StopEventHandle>,
}

impl SandboxStopSignal {
    #[cfg(target_os = "windows")]
    pub(crate) fn from_handle(inner: std::sync::Arc<windows::StopEventHandle>) -> Self {
        Self { inner }
    }

    /// 发出优雅停止信号；非 Windows 平台为空操作。
    pub fn trigger(&self) {
        #[cfg(target_os = "windows")]
        self.inner.trigger();
    }
}

/// 包装后的程序与参数。
#[derive(Debug, Clone)]
pub struct Wrapped {
    /// 实际启动的程序（`sandbox-exec` / `bwrap` / `lx-tui`）。
    pub program: PathBuf,
    /// 完整参数（含原程序与参数）。
    pub args: Vec<OsString>,
    /// `bwrap` 为不存在挂载目标占位的空文件路径；子进程退出后按需清理。
    pub synthetic_targets: Vec<PathBuf>,
    /// Windows 超长规格回退临时文件路径；spawn 失败时由父进程清理。
    pub spec_file: Option<PathBuf>,
    /// 进程停止前的优雅终止信号（Windows 包装器据此回收临时 ACL 与占位文件）。
    pub stop_signal: Option<SandboxStopSignal>,
}

/// 沙箱包装失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    /// 平台后端不可用（缺失二进制或无法创建 namespace）。
    Unavailable(String),
    /// 规格非法（相对路径、控制字符等）。
    Invalid(String),
}

impl std::fmt::Display for SandboxError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(message) => write!(formatter, "sandbox unavailable: {message}"),
            Self::Invalid(message) => write!(formatter, "invalid sandbox spec: {message}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Windows 沙箱 PTY 模式改由包装器内部创建 ConPTY，外层通过管道读写与优雅停止信号控制。
pub const PTY_USES_WRAPPER_PIPES: bool = cfg!(target_os = "windows");

/// 按平台包装 PTY 命令；Windows 交给包装器自身创建 ConPTY，Unix 与 [`wrap`] 一致。
pub fn wrap_pty(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
    cols: u16,
    rows: u16,
) -> Result<Wrapped, SandboxError> {
    #[cfg(target_os = "windows")]
    {
        windows::wrap_with_pty(spec, program, args, Some((cols, rows)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (cols, rows);
        wrap(spec, program, args)
    }
}

/// 按平台包装命令；不支持的平台返回 `Unavailable`（调用方 fail-closed）。
pub fn wrap(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<Wrapped, SandboxError> {
    #[cfg(target_os = "macos")]
    {
        seatbelt::wrap(spec, program, args)
    }
    #[cfg(target_os = "linux")]
    {
        bwrap::wrap(spec, program, args)
    }
    #[cfg(target_os = "windows")]
    {
        windows::wrap(spec, program, args)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = (spec, program, args);
        Err(SandboxError::Unavailable(
            "process sandbox is not implemented on this platform".into(),
        ))
    }
}

/// 进程启动最早期检查是否以内部沙箱包装子命令（`__windows-sandbox`）启动。
///
/// 命中时直接执行并返回子进程退出码，完全跳过 TUI/DB/配置与 git worktree 探测。
pub fn maybe_run_internal_sandbox_helper() -> Option<i32> {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args.get(1).and_then(|arg| arg.to_str()) != Some(windows::spec::WINDOWS_SANDBOX_SUBCOMMAND) {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        Some(windows::run_wrapper(&args[2..]))
    }
    #[cfg(not(target_os = "windows"))]
    {
        // `__windows-sandbox` 仅用于 Windows；此分支早于 tracing 初始化且错误须直接透传给模型输出。
        eprintln!(
            "{} helper subcommand is only supported on Windows",
            windows::spec::LAUNCHER_ERROR_PREFIX
        );
        Some(1)
    }
}

/// 当前平台的沙箱能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SandboxSupport {
    /// macOS seatbelt。
    Seatbelt,
    /// Linux bubblewrap。
    Bubblewrap,
    /// Windows 受限令牌 + Job Object（文件系统与进程树隔离，网络为代理级尽力阻断）。
    RestrictedToken,
    /// 仅内置文件工具受模式约束，shell 直通（降级/回退语义）。
    FileToolsOnly,
    /// 受限档不可用（缺失后端），执行期 fail-closed。
    Unavailable,
}

impl SandboxSupport {
    /// 稳定展示值（设置页、环境快照与提示词共用）。
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Seatbelt => "seatbelt",
            Self::Bubblewrap => "bubblewrap",
            Self::RestrictedToken => "restricted-token",
            Self::FileToolsOnly => "file-tools-only",
            Self::Unavailable => "unavailable",
        }
    }

    /// 该平台是否支持进程级沙箱。
    pub const fn supports_process_sandbox(self) -> bool {
        matches!(
            self,
            Self::Seatbelt | Self::Bubblewrap | Self::RestrictedToken
        )
    }

    /// 该平台是否支持内核级 `deny-read`（Windows 非提权 `WRITE_RESTRICTED` 不支持）。
    pub const fn supports_deny_read(self) -> bool {
        matches!(self, Self::Seatbelt | Self::Bubblewrap)
    }
}

/// 命令解析时反斜杠是否作为转义符（POSIX 为 true，Windows 路径分隔符为 false）。
pub const BACKSLASH_IS_SHELL_ESCAPE: bool = cfg!(not(windows));

/// 字符是否属于会改变单命令语义（禁止 `allow` / 前缀放行）的 shell 元字符。
pub fn is_unsafe_shell_metachar(ch: char) -> bool {
    if cfg!(windows) {
        matches!(
            ch,
            '&' | '|' | ';' | '<' | '>' | '$' | '`' | '(' | ')' | '{' | '}' | '\n' | '^' | '%'
        )
    } else {
        matches!(
            ch,
            '&' | '|' | ';' | '<' | '>' | '$' | '`' | '(' | ')' | '{' | '}' | '\n' | '\\'
        )
    }
}

/// 按当前平台 shell 词法拆分命令行；引号未闭合返回 `None`。
pub fn shell_words(command: &str) -> Option<Vec<String>> {
    #[cfg(windows)]
    {
        windows_shell_words(command)
    }
    #[cfg(not(windows))]
    {
        shlex::split(command)
    }
}

/// Windows 命令行拆分：保留路径中的反斜杠 `\`，支持双引号分组与空字符串 `""`。
pub fn windows_shell_words(command: &str) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut chars = command.chars().peekable();
    while let Some(&ch) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        let mut token = String::new();
        let mut in_quote = false;
        while let Some(&c) = chars.peek() {
            if in_quote {
                chars.next();
                if c == '"' {
                    in_quote = false;
                } else {
                    token.push(c);
                }
            } else if c.is_whitespace() {
                break;
            } else {
                chars.next();
                if c == '"' {
                    in_quote = true;
                } else {
                    token.push(c);
                }
            }
        }
        if in_quote {
            return None;
        }
        tokens.push(token);
    }
    Some(tokens)
}

/// 探测当前平台的沙箱能力（Linux/Windows 首次调用缓存真实能力探测）。
pub fn support() -> SandboxSupport {
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").exists() {
            SandboxSupport::Seatbelt
        } else {
            SandboxSupport::Unavailable
        }
    }
    #[cfg(target_os = "linux")]
    {
        if bwrap::is_available() {
            SandboxSupport::Bubblewrap
        } else {
            SandboxSupport::Unavailable
        }
    }
    #[cfg(target_os = "windows")]
    {
        if windows::is_available() {
            SandboxSupport::RestrictedToken
        } else {
            SandboxSupport::Unavailable
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        SandboxSupport::Unavailable
    }
}

/// 退出码是否表示平台沙箱系统调用拦截（如 Linux seccomp `SIGSYS`）。
pub const fn is_seccomp_exit_code(code: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        code == 128 + 31
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = code;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_matches_platform() {
        let support = support();
        #[cfg(target_os = "macos")]
        assert!(matches!(
            support,
            SandboxSupport::Seatbelt | SandboxSupport::Unavailable
        ));
        #[cfg(target_os = "linux")]
        assert!(matches!(
            support,
            SandboxSupport::Bubblewrap | SandboxSupport::Unavailable
        ));
        #[cfg(target_os = "windows")]
        assert!(matches!(
            support,
            SandboxSupport::RestrictedToken | SandboxSupport::Unavailable
        ));
        assert_eq!(
            support.supports_process_sandbox(),
            matches!(
                support,
                SandboxSupport::Seatbelt
                    | SandboxSupport::Bubblewrap
                    | SandboxSupport::RestrictedToken
            )
        );
        assert_eq!(SandboxSupport::RestrictedToken.as_str(), "restricted-token");
        assert!(SandboxSupport::RestrictedToken.supports_process_sandbox());
    }
}
