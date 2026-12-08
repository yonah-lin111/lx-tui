# 多终端共享会话实时进度（本地共享 Daemon）与 `/resume` 升级代码审查报告

- **审查范围**：`git diff dev..HEAD`（分支 `feat/lx-daemon-session-sync-and-resume-redesign`）
- **审查方式**：3 路并行 `explore` 只读审查（Daemon 核心与 DB v49、事件桥接与状态同步、`/resume` UI 与文档一致性）
- **修复进度**：`P0-1`~`P0-6`（6/6）、`P1-1`~`P1-8`（8/8）、`P2-1`~`P2-6`（6/6）**已全部修复并通过 `clippy` 与回归测试**；`P2-7` 为不阻塞合并的后续增强项。
- **合规基线核验**：
  - 生产代码 `unwrap()` / `expect()`：**0 处**；
  - 生产代码单文件 ≤ 1000 行：**全部达标**；
  - 用户可见 UI 文案纯英文：**全部达标**；
  - `lx` 窗格内 toast 归属 `pane.lx.toast`：**全部达标**。

---

## P0（阻断性缺陷）

### P0-1：`DaemonClient` / SSE 断连未清理过期 `ServiceInfo` 缓存导致重连死锁
- **位置**：`src/daemon/sse.rs:127-167`、`src/daemon/client.rs:69-74`
- **关键点**：Daemon 重启、120s 空闲自动退出或版本热替后，运行中的 TUI 客户端无法重连到新 Daemon，永久停留在旧端口与旧 Token。
- **错误原因**：`DaemonClient::ensure_connected` 与 SSE 订阅循环优先复用 `self.current` 缓存，且在连接失败、收到 `401` 或 SSE 流异常断开后从未清空该缓存，导致后续无限重试已失效的端口/Token。
- **修复方案**：为 `DaemonClient` 新增 `invalidate_service(&self)`，在 SSE 断连/握手失败及 REST 网络错误/`401` 时清空缓存并重新触发发现/拉起流程。

### P0-2：SSE 按 TCP chunk 解码损坏跨块多字节 UTF-8 字符
- **位置**：`src/daemon/sse.rs:208`
- **关键点**：流式输出中文、Emoji 等多字节 UTF-8 字符时，若字符恰好被 TCP 分片边界截断，会出现乱码 `\u{FFFD}`。
- **错误原因**：对每个原始 `bytes` chunk 直接调用 `String::from_utf8_lossy(&bytes)` 再拼入 `String` 行缓冲，未在字节层按 `\n` 切帧后再解码 UTF-8。
- **修复方案**：将 `line_buf` 改为 `Vec<u8>`，按 `b'\n'` 切出完整行字节后再执行 `String::from_utf8_lossy`。

### P0-3：单会话 `SessionSnapshot.snapshot_seq` 污染全局 `last_seq` 且无条件清空 `msg.steps`
- **位置**：`src/app/update/chat/daemon.rs:64-78, 186-221`
- **关键点**：在多会话并发流式输出时，拉取会话 B 的快照会提前拉高全局 `state.daemon.last_seq`，导致随后从 SSE 到达的会话 A 事件被 `env.seq <= last_seq` 静默丢弃；同时迟到的旧快照无条件 `msg.steps.clear()` 会覆盖本地已收到的更新增量。
- **错误原因**：将单会话快照序号与全局 SSE 游标混用，且快照水合未保护本地已有更新步骤。
- **修复方案**：`SessionSnapshot` 不再覆写全局 `state.daemon.last_seq`（全局游标仅由全局 SSE `Events` 与 `Connected` 推进）；快照水合时仅对缺失或内容更短的 `part`/`tool` 进行补齐/更新，不回滚已领先的本地步骤。

### P0-4：对当前窗格正在运行的同一会话执行 `/resume` 会导致 `loading_session` 永久卡死
- **位置**：`src/app/update/chat/session.rs:438-444, 481-487, 503`
- **关键点**：用户在正在流式输出的会话里打开 `/resume` 并回车选中当前同一会话后，`loading_session` 永远保持 `true`，窗格后续输入被 `block_if_session_loading` 永久阻断。
- **错误原因**：`detach_pane_view_for_switch` 无条件将 `loading_session = true`，而 `on_session_loaded_full` 对 `!session_changed && target.lx.chat.request.is_busy()` 提前 `return false`，跳过了 `loading_session = false` 的复位。
- **修复方案**：`resume_session` 检测到目标正是当前窗格已绑定的运行中会话时，直接关闭 `/resume` 面板并按需请求快照（不置 `loading_session = true`、不重复发 `LoadChatSession`）；同时在 `on_session_loaded_full` 提前返回分支兜底清除 `loading_session = false`。

### P0-5：`RenameChatSession`、`DeleteChatSession` 与 `Steer` 未完全打通 Daemon 双向链路
- **位置**：`src/event/daemon.rs:67-93`、`src/daemon/coordinator/engine.rs:263`
- **关键点**：
  1. `RenameChatSession` 与 `DeleteChatSession` 直接落到 `Persistence::pump` 写本地 SQLite，未走 `DaemonClient`，其他终端收不到 `SessionMetadataChanged` / `SessionDeleted`；
  2. `engine.rs:263` 丢弃了 `begin_run` 返回的 `_steer_rx`，导致 `POST /api/sessions/:sid/steer` 返回 200 但运行中的模型从未收到引导消息。
- **错误原因**：`DaemonBridge::pump_effects` 漏拦截重命名/删除效应；无头引擎未消费 `steer_rx`。
- **修复方案**：在 `DaemonBridge::pump_effects` 中拦截 `RenameChatSession` / `DeleteChatSession` 经 Daemon 执行（Daemon 不可用时回退本地）；在 `engine.rs` 主循环中保存并消费活跃会话的 `steer_rx`，将收到的 `steer` 文本注入对应虚拟窗格的 `update::try_send` / `steer` 流程。

### P0-6：Daemon 轮次的 `AttentionRaised` / `AttentionResolved` 未投影到绑定窗格 UI
- **位置**：`src/app/update/chat/daemon.rs:397-445, 152-215`
- **关键点**：Daemon 托管轮次触发沙箱审批或 `ask` 提问时，已打开该会话的窗格看不到审批卡片/提问面板，导致用户无法交互放行。
- **错误原因**：`AttentionRaised` 与 `attach_live_turn_snapshot` 仅更新 `active_sessions` 和弹后台 toast，未向绑定窗格的 `target.lx.approvals` / `target.lx.ask` 投影请求；`AttentionResolved` 也未清理已绑定窗格上的对应面板。
- **修复方案**：在 `AttentionRaised` 与 `attach_live_turn_snapshot` 中将 `SandboxApproval` / `AskUser` 投影写入绑定窗格的 `approvals` / `ask`（以 `request_id` 关联回传），并在 `AttentionResolved` 时同步移除所有绑定窗格中匹配 `request_id` 的审批/提问项。

---

## P1（重要状态不一致与生命周期缺陷）

### P1-1：`TurnSubmitted` 忽略 `local_generation`，与取消/`/new`/`/resume` 存在竞态
- **位置**：`src/app/update/chat/daemon.rs:86-134`
- **关键点**：在 `start_turn` HTTP 往返期间用户执行 `/new`、`/resume` 或取消后，迟到的 `TurnSubmitted` 会劫持当前窗格并清空用户正在输入的新草稿。
- **错误原因**：模式匹配直接忽略 `local_generation: _`，未校验窗格当前是否仍处于同 `generation` 的 `RequestState::Committing`。
- **修复方案**：仅当窗格仍处于 `RequestState::Committing { generation, .. }` 且 `generation == local_generation` 时才应用 `TurnSubmitted` 并清空草稿，否则忽略。

### P1-2：SSE 重连 `Connected` 未收敛断线期间已结束的流式窗格
- **位置**：`src/app/update/chat/daemon.rs:28-58`
- **关键点**：客户端短暂断连期间若某运行中会话已结算，SSE 重连后该窗格会永久停留在 `RequestState::Streaming` 与加载动画态。
- **错误原因**：`Connected` 仅对仍在 `active_sessions` 中的绑定窗格请求快照，未处理“本地处于 `Streaming` 但服务端 `active_sessions` 已无此会话”的窗格。
- **修复方案**：在 `Connected` 中遍历所有本地 `RequestState::Streaming` 且绑定到不在 `active_sessions` 中会话的窗格，复位为 `Idle` 并触发 `LoadChatSession` 拉取数据库终态。

### P1-3：`SessionDeleted` 未解绑已打开该会话的窗格且破坏 `/resume` `current` 索引
- **位置**：`src/app/update/chat/daemon.rs:556-571`
- **关键点**：终端 A 删除会话后，终端 B 若正打开该会话会停留残影；且 `/resume` 列表删掉前序项后当前会话标记 `●` 会错位。
- **错误原因**：`SessionDeleted` 未对绑定窗格调用 `on_session_deleted`，也未同步调整 `HistoryPanel.current` 下标。
- **修复方案**：对绑定窗格调用 `on_session_deleted`，并复用与 `resume_edit::on_session_removed` 一致的 `current` 下标修正逻辑。

### P1-4：`resume_session` 伪造写入 `daemon.active_sessions` 与重复请求快照
- **位置**：`src/app/update/chat/session.rs:352-421, 618-628`
- **关键点**：带附件走本地 `ChatStreams` 的轮次被误写入 `daemon.active_sessions`，导致 `reap_stale_streams` 漏杀且残留幽灵运行态；同时 `resume_session` 与 `on_session_loaded_full` 会对同一会话重复发快照请求。
- **错误原因**：客户端单方面向 `state.daemon.active_sessions` 写入，破坏了 Daemon 作为活跃会话唯一权威来源的约定。
- **修复方案**：移除 `resume_session` 对 `daemon.active_sessions` 的手工写入及过早的 `RequestDaemonSessionSnapshot`；统一在 `on_session_loaded_full` 中仅当 `state.daemon.active_sessions.contains_key(session_id)` 时请求快照。

### P1-5：`SessionExecutionSettled` 未清理残留交互面板与开放思考块
- **位置**：`src/app/update/chat/daemon.rs:464-510`
- **关键点**：轮次结束或被取消时，若之前挂有审批/提问或纯思考步骤，在 DB 重载完成前的窗口内界面仍残留旧面板或空心思考圆点。
- **错误原因**：`SessionExecutionSettled` 未清空 `approvals`/`ask`，也未封闭该助手消息末尾尚未结束的 `Reasoning` 步骤。
- **修复方案**：结算时立即清理 `target.lx.approvals`、`target.lx.clear_all_asks()` 并封闭所有未标记 `completed_at_ms` 的 `Reasoning` 步骤。

### P1-6：`POST /api/daemon/shutdown` 响应竞态与畸形 JSON 静默强杀
- **位置**：`src/daemon/server.rs:142-172`、`src/daemon/server/routes.rs:236-242`
- **关键点**：`shutdown` 先发 `shutdown_tx.send(true)` 再写 HTTP 200，主循环可能抢先退出导致 `lx daemon restart` 报连接断开；且 `serde_json::from_slice(&req.body).unwrap_or_default()` 会把畸形 JSON 的 `only_if_idle` 默认置为 `false`（意外强杀）。
- **错误原因**：停机信号触发早于响应 flush，且缺少非空请求体 JSON 严格校验。
- **修复方案**：非空 `body` 解析失败直接返回 `400 Bad Request`；改为先完成 `write_json` 响应写入后再异步触发 `shutdown_tx.send(true)`。

### P1-7：`engine.rs` 后台进程计数硬编码为 `0` 且无头虚拟窗格只增不减
- **位置**：`src/daemon/coordinator/engine.rs:141-142, 208-260`
- **关键点**：Daemon 永远上报 `active_processes = 0`，有后台命令运行时仍可能被 120s 空闲退出误杀；且每新建会话 `split_pane` 后永不回收。
- **错误原因**：未读取 `streams.runtimes` 存活进程数；无头引擎未在结算后清理非根虚拟窗格。
- **修复方案**：将 `streams.runtimes` 存活后台进程数上报至 `update_background_counts`；轮次结算后回收已结束会话的多余虚拟窗格。

### P1-8：`delete_target` 占用检查未覆盖 Daemon 后台活跃会话
- **位置**：`src/app/update/resume_edit.rs:282-293`
- **关键点**：在 `/resume` 按 `d` 删除正在其他终端或后台运行的 Daemon 会话时，前端未拦截，直到发往后端才失败。
- **错误原因**：`session_busy_elsewhere` 仅检查本地其他窗格 `request.is_busy()`，未查 `state.daemon.active_sessions`。
- **修复方案**：在 `session_busy_elsewhere` 中补充 `|| state.daemon.active_sessions.contains_key(session_id)`。

---

## P2（边界条件、规范清理与文档同步）

### P2-1：SSE 首帧水合窗口未按 `seq > snap_seq` 去重
- **位置**：`src/daemon/sse.rs:218-245`
- **关键点**：水合期间已进入流缓冲区的旧序号事件在 `hydrated = true` 后会重复派发。
- **错误原因**：未记录 `hydrated_seq` 并跳过 `env.seq <= hydrated_seq` 的帧。
- **修复方案**：记录水合快照 `snap.seq`，之后丢弃 `env.seq <= hydrated_seq` 的帧。

### P2-2：HTTP 非法 `Content-Length` 静默归零
- **位置**：`src/daemon/server/routes.rs:283`
- **关键点**：非数字 `Content-Length` 被 `unwrap_or(0)` 当作空请求体继续执行。
- **错误原因**：未校验解析错误并返回 `400`。
- **修复方案**：解析失败直接返回 `400 Bad Request`。

### P2-3：`SessionMetadataChanged` 漏掉 `mark_pane_layout_dirty` 与 `panel.refilter`
- **位置**：`src/app/update/chat/daemon.rs:524-553`
- **关键点**：跨终端重命名后，当前窗格顶边框标题可能延迟一帧刷新，且已打开带过滤词的 `/resume` 列表未立即重新过滤。
- **错误原因**：修改 `session_title` 后未标脏布局，修改列表条目后未在 `filter` 非空时调用 `refilter`。
- **修复方案**：补充 `mark_pane_layout_dirty(state, pane)` 与 `panel.refilter`。

### P2-4：AiWeb `/resume` 空态/加载态 footer 漏判 `is_ai_web` 与冗余常量清理
- **位置**：`src/ui/main_content/lx/slash.rs:601-605`、`src/ui/text/chat.rs:31`
- **关键点**：AiWeb 在 `/resume` 加载中短暂显示 `^f fav`；`LX_HISTORY_PANEL_FOOTER_LOCAL` 为未使用重复常量。
- **错误原因**：空态回退分支未检查 `is_ai_web`；常量重构后未删旧定义。
- **修复方案**：空态 footer 同步判断 `is_ai_web`，删除未使用的 `LX_HISTORY_PANEL_FOOTER_LOCAL`。

### P2-5：Unix `is_process_alive` PID 类型转换防溢出
- **位置**：`src/platform/process.rs:105`
- **关键点**：`pid as libc::pid_t` 在极端非法大值时可能截断为负数触发 `kill(-1, 0)`。
- **错误原因**：使用 `as` 强转而非 `i32::try_from(pid)`。
- **修复方案**：改用 `let Ok(pid) = i32::try_from(pid) else { return false; };` 并校验 `pid > 0`。

### P2-6：`design.md` 与 `task.md` 文档漂移同步
- **位置**：`docs/feature/lx-daemon-session-sync-and-resume-redesign/design.md`、`task.md`
- **关键点**：文档仍包含已移除的 `/resume` `Native`/`Hybrid` 列、旧模块名 `turn.rs`/`attention.rs`，且未补充 `/clear` 非中断与 `verification.md` 索引。
- **错误原因**：后续多轮迭代修复未同步回写设计/任务文档。
- **修复方案**：同步更新 `design.md` 与 `task.md` 使其与当前实现 100% 一致。

### P2-7：留待后续迭代的增强项（不阻塞当前合并）
- `ClientTurnEnv` 的 `cwd`/`sandbox_mode`/`env_vars` 隔离注入与多问题 `AskUser` 支持（`src/daemon/coordinator/engine.rs`）；
- `settle_run` 透传 `cost_usd` 与流式期间富 `ToolDetailView` 实时投影；
- 存量单测文件 `src/ui/main_content/lx/tests/slash_panels.rs`（1517 行）与 `src/app/update/chat/tests.rs`（1535 行）按场景拆分至 ≤ 1500 行。
