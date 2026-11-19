# 主区纯终端化与 `lx` 独立终端 Agent 设计方案

> 状态：**已合入 `dev`（merge `a304bddf`，已评审并清理 worktree）**（2026-11-19）
> 规范依据：
> - [`AGENTS.md`](../../../AGENTS.md)
> - [`docs/standards/project-directory-structure.md`](../../standards/project-directory-structure.md)
> - [`docs/standards/code-writing-standards.md`](../../standards/code-writing-standards.md)
> - [`docs/standards/tui-design-requirements.md`](../../standards/tui-design-requirements.md)
> 配套执行清单：[task.md](task.md) · 代码评审：[review.md](review.md)

> **实施偏差与后续演进（2026-11-19）**：
> 1. 最终实现保留 `PaneView` 作为窗格内容标记（`Terminal` 默认且 `Tab::split_pane` 固定新建 `Terminal`，`Lx` 仅独立窗口使用），而不是删除枚举；工作区所有窗格恒为 `Terminal`，`[>_]`/`[lx]` 按钮、`Switch to lx`/`Switch to terminal` 菜单与 `SidebarAgentKind` 均已移除。这样既满足“主区纯终端”的用户可见行为，又复用既有 lx 交互门控与测试，减少回归面。
> 2. 独立 `lx` 窗口通过 OSC 0 发射当前模式标签（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-deepseek|gemini|grok`，有会话标题时为 `<mode> · <session_title>`），外层 `detect::parse_lx_mode_title` 与 `text::agent_snapshot_label` 据此在窗格右上角 `agent:<mode>`、侧栏 `Agents` 列表和 `AgentMenu` 标题同步显示当前模式（仍使用单一 `AgentKind::Lx` 轨道，不拆分多套持久化槽位）。
> 3. 三档沙箱模式在 TUI、Web 设置页、主系统提示与 `<sandbox mode="..." label="...">` 统一为 `Read Only` / `Workspace Write` / `Full Access`；主 `lx` 输入框右上角去掉会话标题胶囊（BTW 与 Subagent 面板右上角胶囊保留），改为以纯前景色显示当前权限名（`AiWeb` 模式隐藏）。

---

## 0. 现状核实（基于 Codegraph 与 Codebase Memory 核查）

| 维度 | 现状实现位置 | 存在问题 / 对本次改造的影响 |
|---|---|---|
| **窗格双视图模型** | `src/app/state/pane.rs:46-51, 115-139, 225-240`；`PaneView::{Lx, Terminal}`，`Pane::new()` 默认 `PaneView::Lx` | 工作区窗格被绑定在 `Lx` 欢迎页与 `Terminal` 网格互斥模型上；移除双视图后，工作区主区窗格应一律为纯终端。 |
| **主区渲染与切换按钮** | `src/ui/main_content/mod.rs:26-96`、`src/ui/main_content/panes.rs:17-287`、`src/ui/text.rs:53-54` | 顶边框右上角绘制 `[>_]`/`[lx]` 切换按钮（`toggle_button` / `draw_toggle_button`），`PaneView::Lx` 下绘制 `lx-<entry>` 标题与 `render_pane_identity_label`。需移除切换按钮及 `PaneView::Lx` 分派。 |
| **窗格右键菜单与 Tooltip** | `src/app/overlay.rs:406-407`、`src/app/update/menu.rs:187-190, 548-552`、`src/ui/overlay/menu.rs:124-125`、`src/app/tooltip.rs:37`、`src/ui/tooltip.rs:115-126` | 存在 `MenuCommand::SwitchToTerminal` / `MenuCommand::SwitchToLx` 与 `TooltipTarget::PaneToggle(PaneId)`；需移除，且 `SyncWorkspaceToTerminalCwd` 不再受 `view == PaneView::Terminal` 门控。 |
| **独立 `lx` 窗口承载载体** | `src/ui/main_content/lx.rs`（983 行）及 `src/ui/main_content/lx/*`、`src/app/state/lx.rs`、`src/app/update/chat/*`、`src/event/chat/*` | 全部交互（品牌区、历史消息、`chat_bar`、输入框、`@`/`/`/粘贴/审批/`ask`/后台任务页、AI Web）都已完备实现并挂载在 `AppState` + `Pane.lx` 上；但目前无法脱离工作区外框直接在普通终端运行。 |
| **二进制与 `scripts/lx`** | `Cargo.toml:1-5`（仅 `lx-tui` 包名）；`scripts/lx:14-25`（执行 `cd "$root"` 后 `exec cargo run "$@"`） | 1) 没有 `lx` 二进制目标；2) `scripts/lx` 强行 `cd "$root"` 会丢失调用方当前工作目录（`pwd`），且经 `cargo run` 启动会导致进程树探测拿到非预期的运行环境。 |
| **CLI 与 PTY 环境隔离** | `src/cli/mod.rs:35-106`、`src/pty/mod.rs:30-53` | `CliAction` 仅支持无参数进工作区 `Tui` 或无头子命令；`PtySession::spawn` 未注入嵌套标记环境变量，在工作区终端里输入 `lx` 会错误启动嵌套双层工作区 TUI。 |
| **左侧 `Agents` 双轨识别** | `src/detect/mod.rs:5-65, 173-238`、`src/app/state/pane.rs:55-73`、`src/app/state/compact.rs:24-58`、`src/app/state.rs:832-857`、`src/ui/text/workspace.rs:32-73`、`src/ui/left_panel/mod.rs:589-857` | `SidebarAgentKind` 将内置 `Lx { entry, ai_web_site }`（拆分 `lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*` 6 个名字，且仅在建会话后出现）与 `Terminal(AgentKind)` 硬切为两套轨；`close_agent` 对 `Lx` 只重置会话、对 `Terminal` 关窗格/标签。需把 `Lx` 合并进 `detect::AgentKind` 作为单一 Agent。 |
| **工作区布局持久化** | `src/app/state/workspace_layout.rs:65-280`、`src/db/workspace_layout.rs:13-33`、`src/db/service/layout.rs:87-237` | `PersistedAgentSlot` 分为 `Lx` 与 `Terminal`，`PersistedPane.view` 记录 `"lx"` / `"terminal"`。需收敛为统一 `Terminal` 槽位持久化和恢复，并兼容历史库残留的 `"lx"` 行。 |
| **文件行数警戒线** | `src/event/mod.rs`（994 行）、`src/ui/main_content/lx.rs`（983 行）、`src/app/update/pane.rs`（945 行）、`src/app/update/tests.rs`（5894 行）、`src/ui/tests.rs`（3146 行） | `event/mod.rs` 距 1000 行上限仅差 6 行！独立 `lx` 窗口的渲染、事件循环与测试**必须**拆出独立子模块（`src/ui/standalone.rs`、`src/event/standalone.rs` 等），严禁继续向临近上限的文件堆积代码。 |

---

## 1. 已确认决策汇总（Grill Me 收口）

| 编号 | 决策主题 | 已确认边界与规范 |
|---|---|---|
| **D1** | **启动与内外层区分** | 采用 **“环境感知 + 显式子命令”** 单二进制双模式：<br>1. 外部终端直接启动 `lx` / `lx-tui`（无 `LX_TUI_PANE`）➔ 启动完整工作区 TUI（所有主区窗格为纯终端）；<br>2. 在 `lx-tui` 窗格终端内启动 `lx`（`PtySession::spawn` 自动注入 `LX_TUI_PANE=1`）➔ 自动进入独立单窗口 `lx` Agent TUI；<br>3. 新增显式子命令 `lx chat`（别名 `lx agent`）➔ 即使在外部终端（Ghostty / iTerm2）也能直接打开独立单窗口 `lx` Agent TUI。 |
| **D2** | **独立窗口画面边界与退出** | 1. **全铺终端、无外框**：独立 `lx` 窗口直接铺满终端可用区域 `frame.area()`（无外框，最小可用尺寸 `8×5`），调用 `main_content::lx::render_with_sandbox` 绘制（非 `AiWeb` 主输入框顶分割线右上角以纯前景色展示 `Read Only` / `Workspace Write` / `Full Access`，移除会话标题胶囊，BTW/Subagent 胶囊保留）；同步发射 OSC 0 终端标题（`<mode>` 或 `<mode> · <会话标题>`）；<br>2. **退出回到 shell**：新增 `/exit`（别名 `/quit`）斜杠命令；主输入框严格为空且无浮层/斜杠/块/粘贴/引用/ask/task/审批面板/rewind 选中态/选区/运行中流时，支持连续按两次 `Ctrl+C`（2 秒窗口）或按 `Ctrl+D` 退出回到终端 shell（`/session` 等面板打开时 `Ctrl+C` 仍优先执行面板复制会话 ID 等操作）；外部终端未被外层 `lx-tui` 拦截时 `Ctrl+Q` 也可退出；<br>3. **鼠标与复制**：独立 `lx` 启用完整 SGR 鼠标捕获，点击展开/折叠、滚轮、拖选复制走原有 `ui::main_content::lx` + OSC 52/原生剪贴板链路；禁用工作区窗格右键菜单。 |
| **D3** | **左侧 `Agents` 单一化** | 彻底移除 `SidebarAgentKind` 枚举与单窗格双槽位机制，将 `Lx` 作为标准终端 Agent 并入 `detect::AgentKind::Lx`：<br>1. 持久化、标题覆盖、`New agent`、`Edit title`、`Open prompt`、`Close` 全链路统一按 `AgentKind::Lx` 处理；展示层面经 `detect::parse_lx_mode_title` + `text::agent_snapshot_label` 从 OSC 0 解析当前模式名（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*`），未发射模式前缀时回退 `"lx"`；<br>2. 只要终端启动了 `lx` 进程（含停留在欢迎页），立即显示 `○ <mode>`，退出后消失；<br>3. `src/detect/mod.rs` 基于尾部 24 行终端文本仲裁 `AgentKind::Lx` 的 `Blocked`（`ask` / 沙箱审批）/ `Working`（流式 / 工具 / 压缩 / 汇报 / 等待子 agent / Esc 待命 / 实时计时）/ `Idle` 三态。 |
| **D4** | **主区纯终端与顶边框收敛** | 1. 彻底移除 `main_content` 右上角 `[>_]` / `[lx]` 切换按钮及鼠标命中/Tooltip；<br>2. 移除窗格右键菜单中的 `Switch to terminal` / `Switch to lx`；<br>3. 新建工作区、新建标签、分屏、重启恢复一律只创建终端窗格；<br>4. 窗格顶边框左上角统一走 `OSC 标题 → cwd → pane N`（加可选 `(exited)`）；右上角仅在有探测到 Agent 时显示 `agent:<name>`，普通 shell 留空（移除原本只在 `PaneView::Lx` 下显示的 `render_pane_identity_label`）；<br>5. 历史 DB 中 `view = 'lx'` 窗格行按纯终端窗格兼容恢复。 |
| **D5** | **`Cargo.toml`、`scripts/lx` 与 `New agent`** | 1. `Cargo.toml` 新增 `[[bin]] name = "lx"`（与 `lx-tui` 共用 `src/main.rs`，并保留 `default-run = "lx-tui"`）；<br>2. 修复 `scripts/lx`：在子 shell 中于仓库根目录构建 `--bin lx` 后，保持调用方原本 `pwd` 直接 `exec` 产出的 `lx` 二进制（不 `cd` 覆盖工作区路径，且前台进程名真实为 `lx`）；<br>3. `launch_names(AgentKind::Lx)` 为 `&["lx", "lx-tui"]`；`ALL_AGENT_KINDS` 将 `AgentKind::Lx` 排在首位；`New agent` 弹窗在 `PATH` 未命中 `lx` 时，自动兜底使用当前运行中的 `<current_exe> chat` 作为可启动项置于列表首位。 |
| **D6** | **重启恢复与旧持久化兼容** | 1. `lx` 完全并入 `PersistedAgentSlot::Terminal` 持久化（只存 `terminal_agent_kind = "lx"`、`terminal_command`、标题覆盖与 Prompt 绑定），重启按 5 秒宽限自动拉起全新 `lx` 窗口（需续接旧对话则在窗口内使用 `/resume`）；<br>2. 读取老版本数据库里遗留的 `slot = 'lx'` 记录时静默跳过，不报错也不绑定旧会话字段。 |
| **D7** | **独立窗口信任校验与外围服务** | 1. 独立 `lx` 窗口启动时照常执行 `startup_trust`（已信任工作区直接放行无感知；临时 `cd` 至未信任目录或外部 `lx chat` 启动触发行内信任确认页）；<br>2. 仅加载对话必需状态（`prompt_history`、当前目录 Git 元数据与引用文件夹、MCP/Skills/`AGENTS.md`、`ai.json`/`connect.json`/`sandbox.json`、会话 DB）；**不启动**重复的 `SettingsService` Web 控制台 HTTP 服务，不加载工作区历史/布局与全局 Todo 面板。 |

---

## 2. 总体架构与模块边界

### 2.1 运行模式对比

```text
                       ┌──────────────────────┐
                       │   main.rs / cli      │
                       └──────────┬───────────┘
                                  │
       ┌──────────────────────────┴──────────────────────────┐
       │ 无子命令且无 LX_TUI_PANE                             │ `chat`/`agent` 子命令 OR 存在 LX_TUI_PANE=1
       ▼                                                     ▼
┌─────────────────────────────────────────┐     ┌─────────────────────────────────────────┐
│ Workspace Mode (lx-tui 工作区管理器)     │     │ Standalone Lx Mode (独立 lx 对话窗口)    │
├─────────────────────────────────────────┤     ├─────────────────────────────────────────┤
│ • 全屏：左栏(Workspaces+Agents) + Tab栏  │     │ • 全屏：纯 `ui::main_content::lx::render` │
│   + main_content(纯终端窗格) + 右栏      │     │   + `ui::overlay::render` + `ui::toast` │
│ • `Pane` 一律为终端 PTY（注入 LX_TUI_PANE）│     │ • 单工作区 / 单标签 / 单 Placeholder 窗格  │
│ • `detect` 轮询终端前台进程 → `AgentKind`│     │ • 无内建 PTY、无侧栏/Tab/Prompt/Web 服务 │
│   （`Lx` 与 `Claude`/`Codex` 等完全平等）│     │ • 运行完整 `event::chat` + `agent_loop`   │
│ • 启动 SettingsService HTTP 控制台      │     │ • 发 OSC 0 标题；`/exit` / `^D` / 双`^C`退 │
└─────────────────────────────────────────┘     └─────────────────────────────────────────┘
```

### 2.2 为什么选择 `AppState::standalone_lx(cwd)` + `Pane::view` 移除的架构

经过对 `src/app/`、`src/event/`、`src/ui/` 的全量扫描，核心聊天引擎（`app::update::chat::*`、`event::chat::*`、`app::update::pane::apply_lx_input`、`event::mouse::press::lx`、`ui::main_content::lx::*`）高度内聚在 `AppState`（经 `state.pane_anywhere(pane)` 访问 `pane.lx`）之上，且已有超过 1,500 个覆盖其全部状态的单元/集成测试。

因此采用**最小破坏、零重复逻辑**的正交划分：
1. **彻底清除 `PaneView` 枚举与双视图分叉**：
   - `Pane` 不再拥有 `pub view: PaneView` 字段；
   - 在工作区模式（`state.standalone_lx == false`）下，主区窗格恒为终端（`PaneKind::Terminal` 渲染 `render_terminal`）；
   - `Pane` 仍持有 `pub lx: Lx`（工作区模式下不渲染、不处理输入；仅在 `state.standalone_lx == true` 时由单根窗格启用）。
   - *后续演进说明*：这种拆分使 `Workspace` 路径完全没有任何 `PaneView` 死分支，同时让 `app::update::chat` 与 `event::chat` 零改动直接服务独立 `lx` 窗口；未来若要把 `Lx` 从 `Pane` 上进一步剥离成独立根结构，也可以平顺渐进重构，不阻断本次交付。
2. **明确分离渲染与事件入口，守住 1000 行上限**：
   - `src/ui/standalone.rs`：专注独立 `lx` 全屏布局计算、渲染与光标隐藏仲裁（仅约 120 行）；
   - `src/event/standalone.rs`：独立 `lx` 事件循环（`run_standalone`）、键盘/粘贴/鼠标分派、OSC 0 标题同步与收尾清理（约 380 行）；
   - `src/event/mod.rs` 原有 994 行只减不增（去掉 `pump_lazy_chat_loads` 在工作区的主动耦合等，将工作区事件分派与共享辅助抽整，控制在 ~850 行以内）。

### 2.3 变更文件拓扑总览

```text
Cargo.toml                                  新增 [[bin]] lx + default-run = "lx-tui"
scripts/lx                                  子 shell 构建 --bin lx；保持调用方 pwd 执行 exec
src/
  main.rs                                   区分 Workspace Mode (run_tui) 与 Standalone Mode (run_standalone_lx)
  pty/mod.rs                                定义并注入 LX_TUI_PANE_ENV = "LX_TUI_PANE"
  cli/
    mod.rs                                  新增 ChatCli / CliAction::Chat / parse_cli_with_env
    help.rs                                 新增 HelpTopic::Chat 与 CHAT_HELP，更新 ROOT_HELP
  detect/
    mod.rs                                  AgentKind 新增 Lx，ALL_AGENT_KINDS[9]，launch_names/arbitrate_state/parse_lx_mode_title
  config/
    sandbox.rs                              SandboxMode::short_label 统一为 Read Only / Workspace Write / Full Access
  chat/
    prompt.rs                               LX_SYSTEM_PROMPT # Sandbox 与 <sandbox mode=... label=...> 对齐展示名
    state.rs                                AppState 新增 standalone_lx / lx_quit_armed_at；standalone_lx() 构造；
                                            agent_entry_count / agent_entries 仅查 pane.agent；has_streaming_lx 简化
    state/pane.rs                           移除 PaneView & SidebarAgentKind；SidebarAgentEntry.kind: AgentKind；
                                            Pane 移除 view；agent_title_override 等统一走 pane.agent
    state/compact.rs                        agent_entries_for_workspace 仅扫描 pane.agent
    state/workspace_layout.rs               移除 pane_view_to_str/from_str，PersistedPane.view 固定写 "terminal"，
                                            to_persisted_layout 仅写 PersistedAgentSlot::Terminal
    state/lx.rs                             新增 SlashCommand::Exit（及 Lx::has_active_session 若无他用则清理或标测试）
    state/lx/slash.rs                       SlashCommand::ALL 增至 14 项含 Exit（alias "quit"），AiWeb 同步放行
    overlay.rs                              移除 MenuCommand::{SwitchToTerminal, SwitchToLx}；
                                            OverlayTarget::Agent.kind: AgentKind
    tooltip.rs                              移除 TooltipTarget::PaneToggle
    update.rs / update/quit.rs              导出独立退出处理与双重 Ctrl+C 确认逻辑
    update/menu.rs                          移除 SwitchToTerminal/SwitchToLx；open_pane_menu / close_agent 统一
    update/pane.rs                          移除 toggle_pane_view 与 PaneView::Lx 门控，改用 state.is_lx_pane(pane)
    update/pane/popups.rs                   sync_lx_mention_root / sync_all_lx_mention_roots 改用 state.is_lx_pane(pane)
    update/pane/runtime.rs                  focus_agent_pane 统一聚焦终端窗格（移除 focus_agent_pane_view）
    update/workspace.rs                     create_terminal_tab 不再设置 pane.view；删除 view 相关脏刷新
    update/new_agent.rs                     打开弹窗时注入 builtin lx 兜底（若 PATH 未找到 `lx`）
    update/agent_title.rs                   SidebarAgentKind -> AgentKind
    update/interaction.rs                   PaneView::Lx 门控改用 state.is_lx_pane(pane)
    update/chat/mod.rs                      PaneView::Lx 门控改用 state.is_lx_pane(pane)
    update/chat/slash.rs                    SlashCommand::Exit 触发退出标记；open_model_picker 改用 state.is_lx_pane(pane)
    update/chat/{mcp,fork,viewport,rewind,thinking,loading,user_shell,recap}.rs
                                            全部 `target.view == PaneView::Lx` 门控统一替换为 `state.is_lx_pane(pane)`
  input/
    mod.rs                                  route(..., pane_lx) 保持纯粹；新增 standalone Ctrl+D / 双击 Ctrl+C / Ctrl+Q 支持
  ui/
    mod.rs                                  render_cached 按 state.standalone_lx 分派 standalone::render；重导出清理
    standalone.rs [NEW]                     独立 lx 模式全屏渲染（lx::render + overlay::render + toast::render + 光标）
    main_content/mod.rs                     移除 toggle_button/toggle_label/toggle_button_at/draw_toggle_button；只渲染终端
    main_content/panes.rs                   移除切换按钮预留、lx_title_line、render_pane_identity_label；统一纯终端框
    left_panel/mod.rs                       AgentListItem.kind: AgentKind；focused 标记不再比较 target_view()；
                                            agent_target_at -> Option<PaneId>
    overlay/menu.rs                         OverlayTarget::Agent 使用 text::agent_label(kind)
    tooltip.rs                              移除 PaneToggle target 收集
    text.rs                                 移除 LX_TOGGLE_TERMINAL / LX_TOGGLE_LX；新增 EXIT_COMMAND_DESC / 提示文案
    text/tooltip.rs                         移除 PaneToggle 分支
    text/workspace.rs                       移除 sidebar_agent_label；保留 LX_AGENT_* / lx_agent_label 与 agent_snapshot_label
                                            同步 OSC 0 模式前缀，agent_label(AgentKind::Lx) => "lx"
  event/
    mod.rs                                  workspace 事件循环移除工作区窗格内 lx 懒加载等耦合（保持 <900 行）
    standalone.rs [NEW]                     独立 lx 全屏事件循环（chat/connect/mcp/skills/git/btw/subagent/OSC title/exit）
    overlay.rs                              禁用独立 lx 窗口下的工作区窗格右键菜单
    layout.rs                               移除基于 PaneView::Lx 的工作区窗格懒加载逻辑（独立模式按需使用）
    input.rs                                工作区模式下按键恒进终端 PTY（pane_lx 仅在 standalone_lx 为真时启用）
    paste.rs                                工作区模式粘贴恒进终端 PTY
    mouse/press.rs                          移除 pane_toggle_button_at 分支；独立模式下直接走 lx 内容点击
    mouse/press/lx.rs                       360 行移除 PaneKind::Terminal 限制，改用 state.is_lx_pane(pane)
    mouse/hit.rs                            移除 pane_toggle_button_at；lx_pane_at / lx_toast_at 等基于 state.standalone_lx
    mouse/wheel.rs                          移除 PaneView::Lx 门控；forward_pane_mouse_event 对终端恒转发
    mouse/hover.rs                          移除 PaneView::Lx 悬停分支（工作区鼠标直接进 forward_pane_mouse_event）
    mouse/autoscroll.rs                     移除 PaneView::Lx 过滤
  db/
    service/layout.rs                       restore_workspace_layout 忽略历史 slot="lx"，统一按 Terminal 恢复（含 lx）
docs/standards/
  tui-design-requirements.md              同步更新主区纯终端、Agents 单一 lx 与独立 lx 窗口交互条款
  project-directory-structure.md          更新 ui/standalone.rs、event/standalone.rs、main_content、detect 等模块说明
```

---

## 3. 核心设计详解与关键代码

### 3.1 二进制入口、`scripts/lx` 修复与 CLI 路由

#### 3.1.1 `Cargo.toml`
在 `[package]` 增加 `default-run = "lx-tui"` 保持默认 `cargo run` 语义不变；定义双入口二进制共享 `src/main.rs`：

```toml
[package]
name = "lx-tui"
version = "0.1.0"
edition = "2024"
description = "LX 终端工作区 TUI"
default-run = "lx-tui"

[[bin]]
name = "lx-tui"
path = "src/main.rs"

[[bin]]
name = "lx"
path = "src/main.rs"
```

#### 3.1.2 `scripts/lx`
原脚本执行 `cd "$root" && exec cargo run "$@"` 会覆盖调用方当前工作目录（导致在任意工作区终端里输入 `lx` 后 `cwd` 变成 `lx-tui` 源码仓库，同时进程树主进程名变成 `cargo`）。改造后先在子 shell 内于仓库根目录编译 `lx` 二进制，再在调用方原 `pwd` 下直接 `exec`：

```sh
#!/bin/sh
set -eu

target=$0
while [ -L "$target" ]; do
    link=$(readlink "$target")
    case $link in
    /*) target=$link ;;
    *) target=$(dirname "$target")/$link ;;
    esac
done
script_root=$(cd "$(dirname "$target")/.." && pwd)

root=$script_root
current=$(pwd)
if current_root=$(git -C "$current" rev-parse --show-toplevel 2>/dev/null); then
    current_common=$(git -C "$current" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || current_common=
    script_common=$(git -C "$script_root" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || script_common=
    if [ "$current_common" = "$script_common" ]; then
        root=$current_root
    fi
fi

# 在仓库根目录子 shell 内构建二进制，保留外层终端当前 pwd，且确保前台进程名为 `lx`。
(cd "$root" && cargo build --bin lx --quiet)

target_dir=${CARGO_TARGET_DIR:-"$root/target"}
case $target_dir in
/*) ;;
*) target_dir="$root/$target_dir" ;;
esac

exec "$target_dir/debug/lx" "$@"
```

**关键点**：
- `(cd "$root" && cargo build --bin lx --quiet)` 使 `rust-toolchain.toml` 与 `Cargo.toml` 均按仓库根解析，不污染当前 shell 目录；
- `exec "$target_dir/debug/lx" "$@"` 保留用户所在工作区目录，且 OS 进程表内 `argv[0]` 基名与 `comm` 均为 `lx`，`detect::identify_agent` 无需额外特判 `cargo`。

#### 3.1.3 PTY 嵌套标记与 CLI 路由（`src/pty/mod.rs`、`src/cli/mod.rs`、`src/main.rs`）

1. **`src/pty/mod.rs`**：
   ```rust
   /// 标记当前 shell 运行在 lx-tui 窗格终端内：无参数执行 `lx` 时进入独立单窗口模式，避免嵌套双层工作区。
   pub const LX_TUI_PANE_ENV: &str = "LX_TUI_PANE";
   ```
   在 `PtySession::spawn` 中写入：
   ```rust
   command.env("TERM", "xterm-256color");
   command.env(LX_TUI_PANE_ENV, "1");
   ```
   **注意**：`command.env_remove` 不需要针对外层，因为外层工作区本身从普通系统终端启动（无 `LX_TUI_PANE`）；一旦在工作区窗格 PTY 里打开任意子 shell，该环境变量自动向下传递。

2. **`src/cli/mod.rs`**：
   为保证单元测试不受当前终端环境（如开发者正在 `lx-tui` 内跑 `cargo test`）污染，`parse_cli` 保持纯函数，并抽出 `parse_cli_with_nested`：
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Default)]
   pub struct ChatCli {
       pub cwd: Option<PathBuf>,
   }

   pub enum CliAction {
       /// 无参数（外层）：进入工作区管理 TUI。
       Tui,
       /// `lx chat` / `lx agent` 或窗格内无参数 `lx`：进入独立单窗口 lx Agent TUI。
       Chat(ChatCli),
       // ... 其余子命令不变
   }

   /// 供测试与默认场景使用（不读取当前进程环境变量）。
   pub fn parse_cli<I, T>(args: I) -> Result<CliAction, String>
   where
       I: IntoIterator<Item = T>,
       T: Into<OsString>,
   {
       parse_cli_with_nested(args, false)
   }

   /// 解析进程命令行参数；`nested_pane` 为真且无子命令时自动路由至独立 `Chat` 模式。
   pub fn parse_cli_with_nested<I, T>(args: I, nested_pane: bool) -> Result<CliAction, String>
   where
       I: IntoIterator<Item = T>,
       T: Into<OsString>,
   {
       let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
       let Some(first) = args.get(1) else {
           return Ok(if nested_pane {
               CliAction::Chat(ChatCli::default())
           } else {
               CliAction::Tui
           });
       };
       let sub = args::utf8(first)?;
       let tail = &args[2..];
       match sub {
           "chat" | "agent" => parse_chat(tail),
           // ... 其余保持原分支
       }
   }
   ```
   其中 `parse_chat(tail)` 使用 `args::extract_global_opts` 支持 `-h`/`--help`（返回 `CliAction::Help(HelpTopic::Chat)`）以及 `-C <DIR>` / `--cd <DIR>`（并拒绝未识别位置参数和未知标志）。

3. **`src/main.rs`**：
   - `parse_cli_with_nested(std::env::args_os(), std::env::var_os(lx_tui::pty::LX_TUI_PANE_ENV).is_some())`
   - `role_of(&action)`：`Tui` 为 `"tui"`，`Chat(_)` 为 `"lx-chat"`，其余为 `"cli"`。
   - `CliAction::Chat(cli) => run_standalone_lx(config, cli.cwd.as_deref()).map(|()| EXIT_OK)`：
     ```rust
     fn run_standalone_lx(
         config: Config,
         cwd_override: Option<&Path>,
     ) -> Result<(), Box<dyn std::error::Error>> {
         if let Some(dir) = cwd_override {
             std::env::set_current_dir(dir)?;
         }
         if let Ok(root) = lx_tui::config::user_data_root() {
             let _ = lx_tui::chat::agent::ensure_global_agents_md(&root);
         }
         let mut state = AppState::standalone_lx();
         let mut persistence = Persistence::start(database_worktree().as_deref());
         persistence.load_prompt_history(&mut state);
         if !event::startup_trust(&persistence, &mut state)? {
             eprintln!("lx: {}", lx_tui::ui::text::TRUST_REFUSED_MESSAGE);
             return Ok(());
         }
         let mut tui = Tui::init()?;
         let result = event::run_standalone(&mut tui, &mut state, &config, persistence);
         tui.restore()?;
         result?;
         tracing::info!("lx standalone stopped");
         Ok(())
     }
     ```

---

### 3.2 主区纯终端化与切换按钮移除

#### 3.2.1 `src/app/state/pane.rs` 与 `src/app/state.rs`
- **移除 `PaneView` 枚举与 `Pane::view` 字段**；
- **`Pane` 结构**：
  ```rust
  #[derive(Debug)]
  pub struct Pane {
      pub kind: PaneKind,
      pub terminal: Terminal,
      /// lx 独立窗口状态（仅 `AppState::standalone_lx == true` 时用于交互与渲染）。
      pub lx: Lx,
      pub exited: bool,
      pub cwd_label: Option<String>,
      pub cwd: Option<PathBuf>,
      /// 窗格前台进程探测到的 Agent 快照（含 `AgentKind::Lx`）；None 表示纯 Shell。
      pub agent: Option<PaneAgentSnapshot>,
      pub terminal_agent_title: Option<(AgentKind, AgentTitleOverride)>,
      pub pending_launch: Option<PendingAgentLaunch>,
      pub terminal_agent_command: Option<String>,
      pub restoring_agent: Option<(AgentKind, Instant)>,
  }
  ```
- **`Tab::split_pane`**：不再复制 `pane.view`，新窗格同样为纯终端窗格。
- **`AppState` 新增标志位与独立构造函数**：
  ```rust
  pub struct AppState {
      /// 是否为独立单窗口 `lx` Agent 模式（隐藏工作区/标签/右栏外框，全屏承载 `Lx` 对话）。
      pub standalone_lx: bool,
      /// 独立 `lx` 模式下空输入框连续按两次 `Ctrl+C` 退出的待命截止时刻。
      pub lx_quit_armed_at: Option<Instant>,
      // ... 其余字段保持
  }

  impl AppState {
      /// 构造独立单窗口 `lx` 状态：单工作区、单标签、单 Placeholder 窗格（不启动 PTY）。
      pub fn standalone_lx() -> Self {
          let mut state = Self::demo();
          state.standalone_lx = true;
          state.sidebar_collapsed = true;
          state.prompt_collapsed = true;
          let pane_id = state.active_tab().layout.focus();
          if let Some(pane) = state.pane_mut_anywhere(pane_id) {
              pane.kind = PaneKind::Placeholder;
          }
          state
      }

      /// 独立 `lx` 模式下，唯一的 `Lx` 根窗格标识与引用。
      pub fn standalone_pane_id(&self) -> Option<PaneId> {
          self.standalone_lx.then(|| self.active_tab().layout.focus())
      }

      /// 指定窗格当前是否处于激活的 `Lx` 对话交互界面。
      pub fn is_lx_pane(&self, id: PaneId) -> bool {
          self.standalone_lx && self.standalone_pane_id() == Some(id)
      }
  }
  ```
  **关键点**：`AppState::demo()`（工作区模式）下 `standalone_lx` 为 `false`，`is_lx_pane` 恒为 `false`；任何工作区键盘/鼠标/粘贴路径都**绝对不会**落入 `lx` 视图分支。

#### 3.2.2 `src/ui/main_content/mod.rs` 与 `src/ui/main_content/panes.rs`
1. **`src/ui/main_content/mod.rs`**：
   - 删除 `TOGGLE_MARGIN`、`toggle_button`、`toggle_label`、`toggle_button_at`、`draw_toggle_button`、`toggle_width`；
   - `render` 只渲染终端：
     ```rust
     pub(crate) fn render(
         area: Rect,
         buf: &mut Buffer,
         pane: &Pane,
         focused: bool,
     ) -> Option<(u16, u16)> {
         render_terminal(area, buf, &pane.terminal, focused)
     }
     ```
   - `scrollbar` 直接调用 `terminal_scrollbar(inner, &pane.terminal)`。
2. **`src/ui/main_content/panes.rs`**：
   - 删除 `lx_title_line`、`build_lx_title_spans`、`render_pane_identity_label` 与 `max_title_width` 的 `has_toggle` 预留；
   - 顶边框标题统一走 `pane_display_title(*id, pane)`（`OSC 标题 → cwd → pane N`，退出追加 `" (exited)"`），最大宽度为 `usize::from(rect.width.saturating_sub(2)).saturating_sub(2)`；
   - 顶边框右侧标签：仅在 `pane.kind == PaneKind::Terminal` 且 `pane.agent.is_some()` 时调用 `render_pane_agent_label(frame, *rect, displayed_title_width, pane)`；`render_border_right_label` 右缘直接贴 `rect.right().saturating_sub(2)`（与右角留 1 列边框间隙，不再减去已删除的切换按钮宽度！）：
     ```rust
     fn render_border_right_label(
         frame: &mut Frame<'_>,
         rect: Rect,
         displayed_title_width: usize,
         spans: &[(String, Style)],
     ) {
         let Some(anchor) = rect.right().checked_sub(2) else {
             return;
         };
         let label_width: u16 = spans
             .iter()
             .map(|(content, _)| u16::try_from(content.chars().count()).unwrap_or(u16::MAX))
             .sum();
         let Some(start) = anchor
             .checked_add(1)
             .and_then(|end| end.checked_sub(label_width))
         else {
             return;
         };
         let title_width = if displayed_title_width == 0 {
             0
         } else {
             u16::try_from(displayed_title_width)
                 .unwrap_or(u16::MAX)
                 .saturating_add(2)
         };
         if start < rect.x.saturating_add(title_width).saturating_add(1) {
             return;
         }
         // 逐字符写入 top border ...
     }
     ```
   - **渲染末尾不再调用 `main_content::draw_toggle_button`**。

#### 3.2.3 菜单、Tooltip 与鼠标/输入路由收敛
- `src/app/overlay.rs`：删除 `MenuCommand::SwitchToTerminal` 与 `MenuCommand::SwitchToLx`。
- `src/app/update/menu.rs`：
  - `open_pane_menu` 移除 `SwitchToTerminal` / `SwitchToLx` 推入；
  - `SyncWorkspaceToTerminalCwd` 条件简化为 `if let Some(pane_target) = state.active_tab().pane(pane) && let Some(terminal_cwd) = pane_target.cwd.as_deref() && ...`（每个窗格都是终端）；
  - `activate_menu` 移除 `SwitchToTerminal | SwitchToLx` 分支。
- `src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/text/tooltip.rs`：移除 `TooltipTarget::PaneToggle(PaneId)`。
- `src/event/mouse/hit.rs`、`src/event/mouse/press.rs`：移除 `pane_toggle_button_at` 及其点击分支。
- `src/event/input.rs`、`src/event/paste.rs`、`src/event/mouse/wheel.rs`、`src/event/mouse/hover.rs`、`src/event/mouse/autoscroll.rs`：
  - 所有原本判断 `pane.view == PaneView::Lx` 的地方，在工作区路径下全部移除或改为 `state.is_lx_pane(pane)`（即仅独立 `lx` 模式才会命中 `Lx` 相关处理，工作区终端窗格按键、粘贴、滚轮、鼠标移动一律直接走纯终端 PTY 路径）。

---

### 3.3 左侧 `Agents` 单一化与 `AgentKind::Lx` 探测引擎

#### 3.3.1 `src/detect/mod.rs`
将 `Lx` 作为第 9 种标准 `AgentKind`，排在 `ALL_AGENT_KINDS` 首位：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKind {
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
```

**`AgentKind::Lx` 尾部三态仲裁规则（`arbitrate_state`）**：
独立 `lx` 窗口在渲染时尾部 24 行具有高度稳定且互斥的英文提示：
- **`Blocked`（优先判定）**：
  1. 沙箱审批面板：`self.any_has(&["y/a/n · esc deny", "r/a/n · esc deny", "sandbox escalation", "sandbox blocked command", "sandbox rule requires approval"])`
  2. `ask` 提问面板：`self.any_has(&["⇆ tab · ↑↓ select", "⇆ tab · ↑↓ scroll", "↑↓ select · ↵ submit", "esc again to cancel"])` 或 `self.has("esc cancel") && self.any_has(&["(•)", "( )", "[x]", "[ ]", "other..."])`
  3. 底部状态行显示阻塞子 agent：`self.has_lx_blocked_subagent()`（检查最后几行存在 `<数字> blocked` 词组）
- **`Working`（次优先判定）**：
  1. 聊天加载/阶段文案：`self.any_has(&["thinking...", "running tools...", "waiting for agents...", "compacting context...", "generating report...", "searching the web", "generating recap...", "working..."])`
  2. 流中 Esc 停止待命提示：`self.any_has(&["press esc again to stop", "esc again to stop", "esc again: stop", "esc stop"])`
  3. 带自定义 `in_progress` 计划步骤的统计尾巴：`self.lines.iter().any(|line| line.contains('↓') && line.to_lowercase().contains(" tok)"))`（匹配 `chat_bar` 专属实时统计 `(3s · ↓320 tok)`，已结束助手消息的统计行格式为 `in · out`，不会误匹配）
- **`Idle`**：其余状态（欢迎页、输入等待、`/model`、`/resume`、`/connect`、`/mcp` 等）。

**边界校验**：
- 用户在独立 `lx` 里打开 `/model`、`/resume` 等菜单面板时，底栏文案是 `esc close`（而非 `ask` 的 `esc cancel` 或审批的 `esc deny`），因此不会误判为 `Blocked`，保持 `Idle`。
- 对话正文里如果恰好讨论 `"blocked"` 这个英文单词，因为有 `<数字> blocked` 严格后缀且限定状态栏形态 / 特定面板快捷键短语，不会误报 `Blocked`。
- `lx` 的后台子 shell 工具或 `cargo test` 跑在独立 `ProcessManager` 进程组中（不在终端前台 `tpgid`），PTY 控制终端的 `e_tpgid` 仍稳稳指向 `lx` 进程本身，不会闪烁消失！

#### 3.3.2 侧栏模型与菜单统一（`src/app/state/pane.rs`, `compact.rs`, `state.rs`, `ui/left_panel/mod.rs`, `app/update/menu.rs`, `app/update/new_agent.rs`）

1. **类型简化**：
   - 删除 `SidebarAgentKind` 枚举；`SidebarAgentEntry.kind`、 `AgentListItem.kind`、`OverlayTarget::Agent.kind`、`AgentTitleDialog.kind` 直接统一为 **`AgentKind`**！
   - `src/ui/text/workspace.rs`：删除 `LX_AGENT_*` 6 个常量、`lx_agent_label`、`sidebar_agent_label`；`agent_label(AgentKind::Lx) => "lx"`。
2. **条目收集（单一数据源）**：
   - `src/app/state/compact.rs`：
     ```rust
     pub fn agent_entries_for_workspace(&self, workspace_index: usize) -> Vec<SidebarAgentEntry> {
         let Some(workspace) = self.workspaces.get(workspace_index) else {
             return Vec::new();
         };
         let mut entries = Vec::new();
         for (tab_index, tab) in workspace.tabs.iter().enumerate() {
             for (pane_index, pane_id) in tab.layout.pane_ids().into_iter().enumerate() {
                 let Some(pane) = tab.pane(pane_id) else {
                     continue;
                 };
                 if let Some(snapshot) = pane.agent.as_ref() {
                     entries.push(SidebarAgentEntry {
                         tab_index,
                         pane_index,
                         pane_id,
                         kind: snapshot.kind,
                         state: snapshot.state,
                     });
                 }
             }
         }
         entries
     }
     ```
   - `AppState::agent_entry_count`：仅统计 `pane.agent.is_some()` 的窗格数。
   - `Pane::agent_title_override` / `accepts_agent_title` / `set_agent_title_override`：仅处理 `self.terminal_agent_title` 与 `self.agent`，不再有 `Lx` 分支。
3. **侧栏渲染与点击跳转**：
   - `src/ui/left_panel/mod.rs`：
     - `is_active_item = item.tab_index == active_tab && item.pane_id == focused`（同一窗格至多一个 Agent，不再比对 `PaneView`）；
     - `agent_target_at(...) -> Option<PaneId>`（点击即调用 `update::focus_agent_pane(state, pane)` 切到对应 Tab、聚焦窗格并清除选区）。
4. **`close_agent` 统一**：
   - `src/app/update/menu.rs`：`close_agent` 不再分支重置会话，所有 Agent（含 `AgentKind::Lx`）统一走 `close_terminal_agent(state, workspace, tab, pane)`；唯一标签页时替换为空白终端标签（`Tab::single_terminal()`，默认打开纯净终端窗格）。
5. **`New agent` 内置 `lx` 兜底命令（`src/app/update/new_agent.rs` & `src/event/overlay.rs`）**：
   - 当右键打开 `NewAgentDialog` 时（或事件层扫描 `state.installed_agents = crate::detect::installed_agents()` 后）：
     - 若 `installed_agents` 中已包含 `AgentKind::Lx`（即在 `PATH` 里找到了 `lx` 或 `lx-tui`）：如果命中了 `"lx-tui"`（而不是 `"lx"`），命令补上 `"lx-tui chat"`（或直接使用命中的 `"lx"`，因为内部有 `LX_TUI_PANE=1` 同样会启动独立 `lx`！但写成 `"lx"` 或 `"<exe> chat"` 在重命名/手动复用时更直观；实际上因为工作区终端必然注入了 `LX_TUI_PANE=1`，无论是 `"lx"` 还是 `"lx-tui"` 在终端窗格执行都会自动进独立 `lx` 模式！）；
     - 若 `PATH` 中完全没有 `lx` / `lx-tui`（例如用户直接用 `cargo run` 启动开发版）：`detect::installed_agents()` 返回的列表之外，事件层/工具函数追加一条兜底 `InstalledAgent { kind: AgentKind::Lx, command: builtin_lx_launch_command() }` 置于列表首位（其中 `builtin_lx_launch_command()` 通过 `std::env::current_exe()` 生成 `format!("{} chat", crate::platform::shell_quote_path(&exe))`，若 `current_exe` 不可读才略过）！
     - 注意：如果是兜底命令 `'/path/to/lx-tui' chat`，启动后前台进程是 `lx-tui`，`detect::identify_agent("lx-tui")` 依然精准识别为 `AgentKind::Lx`！

#### 3.3.3 持久化与历史兼容性（`src/app/state/workspace_layout.rs`、`src/db/service/layout.rs`）
- `agent_kind_to_str(AgentKind::Lx) => "lx"`；`agent_kind_from_str("lx") => Some(AgentKind::Lx)`。
- `Workspace::to_persisted_layout`:
  - `PersistedPane.view` 固定写入 `"terminal"`（保留 DB 列与字段，避免破坏旧 schema v18）；
  - 不再写入 `PersistedAgentSlot::Lx`；
  - 窗格有 `pane.agent` 或 `pane.pending_launch` 时（包括 `AgentKind::Lx`），一律以 `PersistedAgentSlot::Terminal` 写入 `terminal_agent_kind` 与 `terminal_command`。
- `Persistence::restore_workspace_layout`:
  - 读取 `PersistedPane` 不再恢复 `view`（所有窗格均是终端）；
  - 遇到旧库残留的 `PersistedAgentSlot::Lx` 记录时直接 `continue` 忽略；
  - 读取 `PersistedAgentSlot::Terminal` 正常恢复（含 `terminal_agent_kind == "lx"`）：设置 `pane.agent`、`pane.terminal_agent_command`、`pane.terminal_agent_title`、`pane.pending_launch` 与 `5s` `restoring_agent` 保护期。

---

### 3.4 独立 `lx` 终端窗口运行时（`ui::standalone` & `event::standalone`）

#### 3.4.1 独立模式界面渲染（`src/ui/standalone.rs`）
直接以全屏 `area = frame.area()` 作为 `lx` 内容区域，不画外框、不画侧栏/标签栏/Prompt 右栏：

```rust
pub(crate) fn render(
    frame: &mut Frame<'_>,
    state: &AppState,
    config: &Config,
    cache: &mut RenderCache,
) {
    let area = frame.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        // 独立无边框窗口最小阈值 8×5
        ui::render_min_size_notice_dims(frame, area, MIN_WIDTH, MIN_HEIGHT);
        return;
    }
    let Some(pane_id) = state.standalone_pane_id() else {
        return;
    };
    let Some(pane) = state.pane_anywhere(pane_id) else {
        return;
    };

    // 1. 全铺渲染 lx 对话页面（传入当前有效 SandboxMode 绘制主输入框右上角纯前景权限名）
    let lx_cursor = main_content::lx::render_with_sandbox(
        area,
        frame.buffer_mut(),
        &pane.lx,
        true,
        state.lx_selection.as_ref().filter(|sel| sel.pane() == pane_id),
        cache.pane(pane_id),
        state.effective_sandbox_for_pane(pane_id).mode,
    )
    .map(|(row, col)| (area.x.saturating_add(col), area.y.saturating_add(row)));

    // 2. 渲染居中模态浮层（`/connect`、`/resume` 编辑模态等）
    let overlay_cursor = overlay::render(frame, area, state);

    // 3. 渲染全局 toast（如 `/connect` 模态未关闭时产生的回调提示）
    let empty_view = layout::ViewLayout::default_for_standalone(area);
    let rects = [(pane_id, area)];
    let toast_area = toast::render(frame, area, state, &empty_view, &rects, config);

    let base_cursor = match state.overlay {
        Some(_) => overlay_cursor,
        None => lx_cursor,
    };
    if let Some(pos) = base_cursor.filter(|p| !toast_area.is_some_and(|b| b.contains((*p).into()))) {
        frame.set_cursor_position(pos);
    }
}
```

**关键几何一致性修正（重要！）**：
在工作区带边框的窗格内，`tiling::pane_inner_rect(rect)` 会从 `rect` 扣掉四边各 1 列的边框；而独立 `lx` 模式下**没有外边框**，`pane_rect == inner_rect == screen`！
为此在 `tiling.rs`（或 `app::update::pane.rs`）中抽取接受无边框 `inner` 尺寸的方法：
- `tiling::lx_input_size_inner(cols: u16, rows: u16) -> (u16, u16)`
- `tiling::lx_ask_editor_size_inner(cols: u16, rows: u16) -> (u16, u16)`
- `event::mouse::hit::pane_inner_for(state: &AppState, rect: Rect) -> Rect`：当 `state.standalone_lx` 时原样返回 `rect`，否则调用 `tiling::pane_inner_rect(rect)`！
- 同时在 `ui::main_content::lx::chat_bar::jump_bottom_hit`、`event::mouse::hit::lx_toast_at`、`event::mouse::wheel::wheel_lx_selection`、`event::mouse::autoscroll` 与 `app::update::chat` 的几何刷新（`resolve_lx_history` / `resolve_lx_rewind_center` / `resolve_task_*` / `resolve_ask_list_window`）中统一使用该 `pane_inner_for` 口径！
这样全屏下**最外圈 1 列/1 行也能正常渲染与点击命中**，且软换行宽度与输入框可见行数 100% 精确！

#### 3.4.2 退出方式与快捷键处理（`/exit`、`Ctrl+D`、双击 `Ctrl+C`、`Ctrl+Q`）

1. **`SlashCommand::Exit`（`src/app/state/lx/slash.rs` & `src/app/update/chat/slash.rs`）**：
   - `SlashCommand::ALL` 新增 `Exit`（`name() => "exit"`，`aliases() => &["quit"]`，`text() => "/exit"`，`description() => "Exit lx and return to the shell"`）；
   - 在 `SlashPanel::command_entries_for` 的 `AiWeb` 白名单中也加上 `SlashCommand::Exit`（Web 模式下输入 `/exit` 同样可以退出窗口！）；
   - `apply_slash_command(..., SlashCommand::Exit)`：
     - 清空输入框并关闭面板；
     - 在非 `standalone_lx` 下（若测试或内部调用）无副作用或提示；在 `standalone_lx` 下直接置 `state.should_quit = true`。
   - **直接回车发送检测**：如果用户在输入框输入 `/exit` 或 `/quit` 并回车（即使未通过斜杠面板选择），`try_send` 的斜杠命令解析分支也会匹配 `SlashCommand::Exit`（现有代码对所有已知 `SlashCommand` 已统一分派至 `apply_slash_command`）。

2. **`Ctrl+D` 与双击 `Ctrl+C` 与 `Ctrl+Q`（`src/input/mod.rs`、`src/event/standalone/input.rs`）**：
   - **`Ctrl+Q`**：当 `standalone_lx` 运行在外部终端（非嵌套工作区）时，用户按 `Ctrl+Q` 会被独立进程收到，直接置 `state.should_quit = true`（或在工作区内被外层工作区接管用于退出外层，互不干扰）。
   - **`Ctrl+D`**：
     - 如果当前处于后台任务页（`lx.task.is_some()`），`Ctrl+D` 保持原有语义（停止选中进程 / 子 agent）；
     - 如果处于主对话视图、无浮层打开、且输入框为空（`lx.input.is_empty()`），直接置 `state.should_quit = true` 退出；输入框非空时 `Ctrl+D` 不误退出。
   - **双击 `Ctrl+C`**：
     - 保持原有第一优先级：若当前存在选区（主历史选区 / 输入框选区 / 展开芯片选区 / `ask` 文本选区）➔ 复制选区；若当前处于 `/session`（`SlashPanel::History`）列表 ➔ 复制选中会话 ID；若输入框非空或存在任意面板/审批/待撤回选择 ➔ 交给原路由（非空时清空输入框）；
     - 若上述皆无（严格空输入、无选区、无模态浮层、无斜杠/块/粘贴/引用/`ask`/`task`/审批面板/rewind 选中态），检查当前是否有在途请求：若完全空闲：
       - 第一次按 `Ctrl+C`（非 `Repeat`）：记录 `state.lx_quit_armed_at = Some(Instant::now())`，在 `lx` 页内 Toast 显示 `"Press Ctrl+C again to quit"`（2 秒超时或按其他非退出键自动复位）；
       - 2 秒窗口内再次按 `Ctrl+C`：置 `state.should_quit = true` 退出！

#### 3.4.3 OSC 0 终端标题同步与独立事件循环（`src/event/standalone.rs`）
- **OSC 标题写入**：
  - 定义辅助函数 `sync_title(last_title: &mut Option<String>, state: &AppState)`：
    - 派生当前期望标题：根据 `pane.lx.entry` 与 `ai_web_site` 得出模式前缀（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-deepseek|gemini|grok`）；若当前绑定了非空 `session_title`，组装为 `format!("{mode} · {sanitized}")`，否则为 `{mode}`；
    - 过滤全部 ASCII 控制字符（防止会话标题注入终端控制序列！）；
    - 仅在变化时经 `crossterm::execute!(stdout, SetTitle(...))` 更新；
    - 退出清理时写空标题恢复默认终端标题。
- **独立事件循环（`run_standalone`）**：
  - 复用 `event/mod.rs` 的全部聊天编排与后台泵（`chat_streams`、`set_visible_panes`、`connect_tasks`、`mcp_manager`、`skills_preload`、`agents_md`、`subagent_mentions`、`referenced`、`pump_chat_streams`、`apply_title_effects`、`apply_recap_effects`、`pump_user_shells`、`apply_process_effects`、`apply_subagent_effects`、`apply_rewind_effects`、`apply_compact_effects`、`sync_all_lx_mention_roots`、`sync_lx_inventory`、`seed_git_requests`、`git::pump_git_queries`、`retry_git_queries`、`LOADING_FRAME_INTERVAL` 100ms 呼吸帧、`TASK_PAGE_REFRESH_INTERVAL` 500ms 刷新）；
  - 同步 `lx` 根窗格 `cwd` 为进程当前规范化目录（启动时赋值一次 `pane.cwd`，并通过 git 泵保证 linked worktree 共享仓库会话键）；
  - **跳过** `SettingsService`、`reconcile_sessions`、`poll_process_cwds`、`poll_active_agents`、`restore_workspace_layout`、`sync_layouts_filtered`（绝不覆写工作区布局快照）与 Todo 视口解析；
  - 退出收尾（同 `event/mod.rs` 第 638-680 行）：关闭在途取消句柄、reap 会话进程组（最长 3 秒等待）、落盘终态进程快照、关闭 MCP 与子 agent 运行时，并由外层 `tui.restore()` 恢复原终端状态（回到原 shell）。

---

## 4. 风险、边界条件与回归测试方案

### 4.1 关键风险与应对

| 风险 | 影响 | 缓解设计 |
|---|---|---|
| **在 `lx-tui` 内跑 `cargo test` 导致环境变量泄漏** | `LX_TUI_PANE=1` 留在测试子进程环境里，破坏 `parse_cli` 默认行为 | `cli::parse_cli` 不读环境变量，仅 `main.rs` 显式调用 `parse_cli_with_nested(..., env)`；测试完全隔离。 |
| **`scripts/lx` 篡改 cwd 或破坏 `detect` 进程名** | 进错工作区或侧栏识别不到 `lx` | 子 shell `(cd "$root" && cargo build --bin lx --quiet)` 后在原 `pwd` `exec "$bin"`；`launch_names` 同时兼容 `"lx"` 与 `"lx-tui"`。 |
| **独立模式下鼠标坐标 off-by-1（无外边框 vs 有外边框）** | 独立窗口最左侧/最顶部 1 列点击错位或裁剪 | 抽取统一的 `pane_inner_for(state, rect)` 与 `lx_input_size_inner`，将工作区“扣 1 列边框”与独立模式“零边框”的几何计算彻底对齐。 |
| **单文件超 1000 行（生产）/ 1500 行（测试）** | 违反项目规范，编译期/评审阻断 | 独立模式严格拆进 `src/ui/standalone.rs`、`src/event/standalone.rs`；`src/ui/main_content/lx.rs` 控制在 979 行（`<= 1000`）；新增测试各自建在对应子模块的 `tests.rs` 或特征测试文件下，绝不向 `app/update/tests.rs` 与 `ui/tests.rs` 追加。 |
| **老数据库里存在 `view='lx'` 或 `slot='lx'` 记录** | 启动恢复崩溃或创建幽灵状态 | `restore_workspace_layout` 忽略 `PersistedPane.view` 且跳过 `PersistedAgentSlot::Lx`；老数据无痛兼容，无需触发高风险 SQLite 迁移。 |
| **既有双视图测试大面积编译失败** | `PaneView` 移除后，原测试调用 `pane.view = PaneView::Lx` / `toggle_pane_view` 会报错 | 按迁移矩阵分批更新：<br>1) 切换按钮与 `SwitchToLx`/`SwitchToTerminal` 测试改为断言已移除；<br>2) `lx_view` / `lx_ask_task` / `lx_toast` 测试将夹具切换为 `AppState::standalone_lx()` 或显式测试夹具验证独立模式交互；<br>3) `sidebar` / `agent_menu` / `layout_persistence` 测试改用统一 `AgentKind::Lx` 验证单轨行为。 |

### 4.2 验收标准

1. 启动 `lx`（工作区 TUI）后，所有工作区、Tab、Split 窗格均为纯终端，右上角无 `[>_]`/`[lx]` 按钮，右键菜单无切换视图项。
2. 在任意工作区终端窗格里输入 `lx` 回车，保留当前工作区目录直接打开独立的 `lx` 对话窗口（全铺无双层框、最小 `8×5`）；非 `AiWeb` 主输入框顶边右上角显示纯前景权限名（`Read Only` / `Workspace Write` / `Full Access`，与 Web 设置及 `<sandbox>` 提示一致）；输入 `/exit`（或 `/quit`、空输入 `Ctrl+D`、空输入双击 `Ctrl+C`）能干净退回原 shell。
3. 左侧 `Agents` 分区与窗格顶边框右上角将运行中的 `lx` 识别为单一 `AgentKind::Lx` 轨道并按 OSC 0 同步展示当前模式（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*`，如 `agent:lx-native`），与 `claude` / `codex` 同等展示状态圆点（`○` / 绿 `●` / 黄 `●`）、`Edit title`、`Open prompt`、`Close`（关窗格/关标签）、`New agent` 启动列表与重启 5 秒自动恢复。
4. `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、全量单元测试与集成测试及 `lx exec` / `scripts/lx` CLI 调用验证全部通过。
