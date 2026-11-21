# Automation 局域网多主机 OpenClaw、Notice 通知中心与底部 Todo 居中 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/lx-automation-lan-openclaw-notice-and-todo/`
- **关联任务清单**：[`task.md`](task.md)
- **关联评审报告**：[`review.md`](review.md)
- **基线与规范参考**：
  - [`docs/feature/lx-automation-openclaw/design.md`](../lx-automation-openclaw/design.md)（首版单机 OpenClaw 接入基线）
  - [`docs/standards/project-directory-structure.md`](../../standards/project-directory-structure.md)
  - [`docs/standards/code-writing-standards.md`](../../standards/code-writing-standards.md)
  - [`docs/standards/tui-design-requirements.md`](../../standards/tui-design-requirements.md)
  - [`docs/standards/html-assets.md`](../../standards/html-assets.md)
- **当前状态**：**已合入 `dev`（merge commit `6ebf411a`）**；工作树 `.worktrees/lan-openclaw-notice-todo`、分支 `feat/lan-openclaw-notice-todo` 及其隔离开发库均已移除，P1–P3 全量评审修复与合并后定向验证通过
- **需求范围**：
  1. **局域网多主机 OpenClaw 支持**：支持本机 + 多台局域网电脑的 OpenClaw Gateway 并行连接、Ed25519 设备身份签名与一次性配对审批、Web 设置页多主机管理与一键导入探测、TUI 分组 `/agent` 一键选择「电脑 + Agent」、两级 `/resume` 主机→会话切换、统一懒创建会话、默认按需建连（`background_connect: false`），以及面向远程主机的 `@文件 / @图片 / @文件夹` 智能传输与防失真链路；
  2. **OpenClaw 通知中心与居中管控模态**：取消独立窗口顶部自动弹出的单槽 `OpenClawAlert` 横幅，统一收纳至 `n notice` 与大尺寸手风琴模态 `Overlay::OpenClawNotice`；将 OpenClaw `/tasks` 三标签管控面板升级为居中大模态 `Overlay::OpenClawTasks`（对齐 `@` 面板视口滚动语义、轻高亮悬停、单点选中/二次点击触发、标准 thumb 拖拽滚动条与终态失败任务信息修正），同时消除切入 Automation 时的欢迎页引导卡闪现并常驻 `Send: <Mode>` 指示；
  3. **右栏 Prompt 底部固定 Todo 栏内容块整体居中**：在 `src/ui/right_panel/prompt/todo_bar.rs` 中将单条与聚合组 Todo 内容按整块水平居中，保持顶部分割线、折行宽度、CJK 裁剪与整块命中不变，并同步更新规范文档。

---

## 0. 现状核实与根因分析（CodeGraph + Codebase Memory + OpenClaw 2026.9.3 源码实测）

### 0.1 截图自动弹窗的精确来源分析

截图中的顶置弹窗：

```text
┌──────────────────────────────────────────────────────────────────────────┐
│ ◆ skill-collection-review-lily                          [ ↵ Open ] [ × ] │
│ The model did not produce a response before the model idle timeout.      │
│ Please try again, or increase `models.providers.<id>.timeoutSeconds` f…  │
└──────────────────────────────────────────────────────────────────────────┘
```

代码链路核实如下：

| 环节 | 代码位置 | 核实结论 |
| --- | --- | --- |
| **状态存储** | `src/app/state.rs:298`、`src/app/state/openclaw.rs:182-191` | 全局单槽位 `AppState.openclaw_alert: Option<OpenClawAlert>`（`id / title / body / session_key / agent_id / created_at / expires_at / hovered`），不是 Toast 也不是 `Overlay`。 |
| **真正触发源** | `src/openclaw/events.rs:600-650` → `src/app/update/chat/openclaw/events.rs:196-262` → `src/app/update/chat/openclaw_tasks.rs:458-605` | 仅两类 Gateway 广播会触发 `route_notification`：① **`cron` 事件**（`action == "finished"` 且 `summary` 非空）；② **`task` 事件**（状态首次跃迁至 `completed / done / failed / error`，按 `prev_status != next_status` 去重）。普通聊天回复 `session.message` 在 `on_openclaw_session_message` 为空实现，不触发弹窗。截图文案即远端定时任务/后台任务的 `summary` 原文。 |
| **渲染与点击** | `src/ui/main_content/lx/openclaw_tasks.rs:706-869`、`src/ui/mod.rs:141`、`src/ui/standalone.rs:75`、`src/event/mouse/press.rs:88-108` | 独立渲染在模态之上、全局 Toast 之下；`box_w` 上限 76、正文限 2 行（超出直接截断成 `f…`）；鼠标点击在 `overlay.is_some()` 前抢先拦截。 |
| **现存缺陷** | `openclaw_tasks.rs:584-598`、`press.rs:88-108` | ① 单槽覆盖：12s TTL 内第 2 条提醒直接覆盖丢弃第 1 条；② 仅在 `state.standalone_lx && in_app_alerts` 渲染，工作区多窗格模式被静默吞掉；③ `[ ↵ Open ]` 无键盘处理，按回车会落入输入框；④ 仅 2 行正文导致超时报错永远看不全。 |

### 0.2 局域网远程 OpenClaw 的实测协议阻断点

对本机 `OpenClaw 2026.9.3` 源码（`node-connect-reconcile-*.mjs`、`message-handler-*.mjs`、`device-auth-*.mjs`、`device-identity-*.mjs`、`ed25519-signature-*.mjs`、`chat-attachments-*.mjs`）与 `lx-tui` 现有实现逐一比对，确认远程连接存在 **7 处硬阻断**：

1. **非 loopback 强制 Ed25519 设备身份与配对（最关键）**：
   - 现状 `src/openclaw/client.rs:163` 移除 `Origin` 头仅在本机回环命中 `shouldSkipLocalBackendSelfPairing()`；
   - 实测 OpenClaw 源码 `message-handler-*.mjs:926-937, 1108-1111`：当 `pairingLocality === "remote"` 且连接未携带 `device` 签名对象时，服务端执行 `clearUnboundScopes()` 将 `scopes` 置空或直接返回 `NOT_PAIRED` / `DEVICE_IDENTITY_REQUIRED`，导致所有 RPC（`agents.list` / `sessions.list` / `chat.send` / `tasks.list`）均因无权限失败；
   - 正确解法：本地生成并持久化一套 Ed25519 设备密钥对，使用 `v3` 签名载荷回签 `connect.challenge.nonce`，首次连新远端主机时解析 `NOT_PAIRED` / `PAIRING_REQUIRED` 中的 `requestId` 引导用户在远端审批一次，审批成功后保存该主机颁发的 `deviceToken` 实现后续免配对直连。
   - 依赖零增量：`Cargo.lock` 中已存在 `ring = "0.17.14"`（由 `rustls` 引入），`Cargo.toml` 显式声明 `ring = "0.17"` 即可直接使用 `ring::signature::Ed25519KeyPair` + 已有的 `sha2 = "0.10"`，**零新增传递依赖**。
2. **单配置与单客户端硬编码**：
   - `OpenClawSettings` 仅有单值 `gateway_url: String`；`AppState` 仅有单个 `openclaw: OpenClawRuntimeState`；`OpenClawBridge` 仅持有单个 `OpenClawClient`；
   - `resolve_connection_params_with_detection` 仅在 URL 等于默认本机 URL 时允许 `auth.mode == "none"` 空 token，远程空 token 直接判 `NotConfigured`；
   - `Auto-detect` 会直接把 `gateway_url` 覆盖回 `ws://127.0.0.1:<port>`。
3. **会话与事件缺少 `gateway_id` 维度**：
   - 现状 `LxChat.session_id` 格式为 `openclaw:<sessionKey>`，多台主机都有 `agent:main:main` 等同名 key，若不引入 `gateway_id` 命名空间必然碰撞串线。
4. **远程附件降级成无效本机路径**：
   - 实测 OpenClaw `chat-attachments-*.mjs:185-298`：`chat.send` 原生支持 `attachments: [{ type: "image"|"file", mimeType, fileName, content: "<base64>" }]`，图片上限 `6 MiB`（≤2 MiB 直传视觉模型、2–6 MiB 落远端 `media://inbound/<id>`），任意文件上限 `~18.5 MiB`（自动落盘到远端并附加 `[media attached: media://inbound/<id>]`）；
   - 但现状 `src/openclaw/attachments.rs` 对超限图片、超限文件与文件夹一律降级为 `[Referenced local file/folder: /Users/...]`，并且出站正文原样保留 `@[refer-file](/Users/...)`——远端电脑根本读不到本机路径。
5. **底栏右侧空间与 `n notice` 集成**：
   - `src/ui/main_content/lx/status.rs:517-603` 的 `layout_openclaw` 当前右侧仅预留 `openclaw_indicator`，需增加 `openclaw_notice` 独立矩形与降级规则，并与左侧可点击 `Host / Agent` 标签协调宽度。
6. **生产文件体积预警**：
   - `src/ui/main_content/lx/openclaw_tasks.rs` 当前已接近 900 行，删除原顶部 `draw_alert_banner` 后反而瘦身至 ~700 行，新 Notice 模态独立落于 `src/ui/overlay/openclaw_notice.rs`，确保全仓库零文件超过 1000 行上限。
7. **右栏 Prompt 底部 Todo 左对齐现状**：
   - `src/ui/right_panel/prompt/todo_bar.rs:149-160` 固定从 `area.x + 1` / `area.x + 4` 起绘；命中测试 `frame.rs:547-565` 返回整块 `split.todo_text`，不依赖文字 x 坐标。

---

## 1. Grill Me 已确认决策汇总

| 编号 | 决策维度 | 确认结论 |
| --- | --- | --- |
| **D1** | 多主机连接拓扑 | **多主机配置 + 并行保活**：`openclaw.json` 维护多台主机列表（保留默认 `local`），所有 `enabled == true` 的主机在后台各自维护独立 WS 客户端（受 `background_connect \|\| has_automation_pane_for_host` 激活控制）；每个 Automation 窗格独立绑定 `(gateway_id, agent_id)`，互不干扰。 |
| **D2** | 远程主机配置、一键导入与配对鉴权 | **Web 设置页集中管理 + 自动 Ed25519 设备身份与配对 + 局域网一键导入**：保留本机 `Local` 与 `Auto-detect`；新增「Quick Import Remote Host」入口，用户输入 IP/主机 + 端口 + Token（或粘贴 `host:port` / JSON 片段）后一键发起实时探测：自动校验连通性、检测当前设备是否已配对、拉取远端版本与 Agent 列表；已配对直接导入并保存，未配对直接展示 `requestId` 与可复制审批命令 `openclaw devices approve <requestId>`，支持审批后原地复检完成导入。 |
| **D3** | TUI 选择「电脑 + Agent」 | **升级 `/agent` 面板按主机分组一步切换**：在 `/agent` 面板内按主机分组列出所有已连接主机的 Agent（输入关键词同时模糊匹配主机名与 Agent 名），选中回车一步切换当前窗格的 `(gateway_id, agent_id)`；同时底栏左下角 `Host/Agent` 标签可点击直接打开同一面板；`/resume` 与 `/tasks` 同步标注主机来源。 |
| **D4** | 远程 OpenClaw `@文件 / @图片 / @文件夹` 策略 | **智能适配 + 严格防失真（按主机是否 loopback 分流）**：① 限额内图片/文件走 base64 直传，且出站文本将本机绝对路径改写为 `[Attached file/image: <name>]`；② 超 `6 MiB` 大图在内存自动等比缩放/重编码至 `6 MiB` 内上传（不改动磁盘原图）；③ `@文件夹` 自动收集目录树 + 限额内 UTF-8 文本/源码打包为单份 `<dir>.bundle.txt` 上传；④ 超 `18.5 MiB` 大文件、纯二进制/超限目录或超出 WS 25 MiB 帧预算时，**明确阻止发送并保留草稿、弹窗格错误 Toast**，绝不静默发远端读不到的本机路径。本机 loopback 网关继续保留原有本机路径降级兜底。 |
| **D5** | Notice 通知收纳与生效范围 | **彻底取消顶部自动弹窗横幅，统一收纳至 Notice 列表**：移除 `state.openclaw_alert` 与 `draw_alert_banner`；所有本机和局域网主机的 `cron` 完成摘要与 `task` 终态通知，在**独立 `lx` 模式与工作区多窗格模式**下统一汇入 `state.openclaw_notices`（最新在前，上限 50 条）；失焦时的 OS 原生桌面通知继续按 `desktop_notifications` 开关照常生效。 |
| **D6** | `n notice` 入口与大尺寸手风琴模态交互 | ① Automation 输入框下方右侧排在状态指示器左侧（`3 notice · ● OpenClaw`），`0` 条时隐藏，`>= 1` 条时高亮可点；② 点击打开**大尺寸居中模态** `Overlay::OpenClawNotice`（宽约 85% 上限 108 列、高约 75% 上限 36 行）；③ 手风琴列表：未选中项 2 行紧凑预览，**选中项自动展开完整正文**并在项内露出 `[ Open ]` 与 `[ × ]`；④ 点 `Open`（或 `↵`）关闭模态、立即删除该条并扣减计数，精准切到对应**主机 + Agent**：有 `session_key` 且非无会话错误时打开原会话（远端若不存在则回退新建会话），无会话错误通知（如超时未生成会话）则在该主机该 Agent 下新建会话；⑤ 点 `[ × ]`（`d`/`⌫`）删单条、点 `Clear all`（`c`）全清，均即时移出列表并更新计数。 |
| **D7** | 右栏 Prompt 底部 Todo 居中 | **内容块整体居中 + 顶部分割线保持原样**：`├todo · [ ] · P(n)───[▼]┤` 分割线不改；下方单条或聚合组按实际内容块最宽视觉列计算统一起始 `block_x`，整块居中（聚合组 `┌─ / ├─ / └─` 树形竖线严格垂直对齐）；不改 `bound_todo_layout` 折行宽度、不改整块命中区 `prompt_todo_body_rect`，保留宽字符裁剪与整行 hover 底色，并同步更新 `docs/standards/tui-design-requirements.md`。 |
| **D8** | 默认按需建连与零闪烁切换 | **`background_connect` 默认 `false` + 进 Automation 激活全部启用主机 + 瞬态 `Connecting` 零跳变**：未打开任何 Automation 窗格时零 WS 连接；一旦进入任意 Automation 窗格，自动激活全部启用主机并在 `set_lx_entry` 首帧将休眠/未注册主机预置为 `Connecting`；欢迎页在 `Connecting` 期间不弹引导卡（仅底栏显示 `◐ Connecting...`），消除引导框闪现与布局跳变；Web 设置页将按需挂起主机以中性徽标展示为 `Idle (on demand)`。 |
| **D9** | 两级 `/resume`、懒创建会话与常驻 `Send: <Mode>` | ① Automation `/resume` 先展示启用主机列表（`SlashPanel::OpenClawResumeHost`，含 `host:port` 与实时连接状态，连接变化即时刷新），回车进入该主机的会话列表（去掉冗余主机前缀，`Esc` 退回第一级）；② `/new` 与 Notice 空回退统一改为懒创建（只清视图，首次发送时携带 `attempt_id` 建会话并清空输入，回执自动补打 `model_override`）；③ 输入框右下角常驻简洁 `Send: <Mode>`（去掉快捷键后缀，可点击或无面板打开时按 `Shift+Tab` 切换）。 |
| **D10** | OpenClaw `/tasks` 升级为居中大模态弹窗 | 移除行内 `SlashPanel::OpenClawTask`，改用居中大模态 `Overlay::OpenClawTasks`（顶边框内粗体标题 `OpenClaw` + 3 标签与作用域胶囊 + 1 行呼吸区 + 列表 + 右对齐动态 `esc` 提示）；滚轮与滚动条（支持 thumb 拖拽与轨道定位）仅移动显式视口 `viewport` 不拖动选中项；悬停仅铺轻高亮 `Indexed(236)`，单击选中保持视口静止、二次点击或 `Enter` 激活；终态/失败任务不再泄漏 `progressSummary`（`"Running automation."`），改显相对时间与真实错误/状态。 |

---

## 2. 模块结构与文件变更清单

严格遵守 `docs/standards/project-directory-structure.md` 的依赖方向与单文件 `< 1000` 行红线（测试文件与生产子模块镜像组织）：

```text
Cargo.toml                                         [改] 显式声明 `ring = "0.17"`（已在 Cargo.lock，零新增传递依赖）

src/
  config/
    openclaw.rs                                    [改] 升级为多主机配置 `OpenClawSettings` + `OpenClawGatewayProfile`、
                                                        向后兼容旧单机 JSON 迁移、`is_loopback_gateway_url`、多主机校验
    openclaw/
      device.rs                                    [增] `OpenClawDeviceIdentity`（`config/openclaw_device.json`，0600 原子写、
                                                        Ed25519 密钥对加载/生成、SHA-256 指纹与 base64url 公钥导出）
      tests.rs                                     [改] 增补多主机序列化、旧版单机迁移、URL loopback 判定、设备密钥 0600 持久化单测

  openclaw/
    mod.rs                                         [改] 导出 `device`、`GatewayId`、`PairingRequiredInfo`、`ProbeOutcome` 等
    protocol.rs                                    [改] `build_connect_request` 支持 `device` 签名块与 `auth.deviceToken`；
                                                        新增 `OpenClawDisconnectReason::PairingRequired { request_id, device_id }`；
                                                        `HelloOk` 解析 `auth.deviceToken`；新增 `GatewayId` 类型别名
    protocol/
      parsers.rs                                   [改] 解析 `hello-ok.auth.deviceToken`、`error.details.requestId` / `PAIRING_REQUIRED`
    device.rs                                      [增] `build_device_auth_payload_v3` + `sign_connect_challenge`（严格对齐 OpenClaw v3）
    events.rs                                      [改] `GatewayOpenClawEvent { gateway_id, event }` 包装；`OpenClawEvent::DeviceTokenIssued`
    client.rs                                      [改] 握手自动携带 Ed25519 设备签名（本地与远程统一），提取并上报 `PairingRequired` 与 `deviceToken`；
                                                        支持按主机配置 `device_token` 回退共享 `auth_token`
    probe.rs                                       [改] 升级 `probe_gateway` 返回结构化 `OpenClawProbeResult`（已连接/已配对、等待配对+requestId、
                                                        鉴权失败、不可达、远端 agents/default_agent/version），供 Test 与 Quick Import 复用
    attachments.rs                                 [改] 区分 `AttachmentTransportMode::{Local, Remote}`，委托 `remote.rs` 处理远程模式
    attachments/
      remote.rs                                    [增] 远程附件管线：出站本地路径改写、>6MiB 大图内存等比缩放重编码、
                                                        `@folder` 结构化文本包（`.bundle.txt`，复用 `ignore`）、超限严格阻断
    tests.rs & tests/
      device_tests.rs                              [增] Ed25519 v3 签名向量、`PAIRING_REQUIRED` 解析、`hello-ok.auth.deviceToken` 单测
      remote_attachments_tests.rs                  [增] 远程路径改写、大图自动缩放压缩、`@folder` 打包与超限拦截单测

  app/
    effects.rs                                     [改] OpenClaw Effect 全量携带 `gateway_id: String`；新增 `PersistOpenClawDeviceToken`
    overlay.rs                                     [改] 新增 `OverlayKind::OpenClawNotice`、`Overlay::OpenClawNotice(OpenClawNoticeDialog)`
    overlay/
      openclaw_notice.rs                           [增] `OpenClawNoticeDialog` 状态、选中/展开索引、滚动窗口钳制
    state.rs                                       [改] `AppState` 移除 `openclaw_alert`；新增 `openclaw_notices: VecDeque<OpenClawNotice>`
    state/
      openclaw.rs                                  [改] `OpenClawRuntimeState` 升级为多主机注册表 `gateways: BTreeMap<String, OpenClawGatewayRuntime>`
                                                        + 兼容聚合视图与辅助查询；定义 `OpenClawNotice` / `OpenClawNoticeKind`
      lx/openclaw.rs                               [改] `LxOpenClawState` 新增 `selected_gateway: String`、`pending_load_gateway_id`；
                                                        会话 ID 命名空间 `openclaw:<gateway_id>:<sessionKey>`（兼容旧 `openclaw:<key>`）；
                                                        `OpenClawAgentPanel` 升级为按主机分组条目 `GroupedAgentRow`
    update/
      pane/entry.rs                                [改] `set_openclaw_target(state, pane, gateway_id, agent_id)` 原子切换主机+Agent
      chat/
        slash.rs                                   [改] `/agent` 回车切换到 `(gateway_id, agent_id)`
        openclaw.rs                                [改] 发送消息按当前窗格 `selected_gateway` 路由，远程模式下调用远程附件校验与路径改写
        openclaw/
          events.rs                                [改] 消费 `GatewayOpenClawEvent`，按 `gateway_id` 分流至对应主机运行态；持久化 `DeviceTokenIssued`
          history.rs                               [改] 跨主机 `/resume` 原子提交 `(gateway_id, agent_id, session_key)`
          rpc_results.rs                           [改] 合并/路由多主机 RPC 回执；会话不存在时支持 Notice Open 优雅降级新建会话
          session.rs                               [改] 分组 `/agent` 构建（跨全部已连接主机）、跨主机 `/resume`、新建会话按 `selected_gateway` 路由
          tests.rs & {history,regression,tasks}_tests.rs [改] 同步多主机路由、分组 `/agent`、Notice 队列/Open 降级与单删/全清单测
        openclaw_tasks.rs                          [改] 重写 `route_notification` 写入 `state.openclaw_notices`（全模式统一生效，不再写顶部横幅）；
                                                        移除旧 `jump_to_openclaw_alert`/`dismiss_openclaw_alert`/`tick_openclaw_alert`；
                                                        新增 `open_openclaw_notice_modal` / `open_notice_item` / `dismiss_notice_item` / `clear_all_notices`
        openclaw_notice.rs                         [增] Notice 模态键盘/鼠标更新处理（上下移动、回车 Open、d/Backspace 单删、c 全清、Esc 关闭）

  event/
    mod.rs & dispatch.rs                           [改] `AppEvent::OpenClaw(GatewayOpenClawEvent)`；移除 `tick_openclaw_alert`
    standalone.rs                                  [改] 同步多主机桥接、OSC 标题 `lx-automation:<host>/<agent>`、移除顶部横幅逻辑
    chat/openclaw.rs                               [改] `OpenClawBridge` 升级为多主机连接池 `HashMap<String, ManagedGatewayClient>`；
                                                        发送附件时按 `is_loopback_gateway_url` 走 `Local` 或 `Remote` 打包管线，远程拦截失败回投 Toast 保留草稿；
                                                        新增 `PersistOpenClawDeviceToken` 写回 `openclaw.json`
    key.rs                                         [改] 接入 `Overlay::OpenClawNotice` 按键路由
    mouse/
      press.rs                                     [改] 移除顶部 `openclaw_alert_rect` 拦截；接入 `Overlay::OpenClawNotice` 点击（项选中/Open/×/底栏按钮/外部关闭）
      hover.rs                                     [改] 移除 `openclaw_alert` hover；接入 `Overlay::OpenClawNotice` 项/按钮 hover 与底栏 `n notice` / Agent 标签 hover
      wheel.rs                                     [改] 接入 `Overlay::OpenClawNotice` 鼠标滚轮滚动
      press/lx.rs                                  [改] 底栏左侧 `Host/Agent` 点击打开 `/agent` 面板；底栏右侧 `n notice` 点击打开 `Overlay::OpenClawNotice`

  ui/
    mod.rs & standalone.rs                         [改] 移除 `draw_alert_banner` 调用与光标遮挡判断
    text/openclaw.rs                               [改] 新增英文文案：分组主机、配对提示、远程附件报错、`n notice`、Notice 模态标题与按钮
    style/lx.rs                                    [改] 新增 `openclaw_notice_badge`、`openclaw_host_badge`、`openclaw_pairing_badge` 语义样式
    overlay.rs                                     [改] 挂载 `mod openclaw_notice` 并接入 `Overlay::OpenClawNotice` 渲染
    overlay/
      openclaw_notice.rs                           [增] 大尺寸 Notice 手风琴模态渲染与精确命中函数（`notice_modal_layout`、`notice_hit`、`render_openclaw_notice`）
      openclaw_notice/tests.rs                     [增] 模态大尺寸几何、手风琴展开高度、滚轮窗口、`Open`/`×`/`Clear all` 命中单测
    main_content/lx/
      status.rs                                    [改] `StatusLayout` 新增 `openclaw_agent_pill` 与 `openclaw_notice` 矩形；底栏左显 `Host/Agent`，右显 `n notice · ● OpenClaw`
      openclaw_hit.rs                              [改] 导出 `openclaw_notice_hit` 与 `openclaw_agent_pill_hit`
      slash.rs                                     [改] `/agent` 面板支持分组标题行与 `Host · Agent` 展示
      brand.rs                                     [改] 未连接引导卡支持 `PairingRequired` 诊断态（展示 `requestId` 与审批命令提示）
      openclaw_tasks.rs                            [改] 移除顶部 `draw_alert_banner` 相关 ~170 行代码；`/tasks` 行与作用域显示所属主机
    right_panel/prompt/
      todo_bar.rs                                  [改] 新增 `compute_todo_block_x` 实现单条与聚合组内容块整体居中
      todo_bar/tests.rs                            [改] 更新原有左对齐断言为居中断言，补充单条、多行、聚合组与 CJK 居中单测

  settings/
    service.rs                                     [改] `OpenClawRuntimeSummary` 升级为多主机摘要列表（含配对状态与 `request_id`）
    service/openclaw.rs                            [改] 新增 `POST /api/openclaw/import-probe`、`POST /api/openclaw/test` 按 `gateway_id` 回退令牌；
                                                        多主机 `GET/PUT /api/openclaw` 全量脱敏 `auth_token` 与 `device_token`

assets/
  web.html                                         [改] `#view-openclaw` 升级为多主机列表 + 主机编辑器 + Quick Import Remote Host 卡片
  settings.css                                     [改] 多主机卡片、配对状态徽章与 Quick Import 面板样式（纯 CSS 变量，无外链）
  settings_openclaw.js                             [改] 多主机 CRUD、单主机 Test Connection、Quick Import 探测/配对命令一键复制与原地复检

tests/
  web_assets.rs                                    [改] 同步校验 `#view-openclaw` 新增 DOM ID 与 `settings_openclaw.js` 语法契约

docs/standards/
  tui-design-requirements.md                       [改] 同步更新 Prompt 底部固定 Todo 栏规范：内容块整体居中（保留顶部分割线与整块命中）
```

---

## 3. 核心设计详解与关键代码

---

### 3.1 多主机配置模型、向后兼容迁移与 Ed25519 设备身份（`src/config/openclaw.rs` & `src/openclaw/device.rs`）

#### 关键点

1. **多主机配置结构与旧配置无缝迁移**：
   - `config/openclaw.json` 新增 `gateways: Vec<OpenClawGatewayProfile>` 与 `default_gateway: String`（默认 `"local"`）；
   - **向后兼容**：反序列化时若发现旧版平面字段（如存在顶层 `gateway_url` 且 `gateways` 为空），自动迁移为一条 `id = "local"`、`name = "Local"` 的 profile，升级零破坏；
   - 每台主机 profile 包含：`id`（稳定短 slug，如 `"local"` / `"lab-mac-mini"`）、`name`（用户可读主机名）、`enabled`、`gateway_url`、`auth_token`（共享令牌）、`device_token`（配对后服务端颁发的设备令牌，优先用于后续重连）、`default_agent`、`allow_empty_token`（允许无鉴权局域网网关显式放行）。
   - 全局通知与行为设置仍保留在顶层：`enabled`（总开关）、`desktop_notifications`、`in_app_alerts`（控制 Notice 列表高亮/收纳，默认 `true`）、`background_connect`。
   - **脱敏与权限**：`openclaw.json` 与 `openclaw_device.json` 均走「临时文件先 `0o600` 再 `rename_over`」原子写入；HTTP API 绝不返回 `auth_token` 与 `device_token` 明文，改以 `has_token` / `token_preview` / `has_device_token` 表达。
2. **本机 / 远程判定纯函数 `is_loopback_gateway_url(url)`**：
   - 解析 `ws://` / `wss://` 主机段，判断主机为 `127.0.0.1`、`localhost`、`::1`、`[::1]` 或 `127.x.x.x` 时返回 `true`（本机），其余任意局域网 IP / 主机名返回 `false`（远程）；
   - 该函数同时作为 ① 是否允许回退 `~/.openclaw/openclaw.json` 本机探测、② 是否免配对提示、③ 附件打包走 `Local` 还是 `Remote` 管线的**唯一真源**。
3. **Ed25519 设备身份与 OpenClaw 2026.9.3 `v3` 签名协议**：
   - 首次连接任意 OpenClaw 时加载 `~/.lx-t[-dev]/config/openclaw_device.json`；若缺失则使用 `ring::signature::Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())` 生成并原子写入（`0o600`）；
   - 严格对齐 OpenClaw 源码 `device-identity-*.mjs` 与 `ed25519-signature-*.mjs`：
     - `raw_pub = keypair.public_key().as_ref()`（固定 32 字节）；
     - `device_id = hex_lower(sha256(raw_pub))`；
     - `public_key = base64url_nopad(raw_pub)`；
     - 签名明文严格按 `buildDeviceAuthPayloadV3` 拼接：
       `v3|{deviceId}|{clientId}|{clientMode}|{role}|{scopes_csv}|{signedAtMs}|{signatureToken}|{nonce}|{platform_lower}|{deviceFamily_lower}`
       其中 `signatureToken` 为本次握手发送的 `auth.token ?? auth.deviceToken ?? ""`，`platform_lower` 为当前 OS（如 `"darwin"` / `"linux"` / `"windows"`），`deviceFamily_lower` 为 `"desktop"`；
     - `signature = base64url_nopad(keypair.sign(payload.as_bytes()).as_ref())`；
   - 握手成功后，若 `hello-ok.auth.deviceToken` 非空且与本地记录不同，客户端发出 `OpenClawEvent::DeviceTokenIssued { device_token }`，由事件层异步持久化回对应主机的 `OpenClawGatewayProfile.device_token`；
   - 若远端返回 `NOT_PAIRED` / `PAIRING_REQUIRED`，解析 `error.details.requestId` 映射为 `OpenClawDisconnectReason::PairingRequired { request_id, device_id }`，**暂停无意义高频重连**（改为低频轮询 5s 或等待用户点 Re-check / Retry），避免触发服务端认证限流 `AUTH_RATE_LIMITED`！

#### 关键代码

```rust
// src/config/openclaw.rs (多主机配置模型与向后兼容迁移)

pub const LOCAL_GATEWAY_ID: &str = "local";
pub const DEFAULT_GATEWAY_URL: &str = "ws://127.0.0.1:18789";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawGatewayProfile {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub gateway_url: String,
    pub auth_token: String,
    #[serde(default)]
    pub device_token: String,
    pub default_agent: String,
    #[serde(default)]
    pub allow_empty_token: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawSettings {
    pub enabled: bool,
    pub default_gateway: String,
    pub gateways: Vec<OpenClawGatewayProfile>,
    pub desktop_notifications: bool,
    pub in_app_alerts: bool,
    pub background_connect: bool,
    // 仅用于兼容迁移旧版单机 JSON，写出时跳过。
    #[serde(default, skip_serializing)]
    pub gateway_url: String,
    #[serde(default, skip_serializing)]
    pub auth_token: String,
    #[serde(default, skip_serializing)]
    pub default_agent: String,
}

impl OpenClawSettings {
    /// 反序列化后归一化：旧版单机配置自动迁入 `local` 主机项，保证至少存在 1 条有效配置。
    pub fn normalize(mut self) -> Self {
        if self.gateways.is_empty() {
            let url = if self.gateway_url.trim().is_empty() {
                DEFAULT_GATEWAY_URL.to_string()
            } else {
                self.gateway_url.trim().to_string()
            };
            self.gateways.push(OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.to_string(),
                name: "Local".to_string(),
                enabled: true,
                gateway_url: url,
                auth_token: self.auth_token.trim().to_string(),
                device_token: String::new(),
                default_agent: self.default_agent.trim().to_string(),
                allow_empty_token: false,
            });
        }
        if self.default_gateway.trim().is_empty()
            || !self.gateways.iter().any(|g| g.id == self.default_gateway)
        {
            self.default_gateway = self.gateways[0].id.clone();
        }
        self.gateway_url.clear();
        self.auth_token.clear();
        self.default_agent.clear();
        self
    }

    pub fn gateway(&self, id: &str) -> Option<&OpenClawGatewayProfile> {
        self.gateways.iter().find(|g| g.id == id)
    }
}

/// 唯一真源：判断目标 WebSocket URL 是否指向本机 loopback。
pub fn is_loopback_gateway_url(raw: &str) -> bool {
    let Some(host) = extract_gateway_host(raw) else {
        return false;
    };
    let lower = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    lower == "localhost"
        || lower == "::1"
        || lower.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback())
}
```

```rust
// src/openclaw/device.rs (Ed25519 设备身份与 OpenClaw v3 挑战签名)

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectDeviceProof {
    pub id: String,
    pub public_key: String,
    pub signature: String,
    pub signed_at: i64,
    pub nonce: String,
}

pub fn fingerprint_public_key(raw_pub: &[u8]) -> String {
    let digest = Sha256::digest(raw_pub);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn build_device_auth_payload_v3(
    device_id: &str,
    client_id: &str,
    client_mode: &str,
    role: &str,
    scopes: &[&str],
    signed_at_ms: i64,
    signature_token: &str,
    nonce: &str,
    platform: &str,
    device_family: &str,
) -> String {
    [
        "v3",
        device_id,
        client_id,
        client_mode,
        role,
        &scopes.join(","),
        &signed_at_ms.to_string(),
        signature_token,
        nonce,
        &platform.trim().to_ascii_lowercase(),
        &device_family.trim().to_ascii_lowercase(),
    ]
    .join("|")
}

pub fn sign_connect_challenge(
    keypair: &Ed25519KeyPair,
    nonce: &str,
    signed_at_ms: i64,
    signature_token: &str,
    scopes: &[&str],
) -> ConnectDeviceProof {
    let raw_pub = keypair.public_key().as_ref();
    let device_id = fingerprint_public_key(raw_pub);
    let payload = build_device_auth_payload_v3(
        &device_id,
        "gateway-client",
        "backend",
        "operator",
        scopes,
        signed_at_ms,
        signature_token,
        nonce,
        std::env::consts::OS,
        "desktop",
    );
    let sig = keypair.sign(payload.as_bytes());
    ConnectDeviceProof {
        id: device_id,
        public_key: URL_SAFE_NO_PAD.encode(raw_pub),
        signature: URL_SAFE_NO_PAD.encode(sig.as_ref()),
        signed_at: signed_at_ms,
        nonce: nonce.to_string(),
    }
}
```

---

### 3.2 多主机并行连接池、会话命名空间与分组 `/agent` 选择

#### 关键点

1. **多主机连接池 `OpenClawBridge`（`src/event/chat/openclaw.rs`）**：
   - 将原单客户端 `client: Option<OpenClawClient>` 升级为 `clients: HashMap<String, ManagedGatewayClient>`（键为 `gateway_id`）；
   - `sync_activation(state)` 按 `state.openclaw_config.gateways` 增量对账：
     - 全局 `enabled == true` 且主机 `profile.enabled == true` 且（`background_connect` 或任意 Automation 窗格绑定该主机）→ 启动或 `Reconfigure` 对应客户端；
     - 被删除或禁用的主机 → 发送 `Shutdown` 并从 `clients` 移除，同时清理 `state.openclaw.gateways` 中该主机运行态；
     - 每台主机的 WS 事件均包装为 `GatewayOpenClawEvent { gateway_id, event }` 推回主事件循环，避免任何跨机串线。
2. **多主机运行态 `OpenClawRuntimeState`（`src/app/state/openclaw.rs`）**：
   - 顶层持有 `gateways: BTreeMap<String, OpenClawGatewayRuntime>`，每个 `OpenClawGatewayRuntime` 保持原有全量快照（`status / server_version / policy / agents / models / skills_by_agent / config_mcp_servers / catalog_mcp_by_agent / sessions / tasks / cron_jobs / cron_runs / unread_sessions`）；
   - 提供 `gateway(&self, id: &str)`、`gateway_mut(&mut self, id: &str)`、`any_connected()`、`total_running_count()`、`next_cron_at_ms_across_all()` 等辅助方法，保持单机逻辑最小改动迁移。
3. **窗格级绑定与跨主机防冲突会话 ID**：
   - `LxOpenClawState` 新增 `selected_gateway: String`（默认取 `state.openclaw_config.default_gateway`）与 `pending_load_gateway_id: Option<String>`；
   - `LxChat.session_id` 统一编码为 `openclaw:<gateway_id>:<sessionKey>`：
     - `format_openclaw_session_id(gateway_id, session_key)` → `format!("openclaw:{gateway_id}:{session_key}")`；
     - `parse_openclaw_session_id(id) -> Option<(&str, &str)>`：解析 `gateway_id` 与 `session_key`；对历史两段旧值自动兜底到 `LOCAL_GATEWAY_ID`；
     - `panes_for_session(state, gateway_id, session_key)` 必须同时匹配 `gateway_id` 与 `session_key`，杜绝主机 A 与主机 B 同名 `agent:main:main` 会话互相写入消息！
4. **分组 `/agent` 选择面板与底栏交互**：
   - `OpenClawAgentPanel` 升级为 `entries: Vec<OpenClawAgentPickerEntry>`，每项携带 `gateway_id / gateway_name / gateway_status / is_local / agent: OpenClawAgentInfo`；
   - 打开 `/agent`（或点击底栏左下角 `Host/Agent` 标签）时，按 `config.gateways` 顺序汇聚全部已启用主机（`Local` 优先置顶）：
     - 已连接主机按分组头 `── Local (ws://127.0.0.1:18789) ──` / `── Lab Mac mini (192.168.1.50) ──` 展示其全部 Agent；
     - 支持实时模糊搜索（同时匹配主机名、主机 ID、Agent ID、Agent 名称）；
     - 选中回车调用 `set_openclaw_target(state, pane, gateway_id, agent_id)`：先安全停流、原子更新 `selected_gateway` 与 `selected_agent`、重置视图瞬态、拉取该主机的 Mention 目录（`Skills` / `Mcp`）。
   - **底栏左侧展示**：
     - 仅启用 1 台本机时保持简洁显示 `lily`；
     - 配置了远程主机或当前选中非本机时显示 `Lab Mac mini / coder`（宽度不足时先截断主机名，保证 Agent 名可读），且整个标签区域导出 `openclaw_agent_pill` 命中矩形，单击即展开/收起 `/agent` 分组面板！
   - **`/resume` 与 `/tasks` 多主机适配**：
     - `/resume` 并发向全部已连接主机请求 `sessions.list`，条目按 `<host> / <agent_id>: <title>` 展示，选中后原子切换 `(gateway_id, agent_id, session_key)`；
     - `/tasks` 作用域胶囊支持在 `[Current: <host>/<agent>]` ↔ `[Host: <host>]` ↔ `[All Hosts]` 间切换，任务/定时/Agent 行均标注来源主机短名。

#### 关键代码

```rust
// src/app/state/lx/openclaw.rs (多主机防碰撞会话 ID 编解码)

pub const OPENCLAW_SESSION_PREFIX: &str = "openclaw:";

pub fn format_openclaw_session_id(gateway_id: &str, session_key: &str) -> String {
    format!("{OPENCLAW_SESSION_PREFIX}{gateway_id}:{session_key}")
}

/// 解析 `openclaw:<gateway_id>:<session_key>`；兼容旧格式 `openclaw:<session_key>`。
pub fn parse_openclaw_session_id<'a>(
    session_id: &'a str,
    known_gateways: &[&str],
) -> Option<(&'a str, &'a str)> {
    let rest = session_id.strip_prefix(OPENCLAW_SESSION_PREFIX)?;
    if let Some((first, tail)) = rest.split_once(':')
        && !tail.is_empty()
        && (first == crate::config::openclaw::LOCAL_GATEWAY_ID
            || known_gateways.contains(&first))
    {
        return Some((first, tail));
    }
    Some((crate::config::openclaw::LOCAL_GATEWAY_ID, rest))
}
```

```rust
// src/app/state/lx/openclaw.rs (分组 /agent 面板条目)

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawAgentPickerEntry {
    pub gateway_id: String,
    pub gateway_name: String,
    pub is_local: bool,
    pub agent: OpenClawAgentInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenClawAgentPanel {
    pub query: String,
    pub selected: usize,
    pub all_entries: Vec<OpenClawAgentPickerEntry>,
    pub filtered: Vec<usize>,
    pub current: Option<(String, String)>,
    pub window: PanelWindow,
}
```

---

### 3.3 浏览器设置页多主机管理与「局域网一键导入」（`src/settings/service/openclaw.rs` & `assets/settings_openclaw.js`）

#### 关键点

1. **多主机设置页布局（`assets/web.html` `#view-openclaw`）**：
   - **顶部全局开关区**：`Enable OpenClaw`、`Background Connect`、`In-app Notices`、`Desktop Notifications`；
   - **主机列表区（Hosts）**：卡片式列表展示 `Local` + 所有局域网主机，每张卡片含：
     - 状态圆点 + 主机名 + URL + 实时状态徽章（`Connected (N agents)` / `Pairing Required` / `Auth Failed` / `Offline` / `Disabled`）；
     - 快捷按钮：`Default`（设为默认主机）、`Test`（单机探测）、`Edit`（展开编辑名/URL/Token/默认 Agent/启用开关）、`Delete`（`Local` 不可删，远程主机带二次确认）；
     - 当该主机处于 `Pairing Required` 时，卡片内直接展开**配对指引条**：显示 `Device ID`、`Request ID`、一键复制按钮 `Copy Approve Command`（复制 `openclaw devices approve <request_id>`）和 `Re-check Pairing` 按钮。
   - **一键导入局域网主机卡片（Quick Import Remote Host）**——针对你的补充需求专门设计：
     - **三种超快输入形态（同一表单零学习成本）**：
       1. 分栏填写：`Host / IP`（如 `192.168.1.50` 或 `mac-mini.local`）、`Port`（默认 `18789`）、`Token`（必填，或勾选 `No auth (none)`）、可选 `Name`（留空则自动用主机名/IP 命名）；
       2. 快捷粘贴行（Smart Paste）：支持直接把 `ws://192.168.1.50:18789`、`192.168.1.50:18789` 或从另一台电脑 `~/.openclaw/openclaw.json` 拷出来的 `{ "gateway": { "port": ..., "auth": { "token": ... } } }` JSON 片段粘贴进解析框，自动提取 `host / port / token`；
     - **点击 `Import & Check` 执行一步闭环探测（`POST /api/openclaw/import-probe`）**：
       1. 后端组装规范化 `ws://`（或 `wss://`）地址，使用本机持久化的 `OpenClawDeviceIdentity` 发起 5s 短连接握手探测；
       2. **分支 1 — 已配对且连接成功 (`status: "paired"`)**：直接拉取远端 `server_version`、`agents` 列表、`default_agent`，返回完整导入预览（或勾选「自动添加」后直接落盘保存并触发后台立即建连）；前端显示绿色成功条：`Paired & ready · OpenClaw 2026.9.3 · 4 agents (main, coder, ...)`；
       3. **分支 2 — 连通但尚未配对 (`status: "pairing_required"`)**：Token 校验通过、服务端已生成配对请求，接口返回 `request_id`、`device_id` 与现成命令 `openclaw devices approve <request_id>`；前端原位展示黄色指引卡（带 `Copy Command` 按钮 + `Re-check & Finish Import` 按钮）。用户在远端电脑执行批准后，点一下 `Re-check & Finish Import` 立即完成配对、拿到 `device_token` 并自动导入保存！
       4. **分支 3 — 令牌错误 (`status: "auth_failed"`)** 或 **网络不可达 (`status: "unreachable"`)**：返回精准原因（如远端 gateway 未监听 `0.0.0.0`/LAN、端口被防火墙拦截、Token 不匹配），不写入脏配置。
2. **API 契约（全部受 `token_ok` + 写接口 `origin_ok` 保护，严禁明文回传令牌）**：
   - `GET /api/openclaw` → `{ config: RedactedOpenClawSettings, detected, device_id, runtime_gateways, path }`
   - `PUT /api/openclaw` → 接收多主机配置，对每台主机延续「空 `auth_token` 保留磁盘值、`clear_token: true` 清空、保留已有 `device_token`（若 URL 变更则自动清空旧 `device_token` 触发重新配对）」规则
   - `POST /api/openclaw/detect` → 本机 `~/.openclaw/openclaw.json` 只读探测，**仅作用于 `local` 主机草稿，绝不覆盖任何远程主机**
   - `POST /api/openclaw/test` → `{ gateway_id?, gateway_url, auth_token, allow_empty_token }` → 返回 `OpenClawProbeResponse`（含 `pairing_required` 与 `request_id`）
   - `POST /api/openclaw/import-probe` → `{ host, port, scheme, auth_token, allow_empty_token, name?, auto_save }` → 探测 + 配对检测 + 可选原子入库并返回新 `gateway_id` 与远端 Agent 列表。

#### 关键代码

```rust
// src/openclaw/probe.rs (结构化探测结果，统一服务 Test Connection 与 Quick Import)

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OpenClawProbeOutcome {
    Paired {
        gateway_url: String,
        server_version: Option<String>,
        device_id: String,
        issued_device_token: Option<String>,
        default_agent: Option<String>,
        agents: Vec<String>,
        models_count: usize,
        latency_ms: u64,
    },
    PairingRequired {
        gateway_url: String,
        device_id: String,
        request_id: Option<String>,
        approve_command: String,
        message: String,
    },
    AuthFailed {
        gateway_url: String,
        message: String,
    },
    Unreachable {
        gateway_url: String,
        message: String,
    },
}
```

```rust
// src/settings/service/openclaw.rs (Quick Import 核心处理逻辑)

#[derive(Debug, Deserialize)]
struct ImportRemoteHostRequest {
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    #[serde(default = "default_scheme")]
    scheme: String, // "ws" | "wss"
    #[serde(default)]
    auth_token: String,
    #[serde(default)]
    allow_empty_token: bool,
    #[serde(default)]
    name: String,
    #[serde(default)]
    auto_save: bool,
}
// 1. 拼装并校验 gateway_url（支持 IPv6 自动补 `[...]`）
// 2. 加载/创建本机 OpenClawDeviceIdentity
// 3. 调用 openclaw::probe::probe_gateway(...)
// 4. 若 Paired 且 auto_save == true：在 config_write_lock 下分配唯一 slug gateway_id、
//    写入 auth_token + issued_device_token + default_agent，原子落盘并广播 OpenClawChanged
// 5. 返回脱敏后的探测结果（剔除 issued_device_token 明文，绝不回传前端）
```

---

### 3.4 远程 OpenClaw 的 `@文件 / @图片 / @文件夹` 智能传输管线（`src/openclaw/attachments.rs` & `src/openclaw/attachments/remote.rs`）

#### 关键点

1. **传输模式显式分流**：
   - `AttachmentTransportMode::Local`（`is_loopback_gateway_url == true`）：完全保留现有行为——限额内 base64 直传，超限文件/文件夹降级为 `[Referenced local file/folder: <abs>]` 并弹 Warning Toast。
   - `AttachmentTransportMode::Remote`（`is_loopback_gateway_url == false`）：走严格防失真的远程管线，**绝不向远端发送本机绝对路径降级文本**。
2. **远程管线 4 类输入的处理矩阵**：

| 输入类型 | 判定条件 | 处理逻辑 | 失败 / 超限行为 |
| --- | --- | --- | --- |
| **普通图片**（`@[refer-image]` / `@img.png`） | `size <= policy.max_image_bytes`（默认 6 MiB）且在帧预算内 | base64 编码为 `type: "image"` 附件；出站正文将本机路径改写为 `[Attached image: <file_name>]` | — |
| **超限大图** | `size > policy.max_image_bytes`（且磁盘可读、`size <= 64 MiB` 防炸内存） | 复用 `Cargo.toml` 已有 `image` crate（dev 已设 `opt-level = 3`）在阻塞线程中按阶梯缩放（最大边 `2560 → 1920 → 1440 → 1024`，JPEG 质量 `85 → 75 → 65`，带透明通道先试 PNG 降分辨率再转 JPEG）直到 `<= max_image_bytes` 且适配剩余帧预算；**不修改原图文件**；成功后弹窗格 Info Toast 提示压缩后大小 | 极端超高分辨率/无法解码/压缩后仍超预算 → **阻断本次发送**，保留草稿并弹窗格 Error Toast |
| **普通文件**（代码/文档/PDF/音视频等） | `size <= policy.max_attachment_bytes`（默认 ~18.5 MiB）且 `base64_len <= remaining_wire_budget` | base64 编码为 `type: "file"` 附件（OpenClaw 远端自动落盘并注入 `[media attached: media://inbound/<id>]`）；出站正文将本机路径改写为 `[Attached file: <file_name>]` | 超限文件 / 非普通文件（FIFO、设备）/ 累计超 25 MiB 帧预算 → **阻断本次发送**，保留草稿并弹窗格 Error Toast（明确列出超限文件名与大小上限） |
| **`@文件夹`**（`@[refer-folder]`） | 目录存在 | 使用已有 `ignore::WalkBuilder`（自动遵守 `.gitignore`、跳过 `.git` / `node_modules` / `target` / 二进制文件），设置硬上限：**最多 80 个文件、单文件 ≤ 256 KiB、聚合文本 ≤ `min(2 MiB, remaining_wire_budget / 2)`**；打包成单份结构化 UTF-8 文本附件 `<folder_name>.bundle.txt`（头部附完整目录树 + 每个文件的相对路径与源码块，`mimeType: "text/plain"`），出站正文改写为 `[Attached folder bundle: <folder_name>.bundle.txt (N files)]` | 目录为空/无可读取文本文件/超文件数或体积上限 → **阻断本次发送**，保留草稿并弹窗格 Error Toast（建议改 `@` 具体子目录或单文件） |

3. **出站正文路径改写（防远端模型幻觉）**：
   - 本地聊天历史与输入框仍保留原始 `@[refer-file](/Users/alice/foo.rs)` / `@[refer-image](...)` / `@src/main.rs` 芯片展示，不影响用户本机回看和 `Cmd+点击` 打开；
   - 仅在真正发往远程 Gateway 的 `chat.send.message` 中，将已成功打包为附件的本地路径引用精确替换为 `[Attached file: foo.rs]` / `[Attached image: shot.png]` / `[Attached folder bundle: modal.bundle.txt]`；避免远端 Agent 误以为本机 `/Users/alice/...` 存在于它自己的磁盘上。
4. **错误回滚与草稿保护**：
   - `OpenClawBridge::dispatch` 在 `spawn_blocking` 中执行远程打包；若返回 `RemoteAttachmentError`，**不发送 `chat.send`**，回投 `AppEvent::OpenClawRemoteAttachmentRejected { pane, draft_text, reason }`：撤销本次尚未被服务端受理的乐观用户消息（或推迟到打包成功再提交最终发送态）并还原草稿到输入框，确保用户零内容丢失。

#### 关键代码

```rust
// src/openclaw/attachments/remote.rs (远程附件打包核心契约与结构)

pub const MAX_REMOTE_IMAGE_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_REMOTE_FOLDER_FILES: usize = 80;
pub const MAX_REMOTE_FOLDER_SINGLE_FILE_BYTES: u64 = 256 * 1024;
pub const MAX_REMOTE_FOLDER_BUNDLE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAttachmentFailure {
    pub path: PathBuf,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct PreparedRemoteMessage {
    pub message: String,
    pub attachments: Vec<RpcChatAttachment>,
    /// 被自动缩放压缩过的图片记录 `(file_name, original_bytes, compressed_bytes)`。
    pub compressed_images: Vec<(String, u64, usize)>,
    /// 被打包的文件夹摘要 `(folder_name, included_files, skipped_files)`。
    pub bundled_folders: Vec<(String, usize, usize)>,
}

pub fn pack_remote_attachments(
    raw_message: String,
    paths: &[PathBuf],
    policy: &GatewayPolicy,
) -> Result<PreparedRemoteMessage, Vec<RemoteAttachmentFailure>> {
    // 1. 维护 remaining_wire_budget = policy.max_payload_bytes - FRAME_HEADROOM_BYTES
    // 2. 遍历 paths：
    //    - is_dir()   -> bundle_folder_as_text(path, budget) -> RpcChatAttachment(file, text/plain)
    //    - !is_file() -> push RemoteAttachmentFailure("not a regular file")
    //    - image/* && len > max_image_bytes -> compress_image_to_budget(path, max_image_bytes, budget)
    //    - 普通文件/图片在限额内 -> 读取并 base64 打包，扣减 remaining_wire_budget
    //    - 任意超限/失败 -> 收集到 failures
    // 3. 若 !failures.is_empty() 返回 Err(failures)（原子阻断，不发残缺消息）
    // 4. 全部成功后调用 rewrite_remote_outgoing_paths(raw_message, &path_to_label)
    //    将本机路径引用改写为 [Attached image/file/folder bundle: ...]
}
```

---

### 3.5 OpenClaw Notice 通知中心与大尺寸手风琴模态（`src/app/state/openclaw.rs` & `src/ui/overlay/openclaw_notice.rs`）

#### 关键点

1. **彻底移除顶部自动弹窗横幅**：
   - 删除 `AppState.openclaw_alert`、`OpenClawAlert`、`draw_alert_banner`、`openclaw_alert_rect`、`openclaw_alert_hit`、`tick_openclaw_alert` 及 `press.rs` / `hover.rs` / `ui/mod.rs` / `ui/standalone.rs` 中的全部调用；
   - 保留 `in_app_alerts` 配置项语义（开启时自动收纳到 Notice 列表，关闭时静默忽略应用内 Notice 仅记录日志）。
2. **统一 Notice 队列模型（全主机、全模式）**：
   - `AppState.openclaw_notices: VecDeque<OpenClawNotice>`（容量上限 `MAX_OPENCLAW_NOTICES = 50`，新通知 `push_front`，超出上限自动淘汰最旧项）；
   - `OpenClawNotice` 记录完整跨主机定位上下文：
     - `id: u64`
     - `gateway_id: String`、`gateway_name: String`
     - `kind: OpenClawNoticeKind`（`CronFinished` / `CronFailed` / `TaskCompleted` / `TaskFailed`）
     - `title: String`、`body: String`（完整原文，**不做 2 行截断**）
     - `agent_id: Option<String>`
     - `session_key: Option<String>`
     - `has_target_session: bool`（明确区分「有可打开会话」与「超时/失败无会话」）
     - `created_at_ms: i64`（供相对时间展示 `just now` / `2m ago` / `1h ago`）
   - **触发与静默判定**：
     - `route_notification` 在**独立 `lx` 模式与工作区多窗格模式**下统一生效；
     - 仅当 `state.app_focused && is_actively_viewing_session(state, gateway_id, session_key)`（用户此刻正盯着同一个主机的同一个会话）时静默刷新该会话历史，不入 Notice 队列；
     - 其余情况（无论在看别的主机、别的 Agent、别的终端窗格，还是应用失焦）：只要 `in_app_alerts == true` 就入队 `openclaw_notices`；若同时 `!state.app_focused && desktop_notifications`，照常发 OS 桌面通知。
3. **输入框下方右侧 `n notice` 徽标排版与命中（`src/ui/main_content/lx/status.rs`）**：
   - 排布顺序（自右向左计算预算，保证状态指示器与 `n notice` 都不被挤压错位）：
     - 右侧：`[3 notice] · ● OpenClaw · cron 8m`（或单数 `1 notice`，`0` 条时完全隐藏不占宽度）；
     - 左侧：`[Host / Agent] · Model · Context`；
   - 窄宽度降级顺序：先丢 `Context` → 截断 `Model` → 缩短 `OpenClaw` 状态后缀（丢 `cron`）→ 始终保留 `n notice`（只要有未处理通知）与右侧圆点；
   - 独立命中矩形 `StatusLayout.openclaw_notice: Rect`：单击调用 `update::open_openclaw_notice_modal(state, pane)`，与点击 `● OpenClaw`（打开 `/tasks`）互不干扰。
4. **大尺寸手风琴模态 `Overlay::OpenClawNotice`（严格遵守 `tui-design-requirements.md`）**：
   - **尺寸规范（响应你的要求：宽高更大，便于完整阅读长报错）**：
     - `modal_w = (screen.width as usize * 85 / 100).clamp(64, 108).min(screen.width.saturating_sub(4) as usize)`
     - `modal_h = (screen.height as usize * 75 / 100).clamp(16, 36).min(screen.height.saturating_sub(4) as usize)`
     - 居中绘制，`modal::dim_background` 压暗背景，`widgets::clear::render_buffer` 清底，直角 `style::accent()` 边框，标题嵌在顶边框内粗体：`OpenClaw Notices (N)`，标题下 1 行呼吸区，**无内部水平横线、无 `[✕]`**。
   - **列表项手风琴渲染**：
     - 顶部/列表区内部按 `content_w` 动态计算每条高度，支持顺滑滚动与右侧仅 `▐` 拇指滚动条；
     - **未选中项（固定 2 行 + 1 空行间隔）**：
       - 第 1 行：`  ◆ [Lab Mac mini] skill-collection-review-lily          2m ago`
       - 第 2 行：`    The model did not produce a response before the model idle…`（`style::muted()`）
     - **当前选中项（自动展开全文，最多展开 10 行正文）**：
       - 第 1 行（铺 `style::overlay_selection()` 底色）：`❯ ◆ [Lab Mac mini] skill-collection-review-lily  2m ago  [ Open ] [ × ]`
       - 正文区（2..=11 行，按 `inner_w - 4` 完整自动折行，使用 `style::text()` 清晰可读，若超过 10 行才在末行尾截断 `…`）
       - 元信息尾行（`style::muted()`）：`    Host: Lab Mac mini · Agent: lily · Target: open session`（若无会话则显示 `Target: new session`）
   - **底部实心胶囊操作栏**：
     - 左侧：` ↵ open `（`button_primary`）、` d dismiss `（`button_secondary`）、` c clear all `（`button_danger`）
     - 右侧：` esc close `（`button_secondary`）
   - **精确交互与 Open 跳转闭环**：
     - `↑ / ↓`（或 `j / k` / 鼠标滚轮）：切换选中项，自动展开新选中项全文并同步滚动窗口；
     - 鼠标单击未选中项：选中并展开该项全文（不立即跳走，避免误触）；
     - 鼠标单击选中项的 `[ Open ]`、或底栏 ` ↵ open `、或按 `Enter`：
       1. 关闭模态；
       2. 立即从 `state.openclaw_notices` 移除该条（`n notice` 计数即时 `-1`）；
       3. 定位目标 Automation 窗格（优先打开模态时的源窗格，否则当前焦点 lx 窗格，否则任一 lx 窗格；若工作区无 lx 窗格则弹提示）；
       4. 确保窗格进入 `LxEntry::Automation` 并聚焦，随后调用 `open_notice_target(state, pane, notice)`：
          - 确定目标 `gateway_id = notice.gateway_id`、`agent_id = notice.agent_id.unwrap_or(host_default_agent)`；
          - **情况 A（正常通知且 `has_target_session && session_key.is_some()`）**：切到该 `(gateway_id, agent_id)` 并发起 `Effect::OpenClawLoadHistory { gateway_id, pane, session_key, fallback_create_on_missing: true }`；若远端返回会话不存在，回执自动降级在该 `(gateway_id, agent_id)` 下创建新会话并弹窗格提示；
          - **情况 B（错误/超时通知或 `session_key.is_none()`）**：直接切到 `(gateway_id, agent_id)` 并调用 `new_openclaw_session_on(state, pane, gateway_id, agent_id)` 创建干净新会话；
     - 鼠标单击 `[ × ]`、底栏 ` d dismiss `、或按 `d` / `Backspace`：立即删除当前选中项并扣减计数；若删空则自动关闭模态并回到源窗格；
     - 鼠标单击 ` c clear all ` 或按 `c`：清空全部 `openclaw_notices`（计数归 `0`），关闭模态；
     - 点击模态外部或按 `Esc`：关闭模态（保留未处理 Notice 列表）。

#### 关键代码

```rust
// src/app/state/openclaw.rs (Notice 数据结构)

pub const MAX_OPENCLAW_NOTICES: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenClawNoticeKind {
    CronFinished,
    CronFailed,
    TaskCompleted,
    TaskFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenClawNotice {
    pub id: u64,
    pub gateway_id: String,
    pub gateway_name: String,
    pub kind: OpenClawNoticeKind,
    pub title: String,
    pub body: String,
    pub agent_id: Option<String>,
    pub session_key: Option<String>,
    /// 错误/超时且无有效会话时为 false，点击 Open 将直接在目标主机与 Agent 下新建会话。
    pub has_target_session: bool,
    pub created_at_ms: i64,
}
```

```rust
// src/app/update/chat/openclaw_notice.rs (Open 跳转与跨主机新建会话回退)

pub fn open_notice_by_id(state: &mut AppState, source_pane: Option<PaneId>, notice_id: u64) -> bool {
    let Some(pos) = state.openclaw_notices.iter().position(|n| n.id == notice_id) else {
        return false;
    };
    let notice = state.openclaw_notices.remove(pos).expect("index checked above");
    // 注意：生产代码改用 `let Some(notice) = state.openclaw_notices.remove(pos) else { return false; };`
    state.overlay = None;

    let Some(pane) = resolve_target_automation_pane(state, source_pane) else {
        crate::app::update::show_toast_at(
            state,
            None,
            Toast::warning(text::openclaw::OPENCLAW_ALERT_NO_LX_PANE),
        );
        return true;
    };

    let gateway_id = notice.gateway_id.clone();
    let agent_id = notice
        .agent_id
        .clone()
        .filter(|id| !id.trim().is_empty())
        .unwrap_or_else(|| state.openclaw.default_agent_id_for(&gateway_id, &state.openclaw_config));

    crate::app::update::pane::set_lx_entry(state, pane, LxEntry::Automation);
    state.set_focus(Focus::Panes);

    if notice.has_target_session
        && let Some(session_key) = notice.session_key.as_deref().filter(|s| !s.trim().is_empty())
    {
        open_session_in_automation_pane(
            state,
            pane,
            &gateway_id,
            session_key,
            Some(agent_id.as_str()),
            true, // fallback_new_session_on_missing
        );
    } else {
        crate::app::update::pane::set_openclaw_target(state, pane, &gateway_id, &agent_id);
        super::openclaw::session::new_openclaw_session(state, pane);
    }
    true
}
```

```rust
// src/ui/overlay/openclaw_notice.rs (大尺寸模态几何与手风琴布局)

pub fn notice_modal_rect(screen: Rect) -> Option<Rect> {
    if screen.width < 32 || screen.height < 10 {
        return None;
    }
    let max_w = screen.width.saturating_sub(4);
    let max_h = screen.height.saturating_sub(4);
    let w = (u32::from(screen.width) * 85 / 100)
        .clamp(64, 108)
        .min(u32::from(max_w)) as u16;
    let h = (u32::from(screen.height) * 75 / 100)
        .clamp(16, 36)
        .min(u32::from(max_h)) as u16;
    let x = screen.x.saturating_add(screen.width.saturating_sub(w) / 2);
    let y = screen.y.saturating_add(screen.height.saturating_sub(h) / 2);
    Some(Rect::new(x, y, w, h))
}
```

---

### 3.6 右栏 Prompt 底部固定 Todo 栏内容块整体居中（`src/ui/right_panel/prompt/todo_bar.rs`）

#### 关键点

1. **只改绘制起点 `x`，严禁改动折行预算与垂直高度**：
   - `app/prompt/geometry.rs::bound_todo_layout` 继续按 `content_width - offset` 计算软折行与总行数，保证 `prompt_body_split_with_todo` 高度分配、滚动条总行数和可见行数 100% 稳定无漂移；
   - `frame.rs::prompt_todo_body_rect` 继续返回整块 `split.todo_text`，鼠标单击任意空白处跳转、hover 整行铺底（`tree::fill_row`）均保持不变。
2. **内容块整体居中算法（单条与聚合组统一公式）**：
   - 在 `todo_bar::render` 中遍历当前 `layout.rows`（取全局全部行而非仅当前滚动窗口，避免上下滚动时整块左右跳动！），计算内容块的自然宽度 `block_width`：
     - 单条项：`row.text.width()`；
     - 聚合组项：`PROMPT_TODO_GROUP_BRANCH_WIDTH + row.text.width()`（`branch` 占 3 列 + 正文宽度）；
     - 取最大值 `block_width = max_row_w.min(usize::from(area.width))`；
   - 计算整块统一起始列：
     - `block_x = area.x.saturating_add(area.width.saturating_sub(block_width as u16) / 2)`；
     - 聚合组行：连接符 `branch` 绘于 `block_x`，正文绘于 `block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH`（`┌─ / ├─ / └─ / │` 竖线严格对齐在同一列！）；
     - 单条行：正文直接绘于 `block_x`（单行自然完全水平居中；多行折行块整体居中且左沿整齐）；
   - 当文本恰好占满 `area.width - offset` 时，`area.width.saturating_sub(block_width) / 2` 自动收敛到 `0` 或 `1`，并继续经 `paint_text_in(..., area.right())` 做右边界裁剪与 CJK 宽字符 `CellDiffOption::Skip` 保护，绝不溢出或截出半字。
3. **顶部分割线与失效占位**：
   - 顶部分割线 `├todo · [ ] · P(n)───[▼]┤` 与右侧折叠按钮保持原样不变；
   - `ResolvedTodoBinding::Missing` 占位本就水平居中，保持不变。
4. **同步规范文档与测试**：
   - 同步更新 `docs/standards/tui-design-requirements.md` 中关于 Prompt 底部固定 Todo 栏对齐方式的描述；
   - 更新 `src/ui/right_panel/prompt/todo_bar/tests.rs` 中的原有左对齐断言，并新增单条居中、多行折行块居中、聚合组树形整体居中与 CJK 居中裁剪回归测试。

#### 关键代码

```rust
// src/ui/right_panel/prompt/todo_bar.rs (内容块整体居中计算)

use crate::app::prompt::geometry::PROMPT_TODO_GROUP_BRANCH_WIDTH;

/// 计算 Todo 内容块在 `area` 内的整体水平居中起始列。
///
/// 按整份 `layout.rows` 的最大视觉行宽计算（而非仅可见切片），确保上下滚动时整块不左右抖动；
/// 聚合组将 3 列树形连接符纳入整块宽度，保证 `┌─ / ├─ / └─ / │` 垂直对齐。
fn todo_block_start_x(area: Rect, rows: &[BoundTodoRow]) -> u16 {
    let max_width = rows
        .iter()
        .filter_map(|row| match row {
            BoundTodoRow::Item { text, grouped, .. } => {
                let prefix = if *grouped {
                    usize::from(PROMPT_TODO_GROUP_BRANCH_WIDTH)
                } else {
                    0
                };
                Some(prefix.saturating_add(text.width()))
            }
            BoundTodoRow::Missing => None,
        })
        .max()
        .unwrap_or(0);
    let block_w = u16::try_from(max_width).unwrap_or(u16::MAX).min(area.width);
    area.x.saturating_add(area.width.saturating_sub(block_w) / 2)
}

// 绘制循环内：
let block_x = todo_block_start_x(area, &layout.rows);
// ...
if *grouped && !branch.is_empty() {
    let conn_style = row_bg.patch(style::todo_group_connector(*status));
    paint_text_in(buf, block_x, y, branch, conn_style, area.right());
}
let text_x = if *grouped {
    block_x.saturating_add(PROMPT_TODO_GROUP_BRANCH_WIDTH)
} else {
    block_x
};
let content_style = row_bg.patch(text_style(*status));
paint_text_in(buf, text_x, y, row_text, content_style, area.right());
```

---

## 3.7 补充设计：按需连接、两级 `/resume`、懒创建会话、居中 `/tasks` 模态与评审加固

1. **默认按需多主机连接与零闪烁切换**：
   - `OpenClawSettings::default().background_connect = false`（Rust、`assets/settings_openclaw.js` 与开发配置统一）；
   - `active_automation_gateways(state)` 在不存在任何 Automation 窗格时返回空集；存在任意 Automation 窗格时激活全部 `profile.enabled` 主机，离开全部 Automation 窗格后断开；
   - `set_lx_entry` 切入 `Automation` 时在 `openclaw_config.enabled == true` 下将处于 `Disabled | NotConfigured` 的启用主机预置为 `Connecting`；`openclaw_status_guide`、`place_openclaw_guide`、`page_layout.rs` 在 `Connecting` 态隐藏欢迎页引导卡且不预留高度，彻底消除引导框闪现；
   - Web 设置页汇总对按需挂起主机返回 `status: "idle"`（`Idle (on demand)`），避免误显红色 `Disabled`。
2. **两级 `/resume`、统一懒创建会话与常驻 `Send: <Mode>`**：
   - Stage 1：`SlashPanel::OpenClawResumeHost` 展示全部启用主机名、`host:port` 与实时状态，回车只校验实时 `is_connected_for` 且 `ConnectionChanged` 实时刷新列表；Stage 2：`SlashPanel::History` 仅展示该主机下会话（去主机前缀），`Esc` 退回 Stage 1；
   - `/new` 与 Notice 空回退不再预发 `sessions.create`，延后至首次发送时分配 `attempt_id` 创建会话并立即清空输入框；`SessionCreated` / `RpcFailed` 按 `attempt_id` 精确匹配防重叠创建串线，并自动补打暂存的 `model_override`；
   - 会话加载期间（`loading_session`）统一拦截 `/reset`、`/compact`、`/fork`、`/model`；
   - 输入框右下角常驻 `Send: <Mode>`（点击或主输入态无面板打开时 `Shift+Tab` 切换）。
3. **居中 `/tasks` 管控模态与终态任务展示修正**：
   - 新增 `Overlay::OpenClawTasks(OpenClawTasksDialog)`（`src/app/overlay/openclaw_tasks.rs`、`src/ui/overlay/openclaw_tasks.rs`），移除原行内 `SlashPanel::OpenClawTask` 与 `src/ui/main_content/lx/openclaw_tasks.rs`；
   - 顶边框内首行粗体标题 `OpenClaw`，次行 3 标签与作用域胶囊（窄屏保证激活 Tab 永不归零），底栏右对齐动态 `esc cancel / esc collapse / esc close` 防止 80 列裁剪；
   - 滚动对齐 `@` 面板 `PanelWindow` 语义（显式 `viewport`、滚轮/滚动条不拖动选中项、`max_scroll == 0` 不锁视口、滚动清悬停），并与 Notice 模态共同接入标准 `scrollbar::thumb_grab_offset` / `offset_from_drag_row` / `offset_from_track_row` 拖拽与 `< 32×10` 极小屏可见降级提示（`Too small (Esc)`）；
   - `parse_task_row` 终态任务优先提取 `terminalSummary / error / errorMessage / summary / lastMessage / message`，不再泄漏运行态 `progressSummary`；UI 终态行改显相对时间 + 时长（≥ 1s）+ 真实错误/状态。
4. **评审安全与稳定性加固（详见 `review.md`）**：
   - `resolve_put_tokens` / `resolve_empty_test_auth` 严格按 URL 门控 `auth_token` 继承，杜绝改 URL 后旧令牌外泄；
   - `strip_ws_scheme` 消除非 ASCII URL 字节切片 panic 并统一大小写不敏感校验；`token_preview` 提高截断门槛至 `< 12` 全掩码；`is_loopback_gateway_url` 识别 IPv6-mapped IPv4；
   - `openclaw_config_io_lock()` 串行化 TUI 与 Web 写盘，配合 `create_private_file` 创建即 `0o600`、`config_reload` 保护在途 `device_token`；
   - 短命会话（`< 60s`）断线递增退避防 1s 热循环；失效 `device_token` 回退成功后清理缓存与磁盘；
   - `show_openclaw_toast` 统一走 `show_toast_at` 遵守模态 Toast 归属；缺失客户端与跨主机 RPC 失败可靠回投 `RpcFailed`；删除主机后同步复位失效窗格并过滤僵尸事件；`/rewind` 首轮删除与 `session.changed(deleted)` 共用草稿回填逻辑；模态遮挡会话时不再静默吞 Notice。

---

## 4. 风险、边界条件与缓解措施

| 风险 / 边界 | 潜在影响 | 缓解措施 |
| --- | --- | --- |
| **局域网 `wss://` 自签证书或明文 `ws://`** | `rustls-tls-webpki-roots` 仅信任公共 CA，局域网自签证书会握手失败 | `probe.rs` 与 `client.rs` 明确识别 TLS 证书错误并给出清晰英文指引（建议使用 `ws://` 局域网地址或由受信任 CA 签发的 `wss://`）；局域网内不默认静默忽略证书校验，保证安全边界清晰。 |
| **未配对主机频繁重连触发服务端限流** | 服务端返回 `AUTH_RATE_LIMITED` 锁死客户端 IP | 识别 `PAIRING_REQUIRED` / `NOT_PAIRED` 后立刻进入致命暂停态 `OpenClawDisconnectReason::PairingRequired { request_id, device_id }`，**停止自动重连**，由用户审批后手动点 `Re-check` / `Retry` 恢复。 |
| **远端 OpenClaw 主机重启或 URL 变更后 `device_token` 失效** | 持旧 `device_token` 握手失败 | `PUT /api/openclaw` 检测到主机 `gateway_url` 变更时自动清空旧 `device_token`；握手若返回 `DEVICE_TOKEN_MISMATCH` 且本地存有共享 `auth_token`，自动回退用 `auth_token` 重试一次并刷新 `device_token`。 |
| **多台主机同名 `sessionKey`（如均为 `agent:main:main`）** | 事件串窗格、历史覆盖 | 全部内部会话 ID 升级为 `openclaw:<gateway_id>:<sessionKey>`，事件包装 `GatewayOpenClawEvent { gateway_id, event }`，`panes_for_session` 强制双键匹配。 |
| **远程大图缩放或 `@folder` 遍历阻塞 UI 主线程** | 终端渲染掉帧卡顿 | 全部磁盘读、目录遍历与 `image` 解码/缩放/编码统一运行在 `tokio::task::spawn_blocking`，并通过硬上限（单原图 ≤64 MiB、目录 ≤80 文件、打包文本 ≤2 MiB）防止 OOM。 |
| **Notice 点击 `Open` 时远端会话已被删除或超时未创建** | 跳转后永久卡在 Loading 或报错白屏 | `OpenClawNotice.has_target_session` 为 `false` 直接走 `new_openclaw_session`；为 `true` 时携带 `fallback_new_session_on_missing: true`，若 Gateway 返回会话不存在则自动降级在目标 `(gateway_id, agent_id)` 新建会话并弹窗格提示。 |
| **远程主机尚未连上或已离线时点击 Notice `Open`** | 无法拉取远端会话 | 仍切到该主机与 Agent（保留清晰离线引导卡 + `[Retry]`），并在该窗格弹 Warning Toast 说明目标主机当前离线，不丢失路由目标。 |
| **旧版单机 `openclaw.json` 升级兼容** | 现有用户已有配置失效 | `OpenClawSettings::normalize()` 自动迁移顶层 `gateway_url / auth_token / default_agent` 为 `id = "local"` 主机项，并补充专门迁移回归测试。 |
| **Prompt 底部 Todo 居中影响旧测试与滚动抖动** | 单测失败或滚动时水平晃动 | `todo_block_start_x` 对整份 `layout.rows` 求最大值避免滚动抖动；同步更新 `todo_bar/tests.rs` 与 `docs/standards/tui-design-requirements.md`。 |

---

## 5. 验证策略

完成各阶段实现后，按影响范围执行精确验证：

1. **格式与静态检查**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
2. **定向单元测试与契约测试**：
   - `cargo test config::openclaw`（多主机持久化、旧配置迁移、loopback 判定、Ed25519 设备密钥 0600 原子写）
   - `cargo test openclaw::`（Ed25519 `v3` 签名向量、`PAIRING_REQUIRED` 提取、`hello-ok.auth.deviceToken`、远程附件路径改写/大图压缩/`@folder` 打包/超限拦截、Mock WS 握手）
   - `cargo test app::update::chat::openclaw`（多主机路由、分组 `/agent`、Notice 队列入队/跨主机 Open/无会话新建/单删/全清）
   - `cargo test ui::overlay::openclaw_notice` & `cargo test ui::main_content::lx`（大尺寸 Notice 模态布局/手风琴展开/命中、底栏 `n notice` 与 `Host/Agent` 命中）
   - `cargo test ui::right_panel::prompt::todo_bar` & `cargo test event::tests::prompt_todo`（底部 Todo 单条/聚合组/CJK 整体居中与整块点击回归）
   - `cargo test --test web_assets` & `cargo test settings::service`（Web 设置页多主机与 Quick Import API 契约 + `node --check` 语法校验）
3. **本机联调与人工 TUI 视觉确认**：
   - 由用户运行 `cargo run` 交互确认：多主机分组 `/agent`、远程主机导入与配对指引、远程 `@文件/@图片/@文件夹`、`n notice` 徽标与大尺寸手风琴模态、以及右栏 Prompt 底部 Todo 整体居中效果。
