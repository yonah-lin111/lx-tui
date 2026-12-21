# `lx-session-flow-ask-steer-and-build-compact` 代码审查报告（Review）

> **审查分支**：`feat/lx-session-flow-ask-steer-and-build-compact`（相对 `dev`，25 个提交，98 个文件）
> **审查方式**：3 路并行只读 `explore` 子代理按模块全量审阅 + 逐行源码交叉核验
> **规范合规性（`AGENTS.md`）**：生产代码 `unwrap()`/`expect()` 0 处、内联测试 0 处、提示词/UI 中文文案泄漏 0 处、Toast 归属（`pane.lx.toast`）100% 合规。

---

## P0（阻断性缺陷）

- **无 P0 缺陷**。所有核心数据流、权限门禁（Plan 只读边界与 SHA-256 核验）、rewind 事务作用域及 steer 1:1 队列不变量均未发现崩溃、数据损坏或安全绕过问题。

---

## P1（高优先级缺陷）

### P1-1：`<build_approved>` 系统注入轮误触发 `UserPromptSubmit` Hook 与 `@` 引用展开
- **关键点**：`src/event/chat/subagent/snapshot.rs:169-175`、`src/event/chat/stream_start.rs:130-203, 698-743`
- **错误原因**：`is_synthetic_report_turn` 仅判断 `!message.reports.is_empty()`。`<build_approved>` 合成消息的 `role == "user"` 且 `reports` 为空，导致 `stream_start` 将其视作普通人类输入：
  1. 对 `<build_approved ...>` XML 执行 `UserPromptSubmit` Hook，若 Hook 拦截中止，会话已在 DB 中切至 Build 并清空 `plan_bound_docs`；
  2. 对计划正文执行 `skills::reference_blocks` / `subagent_reference_blocks` / `external_reference_blocks`，误展开计划文档中提到的 `@skill` / `@subagent`。
- **修复方案**：在 `is_synthetic_report_turn` 中纳入 `message.is_build_approved()`，使系统批准注入轮跳过 `UserPromptSubmit` Hook 与 `@` 引用提取。

### P1-2：`CompactAndBuildWithMessage` 失败路径静默丢失冻结草稿，成功路径覆写压缩期间新输入
- **关键点**：`src/event/chat/work_mode.rs:239-242, 362-485`、`src/event/chat/compact.rs:598, 710-729`
- **错误原因**：
  1. 触发 `CompactAndBuildWithMessage` 时立即清空输入框并把草稿冻结在 `pending_build_after_compact.custom_message`，但仅在 `CompactOutcome::Failed` 时恢复；若在压缩后发生文档 SHA-256 过期、窗格忙碌、`AlreadyConsumed`/`Stale`/DB 错误或同会话重载，冻结草稿静默丢失。
  2. 压缩成功后走 `has_custom == true` 分支直接 `target.lx.replace_input(&handoff_prompt)`，无条件覆写用户在压缩等待期间新敲入输入框的草稿（未像 `has_custom == false` 分支那样先暂存并还原）。
- **修复方案**：抽出统一辅助 `restore_frozen_custom_message_if_empty`，在所有非 `Approved` 退出路径（含同会话重载与 post-compact 失败）恢复冻结草稿；`finalize_approve_and_build` 无论是否 `has_custom` 均在 `try_send_synthetic` 前后保存并还原当前 `target.lx.input`（对 `ApproveAndBuildWithMessage` 在发起前消费草稿，`CompactAndBuildWithMessage` 已在压缩开始时清空旧草稿故仅保护压缩期间新输入）。

### P1-3：`pending_build_after_compact` 生命周期清理缺口与 `verify_pending_review_for_approval` 放行 `Ok(None)`
- **关键点**：`src/event/chat/rewind.rs:534-544`、`src/app/update/chat/session.rs:414-419, 491-510`、`src/event/chat/work_mode.rs:103-110, 289-341`
- **错误原因**：
  1. `/rewind` 删空会话、`detach_pane_view_for_switch`、同会话重载（`!session_changed`）以及跨窗格 `RequestChanges` 均未清理 `pending_build_after_compact`（`rewind` 删空会话也未重置 `work_mode`/`plan_bound_docs`/`pending_build_review`）；
  2. `verify_pending_review_for_approval` 在 `load_pending_build_review` 返回 `Ok(None)` 时仍返回 `Some(None)` 放行，直到后续 `approve_build_review` 才报 `Stale`。
- **修复方案**：上述 4 处统一清空 `pending_build_after_compact`（并在合适处恢复冻结草稿 / 重置删空会话的工作模式状态）；`verify_pending_review_for_approval` 改为要求 `Some(pending)` 且 `request_id` 匹配，否则立即按过期 Fail-Closed 拦截并提示。

### P1-4：`McpManager::settled_terminal` 在 `slots` 锁外更新，与 `prewarm` 存在竞态
- **关键点**：`src/mcp/manager.rs:588-596, 877-885`
- **错误原因**：`finish_start` 与 OAuth 重连失败路径先 `drop(slots)` 再调用 `self.set_settled_terminal(...)`。若 `prewarm` 在该窗口获取 `slots` 并将槽位改为 `Starting` 且清除了 `settled_terminal`，随后旧线程会把正在启动的 server 重新标为终态，导致 `has_unsettled_enabled_servers` 漏等。
- **修复方案**：将 `self.set_settled_terminal(...)` 移至 `drop(slots)` 之前执行（`settled_terminal` 使用同步 `StdMutex` 且不跨 `.await`，无死锁风险）。

### P1-5：Daemon Steer 提交失败（流式期）与取消失败被静默吞掉，引发 `Esc` 误清草稿或幽灵投递
- **关键点**：`src/app/update/chat/daemon.rs:294-329`、`src/event/daemon.rs:699-701`
- **错误原因**：
  1. 流式期内 `POST /steer` 失败时，`SteerSubmitFailed` 因 `can_promote == false` 直接丢弃，未清理/降级对应槽位的 `Some(steer_id)`；用户随后按 `Esc` 撤回会向 daemon 发送 `DELETE /steer/:id`，daemon 查无此 ID 返回 `409`，客户端收到 `SteerCancelRejected` 后误以为已送达并把刚回显的草稿清空。
  2. `DELETE /steer/:id` 遇网络超时或 5xx 时，`execute_daemon_steer_op` 仅 `tracing::warn!`，既不通知客户端也不弹窗格警告，可能导致本地已撤回但 daemon 仍继续投递。
- **修复方案**：`SteerSubmitFailed` 携带 `steer_id`，流式期提交失败时在 `daemon_steer_ids` 中定位该 ID 降级为 `None`（并移除/提示或标记未送达，避免后续发送无效取消）；新增 `DaemonClientEvent::SteerCancelFailed` 在取消 HTTP 失败时于当前窗格弹出 warning toast。

---

## P2（中优先级缺陷与边界问题）

### P2-1：`follow_up_subagents` 在取消/停止/恢复失败/用户停用路径存在清理遗漏
- **关键点**：`src/event/chat/subagent/launch.rs:743`、`src/event/chat/subagent/lifecycle.rs:198, 205`、`src/event/chat/subagent/runner.rs:720`、`src/event/chat/subagent/settle.rs:386-388`
- **错误原因**：上述 4 处清理了 `resumed_subagents` 但遗漏 `streams.follow_up_subagents.remove(...)`，残留条目会在后续结算路径误触发 `force_wake`。
- **修复方案**：在所有 `resumed_subagents.remove(...)` 及用户手动停止结算分支同步移除 `follow_up_subagents`。

### P2-2：同批兄弟子代理处于续跑态（`follow_up_subagents`）时可能阻塞原批次完成唤醒
- **关键点**：`src/event/chat/background_reports.rs:392-397, 419-423`
- **错误原因**：`is_running_non_monitor` 检查运行中兄弟时未排除处于 `follow_up_subagents` 的子代理；若同批兄弟 `A2` 已完成首轮并正在跑续跑轮次，`A1` 的首轮完成会被 `A2` 的续跑阻塞。
- **修复方案**：在同批运行兄弟判定中排除 `streams.follow_up_subagents.contains(&agent_id)`。

### P2-3：Plan 模式下幂等重入 `enter_plan`（无新增文档）仍递增 epoch 并作废待审单
- **关键点**：`src/event/chat/work_mode.rs:520-561`
- **错误原因**：`already_in_plan && effective_docs == existing_docs` 时仍调用 `db.set_plan_bound_docs`，无意义递增 `work_mode_epoch` 并清空 `pending_build_review`。
- **修复方案**：当 `already_in_plan && effective_docs == existing_docs` 时直接幂等返回当前 `ModeSnapshot` 与 `effective_docs`，不写 DB、不作废待审单。

### P2-4：`CompactAndBuild` 在已有无关 `compact.running` 时可能误挂接旧压缩任务
- **关键点**：`src/event/chat/work_mode.rs:230-237`
- **错误原因**：调用 `update::compact_command` 后直接读取 `t.lx.compact.running`，若因已有其他压缩在跑导致 `compact_command` 拒绝，仍会读到旧 `operation_id` 并误挂接 `pending_build_after_compact`。
- **修复方案**：调用 `compact_command` 前记录 `prev_op = t.lx.compact.running.clone()`，仅当 `compact_op_id != prev_op` 时才挂接 `pending_build_after_compact`。

### P2-5：`replace_mcp_servers_section` 按 `\n\n## ` 切段，遇 MCP 指令内含二级标题会残留旧片段
- **关键点**：`src/chat/agent_loop/context.rs:460-473`、`src/mcp/manager/snapshot.rs:147-168`
- **错误原因**：`instructions_prompt` 原样插入 MCP server 的 Markdown 说明；若其中包含 `\n\n## `，`replace_mcp_servers_section` 会提前截断并保留其后旧内容。
- **修复方案**：用显式闭合标签（`<mcp_servers>` / `</mcp_servers>` 或 `<!-- /mcp_servers -->`）包裹 `## MCP servers` 区块，`replace_mcp_servers_section` 优先按闭合标记定位终点（兼容无标记旧提示）。

### P2-6：`/recap` 与 `timeline` 仍将 `<build_approved>` 视作普通用户消息
- **关键点**：`src/app/update/chat/recap.rs:417`、`src/ui/main_content/lx/history/timeline.rs:167`
- **错误原因**：两处仅过滤 `reports.is_empty()`，未排除 `message.is_build_approved()`，导致 `/recap` 将 `<build_approved>` XML 视作用户提问、`timeline` 在 `◆ Build approved` 上方重复插 `ContextInjection` 卡片。
- **修复方案**：两处补充 `&& !message.is_build_approved()`。

### P2-7：`ask` 参数校验放行纯空白 `header`/`question`/`label`、未按 trim 去重选项、且 `header` 允许 `\n`/`\t`
- **关键点**：`src/chat/tools/ask.rs:170, 227, 335, 445, 477`
- **错误原因**：`required_field` 未检查 `trim().is_empty()`；选项重复检查用未 trim 的原始串，与 UI 渲染 `trim()` 后不一致；`header` 为单行 Tab 标签却允许 `\n`/`\t`。
- **修复方案**：`required_field` 拒绝空/全空白串；选项去重采用 `option.label.trim()`；`header` 拒绝 `\n`/`\t` 控制字符。

### P2-8：`ask` 底部独立预览区缺少键盘滚动、每帧冗余计算与零宽字符列宽虚增
- **关键点**：`src/app/update/chat/ask.rs:84-85`、`src/ui/main_content/lx/ask.rs:273, 434-439, 553, 905`、`src/app/update/chat/viewport_task.rs:604-619`
- **错误原因**：
  1. `PageUp`/`PageDown` 只滚选项列表，纯键盘用户无法滚动底部溢出的 Markdown 预览区；
  2. `viewport_task` 与 `list_window` 每帧触发 3 次 `AskLayout::compute`，`compute` 内对预览 Markdown 解析 2 次；
  3. `wrap`/`truncate_to_width` 将零宽合字字符按 `.max(1)` 计为 1 列，导致提前换行。
- **修复方案**：
  1. 在 `AskState` 同步 `preview_total`/`preview_visible`：当选项不溢出而预览溢出时，`PageUp`/`PageDown` 自动滚动预览区；
  2. 合并 `ask_windows_and_editor_width` 单次 `AskLayout::compute` 返回列表窗口、预览窗口与编辑器宽，并在 `compute` 中复用已渲染 `MdLine`（仅溢出扣滚动条列时重排）；
  3. `wrap`/`truncate_to_width` 正确按 `UnicodeWidthChar::width(ch).unwrap_or(0)` 计算零宽字符（`\t` 仍按 1 计）。

### P2-9：Daemon `drain_steer_commands` 缺少状态与会话隔离、`TurnSegmentStarted` 缺 sealed usage 及空 ID 回退误删风险、断连缺队列清理
- **关键点**：`src/daemon/coordinator/engine.rs:286-325, 843-849`、`src/daemon/protocol.rs:437-442`、`src/daemon/coordinator.rs:445-480`、`src/app/update/chat/daemon.rs:534-544, 596-607`、`src/event/daemon.rs:647-743`
- **错误原因**：
  1. `drain_steer_commands` 在 `Push` 时未校验窗格仍为 `Streaming` 且每次排空全部会话；
  2. `TurnSegmentStarted` 未透传被封口 assistant 段的 usage/stats，导致 daemon 在线态统计行缺失直至整轮结束重载；
  3. `TurnSegmentStarted` 在 `consumed_steer_ids` 为空时直接按计数删除队头，可能误删带明确 `Some(steer_id)` 的本地 steer；
  4. `DaemonBridge` 在断连/关闭时未清空未发 steer 队列。
- **修复方案**：
  1. `drain_steer_commands` 增加 `target_session: Option<&str>` 隔离，且 `Push` 分支先校验目标窗格为 `Streaming` 并仅在 `pending_steers` 真正增长时置 `pumped_steer = true`；
  2. `TurnSegmentStarted` 增加 `#[serde(default)]` 的 `sealed_usage` / `sealed_turn_output_tokens` / `sealed_decode_ms` 字段并回写旧段；空 `consumed_steer_ids` 回退仅消耗 `None` 槽位（仅当存在无 ID 槽位时按计数清理，不误杀已确认带 ID 的本地 steer）；
  3. `DaemonBridge` 新增 `clear_steer_queues` / `drop_session_steer_queue` 在断连与清理时丢弃未发项。

---

## P3（低优先级优化与小瑕疵）

### P3-1：`snapshot_for_manager_with_wait` 轮询覆盖应使用单调合并
- **关键点**：`src/event/chat/mcp.rs:200-202`
- **错误原因**：`if current.servers().len() >= filtered.servers().len()` 仅比较长度，在 server 震荡交替掉线/上线时可能丢失已有 server。
- **修复方案**：改为 `filtered = filtered.merge_monotonic(&current)`。

### P3-2：`<build_approved` 前缀分隔符与元信息扫描边界收紧
- **关键点**：`src/chat/work_mode.rs:570-634`、`src/app/state/prompt_history.rs:74`
- **错误原因**：`starts_with("<build_approved")` 未校验标签后分隔符（` ` 或 `>`）；元信息逐行扫描未在 `Reviewed plan proposal:` 或 `Additional user instructions:` 处停止，提案正文含同名行可能误解析。
- **修复方案**：`prompt_history` 严格匹配 `<build_approved ` 或 `<build_approved>`；`parse_build_approved_prompt` 遇到 `Reviewed plan proposal:` 或 `Additional user instructions:` 立即停止元信息扫描。

### P3-3：零散死代码与一致性清理
- **关键点**：
  - `src/app/state/lx/work_mode.rs:28-45`：`BuildReviewOptionKind::into_decision` 无生产调用；
  - `src/app/state/lx/ask.rs:192`：`question_has_preview()` 已无生产调用；
  - `src/app/update/chat/steer.rs:373-386`：`discard_for_session_change` 在 `pending_steers` 为空时应兜底清空 `daemon_steer_ids` / `daemon_accepted_steers` / `promoting_steers`；
  - `src/event/chat/steer.rs:125-136`：`deliver_background_report_steer` 统一在 `apply_seal_stats_to_message` 中置 `message.duration_ms = None`；
  - `src/chat/tools/ask.rs:372-375`：单条 preview 超字节报错补齐 `option {option_number}`；
  - `src/ui/main_content/lx/ask.rs:197-201`：`rect.height == 1` 时 `footer` 高度置 0，不覆盖 `top_rule`。

---

## 修复记录（按 P1 → P3 执行）

> 以下将在各修复提交后逐项勾选并补充验证结果。

- [x] **P1-1**：`<build_approved>` 跳过 `UserPromptSubmit` Hook 与 `@` 引用展开（`074dbf4`）
- [x] **P1-2**：`CompactAndBuildWithMessage` 全失败路径恢复冻结草稿 & 不覆写压缩期新输入（`074dbf4`）
- [x] **P1-3**：`pending_build_after_compact` 全生命周期清理 + `verify_pending_review_for_approval` 拒绝 `Ok(None)`（`074dbf4`）
- [x] **P1-4**：`McpManager::settled_terminal` 移入 `slots` 锁内原子更新（`074dbf4`）
- [x] **P1-5**：`SteerSubmitFailed` 流式期槽位处理 + `SteerCancelFailed` 失败告警（`074dbf4`）
- [x] **P2-1 ~ P2-2**：`follow_up_subagents` 清理补全 + 同批屏障排除续跑兄弟（`38c22b8`）
- [x] **P2-3 ~ P2-4**：Plan 内幂等 `enter_plan` 短路（`38c22b8`） + `CompactAndBuild` 防止挂接旧 `compact.running`（`074dbf4`）
- [x] **P2-5 ~ P2-6**：`replace_mcp_servers_section` 显式闭合边界 + `recap`/`timeline` 排除 `<build_approved>`（`38c22b8`）
- [x] **P2-7 ~ P2-8**：`ask` 空白/trim/header 换行校验 + 预览键盘滚动/单次布局复用/零宽字符修复（`38c22b8`）
- [x] **P2-9**：`drain_steer_commands` 隔离 + `TurnSegmentStarted` 透传 sealed usage 与空 ID 防误删 + `DaemonBridge` 断连清理（`38c22b8`）
- [x] **P3-1 ~ P3-3**：MCP 轮询单调合并 + `<build_approved>` 严格扫描 + 死代码与一致性清理（本提交）
