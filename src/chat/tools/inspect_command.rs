//! 受限只读查询命令工具（`inspect_command`）：供 Plan 模式与只读 Explorer 共用。
//!
//! 安全契约（D1 + D3）：
//! - 参数为结构化 `{ program, args, cwd? }`，绝不经 shell 拼接；
//! - 每次执行均强制套用 OS 级只读沙箱（`writable_roots = []`、禁网），无沙箱时直接拒绝；
//! - 清除全部危险环境变量，并从 `PATH` 绝对目录解析受控程序（拒绝工作区内同名劫持）；
//! - 校验策略从“脆性旗标白名单”升级为“只读子命令边界 + 危险写/执行/配置覆写旗标黑名单”：
//!   放行常见合法只读参数（如 `git status --ignored`、`find -L -ls`、`rg --hidden`），
//!   同时硬禁写/执行/外部进程/配置覆写参数；
//! - 路径范围与 `read` / `search` / `glob` 对齐：支持相对路径与任意可读绝对路径（及 `cwd`），
//!   由 OS 只读沙箱兜底零写入、零网络；
//! - 固定关闭 git pager / external diff / optional locks / interactive prompt，带硬超时与 64 KiB 输出截断。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;

use super::types::{ToolErrorCode, ToolExecutionResult, ToolFailure};

/// 模型可见工具名。
pub const INSPECT_COMMAND_TOOL: &str = "inspect_command";
/// 单次只读查询参数数组最大长度。
pub const MAX_INSPECT_ARGS: usize = 32;
/// 单条参数最大字符数。
pub const MAX_INSPECT_ARG_CHARS: usize = 256;
/// 单次只读查询超时上限（毫秒）。
pub const INSPECT_TIMEOUT_MS: u64 = 15_000;
/// 单次只读查询输出字节上限（64 KiB）。
pub const MAX_INSPECT_OUTPUT_BYTES: usize = 64 * 1024;

/// 允许的受控只读程序。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InspectProgram {
    Rg,
    Git,
    Wc,
    Ls,
    Stat,
    File,
    Diff,
    Find,
}

impl InspectProgram {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rg => "rg",
            Self::Git => "git",
            Self::Wc => "wc",
            Self::Ls => "ls",
            Self::Stat => "stat",
            Self::File => "file",
            Self::Diff => "diff",
            Self::Find => "find",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "rg" => Some(Self::Rg),
            "git" => Some(Self::Git),
            "wc" => Some(Self::Wc),
            "ls" => Some(Self::Ls),
            "stat" => Some(Self::Stat),
            "file" => Some(Self::File),
            "diff" => Some(Self::Diff),
            "find" => Some(Self::Find),
            _ => None,
        }
    }
}

/// 校验通过的只读查询请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectCommandArgs {
    pub program: InspectProgram,
    pub args: Vec<String>,
    pub subdir: Option<String>,
}

/// 只读查询执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InspectCommandResult {
    pub program: InspectProgram,
    pub args: Vec<String>,
    pub exit_code: i32,
    pub output: String,
    pub truncated: bool,
    pub duration_ms: u64,
}

/// `inspect_command` 参数校验失败分类：区分参数形状错误与策略/权限拒绝。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectArgError {
    /// 参数结构或必填字段缺失（如缺子命令、选项占子命令位、缺路径）。
    Shape(String),
    /// 只读策略或模式配置拒绝（如不支持/被禁用的程序、非白名单子命令或写/执行选项）。
    Policy(String),
}

impl InspectArgError {
    /// 失败说明文本。
    pub fn message(&self) -> &str {
        match self {
            Self::Shape(msg) | Self::Policy(msg) => msg,
        }
    }

    /// 取出失败说明文本。
    pub fn into_message(self) -> String {
        match self {
            Self::Shape(msg) | Self::Policy(msg) => msg,
        }
    }

    /// 转换为统一工具失败（形状错 -> `InvalidArguments`，策略拒 -> `PermissionDenied`）。
    pub fn to_tool_failure(self) -> ToolFailure {
        match self {
            Self::Shape(msg) => ToolFailure::new(ToolErrorCode::InvalidArguments, msg),
            Self::Policy(msg) => ToolFailure::new(ToolErrorCode::PermissionDenied, msg),
        }
    }
}

/// 严格解析并校验 `inspect_command` 参数（默认允许全部已支持只读程序）。
pub fn parse_inspect_args(raw: &str) -> Result<InspectCommandArgs, String> {
    parse_inspect_args_in_workspace(raw, None, None)
}

/// 严格解析并校验 `inspect_command` 参数；若指定 `allowed_programs`，额外验证程序已在 Plan 配置中启用。
pub fn parse_inspect_args_with_allowed(
    raw: &str,
    allowed_programs: Option<&BTreeSet<String>>,
) -> Result<InspectCommandArgs, String> {
    parse_inspect_args_in_workspace(raw, allowed_programs, None)
}

/// 解析并校验 `inspect_command` 参数（支持相对与绝对可读路径及 `cwd`）。
pub fn parse_inspect_args_in_workspace(
    raw: &str,
    allowed_programs: Option<&BTreeSet<String>>,
    workspace_cwd: Option<&Path>,
) -> Result<InspectCommandArgs, String> {
    parse_inspect_args_typed(raw, allowed_programs, workspace_cwd)
        .map_err(InspectArgError::into_message)
}

/// 解析并校验 `inspect_command` 参数，返回区分形状与策略的类型化错误（供准入与执行共用）。
pub fn parse_inspect_args_typed(
    raw: &str,
    allowed_programs: Option<&BTreeSet<String>>,
    _workspace_cwd: Option<&Path>,
) -> Result<InspectCommandArgs, InspectArgError> {
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| InspectArgError::Shape(format!("invalid inspect_command arguments: {e}")))?;
    let obj = val.as_object().ok_or_else(|| {
        InspectArgError::Shape("inspect_command arguments must be a JSON object".to_string())
    })?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "program" | "args" | "cwd") {
            return Err(InspectArgError::Shape(format!(
                "unknown inspect_command field: {key}"
            )));
        }
    }
    let prog_raw = obj.get("program").and_then(Value::as_str).ok_or_else(|| {
        InspectArgError::Shape(
            "program is required (one of: rg, git, wc, ls, stat, file, diff, find)".to_string(),
        )
    })?;
    let program = InspectProgram::parse(prog_raw).ok_or_else(|| {
        InspectArgError::Policy(format!(
            "unsupported read-only inspect program '{prog_raw}' (allowed: rg, git, wc, ls, stat, file, diff, find)"
        ))
    })?;
    if let Some(allowed) = allowed_programs
        && !allowed.contains(program.as_str())
    {
        return Err(InspectArgError::Policy(format!(
            "Program '{}' is disabled in Plan mode settings; enable it in Settings -> Plan Mode or use built-in read/glob/search tools.",
            program.as_str()
        )));
    }
    let raw_args = obj
        .get("args")
        .and_then(Value::as_array)
        .ok_or_else(|| InspectArgError::Shape("args must be an array of strings".to_string()))?;
    if raw_args.len() > MAX_INSPECT_ARGS {
        return Err(InspectArgError::Shape(format!(
            "args exceeds max {MAX_INSPECT_ARGS} items"
        )));
    }
    let mut args = Vec::with_capacity(raw_args.len());
    for item in raw_args {
        let s = item.as_str().ok_or_else(|| {
            InspectArgError::Shape("each entry in args must be a string".to_string())
        })?;
        if s.chars().count() > MAX_INSPECT_ARG_CHARS {
            return Err(InspectArgError::Shape(format!(
                "argument exceeds {MAX_INSPECT_ARG_CHARS} chars"
            )));
        }
        if s.contains('\0') || s.chars().any(|c| c.is_control() && c != '\t') {
            return Err(InspectArgError::Shape(
                "argument contains disallowed control characters".to_string(),
            ));
        }
        args.push(s.to_string());
    }
    let subdir = match obj.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "." {
                None
            } else if trimmed.contains('\0') || trimmed.chars().any(|c| c.is_control()) {
                return Err(InspectArgError::Shape(
                    "cwd contains disallowed control characters".to_string(),
                ));
            } else {
                Some(trimmed.to_string())
            }
        }
        _ => {
            return Err(InspectArgError::Shape(
                "cwd must be a directory path string".to_string(),
            ));
        }
    };

    match program {
        InspectProgram::Rg => validate_rg_args(&args)?,
        InspectProgram::Git => validate_git_args(&args)?,
        InspectProgram::Wc => validate_wc_args(&args)?,
        InspectProgram::Ls => validate_ls_args(&args)?,
        InspectProgram::Stat => validate_stat_args(&args)?,
        InspectProgram::File => validate_file_args(&args)?,
        InspectProgram::Diff => validate_diff_args(&args)?,
        InspectProgram::Find => validate_find_args(&args)?,
    }

    Ok(InspectCommandArgs {
        program,
        args,
        subdir,
    })
}

fn flag_name(arg: &str) -> &str {
    arg.split_once('=').map_or(arg, |(name, _)| name)
}

/// `rg` 黑名单校验：拦截可触发外部进程执行的 `--pre` / `--pre-glob`，其余只读选项交由 OS 沙箱兜底。
fn validate_rg_args(args: &[String]) -> Result<(), InspectArgError> {
    if args.is_empty() {
        return Err(InspectArgError::Shape(
            "rg requires at least one argument (e.g. --files or a pattern)".to_string(),
        ));
    }
    let mut after_double_dash = false;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            let name = flag_name(arg);
            if matches!(name, "--pre" | "--pre-glob") {
                return Err(InspectArgError::Policy(format!(
                    "disallowed rg option '{arg}' in read-only inspect_command"
                )));
            }
        }
    }
    Ok(())
}

/// 判断是否是明确被禁止的 git 危险选项（配置注入/外部命令/写输出/目录覆盖/删分支）。
fn is_disallowed_git_option(arg: &str) -> bool {
    let Some(short) = arg.strip_prefix('-') else {
        return false;
    };
    let name = flag_name(arg);
    let is_short_attached_o = short.starts_with('o') && short.len() > 1;
    is_short_attached_o
        || matches!(
            name,
            "-c" | "-C"
                | "--config-env"
                | "--git-dir"
                | "--work-tree"
                | "--exec-path"
                | "--upload-pack"
                | "--ext-diff"
                | "--textconv"
                | "--output"
                | "-o"
                | "--bare"
                | "--namespace"
                | "--super-prefix"
                | "--literal-pathspecs"
                | "--delete"
                | "-D"
        )
}

/// 常见的只读展示选项（忘记写子命令时常见的前导选项，用于把形状错误与策略拒绝区分开）。
fn is_common_readonly_git_option(arg: &str) -> bool {
    matches!(
        flag_name(arg),
        "--stat"
            | "--numstat"
            | "--shortstat"
            | "--name-only"
            | "--name-status"
            | "--oneline"
            | "--cached"
            | "--staged"
            | "--short"
            | "--porcelain"
            | "-p"
            | "--patch"
            | "-s"
            | "-n"
            | "--graph"
            | "--decorate"
            | "--all"
    )
}

/// `git` 校验：仅允许只读子命令，拦截配置注入/外部命令/写输出/分支修改旗标；其余只读旗标放行。
fn validate_git_args(args: &[String]) -> Result<(), InspectArgError> {
    let sub = args.first().map(String::as_str).ok_or_else(|| {
        InspectArgError::Shape(
            "git requires a read-only subcommand first, e.g. [\"diff\", \"--stat\", \"HEAD\"] (allowed: status, diff, log, show, rev-parse, ls-files, blame, branch, worktree list)"
                .to_string(),
        )
    })?;
    if !matches!(
        sub,
        "status"
            | "diff"
            | "log"
            | "show"
            | "rev-parse"
            | "ls-files"
            | "blame"
            | "branch"
            | "worktree"
    ) {
        if is_common_readonly_git_option(sub) && !is_disallowed_git_option(sub) {
            return Err(InspectArgError::Shape(format!(
                "git requires a read-only subcommand before option '{sub}', e.g. [\"diff\", \"{sub}\"] (allowed: status, diff, log, show, rev-parse, ls-files, blame, branch, worktree list)"
            )));
        }
        return Err(InspectArgError::Policy(format!(
            "disallowed git subcommand '{sub}' in read-only inspect_command (allowed: status, diff, log, show, rev-parse, ls-files, blame, branch, worktree list)"
        )));
    }
    if sub == "worktree" {
        let Some(action) = args.get(1).map(String::as_str) else {
            return Err(InspectArgError::Shape(
                "git worktree requires action 'list' in read-only inspect_command, e.g. [\"worktree\", \"list\"]"
                    .to_string(),
            ));
        };
        if action != "list" {
            return Err(InspectArgError::Policy(format!(
                "disallowed git worktree action '{action}' in read-only inspect_command (only 'list' is allowed)"
            )));
        }
    }
    let mut after_double_dash = false;
    let mut branch_list_mode = false;
    for (idx, arg) in args.iter().enumerate().skip(1) {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if after_double_dash {
            continue;
        }
        if let Some(short) = arg.strip_prefix('-') {
            let name = flag_name(arg);
            if is_disallowed_git_option(arg) {
                return Err(InspectArgError::Policy(format!(
                    "disallowed git {sub} option '{arg}' in read-only inspect_command"
                )));
            }
            if sub == "branch" {
                let bundled_write = !short.starts_with('-')
                    && short.len() > 1
                    && short
                        .chars()
                        .any(|c| matches!(c, 'd' | 'D' | 'm' | 'M' | 'c' | 'C' | 'f' | 'u'));
                if bundled_write
                    || matches!(
                        name,
                        "-d" | "-D"
                            | "--delete"
                            | "-m"
                            | "-M"
                            | "--move"
                            | "-c"
                            | "-C"
                            | "--copy"
                            | "-f"
                            | "--force"
                            | "--edit-description"
                            | "--set-upstream-to"
                            | "-u"
                            | "--unset-upstream"
                            | "--create-reflog"
                    )
                {
                    return Err(InspectArgError::Policy(format!(
                        "disallowed git branch write option '{arg}' in read-only inspect_command"
                    )));
                }
                let bundled_list = !short.starts_with('-')
                    && short.len() > 1
                    && short.chars().any(|c| matches!(c, 'l' | 'a' | 'r'));
                if bundled_list
                    || matches!(
                        name,
                        "-l" | "--list"
                            | "-a"
                            | "--all"
                            | "-r"
                            | "--remotes"
                            | "--contains"
                            | "--no-contains"
                            | "--merged"
                            | "--no-merged"
                            | "--show-current"
                    )
                {
                    branch_list_mode = true;
                }
            }
            continue;
        }
        // `git branch <name>` 不带列表旗标会尝试新建分支，在只读模式下拦截。
        if sub == "branch" && !branch_list_mode {
            let prev = args.get(idx - 1).map(String::as_str);
            let is_flag_val = matches!(
                prev,
                Some(
                    "--sort"
                        | "--format"
                        | "--points-at"
                        | "--contains"
                        | "--merged"
                        | "--no-merged"
                )
            );
            if !is_flag_val {
                return Err(InspectArgError::Policy(format!(
                    "disallowed git branch positional argument '{arg}' without --list in read-only inspect_command"
                )));
            }
        }
    }
    Ok(())
}

/// `wc` 校验：需至少传入一个路径，且不接受写操作选项。
fn validate_wc_args(args: &[String]) -> Result<(), InspectArgError> {
    let mut after_double_dash = false;
    let mut files = 0usize;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg != "-" {
            continue;
        }
        files += 1;
    }
    if files == 0 {
        return Err(InspectArgError::Shape(
            "wc requires at least one file path".to_string(),
        ));
    }
    Ok(())
}

/// `ls` 校验：本身纯只读，仅对常见 `find` 混淆选项给出恢复提示。
fn validate_ls_args(args: &[String]) -> Result<(), InspectArgError> {
    let mut after_double_dash = false;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && matches!(flag_name(arg), "-maxdepth" | "--max-depth") {
            return Err(InspectArgError::Shape(format!(
                "disallowed ls option '{arg}'; use program='find' with '-maxdepth' (or built-in 'glob') instead"
            )));
        }
    }
    Ok(())
}

/// `stat` 校验：本身纯只读，需至少一个路径，对误传 `ls -ld` 给出恢复提示。
fn validate_stat_args(args: &[String]) -> Result<(), InspectArgError> {
    let mut after_double_dash = false;
    let mut i = 0usize;
    let mut files = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg != "-" {
            if arg == "-ld" {
                return Err(InspectArgError::Shape(
                    "invalid stat option '-ld'; use program='ls' with '-ld' for directory listing"
                        .to_string(),
                ));
            }
            if matches!(arg.as_str(), "-c" | "-f" | "-t") {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        files += 1;
        i += 1;
    }
    if files == 0 {
        return Err(InspectArgError::Shape(
            "stat requires at least one path".to_string(),
        ));
    }
    Ok(())
}

/// `file` 校验：拦截可编译写盘的 `-C`/`--compile`，需至少一个路径。
fn validate_file_args(args: &[String]) -> Result<(), InspectArgError> {
    let mut after_double_dash = false;
    let mut i = 0usize;
    let mut files = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg != "-" {
            let name = flag_name(arg);
            let bundled_compile = !arg.starts_with("--") && arg.len() > 2 && arg[1..].contains('C');
            if bundled_compile || matches!(name, "-C" | "--compile") {
                return Err(InspectArgError::Policy(format!(
                    "disallowed file option '{arg}' in read-only inspect_command"
                )));
            }
            if matches!(name, "-m" | "--magic-file" | "-F" | "--separator") {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        files += 1;
        i += 1;
    }
    if files == 0 {
        return Err(InspectArgError::Shape(
            "file requires at least one path".to_string(),
        ));
    }
    Ok(())
}

/// `diff` 校验：拦截写输出文件选项，需至少两个路径。
fn validate_diff_args(args: &[String]) -> Result<(), InspectArgError> {
    let mut after_double_dash = false;
    let mut i = 0usize;
    let mut files = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg != "-" {
            let name = flag_name(arg);
            let is_short_o = arg.starts_with("-o") && !arg.starts_with("--") && arg.len() > 2;
            if is_short_o || matches!(name, "-o" | "--output") {
                return Err(InspectArgError::Policy(format!(
                    "disallowed diff option '{arg}' in read-only inspect_command"
                )));
            }
            if matches!(name, "--from-file" | "--to-file") {
                files += 1;
                if arg.contains('=') {
                    i += 1;
                } else {
                    i += 2;
                }
                continue;
            }
            if matches!(
                name,
                "-U" | "--unified" | "-C" | "--context" | "-x" | "--exclude"
            ) {
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        files += 1;
        i += 1;
    }
    if files < 2 {
        return Err(InspectArgError::Shape(
            "diff requires two paths to compare".to_string(),
        ));
    }
    Ok(())
}

/// `find` 黑名单校验：严禁 `-exec`/`-execdir`/`-ok`/`-okdir`/`-delete`/`-fls`/`-fprint*` 等写或执行动作，
/// 其余只读谓词（含 `-L`/`-ls`/`-maxdepth`/`-name`/`-iname`/`-type`/`-prune`/`-print0` 等）全部放行。
fn validate_find_args(args: &[String]) -> Result<(), InspectArgError> {
    for arg in args {
        if matches!(
            arg.as_str(),
            "-exec"
                | "-execdir"
                | "-ok"
                | "-okdir"
                | "-delete"
                | "-fls"
                | "-fprint"
                | "-fprint0"
                | "-fprintf"
        ) {
            return Err(InspectArgError::Policy(format!(
                "disallowed find action '{arg}' in read-only inspect_command"
            )));
        }
    }
    Ok(())
}

/// 执行 `inspect_command` 时必须清除的危险环境变量（防配置注入、预处理器、外部 diff、动态库劫持）。
const STRIPPED_INSPECT_ENV: &[&str] = &[
    "RIPGREP_CONFIG_PATH",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_COUNT",
    "GIT_CONFIG_PARAMETERS",
    "GIT_EXEC_PATH",
    "GIT_EXTERNAL_DIFF",
    "GIT_PAGER",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "BASH_ENV",
    "ENV",
    "CDPATH",
];

struct SandboxArtifactCleanup {
    synthetic_targets: Vec<PathBuf>,
    spec_file: Option<PathBuf>,
}

impl Drop for SandboxArtifactCleanup {
    fn drop(&mut self) {
        for path in &self.synthetic_targets {
            if let Ok(meta) = std::fs::symlink_metadata(path)
                && !meta.file_type().is_symlink()
                && meta.is_file()
                && meta.len() == 0
            {
                let _ = std::fs::remove_file(path);
            }
        }
        if let Some(path) = self.spec_file.as_deref() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// 从 `PATH` 的绝对目录中解析受控程序，拒绝工作区及当前执行目录下的同名二进制劫持。
fn resolve_trusted_program(
    program: InspectProgram,
    excluded_roots: &[&Path],
) -> Result<PathBuf, String> {
    let bin = program.as_str();
    let candidates = [
        #[cfg(target_os = "windows")]
        format!("{bin}.exe"),
        bin.to_string(),
    ];
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.is_absolute() {
                continue;
            }
            if let Ok(canon_dir) = std::fs::canonicalize(&dir)
                && excluded_roots
                    .iter()
                    .any(|root| canon_dir.starts_with(root))
            {
                continue;
            }
            for name in &candidates {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    Err(format!(
        "trusted binary for '{}' not found on PATH; use built-in read/glob/search tools instead",
        bin
    ))
}

/// 组装实际传给目标程序的受控参数（Git 自动注入安全配置；BSD `find` 自动补默认起始路径 `"."`）。
fn build_program_argv(parsed: &InspectCommandArgs) -> Vec<OsString> {
    let mut argv = Vec::new();
    if parsed.program == InspectProgram::Git {
        for flag in [
            "-c",
            "core.pager=cat",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "diff.external=",
            "-c",
            "diff.textconv=",
            "--no-optional-locks",
        ] {
            argv.push(OsString::from(flag));
        }
        if let Some((sub, rest)) = parsed.args.split_first() {
            argv.push(OsString::from(sub));
            if matches!(sub.as_str(), "diff" | "log" | "show") {
                argv.push(OsString::from("--no-ext-diff"));
                argv.push(OsString::from("--no-textconv"));
            }
            for arg in rest {
                argv.push(OsString::from(arg));
            }
        }
    } else if parsed.program == InspectProgram::Find {
        // macOS BSD find 要求起始路径位于谓词之前（前置全局选项 `-H`/`-L`/`-P`/`-E`/`-X`/`-d`/`-s`/`-x` 除外）；
        // 若调用方省略起始路径（如 `find -maxdepth 4 -type d`），自动补 `"."` 保持与 GNU find 一致。
        let mut leading_opts = Vec::new();
        let mut rest_idx = 0usize;
        while rest_idx < parsed.args.len() {
            let a = parsed.args[rest_idx].as_str();
            if matches!(a, "-H" | "-L" | "-P" | "-E" | "-X" | "-d" | "-s" | "-x") {
                leading_opts.push(a);
                rest_idx += 1;
            } else {
                break;
            }
        }
        let rest = &parsed.args[rest_idx..];
        let starts_with_double_dash = rest.first().is_some_and(|a| a == "--");
        let first_non_sep = rest.iter().find(|a| a.as_str() != "--").map(String::as_str);
        let missing_start_path = if starts_with_double_dash {
            first_non_sep.is_none()
        } else {
            match first_non_sep {
                None => true,
                Some(first) => first.starts_with('-') || matches!(first, "!" | "(" | ")"),
            }
        };
        for opt in leading_opts {
            argv.push(OsString::from(opt));
        }
        if missing_start_path {
            argv.push(OsString::from("."));
        }
        for arg in rest {
            argv.push(OsString::from(arg));
        }
    } else {
        for arg in &parsed.args {
            argv.push(OsString::from(arg));
        }
    }
    argv
}

/// 有界流式读取管道，最多保留 `cap` 字节；超过时立即返回 `(buf, true)` 避免无上限内存缓冲。
async fn read_bounded<R>(reader: Option<R>, cap: usize) -> std::io::Result<(Vec<u8>, bool)>
where
    R: tokio::io::AsyncRead + Unpin,
{
    let Some(mut reader) = reader else {
        return Ok((Vec::new(), false));
    };
    let mut out = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;
    loop {
        let n = reader.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        let remaining = cap.saturating_sub(out.len());
        if n > remaining {
            out.extend_from_slice(&chunk[..remaining]);
            truncated = true;
            break;
        }
        out.extend_from_slice(&chunk[..n]);
        if out.len() >= cap {
            let mut probe = [0u8; 1];
            if reader.read(&mut probe).await? > 0 {
                truncated = true;
            }
            break;
        }
    }
    Ok((out, truncated))
}

/// 执行已校验的只读查询命令（直接 execve + OS 只读沙箱 + 清理危险环境 + 有界流式读取）。
pub async fn execute_inspect_command(
    workspace_cwd: &Path,
    raw_arguments: &str,
) -> ToolExecutionResult {
    execute_inspect_command_with_allowed(workspace_cwd, raw_arguments, None).await
}

/// 执行已校验的只读查询命令，可选按 `allowed_programs` 过滤 Plan 模式开放程序子集。
pub async fn execute_inspect_command_with_allowed(
    workspace_cwd: &Path,
    raw_arguments: &str,
    allowed_programs: Option<&BTreeSet<String>>,
) -> ToolExecutionResult {
    let parsed =
        match parse_inspect_args_typed(raw_arguments, allowed_programs, Some(workspace_cwd)) {
            Ok(args) => args,
            Err(err) => {
                return err.to_tool_failure().into_result(Vec::new());
            }
        };
    let Ok(canon_root) = std::fs::canonicalize(workspace_cwd) else {
        return ToolFailure::new(
            ToolErrorCode::Io,
            "workspace directory unavailable for inspect_command",
        )
        .into_result(Vec::new());
    };
    let effective_cwd = match &parsed.subdir {
        Some(sub) => {
            let raw_path = Path::new(sub);
            let joined = if raw_path.is_absolute() {
                raw_path.to_path_buf()
            } else {
                workspace_cwd.join(raw_path)
            };
            match std::fs::canonicalize(&joined) {
                Ok(canon) if canon.is_dir() => canon,
                _ => {
                    return ToolFailure::new(
                        ToolErrorCode::NotFound,
                        format!("inspect_command cwd '{sub}' does not exist or is not a directory"),
                    )
                    .into_result(Vec::new());
                }
            }
        }
        None => canon_root.clone(),
    };
    let trusted_program = match resolve_trusted_program(
        parsed.program,
        &[canon_root.as_path(), effective_cwd.as_path()],
    ) {
        Ok(path) => path,
        Err(msg) => {
            return ToolFailure::new(ToolErrorCode::Io, msg).into_result(Vec::new());
        }
    };

    let inner_argv = build_program_argv(&parsed);
    let sandbox_spec = crate::platform::sandbox::SandboxSpec {
        cwd: &effective_cwd,
        writable_roots: &[],
        ephemeral_writable_roots: &[],
        read_only_paths: &[],
        ephemeral_read_only_paths: &[],
        deny_paths: &[],
        deny_globs: &[],
        glob_scan_max_depth: 0,
        network_access: false,
    };
    let wrapped = match crate::platform::sandbox::wrap(
        &sandbox_spec,
        trusted_program.as_os_str(),
        &inner_argv,
    ) {
        Ok(wrapped) => wrapped,
        Err(err) => {
            return ToolFailure::new(
                ToolErrorCode::PermissionDenied,
                format!(
                    "read-only sandbox unavailable for inspect_command ({err}); use built-in read/glob/search tools instead"
                ),
            )
            .into_result(Vec::new());
        }
    };
    let _cleanup = SandboxArtifactCleanup {
        synthetic_targets: wrapped.synthetic_targets,
        spec_file: wrapped.spec_file,
    };

    let mut cmd = tokio::process::Command::new(&wrapped.program);
    cmd.args(&wrapped.args)
        .current_dir(&effective_cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    for key in STRIPPED_INSPECT_ENV {
        cmd.env_remove(key);
    }
    if parsed.program == InspectProgram::Git {
        cmd.env("GIT_PAGER", "cat")
            .env("GIT_EXTERNAL_DIFF", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_OPTIONAL_LOCKS", "0");
    }

    let start = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return ToolFailure::new(
                ToolErrorCode::Io,
                format!(
                    "failed to spawn '{}' ({err}); use built-in read/glob/search tools instead",
                    parsed.program.as_str()
                ),
            )
            .into_result(Vec::new());
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let run_res = tokio::time::timeout(Duration::from_millis(INSPECT_TIMEOUT_MS), async {
        let (out_res, err_res) = tokio::join!(
            read_bounded(stdout, MAX_INSPECT_OUTPUT_BYTES),
            read_bounded(stderr, MAX_INSPECT_OUTPUT_BYTES),
        );
        let (out_bytes, out_trunc) = out_res?;
        let (err_bytes, err_trunc) = err_res?;
        let killed_for_cap = out_trunc || err_trunc;
        let status = if killed_for_cap {
            if let Some(signal) = wrapped.stop_signal.as_ref() {
                signal.trigger();
            }
            let _ = child.kill().await;
            child.wait().await?
        } else {
            child.wait().await?
        };
        Ok::<_, std::io::Error>((out_bytes, err_bytes, killed_for_cap, status))
    })
    .await;
    let duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let (stdout_bytes, stderr_bytes, killed_for_cap, status) = match run_res {
        Ok(Ok(data)) => data,
        Ok(Err(err)) => {
            return ToolFailure::new(
                ToolErrorCode::Io,
                format!("inspect_command I/O error: {err}"),
            )
            .into_result(Vec::new());
        }
        Err(_) => {
            if let Some(signal) = wrapped.stop_signal.as_ref() {
                signal.trigger();
            }
            let _ = child.kill().await;
            return ToolFailure::new(
                ToolErrorCode::Io,
                format!("inspect_command timed out after {INSPECT_TIMEOUT_MS}ms"),
            )
            .into_result(Vec::new());
        }
    };

    let mut combined = stdout_bytes;
    if !stderr_bytes.is_empty() {
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
        combined.extend_from_slice(&stderr_bytes);
    }
    let truncated = killed_for_cap || combined.len() > MAX_INSPECT_OUTPUT_BYTES;
    if combined.len() > MAX_INSPECT_OUTPUT_BYTES {
        combined.truncate(MAX_INSPECT_OUTPUT_BYTES);
    }
    let text = String::from_utf8_lossy(&combined).into_owned();
    let exit_code = if killed_for_cap {
        0
    } else {
        status.code().unwrap_or(-1)
    };
    ToolExecutionResult::InspectCommand(InspectCommandResult {
        program: parsed.program,
        args: parsed.args,
        exit_code,
        output: text,
        truncated,
        duration_ms,
    })
}

/// 渲染 `inspect_command` 模型可见输出。
pub fn format_inspect_for_model(res: &InspectCommandResult) -> String {
    let mut out = format!(
        "inspect_command: {} {}\nexit_code: {}\n",
        res.program.as_str(),
        res.args.join(" "),
        res.exit_code
    );
    if !res.output.is_empty() {
        out.push_str(&res.output);
        if !out.ends_with('\n') {
            out.push('\n');
        }
    }
    if res.truncated {
        out.push_str("[output truncated at 64 KiB]\n");
    }
    if res.program == InspectProgram::Ls
        && res.exit_code != 0
        && res.args.first().map(String::as_str) == Some("ls")
        && res
            .args
            .get(1)
            .is_some_and(|arg| arg.starts_with('-') && arg != "--")
    {
        out.push_str(
            "[hint: args should not repeat the program name 'ls'; pass only flags/paths such as [\"-la\"]. If targeting a literal file named 'ls', use [\"--\", \"ls\"].]\n",
        );
    }
    out
}

#[cfg(test)]
mod tests;
