# Automation 局域网多主机 OpenClaw、Notice/Tasks 模态与底部 Todo 居中 — 代码评审报告 (`review.md`)

- **评审范围**：工作区 `.worktrees/lan-openclaw-notice-todo`（分支 `feat/lan-openclaw-notice-todo` 相对 `dev` 的全部 10 个提交 + 后续补充改动，涵盖多主机 OpenClaw、`Send: <Mode>`、两级 `/resume`、懒创建会话、`background_connect: false`、Notice 模态、Tasks 模态、零闪烁切换与底部 Todo 居中）。
- **处置状态**：**全部 25 项问题已修复并随 `feat/lan-openclaw-notice-todo` 合入 `dev`（merge commit `6ebf411a`）；工作树、分支与隔离开发库均已移除。**
- **评审方式**：委派 3 个并行只读 subagent 分别深度审计：
  1. 协议 / 配置 / 连接池 / 远程附件 / Web 设置后端与前端；
  2. `app/state` 与 `app/update` 状态机、多主机隔离与 Toast 归属规范；
  3. TUI 渲染 / 命中 / 键盘鼠标路由 / 模态规范 / 底部 Todo 栏。
- **严重度定义**：
  - `P0`：严重安全漏洞、数据损坏、崩溃阻断（本次未发现）；
  - `P1`：安全凭据外泄、核心功能失效、并发热循环、违反项目强约束规范；
  - `P2`：边界缺陷、竞态条件、可控 Panic、窄屏可用性缺陷、规范违背；
  - `P3`：交互打磨、状态卫生、死代码清理与文档漂移。

---

## P0（无）

经全量静态与代码路径核查，未发现未授权命令执行、路径遍历逃逸、XSS（`innerHTML`）或生产代码 `unwrap()`/`expect()` 泄漏。

---

## P1（5 项）

### P1-1：修改主机 URL 后，旧主机的 `auth_token` 会被发给新端点（凭据外泄）

- **关键点**：`src/settings/service/openclaw.rs:286-307`（`resolve_put_tokens`）、`src/settings/service/openclaw.rs:525-557`（`resolve_empty_test_auth`）
- **错误原因**：`resolve_empty_test_auth` 与 `resolve_put_tokens` 在主机 `gateway_url` 变更时仅按 URL 过滤并清空了 `device_token`，但当表单 `auth_token` 留空时仍无条件继承磁盘旧主机的 `auth_token`。用户把已有主机改成新 IP/URL 后点 Test 或 Save，旧主机共享令牌会被发送到新端点并持久化到新主机配置。
- **修复方案**：两处均增加 `gateway_url == effective_url` 校验——URL 变更且未显式输入新令牌时返回空串，绝不跨端点继承旧 `auth_token`；补充回归单测。
- **状态**：已修复

### P1-2：`show_openclaw_toast` 绕过模态感知分派，违反 `AGENTS.md` Toast 归属规则

- **关键点**：`src/app/update/chat/openclaw.rs:897-908`、`src/app/update/interaction.rs:180-223`
- **错误原因**：`show_openclaw_toast` 直接调用 `show_lx_toast` 写入底层 `pane.lx.toast`，未检测 `state.overlay`。当 `Overlay::OpenClawTasks` 或 `Overlay::OpenClawNotice` 等模态保持打开时触发的任务/定时 RPC 失败提示会被模态压暗并遮挡，违反 `AGENTS.md`「弹窗未关闭时必须在屏幕顶部正中央全局显示」的硬规则。
- **修复方案**：`show_openclaw_toast` 统一经 `crate::app::update::show_toast_at(state, Some(pane), Toast::new(kind, message, Some(pane), Instant::now()))` 分派；无模态时继续落 `pane.lx.toast`，有非 `Menu` 模态时自动升为全局顶部 Toast。
- **状态**：已修复

### P1-3：跨主机 / 未绑定会话 RPC 失败无反馈目标，且缺失客户端时命令静默丢弃导致窗格卡死

- **关键点**：`src/openclaw/client/rpc.rs:824-838`、`src/event/chat/openclaw/dispatch.rs:197-224`、`src/event/chat/openclaw.rs:308-312`、`src/app/update/chat/openclaw/rpc_results.rs:670-701`
- **错误原因**：
  1. `OpenClawPatchSession` / `OpenClawDeleteSession` 丢弃了 `pane`，`/resume` 二级列表对未绑定会话改名/删除失败时找不到反馈窗格；
  2. `tasks.*` / `cron.*` 失败 `RpcFailed` 不含 `pane` 与 `session_key`，在 Tasks 模态 `All OpenClaw` 作用域跨主机操作失败时完全静默；
  3. `OpenClawBridge::send_command` 在目标主机客户端不存在（如刚重载移除）时直接静默丢弃命令，未回投 `RpcFailed`，导致已进入 `Committing` / `loading_session` 的窗格永久卡住。
- **修复方案**：为 `PatchSession` / `DeleteSession` 透传 `pane`；`on_rpc_failed` 在 `targets` 为空且 `Overlay::OpenClawTasks` 打开时回退到 `dialog.source_pane`；`send_command` 返回是否投递成功，投递失败时对关键 RPC 回投 `OpenClawRpcResult::RpcFailed`。
- **状态**：已修复

### P1-4：删除主机后旧窗格会话 ID 被 legacy 解析误路由到 `local`，且晚到事件会复活已删除主机

- **关键点**：`src/app/state/lx/openclaw.rs:27-43`、`src/app/state/openclaw.rs:222-235,361-383`、`src/app/update/pane/entry.rs:26-45`、`src/event/config_reload/mod.rs:404-420`、`src/event/inventory.rs:114-126`
- **错误原因**：配置删除某台主机后，`prune_unconfigured_gateways` 仅移除 runtime 条目而未清理仍绑定该主机的 Automation 窗格。之后 `parse_openclaw_session_id` 因首段不在已知主机集合而无条件回落到 `(LOCAL_GATEWAY_ID, rest)`，导致 `/reset`、`/compact`、`/delete`、发送消息发往本机；同时已删除主机关闭前已排队的晚到事件仍会通过 `ensure_gateway` 复活并在 `ordered_gateway_ids` / `All` 作用域重新露头。
- **修复方案**：配置热重载与设置保存后同步复位绑定已删除主机的 Automation 窗格到默认主机并清空失效会话；`resolved_gateway_id` 与 `set_lx_entry` 校验主机在配置内；`ordered_gateway_ids` 仅保留当前配置中的主机（非配置僵尸条目不参与列表聚合）。
- **状态**：已修复

### P1-5：握手成功后短时断线把退避重置为 1 秒，造成 LAN 1s 热循环重连

- **关键点**：`src/openclaw/client.rs:697-713`
- **错误原因**：`SessionExit::Disconnected` 无条件把 `attempt` 重置为 `1`，`backoff_wait(1)` 固定休眠 1 秒。若远端网关重启或 `hello-ok` 后立即踢断，客户端将每秒反复完整重连，极易触发远端 `AUTH_RATE_LIMITED`。
- **修复方案**：记录会话建立时刻 `session_started = Instant::now()`，仅当会话稳定存活 `>= 60s` 时才重置 `attempt = 1`，否则递增 `attempt`。
- **状态**：已修复

---

## P2（12 项）

### P2-1：非 ASCII URL 字节切片触发 Panic + `validate_gateway_url` 大小写敏感不一致

- **关键点**：`src/config/openclaw.rs:512-536,771-777`、`src/settings/service/openclaw.rs:858-861`
- **错误原因**：三处直接用 `&trimmed[..5]` / `&trimmed[..6]` 判断 `ws://` / `wss://`，遇到多字节 UTF-8（如 `"ws:中"`）因字节下标非字符边界而 panic；`validate_gateway_url` 大小写敏感，与 `is_loopback_gateway_url` 语义冲突。
- **修复方案**：在 `src/config/openclaw.rs` 新增无切片、大小写不敏感的共享 helper `strip_ws_scheme`，四处统一复用并补非 ASCII 与大写 scheme 单测。
- **状态**：已修复

### P2-2：`openclaw.json` 双写入方竞态丢配置 + `config_reload` 覆盖刚颁发的内存 `device_token`

- **关键点**：`src/event/chat/openclaw.rs:389-416`、`src/settings/service/openclaw.rs:559-584,777-842`、`src/event/config_reload/mod.rs:404-419`
- **错误原因**：TUI 异步持久化 `device_token` 与 Web 设置服务各自独立 `load → modify → rename`，无进程内互斥锁，并发写盘会互相覆盖；且 `DiskConfigWatcher` 直接整份替换 `state.openclaw_config`，若异步落盘尚未完成会把刚收到的内存 `device_token` 回滚掉，引发无效重连。
- **修复方案**：在 `src/config/openclaw.rs` 提供进程级静态互斥锁 `openclaw_config_io_lock()` 串行化所有 `openclaw.json` 读-改-写；`config_reload` 在同 ID 同 URL 且磁盘 `device_token` 仍为空时保留刚颁发的内存非空 `device_token`。
- **状态**：已修复

### P2-3：懒创建会话期间输入框未清空造成二次 Enter 重复发送 + 并发创建缺少 `attempt_id` 隔离

- **关键点**：`src/app/update/chat/openclaw.rs:415-437`、`src/app/effects.rs:554-559`、`src/openclaw/client/rpc.rs:172,679-690,851-858`、`src/app/update/chat/openclaw/rpc_results.rs:27-53,754-764`
- **错误原因**：
  1. `try_send_openclaw` 触发懒创建时未按 `clear_input` 清空输入框，用户看到 loading 再按 Enter 会把同一草稿压入队列，首轮完成后重发一次；
  2. `sessions.create` 缺少 `attempt_id`，发送 A → `/new` → 发送 B 时，A 的迟到成功/失败回执会劫持或误清 B 的创建流程。
- **修复方案**：懒创建分支按 `clear_input` 清空输入框（失败继续由 `on_rpc_failed` 恢复）；全链路为 `CreateSession` 增加 `attempt_id: u64`，仅匹配窗格 `pending_create_attempt_id` 的回执才生效。
- **状态**：已修复

### P2-4：`/resume` 一级主机面板检查过期的 `entry.connected` 快照，上线后按 Enter 仍被拒绝

- **关键点**：`src/app/update/chat/slash.rs:288`、`src/app/update/chat/openclaw/session.rs:202-219`、`src/app/update/chat/openclaw/events.rs:34-55`
- **错误原因**：`OpenClawResumeHostEntry.connected` 固化为打开面板时的状态。在 `background_connect: false` 下切入 Automation 立刻 `/resume`，即使主机随后连上，回车仍因 `!entry.connected` 被拒，并弹出 `"<host> is connected"` 的自相矛盾提示。
- **修复方案**：回车仅检查实时 `state.openclaw.is_connected_for(&entry.gateway_id)`；在 `ConnectionChanged` 时同步刷新所有已打开 `OpenClawResumeHost` 面板的 `connected` 与 `status_tag`。
- **状态**：已修复

### P2-5：会话加载中执行 `/reset`、`/compact`、`/fork`、`/model` 未守卫，会误操作旧会话或跨主机 patch 模型

- **关键点**：`src/app/update/chat/slash.rs:337-420`、`src/app/update/chat/openclaw/session.rs:140-171,374-450`
- **错误原因**：`/resume` 拉取历史期间 `chat.session_id` 仍为旧会话，而命令面板采纳 `/reset`、`/compact`、`/fork`、`/model` 未调用 `block_if_session_loading`。
- **修复方案**：Automation 模式下会话级命令入口统一调用 `block_if_session_loading` 拦截。
- **状态**：已修复

### P2-6：`task` 删除事件携带嵌套 `task` 对象时被静默丢弃；活跃任务状态集与 `canceled` 拼写不一致

- **关键点**：`src/openclaw/events.rs:639-657`、`src/openclaw/protocol/parsers.rs:199-230`、`src/app/state/openclaw.rs:483-488`
- **错误原因**：`parse_task_event` 在 `action == "deleted"` 时置 `task = None` 且未从 `task_val` 读取 `taskId`/`id`，导致嵌套删除事件返回 `None` 被丢弃；`parse_task_row` 的 `is_active` 未涵盖 `active|in_progress|starting`，`can_retry` 漏掉美式 `canceled`。
- **修复方案**：`task_id` 回退查 `first_str(task_val, &["taskId", "id"])`；`parse_task_row` 统一匹配活跃状态集合并兼容 `cancelled` / `canceled`。
- **状态**：已修复

### P2-7：失效 `device_token` 回退共享 `auth_token` 成功后未清理缓存与磁盘，每次重连重复撞墙

- **关键点**：`src/openclaw/client.rs:223-253,599-624,681-689`、`src/app/update/chat/openclaw/events.rs:65-73`、`src/event/chat/openclaw.rs:389-416`
- **错误原因**：`connect_ws_handshake_with_fallback` 回退成功但远端未重新颁发 `deviceToken` 时，旧 `device_token` 仍留在内存缓存与磁盘，后续每次重连都先发一次注定失败的握手。
- **修复方案**：回退成功后若 `hello_ok.device_token` 为空，清空 `cached_device_token` 并发出清空事件同步清除内存与磁盘中的失效 `device_token`。
- **状态**：已修复

### P2-8：远程 `@folder` 打包忽略 `policy.max_attachment_bytes`、未排除私钥文件名、带空格 `@路径` 改写残留 `@`

- **关键点**：`src/openclaw/attachments/remote.rs:37-41,485-580,791-901`
- **错误原因**：`bundle_remote_folder` 未受 `policy.max_attachment_bytes` 限制；敏感文件（`*.pem`、`*.key`、`id_rsa`、`id_ed25519` 等）会被当纯文本上传；raw 路径替换未吞掉紧邻前置 `@`，导致 `@/path/My File.txt` 改写为 `@[Attached file: ...]`。
- **修复方案**：传入 `policy.max_attachment_bytes` 钳制 `bundle_byte_limit`；增加敏感文件名/扩展名黑名单；raw 路径匹配若紧跟 `@` 则一并替换。
- **状态**：已修复

### P2-9：`token_preview` 对 8–9 位令牌暴露全文；`is_loopback_gateway_url` 漏掉 IPv6-mapped IPv4

- **关键点**：`src/config/openclaw.rs:493-509,613-626`、`assets/settings_openclaw.js:44-62`
- **错误原因**：`chars.len() >= 8` 时 `first4...last4` 对 8 位令牌等于明文输出；`Ipv6Addr::is_loopback()` 不识别 `::ffff:127.0.0.1`。
- **修复方案**：`token_preview` 在 `< 12` 字符时一律返回 `"••••"`，`12..16` 返回 `first2...last2`，`>= 16` 返回 `first4...last4`；`is_loopback_gateway_url` 与 JS `isLoopbackUrl` 识别 `::ffff:127.x.x.x`。
- **状态**：已修复

### P2-10：Notice / Tasks 模态滚动条缺少 thumb 拖拽（点 thumb 跳变）+ 超小屏 `< 32×10` 隐形模态吞输入

- **关键点**：`src/app/overlay/{openclaw_notice,openclaw_tasks}.rs`、`src/ui/overlay/{openclaw_notice,openclaw_tasks}.rs`、`src/event/overlay.rs`、`src/event/mouse/{press,drag,release}.rs`
- **错误原因**：两模态未维护 `scroll_drag` 且未接入 `scrollbar::thumb_grab_offset` / `offset_from_drag_row` / `offset_from_track_row`，违反 `tui-design-requirements.md:73`；屏幕 `< 32×10` 时渲染早退不画任何内容但 `state.overlay` 仍吞掉所有按键。
- **修复方案**：两模态增加 `scroll_drag: Option<u16>` 接入标准滚动条按压/拖拽/释放；小屏下将最小模态阈值放宽并在无法容纳列表时绘制极简清底提示框（含 `Esc` 提示），杜绝“有 overlay 无画面”。
- **状态**：已修复

### P2-11：Notice / Tasks 窄宽降级压没主内容 + kitty `Shift+Tab` 切错方向 + 组件内硬编码可见文案

- **关键点**：`src/ui/overlay/{openclaw_notice,openclaw_tasks}.rs`、`src/ui/main_content/lx/status/openclaw.rs:68-69`、`src/ui/text/openclaw.rs`、`src/input/mod.rs:512-513`
- **错误原因**：Notice 窄宽时 host 与 inline 按钮把标题挤成 0；Tasks 窄宽时第 3 个活跃 Tab 不可见且 80 列就切掉 `esc close`；kitty 协议下 `Tab+SHIFT` 命中 `KeyCode::Tab => Right`；多个用户可见英文字符串及 `"❯ "` 硬编码在组件文件内（违反 `code-writing-standards.md:12`）。
- **修复方案**：全部可见文案迁至 `src/ui/text/openclaw.rs` 并复用 `text::AGENT_SELECTED_MARKER`；Notice 标题保底宽度、窄宽隐藏 inline 按钮；Tasks 顶栏窄宽保证活跃 Tab 完整可见、底栏右对齐固定动态 `esc` 提示（`esc cancel`/`esc collapse`/`esc close`）；`input/mod.rs` 优先匹配 `KeyCode::Tab if SHIFT => Left`。
- **状态**：已修复

### P2-12：`/rewind` 首轮删除竞态丢草稿回填 + 模态遮挡时 `is_actively_viewing_session` 静默吞掉 Notice

- **关键点**：`src/app/update/chat/openclaw/{events.rs:370-388,rpc_results.rs:329-353}`、`src/app/update/chat/openclaw_tasks.rs:652-720`
- **错误原因**：`session.changed(deleted)` 先于 `SessionDeleted` RPC 到达时直接清空 `pending_delete_refill` 导致草稿丢失；`is_actively_viewing_session` 未判断 `state.overlay`，模态遮挡会话期间到达的 Notice 被静默吞掉。
- **修复方案**：抽共享会话删除清理 helper 保留并回填 `pending_delete_refill`；`is_actively_viewing_session` 要求 `state.overlay.is_none() || matches!(state.overlay, Some(Overlay::Menu(_)))`；`in_app_alerts == false` 补 `tracing::debug!`。
- **状态**：已修复

---

## P3（8 项）

### P3-1：Tasks 模态交互与规范细节打磨
- **关键点**：`src/app/overlay/openclaw_tasks.rs`、`src/app/update/chat/openclaw_tasks.rs`、`src/ui/overlay/openclaw_tasks.rs`、`src/event/mouse/wheel.rs`
- **错误原因**：`Enter`/`Space`/`h` 未清除 `confirm_delete_cron_id`；`max_scroll == 0` 时滚轮仍锁 `viewport = Some(0)`；列表收缩 `clamp` 未清理过期 `viewport`；滚轮滚动未清过期悬停；顶边框内缺少粗体标题行（`tui-design-requirements.md:32`）；`source_pane` 失效时未关闭模态。
- **修复方案**：非 `d` 动作清空删除确认；`max_scroll == 0` 不写 `viewport`；列表收缩时钳制/复位 `viewport`；滚轮清除 `hovered_row`；补顶行粗体标题 `OpenClaw`；动作前校验 `source_pane` 存活。
- **状态**：已修复

### P3-2：Notice 模态键位、跨工作区跳转与离线文案打磨
- **关键点**：`src/input/mod.rs`、`src/app/update/chat/openclaw_notice.rs`、`src/app/update/chat/openclaw/rpc_results.rs`、`src/ui/text/openclaw.rs`
- **错误原因**：Notice 缺少 `PageUp`/`PageDown`/`Home`/`End`；离线/连接中/待配对统一显示 `"offline"`；跨工作区 Open 绕过 `switch_workspace`/`switch_tab`；`pending_load_fallback_create` 过度依赖英文错误子串匹配。
- **修复方案**：补翻页与首末键位；按实时连接态区分 `connecting`/`pairing required`/`offline` 提示；跨工作区跳转调用标准切换逻辑；`pending_load_fallback_create` 在任意 `chat.history` 失败时均可优雅回退空白会话。
- **状态**：已修复

### P3-3：Automation `Shift+Tab` 切 Send Mode 在输入面板打开时误触发
- **关键点**：`src/app/update/pane.rs:555-559`
- **错误原因**：`@` 提及、`refer`、`/` 面板未消费 `PrevStep`，导致按 `Shift+Tab` 穿透切换 Send Mode。
- **修复方案**：仅在无打开输入面板（`!mention_visible() && !refer_active() && slash.is_none() && panel.is_none()`）时切换 Send Mode。
- **状态**：已修复

### P3-4：Web 设置页挂起主机显示红色 `Disabled` 及通知开关提示缺失
- **关键点**：`src/event/chat/openclaw/summary.rs`、`assets/settings_openclaw.js`、`assets/web.html`
- **错误原因**：`background_connect: false` 且无 Automation 窗格时，已启用主机运行态为 `Disabled`，前端误显示为红色 `Disabled`；通知开关未提示需后台连接或打开 Automation 窗格。
- **修复方案**：`summary.rs` 对已启用但按需挂起的主机输出 `status: "idle"`（前端以中性徽标展示 `Idle (on demand)`）；通知选项补充简短英文说明（同时严控 `assets/settings_openclaw.js` ≤ 1000 行）。
- **状态**：已修复

### P3-5：私密文件创建即 `0o600` + 损坏 `openclaw_device.json` 输出告警日志
- **关键点**：`src/platform/`、`src/config/openclaw.rs:377-395`、`src/openclaw/client.rs:200-209`
- **错误原因**：临时文件先默认权限创建再 `chmod`；`client.rs` 静默吞掉设备身份读取错误并生成临时密钥。
- **修复方案**：Unix 下通过 `src/platform/` 封装 `OpenOptions::mode(0o600)` 创建临时文件；`client.rs` 降级生成临时密钥时输出 `tracing::warn!`。
- **状态**：已修复

### P3-6：Todo 分割线 `avail == base_w` 时过度丢弃 `todo` 标签
- **关键点**：`src/ui/right_panel/prompt/todo_bar.rs:195-201`
- **错误原因**：`avail <= base_w` 在刚好 4 列时把基础 `todo` 标签也丢弃。
- **修复方案**：改为 `avail < base_w`（保留 meta 的 `<` 判断）。
- **状态**：已修复

### P3-7：清理遗留死代码与未用常量
- **关键点**：`src/app/update/chat/openclaw/session.rs:715-716`、`src/app/state/lx/openclaw.rs`、`src/ui/text/openclaw.rs`、`src/ui/main_content/lx/brand.rs:398-400`
- **错误原因**：迭代演进后残留 `const _: fn() -> HashSet<String>`、`OpenClawTaskTab::ALL`、`OpenClawTaskScope::label`、`parse_openclaw_session_id_with_config`、`OPENCLAW_TASKS_PANEL_FOOTER`、`OPENCLAW_SCOPE_CURRENT_AGENT` 及不可达 `Connecting` 分支。
- **修复方案**：一并清理，保持代码库精简。
- **状态**：已修复

### P3-8：规范与特性文档同步
- **关键点**：`docs/standards/html-assets.md`、`docs/feature/lx-automation-lan-openclaw-notice-and-todo/{design.md,task.md}`
- **错误原因**：`html-assets.md` 未登记 `settings_openclaw.js`；`design.md` 与 `task.md` 尚未补充后期新增的 `Send: <Mode>`、两级 `/resume`、统一懒创建会话、`background_connect: false`、居中 Tasks 模态、终态任务修复与零闪烁切换。
- **修复方案**：同步更新三份文档至与最终实现完全一致。
- **状态**：已修复

---

## 合并落地记录（已完成）

- **合并提交**：`6ebf411a`（`merge: integrate LAN multi-host OpenClaw, notice center and on-demand connect`），合入 `dev` 后已移除 `.worktrees/lan-openclaw-notice-todo`、`feat/lan-openclaw-notice-todo` 分支与隔离开发库 `~/.lx-t-dev/db/worktrees/lan-openclaw-notice-todo-8312aa92`。
- **冲突处置**（`Overlay` 体系双方各加变体，全部保留双方功能）：
  - `src/app/overlay.rs`：`OverlayKind` / `Overlay` / `kind()` 同时保留 `MoveTodo` 与 `OpenClawNotice`、`OpenClawTasks`；
  - `src/app/update/dialog.rs`：按键路由先 `MoveTodo` 后两个 OpenClaw 模态，各自独立 `return None`，`OverlayKind` 匹配合并两侧；`src/app/overlay/tests.rs` 同时断言三种 `kind()`；
  - `src/event/mouse/{press,drag,wheel}.rs`、`src/ui/overlay.rs`：滚动条命中/拖拽/滚轮与渲染分派同时保留 `MoveTodo` 与两个 OpenClaw 模态；
  - `src/ui/right_panel/prompt/todo_bar.rs`：保留 `dev` 的 `paint_area`（无滚动条时占满分割线内宽，消除右侧 1 列滚动条槽造成的偏左），内容块起点改由本分支的 `todo_block_start_x(paint_area, &layout.rows)` 计算；
  - `src/ui/right_panel/prompt/todo_bar/tests.rs`：以本分支居中测试为主体，按 `paint_area` 语义修正两处期望值，并保留 `dev` 的 `single_item_centers_horizontally_within_container_width`。
- **行数红线**：合并后 `src/event/mouse/drag.rs` 达 1029 行，已按职责拆出浮层滚动条拖拽 `src/event/mouse/drag/overlay.rs`（152 行），主文件降至 911 行。
- **数据库**：本分支未触及 `src/db/mod.rs`，`dev` 的 `SCHEMA_VERSION = 38` 与 v38 迁移原样保留。
- **合并后验证**：`cargo fmt`、`cargo clippy --all-targets -- -D warnings` 0 errors；`cargo test --lib` 6508 passed / 3 failed，3 项失败均为 `dev` 既有回归（`event::tests::workspace_history` 的 delete-missing 用例把当前进程工作区自动登记入历史，已在未合并的 `dev`（`887eb37e`）干净克隆中复现），与本特性无关；`tests/web_assets.rs` 6 passed。

---

## 修复验证汇总

- **执行方式**：委派 3 个并行 subagent 按互不重叠的文件归属完成全部 25 项（P1 × 5、P2 × 12、P3 × 8）修复并补充回归单测。
- **静态检查**：
  - `cargo fmt` 通过；
  - `cargo clippy --all-targets -- -D warnings` 0 errors；
  - 全部改动/新增生产文件（`.rs` 与 `assets/settings_openclaw.js`）均严格 `< 1000` 行（最大 `src/openclaw/attachments/remote.rs` 998 行、`assets/settings_openclaw.js` 995 行、`src/platform/mod.rs` 994 行、`src/settings/service/openclaw.rs` 985 行、`src/ui/overlay/openclaw_tasks.rs` 984 行）。
- **定向测试结果**：
  - 核心 OpenClaw / Notice / Tasks / Todo / Mouse / Overlay / Settings / Config Reload 单测：**190 passed, 0 failed**；
  - 补充 Overlay / Prompt Todo / Inventory / Standalone 单测：**153 passed, 0 failed**；
  - Web 前端契约测试（`tests/web_assets.rs`）：**6 passed, 0 failed**。
  - 合计 **349 passed, 0 failed**。
