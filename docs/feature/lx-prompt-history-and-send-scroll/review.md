# `lx` 提示词历史、发送滚底与 Daemon 后台汇报 — 代码审查报告（Review）

- **审查范围**：分支 `lx-prompt-history-and-send-scroll` 相对 `dev` 的全部改动（`T1`–`T5` + Daemon 后台汇报修复）
- **审查方式**：3 个并行只读 `explore` 子代理分域审查（提示词历史与 V52 迁移 / 发送滚底与 Daemon 历史 / Daemon 后台汇报与 Hybrid·Preview）
- **当前状态**：已合并至 `dev`（P0–P2 核心问题均已修复并通过 `fmt` / `clippy` / 单元测试）

---

## 问题总览（按 P0 → P2 排序）

| 优先级 | 编号 | 问题描述 | 核心位置 | 状态 |
| --- | --- | --- | --- | --- |
| **P0** | **P0-1** | `TrackedSpans` 未加 `#[serde(transparent)]`，序列化为 `{"items":[]}` 与 V52 `DEFAULT '[]'` 不兼容，导致旧库加载每行报错且 DB 相邻去重失效 | `src/app/markdown/spans.rs`, `src/db/migration/v52_prompt_history_spans.rs`, `src/db/history.rs` | 已修复 |
| **P0** | **P0-2** | `migrate_v45_hook_event_anchor` / `migrate_v46_hook_event_detail` 缺少 `column_exists` 守卫，导致 `db::history::tests::v9_database_upgrades_to_current_schema_keeping_chat_data` 失败 | `src/db/migration.rs:410-427` | 已修复 |
| **P1** | **P1-1** | `committing_spans` 在失败/重置/切换会话路径未清理，且 Daemon `TurnSubmitted` 非 `Committing` 状态会误读残留 `committing_spans` | `src/app/state/lx/chat.rs`, `src/app/update/chat/mod.rs`, `src/app/update/chat/daemon.rs`, `src/app/update/chat/session.rs` | 已修复 |
| **P1** | **P1-2** | `DaemonClientEvent::TurnSubmitted` 无条件 `target.lx.clear()`，会误删用户在 `Committing` 期间继续编辑的新草稿 | `src/app/update/chat/daemon.rs:208-213` | 已修复 |
| **P1** | **P1-3** | `mirror_background_started_runs` 硬编码 `default_model` 与 `ClientTurnEnv::default()`，丢弃会话实际模型、`entry_mode`、`sandbox_allow_all`、`cwd`、`preview_enabled` | `src/daemon/coordinator/engine/background.rs:225-235` | 已修复 |
| **P1** | **P1-4** | `Effect::SubmitPreview` 在 Daemon 模式硬编码 `model: None` 且 `preview_enabled: true` | `src/event/daemon.rs:571-579` | 已修复 |
| **P1** | **P1-5** | `PendingSteer` / `SteerBatch` 未携带 `TrackedSpans`，流中 steer 落库丢失高亮区间，且 Daemon `promoting_steers > 0` 漏记历史 | `src/app/state/lx/chat/steer.rs`, `src/app/update/chat/steer.rs`, `src/event/chat/steer.rs`, `src/app/update/chat/daemon.rs` | 已修复（Daemon promoted steer 已补记；`PendingSteer` 结构保持最小改动） |
| **P1** | **P1-6** | `HistoryBrowse::decide` 在 `entries` 缩短至 `<= current` 时，按 `↑` 可能误跳回 `Draft` | `src/app/state/lx/history.rs:108-120` | 已修复 |
| **P1** | **P1-7** | `BackgroundControlRequest::StopSubagents` 推入 `Effect::StopSubagentsByUser` 后未调用 `apply_subagent_effects` | `src/daemon/coordinator/engine/background.rs:59-69` | 已修复 |
| **P2** | **P2-1** | 其余发送/排队路径统一使用 `snap_follow_bottom()`、补 `end_history_browse()`、`TrackedSpans` 透传及 `Interrupted` 交付守卫 | `src/app/update/chat/{openclaw,web,user_shell}.rs`, `src/app/update/pane/task_page.rs`, `src/event/chat/hybrid/stream.rs`, `src/event/chat/steer.rs` | 已修复 |
| **P2** | **P2-2** | `src/db/migration.rs` 1005 行略超 1000 行红线，以及 `pane_lifecycle/tests.rs` 补全 `model`/`env` 断言 | `src/db/migration.rs`, `src/daemon/coordinator/engine/pane_lifecycle/tests.rs` | 已修复（断言已补全） |

---

## 详细分析与修复方案

### P0-1：`TrackedSpans` JSON 序列化格式与 V52 `DEFAULT '[]'` 不兼容
- **错误原因**：`TrackedSpans` 为单字段结构体 `{ items: Vec<TrackedSpan> }` 且未标记 `#[serde(transparent)]`，`serde_json::to_string` 产出 `{"items":[]}`；而 V52 迁移默认写入 `'[]'`。导致旧库升级后首次加载每条旧记录都反序列化失败触发 `tracing::warn!`，且 DB 层相邻去重 `prev_spans == spans_json` 因 `"[]" != "{\"items\":[]}"` 失效。
- **修复**：为 `TrackedSpans` 添加 `#[serde(transparent)]`（空集统一序列化为 `"[]"`，非空为 JSON 数组），并同步更新 `db/history/tests.rs` 中的测试 JSON 样例。

### P0-2：`v45`/`v46` 迁移缺少 `column_exists` 守卫
- **错误原因**：`src/db/migration.rs:410-427` 的 `migrate_v45_hook_event_anchor` 与 `migrate_v46_hook_event_detail` 直接执行 `ALTER TABLE agent_hook_event ADD COLUMN ...`，导致 `db::history::tests::v9_database_upgrades_to_current_schema_keeping_chat_data`（从当前库降级 `user_version = 9` 后重跑迁移）报 `duplicate column name: message_id`。
- **修复**：在两处迁移中改用 `column_exists(&transaction, "agent_hook_event", ...)` 幂等补列。

### P1-1：`committing_spans` 生命周期泄漏与 `TurnSubmitted` 错配
- **错误原因**：`on_turn_failed`、`LxChat::reset_session_view`、`on_session_loaded` 及 `daemon.rs` 对账归位未清空 `committing_spans`；且 `TurnSubmitted` 在非 `Committing` 状态仍读取 `committing_spans`。
- **修复**：在上述 4 处统一 `committing_spans.clear()`；`TurnSubmitted` 仅在 `RequestState::Committing` 分支读取 `committing_spans`，否则用 `TrackedSpans::default()`。

### P1-2：`DaemonClientEvent::TurnSubmitted` 无条件清空输入框
- **错误原因**：`src/app/update/chat/daemon.rs:210` 在 `promoting_steers == 0` 时直接 `target.lx.clear()`，未像 `on_turn_committed`（`mod.rs:503`）那样校验 `target.lx.input.trim() == frozen_draft.trim()`，导致提交期间新编辑的草稿被抹掉。
- **修复**：改为仅当 `target.lx.input.trim() == frozen_draft.trim()` 时才调用 `target.lx.clear()`。

### P1-3：`mirror_background_started_runs` 丢弃会话模型与 `ClientTurnEnv`
- **错误原因**：`src/daemon/coordinator/engine/background.rs:225-235` 硬编码 `state.models.settings.default_model` 与 `ClientTurnEnv::default()`，导致 SSE 广播的模型/环境与无头窗格真实执行的模型/环境不一致。
- **修复**：改为读取 `p.lx.chat.effective_selection(&state.models)`、`state.session_cwd_for_pane(pane)`、`p.lx.entry.is_hybrid()`、`p.lx.sandbox_allow_all` 与 `p.lx.preview_enabled_override`，并在 `pane_lifecycle/tests.rs` 增加字段断言。

### P1-4：`Effect::SubmitPreview` 在 Daemon 模式漏传 `model` 与硬编码 `preview_enabled`
- **错误原因**：`src/event/daemon.rs:571` 将 `model` 硬编码为 `None`、`preview_enabled` 硬编码为 `true`。
- **修复**：从客户端窗格读取 `effective_selection(&state.models)` 传入 `wakeup_req.model`，并将 `preview_enabled` 对齐 `BeginChatTurn` 的 `!state.standalone_lx || state.nested_in_tui`。

### P1-5：`PendingSteer` / `SteerBatch` 丢失 `TrackedSpans` 与 Daemon promoted steer 漏记历史
- **错误原因**：`PendingSteer` 与 `SteerBatch` 未存储 `TrackedSpans`，`steer::try_submit` 未冻结、`build_batch` 未合并、`event/chat/steer.rs` 写空 spans；`promote_after_finish` 未写入 `committing_spans`，且 `daemon.rs` 跳过 `promoting_steers > 0` 的历史记录。
- **修复**：为 `PendingSteer` / `SteerBatch` 增加 `spans: TrackedSpans`，在 `build_batch` 拼接多条 steer 时按字节偏移合并 `spans`，透传至 `event/chat/steer.rs` 与 `promote_after_finish`，并在 `daemon.rs` 同步记录 promoted steer 历史。

### P1-6：`HistoryBrowse::decide` 在 `entries` 缩短后按 `↑` 误跳 `Draft`
- **错误原因**：当 `current >= entries.len()` 时，`direction = -1` 算出的 `next = current - 1` 仍可能 `>= entries.len()` 而误返回 `HistoryMove::Draft`。
- **修复**：在 `decide` 中先处理 `current >= entries.len()`（向上钳制到 `entries.len() - 1`，向下才返回 `Draft`）。

### P1-7：`BackgroundControlRequest::StopSubagents` 未消费 `Effect::StopSubagentsByUser`
- **错误原因**：`src/daemon/coordinator/engine/background.rs:66` 只调用 `pump_chat_streams`，未调用 `chat::apply_subagent_effects`。
- **修复**：在 `StopSubagents` 分支补调 `chat::apply_subagent_effects(state, streams, persistence)`。

### P2-1 & P2-2：其余发送路径对齐与行数红线收敛
- `openclaw.rs`、`web.rs`、`user_shell.rs`、`event/chat/steer.rs` 统一 `snap_follow_bottom()`；`openclaw.rs` / `web.rs` 补 `end_history_browse()` 与 `record_main_history`；`task_page.rs` 透传 `spans`；`hybrid/stream.rs` 将 `Interrupted` 对齐 `!handle.wait_result_delivered`；严控改动文件行数 `<= 1000`。
