# `Automation` 模式接入 OpenClaw — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-automation-openclaw/`
- **关联任务清单**：[`task.md`](task.md)
- **参考实现**：
  - [`docs/feature/lx-ai-web-grok/design.md`](../lx-ai-web-grok/design.md)（外部聊天后端内存投影与入口二级栏参考）
  - [`docs/standards/project-directory-structure.md`](../../standards/project-directory-structure.md)
  - [`docs/standards/code-writing-standards.md`](../../standards/code-writing-standards.md)
  - [`docs/standards/tui-design-requirements.md`](../../standards/tui-design-requirements.md)
  - [`docs/standards/html-assets.md`](../../standards/html-assets.md)
- **当前状态**：已完成全部阶段 0–7 实现、单元测试、前端契约测试与本机真实 OpenClaw `2026.9.3` 端到端联调（位于独立工作区 `.worktrees/lx-automation-openclaw` 分支 `feat/lx-automation-openclaw`，待用户 `cargo run` 交互验收并确认是否合并）
- **目标**：在 `LxEntry::Automation` 下完整接入本机 OpenClaw Gateway（WebSocket RPC v4），实现多 Agent 对话、会话与消息全生命周期 CRUD、动态 `/` 命令体系（内置 + Skills + Plugins）、多模态附件发送（图片/视频/音频/文件）、全过程可见与运行中控制（思考/工具/Plan/审批/提问/Steer-Queue-Interrupt 与排队撤回重编）、常驻后台连接与焦点感知定时提醒通知、三标签 `/tasks` 实时管控面板、浏览器设置页 `OpenClaw` 配置与友好新手引导。

---

## 0. 现状核实与事实基线（CodeGraph + Codebase Memory + 本机 OpenClaw 2026.9.3 源码实测）

| 维度 | 实测事实（2026-11-20） | 对本设计的影响 |
| --- | --- | --- |
| **`lx-tui` 入口与路由** | `LxEntry`（`src/app/state/lx.rs:89`）已包含 `Native / Hybrid / Automation / AiWeb`；`src/app/update/chat/mod.rs:239` 目前将 `Automation` 拦在 `LX_CHAT_ENTRY_UNAVAILABLE`；`src/ui/main_content/lx/brand.rs` 已有 `Automation` 像素图标与粉蓝配色。 | 无需新增顶层入口，直接在 `LxEntry::Automation` 落地；遵循 `AiWeb` 的隔离范式（`set_lx_entry` 跨入口重置、`is_openclaw_effect` 路由出 SQLite 泵）。 |
| **本机 OpenClaw 环境** | 已安装 `OpenClaw 2026.9.3 (1391f7c)`，LaunchAgent 监听 `ws://127.0.0.1:18789`（loopback）；`~/.openclaw/openclaw.json` 使用 `gateway.auth.mode = "token"`，配置了 `agents.ownership = "explicit"` 及 4 个 Agent：`main`、`lily` (`Lily`)、`lucy` (`Lucy`)、`amy` (`Amy`)；模型已配置 `google/gemini-3.8-flash`（`google-generative-ai`）。 | 发消息/建会话必须携带明确 `agentId`（或 agent-qualified `sessionKey`）；本地联调只需备份后更新本机 OpenClaw Google API Key 即可验证端到端真实对话。 |
| **Gateway 握手与本地鉴权** | 协议版本固定 `minProtocol = 4, maxProtocol = 4`。建连后服务端先推 `connect.challenge { nonce, ts }`。本机 loopback 下，当 `client.id = "gateway-client"`、`client.mode = "backend"`、无 `Origin` 头且携带共享 `auth.token` 时，命中 `shouldSkipLocalBackendSelfPairing()`（`dist/node-connect-reconcile-*.mjs:74`）：**无需 Ed25519 设备配对且完整保留全部请求的 `scopes`**（含 `operator.admin / read / write / approvals / questions`）。 | 首版对接本机 OpenClaw 零配对摩擦、零新增密码学 crate；只需引入轻量 WebSocket 客户端 `tokio-tungstenite`（复用现有 `rustls` TLS 栈或纯 loopback WS）。未来若扩展远程 Gateway 再按需补 Ed25519 设备身份。 |
| **全量命令发现 (`commands.list`)** | `dist/commands-BLvVRiD5.mjs:10` 提供 `commands.list` RPC（`operator.read`），参数 `{ agentId?, sessionKey?, scope: "text", includeArgs: true }`，返回最多 500 条 `{ name, textAliases, description, category, source: "native"|"skill"|"plugin", acceptsArgs, args[] }`。Control UI 用它做 `/` 自动补全。 | 不再硬编码 OpenClaw 命令！将 TUI 原生交互命令（`/agent /model /new /resume /rename /rewind /fork /compact /reset /stop /tasks /exit`）与 `commands.list` 动态合并，安装新 Skill/Plugin 后 `/` 弹窗自动出现。 |
| **会话与消息 CRUD RPC** | `dist/method-scopes-*.mjs` 验证全部核心方法：`sessions.list / describe / create / patch / delete / reset / compact / fork / rewind / branches.list / subscribe`、`sessions.messages.subscribe`、`chat.history / startup / send / abort / message.get`、`agents.list`、`models.list`、`tasks.list / cancel / retry / dismiss`、`cron.list / runs / run / update / remove`、`exec.approval.resolve`、`question.resolve`。 | 完整支撑会话 CRUD + 消息发送/流式/中止 + `sessions.rewind` 回退改发 + `sessions.fork` 分叉 + `/tasks` 三标签管控面板。注意：`main` 主会话受 OpenClaw 保护不可 `sessions.delete`，删除前需给出清晰提示引导使用 `/reset`。 |
| **流式事件线格式** | `chat` 事件只有 5 种 `state`：`status / delta / final / aborted / error`（仅携带正文文本，不含思考/工具）；**思考与工具来自 `agent` 事件**（`stream: "lifecycle" | "thinking" | "tool" | "plan" | "assistant" | "usage" | "compaction" | "error"`）。`chat.history` 返回 `inFlightRun` 供重连/切换恢复运行中输出。 | 订阅时不声明 `session-scoped-events` cap（或按需订阅）即可同时接收当前会话流与全局事件；正文只从 `chat` 流累积（连接声明 `caps: ["chat-only-assistant-text"]` 避免与 `agent.assistant` 双重重复累积！），思考/工具/Plan/生命周期从 `agent` 事件投影到 `ChatMessageView::steps`。 |
| **多模态附件 (`chat.send.attachments`)** | `dist/sessions-Bkydhb06.mjs:1523` 与 `dist/chat-attachment-policy-*.mjs`：`attachments: [{ type: "image"|"file", mimeType, fileName, content: "<base64>" }]`。默认上限由 `hello-ok.policy.attachments` 下发：图片 `maxImageBytes = 6 MiB`，任意文件/视频/音频/PDF `maxBytes ≈ 18.5 MiB`（WS 认证后单帧上限 25 MiB）。 | 复用 lx 现有粘贴图片/拖拽路径/`@` 文件提及，按 `hello-ok.policy.attachments` 动态校验：限额内 base64 直传，超限文件或文件夹自动降级为绝对路径引用文本并弹 Warning Toast。 |
| **定时提醒与后台事件** | `cron` 事件走全局 broadcast（无需 `sessions.subscribe`），完成时携带 `action: "finished", summary, sessionKey, job`；其他会话新消息走 `session.message` / `sessions.changed`（需 `sessions.subscribe`）；`task` 事件走全局 broadcast。 | 事件循环维护单条常驻后台 WS 连接（启用时自动连接与指数退避重连），即使当前在 Native/Web 或其他终端窗格也能实时收到 `cron` 提醒、活跃任务数与跨会话消息。 |
| **`lx-tui` 设置页与热重载** | 浏览器设置页在 `assets/web.html`（`#view-settings`），静态资源登记在 `src/settings/service/page.rs`，路由在 `src/settings/service/handlers.rs`，配置独立存 `~/.lx-t[-dev]/config/*.json`，通过 `SettingsEvent` + `DiskConfigWatcher` 双通道热重载；前端测试在 `tests/web_assets.rs`。 | 新增 `~/.lx-t[-dev]/config/openclaw.json`、`src/config/openclaw.rs`、`src/settings/service/openclaw.rs`、`assets/settings_openclaw.js`，在 `web.html` 与 `settings.js` 新增 `OpenClaw` 标签页，遵循 `html-assets.md` 零外链与统一 `actionBars` 契约。 |
| **数据库迁移** | 本特性全部会话/消息以 OpenClaw Gateway 为唯一真源，配置为独立 JSON 文件。 | **不修改 SQLite schema，不递增 `SCHEMA_VERSION`**。 |

---

## 1. Grill Me 已确认决策汇总

| 编号 | 决策维度 | 确认结论 |
| --- | --- | --- |
| **D1** | 通信协议与数据真源 | 原生 **OpenClaw Gateway WebSocket RPC v4**；OpenClaw 为会话与消息的唯一真源，lx 仅做内存态投影（不双写本地 SQLite），天然与 OpenClaw Dashboard / CLI 双向同步。 |
| **D2** | 对话与消息 CRUD | 会话全量 CRUD：新建（`/new`）、列表/搜索/切换（`/resume`）、重命名（`/rename` 及 `/resume` 的 `Shift+Enter` 编辑弹窗）、删除（`/resume` 删除确认，保护 `main` 主会话并提示 `/reset`）、重置（`/reset`）、压缩（`/compact`）。消息支持：发送、流式渲染、历史分页加载、中止（`/stop` / `Esc`）、基于 `sessions.rewind` 的回退重编重发（`/rewind`）、基于 `sessions.fork` 的会话分叉（`/fork`）。 |
| **D3** | 多 Agent 切换 | 动态拉取 `agents.list`；欢迎页 `Automation` 入口正下方显示二级 Agent 切换条（复用 `Web` 模式站点行同款样式，如 `main · Lily · Lucy · Amy`）；对话中可随时 `/agent` 切换；设置页可配置默认 Agent。 |
| **D4** | 输入框命令与触发规则 | 隐藏 lx 本地专用命令（`/connect /mcp /subagents /permission /btw /recap`）；`/` 弹窗合并 **TUI 交互命令** 与 **`commands.list` 动态返回的 OpenClaw 内置/Skill/Plugin 命令**（标明来源标签），其余手动输入的 `/xxx` 透传给 OpenClaw 不拦截；禁用本地 `!` Shell 模式；`@` 保留 `Files` 与 `RefDir` 标签页（隐藏本地 `Skills/Mcp/Subagents`）。 |
| **D5** | 后台定时提醒与跨界面通知 | 事件循环维持一条常驻后台 Gateway 连接；**焦点感知路由**：应用在焦（终端获得焦点）时不发系统通知，改用应用内友好提醒横幅/弹窗（直接展示提醒正文，且支持一键跳转到对应 OpenClaw 会话，哪怕用户正在 Native/Web/别的会话）；应用失焦切出软件时发送 OS 原生桌面通知（macOS 经 `src/platform/` 实现，设置页可开关）。 |
| **D6** | 执行过程可见性与 `/tasks` 管控面板 | 主对话实时渲染思考块、工具调用树卡片、Plan、活动状态与耗时/Token；复用 lx 审批浮层（`exec.approval.requested`）与 Ask 面板（`question.requested`）；状态栏常驻可点击的**活动/心跳指示器**（如 `● 2 running · next cron 8m` / `○ offline`），点击或敲 `/tasks` 打开 **3 标签任务面板**（`Tasks` / `Schedule` / `Agents`，支持 `Current Agent` / `All OpenClaw` 切换，支持查看详情、跳转会话、中止、重试、清除、立即触发/启停/删除定时任务）。 |
| **D7** | 运行中发送控制与排队重编 | 空闲时输入框简洁无多余标签；运行中在输入框右下边框露出发送策略标签，默认 **`Steer`**，`Tab` 或鼠标点击在 `Steer → Queue → Interrupt` 循环切换；`Queue` 消息由客户端维护待发队列，输入框为空按 **`↑`**（或任意时刻 **`Alt+↑`**）可把最新排队消息拉回输入框重新编辑，点击输入框上方排队条可展开查看/删除全部排队项。 |
| **D8** | 多模态附件（图/视频/音频/文件） | 复用剪贴板贴图、路径粘贴/拖拽与 `@` 提及；按 Gateway `hello-ok.policy.attachments` 动态判定（默认图片 ≤6 MiB、音视频/PDF/文件 ≤18.5 MiB），限额内 base64 打包进 `chat.send.attachments` 直传，超限大文件或文件夹自动降级为本机绝对路径引用文本并弹 Warning Toast；助手回复的媒体链接复用 lx 现有附件行渲染。 |
| **D9** | 设置页配置边界与友好引导 | 浏览器设置页新增 `OpenClaw` 标签页，配置保存到 `~/.lx-t[-dev]/config/openclaw.json`（支持热重载）：启用开关、Gateway URL（默认 `ws://127.0.0.1:18789`）、Auth Token、一键 `Auto-detect`（从 `~/.openclaw/openclaw.json` 读取）、默认 Agent、失焦系统通知开关、应用内提醒弹窗开关、`Test Connection` + 只读状态看板（版本/Agents/默认模型）。不反向改写 `openclaw.json`。未配置/未启动/连不上时，Automation 欢迎页与设置页均提供清晰的分步引导与快捷操作按钮，不抛冷冰冰的报错。 |

---

## 2. 模块结构与变更文件清单

严格遵守 `docs/standards/project-directory-structure.md` 的分层依赖与 `<1000` 行生产文件上限：

```text
Cargo.toml                                   [改] 新增 tokio-tungstenite（轻量 WS 客户端）

src/
  config/
    mod.rs                                   [改] 导出 openclaw 模块
    openclaw.rs                              [增] OpenClawSettings 结构、校验、原子读写 ~/.lx-t[-dev]/config/openclaw.json、
                                                  Auto-detect 读取本机 ~/.openclaw/openclaw.json（只读）
    openclaw/tests.rs                        [增] 配置序列化、校验、Auto-detect 解析单测

  platform/
    mod.rs                                   [改] 导出 desktop_notify
    notify.rs                                [增] OS 门控桌面通知（macOS osascript / Linux notify-send / 其余 no-op）

  openclaw/                                  [增] 纯协议与后台 Gateway WS 客户端层（不依赖 app/ui）
    mod.rs                                   [增] 模块导出与公开契约（OpenClawClient / OpenClawCommand / OpenClawEvent）
    protocol.rs                              [增] WS 帧信封、connect v4 握手、RPC 请求/响应强类型定义
    events.rs                                [增] 服务端推送事件解析（chat / agent / session.message / sessions.changed
                                                  / cron / task / exec.approval / question / heartbeat）
    attachments.rs                           [增] 附件 MIME 检测、大小校验、base64 编码与超限降级计算
    client.rs                                [增] 常驻后台 WS 状态机：握手、心跳、指数退避重连、pending RPC 匹配、
                                                  订阅自动恢复（sessions.subscribe + agents/models/commands 预热）
    probe.rs                                 [增] 一次性短连接探测（供设置页 Test Connection 使用，不干扰主连接）
    tests.rs                                 [增] 协议解析、事件归一化、附件分流、Mock WS 握手/重连单测

  app/
    effects.rs                               [改] 新增 OpenClaw 专属 Effect 变体（发消息、中止、命令/会话/任务/定时/审批/提问 RPC、
                                                  打开设置页、触发系统通知、刷新探测）
    state.rs                                 [改] AppState 挂载 openclaw: OpenClawRuntimeState、openclaw_config: OpenClawSettings、
                                                  app_focused: bool、openclaw_alert: Option<OpenClawAlert>
    state/
      openclaw.rs                            [增] OpenClawRuntimeState（连接状态/诊断分类、版本、policy、agents、models、
                                                  动态 slash 命令缓存、cron 列表、tasks 列表、未读会话计数、活动摘要）
      lx.rs                                  [改] Lx 挂载 openclaw: LxOpenClawState（选中 agent、发送策略 Steer/Queue/Interrupt、
                                                  本地可撤回排队列表、排队列表展开态、OpenClaw 任务面板状态、消息 ID/seq 映射）
      lx/openclaw.rs                         [增] LxOpenClawState、OpenClawSendMode、QueuedOpenClawMessage、
                                                  OpenClawTaskPanel（3 标签 Tasks/Schedule/Agents + 作用域开关）、
                                                  OpenClawAgentPicker、OpenClawAlert（应用内友好提醒横幅/跳转动作）
      lx/slash.rs                            [改] 新增 Automation 命令集合与动态命令条目 SlashEntry::OpenClawDynamic、
                                                  新增 SlashPanel::OpenClawAgent / OpenClawTask / OpenClawQueue
    update/
      pane.rs                                [改] set_lx_entry 扩展为同时隔离 Native / Automation / AiWeb 跨模式会话；
                                                  新增 set_openclaw_agent、Automation 模式 Tab 切换发送策略、↑/Alt+↑ 排队拉回
      chat/
        mod.rs                               [改] try_send 分流 LxEntry::Automation → openclaw::try_send_openclaw
        openclaw.rs                          [增] Automation 发送、流式 delta/thinking/tool/plan 投影、历史加载、
                                                  会话 CRUD、Rewind/Fork/Compact/Reset、审批/提问回投、排队管理
        openclaw_tasks.rs                    [增] 3 标签 /tasks 面板与全局 cron/消息通知路由（焦点感知 + 一键跳转）
        openclaw/tests.rs                    [增] Automation 状态机、CRUD、排队撤回、通知路由、命令分派单测
        slash.rs                             [改] Automation 模式 `/` 补全合并动态命令、新命令分派（/agent /reset /tasks /cron /stop）、
                                                  未知命令在 Automation 模式透传不拦截

  event/
    mod.rs                                   [改] AppEvent 增加 OpenClaw(OpenClawEvent)；run_loop 持有 OpenClawBridge；
                                                  跟踪终端 FocusGained/FocusLost 更新 state.app_focused
    standalone.rs                            [改] 独立 lx 窗口同步接入 OpenClawBridge、OSC 标题 `lx-automation:<agent>`
    inventory.rs                             [改] 消费 SettingsEvent::OpenClawChanged 热更新连接
    config_reload/mod.rs                     [改] ConfigPaths 增加 openclaw.json 指纹监听与热重载
    chat/
      mod.rs                                 [改] pump_chat_streams 识别 is_openclaw_effect 分流至 event::chat::openclaw
      openclaw.rs                            [增] OpenClawBridge：桥接 Effect → OpenClawClient RPC、回投 OpenClawEvent、
                                                  焦点判断后调用 platform::notify::send_desktop_notification
    mouse/press/lx.rs                        [改] 欢迎页 OpenClaw Agent 二级条点击、引导区快捷按钮点击、
                                                  状态栏心跳指示器点击打开 /tasks、输入框发送模式标签点击、
                                                  排队条点击展开、顶部提醒横幅点击一键跳转会话

  ui/
    text.rs                                  [改] 全部 OpenClaw 英文用户文案（欢迎引导、离线/未配置诊断提示、
                                                  发送策略标签、/tasks 三标签文案、通知横幅与按钮文案）
    style/lx.rs                              [改] OpenClaw Agent 标签配色、连接状态指示点样式、提醒横幅样式
    main_content/lx.rs                       [改] Automation 欢迎页布局（Agent 二级条 + 连接状态/新手引导卡）、
                                                  顶部提醒横幅布局、3 标签 OpenClaw 任务面板渲染入口
    main_content/lx/
      brand.rs                               [改] 新增 place_openclaw_agents / draw_openclaw_agents 与未配置/离线友好引导卡
      input.rs                               [改] 运行中右下边框显示 Steer/Queue/Interrupt 标签、排队条预览与展开列表
      status.rs                              [改] Automation 底栏显示 `Agent · Model · Context` + 可点击心跳/活动指示器
      openclaw_tasks.rs                      [增] 3 标签任务面板（Tasks / Schedule / Agents）与全局提醒横幅绘制
      openclaw_tasks/tests.rs                [增] 欢迎页引导、Agent 切换条、状态栏指示器、3 标签面板渲染单测

  settings/
    service.rs                               [改] SettingsEvent 增加 OpenClawChanged(OpenClawSettings)
    service/page.rs                          [改] 登记 /settings_openclaw.js
    service/handlers.rs                      [改] 注册 /api/openclaw* 路由转发至 service::openclaw::route
    service/openclaw.rs                      [增] GET/PUT /api/openclaw、POST /api/openclaw/detect、POST /api/openclaw/test
    service/openclaw/tests.rs                [增] OpenClaw 设置页 API 与热重载事件测试

assets/
  web.html                                   [改] 侧栏新增 OpenClaw 按钮与 #view-openclaw 面板，引入 /settings_openclaw.js
  settings.js                                [改] TAB_KEYS 增加 'openclaw'，showTab 懒加载 loadOpenClaw()
  settings_openclaw.js                       [增] OpenClaw 设置表单、Auto-detect、Test Connection、只读状态看板、
                                                  未配置/离线分步引导与 actionBars.openclaw 注册

tests/
  web_assets.rs                              [改] 校验新增的 /settings_openclaw.js 与 #view-openclaw DOM ID 契约
```

---

## 3. 核心设计详解与关键代码

### 3.1 配置模型与一键本机探测（`src/config/openclaw.rs`）

#### 关键点
1. 独立保存至 `~/.lx-t/config/openclaw.json`（开发环境 `~/.lx-t-dev/config/openclaw.json`），文件权限收紧至 `0o600`（含 Gateway Auth Token），原子写盘（`platform::write_file_atomic`）。
2. 首版支持单个本机 OpenClaw 实例，但结构预留 `version: 1` 以便未来平滑扩展多实例。
3. **零配置开箱体验（Soft Auto-detect）**：当 `~/.lx-t[-dev]/config/openclaw.json` 尚不存在时，默认 `enabled = false` 还是自动探测？
   - `default()` 给出 `gateway_url = "ws://127.0.0.1:18789"`、`enabled = true`、`desktop_notifications = true`、`in_app_alerts = true`、`token = None`；
   - 运行时若 `token` 为空，提供只读探测函数 `detect_local_openclaw()` 从 `~/.openclaw/openclaw.json` 读取 `gateway.port`、`gateway.auth.mode`、`gateway.auth.token`、`agents.defaults.systemAgent.agentId` 与 `agents.entries`；
   - **首次切到 Automation 模式但尚未在设置页保存过配置时**：
     - 如果检测到本机存在 `~/.openclaw/openclaw.json` 且网关可连通，可直接用探测到的本机参数自动连接，并在状态里标记 `config_source = AutoDetected`；
     - 如果未安装 OpenClaw 或 Gateway 未启动，进入**友好引导态**（明确给出原因、一键打开设置页、一键重新检测、以及终端启动命令提示 `openclaw gateway start`）。
4. **脱敏原则**：日志中绝不打印完整 `token`；设置页 `GET /api/openclaw` 返回 `has_token: bool` + `token_preview`（仅展示首尾 4 字符）或供输入框编辑的掩码态，避免意外泄露到日志。

#### 关键代码

```rust
// src/config/openclaw.rs

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

pub const DEFAULT_GATEWAY_URL: &str = "ws://127.0.0.1:18789";

/// lx-tui 连接本机 OpenClaw Gateway 的独立配置（~/.lx-t[-dev]/config/openclaw.json）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawSettings {
    /// 是否启用 Automation 模式的 OpenClaw 后台连接。
    pub enabled: bool,
    /// OpenClaw Gateway WebSocket 地址（默认 ws://127.0.0.1:18789）。
    pub gateway_url: String,
    /// Gateway 共享认证令牌（gateway.auth.mode = "token"）；空串时可回退本机自动探测。
    pub auth_token: String,
    /// 默认对话 Agent ID（空串则使用 OpenClaw 默认主 Agent，通常为 "main"）。
    pub default_agent: String,
    /// 应用失焦时是否发送系统级桌面通知（用于 cron 提醒与后台消息）。
    pub desktop_notifications: bool,
    /// 应用聚焦时是否在顶部展示跨会话提醒横幅并支持一键跳转。
    pub in_app_alerts: bool,
    /// 启动 lx-tui 后是否在后台保持常驻连接（关闭则仅在打开 Automation 页时连接）。
    pub background_connect: bool,
}

impl Default for OpenClawSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gateway_url: DEFAULT_GATEWAY_URL.to_string(),
            auth_token: String::new(),
            default_agent: String::new(),
            desktop_notifications: true,
            in_app_alerts: true,
            background_connect: true,
        }
    }
}

/// 从本机 `~/.openclaw/openclaw.json` 只读探测的结果（绝不反向写回）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalOpenClawDetection {
    pub config_path: PathBuf,
    pub installed: bool,
    pub gateway_url: String,
    pub auth_mode: Option<String>,
    pub auth_token: Option<String>,
    pub default_agent: Option<String>,
    pub configured_agents: Vec<String>,
}

/// 校验配置合法性（只允许 ws:// 或 wss://，首版提示仅推荐本机 loopback）。
pub fn validate(settings: &OpenClawSettings) -> Result<(), String> {
    let url = settings.gateway_url.trim();
    if !(url.starts_with("ws://") || url.starts_with("wss://")) {
        return Err("gateway_url must start with ws:// or wss://".into());
    }
    if url.len() <= 5 {
        return Err("gateway_url is missing host and port".into());
    }
    Ok(())
}

/// 只读解析本机 `~/.openclaw/openclaw.json`，提取端口、Token 与 Agent 列表。
pub fn detect_local_openclaw() -> Option<LocalOpenClawDetection> {
    let home = crate::platform::home_dir()?;
    let path = home.join(".openclaw").join("openclaw.json");
    let raw = std::fs::read_to_string(&path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;

    let port = json
        .pointer("/gateway/port")
        .and_then(|v| v.as_u64())
        .unwrap_or(18789);
    let auth_mode = json
        .pointer("/gateway/auth/mode")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let auth_token = json
        .pointer("/gateway/auth/token")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let default_agent = json
        .pointer("/agents/defaults/systemAgent/agentId")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let configured_agents = json
        .pointer("/agents/entries")
        .and_then(|v| v.as_object())
        .map(|map| map.keys().cloned().collect())
        .unwrap_or_default();

    Some(LocalOpenClawDetection {
        config_path: path,
        installed: true,
        gateway_url: format!("ws://127.0.0.1:{port}"),
        auth_mode,
        auth_token,
        default_agent,
        configured_agents,
    })
}
```

---

### 3.2 Gateway WebSocket RPC v4 协议与常驻客户端（`src/openclaw/`）

#### 关键点
1. **握手时序**（严格对齐 `OpenClaw 2026.9.3` `message-handler-*.mjs`）：
   - 建立 WS 连接至 `gateway_url`（不发送 `Origin` 头，确保命中 `shouldSkipLocalBackendSelfPairing`）；
   - 等待首帧 `{"type":"event","event":"connect.challenge","payload":{"nonce":"...","ts":...}}`（5s 超时）；
   - 发送 `connect` 请求：
     - `minProtocol: 4, maxProtocol: 4`
     - `client: { id: "gateway-client", displayName: "lx-tui", version: env!("CARGO_PKG_VERSION"), platform: std::env::consts::OS, mode: "backend" }`
     - `role: "operator"`
     - `scopes: ["operator.admin", "operator.read", "operator.write", "operator.approvals", "operator.questions"]`
     - `caps: ["chat-only-assistant-text"]`（**关键**：让服务端跳过 `agent` 事件里的文本重复帧，正文严格只走 `chat` 事件，避免思考/正文重复拼接！）
     - `auth: { token: "<resolved_token>" }`
   - 收到 `hello-ok` 后，解析并缓存：
     - `server.version`、`policy.maxPayload`、`policy.tickIntervalMs`、`policy.attachments.{maxBytes, maxImageBytes}`、`features.methods`、`auth.scopes`。
2. **连接就绪后的自动预热（Bootstrap Pipeline）**：
   - 先注册事件回调，再并发发起：
     1. `sessions.subscribe { limit: 60, includeDerivedTitles: true, includeLastMessage: true }`（开启 `sessions.changed` + `session.message` 全局事件并拿首屏会话快照）
     2. `agents.list {}`（拉取全部 Agent，如 `main / Lily / Lucy / Amy`）
     3. `models.list { view: "configured" }`（拉取可用模型目录供 `/model` 使用）
     4. `commands.list { agentId: active_agent, scope: "text", includeArgs: true }`（拉取内置 + Skill + Plugin 斜杠命令）
     5. `tasks.list { limit: 100 }` + `cron.list {}`（初始化底部心跳指示器：活跃任务数 + 下次定时提醒倒计时）
3. **断线重连与状态分类（支撑友好引导）**：
   - 精确区分失败原因枚举 `OpenClawDisconnectReason`：
     - `Disabled`（用户在设置页关闭了 OpenClaw）
     - `NotConfigured`（未填 Token 且本机无 `~/.openclaw/openclaw.json`）
     - `GatewayUnreachable { url, detail }`（TCP 连接被拒，大概率 Gateway 未启动）
     - `AuthFailed { code, message }`（Token 不匹配或权限不足）
     - `ProtocolMismatch { expected }`（Gateway 版本不兼容 v4）
     - `NetworkError { detail }`（中途断开，正在自动指数退避重连：1s → 2s → 4s → 8s → 15s 封顶）
   - 重连成功后自动重跑 Bootstrap Pipeline，若当前窗格打开了某个 OpenClaw 会话，自动发一次 `chat.history`（恢复 `inFlightRun` 和漏掉的增量消息）。
4. **心跳保活**：按 `hello-ok.policy.tickIntervalMs`（默认 30s）监控服务端 `tick` 帧与 WebSocket Ping/Pong，超时 2.5 倍判定僵死并主动重连。

#### 关键代码

```rust
// src/openclaw/protocol.rs

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 4;

/// Gateway WS 下行/上行统一帧信封。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum WireFrame {
    #[serde(rename = "req")]
    Request {
        id: String,
        method: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        params: Option<Value>,
    },
    #[serde(rename = "res")]
    Response {
        id: String,
        ok: bool,
        #[serde(default)]
        payload: Option<Value>,
        #[serde(default)]
        error: Option<RpcError>,
    },
    #[serde(rename = "event")]
    Event {
        event: String,
        #[serde(default)]
        payload: Option<Value>,
        #[serde(default)]
        seq: Option<u64>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Option<Value>,
    #[serde(default)]
    pub retryable: Option<bool>,
}

/// 握手后缓存的附件与传输策略（来自 hello-ok.policy）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayPolicy {
    pub max_payload_bytes: usize,
    pub tick_interval_ms: u64,
    pub max_attachment_bytes: usize,
    pub max_image_bytes: usize,
}

impl Default for GatewayPolicy {
    fn default() -> Self {
        Self {
            max_payload_bytes: 26_214_400,
            tick_interval_ms: 30_000,
            max_attachment_bytes: 19_464_192,
            max_image_bytes: 6_291_456,
        }
    }
}

/// 构造本地 loopback 免配对、全权限的 connect 握手帧。
pub fn build_connect_request(id: String, token: &str) -> WireFrame {
    let params = serde_json::json!({
        "minProtocol": PROTOCOL_VERSION,
        "maxProtocol": PROTOCOL_VERSION,
        "client": {
            "id": "gateway-client",
            "displayName": "lx-tui",
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "mode": "backend"
        },
        "role": "operator",
        "scopes": [
            "operator.admin",
            "operator.read",
            "operator.write",
            "operator.approvals",
            "operator.questions"
        ],
        "caps": ["chat-only-assistant-text"],
        "commands": [],
        "permissions": {},
        "auth": { "token": token },
        "locale": "en-US",
        "userAgent": format!("lx-tui/{}", env!("CARGO_PKG_VERSION"))
    });
    WireFrame::Request {
        id,
        method: "connect".to_string(),
        params: Some(params),
    }
}
```

```rust
// src/openclaw/events.rs

/// 归一化后的 OpenClaw 领域事件（由 WS 后台任务回投至主事件循环 AppEvent::OpenClaw）。
#[derive(Debug, Clone)]
pub enum OpenClawEvent {
    ConnectionChanged {
        status: OpenClawConnStatus,
        server_version: Option<String>,
        policy: GatewayPolicy,
    },
    CatalogLoaded {
        agents: Vec<OpenClawAgentInfo>,
        models: Vec<OpenClawModelInfo>,
        commands: Vec<OpenClawCommandInfo>,
        sessions: Vec<OpenClawSessionRow>,
        tasks: Vec<OpenClawTaskRow>,
        cron_jobs: Vec<OpenClawCronJob>,
    },
    CommandsLoaded {
        agent_id: String,
        commands: Vec<OpenClawCommandInfo>,
    },
    /// 流式正文（仅来自 Gateway `chat` 事件，避免与 `agent.assistant` 双重累积）。
    ChatDelta {
        session_key: String,
        run_id: String,
        seq: u64,
        delta_text: String,
        replace: bool,
        phase_status: Option<String>,
    },
    ChatTerminal {
        session_key: String,
        run_id: String,
        outcome: ChatTerminalOutcome, // Final / Aborted / Error { message, kind }
        usage: Option<OpenClawUsage>,
    },
    /// 思考增量（来自 `agent` stream = "thinking"）。
    ThinkingDelta {
        session_key: String,
        run_id: String,
        delta: String,
        snapshot: Option<String>,
    },
    /// 工具调用过程（来自 `agent` stream = "tool"）。
    ToolEvent {
        session_key: String,
        run_id: String,
        call_id: String,
        name: String,
        phase: ToolPhase, // Start / Update / Result / Error
        args: Option<serde_json::Value>,
        result_text: Option<String>,
        is_error: bool,
        duration_ms: Option<u64>,
    },
    /// Plan 步骤更新（来自 `agent` stream = "plan"）。
    PlanUpdated {
        session_key: String,
        run_id: String,
        explanation: Option<String>,
        steps: Vec<(String, String)>, // (step, status)
    },
    /// 会话索引变更（来自 `sessions.changed`）。
    SessionChanged {
        session_key: String,
        reason: Option<String>,
        row: Option<OpenClawSessionRow>,
        deleted: bool,
    },
    /// 任意会话收到新持久化消息（来自 `session.message`）。
    SessionMessage {
        session_key: String,
        agent_id: Option<String>,
        role: String,
        preview_text: String,
        message_id: Option<String>,
        sender_is_owner: bool,
    },
    /// 定时任务触发与完成（来自全局 `cron` 广播，含提醒文案 summary）。
    CronEvent {
        job_id: String,
        action: String, // "started" | "finished"
        status: Option<String>,
        summary: Option<String>,
        job_name: Option<String>,
        session_key: Option<String>,
        next_run_at_ms: Option<i64>,
    },
    /// 后台任务实时增删改（来自全局 `task` 广播）。
    TaskEvent {
        action: String, // "upserted" | "deleted" | "restored"
        task: Option<OpenClawTaskRow>,
        task_id: Option<String>,
    },
    /// 敏感命令执行审批请求（来自 `exec.approval.requested`）。
    ApprovalRequested(OpenClawApprovalRequest),
    ApprovalResolved { id: String },
    /// Agent 交互式提问（来自 `question.requested`）。
    QuestionRequested(OpenClawQuestionRequest),
    QuestionResolved { id: String },
    /// 显式 RPC 响应回投（/resume 列表、历史加载、创建/重命名/删除/rewind/fork/compact/reset）。
    RpcResult(OpenClawRpcResult),
}
```

---

### 3.3 会话 ID 映射与全量 CRUD + Rewind / Fork（`src/app/update/chat/openclaw.rs`）

#### 关键点
1. **命名空间隔离**：
   - OpenClaw 会话在 `LxChat.session_id` 中统一带前缀 `OPENCLAW_SESSION_PREFIX = "openclaw:"`，完整格式为 `openclaw:<sessionKey>`（例如 `openclaw:agent:lily:main` 或 `openclaw:agent:lily:dashboard:abc123`）。
   - `is_openclaw_session(id)` 与 `openclaw_session_key(id)` 严格区分 Native / AiWeb / OpenClaw 三套会话，保证 `is_openclaw_effect` 精准拦截全部 OpenClaw 效应，绝不触碰 SQLite。
   - **重要不变量**：在 `set_lx_entry` 中，只要在 `Native`、`Automation`、`AiWeb` 之间切换（不仅是 `crossing_ai_web`），均先停止当前流、清空旧模式会话视图、重置 rewind/compact/slash/approval/ask 状态，再刷新底部状态行与 OSC 0 标题（`lx-automation:<agent>`）。
2. **会话 CRUD 精确映射**：
   - **Create (`/new`)**：调用 `sessions.create { agentId: selected_agent }`，绑定返回的 `key`，清空消息区并刷新 `commands.list`。若用户直接在空白页发送首条消息且当前无 `sessionKey`，先自动调用 `sessions.create` 获取新 `sessionKey` 再调用 `chat.send`（或直接使用 `sessions.create` 的原子首轮能力，失败时保留草稿）。
   - **Read (`/resume` 与分页历史)**：
     - 打开 `/resume` 调 `sessions.list { agentId?: filter, limit: 60, includeDerivedTitles: true, includeLastMessage: true }`，填充 `SlashPanel::History`；条目显示标题、Agent 标签、活跃运行指示点 `●`、未读计数徽标与相对时间；
     - 回车选中后调 `chat.history { sessionKey, agentId, limit: 80, maxBytes: 262144 }`，将返回的 `messages`（含 `text / thinking / toolCall / toolResult / media / compaction / reset` 块）投影为 `Vec<ChatMessageView>`，并保存每条消息的 `__openclaw.id` 与 `seq` 映射表 `message_meta: HashMap<String, OpenClawMsgRef>`（供 `/rewind` 与 `/fork` 定位节点）；
     - 若返回含 `inFlightRun`，立即置 `RequestState::Streaming` 并恢复运行中文本与 Plan，实现多端无缝接力！
   - **Update (`/rename <title>` 或 `/resume` 中 `Shift+Enter`)**：调用 `sessions.patch { key, label: title }`，同步更新当前标题与列表缓存。
   - **Delete (`/resume` 中 `Shift+Enter` → `^D` 确认删除)**：
     - 先判断是否为受保护的 Agent 主会话（`key.ends_with(":main")` 或 `key == "main"`）：若是，弹出明确 Warning Toast：`Main session cannot be deleted; use /reset to clear it`；
     - 否则调用 `sessions.delete { key, deleteTranscript: true }`，成功后从列表移除；若正好删除的是当前打开的会话，自动切回空白新建态。
   - **Reset (`/reset`)**：调用 `sessions.reset { key, agentId }`，成功后重新拉取 `chat.history` 并弹 Toast `Session reset`。
   - **Compact (`/compact [instructions]`)**：不带参数走 `sessions.compact { key }`（或带指令时直接发 `/compact <instructions>` 走 `chat.send`），监听 `session.operation { operation: "compact", phase: "start"|"end" }` 在聊天栏显示 `Compacting...` 动画，完成后重载历史并插入系统 Compact 卡片。
3. **消息 Rewind 与 Fork（补齐消息级修改/删改/分支能力）**：
   - **Rewind (`/rewind` 或空闲空输入双 `Esc`)**：
     - 复用 lx 现有 `RewindPanel` 选中目标用户消息节点，取出缓存的 `entry_id = message_meta[msg_id].entry_id`；
     - 调用 `sessions.rewind { key, agentId, entryId }`（OpenClaw `2026.9.3` 原生 RPC）；
     - 成功后重载 `chat.history`，把被回退的那条用户消息原文自动回填至输入框，用户修改后回车即重新发送！
   - **Fork (`/fork`)**：
     - 复用 lx 现有 `ForkPanel`（首项 `Full session`，其下为历史用户消息列表）；
     - 调用 `sessions.fork { key, agentId, entryId? }`；
     - 成功后直接切换到返回的新 `sessionKey`，加载分叉历史，如选了某条消息节点则同时回填该消息原文到输入框，弹 Toast `Forked into new session`。

---

### 3.4 动态 `/` 斜杠命令与 `@` 提及规则（`src/app/state/lx/slash.rs` & `src/app/update/chat/slash.rs`）

#### 关键点
1. **TUI 原生交互命令（Automation 专属基础集）**：
   - 新增 3 个枚举变体到 `SlashCommand`（或通过 `SlashEntry` 扩展）：
     - `Agent` (`/agent` — 打开 OpenClaw Agent 选择面板)
     - `Reset` (`/reset` — 原地重置当前 OpenClaw 会话)
     - `Tasks` (`/tasks`，别名 `/cron` — 打开 OpenClaw 3 标签任务/定时/Agent 管控面板)
     - `Stop` (`/stop` — 中止当前 OpenClaw 运行)
   - Automation 模式下 `SlashPanel::command_entries_for(LxEntry::Automation, query)` 展示的顺序与构成：
     1. **TUI 交互命令**：`/agent`, `/model`, `/new`, `/resume` (`/session`), `/rename` (`/name`), `/rewind` (`/undo`), `/fork`, `/compact`, `/reset`, `/stop`, `/tasks` (`/cron`), `/exit` (`/quit`)；
     2. **来自 Gateway `commands.list` 的动态命令**（去重掉上面已由 TUI 面板接管的同名项）：包括 OpenClaw 内置指令（`/status`, `/think`, `/fast`, `/verbose`, `/reasoning`, `/help` 等）、全部 **Skills 命令**（右侧徽标 `[skill]`）、全部 **Plugins 命令**（右侧徽标 `[plugin]`）。
   - **选中行为**：
     - 命中 TUI 交互命令 → 直接打开对应 TUI 面板或执行对应 RPC；
     - 命中动态命令且 `accepts_args == true`（且有 `args`）→ 回填 `/<name> ` 到输入框并展示 `argument_hint`（例如 `/think <off|minimal|low|medium|high>`）；
     - 命中动态命令且 `accepts_args == false`（如 `/status`、`/help`）→ 直接经 `chat.send` 发送给 OpenClaw。
   - **未知 `/` 透传**：`try_send_openclaw` 不走 Native 的 `unknown_slash_command` 拦截，任何以 `/` 开头的指令均可直接发给 OpenClaw Gateway 执行。
2. **`@` 与 `!` 行为**：
   - 进入 `LxEntry::Automation` 时自动 `exit_shell_mode()`，且禁止 `!` 进入本地 Shell 模式（确保 `!` 不会拦截用户输入）；
   - `@` 面板在 Automation 模式下仅开放 `[MentionTab::Files, MentionTab::RefDir]`（屏蔽 lx 本地的 `Skills` / `Mcp` / `Subagents`，因为 OpenClaw 的技能与工具由 Gateway 管理）。

#### 关键代码

```rust
// src/app/state/lx/slash.rs (新增动态命令承载结构)

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenClawCommandSource {
    Native,
    Skill,
    Plugin,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawDynamicCommand {
    /// 规范命令名（不含前导 `/`），如 "status"、"think"、"daily-report"。
    pub name: String,
    pub aliases: Vec<String>,
    pub description: String,
    pub source: OpenClawCommandSource,
    pub accepts_args: bool,
    pub argument_hint: Option<String>,
}

/// 扩展 SlashEntry，支持 OpenClaw 动态发现的命令。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashEntry {
    Command(SlashCommand),
    Detail(DetailCommand),
    OpenClawDynamic(OpenClawDynamicCommand),
}
```

---

### 3.5 多模态附件打包与超限降级（`src/openclaw/attachments.rs`）

#### 关键点
1. **输入来源统一**：
   - 剪贴板贴图（`Ctrl/Cmd+V` 截图）→ 复用现有图片归档产生 `@[refer-image](path)`；
   - 拖拽/粘贴本地路径（图片/视频/音频/PDF/文本/代码/压缩包）→ `handle_lx_paste` 产生 `@[refer-image]` / `@[refer-file]` / `@[refer-folder]`；
   - `@` 提及选择文件或目录 → `@rel/path` 或 `@[refer-folder](path)`。
2. **发送前分流（基于 `GatewayPolicy`）**：
   - 解析草稿中的所有文件/图片/文件夹引用；
   - **图片**（`image/*`）：
     - 若文件大小 ≤ `policy.max_image_bytes`（默认 6 MiB）：读取字节（可复用 `load_and_process_image_file` 或原始字节，GIF/WEBP 保留原字节）→ base64 → `{ type: "image", mimeType, fileName, content }`；
     - 若超限：自动降级为路径引用文本 `[Attached local file: /abs/path]` + 记录降级列表。
   - **视频 / 音频 / PDF / 文本 / 其他任意文件**：
     - 根据扩展名 + 文件头魔数推断准确 `mimeType`（如 `video/mp4`、`video/quicktime`、`audio/mpeg`、`audio/wav`、`application/pdf`、`text/plain`、`application/octet-stream`）；
     - 若文件大小 ≤ `policy.max_attachment_bytes`（默认 ~18.5 MiB）：读取原字节 → base64 → `{ type: "file", mimeType, fileName, content }`；
     - 同时校验单次请求全部附件 base64 总字节 ≤ `policy.max_payload_bytes - 512 KiB`（预留帧头与正文空间）；超预算的后续文件顺延降级为本机路径引用；
   - **文件夹**：一律作为路径引用文本 `[Referenced local folder: /abs/path]` 附带在消息里（不打包上传）；
   - 若本轮发生任何降级，立即在当前窗格弹出一条简洁的 Warning Toast（例如 `2 large files sent as local path references`），不中断发送。
3. **助手返回媒体渲染**：
   - `chat.history` / `session.message` 中的 `{ type: "image"|"audio"|"video", url }` 映射为 `ChatMessageView.attachments`（`source_path` 指向可打开的本地/Gateway URL），复用 lx 现有 `AssistantRefLine` 渲染并支持 `Ctrl/Cmd+点击` 打开。

#### 关键代码

```rust
// src/openclaw/attachments.rs

use base64::Engine;
use serde::Serialize;
use std::path::Path;
use crate::openclaw::protocol::GatewayPolicy;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RpcChatAttachment {
    #[serde(rename = "type")]
    pub kind: String, // "image" | "file"
    pub mime_type: String,
    pub file_name: String,
    pub content: String, // 纯 base64（无 data: 前缀）
}

#[derive(Debug, Clone)]
pub struct PreparedOpenClawMessage {
    pub message: String,
    pub attachments: Vec<RpcChatAttachment>,
    /// 超限或文件夹降级为路径引用的文件名列表（用于弹 Warning Toast）。
    pub degraded_paths: Vec<String>,
}

/// 根据文件扩展名与魔数推导常见多模态 MIME 类型。
pub fn detect_mime(path: &Path, head: &[u8]) -> &'static str {
    if head.starts_with(&[0x89, b'P', b'N', b'G']) { return "image/png"; }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) { return "image/jpeg"; }
    if head.starts_with(b"GIF8") { return "image/gif"; }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" { return "image/webp"; }
    if head.starts_with(b"%PDF-") { return "application/pdf"; }
    match path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("ogg") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("md") => "text/markdown",
        Some("csv") => "text/csv",
        Some("txt" | "rs" | "ts" | "js" | "py" | "toml" | "yaml" | "yml") => "text/plain",
        _ => "application/octet-stream",
    }
}

/// 在后台线程打包附件：限额内 base64 直传，超限/文件夹降级为绝对路径引用。
pub fn pack_attachments(
    mut message: String,
    paths: &[std::path::PathBuf],
    policy: &GatewayPolicy,
) -> PreparedOpenClawMessage {
    let mut attachments = Vec::new();
    let mut degraded_paths = Vec::new();
    // 预留 512 KiB 给 JSON 信封和消息正文，防止触碰 WS 25 MiB 硬上限。
    let mut remaining_wire_budget = policy.max_payload_bytes.saturating_sub(512 * 1024);

    for path in paths {
        let Ok(meta) = std::fs::metadata(path) else {
            degraded_paths.push(path.display().to_string());
            continue;
        };
        if meta.is_dir() {
            message.push_str(&format!("\n[Referenced local folder: {}]", path.display()));
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            degraded_paths.push(path.display().to_string());
            continue;
        };
        let mime = detect_mime(path, &bytes[..bytes.len().min(16)]);
        let is_image = mime.starts_with("image/");
        let limit = if is_image {
            policy.max_image_bytes
        } else {
            policy.max_attachment_bytes
        };
        let encoded_len = bytes.len().div_ceil(3) * 4;
        if bytes.len() > limit || encoded_len > remaining_wire_budget {
            message.push_str(&format!("\n[Referenced local file: {}]", path.display()));
            degraded_paths.push(path.display().to_string());
            continue;
        }
        remaining_wire_budget = remaining_wire_budget.saturating_sub(encoded_len);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("attachment")
            .to_string();
        attachments.push(RpcChatAttachment {
            kind: if is_image { "image".into() } else { "file".into() },
            mime_type: mime.to_string(),
            file_name,
            content: base64::engine::general_purpose::STANDARD.encode(&bytes),
        });
    }

    PreparedOpenClawMessage {
        message,
        attachments,
        degraded_paths,
    }
}
```

---

### 3.6 运行中发送策略（Steer / Queue / Interrupt）与 Codex 风格排队拉回重编

#### 关键点
1. **三档模式枚举**：
   ```rust
   #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
   pub enum OpenClawSendMode {
       #[default]
       Steer,      // 运行中原子插话（chat.send queueMode: "steer"）
       Queue,      // 客户端排队，当前轮次结束后 FIFO 发送（支持随时拉回重编！）
       Interrupt,  // 立即打断当前运行并改做新指令（chat.send queueMode: "interrupt"）
   }
   ```
2. **动态 UI 露出（零多余噪音）**：
   - 空闲态：输入框底边框不绘制模式标签，`Enter` 正常发送；
   - 运行态（`pane.lx.chat.request.is_busy()`）：输入框右下边框（复用 `input.rs` 原 `Shell mode` / `N queued` 槽位）显示可点击标签：
     - `─Steer [Tab]─` / `─Queue [Tab]─` / `─Interrupt [Tab]─`（若有排队项则显示 `─Queue (2) [Tab]─`）；
   - 按 `Tab`（无补全弹窗时）或鼠标点击该标签，按 `Steer → Queue → Interrupt → Steer` 循环切换。
3. **客户端待发队列 + Codex 风格拉回重编 + 列表查看**：
   - 选择 `Queue` 发送时，消息推入 `pane.lx.openclaw.queued: VecDeque<QueuedOpenClawMessage>`，**暂不发往 Gateway**，直到当前轮次收到 `ChatTerminal` 后自动 FIFO 取出首项发送（若本轮是 `Aborted` 或 `Error`，暂停自动出队并保留队列由用户决定）；
   - **快捷拉回编辑**：
     - 当 `queued` 非空时，按 **`Alt+↑`**（任意时刻）或在**输入框为空且无弹窗时按 `↑`**，从队尾弹出最近一条排队消息，将其原始草稿直接放回输入框（光标置末尾），用户修改完再按 `Enter` 重新入队或发送；
   - **排队列表预览与展开**：
     - 输入框上方复用 `steer_strip.rs` 同款区域显示待发队列条（最多 3 行预览，标注 `[queue #1]` / `[steer]` + 提示 `↑ edit · click list`）；
     - 点击排队条展开轻量浮层列表（`SlashPanel::OpenClawQueue`），可用 `↑/↓` 选中任意一条按 `Enter` 拉回输入框重编、按 `Delete`/`Backspace` 取消该排队项、按 `Esc` 关闭列表。

---

### 3.7 执行过程可见性、审批/提问接入与 3 标签 `/tasks` 面板 + 心跳指示器

#### 关键点
1. **主对话过程渲染（完全复用 lx 既有组件）**：
   - `OpenClawEvent::ThinkingDelta` → 写入当前 assistant 消息的 `PartKind::Reasoning` 步骤（自动显示可折叠 `Thinking` 块与耗时）；
   - `OpenClawEvent::ToolEvent` → 按 `call_id` 创建/更新 `ToolCallView`（`Running` / `Completed` / `Failed`，显示工具名、参数摘要、可折叠输出树）；
   - `OpenClawEvent::PlanUpdated` → 同步至 `LxChat.plan: Option<PlanSnapshotView>`，聊天栏 `chat_bar.rs` 自动显示当前 `in_progress` 步骤；
   - `OpenClawEvent::ChatDelta { phase_status }` → 驱动 `chat_bar.rs` 的阶段文案（`Preparing workspace...` / `Starting model...` / `Thinking...` / `Running tools...` / `Working...`）。
2. **阻塞式交互接入（审批 & 提问）**：
   - `OpenClawEvent::ApprovalRequested` → 转换为 lx 现有的 `ApprovalState` 入队 `pane.lx.approvals`（附带 `openclaw_approval_id`），用户选 Allow/Deny 后发 `Effect::ResolveOpenClawApproval { id, decision }` → `exec.approval.resolve`；
   - `OpenClawEvent::QuestionRequested` → 转换为 lx 现有的 `AskState` 打开 `pane.lx.ask`（附带 `openclaw_question_id`），用户提交答案后发 `Effect::ResolveOpenClawQuestion { id, answers }` → `question.resolve`。
3. **底部状态栏可点击“心跳/活动指示器”**：
   - 在 `src/ui/main_content/lx/status.rs` 中，Automation 模式下状态栏左段显示 `Agent · Model · Context`，右侧常驻一块可点击指示器（命中矩形存于 `StatusLayout.openclaw_indicator`）：
     - 在线且有活动：`● 2 running · cron 8m`（绿点 `Indexed 42`）
     - 在线空闲有定时任务：`● OpenClaw · cron 8m`
     - 在线空闲无定时：`● OpenClaw`
     - 重连中：`◐ Reconnecting...`（黄）
     - 未配置/离线：`○ OpenClaw offline`（红/灰，点击打开诊断/设置引导）
   - 鼠标左键点击指示器直接打开 **3 标签 `/tasks` 面板**（离线时打开引导/设置跳转）。
4. **3 标签 OpenClaw 任务管控面板（`src/ui/main_content/lx/openclaw_tasks.rs`）**：
   - 触发方式：点击底栏活动指示器，或输入 `/tasks` / `/cron`；
   - 顶部标签：`[Tasks (N)]  [Schedule (M)]  [Agents (K)]`（`Tab` / `←` / `→` 或鼠标点击切换），右上角作用域切换胶囊：`[Current: lily]` ↔ `[All OpenClaw]`（按 `a` 或点击切换）；
   - **`Tasks` 标签**：
     - 展示运行中任务（绿实心 `●` + 耗时 + 最后工具/进度摘要）与近期已完成/失败记录（`○` / `✕`）；
     - 快捷键与按钮：`Enter` 跳转到对应会话、`c` 取消运行中任务（`tasks.cancel`）、`r` 重试失败任务（`tasks.retry`）、`d` 清除记录（`tasks.dismiss`）。
   - **`Schedule` 标签**：
     - 展示全部定时提醒与 Cron 任务（名称、计划表达式、倒计时 `in 8m`、状态启用/暂停、上次执行摘要与成功/失败状态）；
     - 快捷键与按钮：`Enter` 立即触发一次（`cron.run`）、`Space` 暂停/恢复（`cron.update`）、`d` 行内二次确认删除（`cron.remove`）、`h` 展开最近执行历史（`cron.runs`）。
   - **`Agents` 标签**：
     - 展示 OpenClaw 全部 Agent 与活跃派生子 Agent 会话（实时状态 `Working / Idle`、当前活跃 run 数、当前模型）；
     - 快捷键与按钮：`Enter` 切换到该 Agent / 会话、`c` 中止活跃运行（`chat.abort`）。

---

### 3.8 焦点感知的跨界面提醒通知（定时提醒 & 后台消息）

#### 关键点
1. **终端焦点追踪**：
   - `crossterm` 已启用终端焦点事件（检查 `EnableFocusChange`，若独立窗口/主循环未开启则在 `tui/` 补上并在退出时对称关闭）；
   - `Event::FocusGained` → `state.app_focused = true`；`Event::FocusLost` → `state.app_focused = false`（启动默认为 `true`）。
2. **触发源**：
   - `OpenClawEvent::CronEvent { action: "finished", summary: Some(text), session_key, job_name, .. }`（例如“喝水提醒”触发）；
   - `OpenClawEvent::SessionMessage { role: "assistant", session_key, preview_text, .. }` 且该 `session_key` 不是当前聚焦窗格正在看的会话。
3. **焦点感知分流矩阵**：

| 用户当前状态 | 提醒展示方式 | 快捷交互 |
| --- | --- | --- |
| **软件在焦** + 正停在该会话内 | 直接把消息同步进聊天流（不重复弹打扰横幅） | 原地阅读/回复 |
| **软件在焦** + 在别的会话 / Native / Web / 其他终端窗格 | **不弹系统通知**；在窗口顶部渲染高可读性的**应用内提醒横幅（`OpenClawAlert`）**：显示 `◆ OpenClaw · <任务名/Agent>` + 提醒正文（最多 2 行，完整展示“喝水时间到了”等内容）+ 胶囊按钮 `[ ↵ Open ]` / `[ × Dismiss ]`，默认保留 12 秒（hover 暂停倒计时） | 点击 `[ ↵ Open ]`（或按快捷键）自动定位/切到 Automation 窗格并加载目标 `session_key`；若当前处于多窗格工作区无独立 lx 窗格，自动提示或把目标会话 ID 复制并高亮 |
| **软件失焦**（用户在 Chrome / IDE / 其他桌面 App） | 调用 `platform::notify::send_desktop_notification(title, body)` 发 **macOS 原生桌面通知**；同时保留会话未读标记，切回软件时仍可在顶部/未读列表看到 | 回到 `lx` 点击即可直达会话 |

#### 关键代码

```rust
// src/platform/notify.rs

/// 发送 OS 原生桌面通知（仅在应用失焦且用户开启开关时由后台任务异步调用，绝不阻塞事件循环）。
pub fn send_desktop_notification(title: &str, body: &str) {
    #[cfg(target_os = "macos")]
    {
        // 使用 AppleScript 参数传递（argv），避免任何字符串转义/命令注入风险。
        let script = r#"on run argv
            display notification (item 2 of argv) with title (item 1 of argv)
        end run"#;
        let _ = std::process::Command::new("osascript")
            .arg("-e")
            .arg(script)
            .arg("--")
            .arg(title)
            .arg(body)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = std::process::Command::new("notify-send")
            .arg("--")
            .arg(title)
            .arg(body)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = (title, body);
    }
}
```

---

### 3.9 友好引导体系（未配置 / 未启动 / 连不上 / 鉴权失败）

#### 关键点
用户明确强调：**不要只报冷冰冰的连接失败错误**。因此我们在 **TUI Automation 欢迎页** 与 **浏览器设置页** 同时提供分场景引导卡片：

| 诊断状态 | TUI Automation 欢迎页展示（纯英文文案，放在 `src/ui/text.rs`） | 可点击快捷动作 |
| --- | --- | --- |
| `Disabled` | `OpenClaw integration is disabled` + `Enable it in Settings → OpenClaw to use Automation mode.` | `[ Open Settings ]` |
| `NotConfigured` | `OpenClaw is not configured yet` + 3 步指引：`1. Install/start OpenClaw locally` → `2. Open Settings → OpenClaw and click Auto-detect` → `3. Save & reconnect` | `[ Auto-detect ]` `[ Open Settings ]` |
| `GatewayUnreachable` | `Cannot reach OpenClaw Gateway (ws://127.0.0.1:18789)` + `Make sure the local gateway is running: openclaw gateway start` | `[ Retry ]` `[ Open Settings ]` |
| `AuthFailed` | `OpenClaw authentication failed` + `Gateway token mismatch. Click Auto-detect in Settings to refresh the token from ~/.openclaw/openclaw.json.` | `[ Auto-detect ]` `[ Open Settings ]` |
| `Connecting / Reconnecting` | `Connecting to OpenClaw Gateway...`（带动态点动画） | `[ Open Settings ]` |
| `Connected` | 正常隐藏引导卡，显示 `main · Lily · Lucy · Amy` Agent 二级切换条与就绪输入框 | 点击任意 Agent 直接开聊 |

---

### 3.10 浏览器设置页 `OpenClaw` 标签页（`assets/web.html` + `assets/settings_openclaw.js` + `src/settings/service/openclaw.rs`）

#### 关键点
1. **HTTP API 契约**（全部挂载在现有本地回环服务下，受 `token_ok` + 写操作 `origin_ok` 保护）：
   - `GET /api/openclaw` → 返回 `{ config, detected, runtime_status }`（`config` 中 `auth_token` 按已有 key 输入框模式返回供密码框显隐；`detected` 返回 `~/.openclaw/openclaw.json` 是否存在与摘要；`runtime_status` 返回当前连接状态）。
   - `PUT /api/openclaw` → 校验 → 原子写入 `~/.lx-t[-dev]/config/openclaw.json` → 投递 `SettingsEvent::OpenClawChanged(config)` 触发 TUI 热重载重连 → 返回 `{ ok: true, config }`。
   - `POST /api/openclaw/detect` → 调用 `config::openclaw::detect_local_openclaw()` 返回本机探测到的 `gateway_url`、`auth_token`、`default_agent`、`configured_agents`（未找到时返回清晰引导 `installed: false, hint: "Run openclaw onboard or install OpenClaw first"`，不返回 500）。
   - `POST /api/openclaw/test` → 接收当前表单草稿 `{ gateway_url, auth_token }`（**无需先保存即可测**），用 `openclaw::probe::test_connection()` 发起短超时（5s）WS 握手 + `agents.list` + `models.list`，返回 `{ ok, version, agents, default_model, error_kind, hint }`。
2. **页面布局与规范**：
   - 严格遵守 `docs/standards/html-assets.md`：无内联 `<style>` / `<script>`、无外部 URL、动态文本一律 `textContent` 防 XSS、全部用户可见文案英文；
   - 接入 `settings.js` 统一的 `actionBars.openclaw`（Save / Reset 脏检查条）；
   - 包含 4 个 `<fieldset>`：
     1. **Connection**：Enable checkbox、Gateway URL 输入框、Auth Token 密码框（带显隐眼睛按钮，复用 `General` 页同款 SVG）、`Auto-detect from ~/.openclaw` 与 `Test Connection` 按钮、分场景状态与故障排查引导条；
     2. **Defaults & Notifications**：Default Agent 下拉框（自动用探测/在线拉取的 Agents 填充，默认 `Auto (OpenClaw default)`）、In-app alert banner 开关、Desktop notification when unfocused 开关、Background keep-alive 开关；
     3. **Live Gateway Overview（只读状态看板）**：展示在线状态点、OpenClaw 版本、已发现 Agents 列表、当前默认模型与附件上传限额。

#### 关键代码

```javascript
// assets/settings_openclaw.js (核心骨架)

let openclawState = null;
let openclawBaseline = null;
let openclawAgentSelect = null;

function openclawValues() {
  return {
    enabled: document.getElementById('openclaw-enabled').checked,
    gateway_url: document.getElementById('openclaw-url').value.trim(),
    auth_token: document.getElementById('openclaw-token').value.trim(),
    default_agent: openclawAgentSelect ? openclawAgentSelect.value() : '',
    in_app_alerts: document.getElementById('openclaw-in-app-alerts').checked,
    desktop_notifications: document.getElementById('openclaw-desktop-notify').checked,
    background_connect: document.getElementById('openclaw-bg-connect').checked
  };
}

async function detectLocalOpenClaw() {
  const hint = document.getElementById('openclaw-guide');
  try {
    const res = await api('/api/openclaw/detect', { method: 'POST' });
    if (!res.installed) {
      hint.textContent = res.hint || 'Local ~/.openclaw/openclaw.json not found. Install and initialize OpenClaw first.';
      showToast('Local OpenClaw config not found', 'error');
      return;
    }
    document.getElementById('openclaw-url').value = res.gateway_url || 'ws://127.0.0.1:18789';
    if (res.auth_token) {
      document.getElementById('openclaw-token').value = res.auth_token;
    }
    rebuildOpenClawAgentSelect(res.configured_agents || [], res.default_agent || '');
    hint.textContent = 'Detected local OpenClaw config. Click Test Connection, then Save.';
    if (typeof refreshActionBars === 'function') { refreshActionBars(); }
    showToast('Detected local OpenClaw settings', 'ok');
  } catch (error) {
    showToast(error.message, 'error');
  }
}

async function testOpenClawConnection() {
  const values = openclawValues();
  const statusEl = document.getElementById('openclaw-test-result');
  statusEl.textContent = 'Testing connection…';
  try {
    const res = await api('/api/openclaw/test', {
      method: 'POST',
      body: JSON.stringify({ gateway_url: values.gateway_url, auth_token: values.auth_token })
    });
    renderOpenClawOverview(res);
    if (res.ok) {
      rebuildOpenClawAgentSelect(res.agents || [], values.default_agent);
      statusEl.textContent = 'Connected · OpenClaw ' + (res.version || 'unknown');
      showToast('OpenClaw connection succeeded', 'ok');
    } else {
      statusEl.textContent = (res.error || 'Connection failed') + (res.hint ? ' — ' + res.hint : '');
      showToast(res.error || 'Connection failed', 'error');
    }
  } catch (error) {
    statusEl.textContent = error.message;
    showToast(error.message, 'error');
  }
}
```

---

## 4. 本机 OpenClaw 测试环境配置计划（仅本地联调，绝不入库）

实测当前本机 `~/.openclaw/openclaw.json` 已存在 `models.providers.google`（`api: "google-generative-ai"`、`baseUrl: "https://generativelanguage.googleapis.com/v1beta"`、`id: "gemini-3.8-flash"`），`agents.defaults.model.primary = "google/gemini-3.8-flash"`。执行联调前：
1. 备份现有 `~/.openclaw/openclaw.json` 及 `~/.openclaw/agents/*/agent/auth-profiles.json`（保留 `.bak`）；
2. 将用户提供的 Google API Key（`<USER_PROVIDED_GEMINI_API_KEY>`，**严禁写入仓库任何代码、配置或文档**）写入本机 OpenClaw Google 原生认证凭据，并核对 `models.providers.google` 与全部 Agent（`main / lily / lucy / amy`）均指向 `google/gemini-3.8-flash`；
3. 重启/重载本机 OpenClaw Gateway，实测 `openclaw agent --agent main -m "ping"` 确认原生 Gemini 3.8 Flash 真实响应正常，再进行 `lx-tui` 全流程端到端联调（聊天、多 Agent、命令发现、CRUD、Rewind/Fork、附件、定时提醒、设置页热重载）。

---

## 5. 风险与应对

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| `chat` 与 `agent.assistant` 双重推送正文导致重复字 | 助手回复每个字出现两次 | `connect` 握手显式声明 `caps: ["chat-only-assistant-text"]`，并且正文状态机只消费 `chat` 事件的 `delta/replace`，忽略 `agent.assistant` 文本。 |
| `sessions.delete` 删除 `main` 主会话被 Gateway 拒绝 | 用户困惑为何删不掉 | 删除前先检测是否为受保护主会话，直接弹窗格 Toast 提示改用 `/reset`；Gateway 返回错误时同样把 `error.message` 映射为友好提示。 |
| OpenClaw Gateway 重启或临时断连 | 流中断或状态卡死 | 常驻 WS 指数退避自动重连；重连后自动重订 `sessions.subscribe` 并对当前活跃会话拉取 `chat.history` 恢复 `inFlightRun`；发送遇断连保留草稿并提示正在重连。 |
| 大视频或文件夹超过 WS 25 MiB 帧上限 | 连接被 Gateway 强制断开（close 1009） | 严格按 `hello-ok.policy.attachments` 与 `maxPayload - 512 KiB` 双重预算裁剪，超限文件/文件夹自动降级为本机路径引用文本。 |
| `Cargo.toml` 新增依赖与编译体积 | 依赖冲突或 TLS 栈重复 | 选用 `tokio-tungstenite` 默认关闭 native-tls、复用已有 `rustls`（或仅启用 `connect` + `rustls-tls-webpki-roots`），不引入 OpenSSL。 |
| 本机 API Key 泄露风险 | 凭据进入 git 历史或日志 | API Key 只写本机 `~/.openclaw/` 凭据文件；文档/代码/测试中一律使用占位符；日志层对 `auth.token` 与任何密钥字段强制脱敏。 |
