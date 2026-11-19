# 主区纯终端化与 `lx` 独立终端 Agent — 代码评审报告 (`review.md`)

- **评审范围**：`feature/terminal-only-panes` 分支（worktree：`.worktrees/terminal-only-panes`，对比基准 `dev`），覆盖 CLI 双入口、PTY 嵌套环境变量、主区纯终端化、独立 `lx` 窗口运行时、`detect::AgentKind::Lx` 探测与 OSC 模式透传、主输入框权限展示与沙箱文案对齐（含提交 `e675fcdd` ~ `c4b581c6`）
- **特性目录**：`docs/feature/terminal-only-panes-and-lx-agent/`
- **合并状态**：已通过 `--no-ff` 合入 `dev`（merge `a304bddf`，已解决与 `4b6b4fb9`「侧栏 WS 工作区增强与 Agents 生命周期管理」的合并冲突并完成兼容性对齐）；原 worktree `.worktrees/terminal-only-panes`、分支 `feature/terminal-only-panes` 及隔离开发库 `~/.lx-t-dev/db/worktrees/terminal-only-panes-31cff8e8/` 已清理
- **关联文档**：[design.md](design.md) · [task.md](task.md)
- **评审方式**：基于 `codegraph` 与 `codebase-memory-mcp` 检索调用链与爆炸半径，委派 3 个并行子 Agent 分别审计：
  1. CLI 路由、`lx` 二进制与 `scripts/lx`、独立 `lx` 事件循环、键鼠/粘贴与布局持久化；
  2. 状态/更新层、`detect` 探测引擎、沙箱权限命名与系统提示；
  3. UI 渲染、主输入框权限角标、BTW/Subagent 胶囊以及 `design.md` / `task.md` / 规范文档一致性；
  并使用构建出的 `lx` 二进制与 `scripts/lx` 实机执行 CLI 调用验证。
- **结论**：共发现 **10 项问题（P0 1 项、P1 3 项、P2 4 项、P3 2 项）**，已全部闭环修复并通过全量回归与 CLI 实测。

---

## 优先级定义

| 级别 | 判定标准 |
| --- | --- |
| **P0** | 导致独立 `lx` 窗口交互死锁或破坏窗格结构完整性的严重交互缺陷 |
| **P1** | 核心运行时门控缺失、窄分屏窗口黑屏不可用，或终端 Agent 状态探测出现误报/漏报 |
| **P2** | 快捷键防误触/边界缺陷、开发构建数据库路径漂移、带引号启动命令持久化丢失、生产文件超 1000 行规范违例与文档漂移 |
| **P3** | CLI 子命令参数严格度、辅助文档说明、死导出门控与渲染宽字符细节优化 |

---

## 问题分级总览（按 P0 → P3 排序）

| 级别 | 编号 | 模块 / 文件 | 关键点摘要 | 状态 |
| --- | --- | --- | --- | --- |
| **P0** | **P0-1** | `src/event/overlay.rs` | 独立 `lx` 窗口右键可弹出工作区窗格菜单，选 `Open prompt` 导致键盘焦点死锁、`Split` 破坏单窗格 | 已修复 |
| **P1** | **P1-1** | `src/event/standalone.rs` | 独立事件循环漏调 `chat_streams.set_visible_panes`，导致工具 `Pending` 帧渲染门槛失效 | 已修复 |
| **P1** | **P1-2** | `src/ui/standalone.rs`、`src/ui/mod.rs`、`src/ui/toast.rs` | 独立窗口错误沿用工作区 `config.min_width`/`min_height`（40×10），导致 15–39 列窄分屏黑屏且 Toast 丢失 | 已修复 |
| **P1** | **P1-3** | `src/detect/mod.rs` | `AgentKind::Lx` `lx_blocked` 在普通面板+Markdown 复选框下误报 `Blocked`；`lx_working` 在首 token 前纯计时阶段漏报 `Working` | 已修复 |
| **P2** | **P2-1** | `src/event/standalone.rs` | 长按 `Ctrl+C` 触发 `KeyEventKind::Repeat` 绕过双击确认直接退出；`can_idle_quit` 吞掉纯空白草稿与 `rewind` 选中态 | 已修复 |
| **P2** | **P2-2** | `src/main.rs` | `run_standalone_lx` 在 `set_current_dir` 之后才调用 `database_worktree()`，导致 `lx chat -C` 写错库；`LX_TUI_PANE` 未过滤空值/`0` | 已修复 |
| **P2** | **P2-3** | `src/app/state/workspace_layout.rs`、`src/app/state/pane.rs`、`src/app/state.rs` | `with_builtin_lx` 带引号路径无法在启动宽限期落盘；`Tab::split_pane` 仍继承 `view`；`standalone_lx()` 未 `canonicalize` `pane.cwd` | 已修复 |
| **P2** | **P2-4** | `src/ui/main_content/lx.rs`、`src/ui/main_content/lx/tests.rs`、`docs/` | `lx.rs` 达 1017 行超生产上限；`tui-design-requirements.md`、`design.md` 与 `task.md` 存在文档漂移 | 已修复 |
| **P3** | **P3-1** | `src/cli/mod.rs`、`src/cli/help.rs` | `lx chat` 复用 `extract_global_opts` 静默忽略 `--json`/`--color`；`CHAT_HELP` 缺 `lx agent` 用法 | 已修复 |
| **P3** | **P3-2** | `src/ui/style/lx.rs`、`src/ui/main_content/panes.rs`、`src/db/service/layout.rs`、`src/app/update/menu.rs`、`src/ui/main_content/lx/history/permission_switch.rs` | `session_title_badge` 死导出；右侧角标用 `.chars().count()`；布局恢复冗余调 `refresh_lx_status`；残留旧注释 | 已修复 |

---

## 详细问题分析与错误原因

### P0-1：独立 `lx` 窗口右键打开工作区窗格菜单导致输入焦点死锁与状态破坏

- **涉及位置**：`src/event/overlay.rs:726-731`（`open_right_click_menu`）
- **关键点**：
  - 在独立 `lx` 窗口（`state.standalone_lx == true`）下，`geometry.rects` 为全屏单窗格 `[(pane, screen)]`。普通右键（或未命中链接/生图的 `Ctrl + 右键`）落入 `open_right_click_menu` 末尾的 `pane_at` 分支，弹出工作区窗格右键菜单（`Split right` / `Split down` / `Open prompt` / `Switch to ws path` / `Sync ws to terminal path`）。
  - 点击 `Open prompt` 会将 `state.prompt_collapsed` 设为 `false` 并把 `state.focused` 切到 `FocusedContainer::Prompt`，而 `ui::standalone::render` 不渲染右侧栏，导致后续键盘输入全部打入不可见 Prompt 编辑器，主界面彻底卡死；点击 `Split right`/`Split down` 还会拆出无 PTY 的 `Terminal` 窗格。
- **错误原因**：
  - `open_right_click_menu` 从工作区事件循环抽取复用时，只判断了 `pane_at(...)` 与 `active_tab().pane(pane).is_some()`，未拦截 `state.standalone_lx`。
- **修复措施**：
  - 在 `open_right_click_menu` 进入 `pane_at` 分支前增加 `!state.standalone_lx` 门控（保留前置的 `handle_lx_ctrl_right_click` 超链接/生图能力）。
- **验证**：`src/event/standalone/tests.rs::right_click_in_standalone_lx_does_not_open_pane_menu`

---

### P1-1：独立 `lx` 事件循环漏调 `chat_streams.set_visible_panes`，导致工具 `Pending` 帧渲染门槛失效

- **涉及位置**：`src/event/standalone.rs:219-241`（对比 `src/event/mod.rs:467`、`src/event/chat/tool_calls.rs:103-109`）
- **关键点**：
  - `chat::flush_pending_tool_begins` 依赖 `streams.pane_visible(pending.key.pane)` 判定是否先等待一帧渲染 `Pending` 状态后再触发真实工具执行。
  - `event::run` 每轮循环调用 `chat_streams.set_visible_panes(&geometry.rects)`，而 `event::run_standalone` 遗漏了该调用，导致 `visible_panes` 始终为空，所有工具调用均跳过 `Pending` 帧直接开始执行。
- **错误原因**：
  - 从 `event::run` 拆分独立事件循环 `run_standalone` 时漏搬运 `chat_streams.set_visible_panes(&geometry.rects)`。
- **修复措施**：
  - 在 `src/event/standalone.rs` 主循环绘制前补上 `chat_streams.set_visible_panes(&geometry.rects);`。

---

### P1-2：独立 `lx` 窗口错误沿用工作区 `config.min_width` / `min_height`（40×10）导致窄分屏黑屏及 Toast 丢失

- **涉及位置**：`src/ui/standalone.rs:36-39`、`src/ui/mod.rs:162-181`、`src/ui/toast.rs:36-40`
- **关键点**：
  - `config.min_width` / `config.min_height`（默认 `40×10`）是为三栏工作区布局设定的最小尺寸；而 `design.md` 规定无边框独立 `lx` 窗口只需 `8×5`（`main_content::lx::layout` 亦支持至 8 列宽、5 行高）。
  - 在工作区将主区垂直分屏为 15–39 列宽并启动 `lx` 时，`standalone::render` 会直接渲染 `terminal too small (40x10)` 黑屏无法使用，且 `toast::rect` 同样校验 `config.min_width`/`min_height` 导致全局 Toast 消失。
- **错误原因**：
  - 直接复用了工作区整屏的 `config.min_width` / `min_height` 与 `ui::render_min_size_notice`，未区分独立无边框窗口口径。
- **修复措施**：
  - 在 `src/ui/standalone.rs` 定义 `MIN_WIDTH = 8`、`MIN_HEIGHT = 5`，在 `src/ui/mod.rs` 抽出 `render_min_size_notice_dims`，并让 `src/ui/toast.rs` 在 `state.standalone_lx` 下按 `(8, 5)` 校验最小尺寸。
- **验证**：`src/ui/standalone/tests.rs::{undersized_terminal_shows_notice_instead_of_panicking, narrow_split_pane_renders_standalone_lx_and_toast_above_8x5}`

---

### P1-3：`detect` 引擎对 `AgentKind::Lx` 的 `Blocked` 误报与 `Working` 漏报

- **涉及位置**：`src/detect/mod.rs:277-327`
- **关键点**：
  1. `lx_blocked` 的 `self.has("esc cancel") && self.any_has(&["(•)", "( )", "[x]", "[ ]", "other..."])` 会与普通 `@`/`/`/粘贴/`/rewind` 面板冲突：这些面板底栏同样显示 `esc cancel`，只要尾部 24 行聊天历史恰好包含 Markdown 任务列表 `- [ ]` / `- [x]`，就会误判为黄点 `Blocked`（而 `ask` 多选面板底栏已固定包含 `"⇆ tab · ↑↓ select · ↵ toggle"`，已由前序分支精准覆盖）。
  2. 当存在 `in_progress` 计划步骤且首 token 尚未返回时，`chat_bar` 显示计划步骤原文与纯计时 `"(3s)"`（不含 `↓` 与 ` tok)`），原 `lx_stream_stats` 只匹配 `↓... tok)`，导致该阶段漏报为 `Idle`。
- **错误原因**：
  - `esc cancel` 回退匹配过度宽泛引入了常见 Markdown 语法 `[ ]`/`[x]`；`lx_stream_stats` 未覆盖 `stream_stats_label` 在无输出 token 时的纯计时输出格式。
- **修复措施**：
  - 从 `lx_blocked` 的 `esc cancel` 回退条件移除 `"[x]"` 与 `"[ ]"`；在 `lx_stream_stats` 新增 `has_elapsed_stats_tail`，严格匹配空白前置且行尾为 `(<n>s)` / `(<n>m <dd>s)` / `(<n>h <dd>m)` 的实时计时尾缀。
- **验证**：`src/detect/tests.rs::lx_states`（覆盖 Markdown 复选框 + `esc cancel`、首 token 前纯计时行、普通括号文本反例）

---

### P2-1：独立 `lx` 长按 `Ctrl+C` 触发 `Repeat` 直接退出，且 `can_idle_quit` 吞掉空白草稿与 `rewind` 选中态

- **涉及位置**：`src/event/standalone.rs:385-453`
- **关键点**：
  - 终端启用键盘增强协议后，长按 `Ctrl+C` 会连发 `KeyEventKind::Repeat`，原 `handle_quit_key` 仅排除 `Release`，导致长按瞬间把首次待命与第二次 `Repeat` 合并并直接退出；未兼容大写 `Q`/`D`/`C`（CapsLock）。
  - `can_idle_quit` 使用 `input.trim().is_empty()` 导致纯空格/换行草稿被直接退出而非清空，且未检查 `pane.lx.rewind.selected.is_none()`。
- **错误原因**：
  - `handle_quit_key` 漏判 `KeyEventKind::Repeat`；`can_idle_quit` 未校验精确空串与撤回选中态。
- **修复措施**：
  - 过滤 `KeyEventKind::Release | KeyEventKind::Repeat`，匹配 `Char('q' | 'Q' | 'd' | 'D' | 'c' | 'C')`，`can_idle_quit` 改用 `pane.lx.input.is_empty()` 与 `pane.lx.rewind.selected.is_none()`。
- **验证**：`src/event/standalone/tests.rs::ctrl_c_repeat_does_not_confirm_quit_and_whitespace_or_rewind_blocks_idle_quit`

---

### P2-2：`run_standalone_lx` 在 `set_current_dir` 之后才探测 `database_worktree()`，且 `LX_TUI_PANE` 未过滤空值/`0`

- **涉及位置**：`src/main.rs:38-60, 102-115`
- **关键点**：
  - `run_standalone_lx` 先执行 `std::env::set_current_dir(dir)?` 再调用依赖 `Path::new(".")` 的 `database_worktree()`，导致在 linked worktree 开发构建下运行 `lx chat -C /tmp/other` 时落到主开发库而非当前 worktree 隔离库。
  - `LX_TUI_PANE=""` 或 `LX_TUI_PANE="0"` 因使用 `.is_some()` 仍被视为嵌套窗格。
- **错误原因**：
  - 目录切换早于开发 worktree 探测；环境变量只判存在性未判真值。
- **修复措施**：
  - 在分发各入口前统一提前求值 `let db_worktree = database_worktree();`；将 `LX_TUI_PANE` 判定收紧为 `!val.is_empty() && val != "0"`。

---

### P2-3：`with_builtin_lx` 带引号命令持久化丢失、`Tab::split_pane` 视图继承与 `standalone_lx` CWD 未规范化

- **涉及位置**：`src/app/state/workspace_layout.rs:173-184`、`src/app/state/pane.rs:163-179`、`src/app/state.rs:524`
- **关键点**：
  1. `with_builtin_lx` 对含空格路径生成的 `'/path/with spaces/lx-tui' chat` 用 `split_whitespace().next()` 截取会保留前单引号，使 `identify_agent` 返回 `None`，150ms 启动延迟期内退出会丢失 `lx` 标签持久化。
  2. `Tab::split_pane` 仍从源窗格复制 `pane.view`，未在状态层锁死工作区新分割窗格只能为 `PaneView::Terminal`。
  3. `standalone_lx()` 将 `pane.cwd` 设为原始 `current_dir()`，macOS `/var` 符号链接下可能与 `canonicalize` 后的 `workspace.cwd` 不一致。
- **错误原因**：
  - 未使用 shell token 解析器拆解带引号启动命令；`PaneView` 保留后的边界未在 `split_pane` 收口；未对 `pane.cwd` 做 `canonicalize`。
- **修复措施**：
  - `to_persisted_layout` 优先使用 `shlex::split(&launch.command)` 提取首 token；`Tab::split_pane` 固定保持 `Pane::new()` 的 `PaneView::Terminal`（同步显式化依赖多 `Lx` 窗格的 3 个旧测试夹具）；`standalone_lx()` 对 `pane.cwd` 执行 `std::fs::canonicalize`。
- **验证**：`src/app/state/workspace_layout/tests.rs::persists_quoted_pending_builtin_lx_launch_command`、`src/app/state/tests.rs::split_pane_keeps_terminal_view_and_focuses_new_pane`

---

### P2-4：`src/ui/main_content/lx.rs` 超 1000 行上限与多处文档漂移

- **涉及位置**：`src/ui/main_content/lx.rs`（原 1017 行）、`docs/standards/tui-design-requirements.md:24`、`docs/feature/terminal-only-panes-and-lx-agent/{design,task}.md`
- **关键点**：
  - 新增 `render_with_sandbox` 后 `src/ui/main_content/lx.rs` 达 1017 行，超过生产文件 1000 行上限（注：存量 `src/ui/tests.rs` 等超大测试文件属 `dev` 历史债务，本分支未新增堆积）。
  - `tui-design-requirements.md` 第 24 行末尾仍残留 `ws:末两段`、`lx-[<选中入口名>]` 等废除条款；`design.md` 与 `task.md` 未同步模式透传、`Read Only`/`Workspace Write`/`Full Access`、主输入框权限角标、`<sandbox label=...>`、`/session` `Ctrl+C` 守卫、不存在的 `src/event/standalone/input.rs` 与过期测试结果。
- **错误原因**：
  - 迭代提交后未将测试辅助从生产文件迁入 `tests.rs`，也未同步清理旧设计条款。
- **修复措施**：
  - 将 `render_history_for_test` 与 `blit_grid` 迁入 `src/ui/main_content/lx/tests.rs`（`lx.rs` 降至 **979 行**）；同步修正三份文档并新增本 `review.md`。

---

### P3-1：`lx chat` 静默忽略 `--json` / `--color` 且 `CHAT_HELP` 缺失 `lx agent` 用法

- **涉及位置**：`src/cli/mod.rs:135-147`、`src/cli/help.rs:121-134`
- **关键点**：`parse_chat` 复用 `extract_global_opts` 会静默接受并丢弃无头子命令专用的 `--json` / `--color`；`CHAT_HELP` 的 `Usage` 未写出别名 `lx agent`。
- **错误原因**：图省事复用全量全局选项提取器而非仅解析 `-h`/`--help` 与 `-C`/`--cd`。
- **修复措施**：`parse_chat` 改用独立循环仅消费 `-h`/`--help` 与 `-C`/`--cd`，对 `--json`/`--color` 明确报错拒绝；`CHAT_HELP` 补全 `lx agent [-C, --cd <DIR>]`。
- **验证**：`src/cli/tests/args_and_help_tests.rs::chat_routes_to_standalone_window_only_when_requested_or_nested`

---

### P3-2：死导出 `session_title_badge`、右侧角标宽度口径与冗余状态刷新清理

- **涉及位置**：`src/ui/style/lx.rs:400`、`src/ui/main_content/panes.rs:110-153`、`src/db/service/layout.rs:167-174`、`src/app/update/menu.rs:339`、`src/ui/main_content/lx/history/permission_switch.rs:6`
- **关键点**：`session_title_badge` 仅剩单元测试调用；`render_border_right_label` 用 `.chars().count()` 且按 `+1` 步进绘制；`restore_workspace_layout` 仍对工作区纯终端窗格循环调用 `refresh_lx_status`；两处注释残留旧术语。
- **错误原因**：功能收敛后未同步清理测试专用样式导出、宽字符绘制口径及历史注释。
- **修复措施**：`session_title_badge` 加 `#[cfg(test)]` 门控；`render_border_right_label` 改用 `UnicodeWidthStr::width` 与按显示宽度推进列；移除 `restore_workspace_layout` 的冗余 `refresh_lx_status` 循环并更新过时注释。

---

## 复审与 CLI 调用验证

### 1. 代码格式、静态检查与全量测试

- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：通过（0 warnings, 0 errors）
- `cargo test --lib`：**`6191 passed; 0 failed; 6 ignored`**
- 全量 14 个集成测试套（`cargo test --tests -- --test-threads=2`）：全部通过（含 `lx_paste` 5/5、`trust_prompt` 6/6、`terminal_wheel` 5/5、`prompt_copy` 4/4、`cursor_steady` 1/1 等）
- 行数合规检查：`wc -l src/ui/main_content/lx.rs` = **`979` 行**（`<= 1000`）

### 2. 抽取后的 `lx` Agent CLI 调用实测

通过构建产物 `target/debug/lx` 与 `scripts/lx` 验证抽取后的 `lx` 二进制在外部终端与模拟窗格嵌套环境下（`LX_TUI_PANE=1`）均完整支持 CLI 调用：

| 验证命令 | 实测结果 |
| --- | --- |
| `target/debug/lx --help` / `target/debug/lx chat --help` / `target/debug/lx agent --help` | 正常输出根帮助与包含 `lx chat` / `lx agent` 的独立窗口帮助 |
| `target/debug/lx chat --json` | 按预期报错拒绝：`lx-tui: unknown option '--json'; run 'lx chat --help' for usage` |
| `target/debug/lx exec --ephemeral --json "Reply with exactly: CLI_OK"` | 无头 Agent 轮次成功执行，JSONL 流返回 `"text":"CLI_OK"` 并统计 `usage` |
| `LX_TUI_PANE=1 target/debug/lx exec --ephemeral --json "Reply with exactly: PANE_CLI_OK"` | 即使处于窗格嵌套环境变量下，显式 CLI 子命令不被独立窗口劫持，正常返回 `"text":"PANE_CLI_OK"` |
| `LX_TUI_PANE=1 target/debug/lx session list --limit 2 --json` | 正常输出当前工作区 JSON 会话列表 |
| `(cd /private/.../T/opencode && ./scripts/lx session list --limit 1 --json)` | 保留调用方当前工作目录 `pwd` 并直接以 `target/debug/lx` 执行 CLI 查询（`"workspace": "/private/.../T/opencode"`） |

### 3. 合入 `dev`（`a304bddf`）与 `4b6b4fb9` 兼容性对齐及回归结果

- **跨分支兼容性对齐**：
  - 统一 `AgentKind`（移除 `SidebarAgentKind`），使 `AgentKind::Lx` 无缝接入 `4b6b4fb9` 引入的 `MenuCommand::RestartAgent`（在独立 PTY 中运行 `lx` 支持原地重启）、`Pane::retained_terminal_agent()`（`agent_entry_count()` 与 `accepts_agent_title()` 同步纳入已退出保留态）与退出兜底标签 `"exited"`（未退出时继续显示 `agent_snapshot_label` 透传的 `lx-native` / `lx-web-*`）；
  - `update_pane_agent` 与 `to_persisted_layout` 统一采用 `shlex::split` 解析带引号的内置回退命令（如 `'/.../lx-tui' chat`），避免快照匹配失败或重启丢失原命令；
  - 移除 `src/event/mod.rs` 中的重复 `pump_mention_scan` / `pump_lx_mention_scan`，将 `src/event/standalone.rs` 统一切至 `super::commands::pump_lx_mention_scan`；保持所有改动生产文件行数均 `<= 995`（上限 `<= 1000`）；
  - `src/db/service/layout.rs` 与 `tests.rs` 同时保留 `PersistedAgentSlot::Lx` 跳过、`terminal_agent_exited` 恢复保护及 `standalone_lx` 不覆写工作区布局。
- **合入后全量验证（`dev` @ `a304bddf`）**：
  - `cargo fmt --check`：通过
  - `cargo clippy --all-targets -- -D warnings`：通过（0 warnings）
  - `cargo test --lib`：**6205 passed**，6 ignored；3 项失败均为 `dev` 基线既有的 `event::tests::workspace_history`（主仓库存在时 `AppState::demo()` 记录了当前仓库目录），与本特性无关；受影响模块（`app::update::menu` 36/36、`app::update::pane` 4/4、`event::tests::agent_menu` 22/22、`ui::left_panel` 47/47、`db::service::layout` 5/5、`event::standalone`、`ui::standalone`、`detect`、`cli`）全部通过
  - 全量 15 个集成测试文件（`tests/*.rs`）：全部通过（`65 passed; 0 failed; 2 ignored`）
  - `dev` 构建产物 `target/debug/lx` 与 `./scripts/lx` CLI 实测（`lx chat --help`、`lx exec --ephemeral --json`、`LX_TUI_PANE=1 lx exec --ephemeral --json`、异地 `pwd` `./scripts/lx session list`）全部通过
