# 任务执行清单：`lx` 委派等待对齐、写前智能识别、`plan`/工具流式渲染与上下文统计修复

> 状态：**已完成 Phase 1–6 全部实现、Review 修复与验证，并已合并至 `dev`**
> 关联设计文档：[design.md](design.md)
> 纪律：
> - 生产代码单文件严格 ≤ 1000 行（特别盯紧 `event/chat/mod.rs` 970 行、`hybrid/stream.rs` 930 行、`hybrid/mod.rs` 930 行、`history/tool.rs` 936 行、`update/chat/mod.rs` 966 行）；
> - 测试严格跟随被测模块目录拆分，单测试文件建议 ≤ 1000 行、上限 ≤ 1500 行；
> - 生产代码禁止 `unwrap()` / `expect()`；错误使用 `Result` 与 `?` 传播；
> - 模型提示词、工具描述、报错与 TUI 用户可见文案**一律全英文**；
> - 不修改数据库 `SCHEMA_VERSION`；
> - 渲染层 `ui/` 严格只读 `app::state`，不做状态修改或 IO。

---

## Phase 1：需求四 —— 修复 `lx` 上下文统计第一轮 QA 不显示与自动更新缺失

### 1.1 Daemon 协议与协调器实时同步上下文用量
- [x] 修改 `src/daemon/protocol.rs`：
  - `LiveTurnSnapshot` 新增 `#[serde(default)] pub context_tokens: Option<u64>`；
  - `DaemonEvent` 新增 `ContextUsageUpdated { session_id: String, generation: u64, context_tokens: u64 }`。
- [x] 修改 `src/daemon/coordinator.rs`：
  - 新增 `SessionCoordinator::emit_context_usage(&self, session_id: &str, generation: u64, context_tokens: u64)`：更新内存中 `LiveRun.snapshot.context_tokens`（仅在值变化时去重），并广播 `DaemonEvent::ContextUsageUpdated`。
- [x] 修改 `src/daemon/coordinator/engine.rs`：
  - `mirror_deltas_after_state_update` 在匹配 `ChatDelta::Usage(usage)` 时读取 `pane.lx.chat.context_tokens`，调用 `coordinator.emit_context_usage(&key.session, key.generation, ctx_tokens)`；
  - `handle_engine_event` 中补充对后台唤醒回合（从 `Idle` 转为 `Streaming`）的 `coordinator.begin_run(...)` 镜像保护。

### 1.2 App 层结算重算与状态栏降级展示
- [x] 修改 `src/app/update/chat/daemon.rs`：
  - `attach_live_turn_snapshot` 恢复 `live.context_tokens` 到 `target.lx.chat.context_tokens`；
  - `apply_daemon_envelope` 处理 `DaemonEvent::ContextUsageUpdated`：向绑定该 `session_id` 的所有窗格写入 `target.lx.chat.context_tokens = Some(context_tokens)`，标脏布局并调用 `super::refresh_lx_status(state, pane)`；
  - `DaemonEvent::SessionExecutionSettled` 在写入 `msg.input_tokens` / `msg.output_tokens` 后、调用 `refresh_lx_status` 前，显式调用 `target.lx.chat.recompute_context_tokens(&target.lx.compact)`。
- [x] 修改 `src/app/update/chat/mod.rs`：
  - `on_stream_finished` 设置 `target.lx.chat.context_tokens = Some(context)` 后立即调用 `refresh_lx_status(state, key.pane)`（不拖延到 `on_finish_ack`）。
- [x] 修改 `src/ui/main_content/lx/status.rs`：
  - `context_text` 在 `input_tokens > 0` 且 `context_limit` 为 `None` 或 `Some(0)` 时降级返回 `Some(text::token_count_precise(used))`（无 `(%)`）。

### 1.3 Phase 1 单元测试与验证
- [x] 更新 `src/ui/main_content/lx/status/tests.rs`：`context_without_usage_is_hidden_entirely` 区分「无用量隐藏」与「有 `input_tokens` 但无 `context_limit` 时展示精确 token 数」。
- [x] 新增回归测试（`src/app/update/chat/tests/daemon_sync.rs` 与 `src/daemon/` 相关测试）：
  - 首轮 QA 在 Daemon 模式下收到 `ContextUsageUpdated` 后状态栏立即显示 `input_tokens` 与百分比，且多步工具循环期间按最新步骤刷新；
  - `SessionExecutionSettled` 即使随后 `LoadChatSession` 因 `is_busy()` 被跳过，仍正确保留并展示上下文统计；
  - 进程内 `on_stream_finished` 立即刷新 `status.input_tokens`。
- [x] 运行定向验证：`cargo test --lib -- ui::main_content::lx::status app::update::chat::tests daemon`

---

## Phase 2：需求三 —— `plan`、`ask` 与流式工具等待态展示及屏蔽裸 JSON

### 2.1 `update_plan` 与 `ask` 等待态直连渲染
- [x] 修改 `src/ui/main_content/lx/history/tool.rs`：
  - `rows_with_group` 与 `draw_animated` 在 `call.detail` 为 `None` 时新增分派：
    - `None if call.name == "update_plan"` → `plan::rows` / `plan::draw`；
    - `None if call.name == crate::chat::tools::ask::ASK_TOOL` → `ask::rows` / `ask::draw`。
- [x] 修改 `src/ui/main_content/lx/history/tool/plan.rs`：
  - `status_of` 对 `ToolStatus::InputStreaming | Pending | Running` 返回 `Some(text::tool_status_label(call.status).to_string())`；
  - `rows` / `draw` / `draw_body` 当 `detail` 尚未结算（无 `ToolDetailView::Plan`）时：运行/流式态仅渲染标题行（0 个树体节点，不渲染裸 JSON）；失败/中断态渲染单行 `call.error`。
- [x] 修改 `src/ui/main_content/lx/history/tool/group.rs`：
  - `update_plan` 快照合并组中若最后一条处于 `InputStreaming | Pending | Running`，组头展示 `■ Plan · N updates · <status>`，组体走 `plan::draw_body` 不回落 `file_summary` 露裸 JSON。

### 2.2 全工具 `InputStreaming` 裸 JSON 屏蔽
- [x] 修改 `src/ui/main_content/lx/history/tool/file_summary.rs`：
  - `other_param_nodes` 对 `update_plan`、`ask`、`web_search`、`hybrid_agent` 及 `SUBAGENT_TOOL_NAMES` 禁用 `compact_arguments_fallback`，在 `InputStreaming` 期间改为返回 `fallback_node(call)`（或空体配标题等待态），彻底消除半截裸 JSON 闪烁。
- [x] 核查 `src/ui/main_content/lx/history/tool/header.rs` 与 `verb` 映射，确保无 `detail` 的 `InputStreaming` 阶段动词展示准确（如 `Web search`、`Spawn agent`、`Hybrid agent`）。
- [x] 同步更新 `docs/standards/lx-message-block-display.md`（§5.7、§5.8）。

### 2.3 Phase 2 单元测试与验证
- [x] 补充单元测试（`src/ui/main_content/lx/history/tool/plan.rs` / `ask.rs` / `tests/tool_grouping.rs`）：
  - `update_plan` 在 `InputStreaming` / `Pending` / `Running` 带完整或半截 JSON 时，渲染输出包含状态提醒且**绝不包含** `{` / `"plan"` / `"step"` 裸 JSON；结算后正常渲染 `[x]`/`[>]`/`[ ]` 步骤树；
  - `update_plan` 快照组更新到运行中条目时不露裸 JSON；
  - `ask` 在 `InputStreaming` / `Running` 且 `detail: None` 时显示 `■ Ask · waiting for you` 且不露 `"questions"` 裸 JSON；
  - `web_search` / `spawn_agent` / `hybrid_agent` 在 `InputStreaming` 且 `detail: None` 时不露半截 JSON。
- [x] 运行定向验证：`cargo test --lib -- ui::main_content::lx::history`

---

## Phase 3：需求二 —— 智能识别代替「写前必读」死设置（A2）

### 3.1 `ReadRegistry` 分层校验与已知来源追踪
- [x] 修改 `src/chat/tools/read_version.rs`：
  - `ReadRegistry` 增加 `known_paths: Mutex<HashSet<String>>`；
  - 新增 `mark_known(&self, canonical_key: &str)`、`is_known(&self, canonical_key: &str) -> bool`、`seed_known_path(&self, cwd: &Path, raw_or_abs: &str)`；
  - 新增 `require_read_version_if_tracked(registry, key, display_path, current) -> Result<Option<String>, ToolFailure>`（未登记则放行；已登记则严查磁盘 hash 防外部篡改）；
  - 新增 `require_write_eligibility(registry, key, display_path, current) -> Result<Option<String>, ToolFailure>`（新建或 0 字节空文件放行；已读登记走 CAS 校验；`is_known` 放行；完全未接触过的非空已有文件报 `StaleRead` 提示先 `read` 或用 `edit`）。

### 3.2 `edit` / `apply_patch` / `write` 接入与选择器防护
- [x] 修改 `src/chat/tools/edit/replace.rs` 与 `src/chat/tools/edit.rs`：
  - 将无记录即报错的 `require_read_version` 替换为 `require_read_version_if_tracked`（仍尊重显式传入的 `read_version` / `read_versions`）；
  - 保持新建 `*** Add File` 走 `require_missing`，已读文件的外部篡改仍严格拦停；成功写盘后继续调用 `refresh_from_disk`。
- [x] 修改 `src/chat/tools/write.rs`：
  - 将 `require_read_version` 替换为 `require_write_eligibility`；
  - 新增 mis-dispatched read 选择器防护（目标不存在且末尾形如 `:<num>` / `:<start>-<end>` 时拒绝创建带冒号废文件，返回英文错误提示改用 `read`）；
  - 成功写入后调用 `refresh_from_disk` 同步更新 `ReadRegistry` 与 `known_paths`。
- [x] 修改 `src/chat/tools/mod.rs`：按需重导出新辅助函数。

### 3.3 智能来源注入（`search`、`@` 附件、`/resume` 历史）与提示词更新
- [x] 修改 `src/chat/tools/search.rs`：搜索命中文件时对有效 `ctx.reads` 调用 `mark_known`。
- [x] 修改 `src/event/chat/stream_start.rs`（`seed_known_paths_from_history`）：
  - 会话启动/加载时将消息历史中 `@` 文件附件（`attachments`）与已完成 `read` / `edit` / `apply_patch` / `write` / `search` 涉及的路径种子注入 `read_registry(&session_id)`。
- [x] 修改 `src/chat/tools/schema.rs`：同步更新英文工具描述，消除「所有已有文件必须先 `read`」的过时硬性表述。

### 3.4 Phase 3 单元测试与验证
- [x] 扩充 `src/chat/tools/read_version/tests.rs`、`src/chat/tools/edit/replace/tests.rs` 与 `src/chat/tools/tests/`：
  - 未读文件执行 `edit`（replace）与 `apply_patch`（update/delete）直接成功；
  - 已读文件被外部改盘后，`edit` / `apply_patch` / `write` 依然严格拦截并报 `StaleRead`；
  - `write` 对：0 字节空文件、已 `@` 附件文件、`search` 命中文件、`/resume` 历史读写文件均放行；对完全未接触过的非空已存在文件仍拦截；
  - `write` 传入 `foo.rs:10-20` 不存在的路径时被选择器防护拦截。
- [x] 运行定向验证：`cargo test --lib -- chat::tools::read_version chat::tools::edit chat::tools::write chat::tools::search`

---

## Phase 4：需求一 —— `external`（`hybrid_agent`）对齐 `subagent` 委派与等待逻辑

### 4.1 `drain_external_reports` 自动唤醒实现
- [x] 新建 `src/event/chat/hybrid/settle.rs`（控制约 240 行）：
  - 实现 `drain_external_reports(state, streams, persistence, pane) -> bool`：
    - 检查 `!main_stopped`、`parent_idle`（`Idle`、空队列、无运行中 shell、无 `pending_actions`/`pending_steers`）、无活跃 `PendingExternalWait`监听目标；
    - 收集 `streams.hybrid.runs` 中 `wait_result_delivered == false` 且非 `Running` 的完成句柄 + `streams.hybrid.undelivered_terminal_runs` 中的失败/终态句柄（排除 `user_stopped`）；
    - 先标记 `wait_result_delivered = true` 并移出 `undelivered_terminal_runs`，再组装 `<external_agent_report>` 与跨 `subagents`+`hybrid.runs` 的 `Background agents still running:` 清单；
    - 通过 `database.begin_turn` + `update::on_turn_committed` 发起自动续轮；
  - 实现 `collect_running_external_siblings` 供 `subagent/settle.rs` 共用。
- [x] 修改 `src/event/chat/hybrid/mod.rs`、`src/event/chat/hybrid/stream.rs`、`src/event/chat/subagent/mod.rs`、`src/event/chat/subagent/settle.rs`：
  - `handle_turn_finished` 结束后调用 `super::settle::drain_external_reports`；
  - `Effect::DrainSubagentReports` 调度入口联动调用 `drain_external_reports`；
  - `subagent/settle.rs` 组装 `still_running` 时同步附带运行中外部代理；
  - 确认 `load_chat_session_into_pane` / `handle_load_external_agents` 重开历史严格静默。

### 4.2 `hybrid::wait` 对齐与提示词/Schema 更新
- [x] 修改 `src/event/chat/hybrid/wait.rs`：
  - `WaitMode::All` 启动前与等待循环中检测到任一目标进入 `Failed` 终态时立即提前唤醒并返回各目标实时状态；
  - 接入 `streams.subscribe_user_stop()`，用户主动停止的目标立即移出 `active` 并按 `WaitMode` 结算；
  - 保留 `sleep_with_pause` 暂停倒计时机制。
- [x] 修改 `src/chat/hybrid/outcome.rs`、`src/chat/hybrid/schema.rs`、`src/chat/hybrid/parse.rs`：
  - 更新 `Spawned`/`InputSent` 输出提示、tool description（全英文），引导主 Agent 派发外部代理后可暂停等待自动唤醒，仅强同步时才用 `wait`，并新增 `send.interrupt` 参数。

### 4.3 Phase 4 单元测试与验证
- [x] 新增/补充测试（`src/event/chat/hybrid/tests/` 或既有测试模块）：
  - 外部代理完成或失败且父会话空闲时自动唤醒主 Agent 并标记 `wait_result_delivered = true`（重复 drain 不重复投递）；
  - 当正在执行 `hybrid_agent(action="wait")` 时不会抢先触发自动唤醒；
  - 重开历史会话加载 `external_runs` 保持严格静默，不触发自动唤醒；
  - `hybrid::wait` 在 `WaitMode::All` 下遇到单目标失败立即提前唤醒；用户停止目标立即结束等待；`waiting_interaction` 期间继续冻结超时。
- [x] 运行定向验证：`cargo test --lib -- event::chat::hybrid event::chat::subagent chat::hybrid`

---

## Phase 5：全量规范自检与定向/全量验证

- [x] 核查所有新增与改动生产文件行数（`wc -l`），确保全部严格 **≤ 1000 行**，测试文件拆分合理（≤ 1500 行）。
- [x] 检索新增/修改生产代码，确认零 `unwrap()` / `expect()`，模型提示词与 TUI 文案 100% 全英文，零数据库 `SCHEMA_VERSION` 变更。
- [x] 按影响范围及最终提交门槛执行验证：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`（优先受影响模块定向测试，确认无回退后再跑全量）
- [x] 回填本目录 `design.md` / `task.md` 完成状态并给出用户 `cargo run` 手动验证要点。

---

## Phase 6：后续特性增强与 Code Review（`review.md` P0–P3）全量修复

### 6.1 Daemon 附件透传、多工作区隔离与虚拟窗格保活回收
- [x] `StartTurnRequest.attachments` 透传与 `try_send_with_prebuilt_attachments`（支持空文本 + 非空附件直接走 Daemon，消除进程分裂）；
- [x] `allocate_virtual_pane` 按 `req.env.workspace` 分配独立 `Workspace`；新增 `src/daemon/coordinator/engine/pane_lifecycle.rs`，后台存在活跃 `subagent`/`external` 时保活虚拟窗格与 `session_panes`，彻底空闲后跨工作区回收。

### 6.2 `external` 运行中提示词注入、Daemon 交互桥接与实时流式同步
- [x] `hybrid_agent(action="send")` 支持 `interrupt: false` FIFO 排队续跑与 `interrupt: true` 打断改向；`lifecycle::interrupt` 清空 `queued_messages`；失败轮次写入队列丢弃提示；
- [x] 新增 `src/daemon/coordinator/engine/hybrid_attention.rs`，桥接 Daemon 无头模式下 `PermissionAsked`/`ElicitationAsked` 审批与提问，杜绝死锁；
- [x] `settle::maybe_flush_live_transcript` 400ms 节流落库 + `DaemonEvent::ExternalAgentUpdated` 覆盖全生命周期（含 `ProcessExited` 与变更型 `HybridAgent` 操作）+ `last_transcript_flush` 回收；
- [x] 拆分 `src/event/chat/hybrid/sync.rs` 将 `stream.rs` 降至 583 行；客户端以 `state.daemon.enabled || state.daemon.connected` 防误恢复，Daemon 启动调 `Database::recover_all_stale_external_runs`；
- [x] `wait.rs` 处理广播 `Lagged`/`Closed` 防空转；`settle.rs` 仅在 DB 批次提交成功后标记 `wait_result_delivered = true`。

### 6.3 UI 富卡片与文档收口
- [x] `file_summary.rs::suppresses_raw_json_fallback` 纳入 MCP/Resource 工具；`ask.rs` 补齐 `detail: None` 失败错误行；`tool.rs` 对无 `detail` 的 `update_plan`/`ask` 点击面早退；
- [x] 编写 `review.md` 并同步更新 `design.md`、`task.md`、`verification.md`。
