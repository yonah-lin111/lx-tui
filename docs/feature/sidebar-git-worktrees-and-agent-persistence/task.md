# 侧栏 Git 工作区展开切换与 Agents 记录持久化 — 执行任务 (`task.md`)

- **特性目录**：`docs/feature/sidebar-git-worktrees-and-agent-persistence/`
- **设计文档**：[`design.md`](design.md)
- **状态**：**已完成、合入 `dev`（`df73eab8`）并完成 worktree/分支/隔离库清理**
- **评审报告**：[`review.md`](review.md)
- **硬性约束**：
  - 生产代码单文件行数严格 `<= 1000`（`src/event/mod.rs`、`src/db/workspace.rs`、`src/ui/left_panel/history.rs` 已近上限，新逻辑按设计拆出独立子模块）；
  - 测试按场景下沉，单测试文件建议 `<= 1000`、上限 `1500`；
  - 生产代码严禁 `unwrap()` / `expect()`；
  - TUI 所有可见文案一律英文，集中定义在 `src/ui/text/`；样式统一从 `src/ui/style.rs` 取用；
  - `app/` 无 IO，`ui/` 纯只读渲染，`db/` 唯一持 `rusqlite`。

---

## 执行清单

### 阶段 0：需求对齐与文档确认（已完成盘问，等待审核）

- [x] 完成 `grill-me` 全部 11 项决策盘问并锁定边界（见 `design.md §1`）
- [x] 核查相关源文件行号、现有测试与单文件行数基线（见 `design.md §0`）
- [x] 编写 `design.md` 与 `task.md`
- [x] **用户审核并确认本设计文档与任务清单**

---

### 阶段 1：特性一 —— 侧栏 Git 工作区展示切换与树形图标调整

#### 1.1 状态与 Git 列表模型（`src/app/` & `src/event/git.rs`）
- [x] 修改 `src/app/update/worktree.rs` & `src/event/git.rs`：`GitRefresh::Resolved` 携带 `(repo_root, Vec<git::WorktreeEntry>)`，在 `apply_git_refresh` 中更新 `AppState.repo_worktrees`（不自动开启展示）
- [x] 修改 `src/app/state.rs`：新增 `repo_worktrees: HashMap<PathBuf, Vec<git::WorktreeEntry>>`、`shown_git_worktrees: Vec<PathBuf>`、`workspace_unopened_hover: Option<PathBuf>` 及只读辅助方法（`repo_has_linked_worktrees`、`is_git_worktrees_shown`）
- [x] 修改 `src/app/state/workspace.rs`：将 `WorkspaceRow` 扩展为支持 `Open` 与 `UnopenedWorktree` 变体；重塑 `AppState::workspace_rows()` 支持：
  - 单开且仓库有 linked worktree 的主工作区成为父项（无已打开子项时默认 `▸` 且不可折叠切换）；
  - 开启 `shown_git_worktrees` 时追加同仓库所有未打开（非 bare、非主根）worktree 为 `UnopenedWorktree` 行；
  - 同分支名去重序号跨已打开与未打开子项保持稳定；
  - 分离 `collapsed_groups` 与 `shown_git_worktrees` 两套状态；
  - 更新 `workspace_block` 与分组归位保证父项与子项紧邻
- [x] 修改 `src/app/overlay.rs`、`src/ui/text/workspace.rs`、`src/ui/overlay/menu.rs`：新增 `MenuCommand::ShowGitWorktrees` / `MenuCommand::HideGitWorktrees`、文案 `MENU_SHOW_GIT_WORKTREES = "Show git worktrees"` 与 `MENU_HIDE_GIT_WORKTREES = "Hide git worktrees"`，并移除冗余的 `OpenWorktree` 菜单项与 `WorktreeOpen` 模态弹窗
- [x] 修改 `src/app/update/menu.rs` & `src/app/update/worktree.rs`：
  - `open_workspace_menu` 为满足条件的非 linked 主工作区加入 `ShowGitWorktrees` / `HideGitWorktrees`（并为 git 工作区异步触发 `request_git_refresh`）；
  - 实现 `toggle_git_worktrees(state, target)`（开启时顺便展开组并请求后台 git 刷新）；
  - 实现 `open_unopened_worktree(state, target)`（校验目录存在性并走 `Effect::CheckTrust` + `TrustTrigger::OpenWorktree`）；
  - `open_worktree_checkout` 继承历史自定义名、按分组块插入同仓库组末尾之后而非全列表末尾
- [x] 修改 `src/app/update/workspace.rs`（`close_workspace`）& `src/app/update/workspace_list.rs`：
  - 关闭已打开 linked worktree 时若主工作区处于 `shown_git_worktrees` 开启态，确保其保留在 `repo_worktrees` 中以灰色未打开项原地显示，且 `active_workspace` 不进入它；
  - 新增 `set_workspace_unopened_hover` 并保证滚动偏移按 `workspace_rows().len()` 夹取

#### 1.2 UI 渲染与鼠标事件接入（`src/ui/` & `src/event/`）
- [x] 修改 `src/ui/left_panel/mod.rs`：
  - 父项小三角 `▸`/`▾` 在 `git_worktrees_shown == false` 时使用默认色（`item_style`），`true` 时使用蓝色（`highlight.patch(style::accent())`）；
  - **去掉**树形子项 `├─` / `└─` 后的 `• `；
  - 渲染 `UnopenedWorktree` 灰字行（`highlight.patch(style::muted_on_border())`，`last` 连接符由下一行是否同仓库子项决定）；
  - 更新 `workspace_group_toggle_at`（仅 `can_toggle_collapse` 为真时命中）并新增 `workspace_unopened_at`
- [x] 修改 `src/ui/left_panel/history.rs`：去掉 `├─` / `└─` 子项后的 `• `
- [x] 修改 `src/event/mouse/hit.rs`、`src/event/mouse/hover.rs`、`src/event/overlay.rs`：
  - 左键点击 `workspace_unopened_at` 调用 `open_unopened_worktree`（不启动拖拽）；
  - hover 同步 `workspace_unopened_hover`（并互斥清理 `workspace_hover`）；
  - 右键点击未打开灰项不弹出已打开工作区菜单

#### 1.3 特性一测试更新与补充
- [x] 同步更新 `src/ui/tests.rs`、`src/ui/left_panel/tests/mod.rs`、`src/ui/left_panel/history.rs` 中既有对子项 `• ` 的断言（`history.rs` 偏移同步调为 `+7`）
- [x] 新建 `src/ui/left_panel/tests/git_worktrees.rs`（将 `src/ui/left_panel/tests.rs` 拆为 `tests/mod.rs` + `tests/git_worktrees.rs`），覆盖默认关闭、默认色/蓝色三角、两套状态独立、灰色未打开渲染/悬停、点击打开、关闭回灰不进入
- [x] 在 `src/app/update/worktree/tests.rs`、`src/app/update/tests.rs`、`src/event/tests/git_worktrees.rs` 补充菜单显示条件、Trust 打开与鼠标交互测试

---

### 阶段 2：特性二 —— Agents 记录、Tab/Pane 布局持久化与启动懒加载

#### 2.1 平铺拓扑快照与 DB Schema v35
- [x] 修改 `src/tiling.rs`：新增 `TileNodeSnapshot`、`TileLayoutSnapshot`、`TileLayout::snapshot()`、`TileLayout::from_snapshot()` 及拓扑往返/越界单测
- [x] 修改 `src/db/mod.rs`、`src/db/migration.rs`、`src/db/migration/schema.rs`：
  - `SCHEMA_VERSION` 升至 `35`（避让 `dev` v34 吞吐统计）；
  - 新增 `SCHEMA_V35_WORKSPACE_LAYOUT`（`workspace_layout_state`、`workspace_tab`、`workspace_pane`、`workspace_agent`）与幂等迁移 `migrate_v35_workspace_layout`；
  - 在 `src/db/migration/tests.rs` 补充 v34 → v35 迁移与 CASCADE 级联删除测试

#### 2.2 状态扩充、快照 DTO 与 DB 读写服务
- [x] 修改 `src/app/state/pane.rs`：为 `Pane` 新增 `terminal_agent_command: Option<String>`、`restoring_agent: Option<(AgentKind, Instant)>`
- [x] 修改 `src/app/state/lx/chat.rs`：为 `LxChat` 新增 `pending_lazy_load: bool`（并在 `reset_session_view()` 清理）
- [x] 修改 `src/app/state/workspace.rs`：为 `Workspace` 新增 `layout_dirty: bool`
- [x] 新建 `src/db/workspace_layout.rs`：定义 `PersistedWorkspaceLayout`、`PersistedTab`、`PersistedPane`、`PersistedAgent` 及 `save_workspace_layout` / `load_workspace_layout`（附单元测试）
- [x] 新建 `src/app/state/workspace_layout.rs`：实现 `Workspace::to_persisted_layout()`（含 `Lx` 与 `Terminal` 双槽及 `AgentTitleOverride` 提取）
- [x] 新建 `src/db/service/layout.rs`：
  - 维护 `cached_layouts` 避免重复写库；
  - 实现 `sync_dirty_workspace_layouts`、`sync_all_open_layouts`、`restore_workspace_layout`、`restore_workspace_layout_for_path`；
  - 接入 `src/db/service.rs` 的 `pump`、`shutdown` 及 `Effect::SaveWorkspaceLayoutSnapshot` / `Effect::RestoreWorkspaceLayout`
- [x] 修改 `src/db/service/chat.rs`：调整 `load_chat_session_into_pane` 与 `on_session_loaded_full`，保证恢复阶段预置同 `session_id` 时保留 `agent_title_override`，且懒加载遇到已删会话时静默退回空白欢迎页

#### 2.3 变更脏标、启动/开区恢复与懒加载编排
- [x] 修改 `src/app/update/workspace.rs`、`pane.rs`、`agent_title.rs`、`dialog.rs`（`RenameTarget::Tab`）、`menu.rs`（`close_agent`）、`chat/{mod.rs,session.rs,slash.rs,user_shell.rs,web.rs}`、`interaction.rs`（`end_pane_resize`）：标记 `layout_dirty`；在 `close_workspace` 移除首开实例前推入 `SaveWorkspaceLayoutSnapshot`；新开工作区入口触发恢复效应（跳过重复同路径副本与已修改工作区）
- [x] 新建 `src/event/layout.rs` 并接入 `src/main.rs`、`src/event/mod.rs`、`src/event/session.rs`：
  - `main.rs` 在 `load_workspace_history` 后调用 `persistence.restore_workspace_layout(&mut state, 0)`；
  - `event/mod.rs` 循环头部优先 `pump_restore_layouts`，`event/layout.rs` 处理可见 `PaneView::Lx` 且 `pending_lazy_load == true`（且无 `git_pending` 阻塞）的 `lx-native` 窗格自动按需入队 `Effect::LoadChatSession`（切 Tab / 切工作区 / 切视图 / 发消息时触发，并在加载完前拦截发送与会话命令）；
  - `event/session.rs` 的 `poll_active_agents` 实现 `restoring_agent` 5 秒宽限期保护与超期唤醒（含后台工作区），并在 `reconcile_sessions` spawn PTY 时刻锚定启动延迟与宽限
- [x] 补充端到端与模块单元测试：
  - `src/app/state/workspace_layout/tests.rs` 测试快照提取；
  - `src/db/service/layout/tests.rs` 测试恢复、`session_id` 失效回退、重复目录不重复拉起、错配数据防御与缓存淘汰；
  - `src/event/tests/layout_persistence.rs` 测试懒加载按需触发、linked worktree 等待 `GitRefreshed`、`pending_lazy_load` 发送拦截、`restoring_agent` 宽限期保护、退出兜底落盘

---

### 阶段 3：规范同步、评审修复与最终校验

- [x] 完成 `review.md` 评审与 `P0`–`P3` 修复（含 `db/workspace_layout.rs` 依赖方向归位、`chat.rs`/`pane.rs`/`chat_load.rs`/`loading.rs`/`queries.rs` 拆分子模块保持 `<= 1000` 行）
- [x] 核查所有改动生产文件行数 `<= 1000`、测试文件 `<= 1500`
- [x] 更新 `docs/standards/tui-design-requirements.md`（同步移除 `Open worktree` / `worktree 对话框` 描述）与 Agents 持久化描述
- [x] 执行全量校验：
  - [x] `cargo fmt -- --check`
  - [x] `cargo clippy --all-targets -- -D warnings`
  - [x] `cargo test`
- [x] 向用户汇报，提示通过 `cargo run` 人工确认 TUI 视觉与交互表现
- [x] 同步 `dev` 解决冲突（将工作区布局迁移由 `v34` 顺延至 `v35`，保留 `dev` `v34` 吞吐统计与 `@` 面板后台重扫/事件返回值改动，移除已废弃的 `AppEvent::WorktreeListed`），并合入 `dev`（`df73eab8`）
- [x] 停止 worktree 内运行进程，移除 `.worktrees/sidebar-git-worktrees-and-agent-persistence`、分支 `feature/sidebar-git-worktrees-and-agent-persistence` 及隔离开发库 `sidebar-git-worktrees-and-agent-persistence-bf9dac53`
