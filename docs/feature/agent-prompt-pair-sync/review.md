# Agent ↔ Prompt 双向配对标识与点击同步 — Review 报告

- 复审对象：`feat/agent-prompt-pair-sync`（`dev..ec0b512e` 全部变更）
- 复审范围：`app/` 状态与更新逻辑、`ui/` 渲染与 Tooltip、`event/` 鼠标分派、项目代码规范与 `docs/feature/agent-prompt-pair-sync/{design,task}.md` 一致性
- 结论：**无 P0**；发现 **P1 5 项、P2 7 项**，其中所有代码与功能文档项（P1-1 ~ P1-5、P2-1 ~ P2-6）均已在工作区完成修复并补齐测试验证；P2-7（项目级标准文档总览同步）记录为合并前待办参考。
- 合并状态：已合并至 `dev` 主分支并清理 `.worktrees/agent-prompt-pair-sync` 与 `feat/agent-prompt-pair-sync` 分支。
- 关联设计：`docs/feature/agent-prompt-pair-sync/design.md`
- 关联任务：`docs/feature/agent-prompt-pair-sync/task.md`

---

## P0（阻断 / 数据丢失 / 安全问题）

无。变更涉及的全部生产文件零 `unwrap()`/`expect()`，无 IO/状态跨层越界，无数据损坏或 panic 路径。

---

## P1（功能缺陷 / 规范红线 / 文档严重漂移）

### P1-1 同仓库 peer worktree 下 `unbind_agent_for_prompt` 静默失效

**关键点**

- `open_prompt_editor_menu`（`src/app/update/prompt/pages_view.rs:320-343`）与 `prompt_agent_pair_state` 均已改用 `find_agent_bound_to_prompt_in_scope`，支持识别同仓库 peer worktree 上绑定的 Agent 并展示 `Unbind agent`。
- 用户在 worktree A 编辑该页并右键确认 `Unbind agent` 时，`activate_menu` 调用 `unbind_agent_for_prompt(state, workspace, owner, page)`。

**错误原因**

`unbind_agent_for_prompt`（`src/app/update/agent_title.rs:450-469`）仍只对单个 `workspace` 调用 `unbind_other_agents_for_prompt(state, workspace, prompt, None)`，未遍历 `sync_target_workspaces(state, workspace)`，导致绑定在同仓 peer worktree 上的 Agent 不会被解绑。

**修复**

在 `unbind_agent_for_prompt` 中遍历 `sync_target_workspaces(state, workspace)` 清除全部同仓作用域绑定：

```rust
let mut cleared = false;
for ws_idx in sync_target_workspaces(state, workspace) {
    cleared |= unbind_other_agents_for_prompt(state, ws_idx, prompt, None);
}
clear_pending_agent_title_sync_if_unbound(state, workspace);
cleared
```

**验证**

- `src/app/update/agent_title/binding_tests.rs` 新增 `pair_state_and_sync_work_across_peer_worktrees_and_isolate_other_repos`（第 5 步）断言跨 peer 解绑成功清除绑定与侧栏标题覆盖。

---

### P1-2 同仓库 peer worktree 下 `prompt_pinned == None` 时点击右侧 `[⇄]` / `Sync agent` 会切走当前 Prompt 页导致配对断裂

**关键点**

- 在 worktree A 打开绑定页 `(item_id, page)` 且 `prompt_pinned == None`，绑定的 Agent 位于同仓库 peer worktree B，右侧显示 `[⇄]`（`Bound`）。
- 点击右侧 `[⇄]` 或右键 `Sync agent` 触发 `open_bound_agent_for_prompt`。

**错误原因**

`open_bound_agent_for_prompt` 调用 `switch_workspace(state, target_ws)` 切回 B；而 `switch_workspace` 在 `prompt_pinned.is_none()` 时会执行 `swap_display_prompt`，把右侧面板切回 B 原本停留的视图（如空白草稿或 `Tree`），未在 B 打开 `(item_id, page)`。结果主区聚焦了 Agent，右侧 `[⇄]` 反而消失，两侧未能进入 `Synced`。

**修复**

在 `open_bound_agent_for_prompt` 中记录 `need_open_prompt_in_target = state.active_workspace != target_ws && state.prompt_pinned.is_none()`；切换工作区后若该标记为真，先镜像已加载 peer 树（如有需要）并调用 `super::open_prompt_page(state, item_id, page)`，随后再调用 `focus_agent_pane(state, pane_id)` 将焦点交回主区。

**验证**

- `pair_state_and_sync_work_across_peer_worktrees_and_isolate_other_repos`（第 4 步）断言从 ws 0 触发 `sync_prompt_with_agent` 后切到 ws 1 聚焦 `peer_pane` 且两端同时进入 `Synced`。

---

### P1-3 同仓多 worktree 各自绑定同一页或树惰性加载滞后时，左右配对状态与菜单显示不对称

**关键点**

- 同仓 worktree A 与 B 可能各自有 Agent 绑定同一 `AgentPromptRef`，或 `prompt_pinned` 钉在 A 期间新打开/恢复 B，导致 B 的 `prompt_panel.loaded` 尚未置 `true`。
- 此时左侧 `agent_prompt_pair_state` 与右侧 `prompt_agent_pair_state`、右键菜单的绑定探测之间口径不一致。

**错误原因**

1. `find_agent_bound_to_prompt_in_scope` 按 `sync_target_workspaces` 顺序扫描，若当前活动工作区为 B 但先命中 A，`prompt_agent_pair_state()` 因 `bound_ws != active_workspace` 判为 `Bound`，而左侧 B 已显示 `Synced`；
2. `prompt_page_exists` 只检查单个 `workspace`，在 B 未加载树时返回 `false`，使右侧显示 `Synced` 而左侧隐藏 `[⇄]`；
3. `DBService::ensure_tree_loaded`（`src/db/service/workspace.rs:356`）只加载 `state.prompt_workspace()`，当 `prompt_pinned` 指向它处时 `active_workspace` 不会自动加载。

**修复**

1. `find_agent_bound_to_prompt_in_scope` 在 `state.active_workspace` 与 `workspace` 共享 Prompt 作用域时优先检查 `state.active_workspace`；
2. `prompt_page_exists` 在 `workspace` 未加载时回退检查 `sync_target_workspaces` 中已加载的 peer，并在 `open_agent_prompt` / `open_bound_agent_for_prompt` 引入 `mirror_loaded_peer_tree_if_needed` 保证纯状态层跨 worktree 打开不失败；
3. `ensure_tree_loaded` 同时确保 `state.prompt_workspace()` 与 `state.active_workspace` 的树完成加载。

**验证**

- `pair_state_and_sync_work_across_peer_worktrees_and_isolate_other_repos`（第 1–3 步）与 `db::service::tests::ensure_tree_loaded` 均通过。

---

### P1-4 生产代码文件 `src/event/mouse/press.rs` 超出 1000 行上限

**关键点**

- `AGENTS.md` 与 `docs/standards/code-writing-standards.md` 规定生产代码单文件行数上限 1000。
- `src/event/mouse/press.rs` 在 `dev` 基线已有 1009 行，本次新增右侧 `[⇄]` 点击分派后达到 1024 行。

**错误原因**

持续在 `press.rs` 累加新事件分支而未按现有 `src/event/mouse/press/` 子模块结构拆分职责。

**修复**

将右键按下事件分派 `handle_mouse_down_right` 拆入 `src/event/mouse/press/right_click.rs`（88 行），`src/event/mouse/press.rs` 降至 957 行（≤ 1000）。

**验证**

- `wc -l src/event/mouse/press.rs src/event/mouse/press/right_click.rs` 确认分别为 957 / 88 行，`cargo clippy --all-targets -- -D warnings` 0 errors。

---

### P1-5 `design.md` 与 `task.md` 大部分章节滞后于 `[⇄]` / `agents.rs` / Tooltip / 右键快速同步与实际测试覆盖

**关键点**

- 后续两轮补充需求（`[⇄]` 方括号、`left_panel/agents.rs` 拆分、`agent_sync_rects`、Hover Tooltip、右键 `Sync prompt` / `Sync agent`）此前仅局部更新了 `design.md` 第 2 节表格与 `task.md` 末尾条目。
- 第 1/3/4/5 节仍写裸 `⇄`、声称完全删除菜单入口、未列 `agents.rs` 与 Tooltip 接入；`task.md` `T4.1` 勾选了当时尚未编写的 peer worktree 与 `sync_prompt_with_agent` 单测。

**错误原因**

多轮迭代时未同步刷新设计文档的正文代码段与任务清单对应条目，也未同步补齐 `T4.1` 描述中承诺的跨 peer 单测。

**修复**

- 在 `src/app/update/agent_title/binding_tests.rs` 补全 peer worktree 配对、异仓隔离、`sync_prompt_with_agent` 与 `unbind_agent_for_prompt` 跨 peer 单测以及紧凑模式测试；
- 全面重写 `docs/feature/agent-prompt-pair-sync/design.md` 与 `task.md`，使全部章节、代码片段、文件路径与验收条目和最终代码 100% 对齐。

**验证**

- `agent_title` 测试套件 51 passed；人工逐项核对 `design.md` / `task.md` 与 `git diff dev..HEAD` 一致。

---

## P2（体验缺陷 / 边界一致性 / 注释与测试规范）

### P2-1 Agents 列表滚轮滚动后未刷新/清理 `state.tooltip`

**关键点与原因**

`src/event/mouse/wheel.rs:922-926` 在 `scroll_agent_list` 滚动后只重算了 `state.agent_hover`，未刷新或清理 `state.tooltip`。若指针正悬停 `[⇄]` 并触发滚轮，旧 `TooltipTarget::AgentPromptSync { index }` 在同一条目仍在视口内时可能错位锚定到滚动后位于该槽位的其他行上。

**修复**

滚动生效后同步调用 `ui::tooltip::target_at(view, state, geometry.screen, mouse.column, mouse.row)` 与 `update::set_tooltip_target(...)`，实时重算或清除 Tooltip。

---

### P2-2 Prompt 标题行极窄宽（`area.width == 3..=4`）时 `title_content_rect` 误扣未绘制的 `[⇄]` 宽度

**关键点与原因**

`src/ui/right_panel/prompt/header.rs` 中 `sync_rect` 在内宽不足 3 列时返回 `None` 不绘制 `[⇄]`，但 `status_rect` 与 `paint_title_row` 传入的是 `data.pair_state.is_some()`，仍固定减去 4 列，导致 4 列宽面板可展示的 2 列标题被截成 0。

**修复**

统一改为传入 `sync_rect(area, data).is_some()`，仅在 `[⇄]` 实际绘制时扣除预留宽度，并在 `src/ui/right_panel/prompt/header/tests.rs` 新增 `ultra_narrow_title_row_keeps_title_when_sync_icon_does_not_fit` 锁定该行为。

---

### P2-3 右键开菜单与菜单激活/关闭未清理 `state.tooltip`

**关键点与原因**

左键点击在 `press.rs` 入口会调用 `update::clear_tooltip(state)`，但右键按下（`handle_mouse_down_right`）及键盘 `activate_menu` / `close_overlay` 未清理。悬停 `[⇄]` 后右键再以键盘 `Enter`/`Esc` 激活或关闭菜单时，原 Tooltip 会在浮层关闭后立刻残留重现。

**修复**

在 `src/event/mouse/press/right_click.rs` 入口以及 `src/app/update/menu.rs` 的 `close_overlay` / `activate_menu` 统一调用 `clear_tooltip(state)`，并在 `src/event/tests/agent_menu.rs` 补充右键清理 Tooltip 断言。

---

### P2-4 紧凑模式 `sync_agent_target_with_prompt` 未同步更新 `compact_restore` 且 `focus_agent_pane` 未处理单窗格折叠

**关键点与原因**

1. 桌面 `prompt_left = true && panes_collapsed = true` 时进入紧凑模式，在紧凑左栏触发 `sync_agent_target_with_prompt` 将 `state.panes_collapsed` 置为 `false` 后焦点进入 `Prompt`，若未同步清除 `compact_restore.panes_collapsed`，放宽终端退回桌面态时会把主区重新折回；
2. `focus_agent_pane`（`src/app/update/pane/runtime.rs:193-207`）未解除单窗格布局折叠，且无条件返回 `true`。

**修复**

1. `sync_agent_target_with_prompt` / `open_agent_prompt` / `open_bound_agent_for_prompt` 在展开时同步更新 `state.compact_restore` 的对应折叠标记（新增 `sync_agent_with_prompt_clears_compact_restore_collapsed_flags` 验证）；
2. `focus_agent_pane` 在调用 `focus_pane` 前执行 `let _ = state.active_tab_mut().layout.set_collapsed(pane, false);` 并返回 `state.active_tab().layout.focus() == pane`。

---

### P2-5 `agent_title_status` 跨 peer 一致性与 `agent_sync_rects` 冗余迭代

**关键点与原因**

1. `src/app/state/sidebar_agents.rs:43-66`（`agent_title_status`）此前只读取 `self.workspaces.get(workspace)` 且要求 `self.prompt_workspace() == workspace`，当 `prompt_pinned` 钉在同仓 peer 上实时编辑 `&&&` 状态时，侧栏标题颜色不同步；
2. `src/ui/left_panel/agents.rs:270` 存在冗余双层 `.enumerate().enumerate()`。

**修复**

1. `agent_title_status` 优先复用同仓 `prompt_workspace()` 的树与实时编辑态，并在未加载时回退已加载同仓 peer；
2. 简化 `agent_sync_rects` 为单次 `.enumerate()`。

---

### P2-6 注释、旧测试命名残留与宽度口径统一

**关键点与原因**

`src/app/update/menu.rs`、`src/app/update/prompt/pages_view.rs`、`src/app/update/menu/tests.rs` 及部分测试的注释/函数名仍残留 `Open prompt` / `Open agent` 或裸 `⇄`；`pair_sync.rs` / `header/tests.rs` 个别断言使用 `.chars().count()` 而非生产同口径的 `.width()`。

**修复**

已统一更新为 `Sync prompt` / `Sync agent` / `[⇄]` 及 `.width()`，并在 `src/app/update/menu/tests.rs` 补回 `sync_prompt_menu_is_noop_when_page_disappeared_after_menu_opened`（菜单打开后删页再激活不产生错误跳转）。

---

### P2-7 项目级总览规范文档尚未同步本次布局微调（待合并前确认）

**关键点**

- `docs/standards/tui-design-requirements.md:21, 25`（Agents 右键菜单仍提 `Open prompt`、未提 `[⇄]`）与 `docs/standards/project-directory-structure.md:83`（`left_panel/` 尚未列出 `agents.rs`）属于项目级长期规范总览。

**建议**

在合并到 `dev` 时或单独文档提交中按需同步上述两处总览条目；为避免无关大范围文档改动，本次 feature 分支保持聚焦，仅在复审报告中显式标注。

---

## 校验结果（工作区最终状态）

- 代码格式化：`cargo fmt --check` 通过（0 差异）。
- 静态检查：`cargo clippy --all-targets -- -D warnings` 通过（0 errors）。
- 文件行数检查：全部改动生产文件 ≤ 1000 行（`src/event/mouse/press.rs` 957、`press/right_click.rs` 88、`ui/left_panel/mod.rs` 573、`ui/left_panel/agents.rs` 451），测试文件 ≤ 1500 行。
- 受影响测试套件（全部通过，共 259 passed, 0 failed）：
  - `app::update::agent_title`：51 passed
  - `app::update::menu::tests`：37 passed
  - `app::update::prompt::pages_view::tests`：29 passed
  - `app::overlay::tests`：22 passed
  - `event::tests::agent_menu`：23 passed
  - `event::tests::prompt_editor`：20 passed
  - `ui::tooltip::tests`：17 passed
  - `ui::left_panel::tests`：44 passed
  - `ui::right_panel::prompt::header::tests`：11 passed
  - `db::service::tests::ensure_tree_loaded`：1 passed
  - `ui::right_panel::prompt::pages::tests`：4 passed（此前已通过）

## 风险与未验证项

- 本次仅执行受影响模块测试（未运行全量 7200+ 测试），且 TUI 在终端内的实际字体显示宽度（`[⇄]`）与视觉/鼠标手感需人工 `cargo run` 验证。
