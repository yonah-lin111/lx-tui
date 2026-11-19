# 主区纯终端化与 `lx` 独立终端 Agent 执行清单

> 关联设计文档：[design.md](design.md)
> 执行前提：**需用户审核确认 [design.md](design.md) 与本文件后方可开始修改代码。**
> 规范要求：每完成一阶段须在对应子模块补齐单元测试，严格控制生产单文件 `<= 1000` 行（拆分子模块控制在 ~500 行）、测试单文件 `<= 1500` 行（建议 `< 1000` 行），禁止在生产代码中使用 `unwrap()` / `expect()`，全部用户可见文案集中于 `src/ui/text.rs`。

---

## 阶段 1：二进制入口、`scripts/lx`、PTY 嵌套环境变量与 CLI 路由

- [x] **1.1 更新 `Cargo.toml` 双二进制声明**
  - 文件：`Cargo.toml`
  - 改动：
    - `[package]` 新增 `default-run = "lx-tui"`；
    - 新增 `[[bin]] name = "lx-tui"` 与 `[[bin]] name = "lx"`，均指向 `path = "src/main.rs"`。
- [x] **1.2 修复 `scripts/lx` 保留调用方工作目录与进程名**
  - 文件：`scripts/lx`
  - 改动：移除永久性 `cd "$root"`，改为 `(cd "$root" && cargo build --bin lx --quiet)` 后在当前 `pwd` 下 `exec "$target_dir/debug/lx" "$@"`。
- [x] **1.3 PTY 注入嵌套标记环境变量**
  - 文件：`src/pty/mod.rs`
  - 改动：定义 `pub const LX_TUI_PANE_ENV: &str = "LX_TUI_PANE";`，在 `PtySession::spawn` 中写入 `command.env(LX_TUI_PANE_ENV, "1");`。
- [x] **1.4 扩展 CLI 路由与帮助文案**
  - 文件：`src/cli/mod.rs`、`src/cli/help.rs`、`src/main.rs`
  - 改动：
    - 新增 `ChatCli { pub cwd: Option<PathBuf> }`、`CliAction::Chat(ChatCli)`、`HelpTopic::Chat` 与 `CHAT_HELP`（同步更新 `ROOT_HELP`）；
    - 新增 `parse_cli_with_nested<I, T>(args: I, nested_pane: bool)` 纯函数，支持 `"chat" | "agent"` 子命令及 `nested_pane == true` 时无参数路由至 `CliAction::Chat`；`parse_cli` 保持传 `false` 隔离测试环境；
    - `src/main.rs` 在 `run()` 中读取 `std::env::var_os(lx_tui::pty::LX_TUI_PANE_ENV).is_some()` 并调用 `parse_cli_with_nested`，为 `CliAction::Chat` 新增 `run_standalone_lx(config, cli.cwd.as_deref())`。
  - 测试：`src/cli/tests/args_and_help_tests.rs` 补充 `parse_cli_with_nested`、`chat`/`agent`、`chat -C`、`chat --help` 与 `help chat` 用例，并验证外层测试不受环境影响。

---

## 阶段 2：`detect` 引擎新增 `AgentKind::Lx` 与三态文本仲裁

- [x] **2.1 `AgentKind::Lx` 注册与别名表**
  - 文件：`src/detect/mod.rs`
  - 改动：
    - `AgentKind` 新增 `Lx` 变体；`ALL_AGENT_KINDS` 扩展为 `[AgentKind; 9]` 并将 `AgentKind::Lx` 置于首位；
    - `launch_names(AgentKind::Lx)` 返回 `&["lx", "lx-tui"]`。
- [x] **2.2 `AgentKind::Lx` 尾部屏幕三态仲裁（`Blocked` / `Working` / `Idle`）**
  - 文件：`src/detect/mod.rs`
  - 改动：
    - `Tail::blocked(AgentKind::Lx)`：识别审批面板（`"y/a/n · esc deny"`、`"r/a/n · esc deny"`、`"sandbox escalation"`、`"sandbox blocked command"`、`"sandbox rule requires approval"`）、`ask` 面板（`"⇆ tab · ↑↓ select"`、`"⇆ tab · ↑↓ scroll"`、`"↑↓ select · ↵ submit"`、`"esc again to cancel"`，及 `"esc cancel"` 搭配选项标记）与底部状态行 `<数字> blocked` 标记；
    - `Tail::working(AgentKind::Lx)`：识别加载阶段文案（`"thinking..."`、`"running tools..."`、`"waiting for agents..."`、`"compacting context..."`、`"generating report..."`、`"searching the web"`、`"generating recap..."`、`"working..."`）、Esc 停止待命短语及 `chat_bar` 实时统计（行内同时含 `↓` 与 ` tok)`）；
    - 未命中上述信号时回退 `AgentState::Idle`。
- [x] **2.3 同步文案表与探测单测**
  - 文件：`src/ui/text/workspace.rs`、`src/detect/tests.rs`
  - 改动：
    - `agent_label(AgentKind::Lx) => "lx"`；
    - `src/detect/tests.rs` 更新 `ALL_AGENT_KINDS.len() == 9`、新增 `identify_agent("lx")` / `identify_agent("lx-tui")` 与 `lx_states()`（覆盖欢迎页 Idle、思考/工具/自定义 todo 统计 Working、ask/审批/阻塞子 agent Blocked、`/model` 面板不误报 Blocked、Blocked 优先于 Working）。

---

## 阶段 3：主区纯终端化、切换按钮移除与状态/持久化收敛

- [x] **3.1 移除 `PaneView` 与工作区双视图状态**
  - 文件：`src/app/state/pane.rs`、`src/app/state.rs`
  - 改动：
    - 删除 `PaneView` 枚举与 `Pane::view` 字段；`Tab::split_pane` 不再复制 `view`；
    - 删除 `SidebarAgentKind` 枚举；`SidebarAgentEntry.kind` 改为 `AgentKind`；
    - `Pane::agent_title_override`、`Pane::agent_display_title`、`Pane::accepts_agent_title`、`Pane::set_agent_title_override` 统一仅基于 `AgentKind` / `pane.agent` / `pane.terminal_agent_title` 工作；
    - `AppState` 新增 `pub standalone_lx: bool`、`pub lx_quit_armed_at: Option<Instant>`、`pub fn standalone_lx() -> Self`、`pub fn standalone_pane_id(&self) -> Option<PaneId>`、`pub fn is_lx_pane(&self, id: PaneId) -> bool`。
- [x] **3.2 `src/app/state/compact.rs`、`AppState::agent_*` 与 `has_streaming_lx` 收敛**
  - 文件：`src/app/state/compact.rs`、`src/app/state.rs`
  - 改动：
    - `agent_entries_for_workspace` 与 `agent_entry_count` 移除 `pane.lx.has_active_session()` 分支，统一只扫描 `pane.agent`；
    - `has_streaming_lx` 仅在 `self.standalone_lx` 时扫描 `self.standalone_pane_id()`。
- [x] **3.3 主区渲染与切换按钮/文案彻底移除**
  - 文件：`src/ui/main_content/mod.rs`、`src/ui/main_content/panes.rs`、`src/ui/text.rs`、`src/ui/text/tooltip.rs`、`src/app/tooltip.rs`、`src/ui/tooltip.rs`
  - 改动：
    - `src/ui/main_content/mod.rs` 删除 `toggle_button` / `toggle_label` / `toggle_button_at` / `draw_toggle_button` / `toggle_width` / `TOGGLE_MARGIN`；`render` 与 `scrollbar` 直接调用 `render_terminal` 与 `terminal_scrollbar`；
    - `src/ui/main_content/panes.rs` 删除 `lx_title_line`、`build_lx_title_spans`、`render_pane_identity_label` 及按钮调用，统一纯终端标题（`OSC → cwd → pane N` + `(exited)`）与右侧 `agent:<name>` 标签；
    - 删除 `text::LX_TOGGLE_TERMINAL`、`text::LX_TOGGLE_LX`、`TooltipTarget::PaneToggle`。
- [x] **3.4 右键菜单与 `update` 层收敛**
  - 文件：`src/app/overlay.rs`、`src/app/update/menu.rs`、`src/ui/overlay/menu.rs`、`src/app/update/pane.rs`、`src/app/update/pane/runtime.rs`、`src/app/update/workspace.rs`、`src/app/update/agent_title.rs`、`src/app/update/new_agent.rs`、`src/event/overlay.rs`
  - 改动：
    - 移除 `MenuCommand::SwitchToTerminal` / `MenuCommand::SwitchToLx` 及其打开/执行/文案映射；`SyncWorkspaceToTerminalCwd` 移除 `view == PaneView::Terminal` 限制；
    - 移除 `update::toggle_pane_view` 与 `focus_agent_pane_view`，统一使用 `update::focus_agent_pane(state, pane)`；
    - `close_agent` 统一调用 `close_terminal_agent`；`OverlayTarget::Agent.kind` 与 `AgentTitleDialog.kind` 改为 `AgentKind`；
    - `New agent` 打开前刷新安装列表：若 `PATH` 未命中 `AgentKind::Lx`，注入内置兜底 `<current_exe_quoted> chat` 到列表首位。
- [x] **3.5 左侧 `Agents` 渲染与命中统一**
  - 文件：`src/ui/left_panel/mod.rs`、`src/ui/mod.rs`、`src/ui/text/workspace.rs`
  - 改动：
    - 收敛侧栏数据类型至单一 `AgentKind`（`AgentKind::Lx` 走通用终端 Agent 轨道）；保留 `LX_AGENT_*` / `lx_agent_label` 与 `agent_snapshot_label` 用于读取 OSC 0 透传的当前模式名（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*`）；
    - `AgentListItem.kind: AgentKind`；`is_active_item` 仅判断 `item.tab_index == active_tab && item.pane_id == focused`；
    - `agent_target_at(...) -> Option<PaneId>`，事件层点击直接调用 `update::focus_agent_pane(state, pane)`。
- [x] **3.6 工作区布局持久化与历史库兼容**
  - 文件：`src/app/state/workspace_layout.rs`、`src/db/service/layout.rs`、`src/event/layout.rs`
  - 改动：
    - 移除 `pane_view_to_str` / `pane_view_from_str`；`PersistedPane.view` 固定存 `"terminal"`；`to_persisted_layout` 仅写 `PersistedAgentSlot::Terminal`；
    - `restore_workspace_layout` 忽略 `PersistedPane.view` 与历史 `PersistedAgentSlot::Lx` 行；仅恢复 `PersistedAgentSlot::Terminal`（含 `AgentKind::Lx`）；
    - `src/event/layout.rs` 移除工作区模式下的 `pump_lazy_chat_loads` 路径（保留 `restoring_agent_due` 与 `pump_with_layout_sync`）。
- [x] **3.7 更新阶段 3 相关测试**
  - 文件：`src/ui/main_content/tests.rs`、`src/ui/tests.rs`、`src/ui/left_panel/tests/mod.rs`、`src/app/state/pane/tests.rs`、`src/app/state/compact/tests.rs`、`src/app/state/workspace_layout/tests.rs`、`src/db/service/layout/tests.rs`、`src/app/update/menu/tests.rs`、`src/app/update/new_agent/tests.rs`、`src/event/tests/agent_menu.rs`、`src/event/tests/layout_persistence.rs`、`src/event/tests/mouse_click.rs`
  - 要求：同步移除双视图/切换按钮过期断言，新增单一 `AgentKind::Lx` 渲染、菜单、`New agent` 内置兜底、关闭与持久化恢复验证；测试文件超 1500 行时按场景聚类拆分，不得向大文件继续堆积。

---

## 阶段 4：独立 `lx` 终端窗口运行时（UI、输入、鼠标、OSC 标题与退出）

- [x] **4.1 无边框内容几何 helper 与 `/exit` 斜杠命令**
  - 文件：`src/tiling.rs`、`src/app/state/lx/slash.rs`、`src/app/update/chat/slash.rs`、`src/app/update/pane.rs`、`src/app/update/chat/*.rs`、`src/ui/text.rs`
  - 改动：
    - `tiling.rs` 提供 `lx_input_size_inner(cols, rows)` 与 `lx_ask_editor_size_inner(cols, rows)`；`app::update::pane::resize_standalone_lx(state, area)` 使用无边框全屏尺寸刷新 `pane.lx` 与 `ask` 编辑器；
    - 新增 `SlashCommand::Exit`（名 `"exit"`，别名 `&["quit"]`，AiWeb 模式同步开放），触发时清空输入/面板并置 `state.should_quit = true`；
    - `open_model_picker` 及 `src/app/update/chat/{mod,mcp,fork,viewport,rewind,thinking,loading,user_shell,recap}.rs`、`src/app/update/interaction.rs`、`src/app/update/pane/popups.rs` 全部 `PaneView::Lx` 门控统一替换为 `state.is_lx_pane(pane)`；
    - `src/event/mouse/press/lx.rs:360` 取消 `PaneKind::Terminal` 限制，统一校验 `state.is_lx_pane(pane)`（兼容独立 `Placeholder` 单窗格）；
    - `src/app/update/pane.rs` 与 `src/event/standalone.rs` 支持独立窗口下的空输入 `Ctrl+D` 退出与 2 秒窗口双击 `Ctrl+C` 退出（通过页内 Toast 展示 `LX_EXIT_CTRL_C_HINT`）。
- [x] **4.2 独立 `lx` 全屏 UI 渲染模块**
  - 文件：`src/ui/standalone.rs` [NEW]、`src/ui/layout.rs`、`src/ui/mod.rs`、`src/ui/toast.rs`
  - 改动：
    - 新增 `src/ui/standalone.rs`：基于全屏 `area` 与独立窗口 `8×5` 最小尺寸约束调用 `main_content::lx::render_with_sandbox`，叠绘 `overlay::render` 与 `toast::render`，并仲裁隐藏被 toast 覆盖的硬件光标；
    - `ui::render_cached` 在 `state.standalone_lx` 为真时直接分派 `standalone::render`；
    - `ui/main_content/lx/chat_bar.rs::jump_bottom_hit` 与 `ui/main_content/lx/selection.rs` 等兼容无边框 `state.pane_inner(rect)` 口径。
- [x] **4.3 输入路由与鼠标链路独立/工作区解耦**
  - 文件：`src/input/mod.rs`、`src/event/input.rs`、`src/event/paste.rs`、`src/event/mouse/hit.rs`、`src/event/mouse/press.rs`、`src/event/mouse/press/lx.rs`、`src/event/mouse/wheel.rs`、`src/event/mouse/hover.rs`、`src/event/mouse/autoscroll.rs`
  - 改动：
    - `src/input/mod.rs` 与 `src/event/standalone.rs`：独立模式下支持 `Ctrl+Q`（未被外层拦截时直出退出动作）、空输入且无面板/选区/流式任务时 `Ctrl+D` / 双击 `Ctrl+C` 退出；工作区模式下 `pane_lx` 恒为 `false`；
    - `src/event/mouse/hit.rs` 与 `AppState::pane_inner` 修正无边框独立模式下的 `lx_toast_at`、`dismiss_lx_toast_outside`、`lx_pane_at`、`apply_lx_chat_hit`、`wheel_lx_selection`、`autoscroll` 等坐标；
    - 工作区鼠标路径（`press.rs` / `wheel.rs` / `hover.rs`）对纯终端窗格一律直通终端选区或 `forward_pane_mouse_event`。
- [x] **4.4 独立 `lx` 事件循环与 OSC 标题同步**
  - 文件：`src/event/standalone.rs` [NEW]、`src/event/mod.rs`
  - 改动：
    - 新增 `pub fn run_standalone(tui: &mut Tui, state: &mut AppState, config: &Config, mut persistence: Persistence) -> io::Result<()>`：
      - 初始化 tokio runtime、`recover_startup`、模型快照、`connect_env`、`subagents_config`、`sandbox`、`chat_streams`、`connect_tasks`、`McpManager`、`skills_preload`、`AGENTS.md`、当前 `cwd` 与 Git 元数据泵（确保 linked worktree 共享仓库会话键）；
      - **不启动** `SettingsService`、工作区布局落盘、`PtySession`、`poll_process_cwds` 与 `poll_active_agents`；
      - 主循环处理终端按键/粘贴/鼠标事件、100ms loading 转轮、500ms 后台任务页刷新、`pump_chat_streams`、`set_visible_panes`、标题/recap/rewind/compact/user_shell/process/subagent/btw/ai_web 事件；
      - 同步维护终端 OSC 0 标题（`<mode>` 或 `<mode> · <session_title>`，过滤控制字符），退出时重置 OSC 标题并等待在途进程组 reap（最长 3 秒）；
    - `src/event/mod.rs` 清理工作区中不再需要的 `lx` 窗格初始化逻辑。
- [x] **4.5 独立窗口与既有 `lx` 交互测试迁移与补充**
  - 文件：`src/ui/standalone/tests.rs` [NEW]、`src/event/standalone/tests.rs` [NEW]、`src/event/tests/lx_view.rs`、`src/event/tests/lx_ask_task.rs`、`src/event/tests/lx_toast.rs`、`src/event/tests/prompt_editor.rs`、`src/event/tests/focus_and_paste.rs`、`src/event/tests/mouse_drag.rs`、`src/event/tests/terminal.rs`、`src/event/tests/compact.rs`、`tests/lx_paste.rs`
  - 要求：
    - 原在 `PaneView::Lx` 下验证 `lx` 对话行为的用例迁移为 `AppState::standalone_lx()` 与全屏矩形验证（保证无外框下点击/选区/滚动条/ask/task/toast 全绿）；
    - 在 `src/event/standalone/tests.rs`、`src/ui/standalone/tests.rs` 与 `tests/lx_paste.rs` 补充：无外框全屏渲染、窄屏 `8×5` 门限、`/exit` 与 `/quit` 命令退出、空输入 `Ctrl+D` 与双击 `Ctrl+C` 退出（含忙碌/非空/面板/repeat 防误退）、右键防窗格菜单、OSC 标题生成与控制字符清洗。

---

## 阶段 5：规范文档更新、后续增强与评审修复

- [x] **5.1 同步规范文档**
  - 文件：`docs/standards/tui-design-requirements.md`、`docs/standards/project-directory-structure.md`
  - 改动：按本设计更新主区纯终端描述、切换按钮移除、侧栏 `Agents` 同步模式标签、`New agent` 兜底、独立 `lx` 窗口交互及模块目录结构。
- [x] **5.2 模式透传、主输入框权限展示与沙箱文案统一（`11b5700f`、`bb7912e4`）**
  - 文件：`src/event/standalone.rs`、`src/detect/mod.rs`、`src/ui/text/workspace.rs`、`src/ui/main_content/{panes.rs,lx.rs,lx/input.rs}`、`src/ui/left_panel/mod.rs`、`src/ui/overlay/menu.rs`、`src/config/sandbox.rs`、`src/chat/prompt.rs`、`assets/{settings_sandbox.js,web.html}`
  - 改动：
    - 独立 `lx` 窗口按当前所选入口/站点发射 OSC 0 模式前缀（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-deepseek|gemini|grok`），外层窗格顶边框 `agent:<mode>`、侧栏 `Agents` 与 `AgentMenu` 同步展示当前模式；
    - 三档沙箱模式展示名统一为 `Read Only` / `Workspace Write` / `Full Access`（保持底层 `read-only` / `workspace-write` / `danger-full-access` 协议键），同步更新 TUI、Web 设置页、`LX_SYSTEM_PROMPT` 与 `<sandbox mode="..." label="...">`；
    - 移除主 `lx` 输入框右上角会话标题胶囊（保留 BTW 与 Subagent 面板胶囊），改为在非 `AiWeb` 模式下以纯前景色显示当前沙箱权限名；
    - `/session` 等面板或审批/提及/块面板打开时屏蔽空闲 `Ctrl+C`/`Ctrl+D` 退出，确保 `/session` 内 `Ctrl+C` 复制会话 ID，并使非退出键撤回待命状态。
- [x] **5.3 代码评审、P0–P3 缺陷修复与 CLI 验证（见 [review.md](review.md)）**
  - 改动：禁止独立 `lx` 窗口右键弹出工作区窗格菜单（P0-1）；补齐 `chat_streams.set_visible_panes`（P1-1）；独立窗口采用 `8×5` 最小尺寸门限（P1-2）；修复 `detect` `lx_blocked` Markdown 复选框误报与首 token 前纯计时漏报（P1-3）；修复 `Ctrl+C` `Repeat` 连按退出/空白草稿/`rewind` 守卫（P2-1）、`run_standalone_lx` `database_worktree()` 时序与 `LX_TUI_PANE` 判定（P2-2）、`shlex` 带引号命令持久化/`split_pane`/`canonicalize`（P2-3）、`src/ui/main_content/lx.rs` 拆回 `<= 1000` 行与文档同步（P2-4），以及 CLI `chat` 参数校验与渲染宽度/注释细节（P3-1/P3-2）。
- [x] **5.4 最终检查与全量回归**
  - 命令：
    1. `cargo fmt --check`
    2. `cargo clippy --all-targets -- -D warnings`
    3. `cargo test --lib` 与集成测试全量
    4. CLI 实机验证（`lx --help`、`lx chat --help`、`lx chat --json` 报错、`lx exec --ephemeral --json`、`LX_TUI_PANE=1 lx exec --ephemeral --json`、`./scripts/lx` 保留调用方 `cwd`）
  - 手动验证建议（由用户在真实终端运行验证）：
    - 在系统终端执行 `./scripts/lx` 或 `cargo run` 启动工作区 TUI，确认主区全部为终端、右上角无切换按钮；
    - 在工作区其他项目目录的终端里执行 `lx`，确认保留该项目 `cwd` 打开独立无外框 `lx` 窗口、左侧 `Agents` 与窗格角标显示当前模式（如 `lx-native` / `lx-hybrid`，运行变绿、审批/ask 变黄）、输入 `/exit` 返回原 shell；
    - 测试在外部终端直接执行 `lx chat` 与左侧 `Agents -> New agent -> lx`。

---

## 实施结果（2026-11-19）

- 阶段 1–5 全部落地并经 `--no-ff` 合入 `dev`（merge `a304bddf`），已与 `4b6b4fb9`（侧栏 WS 工作区持久化、后台 PTY 懒启动、Agent 重启与退出保留生命周期）完成冲突解决与兼容性对齐；原 worktree `.worktrees/terminal-only-panes`、分支 `feature/terminal-only-panes` 及隔离开发库 `~/.lx-t-dev/db/worktrees/terminal-only-panes-31cff8e8/` 已清理。
- 合入后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 通过；`cargo test --lib` 通过 `6205` 项（6 ignored，仅 3 项 `dev` 基线既有的 `event::tests::workspace_history` 在主仓库运行时的路径断言失败，受影响全部模块全绿）；全量 15 个集成测试文件（65 passed, 2 ignored）与 `lx exec` / `./scripts/lx` CLI 实测全部通过。
- 实施偏差：保留 `PaneView` 枚举作为内部内容标记（`Terminal` 默认且 `split_pane` 固定新建 `Terminal`，`Lx` 仅独立窗口使用），以复用既有 lx 交互门控与测试；工作区窗格全部为 `Terminal`，切换按钮/菜单项/`SidebarAgentKind` 均已删除；OSC 0 模式前缀按当前入口/站点细分为 `lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*`；`AgentKind::Lx` 与其他终端 Agent 同等支持侧栏右键 `Restart` 与带标题/绑定退出保留。
