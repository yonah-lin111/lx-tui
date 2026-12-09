# Code & Doc Review — lx Delegation, Write Guard, Plan/Ask UI & Context Stats

- **Review 范围**：分支 `feat/lx-delegation-write-guard-plan-and-context-stats`（`dev..HEAD`，11 个提交，53 个文件）
- **审查方式**：3 路并行只读 `explore` 审查（1. Hybrid `external` 委派与 Daemon 同步；2. 写前守卫、UI 富工具渲染与上下文统计；3. Feature 文档一致性与 `AGENTS.md` 规范合规性）
- **规范基线**：`AGENTS.md`（生产单文件 ≤ 1000 行、测试 ≤ 1500 行、生产零 `unwrap()`/`expect()`、模型提示词与 UI 全英文、数据库 `SCHEMA_VERSION` 不变量）

---

## 一、问题总览（按 P0–P3 排序）

| 编号 | 级别 | 模块 | 关键点 | 状态 |
|---|---|---|---|---|
| **P0-1** | **P0** | Daemon / Hybrid | Daemon 模式下外部 Agent 权限审批（`PermissionAsked`）与交互提问（`ElicitationAsked`）无法透传到 TUI，导致死锁挂死 | 已修复 |
| **P0-2** | **P0** | Daemon / Hybrid | Daemon 模式下父轮次结束后过早移除虚拟窗格与 `session_panes`，导致后台 `external`/`subagent` 自动唤醒与 SSE 同步失效 | 已修复 |
| **P1-1** | **P1** | Daemon | 非活动工作区的虚拟窗格在轮次结束后未回收（`active_tab_mut().remove_pane` 仅查默认工作区），导致窗格泄漏 | 已修复 |
| **P1-2** | **P1** | Daemon | 仅带附件、空文本的 `StartTurnRequest` 在 `update::try_send` 因 `draft.is_empty()` 提交必败 | 已修复 |
| **P1-3** | **P1** | Daemon / Hybrid | `handle_load_external_agents` 与 Daemon 生命周期双向竞态（断线/未就绪时客户端误中断运行中 external；Daemon 崩溃重启后残留 `running`/`idle` 永不恢复） | 已修复 |
| **P1-4** | **P1** | Daemon / Hybrid | `ExternalAgentUpdated` 广播覆盖不全（遗漏 `ProcessExited` 与同步 `HybridOp`：`send`/`interrupt`/`close`），且 `last_transcript_flush` 只插不删存在内存泄漏 | 已修复 |
| **P1-5** | **P1** | Hybrid | `lifecycle::interrupt` 未清空 `queued_messages`；运行中轮次失败时未清理/反馈已入队的 `queued_messages` | 已修复 |
| **P1-6** | **P1** | Feature 文档 | `design.md` 与 `task.md` 严重滞后于代码（遗漏 `5de7c840`/`e96e9970`/`6b1079ab`/`530734c2`，且误勾选未改动的 `src/chat/prompt.rs` 与 `src/db/service/chat_load.rs`） | 已修复 |
| **P2-1** | **P2** | Hybrid | `wait.rs` 中 `tokio::select!` 可反驳模式在广播关闭时可能忙等空转、`Lagged` 丢失失败唤醒；`settle.rs` 在 DB 写入成功前过早标记 `wait_result_delivered = true` | 已修复 |
| **P2-2** | **P2** | UI 工具渲染 | MCP / Resource 工具在 `InputStreaming`（`detail: None`）阶段未纳入 `suppresses_raw_json_fallback`，短暂暴露裸 JSON | 已修复 |
| **P2-3** | **P2** | UI 工具渲染 | `ask` 卡片在 `detail: None` 且失败/中断时不展示 `call.error`（与 `plan.rs` 不一致） | 已修复 |
| **P2-4** | **P2** | 结构 / 测试 / 文档 | `src/event/chat/hybrid/stream.rs` 已达 997 行（距 1000 行上限仅 3 行）；缺少附件透传、节流落库/SSE 广播等单元测试；`verification.md` 元数据过期 | 已修复 |
| **P3-1** | **P3** | UI 工具渲染 | `tool.rs` 的 `has_expandable_content_with_group` 与 `card_regions_with_group` 未对 `detail: None` 的 `update_plan`/`ask` 早退拦截 | 已修复 |
| **P3-2** | **P3** | 文档 / 低风险边界 | `design.md`/`task.md` 少量符号路径微差（`seed_known_path`、`daemon_sync.rs`、`file_summary.rs`）；记录写守卫低风险边界 | 已修复 |

---

## 二、逐项根因分析与修复方案

### P0-1：Daemon 模式下外部 Agent 权限审批与交互提问必然死锁
- **关键点**：`src/daemon/coordinator/engine.rs:666-710`、`src/event/chat/hybrid/permission.rs:113-209`、`src/event/chat/hybrid/elicitation.rs`、`src/event/daemon.rs:77-81`
- **错误原因**：
  - 在 Daemon 无头引擎中，`AcpEvent::PermissionAsked` 经 `AppEvent::HybridAcp(StreamEvent)` 进入 `permission::handle_permission_asked`，在 `WorkspaceWrite` 模式下将 `ApprovalState` 推入无头虚拟窗格的 `pane.lx.approvals`，回执留在 `streams.hybrid.approvals`，**从未通过 `coordinator.raise_attention(...)` 广播到 TUI**；
  - `AcpEvent::ElicitationAsked` 同理留在无头窗格；
  - 并且 `DaemonBridge::pump_effects`（`src/event/daemon.rs:77-81`）未转发 `Effect::AnswerExternalApproval`。
- **修复方案**：
  - 在 Daemon 引擎处理 `AppEvent::HybridAcp(HybridAcpEvent::StreamEvent { event: AcpEvent::PermissionAsked { .. }, .. })` 时，直接截获并按 `sandbox_allow_all` / `SandboxMode` / `session_allowed_kinds` 裁决；若需要用户审批，则经 `coordinator.raise_attention(&parent_session, call_id, AttentionPrompt::SandboxApproval { .. })` 广播给所有已连接客户端，收到 `AttentionReply::SandboxApproval` 后在后台任务中直接回传 `AcpPermissionDecision`（若 `allow_session` 则记入会话白名单）；若无活跃会话或无客户端可应答则返回 `Cancelled`/`Denied` 而非永久挂死。
  - 对 `AcpEvent::ElicitationAsked` 在 Daemon 无头引擎中同样优先经 `coordinator.raise_attention` 桥接（Form 单问/简单字段转 `AttentionPrompt::AskUser`，不可表示的复杂表单或无客户端时立即 `Decline`/`Cancel` 并写入 transcript Notice，杜绝挂死）。

### P0-2：Daemon 模式下父轮次结束后过早移除虚拟窗格与 `session_panes`，导致自动唤醒与 SSE 同步失效
- **关键点**：`src/daemon/coordinator/engine.rs:473-476, 879-947`、`src/event/chat/hybrid/settle.rs:32-48`
- **错误原因**：
  - 父轮次完成（`ChatNetEvent::Finished`）时，若 `key.pane != root_pane`，直接执行 `state.active_tab_mut().remove_pane(key.pane)` 与 `session_panes.remove(&key.session)`；
  - 当该会话仍有运行中的 `external` 或 `subagent` 时，后台任务完成后调用 `drain_external_reports` / `drain_subagent_reports` 会因窗格已删除导致 `parent_idle == false`，无法唤醒父会话；即使窗格仍在，`session_panes` 已丢失映射导致 `mirror_background_started_runs` 跳过 `begin_run`，TUI 收不到唤醒轮次 SSE。
- **修复方案**：
  - 抽取辅助函数 `has_active_background_work(streams, session_id)`（检查该会话是否仍有 `Running` 的 `external`、`pending_spawns`/`pending_resumes`、`undelivered_terminal_runs`，或归属该根会话的 `subagents`）；
  - 父轮次结算时仅当 `!has_active_background_work(streams, &key.session)` 才回收虚拟窗格与 `session_panes`；
  - 在 `mirror_background_started_runs` 之后，对已空闲且不再有后台任务的非 `root_pane` 会话统一延迟回收（配合 P1-1 的跨工作区回收函数）。

### P1-1：非活动工作区的虚拟窗格在轮次结束后未回收（内存/窗格泄漏）
- **关键点**：`src/daemon/coordinator/engine.rs:341-383, 473-476`
- **错误原因**：`allocate_virtual_pane` 按 `req.env.workspace` 在 `state.workspaces[ws_idx]` 创建虚拟窗格，但回收时调用 `state.active_tab_mut().remove_pane(key.pane)`，仅搜索当前活动工作区，非主工作区的虚拟窗格永远泄漏。
- **修复方案**：新增 `remove_virtual_pane(state, pane)`，遍历 `state.workspaces` 定位包含 `pane` 的 tab 并移除（若该 workspace 仅剩这一个窗格则不删空或仅保留其根窗格，避免空布局），同时同步清理 `session_panes`。

### P1-2：Daemon 模式仅带附件、空文本的 `StartTurnRequest` 提交必败
- **关键点**：`src/daemon/coordinator/engine.rs:203, 247-267`、`src/app/update/chat/mod.rs:312`
- **错误原因**：`handle_start_turn` 在第 203 行允许 `req.prompt.trim().is_empty() && !req.attachments.is_empty()`，但第 247 行只设置了 `target.lx.input = req.prompt.clone()`，未向 `target.lx.attachments` 注入待发送附件，导致 `update::try_send` 检查 `draft.is_empty() && attachments.is_empty()` 时返回 `false`。
- **修复方案**：当 `req.prompt.trim().is_empty() && !req.attachments.is_empty()` 时，在调用 `update::try_send` 前或通过专用入口处理附件感知发送（最小方案：在 `engine.rs` 中将 `req.attachments` 先同步成占位或提供 `update::try_send_with_attachments(state, pane, req.attachments)`，避免二次遍历替换 `state.effects` 且天然支持纯附件轮次）。

### P1-3：`handle_load_external_agents` 与 Daemon 生命周期双向状态竞态
- **关键点**：`src/event/chat/hybrid/stream.rs:469-511`、`src/daemon/coordinator/engine.rs:81-84`、`src/db/chat/hybrid/mod.rs`
- **错误原因**：
  1. TUI 侧只要启用了 Daemon 桥接（即配置了 Daemon 客户端而非纯本地无盘模式），在 SSE 尚未 `Connected` 或短暂 `Disconnected` 重连期间，`state.daemon.connected` 暂时为 `false`，此时触发 `LoadExternalAgents` 会误执行 `recover_stale_external_runs`，把 Daemon 正在运行的 `external` 误判为 `interrupted`；
  2. 反之，Daemon 进程自身重启时（`engine.rs:81-84`），只调用了 `chat::rewind::recover_startup` 与 `chat::btw::recover_startup`，从未恢复上次 Daemon 崩溃残留的 `agent_external_run`（`running`/`idle`），导致崩溃残留永久卡在 `running`。
- **修复方案**：
  1. 在 `Database` 新增 `recover_all_stale_external_runs(&self)`（或复用按全库/全工作区扫描，将所有 `running -> interrupted`、`idle -> completed`），在 Daemon 引擎启动阶段（`engine.rs:81-84`，此时 Daemon 内存 `streams.hybrid.runs` 必然为空）调用一次；
  2. 客户端 `AppState.daemon` 新增 `enabled: bool`（只要 `DaemonBridge::start` 成功连上/启用 Daemon 客户端即置为 `true`），`handle_load_external_agents` 使用 `state.daemon.enabled || state.daemon.connected` 判定由 Daemon 独占管理，彻底消除启动初期与 SSE 重连窗口的误恢复。

### P1-4：`ExternalAgentUpdated` 广播覆盖不全 + `last_transcript_flush` 内存泄漏
- **关键点**：`src/daemon/coordinator/engine.rs:567-599, 666-706`、`src/event/chat/hybrid/mod.rs:275`、`src/event/chat/hybrid/settle.rs:356-389`
- **错误原因**：
  - `AcpEvent::ProcessExited` 在 `handle_stream_event` 提前返回，未经过 `maybe_flush_live_transcript`，且 `engine.rs` 对 `StreamEvent` 设 `always_emit = false`，导致进程异常退出永不广播 `ExternalAgentUpdated`；
  - `AgentHostEvent::HybridOp` 同步执行的 `send`/`interrupt`/`close` 未广播 `ExternalAgentUpdated`；
  - `streams.hybrid.last_transcript_flush` 只插入不删除。
- **修复方案**：
  - `engine.rs` 对 `AcpEvent::ProcessExited` 设为 `always_emit = true`；
  - `AgentHostEvent::HybridOp` 分支在调用 `chat::handle_agent_host_event` 后，若操作涉及状态变更（`Spawn`/`Send`/`Interrupt`/`Close`/`Resume`），广播 `coordinator.emit_external_agent_updated(&key.session, agent_id)`；
  - 在 `finalize_removed_handle_at`、`handle_turn_finished`（进入 `Idle` 时）、`handle_cancel_external_agents` 与 `shutdown_all_for_exit` 中清理 `streams.hybrid.last_transcript_flush.remove(agent_id)` / `.clear()`。

### P1-5：`lifecycle::interrupt` 未清空 `queued_messages`，运行中轮次失败未反馈已入队消息
- **关键点**：`src/event/chat/hybrid/lifecycle.rs:316-343`、`src/event/chat/hybrid/stream.rs:408-426`
- **错误原因**：
  - `lifecycle::interrupt` 打断运行中外部代理并置 `Idle` 时未清空 `handle.queued_messages`，导致后续新 `send` 完成后意外触发打断前残留的旧队列消息；
  - `handle_turn_finished` 遇到 `Err(err)` 进入 `Failed` 终态时，若 `handle.queued_messages` 非空，队列内容被静默丢弃，未在 transcript 或错误摘要中说明。
- **修复方案**：
  - `lifecycle::interrupt` 中显式执行 `handle.queued_messages.clear()`；
  - `handle_turn_finished` 的 `Err(err)` 分支若 `!handle.queued_messages.is_empty()`，将丢弃条数记录进 `transcript` Notice 并清空队列，同时 `send(interrupt: true)` 在取消后标记明确的分界 Notice 避免混淆。

### P1-6：`design.md` 与 `task.md` 滞后于代码实现
- **关键点**：`docs/feature/lx-delegation-write-guard-plan-and-context-stats/design.md`、`task.md`
- **错误原因**：未同步记录 4 个重要提交（`5de7c840`、`e96e9970`、`6b1079ab`、`530734c2`）以及本次 Review 修复项，且误勾选了未改动的 `src/chat/prompt.rs` 与 `src/db/service/chat_load.rs`。
- **修复方案**：全面更新 `design.md` 与 `task.md`，补齐全部新增架构设计、数据流、协议字段与完成状态，修正虚假文件路径与方法名。

### P2-1：`wait.rs` 广播通道关闭/滞后健壮性与 `settle.rs` 交付状态提交顺序
- **关键点**：`src/event/chat/hybrid/wait.rs:220-231`、`src/event/chat/hybrid/settle.rs:84-91, 139-154`
- **错误原因**：
  - `tokio::select!` 中可反驳模式 `Ok(id) = rx.recv()` 在发送端关闭（`Err(Closed)`）时会持续立即就绪造成忙等，且 `Err(Lagged(_))` 会漏掉 `WaitMode::All` 提前失败唤醒；
  - `settle.rs` 在 `database.begin_report_batch_with_ids` 之前就移除了 `undelivered_terminal_runs` 并置 `wait_result_delivered = true`，DB 写入失败时汇报丢失。
- **修复方案**：
  - `wait.rs` 对 `failed_rx.recv()` 与 `user_stops.recv()` 显式匹配 `Ok` / `Err(Lagged(_))` / `Err(Closed)`，用布尔守卫 `if failed_open` / `if user_stops_open` 在 `Closed` 后关闭分支；`Lagged` 时直接触发 `WaitReady` 交由主循环重检状态；
  - `settle.rs` 仅在 `database.begin_report_batch_with_ids` 返回 `Ok(committed)` 之后再移除 `undelivered_terminal_runs` 并标记 `wait_result_delivered = true`。

### P2-2：MCP / Resource 工具在 `InputStreaming` 阶段暴露裸 JSON
- **关键点**：`src/ui/main_content/lx/history/tool/file_summary.rs:444-450`
- **错误原因**：`suppresses_raw_json_fallback` 未包含 `crate::mcp::is_mcp_or_resource_tool(name)`。
- **修复方案**：在 `suppresses_raw_json_fallback` 中补充 `|| crate::mcp::is_mcp_or_resource_tool(name)` 并补单测。

### P2-3：`ask` 卡片在 `detail: None` 且失败/中断时不展示 `call.error`
- **关键点**：`src/ui/main_content/lx/history/tool/ask.rs:68-79, 112-130`
- **错误原因**：`ask::rows` / `ask::draw` 在 `detail` 非 `ToolDetailView::Ask` 时未像 `plan.rs` 一样渲染 `call.error` 兜底行。
- **修复方案**：在 `ask.rs` 中补充与 `plan.rs` 一致的 `fallback_error_nodes(call)`，并在失败/中断时渲染单行错误原因，同时补单测。

### P2-4：`stream.rs` 接近 1000 行上限、关键路径测试缺口与 `verification.md` 元数据过期
- **关键点**：`src/event/chat/hybrid/stream.rs`（997 行）、`src/daemon/coordinator/engine/tests.rs`、`src/event/chat/hybrid/tests/external_verify.rs`、`verification.md`
- **修复方案**：
  - 从 `src/event/chat/hybrid/stream.rs` 拆出独立子模块（例如 `src/event/chat/hybrid/sync.rs` 承载 `handle_load_external_agents`、`handle_cancel_external_agents` 等会话同步与清理函数），将 `stream.rs` 降至 ~650 行；
  - 补齐单元测试：Daemon 权限审批桥接、后台 `external` 存活时父窗格保活与跨工作区回收、空文本+附件 `StartTurnRequest`、启动恢复 `recover_all_stale_external_runs`、`maybe_flush_live_transcript` 节流与清理、`lifecycle::interrupt` 清空队列、`ask` 错误兜底、MCP 屏蔽裸 JSON；
  - 同步更新 `verification.md` 提交清单与验证记录。

### P3-1：`tool.rs` 点击面/可展开判定对 `detail: None` 的 `update_plan`/`ask` 早退拦截
- **关键点**：`src/ui/main_content/lx/history/tool.rs:585-586, 819-820`
- **修复方案**：在 `has_expandable_content_with_group` 与 `card_regions_with_group` 同步匹配 `None if call.name == "update_plan" || call.name == crate::chat::tools::ask::ASK_TOOL` 返回 `false` / `Vec::new()`。

### P3-2：文档微差与写守卫低风险边界记录
- **修复方案**：
  - 同步修正 `design.md` 中 `ReadRegistry::seed_known_path`、`file_summary.rs` 描述与 `task.md` 测试文件路径 `daemon_sync.rs`；
  - 写守卫 3 个低风险边界（`seed_known_paths_from_history` 跨 `change_directory`、`write` 对外部清空为 0 字节文件放行、`looks_like_read_line_selector` 对新建 `name:digits` 文件的拦截）属于设计权衡内的预期行为，在 `design.md` 中显式注明即可，无需增加过度复杂性。

---

## 三、修复执行追踪

> 已按 `P0 -> P1 -> P2 -> P3` 顺序完成全部 14 项修复并通过验证：
> - **定向单测**（`daemon::coordinator::engine::tests` + `external_verify` + `wait` + `ask::tests` + `plan::tests` + `daemon_sync`）：**43 / 43 passed**（`16.86s`）
> - **独立 E2E 集成测试**（`lx_delegation_write_guard_plan_and_context_stats_verify`）：**5 / 5 passed**（`0.09s`）
> - **静态检查**：`cargo fmt` + `cargo clippy --all-targets -- -D warnings` **0 errors**，代码 **0 warnings**
> - **行数红线**：所有改动与拆分生产文件均 ≤ 1000 行（`mod.rs` 966、`daemon.rs` 922、`engine.rs` 988、`hybrid_attention.rs` 295、`pane_lifecycle.rs` 92、`stream.rs` 586、`sync.rs` 446）
> - **二进制构建**：`./target/debug/lx` 与 `./target/debug/lxc` 重建成功（0 errors）
