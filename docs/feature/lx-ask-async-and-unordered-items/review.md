# `ask` 去编号前缀 + 异步提问（`ask_async`）代码审查报告

> **工作区 / 分支**：`/Users/yonah/projects/agent/lx-tui/.worktrees/lx-ask-async`（`feat/lx-ask-async`）
> **审查方式**：3 路并行只读 `explore` subagent（Daemon/Event 运行时、Compact/Rewind/DB/Agent Loop、UI/状态/键鼠/规范）+ 主 agent 交叉复核
> **结论概览**：**P0 0 项**（生产代码 0 处 `unwrap()`/`expect()`、无数据破坏性写入）、**P1 9 项**、**P2 9 项**、**P3 6 项**。

---

## P0（阻断级 / 数据损坏 / 崩溃）

无。核查确认全部生产改动文件中无 `unwrap()` / `expect()`，UI 渲染保持纯只读，无中文文案泄漏到 TUI 界面。

---

## P1（高优先级：正确性 / 状态不同步 / 死锁 / 丢数据）

### P1-1：`ToolDetailView::Ask.pending` 缺失于历史缓存指纹，卡片状态滞留
- **位置**：`src/ui/main_content/lx/history/cache/tool_signature.rs:189-201`
- **关键点**：历史快照二级缓存通过 `tool_signature` 判定工具卡片是否需要重建。
- **错误原因**：`ToolDetailView::Ask(view)` 的哈希逻辑只哈希了 `questions` 的 `header`/`question`/`answers`，漏掉了 `view.pending`。当 `dismiss`、`/compact` 清空或 `/rewind` 恢复仅翻转 `view.pending`（此时 `answers` 为空且 `call.status` 仍为 `Completed`）时，缓存指纹不变，历史卡片标题会卡在旧状态（`■ Ask · async` 与 `■ Ask · N question(s)` 之间不刷新）。

### P1-2：异步面板与同步 `ask_queue` 互抢导致阻塞式同步提问饥饿
- **位置**：
  - `src/app/state/lx/ask/queue.rs:55-64, 110-128, 202-219`
  - `src/app/update/chat/ask.rs:204-217`
- **关键点**：同步 `ask` 阻塞主 Agent 轮次，优先级必须高于异步 `ask_async`。
- **错误原因**：当用户已展开异步面板时，新到达的同步提问会落入 `ask_queue`。随后 `dismiss_active_async_ask` 调用 `take_if` + `expand_async_ask` 直接提升下一条异步题；`collapse_active_async_ask`、`remove_async_ask`、`take_async_asks` 释放 `self.ask` 后也未调用 `promote_next_ask()`，导致队列中的同步提问长期无法弹出、持续阻塞主轮。

### P1-3：`/rewind` 删空会话后 `Effect::DismissAsyncAsk` 在 Daemon 模式被静默丢弃
- **位置**：
  - `src/event/chat/rewind.rs:534-558`
  - `src/event/daemon.rs:213-222, 610-625`
- **关键点**：`session_deleted == true` 时需同步清空 Daemon 内存中的 `pending_async_asks`。
- **错误原因**：`rewind.rs` 先调用 `target.lx.chat.reset_session_view()` 将 `session_id` 置为 `None`，再推入 `Effect::DismissAsyncAsk { pane, call_id }`。`DaemonBridge::pump_effects` 依赖 `pane.lx.chat.session_id` 获取会话 ID，结果命中 `None` 直接跳过，Daemon 端 `pending_async_asks` 残留。

### P1-4：`ChatNetEvent::Finished` 在取消/失败终态仍无条件触发 `ask_async::drain_if_idle`
- **位置**：
  - `src/daemon/coordinator/engine.rs:856-865`
  - `src/event/chat/mod.rs:1304-1306`
- **关键点**：用户按 `Esc` 取消轮次或轮次出错失败时，不应立刻自动拉起新一轮合成对话。
- **错误原因**：两端在 `ChatNetEvent::Finished` 中均未校验 `matches!(reason, StopReason::Complete)`（也未检查运行中 shell / `pending_actions`），导致用户主动中断后若队列中尚有 `pending_async_answers` 会立刻自动重启新轮。

### P1-5：多终端并发提交同一 `ask_async` 无原子认领/去重，可重复注入
- **位置**：
  - `src/daemon/coordinator.rs:756-845`
  - `src/daemon/coordinator/engine.rs:269-297`
- **关键点**：多终端共享 Daemon 时，同一 `call_id` 只能被成功消费一次（先到先胜、重复提交幂等）。
- **错误原因**：`EngineCommand::AnswerAsyncAsk` 未校验 `call_id` 是否仍在 `coordinator.pending_async_asks` 中。两个终端同时提交同一 `call_id` 时均返回 `200 OK`，并向模型重复注入两次 `<user_answer>`。

### P1-6：`SessionSnapshot` 水合只增不减，断线期间已消解的 `ask_async` 永久残留
- **位置**：
  - `src/app/update/chat/daemon.rs:138-147`
  - `src/app/update/chat/daemon/projection.rs:156-183`
- **关键点**：重连或切换会话拉取 Daemon `/snapshot` 时，客户端 `async_asks` 应与权威快照对齐。
- **错误原因**：`snapshot.pending_async_asks.is_empty()` 时直接跳过同步；非空时也只追加缺失项而不移除快照中已不存在的旧项。客户端断线期间若其他终端已回答/取消或执行 `/compact`，重连后会永久残留过期异步提问。

### P1-7：主轮 `auto_compact` 落库失败时 Daemon 仍无条件清空待答异步提问
- **位置**：
  - `src/daemon/coordinator/engine.rs:1309-1314`
  - `src/event/chat/subagent/settle.rs:516`
- **关键点**：只有在 `auto_compact` 持久化成功后才应清空待答异步提问。
- **错误原因**：`engine.rs` 忽略了 `chat::handle_subagent_auto_compact(...)` 的 `bool` 返回值，落库失败时仍调用 `coordinator.clear_async_asks(&key.session)` 并广播 `AsyncAskResolved(None)`；同时 `settle.rs` 清理后未调用 `mark_pane_layout_dirty`。

### P1-8：`on_compact_finished` 在 `checkpoints == None` 时串挂到旧检查点或丢弃暂存
- **位置**：`src/app/update/chat/compact.rs:160-168, 210-228`
- **关键点**：压缩提交成功但回填读库失败（`checkpoints == None`）时，不得覆盖旧检查点的暂存数据。
- **错误原因**：`checkpoints == None` 时 `target.lx.compact.active()` 返回的是旧检查点 `cp_old`，代码直接把本次清空的 `combined` 写入 `compact_cleared_asks_by_checkpoint[cp_old.id]`，覆盖了旧检查点数据。

### P1-9：本地模式 `ask_async::answer` 失败静默丢题且吞掉 DB 错误日志
- **位置**：`src/event/chat/ask_async.rs:197-249`
- **关键点**：遵循“投递失败保留待答并向窗格 toast 提示”不变量。
- **错误原因**：`submit_all` 在派发 `Effect::AnswerAsyncAsk` 前已 `pop_active_ask()` 移除了提问；本地路径下若无模型、无工作区或 `begin_report_batch_with_ids` 返回 `Err`，`answer()` 直接静默返回 `false`，未记录错误日志、未把题目放回 `async_asks`，也未弹 `ASK_ASYNC_DELIVERY_FAILED` toast。

---

## P2（中优先级：边界状态 / 视图一致性 / 同步缺口）

### P2-1：`async_ask_cursor` 在多项队列操作下漂移，且 `push_async_ask` 上限漏算已展开项
- **位置**：`src/app/state/lx/ask/queue.rs:21-27, 110-128, 131-137, 178-191`、`src/app/update/chat/ask.rs:204-217, 732-746`
- **错误原因**：
  1. `push_async_ask` 校验 `self.async_asks.len() >= 4` 而非 `self.async_ask_count() >= 4`，展开 1 条时实际可同时挂起 5 条，违背上限 4 契约；
  2. 提交/取消非首项、队首回插失败项或移除前序项时，`async_ask_cursor` 未同步校正，导致顶栏 `‹ cur/total ›` 序号错位。

### P2-2：`AsyncAskAnswerFailed` 跨会话误弹 Toast
- **位置**：`src/app/update/chat/daemon.rs:430-468`
- **错误原因**：`show_lx_toast` 位于 `session_id` 归属判断块之外；用户切走会话后收到旧会话失败回执会在新会话里误弹告警。

### P2-3：会话重载 / `/rewind` 重载后历史已答/已取消/已压缩 `ask_async` 卡片退回 `async` 待答态
- **位置**：`src/app/state/lx/chat/tool_view.rs:333`、`src/event/chat/rewind.rs:604-611`
- **错误原因**：`AskDetailView::from_value` 对所有 `"tool": "ask_async"` 一律置 `pending = true`，但重载时未按后续 `<user_answer call_id="...">` 回填已答内容，也未把已被生效 `/compact` 覆盖或不在待答队列的卡片置回 `pending = false`。

### P2-4：`◆ Async answer` 在 `/rewind` 选中态缺失高亮底色
- **位置**：`src/ui/main_content/lx/history/paint.rs:495-520`
- **错误原因**：`system_event_selected` 未匹配 `BlockSource::AsyncAnswer { message_index }`，选中 `◆ Async answer` 轮次打开 Rewind 面板时历史卡片无高亮底色。

### P2-5：`ask::request_async` 缺少轮次归属与取消态校验
- **位置**：`src/event/chat/ask.rs:84-117`
- **错误原因**：对比同步 `ask::request`，`request_async` 未校验 `active_assistant_id` 与 `streams.cancels`，迟到或已取消轮次的请求可能污染当前已切换的会话。

### P2-6：`pending_reminder` 混入持久化 `◆ Context injected` 卡片且每步重复堆叠
- **位置**：`src/event/chat/host.rs:510-540`
- **错误原因**：当同时存在 `drain_mid_turn_state_update_xml` 时，临时英文提醒被拼入 XML 并持久化进 DB 渲染成用户可见的 `◆ Context injected` 卡片；且每个 loop 步无去重反复注入。

### P2-7：`mirror_background_started_runs` 未同步 `work_mode`，且 `AnswerAsyncAsk` 惰性加载未校验返回值
- **位置**：`src/daemon/coordinator/engine/background.rs:274-310`、`src/daemon/coordinator/engine.rs:217-258`
- **错误原因**：`mirror_background_started_runs` 构造 `ClientTurnEnv` 时 `work_mode` 取默认 `Build` 且未调用 `coordinator.sync_live_work_mode`；`AnswerAsyncAsk` 忽略 `load_chat_session_into_pane` 的 `bool` 返回值且未把剩余 `pending_async_asks` 回填进惰性新建的虚拟窗格。

### P2-8：队列满（`TooMany`）时仍将历史 `■ Ask` 卡片置为 `pending = true`，且 `session_deleted` 未清 `compact_*` 缓存
- **位置**：`src/event/chat/rewind.rs:548, 808-824`、`src/event/chat/ask_async.rs:142-157`
- **错误原因**：`push_async_ask` 失败未入队时仍无条件把历史卡片标为 `pending = true`；删空会话时只清了 `async_asks` 未清 `compact_pending_cleared_asks` 与 `compact_cleared_asks_by_checkpoint`。

### P2-9：SQLite `load_notices` 的 `<user_answer>` 判定与 UI 信封判定不一致
- **位置**：`src/db/chat/rewind.rs:340-343`、`src/ui/main_content/lx/history/async_answer.rs:29-32`
- **错误原因**：`load_notices` 用大小写不敏感且无闭合校验的 `LIKE '<user_answer %'`，而 `is_async_answer_envelope` 要求 `<user_answer ` 开头且 `</user_answer>` 结尾；应统一改用 SQLite 区分大小写的 `GLOB '<user_answer *</user_answer>'` 并收紧 `is_async_answer_envelope` 校验 `call_id`。

---

## P3（低优先级：体验细节与一致性打磨）

### P3-1：`resize_standalone_lx` 漏同步 `async_asks` 编辑器宽度
- **位置**：`src/app/update/pane.rs:904-911`
- **错误原因**：独立 lx 窗口缩放时只同步了 `ask` 与 `ask_queue`，未同步 `async_asks`。

### P3-2：`Effect::RequeueAsyncAsk` 分派条件错绑了当前窗格 `session_id`
- **位置**：`src/event/daemon.rs:215-222`
- **错误原因**：`RequeueAsyncAsk` 自身已携带 `session_id`，无需依赖窗格当前仍绑定会话。

### P3-3：`DismissAsyncAsk` 未同步清理 `pending_async_answers` 中同 `call_id` 项
- **位置**：`src/event/chat/ask_async.rs:dismiss`、`src/daemon/coordinator/engine.rs:308-326`
- **错误原因**：若某题已入 `pending_async_answers` 后收到取消，未剔除同 `call_id` 项。

### P3-4：`PrevAsyncAsk`/`NextAsyncAsk` 几何计算统一 `chrome.index.max(1)`
- **位置**：`src/ui/main_content/lx/ask.rs:198` vs `src/ui/main_content/lx/ask/render.rs:73`
- **错误原因**：布局与绘制对 `index == 0` 兜底略有差异，统一为 `chrome.index.max(1)`。

### P3-5：`surviving_calls` 未过滤非 `completed` 的 `ask_async` 工具调用
- **位置**：`src/event/chat/rewind.rs:716-720`
- **错误原因**：仅按 `call.name == ASK_ASYNC_TOOL` 收集，未过滤 `Failed`/`Cancelled` 调用。

### P3-6：`src/chat/prompt.rs:48` 注释工具数与 `schema.rs` 不一致
- **位置**：`src/chat/prompt.rs:48`
- **错误原因**：注释仍写“二十个原生工具”，实际已含 `ask_async`。

---

## 修复追踪

| 编号 | 级别 | 状态 | 说明 |
| :--- | :--- | :--- | :--- |
| P1-1 | P1 | 已修复 | `tool_signature` 补入 `view.pending` |
| P1-2 | P1 | 已修复 | 异步面板关闭/移除/取消后优先 `promote_next_ask()` |
| P1-3 | P1 | 已修复 | `Effect::DismissAsyncAsk` 携带 `session_id` 避免删空会话丢包 |
| P1-4 | P1 | 已修复 | `ChatNetEvent::Finished` 仅在 `StopReason::Complete` 且无 shell/pending_actions 时 `drain_if_idle` |
| P1-5 | P1 | 已修复 | `EngineCommand::AnswerAsyncAsk` 校验 `has_pending_async_ask` 实现幂等去重 |
| P1-6 | P1 | 已修复 | `sync_pending_async_asks_to_pane` 始终全量对账移除过期项 |
| P1-7 | P1 | 已修复 | `SubagentAutoCompact` 仅在落库成功时清 Daemon 异步队列并标脏 |
| P1-8 | P1 | 已修复 | `on_compact_finished` 仅在新检查点变化时挂载暂存 |
| P1-9 | P1 | 已修复 | 本地 `ask_async::answer` 失败记录日志、恢复队列并弹窗格 toast |
| P2-1 | P2 | 已修复 | `push_async_ask` 按 `async_ask_count()` 限流去重并修正 `async_ask_cursor` |
| P2-2 | P2 | 已修复 | `AsyncAskAnswerFailed` 仅在仍绑定同会话时弹 toast |
| P2-3 | P2 | 已修复 | `/rewind` 重载后将不在待答队列的历史 `ask_async` 卡片统一置回 `pending = false` |
| P2-4 | P2 | 已修复 | `system_event_selected` 支持 `BlockSource::AsyncAnswer` |
| P2-5 | P2 | 已修复 | `ask::request_async` 校验取消态与会话归属 |
| P2-6 | P2 | 已修复 | `pending_reminder` 脱离持久化 `◆ Context injected` 卡片 |
| P2-7 | P2 | 已修复 | `mirror_background_started_runs` 同步 `work_mode`；惰性加载校验返回值 |
| P2-8 | P2 | 已修复 | 仅在入队成功/已存在时置 `view.pending = true`；删空会话清 compact 缓存 |
| P2-9 | P2 | 已修复 | `load_notices` 改用 `GLOB`；收紧 `is_async_answer_envelope` 校验 `call_id` |
| P3-1~P3-5 | P3 | 已修复 | 独立窗格缩放、Requeue 分派、Dismiss 清 pending_answers、几何 `max(1)` 与 `completed` 过滤 |
