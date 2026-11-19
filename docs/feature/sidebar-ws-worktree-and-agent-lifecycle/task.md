# 侧栏 WS 工作区增强与 Agents 生命周期管理 — 执行任务 (`task.md`)

- **特性目录**：`docs/feature/sidebar-ws-worktree-and-agent-lifecycle/`
- **设计文档**：[`design.md`](design.md)
- **状态**：**已合入 `dev`（merge `4b6b4fb9`）**
- **硬性约束**：
  - 生产代码单文件行数严格 `<= 1000`（`src/db/workspace.rs` 978 行、`src/ui/left_panel/history.rs` 969 行，新增逻辑必须拆入独立模块）；
  - 测试按场景下沉，单测试文件建议 `<= 1000`、上限 `1500`；
  - 生产代码严禁 `unwrap()` / `expect()`；
  - TUI 所有可见文案一律英文，集中定义在 `src/ui/text/`；样式统一从 `src/ui/style.rs` 取用；
  - `app/` 无 IO，`ui/` 纯只读渲染，`db/` 唯一持 `rusqlite`。

---

## 执行清单

### 阶段 0：需求对齐与文档确认（已完成盘问，等待审核）

- [x] 完成 `grill-me` 全部 6 项边界决策盘问（详见 `design.md §1`）
- [x] 核查相关源文件行号、现有测试与单文件行数基线（详见 `design.md §0`）
- [x] 编写详细 `design.md` 与 `task.md`
- [x] **用户审核并确认本设计文档与任务清单**

---

### 阶段 1：WS Git Worktree 颜色区分与未打开项右键菜单

#### 1.1 Git Worktree 字体颜色（Active + History）
- [x] 修改 `src/ui/style.rs`：新增 `pub fn workspace_worktree() -> Style`（`Style::default().fg(Color::Cyan)`，非加粗）
- [x] 修改 `src/ui/left_panel/mod.rs`：在 `workspace_items` 中对 `WorkspaceRowKind::Open { child: true, .. }` 的前缀（`  ├─ ` / `  └─ `）与名字统一使用 `highlight.patch(style::workspace_worktree())`；`UnopenedWorktree` 维持 `style::muted_on_border()`；普通工作区与主仓库名保持默认白字
- [x] 修改 `src/ui/left_panel/history.rs`：在 `paint_rows` 中对 `row.child && entry.exists` 的连接符与名字统一使用 `highlight.patch(style::workspace_worktree())`，`!entry.exists` 维持 `style::error()` 优先

#### 1.2 未打开（灰色）Git Worktree 右键菜单与信任联动
- [x] 修改 `src/app/trust.rs`：新增 `WorktreeOpenAction { Focus, NewTerminal, OpenPrompt }` 并挂载到 `TrustTrigger::OpenWorktree { ..., after }`
- [x] 修改 `src/app/effects.rs`：新增 `Effect::CreateTerminalInWorkspace { path: PathBuf }`
- [x] 修改 `src/app/overlay.rs`：
  - `OverlayTarget` 新增 `UnopenedWorktree(UnopenedWorktreeTarget)`；
  - `MenuCommand` 新增 `OpenWorktree`
- [x] 修改 `src/ui/text/workspace.rs` & `src/ui/overlay/menu.rs`：
  - 新增 `MENU_OPEN_WORKTREE = "Open"`；
  - `menu_title` 解析 `OverlayTarget::UnopenedWorktree` 标题（去 `worktree/` 前缀的分支名回退目录名）；
  - `menu_labels` 映射 `MenuCommand::OpenWorktree`
- [x] 修改 `src/app/update/worktree.rs`、`src/app/update/trust.rs`、`src/app/update/menu.rs`：
  - 新增 `open_unopened_worktree_menu(state, target, anchor)`，命令列表 `[OpenWorktree, NewTerminal, OpenPrompt, CopyPath]`；
  - 新增 `open_unopened_worktree_with_action` 与 `open_worktree_checkout_with_action`：支持已打开直达、`!is_dir()` 清缓存告警、未信任走 `TrustTrigger::OpenWorktree`，其中 `NewTerminal` 在 `RestoreWorkspaceLayout` 之后经 `Effect::CreateTerminalInWorkspace` 追加终端标签；
  - `activate_menu` 处理 `UnopenedWorktree` 的 `OpenWorktree` / `NewTerminal` / `OpenPrompt` / `CopyPath`
- [x] 修改 `src/db/service.rs`：在 `execute` 中处理 `Effect::CreateTerminalInWorkspace`（配合 `pump_restore_layouts` 确保先恢复目标工作区布局再新建终端标签）
- [x] 修改 `src/event/overlay.rs`：将 `workspace_unopened_at` 命中分支从 `return false` 改为打开 `open_unopened_worktree_menu` 并返回 `true`

#### 1.3 阶段 1 测试更新与补充
- [x] 更新 `src/ui/left_panel/tests/git_worktrees.rs`、`src/ui/left_panel/history.rs`：验证已打开 git worktree 的 `├─` / `└─` 与分支名为 `Color::Cyan`（非 BOLD）、hover 保持青色前景 + `Indexed(240)` 背景、未打开仍为暗灰
- [x] 更新 `src/event/tests/git_worktrees.rs`：反转右键灰项断言为弹出菜单并测试点击 `Open` / `New terminal` / `Open prompt` / `Copy path`（含未信任弹窗与先恢复布局再建终端）

---

### 阶段 2：WS Active 列表持久化与后台 PTY 懒启动（DB v37）

#### 2.1 DB Schema v37 与持久化读写层
- [x] 修改 `src/db/mod.rs`：导出 `pub mod workspace_active;`；`SCHEMA_VERSION` 从 `36` 升至 `37`
- [x] 修改 `src/db/migration/schema.rs` & `src/db/migration.rs`：新增 `SCHEMA_V37_ACTIVE_WS_AND_AGENT_EXIT`（`workspace_open`、`workspace_git_group_state` 表及 `workspace_agent.terminal_agent_exited` 列）与幂等迁移 `migrate_v37_active_ws_and_agent_exit`
- [x] 新建 `src/db/workspace_active.rs`：定义 `PersistedOpenWorkspace`、`PersistedGitGroupState`、`PersistedActiveWorkspaces` 及 `Database::save_active_workspaces` / `Database::load_active_workspaces`

#### 2.2 状态门控与启动恢复/同步服务
- [x] 修改 `src/app/state/workspace.rs` & `src/app/state.rs`：
  - `Workspace` 新增 `pub pty_active: bool`（默认 `true`）；
  - `AppState` 新增 `all_active_pty_pane_ids()`（仅返回 `pty_active == true` 的窗格 ID）；
  - `AppState` 新增 `to_persisted_active_workspaces()`
- [x] 新建 `src/db/service/active_workspaces.rs` & 修改 `src/db/service.rs`：
  - `Persistence` 新增 `cached_active_workspaces: Option<PersistedActiveWorkspaces>`；
  - 实现 `restore_active_workspaces(state)`（过滤不存在与未信任目录、合并启动 `cwd` 与自动补开主仓库、回填自定义名、按规则决定 `active_workspace`、恢复 `shown_git_worktrees` / `collapsed_groups`、逐区调用 `restore_workspace_layout`、仅激活项置 `pty_active = true`）；
  - 实现 `sync_active_workspaces(state)` 并在 `Persistence::pump()` 与 `Persistence::shutdown()` 调用
- [x] 修改 `src/main.rs`：在 `load_workspace_history` 后调用 `persistence.restore_active_workspaces(&mut state)`
- [x] 修改 `src/app/update/workspace.rs`、`src/app/update/worktree.rs`：所有切入/激活工作区入口同步设置 `ws.pty_active = true`
- [x] 修改 `src/event/session.rs`、`src/event/layout.rs`、`src/app/update/interaction.rs`：
  - `reconcile_sessions` 与 `flush_pending_agent_launches_at` 改用 `state.all_active_pty_pane_ids()`；
  - `poll_active_agents_at`、`restoring_agent_due` 与 `next_deadline` 对非激活工作区的 `restoring_agent` 跳过（仅当所属工作区 `pty_active == true` 时开始计时与轮询）

#### 2.3 阶段 2 测试补充
- [x] 在 `src/db/migration/tests.rs` 新增 v36 → v37 迁移测试
- [x] 在 `src/db/workspace_active.rs` 测试 `save_active_workspaces` / `load_active_workspaces` 顺序、激活项、分组开关往返及外键级联删除
- [x] 在 `src/db/service/active_workspaces/tests.rs` 与 `src/event/tests/layout_persistence.rs` 测试：启动恢复全集 + 已有 `cwd` 保持原激活 + 新 `cwd` 追加并激活 + 失效/未信任目录跳过 + 后台 `pty_active = false` 切入才激活 + 后台 `restoring_agent` 不被 5s 误清

---

### 阶段 3：Agents 右键重启（二次确认）与带标题/Prompt 绑定退出保留

#### 3.1 Agents 右键 `Restart`（行内二次确认 + 原地重建 PTY）
- [x] 修改 `src/app/overlay.rs`、`src/ui/text/workspace.rs`、`src/ui/overlay/menu.rs`：
  - 新增 `MenuCommand::RestartAgent`（`requires_confirm` 返回 `true`）；
  - 新增 `MENU_RESTART_AGENT = "Restart"` 与 `MENU_CONFIRM_RESTART = "Confirm restart"` 及标签映射
- [x] 修改 `src/app/effects.rs`：新增 `Effect::RestartPanePty { pane: PaneId }`
- [x] 修改 `src/app/update/menu.rs`：
  - `open_agent_menu` 对 `SidebarAgentKind::Terminal(_)` 在 `NewAgent` 后插入 `MenuCommand::RestartAgent`（`Lx` 类型不插入）；
  - `activate_menu` 分派 `MenuCommand::RestartAgent`
- [x] 修改 `src/app/update/pane/runtime.rs` & `src/app/update/pane.rs`：实现并导出 `restart_terminal_agent`（校验目标、`Terminal::new` 复位清屏、`exited = false`、`terminal_agent_exited = false`、恢复 `agent` 为 `Idle`、保留 `terminal_agent_title` 与 `terminal_agent_command`、设置 `pending_launch` + `restoring_agent`、推入 `Effect::RestartPanePty`）
- [x] 修改 `src/pty/mod.rs`、`src/event/session.rs`、`src/event/mod.rs`、`src/db/service.rs`：
  - 为 `PtySession` 增加 `token` 防止重启/关闭后旧 PTY 迟到 EOF 误标记新窗格退出；
  - 事件循环在 `pump_with_layout_sync` 之前处理 `Effect::RestartPanePty`（移除并 `kill()` 旧 `PtySession`，随后由 `reconcile_sessions` 立即原地 spawn 新 `PtySession` 并锚定 150ms 写入与 5s 保护）；
  - `is_network_effect` / `Persistence::execute` 安全忽略该进程级效应并记录防护

#### 3.2 带 `title` 或绑定 `prompt` 的终端 Agent 退出保留生命周期
- [x] 修改 `src/app/state/pane.rs`：
  - `Pane` 新增 `pub terminal_agent_exited: bool`；
  - 新增 `retained_terminal_agent()`；
  - 更新 `accepts_agent_title` 与 `agent_title_override` 支持已退出保留态
- [x] 修改 `src/app/state/compact.rs` & `src/app/state.rs`：`agent_entries_for_workspace` 与 `agent_entry_count()` 统一使用 `pane.retained_terminal_agent()`
- [x] 修改 `src/app/update/pane/runtime.rs`：
  - `update_pane_agent` 在 `next == None` 时，若有 `terminal_agent_title` 则保留标题与 `terminal_agent_command`（缺省回退 `launch_names(prev)[0]`），置 `terminal_agent_exited = true`；
  - `update_pane_agent` 在 `next == Some(snap)` 时清除 `terminal_agent_exited = false`，并将现有 `terminal_agent_title` 同步关联到新 `snap.kind`（同时更新不匹配的默认命令）
- [x] 修改 `src/app/update/agent_title.rs`：`remove_agent_title` 与 `commit_agent_title` 在已退出态移除标题与绑定后清理 `terminal_agent_exited = false` 与 `terminal_agent_command = None`
- [x] 修改 `src/db/workspace_layout.rs`、`src/app/state/workspace_layout.rs`、`src/db/service/layout.rs`：
  - `PersistedAgent` 新增 `terminal_agent_exited: bool`；
  - 写入与读出 `workspace_agent.terminal_agent_exited`；
  - 已退出保留态恢复时不设置 `pending_launch` 与 `restoring_agent`，保持 `○` 保留态等待手动 `Restart`；
  - 更新 `restore_workspace_layout_for_path` 空白窗格判定条件

#### 3.3 阶段 3 测试补充
- [x] 在 `src/app/update/menu/tests.rs` & `src/event/tests/agent_menu.rs` 更新并验证 `Terminal` Agent 菜单含 `Restart`、`Lx` Agent 菜单不含 `Restart`
- [x] 在 `src/app/update/pane/runtime_tests.rs`、`src/app/state/pane/tests.rs`、`src/ui/left_panel/tests/mod.rs` 测试：
  - `Restart` 行内二次确认、清屏重启保留 `[Tn Pm]` 与标题/命令/Prompt 绑定；
  - 无标题终端 Agent 退出立即消失；有自定义标题或绑定 Prompt 的终端 Agent 进程退回 shell 或 PTY `mark_pane_exited` 后条目保留（`AgentState::Idle` 空心灰点）、支持改名 / 新 Agent 接管 / 手动清除 / 手动 `Close`
- [x] 补充任务（已退出保留态首行兜底名称）：`SidebarAgentEntry.exited` / `AgentListItem.exited` + `AGENT_EXITED_LABEL = "exited"`（`style::muted()`）渲染与 `src/ui/left_panel/tests/agents_lifecycle.rs` 单测
- [x] 在 `src/db/service/layout/tests.rs` 与 `src/event/tests/layout_persistence.rs` 测试已退出保留态持久化往返（重启不自动跑命令）及 `RestartPanePty` token 隔离旧 `PaneExit` 事件

---

### 阶段 4：文件规模审计与最终验证

- [x] 检查所有修改与新建文件行数：`wc -l` 确认生产代码全部 `<= 1000` 行、测试文件全部 `<= 1500` 行（已将 `PaneOutput`/`PaneExit` token 校验抽入 `src/event/session.rs`，使 `src/event/mod.rs` 控制在 990 行内）
- [x] 精确运行受影响模块测试与全量门禁：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- [x] 整理最终变更总结并汇报
- [x] 执行三路对抗式代码审查并完成 `review.md` 中全部 P0–P3 项修复与回归测试（`373050b8`、`98fc8732`、`2a218830`）
