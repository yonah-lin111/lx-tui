# Streaming Protocol Fix & `update_plan` Optimization — Code Review

- **审查范围**：`dev..HEAD`（9 个提交：`dbff4863`..`ce5c78e5`，共 42 个文件）及 `docs/feature/lx-session-token-cost-and-compaction/{design.md,task.md}`
- **审查方式**：3 路并行只读 `explore` subagent（Transport & Client、Agent Loop & 5 个调用点、`update_plan` 设置 & Feature 文档）
- **基线检查**：全部已审生产代码 `unwrap()` / `expect()` 为 0；Layer 1（`client/retry.rs`）与 Layer 2（`agent_loop/mod.rs`）重试锁均已就位；`persist_result_with_notes` 与 `DeferredToolReplay::apply_to_context` 同源。

---

## P0（阻塞 / 确定性死锁）

### P0-1：`close_dispatch` 停止轮询 `confirm_rx` 却未释放通道，非 `ext_cancel` 中止可导致确定性死锁
- **位置**：`src/chat/agent_loop/streaming_step.rs:385-399, 403-406, 458-467, 472-480`；`src/chat/client/mod.rs:896-898, 986-988`
- **关键点**：`streaming_step` 在 `dispatch_closed = true` 时不再消费 `confirm_rx`，但仍持有 `confirm_rx` 所有权，同时主循环退出后会 `stream_fut.await` 等待流结束。
- **错误原因**：若中止由 `work_mode_cancel_rest`（`enter_plan`）、`work_mode_end_turn`（`request_build`）、`PostToolUse` 返回 `HookStopped` 或 `HostError::Failed` 触发，`step_cancel_tx.send(true)` 不会唤醒上游 `stream_once_inner` 里的 `ext_cancel`。当有界通道满（`cap=1` 或 `cap=32`）时，`stream_fut` 永久阻塞在 `confirm_tx.send().await`，而 `run_streaming_step` 永久阻塞在 `stream_fut.await`，形成确定性死锁。
- **修复方案**：
  1. 将 `confirm_rx` 改为 `Option<mpsc::Receiver<Vec<ConfirmedToolCall>>>`，在 `close_dispatch` 中立即 `confirm_rx.take()` 释放接收端；
  2. 在 `src/chat/client/mod.rs` 中，当 `confirm_tx.send().await` 返回 `Err(_)` 时记录日志并将 `confirm_tx` 置为 `None`，不再向已关闭通道发送，同时允许 SSE 正常读完以保留完整的 `StreamDone`（含 `usage` 与 `tool_calls`）供步末持久化与上下文回放。

---

## P1（高危 / 协议损坏、副作用泄漏、CI 失败）

### P1-1：`seen_call_ids` 混用“入站去重”与“已派发”，`enter_plan` / `request_build` 会丢弃已入队工具并破坏 `ModelContext` 配对
- **位置**：`src/chat/agent_loop/streaming_step.rs:411, 472-500`；`src/chat/agent_loop/mod.rs:1092-1105`
- **关键点**：`ingest_confirmed_batch` 在调用刚入队 `pending_queue`（尚未 `begin_tool`）时即插入 `seen_call_ids`，步末直接作为 `dispatched_call_ids` 返回给 `agent_loop`。
- **错误原因**：当 `enter_plan` 或 `request_build` 触发 `close_dispatch` 清空 `pending_queue` 时，后续已入队但未启动的调用被静默丢弃；但 `agent_loop` 误判其已派发，既不调用 `cancel_unstarted` 落库，也找不到回放结果，导致 `ModelContext` 中出现无对应 `ToolResult` 的悬空 `AssistantToolCall`，下一轮请求会被上游协议拒绝。
- **修复方案**：拆分 `seen_call_ids`（入站去重）与 `dispatched_call_ids`（真正从 `pending_queue` 取出进入派发的调用 ID），仅在调用实际派发前插入 `dispatched_call_ids`。

### P1-2：`PreToolUse` Hook 返回放行后未复检 `dispatch_closed`，取消/晚到冲突期间仍会启动工具执行
- **位置**：`src/chat/agent_loop/streaming_step.rs:177-215, 268-285`（只读并行）；`src/chat/agent_loop/streaming_step.rs:718-747`（串行）
- **关键点**：`begin_tool` 后虽检查了 `dispatch_closed`，但 `drive_with_stream(hooks::run_pre_tool_use(...))` 异步等待期间可能发生取消或晚到错误，返回放行后未复检。
- **错误原因**：Hook 等待期间触发取消后，并行路径仍向 `in_flight_reads` 投递任务，串行路径仍继续执行写文件/子代理/提问等有副作用操作。
- **修复方案**：在两处 `run_pre_tool_use` 返回后立即复检 `dispatch_closed || *step_cancel_rx.borrow()`，为真时结算为 `ToolOutcome::Cancelled` 并跳过执行。

### P1-3：`sandbox_decision::maybe_retry_on_denial` 前未检查 `dispatch_closed`，取消后仍可能弹窗申请提权并重跑命令
- **位置**：`src/chat/agent_loop/streaming_step.rs:1109-1159`
- **关键点**：`execute_tracked_sandboxed` 返回后直接进入 `maybe_retry_on_denial`。
- **错误原因**：命令执行期间触发取消或晚到协议冲突后，仍会向宿主发起二次提权审批并可能重跑命令。
- **修复方案**：进入 `maybe_retry_on_denial` 前检查 `*dispatch_closed || *step_cancel_rx.borrow()`，为真时跳过重试，直接结算首次执行的真实结果。

### P1-4：`assets/i18n_dict.js` 缺失新增 `data-i18n` 词条，导致 `web_assets` 契约测试失败
- **位置**：`assets/web.html:997, 1002`；`assets/i18n_dict.js`
- **关键点**：`ce5c78e5` 在 `web.html` 新增 `Task Checklist` 与 `Enable update_plan tool (Build-mode task checklist)` 两个 `data-i18n` 节点，未同步到 `assets/i18n_dict.js`。
- **错误原因**：`cargo test --test web_assets` 中 `i18n::web_html_i18n_annotations_have_zh_translations` 失败（19 passed, 1 failed）。
- **修复方案**：在 `assets/i18n_dict.js` 补齐两条简体中文翻译并验证 `cargo test --test web_assets` 全绿。

---

## P2（中危 / 协议边界、计费完整性、调度语义与测试覆盖）

### P2-1：Anthropic `Decoder` 在失败的 `message_delta` 帧上丢弃 `usage`
- **位置**：`src/chat/transport/anthropic/mod.rs:503-519, 855-884`
- **关键点**：`anthropic::Decoder` 未实现 `failed_frame_usage` 字段与 `take_failed_frame_usage()` 重写。
- **错误原因**：`message_delta` 在推送 `usage` 后调用 `self.finish_response(reason)?`，若 `stop_reason` 非法或仍有未闭合 `tool_use` 块，`?` 丢弃整个 `out`，导致该帧 `output_tokens` / `thinking_tokens` / `reported_cost_nano_usd` 丢失（不符合 `design.md` 失败帧保留 `usage` 契约）。
- **修复方案**：在 `anthropic::Decoder` 增加 `failed_frame_usage: Option<Usage>`，在 `message_delta` 失败返回前保存该帧 `usage`，并实现 `take_failed_frame_usage()`。

### P2-2：`openai::Decoder` 遗漏 `choice` 级 `usage` 的失败帧保留
- **位置**：`src/chat/transport/openai/mod.rs:380-387`
- **关键点**：顶层 `usage` 同时写入 `self.usage` 与 `frame_usage`，但回退的 `choice` 级 `usage` 仅写入 `self.usage`。
- **错误原因**：若该 `choice` 触发 `finish_response(reason)` 失败，`self.failed_frame_usage` 为 `None`，丢失该帧计费信息。
- **修复方案**：在 `choice` 级 `openai_usage(choice)` 分支同步设置 `frame_usage = Some(*usage_value)`。

### P2-3：Google 同帧 `MAX_TOKENS` 拦截确认时仍发射 `ModelStepStop::ToolCalls`
- **位置**：`src/chat/transport/google/mod.rs:737-777, 942`
- **关键点**：当 `functionCall` 与 `"finishReason": "MAX_TOKENS"` 同帧到达时，`allow_confirm` 为 `false` 已阻止发射 `ConfirmedToolCall`，但 `finish_response()` 仍仅按 `self.calls.has_calls()` 发射 `ModelStepStop::ToolCalls`。
- **错误原因**：语义与截断状态不一致，调用方看到 `ModelStepStop::ToolCalls` 而非 `ModelStepStop::TruncatedToolCalls`。
- **修复方案**：在 `Decoder` 记录 `truncated_by_max_tokens` 或将 `max_tokens_cut` 传入 `finish_response`，当 `MAX_TOKENS` 截断且存在未确认 `functionCall` 时发射 `ModelStepStop::TruncatedToolCalls`。

### P2-4：Anthropic 缺省 index 的非工具块可覆盖索引 0 的 `ToolUse` 状态；无 `message_delta` 的 `message_stop` 静默丢弃 `pending_release`
- **位置**：`src/chat/transport/anthropic/mod.rs:679, 703, 727, 885-893`
- **关键点**：
  1. `thinking` / `redacted_thinking` / 文本块在缺失 `index` 时默认落到 `0` 并直接 `bind_state(0, ...)`，会覆盖索引 0 已存在的 `BlockState::ToolUse(Open | Closed)`，绕过已闭合索引复用守卫或导致未闭合块延迟报错。
  2. 若代理丢弃 `message_delta` 直接发 `message_stop`，`self.pending_release` 中暂存的已闭合 `tool_use` 会被静默忽略并以 `StopReason::Complete` 结束。
- **错误原因**：非工具块缺少对既有 `ToolUse` 状态的保护；`message_stop` 未校验 `pending_release.is_some()`。
- **修复方案**：
  1. 缺失 `index` 默认回退到 `0` 时，若 `self.state_at(0)` 已是 `Some(BlockState::ToolUse(_))`，跳过覆盖（或按协议错误处理）；
  2. `message_stop` 时若 `!self.response_finished && self.pending_release.is_some()`，返回 `protocol_error` 明确失败而非静默丢弃工具。

### P2-5：Responses `function_call_arguments.delta` 与 `.done` 未交叉校验 `call_id` / `name`
- **位置**：`src/chat/transport/responses/mod.rs:365-392`
- **关键点**：两分支均调用 `self.resolve_slot(output_index, item_id, None, None)?`，忽略了帧上可能携带的 `call_id` 与 `name`。
- **错误原因**：违背 `design.md §7.3` 对 `function_call_arguments.delta` / `.done` 交叉校验全部可用标识字段的要求。
- **修复方案**：从顶层或 `item` 提取可选 `call_id` 与 `name` 并传入 `self.resolve_slot(output_index, item_id, call_id, name)?`。

### P2-6：`update_plan_enabled == false` 缺少运行时准入硬拦截，且修改提示词后未递增 `PROMPT_VERSION`
- **位置**：`src/chat/agent_loop/admission.rs:128-174`；`src/chat/prompt.rs:28, 77`；`src/chat/prompt/tests.rs:25`
- **关键点**：
  1. 关闭 `update_plan_enabled` 时仅在工具 schema 中过滤了 `update_plan`，若模型受系统提示或历史上下文影响强行发起 `update_plan` 调用，运行时仍会放行执行。
  2. `ce5c78e5` 修改了 `LX_SYSTEM_PROMPT` 的规划与工具行为语义，但 `PROMPT_VERSION` 仍停留在 `"lx-33"`。
- **错误原因**：缺少与 `plan_mode_config` 同级的运行时准入检查；遗漏递增提示词版本号。
- **修复方案**：
  1. 将 `update_plan_enabled` 透传到 `AgentTurnConfig` / `admission::check_tool_admission`，关闭时返回明确的拒绝结果；
  2. 将 `PROMPT_VERSION` 递增为 `"lx-34"` 并更新 `src/chat/prompt/tests.rs`。

### P2-7：稀疏 / 乱序 `ordinal` 到达时未等待前序未确认调用
- **位置**：`src/chat/agent_loop/streaming_step.rs:106-112, 482-500`
- **关键点**：`pending_queue` 仅对已到达项排序，若 `ordinal = 1` 先于 `ordinal = 0` 到达会直接派发 `ordinal = 1`。
- **错误原因**：未维护 `next_expected_ordinal` 连续门控，不符合 `design.md §9.3(5)` 与 `task.md B6.2`「不越过更早已登记但未闭合的调用」要求。
- **修复方案**：维护 `next_expected_ordinal: usize`（初值 0），仅在 `!confirm_closed` 时要求队首 `ordinal == next_expected_ordinal` 才允许出队派发（`confirm_closed` 后允许排空剩余项），并在每次入队/出队推进游标。

### P2-8：`persisted_replays` 以 `ordinal` 而非 `call_id` 索引，且未校验遗留项
- **位置**：`src/chat/agent_loop/streaming_step.rs:51, 242, 610, 1217`；`src/chat/agent_loop/mod.rs:1095-1122`
- **关键点**：`dispatched_call_ids` 按 `call_id` 判定，而 `persisted_replays` 按 `ordinal` 存取。
- **错误原因**：若两侧索引出现偏差，`remove(&ordinal)` 静默返回 `None`，丢失回放结果。
- **修复方案**：将 `persisted_replays` 改为 `HashMap<String, DeferredToolReplay>`（以 `call_id` 为键），并在步末检查剩余未消费项时记录 `tracing::warn!`。

### P2-9：流式调度验收测试覆盖缺口（S5 审批、S7 取消竞态、S11 背压死锁、P0/P1 回归）
- **位置**：`src/chat/agent_loop/tests/streaming.rs`
- **关键点**：缺少 `cancel_tx.send(true)` 取消竞态、`cap=1` 非取消中止背压死锁、`enter_plan` 队列清理与 `ModelContext` 配对、`PreToolUse` 期间取消、乱序 `ordinal` 暂存等确定性测试。
- **修复方案**：在 `src/chat/agent_loop/tests/streaming.rs` 补齐上述确定性测试，并在各 transport tests 补齐 P2-1~P2-5 回归测试。

### P2-10：`execute_serial_streaming_call` 与非流式路径存在大量代码重复（建议后续专项收敛）
- **位置**：`src/chat/agent_loop/streaming_step.rs:623-1227`；`src/chat/agent_loop/mod.rs:1203-1660`
- **关键点**：串行工具执行分支在两处高度重复（约 500 行），容易造成取消检查与边界逻辑漂移。
- **处置策略**：本次修复优先消除所有 P0/P1/P2 正确性缺陷并保持最小改动；结构性去重记入后续重构项，避免大范围搬动引入回归。

---

## P3（低危 / 性能优化、代码卫生与已知遗留）

- **P3-1（Google 性能）**：`src/chat/transport/google/mod.rs:857-862` 每帧 `.cloned()` 整个 `parts` 数组，可改为按引用遍历。
- **P3-2（Google 事务性）**：`src/chat/transport/google/mod.rs:937-978` `ambiguous_wire_ids` 在 `commit_new_function_call` 前即被修改，可移至提交后并在提交错误时保留 `failed_frame_usage`。
- **P3-3（32 位可移植性）**：`responses/mod.rs:1037`、`anthropic/mod.rs:1012,1025`、`openai/mod.rs:627` 使用 `idx as usize`，可改为 `usize::try_from`。
- **P3-4（既有细微差异）**：`src/chat/agent/exec/subagent/turn.rs:151-193` `on_delta` 未对 `RequestPurpose::CompactSummary` 过滤非 `StepCost` 增量（与主会话/TUI 略有差异，属既有行为）。
- **P3-5（测试时钟风险）**：`src/chat/agent/exec/tests/subagent_tests.rs:1054-1059`（`a0acad9b`）使用固定 `delayed(150, ...)` 替代 `wait_agent`，在极端高负载 CI 下仍有理论竞态风险（可后续改事件屏障）。
- **P3-6（基线预存失败）**：`src/chat/tools/schema/tests.rs` 存在 6 项基线预存失败（由 `dev` 先前引入 `glob` 导致，与本分支无关）。
- **P3-7（API 宽松度）**：`src/settings/service/models/mod.rs:353-356` 对非布尔 `updatePlanEnabled` 静默回退，与既有 `recapEnabled` 保持一致。
- **P3-8（文档跟踪）**：`docs/feature/lx-session-token-cost-and-compaction/design.md` 当前在 git 中未跟踪（untracked），需在提交时一并纳入版本控制。
