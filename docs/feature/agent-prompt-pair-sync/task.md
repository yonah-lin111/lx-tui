# Agent ↔ Prompt 双向配对标识与点击同步 — 任务清单

> **执行前置条件**：本清单与 `design.md` 经用户审核确认后，在 `.worktrees/agent-prompt-pair-sync` 新建 git 工作区执行实现、测试、Review 修复与提交。

---

## Phase 0：工作区与 MCP 准备

- [x] **T0.1** 在 `.worktrees/agent-prompt-pair-sync` 创建独立 git worktree 与分支 `feat/agent-prompt-pair-sync`，切入工作区执行任务。
- [x] **T0.2** 对新建工作区初始化 `codegraph`（`codegraph init -i`）与 `codebase-memory-mcp`（`index_repository`）索引。

---

## Phase 1：核心状态查询与同步逻辑（`app/`）

- [x] **T1.1** 在 `src/app/state/sidebar_agents.rs` 新增 `AgentPromptPairState`（`Bound` / `Synced`），并在 `src/app/state.rs` 导出。
- [x] **T1.2** 在 `src/app/update/agent_title.rs`（`src/app/update.rs` 通过 `pub use agent_title::*;` 自动导出）：
  - 将 `workspaces_share_prompt_scope` 与 `sync_target_workspaces` 提升为 `pub(crate)`；
  - 新增 `find_agent_bound_to_prompt_in_scope(state, workspace, prompt)`（优先当前活动工作区，再查同仓库 peer worktree）；
  - 更新 `open_bound_agent_for_prompt` 复用 `find_agent_bound_to_prompt_in_scope` 并补齐跨 worktree 未钉住时的目标页同步打开；
  - 新增 `sync_agent_with_prompt(state, index)`、`sync_agent_target_with_prompt(state, workspace, tab, pane, kind)` 与 `sync_prompt_with_agent(state)`；
  - 更新 `unbind_agent_for_prompt` 支持跨同仓库 peer worktree 清除绑定。
- [x] **T1.3** 在 `src/app/state/sidebar_agents.rs` 实现 `AppState::agent_prompt_pair_state` 与 `AppState::prompt_agent_pair_state`，并将 `agent_title_status` 对齐同仓共享与未加载 peer 回退。

---

## Phase 2：视觉样式、常量与两端渲染/命中（`ui/`）

- [x] **T2.1** 在 `src/ui/text/workspace.rs` 新增 `AGENT_PROMPT_SYNC_ICON = "[⇄]"`、`MENU_AGENT_SYNC_PROMPT`、`MENU_PAGE_SYNC_AGENT`，移除 `MENU_PAGE_OPEN_AGENT`。
- [x] **T2.2** 在 `src/ui/style.rs` 新增 `agent_prompt_synced()`、`agent_prompt_bound()`、`agent_prompt_bound_on_border()`。
- [x] **T2.3** 将 Agents 分区从 `src/ui/left_panel/mod.rs` 拆出至 `src/ui/left_panel/agents.rs`（并在 `src/ui/mod.rs` 重导出）：
  - `AgentListItem` 新增 `pair_state: Option<AgentPromptPairState>`；
  - `agent_list_items` 第 2 行右对齐绘制 `[⇄]`，宽度不足优先截断标题；
  - 新增共享几何函数 `agent_sync_rects` 与命中函数 `agent_sync_at`。
- [x] **T2.4** 更新 `src/ui/right_panel/prompt/header.rs` 与 `frame.rs`：
  - `TitleRowData` 新增 `pair_state`；新增 `sync_rect` 与 `title_content_rect`；
  - `status_rect` 与 `paint_title_row` 仅在 `sync_rect` 可绘制时扣除右侧预留宽度；
  - `frame.rs` 注入 `pair_state` 并提供 `prompt_sync_rect` / `prompt_sync_at`。

---

## Phase 3：鼠标点击分派、Hover Tooltip 与右键快速同步（`event/` & `menu` & `tooltip`）

- [x] **T3.1** 更新 `src/event/mouse/hit.rs`（`handle_sidebar_press`）在 `agent_target_at` 之前拦截 `agent_sync_at` 触发 `update::sync_agent_with_prompt`。
- [x] **T3.2** 更新 `src/event/mouse/press.rs` 在右侧标题行拦截 `prompt_sync_at` 触发 `update::sync_prompt_with_agent`；将 `handle_mouse_down_right` 拆至 `src/event/mouse/press/right_click.rs` 控制文件行数并在入口清理 `tooltip`。
- [x] **T3.3** 改造右键菜单：
  - `src/app/overlay.rs`、`src/ui/overlay/menu.rs`：移除 `MenuCommand::OpenBoundAgent`，新增 `MenuCommand::SyncBoundPrompt`（`"Sync prompt"`）与 `MenuCommand::SyncBoundAgent`（`"Sync agent"`）；
  - `src/app/update/menu.rs`、`src/app/update/prompt/pages_view.rs`：在 Agent 右键菜单注入 `SyncBoundPrompt`、在 Prompt 编辑器右键菜单注入 `SyncBoundAgent`（保留 `UnbindBoundAgent`）。
- [x] **T3.4** 接入 Hover Tooltip 与滚轮联动：
  - `src/app/tooltip.rs` 新增 `TooltipTarget::AgentPromptSync { index }` 与 `TooltipTarget::PromptAgentSync`；
  - `src/ui/tooltip.rs` 注册两侧 `[⇄]` 几何，`src/ui/text/tooltip.rs` 提供动态双态英文提示；
  - `src/event/mouse/wheel.rs` 在 Agents 列表滚轮后刷新/清理 `tooltip`。

---

## Phase 4：单元测试与集成测试

- [x] **T4.1** 状态查询与同步测试（`src/app/update/agent_title/binding_tests.rs`）：覆盖未绑定、`Bound`、`Synced` 全部退化条件、`sync_agent_with_prompt`、紧凑模式标记同步、同仓 peer worktree 配对与异仓隔离、`sync_prompt_with_agent` 跨 worktree 同步与 `unbind_agent_for_prompt` 跨 peer 解绑。
- [x] **T4.2** UI 渲染与命中测试（`src/ui/left_panel/tests/pair_sync.rs`、`src/ui/right_panel/prompt/header/tests.rs`、`src/ui/tooltip/tests.rs`）：覆盖 `[⇄]` 着色、悬停灰底保留、窄宽/极窄截断、滚动条列扣减、`sync_rect` 与 `status_rect` 零重叠以及 Tooltip 目标与双态文案翻转。
- [x] **T4.3** 鼠标端到端与右键菜单测试（`src/app/overlay/tests.rs`、`src/app/update/menu/tests.rs`、`src/app/update/prompt/pages_view/tests.rs`、`src/event/tests/agent_menu.rs`、`src/event/tests/prompt_editor.rs`）：覆盖 `SyncBoundPrompt` / `SyncBoundAgent` 菜单展示、失效页保护、鼠标左键点击 `[⇄]` 同步、悬停触发 Tooltip 以及右键打开菜单清除旧 Tooltip。

---

## Phase 5：Review、修复、校验与提交

- [x] **T5.1** 执行代码与文档 Review，按 P0–P(n) 输出 `docs/feature/agent-prompt-pair-sync/review.md` 并完成全部 P1/P2 修复。
- [x] **T5.2** 执行精确验证：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块 `cargo test` 与行数检查。
- [x] **T5.3** 在 worktree 分支提交代码与评审文档。
- [x] **T5.4** 合并回 `dev` 主分支并清理 `.worktrees/agent-prompt-pair-sync` 与特性分支。
