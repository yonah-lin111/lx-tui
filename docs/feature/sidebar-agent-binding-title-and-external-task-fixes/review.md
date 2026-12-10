# 代码审查报告（Review）

- **审查对象**：工作区 `.worktrees/sidebar-agent-binding-title-and-external-task-fixes`（分支 `fix/sidebar-agent-binding-title-and-external-task`，基线 `dev`）
- **审查范围**：4 项 Bug 修复（Task 1–4）的全部生产代码、单测/集成测试以及 `design.md` / `task.md` 文档一致性
- **审查方式**：3 路只读 `explore` 子代理结合 `codegraph` 与 `codebase-memory-mcp` 并行对抗性审查

---

## 结论总览

- **P0（阻塞/崩溃/数据损坏）**：无。
- **P1（高优先级功能漏网/边界失效）**：2 项（Task 1 同类 Agent 快重启遗漏清标题；Task 3 `External` 置顶大折叠收起漏置 `external_rows_dirty`）。
- **P2（中优先级边界竞态与视口体验偏差）**：3 项（Task 2 `pending_osc_reset` 在途 PID 补全时被误弃；Task 3 `resolve_task_external_visible` 缺二次 `ready_view` 校准与短内容自动跟随；Task 3 筛选/搜索切换 `selected_id` 未重置滚动位置）。
- **P3（低优先级细节与文档/测试漂移）**：2 项（Claude Braille spinner 前段字符集遗漏；`design.md` / `task.md` 与实际签名/策略/测试路径的偏差）。

---

## P0（无）

无 P0 级问题。

---

## P1（必须修复）

### P1-1：`apply_polled_pane_agent` 同类 Agent 300ms 内快重启未清空 `terminal_agent_title`
- **关联任务**：Task 1（Bug 1）
- **关键位置**：`src/event/session.rs:333-361, 394-399`
- **错误原因**：
  - 当用户在终端窗格内退出 Agent 并在 300ms 轮询窗口内立即启动**同种类**的新 Agent 时，`poll_active_agents_with_tracker` 不会观测到 `snapshot == None` 的中间态，而是直接走 `pid_replaced && prev_same_kind`。
  - `apply_polled_pane_agent` 在 `!keep_matching_lx_session` 分支清除了 `terminal_agent_session`、`terminal_session_cwd`、自动 `terminal_agent_worktree` 与 `lx_session_id`，但**遗漏了 `terminal_agent_title`**。
  - 随后的 `update_pane_agent` 因 `was_exited == false` 且 `previous_kind == Some(next.kind)`（甚至状态同为 `Idle` 直接 `pane.agent == snapshot` 提前返回），导致上一个已退出进程的 `recent` 绑定与自定义标题泄漏到新进程。
- **修复方案**：
  - 在 `src/event/session.rs` 的 `if !keep_matching_lx_session` 分支中同步执行 `target.terminal_agent_title.take()`，记录 `fast_restart_cleared_title` 并置 `changed = true`、`fast_restart_cleared_session = true`；
  - 释放 `target` 借用后，若 `fast_restart_cleared_title` 为真，查找窗格所属 `workspace_idx` 并调用 `update::clear_pending_agent_title_sync_if_unbound(state, workspace_idx)` 与 `update::close_agent_overlays_for_pane(state, id)`。
  - 合法的 `restart_terminal_agent` / `restore_workspace_layout` 启动时 `terminal_agent_pid` 均为 `None`，不触发 `pid_replaced`，零误伤。

### P1-2：`collapse_sticky_summary` 收起 `TaskExternal` 置顶大折叠头时漏置 `external_rows_dirty = true`
- **关联任务**：Task 3（Bug 3）
- **关键位置**：`src/app/update/chat/sticky.rs:143-170`
- **错误原因**：
  - `TaskAgents`（`sticky.rs:122-124`）和 `TaskBtw`（`sticky.rs:138-140`）在收起置顶大折叠头时都显式设置了 `rows_dirty = true`。
  - `StickyTargetSurface::TaskExternal` 分支仅修改了 `external_follow` 与 `external_scroll`，未设置 `page.external_rows_dirty = true`。
  - 下一帧 `resolve_task_external_visible` 判断 `!page.external_follow && (page.external_rows_dirty || page.external_total_rows == 0)` 时为 `false`，导致 `anchor_before` / `anchor_row` 块级视口锚定被跳过。
- **修复方案**：
  - 在 `src/app/update/chat/sticky.rs:158` 的 `if toggled && let Some(page) = target.lx.task.as_mut()` 块内补加 `page.external_rows_dirty = true;`。

---

## P2（建议本次一并修复）

### P2-1：`pending_osc_reset` 边沿标记在后台在途期间首次探测到 PID 时被 `apply_sync_updates` 静默丢弃
- **关联任务**：Task 2（Bug 2）
- **关键位置**：`src/event/agent_session.rs:568-593`
- **错误原因**：
  - `maybe_schedule_sync` 在派发后台任务前已更新 `last_osc_titles` 并消费了 `pending_osc_reset`。
  - 若发起同步时 `pane.terminal_agent_pid` 尚为 `None`（`update.expected_pid == None`），在后台任务执行期间前台进程轮询写入了 `pane.terminal_agent_pid = Some(pid)`，回投时 `apply_sync_updates` 的 `pane.terminal_agent_pid == update.expected_pid`（`Some(pid) == None`）校验失败并丢弃更新。
  - 由于 `last_osc_titles` 已更新为默认标题且 `pending_osc_reset` 已消费，该次 OSC 重置解绑边沿永久丢失。
- **修复方案**：
  - 在 `apply_sync_updates` 中，对解绑更新（`update.session_id.is_none()`）放宽 `expected_pid == None` 时的匹配：仅当 `update.expected_pid` 为 `Some(expected)` 且当前 `pane.terminal_agent_pid != Some(expected)` 时拒绝（即确实换了进程才跳过）。

### P2-2：`resolve_task_external_visible` 缺少 `scroll/follow` 变更后的二次 `ready_view` 校准与短内容自动跟随
- **关联任务**：Task 3（Bug 3）
- **关键位置**：`src/app/update/chat/viewport_task.rs:70-158`
- **错误原因**：
  - `resolve_task_external_visible` 使用旧的 `external_scroll` / `external_follow` 计算 `visible` 与 `suppressed_prompt_header`，在锚点补偿更新 `next_scroll` 后未像 `resolve_task_btw_visible`（`viewport_task.rs:287-314`）与 `resolve_task_agents_visible`（`viewport_task.rs:501-532`）那样重算一次 `ready_view`。
  - 当锚点补偿跨越置顶用户消息头边界时，当帧 `external_visible`、`suppressed_prompt_header` 与最大滚动值 `max` 会滞后一帧；同时缺少 `total <= visible.saturating_add(1)` 的自动跟随对齐。
- **修复方案**：
  - 对齐 `resolve_task_btw_visible` / `resolve_task_agents_visible`：引入 `should_follow = page.external_follow || total <= visible.saturating_add(1)`，并在 `prev_follow != should_follow || prev_scroll != next_scroll` 时用最新状态二次调用 `external::ready_view` 校准 `external_visible`、`external_scroll` 与 `suppressed_prompt_header`。

### P2-3：筛选/搜索切换 `External` 选中实例时未重置 `external_scroll`、`external_follow` 与 `external_rows_dirty`
- **关联任务**：Task 3（Bug 3）
- **关键位置**：`src/app/update/chat/hybrid.rs:362-379, 512-547`
- **错误原因**：
  - `select_task_external` 重置了 `external_scroll = 0; external_follow = true;` 但漏设 `external_rows_dirty = true`。
  - 筛选/搜索路径（`select_task_external_filter`、`cycle_external_filter`、`edit_external_search`、`Escape`）通过 `sync_external_window_active` 更新 `selected_id` 时完全未重置 `external_scroll` / `external_follow` / `external_rows_dirty`，导致从实例 A 翻阅中途筛选切到实例 B 时继承实例 A 的旧滚动偏移。
- **修复方案**：
  - 在 `sync_external_window_active` 中对比变更前后的 `selected_id`，发生切换时重置 `page.external_scroll = 0; page.external_follow = true; page.external_rows_dirty = true;`；
  - 在 `select_task_external` 中同步补充 `page.external_rows_dirty = true;`。

---

## P3（细节打磨与文档同步）

### P3-1：`normalize_osc_title` 对 Claude Braille spinner 字符集遗漏 `'⠁'..='⠊'`
- **关联任务**：Task 2（Bug 2）
- **关键位置**：`src/agent_session/matcher.rs:78-80`
- **错误原因**：
  - 当前前缀剥离条件为 `matches!(ch, '✳' | '⠐' | '⠂' | '⠄' | '⠋'..='⣿')`，遗漏了 Unicode Braille 前段 `'⠁'..='⠊'`（如 `'⠁'`、`'⠈'`、`'⠊'` 等常见 spinner 帧），若终端标题为 `"⠁ Claude Code"` 会无法归一化为 `None`。
- **修复方案**：
  - 将 `'⠋'..='⣿'` 扩展为 `'⠁'..='⣿'`（涵盖全部非空 Braille 点阵字符）。

### P3-2：`design.md` / `task.md` 与实际实现/测试存在描述偏差
- **关键位置**：`docs/feature/sidebar-agent-binding-title-and-external-task-fixes/{design,task}.md`
- **偏差明细**：
  1. `design.md` / `task.md` 原先写明在同 `session_id` 分支允许 `None` 覆写旧标题并新增 `lookup_session_title`，而实际代码遵循既有单测契约 `activate_restarts_when_not_in_shell_and_sync_preserves_manual_and_title`（同 `session_id` 传 `None` 保留原标题，仅在 `session_changed` 与 OSC 重置解绑时清为 `None`/解绑）。需同步更新文档以反映真实不变式，并补充“DB 恢复后若从未产出过具体 OSC 标题 / Claude PID 延迟切换”的边界说明。
  2. `design.md:67` & `task.md:18` 签名写为 `clear_pending_agent_title_sync_if_unbound(state)`，实际签名为 `clear_pending_agent_title_sync_if_unbound(state, workspace_idx)`。
  3. `task.md` 中 Task 3 锚定测试路径应更正为 `src/app/update/chat/tests/viewport_anchor.rs`，并补充本次 Review 全部修复项与回归测试清单。

---

## 已确认无问题项

- **Task 4（Bug 4）**：`src/ui/main_content/lx/history/tool.rs:689-700` 移除 `ToolDetailView::Hybrid` 后，所有 `hybrid_agent` 动作（`spawn`/`send`/`wait`/`list`/`interrupt`/`close`/`resume`/`set_model`）在独立与合并组模式下均只生成 `CardKind::ExternalAgentLink` → `CardTarget::OpenExternalAgent` → `open_external_page`，无残留误跳。
- **Task 3 状态保留**：`ExternalAgentsState::preserve_run_view_state` 与 `replace_runs` 已覆盖全部 5 项折叠/视图状态与 `available_models`，全库无其他生产路径覆写 `external_agents.runs`。
- **Task 1 合法路径保护**：`restart_terminal_agent`、`restore_workspace_layout`、`create_agent_tab`、`CloseAgent` 均不会误清或泄漏 `terminal_agent_title`。
