//! Windows 进程沙箱请求协议、参数编解码与命令行转义（纯逻辑，跨平台可测）。

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};

use crate::platform::sandbox::{SandboxError, SandboxSpec};

/// 内部隐藏子命令名：`lx-tui __windows-sandbox --spec-b64 <payload>`。
pub const WINDOWS_SANDBOX_SUBCOMMAND: &str = "__windows-sandbox";
/// 内联 base64 请求参数标志（绝大多数命令无需落地临时文件）。
pub const SPEC_B64_FLAG: &str = "--spec-b64";
/// 超长请求回退临时文件标志（包装器读取后立即删除）。
pub const SPEC_FILE_FLAG: &str = "--spec-file";
/// 包装器自身错误前缀（与 `denial.rs` 的 `LAUNCHER_ERROR_PATTERNS` 对齐，避免误触发裸跑重试）。
pub const LAUNCHER_ERROR_PREFIX: &str = "lx-windows-sandbox:";

/// 超过该长度的 base64 请求改走临时文件，避开 Windows 32 KiB 命令行长度上限。
const MAX_INLINE_B64_BYTES: usize = 16 * 1024;

/// 传给 `__windows-sandbox` 子命令的完整执行规格。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsSandboxRequest {
    /// 目标进程工作目录（已校验为绝对路径）。
    pub cwd: PathBuf,
    /// 基线持久化可写根（使用 `win_caps.json` 持久化能力 SID，避免大仓库重复改 ACL）。
    pub persistent_writable_roots: Vec<PathBuf>,
    /// 本次提权附加的临时可写根（使用一次性随机 SID，退出时 RAII 回收 ACE）。
    pub ephemeral_writable_roots: Vec<PathBuf>,
    /// 基线只读保护路径（`.git`/`.agents`/`.aws` 等）。
    pub persistent_read_only_paths: Vec<PathBuf>,
    /// 本次附加的临时只读 carveout（退出时回收新增的拒绝写 ACE）。
    pub ephemeral_read_only_paths: Vec<PathBuf>,
    /// 是否允许网络访问（`false` 时注入不可达环回代理环境变量做 best-effort 断网）。
    pub network_access: bool,
    /// 优雅停止事件名（Windows `ProcessManager` 在强杀前先触发，确保回收临时 ACL 与占位）。
    #[serde(default)]
    pub stop_event: Option<String>,
    /// ConPTY 终端尺寸 `(cols, rows)`；`Some` 时由包装器自身创建 `CreatePseudoConsole` 并透传 stdio。
    #[serde(default)]
    pub pty: Option<(u16, u16)>,
    /// 待执行程序路径或名称。
    pub program: String,
    /// 待执行程序参数列表。
    pub args: Vec<String>,
}

/// 路径比较键：Windows 下去除 `\\?\` 前缀、统一 `/` 为 `\`、去冗余斜杠并小写；Unix 保留原样。
pub(crate) fn path_identity_key(path: &Path) -> String {
    let stripped = strip_verbatim_prefix(path);
    let raw = stripped.to_string_lossy();
    let is_windows_style = cfg!(windows)
        || raw.starts_with(r"\\")
        || (raw.len() >= 2 && raw.as_bytes()[0].is_ascii_alphabetic() && raw.as_bytes()[1] == b':');
    if !is_windows_style {
        if raw.len() > 1 {
            return raw.trim_end_matches('/').to_string();
        }
        return raw.into_owned();
    }
    let replaced = raw.replace('/', "\\");
    let is_unc = replaced.starts_with(r"\\");
    let mut collapsed = String::with_capacity(replaced.len());
    if is_unc {
        collapsed.push_str(r"\\");
    }
    let body = if is_unc {
        replaced.trim_start_matches('\\')
    } else {
        replaced.as_str()
    };
    let mut prev_sep = false;
    for ch in body.chars() {
        if ch == '\\' {
            if !prev_sep {
                collapsed.push('\\');
                prev_sep = true;
            }
        } else {
            prev_sep = false;
            collapsed.push(ch);
        }
    }
    // 保留盘根 `C:\` 与 UNC 根 `\\`，其余路径去掉末尾分隔符。
    let is_drive_root = collapsed.len() == 3
        && collapsed.as_bytes()[0].is_ascii_alphabetic()
        && collapsed.as_bytes()[1] == b':'
        && collapsed.as_bytes()[2] == b'\\';
    if !is_drive_root && collapsed != r"\\" {
        while collapsed.ends_with('\\') && collapsed.len() > 1 {
            let next_is_drive_root = collapsed.len() == 4
                && collapsed.as_bytes()[0].is_ascii_alphabetic()
                && collapsed.as_bytes()[1] == b':'
                && collapsed.as_bytes()[2] == b'\\';
            if next_is_drive_root {
                collapsed.pop();
                break;
            }
            collapsed.pop();
        }
    }
    collapsed.to_lowercase()
}

/// 去掉 Windows `std::fs::canonicalize` 产出的 `\\?\` 与 `\\?\UNC\` 逐字前缀（不区分大小写）。
pub(crate) fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.len() >= 8 && raw[..8].eq_ignore_ascii_case(r"\\?\unc\") {
        return PathBuf::from(format!(r"\\{}", &raw[8..]));
    }
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// 将 `SandboxSpec` 与目标命令校验并转换为 `WindowsSandboxRequest`。
///
/// 在 `WRITE_RESTRICTED` 受限令牌模型下，内核仅在写操作时校验 restricting SID，
/// 无法权威拦截读操作；因此任何非空 `deny_paths` 或 `deny_globs` 必须严格 fail-closed。
pub fn build_request(
    spec: &SandboxSpec<'_>,
    program: &OsStr,
    args: &[OsString],
) -> Result<WindowsSandboxRequest, SandboxError> {
    if !spec.deny_paths.is_empty() || !spec.deny_globs.is_empty() {
        return Err(SandboxError::Unavailable(
            "deny-read rules are not supported by Windows restricted-token sandbox".into(),
        ));
    }
    if !spec.cwd.is_absolute() {
        return Err(SandboxError::Invalid(
            "sandbox cwd must be an absolute path".into(),
        ));
    }
    if spec.cwd.to_string_lossy().contains('\0') {
        return Err(SandboxError::Invalid(
            "sandbox cwd must not contain NUL bytes".into(),
        ));
    }
    let program = program
        .to_str()
        .ok_or_else(|| SandboxError::Invalid("sandbox program path is not valid UTF-8".into()))?
        .to_string();
    if program.contains('\0') {
        return Err(SandboxError::Invalid(
            "sandbox program path must not contain NUL bytes".into(),
        ));
    }
    let mut owned_args = Vec::with_capacity(args.len());
    for arg in args {
        let text = arg.to_str().ok_or_else(|| {
            SandboxError::Invalid("sandbox command arg is not valid UTF-8".into())
        })?;
        if text.contains('\0') {
            return Err(SandboxError::Invalid(
                "sandbox command arg must not contain NUL bytes".into(),
            ));
        }
        owned_args.push(text.to_string());
    }
    if is_cmd_exe(&program)
        && owned_args.len() == 2
        && owned_args[0].eq_ignore_ascii_case("/c")
        && owned_args[1].contains(['\r', '\n'])
    {
        return Err(SandboxError::Invalid(
            "multiline cmd.exe /C scripts are not supported on Windows; join statements with && or run a script file"
                .into(),
        ));
    }

    let ephemeral_write_keys: HashSet<String> = spec
        .ephemeral_writable_roots
        .iter()
        .map(|path| path_identity_key(path))
        .collect();
    let mut persistent_writable_roots = Vec::new();
    let mut ephemeral_writable_roots = Vec::new();
    let mut seen_writable = HashSet::new();
    for root in spec.writable_roots {
        let normalized = strip_verbatim_prefix(root);
        let key = path_identity_key(&normalized);
        if !seen_writable.insert(key.clone()) {
            continue;
        }
        if ephemeral_write_keys.contains(&key) {
            ephemeral_writable_roots.push(normalized);
        } else {
            persistent_writable_roots.push(normalized);
        }
    }
    for root in spec.ephemeral_writable_roots {
        let normalized = strip_verbatim_prefix(root);
        let key = path_identity_key(&normalized);
        if seen_writable.insert(key) {
            ephemeral_writable_roots.push(normalized);
        }
    }

    let ephemeral_ro_keys: HashSet<String> = spec
        .ephemeral_read_only_paths
        .iter()
        .map(|path| path_identity_key(path))
        .collect();
    let mut persistent_read_only_paths = Vec::new();
    let mut ephemeral_read_only_paths = Vec::new();
    let mut seen_ro = HashSet::new();
    for path in spec.read_only_paths {
        let normalized = strip_verbatim_prefix(path);
        let key = path_identity_key(&normalized);
        if !seen_ro.insert(key.clone()) {
            continue;
        }
        if ephemeral_ro_keys.contains(&key) {
            ephemeral_read_only_paths.push(normalized);
        } else {
            persistent_read_only_paths.push(normalized);
        }
    }
    for path in spec.ephemeral_read_only_paths {
        let normalized = strip_verbatim_prefix(path);
        let key = path_identity_key(&normalized);
        if seen_ro.insert(key) {
            ephemeral_read_only_paths.push(normalized);
        }
    }

    Ok(WindowsSandboxRequest {
        cwd: strip_verbatim_prefix(spec.cwd),
        persistent_writable_roots,
        ephemeral_writable_roots,
        persistent_read_only_paths,
        ephemeral_read_only_paths,
        network_access: spec.network_access,
        stop_event: None,
        pty: None,
        program,
        args: owned_args,
    })
}

/// 包装器参数编码结果（含超长规格回退文件路径，便于父进程 spawn 失败时回收）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedWrapperArgs {
    pub args: Vec<OsString>,
    pub spec_file: Option<PathBuf>,
}

/// 将请求编码为 `__windows-sandbox` 参数列表；短请求内联 base64，超长请求写私有目录随机文件。
pub fn encode_wrapper_args(
    request: &WindowsSandboxRequest,
) -> Result<EncodedWrapperArgs, SandboxError> {
    let json = serde_json::to_vec(request)
        .map_err(|error| SandboxError::Invalid(format!("failed to serialize spec: {error}")))?;
    let encoded = BASE64.encode(&json);
    if encoded.len() <= MAX_INLINE_B64_BYTES {
        return Ok(EncodedWrapperArgs {
            args: vec![
                OsString::from(WINDOWS_SANDBOX_SUBCOMMAND),
                OsString::from(SPEC_B64_FLAG),
                OsString::from(encoded),
            ],
            spec_file: None,
        });
    }
    let spec_file = write_private_spec_file(&json)?;
    Ok(EncodedWrapperArgs {
        args: vec![
            OsString::from(WINDOWS_SANDBOX_SUBCOMMAND),
            OsString::from(SPEC_FILE_FLAG),
            spec_file.clone().into_os_string(),
        ],
        spec_file: Some(spec_file),
    })
}

/// 从 `__windows-sandbox` 之后的参数解码请求；若来自 `--spec-file` 则校验非符号链接/重解析点后立即删除。
pub fn decode_wrapper_args(args: &[OsString]) -> Result<WindowsSandboxRequest, String> {
    if args.len() != 2 {
        return Err(format!(
            "{LAUNCHER_ERROR_PREFIX} expected 2 arguments, got {}",
            args.len()
        ));
    }
    let flag = args[0].to_string_lossy();
    let bytes = match flag.as_ref() {
        SPEC_B64_FLAG => {
            let payload = args[1]
                .to_str()
                .ok_or_else(|| format!("{LAUNCHER_ERROR_PREFIX} spec payload is not UTF-8"))?;
            BASE64
                .decode(payload)
                .map_err(|error| format!("{LAUNCHER_ERROR_PREFIX} invalid base64 spec: {error}"))?
        }
        SPEC_FILE_FLAG => {
            let path = PathBuf::from(&args[1]);
            let meta = std::fs::symlink_metadata(&path).map_err(|error| {
                format!(
                    "{LAUNCHER_ERROR_PREFIX} failed to stat spec file {}: {error}",
                    path.display()
                )
            })?;
            if meta.file_type().is_symlink() || is_reparse_point_meta(&meta) {
                return Err(format!(
                    "{LAUNCHER_ERROR_PREFIX} refusing to read symlink/reparse spec file {}",
                    path.display()
                ));
            }
            let read = std::fs::read(&path).map_err(|error| {
                format!(
                    "{LAUNCHER_ERROR_PREFIX} failed to read spec file {}: {error}",
                    path.display()
                )
            });
            let _ = std::fs::remove_file(&path);
            read?
        }
        other => {
            return Err(format!("{LAUNCHER_ERROR_PREFIX} unknown option '{other}'"));
        }
    };
    serde_json::from_slice(&bytes)
        .map_err(|error| format!("{LAUNCHER_ERROR_PREFIX} malformed spec json: {error}"))
}

fn is_reparse_point_meta(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn write_private_spec_file(json: &[u8]) -> Result<PathBuf, SandboxError> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let specs_dir = super::sid::default_specs_dir().map_err(SandboxError::Unavailable)?;
    std::fs::create_dir_all(&specs_dir).map_err(|error| {
        SandboxError::Unavailable(format!(
            "failed to create private spec dir {}: {error}",
            specs_dir.display()
        ))
    })?;
    let _ = crate::platform::restrict_dir_permissions(&specs_dir);

    let pid = std::process::id();
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut rand_bytes = [0u8; 8];
    crate::platform::fill_random_bytes(&mut rand_bytes).map_err(|error| {
        SandboxError::Unavailable(format!("failed to generate random spec token: {error}"))
    })?;
    let rand_hex: String = rand_bytes.iter().map(|b| format!("{b:02x}")).collect();
    let path = specs_dir.join(format!("spec-{pid}-{seq}-{rand_hex}.json"));
    let mut file = crate::platform::create_private_file(&path).map_err(|error| {
        SandboxError::Unavailable(format!(
            "failed to create sandbox spec file {}: {error}",
            path.display()
        ))
    })?;
    if let Err(error) = file.write_all(json) {
        let _ = std::fs::remove_file(&path);
        return Err(SandboxError::Unavailable(format!(
            "failed to write sandbox spec file {}: {error}",
            path.display()
        )));
    }
    Ok(path)
}

/// 按 Windows CRT / `CommandLineToArgvW` 规则转义单个参数。
pub fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty()
        && !arg
            .chars()
            .any(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '"'))
    {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            other => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(other);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// 组装传给 `CreateProcessAsUserW` 的完整命令行。
///
/// 对 `cmd.exe /C <script>` 走 `/S /C "<script>"` 规则（避免 `quote_windows_arg` 破坏
/// cmd 内嵌引号与重定向语义），其余程序走标准 CRT 参数转义。
pub fn build_command_line(program: &str, args: &[String]) -> String {
    if is_cmd_exe(program) && args.len() == 2 && args[0].eq_ignore_ascii_case("/c") {
        let prog = quote_windows_arg(program);
        let script = &args[1];
        return format!("{prog} /S /C \"{script}\"");
    }
    let mut parts = Vec::with_capacity(1 + args.len());
    parts.push(quote_windows_arg(program));
    for arg in args {
        parts.push(quote_windows_arg(arg));
    }
    parts.join(" ")
}

fn is_cmd_exe(program: &str) -> bool {
    let base = program.rsplit(['\\', '/']).next().unwrap_or(program);
    base.eq_ignore_ascii_case("cmd.exe") || base.eq_ignore_ascii_case("cmd")
}
