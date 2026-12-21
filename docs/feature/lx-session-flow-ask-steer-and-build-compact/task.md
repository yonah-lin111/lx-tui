# `lx` 会话执行链路修复、`ask` 限额与面板重构、Steer `Esc` 撤销根治及 `Build Approval` 压缩执行任务拆解（Task List）

> **关联设计文档**：[`design.md`](./design.md) ｜ **代码审查报告**：[`review.md`](./review.md)
> **状态**：Phase 1–7 实施中（Phase 1–6 已交付，现依据 `review.md` 执行 Phase 7 缺陷修复与文档同步）

---

## Phase 1：会话执行链路缺陷修复（`sess-18f3249e87a2c500-0` 复盘）

- [x] **T1.1 子代理汇报唤醒父回合补齐 `begin_turn_scope`（P0）**
  - **涉及文件**：`src/db/chat/subagent/report.rs`、`src/db/chat/subagent/tests.rs`（或 `src/db/chat/rewind/tests.rs`）
  - **实现要点**：
    - 在 `Database::begin_report_batch_with_ids` 插入完 `user_message_id` / `assistant_message_id` 后调用 `super::super::rewind::begin_turn_scope(&transaction, session_id, &user_message_id, now)?;`。
    - 确认 `begin_report_batch` 经由 `begin_report_batch_with_ids` 自动覆盖。
  - **验收与测试**：
    - 新增复现测试：`report_batch_turn_creates_capturing_scope_and_allows_file_mutations`，验证子代理汇报唤醒的父回合可正常 `prepare_mutations` / `commit_mutations`（不再报 `DbError::RewindUnavailable`），且 `finish` 后 `agent_turn_file_scope.state` 封口为 `'complete'`。

- [x] **T1.2 Steer 切段封口 assistant 消息持久化 Usage 与 TurnStats（P1a）**
  - **涉及文件**：`src/db/chat/steer.rs`、`src/db/service/chat.rs`、`src/event/chat/steer.rs`、`src/event/chat/mod.rs`、`src/db/chat/tests/steer.rs`
  - **实现要点**：
    - 定义 `SteerSealStats { usage, turn_stats }`，更新 `begin_steer_turn` 与 `begin_steer_report_turn` 在封口旧 streaming assistant 时同步写入 `input_tokens`、`output_tokens`、`cache_read_tokens`、`cache_write_tokens`、`turn_output_tokens`、`decode_ms`、`turn_duration_ms`，并增量更新 `agent_session` 总用量。
    - `event::chat::steer::{deliver, deliver_child, deliver_background_report_steer}` 从当前活跃片段采集 usage 与计时并传入 DB，同时回写内存 `ChatMessageView`，切段后重置新段计时/单步累计槽。
  - **验收与测试**：
    - 新增测试：`begin_steer_turn_persists_sealed_assistant_usage_and_stats`，验证被 steer 切段的旧 assistant 消息落库后各 token/统计列非 `NULL` 且重载一致，后续 `finish` 不重复累加。

- [x] **T1.3 Turn 0 MCP 冷启动等待覆盖全部未结算启用 Server（P1b）**
  - **涉及文件**：`src/mcp/manager.rs`、`src/event/chat/mcp.rs`、`src/event/chat/stream_start.rs`、`src/event/chat/subagent/launch.rs`、`src/chat/agent_loop/context.rs`、`src/event/chat/mcp/tests.rs`
  - **实现要点**：
    - 在 `McpManager` 维护同步可读的已结算终态集合（`Failed`/`NeedsLogin`），新增 `has_unsettled_enabled_servers(project_root, servers, disabled) -> bool`。
    - 修改 `pending_wait_spec` 与 `snapshot_for_manager_with_wait`：不再因 `cached.servers()` 非空提前退出，而是仅当全部启用（非禁用）server 均已结算（Ready 或终态）时才跳过等待；仍严格遵守 `COLD_START_WAIT_BUDGET` 超时兜底。
    - 确认 `stream_start.rs` 与 `launch.rs` 在等待完成后以**幂等替换/去重**方式更新 `context` 的 MCP 工具与指令（`replace_mcp_snapshot`），避免已就绪 server 被重复注入。
  - **验收与测试**：
    - 新增测试：`pending_wait_spec_waits_when_one_server_ready_and_another_still_connecting` 与 `replace_mcp_snapshot_does_not_duplicate_ready_server_tools`。

- [x] **T1.4 并行子代理按 `spawn_message_id` 分批合并唤醒（P2）**
  - **涉及文件**：`src/event/chat/background_reports.rs`、`src/event/chat/subagent/settle.rs`、`src/event/chat/subagent/mod.rs`、`src/event/chat/mod.rs`、`src/event/chat/background_reports/tests.rs`（或同层外部测试文件）
  - **实现要点**：
    - 实现分批屏障函数 `has_ready_batch_for_idle_drain(state, streams, persistence, pane, session_id) -> bool`：
      - 若存在外部 ACP 汇报、后台 shell 汇报、任意 `monitor` 汇报、任意非 `completed` 终态汇报、任意无 `spawn_message_id` 或续跑（follow-up）汇报，立即返回 `true`；
      - 否则按待投 subagent 汇报各自的 `spawn_message_id` 分组，只要**至少存在一个批次**在 DB + 内存 `streams.subagents` 中已无同批次运行中的非 `monitor` 兄弟，即返回 `true`；
      - 若所有待投汇报所属批次均仍有 running 非 `monitor` 兄弟，暂缓唤醒（保留 DB 待投记录与 UI 任务面板状态）。
    - 在子代理完成、手动停止/关闭子代理、以及父会话从忙转闲的结算点统一接入该判据；唤醒时 `collect_pending` 一次性合并所有已就绪汇报（含其他未齐批次里已先完成的汇报）。
  - **验收与测试**：
    - 新增测试覆盖 4 个场景：
      1. 同批 3 个 `explorer` 依次完成：前 2 个完成不唤醒，第 3 个完成一次性合并 3 份汇报唤醒；
      2. 跨时段双批（`msg_A` 的 `{A1, A2}` + `msg_B` 的 `{B1, B2, B3}`）：`A1` 先完不醒，`B1..B3` 全完立即唤醒并捎带 `A1`（不等 `A2`），随后 `A2` 完成单独唤醒；
      3. 同批中某子代理 `failed`/`interrupted` 或 `monitor` 汇报：不等其他 running 兄弟，立即唤醒；
      4. 同批中最后未完成兄弟被手动关闭/停止：立即触发剩余已完成兄弟的唤醒，不丢唤醒。

---

## Phase 2：`ask` 工具字符上限调整

- [x] **T2.1 放宽 `ask` 校验常量并同步 Schema 与提示词**
  - **涉及文件**：`src/chat/tools/ask.rs`、`src/chat/tools/schema.rs`、`src/chat/prompt.rs`、`src/chat/tools/ask/tests.rs`、`src/chat/tools/schema/tests.rs`、`src/chat/prompt/tests.rs`
  - **实现要点**：
    - 更新 `src/chat/tools/ask.rs` 常量：
      - `MAX_ASK_QUESTIONS = 4`
      - `MAX_ASK_HEADER_CHARS = 40`
      - `MAX_ASK_QUESTION_CHARS = 2000`
      - `MAX_ASK_LABEL_CHARS = 160`
      - `MAX_ASK_DESC_CHARS = 800`
      - `MAX_ASK_PREVIEW_BYTES = 16 * 1024`
      - `MAX_ASK_PREVIEW_LINES = 80`
      - `MAX_ASK_PREVIEW_LINE_CHARS = 500`
      - `MAX_ASK_PREVIEW_TOTAL_BYTES = 64 * 1024`
    - 更新 `src/chat/tools/schema.rs` 与 `src/chat/prompt.rs`（全英文）：加入简洁软引导与新硬上限说明，确认 `prompt/tests.rs` 的 12KiB / 16KiB 与首段 2000 UTF-16 码元预算测试全绿。
  - **验收与测试**：
    - 更新 `src/chat/tools/ask/tests.rs` 与 `schema/tests.rs` 边界测试，新增复现用例（14 字符中文 `header`、260 字符中文 `description`、4 道题均应通过；超过新上限如 41 字符 `header` / 801 字符 `description` 仍正确报 `invalid_arguments`）。

---

## Phase 3：`ask` 底部交互面板布局重构（方案 B：紧凑单栏卡片流）

- [x] **T3.1 扩展 `AskState` 只读辅助与 `ui/text/agent.rs` 文案常量**
  - **涉及文件**：`src/app/state/lx/ask.rs`、`src/ui/text/agent.rs`、`src/tiling.rs`
  - **实现要点**：
    - `AskState` 新增只读方法 `is_question_answered(&self, index: usize) -> bool`（检查 `selected[index]` 非空或 `custom_on[index]` 且非空）。
    - `src/ui/text/agent.rs` 新增全英文常量：`ASK_TITLE`、`ASK_TITLE_REVIEW`、`ASK_PREVIEW_TITLE`、`ASK_TAB_DONE`、`ASK_TAB_TODO`，更新底栏键位提示常量（体现 `1-N` 快捷选择）。
    - 对齐 `src/tiling.rs::LX_ASK_EDITOR_INSET`（与方案 B 列表左缩进列宽同步，确保 `AskEditor` 折行宽度精确一致）。
  - **验收与测试**：
    - `src/app/state/lx/ask/tests.rs` 补充 `is_question_answered` 单选/多选/手写自定义答案/空白草稿用例。

- [x] **T3.2 重构 `AskLayout` 行模型、Tab 横向滑窗与焦点下挂预览布局**
  - **涉及文件**：`src/ui/main_content/lx/ask.rs`、`src/ui/main_content/lx/ask/render.rs`
  - **实现要点**：
    - **顶线**：`draw_rule` 改为内嵌标题与进度（`─ Ask · Q2/3 ──` / `─ Ask · Review ──` / 外部来源与排队计数 `1/N`），不再额外占用独立 `header` 行。
    - **Tab 行**：`place_tabs` / `draw_tabs` 展示 `✓`/`○` 状态标记与截断到 18 显示列的 `header`（加 `…`），总宽溢出时采用以激活 Tab 为中心的横向滑窗并显示 `‹`/`›` 溢出指示符。
    - **题干与留白**：Tab 与题干、题干与选项流之间插入呼吸空行（高度紧张时优雅回收）；题干改用 `style::strong()`、左缩进 2 列、最多 4 行。
    - **单栏选项卡片流**：
      - `RowKind::OptionLabel { index, line }` 支持 `option.label` 完整软折行（首行绘制 `❯ 1. (•) `，续行与首行正文同列对齐）；
      - `RowKind::OptionDesc { index, line }` 同列缩进对齐、`style::muted()` 完整折行；
      - 相邻选项间插 `RowKind::OptionGap`（1 空行）；
      - 仅当前高亮选项带非空 `preview` 时，在其最后一个描述行正下方生成 `PreviewTop` + `PreviewLine` + `PreviewBottom` 细框预览（复用 `diagram::render_preview_diagram`），彻底移除 `(no preview)` 占位行；
      - 预设选项与 `Other...` 之间插 `RowKind::OtherDivider`（`┄` 轻虚线）；
      - `Submit` 汇总页改为 `ReviewHeader` + `ReviewAnswer` + `ReviewGap` 结构化展示；
      - 主体与底栏间在高度充裕时绘制轻细分隔线 `─`（极矮窗格自动省略以保证至少 1 行可操作）。
    - **命中与滚动一致**：同步更新 `hit`、`ask_editor_cell_at`、`ask_editor_drag_cell_at` 与 `follow_scroll`（保证高亮项及其下挂预览优先滚入视口）。
  - **验收与测试**：
    - 更新并扩充 `src/ui/main_content/lx/ask/tests.rs`：覆盖长折行 `label`、40 字符 `header` Tab 截断与滑窗 `‹`/`›`、已答 `✓`/`○` 标记、焦点下挂带框 `Preview` 切换展开/收起、无 `(no preview)` 残留、`Other` 分隔线、点击命中与编辑器光标定位、极矮/极窄窗格不 panic。

- [x] **T3.3 同步更新 TUI 设计规范文档**
  - **涉及文件**：`docs/standards/tui-design-requirements.md`
  - **实现要点**：更新 L132 的 `ask` 底部面板布局规格说明，使其与方案 B 保持唯一真源一致。

---

## Phase 4：Steer `Esc` 撤销失效、回显被清与幽灵发送根治

- [x] **T4.1 修复 Daemon Headless Engine `daemon_steer_ids` 双重写入与 1:1 强不变量**
  - **涉及文件**：`src/daemon/coordinator/engine.rs`、`src/app/update/chat/steer.rs`、`src/event/chat/steer.rs`
  - **实现要点**：
    - `engine.rs:226-240` 处理 `SteerCommand::Push` 时改为 `resize(expected_len, None)` + 覆写 `last_mut()`，杜绝重复 `push`；加入 `debug_assert_eq!(daemon_steer_ids.len(), pending_steers.len())`。
    - `src/event/chat/steer.rs:315-318` 排空时同步提取被消费的 `consumed_steer_ids: Vec<String>` 并确保两向量等长。
    - `src/app/update/chat/steer.rs:373-392`（`discard_for_session_change`）补齐清空 `daemon_steer_ids` 与 `daemon_accepted_steers`；`recall_last` 在 `daemon.enabled` 且有 `steer_id` 时发出 `CancelDaemonSteer`。
  - **验收与测试**：
    - 在 `src/daemon/coordinator/engine/tests.rs` 新增真实端到端复现测试：`push_then_cancel_single_and_multiple_steers_in_headless_engine`，覆盖单条撤销、2 条以上队列撤销队尾与撤销前序项，验证 `Cancel` 返回 `true`、移除准确条目且不留残留。

- [x] **T4.2 `DaemonBridge` 按会话串行化 Steer HTTP 请求与本地未发消解**
  - **涉及文件**：`src/event/daemon.rs`
  - **实现要点**：
    - 在 `DaemonBridge` 为每个 `session_id` 建立有序 FIFO steer 发送通道（替代无序独立 `tokio::spawn`），严格按顺序执行 `SubmitDaemonSteer` 与 `CancelDaemonSteer`。
    - 若待发队列中同 `steer_id` 的 `Submit` 尚未发出即收到 `Cancel`，直接本地成对消解，零 HTTP 往返、零竞态 409。
  - **验收与测试**：
    - 新增单元测试验证快速 `Submit(id1) -> Cancel(id1)` 本地消解与 `Submit(id1)` 在途时 `Cancel(id1)` 严格排在其后执行。

- [x] **T4.3 消除 Engine 50ms 轮询窗口 & `TurnSegmentStarted` 按 `consumed_steer_ids` 精确扣减**
  - **涉及文件**：`src/daemon/coordinator.rs`、`src/daemon/coordinator/engine.rs`、`src/daemon/protocol.rs`、`src/app/update/chat/daemon.rs`
  - **实现要点**：
    - `SessionCoordinator` 投递 `SteerCommand` 时通过 `Arc<tokio::sync::Notify>` 立即唤醒 `run_engine_loop`；并在 `handle_engine_event` 响应 `AgentHostEvent::HasPendingSteers` / `SteerInputs` 之前先同步执行一次 `drain_steer_commands`。
    - `DaemonEvent::TurnSegmentStarted` 新增 `#[serde(default)] pub consumed_steer_ids: Vec<String>`；客户端处理 `TurnSegmentStarted` 优先按 `steer_id` 精确移除对应条目（保留兼容空列表回退计数）。
  - **验收与测试**：
    - 新增测试：`turn_segment_started_drains_exact_steer_id_without_dropping_later_steer` 与 `steer_cancel_before_step_boundary_prevents_delivery`。

---

## Phase 5：`Build Approval` 添加压缩上下文并按计划执行

- [x] **T5.1 领域模型、上下文百分比计算、动态选项排序与英文文案**
  - **涉及文件**：`src/chat/work_mode.rs`、`src/app/state/lx/chat/usage.rs`、`src/app/state/lx/work_mode.rs`、`src/app/state/lx.rs`、`src/ui/text/work_mode.rs`、`src/ui/main_content/lx/slash.rs`
  - **实现要点**：
    - `src/chat/work_mode.rs`：
      - `BuildReviewDecision` 新增 `CompactAndBuild`、`CompactAndBuildWithMessage { message: String }`；
      - 新增纯函数 `build_approved_execution_prompt(title, body, content_version, custom_message, compacted) -> String`（全英文，显式列出文档相对路径或嵌入审定提案全文）。
    - `src/app/state/lx/chat/usage.rs`：新增 `LxChat::context_used_percent(&self) -> Option<u8>`。
    - `src/app/state/lx/work_mode.rs`：
      - `BuildReviewOption.label` 改为 `String`；
      - `BuildReviewOptionKind` 新增 `CompactAndBuild`、`CompactAndBuildWithDraft`；
      - 新增 `BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT = 40`、`for_review_with_usage`、`for_review_with_draft_and_usage`：当 `used_percent >= Some(40)` 时压缩项排第 1（默认高亮），否则 `ApproveAndBuild` 排第 1、压缩项排第 2；标签按 `(XX% used)` 动态格式化；
      - 新增 `PendingBuildAfterCompact` 结构体并挂载到 `Lx`（会话重置时清空）。
    - `src/ui/text/work_mode.rs`：补齐全部英文文案常量；`src/ui/main_content/lx/slash.rs` 适配 `String` label。
  - **验收与测试**：
    - 新增单测覆盖：`used_percent = None / Some(39) / Some(40) / Some(78)` 下的动态排序与标签文本、`for_review_with_draft_and_usage` 同步排序、`build_approved_execution_prompt`（文档型 / 提案型 / 含用户补充消息 / 压缩与非压缩）。

- [x] **T5.2 面板打开入口透传上下文百分比 & 动作分发**
  - **涉及文件**：`src/app/update/chat/work_mode.rs`、`src/app/update/chat/mod.rs`、`src/app/update/chat/daemon.rs`、`src/app/update/chat/daemon/projection.rs`
  - **实现要点**：
    - 所有打开 `BuildReviewPanel` 的入口（`/build`、待审态草稿拦截、`request_build` 回调、daemon 重连投影）统一传入 `target.lx.chat.context_used_percent()`。
    - `apply_build_review_enter` 处理 `CompactAndBuild` / `CompactAndBuildWithDraft`（校验窗格空闲且未在压缩中，发出 `Effect::ResolveBuildReview`）。
  - **验收与测试**：
    - 更新/新增 `src/app/update/chat/tests/` 审批面板单测，验证按键选择第 1/2 项发出正确的 `BuildReviewDecision`。

- [x] **T5.3 事务化压缩后批准切 Build 与 Fail-Closed 回滚接线**
  - **涉及文件**：`src/event/chat/work_mode.rs`、`src/event/chat/compact.rs`、`src/app/update/chat/compact.rs`
  - **实现要点**：
    - 抽取共享函数 `finalize_approve_and_build(...)`：核验文档 SHA-256 → 事务化 `db.approve_build_review` → 跨窗格同步 Build 模式 + `NotifyDaemonWorkModeSync` → 构造 `build_approved_execution_prompt(...)` 发起实施轮（保留无草稿变体的草稿保护）。
    - `resolve_build_review` 收到 `CompactAndBuild` / `CompactAndBuildWithMessage` 时：
      1. 压缩前先核验文档 SHA-256（已过期直接 Fail-Closed 拦截，不浪费压缩 token）；
      2. 冻结草稿（若有）并写入 `pane.lx.pending_build_after_compact`；
      3. 调用现有 `/compact` 触发管线启动压缩（仍停留在 Plan 模式）；
    - `handle_compact_finished` 在正常 `on_compact_finished` 完成后消费 `pending_build_after_compact`：
      - `CompactOutcome::Succeeded` / `CompactOutcome::Empty` → 调用 `finalize_approve_and_build`（二次核验文档 SHA-256 后批准并开跑）；
      - `CompactOutcome::Failed` / 取消 / 会话变更 → 保持 Plan 模式与 `pending_build_review` 不变，若输入框为空则还原冻结草稿并弹 `pane.lx.toast` 警告。
    - 普通 `ApproveAndBuild` / `ApproveAndBuildWithMessage` 同步切换使用 `finalize_approve_and_build` 的显式计划交接提示词。
  - **验收与测试**：
    - 新增端到端事件层测试覆盖：
      1. `compact_and_build_succeeds_switches_to_build_and_sends_explicit_plan_docs_prompt`；
      2. `compact_and_build_empty_outcome_gracefully_proceeds_to_build`；
      3. `compact_and_build_failure_stays_in_plan_keeps_pending_review_and_restores_draft`；
      4. `compact_and_build_detects_doc_modified_during_compact_and_fails_closed`；
      5. `compact_and_build_stale_doc_before_compact_skips_compact`。

---

## Phase 6：全量静态检查、测试验证与交付

- [x] **T6.1 代码格式与 Clippy 全绿**
  - 执行：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`
- [x] **T6.2 精准测试与全量回归**
  - 先跑受影响模块单测（`ask`、`steer`、`daemon`、`work_mode`、`compact`、`subagent`、`mcp`、`rewind`），再跑全量 `rtk cargo test` 确保零回归。
- [ ] **T6.3 人工 TUI 视觉与交互验收清单（供用户 `cargo run` 确认）**
  - 触发带 3–4 题、长中文 `header`/`description`、省略 `description` 选项与 Markdown `preview` 的 `ask`，确认无字符超限报错、全宽横向选项列表清爽清晰、底部 `─ Preview ───` 独立可滚且离开即收起；
  - 流中排队 1 条与多条 steer 后按 `Esc` 撤销，确认立即回显输入框且后续绝不再发送到消息列表；
  - 空会话手动 `/plan` 后要求写入 `docs/feature/.../design.md` 并调用 `request_build`，确认模型直接识别 `<plan_mode>`、调用 `enter_plan(bound_docs)` 绑定落盘并在 `Build Approval` 批准后以 `◆ Build approved` 系统卡片启动实施轮（不画 `> ` 用户气泡、按 `↑` 不回溯）；
  - 并行委派多个 `explorer` 后确认 4 个 MCP 均可用、仅在整批完成时合并唤醒一次，且唤醒后首次 `write` 不再报 `rewind unavailable`。

---

## Phase 7：后续迭代增强与 Review 缺陷修复（依据 `review.md`）

- [x] **T7.1 后续实测缺陷修复（`500c4186` / `5fbf79d2` / `f880c0a6` / `d9c483aa` / `faccdfff` / `bf9250ee`）**
  - 子代理 `follow_up_subagents` 独立跟踪与空闲/忙碌统一批次屏障；
  - MCP 冷启动绑定有效根、`merge_monotonic` 单调合并与 `3000ms` 预算；
  - Plan 模式 `<plan_mode>` 上下文注入、Plan 内复用 `enter_plan(bound_docs)` 绑定文档与清除 `wait_agent` 误导文案；
  - `ask` schema/校验对齐 Claude Code（可选 `id`/`description`、Markdown `preview`、防 DoS 字节上限）与全宽选项 + 底部独立可滚预览布局（高度上限 80%）；
  - Plan 切 Build 提示词改用 `<build_approved>` 系统标签并以 `◆ Build approved` 可折叠系统卡片渲染。
- [ ] **T7.2 修复 `review.md` 全部 P1 缺陷（P1-1 ~ P1-5）**
- [ ] **T7.3 修复 `review.md` 全部 P2 缺陷（P2-1 ~ P2-9）**
- [ ] **T7.4 清理 `review.md` 全部 P3 瑕疵（P3-1 ~ P3-3）并全量验证**
