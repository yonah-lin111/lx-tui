//! 受限只读查询命令工具（`inspect_command`）：供 Plan 模式与只读 Explorer 共用。
//!
//! 安全契约（design §4.3）：
//! - 参数为结构化 `{ program, args, cwd? }`，绝不经 shell 拼接；
//! - 仅支持 `rg`、`git`（限 `status` / `diff` / `log`）、`wc` 三个程序的正向参数子集；
//! - 禁止管道、重定向、解释器、预处理器（`rg --pre`）、配置注入（`git -c` / `--exec-path` /
//!   `--ext-diff` / `--output` / `--textconv`）、路径逃逸（`..` 或工作区外绝对路径）；
//! - 固定关闭 pager / external diff / optional locks / interactive prompt，带硬超时与 64 KiB 输出截断。

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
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

/// 严格解析并正向校验 `inspect_command` 参数（默认允许全部已支持只读程序）。
pub fn parse_inspect_args(raw: &str) -> Result<InspectCommandArgs, String> {
    parse_inspect_args_in_workspace(raw, None, None)
}

/// 严格解析并正向校验 `inspect_command` 参数；若指定 `allowed_programs`，额外验证程序已在 Plan 配置中启用。
pub fn parse_inspect_args_with_allowed(
    raw: &str,
    allowed_programs: Option<&BTreeSet<String>>,
) -> Result<InspectCommandArgs, String> {
    parse_inspect_args_in_workspace(raw, allowed_programs, None)
}

/// 在已知工作区根目录时解析并校验 `inspect_command` 参数：
/// 若 `cwd` 或路径参数为指向工作区内部的绝对路径，自动归一化为工作区相对路径，
/// 避免模型传入当前工作区绝对路径时被误拒；工作区外路径仍严格拒绝并指引改用 `read`/`search`。
pub fn parse_inspect_args_in_workspace(
    raw: &str,
    allowed_programs: Option<&BTreeSet<String>>,
    workspace_cwd: Option<&Path>,
) -> Result<InspectCommandArgs, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid inspect_command arguments: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "inspect_command arguments must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "program" | "args" | "cwd") {
            return Err(format!("unknown inspect_command field: {key}"));
        }
    }
    let prog_raw = obj.get("program").and_then(Value::as_str).ok_or_else(|| {
        "program is required (one of: rg, git, wc, ls, stat, file, diff, find)".to_string()
    })?;
    let program = InspectProgram::parse(prog_raw).ok_or_else(|| {
        format!(
            "unsupported read-only inspect program '{prog_raw}' (allowed: rg, git, wc, ls, stat, file, diff, find)"
        )
    })?;
    if let Some(allowed) = allowed_programs
        && !allowed.contains(program.as_str())
    {
        return Err(format!(
            "Program '{}' is disabled in Plan mode settings; enable it in Settings -> Plan Mode or use built-in read/search tools.",
            program.as_str()
        ));
    }
    let raw_args = obj
        .get("args")
        .and_then(Value::as_array)
        .ok_or_else(|| "args must be an array of strings".to_string())?;
    if raw_args.len() > MAX_INSPECT_ARGS {
        return Err(format!("args exceeds max {MAX_INSPECT_ARGS} items"));
    }
    let canon_ws = workspace_cwd.and_then(|root| std::fs::canonicalize(root).ok());
    let mut args = Vec::with_capacity(raw_args.len());
    for item in raw_args {
        let s = item
            .as_str()
            .ok_or_else(|| "each entry in args must be a string".to_string())?;
        if s.chars().count() > MAX_INSPECT_ARG_CHARS {
            return Err(format!("argument exceeds {MAX_INSPECT_ARG_CHARS} chars"));
        }
        if s.contains('\0') || s.chars().any(|c| c.is_control() && c != '\t') {
            return Err("argument contains disallowed control characters".to_string());
        }
        let normalized = normalize_in_workspace_abs(s, workspace_cwd, canon_ws.as_deref())
            .unwrap_or_else(|| s.to_string());
        args.push(normalized);
    }
    let subdir = match obj.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            let normalized =
                normalize_in_workspace_abs(trimmed, workspace_cwd, canon_ws.as_deref())
                    .unwrap_or_else(|| trimmed.to_string());
            if normalized.is_empty() || normalized == "." {
                None
            } else {
                validate_workspace_relative_path(&normalized)?;
                Some(normalized)
            }
        }
        _ => return Err("cwd must be a workspace-relative directory string".to_string()),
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

/// 若 `raw` 为指向工作区内部的绝对路径且无 `..` 穿越，则归一化为工作区相对路径（根自身返回 `"."`）。
fn normalize_in_workspace_abs(
    raw: &str,
    workspace_cwd: Option<&Path>,
    canon_ws: Option<&Path>,
) -> Option<String> {
    let path = Path::new(raw);
    if !path.is_absolute() {
        return None;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let try_strip = |base: &Path| -> Option<String> {
        let rel = path.strip_prefix(base).ok()?;
        let rel_str = rel.to_string_lossy();
        if rel_str.is_empty() {
            Some(".".to_string())
        } else {
            Some(rel_str.into_owned())
        }
    };
    if let Some(root) = workspace_cwd
        && let Some(rel) = try_strip(root)
    {
        return Some(rel);
    }
    if let Some(canon) = canon_ws {
        if let Some(rel) = try_strip(canon) {
            return Some(rel);
        }
        if let Ok(canon_target) = std::fs::canonicalize(path)
            && let Ok(rel) = canon_target.strip_prefix(canon)
        {
            let rel_str = rel.to_string_lossy();
            return Some(if rel_str.is_empty() {
                ".".to_string()
            } else {
                rel_str.into_owned()
            });
        }
    }
    None
}

fn validate_workspace_relative_path(raw: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Err("path must not be empty".to_string());
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(format!(
            "absolute path '{raw}' is not allowed in inspect_command (inspect_command is workspace-confined; use `read` or `search` for paths outside the workspace)"
        ));
    }
    for comp in path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(format!(
                "path traversal '{raw}' is not allowed in inspect_command (inspect_command is workspace-confined; use `read` or `search` for paths outside the workspace)"
            ));
        }
    }
    Ok(())
}

/// `rg` 正向白名单：允许文件/行/命中计数与安全检索选项，禁止 `--pre` / 外部进程 / 越界路径。
fn validate_rg_args(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("rg requires at least one argument (e.g. --files or a pattern)".to_string());
    }
    const VALUE_FLAGS: &[&str] = &[
        "-g",
        "--glob",
        "-t",
        "--type",
        "-T",
        "--type-not",
        "-e",
        "--regexp",
        "-m",
        "--max-count",
        "--max-depth",
        "--sort",
        "-A",
        "-B",
        "-C",
    ];
    const BOOL_FLAGS: &[&str] = &[
        "-c",
        "--count",
        "--count-matches",
        "--files",
        "-l",
        "--files-with-matches",
        "--files-without-match",
        "-i",
        "--ignore-case",
        "-s",
        "--case-sensitive",
        "-S",
        "--smart-case",
        "-F",
        "--fixed-strings",
        "-w",
        "--word-regexp",
        "-n",
        "--line-number",
        "-N",
        "--no-line-number",
        "-H",
        "--with-filename",
        "-I",
        "--no-filename",
        "--hidden",
        "--no-ignore",
        "--stats",
    ];
    let mut i = 0usize;
    let mut after_double_dash = false;
    let mut saw_pattern = false;
    let mut is_files_only = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            if BOOL_FLAGS.contains(&arg.as_str()) {
                if arg == "--files" {
                    is_files_only = true;
                }
                i += 1;
                continue;
            }
            if VALUE_FLAGS.contains(&arg.as_str()) {
                let next = args
                    .get(i + 1)
                    .ok_or_else(|| format!("rg option '{arg}' requires a value"))?;
                if matches!(arg.as_str(), "-e" | "--regexp") {
                    saw_pattern = true;
                }
                if matches!(
                    arg.as_str(),
                    "-m" | "--max-count" | "--max-depth" | "-A" | "-B" | "-C"
                ) && next.parse::<u32>().is_err()
                {
                    return Err(format!("rg option '{arg}' requires an unsigned integer"));
                }
                if arg == "--sort"
                    && !matches!(
                        next.as_str(),
                        "none" | "path" | "modified" | "accessed" | "created"
                    )
                {
                    return Err(format!("disallowed rg --sort value '{next}'"));
                }
                i += 2;
                continue;
            }
            if let Some((flag, val)) = arg.split_once('=')
                && VALUE_FLAGS.contains(&flag)
            {
                if matches!(flag, "-e" | "--regexp") {
                    saw_pattern = true;
                }
                if matches!(
                    flag,
                    "-m" | "--max-count" | "--max-depth" | "-A" | "-B" | "-C"
                ) && val.parse::<u32>().is_err()
                {
                    return Err(format!("rg option '{flag}' requires an unsigned integer"));
                }
                if flag == "--sort"
                    && !matches!(val, "none" | "path" | "modified" | "accessed" | "created")
                {
                    return Err(format!("disallowed rg --sort value '{val}'"));
                }
                i += 1;
                continue;
            }
            return Err(format!(
                "disallowed rg option '{arg}' in read-only inspect_command"
            ));
        }
        // 位置参数：若尚未给 pattern 且非 `--files`，第一个位置参数为 pattern，其余为工作区内路径。
        if !is_files_only && !saw_pattern {
            saw_pattern = true;
        } else {
            validate_workspace_relative_path(arg)?;
        }
        i += 1;
    }
    Ok(())
}

/// `git` 正向白名单：仅允许只读查询子命令，禁止 `-c` / `--output` / `--ext-diff` / `--textconv` 及任何写子命令。
fn validate_git_args(args: &[String]) -> Result<(), String> {
    let sub = args.first().map(String::as_str).ok_or_else(|| {
        "git requires a read-only subcommand (status, diff, log, show, rev-parse, ls-files, blame, branch, worktree)"
            .to_string()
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
        return Err(format!(
            "disallowed git subcommand '{sub}' in read-only inspect_command (allowed: status, diff, log, show, rev-parse, ls-files, blame, branch, worktree list)"
        ));
    }
    if sub == "worktree" {
        let Some(action) = args.get(1).map(String::as_str) else {
            return Err("git worktree only allows 'list' in read-only inspect_command".to_string());
        };
        if action != "list" {
            return Err(format!(
                "disallowed git worktree action '{action}' in read-only inspect_command (only 'list' is allowed)"
            ));
        }
        for arg in args.iter().skip(2) {
            if !matches!(arg.as_str(), "--porcelain" | "-v" | "--verbose") {
                return Err(format!(
                    "disallowed git worktree list option '{arg}' in read-only inspect_command"
                ));
            }
        }
        return Ok(());
    }
    let bool_flags: &[&str] = match sub {
        "status" => &[
            "--short",
            "-s",
            "--porcelain",
            "--branch",
            "-b",
            "-u",
            "--untracked-files=no",
            "--untracked-files=normal",
            "--untracked-files=all",
        ],
        "diff" => &[
            "--stat",
            "--numstat",
            "--shortstat",
            "--name-only",
            "--name-status",
            "--cached",
            "--staged",
            "--no-ext-diff",
            "--no-textconv",
            "-U0",
            "-U1",
            "-U3",
            "--summary",
            "--check",
        ],
        "log" => &[
            "--oneline",
            "--stat",
            "--numstat",
            "--shortstat",
            "--name-only",
            "--name-status",
            "--no-merges",
            "--decorate",
            "--graph",
            "--first-parent",
            "--reverse",
        ],
        "show" => &[
            "--stat",
            "--numstat",
            "--shortstat",
            "--name-only",
            "--name-status",
            "--oneline",
            "--no-patch",
            "-s",
            "--no-ext-diff",
            "--no-textconv",
        ],
        "rev-parse" => &[
            "--abbrev-ref",
            "--short",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
            "--is-inside-work-tree",
            "--verify",
            "--symbolic-full-name",
        ],
        "ls-files" => &[
            "-c",
            "--cached",
            "-o",
            "--others",
            "-m",
            "--modified",
            "-d",
            "--deleted",
            "--exclude-standard",
            "-s",
            "--stage",
            "-u",
            "--unmerged",
        ],
        "blame" => &[
            "--porcelain",
            "--line-porcelain",
            "-n",
            "-e",
            "-s",
            "-w",
            "-c",
            "-l",
        ],
        "branch" => &[
            "--list",
            "-l",
            "-a",
            "--all",
            "-r",
            "--remotes",
            "-v",
            "-vv",
            "--verbose",
            "--show-current",
            "--merged",
            "--no-merged",
        ],
        _ => &[],
    };
    let value_flags: &[&str] = match sub {
        "log" => &[
            "-n",
            "--max-count",
            "--since",
            "--until",
            "--author",
            "--grep",
            "--format",
            "--pretty",
        ],
        "diff" => &["-U", "--unified"],
        "show" => &["--format", "--pretty", "-U", "--unified"],
        "blame" => &["-L"],
        "branch" => &["--contains", "--merged", "--no-merged", "--format"],
        _ => &[],
    };
    let mut i = 1usize;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            // 支持 `git log -5` 简写。
            if sub == "log" && arg.len() > 1 && arg[1..].chars().all(|c| c.is_ascii_digit()) {
                i += 1;
                continue;
            }
            if bool_flags.contains(&arg.as_str()) {
                i += 1;
                continue;
            }
            if value_flags.contains(&arg.as_str()) {
                if args.get(i + 1).is_none() {
                    return Err(format!("git {sub} option '{arg}' requires a value"));
                }
                i += 2;
                continue;
            }
            if let Some((flag, _)) = arg.split_once('=')
                && value_flags.contains(&flag)
            {
                i += 1;
                continue;
            }
            return Err(format!(
                "disallowed git {sub} option '{arg}' in read-only inspect_command"
            ));
        }
        // `git branch <name>` 无 `--list` 时会创建新分支，因此在只读模式严禁位置参数。
        if sub == "branch" {
            return Err(format!(
                "disallowed positional argument '{arg}' for read-only git branch (use query flags only)"
            ));
        }
        if after_double_dash {
            validate_workspace_relative_path(arg)?;
        } else if arg.starts_with('/')
            || arg == ".."
            || arg.starts_with("../")
            || arg.ends_with("/..")
            || arg.contains("/../")
            || arg.contains("\\..\\")
            || Path::new(arg)
                .components()
                .any(|c| matches!(c, Component::ParentDir))
        {
            return Err(format!("disallowed git argument '{arg}'"));
        }
        i += 1;
    }
    Ok(())
}

/// `wc` 正向白名单：允许计数旗标 + 至少一个工作区内相对文件路径。
fn validate_wc_args(args: &[String]) -> Result<(), String> {
    const BOOL_FLAGS: &[&str] = &[
        "-l", "-w", "-c", "-m", "--lines", "--words", "--bytes", "--chars",
    ];
    let mut files = 0usize;
    let mut after_double_dash = false;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            if BOOL_FLAGS.contains(&arg.as_str()) {
                continue;
            }
            return Err(format!(
                "disallowed wc option '{arg}' in read-only inspect_command"
            ));
        }
        validate_workspace_relative_path(arg)?;
        files += 1;
    }
    if files == 0 {
        return Err("wc requires at least one workspace-relative file path".to_string());
    }
    Ok(())
}

/// `ls` 正向白名单：允许常见只读列举短旗标（含合并短旗标如 `-la`）与工作区内相对路径。
fn validate_ls_args(args: &[String]) -> Result<(), String> {
    let mut after_double_dash = false;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') && arg != "-" {
            if arg == "--color=never" || arg == "--all" || arg == "--almost-all" {
                continue;
            }
            if arg.starts_with("--") {
                return Err(format!(
                    "disallowed ls option '{arg}' in read-only inspect_command"
                ));
            }
            if arg[1..].chars().all(|c| {
                matches!(
                    c,
                    'l' | 'a' | 'A' | '1' | 'h' | 'R' | 'd' | 't' | 'S' | 'r' | 'F'
                )
            }) {
                continue;
            }
            if matches!(arg.as_str(), "-maxdepth" | "--max-depth") {
                return Err(format!(
                    "disallowed ls option '{arg}' in read-only inspect_command; use program='find' with '-maxdepth' instead"
                ));
            }
            return Err(format!(
                "disallowed ls option '{arg}' in read-only inspect_command"
            ));
        }
        validate_workspace_relative_path(arg)?;
    }
    Ok(())
}

/// `stat` 正向白名单：允许只读元数据旗标 + 至少一个工作区内相对路径。
fn validate_stat_args(args: &[String]) -> Result<(), String> {
    const BOOL_FLAGS: &[&str] = &["-L", "-x", "-s"];
    const VALUE_FLAGS: &[&str] = &["-c", "-f"];
    let mut i = 0usize;
    let mut files = 0usize;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            if BOOL_FLAGS.contains(&arg.as_str()) {
                i += 1;
                continue;
            }
            if VALUE_FLAGS.contains(&arg.as_str()) {
                if args.get(i + 1).is_none() {
                    return Err(format!("stat option '{arg}' requires a value"));
                }
                i += 2;
                continue;
            }
            return Err(format!(
                "disallowed stat option '{arg}' in read-only inspect_command"
            ));
        }
        validate_workspace_relative_path(arg)?;
        files += 1;
        i += 1;
    }
    if files == 0 {
        return Err("stat requires at least one workspace-relative path".to_string());
    }
    Ok(())
}

/// `file` 正向白名单：允许类型/MIME 探测旗标 + 至少一个工作区内相对路径。
fn validate_file_args(args: &[String]) -> Result<(), String> {
    const BOOL_FLAGS: &[&str] = &[
        "-b",
        "--brief",
        "-i",
        "--mime",
        "--mime-type",
        "--mime-encoding",
        "-L",
    ];
    let mut files = 0usize;
    let mut after_double_dash = false;
    for arg in args {
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            if BOOL_FLAGS.contains(&arg.as_str()) {
                continue;
            }
            return Err(format!(
                "disallowed file option '{arg}' in read-only inspect_command"
            ));
        }
        validate_workspace_relative_path(arg)?;
        files += 1;
    }
    if files == 0 {
        return Err("file requires at least one workspace-relative path".to_string());
    }
    Ok(())
}

/// `diff` 正向白名单：允许只读文本比对旗标 + 至少两个工作区内相对路径。
fn validate_diff_args(args: &[String]) -> Result<(), String> {
    const BOOL_FLAGS: &[&str] = &[
        "-u",
        "-r",
        "-q",
        "--brief",
        "-w",
        "-b",
        "-B",
        "-i",
        "--unified",
    ];
    let mut i = 0usize;
    let mut files = 0usize;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
        if !after_double_dash && arg.starts_with('-') {
            if BOOL_FLAGS.contains(&arg.as_str()) {
                i += 1;
                continue;
            }
            if arg == "-U" {
                let Some(next) = args.get(i + 1) else {
                    return Err("diff option '-U' requires an unsigned integer".to_string());
                };
                if next.parse::<u32>().is_err() {
                    return Err("diff option '-U' requires an unsigned integer".to_string());
                }
                i += 2;
                continue;
            }
            if let Some(rest) = arg.strip_prefix("-U")
                && !rest.is_empty()
                && rest.parse::<u32>().is_ok()
            {
                i += 1;
                continue;
            }
            return Err(format!(
                "disallowed diff option '{arg}' in read-only inspect_command"
            ));
        }
        validate_workspace_relative_path(arg)?;
        files += 1;
        i += 1;
    }
    if files < 2 {
        return Err("diff requires two workspace-relative paths to compare".to_string());
    }
    Ok(())
}

/// `find` 正向白名单：允许只读遍历与过滤谓词，严格禁止 `-exec`/`-execdir`/`-ok`/`-delete`/`-fprint*`/`-fls`。
fn validate_find_args(args: &[String]) -> Result<(), String> {
    const BOOL_PREDICATES: &[&str] =
        &["-empty", "-not", "!", "-o", "-a", "-print", "-ls", "(", ")"];
    const VALUE_PREDICATES: &[&str] = &[
        "-maxdepth",
        "-mindepth",
        "-type",
        "-name",
        "-iname",
        "-path",
        "-ipath",
        "-size",
    ];
    let mut i = 0usize;
    let mut in_expr = false;
    let mut after_double_dash = false;
    while i < args.len() {
        let arg = &args[i];
        if !in_expr && !after_double_dash && arg == "--" {
            after_double_dash = true;
            i += 1;
            continue;
        }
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
            return Err(format!(
                "disallowed find action '{arg}' in read-only inspect_command"
            ));
        }
        if !in_expr && !arg.starts_with('-') && arg != "!" && arg != "(" && arg != ")" {
            validate_workspace_relative_path(arg)?;
            i += 1;
            continue;
        }
        in_expr = true;
        if BOOL_PREDICATES.contains(&arg.as_str()) {
            i += 1;
            continue;
        }
        if VALUE_PREDICATES.contains(&arg.as_str()) {
            let Some(next) = args.get(i + 1) else {
                return Err(format!("find predicate '{arg}' requires a value"));
            };
            if matches!(arg.as_str(), "-maxdepth" | "-mindepth") && next.parse::<u32>().is_err() {
                return Err(format!(
                    "find predicate '{arg}' requires an unsigned integer"
                ));
            }
            if arg == "-type" && !matches!(next.as_str(), "f" | "d" | "l") {
                return Err(format!(
                    "disallowed find -type value '{next}' (allowed: f, d, l)"
                ));
            }
            i += 2;
            continue;
        }
        return Err(format!(
            "disallowed find argument '{arg}' in read-only inspect_command"
        ));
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

/// 收集参数中所有显式路径参数，用于运行期符号链接/工作区边界核验。
fn collect_path_args(parsed: &InspectCommandArgs) -> Vec<&str> {
    let mut paths = Vec::new();
    match parsed.program {
        InspectProgram::Rg => {
            const VALUE_FLAGS: &[&str] = &[
                "-g",
                "--glob",
                "-t",
                "--type",
                "-T",
                "--type-not",
                "-e",
                "--regexp",
                "-m",
                "--max-count",
                "--max-depth",
                "--sort",
                "-A",
                "-B",
                "-C",
            ];
            let mut i = 0usize;
            let mut after_double_dash = false;
            let mut saw_pattern = false;
            let mut is_files_only = false;
            while i < parsed.args.len() {
                let arg = &parsed.args[i];
                if !after_double_dash && arg == "--" {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                if !after_double_dash && arg.starts_with('-') {
                    if arg == "--files" {
                        is_files_only = true;
                        i += 1;
                        continue;
                    }
                    if VALUE_FLAGS.contains(&arg.as_str()) {
                        if matches!(arg.as_str(), "-e" | "--regexp") {
                            saw_pattern = true;
                        }
                        i += 2;
                        continue;
                    }
                    if let Some((flag, _)) = arg.split_once('=')
                        && matches!(flag, "-e" | "--regexp")
                    {
                        saw_pattern = true;
                    }
                    i += 1;
                    continue;
                }
                if !is_files_only && !saw_pattern {
                    saw_pattern = true;
                } else {
                    paths.push(arg.as_str());
                }
                i += 1;
            }
        }
        InspectProgram::Git => {
            let mut after_double_dash = false;
            for arg in parsed.args.iter().skip(1) {
                if !after_double_dash && arg == "--" {
                    after_double_dash = true;
                    continue;
                }
                if after_double_dash {
                    paths.push(arg.as_str());
                }
            }
        }
        InspectProgram::Wc | InspectProgram::Ls | InspectProgram::File | InspectProgram::Diff => {
            let mut after_double_dash = false;
            let mut i = 0usize;
            while i < parsed.args.len() {
                let arg = &parsed.args[i];
                if !after_double_dash && arg == "--" {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                if !after_double_dash && arg.starts_with('-') {
                    if parsed.program == InspectProgram::Diff && arg == "-U" {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                paths.push(arg.as_str());
                i += 1;
            }
        }
        InspectProgram::Stat => {
            let mut after_double_dash = false;
            let mut i = 0usize;
            while i < parsed.args.len() {
                let arg = &parsed.args[i];
                if !after_double_dash && arg == "--" {
                    after_double_dash = true;
                    i += 1;
                    continue;
                }
                if !after_double_dash && arg.starts_with('-') {
                    if matches!(arg.as_str(), "-c" | "-f") {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    continue;
                }
                paths.push(arg.as_str());
                i += 1;
            }
        }
        InspectProgram::Find => {
            for arg in &parsed.args {
                if arg.starts_with('-') || arg == "!" || arg == "(" || arg == ")" {
                    break;
                }
                paths.push(arg.as_str());
            }
        }
    }
    paths
}

/// 核验所有显式路径参数及其祖先不通过符号链接逃逸工作区根目录。
fn verify_paths_within_workspace(
    effective_cwd: &Path,
    canon_root: &Path,
    parsed: &InspectCommandArgs,
) -> Result<(), String> {
    for raw in collect_path_args(parsed) {
        let joined = effective_cwd.join(raw);
        let mut cursor = effective_cwd.to_path_buf();
        for comp in Path::new(raw).components() {
            if let Component::Normal(part) = comp {
                cursor.push(part);
                if std::fs::symlink_metadata(&cursor).is_ok() {
                    let canon = std::fs::canonicalize(&cursor).map_err(|_| {
                        format!("inspect_command path '{raw}' cannot be resolved inside workspace")
                    })?;
                    if !canon.starts_with(canon_root) {
                        return Err(format!(
                            "inspect_command path '{raw}' resolves outside workspace root"
                        ));
                    }
                }
            }
        }
        if std::fs::symlink_metadata(&joined).is_ok() {
            let canon = std::fs::canonicalize(&joined).map_err(|_| {
                format!("inspect_command path '{raw}' cannot be resolved inside workspace")
            })?;
            if !canon.starts_with(canon_root) {
                return Err(format!(
                    "inspect_command path '{raw}' resolves outside workspace root"
                ));
            }
        }
    }
    Ok(())
}

/// 从 `PATH` 的绝对目录中解析受控程序，拒绝工作区内或相对路径下的同名二进制劫持。
fn resolve_trusted_program(program: InspectProgram, canon_root: &Path) -> Result<PathBuf, String> {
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
                && canon_dir.starts_with(canon_root)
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
        "trusted binary for '{}' not found on PATH; use built-in read/search tools instead",
        bin
    ))
}

/// 组装实际传给目标程序的受控参数（Git 自动注入安全配置与 `--no-ext-diff --no-textconv`）。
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
        // macOS BSD find 要求起始路径位于谓词之前；若调用方省略起始路径（如 `find -maxdepth 4 -type d`），
        // 自动补 `"."` 保持与 GNU find 行为一致，避免返回 `illegal option -- m`。
        let first_non_sep = parsed
            .args
            .iter()
            .find(|a| a.as_str() != "--")
            .map(String::as_str);
        let missing_start_path = match first_non_sep {
            None => true,
            Some(first) => first.starts_with('-') || matches!(first, "!" | "(" | ")"),
        };
        if missing_start_path {
            argv.push(OsString::from("."));
        }
        for arg in &parsed.args {
            if arg == "--" {
                continue;
            }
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
            // 再探测 1 字节确认是否确实还有更多输出。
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
        match parse_inspect_args_in_workspace(raw_arguments, allowed_programs, Some(workspace_cwd))
        {
            Ok(args) => args,
            Err(msg) => {
                return ToolFailure::new(ToolErrorCode::InvalidArguments, msg)
                    .into_result(Vec::new());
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
            let joined = workspace_cwd.join(sub);
            match std::fs::canonicalize(&joined) {
                Ok(canon) if canon.starts_with(&canon_root) && canon.is_dir() => canon,
                _ => {
                    return ToolFailure::new(
                        ToolErrorCode::PermissionDenied,
                        format!(
                            "inspect_command cwd '{sub}' is outside workspace or not a directory"
                        ),
                    )
                    .into_result(Vec::new());
                }
            }
        }
        None => canon_root.clone(),
    };
    if let Err(msg) = verify_paths_within_workspace(&effective_cwd, &canon_root, &parsed) {
        return ToolFailure::new(ToolErrorCode::PermissionDenied, msg).into_result(Vec::new());
    }
    let trusted_program = match resolve_trusted_program(parsed.program, &canon_root) {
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
                    "read-only sandbox unavailable for inspect_command ({err}); use built-in read/search tools instead"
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
                    "failed to spawn '{}' ({err}); use built-in read/search tools instead",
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
    out
}

#[cfg(test)]
mod tests;
