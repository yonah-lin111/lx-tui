//! 受限只读查询命令工具（`inspect_command`）：供 Plan 模式与只读 Explorer 共用。
//!
//! 安全契约（design §4.3）：
//! - 参数为结构化 `{ program, args, cwd? }`，绝不经 shell 拼接；
//! - 仅支持 `rg`、`git`（限 `status` / `diff` / `log`）、`wc` 三个程序的正向参数子集；
//! - 禁止管道、重定向、解释器、预处理器（`rg --pre`）、配置注入（`git -c` / `--exec-path` /
//!   `--ext-diff` / `--output` / `--textconv`）、路径逃逸（`..` 或工作区外绝对路径）；
//! - 固定关闭 pager / external diff / optional locks / interactive prompt，带硬超时与 64 KiB 输出截断。

use std::path::{Component, Path};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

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
}

impl InspectProgram {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Rg => "rg",
            Self::Git => "git",
            Self::Wc => "wc",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "rg" => Some(Self::Rg),
            "git" => Some(Self::Git),
            "wc" => Some(Self::Wc),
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

/// 严格解析并正向校验 `inspect_command` 参数（白名单，绝不接受 shell 字符串或逃逸路径）。
pub fn parse_inspect_args(raw: &str) -> Result<InspectCommandArgs, String> {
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
    let prog_raw = obj
        .get("program")
        .and_then(Value::as_str)
        .ok_or_else(|| "program is required (one of: rg, git, wc)".to_string())?;
    let program = InspectProgram::parse(prog_raw).ok_or_else(|| {
        format!("unsupported read-only inspect program '{prog_raw}' (allowed: rg, git, wc)")
    })?;
    let raw_args = obj
        .get("args")
        .and_then(Value::as_array)
        .ok_or_else(|| "args must be an array of strings".to_string())?;
    if raw_args.len() > MAX_INSPECT_ARGS {
        return Err(format!("args exceeds max {MAX_INSPECT_ARGS} items"));
    }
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
        args.push(s.to_string());
    }
    let subdir = match obj.get("cwd") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "." {
                None
            } else {
                validate_workspace_relative_path(trimmed)?;
                Some(trimmed.to_string())
            }
        }
        _ => return Err("cwd must be a workspace-relative directory string".to_string()),
    };

    match program {
        InspectProgram::Rg => validate_rg_args(&args)?,
        InspectProgram::Git => validate_git_args(&args)?,
        InspectProgram::Wc => validate_wc_args(&args)?,
    }

    Ok(InspectCommandArgs {
        program,
        args,
        subdir,
    })
}

fn validate_workspace_relative_path(raw: &str) -> Result<(), String> {
    if raw.is_empty() {
        return Err("path must not be empty".to_string());
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        return Err(format!(
            "absolute path '{raw}' is not allowed in inspect_command"
        ));
    }
    for comp in path.components() {
        if matches!(
            comp,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        ) {
            return Err(format!(
                "path traversal '{raw}' is not allowed in inspect_command"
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

/// `git` 正向白名单：仅允许 `status` / `diff` / `log` 子命令，禁止 `-c` / `--output` / `--ext-diff` / `--textconv`。
fn validate_git_args(args: &[String]) -> Result<(), String> {
    let sub = args
        .first()
        .map(String::as_str)
        .ok_or_else(|| "git requires a read-only subcommand (status, diff, or log)".to_string())?;
    if !matches!(sub, "status" | "diff" | "log") {
        return Err(format!(
            "disallowed git subcommand '{sub}' in read-only inspect_command (allowed: status, diff, log)"
        ));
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
        if after_double_dash {
            validate_workspace_relative_path(arg)?;
        } else if arg.starts_with('/')
            || arg.contains("..")
                && !arg.contains("...")
                && Path::new(arg)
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

/// 执行已校验的只读查询命令（直接 execve，不经 shell，固定工作区边界与受控环境）。
pub async fn execute_inspect_command(
    workspace_cwd: &Path,
    raw_arguments: &str,
) -> ToolExecutionResult {
    let parsed = match parse_inspect_args(raw_arguments) {
        Ok(args) => args,
        Err(msg) => {
            return ToolFailure::new(ToolErrorCode::InvalidArguments, msg).into_result(Vec::new());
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

    let mut cmd = tokio::process::Command::new(parsed.program.as_str());
    cmd.current_dir(&effective_cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if parsed.program == InspectProgram::Git {
        cmd.env("GIT_PAGER", "cat")
            .env("GIT_EXTERNAL_DIFF", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "-c",
                "core.pager=cat",
                "-c",
                "diff.external=",
                "-c",
                "diff.textconv=",
                "--no-optional-locks",
            ]);
    }
    cmd.args(&parsed.args);

    let start = Instant::now();
    let child = match cmd.spawn() {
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
    let output_res = tokio::time::timeout(
        Duration::from_millis(INSPECT_TIMEOUT_MS),
        child.wait_with_output(),
    )
    .await;
    let duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let output = match output_res {
        Ok(Ok(out)) => out,
        Ok(Err(err)) => {
            return ToolFailure::new(
                ToolErrorCode::Io,
                format!("inspect_command I/O error: {err}"),
            )
            .into_result(Vec::new());
        }
        Err(_) => {
            return ToolFailure::new(
                ToolErrorCode::Io,
                format!("inspect_command timed out after {INSPECT_TIMEOUT_MS}ms"),
            )
            .into_result(Vec::new());
        }
    };

    let mut combined = output.stdout;
    if !output.stderr.is_empty() {
        if !combined.is_empty() && !combined.ends_with(b"\n") {
            combined.push(b'\n');
        }
        combined.extend_from_slice(&output.stderr);
    }
    let truncated = combined.len() > MAX_INSPECT_OUTPUT_BYTES;
    if truncated {
        combined.truncate(MAX_INSPECT_OUTPUT_BYTES);
    }
    let text = String::from_utf8_lossy(&combined).into_owned();
    let exit_code = output.status.code().unwrap_or(-1);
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
