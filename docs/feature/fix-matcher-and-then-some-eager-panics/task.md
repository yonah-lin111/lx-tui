# 多 Agent 并发下 `matcher.rs` 越界 Panic 与全库 `.then_some` 急求值修复：执行任务清单

> 对应设计文档：`docs/feature/fix-matcher-and-then-some-eager-panics/design.md`
> 审查报告：`docs/feature/fix-matcher-and-then-some-eager-panics/review.md`
> 状态：**Phase 1–4（含 Review P1–P3 全部修复与校验）已在 worktree 分支 `fix/matcher-and-then-some-eager-panics` 全部完成，待用户确认是否合并至 `dev`**

---

## Phase 1：先补复现测试（验证修复前可稳定复现崩溃）

### Task 1.1：在 `src/agent_session/tests.rs` 新增 Level 3 `focused` 边界测试
- **状态**：[x] 已完成（已确认修复前在 `src/agent_session/matcher.rs:341:51` 稳定复现 `index out of bounds: the len is 0 but the index is 0`）
- **修改文件**：`src/agent_session/tests.rs`
- **核心改动**：
  - [x] 新增 `matcher_level3_handles_zero_or_multiple_focused_idle_panes_without_panicking`：
    - 复现同工作区 3 个 `OpenCode` 窗格、未解析池中 `working.len() == 0` 且 `focused.len() == 0` 的场景（验证修复前在 `matcher.rs:341` 触发 `index out of bounds: the len is 0 but the index is 0`）；
    - 覆盖 `focused.len() == 1` 正常绑定与 `focused.len() == 2` 不绑定的边界；
    - 断言 `last_seen_activity_ts` 在 `target == None` 时照常推进至 `Some(max_ts)`。

### Task 1.2：补充全库同类 `.then_some` 急求值点的边界复现测试
- **状态**：[x] 已完成（已确认 3 项新增单测在修复前分别复现 `template.rs:60` 切片 panic、`app/prompt/geometry.rs:401` 下溢 panic 与 `ui/right_panel/prompt/geometry.rs:159` 下溢 panic）
- **修改文件**：
  - `src/app/prompt/block/tests.rs`
  - `src/app/prompt/geometry/tests.rs`
  - `src/ui/right_panel/prompt/geometry/tests.rs`
- **核心改动**：
  - [x] `src/app/prompt/block/tests.rs`：新增 `supple_body_at_start_returns_none_for_empty_closed_or_trailing_unclosed_block`，覆盖空闭合块（`"+++ supplement --start\n+++ supplement --end"`）、文档末行未闭合块（`"+++ supplement --start"`）及正常正文块；
  - [x] `src/app/prompt/geometry/tests.rs`：新增 `prompt_body_split_handles_zero_and_narrow_rects_without_underflow`，覆盖 `0x0`、`1x1`、`2x10`、`3x20` 在 `recent_open` / `todo_collapsed` 开关组合下的无下溢返回及 `x=0, width=0` 直接调用；
  - [x] `src/ui/right_panel/prompt/geometry/tests.rs`：新增 `prompt_scrollbars_handle_zero_and_short_panels_without_underflow`，覆盖 `0x0`、`1x1`、`20x3`、`20x5` 对 `prompt_scrollbar_rect` 与 `prompt_tree_scrollbar_rect` 的调用。

---

## Phase 2：生产代码修复（消除急求值越界与下溢）

### Task 2.1：修复 `src/agent_session/matcher.rs:341`（M1）
- **状态**：[x] 已完成（`cargo test --lib agent_session::` 9 passed）
- **修改文件**：`src/agent_session/matcher.rs`
- **核心改动**：
  - [x] 将 `(focused.len() == 1).then_some(focused[0])` 替换为：
    ```rust
    match focused.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
    ```
  - [x] 确认 Level 3 其余路径（含 `*last_seen_activity_ts = Some(max_ts)`）行为零变更。

### Task 2.2：修复 `src/app/prompt/template.rs:60`（M2）
- **状态**：[x] 已完成（`cargo test --lib app::prompt::block::` 32 passed）
- **修改文件**：`src/app/prompt/template.rs`
- **核心改动**：
  - [x] 将 `(from <= to && to <= self.text.len()).then_some(self.text[from..to].to_string())` 替换为显式 `if` + `self.text.get(from..to).map(str::to_string)`，避免 `from > to` 时急求值切片 panic。

### Task 2.3：修复 `src/app/prompt/geometry.rs` 4 处与 `src/ui/right_panel/prompt/geometry.rs` 2 处下溢（M3 & M4）
- **状态**：[x] 已完成（`app::prompt::geometry::` + `ui::right_panel::prompt::geometry::` 共 22 passed）
- **修改文件**：
  - `src/app/prompt/geometry.rs`
  - `src/ui/right_panel/prompt/geometry.rs`
- **核心改动**：
  - [x] 在 `src/app/prompt/geometry.rs` 抽取私有 helper `right_scrollbar_rect(body: Rect, y: u16, height: u16) -> Option<Rect>`，使用 `.then(|| Rect::new(body.right().saturating_sub(1), y, 1, height))`，替换 L301、L364、L378、L400 共 4 处 `.then_some(...)`；
  - [x] 将 `src/ui/right_panel/prompt/geometry.rs` L144 与 L155 改为惰性 `.then(|| ...)` 并使用 `inner.right().saturating_sub(1)` / `inner.y.saturating_add(PROMPT_TREE_HEADER_HEIGHT)`。

### Task 2.4：加固 `src/ui/main_content/lx/history/sticky.rs:39`（M5）
- **状态**：[x] 已完成（`ui::main_content::lx::history::tests::sticky::` 13 passed，含新增空切片与非单调防御测试）
- **修改文件**：
  - `src/ui/main_content/lx/history/sticky.rs`
  - `src/ui/main_content/lx/history/tests/sticky.rs`
- **核心改动**：
  - [x] 将 `(scroll < range.end).then_some((index, scroll - range.start))` 改为显式 `if scroll < range.end { scroll.checked_sub(range.start).map(|offset| (index, offset)) } else { None }`；
  - [x] 在 `src/ui/main_content/lx/history/tests/sticky.rs` 新增 `message_at_guards_against_empty_and_unsorted_rows_without_underflow`。

---

## Phase 3：精确校验与收尾

### Task 3.1：格式、静态检查与受影响模块测试验收
- **状态**：[x] 已完成
- **执行命令**：
  - [x] `rtk cargo fmt --check`（通过，零格式差异）
  - [x] `rtk cargo clippy --all-targets -- -D warnings`（通过，零错误零 clippy 警告）
  - [x] `rtk cargo test --lib agent_session::`（通过）
  - [x] `rtk cargo test --lib app::prompt::`（通过）
  - [x] `rtk cargo test --lib ui::right_panel::prompt::geometry::`（通过）
  - [x] `rtk cargo test --lib ui::main_content::lx::history::`（联合运行共 816 passed，0 failed）
- **验收标准**：
  - [x] 全部新增复现测试与既有受影响单测 100% 通过；
  - [x] `cargo fmt --check` 零差异、`cargo clippy --all-targets -- -D warnings` 零警告；
  - [x] 所有改动文件与测试文件均符合 `docs/standards/code-writing-standards.md` 行数与编码规范（生产文件最大 437 行，测试文件最大 1043 行）；
  - [x] 同步更新本 `task.md` 状态勾选项。

---

## Phase 4：Code Review 与 P1–P3 闭环修复

### Task 4.1：编写 `review.md` 并修复 P1-1（`tui` 后台线程 panic 隔离）
- **状态**：[x] 已完成（提交 `b40b57dd`，`tui::tests` 2 passed）
- **修改文件**：`src/tui/mod.rs`、`src/tui/tests.rs`
- **核心改动**：
  - [x] 引入 `ActiveTuiSession`（`owner: ThreadId` + `mode: Alternate | Inline`）与 `classify_panic`，确保后台线程 panic 仅落盘日志而不破坏主线程终端状态，且 `init_inline` 走 `restore_inline_raw`；
  - [x] 保留退出顺序回归测试并新增 `classify_panic_isolates_background_threads_from_active_tui_restore`。

### Task 4.2：修复 P1-2（`event/agent_session` 后台 unwind 复位 `inflight_sync`）
- **状态**：[x] 已完成（提交 `320ada50`，`event::agent_session::tests` 2 passed）
- **修改文件**：`src/event/agent_session.rs`、`src/event/agent_session/tests.rs`
- **核心改动**：
  - [x] 新增 `SyncCompletionGuard`（`Drop` 兜底回投空更新 + 原始基线的 `AgentSessionSynced`）；
  - [x] 在 `src/event/agent_session/tests.rs` 新增 unwind 复位与正常完成不重复投递两项单测。

### Task 4.3：闭环 P2–P3 修复并同步更新 `design.md` / `task.md` / `review.md`
- **状态**：[x] 已完成
- **修改文件**：`src/app/prompt/geometry.rs`、`src/ui/right_panel/prompt/geometry.rs`、`src/app/prompt/geometry/tests.rs`、`src/app/prompt/block/tests.rs`、`src/ui/main_content/lx/history/tests/sticky.rs`、`docs/feature/fix-matcher-and-then-some-eager-panics/{design.md,task.md,review.md}`
- **核心改动**：
  - [x] P2-1 / P2-2：修正 `sticky` 测试注释与 `design.md` 触发条件分类；
  - [x] P3-1 ~ P3-4：`recent_text` 复用 `body_text_rect` 并统一相邻饱和算术、`todo_open` 改名 `todo_collapsed`、修正文档路径/行号、补充 `supple_body_at_start` `from == to` 临界断言；
  - [x] 终验通过：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`、受影响测试合计 **820 passed, 0 failed**。

---

## Phase 5：追加修复 `sess-18eccea8fc8da878-0` 暴露的两个上下文 Bug

### Task 5.1：修复 `AutoBeforeWrite` 跨轮 `<system-update>` 时序倒置与 Prompt Cache 失效（M6）
- **状态**：[x] 已完成（97 passed）
- **修改文件**：
  - `src/event/chat/cwd_switch.rs`
  - `src/chat/agent/exec/cwd_switch.rs`
  - `src/chat/agent/cwd_switch.rs`
  - `src/chat/agent/mod.rs`
  - `src/chat/context/switches.rs`
  - `src/chat/context/tests/model_switch.rs`
  - `src/event/chat/tests/cwd_switch/auto_before_write.rs`
  - `src/chat/agent/exec/tests/runner_tests.rs`
- **核心改动**：
  - [x] 写入侧：`AutoBeforeWrite` 在 TUI 与无头 `exec` 均落库 `(CwdSwitchSource::Tool, String::new())`，删除无调用方的 `render_auto_cwd_switch_update`；
  - [x] 回放侧：`src/chat/context/switches.rs` 两处 `cwd_switches` 筛选仅保留 `CwdSwitchSource::User`，兼容治愈历史库中已有非空 `Tool` 记录；
  - [x] 测试：新增 `tool_source_cwd_switches_are_never_replayed_as_system_updates` 并更新既有 `auto_before_write` / `exec` 单测断言。

### Task 5.2：修复 `close_agent` 未完结历史未投递报告导致唤醒主代理（M7）
- **状态**：[x] 已完成（`db::chat::subagent::tests::close`、`event::chat::tests::subagent`、`event::chat::subagent::tests`、`chat::agent::exec::tests` 共 210 passed）
- **修改文件**：
  - `src/db/chat/subagent.rs`
  - `src/db/chat/subagent/tests.rs`
  - `src/db/chat/subagent/tests/close.rs`
  - `src/event/chat/tests/subagent.rs`
- **核心改动**：
  - [x] `Database::close_idle_subagent` 同事务置 `agent_subagent.report_delivered = 1` 并对 `agent_subagent_report` 中 `delivered_at_ms IS NULL` 写入 `delivered_at_ms = now`（保留 `report_json`）；
  - [x] 测试：在 DB 层（`tests/close.rs`）与事件层（`event/chat/tests/subagent.rs`）各新增回归测试，完整复现 `Gauss` 场景并验证 `drain_reports` 不再唤醒主轮。

### Task 5.3：Phase 5 格式、静态检查与全受影响模块验收
- **状态**：[ ] 待开始
- **执行命令**：
  - [ ] `rtk cargo fmt --check`
  - [ ] `rtk cargo clippy --all-targets -- -D warnings`
  - [ ] `rtk cargo test --lib -- chat::context:: event::chat::tests::cwd_switch chat::agent::exec:: db::chat::subagent:: event::chat::tests::subagent event::chat::subagent::tests`
  - [ ] 同步更新 `design.md` / `task.md` 状态。
