# `Automation` 模式接入 OpenClaw — 执行任务清单 (`task.md`)

- **设计文档**：[`design.md`](design.md)
- **当前状态**：已完成全部阶段 0–7 实现与自动化/本机真实 Gateway 端到端验证（待用户 `cargo run` 视觉确认及确认是否合并至 `dev`）
- **执行原则**：
  - 严格遵守 `docs/standards/project-directory-structure.md`、`code-writing-standards.md`、`tui-design-requirements.md`、`html-assets.md`；
  - 生产单文件 `< 1000` 行，测试按子模块拆分镜像生产结构，不新增 SQLite schema 迁移；
  - 所有 TUI 和浏览器设置页可见文案一律使用英文（集中于 `src/ui/text.rs` 与 `assets/`）；
  - 生产代码禁止 `unwrap()` / `expect()`；禁止将真实 API Key 或 Gateway Token 写入仓库文件与日志；
  - 每个阶段结束执行受影响范围校验，最终执行全量 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 与本机真实 OpenClaw 联调。

---

## 阶段 0：本机 OpenClaw 测试环境准备（本地实测前提）

- [ ] **0.1 备份本机 OpenClaw 配置与凭据**
  - 备份 `~/.openclaw/openclaw.json` 与 `~/.openclaw/agents/*/agent/auth-profiles.json` 至带时间戳的 `.bak` 文件。
- [ ] **0.2 更新本机 OpenClaw 原生 Gemini 3.8 Flash 模型与 API Key**
  - 核对 `~/.openclaw/openclaw.json` 中 `models.providers.google` 使用 `api: "google-generative-ai"`、`baseUrl: "https://generativelanguage.googleapis.com/v1beta"`、模型 `gemini-3.8-flash`；
  - 将用户提供的 `<USER_PROVIDED_GEMINI_API_KEY>` 写入本机 OpenClaw Google 原生凭据（`auth-profiles.json` / `openclaw models auth` 路径，绝不入库）；
  - 确认 `main / lily / lucy / amy` 均配置为 `google/gemini-3.8-flash`。
- [ ] **0.3 验证本机 OpenClaw Gateway 连通性与真实问答**
  - 执行 `openclaw gateway status` 确认 `ws://127.0.0.1:18789` 运行正常；
  - 发送一条真实测试消息验证 Gemini 3.8 Flash 正常返回，随后清理测试会话。

---

## 阶段 1：配置持久层、OS 通知能力与依赖引入

### 1.1 `Cargo.toml`
- [ ] 新增轻量 WebSocket 客户端依赖 `tokio-tungstenite`（复用 `rustls`，不引入 OpenSSL），运行 `cargo check` 确认依赖解析无冲突。

### 1.2 `src/config/openclaw.rs`（新增）与 `src/config/mod.rs`
- [ ] 定义 `OpenClawSettings`（`enabled`, `gateway_url`, `auth_token`, `default_agent`, `desktop_notifications`, `in_app_alerts`, `background_connect`）与默认值。
- [ ] 实现 `openclaw_config_path()`（`~/.lx-t[-dev]/config/openclaw.json`）、`load_openclaw()`、`save_openclaw()`（原子写 + `restrict_file_permissions` 收紧至 `0o600`）、`validate()`。
- [ ] 实现只读本机探测 `detect_local_openclaw()`：解析 `~/.openclaw/openclaw.json` 提取端口、`gateway.auth.mode/token`、默认 Agent 与 `agents.entries` 列表。
- [ ] 新增 `src/config/openclaw/tests.rs`：覆盖默认值、序列化/反序列化、非法 URL 校验、本机 JSON 探测与缺失降级。

### 1.3 `src/platform/notify.rs`（新增）与 `src/platform/mod.rs`
- [ ] 新增 `send_desktop_notification(title: &str, body: &str)`（按 `#[cfg(target_os = ...)]` 门控：macOS 经 `osascript` argv 参数安全调用、Linux 经 `notify-send`、其他平台 no-op）。
- [ ] **阶段校验**：`cargo test config::openclaw::tests`

---

## 阶段 2：OpenClaw Gateway WS RPC v4 客户端层（`src/openclaw/`）

### 2.1 `src/openclaw/protocol.rs`（新增）
- [ ] 定义 `WireFrame`（`req / res / event`）、`RpcError`、`GatewayPolicy`、`OpenClawConnStatus`、`OpenClawDisconnectReason`（精确区分 `Disabled / NotConfigured / GatewayUnreachable / AuthFailed / ProtocolMismatch / NetworkError`）。
- [ ] 实现 `build_connect_request()`：`minProtocol=4, maxProtocol=4`、`client.id="gateway-client"`、`client.mode="backend"`、`role="operator"`、全量 scopes（`admin/read/write/approvals/questions`）、`caps: ["chat-only-assistant-text"]`。
- [ ] 定义全量强类型请求/响应解析结构：
  - `OpenClawAgentInfo`（`agents.list`）
  - `OpenClawModelInfo`（`models.list`）
  - `OpenClawCommandInfo`（`commands.list`：`name / textAliases / description / source / acceptsArgs / args`）
  - `OpenClawSessionRow`（`sessions.list / describe`：含 `key / sessionId / agentId / label / derivedTitle / updatedAt / hasActiveRun / activeRunIds / spawnedBy`）
  - `OpenClawHistoryPage`（`chat.history`：含 `messages / inFlightRun / sessionInfo / deltaCursor / hasMore`）
  - `OpenClawTaskRow`（`tasks.list`）与 `OpenClawCronJob`（`cron.list`）
  - `OpenClawApprovalRequest` 与 `OpenClawQuestionRequest`

### 2.2 `src/openclaw/events.rs`（新增）
- [ ] 实现服务端推送事件解析器 `parse_gateway_event(event_name, payload) -> Option<OpenClawEvent>`：
  - `chat` → `ChatDelta`（处理 `status / delta / replace`）与 `ChatTerminal`（`final / aborted / error`）
  - `agent` → `ThinkingDelta`（`stream="thinking"`）、`ToolEvent`（`stream="tool"`）、`PlanUpdated`（`stream="plan"`）、生命周期同步
  - `sessions.changed` → `SessionChanged`
  - `session.message` → `SessionMessage`
  - `cron` → `CronEvent`（提取 `summary` 提醒文案、`job.name`、`sessionKey`、`nextRunAtMs`）
  - `task` → `TaskEvent`
  - `exec.approval.requested / resolved` → `ApprovalRequested / ApprovalResolved`
  - `question.requested / resolved` → `QuestionRequested / QuestionResolved`

### 2.3 `src/openclaw/attachments.rs`（新增）
- [ ] 实现 `detect_mime()`（魔数 + 扩展名覆盖图片/视频/音频/PDF/文本/任意文件）与 `pack_attachments(message, paths, policy)`：
  - 限额内（图片 ≤ `max_image_bytes`，其余 ≤ `max_attachment_bytes` 且总负载 ≤ `max_payload_bytes - 512 KiB`）编码为 `RpcChatAttachment`；
  - 超限文件或文件夹自动降级为 `[Referenced local file/folder: <abs_path>]` 并返回 `degraded_paths`。

### 2.4 `src/openclaw/client.rs` 与 `src/openclaw/probe.rs`（新增）
- [ ] `client.rs`：实现常驻后台 WS 状态机 `OpenClawClient`：
  - 支持 `Reconfigure(OpenClawSettings)` 热更新配置并重连；
  - 握手等待 `connect.challenge` → 发送 `connect` → 解析 `hello-ok` → 自动执行 Bootstrap（`sessions.subscribe` + `agents.list` + `models.list` + `commands.list` + `tasks.list` + `cron.list`）；
  - 请求/响应 `id` 路由表 + 超时清理（普通 RPC 15s，`chat.history` / `sessions.compact` 30s）；
  - 指数退避重连（1s → 2s → 4s → 8s → 15s）与心跳超时重连；
  - 完整封装全部命令入口：`chat_send`、`chat_abort`、`chat_history`、`sessions_list/create/patch/delete/reset/compact/fork/rewind`、`commands_list`、`tasks_list/cancel/retry/dismiss`、`cron_list/runs/run/update/remove`、`resolve_approval`、`resolve_question`。
- [ ] `probe.rs`：实现短超时（5s）一次性探测 `test_connection(url, token)`（供设置页 Test Connection 使用，返回版本、Agents、默认模型、分类错误与友好引导文案）。
- [ ] 新增 `src/openclaw/tests.rs`：用本地 `tokio::net::TcpListener` Mock Gateway WS 验证握手、重连、事件解析、附件分流边界与错误分类。
- [ ] **阶段校验**：`cargo test openclaw::tests`

---

## 阶段 3：应用状态模型与纯更新逻辑（`src/app/`）

### 3.1 状态定义
- [ ] `src/app/state/openclaw.rs`（新增）：定义 `OpenClawRuntimeState`（挂载在 `AppState`，全窗口共享：连接状态、诊断原因、服务器版本、policy、agents、models、按 agent 缓存的动态 commands、sessions 摘要、tasks、cron_jobs、未读会话 map、`next_cron_at_ms()`、`running_count()`）。
- [ ] `src/app/state/lx/openclaw.rs`（新增）：定义：
  - `OPENCLAW_SESSION_PREFIX = "openclaw:"`、`is_openclaw_session()`、`openclaw_session_key()`
  - `LxOpenClawState`（`selected_agent`, `send_mode: OpenClawSendMode`, `queued: VecDeque<QueuedOpenClawMessage>`, `message_meta: HashMap<String, OpenClawMsgRef>`, `active_run_id: Option<String>`, `pending_approval_ids`, `pending_question_id`）
  - `OpenClawTaskPanel`（`active_tab: OpenClawTaskTab { Tasks, Schedule, Agents }`, `scope: OpenClawTaskScope { CurrentAgent, All }`, 列表选中窗口、cron 执行历史展开态、行内删除二次确认态）
  - `OpenClawAlert`（顶部应用内提醒横幅：`id`, `title`, `body`, `session_key`, `agent_id`, `expires_at`, `hovered`）
- [ ] `src/app/state.rs`：`AppState` 新增 `openclaw_config: OpenClawSettings`、`openclaw: OpenClawRuntimeState`、`openclaw_alert: Option<OpenClawAlert>`、`app_focused: bool`。
- [ ] `src/app/state/lx/slash.rs`：
  - 新增 `SlashCommand::{Agent, Reset, Tasks, Stop}`；
  - 新增 `SlashEntry::OpenClawDynamic(OpenClawDynamicCommand)`；
  - 新增 `SlashPanel::{OpenClawAgent, OpenClawTask, OpenClawQueue}`；
  - 更新 `command_entries_for`：在 `LxEntry::Automation` 隐藏 Native 专属命令，合并 TUI 交互命令与 Gateway `commands.list` 动态命令。
- [ ] `src/app/effects.rs`：新增 OpenClaw 专属 `Effect` 变体（发消息、中止、会话 CRUD / Rewind / Fork / Compact / Reset、拉取命令/任务/定时、审批/提问回投、打开设置页 `#/settings?tab=openclaw`、发送桌面通知、触发本地探测/重连）。

### 3.2 纯状态更新
- [ ] `src/app/update/pane.rs`：
  - 扩展 `set_lx_entry`：跨 `Native / Automation / AiWeb` 统一隔离会话与临时态，进入 `Automation` 时退出 shell 模式、将 `@` 强制切到 `Files`；
  - 新增 `set_openclaw_agent(state, pane, agent_id)`：切换当前选中 Agent、按需重置会话并触发 `commands.list` 刷新；
  - 在 `apply_lx_input` 中支持 Automation 运行中 `Tab` 切换 `Steer → Queue → Interrupt`，支持队列非空时 `Alt+↑` 或空输入框 `↑` 拉回最新排队消息重新编辑。
- [ ] `src/app/update/chat/mod.rs`：`try_send` 将 `LxEntry::Automation` 分流到 `openclaw::try_send_openclaw`。
- [ ] `src/app/update/chat/openclaw.rs`（新增）：
  - 实现发送逻辑：空闲发送、运行中按 `Steer / Queue / Interrupt` 分流、未连上时保留草稿并提示友好操作引导；
  - 实现 `ChatDelta / ChatTerminal / ThinkingDelta / ToolEvent / PlanUpdated` 投影至 `ChatMessageView::steps`、`LxChat.plan`、`ChatStatus`；
  - 实现 `chat.history`（含 `inFlightRun` 恢复与 `__openclaw.id` 映射）、`/new`、`/resume`、`/rename`、`/delete`（保护 `main` 主会话）、`/reset`、`/compact`、`/rewind`（回退并回填输入框）、`/fork`（分叉并切新会话）；
  - 实现审批（`ApprovalRequested` → `pane.lx.approvals`）与提问（`QuestionRequested` → `pane.lx.ask`）双向闭环；
  - 实现 `ChatTerminal` 后 `Queue` 模式自动 FIFO 出队。
- [ ] `src/app/update/chat/openclaw_tasks.rs`（新增）：
  - 实现 3 标签 `/tasks` 面板的键盘与鼠标导航、作用域切换、Cancel/Retry/Dismiss/RunNow/ToggleEnable/Delete(二次确认)/JumpToSession；
  - 实现焦点感知提醒路由：`on_openclaw_cron_event` 与 `on_openclaw_session_message`（当前在焦且在其他会话/模式 → 写入 `state.openclaw_alert` 并标未读；当前失焦 → 投递 `Effect::SendDesktopNotification`）；
  - 实现一键跳转 `jump_to_openclaw_alert(state)`：关闭横幅、切至 `Automation` 模式并加载目标 `session_key`。
- [ ] `src/app/update/chat/slash.rs`：接入 Automation 动态命令选择与参数回填、`/agent /reset /tasks /cron /stop` 分派、`/model` 对接 OpenClaw `models.list` + `sessions.patch`。
- [ ] 新增 `src/app/update/chat/openclaw/tests.rs`：覆盖会话 CRUD、`main` 删除保护、Rewind 回填、Fork 切换、Steer/Queue/Interrupt 切换与 `↑`/`Alt+↑` 拉回编辑、焦点感知提醒路由、动态 `/` 命令合并与透传。
- [ ] **阶段校验**：`cargo test app::update::chat::openclaw::tests`

---

## 阶段 4：事件循环桥接与热重载（`src/event/`）

- [ ] `src/event/chat/openclaw.rs`（新增）：
  - 实现 `OpenClawBridge`：管理后台 `OpenClawClient` 任务、接收 `Effect` 分发异步 RPC（含附件后台线程打包 `spawn_blocking`）、回投 `AppEvent::OpenClaw`；
  - 实现 `is_openclaw_effect(state, effect)` 拦截全部 OpenClaw 效应，不进入 SQLite 持久化泵。
- [ ] `src/event/mod.rs` 与 `src/event/standalone.rs`：
  - `AppEvent` 增加 `OpenClaw(OpenClawEvent)`；
  - 两个主事件循环均初始化 `OpenClawBridge`（按配置自动启动常驻连接），独立窗口同步 OSC 0 标题为 `lx-automation:<agent>`（有会话标题时 `lx-automation:<agent> · <title>`）；
  - 监听 `Event::FocusGained` / `Event::FocusLost` 更新 `state.app_focused`（并在 `src/tui/` 确认对称开启/关闭 `EnableFocusChange` 且保持退出恢复顺序测试通过）；
  - 消费 `Effect::SendDesktopNotification` 调用 `platform::notify::send_desktop_notification`；
  - 消费 `Effect::OpenOpenClawSettings` 打开浏览器设置页 `#/settings?tab=openclaw`。
- [ ] `src/event/inventory.rs` 与 `src/event/config_reload/mod.rs`：
  - 消费 `SettingsEvent::OpenClawChanged` 立即热更新 `state.openclaw_config` 并通知 `OpenClawBridge::reconfigure`；
  - `ConfigPaths` 增加 `openclaw.json`，支持外部编辑磁盘文件热重载。
- [ ] `src/event/mouse/press/lx.rs`：
  - 接入欢迎页 Agent 二级条点击、未配置/离线引导按钮点击（`Auto-detect` / `Retry` / `Open Settings`）、底部状态栏心跳指示器点击（打开 `/tasks`）、输入框右下发送策略标签点击、排队条点击展开列表、顶部提醒横幅 `[Open]` / `[Dismiss]` 点击。
- [ ] **阶段校验**：`cargo test event::` 与 `cargo test tui::tests`

---

## 阶段 5：TUI 渲染层（`src/ui/`）

- [ ] `src/ui/text.rs` & `src/ui/style/lx.rs`：
  - 集中新增全部 OpenClaw 英文文案常量与语义样式 token（不硬编码颜色与文案）。
- [ ] `src/ui/main_content/lx/brand.rs`：
  - 实现 `place_openclaw_agents` / `draw_openclaw_agents`（复用 `Web` 站点行渐变与下划线风格，窄宽自适应截断）；
  - 实现未配置 / 未启动 / 鉴权失败 / 重连中 友好分步引导卡片与可点击胶囊按钮。
- [ ] `src/ui/main_content/lx/status.rs`：
  - `StatusLayout` 增加 `openclaw_indicator: Rect`；
  - Automation 模式下绘制 `Agent · Model · Context` 与右侧可点击心跳/活动指示器（`● 2 running · cron 8m` / `● OpenClaw` / `○ OpenClaw offline`）。
- [ ] `src/ui/main_content/lx/input.rs` & `steer_strip.rs`：
  - Automation 运行中在输入框右下边框绘制 `─Steer [Tab]─` / `─Queue (N) [Tab]─` / `─Interrupt [Tab]─`；
  - 复用 `steer_strip` 展示本地待发队列与 `↑ edit · click list` 提示，支持展开 `SlashPanel::OpenClawQueue` 列表。
- [ ] `src/ui/main_content/lx/openclaw_tasks.rs`（新增）：
  - 绘制 **3 标签 `/tasks` 面板**（`Tasks` / `Schedule` / `Agents` + `Current Agent / All OpenClaw` 切换 + 底部按键提示）；
  - 绘制顶部**应用内提醒横幅（`OpenClawAlert`）**（含标题、最多 2 行正文、`[ ↵ Open ]`、`[ × ]`，支持 `ui/widgets/clear.rs` 清底防宽字符残影）。
- [ ] `src/ui/main_content/lx/slash.rs`：
  - `/` 命令列表支持为 `SlashEntry::OpenClawDynamic` 渲染右侧来源标签（`[skill]` / `[plugin]`）；
  - 渲染 `SlashPanel::OpenClawAgent` 面板。
- [ ] `src/ui/main_content/lx.rs`：串联 Automation 欢迎页二级条/引导卡、顶部提醒横幅、3 标签任务面板与命中区域导出。
- [ ] 新增 `src/ui/main_content/lx/openclaw_tasks/tests.rs` 并补充 `lx/tests/` 与 `status/tests.rs` 渲染单测。
- [ ] **阶段校验**：`cargo test ui::main_content::lx::`

---

## 阶段 6：浏览器设置页 `OpenClaw` 标签页（`src/settings/` + `assets/`）

### 6.1 Rust 后端 API
- [ ] `src/settings/service.rs`：`SettingsEvent` 新增 `OpenClawChanged(OpenClawSettings)`。
- [ ] `src/settings/service/openclaw.rs`（新增）：
  - `GET /api/openclaw`（返回配置、本机探测摘要与连接状态）
  - `PUT /api/openclaw`（校验、原子落盘 `openclaw.json`、投递 `SettingsEvent::OpenClawChanged`）
  - `POST /api/openclaw/detect`（只读探测 `~/.openclaw/openclaw.json`）
  - `POST /api/openclaw/test`（使用 `openclaw::probe::test_connection` 实测表单配置，返回版本/Agents/默认模型或分步排障建议）
- [ ] `src/settings/service/handlers.rs`：注册 `/api/openclaw*` 路由。
- [ ] `src/settings/service/page.rs`：登记 `"/settings_openclaw.js"`。
- [ ] 新增 `src/settings/service/openclaw/tests.rs`。

### 6.2 前端静态资源（遵循 `docs/standards/html-assets.md`）
- [ ] `assets/web.html`：
  - 侧栏 `<nav class="side">` 新增 `<button id="tab-openclaw" onclick="showTab('openclaw')">OpenClaw</button>`；
  - 新增 `<section id="view-openclaw" class="view hidden">`（Connection / Defaults & Notifications / Live Gateway Overview + 引导提示区 + `#actions-openclaw`）；
  - 按顺序引入 `<script src="/settings_openclaw.js"></script>`（同时支持 hash 参数 `#/settings?tab=openclaw` 直达该页）。
- [ ] `assets/settings.js`：`TAB_KEYS` 追加 `'openclaw'`，`showTab('openclaw')` 懒加载 `loadOpenClaw()`。
- [ ] `assets/settings_openclaw.js`（新增）：表单渲染、脏检查、`actionBars.openclaw`、Token 显隐切换、`Auto-detect`、`Test Connection` 与只读状态看板渲染（全部使用 `textContent` 防 XSS，零外链）。
- [ ] `tests/web_assets.rs`：同步校验 `/settings_openclaw.js` 语法、加载顺序与新增 DOM ID 契约。
- [ ] **阶段校验**：`cargo test settings::` 与 `cargo test --test web_assets`

---

## 阶段 7：全量校验与本机真实 OpenClaw 端到端联调

- [ ] **7.1 静态检查与单元测试全绿**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - 核对所有新增/修改生产文件均 `< 1000` 行，无 `unwrap()`/`expect()`，无中文泄漏到 UI/设置页，无密钥泄露进仓库。
- [ ] **7.2 本机真实 OpenClaw 端到端联调清单**
  - 设置页打开 `#/settings?tab=openclaw` → `Auto-detect` → `Test Connection`（验证返回 OpenClaw `2026.9.3`、`main/lily/lucy/amy` 与 `google/gemini-3.8-flash`）→ `Save` 热重载；
  - TUI 切入 `Automation`：验证欢迎页显示 `main · Lily · Lucy · Amy`、点击切换 Agent、OSC 标题更新；
  - 验证 `/` 命令弹窗动态展示 OpenClaw 内置 + Skill + Plugin 命令；
  - 验证会话 CRUD（`/new` → 聊天流式思考/工具 → `/rename` → `/resume` 切换 → `/rewind` 回退重发 → `/fork` 分叉 → `/compact` → `/reset` → `/resume` 删除测试会话及 `main` 保护提示）；
  - 验证运行中 `Tab` 切换 `Steer / Queue / Interrupt` 与 `↑`/`Alt+↑` 排队拉回重编；
  - 验证图片/文件直传与超限文件降级路径引用；
  - 验证通过对话创建短时间定时提醒（如 1 分钟后提醒喝水）→ 切至 Native 模式触发顶部应用内提醒横幅 + 一键跳回会话 → 失焦测试 macOS 系统通知 → `/tasks` 三标签面板查看与清理测试定时任务；
  - 模拟停止 Gateway 测试友好离线引导提示与恢复后自动重连；
  - 清理所有测试会话与测试定时任务，保持用户本机 OpenClaw 环境干净。
