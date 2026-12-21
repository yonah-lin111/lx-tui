# 子代理调研汇总

## 1. `src/chat/tools/ask.rs` 校验常量

`src/chat/tools/ask.rs` 共定义 14 个校验相关常量（12 个公开限额常量 + 2 个私有字段白名单常量；`ASK_TOOL` 仅为工具名常量，位于 `src/chat/tools/ask.rs:17`）。

### 公开限额常量（`src/chat/tools/ask.rs:20-42`）

| 常量 | 值 | 含义/用途 | 校验位置 |
|---|---:|---|---|
| `MAX_ASK_QUESTIONS` | `4` | 单次 ask 最大题目数（`1..=4`） | `parse_arguments`（`ask.rs:121-125`）；`schema.rs:976` |
| `MAX_ASK_OPTIONS` | `4` | 每题最多选项数（`0..=4`，0 表示自由输入） | `parse_structure`（`ask.rs:184-188`）；`schema.rs:1001,1003` |
| `MAX_ASK_HEADER_CHARS` | `40` | `header` 字符上限（软引导 `<=16`） | `check_character_limits` / `check_field`（`ask.rs:255-261,316`）；`schema.rs:989` |
| `MAX_ASK_QUESTION_CHARS` | `2000` | `question` 字符上限 | `ask.rs:262-268,316`；`schema.rs:993` |
| `MAX_ASK_LABEL_CHARS` | `160` | 选项 `label` 字符上限 | `ask.rs:271-277,316`；`schema.rs:1010` |
| `MAX_ASK_DESC_CHARS` | `800` | 选项 `description` 字符上限 | `ask.rs:278-284,316`；`schema.rs:1014` |
| `MAX_ASK_ID_CHARS` | `64` | 题目 `id` 字符上限（需满足 `[a-z0-9_]+`） | `ask.rs:253,316`；`schema.rs:984` |
| `MAX_ASK_PREVIEW_BYTES` | `16384` | 单个 `preview` 字节上限 | `check_previews`（`ask.rs:365-369`）；`schema.rs:14` |
| `MAX_ASK_PREVIEW_LINES` | `80` | 单个 `preview` 行数上限（按 `\n` 计） | `ask.rs:375-379`；`schema.rs:14` |
| `MAX_ASK_PREVIEW_LINE_CHARS` | `500` | `preview` 单行字符上限 | `ask.rs:380-387`；`schema.rs:14` |
| `MAX_ASK_PREVIEW_TOTAL_BYTES` | `65536` | 单次调用所有 `preview` 合计字节上限 | `ask.rs:388-393` |
| `MAX_ASK_CUSTOM_BYTES` | `8192` | 手写自定义回答 UTF-8 字节上限 | 不在 `ask.rs` 解析中校验；由 `AskCustomEditor::can_replace`（`src/app/state/lx/ask.rs:693-702`）拦截 |

### 私有白名单常量（`src/chat/tools/ask.rs:92-94`）

- `QUESTION_FIELDS`: `["id", "header", "question", "multi_select", "options"]`，用于 `parse_structure`（`ask.rs:160-168`）。
- `OPTION_FIELDS`: `["label", "description", "preview"]`，用于 `parse_options`（`ask.rs:218-226`）。

### 校验流水线与未核验项

`parse_arguments`（`ask.rs:99-150`）-> 顶层对象与唯一 `questions` 参数 -> `parse_structure` -> `parse_options` -> `check_character_limits` -> `check_duplicates` -> `check_previews`。

未逐字读全 `schema.rs:1019` 后的 preview 描述字符串；确认其导入并使用了 `MAX_ASK_PREVIEW_BYTES`、`MAX_ASK_PREVIEW_LINES`、`MAX_ASK_PREVIEW_LINE_CHARS`，未导入 `MAX_ASK_PREVIEW_TOTAL_BYTES`。仅只读调研，未运行测试。

## 2. `src/event/daemon.rs` steer 队列实现

整体为按 `session_id` 分片、FIFO 串行执行、无界内存缓冲的 HTTP Steer 操作队列，用于避免快速 `Enter -> Esc` 时 `DELETE /steer/:id` 抢跑 `POST /steer` 导致 409 竞态。

### 数据结构

- `SteerOp`（`src/event/daemon.rs:22-35`）：`Submit { pane, session_id, steer_id, text }` 与 `Cancel { pane, session_id, steer_id, recalled_text }`。
- `SessionSteerQueue`（`src/event/daemon.rs:53-88`）：
  - `pending: StdMutex<VecDeque<SteerOp>>`（短同步锁，不跨 `.await` 持有）。
  - `notify: tokio::sync::Notify`（单消费者唤醒）。
  - 锁中毒统一用 `.unwrap_or_else(PoisonError::into_inner)`（`daemon.rs:68-70,76-78,83-85,144-145,723-725`）。
- `DaemonBridge.steer_queues`（`daemon.rs:95`）：`Arc<StdMutex<HashMap<String, Arc<SessionSteerQueue>>>>`，按 `session_id` 索引。

### 数据流与关键机制

`Effect::SubmitDaemonSteer` / `CancelDaemonSteer`（`daemon.rs:408-449`）
-> `DaemonBridge::enqueue_steer_op`（`daemon.rs:134-176`）
  - 查/建 `SessionSteerQueue` 并 `push()` -> `enqueue_and_coalesce_steer_op`（`daemon.rs:39-50`）。
  - 新建且成功入队（`spawned == true`）：注册 `steer_queues`，`tokio::spawn(run_steer_worker(...))`。
  - 已有队列且入队成功：`queue.notify.notify_one()`（`daemon.rs:174`）。
-> `run_steer_worker`（`daemon.rs:707-743`）
  - `queue.pop()`（`pop_front`）-> `execute_daemon_steer_op(client, tx, op).await`（`daemon.rs:665-704`）。
  - 队列空：锁住 `steer_queues` 双检 `queue.is_empty()` -> `Arc::ptr_eq` 确认自身 -> `map.remove(&session_id)` 退出；否则 `queue.notify.notified().await`。

### 合并、清理与错误处理

- 合并：仅当 `Cancel(steer_id)` 遇到尚未出队的同 `steer_id` `Submit`（队尾 `rposition`）时，`pending.remove(pos)` 本地成对消解并返回 `false`，不发 HTTP；若 `Submit` 已出队在途或不在队列中，`Cancel` 正常入队等待前序完成（`daemon.rs:39-50`）。
- 防丢唤醒：worker 仅在 `steer_queues` 锁内确认 `queue.is_empty()` 后摘除自身（`daemon.rs:722-737`）；入队也持 `steer_queues` 锁完成 `get/insert + push`（`daemon.rs:141-159`），避免永久挂起。
- 自动回收：无独立定时清理；worker 排空后移除条目并退出。
- 错误处理（`daemon.rs:665-704`）：`Submit` 失败 warn 日志并回发 `DaemonClientEvent::SteerSubmitFailed`；`Cancel` 返回 `Ok(false)` 回发 `SteerCancelRejected`，`Err` 仅 warn；单条失败不中断后续执行。

### 并发边界与注意点

- `VecDeque` 无容量上限，无显式 `clear/cancel_all`，退出/切换会话不主动清空。
- 多条 `Submit` 严格 FIFO 逐条发 HTTP，无合并或重排。
- 新建队列直接收到 `Cancel` 时仍会注册并拉起 worker 执行 `DELETE /steer/:id`（`daemon.rs:150-157`）。
- 锁顺序：`enqueue_steer_op` 先锁 `steer_queues` 再锁 `queue.pending`；worker 退场同样先 `steer_queues` 后 `queue.pending`，顺序一致。
- 已有单测：`src/event/daemon/tests.rs:3-158` 覆盖本地成对消解、在途 `Submit` 先于 `Cancel` 执行、排空后注册表自动清理。

未运行测试，未追踪 Daemon 服务端 `/steer` HTTP 与 SSE 端到端状态机。

## 3. `src/event/chat/background_reports.rs` 分批唤醒逻辑

三类后台任务（subagent / external ACP / 后台 shell）共用统一分批屏障与合并投递：空闲态走新回合，忙碌态走 synthetic steer，共用 `has_ready_batch_for_idle_drain`。

### 分批条件与屏障（`has_ready_batch_for_idle_drain`: `background_reports.rs:332-429`）

- 父窗格 `main_stopped` 时直接返回 `false`（`339-344`）。
- 满足任一条件即就绪（唤醒时经 `collect_pending` 一次性捎带全部已就绪汇报）：
  1. 存在 `pending_shell_reports` 或未投递 external ACP 汇报（`345-364`）。
  2. 存在 `report.status != "completed"` 的非成功终态子代理汇报（`401-403`）。
  3. 找不到子代理 DB 记录、`role.base() == Monitor`、在 `streams.follow_up_subagents` 中，或缺少非空 `spawn_message_id`（`404-418`）。
  4. 按 `spawn_message_id` 分组后，至少一个批次已无运行中/待启动的非 `monitor` 兄弟（`is_running_non_monitor`：非 `Monitor`、不在 `user_stopped`，且 DB 状态为 `running|pending` 或内存 `streams.subagents` 中 `status == "running"` 且未 `stopped_by_user`/`closed_without_report`，`381-397,419-426`）。

### 批次状态与队列来源

- Subagent：DB `agent_subagent_report` 中 `delivered_at_ms IS NULL` 记录，经 `database.pending_reports` 按 `completed_at_ms, external_id` 升序读取（`background_reports.rs:86-88`、`src/db/chat/subagent/report.rs:236-268`）；坏 JSON 直接标记 delivered 丢弃（`90-102`）。
- External ACP：`hybrid::settle::collect_undelivered_reports_for_session`（`background_reports.rs:127-132`）。
- 后台 Shell：内存 `streams.pending_shell_reports[session_id]`（`background_reports.rs:172-214`）。
- 统一打包为 `CollectedBackgroundBatch`（XML `<background-result>` + `SubagentReportView` + `reports_json` + 三类 IDs，`26-34,220-232`），并附带 `collect_still_running_all`（`236-297`）。

### 唤醒触发与调用链

- 空闲态要求 `parent_idle`（`Idle` 且 `queue`/`pending_actions`/`pending_steers` 全空、无运行中 `!cmd`，`37-45`）且非 `main_stopped`（`455-457`）。
- 忙碌态步边界：`host.rs:549-560` -> `has_pending_for_session` -> `steer.rs:276-298` -> `collect_pending` -> `deliver_background_report_steer`（`steer.rs:48-220`）。
- 空闲态触发：
  - `subagent/settle.rs:414-425` -> `drain_if_idle_with_trigger(force_wake)`（非关闭、非用户停止且 `was_follow_up | Monitor | status != COMPLETED` 时置 `force_wake=true` 绕过屏障，`461-465`）。
  - `hybrid/settle.rs:136`、`subagent/lifecycle.rs:445`、`subagent/mod.rs:531,930` -> `drain_if_idle`（`force_wake=false`）。

### 去重与重试语义

- DB 原子去重：`begin_report_batch_with_ids` 同一事务插入消息并仅对 `delivered_at_ms IS NULL` 执行 `UPDATE`（`report.rs:104-126`）；`subagent_agent_ids` 收集时去重（`background_reports.rs:103-105`）。
- 内存态消费时机：仅 DB 提交成功后调用 `mark_non_db_delivered`（`background_reports.rs:300-323,503`、`steer.rs:116`），清理 external 标记、`pending_shell_reports` 已投递 `process_id` 及 `follow_up_subagents`。
- 无主动定时重试/退避：`begin_report_batch_with_ids` 失败只记 `tracing::warn!` 返回 `false`（`498-501`），记录留在队列，等下一次空闲/步边界/子代理结算事件自然重投。

未逐行核对 `background_reports/tests.rs` 及 `begin_steer_report_turn_with_stats` 内部 SQL；未改动文件、未运行测试。
