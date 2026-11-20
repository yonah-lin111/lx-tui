# `Automation` 模式接入 OpenClaw — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-automation-openclaw/`
- **关联任务清单**：[`task.md`](task.md)
- **参考实现**：
  - [`docs/feature/lx-ai-web-grok/design.md`](../lx-ai-web-grok/design.md)（外部聊天后端内存投影与入口二级栏参考）
  - [`docs/standards/project-directory-structure.md`](../../standards/project-directory-structure.md)
  - [`docs/standards/code-writing-standards.md`](../../standards/code-writing-standards.md)
  - [`docs/standards/tui-design-requirements.md`](../../standards/tui-design-requirements.md)
  - [`docs/standards/html-assets.md`](../../standards/html-assets.md)
- **当前状态**：已通过 `--no-ff` 合并至 `dev`（`f934486e`），完成阶段 0–9 全部实现、体验打磨、代码评审修复（`P0`–`P2` 全量闭环）、本机真实 OpenClaw `2026.9.3` 端到端联调与 `dev` 侧验证，并已移除 `.worktrees/lx-automation-openclaw`、分支 `feat/lx-automation-openclaw` 及隔离库 `~/.lx-t-dev/db/worktrees/lx-automation-openclaw-76bc7d7d`
- **目标**：在 `LxEntry::Automation` 下完整接入本机 OpenClaw Gateway（WebSocket RPC v4），实现多 Agent 对话与跨 Agent 统一 `/resume`、会话与消息全生命周期 CRUD、精简 12 项核心 `/` 命令与未知 `/` 透传、独立隔离 4 标签 `@` 提及（`Files` / `RefDir` / `Skills` / `Mcp`）、多模态附件发送（图片/视频/音频/文件）、全过程可见与运行中控制（思考/工具/Plan/审批/提问/Steer-Queue-Interrupt 与排队撤回重编）、按需/常驻后台连接与焦点感知后台定时/任务通知、三标签 `/tasks` 实时管控面板、浏览器设置页 `OpenClaw` 脱敏配置与友好新手引导。

---

## 0. 现状核实与事实基线（CodeGraph + Codebase Memory + 本机 OpenClaw 2026.9.3 源码实测）

| 维度 | 实测事实（2026-11-20） | 对本设计的影响 |
| --- | --- | --- |
| **`lx-tui` 入口与路由** | `LxEntry`（`src/app/state/lx.rs`）已包含 `Native / Hybrid / Automation / AiWeb`；原 `src/app/update/chat/mod.rs` 将 `Automation` 拦在 `LX_CHAT_ENTRY_UNAVAILABLE`，现已接入独立分流；`src/ui/main_content/lx/brand.rs` 已有 `Automation` 像素图标与粉蓝配色。 | 无需新增顶层入口，直接在 `LxEntry::Automation` 落地；遵循 `AiWeb` 的隔离范式（`set_lx_entry` 跨入口重置、`is_openclaw_effect` 路由出 SQLite 泵）。 |
| **本机 OpenClaw 环境** | 已安装 `OpenClaw 2026.9.3 (1391f7c)`，LaunchAgent 监听 `ws://127.0.0.1:18789`（loopback）；`~/.openclaw/openclaw.json` 使用 `gateway.auth.mode = "token"`（同时兼容 `"none"`），配置了 `agents.list`（及旧版 `agents.entries` 映射）及多 Agent（如 `main`、`lily`、`lucy`、`amy`）。 | 发消息/建会话必须携带明确 `agentId`（或 agent-qualified `sessionKey`）；本机探测兼容 `agents.list` 数组与 `agents.entries` 映射及 `gateway.auth.mode == "none"`。 |
| **Gateway 握手与本地鉴权** | 协议版本固定 `minProtocol = 4, maxProtocol = 4`。建连后服务端先推 `connect.challenge { nonce, ts }`。本机 loopback 下，当 `client.id = "gateway-client"`、`client.mode = "backend"`、无 `Origin` 头且携带共享 `auth.token`（或 `auth.mode == "none"`）时，命中 `shouldSkipLocalBackendSelfPairing()`：**无需 Ed25519 设备配对且完整保留全部请求的 `scopes`**（含 `operator.admin / read / write / approvals / questions`）。 | 首版对接本机 OpenClaw 零配对摩擦、零新增密码学 crate；引入轻量 WebSocket 客户端 `tokio-tungstenite`（复用现有 `rustls` TLS 栈）。 |
| **命令收敛与 Gateway 透传** | TUI `/` 面板收敛为固定 12 项核心交互命令（`AUTOMATION_COMMANDS`：`/agent /model /new /resume /rename /rewind /fork /compact /reset /stop /tasks /exit`），移除 `commands.list` 动态命令轮询与 `/models` 别名；任意手输未知 `/xxx` 直接经 `chat.send` 透传 Gateway，且 `chat` `state == "final"` 提取 `payload.message`（含 `openclawDisplayContent` 回退）以正常渲染无 `chat.delta` 的网关直出回复。 | 保持 `/` 面板极简可控，不污染 `lx-native`；`@` 面板开放 4 标签（`MentionTab::PROMPT_ALL`：`Files / RefDir / Skills / Mcp`，移除 `Subagents`），由独立 `skills.status` / `config.get` / `tools.catalog` RPC 异步供给并隔离存储。 |
| **会话与消息 CRUD RPC** | 验证全部核心方法：`sessions.list / create / patch / delete / reset / compact / fork / rewind / subscribe`（`payload.list.sessions`）、`chat.history / send / abort`、`agents.list`、`models.list`、`skills.status`、`config.get`、`tools.catalog`、`tasks.list / cancel / retry / dismiss`、`cron.list / runs / run / update / remove`、`exec.approval.resolve`、`question.resolve`。 | 完整支撑跨 Agent 会话 CRUD + 消息发送/流式/中止 + `sessions.rewind` 回退改发（首轮回退按保护策略走 `sessions.delete`/`sessions.reset`）+ `sessions.fork` 分叉 + `/tasks` 三标签管控面板。`main` / `*:main` 主会话受保护不可删除，提示改用 `/reset`。 |
| **流式事件线格式** | `chat` 事件包含 `status / delta / replace / final / aborted / error`（仅携带正文文本，不含思考/工具）；**思考/工具/Plan/用量/压缩来自 `agent` 事件**（`stream: "lifecycle" | "thinking" | "reasoning" | "tool" | "plan" | "usage" | "compaction" | "error"`）。`chat.history` 返回 `inFlightRun` 与 `has_more` 供重连/切换与首轮回退判定。 | 连接声明 `caps: ["chat-only-assistant-text"]` 并在解析层忽略 `agent.assistant` 避免重复累积；`ChatTerminal(Final)` 后自动触发 `silent: true` 的 `chat.history` 回填真实 `entry_id`。 |
| **多模态附件 (`chat.send.attachments`)** | `attachments: [{ type: "image"|"file", mimeType, fileName, content: "<base64>" }]`。默认上限由 `hello-ok.policy.attachments` 下发：图片 `maxImageBytes = 6 MiB`，任意文件/视频/音频/PDF `maxBytes ≈ 18.5 MiB`（WS 单帧上限 25 MiB）。 | 复用 lx 粘贴图片/拖拽路径/`@` 文件提及；读盘前先做 `meta.is_file()` 与 `meta.len()` 预校验（防大文件 OOM 与管道卡死），限额内 base64 直传，超限文件或文件夹自动降级为本机路径引用文本并弹 Warning Toast。 |
| **定时/后台任务通知路由** | `cron` 与 `task` 事件走全局 broadcast；普通聊天回复 `session.message` 不再触发通知横幅或系统弹窗，仅 `cron` 完成（`action == "finished"` 且带非空 `summary`）与后台异步 `task` 进入终态时触发提醒。 | 焦点感知路由：应用内 `OpenClawAlert` 顶部横幅仅在独立 `lx` 模式（`state.standalone_lx && in_app_alerts`）显示，多窗格工作区宿主禁止跨窗格弹横幅；应用失焦时通过后台 `lx-notify` 线程调用系统通知并自动 `wait` 回收子进程。 |
| **`lx-tui` 设置页与热重载** | 浏览器设置页在 `assets/web.html`（`#view-openclaw`），静态资源登记在 `src/settings/service/page.rs`，路由在 `src/settings/service/handlers.rs`，配置独立存 `~/.lx-t[-dev]/config/openclaw.json`（临时文件先收紧 `0o600` 再原子 `rename_over`），通过 `SettingsEvent` + `DiskConfigWatcher` 双通道热重载；前端测试在 `tests/web_assets.rs`。 | `GET/PUT /api/openclaw` 严格脱敏 `auth_token`（返回 `""` + `has_token` + `token_preview`），空 `PUT` 默认保留磁盘令牌（显式 `clear_token: true` 才清空）；`POST /api/openclaw/test` 支持回退磁盘令牌与本机自动探测（含 `auth.mode == "none"`）。 |
| **数据库迁移** | 本特性全部会话/消息以 OpenClaw Gateway 为唯一真源，配置为独立 JSON 文件。 | **不修改 SQLite schema，不递增 `SCHEMA_VERSION`**。 |

---

## 1. Grill Me 已确认决策汇总

| 编号 | 决策维度 | 确认结论 |
| --- | --- | --- |
| **D1** | 通信协议与数据真源 | 原生 **OpenClaw Gateway WebSocket RPC v4**；OpenClaw 为会话与消息的唯一真源，lx 仅做内存态投影（不双写本地 SQLite），天然与 OpenClaw Dashboard / CLI 双向同步。 |
| **D2** | 对话与消息 CRUD | 跨 Agent 全量会话 CRUD：新建（`/new`）、跨 Agent 列表/搜索/切换（`/resume` 请求 `agent_id: None`，按 `<agent_id>: <title>` 展示，原子提交切换与激活 Agent）、重命名（`/rename` 及 `/resume` 的 `Shift+Enter` 编辑弹窗，自动剥离/保留 `<agent_id>: ` 前缀）、删除（`/resume` 删除确认，保护 `main` / `*:main` 主会话并提示 `/reset`）、重置（`/reset`）、压缩（`/compact`）。消息支持：发送、流式渲染、历史分页加载、中止（`/stop` / `Esc`）、基于 `sessions.rewind` 的回退重编重发（`/rewind`，非截断会话首轮直接走 `sessions.delete`/`sessions.reset` 并回填草稿）、基于 `sessions.fork` 的会话分叉（`/fork`）。 |
| **D3** | 多 Agent 切换 | 动态拉取 `agents.list`；**已连接态欢迎页省略 Agent 切换条**（`out.inventory = None`），统一通过 `/agent` 命令面板或 `/tasks` 的 `Agents` 标签页切换 Agent；设置页可配置默认 Agent。 |
| **D4** | 输入框命令与 `@` 触发规则 | `/` 面板仅开放 **12 项核心 TUI 交互命令**（`/agent /model /new /resume /rename /rewind /fork /compact /reset /stop /tasks /exit`），移除 `commands.list` 动态合并与 `/models` 别名；其余手动输入的 `/xxx` 不拦截、直接经 `chat.send` 透传 Gateway；禁用本地 `!` Shell 模式；输入框右上角权限标签仅在 `LxEntry::Native` 绘制；`@` 面板开放 4 标签（`MentionTab::PROMPT_ALL`：`Files` / `RefDir` / `Skills` / `Mcp`，移除 `Subagents`），OpenClaw Skills/MCP 数据独立隔离缓存，发送时自动把 `@[refer-skill]` / `@[refer-mcp]` 改写为模型可读自然语言。 |
| **D5** | 后台定时/任务通知与连接策略 | 后台连接受 `enabled && (background_connect || has_any_automation_pane())` 动态启停；工作区与独立模式 `FocusGained` 均同步磁盘 `openclaw.json`。**通知路由**：普通 `session.message` 静默不弹窗；仅 `cron` 完成（`action == "finished"` 且含非空 `summary`）与后台 `task` 终态触发通知。在焦且正看目标会话时原地静默同步历史；在焦但未看该会话时，**仅 `state.standalone_lx && in_app_alerts` 展示顶部 `OpenClawAlert` 横幅**（工作区多窗格模式不弹跨窗格横幅）；失焦且开启 `desktop_notifications` 时发送 OS 原生桌面通知（后台线程自动回收子进程）。 |
| **D6** | 执行过程可见性与 `/tasks` 管控面板 | 主对话实时渲染思考块（全模式隐藏 `0ms` 耗时）、工具调用树卡片、Plan、活动状态与页脚 `<AgentName> · <provider/model> · <in> · <out> · <duration>`（无用量/耗时时仍保留 `<AgentName> · <provider/model>`）；复用 lx 审批浮层（`exec.approval.requested`）与 Ask 面板（`question.requested`）；状态栏常驻可点击心跳/活动指示器，点击或 `/tasks` 打开 **3 标签任务面板**（`Tasks` / `Schedule` / `Agents`，支持 `Current Agent` / `All OpenClaw` 切换与鼠标滚轮/点击）。 |
| **D7** | 运行中发送控制与排队重编 | 空闲时输入框简洁无多余标签；运行中在输入框右下边框露出发送策略标签，默认 **`Steer`**，`Tab` 或鼠标点击在 `Steer → Queue → Interrupt` 循环切换；`Queue` 消息由客户端维护待发队列，输入框为空按 **`↑`**（或任意时刻 **`Alt+↑`**）可把最新排队消息拉回输入框重新编辑，点击输入框上方排队条可展开查看/删除全部排队项。 |
| **D8** | 多模态附件（图/视频/音频/文件） | 复用剪贴板贴图、路径粘贴/拖拽与 `@` 提及；按 Gateway `hello-ok.policy.attachments` 动态判定（默认图片 ≤6 MiB、音视频/PDF/文件 ≤18.5 MiB），读盘前先校验 `is_file()` 与 `meta.len()` 避免 OOM/设备阻塞，限额内 base64 打包进 `chat.send.attachments` 直传，超限大文件、非普通文件或文件夹自动降级为本机绝对路径引用文本并弹 Warning Toast；助手回复的媒体链接复用 lx 现有附件行渲染。 |
| **D9** | 设置页配置边界与友好引导 | 浏览器设置页新增 `OpenClaw` 标签页，配置保存到 `~/.lx-t[-dev]/config/openclaw.json`（临时文件先收紧 `0o600` 再原子替换，支持热重载）：启用开关、Gateway URL、Auth Token（API 全面脱敏返回 `""` + `has_token` + `token_preview`，空提交保留原 Token，支持 `clear_token: true`）、一键 `Auto-detect`（只读 `~/.openclaw/openclaw.json`）、默认 Agent、失焦系统通知开关、应用内提醒弹窗开关、`background_connect` 开关、`Test Connection`（空 Token 自动回退磁盘/本机探测，兼容 `auth.mode == "none"`）+ 只读状态看板。未连接态 Automation 欢迎页提供分步引导与可点击 `[Auto-detect]` / `[Retry]` / `[Open Settings]` 按钮（`entry_hit_with_openclaw` 与渲染共享 `layout_with_openclaw` 避免小窗格坐标漂移）。 |

---

## 2. 模块结构与变更文件清单

严格遵守 `docs/standards/project-directory-structure.md` 的分层依赖与 `<1000` 行生产文件上限：

```text
Cargo.toml                                   [改] 新增 tokio-tungstenite（轻量 WS 客户端）

src/
  config/
    mod.rs                                   [改] 导出 openclaw 模块
    openclaw.rs                              [增] OpenClawSettings、URL/Token 校验、0600 先行原子写盘、
                                                  只读探测 ~/.openclaw/openclaw.json（兼容 agents.list/entries 与 auth.mode=none）
    openclaw/tests.rs                        [增] 配置序列化、校验、0600 原子写与 Auto-detect 解析单测

  platform/
    mod.rs                                   [改] 导出 notify 模块
    notify.rs                                [增] OS 门控桌面通知（macOS osascript / Linux notify-send / 其余 no-op），
                                                  后台 lx-notify 线程 5s 超时 try_wait + kill/wait 回收子进程
    notify/tests.rs                          [增] 文本清洗与平台命令参数单测

  openclaw/                                  [增] 纯协议与后台 Gateway WS 客户端层（不依赖 app/ui）
    mod.rs                                   [增] 模块导出与公开契约
    protocol.rs                              [增] WS 帧信封、connect v4 握手与领域模型
    protocol/
      history.rs                             [增] chat.history 解析与 extract_text_from_value（含 openclawDisplayContent 回退）
      parsers.rs                             [增] hello-ok / sessions.subscribe(payload.list.sessions) / agents / models /
                                                  skills.status / config.get / tools.catalog / tasks / cron / approval / question 解析
    events.rs                                [增] 服务端推送事件解析（chat/agent/sessions.changed/session.message/
                                                  session.operation/cron/task/approval/question）与带 pane 归属的 RpcResult
    attachments.rs                           [增] 读盘前 is_file()+meta.len() 预校验、MIME 魔数检测、base64 打包与超限降级
    client.rs                                [增] 自动重连状态机（retryable/auth 错误分类、backoff_wait 控制唤醒重置 attempt）
    client/
      rpc.rs                                 [增] RPC 编码、2026.9.3 参数映射与离线/发送失败 RpcFailed 回投
      session.rs                             [增] 活跃 WS 会话循环（5 路 Bootstrap + 异步 Mention 目录、500ms close 超时、
                                                  退出前 drain_pending_on_exit 发射 RpcFailed）
    probe.rs                                 [增] 一次性 5s 短连接探测（支持 allow_empty_token，供 Test Connection 使用）
    tests.rs & tests/parsers.rs              [增] 协议解析、事件归一化、附件预校验、Mock WS 握手/重连/排空单测

  app/
    effects.rs                               [改] 新增 OpenClaw 专属 Effect（带 pane 归属的 RPC、Mention 目录刷新、系统通知等）
    state.rs                                 [改] AppState 挂载 openclaw / openclaw_config / app_focused / openclaw_alert
    prompt/mention.rs                        [改] MentionTab::PROMPT_ALL 收敛为 4 标签（Files / RefDir / Skills / Mcp）
    state/
      openclaw.rs                            [增] OpenClawRuntimeState（连接诊断、agents/models、隔离 skills/mcp 缓存、tasks/cron/alerts）
      lx.rs & state/lx/chat.rs               [改] Lx 挂载 openclaw: LxOpenClawState；reset_session_view 自动复位远程 Streaming
      lx/openclaw.rs                         [增] LxOpenClawState（pending_load_session_key/agent_id、history_has_more、
                                                  pending_delete_refill 等）、SendMode、QueuedMessage、TaskPanel、AgentPanel
      lx/mention.rs & lx/mention/subagent.rs [改] LxMention 隔离 OpenClaw Skills/MCP 槽位（Automation 屏蔽 Subagents）
      lx/panels.rs                           [改] 开放 4 标签 MentionTab::PROMPT_ALL
      lx/slash.rs                            [改] SlashCommand 新增 Agent/Reset/Tasks/Stop；SlashPanel 新增 OpenClawAgent/Task/Queue
      lx/slash/
        history.rs                           [增] HistoryPanel/ForkPanel 与相对时间格式化（支持 refilter）
        openclaw.rs                          [增] AUTOMATION_COMMANDS（固定 12 项核心命令）与过滤逻辑
    update/
      pane.rs & pane/entry.rs                [改] set_lx_entry / set_openclaw_agent 跨模式隔离复位 Streaming 与瞬态并刷新 Mention 目录
      resume_edit.rs                         [改] OpenClaw 改名剥离/保留 `<agent_id>: ` 前缀；删除/改名同步 panel.refilter
      chat/
        mod.rs                               [改] try_send 分流 LxEntry::Automation → openclaw::try_send_openclaw
        session.rs & rewind.rs               [改] 跨 Agent /resume 先停流再原子切换、refilter 保留；rewind 失败清 armed_at
        slash.rs & slash_model.rs            [改] Automation /model 分派与独立模型选择；未知 /xxx 透传
        openclaw.rs                          [增] Automation 发送、24 列标题截断、页脚格式与 outgoing @mention 自然语言改写
        openclaw/
          events.rs                          [增] chat/agent/usage/compaction 投影、run_id 校验、Final 后静默重载历史回填 entry_id
          history.rs                         [增] chat.history 分页投影、inFlightRun 恢复、atomic session/agent 提交与瞬态清理
          rpc_results.rs                     [增] 带 pane 归属的 RPC 回执、跨 Agent <agent_id>: <title> 列表与 RpcFailed 清理
          session.rs                         [增] /agent /model /new /resume /rename /rewind(首轮 delete/reset) /fork /compact /reset
          tests.rs & {history,regression,tasks}_tests.rs [增] 分模块覆盖状态机、历史、回归与任务通知单测
        openclaw_tasks.rs                    [增] 3 标签 /tasks 面板状态更新、list clamp 与焦点感知通知路由

  event/
    mod.rs & dispatch.rs                     [改] AppEvent 分派、工作区 FocusGained 同步磁盘配置、background_connect 动态启停同步
    standalone.rs                            [改] 独立 lx 窗口同步接入 OpenClawBridge、OSC 标题 `lx-automation:<agent>`
    inventory.rs & config_reload/mod.rs      [改] SettingsEvent::OpenClawChanged 与 disk openclaw.json 双通道热重载
    chat/mod.rs & chat/openclaw.rs           [改] OpenClawBridge（动态启停、Effect 分派、附件阻塞打包、触发桌面通知）
    mouse/press/lx.rs & mouse/wheel.rs       [改] entry_hit_with_openclaw、引导按钮、状态栏指示器、发送模式、排队条与 /tasks 滚轮点击

  ui/
    text.rs & text/openclaw.rs               [增] 全部 OpenClaw 英文用户文案
    style/lx.rs                              [改] OpenClaw 状态点、引导卡、发送模式、/tasks 与 Alert 横幅样式
    main_content/panes.rs                    [改] 窗格左上角边框标题上限 36 列，保留至少 12 列时展示右侧 `agent:xxx`
    main_content/lx.rs                       [改] 仅 Native 绘制输入右上角权限标签；render_with_openclaw 与 entry_hit_with_openclaw
    main_content/lx/
      brand.rs                               [改] 未连接态引导卡与可点击按钮（连接态欢迎页不再绘制 Agent 条）
      page_layout.rs & openclaw_hit.rs       [改] layout_with_openclaw 共享几何与全部 OpenClaw 鼠标命中测试导出
      input.rs & panels.rs & mention.rs      [改] 发送策略角标、4 标签 @ 面板渲染、排队条（steer_strip.rs）与面板遮罩
      slash.rs & status.rs                   [改] /agent 与 /tasks 状态提示、底栏右侧可点击心跳指示器
      openclaw_tasks.rs & tests.rs           [增] 3 标签 /tasks 面板与独立窗口顶部 OpenClawAlert 横幅绘制
      history/stats.rs & paint/thinking.rs   [改] 全模式隐藏 0ms 思考耗时；保留 OpenClaw `<AgentName> · <provider/model>` 页脚

  settings/
    service.rs & page.rs & handlers.rs       [改] SettingsEvent::OpenClawChanged、/settings_openclaw.js 与 /api/openclaw* 路由
    service/openclaw.rs & tests.rs           [增] GET/PUT 脱敏响应、clear_token 语义、POST /detect 与 /test（空 Token 回退与 auth.mode=none）

assets/
  web.html & web.js & settings.css & settings.js [改] OpenClaw 侧栏、#view-openclaw 面板、actionBars.openclaw 注册
  settings_openclaw.js                       [增] OpenClaw 脱敏表单（has_token/token_preview/clear_token）、Auto-detect、Test Connection 与状态看板

tests/
  web_assets.rs                              [改] 校验 /settings_openclaw.js 与 #view-openclaw DOM ID 契约
  openclaw_live.rs                           [增] 本机真实 OpenClaw 2026.9.3 Gateway 端到端集成测试（`--ignored`）
```

---

## 3. 核心设计详解与关键代码

### 3.1 配置模型与一键本机探测（`src/config/openclaw.rs`）

#### 关键点
1. 独立保存至 `~/.lx-t/config/openclaw.json`（开发环境 `~/.lx-t-dev/config/openclaw.json`），文件权限收紧至 `0o600`：**`save_openclaw_to` 在创建临时文件后先调用 `platform::restrict_file_permissions(&temp)` 收紧权限，再执行 `platform::rename_over(&temp, path)`**，彻底消除首次创建时的 `0644` 权限竞态窗口。
2. `validate(settings)` 校验 `gateway_url` 必须为 `ws://` 或 `wss://` 且解析非空主机（兼容 IPv6 `[...]`）与合法端口，同时禁止 `gateway_url` / `auth_token` / `default_agent` 含空白或控制字符。
3. **零配置开箱体验（Soft Auto-detect）与 `auth.mode == "none"` 兼容**：
   - `OpenClawSettings::default()` 给出 `enabled = true`、`gateway_url = "ws://127.0.0.1:18789"`、`auth_token = ""`、`desktop_notifications = true`、`in_app_alerts = true`、`background_connect = true`；
   - 只读探测 `detect_local_openclaw()` 从 `~/.openclaw/openclaw.json` 读取 `gateway.port`、`gateway.auth.mode`、`gateway.auth.token`、`agents.defaults.systemAgent.agentId`，**同时兼容 `OpenClaw 2026.9.3` 的 `agents.list` 数组与旧版 `agents.entries` 对象映射**；
   - `resolve_connection_params()` 在 `auth_token` 为空时回退本机探测结果；当检测到 `gateway.auth.mode == "none"` 且 URL 指向本机网关时，`allow_empty_token = true`，客户端与短连接探测器直接放行连接而不再硬拒为 `NotConfigured`。
4. **后台激活与双端聚焦热重载**：
   - `OpenClawBridge::sync_activation` 按 `enabled && (background_connect || has_any_automation_pane())` 动态启停 WS 连接，关闭 `background_connect` 时离开 Automation 窗格即断开释放；
   - 工作区模式与独立 `lx` 模式在收到 `TerminalEvent::FocusGained` 时均调用 `disk_config.sync_if_changed(...)`，实时同步设置页修改的 `openclaw.json`。
5. **脱敏原则**：日志与 `GET/PUT /api/openclaw` 响应绝不回传明文 `auth_token`（统一置为 `""` 并改附 `has_token: bool` + `token_preview`）。

#### 关键代码

```rust
// src/config/openclaw.rs (关键结构与连接解析)

pub const DEFAULT_GATEWAY_URL: &str = "ws://127.0.0.1:18789";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawSettings {
    pub enabled: bool,
    pub gateway_url: String,
    pub auth_token: String,
    pub default_agent: String,
    pub desktop_notifications: bool,
    pub in_app_alerts: bool,
    pub background_connect: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveOpenClawConnection {
    pub gateway_url: String,
    pub auth_token: String,
    pub used_auto_detect: bool,
    pub allow_empty_token: bool,
}

/// 原子保存配置：先对临时文件施加 0600 权限，再 rename_over 覆盖目标路径。
pub fn save_openclaw_to(path: &Path, settings: &OpenClawSettings) -> Result<(), ConfigError> {
    validate(settings)?;
    // ... 创建父目录并 restrict_dir_permissions ...
    // 写入 temp → sync_all() → restrict_file_permissions(&temp) → rename_over(&temp, path)
    Ok(())
}

/// 兼容 OpenClaw 2026.9.3 `agents.list` 数组与旧版 `agents.entries` 对象映射。
fn extract_agents(json: &serde_json::Value) -> (Vec<String>, Option<String>) {
    // 优先遍历 /agents/list 提取 item.id 与 item.default，再合并 /agents/entries 键集合
    // ...
}
```

---

### 3.2 Gateway WebSocket RPC v4 协议与常驻客户端（`src/openclaw/`）

#### 关键点
1. **握手时序**（严格对齐 `OpenClaw 2026.9.3`）：
   - 建立 WS 连接至 `gateway_url`（移除 `Origin` 头，确保命中 `shouldSkipLocalBackendSelfPairing`）；
   - 等待首帧 `{"type":"event","event":"connect.challenge"}`（5s 超时）；
   - 发送 `connect` 请求（`minProtocol: 4, maxProtocol: 4`、`client.id = "gateway-client"`、`client.mode = "backend"`、`scopes = ["operator.admin", "operator.read", "operator.write", "operator.approvals", "operator.questions"]`、`caps: ["chat-only-assistant-text"]`）；
   - 收到 `hello-ok` 后缓存 `server.version`、`policy.{maxPayload, tickIntervalMs, attachments.{maxBytes, maxImageBytes}}`、`features.methods`、`auth.scopes`。
2. **连接就绪后的自动预热（Bootstrap Pipeline）与实测线格式参数**：
   - 5 路核心 Bootstrap RPC（合并产出 `OpenClawEvent::CatalogLoaded`）：
     1. `sessions.subscribe { limit: 60, includeDerivedTitles: true, includeLastMessage: true }`（`2026.9.3` 响应包在 `payload.list.sessions`，`parse_sessions_list` 优先解包 `payload.list`）；
     2. `agents.list {}`；
     3. `models.list { view: "configured" }`；
     4. `tasks.list { limit: 100 }`；
     5. `cron.list {}`。
   - **异步 Mention 目录预热**（不阻塞 `CatalogLoaded` 就绪）：并发发送 `skills.status { agentId? }`、`config.get {}`（提取 `mcp.servers`）与 `tools.catalog { agentId? }`（提取 `source == "mcp"` 或 `id.starts_with("mcp:")` 分组），分别产出 `SkillsLoaded` 与 `McpServersLoaded`。
   - **真实 `2026.9.3` RPC 参数校验**：
     - `sessions.rewind` / `sessions.fork`：使用 `sessionKey` + `entryId`（+ 可选 `agentId`）；
     - `tasks.retry` / `tasks.dismiss`：使用 `taskIds: [task_id]`；
     - `cron.runs` / `cron.run` / `cron.update` / `cron.remove`：使用 `id: job_id`；
     - 事件归一化支持 `agent` 流 `stream == "usage"`（产出 `UsageUpdated`）、`stream == "compaction"` / `session.operation`（产出 `SessionOperation`），以及 `chat` `state == "final"` 提取 `payload.message`（含 `openclawDisplayContent` 回退）产出 `final_text`。
3. **断线重连、错误分类与半开连接/在途 RPC 保护**：
   - `classify_connect_error` 优先判定 `protocol`/`version`（`ProtocolMismatch`）与 `err.retryable == Some(true)`（`NetworkError`），仅明确匹配认证/令牌/配对错误码或关键字时归为致命 `AuthFailed`（暂停自动重连），其余网关重启期的瞬时错误按 `1s → 2s → 4s → 8s → 15s` 退避自动重连；
   - `backoff_wait` 收到 `Reconfigure` / `ReconnectNow` 提前唤醒时清零 `attempt = 0`；
   - `ws_tx.close()` 统一包裹 `500ms` 超时（`WS_CLOSE_TIMEOUT`），握手写帧同样受 `HANDSHAKE_TIMEOUT`（5s）保护，避免 TCP 半开阻塞热重载或退出；
   - `run_active_session` 在断连、`Reconfigure` 或 `ReconnectNow` 退出前调用 `drain_pending_on_exit` 排空未完成的 `pending` RPC，为所有非 Bootstrap/非 Mention 目录请求发射 `OpenClawRpcResult::RpcFailed { pane, op, session_key, message }`，防止上层窗格永久卡在加载/提交态。
4. **心跳保活**：按 `hello-ok.policy.tickIntervalMs`（默认 30s）监控服务端帧与 WebSocket Ping/Pong，超时 2.5 倍判定僵死并主动重连。

#### 关键代码

```rust
// src/openclaw/events.rs (核心事件与 RPC 回执签名)

#[derive(Debug, Clone)]
pub enum OpenClawRpcResult {
    SessionCreated { pane: Option<crate::tiling::PaneId>, key: String, session: Option<OpenClawSessionRow> },
    SessionsListed { pane: Option<crate::tiling::PaneId>, sessions: Vec<OpenClawSessionRow> },
    HistoryLoaded { pane: Option<crate::tiling::PaneId>, silent: bool, page: OpenClawHistoryPage },
    SessionPatched { key: String, label: Option<String>, model: Option<String> },
    SessionDeleted { key: String },
    SessionReset { key: String },
    SessionCompacted { key: String },
    SessionRewound { key: String, entry_id: String },
    SessionForked { pane: Option<crate::tiling::PaneId>, source_key: String, new_key: String },
    SendAccepted { session_key: String, run_id: Option<String> },
    Aborted { session_key: String, run_id: Option<String> },
    TasksLoaded { tasks: Vec<OpenClawTaskRow> },
    CronJobsLoaded { jobs: Vec<OpenClawCronJob> },
    CronRunsLoaded { job_id: String, runs: Vec<OpenClawCronRunRow> },
    TaskMutated { task_id: String, action: String },
    CronMutated { job_id: String, action: String },
    ApprovalResolved { id: String },
    QuestionResolved { id: String },
    RpcFailed { pane: Option<crate::tiling::PaneId>, op: String, session_key: Option<String>, message: String },
}

#[derive(Debug, Clone)]
pub enum OpenClawEvent {
    ConnectionChanged { status: OpenClawConnStatus, server_version: Option<String>, policy: GatewayPolicy },
    CatalogLoaded {
        agents: Vec<OpenClawAgentInfo>,
        models: Vec<OpenClawModelInfo>,
        sessions: Vec<OpenClawSessionRow>,
        tasks: Vec<OpenClawTaskRow>,
        cron_jobs: Vec<OpenClawCronJob>,
    },
    SkillsLoaded { agent_id: String, skills: Vec<OpenClawSkillInfo> },
    McpServersLoaded { agent_id: Option<String>, from_config: bool, servers: Vec<OpenClawMcpServerInfo> },
    ChatDelta { session_key: String, run_id: String, seq: u64, delta_text: String, replace: bool, phase_status: Option<String> },
    ChatTerminal { session_key: String, run_id: String, outcome: ChatTerminalOutcome, usage: Option<OpenClawUsage>, final_text: Option<String> },
    ThinkingDelta { session_key: String, run_id: String, delta: String, snapshot: Option<String> },
    ToolEvent { session_key: String, run_id: String, call_id: String, name: String, phase: ToolPhase, args: Option<Value>, result_text: Option<String>, is_error: bool, duration_ms: Option<u64> },
    PlanUpdated { session_key: String, run_id: String, explanation: Option<String>, steps: Vec<(String, String)> },
    UsageUpdated { session_key: String, run_id: String, usage: OpenClawUsage },
    SessionChanged { session_key: String, reason: Option<String>, row: Option<OpenClawSessionRow>, deleted: bool },
    SessionOperation { session_key: String, operation: String, phase: String },
    SessionMessage { session_key: String, agent_id: Option<String>, role: String, preview_text: String, message_id: Option<String>, sender_is_owner: bool },
    CronEvent { job_id: String, action: String, status: Option<String>, summary: Option<String>, job_name: Option<String>, session_key: Option<String>, next_run_at_ms: Option<i64> },
    TaskEvent { action: String, task: Option<OpenClawTaskRow>, task_id: Option<String> },
    ApprovalRequested(OpenClawApprovalRequest),
    ApprovalResolved { id: String },
    QuestionRequested(OpenClawQuestionRequest),
    QuestionResolved { id: String },
    RpcResult(OpenClawRpcResult),
}
```

---

### 3.3 会话 ID 映射、跨 Agent `/resume`、全量 CRUD + `/rewind` / `/fork` 与标题页脚（`src/app/update/chat/openclaw/`）

#### 关键点
1. **命名空间隔离与安全流复位**：
   - OpenClaw 会话在 `LxChat.session_id` 中统一带前缀 `OPENCLAW_SESSION_PREFIX = "openclaw:"`，完整格式为 `openclaw:<sessionKey>`。
   - `is_openclaw_session(id)` 与 `openclaw_session_key(id)` 严格区分 Native / AiWeb / OpenClaw 三套会话，保证 `is_openclaw_effect` 精准拦截全部 OpenClaw 效应，绝不触碰 SQLite。
   - **流式离场复位不变量**：`LxChat::reset_session_view()` 针对原 `openclaw:` / `aiweb:` 会话自动将 `RequestState::Streaming` 复位为 `RequestState::Idle`；`set_lx_entry`、`set_openclaw_agent`、`new_openclaw_session`、会话删除/分叉与 `resume_session` 均先中止当前窗格在途流并显式清空 `active_run_id`，防止 `Streaming` 永久卡死。
   - **多窗格 `pane` 与 `run_id` 关联**：`pane: Option<PaneId>` 贯穿 `LoadHistory`、`ListSessions`、`CreateSession`、`ForkSession` 与 `RpcFailed`；`on_chat_terminal` 校验 `run_id` 与 `active_run_id`（均非空且不一致时忽略过期终态，避免刚重发或 `Interrupt` 被迟到 `Aborted` 截断）；`stop_openclaw_run` 取消 `Committing` 时同步清理排队消息。
2. **跨 Agent 统一 `/resume` 与会话 CRUD**：
   - **Create (`/new`)**：调用 `sessions.create { agentId: resolved_agent }`，绑定返回的 `key` 并清空消息区；空白页直接发送首条消息时先原子建会话，在 `SessionCreated` 回执后自动续发（失败保留草稿）。
   - **跨 Agent Read (`/resume` 与原子切换)**：
     - 打开 `/resume` 时向 Gateway 请求**全 Agent 会话列表**（`Effect::OpenClawListSessions { pane, agent_id: None }`）；
     - 列表条目格式化为 `<agent_id>: <title>`（`HistoryPanel::refilter` 同时支持按 Agent 名或标题模糊搜索，删除与列表回投均调用 `panel.refilter(&query)` 重算视图）；
     - 选中切换前先中止当前窗格在途流并归位 `Idle`，记录 `pending_load_session_key` / `pending_load_agent_id` 并发起 `OpenClawLoadHistory`，**不在加载前提前覆写 `session_id` 与 `selected_agent`**；待 `HistoryLoaded` 到达后原子提交目标会话、切换活跃 Agent 并刷新 `@` 目录，同时完整清理旧会话瞬态（`session_title` / `model_override` / `queued` / `ask` / `approvals` / `compact` / `rewind`）；若 `RpcFailed`，旧会话与旧 Agent 状态完好保留；
     - 历史分页投影支持 `inFlightRun` 恢复与 `has_more` 记录；普通 `ChatTerminal(Final)` 完成后自动触发一次 `silent: true` 的 `OpenClawLoadHistory`（不闪烁 loading），把实时轮次的真实 Gateway `entry_id` 回填至 `message_meta`。
   - **Update (`/rename <title>` 或 `/resume` `Shift+Enter`)**：调用 `sessions.patch { key, label }`；`resume_edit.rs` 打开编辑框时自动剥离展示用的 `<agent_id>: ` 前缀，`on_session_renamed` 回写 `/resume` 行时保留 `<agent_id>: ` 前缀而 `chat.session_title` 保持纯净标题。
   - **Delete (`/resume` `Shift+Enter` → `^D`)**：保护 `main` / `*:main` 主会话（弹 Warning Toast 提示改用 `/reset`）；普通会话调用 `sessions.delete { key, deleteTranscript: true }`，删除当前会话时自动清空视图并复位瞬态。
   - **Reset (`/reset`) / Compact (`/compact`)**：`sessions.reset` / `sessions.compact` 成功与 `session.operation` 事件统一驱动瞬态清理、`loading_session` 标记与历史重载。
3. **消息 Rewind 与 Fork**：
   - **Rewind (`/rewind` 或空闲空输入双 `Esc`)**：
     - 非首轮：取出 `message_meta[msg_id].entry_id` 调用 `sessions.rewind { sessionKey, agentId, entryId }`，成功后重载历史并回填草稿；
     - **首轮特殊处理**：当 `!history_has_more && first_user_idx == target_idx`（确认是整会话第一轮、非 `>80` 条截断窗口）时，跳过 `sessions.rewind`，对普通会话调用 `sessions.delete`、对受保护 `main`/`*:main` 主会话调用 `sessions.reset`，并在回执后把该轮用户文本回填至输入框；失败路径（含 `open_openclaw_rewind` 校验失败与 `RpcFailed`）同步清理 `rewind.armed_at` 与 `pending_*_refill`。
   - **Fork (`/fork`)**：调用 `sessions.fork { sessionKey, agentId, entryId }`（`2026.9.3` 必填 `entryId`，`Full session` 取最后一条消息节点），成功后按来源 `pane` 切换至 `new_key` 并回填分支节点草稿；`RpcFailed("sessions.fork")` 时清理 `pending_fork_refill`。
4. **标题、助手页脚与 `0ms` 思考耗时归一化**：
   - **Auto-title 与窗格边框标题**：OpenClaw 自动标题由首条用户提示词归一化为单行并截断至 **24 个显示列**（`clamp_openclaw_title`），忽略冗长的 `derivedTitle`；工作区平铺窗格左上角边框标题（`src/ui/main_content/panes.rs`）统一上限 `MAX_PANE_TITLE_WIDTH = 36` 列，并在左侧标题至少保留 `MIN_TITLE_WIDTH_WITH_AGENT = 12` 列时完整保留右侧 `agent:xxx` 标记；
   - **助手页脚（`stats.rs` + `format_openclaw_model_label`）**：统一展示 `<AgentName> · <provider/model> · <in> · <out> · <duration>`；当 `model_label` 含分隔符（`<AgentName> · <provider/model>`）时，即使该轮缺失 token 用量或耗时也保留渲染；
   - **`0ms` 思考耗时隐藏**：`thinking.rs` 仅在 `duration > 0` 时展示思考时长，重载 OpenClaw 历史不伪造起止时间戳，全 `lx` 三模式（`Native` / `AiWeb` / `Automation`）统一隐藏 `0ms` 思考耗时。

---

### 3.4 精简 `/` 斜杠命令与 4 标签 `@` 提及规则（`src/app/state/lx/slash/openclaw.rs` & `src/app/state/lx/mention.rs`）

#### 关键点
1. **TUI `/` 面板固定 12 项核心命令与未知命令透传**：
   - `SlashPanel::command_entries_for(LxEntry::Automation, query)` 仅委托 `openclaw::openclaw_command_entries(query)` 展示 `AUTOMATION_COMMANDS` 固定 12 项核心 TUI 交互命令：
     `/agent`, `/model`, `/new`, `/resume`, `/rename`, `/rewind`, `/fork`, `/compact`, `/reset`, `/stop`, `/tasks`, `/exit`；
   - **彻底移除** `commands.list` 动态命令发现（无 `OpenClawDynamicCommand` / `OpenClawRefreshCommands` / `CommandsLoaded`）与 `/models` 别名；
   - **未知 `/` 直传 Gateway 与 `chat.final` 文本提取**：任何手动输入的未知 `/xxx`（或带参数斜杠指令）不被本地拦截，直接经 `chat.send` 透传给 OpenClaw Gateway；针对不经 `chat.delta` 推送、仅在终态返回内容的网关回复，`parse_chat_event` 在 `state == "final"` 时提取 `payload.message`（含 `openclawDisplayContent` 回退），`on_chat_terminal` 若当前尚无正文文本则自动补齐并渲染该文本。
2. **4 标签 `@` 提及（独立隔离目录 + 发送改写）与 `!` 禁用**：
   - 进入 `LxEntry::Automation` 时自动 `exit_shell_mode()` 并禁止 `!` 进入本地 Shell 模式；
   - Automation 模式下 `@` 面板开放 **4 个标签页**（`MentionTab::PROMPT_ALL`：`Files`、`RefDir`、`Skills`、`Mcp`；`Subagents` 已移除）；
   - **目录严格隔离**：`LxMention` 启用 `openclaw_active` 后，`Skills` 与 `Mcp` 改读独立的 `openclaw_skills` / `openclaw_mcp_servers` 槽位，绝不污染 `lx-native` 列表；其中 `skills.status` 过滤掉 `!eligible || disabled || blockedByAllowlist || blockedByAgentFilter`，MCP 由 `config.get`（`mcp.servers`）与 `tools.catalog`（`source == "mcp"` 或 `id.starts_with("mcp:")`）合并去重；
   - **出站改写与本地芯片保留**：发送 `chat.send` 前，`rewrite_openclaw_outgoing_mentions` 将 `@[refer-skill](...)` 改写为 `skill "<name>" (<path>)`、将 `@[refer-mcp](...)` 改写为 `MCP server "<name>"` 发给 Gateway，同时输入框与本地聊天历史仍保留原始 `@[refer-*]` 芯片展示。

#### 关键代码

```rust
// src/app/state/lx/slash/openclaw.rs
pub const AUTOMATION_COMMANDS: [SlashCommand; 12] = [
    SlashCommand::Agent,
    SlashCommand::Model,
    SlashCommand::New,
    SlashCommand::Resume,
    SlashCommand::Rename,
    SlashCommand::Rewind,
    SlashCommand::Fork,
    SlashCommand::Compact,
    SlashCommand::Reset,
    SlashCommand::Stop,
    SlashCommand::Tasks,
    SlashCommand::Exit,
];

// src/app/prompt/mention.rs
impl MentionTab {
    pub const PROMPT_ALL: [Self; 4] = [Self::Files, Self::RefDir, Self::Skills, Self::Mcp];
}
```

---

### 3.5 多模态附件打包与超限降级（`src/openclaw/attachments.rs`）

#### 关键点
1. **输入来源统一**：
   - 剪贴板贴图（`Ctrl/Cmd+V` 截图）→ 复用现有图片归档产生 `@[refer-image](path)`；
   - 拖拽/粘贴本地路径（图片/视频/音频/PDF/文本/代码/压缩包）→ `handle_lx_paste` 产生 `@[refer-image]` / `@[refer-file]` / `@[refer-folder]`；
   - `@` 提及选择文件或目录 → `@rel/path` 或 `@[refer-folder](path)`。
2. **发送前分流（基于 `GatewayPolicy` 与读盘前预校验）**：
   - 解析草稿中的所有文件/图片/文件夹引用；
   - **读盘前安全预校验**：调用 `std::fs::metadata(path)` 后，优先判定 `meta.is_dir()`（直接作为 `[Referenced local folder: ...]`）与 `!meta.is_file()`（如命名管道/设备节点，直接降级为 `[Referenced local file: ...]`，绝不调用 `std::fs::read` 卡死线程）；对普通文件，先按扩展名 `detect_mime(path, &[])` 预判上限并与 `meta.len()` 及 base64 膨胀后预算比对，超限直接降级，避免把大文件先整块读入内存再丢弃（OOM 风险）；
   - **读盘后二次校验（防 TOCTOU）**：读取字节后结合文件头魔数重新判定 `mimeType`（`image/*` 限 `policy.max_image_bytes`，其余文件限 `policy.max_attachment_bytes`），并确保不超过 `remaining_wire_budget`（`max_payload_bytes - 512 KiB`）；
   - 若本轮发生任何降级，立即在当前窗格弹出 Warning Toast，不中断发送。
3. **助手返回媒体渲染**：
   - `chat.history` / `session.message` 中的 `{ type: "image"|"audio"|"video", url }` 映射为 `ChatMessageView.attachments`（`source_path` 指向可打开的本地/Gateway URL），复用 lx 现有 `AssistantRefLine` 渲染并支持 `Ctrl/Cmd+点击` 打开。

#### 关键代码

```rust
// src/openclaw/attachments.rs (读盘前预校验 + 读盘后二次校验)

pub fn pack_attachments(
    mut message: String,
    paths: &[PathBuf],
    policy: &GatewayPolicy,
) -> PreparedOpenClawMessage {
    let mut attachments = Vec::new();
    let mut degraded_paths = Vec::new();
    let mut remaining_wire_budget = policy.max_payload_bytes.saturating_sub(FRAME_HEADROOM_BYTES);

    for path in paths {
        let Ok(meta) = std::fs::metadata(path) else { /* 降级为路径文本 */ continue; };
        if meta.is_dir() {
            append_line(&mut message, &format!("[Referenced local folder: {}]", path.display()));
            continue;
        }
        if !meta.is_file() { /* FIFO/设备等非普通文件直接降级，严禁 read() */ continue; }
        let ext_mime = detect_mime(path, &[]);
        let pre_limit = if ext_mime.starts_with("image/") {
            policy.max_image_bytes
        } else if ext_mime == "application/octet-stream" {
            policy.max_attachment_bytes.max(policy.max_image_bytes)
        } else {
            policy.max_attachment_bytes
        };
        let estimated_encoded_len = meta.len().div_ceil(3).saturating_mul(4);
        if meta.len() > pre_limit as u64 || estimated_encoded_len > remaining_wire_budget as u64 {
            /* 预校验超限直接降级，不读盘 */
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else { /* 降级 */ continue; };
        // 读盘后结合魔数二次校验 limit 与 remaining_wire_budget，通过后 base64 打包
        // ...
    }

    PreparedOpenClawMessage { message, attachments, degraded_paths }
}
```

---

### 3.6 运行中发送策略（Steer / Queue / Interrupt）、排队拉回与输入框边框规则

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
2. **动态 UI 露出与权限标签隔离**：
   - 输入框顶边框右上角沙箱权限标签（`input::draw_permission_label`）**仅在 `LxEntry::Native` 绘制**，在 `Automation` 与 `AiWeb` 模式下隐藏，避免误导；
   - 空闲态：输入框底边框不绘制模式标签，`Enter` 正常发送；
   - 运行态（`pane.lx.chat.request.is_busy()`）：输入框右下边框显示可点击标签 `Steer [Tab]` / `Queue (N) [Tab]` / `Interrupt [Tab]`，按 `Tab` 或点击循环切换。
3. **客户端待发队列 + Codex 风格拉回重编 + 列表查看**：
   - 选择 `Queue` 发送时，消息推入 `pane.lx.openclaw.queued: VecDeque<QueuedOpenClawMessage>`，**暂不发往 Gateway**，直到当前轮次收到 `ChatTerminal(Final)` 后自动 FIFO 取出首项发送（若本轮是 `Aborted` 或 `Error`，暂停自动出队并保留队列由用户决定）；
   - **快捷拉回编辑**：当 `queued` 非空时，按 **`Alt+↑`**（任意时刻）或在**输入框为空且无弹窗时按 `↑`**，从队尾弹出最近一条排队消息放回输入框；
   - **排队列表预览与展开**：输入框上方复用 `steer_strip.rs` 显示待发队列条，点击可展开 `SlashPanel::OpenClawQueue` 选择重编或删除。

---

### 3.7 执行过程可见性、审批/提问接入与 3 标签 `/tasks` 面板 + 心跳指示器

#### 关键点
1. **主对话过程渲染（完全复用 lx 既有组件）**：
   - `OpenClawEvent::ThinkingDelta` → 写入当前 assistant 消息的 `PartKind::Reasoning` 步骤（`duration == 0` 时全模式隐藏 `0ms` 耗时）；
   - `OpenClawEvent::ToolEvent` → 按 `call_id` 创建/更新 `ToolCallView`；
   - `OpenClawEvent::PlanUpdated` → 同步至 `LxChat.plan`；
   - `OpenClawEvent::ChatDelta { phase_status }` → 驱动 `chat_bar.rs` 阶段文案。
2. **阻塞式交互接入（审批 & 提问，严格会话归属）**：
   - `OpenClawEvent::ApprovalRequested` / `QuestionRequested` 通过 `resolve_request_pane` 解析目标窗格：**带明确 `session_key` 时严格匹配对应打开会话，仅在无 `session_key` 时回退当前聚焦的 Automation 窗格**，绝不误落其它活跃聊天窗格；
   - `LxOpenClawState` 维护 `pending_approval_map`（`call_id -> openclaw_id`）与 `pending_question_id`，在用户提交或会话重置/删除/异常结束时对称清理。
3. **底部状态栏可点击“心跳/活动指示器”**：
   - 在 `src/ui/main_content/lx/status.rs` 中，Automation 模式下状态栏左段显示 `Agent · Model · Context`，右侧常驻可点击指示器（命中矩形 `StatusLayout.openclaw_indicator`）：
     - 在线且有活动：`● 2 running · cron 8m`
     - 在线空闲有定时：`● OpenClaw · cron 8m` / 无定时：`● OpenClaw`
     - 连接中/重连中：`◐ Connecting...` / `◐ Reconnecting...`
     - 未配置/离线：`○ OpenClaw offline`（点击打开 `/tasks` 或引导/设置跳转）。
4. **3 标签 OpenClaw 任务管控面板（`src/ui/main_content/lx/openclaw_tasks.rs`）**：
   - 触发方式：点击底栏活动指示器，或输入 `/tasks` / `/cron`；
   - 顶部标签：`[Tasks (N)]  [Schedule (M)]  [Agents (K)]`（`Tab` / `←` / `→` 或鼠标点击切换），右上角作用域切换胶囊：`[Current: <agent>]` ↔ `[All OpenClaw]`（按 `a` 或点击切换）；键盘与鼠标切换统一重置 `window` 与 `expanded_cron_job_id`；
   - 支持 **`wheel.rs` 鼠标滚轮滚动**与列表收缩时 `panel.clamp(len)` 高亮钳制；
   - **`Tasks` 标签**：`Enter` 跳转对应会话、`c` 取消（`tasks.cancel`）、`r` 重试（`tasks.retry { taskIds }`）、`d` 清除（`tasks.dismiss { taskIds }`）；
   - **`Schedule` 标签**：`Enter` 立即触发（`cron.run`）、`Space` 启停（`cron.update`）、`d` 二次确认删除（`cron.remove`）、`h` 展开运行历史（`cron.runs`）；
   - **`Agents` 标签**：展示全部 Agent 与派生子 Agent 状态，`Enter` 切换 Agent/会话、`c` 中止运行（`chat.abort`）。

---

### 3.8 焦点感知的定时任务与后台提醒通知（`src/app/update/chat/openclaw_tasks.rs` & `src/platform/notify.rs`）

#### 关键点
1. **终端焦点追踪**：
   - `Event::FocusGained` → `state.app_focused = true`（工作区与独立模式同步触发 `disk_config.sync_if_changed`）；`Event::FocusLost` → `state.app_focused = false`（启动默认 `true`）。
2. **触发源收敛（普通聊天回复静默）**：
   - **普通 `session.message` 事件一律静默**（`on_openclaw_session_message` 返回 `false`，不弹应用内横幅、也不发桌面通知）；
   - 仅以下两类事件进入焦点感知通知路由（`route_notification`）：
     1. `OpenClawEvent::CronEvent { action: "finished", summary: Some(text), .. }`（`summary` 清洗后非空）；
     2. `OpenClawEvent::TaskEvent` 后台异步任务状态跃迁至终态（`completed` / `done` / `failed` / `error`，且未在历史终态去重列表中重复触发）。
3. **焦点感知分流矩阵**：

| 用户当前状态 | 提醒展示方式 | 快捷交互与资源保障 |
| --- | --- | --- |
| **软件在焦** + 正停在目标会话内 | 静默刷新当前会话历史（不弹打扰横幅） | 原地阅读/回复 |
| **软件在焦** + 不在目标会话内 | 记入未读计数；**仅独立单窗口 `lx` 模式（`state.standalone_lx && in_app_alerts`）在顶部渲染 `OpenClawAlert` 横幅**（12s TTL，hover 暂停倒计时）；**外层多窗格工作区宿主禁止跨窗格弹出横幅** | 点击 `[ Open ]` 自动定位/切到 Automation 并加载目标 `session_key` |
| **软件失焦**（切出终端） | 开启 `desktop_notifications` 时，调用 `platform::notify::send_desktop_notification(title, body)` 发 OS 原生桌面通知（`osascript` argv 传参 / `notify-send`） | 后台 `lx-notify` 线程以 5s 超时 `try_wait()` + `kill()`/`wait()` 回收子进程，绝不泄漏僵尸进程 |

#### 关键代码

```rust
// src/platform/notify.rs (后台回收子进程，零僵尸泄漏)

pub fn send_desktop_notification(title: &str, body: &str) {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let Some((title, body)) = prepare_notification_fields(title, body) else { return; };

    #[cfg(target_os = "macos")]
    spawn_notification_command("osascript", &macos_osascript_args(&title, &body));
    #[cfg(target_os = "linux")]
    spawn_notification_command("notify-send", &linux_notify_send_args(&title, &body));
}

fn run_and_reap_notification(program: &str, args: &[String], timeout: Duration) -> Option<ExitStatus> {
    let mut child = Command::new(program).args(args)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(NOTIFY_POLL_INTERVAL),
            Err(_) => { let _ = child.kill(); let _ = child.wait(); return None; }
        }
    }
}
```

---

### 3.9 欢迎页状态、友好引导体系与坐标对齐（`src/ui/main_content/lx/{brand,page_layout,openclaw_hit}.rs`）

#### 关键点
1. **已连接态与未连接态分离**：
   - `OpenClawConnStatus::Connected` 态下，Automation 欢迎页**省略 Agent 切换条**（`out.inventory = None`），保持界面简洁；Agent 切换统一由 `/agent` 与 `/tasks` → `Agents` 标签页承载；
   - 未连接 / 未配置 / 鉴权失败 / 重连中状态下，欢迎页在入口标签正下方渲染分场景引导卡，支持鼠标点击快捷动作：

| 诊断状态 | TUI Automation 欢迎页展示（纯英文文案，位于 `src/ui/text/openclaw.rs`） | 可点击快捷动作 |
| --- | --- | --- |
| `Disabled` | `OpenClaw integration is disabled` + `Enable it in Settings → OpenClaw to use Automation mode.` | `[ Open Settings ]` |
| `NotConfigured` | `OpenClaw is not configured yet` + 3 步指引：`1. Install or start OpenClaw locally` → `2. Open Settings → OpenClaw and click Auto-detect` → `3. Save & reconnect` | `[ Auto-detect ]` `[ Open Settings ]` |
| `GatewayUnreachable` | `Cannot reach OpenClaw Gateway` + `<url> — Make sure the local gateway is running: openclaw gateway start` | `[ Retry ]` `[ Open Settings ]` |
| `AuthFailed` | `OpenClaw authentication failed` + `Gateway token mismatch. Click Auto-detect to refresh the token from ~/.openclaw/openclaw.json.` | `[ Auto-detect ]` `[ Open Settings ]` |
| `Connecting / Reconnecting` | `Connecting to OpenClaw Gateway...` / `Reconnecting to OpenClaw Gateway...` | `[ Open Settings ]` |
| `Connected` | 隐藏引导卡与二级 Agent 条（`out.inventory = None`），展示就绪输入框 | 通过 `/agent` 或 `/tasks` 切换 Agent |

2. **小窗格点击命中零漂移**：
   - `entry_hit_with_openclaw(area, lx, openclaw, column, row)` 与渲染主入口 `render_with_openclaw` 共用 `layout_with_openclaw(area, lx, openclaw)`，确保已连接态（`desired_below = 0`）与未连接引导态在 `<30` 行窗格下入口标签点击坐标 100% 对齐。

---

### 3.10 浏览器设置页 `OpenClaw` 标签页与令牌脱敏（`assets/settings_openclaw.js` & `src/settings/service/openclaw.rs`）

#### 关键点
1. **HTTP API 契约与令牌脱敏基线**（受 `token_ok` + 写操作 `origin_ok` 保护）：
   - `GET /api/openclaw` → 返回 `{ config, detected, runtime_status, path }`：
     - **`config.auth_token` 恒返回空串 `""`**，改由 `has_token: bool` 与脱敏预览 `token_preview`（仅首尾 4 字符或 `"••••"`）表达已存令牌状态，绝不向浏览器回传明文秘钥；
     - `detected` 同步脱敏，仅返回 `has_token` / `auth_mode` / `gateway_url` / `configured_agents`，不含明文 `auth_token`；
   - `PUT /api/openclaw` → 校验 → 0600 先行原子写盘 → 投递 `SettingsEvent::OpenClawChanged(settings)` → 返回 `{ ok: true, config, ... }`（同样脱敏）：
     - 收到空 `auth_token` 时**默认保留磁盘已有令牌**；仅当显式传入 `clear_token: true` 时清空令牌；
   - `POST /api/openclaw/detect` → 调用只读 `detect_local_openclaw_from` 返回本机探测信息（供用户点击 `Auto-detect` 填入表单草稿，未安装时返回 `installed: false` + 友好 `hint`）；
   - `POST /api/openclaw/test` → 接收表单草稿 `{ gateway_url, auth_token }` 发起 5s 短连接探测（`test_connection_with_auth_mode`）：当请求 `auth_token` 为空时，自动按 URL 匹配回退到磁盘已保存令牌或本机探测结果（支持 `auth.mode == "none"` 空令牌直连）。
2. **页面布局与规范**：
   - 严格遵守 `docs/standards/html-assets.md`：无内联 `<style>` / `<script>`、无外部 URL、动态文本一律 `textContent` 防 XSS、全部用户可见文案英文；
   - 接入 `settings.js` 统一的 `actionBars.openclaw`（Save / Reset 脏检查条），前端提供 `Clear Token` / 保留占位提示语义与 `Live Gateway Overview` 只读看板。

#### 关键代码

```javascript
// assets/settings_openclaw.js (脱敏表单与 Clear/Preserve Token 语义)

function openclawValues() {
  return {
    enabled: document.getElementById('openclaw-enabled').checked,
    gateway_url: document.getElementById('openclaw-url').value.trim(),
    auth_token: document.getElementById('openclaw-token').value.trim(),
    clear_token: openclawClearToken,
    default_agent: openclawAgentSelect ? openclawAgentSelect.value() : '',
    in_app_alerts: document.getElementById('openclaw-in-app-alerts').checked,
    desktop_notifications: document.getElementById('openclaw-desktop-notify').checked,
    background_connect: document.getElementById('openclaw-bg-connect').checked
  };
}
```

---

## 4. 本机 OpenClaw 测试环境配置计划（仅本地联调，绝不入库）

实测当前本机 `~/.openclaw/openclaw.json` 已存在 `models.providers.google`（`api: "google-generative-ai"`、`baseUrl: "https://generativelanguage.googleapis.com/v1beta"`、`id: "gemini-3.8-flash"`），`agents.defaults.model.primary = "google/gemini-3.8-flash"`。执行联调前：
1. 备份现有 `~/.openclaw/openclaw.json` 及 `~/.openclaw/agents/*/agent/auth-profiles.json`（保留 `.bak`）；
2. 将用户提供的 Google API Key（`<USER_PROVIDED_GEMINI_API_KEY>`，**严禁写入仓库任何代码、配置或文档**）写入本机 OpenClaw Google 原生认证凭据，并核对 `models.providers.google` 与全部 Agent（`main / lily / lucy / amy`）均指向 `google/gemini-3.8-flash`；
3. 重启/重载本机 OpenClaw Gateway，实测 `openclaw agent --agent main -m "ping"` 确认原生 Gemini 3.8 Flash 真实响应正常，再进行 `lx-tui` 全流程端到端联调（聊天、多 Agent、斜杠命令透传与 `@` 提及、跨 Agent CRUD、Rewind/Fork、附件、定时任务通知、设置页热重载）。

---

## 5. 风险与应对

| 风险 | 影响 | 缓解措施 |
| --- | --- | --- |
| `chat` 与 `agent.assistant` 双重推送正文导致重复字 | 助手回复每个字出现两次 | `connect` 握手显式声明 `caps: ["chat-only-assistant-text"]`，并且正文状态机只消费 `chat` 事件的 `delta/replace`（以及无 `delta` 时提取 `final` 载荷），忽略 `agent.assistant` 文本。 |
| `sessions.delete` 删除 `main` 主会话被 Gateway 拒绝 | 用户困惑为何删不掉 | 删除前先检测是否为受保护主会话，直接弹窗格 Toast 提示改用 `/reset`；首轮 `/rewind` 对受保护主会话自动转走 `sessions.reset`；Gateway 返回错误时映射为友好提示。 |
| OpenClaw Gateway 重启、断连或流式离场 | 流中断、在途 RPC 丢失或 `Streaming` 状态卡死 | `run_active_session` 退出前排空全部在途 `pending` RPC 并发射 `RpcFailed`；`ws_tx.close()` 包裹 `500ms` 超时；`reset_session_view` 与模式/会话切换统一复位 `RequestState::Idle` 与 `active_run_id`；重连后自动恢复 `sessions.subscribe`。 |
| 大文件、FIFO 管道或文件夹超过 WS 25 MiB 上限或阻塞读盘 | OOM、阻塞线程或连接被强制断开（close 1009） | 读盘前先做 `meta.is_file()` 与 `meta.len()` 预校验，仅普通文件且在 `hello-ok.policy.attachments` 与 `maxPayload - 512 KiB` 双重预算内才读取并 base64 打包，其余降级为本机路径引用文本。 |
| `Cargo.toml` 新增依赖与编译体积 | 依赖冲突或 TLS 栈重复 | 选用 `tokio-tungstenite` 默认关闭 native-tls、复用已有 `rustls`（或仅启用 `connect` + `rustls-tls-webpki-roots`），不引入 OpenSSL。 |
| 本机 API Key / Auth Token 泄露风险 | 凭据进入 git 历史、进程权限或设置接口 | API Key 只写本机 `~/.openclaw/` 凭据文件；`save_openclaw_to` 对临时文件先收紧 `0600` 再原子替换；`GET/PUT /api/openclaw` 全量脱敏 `auth_token`；文档/测试一律使用占位符。 |
