# 任务清单：侧栏 Agents 绑定/标题刷新与后台 External 任务面板修复

> 对应设计文档：`docs/feature/sidebar-agent-binding-title-and-external-task-fixes/design.md`  
> 状态：**已完成并合并至 `dev`**

---

## Task 1：修复侧栏 Agents 退出重开后 `recent` 绑定串联（Bug 1）

- [x] **1.1 补齐/更新复现测试**
  - 文件：`src/app/state/pane/tests.rs`、`src/app/update/pane/runtime_tests.rs`
  - 用例：
    1. 更新 `update_pane_agent_preserves_override_across_kind_change` → 断言跨 `AgentKind` 切换时清空 `terminal_agent_title`（含 `recent` `AgentPromptRef`）。
    2. 新增测试：Agent 绑定 `recent` 后退出到 shell（保留 `exited` 占位），再在同一窗格打开同种类或不同种类的新 Agent（模拟打开其他有对话的 Agent），断言 `terminal_agent_title` 被清空、`agent_prompt_pair_state` 返回 `None`、挂起的 `agent_title_sync` 被清理。
    3. 新增/确认回归测试：同一运行中 Agent 内部切换 `session_id`（`sync_pane_agent_session` / `commit_selected_agent_session` / `OSC 777;lx-session`）时 `terminal_agent_title` 保持不变；应用重启恢复（`was_exited == false` 且同 `kind`）时 `terminal_agent_title` 保持不变。
- [x] **1.2 修改 `update_pane_agent`**
  - 文件：`src/app/update/pane/runtime.rs`（`update_pane_agent` 的 `Some(next)` 分支）
  - 当 `was_exited || previous_kind.is_some_and(|prev| prev != next.kind) || title_kind != next.kind` 时清空 `pane.terminal_agent_title = None`，并在清掉后调用 `super::super::clear_pending_agent_title_sync_if_unbound(state)`。
- [x] **1.3 运行受影响单测**
  - `cargo test app::state::pane::tests app::update::pane::runtime_tests app::update::agent_title`

---

## Task 2：修复外部 CLI Agent 新建会话后侧栏 `title` 残留并兼容无 `title`（Bug 2）

- [x] **2.1 补齐复现测试**
  - 文件：`src/agent_session/matcher/tests.rs`、`src/event/agent_session/tests.rs`、`src/app/update/bind_session/tests.rs`
  - 用例：
    1. **Claude Level 1 PID 切换无标题新会话**：`pid_session` 变为新 ID 且 `sessions` 中该 ID 无标题（或未出现），断言 `SessionBindingUpdate.title == None`（绝不继承旧 `current_title`），应用后侧栏 `bound_session_title` 为 `None`（渲染 `(no title)`）。
    2. **Level 1 argv 切换无标题会话**：同上，不继承旧 `current_title`。
    3. **OpenCode / Codex / Claude / Antigravity OSC 回落默认标题**：窗格先有具体 OSC 标题与已绑定会话，随后 OSC 回到默认品牌标题（`"OpenCode"` / `"Codex"` / `"Claude Code"` / `"Antigravity"`）或空串，断言产出 `session_id: None` 解绑指令，应用后 `pane.terminal_agent_session == None`（即使原绑定 `manual == true` 也应解绑）。
    4. **边沿防误触发**：从未有过具体 OSC 标题的窗格（始终为 `"Codex"` 或 `None`）即使已绑定会话，也不触发解绑；`inflight_sync == true` 期间发生的 OSC 回落边沿在下一轮同步时仍会被消费。
    5. **同会话标题更新边界**：`sessions` 中明确找到同 `session_id` 且 `title == None` 时允许清空旧标题；若同 `session_id` 未出现在 `sessions` 列表中（超窗口），不误清旧标题。
- [x] **2.2 改造匹配器协议与匹配逻辑**
  - 文件：`src/agent_session/matcher.rs`
  - `PaneProbeInput` 新增 `pub osc_reset_to_default: bool`。
  - `SessionBindingUpdate.session_id` 改为 `Option<String>`（`None` 表示解绑）。
  - 新增 `lookup_session_title` 区分“命中但无标题”与“未命中”；修复 Level 1 / Level 2 / Level 2.5 / Level 3，支持无标题兼容与 OSC 重置解绑。
- [x] **2.3 更新事件层追踪与状态应用**
  - 文件：`src/event/agent_session.rs`
  - `AgentSessionTracker` 新增 `pending_osc_reset: HashSet<PaneId>`（并在 `clear_pane` / `retain_panes` / `has_pane` 中维护）。
  - `maybe_schedule_sync` 检测 `prev_osc_norm.is_some() && next_osc_norm.is_none()` 边沿写入 `pending_osc_reset`，构建 `PaneProbeInput` 时消费写入 `osc_reset_to_default`。
  - `apply_sync_updates` 按 `Option<String>` 分派 `sync_pane_agent_session` 或 `clear_pane_agent_session_from_sync`。
  - 文件：`src/app/update/bind_session.rs`
  - 调整 `sync_pane_agent_session` 同会话分支支持 `None` 覆写；新增 `clear_pane_agent_session_from_sync` 并在 `src/app/update/mod.rs` 重导出。
- [x] **2.4 运行受影响单测**
  - `cargo test agent_session event::agent_session app::update::bind_session`

---

## Task 3：修复后台任务面板 `External` 展开工具大折叠自动隐藏并对齐块级视口锚定（Bug 3）

- [x] **3.1 补齐复现测试**
  - 文件：`src/app/update/chat/tests/hybrid.rs`、`src/app/update/chat/viewport_task.rs`（对应测试模块）
  - 用例：
    1. 在 `External` run 中展开工具大折叠（`ToolSummary`）、单个工具卡片（`Tool`）、思考块（`Thinking`）与长用户消息（`UserMessage`），再调用 `apply_external_runs_loaded` 传入全新重建的 `Vec<ExternalAgentRunView>`，断言全部 5 项折叠/视图状态及 `available_models` 均完整保留，大折叠不会自动收起。
    2. 在 `External` 详情区处于非贴底阅读位置时展开/收起大折叠，执行 `resolve_task_external_visible`，断言通过块级 `anchor_before` / `anchor_row` 正确补偿 `external_scroll`，锚定行保持稳定。
- [x] **3.2 抽取 `preserve_run_view_state` 与 `replace_runs`**
  - 文件：`src/app/state/lx/hybrid.rs`
  - 抽取 `preserve_run_view_state(existing, next)` 供 `upsert_run` 与新增的 `replace_runs` 共用。
  - 文件：`src/app/update/chat/hybrid.rs`
  - 将 `apply_external_runs_loaded` 中的 `target.lx.external_agents.runs = runs;` 替换为 `target.lx.external_agents.replace_runs(runs);`。
- [x] **3.3 补齐 `External` 块级视口锚定**
  - 文件：`src/app/state/lx/task.rs`：`TaskPage` 新增 `pub external_rows_dirty: bool`。
  - 文件：`src/app/update/chat/hybrid_page.rs`、`src/app/update/chat/hybrid.rs`：折叠切换、列表重载、单条更新、切换选中项时置 `page.external_rows_dirty = true`。
  - 文件：`src/ui/main_content/lx/task/external.rs`：新增 `anchor_before` / `anchor_row`（复用 `detail::anchor_before` / `detail::anchor_row`）。
  - 文件：`src/app/update/chat/viewport_task.rs`：在 `resolve_task_external_visible` 中接入 `anchor_before` → `detail_rows` → `anchor_row` 补偿并复位 `external_rows_dirty`。
- [x] **3.4 运行受影响单测**
  - `cargo test hybrid viewport_task external`

---

## Task 4：修复消息列表点击 `external` 卡片误开 `subagent` 后台管理（Bug 4）

- [x] **4.1 补齐复现测试**
  - 文件：`src/ui/main_content/lx/history/tests/cards.rs`
  - 用例：
    1. 独立 `hybrid_agent`（`spawn` / `wait` 等）卡片点击外部实例链接行，断言 `card_target_at` 返回 `Some(CardTarget::OpenExternalAgent { agent_id })`，且 `snapshot.cards` 中不存在同行的 `CardKind::AgentLink`。
    2. 合并组内的连续 `hybrid_agent` 卡片点击外部实例链接行，同样断言返回 `Some(CardTarget::OpenExternalAgent { agent_id })`。
    3. 经 `toggle_lx_card` 触发后断言 `task.tab == TaskTab::External` 且 `external_agents.selected_id == Some(agent_id)`（而非 `TaskTab::Agents`）。
- [x] **4.2 修复 `agent_links_with_group`**
  - 文件：`src/ui/main_content/lx/history/tool.rs`（L689-703）
  - 移除 `Some(ToolDetailView::Hybrid(view))` 分支，确保 `agent_links_with_group` 仅返回 `Subagent` 链接，`Hybrid` 链接仅经 `external_agent_links_with_group` 登记为 `CardKind::ExternalAgentLink`。
- [x] **4.3 运行受影响单测**
  - `cargo test ui::main_content::lx::history::tests::cards`

---

## Task 5：最终校验

- [x] 运行 `cargo fmt --check`
- [x] 运行 `cargo clippy --all-targets -- -D warnings`
- [x] 运行受影响全部单元与集成测试确认无回归

---

## Task 6：Review 审查问题修复（对应 `review.md` P1–P3）

- [x] **6.1 [P1-1] `apply_polled_pane_agent` 同类 Agent 快重启清空 `terminal_agent_title`**
  - 文件：`src/event/session.rs`、`src/event/agent_session/tests.rs`
  - 在 `pid_replaced && prev_same_kind` 且 `!keep_matching_lx_session` 分支清空 `terminal_agent_title` 并清理挂起的 `agent_title_sync` 与旧条目浮层；补齐复现单测。
- [x] **6.2 [P1-2] `collapse_sticky_summary` 收起 `TaskExternal` 置顶大折叠头置 `external_rows_dirty = true`**
  - 文件：`src/app/update/chat/sticky.rs`、`src/app/update/chat/tests/viewport_anchor.rs`
  - 在 `StickyTargetSurface::TaskExternal` 分支补置 `page.external_rows_dirty = true`；补齐复现单测。
- [x] **6.3 [P2-1] `apply_sync_updates` 对解绑更新放宽 `expected_pid == None`**
  - 文件：`src/event/agent_session.rs`、`src/event/agent_session/tests.rs`
  - 允许 `update.session_id.is_none() && update.expected_pid.is_none()` 通过，避免在途首次探测到 PID 丢弃 OSC 重置边沿；补齐复现单测。
- [x] **6.4 [P2-2] `resolve_task_external_visible` 补齐二次 `ready_view` 校准与短内容自动跟随**
  - 文件：`src/app/update/chat/viewport_task.rs`、`src/app/update/chat/tests/viewport_anchor.rs`
  - 对齐 `resolve_task_btw_visible` / `resolve_task_agents_visible` 的 `should_follow` 与 `prev_follow != should_follow || prev_scroll != next_scroll` 二次校准；补齐复现单测。
- [x] **6.5 [P2-3] `sync_external_window_active` 切实例重置滚动状态 & `select_task_external` 置 `external_rows_dirty`**
  - 文件：`src/app/update/chat/hybrid.rs`、`src/app/update/chat/tests/viewport_anchor.rs`
  - `selected_id` 变更时重置 `external_scroll = 0`、`external_follow = true`、`external_rows_dirty = true`；补齐复现单测。
- [x] **6.6 [P3-1] `normalize_osc_title` 扩展 Claude Braille spinner 字符集至 `'⠁'..='⣿'`**
  - 文件：`src/agent_session/matcher.rs`、`src/agent_session/matcher/tests.rs`
  - 补齐 `'⠁ Claude Code'` 归一化单测。
- [x] **6.7 [P3-2] 文档与测试断言补齐并完成最终校验**
  - 同步 `design.md` / `task.md` / `review.md`，并在 `src/app/update/pane/runtime_tests.rs` 补齐 `agent_prompt_pair_state` 断言；运行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及受影响全量单测。
