# `lx` 输入框提示词历史规则对齐 `opencode-v2` 与发送后滚动到底部修复 — 任务清单

- **关联设计**：`docs/feature/lx-prompt-history-and-send-scroll/design.md`
- **关联审查**：`docs/feature/lx-prompt-history-and-send-scroll/review.md`
- **执行前提**：必须经用户审核确认 `design.md` 与 `task.md` 后方可开始编码
- **当前状态**：已合并至 `dev`（T1–T7 全部完成并清理 worktree）

---

## 任务总览

| 任务 ID | 任务名称 | 涉及核心文件 | 预计改动后行数 | 状态 |
| --- | --- | --- | --- | --- |
| **T1** | `TrackedSpans` 序列化与 `PromptHistoryEntry` / `PromptHistory` 规则重构 | `src/app/markdown/refer.rs`, `src/app/markdown/spans.rs`, `src/app/state/prompt_history.rs`, `src/app/state/prompt_history/tests.rs` | `spans.rs` ~454 / `prompt_history.rs` ~148 | 已完成 |
| **T2** | `HistoryBrowse` 编辑锁、`Lx` 结构化条目恢复与 `pane/history.rs` 路由重构 | `src/app/state/lx/history.rs`, `src/app/state/lx.rs`, `src/app/state/lx/edit.rs`, `src/app/update/pane/history.rs`, `src/app/update/pane.rs`, `src/app/update/pane/task_page.rs`, `src/app/update/chat/btw/input.rs`, `src/app/update/chat/btw/events.rs` | 均 `< 1000` | 已完成 |
| **T3** | SQLite Schema V52 迁移与 `db/history.rs`、`Effect::RecordPromptHistory` 落库改造 | `src/db/mod.rs`, `src/db/migration.rs`, `src/db/migration/v52_prompt_history_spans.rs`, `src/db/history.rs`, `src/db/history/tests.rs`, `src/db/service.rs`, `src/db/service/workspace.rs`, `src/app/effects.rs` | `v52_*.rs` ~95 / `history.rs` ~129 | 已完成 |
| **T4** | 补齐 Daemon 等发送路径历史记录 + 修复全路径发送后滚动到底部 Bug | `src/app/state/lx/chat.rs`, `src/app/update/chat/mod.rs`, `src/app/update/chat/daemon.rs`, `src/app/update/chat/steer.rs`, `src/app/update/chat/user_shell.rs`, `src/app/update/chat/openclaw.rs`, `src/app/update/chat/web.rs`, `src/event/chat/steer.rs` | 均 `< 1000` | 已完成 |
| **T5** | 补全回归测试与精准校验（`fmt` / `clippy` / `test`） | `src/app/update/tests.rs`, `src/app/update/chat/tests/prompt_history.rs`, `src/app/update/chat/tests/detail_history.rs`, `src/app/update/chat/tests/daemon.rs`, `src/app/update/chat/tests/steer.rs`, `src/db/service/tests.rs` | 均 `< 1500` | 已完成 |
| **T6** | 修复 Daemon 后台汇报漏播（Subagent / Hybrid）与 Preview 环境透传 | `src/daemon/coordinator/engine/pane_lifecycle.rs`, `src/daemon/coordinator/engine/pane_lifecycle/tests.rs`, `src/event/chat/hybrid/stream.rs`, `src/event/daemon.rs` | 均 `< 1000` | 已完成 |
| **T7** | 执行 `review.md` 全部 P0–P2 修复与回归测试 | 见 `review.md` 问题总览（P0-1 ~ P2-2） | 均 `< 1000` | 已完成 |

---

### Task 1 (T1)：`TrackedSpans` 序列化与 `PromptHistoryEntry` / `PromptHistory` 规则重构

- **目标文件**：
  - `src/app/markdown/refer.rs`
  - `src/app/markdown/spans.rs`
  - `src/app/state/prompt_history.rs`
  - `src/app/state/prompt_history/tests.rs`
- **实施细节与关键代码检查点**：
  1. 为 `ReferKind`、`TrackedSpanKind`、`TrackedSpan`、`TrackedSpans` 添加 `serde::Serialize, serde::Deserialize` 派生（保持纯数据、无 IO）。
  2. 在 `src/app/state/prompt_history.rs`：
     - 将 `PROMPT_HISTORY_LIMIT` 从 `100` 调整为 `50`；
     - 新增 `pub const DRAFT_RETENTION_MIN_CHARS: usize = 20;`；
     - 新增 `PromptHistoryEntry { pub text: String, pub spans: TrackedSpans }`，实现 `plain()` 与 `normalized(text, spans)`（按首尾 `trim` 平移并经 `TrackedSpans::insert` 逐条校验合法性）；
     - `PromptHistory::entries` 返回 `&[PromptHistoryEntry]`；
     - `PromptHistory::record_entry` 改为**仅相邻去重**（`self.entries.last() == Some(&entry)` 才跳过，非相邻重复保留），超出 50 裁剪最旧；
     - 保留 `PromptHistory::record(&mut self, text: &str) -> bool` 兼容纯文本快捷调用。
  3. 更新 `src/app/state/prompt_history/tests.rs`：验证上限 50、仅相邻去重（`a -> b -> a` 保留 3 条，`a -> a` 保留 1 条）、`(text, spans)` 不同不跳过、`trim` 后 span 偏移精确平移。
- **验证命令**：
  - `rtk cargo test app::state::prompt_history`

---

### Task 2 (T2)：`HistoryBrowse` 编辑锁、`Lx` 结构化条目恢复与 `pane/history.rs` 路由重构

- **目标文件**：
  - `src/app/state/lx/history.rs`
  - `src/app/state/lx.rs`
  - `src/app/state/lx/edit.rs`
  - `src/app/update/pane/history.rs`
  - `src/app/update/pane.rs`
  - `src/app/update/pane/task_page.rs`
  - `src/app/update/chat/btw/input.rs`
  - `src/app/update/chat/btw/events.rs`
- **实施细节与关键代码检查点**：
  1. `src/app/state/lx/history.rs`：
     - `HistoryBrowse.draft` 改为 `PromptHistoryEntry`；
     - `HistoryMove::Entry` 改为携带 `entry: PromptHistoryEntry`；
     - `decide()` 接收 `serialized_input: &str` 并实现 **`opencode-v2` 编辑锁**：`Some(current)` 时若 `!serialized_input.is_empty()` 且 `entries.get(current).map(|e| e.text.as_str()) != Some(serialized_input)` 返回 `None`（不丢 `index` / `draft`）。
  2. `src/app/state/lx.rs` & `src/app/state/lx/edit.rs`：
     - 新增 `Lx::serialized_history_entry(&self) -> PromptHistoryEntry`：Shell 模式下把 `spans` 右移 `+1`（对应 `"!"` 前缀），普通模式原样携带；
     - `apply_history_entry(&mut self, entry: &PromptHistoryEntry)`：经 `resolve_input_mode(&entry.text)` 拆出 `(mode, body)`，按剥离前缀字节数左移 `entry.spans` 并逐条 `insert` 校验恢复到 `self.spans`；
     - `apply_history` 进入浏览态时用 `self.serialized_history_entry()` 暂存草稿，恢复草稿时调用 `apply_history_entry(&draft)`。
  3. `src/app/update/pane/history.rs`：
     - 删除 `LxHistoryRoute::ClearBrowse` 与 `edits_text()`（编辑不再退出浏览态）；
     - 保留 `LxHistoryRoute::EndBrowse`（浏览态 `Esc` 安全阀）；
     - 新增 `should_retain_on_clear(lx: &Lx) -> bool`（`trim().chars().count() >= 20 || !lx.tracked_spans().is_empty() || !folded_tokens(&lx.input).is_empty()`）；
     - 新增 `record_main_history(state: &mut AppState, text: &str, spans: &TrackedSpans)`。
  4. `src/app/update/pane.rs`、`task_page.rs`、`btw/input.rs`、`btw/events.rs`：
     - 移除 `ClearBrowse` 分支；
     - `LxInput::Clear` 无选区且准备清空编辑器前，检查 `should_retain_on_clear` 决定是否先写入历史，随后调用 `clear()` 与 `end_history_browse()`；
     - `btw` 与 `agent_detail` 提交时使用 `serialized_history_entry()` 写入各自内存历史（不发 DB Effect）。
- **验证命令**：
  - `rtk cargo test app::state::lx`
  - `rtk cargo test app::update::tests::lx_history`

---

### Task 3 (T3)：SQLite Schema V52 迁移与 `db/history.rs`、`Effect::RecordPromptHistory` 落库改造

- **目标文件**：
  - `src/db/mod.rs`
  - `src/db/migration.rs`
  - `src/db/migration/v52_prompt_history_spans.rs`（新增）
  - `src/db/history.rs`
  - `src/db/history/tests.rs`
  - `src/db/service.rs`
  - `src/db/service/workspace.rs`
  - `src/app/effects.rs`
- **实施细节与关键代码检查点**：
  1. `src/db/mod.rs`：`SCHEMA_VERSION` 从 `51` 递增为 `52`。
  2. 新增 `src/db/migration/v52_prompt_history_spans.rs` 并在 `src/db/migration.rs` 注册：
     - 重建 `prompt_history` 表（去掉 `text UNIQUE`，新增 `spans_json TEXT NOT NULL DEFAULT '[]'`），保留最近 50 条历史；
     - 重建索引 `idx_prompt_history_updated ON prompt_history(updated_at_ms DESC, id DESC)`；
     - 更新 `PRAGMA user_version = 52`；
     - 附带单元测试：v51 → v52 升级、保留旧数据、超 50 裁剪、去 `UNIQUE` 可写非相邻重复、重复打开幂等、`PRAGMA integrity_check`。
  3. `src/db/history.rs`：
     - 新增 `PromptHistoryRecord { pub text: String, pub spans_json: String }`；
     - `load_prompt_history` 查询 `(text, spans_json)`，按 `updated_at_ms DESC, id DESC LIMIT ?1` 反转返回旧→新；
     - `record_prompt_history(text, spans_json, limit)` 先查最新 1 条，仅当 `(text, spans_json)` 与最新 1 条完全相等时跳过，否则 `INSERT` 并按 `limit` 裁剪旧行。
  4. `src/app/effects.rs`、`src/db/service.rs`、`src/db/service/workspace.rs`：
     - `Effect::RecordPromptHistory { entry: PromptHistoryEntry }`；
     - 写库时用 `serde_json::to_string(&entry.spans)` 序列化；
     - 读库时 `serde_json::from_str::<TrackedSpans>(&rec.spans_json)`，反序列化失败时记录 `tracing::warn!` 并回退为空 `TrackedSpans`（自愈不崩溃）。
- **验证命令**：
  - `rtk cargo test db::history`
  - `rtk cargo test db::migration`
  - `rtk cargo test db::service::tests::record_prompt_history`

---

### Task 4 (T4)：补齐 Daemon 等发送路径历史记录 + 修复全路径发送后滚动到底部 Bug

- **目标文件**：
  - `src/app/state/lx/chat.rs`
  - `src/app/update/chat/mod.rs`
  - `src/app/update/chat/daemon.rs`
  - `src/app/update/chat/steer.rs`
  - `src/app/update/chat/user_shell.rs`
  - `src/app/update/chat/openclaw.rs`
  - `src/app/update/chat/web.rs`
  - `src/event/chat/steer.rs`
- **实施细节与关键代码检查点**：
  1. `src/app/state/lx/chat.rs`：
     - `RequestState::Committing` 新增 `spans: TrackedSpans` 字段（冻结提交时的追踪区间）；
     - 新增 `LxChat::snap_follow_bottom(&mut self)`（置 `follow_bottom = true` 且 `jump_bottom_hover = false`）。
  2. `src/app/update/chat/mod.rs`：
     - `try_send_internal` 冻结 `spans` 写入 `RequestState::Committing`，并在进入 `Committing` 时**立即**调用 `target.lx.chat.snap_follow_bottom()`；
     - `on_turn_committed` 改用 `record_main_history(state, &frozen_draft, &frozen_spans)`，并保持 `target.lx.chat.snap_follow_bottom()`。
  3. `src/app/update/chat/daemon.rs`：
     - `DaemonClientEvent::TurnSubmitted` 先取出冻结的 `(frozen_draft, frozen_spans, promoting_steers)`；
     - 当 `promoting_steers == 0` 时：
       - 调用 `record_main_history(state, &frozen_draft, &frozen_spans)`（修复 Daemon 模式不记历史）；
       - 调用 `target.lx.clear()` 与 `target.lx.end_history_browse()`；
       - 调用 `target.lx.chat.snap_follow_bottom()`（修复 Daemon 模式发送后不滚到底部）。
     - 当 `promoting_steers > 0` 时保持原有队列消费逻辑，不强制抢夺用户阅读视口。
  4. `src/app/update/chat/steer.rs` & `src/event/chat/steer.rs`：
     - `steer::try_submit` 接受 steer 后立即调用 `target.lx.chat.snap_follow_bottom()` 与 `target.lx.end_history_browse()`；
     - `PendingSteer` 保留 `spans: TrackedSpans`（或消费落库时透传至 `record_main_history`）。
  5. `user_shell.rs`、`openclaw.rs`、`web.rs`：
     - 统一改用 `record_main_history`（带对应 `spans`）与 `snap_follow_bottom()`。
- **验证命令**：
  - `rtk cargo test app::update::chat`

---

### Task 5 (T5)：补全回归测试与精准校验

- **目标文件**：
  - `src/app/update/tests.rs`
  - `src/app/update/chat/tests/prompt_history.rs`
  - `src/app/update/chat/tests/detail_history.rs`
  - `src/app/update/chat/tests/daemon.rs`
  - `src/app/update/chat/tests/steer.rs`
  - `src/db/service/tests.rs`
- **新增/更新测试用例清单**：
  1. **历史规则回归**：
     - 仅相邻去重（`A -> B -> A` 保留 3 条，`A -> A` 保留 1 条）与 50 条上限裁剪；
     - 浏览态编辑锁：修改召回文本为非空新内容后 `↑`/`↓` 不切历史且不丢 `draft`；改回原文本或删空后可继续翻并 `↓` 恢复原 `draft`；
     - `Esc` 浏览态退出安全阀保持有效；
     - `TrackedSpans` + Shell 模式（`!`）存入历史与召回/草稿还原后偏移完整一致；
     - `Ctrl+C` 清空：`>= 20` 字符或含 `@mention`/`@[refer-*]`/`<pasted-...>` 自动写入历史并派发 `RecordPromptHistory`；`< 20` 纯文本不写入；
     - 详情追问框（`agent_detail` / `btw`）同步验证编辑锁与 `Ctrl+C` 保留（且不发 DB Effect）。
  2. **发送后滚到底部回归（先复现再验证修复）**：
     - `follow_bottom = false` 上滚后走 `try_send` 进入 `Committing` → `follow_bottom == true` 且 `jump_bottom_hover == false`；
     - `follow_bottom = false` 上滚后收到 `DaemonClientEvent::TurnSubmitted`（`promoting_steers == 0`）→ `follow_bottom == true`、记录历史且退出浏览态；
     - `follow_bottom = false` 上滚后收到 `DaemonClientEvent::TurnSubmitted`（`promoting_steers > 0`）→ 保持 `follow_bottom == false`（不抢视口）；
     - `follow_bottom = false` 上滚后流中 `steer::try_submit` → `follow_bottom == true`。
- **最终精准验证命令**：
  - `rtk cargo fmt --check`
  - `rtk cargo clippy --all-targets -- -D warnings`
  - `rtk cargo test`
