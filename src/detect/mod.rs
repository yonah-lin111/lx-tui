//! Agent 探测：前台进程名定身份、终端尾部文本定状态；安装探测经 platform 层查 PATH。

/// 支持识别的 Agent 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
    /// lx 自身：工作区窗格终端里启动的独立 `lx` 对话窗口。
    Lx,
    Claude,
    Codex,
    Gemini,
    Antigravity,
    OpenCode,
    Cursor,
    Pi,
    Kimi,
}

/// Agent 运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentState {
    /// 空闲就绪（提示符可见，等待用户输入）。
    Idle,
    /// 运行中（模型生成、执行工具或命令）。
    Working,
    /// 阻塞卡点（等待权限确认、工具调用或选项回答）。
    Blocked,
    /// 普通 Shell / 未识别程序。
    Unknown,
}

/// 窗格内的 Agent 状态快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneAgentSnapshot {
    pub kind: AgentKind,
    pub state: AgentState,
    /// 终端 OSC 标题（Agent 自行设置）；无标题为 None。
    pub title: Option<String>,
}

/// 状态仲裁扫描的尾部行数上限：Agent 状态提示总在屏幕尾部。
pub const STATE_TAIL_LINES: usize = 24;

/// 支持识别的 Agent 全量顺序：进程识别、安装探测与新建弹窗共用，避免各处枚举漂移。
pub const ALL_AGENT_KINDS: [AgentKind; 9] = [
    AgentKind::Lx,
    AgentKind::Claude,
    AgentKind::Codex,
    AgentKind::Gemini,
    AgentKind::Antigravity,
    AgentKind::OpenCode,
    AgentKind::Cursor,
    AgentKind::Pi,
    AgentKind::Kimi,
];

/// 启动命令候选名（按优先级）：进程识别、安装探测与新建弹窗共用同一张表。
pub const fn launch_names(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Lx => &["lx", "lx-tui"],
        AgentKind::Claude => &["claude", "claude-code"],
        AgentKind::Codex => &["codex"],
        AgentKind::Gemini => &["gemini", "gemini-cli"],
        AgentKind::Antigravity => &["agy", "antigravity", "antigravity-cli"],
        AgentKind::OpenCode => &["opencode", "opencode2", "open-code"],
        AgentKind::Cursor => &["cursor-agent", "cursor"],
        AgentKind::Pi => &["pi", "pi-coding-agent"],
        AgentKind::Kimi => &["kimi", "kimi-code"],
    }
}

/// PATH 中已安装的 CLI Agent：种类与命中的可执行文件名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledAgent {
    pub kind: AgentKind,
    /// PATH 中实际命中的候选名（如 `opencode2`），直接作为 shell 命令写入。
    pub command: String,
}

/// 扫描 PATH 中已安装的 CLI Agent：按 [`ALL_AGENT_KINDS`] 固定顺序，每种至多一条。
pub fn installed_agents() -> Vec<InstalledAgent> {
    installed_agents_with(crate::platform::find_executable)
}

/// New agent 弹窗使用的安装列表：PATH 未命中 `lx` 时用当前可执行文件兜底，
/// 保证从 `cargo run` 启动的开发版也能一键新建 `lx` 窗口。
pub fn installed_agents_with_builtin_lx() -> Vec<InstalledAgent> {
    with_builtin_lx(installed_agents(), std::env::current_exe().ok())
}

/// 兜底逻辑的纯函数骨架：`exe` 为 None（无法读取当前可执行文件）时不追加。
fn with_builtin_lx(
    mut agents: Vec<InstalledAgent>,
    exe: Option<std::path::PathBuf>,
) -> Vec<InstalledAgent> {
    if agents.iter().any(|agent| agent.kind == AgentKind::Lx) {
        return agents;
    }
    let Some(exe) = exe else {
        return agents;
    };
    agents.insert(
        0,
        InstalledAgent {
            kind: AgentKind::Lx,
            command: format!("{} chat", crate::platform::shell_quote_path(&exe)),
        },
    );
    agents
}

/// 安装探测的纯函数骨架：`find` 注入查找策略，测试不依赖开发机 PATH。
fn installed_agents_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, std::path::PathBuf)>,
) -> Vec<InstalledAgent> {
    ALL_AGENT_KINDS
        .iter()
        .filter_map(|kind| {
            let (command, _path) = find(launch_names(*kind))?;
            Some(InstalledAgent {
                kind: *kind,
                command,
            })
        })
        .collect()
}

/// 进程名识别 Agent 身份：按基名匹配，忽略大小写与脚本包装扩展名。
pub fn identify_agent(process_name: &str) -> Option<AgentKind> {
    let name = normalized_process_name(process_name);
    ALL_AGENT_KINDS
        .into_iter()
        .find(|kind| launch_names(*kind).contains(&name.as_str()))
}

/// 由前台进程名与终端尾部行构造快照；进程不是已知 Agent 时返回 None。
pub fn pane_agent_snapshot(
    process_name: &str,
    lines: &[String],
    title: Option<&str>,
) -> Option<PaneAgentSnapshot> {
    let kind = identify_agent(process_name)?;
    Some(PaneAgentSnapshot {
        kind,
        state: arbitrate_state(kind, lines),
        title: title.map(str::to_string),
    })
}

/// 由终端尾部行仲裁 Agent 状态：阻塞优先于运行，两者都不明显时为空闲。
pub fn arbitrate_state(kind: AgentKind, lines: &[String]) -> AgentState {
    let tail = Tail::new(lines);
    if tail.blocked(kind) {
        AgentState::Blocked
    } else if tail.working(kind) {
        AgentState::Working
    } else {
        AgentState::Idle
    }
}

/// 进程名归一化：取路径基名、去脚本文本扩展名、转小写。
fn normalized_process_name(process_name: &str) -> String {
    let basename = process_name
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(process_name);
    let mut name = basename.trim().to_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".ps1", ".js", ".mjs", ".cjs"] {
        if let Some(stripped) = name.strip_suffix(suffix) {
            name = stripped.to_string();
            break;
        }
    }
    name
}

/// 尾部行视图：小写聚合文本用于 contains 匹配，行扫描用于形态匹配。
struct Tail<'a> {
    lines: &'a [String],
    lower: String,
}

impl<'a> Tail<'a> {
    fn new(lines: &'a [String]) -> Self {
        Self {
            lines,
            lower: lines.join("\n").to_lowercase(),
        }
    }

    fn has(&self, needle: &str) -> bool {
        self.lower.contains(needle)
    }

    fn any_has(&self, needles: &[&str]) -> bool {
        needles.iter().any(|needle| self.has(needle))
    }

    fn has_all(&self, needles: &[&str]) -> bool {
        needles.iter().all(|needle| self.has(needle))
    }

    /// 阻塞卡点提示。
    fn blocked(&self, kind: AgentKind) -> bool {
        match kind {
            AgentKind::Lx => self.lx_blocked(),
            AgentKind::Claude => self.any_has(&[
                "esc to cancel",
                "waiting for permission",
                "do you want to proceed",
            ]),
            AgentKind::Codex => self.any_has(&[
                "press enter to confirm",
                "enter to submit",
                "[y/n]",
                "action required",
                "do you want to",
            ]),
            AgentKind::Gemini => self.any_has(&[
                "│ apply this change",
                "│ allow execution",
                "waiting for user confirmation",
                "do you want to proceed",
            ]),
            AgentKind::Antigravity => self.has("requesting permission for:"),
            AgentKind::OpenCode => {
                self.has("permission required")
                    || self.has("esc dismiss")
                        && self.any_has(&["enter confirm", "enter submit", "enter toggle"])
            }
            AgentKind::Cursor => {
                self.has("write to this file?") && self.has("proceed (y)")
                    || self.any_has(&["waiting for approval", "(y) (enter)", "skip (esc or n)"])
            }
            AgentKind::Pi => false,
            AgentKind::Kimi => {
                self.has("↵ confirm")
                    || self.has_all(&["↑↓ select", "esc cancel"])
                    || self.has_all(&["requesting approval", "reject"])
            }
        }
    }

    /// 运行中提示。
    fn working(&self, kind: AgentKind) -> bool {
        match kind {
            AgentKind::Lx => self.lx_working(),
            AgentKind::Claude => {
                self.any_has(&[
                    "esc to interrupt",
                    "mcp tasks still running",
                    "background agent",
                ]) || self.spinner_with_gerund()
            }
            AgentKind::Codex => {
                self.any_has(&["esc to interrupt", "working ("]) || self.spinner_line()
            }
            AgentKind::Gemini => self.has("esc to cancel"),
            AgentKind::Antigravity => self.spinner_with_gerund(),
            AgentKind::OpenCode => self.has("interrupt") || self.any_has(&["■■■■", "⬝⬝⬝⬝"]),
            AgentKind::Cursor => {
                self.any_has(&["ctrl+c to stop", "background task"]) || self.spinner_with_gerund()
            }
            AgentKind::Pi => self.has("working..."),
            AgentKind::Kimi => {
                self.has("thinking") && self.any_has(&["...", "…", "using "])
                    || self.moon_line()
                    || self.spinner_with_gerund()
            }
        }
    }

    /// lx 独立窗口的阻塞卡点：审批面板、`ask` 提问面板与底部阻塞子 agent 指标。
    ///
    /// 审批/ask 面板的底栏是窗口尾部最稳定的英文提示；`/model` 等普通面板
    /// 底栏是 `esc close`，不会误判。
    fn lx_blocked(&self) -> bool {
        self.has("esc deny")
            || self.any_has(&[
                "sandbox escalation",
                "sandbox blocked command",
                "sandbox rule requires approval",
            ])
            || self.any_has(&[
                "⇆ tab · ↑↓ select · ↵ confirm",
                "⇆ tab · ↑↓ select · ↵ toggle",
                "↑↓ select · ↵ submit",
                "⇆ tab · ↑↓ scroll · ↵ submit",
                "esc again to cancel",
            ])
            || self.has("esc cancel") && self.any_has(&["(•)", "( )", "other..."])
            || self.lx_blocked_subagent()
    }

    /// 底部状态行的阻塞子 agent 指标：`1 subagent · 1 blocked`。
    fn lx_blocked_subagent(&self) -> bool {
        self.lines.iter().any(|line| {
            let line = line.to_lowercase();
            line.contains("blocked") && line.contains("subagent")
        })
    }

    /// lx 独立窗口的运行中提示：加载阶段文案、Esc 停止待命与实时输出统计。
    fn lx_working(&self) -> bool {
        self.any_has(&[
            "working...",
            "thinking...",
            "running tools...",
            "waiting for agents...",
            "compacting context...",
            "generating report...",
            "searching the web",
            "generating recap...",
            "reconnecting...",
            "server is busy, reconnecting",
            "press esc again to stop",
            "esc again to stop",
            "esc again: stop",
            "esc stop",
        ]) || self.lx_stream_stats()
    }

    /// chat_bar 专属实时统计 `(3s · ↓320 tok)` 或首 token 前的纯计时 `(3s)` / `(1m 05s)`。
    fn lx_stream_stats(&self) -> bool {
        self.lines.iter().any(|line| {
            (line.contains('↓') && line.contains(" tok)")) || has_elapsed_stats_tail(line)
        })
    }

    /// 任意行的首个非空白字符为转轮符。
    fn spinner_line(&self) -> bool {
        self.lines
            .iter()
            .any(|line| line.trim_start().chars().next().is_some_and(is_spinner))
    }

    /// 转轮符开头且行内出现 -ing 动词（如 `⠋ Generating…`）。
    fn spinner_with_gerund(&self) -> bool {
        self.lines.iter().any(|line| {
            let mut chars = line.trim_start().chars();
            chars.next().is_some_and(is_spinner)
                && chars.as_str().split_whitespace().any(|word| {
                    let word = word.trim_end_matches(|ch: char| !ch.is_alphanumeric());
                    word.len() > 3 && word.ends_with("ing")
                })
        })
    }

    /// 单行整行只有一个月亮转轮符（Kimi）。
    fn moon_line(&self) -> bool {
        self.lines.iter().any(|line| {
            let mut chars = line.trim().chars();
            matches!(chars.next(), Some(ch) if is_moon(ch)) && chars.next().is_none()
        })
    }
}

/// 判断行尾是否带有 `stream_stats_label` 输出的纯计时括号（如 `(3s)` / `(1m 05s)` / `(1h 02m)`）。
fn has_elapsed_stats_tail(line: &str) -> bool {
    let trimmed = line.trim_end();
    let Some(without_close) = trimmed.strip_suffix(')') else {
        return false;
    };
    let Some(open) = without_close.rfind('(') else {
        return false;
    };
    let preceded_by_space = open == 0
        || without_close[..open]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
    preceded_by_space && is_elapsed_duration_token(&without_close[open + 1..])
}

/// 匹配 `format_duration_seconds` 产出的耗时文本：`<n>s`、`<n>m <dd>s` 或 `<n>h <dd>m`。
fn is_elapsed_duration_token(text: &str) -> bool {
    let parts: Vec<&str> = text.split(' ').collect();
    match parts.as_slice() {
        [secs] => secs
            .strip_suffix('s')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        [first, second] => {
            (first
                .strip_suffix('m')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                && second
                    .strip_suffix('s')
                    .is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit())))
                || (first
                    .strip_suffix('h')
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    && second
                        .strip_suffix('m')
                        .is_some_and(|n| n.len() == 2 && n.bytes().all(|b| b.is_ascii_digit())))
        }
        _ => false,
    }
}

/// 转轮符：盲文点阵、Claude 半圆与 Cursor 六边形。
fn is_spinner(ch: char) -> bool {
    matches!(ch, '\u{2800}'..='\u{28FF}' | '\u{25D0}'..='\u{25D3}' | '⬡' | '⬢')
}

/// Kimi 月亮转轮符。
fn is_moon(ch: char) -> bool {
    matches!(ch, '🌕' | '🌖' | '🌗' | '🌘' | '🌑' | '🌒' | '🌓' | '🌔')
}

/// 独立 `lx` 窗口通过 OSC 0 标题通告的运行模式标签（与窗格角标 / 侧栏一致）。
pub const LX_MODE_LABELS: [&str; 6] = [
    "lx-native",
    "lx-hybrid",
    "lx-automation",
    "lx-web-deepseek",
    "lx-web-gemini",
    "lx-web-grok",
];

/// 从终端 OSC 标题中提取独立 `lx` 的当前模式标签（如 `lx-native`、`lx-automation:lily` 或 `lx-native · Fix auth`）。
pub fn parse_lx_mode_title(title: Option<&str>) -> Option<&'static str> {
    let raw = title?.trim();
    let head = raw.split(" · ").next()?.trim();
    if head.starts_with("lx-automation:") {
        return Some("lx-automation");
    }
    LX_MODE_LABELS.into_iter().find(|&label| label == head)
}

#[cfg(test)]
mod tests;
