# 代码评审报告：`lx` 消息体验优化、`wait` 过滤与统一待生效队列 (`review.md`)

- **评审日期**：2026-12-06
- **评审工作区**：`.worktrees/lx-message-ux-and-wait-filtering`（分支 `feat/lx-message-ux-and-wait-filtering`，对比基线 `dev`）
- **评审范围**：全部 7 项功能（Phase 1–8，85 个变更文件），分 3 路只读评审覆盖：
  1. UI 渲染与排版（`markdown_render`、`chat_bar`、`history` 卡片/时间线/缓存、`steer_strip`、`ui/text`）；
  2. `wait` 过滤链路（内置 `wait_agent` TUI/Headless/运行期卡片 + 外部 `hybrid_agent(action="wait")`）；
  3. 统一有序待生效队列与生命周期（`PendingTurnAction`、`Esc` LIFO 撤回、轮末 FIFO 落位、文档一致性）。
- **结论概览**：无 **P0** 阻塞级崩溃/数据损坏问题；共识别 **7 项 P1**、**8 项 P2**、**4 项 P3** 问题，按优先级排序并已**全部完成代码修复、文档同步、静态/单测验证，并随分支合并至 `dev`**。

---

## P0（阻塞 / 崩溃 / 数据损坏）

无。

---

## P1（核心状态机、持久化、渲染与并发缺陷）

### P1-1：流中入队 `Model` 时立即持久化全局/工作区默认模型，`Esc` 取消后无法回滚
- **关键点**：`src/app/update/chat/slash_model.rs`（`finish_model_selection`、`commit_pending_model_switch`）、`src/app/update/chat/pending_actions.rs`（`recall_last`）
- **错误原因**：`finish_model_selection` 在 `should_defer_session_action` 分支调用 `queue_model` 后，立即调用了 `persist_default_model` 与 `remember_workspace_model`（直接改写内存 `default_model`/`recent_models`/`workspace.lx_model` 并派发 `Effect::SaveModelChoice` 落盘 `ai.json`）。这是 Phase 7「`Esc` 不撤销待生效切换」时期的遗留行为；Phase 8 允许 `Esc` 撤回 `PendingTurnAction::Model` 后，撤回只弹出队列项，磁盘与工作区偏好已被永久篡改为已取消的模型。
- **修复方案**：将 `persist_default_model` 与 `remember_workspace_model` 从入队分支移至 `commit_pending_model_switch`，仅在模型切换真正生效落地时持久化。

### P1-2：`on_user_shell_rejected` 未续推待生效队列，DB 预登记失败会导致 `pending_actions` 永久卡死
- **关键点**：`src/app/update/chat/user_shell.rs`（`on_user_shell_rejected`）、`src/event/chat/user_shell.rs`（`begin` 失败分支）、`src/app/update/chat/pending_actions.rs`（`flush_pending_actions`）
- **错误原因**：`flush_pending_actions` 遇到 `PendingTurnAction::Shell` 时调用 `submit_command_directly` 并立即 `break`，依赖 shell 终态回调 `on_user_shell_terminal` 续推后续队列项。当 `BeginUserShell` 预登记落库失败时，事件层仅调用 `on_user_shell_rejected` 移除了 `pending_shells` 并弹错，未像 `handle_spawn_failed` 一样调用 `on_user_shell_terminal`，导致后续 `Model`/`Permission`/`Usage`/`Shell` 与 `chat.queue` 在窗格已 `Idle` 且无运行中 shell 时永久滞留。
- **修复方案**：在 `on_user_shell_rejected` 末尾（移除 `pending_shells` 后）补调 `on_user_shell_terminal(state, pane)`，确保任何拒发路径都能继续推进队列。

### P1-3：`request_report_drain_if_idle` 与 `parent_idle` 未检查 `has_running_shell()` 及 `pending_actions`/`pending_steers`，子 agent 报告可在队列 `Shell` 运行期间并发抢跑
- **关键点**：`src/app/update/chat/mod.rs`（`request_report_drain_if_idle`）、`src/event/chat/subagent/settle.rs`（`parent_idle`）、`src/app/update/chat/steer.rs`（`on_finish_ack`）
- **错误原因**：当队列排有 `[Shell, Model/Permission/Usage]`（或另有 `pending_steers`）且存在未投递子 agent 报告时，轮末 `flush_pending_actions` 启动第一条 `Shell` 后 `request` 仍为 `Idle`（`has_running_shell() == true`）。但 `request_report_drain_if_idle` 与 `parent_idle` 仅检查 `RequestState::Idle && queue.is_empty()`，导致 `drain_reports` 在 `Shell` 运行中直接抢跑新一轮 LLM 请求（沿用旧模型/旧权限，并阻塞剩余 `pending_actions`）。此外 `on_finish_ack` 在调用 `on_user_shell_terminal` 后还会重复调用 `request_report_drain_if_idle`。
- **修复方案**：在 `request_report_drain_if_idle` 与 `parent_idle` 统一增加 `!has_running_shell() && pending_actions.is_empty() && pending_steers.is_empty()` 守卫；`on_finish_ack` 在 `blocked_by_shell` 时跳过无意义的重复调用。

### P1-4：多层竖干（`│  │  ├─>`）与含 `|` 的流图行被闭合框图识别误拦截，导致悬挂缩进与竖干失效
- **关键点**：`src/ui/markdown_render/diagram/mod.rs`（`is_box_frame_line`、`is_box_frame_line_relaxed`）、`src/ui/markdown_render.rs`
- **错误原因**：`is_box_frame_line` 对 `'│'`/`'║'` 起头的行仅检查后续是否存在任意 `'│'`/`'║'`（`relaxed` 甚至匹配 ASCII `'|'`），并未校验其是否为树形/箭头前缀或右侧闭合竖线。导致 `"│  │  ├─> step"` 与连续两行带 `|` 管道符的 `"│ -> grep a | b"` 被误判为闭合框图行或框图块，直接跳过 `hang_prefix::parse_tree_hang_prefix` 且丢失行内 Markdown 渲染。
- **修复方案**：在 `is_box_frame_line` 与 `is_box_frame_line_relaxed` 中优先排除命中 `hang_prefix::parse_tree_hang_prefix(trimmed)` 的树形/箭头行，并对 `'│'`/`'║'` 起头的框图行要求行尾字符闭合为 `'│'`/`'║'`（`relaxed` 允许 `'|'`）。

### P1-5：`timeline` 中被 `streaming_seq` 暂缓的无 `message_id` Hook 会从 `HookGroup` 切片漏回渲染
- **关键点**：`src/ui/main_content/lx/history/timeline.rs`、`src/ui/main_content/lx/history/snapshot/switches.rs`
- **错误原因**：`timeline.rs` 构造 `TimelineEntry::HookGroup { first, last }` 时，内层循环跳过被 `streaming_seq` 暂缓的 Hook 后仍继续把后续可见 Hook 合并到同一 `first..=last` 区间；而 `snapshot/switches.rs` 按 `first..=last` 收集事件时只过滤了 `event.visible`，未复用 `streaming_seq` 过滤条件，导致夹在中间的待暂缓 Hook 漏回渲染。
- **修复方案**：`timeline.rs` 遇到因 `streaming_seq` 暂缓的无 `message_id` Hook 时立即 `break` 截断当前 `HookGroup`，避免其落入 `first..=last` 区间。

### P1-6：历史列表缓存指纹漏掉 `streaming_seq`，`Streaming -> Finishing` 阶段切换可能导致暂缓卡片/Hook 渲染陈旧
- **关键点**：`src/ui/main_content/lx/history/cache/signature.rs`、`src/ui/main_content/lx/history/timeline.rs`
- **错误原因**：`timeline.rs` 依据 `streaming_seq`（`request.is_busy()` 且 `streaming_message()` 存在）决定是否暂缓 `perm_switches` 和无 `message_id` Hook；但 `signature.rs` 仅哈希了 `request.is_busy()`。当流末尾存在本地 Shell 命令或汇报行时，`Streaming -> Finishing` 切换会使 `streaming_message()` 从 `Some` 变为 `None`（`is_busy()` 仍为 `true`），但指纹不变、缓存不失效。
- **修复方案**：在 `signature.rs` 中直接哈希 `streaming_seq`（`source.chat.request.is_busy().then(|| source.chat.streaming_message().map(|m| m.sequence)).flatten()`）。

### P1-7：外部 `undelivered_terminal_runs` / `user_stopped` 在会话删除与全窗格关闭时未按会话清理
- **关键点**：`src/event/chat/hybrid/mod.rs`、`src/event/chat/hybrid/stream.rs`（`handle_cancel_external_agents`）
- **错误原因**：`undelivered_terminal_runs` 仅存 `agent_id` 未记录 `parent_session`；`handle_cancel_external_agents` 只清理仍在 `streams.hybrid.runs` 中的存活句柄，对此前已因 `Failed`/`Interrupted`/空闲回收摘除的终态条目无感知。长进程中不仅持续泄漏内存，在关闭会话全部窗格后同进程重新 `/resume` 时，旧终态仍会被 `handle_load_external_agents` 标为 `wait_pending_delivery = true` 并被空 `targets` `wait` 再次捞出。
- **修复方案**：将 `undelivered_terminal_runs` 升级为 `HashMap<String, String>`（`agent_id -> parent_session`）；在 `handle_cancel_external_agents` 中按 `agent_id` 或 `parent_session == session_id`（`pane.is_none()` 时）同步清理 `undelivered_terminal_runs` 与 `user_stopped`。

---

## P2（边界条件、生命周期对称性、规范红线与文档漂移）

### P2-1：FIFO 连续执行 `Model -> Usage` 时，`Model` 清空 `context_tokens` 并覆盖 `context_limit` 导致 `Usage` 快照失真
- **关键点**：`src/app/update/chat/pending_actions.rs`、`src/app/update/chat/slash_model.rs`、`src/app/update/chat/usage.rs`
- **错误原因**：流中依次排队 `1. Model(A -> B)`、`2. Usage` 时，轮末先提交 `Model` 会触发 `input_tokens_reset()` 与刷新新模型 `context_limit`，紧接着执行 `Usage` 时丢失了刚结束轮次的上下文占用且错用新模型 B 的上限。
- **修复方案**：在 `flush_pending_actions` 开始前捕获当前轮次的 `(input_tokens, context_limit)` 快照；当同批遇到 `Usage` 且此前已提交过 `Model` 时，以该快照覆盖供 `execute_usage_command_now` 生成准确的本轮用量卡片。

### P2-2：首轮 `RequestState::Committing` 下 `should_defer_session_action` 返回 `false`，引发前后端模型/权限分裂
- **关键点**：`src/app/update/chat/pending_actions.rs`（`should_defer_session_action`）
- **错误原因**：首条消息进入 `RequestState::Committing` 后、`on_turn_committed` 到达前，`messages` 仍为空；`should_defer_session_action` 要求 `!messages.is_empty()` 导致返回 `false`，`/model` 与 `/permission` 直接修改内存（因无 `session_id` 不落库也不插卡），与正在提交的 `BeginChatTurn` 记录分裂。
- **修复方案**：当 `request` 处于 `RequestState::Committing` 且为本地聊天时，直接允许 `Model`/`Permission` 延迟入队（`Usage` 仍需已有会话与消息）。

### P2-3：边缘生命周期路径未同步防护 `pending_actions`
- **关键点**：`src/app/update/chat/compact.rs`、`src/db/service/chat_load.rs`、`src/app/update/chat/steer.rs`（`on_finish_ack(..., false)`）
- **错误原因**：
  1. `compact_command` 仅检查 `RequestState::Idle`，未校验 `!has_running_shell() && pending_actions.is_empty()`，队列 `Shell` 运行中仍可并发发起 `/compact`；
  2. `db/service/chat_load.rs` 懒加载失败复位窗格时未清空 `pending_actions`；
  3. `on_finish_ack(..., false)` 退回了 `pending_steers` 但滞留了 `pending_actions`。
- **修复方案**：为 `compact_command` 增加运行中 shell 与待生效队列拦截；在 `chat_load.rs` 复位处与 `on_finish_ack(..., false)` 中清理 `pending_actions`。

### P2-4：`model_switch::transition_line` 在多条合并且首条缺失 `from_label` 时错误回退为中间模型
- **关键点**：`src/ui/main_content/lx/history/model_switch.rs`
- **错误原因**：`last.transition_line(first_from)` 在 `first_from` 为 `None` 时会 `or(self.from_label.as_deref())`，导致 `None -> B -> C` 被渲染为 `switched B -> C` 而非 `switched -> C`。
- **修复方案**：当 `slice.len() > 1` 且首条 `from_label` 缺失时直接输出 `switched -> <target>`，不回退到 `last.from_label`。

### P2-5：`CWD_SWITCH_SLOT_BLOCK` 与 `HOOK_EVENT_SLOT_BLOCK` 槽位常量冲突
- **关键点**：`src/ui/main_content/lx/history/cache.rs`
- **错误原因**：两者均定义为 `usize::MAX - 9`，同会话同时存在且 `last` 索引相同时块缓存互相覆写。
- **修复方案**：将 `HOOK_EVENT_SLOT_BLOCK` 改为独立哨兵值 `usize::MAX - 11`。

### P2-6：孙 agent 被用户停止后触发 `Effect::ListSubagents` 会重新出现进运行期 `wait_agent` 卡片
- **关键点**：`src/event/chat/subagent/mod.rs`、`src/app/update/chat/subagent_cards.rs`
- **错误原因**：`mod.rs` 刷新列表时仅对直接子 agent 应用 `!stopped` 抑制 `has_undelivered_report`，漏掉了深度 ≥ 2 的孙 agent；且 `subagent_cards.rs::is_wait_all_candidate` 未排除 `status == "stopped"`。
- **修复方案**：无论 `parent_session_id` 是否等于 `parent_session`，只要 `stopped == true` 一律置 `run.has_undelivered_report = false`；`is_wait_all_candidate` 增加 `self.status != "stopped"`。

### P2-7：外部 `resume` 对已存活 `Idle` 句柄的快速路径覆写 `wait_result_delivered` 且未广播 UI 更新
- **关键点**：`src/event/chat/hybrid/spawn_resume.rs`
- **错误原因**：当句柄已在内存处于 `Idle` 且 `wait_result_delivered == false`（本轮刚结束尚未 `wait`）时，幂等调用 `resume` 直接将其改成 `true` 却未调用 `broadcast_external_run_update`，既造成前后端状态漂移，又在未发生 `wait` 的情况下误吞未交付结果。
- **修复方案**：已存活 `Idle` 句柄的幂等快速路径保持原有 `wait_result_delivered` 不变，仅在从非活跃/DB 重建句柄时初始化为 `wait_result_delivered = true`。

### P2-8：`src/app/update/chat/mod.rs` 超出 1000 行红线，且 `design.md` / `task.md` 存在过期矛盾描述
- **关键点**：`src/app/update/chat/mod.rs`（1073 行）、`docs/feature/lx-message-ux-and-wait-filtering/{design.md,task.md}`
- **错误原因**：`mod.rs` 超出项目规范「生产单文件 ≤ 1000 行」上限；`design.md` 第 1/9/10/11 节与 `task.md` Phase 7/8 仍保留已被 Phase 8 取代的旧表述（如 `LxModelSwitch.pending`、`Permission` 即时生效、`Esc` 不撤回、错误函数名）。
- **修复方案**：从 `src/app/update/chat/mod.rs` 按职责拆出独立子模块使主文件降至 ≤ 900 行；同步修订 `design.md` 与 `task.md`。

---

## P3（轻量边界与一致性打磨）

### P3-1：`steer_strip::draw` 在高度受限时的 `+N more` 判定边界
- **关键点**：`src/ui/main_content/lx/steer_strip.rs`
- **错误原因**：`actions_more` / `more` 仅在 `actions_total == MAX_PENDING_ACTIONS`（`rows == MAX_VISIBLE`）时触发，若 `rect.height < height(lx)` 会静默截断尾部而不显示折叠计数。
- **修复方案**：改为 `actions.len() > actions_total && actions_total > 0`（`more` 同理）。

### P3-2：`hang_prefix::starts_with_tree_or_arrow` 与 `parse_tree_hang_prefix` 口径不完全一致
- **关键点**：`src/ui/markdown_render/hang_prefix.rs`
- **错误原因**：`starts_with_tree_or_arrow` 先短路判断 `-> ` / `→ `，导致 `"  -> ┌──┐"` 或 `"  -> "` 在列表续行中被额外加缩进但未命中 `parse_tree_hang_prefix`。
- **修复方案**：直接复用 `parse_tree_hang_prefix(line).is_some()`。

### P3-3：Subagent 内存运行态未排除 `closed_without_report` 句柄 & `pending_spawns` 文档澄清
- **关键点**：`src/event/chat/subagent/wait.rs`、`src/chat/agent/exec/subagent/settle.rs`、`design.md`、`task.md`
- **错误原因**：检查内存 `running` 句柄时漏掉 `!handle.closed_without_report`；文档误称 `collect_all_session_targets` 包含 `pending_spawns`。
- **修复方案**：在 `wait.rs` 与 `settle.rs` 补充 `!handle.closed_without_report` 守卫，并在文档中如实说明 `pending_spawns` 语义。

### P3-4：`render_preview_diagram` 非围栏流图未接入 `hang_prefix` & `RunningHook` 文案未单行净化
- **关键点**：`src/ui/markdown_render/diagram/mod.rs`、`src/ui/main_content/lx/chat_bar.rs`
- **错误原因**：`render_preview_diagram` 对无围栏流图直接 `MdLine::plain`，未接入悬挂缩进；`chat_bar.rs` 的 `RunningHook(msg)` 未过 `single_line_label`，含 `\n`/`\t` 时会丢失空格分隔。
- **修复方案**：`render_preview_diagram` 复用 `hang_prefix::build_plain_line`；`RunningHook` 经 `single_line_label` 净化。
