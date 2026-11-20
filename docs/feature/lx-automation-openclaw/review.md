# `lx` Automation（OpenClaw）代码评审报告（Review）

- **评审分支**：`feat/lx-automation-openclaw`（基线 `a5340ecf` → `bff4d969`）
- **评审范围**：协议/客户端层（`src/openclaw/**`）、配置持久化（`src/config/openclaw.rs`）、系统通知（`src/platform/notify.rs`）、App 状态机与更新（`src/app/**`）、UI 渲染与命中（`src/ui/**`）、事件桥接与键鼠交互（`src/event/**`）、浏览器设置页与前端资产（`src/settings/service/openclaw.rs`、`assets/settings_openclaw.js`）及特性文档（`design.md`、`task.md`）
- **修复口径**：全量修复 `P0` + `P1` + `P2`，`P3` 作为长期优化建议保留记录。

---

## 一、汇总总览

| 级别 | 编号 | 关键点 | 涉及模块 | 状态 |
| --- | --- | --- | --- | --- |
| **P0** | P0-1 | 流式生成期间离开/重置 Automation 会话导致 `RequestState::Streaming` 永久卡死 | `src/app/state/lx/chat.rs`、`src/app/update/**` | **已修复** |
| **P1** | P1-1 | `GET /api/openclaw` 与 `PUT /api/openclaw` 明文返回已保存 `config.auth_token` | `src/settings/service/openclaw.rs`、`assets/settings_openclaw.js` | **已修复** |
| **P1** | P1-2 | `send_desktop_notification` 丢弃 `Child` 未回收，每次通知泄漏僵尸进程 | `src/platform/notify.rs` | **已修复** |
| **P1** | P1-3 | `pack_attachments` 在检查 `is_file()` 与体积上限前先整文件读入内存（OOM/阻塞风险） | `src/openclaw/attachments.rs` | **已修复** |
| **P1** | P1-4 | WS 断连/`Reconfigure`/`ReconnectNow` 静默丢弃在途 `pending` RPC，导致上层状态永久卡死 | `src/openclaw/client/session.rs` | **已修复** |
| **P1** | P1-5 | `HistoryLoaded`/`SessionCreated`/`SessionForked`/`RpcFailed` 缺 `pane` 归属且 `on_chat_terminal` 未校验 `run_id` | `src/openclaw/**`、`src/event/chat/openclaw.rs`、`src/app/update/chat/openclaw/**` | **已修复** |
| **P1** | P1-6 | 实时聊天轮次缺 `message_meta` 无法 `/rewind`，且 `>80` 条历史误判 `is_earliest` 删整会话 | `src/app/state/lx/openclaw.rs`、`src/app/update/chat/openclaw/{events,session}.rs` | **已修复** |
| **P1** | P1-7 | `/resume` 与任务跳转未中止当前流、提前覆写会话/Agent 归属且切会话未清理旧瞬态状态 | `src/app/update/chat/{session,openclaw_tasks}.rs`、`openclaw/session.rs` | **已修复** |
| **P1** | P1-8 | `entry_hit` 未传入 `OpenClawUiContext`，导致 `<30` 行窗格入口标签点击坐标漂移最多 9 行 | `src/ui/main_content/lx.rs`、`src/event/mouse/press/lx.rs` | **已修复** |
| **P2** | P2-1 | `save_openclaw_to` 先 `rename_over` 后 `chmod 0600`，首次创建存在 `0644` 权限竞态窗口 | `src/config/openclaw.rs` | **已修复** |
| **P2** | P2-2 | `/` 面板精简后仍残留整套 `commands.list` 无用 RPC、事件、缓存与死常量 | `src/openclaw/**`、`src/app/**`、`src/event/chat/openclaw.rs`、`src/ui/text/openclaw.rs` | **已修复** |
| **P2** | P2-3 | `auth.mode == "none"` 被客户端/探测器硬拒，设置页空 Token 测试与占位提示矛盾 | `src/config/openclaw.rs`、`src/openclaw/{client,probe}.rs`、`src/settings/service/openclaw.rs` | **已修复** |
| **P2** | P2-4 | 半开连接下 `ws_tx.close().await` 无超时保护，`backoff_wait` 提前唤醒未重置 `attempt` | `src/openclaw/client/{session,mod}.rs` | **已修复** |
| **P2** | P2-5 | `connect` 阶段非协议错误一律归为致命 `AuthFailed`，导致网关瞬时错误永久停止重连 | `src/openclaw/client.rs` | **已修复** |
| **P2** | P2-6 | `/tasks` 面板滚轮被吞、列表收缩未钳制 `selected`、键盘切 Tab/`a` 未重置窗口状态 | `src/event/mouse/wheel.rs`、`src/app/update/chat/openclaw_tasks.rs`、`openclaw/{rpc_results,events}.rs` | **已修复** |
| **P2** | P2-7 | `/resume` 删除/刷新未重算 `HistoryPanel.filtered`；OpenClaw 改名未剥离/还原 `<agent_id>: ` 前缀 | `src/app/update/resume_edit.rs`、`src/app/update/chat/session.rs`、`openclaw/rpc_results.rs` | **已修复** |
| **P2** | P2-8 | `SessionReset`/`Compacted`/`Rewound`/`Deleted` 瞬态清理不全、`rewind.armed_at` 与 `pending_fork_refill` 残留、跨会话审批误落窗格 | `src/app/update/chat/openclaw/{rpc_results,events,session}.rs`、`src/app/update/chat/rewind.rs` | **已修复** |
| **P2** | P2-9 | `background_connect` 为失效开关（未生效）；工作区宿主 `FocusGained` 未同步磁盘 `openclaw.json` | `src/event/{mod,standalone}.rs`、`src/event/chat/openclaw.rs` | **已修复** |
| **P3** | P3-1 | `pack_attachments` 传输预算未动态扣除 `message.len()` 与附件 JSON 封装字节 | `src/openclaw/attachments.rs` | 延后 |
| **P3** | P3-2 | `SessionCreate`/`SessionFork` 缺 key 时未转 `RpcFailed`、`AbortChat` 未过滤空 `runId` | `src/openclaw/client/rpc.rs` | 延后 |
| **P3** | P3-3 | `probe::test_connection` 未复用完整 URL 校验、TUI `idempotency_key` 使用递增序列而非随机前缀 | `src/openclaw/probe.rs`、`src/app/update/chat/openclaw.rs` | 延后 |
| **P3** | P3-4 | `src/app/update/chat/openclaw/tests.rs`（1202 行）略超 1000 行建议线、`src/ui/text.rs`（997 行）逼近上限 | `tests.rs`、`src/ui/text.rs` | 延后 |

---

## 二、问题详述（按 P0 → P3 排序）

### P0（阻断 / 状态永久卡死）

#### P0-1：流式生成期间离开或重置 Automation 会话时，`RequestState::Streaming` 永久卡死
- **位置**：`src/app/state/lx/chat.rs:786-823`、`src/app/update/pane/entry.rs:28, 108`、`src/app/update/chat/openclaw/session.rs:178`、`src/app/update/chat/openclaw/rpc_results.rs:366, 506`、`src/app/update/chat/openclaw/events.rs:840`
- **错误原因**：`LxChat::reset_session_view()` 会清空 `session_id = None` 与 `status.streaming = false`，却仅在 `RequestState::Committing` 时将其重置为 `RequestState::Idle`，保留了 `RequestState::Streaming`。在 Automation 模式下，`stop_openclaw_run` 仅异步发射 `Effect::OpenClawAbort`，随后 `Aborted` / `ChatTerminal` 按 `session_id` 匹配目标窗格。一旦 `session_id` 已被清空或改写（如流式中执行 `/new`、`/agent`、切去 `Native`/`AiWeb`、会话被删或 `/fork`），终态事件永远无法命中该窗格，导致 `request` 永久滞留在 `Streaming`：切到 `Native`/`AiWeb` 后永久无法发送，留在 Automation 后所有新消息全部误判忙碌入队，且 10Hz 动画定时器空转。
- **修复方案**：在 Automation/AiWeb 的会话重置与切入口/切 Agent 路径显式复位 `target.lx.chat.request = RequestState::Idle` 与 `target.lx.openclaw.active_run_id = None`（并在 `reset_session_view()` 针对原 `openclaw:`/`aiweb:` 会话自动归位 `Streaming -> Idle`）。

---

### P1（安全泄漏 / 资源泄漏 / 状态损坏 / 核心交互失效）

#### P1-1：`GET /api/openclaw` 与 `PUT /api/openclaw` 明文返回已保存的 `config.auth_token`
- **位置**：`src/settings/service/openclaw.rs:75-103, 125-142`、`assets/settings_openclaw.js:215, 254-259`
- **错误原因**：`build_state_payload` 直接序列化 `OpenClawSettings`，将 `~/.lx-t[-dev]/config/openclaw.json` 中的 `auth_token` 原文经无 `Origin` 校验的 `GET /api/openclaw` 返回给浏览器并写入输入框 `.value`，违背 `design.md` 脱敏要求，也与同服务 `mcp.rs` 的安全基线不一致。
- **修复方案**：在 `build_state_payload` 中将 `config.auth_token` 置空，改输出 `has_token: bool` 与脱敏预览 `token_preview`；`PUT /api/openclaw` 收到空 `auth_token` 时默认保留磁盘已有 Token（仅当显式传入 `clear_token: true` 时清空）；同步更新 `assets/settings_openclaw.js` 的占位提示与清除/保留语义。

#### P1-2：`send_desktop_notification` 丢弃 `Child` 未回收，每次通知产生僵尸进程
- **位置**：`src/platform/notify.rs:120-133`
- **错误原因**：`Command::spawn()` 后直接丢弃 `std::process::Child` 且未调用 `.wait()`，在 macOS/Linux 上作为常驻进程运行的 `lx-tui` 每次发出系统通知都会残留 `<defunct>` 的 `osascript` / `notify-send` 僵尸进程直至主进程退出。
- **修复方案**：在轻量后台线程中 `spawn` 并带 5s 超时 `try_wait()`，超时后 `kill()` 并 `wait()` 回收子进程，同时不阻塞事件循环。

#### P1-3：`pack_attachments` 在校验文件类型与大小上限前直接整文件读入内存
- **位置**：`src/openclaw/attachments.rs:91-132`
- **错误原因**：仅检查 `meta.is_dir()` 后即执行 `std::fs::read(path)`，之后才校验 `bytes.len() > limit`。用户 `@` 引用大文件会先全量读入 RAM 再丢弃（OOM 风险）；引用 FIFO 命名管道或字符设备（如 `/dev/zero`）会永久卡死或撑爆 `spawn_blocking` 线程。
- **修复方案**：读取前先校验 `if !meta.is_file()` 直接降级为本地路径引用，并基于 `meta.len()` 预先比对单文件上限与 base64 膨胀后的剩余线预算，超限直接降级；读入后再保留二次长度校验防止 TOCTOU。

#### P1-4：WS 断连 / `Reconfigure` / `ReconnectNow` 时直接丢弃在途 `pending` RPC
- **位置**：`src/openclaw/client/session.rs:143-260`
- **错误原因**：`run_active_session` 退出返回 `Disconnected` / `ReconnectImmediate` 时局部变量 `pending: HashMap<String, PendingRpc>` 被直接 drop，未对上层发射 `RpcFailed`。而 `ConnectionChanged` 不会复位 `pending_create_session`、`loading_session`、`compact`、`rewind` 或 `HistoryPanel.loading`，断连瞬间在途 RPC 会让窗格永久卡在加载/提交态。
- **修复方案**：在 `run_active_session` 退出前排空剩余 `pending`，对非引导、非 mention 目录拉取的在途 RPC 统一发出 `OpenClawRpcResult::RpcFailed`（携带归属 `pane`、`op`、`session_key`）。

#### P1-5：缺少 `pane` 与 `run_id` 关联导致多窗格串台与过期终态误杀新流
- **位置**：`src/openclaw/{client.rs,client/rpc.rs,events.rs}`、`src/event/chat/openclaw.rs:114, 134, 197`、`src/app/update/chat/openclaw/{rpc_results.rs,events.rs,mod}`
- **错误原因**：
  1. `HistoryLoaded` 以 `|| p.lx.chat.loading_session` 匹配所有 Automation 窗格，多窗格或连切会话会串台覆盖；
  2. `CreateSession` / `ForkSession` / `ListSessions` / `LoadHistory` 在事件桥接层丢弃了发起 `pane`；`RpcFailed` 在 `session_key == None` 时广播至全部工作区所有 Automation 窗格，取消中的 `CreateSession` 回执会劫持当前焦点窗格；
  3. `on_chat_terminal` 未校验 `run_id` 与 `active_run_id`，`Interrupt` 模式或刚中止后立即重发时，旧 run 迟到的 `Aborted` 会把新 run 直接截断。
- **修复方案**：将 `pane: Option<PaneId>` 贯穿 `OpenClawCommand` → `PendingKind` → `OpenClawRpcResult`（`SessionCreated` / `SessionsListed` / `HistoryLoaded` / `SessionForked` / `RpcFailed`）；`on_chat_terminal` 在 `run_id` 与 `active_run_id` 均非空且不一致时忽略过期终态；`stop_openclaw_run` 取消 `Committing` 时同步清理排队消息。

#### P1-6：实时聊天轮次无法 `/rewind`，且 `>80` 条消息的会话可能误判 `is_earliest` 删除整会话
- **位置**：`src/app/state/lx/openclaw.rs`、`src/app/update/chat/openclaw/{events.rs,session.rs}`
- **错误原因**：
  1. 实时发送只写入本地合成 ID，未回填 Gateway 持久化 `entry_id`，导致当前会话刚聊完即触发 `/rewind` 必报 `OPENCLAW_REWIND_UNAVAILABLE`（`/fork` 也会误发合成 ID）；
  2. `LoadHistory` 仅拉最近 80 条消息且丢弃了 `page.has_more`，当会话超过 80 条消息时，回滚窗口内首条消息会被误判为整会话首轮从而调用 `sessions.delete` / `sessions.reset` 清空全量历史。
- **修复方案**：在 `LxOpenClawState` 记录 `history_has_more: bool`，仅当 `!history_has_more` 时允许 `is_earliest` 走删除/重置分支；单轮且 `!history_has_more` 时允许直接首轮 `/rewind`；在 `ChatTerminal(Final)` 正常结束后发起 `silent: true` 的后台 `OpenClawLoadHistory` 回填真实 `entry_id`（不闪烁 loading 态）。

#### P1-7：`/resume` 与任务跳转未保护当前流、提前覆写会话归属且切会话未清理旧瞬态
- **位置**：`src/app/update/chat/session.rs:203-279`、`src/app/update/chat/openclaw_tasks.rs:655-684`、`src/app/update/chat/openclaw/session.rs:628-650`
- **错误原因**：`resume_session` 未中止当前窗格自身的忙碌流，`open_session_in_automation_pane` 未检查忙碌态；两者都在 `HistoryLoaded` 到达前提前覆写 `session_id` 与 `selected_agent`，一旦加载失败造成消息与会话/Agent 错配；`on_openclaw_history_loaded` 切换不同会话时残留旧 `session_title`、`model_override`、`queued`、`ask`、`approvals`、`compact` 与 `rewind`。
- **修复方案**：切换前先中止当前窗格在途流并归位 `Idle`；借助 `pane` 关联的 `LoadHistory` 不再提前覆写 `session_id`/`selected_agent`（待 `HistoryLoaded` 到达后再原子提交目标会话与 Agent，失败时旧视图完好）；`on_openclaw_history_loaded` 检测到会话切换时完整清理上述瞬态字段。

#### P1-8：`entry_hit` 未传入 `OpenClawUiContext` 导致入口标签点击坐标漂移
- **位置**：`src/ui/main_content/lx.rs:269-275`、`src/event/mouse/press/lx.rs:272-274`
- **错误原因**：渲染路径调用 `layout_with_openclaw(area, lx, openclaw)`（已连接态 `desired_below = 0`），而点击命中 `entry_hit` 调用 `layout(area, lx)`（`openclaw = None` 回落为未配置引导卡 `desired_below = 9`）。在高度 `< 30` 的标准终端或分屏窗格中，点击 `Native · Automation · AI Web` 标签坐标偏移最多 9 行导致点不中。
- **修复方案**：新增 `entry_hit_with_openclaw(area, lx, openclaw, column, row)` 调用 `layout_with_openclaw`，并在 `src/event/mouse/press/lx.rs` 传入实时 OpenClaw 上下文，补充 24 行高度回归测试。

---

### P2（竞态 / 死代码 / 交互细节 / 状态一致性）

#### P2-1：`save_openclaw_to` 存在首次创建 `0644` 权限竞态窗口
- **位置**：`src/config/openclaw.rs:113-127`
- **错误原因**：先 `write_file_atomic`（默认 umask 创建临时文件并 `rename_over`），之后再 `restrict_file_permissions(path)`，首次保存含 `auth_token` 的文件会短暂以 `0644` 暴露。
- **修复方案**：参照 `src/config/ai/mod.rs` 在 `rename_over` 之前对临时文件施加 `restrict_file_permissions`（0600）。

#### P2-2：`/` 面板精简后仍残留整套 `commands.list` 无用 RPC 与死代码
- **位置**：`src/openclaw/client.rs`、`client/session.rs`、`client/rpc.rs`、`events.rs`、`protocol.rs`、`protocol/parsers.rs`、`src/app/{effects.rs,state/openclaw.rs,state/lx/openclaw.rs,update/pane/entry.rs,update/chat/openclaw/**}`、`src/event/chat/openclaw.rs`、`src/db/service.rs`、`src/ui/text/openclaw.rs`
- **错误原因**：Automation `/` 面板已收敛为固定 12 项核心 TUI 命令，`commands_for_agent` 已无任何读取方，但建连、切入口、切 Agent、建会话仍反复发 `commands.list` 并解析缓存；`SLASH_TAG_SKILL`、`total_unread`、`send_openclaw_text` 等已成死代码。
- **修复方案**：整体移除 `commands.list` 轮询、`OpenClawRefreshCommands`、`CommandsLoaded`、`commands_by_agent` 及上述死代码/常量。

#### P2-3：`auth.mode == "none"` 被客户端/探测器硬拒，且设置页空 Token 测试与提示矛盾
- **位置**：`src/config/openclaw.rs:215`、`src/openclaw/{client.rs:372,probe.rs:43}`、`src/settings/service/openclaw.rs:163-173`
- **错误原因**：本机探测已支持 `auth.mode == "none"`，但客户端与探测器仍对空 `auth_token` 一律报 `NotConfigured`；设置页 `POST /api/openclaw/test` 未在空 Token 时回退到磁盘已存 Token 或本机自动探测。
- **修复方案**：把 `allow_empty_token` 传递给客户端与探测器；`POST /api/openclaw/test` 收到空 Token 时优先复用磁盘已保存 Token（URL 一致时），否则回退本机自动探测。

#### P2-4：半开连接下 `ws_tx.close().await` 无超时且 `backoff_wait` 唤醒未清零 `attempt`
- **位置**：`src/openclaw/client/session.rs:210-226`、`src/openclaw/client.rs:420, 449, 482-512`
- **错误原因**：TCP 半开时 `ws_tx.close().await` 可能长时间卡死阻止热更新与退出；`backoff_wait` 被 `Reconfigure`/`ReconnectNow` 提前唤醒时未清零退避计数 `attempt`。
- **修复方案**：为 `ws_tx.close()` 包裹 `500ms` 超时（握手写帧也加超时）；`backoff_wait` 区分控制唤醒并重置 `attempt = 0`。

#### P2-5：`connect` 握手非协议错误全部归类为致命 `AuthFailed`
- **位置**：`src/openclaw/client.rs:300-322, 427-446`
- **错误原因**：`classify_connect_error` 未检查 `err.retryable` 与错误关键字，把网关重启期的瞬时错误也当成致命认证失败并停止自动重连。
- **修复方案**：`err.retryable == Some(true)` 优先归为 `NetworkError`；仅明确匹配认证/令牌/配对错误码或关键字时归为致命 `AuthFailed`，其余按可重试网络错误退避重连。

#### P2-6：`/tasks` 滚轮失效、列表收缩未钳制 `selected`、键盘切换漏重置窗口
- **位置**：`src/event/mouse/wheel.rs:599-621`、`src/app/update/chat/openclaw_tasks.rs:182-231`、`src/app/update/chat/openclaw/{rpc_results.rs,events.rs}`
- **错误原因**：`wheel.rs` 对 `SlashPanel::OpenClawTask` 直接吞掉滚轮未步进选中项；列表变短后未调用 `panel.clamp(len)` 导致高亮消失；键盘切 Tab/`a` 漏重置 `window` 与 `expanded_cron_job_id`。
- **修复方案**：在 `wheel.rs` 补齐 `OpenClawTask` 滚轮滚动；列表更新事件后对打开的 `/tasks` 面板执行 `clamp`；统一键盘与鼠标的窗口复位行为。

#### P2-7：`/resume` 删除/刷新未同步 `HistoryPanel.filtered`；OpenClaw 改名未拆离 `<agent_id>: ` 前缀
- **位置**：`src/app/update/resume_edit.rs:238-279`、`src/app/update/chat/session.rs:192`、`src/app/update/chat/openclaw/rpc_results.rs:280-288`
- **错误原因**：`on_session_removed` 未重算 `panel.filtered` 造成越界/错位，`on_history_listed` 忽略已有 `filter`；OpenClaw 改名弹窗把展示用的 `<agent_id>: ` 拼入编辑框并污染 `session_title`。
- **修复方案**：删除与列表回投统一调用 `panel.refilter(&q)`；OpenClaw 改名弹窗打开时剥离展示前缀，改名回写 `/resume` 行时保留 `<agent_id>: ` 前缀且 `chat.session_title` 保持纯净。

#### P2-8：会话操作瞬态清理不全、`rewind.armed_at` 残留与跨会话审批误落窗格
- **位置**：`src/app/update/chat/openclaw/{rpc_results.rs,events.rs,session.rs}`、`src/app/update/chat/rewind.rs:105`
- **错误原因**：`SessionReset`/`Deleted`/`SessionChanged` 未清 `ask`/`approvals`/`compact`/`rewind`/`queued`；`SessionCompacted`/`Rewound` 触发重载前未设 `loading_session = true`；`RpcFailed` 漏清 `pending_fork_refill`；`open_openclaw_rewind` 失败未清 `armed_at`；带明确 `session_key` 的审批/提问找不到对应打开会话时会回退弹到其它正在聊天的窗格。
- **修复方案**：补齐上述瞬态清理与 `loading_session` 标记；`RpcFailed("sessions.fork")` 清 `pending_fork_refill`；`rewind.rs` 失败分支清 `armed_at`；有明确 `session_key` 时严格匹配对应会话窗格（仅在无 `session_key` 时回退焦点窗格）。

#### P2-9：`background_connect` 未生效与工作区 `FocusGained` 未同步磁盘配置
- **位置**：`src/event/{mod.rs,standalone.rs}`、`src/event/chat/openclaw.rs`
- **错误原因**：`OpenClawSettings::background_connect` 未参与连接启停判定，导致设置页开关空转；工作区模式 `FocusGained` 未像独立模式那样调用 `disk_config.sync_if_changed`。
- **修复方案**：在 `OpenClawBridge` 与主/独立事件循环按 `enabled && (background_connect || state.has_any_automation_pane())` 动态启停后台连接；工作区模式 `FocusGained` 同步调用 `disk_config.sync_if_changed`。

---

### P3（延后建议 / 长期优化）

- **P3-1**：`src/openclaw/attachments.rs` 在计算 `remaining_wire_budget` 时动态扣除 `message.len()` 与每条附件的 JSON 键开销，并在降级追加路径行时同步扣减预算。
- **P3-2**：`src/openclaw/client/rpc.rs` 在 `sessions.create` / `sessions.fork` 返回 `ok: true` 但缺失 key 时改发 `RpcFailed`；`AbortChat` 过滤空白 `run_id`。
- **P3-3**：`src/openclaw/probe.rs` 复用 `config::openclaw::validate` 完整 URL 校验；TUI `idempotency_key` 附带进程级随机前缀避免跨重启键冲突。
- **P3-4**：按职责拆分 `src/app/update/chat/openclaw/tests.rs`（1202 行，低于 1500 上限但高于 1000 建议线），并关注 `src/ui/text.rs`（997 行）避免后续新增文案越过 1000 行上限。

---

## 三、修复记录与验证结果

### 3.1 `P0` + `P1` + `P2` 全量修复清单（共 18 项，已全部清零）

- **P0-1**：`src/app/state/lx/chat.rs`、`src/app/update/pane/entry.rs`、`src/app/update/chat/openclaw/{session,rpc_results,events}.rs` — `reset_session_view()` 与切入口/切 Agent 路径显式复位 `RequestState::Streaming -> Idle` 及 `active_run_id = None`。
- **P1-1**：`src/settings/service/openclaw.rs`、`assets/web.html`、`assets/settings_openclaw.js` — `GET /api/openclaw` 脱敏返回 `has_token` / `token_preview`；`PUT /api/openclaw` 空提交保留磁盘已有 Token，仅 `clear_token: true` 时清空。
- **P1-2**：`src/platform/notify.rs`（及新增 `src/platform/notify/tests.rs`）— 后台线程带 5s 超时 `try_wait()` 并兜底 `kill()` + `wait()` 回收 `Child`，消除僵尸进程泄漏。
- **P1-3**：`src/openclaw/attachments.rs` — 读盘前先行校验 `meta.is_file()` 与 `meta.len()` 预算，超限或特殊文件直接降级本地路径引用。
- **P1-4**：`src/openclaw/client/session.rs` — WS 断连、`Reconfigure`、`ReconnectNow` 退出前排空在途 `pending` RPC，回投携带 `pane` / `op` / `session_key` 的 `RpcFailed`。
- **P1-5**：`src/openclaw/{mod,client,client/rpc,client/session,events}.rs`、`src/event/chat/openclaw.rs`、`src/app/effects.rs`、`src/app/update/chat/openclaw/**` — `pane: Option<PaneId>` 全链路透传；`on_chat_terminal` 校验 `run_id` 防止过期终态截断新流；`stop_openclaw_run` 清理关联排队项。
- **P1-6**：`src/app/state/lx/openclaw.rs`、`src/app/update/chat/openclaw/{events,history,session,rpc_results}.rs` — 记录 `history_has_more` 防止 `>80` 条会话误判 `is_earliest` 删整会话；`ChatTerminal(Final)` 后静默 `LoadHistory` 回填真实 `entry_id` 并支持首轮安全 `/rewind`。
- **P1-7**：`src/app/update/chat/{session,openclaw_tasks}.rs`、`src/app/update/chat/openclaw/{session,rpc_results}.rs` — `/resume` 与任务跳转先中止在途流，改为 `HistoryLoaded` 到达后原子提交会话与 Agent 归属，并清理全部旧瞬态。
- **P1-8**：`src/ui/main_content/lx.rs`、`src/event/mouse/press/lx.rs` — 新增 `entry_hit_with_openclaw` 对齐 `<30` 行窄高窗格入口点击命中区域，补充 24 行回归测试。
- **P2-1**：`src/config/openclaw.rs` — `save_openclaw_to` 改为先对临时文件施加 `0o600` 权限再 `rename_over`，消除 `0644` 竞态窗口。
- **P2-2**：`src/openclaw/**`、`src/app/**`、`src/event/chat/openclaw.rs`、`src/ui/text/openclaw.rs` — 彻底移除冗余 `commands.list` RPC、事件、缓存字段及死常量。
- **P2-3**：`src/config/openclaw.rs`、`src/openclaw/{client,probe}.rs`、`src/settings/service/openclaw.rs` — 支持 `auth.mode == "none"`（`allow_empty_token`）；`POST /api/openclaw/test` 空 Token 时按优先级回退已存 Token 或本机探测。
- **P2-4**：`src/openclaw/client/{session,mod}.rs` — 为 `ws_tx.close()` 及握手写帧增加超时保护；`backoff_wait` 区分 `Reconfigure` / `ReconnectNow` 立即重连并归零 `attempt`。
- **P2-5**：`src/openclaw/client.rs` — 优化 `classify_connect_error`：`retryable == Some(true)` 与非认证类错误按 `NetworkError` 退避重连，同时**移除 `"mismatch"` 关键词误匹配**（避免 `"token mismatch"` 等认证报错被误判为 `ProtocolMismatch`）。
- **P2-6**：`src/event/mouse/wheel.rs`、`src/app/update/chat/openclaw_tasks.rs`、`src/app/update/chat/openclaw/{rpc_results,events}.rs` — 补齐 `/tasks` 鼠标滚轮支持、列表收缩钳制 `selected` 及键盘切换 `Tab`/`a` 的窗口复位。
- **P2-7**：`src/app/update/resume_edit.rs`、`src/app/update/chat/session.rs`、`src/app/update/chat/openclaw/rpc_results.rs` — `/resume` 删除/刷新后同步调用 `panel.refilter`；OpenClaw 改名剥离与回填 `<agent_id>: ` 展示前缀不污染 `session_title`。
- **P2-8**：`src/app/update/chat/openclaw/{rpc_results,events,session}.rs`、`src/app/update/chat/rewind.rs` — 补全会话生命周期瞬态清理与 `loading_session` 标记；`RpcFailed("sessions.fork")` 清 `pending_fork_refill`；`rewind` 失败清 `armed_at`；按 `session_key` 严格路由审批与提问。
- **P2-9**：`src/event/{mod,standalone}.rs`、`src/event/chat/openclaw.rs` — `OpenClawBridge` 与主/独立事件循环严格按 `enabled && (background_connect || has_automation_pane)` 动态启停连接；工作区宿主 `FocusGained` 同步调用 `disk_config.sync_if_changed`。
- **回归单测增量**：`src/app/update/chat/openclaw/regression_tests.rs`（新增）及 `src/config/openclaw/tests.rs`、`src/platform/notify/tests.rs`、`src/openclaw/tests.rs`、`src/settings/service/openclaw/tests.rs`、`src/event/chat/openclaw/tests.rs`、`src/event/mouse/tests.rs`。

### 3.2 验证结果

- `cargo fmt --check`：通过
- `cargo clippy --all-targets -- -D warnings`：0 warnings
- 定向与模块单元测试全部通过：
  - `openclaw::` / `config::openclaw` / `settings::service::openclaw` / `event::chat::openclaw` / `app::update::chat::openclaw`：62/62 通过
  - `platform::notify`：7/7 通过
  - `ui::main_content::lx::openclaw_tasks`：9/9 通过
  - `event::mouse`：8/8 通过
  - `app::state::lx::mention`：46/46 通过
  - `app::update::tests::lx_slash`：3/3 通过
- 前端资产契约测试：`tests/web_assets.rs`：6/6 通过
- 本机真实 Gateway 端到端测试：`cargo test --test openclaw_live -- --ignored`：1/1 通过（直连本机 OpenClaw `2026.9.3` + Gemini `google/gemini-3.8-flash`，测试结束后 0 残留会话）
- 主分支合并验证（`dev` `f934486e`，已清理 `.worktrees/lx-automation-openclaw`、分支 `feat/lx-automation-openclaw` 及隔离库 `~/.lx-t-dev/db/worktrees/lx-automation-openclaw-76bc7d7d`）：
  - 解决 `src/settings/service/handlers.rs` 路由冲突（保留 `/api/openclaw` 与 `/api/home`），并消除 `openclaw::tests::reconnects_automatically_after_server_drops_connection` 与 `send_mention_catalog_rpcs` 并发写帧导致的断连竞态；
  - `cargo fmt --check` 通过，`cargo clippy --all-targets -- -D warnings` 0 warnings；
  - `settings::service::`（88/88）、`openclaw::`（62/62）、`config::openclaw`（10/10）、`platform::notify`（7/7）、`app::update::chat::openclaw`（25/25）、`ui::main_content::lx::openclaw_tasks`（9/9）、`event::chat::openclaw`（4/4）、`event::mouse`（8/8）、`app::state::lx::mention`（46/46）、`app::update::tests::lx_slash`（3/3）、`tui::tests`（1/1）、`tests/web_assets.rs`（6/6）与 `tests/openclaw_live.rs --ignored`（1/1）全部通过（全量 `--lib` 6346 通过，仅 3 项既有无关 `event::tests::workspace_history::*` 受 `98fc8732` CWD 持久化影响）。
