//! Agent 探测：前台进程名定身份、终端尾部文本定状态；安装探测经 platform 层查 PATH。

/// 支持识别的 Agent 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
    /// lx 自身：工作区窗格终端里启动的独立 `lx` 对话窗口。
    Lx,
    OpenCode,
    Codex,
    Claude,
    Antigravity,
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
pub const ALL_AGENT_KINDS: [AgentKind; 5] = [
    AgentKind::Lx,
    AgentKind::OpenCode,
    AgentKind::Codex,
    AgentKind::Claude,
    AgentKind::Antigravity,
];

/// 启动与识别命令候选名（按优先级）：
/// `AgentKind::Lx` 以 `lxc` 为首选启动名，同时保留 `lx` / `lx-tui` 用于进程识别与旧会话兼容。
pub const fn launch_names(kind: AgentKind) -> &'static [&'static str] {
    match kind {
        AgentKind::Lx => &["lxc", "lx", "lx-tui"],
        AgentKind::OpenCode => &["opencode", "opencode2", "open-code"],
        AgentKind::Codex => &["codex"],
        AgentKind::Claude => &["claude", "claude-code"],
        AgentKind::Antigravity => &["agy", "antigravity", "antigravity-cli"],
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

/// 推导内部面板打开内置 `lx` 的统一命令（三级回退，绝不返回裸 `"lx"`）：
/// 1. PATH 存在 `lxc` -> `"lxc"`；
/// 2. 宿主可执行文件同目录存在有效 `lxc`（且不旧于宿主 exe）-> 引号包裹的该 `lxc` 路径；
/// 3. 兜底 -> `'<host_exe>' chat`（保证单运行 `cargo run --bin lx-tui` 不失败）。
pub fn resolve_builtin_lx_command() -> Option<String> {
    resolve_builtin_lx_command_with(
        crate::platform::find_executable,
        std::env::current_exe().ok(),
    )
}

pub(crate) fn resolve_builtin_lx_command_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, std::path::PathBuf)>,
    current_exe: Option<std::path::PathBuf>,
) -> Option<String> {
    if let Some((cmd, _)) = find(&["lxc"]) {
        return Some(cmd);
    }
    if let Some(lxc_exe) = crate::pty::resolve_host_lxc_exe(current_exe.clone()) {
        return Some(crate::platform::shell_quote_path(&lxc_exe));
    }
    let host_exe = crate::pty::resolve_host_lx_exe(current_exe)?;
    Some(format!(
        "{} chat",
        crate::platform::shell_quote_path(&host_exe)
    ))
}

/// New agent 弹窗使用的安装列表：PATH 未命中 `lxc` 时通过三级回退补齐内置 `lx` 命令，
/// 保证从 `cargo run` 启动的开发版也能一键新建 `lx` 窗口。
pub fn installed_agents_with_builtin_lx() -> Vec<InstalledAgent> {
    with_builtin_lx_cmd(installed_agents(), resolve_builtin_lx_command())
}

fn with_builtin_lx_cmd(
    mut agents: Vec<InstalledAgent>,
    command: Option<String>,
) -> Vec<InstalledAgent> {
    if agents.iter().any(|agent| agent.kind == AgentKind::Lx) {
        return agents;
    }
    let Some(command) = command else {
        return agents;
    };
    agents.insert(
        0,
        InstalledAgent {
            kind: AgentKind::Lx,
            command,
        },
    );
    agents
}

/// 安装探测的纯函数骨架：`find` 注入查找策略，测试不依赖开发机 PATH。
/// 对 `AgentKind::Lx` 仅探测 `&["lxc"]`，防止 PATH 仅装了旧 `lx` 时仍产出裸 `"lx"`。
fn installed_agents_with(
    mut find: impl FnMut(&[&str]) -> Option<(String, std::path::PathBuf)>,
) -> Vec<InstalledAgent> {
    ALL_AGENT_KINDS
        .iter()
        .filter_map(|kind| {
            let candidates: &[&str] = match kind {
                AgentKind::Lx => &["lxc"],
                _ => launch_names(*kind),
            };
            let (command, _path) = find(candidates)?;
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

/// 后台任务/子 agent 状态扫描的底部非空行窗口（对齐 herdr `bottom_non_empty_lines(5)`）。
const FOOTER_NON_EMPTY_LINES: usize = 5;

/// OpenCode 无 `↓` 图标时的严格底栏窗口：只看最底 2 个非空行，彻底隔离输入框与聊天正文。
const OPENCODE_STRICT_FOOTER_LINES: usize = 2;

const OPENCODE_LIVE_UNITS: &[&str] = &[
    "shell",
    "shells",
    "subagent",
    "subagents",
    "script",
    "scripts",
];

const CLAUDE_BG_UNITS: &[&str] = &[
    "shell",
    "shells",
    "local agent",
    "local agents",
    "background task",
    "background tasks",
    "background workflow",
    "background workflows",
    "monitor",
    "monitors",
    "cloud session",
    "cloud sessions",
];

const CODEX_BG_TERMINAL_PHRASES: &[&str] = &[
    "background terminal running",
    "background terminals running",
];

const LX_ACTIVITY_UNITS: &[&str] = &["process", "processes", "subagent", "subagents"];

const ANTIGRAVITY_BG_UNITS: &[&str] = &["task", "tasks", "subagent", "subagents"];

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

    /// 自底向上取最多 `limit` 个非空行（原样保留，调用方按需转小写）。
    fn footer_lines(&self, limit: usize) -> impl Iterator<Item = &'a str> {
        self.lines
            .iter()
            .rev()
            .map(String::as_str)
            .filter(|line| !line.trim().is_empty())
            .take(limit)
    }

    /// 阻塞卡点提示。
    fn blocked(&self, kind: AgentKind) -> bool {
        match kind {
            AgentKind::Lx => self.lx_blocked(),
            AgentKind::Claude => {
                self.any_has(&[
                    "esc to cancel",
                    "waiting for permission",
                    "do you want to proceed",
                ]) || self.claude_blocked_ultraplan()
            }
            AgentKind::Codex => {
                self.any_has(&[
                    "press enter to confirm",
                    "enter to submit",
                    "[y/n]",
                    "action required",
                    "do you want to",
                ]) || self.codex_blocked_subagent()
            }
            AgentKind::Antigravity => self.has("requesting permission for:"),
            AgentKind::OpenCode => {
                self.has("permission required")
                    || self.has("esc dismiss")
                        && self.any_has(&["enter confirm", "enter submit", "enter toggle"])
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
                    || self.claude_background_working()
            }
            AgentKind::Codex => {
                self.any_has(&["esc to interrupt", "working ("])
                    || self.spinner_line()
                    || self.codex_background_working()
            }
            AgentKind::Antigravity => {
                self.spinner_with_gerund() || self.antigravity_background_working()
            }
            AgentKind::OpenCode => {
                self.has("interrupt")
                    || self.any_has(&["■■■■", "⬝⬝⬝⬝"])
                    || self.opencode_background_working()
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

    /// 独立 `lx` 底部状态行的阻塞子 agent 指标：
    /// 覆盖 `M · 1 blocked` 与 `M · 1 subagent · 1 blocked`（以及窄屏整行 `1 blocked`）。
    fn lx_blocked_subagent(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            let trimmed = lower.trim();
            contains_prefixed_positive_count(trimmed, '·', &["blocked"])
                || is_exact_positive_count_phrase(trimmed, &["blocked"])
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
            "reconnecting",
            "server is busy,",
            "press esc again to stop",
            "esc again to stop",
            "esc again: stop",
            "esc stop",
        ]) || self.lx_stream_stats()
            || self.lx_background_working()
    }

    /// 独立 `lx` 底部状态行的后台进程 / 运行中子 agent 指标：
    /// 覆盖 `M · 500(50%) · 1 process`、`M · 2 subagents`（以及极窄屏整行 `1 process`）。
    fn lx_background_working(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            let trimmed = lower.trim();
            contains_prefixed_positive_count(trimmed, '·', LX_ACTIVITY_UNITS)
                || is_exact_positive_count_phrase(trimmed, LX_ACTIVITY_UNITS)
        })
    }

    /// OpenCode 后台 shell / subagent / script 底栏指示器：
    /// 1. 底部 5 非空行内命中默认箭头前缀 `↓ <N> shell(s)/subagent(s)/script(s)`；
    /// 2. 兼容自定义或隐藏 `session.child.first` 快捷键：最底 2 非空行内命中
    ///    `<N> <unit>` 且同行携带 OpenCode 底栏锚点（`commands`、用量百分比/费用或同类 `·` 组合）。
    fn opencode_background_working(&self) -> bool {
        for (idx, raw) in self.footer_lines(FOOTER_NON_EMPTY_LINES).enumerate() {
            let lower = raw.to_lowercase();
            if contains_prefixed_positive_count(&lower, '↓', OPENCODE_LIVE_UNITS) {
                return true;
            }
            if idx < OPENCODE_STRICT_FOOTER_LINES
                && contains_positive_count_phrase(&lower, OPENCODE_LIVE_UNITS)
                && is_opencode_footer_anchor(&lower)
            {
                return true;
            }
        }
        false
    }

    /// Claude Code 后台任务胶囊（`BackgroundTaskStatus`）：
    /// 扫描底部 5 非空行，要求命中正整数任务计数且带有 Claude 底栏结构锚点
    /// （`↓ to view`、`·`、模式/状态符号前缀 `⏸`/`⏵`/`◇`、或整行即胶囊文案）；
    /// 同时识别 `◇ ultraplan`（排除已完成 `ready` 与待输入 `needs your input`）。
    fn claude_background_working(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            let trimmed = lower.trim();
            if contains_positive_count_phrase(trimmed, CLAUDE_BG_UNITS)
                && (trimmed.contains("↓ to view")
                    || trimmed.contains('·')
                    || trimmed.starts_with(['⏸', '⏵', '◇'])
                    || is_exact_positive_count_phrase(trimmed, CLAUDE_BG_UNITS))
            {
                return true;
            }
            trimmed.contains("◇ ultraplan")
                && !trimmed.contains("ultraplan ready")
                && !trimmed.contains("needs your input")
        })
    }

    /// Claude Code 云端 ultraplan 等待用户输入（底部 5 非空行）。
    fn claude_blocked_ultraplan(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            lower.contains("◇ ultraplan needs your input")
        })
    }

    /// Codex CLI 后台终端底栏（`UnifiedExecFooter`）与轮询等待提示。
    fn codex_background_working(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            contains_positive_count_phrase(&lower, CODEX_BG_TERMINAL_PHRASES)
                || lower.contains("waiting for background terminal")
        })
    }

    /// Codex CLI 子 agent 待审批提醒（`PendingThreadApprovals`）。
    fn codex_blocked_subagent(&self) -> bool {
        self.has("approval needed in") && self.has("/subagents to review requests")
    }

    /// Antigravity (`agy`) 后台任务与活跃子 agent 提示（对齐 `herdr` manifest 与实录）：
    /// 1. 底栏 `· <N> task(s)`（`herdr` `antigravity.toml`）；
    /// 2. 底栏 `· <N> subagent(s)`（`herdr#2354` 实录）；
    /// 3. 输入框下方活跃子 agent 行 `● Agent(...) ... · <紧凑耗时>`（`herdr#2354` 实录）。
    fn antigravity_background_working(&self) -> bool {
        self.footer_lines(FOOTER_NON_EMPTY_LINES).any(|raw| {
            let lower = raw.to_lowercase();
            let trimmed = lower.trim();
            contains_prefixed_positive_count(trimmed, '·', ANTIGRAVITY_BG_UNITS)
                || is_antigravity_active_subagent_row(trimmed)
        })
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

/// 转轮符：盲文点阵与 Claude 半圆。
fn is_spinner(ch: char) -> bool {
    matches!(ch, '\u{2800}'..='\u{28FF}' | '\u{25D0}'..='\u{25D3}')
}

/// 从行首（或切片起点）匹配 `<positive_int><ws><phrase><boundary>`，返回消费的字节长度。
///
/// `<positive_int>` 首字符必须为 `'1'..='9'`；`<boundary>` 要求到达行尾或紧随字符满足
/// `!ch.is_ascii_alphanumeric() && ch != '_'`，防止把 `1 shellscript` / `1 shell_v2` 误判。
fn starts_with_positive_count_phrase(text: &str, phrases: &[&str]) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !matches!(first, '1'..='9') {
        return None;
    }

    let mut ws_start = None;
    for (idx, ch) in chars {
        if ch.is_ascii_digit() {
            continue;
        }
        ws_start = Some(idx);
        break;
    }
    let ws_start = ws_start?;
    let after_digits = text.get(ws_start..)?;

    let mut phrase_rel_start = None;
    let mut saw_ws = false;
    for (idx, ch) in after_digits.char_indices() {
        if matches!(ch, ' ' | '\t') {
            saw_ws = true;
            continue;
        }
        if saw_ws {
            phrase_rel_start = Some(idx);
        }
        break;
    }
    let phrase_start = ws_start + phrase_rel_start?;
    let rest = text.get(phrase_start..)?;

    for phrase in phrases {
        let Some(after_phrase) = rest.strip_prefix(phrase) else {
            continue;
        };
        let boundary_ok = after_phrase
            .chars()
            .next()
            .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_');
        if boundary_ok {
            return Some(phrase_start + phrase.len());
        }
    }
    None
}

/// 扫描单行小写文本中是否包含词边界安全的 `<positive_int> <phrase>`。
///
/// 前置字符必须为行首或 `!ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '-' | '_')`，
/// 拦截 `v1 shell`、`1.5 shells`、`phase-1 shell`、`task_1 shell`。
fn contains_positive_count_phrase(text: &str, phrases: &[&str]) -> bool {
    let mut prev: Option<char> = None;
    for (idx, ch) in text.char_indices() {
        let sep_ok =
            prev.is_none_or(|p| !p.is_ascii_alphanumeric() && !matches!(p, '.' | '-' | '_'));
        if sep_ok
            && matches!(ch, '1'..='9')
            && text
                .get(idx..)
                .is_some_and(|slice| starts_with_positive_count_phrase(slice, phrases).is_some())
        {
            return true;
        }
        prev = Some(ch);
    }
    false
}

/// 匹配 `<prefix>[ws*]<positive_int><ws><phrase><boundary>`（如 `↓ 1 shell`、`· 1 process`）。
fn contains_prefixed_positive_count(text: &str, prefix: char, phrases: &[&str]) -> bool {
    let prefix_len = prefix.len_utf8();
    for (idx, ch) in text.char_indices() {
        if ch != prefix {
            continue;
        }
        let Some(after_prefix) = text.get(idx + prefix_len..) else {
            continue;
        };
        let trimmed_ws = after_prefix.trim_start_matches([' ', '\t']);
        if starts_with_positive_count_phrase(trimmed_ws, phrases).is_some() {
            return true;
        }
    }
    false
}

/// 判断整行（已 trim + lowercase）恰好是一个 `<N> <phrase>`，用于极窄屏仅保留计数胶囊的场景。
fn is_exact_positive_count_phrase(trimmed: &str, phrases: &[&str]) -> bool {
    starts_with_positive_count_phrase(trimmed, phrases)
        .is_some_and(|consumed| consumed == trimmed.len())
}

/// OpenCode 底栏结构锚点（用于无 `↓` 前缀时的最底 2 行回退校验）：
/// - 右侧快捷提示 `commands`（如 `ctrl+p commands`）；
/// - 或 `·` 连接的同类后台项（如 `1 subagent · 1 shell`）；
/// - 或 `·` 连接的上下文百分比/费用（如 `· 226.9k (22%)` / `· $10.02`）。
fn is_opencode_footer_anchor(lower: &str) -> bool {
    lower.trim_end().ends_with("commands")
        || contains_prefixed_positive_count(lower, '·', OPENCODE_LIVE_UNITS)
        || (lower.contains('·') && (lower.contains("%)") || lower.contains(" $")))
}

/// Antigravity 输入框下方的活跃子 agent 行：`● agent(<name>) <desc> · <compact_duration>`。
fn is_antigravity_active_subagent_row(trimmed: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix("● agent(") else {
        return false;
    };
    let Some((_, after_name)) = rest.split_once(')') else {
        return false;
    };
    let Some((_, tail)) = after_name.rsplit_once('·') else {
        return false;
    };
    is_compact_duration_token(tail.trim())
}

/// 匹配紧凑耗时标记：`10s`、`7m2s`、`12m31s`、`1h2m`、`1h02m03s`。
fn is_compact_duration_token(token: &str) -> bool {
    if token.is_empty() || !token.is_ascii() {
        return false;
    }
    let bytes = token.as_bytes();
    let mut i = 0;
    let mut last_rank = 0u8; // 1=h, 2=m, 3=s，严格递增防重复单位
    while i < bytes.len() {
        let digit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == digit_start || i >= bytes.len() {
            return false;
        }
        let rank = match bytes[i] {
            b'h' => 1,
            b'm' => 2,
            b's' => 3,
            _ => return false,
        };
        if rank <= last_rank {
            return false;
        }
        last_rank = rank;
        i += 1;
    }
    last_rank > 0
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
