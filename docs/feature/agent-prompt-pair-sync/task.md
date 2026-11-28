# Agent ↔ Prompt 双向配对标识与点击同步 — 任务清单

> **执行前置条件**：本清单与 `design.md` 经用户审核确认后，再在 `.worktrees/agent-prompt-pair-sync` 新建 git 工作区并执行实现、测试与提交。

---

## Phase 0：工作区与 MCP 准备

- [x] **T0.1** 在 `.worktrees/agent-prompt-pair-sync` 创建独立 git worktree 与分支（如 `feat/agent-prompt-pair-sync`），并切入工作区执行后续任务。
- [x] **T0.2** 对新建工作区初始化 `codegraph` / `codebase-memory-mcp` 索引（如未自动覆盖），确保开发与重构阶段可正常使用代码图谱。

---

## Phase 1：核心状态查询与同步逻辑（`app/`）

- [x] **T1.1** 在 `src/app/state/sidebar_agents.rs` 新增 `AgentPromptPairState`（`Bound` / `Synced`），并在 `src/app/state.rs` 导出。
- [x] **T1.2** 在 `src/app/update/agent_title.rs`：
  - 将 `workspaces_share_prompt_scope` 提升为 `pub(crate)`；
  - 新增 `find_agent_bound_to_prompt_in_scope(state, workspace, prompt)`（先查当前工作区，再查同仓库 peer worktree）；
  - 更新 `open_bound_agent_for_prompt` 复用 `find_agent_bound_to_prompt_in_scope`；
  - 新增 `sync_agent_with_prompt(state, index) -> bool`（展开主区 + 聚焦目标 Agent 窗格 + 调用 `open_agent_prompt` 展开并聚焦右侧绑定 Prompt 页）；
  - 新增 `sync_prompt_with_agent(state) -> bool`（读取当前 `Editor` 页并调用 `open_bound_agent_for_prompt`）。
  - 在 `src/app/update.rs` 导出 `sync_agent_with_prompt`、`sync_prompt_with_agent`、`find_agent_bound_to_prompt_in_scope`、`workspaces_share_prompt_scope`。
- [x] **T1.3** 在 `src/app/state/sidebar_agents.rs` 实现两个对称的只读查询方法：
  - `AppState::agent_prompt_pair_state(&self, workspace, tab, pane, kind) -> Option<AgentPromptPairState>`
  - `AppState::prompt_agent_pair_state(&self) -> Option<AgentPromptPairState>`

---

## Phase 2：视觉样式、常量与两端渲染/命中（`ui/`）

- [x] **T2.1** 在 `src/ui/text/workspace.rs` 新增 `pub const AGENT_PROMPT_SYNC_ICON: &str = "[⇄]";`，移除 `MENU_PAGE_OPEN_AGENT`。
- [x] **T2.2** 在 `src/ui/style.rs` 新增语义样式 Token：
  - `agent_prompt_synced()`（`Color::Magenta` + `BOLD` + 移除 `DIM`）
  - `agent_prompt_bound()`（`text()`，同未打开 `[rec]`）
  - `agent_prompt_bound_on_border()`（`Color::Reset` + 移除 `DIM`/`BOLD`，边框分割线上与未打开 `[rec]` 同色）
- [x] **T2.3** 更新 `src/ui/left_panel/mod.rs`（注意单文件不超过 1000 行，必要时拆分 `agents.rs`）：
  - `AgentListItem` 新增 `pair_state: Option<AgentPromptPairState>`；
  - `agent_list_items` 第 2 行在 `pair_state.is_some()` 时于最右侧绘制 `⇄`，宽度不足优先截断标题，悬停保持高亮底色并保留 `⇄` 前景色；
  - 新增 `agent_sync_at(view, state, column, row) -> Option<usize>`，并在 `src/ui/mod.rs` 导出。
- [x] **T2.4** 更新 `src/ui/right_panel/prompt/header.rs` 与 `frame.rs`：
  - `TitleRowData` 新增 `pair_state: Option<AgentPromptPairState>`；
  - 新增 `sync_rect(area, data) -> Option<Rect>` 与 `title_content_rect(area, has_sync) -> Rect`；
  - `status_rect` 与 `paint_title_row` 统一使用 `title_content_rect` 避让最右侧 `⇄`（含 1 列间隔）；
  - `paint_title_row` 在 `sync_rect` 绘制 `⇄`（`Synced` 品红加粗 / `Bound` `agent_prompt_bound_on_border`）；
  - `frame.rs` 的 `TitleSource::Editor` 携带 `pair_state`，并新增 `prompt_sync_rect` 与 `prompt_sync_at`。

---

## Phase 3：鼠标点击分派与右键菜单清理（`event/` & `menu`）

- [x] **T3.1** 更新 `src/event/mouse/hit.rs`（`handle_sidebar_press`）：在 `agent_target_at` 之前拦截 `agent_sync_at`，触发 `update::sync_agent_with_prompt`，同步刷新 `ensure_workspace_visible` / `reveal_active_tab` / `*dirty = true`。
- [x] **T3.2** 更新 `src/event/mouse/press.rs`：在右侧标题行点击分支中优先于 `prompt_title_at` 拦截 `prompt_sync_at`，触发 `update::sync_prompt_with_agent`，同步刷新 `ensure_workspace_visible` / `reveal_active_tab` / `*dirty = true`。
- [x] **T3.3** 清理右键菜单：
  - `src/app/update/menu.rs`：`open_agent_menu` 移除 `MenuCommand::OpenPrompt`；`activate_menu` 移除 `OverlayTarget::Agent` 的 `OpenPrompt` 分支与 `OverlayTarget::PromptPage` 的 `OpenBoundAgent` 分支；
  - `src/app/update/prompt/pages_view.rs`：`open_prompt_editor_menu` 移除 `MenuCommand::OpenBoundAgent`（保留 `UnbindBoundAgent`），并用 `find_agent_bound_to_prompt_in_scope` 统一判断绑定；
  - `src/app/overlay.rs` 与 `src/ui/overlay/menu.rs`：移除 `MenuCommand::OpenBoundAgent`。

---

## Phase 4：单元测试与集成测试

- [x] **T4.1** **状态查询与点击同步测试**（`src/app/update/agent_title/binding_tests.rs` 或新增子测试）：
  - 未绑定 Agent / 未绑定 Prompt 页 → `pair_state == None`；
  - 已绑定但两侧未对齐（不同 Tab / 不同聚焦窗格 / 右侧折叠 / 右侧在 Todo 或 Tree 或 Pages / 紧凑模式 / 主区折叠）→ `Bound`；
  - 两侧同时打开且配对（含同仓库 peer worktree）→ `Synced`；不同仓库同 id → 不误判为 `Synced`；
  - `sync_agent_with_prompt`：点击非当前 Agent 的 `⇄`，主区切到目标 Agent、右侧展开并打开绑定页、焦点落到 Prompt 编辑器、两侧变为 `Synced`；
  - `sync_prompt_with_agent`：点击 Prompt 标题行 `⇄`，切回目标工作区/Tab/窗格、展开主区、焦点落到 Agent 窗格、两侧变为 `Synced`。
- [x] **T4.2** **UI 渲染与命中测试**：
  - `src/ui/left_panel/tests/`：验证第 2 行最右渲染 `⇄`、`Synced` 为品红加粗、`Bound` 为默认前景、悬停保留灰底与前景色、窄宽截断标题但保留 `⇄`、滚动条存在时 `⇄` 左移 1 列且 `agent_sync_at` 精准命中（第 1 行与未绑定行不命中）。
  - `src/ui/right_panel/prompt/header/tests.rs`：验证标题分割线最右渲染 `⇄`、`Synced` 品红加粗、`Bound` 清除 `DIM/BOLD`、`sync_rect` 与 `status_rect` 在常规/窄宽下互不重叠。
- [x] **T4.3** **鼠标端到端与右键菜单回归测试**：
  - 更新现有断言 Agent 右键菜单 `OpenPrompt` 与 Prompt 编辑器菜单 `OpenBoundAgent` 的测试（断言两者已移除，且 `UnbindBoundAgent`、工作区/窗格/Todo 的 `OpenPrompt` 仍保留）；
  - 在 `src/event/tests/` 新增端到端鼠标左键点击左侧 `⇄` 与右侧 `⇄` 触发即时同步的测试。

---

## Phase 5：校验、提交与合并询问

- [x] **T5.1** 执行精确验证：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块 `cargo test`（随后运行相关集成测试确认无回归）。
- [x] **T5.2** 在 worktree 分支提交代码（含设计文档、实现与测试）。
- [x] **T5.3** 补充需求：为同步图标添加 `[⇄]` 方括号包裹、拆分 `src/ui/left_panel/agents.rs`、接入两侧 `[⇄]` 悬停 Tooltip（`AgentPromptSync { index }` / `PromptAgentSync`）与对应渲染/命中/tooltip 测试。
- [x] **T5.4** 补充需求：在 Agents 条目右键菜单（`Sync prompt` / `MenuCommand::SyncBoundPrompt`）与 Prompt 编辑器右键菜单（`Sync agent` / `MenuCommand::SyncBoundAgent`）添加快速同步菜单项，并补全单元与端到端测试。
- [ ] **T5.5** 向用户汇报结果并询问是否合并到主分支。
