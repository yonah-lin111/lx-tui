# 子代理调研汇总

调研工作区：`/Users/yonah/projects/agent/lx-tui/.worktrees/lx-session-flow-ask-steer-and-build-compact`

## 1. `src/chat/tools/ask.rs` 校验常量（Turing）

### 常量清单

| 常量名 | 类型 | 值 | 定义行 | 用途 | 本文件内引用位置 |
| --- | --- | --- | --- | --- | --- |
| `MAX_ASK_QUESTIONS` | `usize` | `4` | `:20` | 单次 `ask` 最大题目数（`1..=4`） | `parse_arguments`: `:117`, `:119` |
| `MAX_ASK_OPTIONS` | `usize` | `4` | `:22` | 每题最多选项数（0 合法=纯自由输入） | `parse_structure`: `:184`, `:186` |
| `MAX_ASK_HEADER_CHARS` | `usize` | `200` | `:24` | `header` 字符上限（防 DoS） | `check_character_limits`: `:255` |
| `MAX_ASK_QUESTION_CHARS` | `usize` | `8000` | `:26` | `question` 字符上限 | `check_character_limits`: `:262` |
| `MAX_ASK_LABEL_CHARS` | `usize` | `1000` | `:28` | 选项 `label` 字符上限 | `check_character_limits`: `:271` |
| `MAX_ASK_DESC_CHARS` | `usize` | `4000` | `:30` | 选项 `description` 字符上限 | `check_character_limits`: `:278` |
| `MAX_ASK_ID_CHARS` | `usize` | `64` | `:32` | 题目 `id` 字符上限 | `check_character_limits`: `:247` |
| `MAX_ASK_PREVIEW_BYTES` | `usize` | `16 * 1024`（16384） | `:34` | 单选项 `preview` 字节上限 | `check_previews`: `:372`, `:374` |
| `MAX_ASK_PREVIEW_TOTAL_BYTES` | `usize` | `64 * 1024`（65536） | `:36` | 单次调用全部 `preview` 合计字节上限 | `check_previews`: `:383`, `:385` |
| `MAX_ASK_CUSTOM_BYTES` | `usize` | `8192` | `:38` | 单题手写答案字节上限 | 文件内无引用，`pub const` 导出供外部使用 |
| `QUESTION_FIELDS` | `[&str; 5]` | `["id", "header", "question", "multi_select", "options"]` | `:88` | 题目对象字段白名单（私有） | `parse_structure`: `:159`, `:163` |
| `OPTION_FIELDS` | `[&str; 3]` | `["label", "description", "preview"]` | `:90` | 选项对象字段白名单（私有） | `parse_options`: `:220`, `:224` |

另有非校验常量 `pub const ASK_TOOL: &str = "ask";`（`:17`）。

### 校验调用链

- `parse_arguments`（`:95`）：顶层白名单仅允许 `"questions"`（`:105`），数量 `1..=MAX_ASK_QUESTIONS`（`:117`）
- `parse_structure`（`:150`）：`QUESTION_FIELDS`（`:159`）+ `MAX_ASK_OPTIONS`（`:184`），并调用 `parse_options`（`:209`）
- `check_character_limits`（`:243`）-> `check_field`（`:299`，先 `chars().count()` 再 `has_control`）：
  - `id`: `MAX_ASK_ID_CHARS`（`:247`）+ `check_id_format`（`:248`，ASCII 字母/数字/`_`/`-`）
  - `header`: `:255`；`question`: `:262`；`label`: `:271`；`description`: `:278`
- `resolve_and_check_duplicates`（`:322`）：跨题 id / 题内 label 去重并补全 `q1..qN`
- `check_previews`（`:363`）：`MAX_ASK_PREVIEW_BYTES`（`:372`）+ `has_control`（`:377`）+ `MAX_ASK_PREVIEW_TOTAL_BYTES`（`:383`）

未跨文件追踪 `MAX_ASK_CUSTOM_BYTES` 等 `pub const` 的外部调用方；未修改文件或运行测试。

## 2. `src/event/daemon.rs` steer 队列（Curie）

按 `session_id` 隔离、严格 FIFO 串行化的 steer HTTP 操作队列：`StdMutex<VecDeque<SteerOp>>` + `tokio::sync::Notify` 驱动每会话最多一个 worker；入队时对未发出的同 `steer_id` 的 `Submit`/`Cancel` 做本地成对消解，避免快速 `Enter -> Esc` 竞态触发 409。

### 数据结构

- `SteerOp`（`:22-35`）：`Submit { pane, session_id, steer_id, text }` / `Cancel { pane, session_id, steer_id, recalled_text }`
- `SessionSteerQueue`（`:53-56`）：`pending: StdMutex<VecDeque<SteerOp>>`（短同步锁，不跨 `.await`）+ `notify: Notify`
- `DaemonBridge.steer_queues`（`:95`）：`Arc<StdMutex<HashMap<String, Arc<SessionSteerQueue>>>>`

### 核心操作

- `enqueue_and_coalesce_steer_op`（`:39-50`）：新操作为 `Cancel` 时用 `rposition` 从队尾找同 `steer_id` 的 `Submit`，命中则 `remove` 并返回 `false`（本地抵消）；否则 `push_back` 返回 `true`
- `SessionSteerQueue::{new, push, pop, is_empty}`（`:58-88`）：`pop` 用 `pop_front()`；无独立 `clear` 与外部查询 API，队列私有
- `DaemonBridge::enqueue_steer_op`（`:134-176`）：会话已存在则 `push` 返回 `(queued, spawned=false)`；否则建队列并 `push`，仅 `queued == true` 时注册并 `spawned = true`；`spawned` 时 `tokio::spawn(run_steer_worker)`，否则 `notify_one()`
- `run_steer_worker`（`:707-743`）：循环 `pop -> execute(op).await`；空队列时在 `queues` 锁下双检 `is_empty()` 与 `Arc::ptr_eq` 后 `map.remove` 并退出，否则 `notify.notified().await`
- `execute_daemon_steer_op`（`:665-704`）：`Submit -> client.submit_steer`，`Cancel -> client.cancel_steer`

### 调用链

`DaemonBridge::pump_effects`（`:213, 408-449`）：
- `Effect::SubmitDaemonSteer` -> `enqueue_steer_op`（`:417`）
- `Effect::CancelDaemonSteer` -> `enqueue_steer_op`（`:438`）

### 关键行为

- 同一会话严格 FIFO、单 worker 串行 `.await`；不同会话互不阻塞
- 锁中毒用 `unwrap_or_else(PoisonError::into_inner)`；`queues` 锁下双检 + `Arc::ptr_eq` 防丢唤醒/误删新队列
- 错误处理：`submit_steer` 失败 -> `warn!` + 发 `SteerSubmitFailed`（`:677-683`）；`cancel_steer` 返回 `Ok(false)` -> 发 `SteerCancelRejected`（`:692-698`）；`Err` -> 仅 `warn!`，不上报回退（`:699-701`）

仅静态分析，未读测试、未运行 `cargo test`。

## 3. `src/event/chat/background_reports.rs` 分批唤醒（Euler）

基于 `spawn_message_id` 批次屏障的即时合并唤醒：无固定时间节流/防抖窗口，也无批大小上限；满足屏障即同步投递，并由 `collect_pending`（`:62-233, 327`）一次性捎带 subagent / external / shell 三类待投汇报。空闲态 `drain_if_idle` 与忙碌态 `has_pending_for_session` 共用 `has_ready_batch_for_idle_drain`（`:51-59, 461-465`）。

### 屏障条件 `has_ready_batch_for_idle_drain`（`:332-429`）

前提 `!target.lx.chat.main_stopped`（`:339-344`），满足任一即唤醒：
1. 非空 `streams.pending_shell_reports[session_id]`（`:345-351`）
2. 存在未投递外部 ACP 汇报（`:355-364`）
3. 遍历 DB `database.pending_reports(&workspace, session_id)`（`:368-427`）：
   - `report.status != "completed"`（`:401-403`）
   - `by_id` 查无 subagent（`:404-406`）
   - `BaseRole::Monitor` 或 `follow_up_subagents` 包含该 id（`:407-411`）
   - `spawn_message_id` 为空/缺失（`:412-418`）
   - 同 `spawn_message_id` 下无 running/pending 且非 monitor、未被 `user_stopped` 的兄弟（`:392-397, 419-426`）

> 注释 `:330` 写 `resumed_subagents`，实际 `:408` 检查 `streams.follow_up_subagents`（注释与代码偏差）。

### 旁路强制唤醒（`force_wake = true`）

`subagent/settle.rs:414-425`：结算且 `!continued` 时调用 `drain_if_idle_with_trigger`；当 `!was_closed && !was_stopped_by_user && (was_follow_up || role == Monitor || status != STATUS_COMPLETED)` 时跳过屏障。

### 空闲条件与状态提交

- `parent_idle`（`:37-45`）：`RequestState::Idle` 且 `queue`、`pending_actions`、`pending_steers` 均空、`!has_running_shell()`
- 提交（`:488-504`）：`begin_report_batch_with_ids` 事务（`:488-496`）；`mark_non_db_delivered`（`:300-323`）清理 external / `pending_shell_reports` / `follow_up_subagents`；`update::on_report_batch_committed`（`:504`）
- 异常 JSON：`collect_pending` 打 warn 并 `mark_reports_delivered_in_batch` 跳过（`:90-102`）

### 调用链

- 空闲态：`subagent/settle.rs:419` -> `drain_if_idle_with_trigger`；`subagent/{lifecycle.rs:445, mod.rs:531,930}`、`hybrid/settle.rs:136` -> `drain_if_idle` -> `parent_idle` -> `has_ready_batch_for_idle_drain` -> `collect_pending` -> `collect_still_running_all`（`:236`）-> `begin_report_batch_with_ids` -> `mark_non_db_delivered` -> `on_report_batch_committed`
- 忙碌态：`host.rs:553` / `steer.rs:276` -> `has_pending_for_session`；`steer.rs:282` -> `collect_pending`；`steer.rs:116` -> `mark_non_db_delivered`

未运行测试；未核查 `begin_report_batch_with_ids` 内部 SQL 与 `on_report_batch_committed` 详情。
