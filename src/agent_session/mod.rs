//! 外部/内部 Agent 会话发现、resume 命令构建与动态切会话匹配引擎。
//!
//! 依赖边界：不依赖 `app/`、`ui/`、`event/`；所有外部存储均只读访问。

pub mod discovery;
pub mod matcher;

#[cfg(test)]
mod tests;

use crate::detect::AgentKind;

/// 发现到的单个 Agent 会话摘要。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSessionSummary {
    /// 原生会话 ID（如 `ses_...` / UUID）。
    pub id: String,
    /// 可读会话标题（无标题为 None）。
    pub title: Option<String>,
    /// 最近更新时间戳（Unix 毫秒）。
    pub updated_at_ms: i64,
    /// 最近查看/打开时间戳（Unix 毫秒，部分 Agent 如 OpenCode `session_v2` 提供）。
    pub viewed_at_ms: Option<i64>,
}

impl AgentSessionSummary {
    /// 综合活跃时间戳：同时考虑查看时刻与更新时刻（用于检测切会话）。
    pub fn activity_ts_ms(&self) -> i64 {
        self.viewed_at_ms
            .unwrap_or(self.updated_at_ms)
            .max(self.updated_at_ms)
    }
}

/// 将单个命令参数安全转义进 shell 命令行，防止特殊字符注入。
pub fn shell_quote_arg(arg: &str) -> String {
    #[cfg(windows)]
    {
        if !arg.is_empty()
            && arg
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':' | '@'))
        {
            return arg.to_string();
        }
        format!("\"{}\"", arg.replace('"', "\\\""))
    }
    #[cfg(not(windows))]
    {
        if !arg.is_empty()
            && arg.chars().all(|ch| {
                ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | ':' | '@')
            })
        {
            return arg.to_string();
        }
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

/// 分词辅助：Windows 保留双引号内反斜杠字面量，Unix 按 POSIX shlex 解析，失败回退空白切分。
fn split_command_tokens(command: &str) -> Vec<String> {
    #[cfg(windows)]
    {
        split_windows_command_tokens(command)
    }
    #[cfg(not(windows))]
    {
        shlex::split(command)
            .unwrap_or_else(|| command.split_whitespace().map(str::to_string).collect())
    }
}

/// Windows 命令行分词：双引号内保留 `\` 路径分隔符字面量（仅 `\"` 视为转义双引号），
/// 与 `platform::shell_quote_path` / `shell_quote_arg` 的 Windows 引号规则保持对称。
#[cfg_attr(not(windows), allow(dead_code))]
fn split_windows_command_tokens(command: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut has_token = false;
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            '\\' if in_quotes && chars.peek() == Some(&'"') => {
                let _ = chars.next();
                current.push('"');
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    tokens.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        tokens.push(current);
    }
    tokens
}

/// 将 token 切片重新拼成 shell 命令，保留带空格参数的引号。
fn join_command_tokens(tokens: &[String]) -> String {
    tokens
        .iter()
        .map(|token| shell_quote_arg(token))
        .collect::<Vec<_>>()
        .join(" ")
}

/// 判断基础命令中是否已经包含 `chat` / `agent` 子命令（专用于 `lx`）。
fn command_has_lx_chat_subcommand(tokens: &[String]) -> bool {
    tokens.iter().skip(1).any(|tok| {
        let lower = tok.to_ascii_lowercase();
        lower == "chat" || lower == "agent"
    })
}

/// 判断首 token 是否是专职独立对话二进制 `lxc`（无需再拼 `chat` 子命令）。
fn command_is_lxc_binary(tokens: &[String]) -> bool {
    tokens.first().is_some_and(|raw| {
        let base = raw
            .rsplit(['/', '\\'])
            .find(|part| !part.is_empty())
            .unwrap_or(raw)
            .trim()
            .to_ascii_lowercase();
        let stem = base
            .strip_suffix(".exe")
            .or_else(|| base.strip_suffix(".cmd"))
            .or_else(|| base.strip_suffix(".bat"))
            .unwrap_or(&base);
        stem == "lxc"
    })
}

/// 从已保存的终端命令中剥离旧的带值 session resume 参数，还原干净基础命令。
///
/// 无值交互标记（如 `claude --resume`）在无绑定会话时保留，供用户保留原选择器模式。
pub fn strip_resume_args(kind: AgentKind, command: &str) -> String {
    strip_resume_args_inner(kind, command, false)
}

/// 绑定或恢复具体 `session_id` 前的彻底去参：除带值恢复参数外，额外剥离无值 `resume` / `--resume`
/// 及冲突的 `-c` / `--continue`，防止拼出 `codex resume resume <id>` 或 `claude --continue --resume <id>`。
fn strip_resume_args_for_rebind(kind: AgentKind, command: &str) -> String {
    strip_resume_args_inner(kind, command, true)
}

fn strip_resume_args_inner(kind: AgentKind, command: &str, strip_bare_flags: bool) -> String {
    let tokens = split_command_tokens(command);
    if tokens.is_empty() {
        return String::new();
    }
    let mut kept = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i].as_str();
        // 跳过第 0 个 token（可执行文件名），避免误伤名为 `resume` 的路径段。
        if i > 0 {
            let has_value = tokens.get(i + 1).is_some_and(|next| !next.starts_with('-'));
            match kind {
                AgentKind::Lx | AgentKind::OpenCode => {
                    if matches!(tok, "-s" | "--session") {
                        if has_value {
                            i += 2;
                            continue;
                        }
                        if strip_bare_flags {
                            i += 1;
                            continue;
                        }
                    }
                    if tok.starts_with("--session=") || tok.starts_with("-s=") {
                        i += 1;
                        continue;
                    }
                    if strip_bare_flags
                        && kind == AgentKind::OpenCode
                        && matches!(tok, "-c" | "--continue")
                    {
                        i += 1;
                        continue;
                    }
                }
                AgentKind::Codex => {
                    if tok == "resume" {
                        if let Some(next) = tokens.get(i + 1)
                            && (!next.starts_with('-') || next == "--last")
                        {
                            i += 2;
                            continue;
                        }
                        if strip_bare_flags {
                            i += 1;
                            if tokens.get(i).is_some_and(|next| next == "--all") {
                                i += 1;
                            }
                            continue;
                        }
                    }
                }
                AgentKind::Claude => {
                    if matches!(tok, "-r" | "--resume") {
                        if has_value {
                            i += 2;
                            continue;
                        }
                        if strip_bare_flags {
                            i += 1;
                            continue;
                        }
                    }
                    if tok.starts_with("--resume=") || tok.starts_with("-r=") {
                        i += 1;
                        continue;
                    }
                    if strip_bare_flags && matches!(tok, "-c" | "--continue") {
                        i += 1;
                        continue;
                    }
                }
                AgentKind::Antigravity => {
                    if tok == "--conversation" {
                        if has_value {
                            i += 2;
                            continue;
                        }
                        if strip_bare_flags {
                            i += 1;
                            continue;
                        }
                    }
                    if tok.starts_with("--conversation=") {
                        i += 1;
                        continue;
                    }
                    if strip_bare_flags && matches!(tok, "-c" | "--continue") {
                        i += 1;
                        continue;
                    }
                }
            }
        }
        kept.push(tokens[i].clone());
        i += 1;
    }
    join_command_tokens(&kept)
}

/// 校验并清理 session ID（禁止空白与控制字符）。
pub fn sanitize_session_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// 从运行中进程 `argv` 解析显式传入的 resume session ID（例如 `claude --resume <id>`）。
pub fn parse_session_from_argv(kind: AgentKind, argv: &[String]) -> Option<String> {
    if argv.is_empty() {
        return None;
    }
    // 若 argv[0] 是 node/bun/python 等包装运行时，跳过到脚本参数之后再解析 flag。
    let start_idx = if is_wrapper_argv0(&argv[0]) {
        argv.iter()
            .enumerate()
            .skip(1)
            .find(|(_, arg)| !arg.starts_with('-'))
            .map(|(idx, _)| idx + 1)
            .unwrap_or(1)
    } else {
        1
    };
    let args = argv.get(start_idx..)?;
    let mut i = 0;
    while i < args.len() {
        let tok = args[i].as_str();
        match kind {
            AgentKind::Lx | AgentKind::OpenCode => {
                if matches!(tok, "-s" | "--session")
                    && let Some(val) = args.get(i + 1).filter(|v| !v.starts_with('-'))
                {
                    return sanitize_session_id(val);
                }
                if let Some(val) = tok
                    .strip_prefix("--session=")
                    .or_else(|| tok.strip_prefix("-s="))
                {
                    return sanitize_session_id(val);
                }
            }
            AgentKind::Codex => {
                if tok == "resume"
                    && let Some(candidate) = args.get(i + 1)
                    && !candidate.starts_with('-')
                {
                    return sanitize_session_id(candidate);
                }
            }
            AgentKind::Claude => {
                if matches!(tok, "-r" | "--resume")
                    && let Some(val) = args.get(i + 1).filter(|v| !v.starts_with('-'))
                {
                    return sanitize_session_id(val);
                }
                if let Some(val) = tok
                    .strip_prefix("--resume=")
                    .or_else(|| tok.strip_prefix("-r="))
                {
                    return sanitize_session_id(val);
                }
            }
            AgentKind::Antigravity => {
                if tok == "--conversation"
                    && let Some(val) = args.get(i + 1).filter(|v| !v.starts_with('-'))
                {
                    return sanitize_session_id(val);
                }
                if let Some(val) = tok.strip_prefix("--conversation=") {
                    return sanitize_session_id(val);
                }
            }
        }
        i += 1;
    }
    None
}

fn is_wrapper_argv0(argv0: &str) -> bool {
    let base = argv0
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(argv0)
        .trim_start_matches('-')
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    matches!(
        base,
        "node" | "bun" | "deno" | "env" | "sh" | "bash" | "zsh"
    ) || base.starts_with("python")
}

/// 按 Agent 种类拼接带 `session_id` 的安全恢复命令；若无有效 `session_id` 则返回干净基础命令。
pub fn build_resume_command(
    kind: AgentKind,
    base_command: &str,
    session_id: Option<&str>,
) -> String {
    let valid_id = session_id.and_then(sanitize_session_id);
    let stripped = if valid_id.is_some() {
        strip_resume_args_for_rebind(kind, base_command)
    } else {
        strip_resume_args(kind, base_command)
    };
    let base = if stripped.is_empty() {
        crate::detect::launch_names(kind)
            .first()
            .copied()
            .unwrap_or_default()
            .to_string()
    } else {
        stripped
    };
    let Some(id) = valid_id else {
        return base;
    };
    let quoted = shell_quote_arg(&id);
    match kind {
        AgentKind::Lx => {
            let tokens = split_command_tokens(&base);
            if command_is_lxc_binary(&tokens) || command_has_lx_chat_subcommand(&tokens) {
                format!("{base} --session {quoted}")
            } else {
                let mut rebuilt = tokens;
                if rebuilt.is_empty() {
                    format!("{base} chat --session {quoted}")
                } else {
                    rebuilt.insert(1, "chat".to_string());
                    let prefix = join_command_tokens(&rebuilt);
                    format!("{prefix} --session {quoted}")
                }
            }
        }
        AgentKind::OpenCode => format!("{base} -s {quoted}"),
        AgentKind::Codex => format!("{base} resume {quoted}"),
        AgentKind::Claude => format!("{base} --resume {quoted}"),
        AgentKind::Antigravity => format!("{base} --conversation {quoted}"),
    }
}
