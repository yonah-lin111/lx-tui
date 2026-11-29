# 内部 `lx` 跨工作区隔离与侧栏 Agents 会话绑定：实施任务清单

> 状态：**已完成（Phase 1–7 全部执行完毕，已合并至 `dev` 并清理 worktree 与特性分支）**
> 对应设计：`docs/feature/lx-worktree-isolation-and-agent-session-binding/design.md`。
> 审查报告：`docs/feature/lx-worktree-isolation-and-agent-session-binding/review.md`。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
|---|---|---|---|
| Phase 1 | Bug 1：内部 `lx` 跨工作区隔离（二进制直通 + 编译来源 DB 隔离 + PTY 宿主注入 + `lx chat --session` + OSC 协议） | 无 | 可拆并行（`simple-task` + 主 Agent） |
| Phase 2 | `AgentKind` 精简（保留 `Lx / OpenCode / Codex / Claude / Antigravity`，移除 `Gemini / Cursor / Pi / Kimi`）与既有测试适配 | 无 | 可与 Phase 1 并行 |
| Phase 3 | 平台进程信息拆分（`platform/process.rs`）与 `src/agent_session/` 核心库（命令拼装、5 种 Agent 本地会话只读发现、切会话防串号匹配器） | Phase 2 | 主 Agent / `complex-task` |
| Phase 4 | 状态层与数据库 v42 迁移（`Pane`、`SidebarAgentEntry`、`workspace_agent` 增列、持久化读写与重启 resume 恢复） | Phase 1, 2, 3 | 主 Agent |
| Phase 5 | 交互与渲染层（左键点击重开、Restart 续接、侧栏展示更新、右键菜单 `Bind/Unbind session`、`BindSession` 弹窗与事件循环后台同步） | Phase 3, 4 | 主 Agent（拆子模块守 1000 行红线） |
| Phase 6 | 全面单测补齐、文档同步（`docs/standards/`）与门禁验证（`fmt` / `clippy` / `test`） | Phase 5 | 主 Agent 亲自校验 |
| Phase 7 | 按 `review.md`（P0 → P3）逐项修复审查缺陷、拆出 `db/paths.rs` 与补充回归测试 | Phase 6 | 主 Agent + 按需并行 |

---

## Phase 1：Bug 1 — 内部 `lx` 跨工作区隔离 & `lx` 会话恢复底座

### T1.1 编译来源优先的 linked worktree DB 隔离
- **目标文件**：
  - `src/git/mod.rs`、`src/git/tests.rs`
  - `src/main.rs`、`src/cli/context.rs`、`src/settings/service.rs`、`src/chat/usage_recorder.rs`、`src/chat/agent/exec/mod.rs`
- **具体工作**：
  1. 在 `src/git/mod.rs` 新增 `pub fn dev_database_worktree(cwd: &Path) -> Option<PathBuf>` 与可测内部函数 `dev_database_worktree_with(manifest_dir: Option<&Path>, cwd: &Path) -> Option<PathBuf>`：优先对 `CARGO_MANIFEST_DIR` 调用 `linked_worktree_root`，命中则直接返回该 worktree 根，未命中再回退 `linked_worktree_root(cwd)`。
  2. 将 `src/main.rs::database_worktree()`、`src/cli/context.rs`、`src/settings/service.rs::db_path`、`src/chat/usage_recorder.rs`、`src/chat/agent/exec/mod.rs` 中的开发库 worktree 探测统一改为调用 `crate::git::dev_database_worktree(...)`。
  3. 在 `src/git/tests.rs` 补充单元测试，验证「worktree 二进制在主 checkout cwd 运行仍返回 worktree 根」「主 checkout 二进制在 worktree cwd 运行返回 worktree 根」「非 git 目录返回 None」。

### T1.2 嵌套窗格宿主二进制与数据库环境变量注入（`pty` + `db` + `platform/lock` + `scripts/lx`）
- **目标文件**：
  - `src/pty/mod.rs`（及 `src/pty/tests.rs`）
  - `src/db/mod.rs`、`src/db/service.rs`、`src/db/tests.rs`
  - `src/platform/lock.rs`
  - `src/event/session.rs`、`src/event/mod.rs`
  - `scripts/lx`
- **具体工作**：
  1. `src/pty/mod.rs` 新增常量 `LX_TUI_HOST_EXE_ENV = "LX_TUI_HOST_EXE"`、`LX_TUI_HOST_DB_ENV = "LX_TUI_HOST_DB"`、结构体 `PtyHostContext`、纯函数 `resolve_host_lx_exe(Option<PathBuf>) -> Option<PathBuf>`（同目录 sibling `lx` 优先，回退 `current_exe()`）以及 `PtySession::spawn_with_host(...)`；保留 `PtySession::spawn(...)` 包装以兼容既有调用与测试。
  2. `src/db/mod.rs` 新增 `pub(crate) fn inherited_host_db_path() -> Option<PathBuf>`，更新 `Database::open_default`、`default_db_path` 与 `src/db/service.rs::default_database_path` 保持同一套优先级：`#[cfg(test)] test_db_override` > `LX_TUI_DB_PATH` > 嵌套窗格 `LX_TUI_HOST_DB` > `database_path(...)`。
  3. `src/platform/lock.rs::lock_root` 同步支持 `inherited_host_db_path()`（与 `LX_TUI_DB_PATH` 同款按 DB 路径哈希隔离锁目录，避免跨实例锁错目录；`#[cfg(test)]` 仍以 `test_home_override` 优先）。
  4. `src/event/session.rs::reconcile_sessions` 接收 `host_db: Option<&Path>`（从 `persistence.database_path()` 传入），构造 `PtyHostContext` 传给 `PtySession::spawn_with_host`。
  5. `scripts/lx` 顶部新增嵌套窗格快速路径：当 `LX_TUI_PANE` 非空非 `0`、`LX_TUI_REBUILD != 1` 且 `LX_TUI_HOST_EXE` 可执行时，直接 `exec "$LX_TUI_HOST_EXE" "$@"`，不触发 `cargo build`。
  6. 核查 `src/config/*.rs` 各配置文件结构体均未开启 `deny_unknown_fields`，确保其他 worktree 写入新配置键时不阻断主工作区内部 `lx` 启动。

### T1.3 内部 `lx` 支持 `--session` 启动恢复与 `OSC 777;lx-session` 实时上报
- **目标文件**：
  - `src/cli/mod.rs`、`src/cli/help.rs`、`src/cli/tests/args_and_help_tests.rs`
  - `src/main.rs`
  - `src/terminal/mod.rs`、`src/terminal/tests.rs`
  - `src/event/standalone.rs`、`src/event/standalone/tests.rs`
- **具体工作**：
  1. `ChatCli` 新增 `pub session: Option<String>`，`parse_chat` 解析 `-s` / `--session <ID>`（拒绝空串），更新 `CHAT_HELP`。
  2. `run_standalone_lx` 将 `cli.session.as_deref()` 透传给 `event::run_standalone_with_session`（保留 `run_standalone` 兼容签名）：在 `standalone::run_loop` 初始化时，若带 `session_id` 则通过 `persistence` 尝试加载该历史会话并填入窗格；未找到时在 `pane.lx.toast` 提示并正常停留欢迎页。
  3. `src/event/standalone.rs` 新增 `sync_session_osc`：嵌套运行（`is_nested_lx_pane()`）时监听 `pane.lx.chat.session_id` 变更，发出 `\x1b]777;lx-session;<id>\x07` 或 `/new` 时的 `\x1b]777;lx-session;none\x07`；**退出时不发 `none`** 以保留退出前绑定。
  4. `src/terminal/mod.rs` 的 `ClearWatcher` 新增 `lx_session_update` 槽，解析 `[b"777", b"lx-session", payload]`（过滤控制字符、上限 128 字节），不随 alt-screen 离开清空；`Terminal` 提供 `lx_session_id()`、`take_lx_session_update()`、`clear_lx_session_id()`。

---

## Phase 2：`AgentKind` 精简（保留 5 种，移除 4 种）

### T2.1 精简 `AgentKind` 与全链路穷举映射
- **目标文件**：
  - `src/detect/mod.rs`
  - `src/app/state/workspace_layout.rs`
  - `src/ui/text/workspace.rs`
- **具体工作**：
  1. `src/detect/mod.rs`：
     - `AgentKind` 精简为 `{ Lx, OpenCode, Codex, Claude, Antigravity }`。
     - `ALL_AGENT_KINDS: [AgentKind; 5]` 按 `[Lx, OpenCode, Codex, Claude, Antigravity]` 排序。
     - 清理 `launch_names`、`Tail::blocked`、`Tail::working` 中 `Gemini / Cursor / Pi / Kimi` 分支，删除无用辅助函数 `moon_line`、`is_moon` 与 `is_spinner` 中 Cursor 专属六边形字符（保留盲文点阵与 Claude 半圆）。
     - `with_builtin_lx` 改用 `crate::pty::resolve_host_lx_exe(exe)`，优先同目录 `lx` 二进制。
  2. `src/app/state/workspace_layout.rs::agent_kind_to_str` 移除 4 个已删分支（保持 `Antigravity => "antigravity"`）。
  3. `src/ui/text/workspace.rs::agent_label` 移除 4 个已删分支（保持 `Antigravity => "agy"`）。
  4. 确认 `src/chat/hybrid/adapters.rs` 编译与行为不变（`AgentKind::OpenCode` 保留）。

### T2.2 适配受影响的既有单元测试
- **目标文件**：
  - `src/detect/tests.rs`（`ALL_AGENT_KINDS.len() == 5`，移除 4 种状态测试，增加被删名称返回 `None` 断言，更新顺序断言）
  - `src/app/update/agent_title/binding_tests.rs`
  - `src/app/update/menu/tests.rs`
  - `src/app/update/new_agent/tests.rs`
  - `src/app/update/tests.rs`
  - `src/event/tests/agent_menu.rs`
  - `src/event/tests/mouse_click.rs`
  - `src/ui/left_panel/tests/mod.rs`
  - `src/ui/overlay/new_agent/tests.rs`
- **具体工作**：将上述测试夹具中使用的 `Gemini / Cursor / Pi / Kimi` 替换为保留的 `OpenCode / Codex / Claude / Antigravity`，保证每组测试语义覆盖不变。

---

## Phase 3：进程信息拆分与 `src/agent_session/` 核心引擎

### T3.1 拆分 `src/platform/process.rs` 并暴露 `foreground_process_info`
- **目标文件**：
  - 新增 `src/platform/process.rs`
  - 修改 `src/platform/mod.rs`（降至 ~750 行，消除超 1000 行隐患）
  - `src/platform/tests.rs`
- **具体工作**：
  1. 将 `process_cwd`、`process_start_time`、`foreground_process_name`、`resolve_process_name` 及 macOS/Linux 内部辅助函数迁移到 `src/platform/process.rs`，在 `src/platform/mod.rs` 中 `mod process; pub use process::{...};`。
  2. 新增 `pub struct ForegroundProcess { pub pid: u32, pub name: String, pub argv: Vec<String> }` 与 `pub fn foreground_process_info(child_pid: u32) -> Option<ForegroundProcess>`（macOS 复用 `e_tpgid` + `kern_procargs2`，Linux 复用 `/proc/<pid>/stat` + `/proc/<pid>/cmdline`，Windows 返回 `None`）。
  3. `foreground_process_name` 变为 `foreground_process_info(child_pid).map(|p| p.name)`，保持既有 API 与测试兼容。

### T3.2 新建 `src/agent_session/` 模块（命令构建 + 本地发现 + 动态切会话匹配）
- **目标文件**：
  - `src/lib.rs`（声明 `pub mod agent_session;`）
  - 新增 `src/agent_session/mod.rs`
  - 新增 `src/agent_session/discovery.rs`
  - 新增 `src/agent_session/matcher.rs`
  - 新增 `src/agent_session/tests.rs`
- **具体工作**：
  1. `mod.rs`：
     - 定义 `AgentSessionSummary { pub id: String, pub title: Option<String>, pub updated_at_ms: i64, pub viewed_at_ms: Option<i64> }`。
     - 实现 `strip_resume_args(kind, cmd)`、`parse_session_from_argv(kind, argv)`、`build_resume_command(kind, base_cmd, session_id)`、`shell_quote_arg(s)`。
  2. `discovery.rs`（全只读、绝不写外部库、200ms SQLite busy_timeout、最多返回 100 条）：
     - `discover_sessions(kind, workspace_cwd, lx_db_path) -> Vec<AgentSessionSummary>`。
     - `discover_claude_pid_session(pid) -> Option<String>`（读取 `~/.claude/sessions/<pid>.json` 的 `sessionId`）。
     - 实现 OpenCode（`~/.local/share/opencode/opencode.db` `session_v2` + `session` 回退）、Codex（`~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` + `history.jsonl`）、Claude（`~/.claude/projects/<encoded>/*.jsonl` + `history.jsonl`）、Antigravity（`~/.gemini/antigravity-cli/conversation_summaries.db` `workspace_uris` + `history.jsonl`）、Lx（`lx.db` `list_chat_sessions`）5 套只读查询，均提供带自定义路径参数的 `*_at(...)` 内部函数供单元测试用临时目录/临时库覆盖。
  3. `matcher.rs`（纯函数、无 IO）：
     - 实现 4 级匹配器（PID/协议精确源 → 启动 `argv` 一次性消费锚定 → OSC 标题归一化精准匹配 + 切会话改绑 → 活跃时间增量追踪 + 同工作区多窗格防串号去重；冷启动不盲绑旧会话）。
     - 编写标题归一化函数（剥离 `OC | `、`OpenCode - `、`Claude - `、`Codex - `、`agy - `、`lx-* · ` 等前缀）。
  4. `tests.rs`：覆盖全部 5 种 Agent 的命令拼装/剥离/防注入、只读发现解析与多窗格切会话匹配场景。

---

## Phase 4：状态模型与数据库 v42 持久化

### T4.1 `Pane` / `SidebarAgentEntry` 状态扩展
- **目标文件**：
  - `src/app/state/pane.rs`
  - `src/app/state/compact.rs`
  - `src/app/state/sidebar_agents.rs`
  - `src/app/effects.rs`
- **具体工作**：
  1. `src/app/state/pane.rs` 新增 `AgentSessionBinding { session_id, title, manual }`；`Pane` 新增 `terminal_agent_session: Option<(AgentKind, AgentSessionBinding)>`、`terminal_agent_pid: Option<u32>`。
  2. 扩展 `Pane::retained_terminal_agent()`：当 `terminal_agent_exited` 且（`terminal_agent_title.is_some()` 或 `terminal_agent_session.is_some()`）时返回 `Some((kind, AgentState::Idle))`。
  3. 新增 `Pane::bound_session(kind)`、`Pane::set_agent_session(kind, Option<AgentSessionBinding>)`、`Pane::bound_session_title(kind)`。
  4. `SidebarAgentEntry` 新增 `pub has_session: bool`（保持 `Copy`）；`src/app/state/compact.rs::agent_entries_for_workspace` 填充该字段。
  5. `src/app/effects.rs` 新增 `Effect::ListAgentSessions { request_id: u64, workspace: usize, pane: PaneId, kind: AgentKind, cwd: PathBuf }`。

### T4.2 数据库 v42 迁移与工作区布局快照读写
- **目标文件**：
  - `src/db/mod.rs`
  - `src/db/migration.rs`
  - `src/db/workspace_layout.rs`
  - `src/app/state/workspace_layout.rs`
  - `src/db/service/layout.rs`
  - `src/db/chat/hybrid/tests.rs`（同步 `SCHEMA_VERSION == 42`）
- **具体工作**：
  1. `SCHEMA_VERSION` 递增至 `42`；`migration.rs` 新增幂等 `migrate_to_v42`（为 `workspace_agent` 增量添加 `terminal_session_id TEXT` 与 `terminal_session_title TEXT`）。
  2. `PersistedAgent` 新增 `terminal_session_id: Option<String>`、`terminal_session_title: Option<String>`；更新 `save_workspace_layout` 与 `load_workspace_layout` SQL（20 列）。
  3. `Workspace::to_persisted_layout`：
     - `terminal_kind` 兜底链增加 `terminal_agent_exited` 下的 `terminal_agent_session`；
     - `terminal_command` 经 `strip_resume_args` 存干净基础命令；
     - 同步写出 `terminal_session_id` 与 `terminal_session_title`。
  4. `Persistence::restore_workspace_layout`：
     - 还原 `pane.terminal_agent_session`；
     - 已退出态：只要 `terminal_agent_title.is_some() || terminal_agent_session.is_some()` 即保留休眠；
     - 运行恢复态：调用 `build_resume_command(kind, &base_command, session_id)` 构造 `PendingAgentLaunch`，重启后直接续接原对话！

---

## Phase 5：交互逻辑、侧栏 UI、`Bind session` 弹窗与后台同步

### T5.1 `app/overlay` 拆分与 `BindSessionDialog` 模型
- **目标文件**：
  - 将 `src/app/overlay.rs`（982 行）转为 `src/app/overlay/mod.rs` + `src/app/overlay/bind_session.rs`（保证 `mod.rs` < 960 行，子文件 < 200 行）
- **具体工作**：
  1. `OverlayKind` 新增 `BindSession`；`Overlay` 新增 `BindSession(BindSessionDialog)`；同步补齐 `kind()` / `input()` / `input_mut()` / `has_selection()` / `clear_selection()`。
  2. `MenuCommand` 新增 `BindAgentSession`、`UnbindAgentSession`；`requires_confirm()` 加入 `MenuCommand::UnbindAgentSession`。
  3. `BindSessionDialog` 结构体含 `request_id`、`workspace`、`tab`、`pane`、`kind`、`current_session_id: Option<String>`、`query: TextInput`、`sessions: Vec<AgentSessionSummary>`、`selected: usize`、`viewport: Option<usize>`、`loading: bool` 及 `filtered_indices()` / `selected_session()` / `move_selection()` / `select()` / `scroll_viewport()` / `set_viewport()` / `normalize_selection()`。

### T5.2 `app/update` 交互与生命周期闭环
- **目标文件**：
  - 新增 `src/app/update/bind_session.rs`
  - `src/app/update.rs`（`mod bind_session; pub use bind_session::*;`）
  - `src/app/update/pane/runtime.rs`
  - `src/app/update/menu.rs`（若逼近 1000 行，把 Agent 菜单分支抽到 `src/app/update/menu/agent.rs`）
  - `src/app/update/dialog.rs`
  - `src/app/update/agent_title.rs`
  - `src/app/state.rs`（新增 `bind_session_click`、`bind_session_scroll_drag`、`bind_session_request_seq: u64`）
- **具体工作**：
  1. `src/app/update/pane/runtime.rs`：
     - `feed_pane` 之后处理 `pane.terminal.take_lx_session_update()`，实时同步内部 `lx` 绑定并标脏布局。
     - `update_pane_agent`：
       - `snapshot == None`：当 `terminal_agent_title.is_some() || terminal_agent_session.is_some()` 时保留为已退出态（保留 `terminal_agent_session` 与干净基础命令）；
       - `snapshot == Some(next)`：若 `next.kind != previous_kind`，清除旧种类的 `terminal_agent_session`；`terminal_agent_command` 保存 `strip_resume_args` 后的干净基础命令。
     - `restart_terminal_agent`：构造启动命令时调用 `build_resume_command(agent_kind, &base_cmd, bound_session_id)`。
  2. `src/app/update/bind_session.rs`：
     - `activate_agent_item(state, pane_id)`：运行中聚焦；已退出且有绑定 session 时聚焦并立即以 resume 命令唤醒（PTY 存活则直接下发 `pending_launch`、PTY 已死则走 `restart_terminal_agent`）；已退出无绑定仅聚焦。
     - `open_bind_session_dialog(state, workspace, tab, pane, kind)`：构造 `loading = true` 的弹窗并发出 `Effect::ListAgentSessions`。
     - `on_agent_sessions_listed(...)`：核对 `request_id`/`pane`/`kind` 填充列表。
     - `apply_bind_session_key(...)` / `commit_selected_agent_session(state)`：按 Q7 规则生效（已退出→唤醒，运行中不同 session→重启切换，同 session→仅聚焦）。
     - `unbind_agent_session(state, workspace, tab, pane, kind)`：清绑定、不杀运行中进程；若已退出且无标题/Prompt 绑定则清退出保留态。
     - `sync_pane_agent_session(state, pane, kind, session_id, title)`：后台自动匹配回投更新（同步标题快照并标脏布局）。
  3. `src/app/update/menu.rs`：`open_agent_menu` 加入 `BindAgentSession` 与条件 `UnbindAgentSession`；`activate_menu` 分派到对应函数。
  4. `src/app/update/dialog.rs` 接入 `Overlay::BindSession`；`src/app/update/agent_title.rs::close_agent_overlays_for_pane` 补充关闭 `Overlay::BindSession`。

### T5.3 UI 渲染层与英文文案
- **目标文件**：
  - `src/ui/text/workspace.rs`
  - `src/ui/left_panel/mod.rs`
  - 新增 `src/ui/overlay/bind_session.rs`
  - `src/ui/overlay.rs`、`src/ui/overlay/menu.rs`
- **具体工作**：
  1. `src/ui/text/workspace.rs` 新增全英文常量：`MENU_BIND_SESSION = "Bind session"`、`MENU_UNBIND_SESSION = "Unbind session"`、`MENU_CONFIRM_UNBIND_SESSION = "Confirm unbind session"`、`BIND_SESSION_TITLE_PREFIX = "Bind session"`、`BIND_SESSION_SEARCH_PLACEHOLDER = "search sessions"`、`BIND_SESSION_LOADING = "Loading sessions…"`、`BIND_SESSION_EMPTY = "No sessions found"`、`BIND_SESSION_NO_MATCH = "No matching sessions"`、`BIND_SESSION_BOUND_TAG = "(bound)"`、`BUTTON_BIND = " ↵ bind "`。
  2. `src/ui/left_panel/mod.rs`：
     - `AgentListItem` 新增 `session_title: Option<&'a str>`（`has_session` 置于 `SidebarAgentEntry`）。
     - 已退出态第一行渲染灰色原 `item.label`（不再替换为 `AGENT_EXITED_LABEL`）；第二行按「自定义/Prompt 标题（保留状态色）> `session_title`（muted）> `(no title)`」渲染。
  3. `src/ui/overlay/bind_session.rs` 实现居中模态布局、搜索框、双行会话列表（标题 + 右对齐相对时间 / 短 ID + `(bound)`）、`▐` 滚动条与 `Bind / Cancel` 胶囊按钮；`ui/overlay.rs` 与 `ui/overlay/menu.rs` 接入渲染与菜单文案。

### T5.4 事件循环后台追踪与弹窗鼠标路由
- **目标文件**：
  - 新增 `src/event/agent_session.rs`
  - `src/event/session.rs`
  - `src/event/mod.rs`
  - `src/event/mouse/hit.rs`
  - `src/event/overlay.rs`（超 950 行时拆为 `src/event/overlay/mod.rs` + `src/event/overlay/bind_session.rs`）
  - `src/event/mouse/drag.rs`、`src/event/mouse/wheel.rs`（接入 `BindSession` 弹窗滚动条拖拽与滚轮）
- **具体工作**：
  1. `src/event/session.rs::poll_active_agents_at` 改为调用 `platform::foreground_process_info(pid)`，缓存每窗格最近一次 `ForegroundProcess`（`pid`、`argv`），并把 `pid` 写入 `pane.terminal_agent_pid`。
  2. `src/event/agent_session.rs`：
     - 处理 `Effect::ListAgentSessions`：在 `tokio::task::spawn_blocking` 调用 `agent_session::discovery::discover_sessions`，完成后投递 `AppEvent::AgentSessionsListed`。
     - 维护 `AgentSessionTracker`（记录每窗格已消费的 `(pid, argv_session)`、上次 OSC 标题与各 `(cwd, kind)` 上次活跃时间戳）：在定时节拍（1.5s）或检测到 OSC 标题/PID 变化时触发一次非阻塞 `spawn_blocking` 探测（单飞行去重，不堆积任务），通过 `matcher` 计算切会话结果并投递 `AppEvent::AgentSessionSynced`。
  3. `src/event/mouse/hit.rs::handle_sidebar_press` 点击 `agent_target_at` 改为调用 `update::activate_agent_item(state, pane)`。
  4. `src/event/overlay/` 接入 `BindSession` 弹窗搜索框点击/拖选、列表单击/双击、滚动条与按钮点击；`wheel.rs` / `drag.rs` 接入滚轮与滚动条拖拽。

---

## Phase 6：测试补齐、规范文档同步与全量门禁校验

### T6.1 补齐专项单元测试与回归测试
- **新增/更新测试文件**：
  - `src/git/tests.rs`（`dev_database_worktree_with`）
  - `src/db/tests.rs`（`LX_TUI_HOST_DB` 优先级）
  - `src/pty/tests.rs`（`resolve_host_lx_exe`）
  - `src/cli/tests/args_and_help_tests.rs`（`lx chat -s / --session`）
  - `src/terminal/tests.rs`（`OSC 777;lx-session`）
  - `src/agent_session/tests.rs`（命令拼装、5 Agent 发现、动态切会话防串号）
  - `src/db/migration/tests.rs`、`src/db/workspace_layout/tests.rs`、`src/db/service/layout/tests.rs`（v42 迁移、持久化、重启自动 resume、无标题绑 session 退出保留）
  - `src/app/update/bind_session/tests.rs`（点击重开、绑定切换、解绑、Restart 续接）
  - `src/ui/left_panel/tests/agents_lifecycle.rs`（已退出态原 Agent 名 + session 标题回退优先级）
  - `src/ui/overlay/bind_session/tests.rs`（弹窗渲染、过滤、命中与滚动）
  - `src/event/tests/agent_menu.rs`（右键菜单 `Bind/Unbind session` 与弹窗点击交互）

### T6.2 同步项目规范文档
- **目标文件**：
  - `docs/standards/project-directory-structure.md`（补充 `src/agent_session/`、`src/platform/process.rs`、v42 迁移与 `BindSession` 弹窗说明）
  - `docs/standards/tui-design-requirements.md`（更新侧栏 Agents 已退出态展示规则、session 绑定与点击重开、右键 `Bind session` / `Unbind session` 与弹窗规范）

### T6.3 精确校验与全量门禁
- 执行：
  1. `cargo fmt --check`
  2. `cargo clippy --all-targets -- -D warnings`
  3. `cargo test --lib`
  4. `env -u LX_TUI_PANE cargo test --test '*'`
  5. 检查所有改动/新增生产文件行数 ≤ 1000、测试文件 ≤ 1500、无 `unwrap()`/`expect()`、无中文 UI 文案。
  6. 提示用户运行 `cargo run` 对 TUI 交互与外观进行实机确认。

---

## Phase 7：按 `review.md` 执行 P0–P3 缺陷修复与回归验证

### T7.1 P0 修复：宿主 DB 继承边界、`lock_root` 作用域对齐与 `lx` 非本地模式过滤
- **覆盖项**：`P0-1`、`P0-2`、`P0-3`
- **具体工作**：
  1. `src/db/mod.rs` 拆出 `src/db/paths.rs`（含 `src/db/paths/tests.rs`），`PtyHostContext` 增加 `host_manifest_dir`（`LX_TUI_HOST_MANIFEST_DIR`）并在 `spawn_with_host` 为 `None` 时 `env_remove`；`inherited_host_db_path()` 校验未覆写 `LX_TUI_ENV`/`LX_ENV` 且编译来源匹配；`scripts/lx` 重编/回退路径 `unset LX_TUI_HOST_DB` 等变量。
  2. `src/platform/lock.rs` 对齐进程真实数据库路径（标准主 dev/prod 库走对应 `~/.lx-t[-dev]/locks`，其余隔离库/自定义路径走按 DB 路径哈希隔离的锁目录，`Database::open_default` 缓存已打开路径）。
  3. `src/event/standalone.rs::sync_session_osc` 仅在 `pane.lx.entry.uses_local_chat()` 时上报 `session_id`。

### T7.2 P1 修复：linked worktree 首帧恢复、`activate_agent_item` 竞态与非 shell 保护、匹配器防串号、命令剥离与 Codex 标题解析
- **覆盖项**：`P1-1`、`P1-2`、`P1-3`、`P1-4`、`P1-5`、`P1-6`
- **具体工作**：
  1. `restore_standalone_session` 同步填充 `workspace.git` 仓根信息，确保首帧 `ListSubagents` / `LoadExternalAgents` / `project_root` 拿到主仓库根。
  2. `Pane` 新增 `terminal_in_shell: bool`，`poll_active_agents_with_tracker` 同步更新并按实际可执行名补录 `terminal_agent_command`；`activate_agent_item` 仅在 `!exited && terminal_in_shell` 时直写存活 shell，其余走 `restart_terminal_agent`，并按 `resolve_host_lx_exe` / `installed_agents` 兜底命令。
  3. `maybe_schedule_sync` 跳过 `restoring_agent` / `pending_launch` 窗格；`AgentSessionTracker` 增加 `sync_generation`、`expected_pid` 校验、归一化路径键、退出清理基线与 `consumed_argv` 生命周期管理；`matcher.rs` 引入 `manual` 保护、`Option<i64>` 基线、`working.len() > 1` 严格不动与不抢占已绑定窗格。
  4. `src/agent_session/mod.rs` 修复 `parse_session_from_argv` flag 误判与带/无参恢复标记/`--continue` 剥离。
  5. `src/agent_session/discovery.rs` 扩展 `parse_codex_rollout_meta` 解析真实 `UserMessage` 与 `response_item`（`role: "user"`）并过滤系统注入块。

### T7.3 P2 & P3 修复：可执行新鲜度、标题刷新、外部库排序/时区/URI、配置兼容、收尾手势与文档/文件拆分
- **覆盖项**：`P2-1` ~ `P2-5`、`P3-1` ~ `P3-3`
- **具体工作**：
  1. `resolve_host_lx_exe` 增加可执行权限与修改时间新鲜度校验；`feed_pane` 同步刷新 `Lx` `OSC 0` 标题到侧栏；`unbind_agent_session` 清理 `terminal.clear_lx_session_id()`；同窗格退出后用户手动重开裸进程清除残留绑定。
  2. `external_agents.rs` 修复 `session_v2` `MAX(time_updated, COALESCE(time_viewed, 0))` 排序、`parse_utc_datetime_ms` 时区偏移、`file://localhost/` URI、单行空白折叠；`CustomPasteItem` 移除 `deny_unknown_fields`；`WorkspaceContext::db_path()` 与 `database_file()` 复用 `db::default_db_path`。
  3. 补全 `BindSession` 手势清理、`ensure_workspace_visible` 与 `(bound)` 选中色修复；`matcher.rs` 优先精确标题；`sync_pane_agent_session` 不擦除既有标题；`discovery.rs` 放宽 Codex 扫描上限；`platform/process.rs` 修复 `-r` 状态与 Linux `cmdline` 保留空串；清理死常量 `AGENT_EXITED_LABEL`；同步 `docs/standards/` 与全量校验。

### T7.4 合并与清理
- 已将 `dev` 冲突（`agent-prompt-pair-sync` 拆分的 `src/ui/left_panel/agents.rs`、`src/app/update/menu/`、`src/event/mouse/press.rs` 与 `src/event/tests/agent_menu.rs`）合入并保留双方全部功能，完成 `feat/lx-worktree-isolation-and-agent-session-binding` → `dev` 合并，并清理 `.worktrees/lx-worktree-isolation-and-agent-session-binding`、特性分支及对应隔离数据库目录。
