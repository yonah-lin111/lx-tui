# Feature Code Review：侧栏 WS 工作区增强与 Agents 生命周期管理

- **审查对象**：worktree `.worktrees/sidebar-ws-worktree-and-agent-lifecycle`（分支 `feature/sidebar-ws-worktree-and-agent-lifecycle`，基线 `57465bcc..99027998`）
- **合并记录**：全部 P0–P3 修复与回归测试完成后，经 `--no-ff` 合入 `dev`（merge `4b6b4fb9`，无冲突）；原 worktree `.worktrees/sidebar-ws-worktree-and-agent-lifecycle`、分支 `feature/sidebar-ws-worktree-and-agent-lifecycle` 及隔离开发库 `~/.lx-t-dev/db/worktrees/sidebar-ws-worktree-and-agent-lifecycle-7adc5fbf` 已清理。合入后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 全绿；全量 `cargo test` 通过 6195 项（4 项环境/预存失败均与本特性无关：`chat::prompt::tests::snapshot_reports_the_sandbox_mode_and_roots` 读取本机配置，及 3 项 `event::tests::workspace_history` 因磁盘尚存在并行特性 worktree `.worktrees/terminal-only-panes` 导致）；受影响模块测试全部通过。
- **修复状态**：**P0–P3 全部 15 项问题均已修复并补充回归测试**（见提交 `373050b8`、`98fc8732`、`2a218830`、`99027998`），所有生产文件行数均 `<= 1000`、测试文件均 `<= 1500`。
- **审查方式**：三路并行对抗式静态审查（Area 1：Worktree 颜色与未打开右键菜单；Area 2：WS Active 列表持久化与后台 PTY 懒启动；Area 3：Agents 右键重启、退出保留与兜底标签）+ `codebase-memory-mcp` 调用链溯源 + 项目规范（`AGENTS.md`、`docs/standards/`）对照
- **严重度定义**：
  - **P0**：崩溃 / Panic / 不可逆数据丢失 / 核心交互路径完全失效（**1 项**）
  - **P1**：功能缺陷 / 跨工作区或持久化状态错写（**2 项**）
  - **P2**：明显交互、状态清理、事务原子性或同期边缘缺陷（**7 项**）
  - **P3**：防御性收口、代码/测试分离规范、行号预算与覆盖缺口（**5 项**）

---

## P0（核心交互路径失效 / 阻断性缺陷）

### [P0-1] `AppState::agent_entry_count()` 遗漏已退出保留态终端 Agent，导致侧栏命中、右键菜单与滚动失效
- **关键点**：`src/app/state.rs:843-860`（受影响调用方：`src/ui/left_panel/mod.rs:648, 725-736`、`src/app/update/workspace_list.rs:34, 61`、`src/event/overlay.rs:624, 631`、`src/event/mouse/hit.rs:65`、`src/event/mouse/hover.rs:181`、`src/event/mouse/wheel.rs:791`）
- **错误原因**：
  - `agent_entries_for_workspace`（`src/app/state/compact.rs:47`）已改用 `pane.retained_terminal_agent()`，将 `terminal_agent_exited == true` 且带自定义标题/Prompt 绑定的终端 Agent 纳入侧栏列表；
  - 但高频计数方法 `AppState::agent_entry_count()`（`src/app/state.rs:854`）仍只判断 `if pane.agent.is_some()`，未计入已退出保留态条目；
  - 导致 `agent_item_index_at` 依据 `slot < state.agent_entry_count()` 做越界截断时漏掉已退出条目：在真实 TUI 交互中，鼠标右键会穿透到 `agents_blank_at`（只弹出 `New agent`、无法呼出 `Restart` / `Edit title` / `Close`），左键点击无法聚焦跳转，悬停与列表滚动上限也按错误条数裁剪。
- **修复方案**：
  - 将 `src/app/state.rs:854` 的 `if pane.agent.is_some()` 改为 `if pane.retained_terminal_agent().is_some()`；
  - 补充经由 `ui::left_panel::agent_item_index_at` / `ui::agent_target_at` / `event::overlay::open_right_click_menu` 驱动已退出保留条目的端到端回归测试。
- **状态**：[x] 已修复并附回归测试

---

## P1（功能缺陷与持久化状态错写）

### [P1-1] 同目录打开两次时，启动恢复会跳过全部副本的布局并在后续覆盖原布局
- **关键点**：`src/db/service/layout.rs:62-72`、`src/db/service/active_workspaces.rs:204-206`
- **错误原因**：
  - `workspace_open` 允许同一目录在 `state.workspaces` 中打开多个副本，且 `sync_layouts_filtered` 约定只以**首个**打开副本为准持久化布局；
  - 但 `restore_workspace_layout` 的去重条件写为 `i != workspace_index`（只要存在任意另一个同目录工作区就跳过恢复）；
  - 在 `restore_active_workspaces` 中，所有恢复的工作区先全部填入 `state.workspaces`，随后再逐个调用 `restore_workspace_layout`。当同一目录存在两个副本（如 index 0 与 index 1）时，两个下标互判 `has_duplicate_open == true`，全部跳过布局恢复并退化为空白单终端页，随后还会用空白单标签布局覆写数据库。
- **修复方案**：
  - 将 `src/db/service/layout.rs:64` 的 `i != workspace_index` 收紧为 `i < workspace_index`（仅当更靠前下标已存在同目录副本时跳过后续副本），并补充同目录双开冷启动恢复测试。
- **状态**：[x] 已修复并附回归测试

### [P1-2] 对仍在开的工作区执行历史删除后，`workspace_open` 被外键级联删除且 `cached_active_workspaces` 未失效
- **关键点**：`src/db/service/workspace.rs:204-215`、`src/db/service/active_workspaces.rs:214-228`、`src/db/migration/schema.rs:982`
- **错误原因**：
  - `workspace_open.workspace_id` 带有 `ON DELETE CASCADE` 外键约束；
  - 当用户在 History 列表对一个当前仍在 Active 列表打开的工作区执行 `DeleteWorkspaceHistory` 时，`db.delete_workspace(&path)` 触发级联删除清空对应的 `workspace_open` 行，随后 `trust_workspace` + `hide_workspace` 为其重建新 `external_id` 的 `workspace` 行；
  - 但 `Effect::DeleteWorkspaceHistory` 分支只清除了 `self.cached_layouts`，未清除 `self.cached_active_workspaces`（也未重新标脏在开工作区的 `layout_dirty`），导致 `sync_active_workspaces` 误认为状态未变而跳过写回，用户重启后该工作区从 Active 列表丢失（若未再触发其他改动直接退出还会丢失其布局）。
- **修复方案**：
  - 在 `Effect::DeleteWorkspaceHistory` 删除成功后置 `self.cached_active_workspaces = None;`，并在 `open_name.is_some()` 时将匹配路径的在开工作区重新标记 `layout_dirty = true`；补充回归测试验证级联删除后 Active 列表与布局仍被同步重建。
- **状态**：[x] 已修复并附回归测试

---

## P2（明显交互、状态清理与事务原子性问题）

### [P2-1] 信任弹窗确认后未二次校验 worktree 目录存在性
- **关键点**：`src/app/update/worktree.rs:247-288`、`src/app/update/trust.rs:34-51`
- **错误原因**：
  - `open_unopened_worktree_with_action` 在进入 `CheckTrust` 前校验过 `target.path.is_dir()`，但当仓库未信任弹出 `TrustWorkspace` 弹窗期间磁盘目录被删除，点击 `Trust & open` 经 `resume_trust` → `open_worktree_checkout_with_action` → `open_worktree_checkout` 时未再次检查 `path.is_dir()`（对比历史打开路径 `open_workspace_history_trusted` 做了二次校验）。
- **修复方案**：
  - 在 `open_worktree_checkout_with_action` 入口增加 `if !target.path.is_dir()` 校验，目录失效时清理 `repo_worktrees` 与空分组标志、触发主仓库 git 刷新、弹出 `TOAST_DIRECTORY_NOT_FOUND`（`anchor: None`）并中止后续动作。
- **状态**：[x] 已修复并附回归测试

### [P2-2] 异步生效的 `Open` / `New terminal` 晚于事件层滚入可见调用
- **关键点**：`src/event/mod.rs:408, 464-488`、`src/event/session.rs`
- **错误原因**：
  - 未打开 worktree 的 `Open` / `New terminal` 在已信任时也会经 `Effect::CheckTrust` / `Effect::CreateTerminalInWorkspace` 延迟到 `layout::pump_with_layout_sync` 才修改 `active_workspace` 与 `active_tab`，此时 `mouse/press.rs` 与 `event/input.rs` 在动作入队当下的 `ensure_workspace_visible` / `reveal_active_tab` 已经先跑完了。
- **修复方案**：
  - 在 `event::run_loop` 记录 `(active_workspace, active_tab, tabs.len())`，当经由异步泵发生变更时在绘制/几何对账前自动补调 `ensure_workspace_visible` 与 `reveal_active_tab`（不干扰同工作区/同标签下的手动滚轮偏移）。
- **状态**：[x] 已修复并附回归测试

### [P2-3] `create_terminal_tab` 与 `open_worktree_checkout` 切入工作区时遗漏瞬态复位
- **关键点**：`src/app/update/workspace.rs:210-247`、`src/app/update/worktree.rs:352-361`
- **错误原因**：
  - `switch_workspace` 切入工作区时会清理 `agent_scroll`、`agent_hover`、`agent_scroll_drag`、`prompt_drag`、`prompt_recent_hover`、`prompt_todo_hover`、`prompt_todo_scroll_drag` 并执行 `commit_todo_edit`、`mark_mention_caches_dirty`、`refresh_active_tab_lx_status`；
  - `create_terminal_tab`（`from != target` 时）与 `open_worktree_checkout` 直接修改 `state.active_workspace`，遗漏上述 Agents 滚动/悬停与 Prompt 拖拽状态清理。
- **修复方案**：
  - 抽取共用辅助函数重置跨工作区瞬态（`reset_workspace_switch_transient_state`），并在 `switch_workspace`、`create_terminal_tab`（`from != target` 时）与 `open_worktree_checkout` 统一调用。
- **状态**：[x] 已修复并附回归测试

### [P2-4] 隐藏但仍在开的工作区恢复时丢失自定义名称与 `git` 元数据，且 linked worktree 插入定位缺少兜底
- **关键点**：`src/db/service/active_workspaces.rs:48-70, 141-150`
- **错误原因**：
  - `PersistedOpenWorkspace.name`（SQL 联表查自 `workspace.name`）在 `restore_active_workspaces` 中未被使用：当工作区被执行过 `DeleteWorkspaceHistory` 隐藏但仍留在 Active 时，`history_match` 为 `None`，导致其丢失自定义名称并缺少 `git` 元数据；
  - 随后在 `startup_cwd` 为新 linked worktree 合并插入时，`rposition` 只匹配 `ws.git.repo_root`，匹配不到 `ws.git == None` 的隐藏主仓库而插错到列表末尾。
- **修复方案**：
  - `history_match` 为 `None` 时回退参考 `entry.name`（非空且不等于 `default_base` 时保留 `name_is_manual = true`）并调用 `resolve_checkout_git(&path)` 补全 `ws.git`；同时在 `rposition` 补充 `ws.cwd == repo_root` 兜底匹配。
- **状态**：[x] 已修复并附回归测试

### [P2-5] `Database::save_active_workspaces` 在写事务外调用 `ensure_workspace`
- **关键点**：`src/db/workspace_active.rs:34-41`
- **错误原因**：
  - `save_active_workspaces` 在 `self.write_transaction()?` 之前循环调用自动提交的 `ensure_workspace` 与 `workspace_external_id`，使一次持久化拆成多次独立写操作且缺少原子性；若该行此前未落库（如 `HOME` 路径），`ensure_workspace` 还会用目录名而非 `entry.name`（`"~"`）建行。
- **修复方案**：
  - 在 `write_transaction()` 内部原子完成 `workspace` 行查询与缺省创建（缺省名优先取 `entry.name`），消除事务外写操作。
- **状态**：[x] 已修复并附回归测试

### [P2-6] `restore_active_workspaces` 设置 `state.prompt_root` 后未同步 `mention_root`
- **关键点**：`src/db/service/active_workspaces.rs:201-209`
- **错误原因**：
  - `restore_active_workspaces` 更新 `state.workspaces`、`state.active_workspace` 与 `state.prompt_root` 后未调用 `update::sync_mention_root(state)`，导致主编辑器 `@` 文件提及扫描根在首次聚焦 Prompt 或切换工作区前保持空置。
- **修复方案**：
  - 在 `restore_active_workspaces` 结尾补充调用 `update::sync_mention_root(state);`。
- **状态**：[x] 已修复并附回归测试

### [P2-7] `restart_terminal_agent` 重置 `Terminal::new` 时未清理指向该窗格的残留终端选区/滚动拖拽态
- **关键点**：`src/app/update/pane/runtime.rs:150-173`
- **错误原因**：
  - `restart_terminal_agent` 用 `Terminal::new` 替换了原终端缓冲，但未清理 `state.terminal_selection`、`state.terminal_scroll_drag` 与 `state.selection_autoscroll` 中可能仍指向该 `pane_id` 的状态。
- **修复方案**：
  - 在 `restart_terminal_agent` 重置 `pane.terminal` 后同步清理指向 `pane_id` 的终端选区与拖拽/自动滚动状态。
- **状态**：[x] 已修复并附回归测试

---

## P3（防御性收口、规范合规与测试/文档完善）

### [P3-1] `CreateTerminalInWorkspace` 与 `open_workspace_for_checkout` 匹配顺序不一致且提前返回遗漏清除 `workspace_unopened_hover`
- **关键点**：`src/db/service.rs:287-298`、`src/app/update/worktree.rs:406-422`
- **错误原因**：
  - `open_unopened_worktree_with_action` 在 `open_workspace_for_checkout` 命中后提前 `return`，跳过第 422 行的 `state.workspace_unopened_hover = None`；
  - `open_workspace_for_checkout` 用 `.position` 取首匹配而 `CreateTerminalInWorkspace` 用 `.rposition` 取末匹配。
- **修复方案**：
  - 将 `state.workspace_unopened_hover = None` 移至 `open_unopened_worktree_with_action` 入口；`CreateTerminalInWorkspace` 优先匹配当前激活工作区，否则按 `.position` 对齐。
- **状态**：[x] 已修复并附回归测试

### [P3-2] `close_workspace` 切入原后台工作区时未刷新 mention 缓存与 lx 状态行
- **关键点**：`src/app/update/workspace.rs:534-550`
- **错误原因**：
  - `close_workspace` 在关闭当前激活工作区并切入原后台工作区时，已置 `pty_active = true` 并清理 `agent_scroll`/`agent_hover`，但遗漏 `mark_mention_caches_dirty` 与 `refresh_active_tab_lx_status`。
- **修复方案**：
  - 在 `if removed_active` 分支补调 `super::mark_mention_caches_dirty(state)` 与 `super::chat::refresh_active_tab_lx_status(state)`。
- **状态**：[x] 已修复并附回归测试

### [P3-3] `restore_workspace_layout` 在 `terminal_agent_exited == true` 且缺少 `title` 的脏数据行下会退回自动拉起
- **关键点**：`src/db/service/layout.rs:173-191`
- **错误原因**：
  - `if agent.terminal_agent_exited && pane.terminal_agent_title.is_some()` 的 `else` 分支在异常无标题脏数据下仍会重排 `pending_launch` 自动拉起已退出 Agent。
- **修复方案**：
  - 将分支拆分为显式 `if agent.terminal_agent_exited`，仅在存在标题时保留条目，无标题时清理退出与命令字段而不再进入自动拉起分支。
- **状态**：[x] 已修复并附回归测试

### [P3-4] `src/ui/left_panel/history.rs`（992 行）与 `src/db/workspace_active.rs` 内联测试未按规范拆出
- **关键点**：`src/ui/left_panel/history.rs:455-992`、`src/db/workspace_active.rs:119-167`（对照 `docs/standards/code-writing-standards.md:50,76`）
- **错误原因**：
  - 两处文件将 `mod tests` 测试体直接内联在主文件末尾，导致 `history.rs` 达 992 行（超出 `design.md` §0 的 `<= 980` 预算且逼近 1000 行红线）。
- **修复方案**：
  - 使用 `#[path = "tests/history.rs"] mod tests;` 将 `history.rs` 测试拆至 `src/ui/left_panel/tests/history.rs`（主文件降至 ~456 行）；
  - 使用 `#[path = "workspace_active/tests.rs"] mod tests;` 将 `workspace_active.rs` 测试拆至 `src/db/workspace_active/tests.rs`。
- **状态**：[x] 已修复并附回归测试

### [P3-5] `menu_title` 非 UTF-8 路径回退细节、边界测试覆盖与 `design.md` 措辞收口
- **关键点**：`src/ui/overlay/menu.rs:34-41`、`src/ui/overlay/tests.rs`、`src/event/tests/git_worktrees.rs`、`src/ui/left_panel/tests/git_worktrees.rs`、`docs/feature/sidebar-ws-worktree-and-agent-lifecycle/design.md`
- **错误原因**：
  - `OverlayTarget::UnopenedWorktree` 的目录名回退使用 `.to_str()`，非 UTF-8 路径会直接退回 `"Workspace"`；
  - 缺少未打开 worktree 的 `OpenWorktree` / 未信任 `NewTerminal` / `OpenPrompt` 端到端测试与 `OverlayTarget::UnopenedWorktree` 标题/样式细分断言；
  - `design.md` §3.4 第 378 行留有建议性问句，§3.5 与 `task.md` 缺少 `agent_entry_count()` 提及。
- **修复方案**：
  - `menu_title` 路径末段回退改用 `to_string_lossy()`；补齐边界单元测试；同步更新 `design.md` 与 `task.md`。
- **状态**：[x] 已修复并附回归测试
