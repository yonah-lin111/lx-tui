# 任务拆解：侧栏 Agents 后台任务 / 子 Agent 运行状态高亮

关联设计文档：`docs/feature/sidebar-agent-background-status/design.md`

> 执行前置条件：本任务清单与 `design.md` 经用户审核确认后方可修改生产代码与测试代码。

---

## P1：补齐复现与回归测试（TDD 先红）

### T1.1 在 `src/detect/tests.rs` 补充 5 类 Agent 后台运行与防误报测试

- 目标文件：`src/detect/tests.rs`
- 必覆盖用例组：
  1. **OpenCode (`opencode_background_states`)**：
     - 截图原场景：`.../pane-remote-termi... design.md ↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands` → `Working`
     - `↓ 1 subagent` / `↓ 2 subagents` / `↓ 1 script` / `↓ 1 script · 1 subagent · 2 shells` → `Working`
     - 窄屏仅剩 `~/proj ↓ 1 shell` → `Working`
     - 自定义快捷键无 `↓` 但位于最底 2 行且带锚点：`~/proj ctrl+j 1 subagent · 45K (22%) · $0.12 ctrl+p commands`、`~/proj 1 subagent · 1 shell` → `Working`
     - 阻塞优先级：同时出现 `△ Permission required` 与 `↓ 1 shell` → `Blocked`
     - **防误报负向用例**：
       - 聊天正文（位于底部 5 行之上或第 5 行，下方有输入框与正常空闲底栏）含 `I ran 1 shell and 2 subagents`、`1 shell · finished` → `Idle`
       - 含 `0 shells`、`v1 shell`、`1.5 shells`、`1 shellscript`、`phase-1 subagent` → `Idle`
       - 输入框正在键入普通文本 `fix 1 shell bug`（下方有空闲底栏）→ `Idle`
  2. **Claude Code (`claude_background_states`)**：
     - `1 shell · ↓ to view`、`2 shells · ↓ to view` → `Working`
     - `1 local agent · ↓ to view`、`3 local agents · ↓ to view` → `Working`
     - `2 background tasks · ↓ to view`、`1 background workflow · ↓ to view`、`1 monitor · ↓ to view` → `Working`
     - `⏵⏵ bypass permissions on · 1 shell`、`⏸ plan mode on · 2 local agents` → `Working`
     - 窄屏胶囊独行：`1 shell`、`2 background tasks`、`◇ 1 cloud session`、`◇ ultraplan` → `Working`
     - `◇ ultraplan needs your input` → `Blocked`
     - **防误报负向用例**：
       - `◇ ultraplan ready` → `Idle`
       - 聊天正文（6+ 行之上）提及 `1 shell · ↓ to view` 而底栏为 `? for shortcuts` → `Idle`
       - 普通句子含 `0 shells`、`ran 1 shell command`（无锚点、非独行胶囊）→ `Idle`
  3. **Codex CLI (`codex_background_states`)**：
     - `1 background terminal running · /ps to view · /stop to close` → `Working`
     - `3 background terminals running · /ps to view · /stop to close` → `Working`
     - `Waiting for background terminal` → `Working`
     - 子 agent 审批阻塞：`! Approval needed in Robie [explorer]` + `/subagents to review requests` → `Blocked`
     - **防误报负向用例**：
       - `0 background terminals running` → `Idle`
       - 聊天正文 6+ 行之上出现旧输出，底栏为 `› ` 空闲提示符 → `Idle`
  4. **独立终端 `lx` (`lx_background_and_blocked_states`)**：
     - `deepseek-v4.1-flash · high · 720k(72%) · 1 process` → `Working`
     - `M · 500(50%) · 2 processes · 1 subagent` → `Working`
     - `M · 2 subagents`、极窄屏独行 `1 process` → `Working`
     - 单独阻塞（无 `subagent` 字样）：`M · 500(50%) · 1 blocked`、独行 `1 blocked` → `Blocked`
     - 并列阻塞优先：`M · 1 process · 1 subagent · 1 blocked` → `Blocked`
     - **防误报负向用例**：
       - 聊天正文 6+ 行之上含 `this subagent is blocked`、`1 process completed`，底栏为 `M · 500(50%)` → `Idle`
       - 底栏为 `M · 0 processes` → `Idle`
  5. **Antigravity (`antigravity_background_states`)**：
     - `accept-edits · Gemini 3.8 Flash · high · 1 task` / `· 2 tasks` → `Working`
     - `-- INSERT -- ? for shortcuts   accept-edits · Gemini 3.8 Flash · high · 1 subagent(s)` → `Working`
     - `  ● Agent(self: Command Runner)  Sleep command · 10s` → `Working`
     - `● Agent(DeepCoder)  Generating · 12m31s` → `Working`
     - **防误报负向用例**：
       - 聊天正文 6+ 行之上出现旧的 `● Agent(DeepCoder)  Generating · 12m31s`，底栏为空闲提示符 → `Idle`
       - `● Agent(self) Done · summary`（末尾非合法耗时）→ `Idle`
       - `accept-edits · 0 tasks` → `Idle`

### T1.2 在 `src/ui/left_panel/tests/` 补充端到端渲染测试

- 目标文件：检查 `src/ui/left_panel/tests/mod.rs`（遵守单测试文件 ≤ 1000 行规范，若接近上限则放到合适的子测试文件）
- 测试内容：
  - 构造带 `opencode` 终端尾部文本（含 `↓ 1 shell · 226.9K (22%) · $10.02 ctrl+p commands`）的 `pane_agent_snapshot`，写入 `pane.agent`，调用 `render_agents` 渲染到 `Buffer`；
  - 断言条目首行圆点字符为 `●` 且样式为 `Color::Green + Modifier::BOLD`；
  - 随后将终端尾部文本更新为空闲底栏，重新构造 `pane_agent_snapshot` 并渲染，断言圆点回落为 `○` 且样式为 `Modifier::DIM`。

---

## P2：实现 5 类 Agent 后台状态探测（使测试转绿）

### T2.1 在 `src/detect/mod.rs` 实现底部窗口与词边界正整数匹配原语

- 目标文件：`src/detect/mod.rs`
- 关键实现：
  - `FOOTER_NON_EMPTY_LINES = 5`、`OPENCODE_STRICT_FOOTER_LINES = 2` 及 5 类 Agent 单位常量表；
  - `Tail::footer_lines(&self, limit: usize) -> impl Iterator<Item = &'a str>`；
  - `starts_with_positive_count_phrase(text: &str, phrases: &[&str]) -> Option<usize>`；
  - `contains_positive_count_phrase(text: &str, phrases: &[&str]) -> bool`；
  - `contains_prefixed_positive_count(text: &str, prefix: char, phrases: &[&str]) -> bool`；
  - `is_exact_positive_count_phrase(trimmed: &str, phrases: &[&str]) -> bool`；
  - `is_opencode_footer_anchor(lower: &str) -> bool`；
  - `is_antigravity_active_subagent_row(trimmed: &str) -> bool` 与 `is_compact_duration_token(token: &str) -> bool`。
- 代码规范检查：
  - 全程禁止 `unwrap()` / `expect()`；
  - UTF-8 安全遍历（仅在 `char_indices()` 边界切片）；
  - 单文件行数控制在 1000 行以内（预计约 580~630 行）。

### T2.2 在 `Tail::working` 与 `Tail::blocked` 接入 5 类 Agent 规则

- 目标文件：`src/detect/mod.rs`
- 关键实现：
  - `AgentKind::OpenCode`：`working()` 增加 `|| self.opencode_background_working()`；
  - `AgentKind::Claude`：`working()` 增加 `|| self.claude_background_working()`，`blocked()` 增加 `|| self.claude_blocked_ultraplan()`；
  - `AgentKind::Codex`：`working()` 增加 `|| self.codex_background_working()`，`blocked()` 增加 `|| self.codex_blocked_subagent()`；
  - `AgentKind::Lx`：`lx_working()` 增加 `|| self.lx_background_working()`，更新 `lx_blocked_subagent()` 支持底部 5 非空行内 `· <N> blocked` / 独行 `<N> blocked`；
  - `AgentKind::Antigravity`：`working()` 增加 `|| self.antigravity_background_working()`。

---

## P3：校验与验收

### T3.1 自动化验证（按影响范围执行）

```bash
rtk cargo fmt --check
rtk cargo test detect::
rtk cargo test ui::left_panel::
rtk cargo clippy --all-targets -- -D warnings
```

### T3.2 验收标准

- [x] `src/detect/tests.rs` 覆盖 5 类 Agent 全部正向、负向防误报、阻塞优先级用例并通过；
- [x] `src/ui/left_panel/tests/` 端到端渲染测试通过（OpenCode 后台 shell 时渲染绿色加粗 `●`，结束后回到暗灰 `○`）；
- [x] `cargo fmt --check` 与 `cargo clippy --all-targets -- -D warnings` 零告警；
- [x] `src/detect/mod.rs` 与 `src/detect/tests.rs` 均在规范行数上限内，生产代码无 `unwrap()`/`expect()`；
- [x] 所有任务均在独立工作区 `.worktrees/sidebar-agent-background-status`（分支 `feat/sidebar-agent-background-status`）内按任务提交，主工作区未改动，等待用户确认是否合并。
