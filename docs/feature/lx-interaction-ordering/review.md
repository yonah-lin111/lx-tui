# `lx-interaction-ordering` 代码与文档评审报告

- **分支 / 工作区**：`feat/lx-interaction-ordering`（`.worktrees/lx-interaction-ordering`）
- **评审基线**：`dev..HEAD`（`2f25eb75..bb310ed0`）+ 当前工作区未提交 UI 调整（启动路径柔和紫、`?` 对齐 `#de8f54`、`/resume` & `/model` `*` 收藏标识）
- **评审方式**：3 路并行只读 `explorer` 子代理分域审查（T1/T2/T3 与最新 UI、T4 快速撤回全链路、T5/T6 与文档漂移）+ 人工核验
- **说明**：已剔除与用户最新补充需求一致的非缺陷项（启动目录 `is_initial` 柔和紫 `Indexed(139)`、`?` 对齐 lx loading 柔琥珀黄 `#de8f54`），仅保留真实缺陷与文档漂移项，按 **P0 → P3** 排序。

---

## P0（数据完整性 / 破坏性缺陷）

### P0-1｜T4：DB 快速撤回守卫查错表，可误删已产生工具调用的轮次

- **关键点**：`src/db/chat/rewind.rs:1145-1154`、`src/app/update/chat/stop.rs:240-253`
- **错误原因**：
  1. `take_back_unanswered_turn` 通过 `agent_message_part WHERE message_id = ?1 AND kind = 'tool'` 判断助手消息是否含工具调用；但 `agent_message_part.kind` 的 CHECK 约束仅允许 `'text'` / `'reasoning'`，工具调用实际存储在 `agent_tool_call` 表。该查询永远返回 0，导致“无正文但已有工具调用”的轮次绕过 DB 守卫并被级联删除。
  2. 客户端 `maybe_dispatch_take_back` 在消息列表中未找到目标 `assistant_message_id` 时直接跳过已答校验，未按 fail-closed 拒绝撤回。
- **修复方案**：
  - 将 DB 守卫改为查询 `SELECT COUNT(*) FROM agent_tool_call WHERE message_id = ?1`（移除无效的 `kind = 'tool'` 条件）。
  - 客户端 `maybe_dispatch_take_back` 在找不到目标助手消息时直接拒绝撤回并清理状态。
- **状态**：已修复

---

## P1（高影响功能缺陷 / 死锁 / 竞态 / 状态泄漏）

### P1-1｜T4：`Committing` 阶段双击 Esc 仍启动真实请求且永久吞掉后续 Esc

- **关键点**：`src/app/update/chat/stop.rs:33,151-171`、`src/db/service/chat.rs:709-714`、`src/app/update/chat/mod.rs:671-694,763-773`
- **错误原因**：
  - 在 `Committing` 阶段第二次按 Esc 时，`try_arm_unanswered_take_back` 写入 `pending_take_back`（`cancel_acked = true, settled_interrupted = false`）并派发 `CancelChatCommit`；但 `CancelChatCommit` 为空实现。
  - 随后 `on_turn_committed` 仍把 `main_stopped` 重置为 `false` 并派发 `StartChatStream`，既未置 `settled_interrupted = true` 也不取消提交，导致模型照常发起真实请求，且 `pending_take_back` 长期残留使 `stop.rs:33` 吞掉之后所有 Esc。
- **修复方案**：
  - `on_turn_committed` 命中当前 generation 的 `pending_take_back` 时，禁止启动 `StartChatStream`，直接置为 `interrupted` 收尾并推进 `maybe_dispatch_take_back`（若无法撤回则清理追踪并恢复 `main_stopped = false`）。
- **状态**：已修复

### P1-2｜T4：会话切换 / `/new` / 失败提交未清理撤回追踪，且 DB 删除早于窗格状态校验

- **关键点**：`src/app/state/lx/chat.rs:687-738`、`src/app/update/chat/session.rs:108,407-429,546-575`、`src/app/update/chat/mod.rs:791-820`、`src/app/update/chat/steer.rs:457-469`、`src/event/chat/rewind/restore.rs:617-653`
- **错误原因**：
  - 上述会话重置/切换/失败入口均未调用 `clear_take_back_tracking()`，残留的 `pending_take_back` 会导致 `stop.rs:33` 吞掉该窗格后续所有 Esc。
  - `handle_take_back_unanswered_turn` 在执行 `db.take_back_unanswered_turn` **之后**才检查 pane 当前是否仍绑定该会话，切换会话后已入队的撤回任务仍会删掉旧会话消息。
- **修复方案**：
  - 在所有会话重置/切换/失败入口统一调用 `clear_take_back_tracking()`。
  - `handle_take_back_unanswered_turn` 在执行 DB 删除**之前**先校验目标 pane 仍绑定同一会话且输入框草稿为空。
- **状态**：已修复

### P1-3｜T4：steer 后候选未失效 + Daemon 引擎 `Cancel` 缺少目标助手消息复核竞态

- **关键点**：`src/event/chat/steer.rs:581-619`、`src/app/update/chat/stop.rs:195-199`、`src/daemon/coordinator.rs:1112-1148`、`src/daemon/coordinator/engine.rs:150-155`
- **错误原因**：
  - steer 落库后清空 `pending_steers` 但未清 `direct_turn_candidate`，导致 steered 轮次仍被误判为未答直发轮；daemon 拒撤回后 `on_daemon_take_back_cancel_ack` 只清 pending，未恢复 `main_stopped` 也未回退打开 Stop 面板。
  - Daemon 协调器校验后仅发送 `EngineCommand::Cancel { session_id }`，引擎消费时无条件 `stop_stream`，未复核 `expected_assistant_message_id` 与无正文/无工具条件，存在窗口竞态。
- **修复方案**：
  - steer 提交时清空 `direct_turn_candidate`；daemon 拒撤回时恢复 `main_stopped = false` 并回退打开 Stop 面板。
  - `EngineCommand::Cancel` 携带 `expected_assistant_message_id: Option<String>`，若指定则在引擎侧执行前复核当前流仍匹配该助手消息且尚无非空正文/工具调用。
- **状态**：已修复

### P1-4｜T5：`CompactAndBuild` 遇到排队 Shell 时永久停住且草稿困死

- **关键点**：`src/event/chat/compact.rs:689-723`、`src/app/update/chat/pending_actions.rs:327-331`、`src/event/chat/user_shell.rs:505-530`
- **错误原因**：
  - 手动 compact 结束后先 `flush_pending_actions`，若队首是用户 `!cmd` Shell，flush 会启动 Shell 并提前返回；`compact.rs` 把 `pending_build_after_compact` 放回后退出。
  - Shell 结束路径（`user_shell.rs`）只 flush 普通队列，从未恢复 `pending_build_after_compact`，导致会话永久停在 Plan 模式、草稿困死在状态字段中。
- **修复方案**：
  - 在 Shell 终态排空完 `pending_actions` 且会话空闲后，检查并恢复 `finalize_pending_build`。
- **状态**：已修复

### P1-5｜T5：手动 compact 结束未唤醒被延迟的后台汇报与异步答案

- **关键点**：`src/event/chat/background_reports.rs:465-467`、`src/event/chat/ask_async.rs:394-396`、`src/event/chat/compact.rs:689-725`
- **错误原因**：
  - compact 进行中后台汇报与异步答案直接返回 `false` 延迟处理，但 compact 终态（成功/空/失败）仅 flush `pending_actions`，未触发 `DrainSubagentReports` 与 `ask_async::drain_if_idle`，导致被延迟的汇报/答案饿死到下一次无关事件。
- **修复方案**：
  - 在手动 compact 所有终态路径末尾（空闲时）触发 `DrainSubagentReports` 并调用 `ask_async::drain_if_idle`。
- **状态**：已修复

### P1-6｜T5：跨进程 compact 互斥存在 TOCTOU 窗口且未与 session 锁/短写路径闭环

- **关键点**：`src/event/chat/mod.rs:1120-1130`、`src/event/chat/compact.rs:155-169`、`src/db/service/chat.rs:914,986`
- **错误原因**：
  - `guard_begin_turns` 获取 `try_lock_compact` 后立即释放再去拿 session 锁，存在 TOCTOU 竞态；而 `compact.rs` 只拿 compact 锁未拿 session 锁，允许跨进程与正在运行的轮次并发。
  - `SetChatSessionModel` / `PersistSandboxMode` 等短写路径未检查 compact 锁，另一进程仍可在压缩期间并发修改会话设置。
- **修复方案**：
  - 统一加锁顺序：compact 执行期同时持有 session 锁与 compact 锁；`guard_begin_turns` 先持 session 锁再校验 compact 锁；在 `SetChatSessionModel` / `PersistSandboxMode` 写库前校验 `try_lock_compact`。
- **状态**：已修复

### P1-7｜T1：`WorkModeUpdated` 在初始/重连快照误弹 toast 且多窗格重复弹 toast

- **关键点**：`src/app/update/chat/daemon.rs:1495-1540`
- **错误原因**：
  - 仅拦截 `work_mode_epoch < current_epoch`，未拦截同 epoch 覆写，且未区分未水合/初始快照与真实模式变更。
  - 对所有绑定同一会话的窗格循环调用 `show_lx_toast`，多窗格同会话时产生多条重复提示。
- **修复方案**：
  - 严格要求 `work_mode_epoch > current_epoch` 且窗格已水合（或已有已知基线）时才判定为真实变更并弹提示；多窗格绑定同一会话时仅对当前激活窗格（或首个命中窗格）弹一次 toast，其余窗格静默同步。
- **状态**：已修复

---

## P2（中等影响 UX / 边界缺陷）

### P2-1｜T6：宿主忙时明确执行句落入作废提案分支

- **关键点**：`src/app/update/chat/mod.rs:465-522`
- **错误原因**：
  - 当存在 `pending_build_review` 且用户输入明确执行句、但宿主处于忙碌态（`is_session_busy_for_build`）时，未在分支内拦截保留草稿，而是继续落入后续 `RequestChanges` 分支作废待审提案。
- **修复方案**：
  - 命中明确执行句且宿主忙时直接返回（保留输入框草稿与 `pending_build_review`），并弹英文提示 toast，不触发 `RequestChanges`。
- **状态**：已修复

### P2-2｜T5：同会话 Reconcile 提前取走 `pending_build_after_compact`，且读回失败仍自动交接 Build

- **关键点**：`src/app/update/chat/session.rs:576-582`、`src/event/chat/compact.rs:683-701`
- **错误原因**：
  - 同会话 `Reconcile`（如 daemon 推送 `SessionExecutionSettled`）在 `manual_compact_in_flight == true` 时也无条件 `.take()` 走 `pending_build_after_compact` 并回填草稿，破坏 `CompactAndBuild` 延续。
  - compact 提交后若 DB 读回会话失败，仍继续调用 `finalize_pending_build` 自动切 Build。
- **修复方案**：
  - `manual_compact_in_flight == true` 时，同会话 reconcile 保留 `pending_build_after_compact`。
  - compact 提交后读回会话失败时中止自动交接，恢复草稿并弹英文错误 toast。
- **状态**：已修复

### P2-3｜T4：回填草稿丢失 `frozen_spans`，且撤回被拒/放弃时残留 `main_stopped` 且无用户反馈

- **关键点**：`src/event/chat/rewind/restore.rs:539-544,617-653`、`src/app/update/chat/stop.rs:195-199,233-253`
- **错误原因**：
  - 回填草稿时丢弃 `frozen_spans`（`let _ = frozen_spans;`）并调用清空 span 的 `replace_input`。
  - DB 守卫拒绝时仅打 `debug!` 日志无英文警告 toast；放弃撤回时未恢复 `main_stopped = false`。
- **修复方案**：
  - 回填草稿时保留 `frozen_spans`（使用支持受保护 span 的恢复辅助）。
  - DB 守卫拒绝时弹英文警告 toast；放弃/被拒路径恢复 `main_stopped = false`。
- **状态**：已修复

### P2-4｜T3：`ToolMore` 可能被空行 toggle 区域的 all-None 兜底吞掉 + 空截断 MCP 结果缺少 `[truncated]`

- **关键点**：`src/ui/main_content/lx/history_hit.rs:764-773`、`src/ui/main_content/lx/history/snapshot.rs:1091-1109`、`src/ui/main_content/lx/history/tool/mcp.rs:123-151`
- **错误原因**：
  - 命中测试先遍历通用 toggle 区域再匹配 `ToolMore`，当 toggle 区域无文本列（全 `None`）时会兜底命中整块并误折叠卡片。
  - MCP `view.result` 为空但 `result_truncated || result_more > 0` 时直接返回 `None`，未渲染不可点击的 `[truncated]` 说明行。
- **修复方案**：
  - 在 `history_hit.rs` 中先匹配 `ToolMore` 等具体行动作，再匹配通用折叠区域。
  - MCP 在 `result.is_empty() && (result_truncated || result_more > 0)` 时仍渲染静态 `[truncated]` 提示行。
- **状态**：已修复

---

## P3（边界完善、注释与文档同步）

### P3-1｜T6：无 DB 路径早退丢失草稿 + 过时注释

- **关键点**：`src/event/chat/work_mode.rs:120-122`、`src/chat/work_mode.rs:203`
- **错误原因**：
  - `persistence.database().is_none()` 早退时未调用 `restore_frozen_custom_message_if_empty` 恢复先前清空的草稿。
  - `src/chat/work_mode.rs:203` 注释仍写“绝不通过文本或 XML 推断”，与 T6 直接执行句授权不一致。
- **修复方案**：
  - 无 DB 早退时补齐草稿恢复；更新 `work_mode.rs` 及 `slash_history.rs`/`command_panel.rs`/`left_panel/mod.rs` 过时注释。
- **状态**：已修复

### P3-2｜文档同步：`design.md` 与 `task.md` 落后于实现与最新 UI 需求

- **关键点**：`docs/feature/lx-interaction-ordering/design.md`、`docs/feature/lx-interaction-ordering/task.md`
- **错误原因**：
  - 文档状态仍标“待审核/未实施”，T1–T7 复选框未勾选。
  - 未记录用户最新 UI 调整：启动路径 `is_initial` 柔和紫 `Indexed(139)`（激活加粗）、左右 `?` 对齐 lx loading 柔琥珀黄 `#de8f54`（注明需在青底激活 Tab 上实测对比度）、`/resume` 与 `/model` 收藏标识改为 `*`。
- **修复方案**：
  - 完成 P0–P3 修复后同步更新 `design.md`、`task.md` 与本 `review.md` 状态。
- **状态**：已修复
