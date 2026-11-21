# Automation 局域网多主机 OpenClaw、Notice 通知中心与底部 Todo 居中 — 任务清单 (`task.md`)

- **关联详细设计**：[`design.md`](design.md)
- **前置门禁**：本清单与 `design.md` 需经用户审核确认后方可开始改代码。
- **执行原则**：按阶段推进、每阶段保持编译与定向单测全绿、生产单文件严控 `< 1000` 行、生产代码零 `unwrap()/expect()`、TUI 与 Web 设置页文案 100% 英文。

---

## Phase 1：右栏 Prompt 底部 Todo 内容块整体居中（独立快速闭环）

- [x] **1.1 实现内容块整体居中绘制**
  - 文件：`src/ui/right_panel/prompt/todo_bar.rs`
  - 关键改动：
    - 新增纯函数 `todo_block_start_x(area: Rect, rows: &[BoundTodoRow]) -> u16`，按整份 `layout.rows` 的最大视觉行宽（聚合组计入 `PROMPT_TODO_GROUP_BRANCH_WIDTH`）计算统一起始列；
    - 更新 `render`：单条正文起于 `block_x`，聚合组连接符起于 `block_x`、正文起于 `block_x + PROMPT_TODO_GROUP_BRANCH_WIDTH`；
    - 保持顶部分割线 `├todo · [ ] · P(n)───[▼]┤`、`bound_todo_layout` 折行宽度、`tree::fill_row` 整行 hover 底色、`paint_text_in` CJK 裁剪与 `prompt_todo_body_rect` 整块命中不变。
- [x] **1.2 更新测试与项目规范文档**
  - 文件：`src/ui/right_panel/prompt/todo_bar/tests.rs`、`docs/standards/tui-design-requirements.md`
  - 关键改动：
    - 更新原左对齐断言为整体居中偏移断言；
    - 新增用例：单条居中、多行折行块整体居中、聚合组 `┌─ / ├─ / └─` 整体居中且竖线对齐、窄宽度回落左沿且 CJK 不截半字、滚动不抖动；
    - 同步更新 `docs/standards/tui-design-requirements.md` 中 Prompt 底部固定 Todo 栏的对齐规范描述。
- [x] **1.3 Phase 1 验证**
  - 运行：`cargo test ui::right_panel::prompt::todo_bar`、`cargo test event::tests::prompt_todo`。

---

## Phase 2：多主机配置模型 + Ed25519 设备身份与 OpenClaw 协议升级

- [x] **2.1 显式声明 `ring = "0.17"`**
  - 文件：`Cargo.toml`
  - 关键改动：显式添加 `ring = "0.17"`（已在 `Cargo.lock`，零新增传递依赖），附中文注释说明用途（OpenClaw 远程设备 Ed25519 身份签名）。
- [x] **2.2 升级多主机配置与旧版单机迁移**
  - 文件：`src/config/openclaw.rs`、`src/config/openclaw/tests.rs`
  - 关键改动：
    - 新增 `LOCAL_GATEWAY_ID = "local"`、`OpenClawGatewayProfile`（含 `id / name / enabled / gateway_url / auth_token / device_token / default_agent / allow_empty_token`）；
    - `OpenClawSettings` 升级为 `default_gateway + gateways: Vec<OpenClawGatewayProfile>`，实现 `normalize()` 自动迁移旧版单机平面 JSON；
    - 新增唯一真源 `is_loopback_gateway_url(&str) -> bool` 与多主机 `validate()`（校验唯一 ID、合法 URL、禁止非法字符）；
    - 更新 `resolve_connection_params_for_gateway(profile)`：仅本机 loopback 回退 `~/.openclaw/openclaw.json`，远程主机支持显式 `allow_empty_token` 与 `device_token` 优先回退 `auth_token`。
- [x] **2.3 实现本地 Ed25519 设备密钥持久化与 `v3` 挑战签名**
  - 文件：`src/config/openclaw/device.rs`（增）、`src/openclaw/device.rs`（增）、`src/openclaw/mod.rs`
  - 关键改动：
    - `OpenClawDeviceIdentity` 读写 `~/.lx-t[-dev]/config/openclaw_device.json`（缺失自动生成 PKCS#8 Ed25519 密钥对，先 `0o600` 再原子 `rename_over`）；
    - `src/openclaw/device.rs` 实现 `fingerprint_public_key`（SHA-256 hex）、`build_device_auth_payload_v3` 与 `sign_connect_challenge`（严格匹配 OpenClaw 2026.9.3 `device-auth` 规范）。
- [x] **2.4 升级握手、配对错误解析、`deviceToken` 捕获与探测 API**
  - 文件：`src/openclaw/protocol.rs`、`src/openclaw/protocol/parsers.rs`、`src/openclaw/events.rs`、`src/openclaw/client.rs`、`src/openclaw/probe.rs`
  - 关键改动：
    - `build_connect_request` 支持携带 `device: ConnectDeviceProof` 与 `auth: { token?, deviceToken? }`；
    - `parse_hello_ok` 解析 `auth.deviceToken`，握手成功后发射 `OpenClawEvent::DeviceTokenIssued { device_token }`；
    - `classify_connect_error` 识别 `PAIRING_REQUIRED` / `NOT_PAIRED` 并提取 `error.details.requestId` → `OpenClawDisconnectReason::PairingRequired { request_id, device_id }`，暂停自动重连防止限流；
    - `GatewayOpenClawEvent { gateway_id, event }` 包装所有上行事件；
    - `probe.rs` 升级为 `probe_gateway` 返回结构化 `OpenClawProbeOutcome::{Paired, PairingRequired, AuthFailed, Unreachable}`。
- [x] **2.5 Phase 2 单测与验证**
  - 新增 `src/openclaw/tests/device_tests.rs`、更新 `src/config/openclaw/tests.rs` 与 `src/openclaw/tests.rs`；
  - 覆盖：旧单机 JSON 迁移、多主机校验、`is_loopback_gateway_url`（IPv4/IPv6/localhost/LAN IP）、Ed25519 密钥 0600 持久化、`v3` 签名格式、`PAIRING_REQUIRED` + `requestId` 提取、`hello-ok.auth.deviceToken` 解析与 Mock WS 握手。

---

## Phase 3：远程 OpenClaw `@文件 / @图片 / @文件夹` 智能附件管线

- [x] **3.1 实现远程附件打包模块**
  - 文件：`src/openclaw/attachments.rs`、`src/openclaw/attachments/remote.rs`（增）
  - 关键改动：
    - 拆分 `AttachmentTransportMode::{Local, Remote}`，本机 loopback 保持原有路径降级行为；
    - 远程模式实现 `pack_remote_attachments`：
      - 限额内图片/文件 base64 打包并扣减 `remaining_wire_budget`；
      - `> policy.max_image_bytes` 的本地图片（≤ 64 MiB）在内存中经 `image` crate 阶梯缩放/重编码至限额内，记录 `(name, orig_bytes, new_bytes)`，绝不修改磁盘原图；
      - `@folder` 经 `ignore::WalkBuilder`（遵守 `.gitignore`，上限 80 文件 / 单文件 256 KiB / 总包 2 MiB）打包为 `<dir>.bundle.txt`（目录树 + 源码正文，`text/plain`）；
      - 超限非图片大文件、非普通文件、纯二进制/超限目录或超出单帧 25 MiB 预算时，原子返回 `Err(Vec<RemoteAttachmentFailure>)` 阻断发送，绝不生成本机绝对路径降级文本；
      - 全部打包成功后执行 `rewrite_remote_outgoing_paths`，将出站消息里的本机绝对路径引用改写为 `[Attached image/file/folder bundle: ...]`（本地历史展示仍保留原始 `@[refer-*]` 芯片）。
- [x] **3.2 接入发送与失败草稿回滚链路**
  - 文件：`src/event/chat/openclaw.rs`、`src/event/dispatch.rs`、`src/app/update/chat/openclaw.rs`
  - 关键改动：
    - `OpenClawBridge::dispatch` 按目标主机 `is_loopback_gateway_url` 选择 `Local` 或 `Remote` 打包；
    - 远程压缩/打包成功时在目标窗格弹简洁 Info Toast；
    - 远程阻断失败时回投 `AppEvent::OpenClawRemoteAttachmentRejected { pane, draft, reason }`，撤回待发状态、恢复原草稿到输入框，并在该窗格弹详细 Error Toast。
- [x] **3.3 Phase 3 单测与验证**
  - 新增 `src/openclaw/tests/remote_attachments_tests.rs`；
  - 覆盖：远程路径改写、超大 PNG/JPEG 内存压缩至 ≤ 6 MiB（且不改原图）、`@folder` 尊重 `.gitignore` 打包与超限拦截、超大二进制阻断、总帧预算超限阻断。

---

## Phase 4：多主机运行态、连接池与 TUI 分组 `/agent` 切换

- [x] **4.1 升级多主机运行态与会话命名空间**
  - 文件：`src/app/state/openclaw.rs`、`src/app/state/lx/openclaw.rs`、`src/app/effects.rs`
  - 关键改动：
    - `OpenClawRuntimeState` 升级为 `gateways: BTreeMap<String, OpenClawGatewayRuntime>`；
    - `LxOpenClawState` 新增 `selected_gateway: String`、`pending_load_gateway_id: Option<String>`；
    - 会话 ID 升级为 `openclaw:<gateway_id>:<sessionKey>`（附兼容旧两段格式解析器）；
    - 所有 `Effect::OpenClaw*` 增加 `gateway_id: String`；新增 `Effect::PersistOpenClawDeviceToken { gateway_id, device_token }`。
- [x] **4.2 升级 `OpenClawBridge` 为多主机并发连接池**
  - 文件：`src/event/chat/openclaw.rs`、`src/event/mod.rs`、`src/event/standalone.rs`、`src/event/config_reload/mod.rs`
  - 关键改动：
    - `OpenClawBridge` 持有 `clients: HashMap<String, ManagedGatewayClient>`，对所有启用主机按 `background_connect || has_pane_for_host` 增量启停与热重载；
    - 响应 `PersistOpenClawDeviceToken` 原子更新对应主机的 `device_token`；
    - 独立窗口 OSC 标题升级为 `lx-automation:<host>/<agent>`（仅本机时保持简洁）。
- [x] **4.3 升级分组 `/agent` 面板、多主机 `/resume`、`/tasks` 与底栏 Agent 标签**
  - 文件：`src/app/update/pane/entry.rs`、`src/app/update/chat/slash.rs`、`src/app/update/chat/openclaw/{events,history,rpc_results,session}.rs`、`src/ui/main_content/lx/{slash,status,brand,openclaw_hit,openclaw_tasks}.rs`、`src/event/mouse/press/lx.rs`
  - 关键改动：
    - `open_agent_picker` 汇总全部已连接主机 Agent 按主机分组；支持按主机名或 Agent 名模糊过滤；回车调用 `set_openclaw_target(state, pane, gateway_id, agent_id)` 一步切换；
    - 底栏左侧显示 `Host / Agent`（单本机时简洁显示 `Agent`）并导出 `openclaw_agent_pill` 命中矩形，点击直接打开/收起 `/agent` 分组面板；
    - `/resume` 并发聚合已连接主机列表，条目展示 `<host> / <agent_id>: <title>` 并原子切主机+Agent+会话；
    - 未连接欢迎引导卡支持 `PairingRequired` 状态，显示 `requestId` 与审批命令说明。
- [x] **4.4 Phase 4 单测与验证**
  - 更新 `src/app/update/chat/openclaw/*tests.rs`；
  - 覆盖：双主机同名 `agent:main:main` 事件零串线、分组 `/agent` 搜索与一步切主机、`DeviceTokenIssued` 路由、跨主机 `/resume` 原子提交。

---

## Phase 5：取消顶部自动弹窗，落地 `n notice` 与大尺寸手风琴模态

- [x] **5.1 彻底清理旧顶部 `OpenClawAlert` 横幅**
  - 文件：`src/app/state.rs`、`src/app/state/openclaw.rs`、`src/app/update/chat/openclaw_tasks.rs`、`src/ui/main_content/lx/openclaw_tasks.rs`、`src/ui/mod.rs`、`src/ui/standalone.rs`、`src/event/mod.rs`、`src/event/standalone.rs`、`src/event/mouse/{press,hover}.rs`
  - 关键改动：移除 `AppState.openclaw_alert`、`draw_alert_banner`、`openclaw_alert_rect`、`openclaw_alert_hit`、`tick_openclaw_alert` 与全部相关死代码。
- [x] **5.2 实现全主机、全模式统一的 Notice 收纳与跳转状态机**
  - 文件：`src/app/state/openclaw.rs`、`src/app/overlay.rs`、`src/app/overlay/openclaw_notice.rs`（增）、`src/app/update/chat/openclaw_tasks.rs`、`src/app/update/chat/openclaw_notice.rs`（增）
  - 关键改动：
    - 新增 `AppState.openclaw_notices: VecDeque<OpenClawNotice>`（上限 50 条，新项头插）；
    - 重写 `route_notification`：工作区多窗格与独立模式统一生效；仅当聚焦且正查看同一 `(gateway_id, session_key)` 时静默刷新历史，否则入队 `openclaw_notices`（失焦且开 `desktop_notifications` 照常发系统桌面通知）；
    - 准确判定 `has_target_session`：正常带有效 `session_key` 的通知标记 `true`；超时/错误无有效 `session_key` 的通知标记 `false`；
    - 实现 `open_openclaw_notice_modal`、`open_notice_by_id`（移除并减数 → 切对应主机+Agent → 有会话开原会话且缺失回退新建、无会话直接新建会话）、`dismiss_notice_by_id`（移除并减数）、`clear_all_notices`（清空归零并关模态）。
- [x] **5.3 实现底栏右侧 `n notice` 与大尺寸手风琴模态渲染及交互**
  - 文件：`src/ui/text/openclaw.rs`、`src/ui/style/lx.rs`、`src/ui/main_content/lx/status.rs`、`src/ui/main_content/lx/openclaw_hit.rs`、`src/ui/overlay.rs`、`src/ui/overlay/openclaw_notice.rs`（增）、`src/event/key.rs`、`src/event/mouse/{press,hover,wheel}.rs`、`src/event/mouse/press/lx.rs`
  - 关键改动：
    - `status.rs` 在右侧状态指示器左侧绘制可点击 `n notice`（`0` 时隐藏，`>= 1` 时亮色显示），导出 `openclaw_notice_rect` 与 `openclaw_notice_hit`；
    - `ui/overlay/openclaw_notice.rs` 实现大尺寸居中模态（85% 宽 `[64..=108]` × 75% 高 `[16..=36]`）：
      - 未选中项紧凑 2 行（状态图标 + `[Host]` + 标题 + 相对时间 + 单行截断预览）；
      - 选中项自动展开完整正文（最多 10 行自动折行）+ 项内 `[ Open ]` / `[ × ]` 按钮 + 元信息尾行；
      - 底部实心胶囊按钮：` ↵ open `、` d dismiss `、` c clear all `、` esc close `；
      - 完整键盘（`↑/↓/j/k/Enter/d/Backspace/c/Esc`）与鼠标（单击未选中项展开、点 `[ Open ]`/`[ × ]`/底栏按钮、滚轮滚动、点外部关闭）路由。
- [x] **5.4 Phase 5 单测与验证**
  - 新增 `src/ui/overlay/openclaw_notice/tests.rs`、更新 `src/app/update/chat/openclaw/tasks_tests.rs` 与 `src/ui/main_content/lx/tests.rs`；
  - 覆盖：工作区与独立模式均收纳、单删/全清/Open 均扣减计数、跨主机有会话 Open 路由、错误无会话 Open 自动新建会话、远端会话缺失回退新建会话、大尺寸模态几何与手风琴命中。

---

## Phase 6：Web 设置页多主机管理与「局域网一键导入」

- [x] **6.1 升级后端 Settings HTTP API**
  - 文件：`src/settings/service.rs`、`src/settings/service/handlers.rs`、`src/settings/service/openclaw.rs`、`src/settings/service/tests.rs`
  - 关键改动：
    - `GET /api/openclaw` 返回脱敏多主机列表、`device_id`、`runtime_gateways`（含每台主机的连接与配对状态/`request_id`）；
    - `PUT /api/openclaw` 支持多主机增删改（空 token 保留原值、`clear_token` 清空、URL 变化清旧 `device_token`）；
    - `POST /api/openclaw/detect` 仅探测本机 `local` 配置；
    - `POST /api/openclaw/test` 支持按 `gateway_id` 回退磁盘令牌与返回配对指引；
    - 新增 `POST /api/openclaw/import-probe`：支持输入 host + port + token 实时探测连通性、检测配对状态、返回远端 Agent 列表并在已配对 + `auto_save` 时原子入库。
- [x] **6.2 升级浏览器设置页前端（遵守 `docs/standards/html-assets.md`）**
  - 文件：`assets/web.html`、`assets/settings.css`、`assets/settings_openclaw.js`、`tests/web_assets.rs`
  - 关键改动：
    - 多主机卡片列表（状态点、主机名、URL、Agent 数、配对指引条与一键复制审批命令、`Default / Test / Edit / Delete`）；
    - 新增 **Quick Import Remote Host** 面板（支持填 `Host/IP + Port + Token` 或直接粘贴 `ws://...` / JSON 片段自动解析 → 点 `Import & Check` → 已配对一键导入，未配对展示审批命令 + 一键复制 + `Re-check & Finish Import`）；
    - 全部文案英文、纯 `textContent` 防 XSS、零内联脚本/样式、零外链资源；
    - 更新 `tests/web_assets.rs` DOM ID 与脚本契约测试。

---

## Phase 7：全量精确校验与收尾检查

- [x] **7.1 静态规范与文件体积自检**
  - 确认所有修改/新增生产文件 `< 1000` 行，测试文件遵循镜像结构且 `< 1500` 行；
  - 确认无 `unwrap()` / `expect()` 泄漏到生产代码，无中文文案泄漏到 TUI / Web 界面。
- [x] **7.2 编译、Lint 与定向测试验证**
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test config::openclaw`
  - `cargo test openclaw::`
  - `cargo test app::update::chat::openclaw`
  - `cargo test ui::overlay::openclaw_notice`
  - `cargo test ui::overlay::openclaw_tasks`
  - `cargo test ui::main_content::lx`
  - `cargo test ui::right_panel::prompt::todo_bar`
  - `cargo test event::tests::prompt_todo`
  - `cargo test settings::service`
  - `cargo test --test web_assets`

---

## Phase 8：Automation 交互增强、默认按需建连与居中 `/tasks` 模态

- [x] **8.1 `Send: <Mode>` 常驻精简样式与点击/`Shift+Tab` 切换**
  - 始终展示 `Send: Steer / Queue / Interrupt`（去除快捷键后缀），支持鼠标点击与无面板态 `Shift+Tab` 切换。
- [x] **8.2 两级 Automation `/resume` 与统一懒创建会话**
  - 新增 `SlashPanel::OpenClawResumeHost`（展示 `host:port` 与实时连接状态），回车进入无主机前缀的二级会话列表、`Esc` 退回第一级；
  - `/new` 与 Notice 空回退统一延后至首次发送创建会话，自动补打 `model_override`。
- [x] **8.3 `background_connect` 默认关闭 + 进 Automation 激活全量启用主机 + 零闪烁切换**
  - Rust 默认值、`assets/settings_openclaw.js` 与开发配置同步置 `false`；
  - `active_automation_gateways` 在存在任意 Automation 窗格时连接全部启用主机、离开后全断开；
  - `set_lx_entry` 首帧将休眠/未注册启用主机置为 `Connecting`，欢迎页在 `Connecting` 态隐藏引导卡消除布局跳变。
- [x] **8.4 OpenClaw `/tasks` 管控面板改为居中大模态弹窗 + 终态任务修正**
  - 移除 `SlashPanel::OpenClawTask` 与旧 `src/ui/main_content/lx/openclaw_tasks.rs`，迁移非任务单测至 `src/ui/main_content/lx/tests/openclaw.rs`；
  - 新增 `Overlay::OpenClawTasks`（`src/app/overlay/openclaw_tasks.rs`、`src/ui/overlay/openclaw_tasks.rs`），对齐 `@` 面板视口滚动与轻高亮悬停、单点选中/二次点击激活；
  - 修复 `parse_task_row` 与 UI 终态失败任务展示（不再泄漏 `"Running automation."`，改显相对时间、时长与真实摘要/状态）。

---

## Phase 9：代码评审 (`review.md`) 与 P1–P3 全量修复

- [x] **9.1 三路并行深度评审并产出 `review.md`**
  - 委派 3 个并行 subagent 覆盖协议/配置/Web、状态机/更新、TUI/模态/Todo 栏，按 `P0`–`P3` 汇总至 [`review.md`](review.md)（0 P0、5 P1、12 P2、8 P3）。
- [x] **9.2 三路并行执行 P1–P3 全量修复与回归单测**
  - 完成全部 5 项 P1、12 项 P2、8 项 P3 修复：URL 门控 `auth_token`、`show_openclaw_toast` 模态归属、跨主机/缺客户端 `RpcFailed`、删主机窗格复位、短命会话退避、`strip_ws_scheme` 防 panic、进程级 `openclaw_config_io_lock()`、懒创建清输入+`attempt_id`、`/resume` 实时连接态、加载中命令守卫、嵌套删除任务事件、失效 `device_token` 清理、远程目录包上限与敏感文件黑名单、`token_preview` 与 IPv6-mapped loopback、两模态滚动条 thumb 拖拽与小屏降级、窄宽降级+kitty `Shift+Tab`+文案集中、`/rewind` 删除回填竞态与模态遮挡 Notice 防吞、Web 设置页 `Idle (on demand)` 状态与文档同步。
- [x] **9.3 修复后精确验证与文档收尾**
  - `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 0 errors；
  - 全部生产 `.rs` 与 `.js` 文件严格 `< 1000` 行；
  - 受影响测试全绿（190 + 153 + 6 = 349 passed, 0 failed）；
  - 同步更新 `design.md`、`task.md`、`review.md` 与 `docs/standards/html-assets.md`。
- [x] **9.4 合并回 `dev` 与工作区清理**
  - 经用户确认后合并 `feat/lan-openclaw-notice-todo` 回 `dev`（merge commit `6ebf411a`），保留 `dev` 的 `SCHEMA_VERSION = 38`、v38 迁移与 `todo_bar.rs` 的 `paint_area`，同时保留 `MoveTodo` 与 OpenClaw 两个模态的全部功能；
  - 合并冲突处置记录见 [`review.md`](review.md) 的「合并落地记录」；`src/event/mouse/drag.rs` 拆分出 `src/event/mouse/drag/overlay.rs` 以满足 `< 1000` 行约束；
  - 已移除 `.worktrees/lan-openclaw-notice-todo`、`feat/lan-openclaw-notice-todo` 分支与隔离开发库 `~/.lx-t-dev/db/worktrees/lan-openclaw-notice-todo-8312aa92`。
