# Code Review — `lx-background-tasks-shell-ctrl-b-and-md-panel`

> 审查范围：`dev..HEAD`（15 commits，截至 `7e8c8c1f`），覆盖 Daemon 同步与实时投影、Steer 与后台控制、后台汇报协调器、Subagent/External ACP 软切换、Shell 后台化与 `Ctrl+B`、以及 TUI `BlockPanel` / 状态栏 / 鼠标交互 / 文档一致性。  
> 审查方式：3 路 `explore` 只读子代理并行源码审查 + 生产代码行数/合规性扫描。

---

## 总览

| 级别 | 数量 | 核心问题 |
| --- | --- | --- |
| **P0** | 3 | Daemon `TurnSubmitted` 漏消 `promoting_steers` 致重复升格；`SteerAccepted` 竞态丢消息；Daemon 模式后台进程列表与 `background_tasks` 计数缺失 |
| **P1** | 7 | `BlockPanel` 在 BTW composer 被误拦截；前台 `!cmd` 不显示 `ctrl+b background`；Subagent steer 结算竞态退化为私聊丢汇报；Subagent 后台 shell 汇报滞留并致 `HasPendingSteers` 空转；`daemon_steer_ids` 错位；重连分段状态残留；Daemon 重启 `last_seq` 未重置 |
| **P2** | 4 | 忙碌态汇报未同步 `report_delivered` / `has_undelivered_report` 且受 `MAX_MESSAGE_BYTES` 拦截；Shell 后台汇报误标为 `steered_user_messages`；`BackgroundControl` 回退 `root_pane`；生产文件超 1000 行规范上限 |
| **P3** | 4 | `exec_command` 后台化与瞬时退出双重汇报微窗口；`hybrid_agent` 白名单与 `list_agents` 描述残留 `wait`；ACP 连续两次 steer 提示词拼接位置；`HistorySource::subagents_running` 死字段 |

---

## P0（严重：消息丢失 / 状态死循环 / 跨进程能力缺失）

### P0-1：Daemon 模式下 `promote_after_finish` 后的 `TurnSubmitted` 未消费 `promoting_steers`
- **关键点**：`src/app/update/chat/daemon.rs:113-177`、`src/app/update/chat/steer.rs:339-346`
- **错误原因**：`SessionExecutionSettled` 升格未送达 Daemon 的 `pending_steers` 时，设置 `promoting_steers = batch.consumed` 并发出 `Effect::BeginChatTurn`。Daemon 模式下回投 `DaemonClientEvent::TurnSubmitted`（不走本地 `on_turn_committed`），但 `TurnSubmitted` 未检查 `promoting_steers`——既不 `drain` `pending_steers`/`daemon_steer_ids` 并归零 `promoting_steers`，又无条件 `target.lx.clear()` 误清用户新输入草稿，导致下一轮结算时同一条 steer 被重复升格。
- **修复方案**：在 `TurnSubmitted` 中对齐 `on_turn_committed`：当 `promoting_steers > 0` 时同步 `drain` `pending_steers`/`daemon_steer_ids`、清零 `promoting_steers` 与 `daemon_accepted_steers`，且不清空用户新输入的草稿。

### P0-2：Steer 竞态窗口静默丢消息（`SteerAccepted` 被当作“已消费”）
- **关键点**：`src/daemon/coordinator.rs:590-613`、`src/daemon/coordinator/engine.rs:597-640`、`src/app/update/chat/daemon.rs:713-780`
- **错误原因**：
  1. 轮次结束前提交 steer，只要 `st.active` 仍在，`submit_steer` 即推入 `steer_tx` 并广播 `SteerAccepted`；
  2. 若 `ChatNetEvent::Finished` 先于 50ms tick 到达，`engine.rs` 直接 `steer_rxs.remove` 丢弃通道里尚未读取的 `SteerCommand::Push`；
  3. 客户端在 `SessionExecutionSettled` 中误把 `daemon_accepted_steers` 当作已消费直接 `drain`，导致该 steer 服务端未执行、客户端已删除，彻底丢失；且 `SteerAccepted` 不校验 `steer_id`，多终端/撤回场景会错算计数。
- **修复方案**：`SessionExecutionSettled` 不再仅凭 `SteerAccepted` 丢弃 `pending_steers`（仅由 `TurnSegmentStarted` 的 `consumed_steers` 真正扣减已消费条目；结算时若仍有残留 `pending_steers` 则由 `promote_after_finish` 升格为新轮次，且 `engine.rs` 在 `Finished` 前排空未消费的 `steer_rx` 不重复执行）。

### P0-3：Daemon 模式下缺少后台进程列表查询与 `background_tasks` 计数同步
- **关键点**：`src/daemon/protocol.rs:251-258`、`src/daemon/coordinator/engine.rs:132-212`、`src/event/chat/process_page.rs:94-117, 214-256`
- **错误原因**：Daemon 模式下 Agent `exec_command` 跑在 Daemon 的 `streams.runtimes` 中，TUI 客户端的 `sync_background_task_counts` 与 `list_session_processes` 仅查本地 `streams.runtimes`（恒为空/0）。结果按 `Ctrl+B` 将 Daemon `exec_command` 移入后台后，底部状态行不显示 `1 process`，Task Page 的 Processes 页也看不到该进程、无法按 `Ctrl+D` 单条停止。
- **修复方案**：新增 `GET /api/sessions/:sid/processes`（返回进程快照列表与当前选中进程输出尾部）并在 `DaemonEvent` / `SessionSnapshot` 或 `ActiveSessions` 同步每会话运行中进程数；`DaemonBridge` 拦截 `ListSessionProcesses` 合并本地 `!cmd` 与 Daemon 进程列表，并同步 `lx.background_tasks`。

---

## P1（高优先级：功能缺陷 / 竞态 / 重连不一致）

### P1-1：`BlockPanel` 在 BTW composer 中被 `lx.task.is_some()` 误拦截
- **关键点**：`src/ui/main_content/lx/block_panel.rs:42`
- **错误原因**：`panel_data()` 入口判断 `if lx.task.is_some() || super::approval::visible(lx) { return None; }`，而 `TaskTab::Btw` 编辑态下 `lx.task` 必为 `Some(_)`，导致 BTW composer 中 `BlockPanel` 永不渲染且鼠标完全无效。
- **修复方案**：改为 `if (lx.task.is_some() && !lx.btw_editing() && !lx.agents_editing()) || super::approval::visible(lx)`，与 `mention.rs` / `refer.rs` 一致。

### P1-2：用户前台执行 `!cmd` 时底栏永不显示 `ctrl+b background` 提示
- **关键点**：`src/ui/main_content/lx/chat_bar.rs:151-168, 255-263`
- **错误原因**：`main_loading()` 先检查 `loading_visible(lx)`；空闲会话运行本地 `!cmd` 时 `streaming`/`is_busy`/`has_running_agents`/`external_agents.running_count` 全为假/0，`loading_visible` 直接返回 `false`，导致 `has_running_shell()` 分支永远不可达。
- **修复方案**：将 `lx.chat.has_running_shell()` 纳入 `loading_visible(lx)`，并在纯前台 `!cmd` 场景下给出合适的基础状态文案与 `ctrl+b background` 提示。

### P1-3：Subagent `send_input(delivery="steer")` 在轮次结束竞态下退化为私聊丢汇报
- **关键点**：`src/event/chat/subagent/runner.rs:344-368`、`src/event/chat/subagent/settle.rs:206-241`
- **错误原因**：`runner::steer_input` 把父代理 steer 压入 `run.chat.pending_steers`。若子代理在 `deliver_child` 消费前先自然结束，`finish_subagent_with_billing` 排空 `pending_steers` 时硬编码 `notify_parent: false`，导致该 steer 完成后不向父代理投递 `<background-result kind="subagent">`。
- **修复方案**：在 `PendingSteer` 新增 `notify_parent: bool`（默认 `false`，`runner::steer_input` 设为 `true`），`settle.rs` 按条透传 `notify_parent`。

### P1-4：Subagent 内部后台 `exec_command` 汇报滞留且导致 `HasPendingSteers` 空转
- **关键点**：`src/event/chat/process_events.rs:152-167`、`src/event/chat/host.rs:419-428`、`src/event/chat/steer.rs:198-200`
- **错误原因**：子代理调用 `exec_command(background: true)` 或超时转后台后，`handle_process_event` 将汇报写入 `pending_shell_reports[child_session_id]`，但按 `pane.lx.chat.session_id == child_session_id` 找不到窗格（窗格是父会话）；若子代理仍在运行，`HasPendingSteers` 返回 `true`，而 `deliver_child` 不消费 `pending_shell_reports`，造成每个 step 边界空转。
- **修复方案**：`has_pending_for_session` 在 `streams.subagents.contains_key(session_id)` 时不误判父会话汇报队列，或由 `process_events.rs` 将子代理的后台 shell 汇报同时支持通过 `deliver_child` / 子代理续轮消费（最小改动：先在 `has_pending_for_session` 仅对非子代理会话检查，避免空转；并在 `process_events.rs` 中若为子代理会话，将结果作为 `send_input` 推回该子代理）。

### P1-5：`restore_pending_to_input` 与 `on_turn_committed` 未同步清理 `daemon_steer_ids`
- **关键点**：`src/app/update/chat/steer.rs:247-267`、`src/app/update/chat/mod.rs:483-488`
- **错误原因**：`pending_steers` 被清空或 `drain` 时未同步清理 `daemon_steer_ids` 与 `daemon_accepted_steers`，导致后续 `pending_steers[i]` 与 `daemon_steer_ids[i]` 永久错位，按 `Esc` 撤回发送错误 `steer_id`。
- **修复方案**：两处同步清理/截断 `daemon_steer_ids` 并重置 `daemon_accepted_steers`。

### P1-6：流中 steer 分段后断线重连（`attach_live_turn_snapshot`）状态残留
- **关键点**：`src/daemon/live_state.rs:172-191`、`src/app/update/chat/daemon.rs:231-343`
- **错误原因**：重连水合 `LiveTurnSnapshot` 时，旧的 `"streaming"` 助手未被封口，且 `LiveTurnSnapshot` 未携带 `is_steered: bool`，导致重连后 steer 消息失去 steer 背景色。
- **修复方案**：`LiveTurnSnapshot` 与 `LiveTurnBuffer` 新增 `#[serde(default)] pub is_steered: bool`；`attach_live_turn_snapshot` 自动封口 `id != live.assistant_message_id` 的旧 `"streaming"` 助手，并在 `live.is_steered` 时调用 `mark_steered_user_message(&live.user_message_id)`。

### P1-7：Daemon 重启后 `state.daemon.last_seq` 未重置导致静默丢弃全部新 SSE 事件
- **关键点**：`src/app/state/daemon.rs:33-34`、`src/app/update/chat/daemon.rs:345-349`
- **错误原因**：Daemon 重启后内存总线 `seq` 从 1 重新计数，但常驻 TUI 的 `last_seq` 停留在旧 Daemon 的高序号，`env.seq <= state.daemon.last_seq` 会丢弃新 Daemon 全部事件。
- **修复方案**：在 `DaemonState` 记录 `daemon_pid: Option<u32>`，收到 `DaemonEvent::ServerConnected { daemon_pid, current_seq, .. }` 时若 `daemon_pid` 变化则将 `last_seq` 重置为 `current_seq`。

---

## P2（中优先级：状态同步缺失 / 边缘场景 / 文件行数超限）

### P2-1：忙碌态 synthetic steer 汇报未同步 `report_delivered` / `has_undelivered_report` 且受 `MAX_MESSAGE_BYTES` 拦截
- **关键点**：`src/db/chat/steer.rs:141-265`、`src/event/chat/steer.rs:21-185`
- **错误原因**：`begin_steer_report_turn` 未调用 `sync_agent_report_delivered` 更新 `agent_subagent.report_delivered = 1`，`deliver_background_report_steer` 未清 UI `run.has_undelivered_report = false`，且 `begin_steer_report_turn` 对合并汇报信封施加了 `MAX_MESSAGE_BYTES` 限制（与空闲态 `begin_report_batch_with_ids` 不一致）。
- **修复方案**：补调 `sync_agent_report_delivered`、清理 `has_undelivered_report = false`，并移除批汇报信封的 `MAX_MESSAGE_BYTES` 拦截。

### P2-2：`TurnSegmentStarted` 将忙碌期后台 Shell 汇报误标为 `steered_user_messages`
- **关键点**：`src/daemon/coordinator/engine.rs:794-796`、`src/app/update/chat/daemon.rs:449-451`
- **错误原因**：仅通过 `subagent_report_json.is_none()` 判断是否为人工 steer，遗漏了无 `reports` 或未解析时的 `<background-result>` 汇报。
- **修复方案**：在 `TurnSegmentStarted` 显式增加 `#[serde(default)] pub is_steered: bool`（由 `engine.rs` 在 `consumed_steers > 0 && subagent_report_json.is_none()` 时置为 `true`），TUI 直接按 `is_steered` 标记。

### P2-3：无头引擎 `BackgroundControl` 未绑定会话时回退 `root_pane`
- **关键点**：`src/daemon/coordinator/engine.rs:135-178`
- **错误原因**：当 `session_id` 不在 `session_panes` 中时借用 `root_pane`，若 `root_pane` 正承载其他会话可能污染其状态。
- **修复方案**：仅在 `session_panes.get(&session_id)` 命中时传入真实窗格；对 `CancelExternalAgents` 使用 `pane: session_panes.get(&session_id).copied()`，对 `StopExternalAgents` 仅在有绑定窗格或空 `root_pane` 时派发。

### P2-4：生产代码单文件超过 1000 行上限
- **关键点**：`src/daemon/coordinator/engine.rs`（1216 行）、`src/app/update/chat/daemon.rs`（1086 行）、`src/event/chat/subagent/runner.rs`（1079 行）、`src/event/chat/mod.rs`（1020 行）、`src/ui/text.rs`（1006 行）。
- **错误原因**：本分支迭代新增逻辑后突破 `AGENTS.md` 规定的生产代码单文件 1000 行上限。
- **修复方案**：按职责将上述 5 个超限文件中的新增/独立子功能拆分到同级子模块，确保全部本分支触及的生产代码文件 ≤ 1000 行。

---

## P3（低优先级：微窗口竞态 / 残留代码）

### P3-1：`exec_command` 后台化与进程瞬时退出之间存在双重汇报微窗口
- **关键点**：`src/chat/process/manager/mod.rs:226-251`
- **错误原因**：`try_mark_backgrounded` 后到 `result_of` 读状态之间若进程恰好退出，工具返回终态的同时 `handle_process_event` 仍会认领并再发一次 `<background-result kind="shell">`。
- **修复方案**：当 `exec_observed` 的 `result_of` 返回终态（`!matches!(result.state, Starting | Running)`）时主动调用 `try_claim_background_report` 占坑，杜绝重复汇报。

### P3-2：`hybrid_agent` 白名单与 `list_agents` 描述残留已移除的 `wait` 引用
- **关键点**：`src/chat/hybrid/parse.rs:10-25`、`src/chat/tools/subagent.rs:112`
- **错误原因**：`ALL_FIELDS` 仍含 `"targets"`/`"wait_for"`/`"timeout_ms"`，`list_agents_spec` 描述末尾仍写有 `or wait_agent`。
- **修复方案**：清理废弃字段与文案残留。

### P3-3：External ACP 连续两次 `steer` 命中 `already_cancelling` 时提示词拼接位置
- **关键点**：`src/event/chat/hybrid/lifecycle.rs:206-211`
- **错误原因**：第二次 steer 追加在已格式化的结束语 `"Continue from your progress so far and apply this instruction."` 之后。
- **修复方案**：`pending_cancel_replacement` 保存原始指令文本，在 `handle_turn_finished` 发射新轮次时统一调用 `format_steer_prompt`。

### P3-4：`HistorySource::subagents_running` 已成死字段但仍参与缓存签名哈希
- **关键点**：`src/ui/main_content/lx/history/source.rs:70, 118`、`src/ui/main_content/lx/history/cache/signature.rs:92`
- **错误原因**：`tail.rs` 已改为 `!followed_by_steer`，该字段不再被读取。
- **修复方案**：删除死字段及其哈希计算。

---

## 合规核验（通过项）
- **生产代码 `unwrap()` / `expect()`**：本分支全部新增生产代码均为 **0** 处。
- **模型侧提示词与 TUI 文案语言**：系统提示、工具描述/报错及 TUI 新增文案均为全英文，无中文泄漏。
