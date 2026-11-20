# `Automation` 模式接入 OpenClaw — 执行任务清单 (`task.md`)

- **设计文档**：[`design.md`](design.md)
- **评审报告**：[`review.md`](review.md)
- **当前状态**：已合并至 `dev`（`f934486e`），完成阶段 0–9 全部实现、全量 Code Review（P0–P2 清零）、合并冲突解决、`dev` 侧测试与本机真实 Gateway 端到端验证，并已清理 worktree、分支与隔离开发库
- **执行原则**：
  - 严格遵守 `docs/standards/project-directory-structure.md`、`code-writing-standards.md`、`tui-design-requirements.md`、`html-assets.md`；
  - 生产单文件 `< 1000` 行，测试按子模块拆分镜像生产结构，不新增 SQLite schema 迁移；
  - 所有 TUI 和浏览器设置页可见文案一律使用英文（集中于 `src/ui/text.rs` 与 `assets/`）；
  - 生产代码禁止 `unwrap()` / `expect()`；禁止将真实 API Key 或 Gateway Token 写入仓库文件与日志；
  - 每个阶段结束执行受影响范围校验，最终执行全量 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 与本机真实 OpenClaw 联调。

---

## 阶段 0：本机 OpenClaw 测试环境准备（本地实测前提）

- [x] **0.1 备份本机 OpenClaw 配置与凭据**
  - 备份 `~/.openclaw/openclaw.json` 与 `~/.openclaw/agents/*/agent/auth-profiles.json` 至带时间戳的 `.bak` 文件。
- [x] **0.2 更新本机 OpenClaw 原生 Gemini 3.8 Flash 模型与 API Key**
  - 核对 `~/.openclaw/openclaw.json` 中 `models.providers.google` 使用 `api: "google-generative-ai"`、`baseUrl: "https://generativelanguage.googleapis.com/v1beta"`、模型 `gemini-3.8-flash`；
  - 将用户提供的 `<USER_PROVIDED_GEMINI_API_KEY>` 写入本机 OpenClaw Google 原生凭据（`auth-profiles.json` / `openclaw models auth` 路径，绝不入库）；
  - 确认 `main / lily / lucy / amy` 均配置为 `google/gemini-3.8-flash`。
- [x] **0.3 验证本机 OpenClaw Gateway 连通性与真实问答**
  - 执行 `openclaw gateway status` 确认 `ws://127.0.0.1:18789` 运行正常；
  - 发送一条真实测试消息验证 Gemini 3.8 Flash 正常返回，随后清理测试会话。

---

## 阶段 1：配置持久层、OS 通知能力与依赖引入

### 1.1 `Cargo.toml`
- [x] 新增轻量 WebSocket 客户端依赖 `tokio-tungstenite`（复用 `rustls`，不引入 OpenSSL），运行 `cargo check` 确认依赖解析无冲突。

### 1.2 `src/config/openclaw.rs`（新增）与 `src/config/mod.rs`
- [x] 定义 `OpenClawSettings`（`enabled`, `gateway_url`, `auth_token`, `default_agent`, `desktop_notifications`, `in_app_alerts`, `background_connect`）与默认值。
- [x] 实现 `openclaw_config_path()`（`~/.lx-t[-dev]/config/openclaw.json`）、`load_openclaw()`、`save_openclaw()`（先对临时文件收紧至 `0o600` 再原子 `rename_over`）、`validate()`。
- [x] 实现只读本机探测 `detect_local_openclaw()`：解析 `~/.openclaw/openclaw.json` 提取端口、`gateway.auth.mode/token`（支持 `none` 与 `token`）、默认 Agent 与 `agents.entries` 列表。
- [x] 新增 `src/config/openclaw/tests.rs`：覆盖默认值、序列化/反序列化、非法 URL 校验、本机 JSON 探测、`auth.mode = "none"` 与缺失降级。

### 1.3 `src/platform/notify.rs`（新增）与 `src/platform/mod.rs`
- [x] 新增 `send_desktop_notification(title: &str, body: &str)`（按 `#[cfg(target_os = ...)]` 门控：macOS 经 `osascript` argv 参数安全调用、Linux 经 `notify-send`、其他平台 no-op；后台线程带 5s 超时 `try_wait` 回收子进程防止僵尸进程），并补充 `src/platform/notify/tests.rs`。
- [x] **阶段校验**：`cargo test config::openclaw::tests` & `cargo test platform::notify::tests`

---

## 阶段 2：OpenClaw Gateway WS RPC v4 客户端层（`src/openclaw/`）

### 2.1 `src/openclaw/protocol.rs`（新增）
- [x] 定义 `WireFrame`（`req / res / event`）、`RpcError`、`GatewayPolicy`、`OpenClawConnStatus`、`OpenClawDisconnectReason`（精确区分 `Disabled / NotConfigured / GatewayUnreachable / AuthFailed / ProtocolMismatch / NetworkError`）。
- [x] 实现 `build_connect_request()`：`minProtocol=4, maxProtocol=4`、`client.id="gateway-client"`、`client.mode="backend"`、`role="operator"`、全量 scopes（`admin/read/write/approvals/questions`）、`caps: ["chat-only-assistant-text"]`。
- [x] 定义全量强类型请求/响应解析结构（适配 OpenClaw `2026.9.3` 真实线协议格式）：
  - `OpenClawAgentInfo`（`agents.list`）
  - `OpenClawModelInfo`（`models.list`）
  - `OpenClawSkillInfo` / `OpenClawMcpServerInfo`（`skills.status`、`config.get`、`tools.catalog`）
  - `OpenClawSessionRow`（`sessions.list / describe`：含 `key / sessionId / agentId / label / derivedTitle / updatedAt / hasActiveRun / activeRunIds / spawnedBy`）
  - `OpenClawHistoryPage`（`chat.history`：含 `messages / inFlightRun / sessionInfo / deltaCursor / hasMore`）
  - `OpenClawUsage`、`OpenClawTaskRow`（`tasks.list`）与 `OpenClawCronJob` / `OpenClawCronRunRow`（`cron.list` / `cron.runs`）
  - `OpenClawApprovalRequest` 与 `OpenClawQuestionRequest`

### 2.2 `src/openclaw/events.rs`（新增）
- [x] 实现服务端推送事件解析器 `parse_gateway_event(event_name, payload) -> Option<OpenClawEvent>`（兼容 OpenClaw `2026.9.3` 真实事件载荷）：
  - `chat` → `ChatDelta`（处理 `status / delta / replace`）与 `ChatTerminal`（`final / aborted / error`，含 `chat.final` 正文提取兜底）
  - `agent` → `ThinkingDelta`（`stream="thinking"`）、`ToolEvent`（`stream="tool"`）、`PlanUpdated`（`stream="plan"`）、生命周期与用量同步
  - `sessions.changed` → `SessionChanged`
  - `session.message` → `SessionMessage`
  - `cron` → `CronEvent`（提取 `summary` 提醒文案、`job.name`、`sessionKey`、`nextRunAtMs`）
  - `task` → `TaskEvent`
  - `exec.approval.requested / resolved` → `ApprovalRequested / ApprovalResolved`
  - `question.requested / resolved` → `QuestionRequested / QuestionResolved`

### 2.3 `src/openclaw/attachments.rs`（新增）
- [x] 实现 `detect_mime()`（魔数 + 扩展名覆盖图片/视频/音频/PDF/文本/任意文件）与 `pack_attachments(message, paths, policy)`：
  - 读取前校验 `meta.is_file()` 与 `meta.len()` 预算，限额内（图片 ≤ `max_image_bytes`，其余 ≤ `max_attachment_bytes` 且总负载 ≤ `max_payload_bytes - 512 KiB`）编码为 `RpcChatAttachment`；
  - 非普通文件、超限文件或文件夹自动降级为 `[Referenced local file/folder: <abs_path>]` 并返回 `degraded_paths`。

### 2.4 `src/openclaw/client.rs` 与 `src/openclaw/probe.rs`（新增）
- [x] `client.rs`（及子模块 `client/session.rs`、`client/rpc.rs`）：实现常驻后台 WS 状态机 `OpenClawClient`：
  - 支持 `Reconfigure(OpenClawSettings)` 热更新配置并重连，支持无 Token 模式（`auth.mode == "none"`）；
  - 握手等待 `connect.challenge` → 发送 `connect` → 解析 `hello-ok` → 自动执行 Bootstrap（`sessions.subscribe` + `agents.list` + `models.list` + `tasks.list` + `cron.list`，已移除冗余 `commands.list` 轮询）；
  - 请求/响应 `id` 路由表 + `pane` 归属透传 + 超时清理 + 断连/重连前排空在途 `pending` 并回投 `RpcFailed`；
  - 指数退避重连（1s → 2s → 4s → 8s → 15s）、控制唤醒重置退避计数、半开写/关连接超时保护与心跳超时重连；
  - 完整封装全部命令入口：`chat_send`、`chat_abort`、`chat_history`、`sessions_list/create/patch/delete/reset/compact/fork/rewind`、`refresh_mention_catalog`（`skills.status` / `config.get` / `tools.catalog`）、`tasks_list/cancel/retry/dismiss`、`cron_list/runs/run/update/remove`、`resolve_approval`、`resolve_question`。
- [x] `probe.rs`：实现短超时（5s）一次性探测 `test_connection(url, token, allow_empty_token)`（供设置页 Test Connection 使用，返回版本、Agents、默认模型、分类错误与友好引导文案）。
- [x] 新增 `src/openclaw/tests.rs` 与 `src/openclaw/tests/parsers.rs`：用本地 `tokio::net::TcpListener` Mock Gateway WS 验证握手、重连、错误分类、事件解析、附件分流边界与断连 RPC 排空。
- [x] **阶段校验**：`cargo test openclaw::`

---

## 阶段 3：应用状态模型与纯更新逻辑（`src/app/`）

### 3.1 状态定义
- [x] `src/app/state/openclaw.rs`（新增）：定义 `OpenClawRuntimeState`（挂载在 `AppState`，全窗口共享：连接状态、诊断原因、服务器版本、policy、agents、models、按 agent 缓存的 skills 与 MCP 目录、sessions 摘要、tasks、cron_jobs、cron_runs、未读会话 map、`next_cron_at_ms()`、`running_count()`）。
- [x] `src/app/state/lx/openclaw.rs`（新增）：定义：
  - `OPENCLAW_SESSION_PREFIX = "openclaw:"`、`is_openclaw_session()`、`openclaw_session_key()`
  - `LxOpenClawState`（`selected_agent`, `send_mode: OpenClawSendMode`, `queued: VecDeque<QueuedOpenClawMessage>`, `message_meta: HashMap<String, OpenClawMsgRef>`, `history_has_more: bool`, `active_run_id: Option<String>`, `pending_fork_refill: Option<String>`, `pending_approval_ids`, `pending_question_id`）
  - `OpenClawTaskPanel`（`active_tab: OpenClawTaskTab { Tasks, Schedule, Agents }`, `scope: OpenClawTaskScope { CurrentAgent, All }`, 列表选中窗口、cron 执行历史展开态、行内删除二次确认态）
  - `OpenClawAlert`（顶部应用内提醒横幅：`id`, `title`, `body`, `session_key`, `agent_id`, `expires_at`, `hovered`）
- [x] `src/app/state.rs`：`AppState` 新增 `openclaw_config: OpenClawSettings`、`openclaw: OpenClawRuntimeState`、`openclaw_alert: Option<OpenClawAlert>`、`app_focused: bool`。
- [x] `src/app/state/lx/slash.rs` 与 `src/app/state/lx/slash/openclaw.rs`：
  - 新增 `SlashCommand::{Agent, Reset, Tasks, Stop}`；
  - 新增 `SlashPanel::{OpenClawAgent, OpenClawTask, OpenClawQueue}`；
  - 更新 `command_entries_for`：在 `LxEntry::Automation` 收敛为固定 12 项核心 TUI 命令（已移除 `commands.list` 动态合并与 `/models`，保留 `/model` 切换当前模型，隐藏 Native 专属命令）。
- [x] `src/app/effects.rs`：新增 OpenClaw 专属 `Effect` 变体（发消息、中止、会话 CRUD / Rewind / Fork / Compact / Reset、拉取 `@` 提及目录/任务/定时、审批/提问回投、打开设置页 `#/settings?tab=openclaw`、发送桌面通知、触发本地探测/重连）。

### 3.2 纯状态更新
- [x] `src/app/update/pane/entry.rs`（从 `pane.rs` 拆分）：
  - 扩展 `set_lx_entry`：跨 `Native / Automation / AiWeb` 统一隔离会话与临时态（切离/重置时自动归位 `RequestState::Streaming -> Idle`），进入 `Automation` 时退出 shell 模式、启用 4-Tab 隔离 `@` 面板（`Files / refDir / Skills / MCP`，移除 `Subagents`）；
  - 新增 `set_openclaw_agent(state, pane, agent_id)`：切换当前选中 Agent、按需重置会话并刷新 `@` 提及目录；
  - 在 `apply_lx_input` 中支持 Automation 运行中 `Tab` 切换 `Steer → Queue → Interrupt`，支持队列非空时 `Alt+↑` 或空输入框 `↑` 拉回最新排队消息重新编辑。
- [x] `src/app/update/chat/mod.rs`：`try_send` 将 `LxEntry::Automation` 分流到 `openclaw::try_send_openclaw`。
- [x] `src/app/update/chat/openclaw.rs`（及子模块 `events.rs`、`rpc_results.rs`、`session.rs`、`history.rs`）：
  - 实现发送逻辑：空闲发送、外发 `@Skills / @MCP` 改写、运行中按 `Steer / Queue / Interrupt` 分流、未连上时保留草稿并提示友好操作引导；
  - 实现 `ChatDelta / ChatTerminal / ThinkingDelta / ToolEvent / PlanUpdated` 投影至 `ChatMessageView::steps`、`LxChat.plan`、`ChatStatus`（含 `chat.final` 正文提取、`run_id` 校验与用量统计）；
  - 实现 `chat.history`（含 `pane` 关联、`inFlightRun` 恢复、`history_has_more` 跟踪与 `ChatTerminal(Final)` 后静默回填 `__openclaw.id`）、`/new`、跨 Agent 统一 `/resume`、`/rename`（剥离/还原 `<agent_id>: ` 展示前缀）、`/delete`（保护 `main` 主会话）、`/reset`、`/compact`、`/rewind`（回退并回填输入框，单轮且全历史可见时转删/重置）、`/fork`（分叉并切新会话）；
  - 实现审批（`ApprovalRequested` → `pane.lx.approvals`）与提问（`QuestionRequested` → `pane.lx.ask`）精确会话归属与双向闭环；
  - 实现 `ChatTerminal` 后 `Queue` 模式自动 FIFO 出队。
- [x] `src/app/update/chat/openclaw_tasks.rs`（新增）：
  - 实现 3 标签 `/tasks` 面板的键盘与鼠标导航、作用域切换、Cancel/Retry/Dismiss/RunNow/ToggleEnable/Delete(二次确认)/JumpToSession；
  - 实现焦点感知提醒路由：`on_openclaw_cron_event` 与 `on_openclaw_session_message`（普通回复静默，仅 `cron` 定时提醒弹窗/通知；工作区宿主抑制顶部应用内横幅）；
  - 实现一键跳转 `jump_to_openclaw_alert(state)`：关闭横幅、切至 `Automation` 模式并安全加载目标 `session_key`。
- [x] `src/app/update/chat/slash.rs`：接入 Automation 12 项核心命令选择与分派（`/agent /model /new /resume /rename /rewind /fork /compact /reset /stop /tasks /exit`），移除 `/models` 与 `commands.list` 动态合并，未知 `/xxx` 透传给 OpenClaw。
- [x] 新增 `src/app/update/chat/openclaw/{tests.rs,history_tests.rs,tasks_tests.rs,regression_tests.rs}`：覆盖会话 CRUD、跨 Agent `/resume`、`main` 删除保护、Rewind 回填与首轮转删、Fork 切换、Steer/Queue/Interrupt 切换与 `↑`/`Alt+↑` 拉回编辑、焦点感知提醒路由、4-Tab `@` 隔离与外发改写、P0–P2 全量回归。
- [x] **阶段校验**：`cargo test app::update::chat::openclaw`

---

## 阶段 4：事件循环桥接与热重载（`src/event/`）

- [x] `src/event/chat/openclaw.rs`（新增）：
  - 实现 `OpenClawBridge`：管理后台 `OpenClawClient` 任务、接收 `Effect` 分发异步 RPC（含附件后台线程打包 `spawn_blocking`）、按 `enabled && (background_connect || has_automation_pane)` 动态启停连接、回投 `AppEvent::OpenClaw`；
  - 实现 `is_openclaw_effect(state, effect)` 拦截全部 OpenClaw 效应，不进入 SQLite 持久化泵。
- [x] `src/event/mod.rs` 与 `src/event/standalone.rs`：
  - `AppEvent` 增加 `OpenClaw(OpenClawEvent)`；
  - 两个主事件循环均初始化 `OpenClawBridge`（按配置动态控制连接），独立窗口同步 OSC 0 标题为 `lx-automation:<agent>`（有会话标题时 `lx-automation:<agent> · <title>`）；
  - 监听 `Event::FocusGained` / `Event::FocusLost` 更新 `state.app_focused` 并同步磁盘 `openclaw.json`（工作区与独立模式一致；并在 `src/tui/` 确认对称开启/关闭 `EnableFocusChange` 且保持退出恢复顺序测试通过）；
  - 消费 `Effect::SendDesktopNotification` 调用 `platform::notify::send_desktop_notification`；
  - 消费 `Effect::OpenOpenClawSettings` 打开浏览器设置页 `#/settings?tab=openclaw`。
- [x] `src/event/inventory.rs` 与 `src/event/config_reload/mod.rs`：
  - 消费 `SettingsEvent::OpenClawChanged` 立即热更新 `state.openclaw_config` 并通知 `OpenClawBridge::reconfigure`；
  - `ConfigPaths` 增加 `openclaw.json`，支持外部编辑磁盘文件热重载。
- [x] `src/event/mouse/press/lx.rs`（与 `src/event/mouse/wheel.rs`）：
  - 接入未配置/离线引导按钮点击（`Auto-detect` / `Retry` / `Open Settings`）、底部状态栏心跳指示器点击（打开 `/tasks`）、输入框右下发送策略标签点击、排队条点击展开列表、顶部提醒横幅 `[Open]` / `[Dismiss]` 点击（已移除欢迎页 Agent 二级条点击；通过 `entry_hit_with_openclaw` 消除窄高窗格入口点击坐标漂移，并在 `wheel.rs` 补齐 `/tasks` 面板滚轮滚动）。
- [x] **阶段校验**：`cargo test event::` 与 `cargo test tui::tests`

---

## 阶段 5：TUI 渲染层（`src/ui/`）

- [x] `src/ui/text.rs` & `src/ui/text/openclaw.rs` & `src/ui/style/lx.rs`：
  - 集中新增全部 OpenClaw 英文用户文案常量与语义样式 token（不硬编码颜色与文案）。
- [x] `src/ui/main_content/lx/brand.rs`：
  - 实现未配置 / 未启动 / 鉴权失败 / 重连中 友好分步引导卡片与可点击胶囊按钮（按收敛设计移除欢迎页 `Automation` 下方二级 Agent 切换条）。
- [x] `src/ui/main_content/lx/status.rs`：
  - `StatusLayout` 增加 `openclaw_indicator: Rect`；
  - Automation 模式下绘制 `Agent · Model · Context` 与右侧可点击心跳/活动指示器（`● 2 running · cron 8m` / `● OpenClaw` / `○ OpenClaw offline`），并仅在 Native 模式展示权限标签（非 Native 隐藏）。
- [x] `src/ui/main_content/lx/input.rs` & `steer_strip.rs`：
  - Automation 运行中在输入框右下边框绘制 `─Steer [Tab]─` / `─Queue (N) [Tab]─` / `─Interrupt [Tab]─`；
  - 复用 `steer_strip` 展示本地待发队列与 `↑ edit · click list` 提示，支持展开 `SlashPanel::OpenClawQueue` 列表。
- [x] `src/ui/main_content/lx/openclaw_tasks.rs`（新增）：
  - 绘制 **3 标签 `/tasks` 面板**（`Tasks` / `Schedule` / `Agents` + `Current Agent / All OpenClaw` 切换 + 底部按键提示）；
  - 绘制顶部**应用内提醒横幅（`OpenClawAlert`）**（含标题、最多 2 行正文、`[ ↵ Open ]`、`[ × ]`，支持 `ui/widgets/clear.rs` 清底防宽字符残影）。
- [x] `src/ui/main_content/lx/slash.rs`：
  - 渲染 `SlashPanel::OpenClawAgent` 面板与精简后的 12 项核心 `/` 命令列表（已移除动态来源标签）。
- [x] `src/ui/main_content/lx.rs`（及 `page_layout.rs`、`openclaw_hit.rs`、`panes.rs`）：串联 Automation 欢迎页引导卡、顶部提醒横幅、3 标签任务面板、36 列边框标题截断与 `entry_hit_with_openclaw` 命中区域导出。
- [x] 新增 `src/ui/main_content/lx/openclaw_tasks/tests.rs` 并补充 `lx/tests/`、`history/tests/thinking_and_stats.rs` 与 `status/tests.rs` 渲染单测。
- [x] **阶段校验**：`cargo test ui::main_content::lx::`

---

## 阶段 6：浏览器设置页 `OpenClaw` 标签页（`src/settings/` + `assets/`）

### 6.1 Rust 后端 API
- [x] `src/settings/service.rs`：`SettingsEvent` 新增 `OpenClawChanged(OpenClawSettings)`。
- [x] `src/settings/service/openclaw.rs`（新增）：
  - `GET /api/openclaw`（返回脱敏配置 `has_token` / `token_preview`，不返回明文 `auth_token`、返回本机探测摘要与连接状态）
  - `PUT /api/openclaw`（校验、空 `auth_token` 默认保留磁盘已有 Token 仅 `clear_token: true` 时清空、原子落盘 `openclaw.json`、投递 `SettingsEvent::OpenClawChanged`）
  - `POST /api/openclaw/detect`（只读探测 `~/.openclaw/openclaw.json`）
  - `POST /api/openclaw/test`（使用 `openclaw::probe::test_connection` 实测表单配置，空 Token 时回退已存/本机探测 Token 并支持 `auth.mode == "none"`，返回版本/Agents/默认模型或分步排障建议）
- [x] `src/settings/service/handlers.rs`：注册 `/api/openclaw*` 路由。
- [x] `src/settings/service/page.rs`：登记 `"/settings_openclaw.js"`。
- [x] 新增 `src/settings/service/openclaw/tests.rs`。

### 6.2 前端静态资源（遵循 `docs/standards/html-assets.md`）
- [x] `assets/web.html`：
  - 侧栏 `<nav class="side">` 新增 `<button id="tab-openclaw" onclick="showTab('openclaw')">OpenClaw</button>`；
  - 新增 `<section id="view-openclaw" class="view hidden">`（Connection / Defaults & Notifications / Live Gateway Overview + 引导提示区 + `#actions-openclaw` + Clear saved token 选项）；
  - 按顺序引入 `<script src="/settings_openclaw.js"></script>`（同时支持 hash 参数 `#/settings?tab=openclaw` 直达该页）。
- [x] `assets/settings.js` & `assets/settings.css`：`TAB_KEYS` 追加 `'openclaw'`，`showTab('openclaw')` 懒加载 `loadOpenClaw()`，`#view-openclaw` 接入滚动样式规则。
- [x] `assets/settings_openclaw.js`（新增）：表单渲染、脱敏 Token 占位与保留/清空语义、脏检查、`actionBars.openclaw`、Token 显隐切换、`Auto-detect`、`Test Connection` 与只读状态看板渲染（全部使用 `textContent` 防 XSS，零外链）。
- [x] `tests/web_assets.rs`：同步校验 `/settings_openclaw.js` 语法、加载顺序与新增 DOM ID 契约。
- [x] **阶段校验**：`cargo test settings::` 与 `cargo test --test web_assets`

---

## 阶段 7：全量校验与本机真实 OpenClaw 端到端联调

- [x] **7.1 静态检查与单元测试全绿**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - 核对所有新增/修改生产文件均 `< 1000` 行，无 `unwrap()`/`expect()`，无中文泄漏到 UI/设置页，无密钥泄露进仓库。
- [x] **7.2 本机真实 OpenClaw 端到端联调清单**
  - 设置页打开 `#/settings?tab=openclaw` → `Auto-detect` → `Test Connection`（验证返回 OpenClaw `2026.9.3`、`main/lily/lucy/amy` 与 `google/gemini-3.8-flash`）→ `Save` 热重载；
  - TUI 切入 `Automation`：验证 4-Tab 隔离 `@` 面板（`Files / refDir / Skills / MCP`，无 `Subagents`）、页脚 Agent/模型/用量展示、独立窗口 OSC 标题更新与非 Native 模式隐藏权限标签；
  - 验证 `/` 命令弹窗展示精简后的 12 项核心命令（无 `/models` 与 `commands.list` 动态项），未知 `/xxx` 透传给 OpenClaw；
  - 验证跨 Agent 统一 `/resume` 与会话 CRUD（`/new` → 聊天流式思考/工具 → `/rename` → `/resume` 切换 → `/rewind` 首轮转删/非首轮回退重发 → `/fork` 分叉 → `/compact` → `/reset` → `/resume` 删除测试会话及 `main` 保护提示）；
  - 验证运行中 `Tab` 切换 `Steer / Queue / Interrupt` 与 `↑`/`Alt+↑` 排队拉回重编；
  - 验证图片/文件直传与超限文件降级路径引用；
  - 验证普通回复静默；通过对话创建短时间定时提醒（`cron`）→ 独立模式下触发顶部应用内提醒横幅 + 一键跳回会话（工作区宿主抑制横幅）→ 失焦测试 macOS 系统通知 → `/tasks` 三标签面板查看与清理测试定时任务；
  - 模拟停止 Gateway 测试友好离线引导提示与恢复后自动重连；
  - 新增 `tests/openclaw_live.rs` 并跑通 `cargo test --test openclaw_live -- --ignored`（直连本机 OpenClaw `2026.9.3` + `google/gemini-3.8-flash`），测试会话已全部清理、零残留。

---

## 阶段 8：体验打磨与范围收敛（UX Polish & Simplification）

- [x] **8.1 提醒收敛与横幅抑制**：普通对话回复静默（仅 `cron` 定时提醒触发弹窗/系统通知），并在工作区宿主下抑制顶部应用内横幅避免遮挡多窗格布局。
- [x] **8.2 标题截断、页脚与思考时长打磨**：会话标题截断为 24 列、窗格边框标题截断为 36 列并预留右侧 `agent:xxx` 徽章；修复 Automation 页脚 Agent/模型/用量展示；全模式（Native / Automation / AI Web）统一隐藏 `0ms` 思考耗时。
- [x] **8.3 首轮 `/rewind` 与 `chat.final` 正文提取**：单轮会话执行 `/rewind` 时自动转为删除或重置空会话并保留草稿；兼容 OpenClaw `2026.9.3` 在 `chat.final` 帧携带完整正文的兜底提取。
- [x] **8.4 4-Tab 隔离 `@` 面板与外发改写**：为 Automation 接入隔离 `@` 目录 RPC（`skills.status` / `config.get` / `tools.catalog`）与 `Files / refDir / Skills / MCP` 四标签（去掉 `Subagents`），并在发送时将 `@Skills/@MCP` 提及改写为模型可读提示。
- [x] **8.5 跨 Agent 统一 `/resume`、`/` 精简与界面去噪**：实现跨 Agent 统一 `/resume` 列表与切会话自动同步目标 Agent；Automation `/` 面板精简为 12 项核心命令并移除 `/models`；非 Native 模式隐藏权限标签；移除欢迎页 `Automation` 下方二级 Agent 条。

---

## 阶段 9：全量 Code Review 与 P0–P2 修复（Review & Remediation）

- [x] **9.1 全量代码评审**：围绕 `src/openclaw/**`、`src/config/openclaw.rs`、`src/platform/notify.rs`、`src/app/**`、`src/ui/**`、`src/event/**`、`src/settings/service/openclaw.rs`、`assets/settings_openclaw.js` 输出分级评审报告 [`review.md`](review.md)，识别 `P0-1`、`P1-1`–`P1-8`、`P2-1`–`P2-9` 及延后项 `P3-1`–`P3-4`。
- [x] **9.2 P0–P2 全量修复与回归单测**：清零全部 18 项 `P0` + `P1` + `P2` 问题（含流式离开/重置 `Streaming` 复位、Settings Token API 脱敏、OS 通知子进程回收、附件 `is_file`/`meta.len` 预检、断连在途 RPC 排空、全链路 `pane` 与 `run_id` 校验、实时 `entry_id` 静默回填与 `history_has_more` 保护、`/resume` 流保护与原子提交、`entry_hit_with_openclaw` 坐标对齐、`0600` 原子写无竞态、移除 `commands.list` 死代码、支持 `auth.mode == "none"`、半开连接超时与退避清零、`classify_connect_error` 非协议/非认证错误可重连及 `"mismatch"` 修正、`/tasks` 滚轮/钳制/窗口重置、`/resume` 过滤同步与前缀剥离、全量瞬态清理与跨会话审批隔离、`background_connect` 开关生效及工作区 `FocusGained` 配置同步），并补齐对应回归单测。
- [x] **9.3 文档同步刷新**：同步更新 [`design.md`](design.md)、[`task.md`](task.md) 与 [`review.md`](review.md)，保持代码、测试与特性文档完全一致。
- [x] **9.4 合并至 `dev` 并清理工作区**：经 `--no-ff` 合并 `feat/lx-automation-openclaw` 至 `dev`（`f934486e`），解决 `src/settings/service/handlers.rs` 与 `/api/home` 的路由冲突并修复 `reconnects_automatically_after_server_drops_connection` 测试断连竞态；在主工作区完成 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响测试套件与 `openclaw_live` 实测；停掉 worktree 下运行的 `lx` 与 `codegraph` 进程后移除 `.worktrees/lx-automation-openclaw`、删除分支 `feat/lx-automation-openclaw` 并清理隔离开发库 `~/.lx-t-dev/db/worktrees/lx-automation-openclaw-76bc7d7d`。
