# 侧栏 Agents 后台任务 / 子 Agent 运行状态高亮设计

> 状态：**已合并至 `dev`（对应 worktree 与特性分支 `feat/sidebar-agent-background-status` 已清理）**
> 关联文档：[task.md](task.md) · [review.md](review.md)

## 1. 背景与问题现象

在 `lx-tui` 左侧面板的 `Agents` 分区（`src/ui/left_panel/agents.rs`）中，每个终端 CLI Agent 条目首行以状态圆点区分运行态：

- `AgentState::Working` → 实心绿点 `●`（`Color::Green + BOLD`）
- `AgentState::Blocked` → 实心黄点 `●`（`Color::Yellow + BOLD`）
- `AgentState::Idle | AgentState::Unknown` → 空心灰点 `○`（`style::muted()`）

**复现现象（参考截图）**：

- `[T2 P1]` 窗格内运行 `opencode`（V2），主对话轮次在派发后台 shell 校验任务后先回到可输入态；
- OpenCode 底部状态栏明确展示后台任务正在执行：
  `.../pane-remote-termi... design.md ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands`
- 但左侧 `Agents` 分区中 `[T2 P1]` 仍显示为空心灰点 `○`（`Idle`），没有高亮为绿色实心 `●`（`Working`）；同场景下 OpenCode 派发后台 `subagent` 或 `script`（codemode）时表现完全相同。

---

## 2. 端到端数据流与根因分析

### 2.1 完整数据链路

```text
PTY 子进程（opencode / claude / codex / lx / agy）
  │
  ▼  每轮事件循环定时轮询
src/event/session.rs :: poll_active_agents_with_tracker()
  ├─ crate::platform::foreground_process_info(shell_pid)  → ForegroundProcess { pid, name, argv }
  ├─ pane.terminal.tail_lines(STATE_TAIL_LINES /* = 24 */) → Vec<String>（视口底部 24 行）
  └─ src/detect/mod.rs :: pane_agent_snapshot(&info.name, &lines, title)
       ├─ identify_agent(process_name)   → Option<AgentKind>
       └─ arbitrate_state(kind, lines)   → AgentState (Blocked > Working > Idle)
            ├─ Tail::blocked(kind)
            └─ Tail::working(kind)       ◄── 【根因所在】缺少 5 类 Agent 的底栏后台任务/子 Agent 规则
  │
  ▼  写入窗格状态快照
src/app/update/pane/runtime.rs :: update_pane_agent() → pane.agent = Some(PaneAgentSnapshot)
  │
  ▼  汇总为侧栏只读条目
src/app/state/compact.rs :: agent_entries_for_workspace() → Vec<SidebarAgentEntry>
  │
  ▼  纯函数渲染（不改状态、不做 IO）
src/ui/left_panel/agents.rs :: render_agents() → agent_list_items()
  ├─ text::agent_status_dot(item.state)  → "●" / "○"
  └─ style::agent_status(item.state)     → Green+BOLD / Yellow+BOLD / muted()
```

### 2.2 根因结论

1. **进程身份识别与渲染层均正常**：OpenCode 运行后台 shell/subagent 时，PTY 前台进程组主进程仍是 `opencode`，`identify_agent` 正常命中 `AgentKind::OpenCode`；`src/ui/left_panel/agents.rs` 按 `item.state` 忠实渲染圆点，本身没有 bug。
2. **跨工作区轮询链路也已就绪**：`src/event/session.rs:215-227` 会对非激活工作区内已处于 `AgentState::Working` 的窗格持续轮询，因此只要后台任务进入 `Working`，即使切到其他工作区也能在任务结束后及时回到 `Idle`。
3. **真正根因在 `src/detect/mod.rs` 的状态仲裁**：现有 `Tail::working()` 基本只覆盖“主对话轮次活跃生成中”的信号（如 `esc interrupt`、进度条、转轮符）。当现代 Coding Agent 把 shell 或 subagent 异步放到后台执行、主输入框恢复可输入态时，主轮次提示消失，只剩底部状态栏的后台任务/子 agent 计数，从而被全部误判为 `Idle`。

---

## 3. 跨 Agent 调研结论（源码 + Herdr + 联网查证）

对 `lx-tui` 支持的全部 5 种 `AgentKind`（`OpenCode`、`Claude`、`Codex`、独立终端 `Lx`、`Antigravity`）逐一查证：

| Agent | 现有规则（`src/detect/mod.rs`） | 是否漏判 | 实锤依据（源码 / Herdr / 联网） | 后台运行 / 阻塞时的真实屏幕文本 |
| :--- | :--- | :--- | :--- | :--- |
| **OpenCode** | `working`: `"interrupt"`, `"■■■■"`, `"⬝⬝⬝⬝"` | **是** | `opencode-v2`: `packages/tui/src/feature-plugins/prompt/footer.tsx`、`packages/cli-rs/crates/tui/src/plugins/prompt_footer.rs`；`herdrdev/herdr#4511` | 底栏渲染 `[↓ ]<N> script(s) · <N> subagent(s) · <N> shell(s)`，常与 `· <tokens>(<pct>%) · $<cost>` 或 `ctrl+p commands` 同行（默认快捷键 `↓`，可自定义或省略） |
| **Claude Code** | `working`: `"esc to interrupt"`, `"mcp tasks still running"`, `"background agent"`, `spinner_with_gerund()` | **是** | `openclaude-main`: `src/tasks/pillLabel.ts`、`src/components/tasks/BackgroundTaskStatus.tsx`；`herdr-master/src/detect/manifests/claude.toml` | 主轮次结束后 `BackgroundTaskStatus` 在底栏渲染胶囊：`1 shell` / `N shells`、`1 local agent` / `N local agents`、`N background task(s)`、`1 background workflow(s)`、`1 monitor(s)`、`◇ N cloud session(s)`、`◇ ultraplan`，常带 `· ↓ to view` 或前置模式标记 `⏸`/`⏵`；旧规则的 `"background agent"` 无法命中上述胶囊 |
| **Codex CLI** | `working`: `"esc to interrupt"`, `"working ("`, `spinner_line()`<br>`blocked`: 确认/提交/`[y/n]`/`action required` | **是** | `codex-main`: `codex-rs/tui/src/bottom_pane/unified_exec_footer.rs`、`chatwidget/command_lifecycle.rs`、`bottom_pane/pending_thread_approvals.rs`；`openai/codex#43148` | 1. 后台终端底栏：`1 background terminal running · /ps to view · /stop to close`（复数 `terminals`）<br>2. 轮询等待：`Waiting for background terminal`<br>3. 子 agent 待审批（阻塞）：`! Approval needed in <name>` + `/subagents to review requests`（当前 `blocked()` 漏判）<br>*(注：上游 Codex 主界面目前尚无“主线程空闲时常驻的后台 subagent 计数条”，见 `openai/codex#43148`，暂不猜测未合入文案)* |
| **独立终端 `lx`** | `working`: 加载文案、`esc stop`、`lx_stream_stats()`<br>`blocked`: 审批/ask 面板、`blocked && subagent` | **是** | 本仓库 `src/ui/main_content/lx/status.rs`、`src/ui/text.rs`、`src/app/state/lx.rs` | 1. 后台进程/子 agent 底栏：`<model> · [variant ·] [ctx ·] 1 process` / `N processes` / `1 subagent` / `N subagents`（内嵌 `lx` 已算 `Working`，独立 `lx` 漏判）<br>2. 阻塞子 agent：当无运行中子 agent 仅剩阻塞子 agent 时，底栏为 `M · 1 blocked`（不含 `subagent` 字样，旧 `lx_blocked_subagent` 漏判） |
| **Antigravity (`agy`)** | `working`: 仅 `spinner_with_gerund()` | **是** | `herdr-master/src/detect/manifests/antigravity.toml`、`herdrdev/herdr#2354` 真实截屏 | 1. `herdr` 规则（底部 5 非空行）：`· <N> task` / `· <N> tasks`<br>2. 真实截屏底栏：`... · 1 subagent(s)`<br>3. 输入框下方活跃子 agent 行：`● Agent(self: Command Runner)  Sleep command · 10s`、`● Agent(DeepCoder)  Generating · 12m31s` |

---

## 4. 已确认的设计边界（Grill Me 决策记录）

1. **视觉语义与状态枚举**：复用现有 `AgentState::Working`（左侧显示绿色实心圆点 `●`），**不新增第四种状态/颜色**，也不修改 `src/ui/left_panel/` 渲染样式，与内嵌 `lx` 的 `agent_state()` 口径完全一致。
2. **覆盖范围**：全部 5 个内置 `AgentKind`（`OpenCode`、`Claude`、`Codex`、独立终端 `Lx`、`Antigravity`）一并补齐，同时顺手修复 Codex 子 agent 待审批与独立 `Lx` 单独 `N blocked` 的阻塞漏判。
3. **防误报策略**：所有新增的后台任务/子 agent 检测规则**严禁在 24 行全局拼接文本上做裸 `contains`**，统一收敛在**底部状态栏窗口（最后 `N` 个非空行，默认 `FOOTER_NON_EMPTY_LINES = 5`，OpenCode 无箭头回退收敛到最后 2 个非空行）**内，并结合**正整数计数（`>= 1`）+ 词边界 + 底栏结构锚点**精确匹配，杜绝聊天正文/代码输出触发假阳性。
4. **常驻后台 shell 生命周期**：严格忠实跟随 Agent 底栏实时状态，**不引入人为超时降级**——只要 Agent 自身底栏还在显示后台任务/子 agent，左侧就保持绿灯 `●`；任务结束或用户手动停止后，底栏指标消失即立刻回到灰空心 `○`。

---

## 5. 详细技术方案与关键代码设计

### 5.1 模块归属与架构约束

- 生产代码改动聚焦在 `src/detect/mod.rs`（当前 378 行，新增逻辑约 220 行，总计约 600 行，远低于 1000 行上限，不引入多余文件与外部 crate 依赖）。
- 不新增 `regex` 依赖：沿用 `src/detect/mod.rs` 现有的纯 Rust 字符串/切片解析风格（类似 `has_elapsed_stats_tail` / `is_elapsed_duration_token`），零编译开销、零 `unwrap()`/`expect()`、高频轮询零正则回溯风险。
- `src/ui/left_panel/` 与 `src/event/session.rs` 无需改动生产代码；在 `src/detect/tests.rs` 补充全量单元/回归测试，并在 `src/ui/left_panel/tests/` 补充一处端到端渲染测试，验证 `pane_agent_snapshot("opencode", ...)` 产出的快照在左侧 `Agents` 列表渲染为绿色实心 `●`。

### 5.2 共享解析原语设计（关键点）

为保证 5 个 Agent 规则统一、严谨、无 `0 shells` / `v1 shell` / `1 shellscript` / 聊天正文误报，在 `src/detect/mod.rs` 抽出 4 个核心原语：

1. **底部非空行窗口 `Tail::footer_lines(&self, limit: usize)`**：
   - 从 `self.lines` 末尾反向跳过纯空白行，最多取 `limit` 行；
   - 默认窗口常量 `const FOOTER_NON_EMPTY_LINES: usize = 5;`（对齐 `herdr` 的 `bottom_non_empty_lines(5)`）；
   - OpenCode 无 `↓` 锚点的回退窗口收紧为 `const OPENCODE_STRICT_FOOTER_LINES: usize = 2;`，避免底栏上方输入框或第 4~5 行聊天回复干扰。

2. **词边界安全的正整数计数短语匹配 `contains_positive_count_phrase(text: &str, phrases: &[&str]) -> bool`**：
   - 输入 `text` 为单行已转小写的文本；
   - 扫描形如 `<sep><positive_int><ws><phrase><boundary>` 的模式：
     - `<sep>`：位于行首，或前一个字符满足 `!ch.is_ascii_alphanumeric() && !matches!(ch, '.' | '-' | '_')`（拦截 `v1 shell`、`1.5 shells`、`phase-1 shell`、`task_1 shell`，放行空格、`↓`、`·`、`(`、`[`）；
     - `<positive_int>`：连续 ASCII 数字，首字符为 `'1'..='9'`（保证数值 `>= 1`，拒绝 `0` 与 `01`）；
     - `<ws>`：1 个及以上 ASCII 空白（`' '` / `'\t'`）；
     - `<phrase>`：命中 `phrases` 之一（支持单词如 `"shell"` 与多词如 `"local agent"`）；
     - `<boundary>`：位于行尾，或紧随字符满足 `!ch.is_ascii_alphanumeric()`（拦截 `1 shellscript`，同时自然放行 Antigravity 的 `1 subagent(s)`、`1 shell ·`、`2 shells,`）。

3. **前置标记 + 正整数计数匹配 `contains_prefixed_positive_count(text: &str, prefix: char, phrases: &[&str]) -> bool`**：
   - 专门匹配 `<prefix>[ws*]<positive_int><ws><phrase><boundary>`，例如：
     - OpenCode 默认底栏：`↓ 1 shell` / `↓ 2 subagents` / `↓ 1 script`（`prefix = '↓'`）
     - `lx` / Antigravity / Claude 分隔符锚点：`· 1 process` / `· 2 subagents` / `· 1 task` / `· 1 subagent(s)` / `· 1 blocked`（`prefix = '·'`）
   - 若同一行里出现多个 `prefix`（如 `M · high · 500(50%) · 1 process`），逐个检查每个 `prefix` 之后的子串。

4. **紧凑耗时后缀解析 `has_compact_duration_after_dot(line: &str) -> bool`**（Antigravity 活跃子 agent 行专用）：
   - 匹配 `● Agent(...)  ... · 10s`、`· 7m2s`、`· 12m31s`、`· 1h2m` 等行尾 `· <duration>` 片段；
   - `<duration>` 仅接受形如 `<d+>s`、`<d+>m<d+>s`、`<d+>h<d+>m`、`<d+>h<d+>m<d+>s`（均需至少一位数字且无多余字母），避免把普通包含 `·` 的文本误判为耗时。

### 5.3 各 Agent 精确规则表与关键实现代码

#### 共享常量与辅助函数（拟写入 `src/detect/mod.rs`）

```rust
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
```

#### 各 Agent 判定逻辑（关键代码）

```rust
impl<'a> Tail<'a> {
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
}
```

#### 核心辅助校验函数（关键边界细节）

```rust
/// OpenCode 底栏结构锚点（用于无 `↓` 前缀时的最底 2 行回退校验）：
/// - 右侧快捷提示 `commands`（如 `ctrl+p commands`）；
/// - 或 `·` 连接的同类后台项（如 `1 subagent · 1 shell`）；
/// - 或 `·` 连接的上下文百分比/费用（如 `· 226.9k (22%)` / `· $10.02`）。
fn is_opencode_footer_anchor(lower: &str) -> bool {
    lower.trim_end().ends_with("commands")
        || contains_prefixed_positive_count(lower, '·', OPENCODE_LIVE_UNITS)
        || (lower.contains('·') && (lower.contains("%)") || lower.contains(" $")))
}

/// 判断整行（已 trim + lowercase）恰好是一个 `<N> <phrase>`（无其他正文噪声），
/// 用于极窄宽度下底栏仅保留计数胶囊的场景。
fn is_exact_positive_count_phrase(trimmed: &str, phrases: &[&str]) -> bool {
    starts_with_positive_count_phrase(trimmed, phrases)
        .is_some_and(|consumed| consumed == trimmed.len())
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
```

> **实现注意**：
> - `lx_working()` 中同步追加 `|| self.lx_background_working()`。
> - `starts_with_positive_count_phrase(s: &str, phrases: &[&str]) -> Option<usize>` 返回匹配消费的字节长度，供 `contains_positive_count_phrase`、`contains_prefixed_positive_count` 和 `is_exact_positive_count_phrase` 共同复用，避免重复手写词边界逻辑。
> - 所有下标操作严格按 `char_indices()` 推进，绝不按字节硬切 UTF-8 字符（防止中文/`↓`/`·`/`●` 引发 panic）。

---

## 6. 防误报与边界场景核对矩阵

| 场景 | 示例屏幕尾部文本 | 期望状态 | 原因说明 |
| :--- | :--- | :--- | :--- |
| OpenCode 后台 shell（截图原场景） | `.../pane-remote-termi... design.md ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands` | `Working` (`●` 绿) | 命中 `↓ <N> shell` |
| OpenCode 后台 subagent + script | `~/proj ↓ 1 script · 2 subagents · 45K (20%) ctrl+p commands` | `Working` (`●` 绿) | 命中 `↓ <N> script` / `· <N> subagents` |
| OpenCode 自定义快捷键无 `↓` | 末行：`~/proj ctrl+j 1 subagent · 45K (20%) · $0.12 ctrl+p commands` | `Working` (`●` 绿) | 最底 2 行内命中 `1 subagent` + `commands`/`%)`/`$` 锚点 |
| OpenCode 聊天正文提及 `1 shell` | 第 -5 非空行：`I ran 1 shell and 2 subagents, all done.`<br>末行：`~/proj 226.9K (22%) · $10.02 ctrl+p commands` | `Idle` (`○` 灰) | 正文行无 `↓` 且不在最底 2 行；末行无计数短语 |
| OpenCode `0 shells` / `v1 shell` | 末行：`~/proj v1 shell · 0 shells · $0.00 ctrl+p commands` | `Idle` (`○` 灰) | 拒绝前导字母与 `0` 计数 |
| Claude 后台 shell / local agent | 末行：`1 shell · ↓ to view` / `2 local agents · ↓ to view` / `⏵⏵ bypass permissions on · 1 shell` | `Working` (`●` 绿) | 命中底栏胶囊 + 锚点 |
| Claude 混合后台任务 / workflow / cloud | 末行：`3 background tasks · ↓ to view` / `1 background workflow · ↓ to view` / `◇ 1 cloud session` | `Working` (`●` 绿) | 命中底栏胶囊 |
| Claude ultraplan 待输入 | 末行：`◇ ultraplan needs your input` | `Blocked` (`●` 黄) | 阻塞优先于运行 |
| Claude ultraplan 已完成 | 末行：`◇ ultraplan ready` | `Idle` (`○` 灰) | 显式排除 `ultraplan ready` |
| Codex 后台终端运行中 | 末行：`1 background terminal running · /ps to view · /stop to close` | `Working` (`●` 绿) | 命中 `UnifiedExecFooter` |
| Codex 子 agent 待审批 | `! Approval needed in Robie [explorer]` + `/subagents to review requests` | `Blocked` (`●` 黄) | 阻塞优先于运行 |
| 独立 `lx` 后台进程 / 子 agent | `deepseek · high · 500(50%) · 1 process` / `M · 2 subagents` | `Working` (`●` 绿) | 命中底栏 `· <N> process(es)/subagent(s)`，与内嵌 `lx` 一致 |
| 独立 `lx` 仅阻塞子 agent | `M · 500(50%) · 1 blocked` | `Blocked` (`●` 黄) | 修复无 `subagent` 字样时的阻塞漏判 |
| 独立 `lx` 正文提及 `blocked` 与 `subagent` | 聊天行（6 行以上）：`this subagent is blocked on IO`<br>底栏：`M · 500(50%)` | `Idle` (`○` 灰) | 新 `lx_blocked_subagent` 仅扫描底部 5 非空行且要求 `· <N> blocked` |
| Antigravity 后台 task / subagent | `... · 1 task` / `... · 1 subagent(s)` / `● Agent(self: Command Runner)  Sleep command · 10s` | `Working` (`●` 绿) | 对齐 `herdr` manifest 与 `#2354` 实录 |
| 阻塞与后台任务并存 | OpenCode 同时有 `△ Permission required` 和 `↓ 1 shell` | `Blocked` (`●` 黄) | `arbitrate_state` 始终满足 `Blocked > Working > Idle` |

---

## 7. 风险与限制

1. **上游 CLI UI 文案演进**：终端文本仲裁本质依赖 CLI 渲染的底栏约定格式；如 OpenCode / Claude / Codex / Antigravity 未来大版本改动底栏文案，只需在 `src/detect/mod.rs` 对应 Agent 函数与 `src/detect/tests.rs` 增补样本即可，改动面极小且无架构迁移成本。
2. **自定义外部 statusLine 覆盖**：若用户在 Claude Code 或 Antigravity 中配置了完全自定义的 `statusLine` 脚本并隐藏默认活跃任务条目（如 Antigravity 开启 `hideActiveItems: true`），终端底栏无对应文本时无法仅凭屏幕文本感知，属纯终端探测的固有边界。
3. **上游 Codex 原生后台 subagent 指示条**：上游 Codex 目前在主线程空闲、子线程后台运行时主界面不绘制持久指示条（`openai/codex#43148`），因此仅凭屏幕文本在主线程空闲阶段无法识别 Codex 原生后台 subagent；待上游落地持久指示条后再补充对应规则。
4. **常驻后台服务（如 `npm run dev`）**：按已确认边界 5，只要 Agent 底栏持续显示 `1 shell` / `1 process`，左侧将持续亮绿灯 `●` 直至用户关闭该后台进程。

---

## 8. 验证方案

1. **先补复现与回归测试（TDD）**：
   - 在 `src/detect/tests.rs` 覆盖全部 5 个 Agent 的正向用例、负向防误报用例（聊天正文、`0` 计数、词边界、已就绪状态）、阻塞优先级用例及 UTF-8 边界用例；
   - 在 `src/ui/left_panel/tests/` 补充渲染测试，确认 OpenCode 后台 `↓ 1 shell` 经 `pane_agent_snapshot` 生成快照后，在左侧 `Agents` 分区渲染出绿色加粗实心 `●`（`Color::Green + BOLD`），清空底栏后回落为空心灰 `○`。
2. **精确校验命令**：
   - `cargo fmt --check`
   - `cargo test detect::`
   - `cargo test ui::left_panel::`
   - `cargo clippy --all-targets -- -D warnings`
3. **人工 TUI 验证**：用户运行 `cargo run`，在窗格中启动 OpenCode 执行后台 shell / subagent，观察左侧 `Agents` 分区条目在后台任务期间稳定亮绿 `●`，任务完成后立即回到灰空心 `○`。
