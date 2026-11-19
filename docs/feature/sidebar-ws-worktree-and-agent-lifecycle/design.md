# 侧栏 WS 工作区增强与 Agents 生命周期管理 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/sidebar-ws-worktree-and-agent-lifecycle/`
- **关联任务清单**：[`task.md`](task.md)
- **状态**：**已完成实现与验证（待确认合并）**
- **规范依据**：
  - `AGENTS.md`
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`

---

## 0. 现状核实与代码基线

在设计前已通过 `codegraph` 与 `codebase-memory-mcp` 核查相关实现与文件行数（行号为当前工作区 `dev` 基线）：

| 维度 | 现状实测 | 对本设计的影响 |
|---|---|---|
| **未打开 worktree 右键菜单** | `src/event/overlay.rs:610-616`：`workspace_item_at` 打开 `open_workspace_menu`，而 `workspace_unopened_at` 命中后直接 `return false`（吞掉事件并关闭旧菜单）。`OverlayTarget`（`src/app/overlay.rs:323`）没有 `UnopenedWorktree` 变体。`UnopenedWorktreeTarget` 已定义于 `src/app/state/workspace.rs:111`。 | 新增 `OverlayTarget::UnopenedWorktree(UnopenedWorktreeTarget)` 与 `MenuCommand::OpenWorktree`；支持 `Open`、`New terminal`、`Open prompt`、`Copy path`，打开类动作经 `TrustTrigger::OpenWorktree` 执行信任校验。 |
| **Git worktree 项字体颜色** | `src/ui/left_panel/mod.rs:141-207`：已打开子项 `Open { child: true }` 的 `  ├─ `/`  └─ ` 与名称均使用 `style::text().patch(highlight)`（默认白字）；未打开子项使用 `style::muted_on_border()`（暗灰）；`src/ui/left_panel/history.rs:178-235` 子项同样用 `item_style`（默认白字，仅失效项用 `style::error()`）。 | 在 `src/ui/style.rs` 新增 `workspace_worktree() -> Style`（非加粗 `Color::Cyan`）；Active 与 History 列表的正常/已打开 worktree 子项（含 `├─`/`└─` 与分支名）统一切到该样式，hover 仅叠加 `selection` 背景。 |
| **WS Active 列表持久化** | `SCHEMA_VERSION = 36`（`src/db/mod.rs:36`）。`src/main.rs:76-90` 启动只建 1 个初始工作区并只对 `index = 0` 调用 `restore_workspace_layout`；`shown_git_worktrees`、`collapsed_groups`、`active_workspace` 与已打开列表均不落库。`src/event/session.rs:249` 的 `reconcile_sessions` 遍历 `state.all_pane_ids()` 会对所有工作区立即 spawn PTY。 | 升版 `SCHEMA_VERSION = 37`：新增 `workspace_open` 与 `workspace_git_group_state`；`Workspace` 增加 `pty_active: bool` 门控后台 PTY 启动，直到首次切换至该工作区时才懒启动。 |
| **Agents 右键重启** | `open_agent_menu`（`src/app/update/menu.rs:246-287`）序列为 `NewAgent`、`EditAgentTitle`、`[OpenPrompt]`、`[RemoveAgentTitle]`、`CloseAgent`；无重启命令。PTY 子进程实为 `$SHELL`（`src/pty/mod.rs:30`），通过 `pending_launch` 延时 150ms 写入命令行。 | `MenuCommand::RestartAgent`（`requires_confirm = true`），仅对 `SidebarAgentKind::Terminal(_)` 显示，置于 `NewAgent` 后。确认后发 `Effect::RestartPanePty { pane }` 杀并移除旧 `PtySession`，重置终端缓冲并重排 `pending_launch` + `restoring_agent`。 |
| **带 title/prompt 绑定 Agent 退出保留** | `src/event/session.rs:181-232` 轮询前台进程；退出后 `update_pane_agent(state, id, None)`（`src/app/update/pane/runtime.rs:44-71`）与 `mark_pane_exited`（`22-28`）直接清空 `terminal_agent_title` 和 `terminal_agent_command`；`agent_entries_for_workspace`（`src/app/state/compact.rs:24-58`）只从 `pane.agent.is_some()` 派生条目，导致条目瞬间消失。 | `Pane` 新增 `terminal_agent_exited: bool`；`workspace_agent` 新增 `terminal_agent_exited` 列（v37）。有 `terminal_agent_title` 时退出保留条目为“已退出保留态”（空心灰点 `○`），重启恢复保持保留态不自动拉起，仅手动关闭或清除标题绑定后彻底移除。 |

### 单文件行数基线与拆分约束

- 接近 1000 行的生产文件：
  - `src/db/workspace.rs`（978 行）→ **禁止继续塞入新代码**，Active 列表表读写新建 `src/db/workspace_active.rs`。
  - `src/ui/left_panel/history.rs`（969 行）→ 仅改动样式计算约 6 行，保持 `<= 980` 行。
  - `src/app/update/menu.rs`（868 行）→ 复杂处理函数（`restart_terminal_agent`、`open_unopened_worktree_with_action` 等）放在 `src/app/update/worktree.rs`（498 行）或 `src/app/update/agent_title.rs`（330 行）/ `src/app/update/pane/runtime.rs`（108 行），`menu.rs` 只做简洁分发，控制在 `<= 920` 行。
  - `src/ui/left_panel/mod.rs`（860 行）→ 仅微调子项样式（约 +10 行），控制在 `<= 880` 行。
- 超出 1000 行的测试文件：
  - `src/ui/left_panel/tests/mod.rs`（1310 行）→ 新增测试放入 `src/ui/left_panel/tests/git_worktrees.rs`（232 行）及新建 `src/ui/left_panel/tests/agents_lifecycle.rs`。
  - `src/app/update/menu/tests.rs`（1309 行）→ 若接近 1500 行上限，将 `tests.rs` 转为 `tests/mod.rs` + `tests/worktree_and_agent.rs`。

---

## 1. 已确认决策汇总（Grill Me 全部 6 项结论）

| # | 决策维度 | 最终确认结论 |
|---|---|---|
| **D1** | **未打开（灰色）git worktree 右键菜单** | 解除 `src/event/overlay.rs` 对 `workspace_unopened_at` 的拦截，为未打开的灰色 git worktree 项提供基础右键菜单：**`Open` → `New terminal` → `Open prompt` → `Copy path`**。其中 `Open` / `New terminal` / `Open prompt` 均遵循目录存在性校验与 `TrustTrigger::OpenWorktree` 信任门；`Copy path` 直接复制其路径。 |
| **D2** | **Git worktree 项字体颜色** | **已打开的 git worktree 子项**（包括 `  ├─ ` / `  └─ ` 连接符和分支名）统一使用**非加粗青色**（新增语义样式 `style::workspace_worktree()`）；**未打开的 worktree 子项**继续保持**暗灰色**（`style::muted_on_border()`）；普通工作区与主仓库父项名字保持默认白字（主仓库小三角维持原规则：关闭列表为默认色、开启列表为 `accent()` 蓝）。Active 与 `[≡]` History 列表保持统一（History 路径失效红字 `style::error()` 优先级最高）；悬停时保留青色前景、只叠 `selection` 背景。 |
| **D3** | **WS Active 列表持久化与启动合并** | 持久化**已打开工作区列表（路径及顺序）、当前激活工作区、`shown_git_worktrees` 集合与 `collapsed_groups` 集合**，以及每个工作区自身的 Tab/Pane/Agent 布局。启动时跳过磁盘上已不存在或未获信任的旧目录，恢复其余全部有效工作区及展开/折叠态；**若启动目录 `cwd` 已在恢复列表中，保留上次退出时的激活工作区；若 `cwd` 不在恢复列表中，将其追加/合并到列表并设为当前激活工作区**。 |
| **D4** | **多工作区恢复的后台 PTY 懒启动** | 启动恢复多个已打开工作区时，先只恢复所有工作区的结构状态（Tab/Pane/Agents 列表与标题绑定），**仅对当前激活工作区立即启动真实 PTY 与终端 Agent**；其余后台工作区的 `pty_active = false`，直到用户首次切换到该工作区时才瞬间激活 `pty_active = true` 并拉起其 PTY/Agent 命令（保存布局快照时完整保留未激活工作区已恢复的 Agent/Tab 数据）。 |
| **D5** | **Agents 右键菜单 `Restart` 按钮** | 仅对**终端外部 CLI Agent**（`SidebarAgentKind::Terminal(_)`）在右键菜单中提供 `Restart`（置于 `New agent` 之后），内置 `lx` Agent 不显示。`Restart` 采用与其他危险/中断项一致的**行内红底二次确认**（`Restart` → `Confirm restart`）。执行时**杀掉并重建该窗格的底层 PTY 进程、清屏并重置终端状态、原地重新执行原启动命令**，保留 `[Tn Pm]` 位置、自定义 `title` 与 `prompt` 绑定。 |
| **D6** | **带 `title` 或绑定 `prompt` 的 Agent 退出保留** | 当设置了 `title` 或绑定了 `prompt` 的终端 Agent 自行退出（如 `/exit`、`Ctrl+D`、进程崩溃回到 shell，甚至整个 shell PTY 退出 `exited = true`）时，**不自动删除侧栏 item**，保留其名称、`[Tn Pm]`、标题与 Prompt 绑定进入“已退出保留态”（左侧状态点显示为空心灰点 `○`），并随布局持久化；重启恢复后已退出保留态条目**不自动重跑启动命令**，等待用户手动点 `Restart`。若之后用户在同一窗格手动启动新的 CLI Agent，则无缝接管为运行态并沿用该标题和绑定（`AgentKind` 同步更新为新种类）。**只有用户手动退出**（右键 `Close` 二次确认、关闭所属窗格/标签、或处于已退出态时手动移除全部标题与绑定）才彻底移除该条目。 |

---

## 2. 模块与依赖边界规划

严格遵循 `App`（纯状态）→ `DB`（唯一 `rusqlite`）→ `Event`（唯一 IO/PTY）→ `UI`（只读渲染）边界：

```text
src/
  db/
    mod.rs                                 SCHEMA_VERSION: 36 -> 37，导出 workspace_active 模块
    migration.rs                           新增 migrate_v37_active_ws_and_agent_exit
    migration/schema.rs                    新增 SCHEMA_V37_ACTIVE_WS_AND_AGENT_EXIT
    workspace_active.rs          [新建]    PersistedActiveWorkspaces / CRUD（workspace_open + workspace_git_group_state）
    workspace_layout.rs                    PersistedAgent 新增 terminal_agent_exited: bool
    service.rs                             pump/shutdown 调用 sync_active_workspaces；新增 cached_active_workspaces
    service/active_workspaces.rs [新建]    restore_active_workspaces / sync_active_workspaces（含启动目录合并与信任过滤）
    service/layout.rs                      restore_workspace_layout 适配 terminal_agent_exited（已退出态不重排 pending_launch）
  app/
    effects.rs                             新增 Effect::RestartPanePty { pane: PaneId } 与 Effect::CreateTerminalInWorkspace { path: PathBuf }
    trust.rs                               TrustTrigger::OpenWorktree 增加 after: WorktreeOpenAction
    overlay.rs                             OverlayTarget 新增 UnopenedWorktree(UnopenedWorktreeTarget)；
                                           MenuCommand 新增 OpenWorktree / RestartAgent（requires_confirm 含 RestartAgent）
    state/
      pane.rs                              Pane 新增 terminal_agent_exited: bool；扩展 accepts_agent_title / agent_title_override
      compact.rs                           agent_entries_for_workspace 纳入“已退出但保留标题的终端 Agent”
      workspace.rs                         Workspace 新增 pty_active: bool（默认 true，后台恢复初始 false）
      workspace_layout.rs                  to_persisted_layout 写入 terminal_agent_exited 并在退出保留态持久化 Terminal slot
    update/
      menu.rs                              open_unopened_worktree_menu / open_agent_menu(加 RestartAgent) / activate_menu 分发
      worktree.rs                          open_unopened_worktree_with_action / trust 回调联动
      workspace.rs                         switch_workspace / open_worktree_checkout 等激活 target.pty_active = true
      pane/runtime.rs                      update_pane_agent / mark_pane_exited 保留带标题终端 Agent；新增 restart_terminal_agent
      agent_title.rs                       remove_agent_title 在已退出态清除标题后同步清理残留命令与退出标志
  event/
    mod.rs                                 循环执行 Effect::RestartPanePty（先杀会话再由 reconcile_sessions 重建）与 CreateTerminalInWorkspace
    overlay.rs                             open_right_click_menu 对 workspace_unopened_at 打开 UnopenedWorktree 菜单
    session.rs                             reconcile_sessions 仅启动 workspace.pty_active == true 的终端窗格；
                                           poll_active_agents_at 跳过非 active/非 pty_active 窗格（restoring 除外）
  main.rs                                  run_tui 在 load_workspace_history 后调用 restore_active_workspaces
  ui/
    style.rs                               新增 pub fn workspace_worktree() -> Style（Color::Cyan，无 BOLD）
    text/workspace.rs                      新增 MENU_OPEN_WORKTREE / MENU_RESTART_AGENT / MENU_CONFIRM_RESTART
    overlay/menu.rs                        UnopenedWorktree 标题、OpenWorktree / RestartAgent 文案映射
    left_panel/mod.rs                      Open { child: true } 使用 workspace_worktree()（含 ├─/└─ 与名字）
    left_panel/history.rs                  row.child && entry.exists 使用 workspace_worktree()（含 ├─/└─ 与名字）
```

---

## 3. 五大特性详细设计

### 3.1 特性一：未打开（灰色）Git Worktree 右键菜单

#### 关键状态与目标载荷
在 `src/app/trust.rs` 扩展 `TrustTrigger::OpenWorktree` 的续作动作，确保未信任 worktree 通过信任弹窗后能无缝执行原菜单动作：

```rust
// src/app/trust.rs
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WorktreeOpenAction {
    /// 仅打开并切换到该工作区。
    #[default]
    Focus,
    /// 打开工作区并新建一个终端标签。
    NewTerminal,
    /// 打开工作区并展开/聚焦 Prompt 面板（绑定该 worktree 路径）。
    OpenPrompt,
}

// TrustTrigger::OpenWorktree 新增字段：
// after: WorktreeOpenAction
```

在 `src/app/overlay.rs` 扩展：

```rust
pub enum OverlayTarget {
    // ...
    /// 侧栏未打开（灰色）git worktree 行。
    UnopenedWorktree(crate::app::state::UnopenedWorktreeTarget),
}

pub enum MenuCommand {
    // ...
    /// 侧栏未打开 git worktree：打开并切换过去。
    OpenWorktree,
}
```

#### 右键命中与菜单构建
1. **`src/event/overlay.rs`**（替换 `614-616` 行）：
   ```rust
   if let Some(target) = ui::left_panel::workspace_unopened_at(view, state, col, row) {
       update::open_unopened_worktree_menu(state, target, (col, row));
       return true;
   }
   ```
2. **`src/app/update/menu.rs`**：
   - `open_unopened_worktree_menu(state, target, anchor)`：清理工作区拖拽现场（`workspace_scroll_drag`、`workspace_drag`、`workspace_dragging`、`workspace_drag_moved`），构造菜单：
     - 命令序列：`[MenuCommand::OpenWorktree, MenuCommand::NewTerminal, MenuCommand::OpenPrompt, MenuCommand::CopyPath]`
     - 标题（`src/ui/overlay/menu.rs::menu_title`）：优先 `target.branch.as_deref()`（去 `worktree/` 前缀），回退目录末段名，再回退 `text::MENU_TITLE_WORKSPACE`。
   - `MenuCommand::OpenWorktree` 在 `menu_labels` 映射为 `text::MENU_OPEN_WORKTREE`（`"Open"`，与 `OpenWorkspaceHistory` 复用同一语义文案或新增常量 `MENU_OPEN_WORKTREE = "Open"`）。

#### 执行与异步布局恢复顺序保证（关键防竞争点）
在 `src/app/update/worktree.rs` 新增 `open_unopened_worktree_with_action(state: &mut AppState, target: UnopenedWorktreeTarget, action: WorktreeOpenAction)`（原 `open_unopened_worktree` 委托 `WorktreeOpenAction::Focus`）：
- **Case 1：该 checkout 恰好已打开**（`open_workspace_for_checkout(state, &target.path)` 返回 `Some(index)`）：
  - `Focus` → `switch_workspace(state, index)` + `focus_panes` + `ensure_main_workspace`；
  - `NewTerminal` → `create_terminal_in_workspace(state, index)` + `ensure_main_workspace`；
  - `OpenPrompt` → `open_prompt_for_workspace(state, index)` + `ensure_main_workspace`。
- **Case 2：目录在磁盘上已不存在**（`!target.path.is_dir()`）：
  - 沿用现有清理逻辑：从 `repo_worktrees` 剔除、清理空 `shown_git_worktrees`/`collapsed_groups`、触发主仓库 git 刷新、弹出 `ToastKind::Danger`（`TOAST_DIRECTORY_NOT_FOUND`）。
- **Case 3：目录存在且未打开**：
  - 推入 `Effect::CheckTrust { path, root: Some(repo_root), trigger: TrustTrigger::OpenWorktree { ..., after: action } }`。
  - 信任通过后（`src/app/update/trust.rs::resume_trust` -> `open_worktree_checkout_with_action`）：
    1. 执行 `open_worktree_checkout` 插入新工作区并推入 `Effect::RestoreWorkspaceLayout { path }`；
    2. 若 `action == WorktreeOpenAction::OpenPrompt`：同步调用 `open_prompt_for_workspace(state, child)`（只改 `prompt_collapsed` / `prompt_root` / `focus_prompt`，不污染 `tabs` 与 `layout_dirty`，不会阻断下一帧 `RestoreWorkspaceLayout`）；
    3. 若 `action == WorktreeOpenAction::NewTerminal`：**不可在同帧直接调用 `create_terminal_in_workspace`**（否则 `tabs.len() == 2` 与 `layout_dirty == true` 会导致 `restore_workspace_layout_for_path` 跳过恢复旧布局！）。而是额外推入 `Effect::CreateTerminalInWorkspace { path }`，放到 `Persistence::pump_restore_layouts`（`src/db/service.rs:170`）之后或同函数尾部按序执行：先完成 `RestoreWorkspaceLayout`，再定位该路径对应工作区调用 `create_terminal_in_workspace`。
- **Case 4：`MenuCommand::CopyPath`**：
  - 不校验信任、不打开工作区，直接推入 `Effect::CopyToClipboard { text: target.path.display().to_string(), anchor: None }`（菜单已关闭，全局 toast）。

---

### 3.2 特性二：Git Worktree 项字体颜色区分（含 `├─` / `└─`）

#### 语义样式定义（`src/ui/style.rs`）
```rust
/// 侧栏已打开的 Git worktree 子项（含 `├─`/`└─` 连接符与分支名）：
/// 非加粗青色，既区别于普通白字工作区与主仓库，也区别于灰色未打开 worktree 与加粗 `accent()` 标记。
pub fn workspace_worktree() -> Style {
    Style::default().fg(Color::Cyan)
}
```
> 约束遵守：禁止使用 `Modifier::BOLD`，避免与 `accent()`（激活/标记）冲突；不设置 `bg`，以便在 hover 时通过 `highlight.patch(style::workspace_worktree())` 叠加 `selection()` 的 `Indexed(240)` 底色同时保持 `Color::Cyan` 前景。

#### Active 列表渲染（`src/ui/left_panel/mod.rs:141-207`）
在 `WorkspaceRowKind::Open` 分支：
```rust
let worktree_style = highlight.patch(style::workspace_worktree());
let content_style = if *child { worktree_style } else { item_style };
let prefix_style = if *parent {
    if *git_worktrees_shown {
        highlight.patch(style::accent())
    } else {
        item_style
    }
} else if *child {
    worktree_style
} else if flat_item && !active {
    highlight.patch(style::muted_on_border())
} else {
    item_style
};
```
- 行首激活标记 `❯ ` / `"  "`：沿用 `item_style`（与其他项一致）；
- 连接符 `  ├─ ` / `  └─ `：使用 `prefix_style` → 对已打开子项为 `worktree_style`（青色）；
- 分支/工作区名字：使用 `content_style` → 对已打开子项为 `worktree_style`（青色）；
- 后缀去重序号 `" N"` 与初始标记 `" *"`：继续使用 `mark_style = highlight.patch(style::accent())`（青色加粗）；
- `UnopenedWorktree` 行（`mod.rs:209-245`）：继续保持整行 `style::muted_on_border()`（暗灰），与已打开青色 worktree 形成明确层次。

#### History 列表同步（`src/ui/left_panel/history.rs:178-235`）
为保持侧栏视觉一致性：
- `item_style`：若 `entry.exists` 且 `row.child`，使用 `highlight.patch(style::workspace_worktree())`；若 `entry.exists` 且 `!row.child`，使用 `style::text().patch(highlight)`；若 `!entry.exists`，维持 `highlight.patch(style::error())`（红字告警优先）。
- `prefix_style`：若 `row.child && entry.exists`，使用 `item_style`（即青色 `workspace_worktree`）；连接符 `  ├─ ` / `  └─ ` 与名字共用该青色。

---

### 3.3 特性三：WS Active 列表持久化与后台 PTY 懒启动

#### 1) SQLite Schema v37（`src/db/migration/schema.rs` + `src/db/migration.rs`）
在 `src/db/mod.rs` 将 `SCHEMA_VERSION` 从 `36` 升至 `37`。新增迁移函数 `migrate_v37_active_ws_and_agent_exit`（单事务幂等追加）：

```sql
-- SCHEMA_V37_ACTIVE_WS_AND_AGENT_EXIT
CREATE TABLE IF NOT EXISTS workspace_open (
    position INTEGER PRIMARY KEY CHECK (position >= 0),
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    is_active INTEGER NOT NULL DEFAULT 0 CHECK (is_active IN (0, 1))
);
CREATE INDEX IF NOT EXISTS idx_workspace_open_ws
    ON workspace_open(workspace_id);

CREATE TABLE IF NOT EXISTS workspace_git_group_state (
    repo_root TEXT PRIMARY KEY,
    shown_git_worktrees INTEGER NOT NULL DEFAULT 0 CHECK (shown_git_worktrees IN (0, 1)),
    collapsed INTEGER NOT NULL DEFAULT 0 CHECK (collapsed IN (0, 1))
);
```
同时在 `workspace_agent` 表增加一列（供特性五使用，同在 v37 事务内幂等 `ALTER TABLE`）：
```sql
ALTER TABLE workspace_agent
    ADD COLUMN terminal_agent_exited INTEGER NOT NULL DEFAULT 0
    CHECK (terminal_agent_exited IN (0, 1));
```
> 外键安全说明：`workspace_open` 允许同一 `workspace_id` 出现多行（支持极少数用户把同目录打开两次的场景），且带 `ON DELETE CASCADE`——当用户从 History 级联删除某个工作区时，对应 `workspace_open` 行自动清理，不留悬空记录。

#### 2) 持久化快照结构与读写（新建 `src/db/workspace_active.rs`）
```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedOpenWorkspace {
    pub path: PathBuf,
    pub name: String,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedGitGroupState {
    pub repo_root: PathBuf,
    pub shown_git_worktrees: bool,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersistedActiveWorkspaces {
    pub open: Vec<PersistedOpenWorkspace>,
    pub groups: Vec<PersistedGitGroupState>,
}
```
- `Database::save_active_workspaces(&self, snapshot: &PersistedActiveWorkspaces) -> Result<()>`：
  - 单写事务：`DELETE FROM workspace_open` + 按序 `INSERT`（对每条 `path` 先 `ensure_workspace` 拿 `external_id`）；
  - `DELETE FROM workspace_git_group_state` + 写入所有 `shown_git_worktrees == true || collapsed == true` 的 `repo_root` 记录（默认全 false 的无需冗余存行）。
- `Database::load_active_workspaces(&self) -> Result<PersistedActiveWorkspaces>`：
  - `SELECT w.path, w.name, o.is_active FROM workspace_open o JOIN workspace w ON w.external_id = o.workspace_id ORDER BY o.position ASC`
  - `SELECT repo_root, shown_git_worktrees, collapsed FROM workspace_git_group_state`

#### 3) 内存态扩展：`Workspace.pty_active` 与快照提取
- 在 `src/app/state/workspace.rs` 给 `Workspace` 新增：
  ```rust
  /// 本工作区的终端窗格是否允许启动 PTY（默认 true；启动时恢复的后台工作区为 false，首次切入时激活）。
  pub pty_active: bool,
  ```
  - `Workspace::single_terminal` 初始化 `pty_active: true`。
  - `AppState::all_active_pty_pane_ids(&self) -> Vec<PaneId>`（供 `reconcile_sessions` 使用）：仅遍历 `ws.pty_active == true` 的工作区窗格！
  - `AppState::to_persisted_active_workspaces(&self) -> PersistedActiveWorkspaces`：
    - 收集所有 `cwd.is_some()` 的 `state.workspaces`，记录 `is_active: idx == state.active_workspace`；
    - 合并 `state.shown_git_worktrees` 与 `state.collapsed_groups` 的并集构造 `groups`（按 `repo_root` 排序以保证指纹稳定）。

#### 4) 启动恢复与合并算法（`src/db/service/active_workspaces.rs` + `src/main.rs`）
`main.rs` 启动流程调整为：
1. `persistence.load_workspace_history(&mut state);`（登记启动目录并加载 History 自定义名/位置）；
2. `persistence.restore_active_workspaces(&mut state);`（替代原先写死的 `restore_workspace_layout(&mut state, 0)`）。

`Persistence::restore_active_workspaces(&mut self, state: &mut AppState) -> bool` 详细步骤：
1. 记录启动时由 `AppState::demo()` 建立的初始目录 `startup_cwd`（规范化 `canonical_path`）与 `startup` 配置；
2. 读取 `db.load_active_workspaces()`；若 `open` 为空（首次运行或库不可用），回退对已有 `state.workspaces`（index 0）执行 `self.restore_workspace_layout(state, 0)`；
3. 遍历 `persisted.open`，过滤无效目录：
   - `!entry.path.is_dir()` → 跳过；
   - 信任检查：`self.is_trusted_or_repo_trusted(&entry.path)` 为 false → 跳过（绝不绕过信任门）；
   - 通过历史条目 `state.workspace_history.entries` 查找并回填 `name` / `name_is_manual`（同 `apply_workspace_history`）。
4. **合并启动目录 `startup_cwd`**：
   - 设 `startup_idx = restored.iter().position(|ws| same_canonical(ws.cwd, startup_cwd))`；
   - 若 `startup_idx` 为 `Some(i)`（启动目录已在恢复列表中）：
     - 标记 `restored[i].is_initial = true`；
     - `active_workspace` 优先取 `persisted.open` 里 `is_active == true` 的那一项（若该项因目录被删而跳过，则回退 `i`）。
   - 若 `startup_idx` 为 `None`（用户在全新目录启动 `lx`）：
     - 若启动目录是 linked worktree 且其主仓库不在恢复列表中，沿用既有规则补建主仓库（若已信任）并插在前面；
     - 将初始 `startup` 工作区追加到列表（若为 linked worktree 则插到所属仓库块末尾，同 `open_worktree_checkout`），标记 `is_initial = true`；
     - **将 `active_workspace` 设为该新启动目录的下标**。
5. 恢复分组折叠/展开状态（过滤仅保留在打开或相关联的有效 `repo_root`）：
   - `state.shown_git_worktrees` 写入 `shown_git_worktrees == true` 的规范化 `repo_root`；
   - `state.collapsed_groups` 写入 `collapsed == true` 的规范化 `repo_root`。
6. **逐工作区恢复布局与懒启动标记**：
   - 将 `state.workspaces` 设为组装好的列表，`state.active_workspace = target_active`；
   - 对每个 `i in 0..state.workspaces.len()`：
     - 设置 `state.workspaces[i].pty_active = (i == target_active)`；
     - 调用 `self.restore_workspace_layout(state, i)` 恢复其 Tabs / Panes / Agents 元数据（保留未切换工作区的 `pending_launch` 与 `restoring_agent`，不立即起进程）。
   - 刷新 `state.cached_active_workspaces` 与当前显示工作区的 Prompt 绑定（`load_displayed_draft` 或保持初始工作区草稿对齐）。

#### 5) 切入工作区懒激活与实时去重落盘
- **懒激活 PTY**：在 `switch_workspace`（`src/app/update/workspace.rs:385`）、`open_worktree_checkout`、`create_terminal_in_workspace`、`open_prompt_for_workspace`、`create_workspace_with_cwd`、`open_workspace_history_trusted` 等所有可能把某工作区设为或切为可见的入口，确保 `state.workspaces[idx].pty_active = true`。
  - 在 `reconcile_sessions`（`src/event/session.rs:249`）中将 `state.all_pane_ids()` 改为 `state.all_active_pty_pane_ids()`（即仅 `pty_active == true` 的工作区）。
  - 当用户切到一个此前 `pty_active == false` 的工作区时，`switch_workspace` 将其置为 `true`；事件循环末尾/下一轮执行 `reconcile_sessions` 立即 spawn 其全部终端 PTY，并在 spawn 时刻将 `pending_launch.at = spawn_now + 150ms`、`restoring_agent.deadline = spawn_now + 5s`，实现无缝拉起终端与恢复的 Agent。
- **后台工作区防误清**：
  - `poll_active_agents_at`（`src/event/session.rs:187`）只轮询 `active_pane_ids()`，加上 `restoring_agent.is_some()` 的窗格 —— 注意：`restoring_agent` 校验时必须同时满足所属工作区 `ws.pty_active == true`（否则后台还没启动 PTY 的工作区在 5s 后会被误判定为 `snapshot == None` 而清空恢复的 `pane.agent`！）。**这是极关键的不变量**：
    ```rust
    // event/session.rs & event/layout.rs
    // 只有所属工作区 pty_active == true 的窗格才参与 restoring_agent 轮询与到期检查！
    ```
- **增量同步与退出兜底**：
  - `Persistence` 维护 `cached_active_workspaces: Option<PersistedActiveWorkspaces>`；
  - `Persistence::pump()` 末尾（与 `sync_dirty_workspace_layouts` 并列）与 `Persistence::shutdown()` 末尾调用 `self.sync_active_workspaces(state)`：仅当 `state.to_persisted_active_workspaces() != cached` 时开启单事务写入 SQLite 并更新缓存。零轮询写盘开销，且覆盖打开/关闭/拖拽排序/切换激活/`Show git worktrees`/折叠组全部场景。

---

### 3.4 特性四：Agents 右键菜单增加「Restart」（二次确认）

#### 菜单项与文案（`src/app/overlay.rs` / `src/ui/text/workspace.rs` / `src/ui/overlay/menu.rs`）
- `MenuCommand::RestartAgent`；`MenuCommand::requires_confirm` 将其纳入 `true`。
- `src/ui/text/workspace.rs` 新增常量：
  ```rust
  pub const MENU_RESTART_AGENT: &str = "Restart";
  pub const MENU_CONFIRM_RESTART: &str = "Confirm restart";
  ```
- `open_agent_menu`（`src/app/update/menu.rs:246-287`）：
  ```rust
  let mut commands = vec![MenuCommand::NewAgent];
  if matches!(kind, SidebarAgentKind::Terminal(_)) {
      commands.push(MenuCommand::RestartAgent);
  }
  commands.push(MenuCommand::EditAgentTitle);
  // ... OpenPrompt, RemoveAgentTitle, CloseAgent
  ```
- `menu_labels`：`MenuCommand::RestartAgent` 在 `confirming` 时返回 `text::MENU_CONFIRM_RESTART`，否则返回 `text::MENU_RESTART_AGENT`。

#### 执行重启状态转换与 PTY 重建
在 `src/app/effects.rs` 新增：
```rust
/// 杀掉并重建指定终端窗格的底层 PTY 进程（用于侧栏 Agent 右键重启）。
RestartPanePty { pane: crate::tiling::PaneId },
```
在 `src/app/update/pane/runtime.rs` 新增 `restart_terminal_agent(state: &mut AppState, workspace: usize, tab: usize, pane_id: PaneId, kind: SidebarAgentKind)`:
1. 校验 `state.active_workspace == workspace` 且 `kind` 为 `SidebarAgentKind::Terminal(agent_kind)`，且目标窗格存在并当前在 `agent_entries()` 中存在该条目（覆盖运行态与已退出保留态）；
2. 从目标 `pane` 解析启动命令：
   ```rust
   let command = pane
       .terminal_agent_command
       .clone()
       .filter(|cmd| !cmd.trim().is_empty())
       .or_else(|| crate::detect::launch_names(agent_kind).first().copied().map(str::to_string))
       .unwrap_or_default();
   ```
3. 原地复位窗格运行时态（**不删窗格、保留 `pane.terminal_agent_title` 与 `[Tn Pm]` 位置**）：
   - 获取原尺寸 `(cols, rows) = pane.terminal.size()`，重置终端仿真缓冲：`pane.terminal = Terminal::new(cols, rows)`（清屏并复位光标与模式，避免旧残影干扰）；
   - `pane.exited = false;`
   - `pane.terminal_agent_exited = false;`
   - `pane.terminal_agent_command = (!command.is_empty()).then_some(command.clone());`
   - `pane.agent = Some(PaneAgentSnapshot { kind: agent_kind, state: AgentState::Idle, title: None });`
   - 若 `!command.is_empty()`：设置 `pane.pending_launch = Some(PendingAgentLaunch { command, at: now + AGENT_LAUNCH_DELAY })` 与 `pane.restoring_agent = Some((agent_kind, now + TERMINAL_AGENT_RESTORE_GRACE))`；
   - 标记布局脏位 `workspace::mark_pane_layout_dirty(state, pane_id)` 并切换聚焦该窗格视图（或保持当前视图？建议保持或聚焦到该窗格以便观察重启输出——调用 `focus_agent_pane_view(state, pane_id, PaneView::Terminal)` 可直接切到终端窗格看重启过程，若不希望跳转也可只重启不切视图，不过点击 Restart 后在对应窗格看到重拉起更直观，这里保留原窗口焦点或在测试中明确约定：建议**不强行打断当前窗格焦点，仅原地重启；或与 `NewAgent` 不同，保留当前视图焦点**，待验证细节时保持简洁只改窗格状态即可）；
   - 推入 `Effect::RestartPanePty { pane: pane_id }`。
4. 在事件循环（`src/event/mod.rs` / `src/event/session.rs`）处理 `Effect::RestartPanePty { pane }`：
   - 若 `sessions.remove(&pane)` 返回 `Some(mut old)`，调用 `old.kill()` 杀掉旧 PTY 子进程；
   - 紧接执行 `session::reconcile_sessions(state, &mut sessions, &sender)`（或下一轮 loop 头部 `reconcile_sessions` 立即执行），立即为该 `PaneId` spawn 新 `PtySession`，并锚定 `pending_launch.at = spawn_now + 150ms`、`restoring_agent = spawn_now + 5s`。
   - 为防止 `Persistence::pump` 把 `Effect::RestartPanePty` 当作持久化效应拦截，在 `src/db/service.rs::is_network_effect`（或事件层专门的 `session::apply_pty_effects`）在 `pump_with_layout_sync` 之前提取并执行 `RestartPanePty`！

---

### 3.5 特性五：带 `title` 或绑定 `prompt` 的 Agent 退出不自动删除

#### 核心数据结构变更（`src/app/state/pane.rs`）
在 `Pane` 新增字段：
```rust
/// 终端 CLI Agent 已退出，但因设置了自定义标题或绑定了 Prompt 页而在侧栏保留条目；
/// 仅当用户手动关闭条目/窗格/标签，或清除标题与绑定时才移除。
pub terminal_agent_exited: bool,
```
配套方法更新：
1. **`Pane::retained_terminal_agent(&self) -> Option<(AgentKind, AgentState)>`**：
   - 若 `self.agent` 为 `Some(snap)` → 返回 `Some((snap.kind, snap.state))`；
   - 否则若 `self.terminal_agent_exited` 且 `let Some((kind, _)) = self.terminal_agent_title.as_ref()` → 返回 `Some((kind, AgentState::Idle))`（`AgentState::Idle` 在 `text::agent_status_dot` 对应空心圆 `○`，`style::agent_status` 对应 `style::muted()` 灰色）；
   - 否则 `None`。
2. **`AppState::agent_entries_for_workspace`（`src/app/state/compact.rs:46`）**：
   - 将 `if let Some(snapshot) = pane.agent.as_ref()` 改为 `if let Some((kind, agent_state)) = pane.retained_terminal_agent()`，使已退出但有标题/Prompt 绑定的终端 Agent 照常出现在侧栏列表中。
3. **`Pane::accepts_agent_title` & `Pane::agent_title_override`**：
   - `accepts_agent_title(SidebarAgentKind::Terminal(agent))`：当 `self.agent.as_ref().is_some_and(|s| s.kind == agent)` **或** `(self.terminal_agent_exited && self.terminal_agent_title.as_ref().is_some_and(|(k, _)| *k == agent))` 时返回 `true`（允许在已退出保留态继续 `Edit title` / 改绑 Prompt）。

#### 退出、接管与手动清理状态机（`src/app/update/pane/runtime.rs` & `agent_title.rs`）
1. **`update_pane_agent(state, id, snapshot)`**：
   - **当 `snapshot == None`（进程退回 `$SHELL` 或 `mark_pane_exited` 触发）**：
     - 检查 `pane.terminal_agent_title.is_some()`：
       - **有标题或 Prompt 绑定**：
         - **保留** `pane.terminal_agent_title`；
         - **保留** `pane.terminal_agent_command`（若原为空且 `previous_kind` 已知，可兜底写入 `launch_names(prev)[0]`，保证后续 `Restart` 与持久化有命令可用！）；
         - 置 `pane.agent = None`、`pane.terminal_agent_exited = true`；
         - 仅当原 `pane.agent.is_some()` 变为 `None` 时关闭指向旧菜单的弹窗（`close_agent_overlays_for_pane`）并 `mark_pane_layout_dirty`。
       - **无标题且无 Prompt 绑定**：
         - 维持原行为：`pane.terminal_agent_title = None`、`pane.terminal_agent_command = None`、`pane.terminal_agent_exited = false`、`pane.agent = None`。
   - **当 `snapshot == Some(next)`（重新启动了同种或新种 CLI Agent）**：
     - 若 `pane.terminal_agent_title` 为 `Some((_, existing_title))`：
       - 将关联种类同步更新为 `next.kind`：`pane.terminal_agent_title = Some((next.kind, existing_title))`（继承原标题与 Prompt 绑定）；
     - 置 `pane.terminal_agent_exited = false`、`pane.agent = Some(next)`；
     - 若 `previous_kind != Some(next.kind)`：更新/刷新 `pane.terminal_agent_command`（若从 `pending_launch` 未知或旧命令不一致且非刚通过 `pending_launch` 启动，可回退 `None`/新命令），关闭旧弹窗并 `mark_pane_layout_dirty`。
2. **`remove_agent_title`（`src/app/update/agent_title.rs:84`）**：
   - 当用户手动 `Unbind recent` / `Remove title` 将 `terminal_agent_title` 清空后：
   - 若此时 `pane_state.agent.is_none()` 且 `pane_state.terminal_agent_exited` 为真：说明该条目已经退出且不再满足保留条件，立即置 `pane_state.terminal_agent_exited = false` 与 `pane_state.terminal_agent_command = None`（条目立刻从侧栏退出，不再留幽灵项）。
3. **手动关闭 `CloseAgent`（`src/app/update/menu.rs:306`）**：
   - `close_agent` 首先校验条目存在于 `state.agent_entries()`（因为 `retained_terminal_agent` 已将其纳入，`agent_entries()` 命中通过）；
   - 分派 `close_terminal_agent` 删窗格 / 关标签 / 替换末标签，彻底移除该条目与对应 PTY。

#### 持久化与重启恢复适配（`workspace_layout.rs` + `db/service/layout.rs`）
- `PersistedAgent` 新增 `pub terminal_agent_exited: bool`。
- `Workspace::to_persisted_layout`（`src/app/state/workspace_layout.rs:223-265`）：
  - 确定 `terminal_kind` 时依次检查：`pane.agent.map(|s| s.kind)` → `pending_launch` 反推 → **`pane.terminal_agent_exited.then(|| pane.terminal_agent_title.as_ref().map(|(k, _)| *k)).flatten()`**；
  - `terminal_agent_exited = pane.agent.is_none() && pane.pending_launch.is_none() && pane.terminal_agent_exited`。
- `Persistence::restore_workspace_layout`（`src/db/service/layout.rs:155-184`）：
  - 当 `agent.terminal_agent_exited == true` 时：
    - `pane.kind = PaneKind::Terminal;`
    - `pane.terminal_agent_command = Some(command);`
    - `pane.terminal_agent_title = title_override.map(|ov| (kind, ov));`
    - `pane.terminal_agent_exited = true;`
    - **`pane.agent = None;`、`pane.pending_launch = None;`、`pane.restoring_agent = None;`**（不自动重跑命令，保留在侧栏为灰色空心点 `○`，等用户按需右键 `Restart`）。
  - 注意：`restore_workspace_layout_for_path`（`layout.rs:232`）判断“空白单窗格未被占用”时增加 `&& !pane.terminal_agent_exited && pane.terminal_agent_title.is_none()`。
- **补充渲染约束（已退出保留态首行兜底名称）**：
  - `SidebarAgentEntry`（`src/app/state/pane.rs`）与 `AgentListItem`（`src/ui/left_panel/mod.rs`）新增 `pub exited: bool`（由 `agent_entries_for_workspace` 置 `pane.agent.is_none() && pane.terminal_agent_exited`）；
  - `src/ui/text/workspace.rs` 新增常量 `pub const AGENT_EXITED_LABEL: &str = "exited";`；
  - `agent_list_items` 在 `item.exited == true` 时，第一行以 `style::muted().patch(highlight)` 渲染 `"exited"`，不再显示原退出 Agent 名（`claude`/`codex` 等）；第二行标题与 `[Tn Pm]` 归属、右键菜单目标标识仍保留原样以便 `Restart`；当同窗格拉起新 CLI Agent 后自动切回实时 Agent 名。

---

## 4. 风险、边界与验证计划

1. **已打开工作区过多时的启动性能与数据库同步**：
   - `pty_active = false` 保证后台工作区不提前起进程，只在 `switch_workspace` 切入时 spawn；
   - `cached_active_workspaces` 去重保证每帧事件循环不会产生多余 SQLite 写入；
   - **必须验证**：后台未激活工作区在 `poll_active_agents_at` 与 `restoring_agent_due` 中必须被跳过，否则 5 秒宽限到期会清空后台工作区尚未启动的 `pane.agent`。
2. **信任检查不可被绕过**：
   - 恢复 `workspace_open` 时对每条路径执行存在性（`is_dir()`）与信任状态校验（路径自身或其 Git 主仓库被信任）；
   - 未打开灰色 worktree 点击 `New terminal` / `Open prompt` 时走同一套 `TrustTrigger::OpenWorktree`，拒绝时不创建工作区。
3. **测试回归范围**：
   - 既往锁定“右键未打开灰项关闭菜单且不弹新菜单”的测试（`src/event/tests/git_worktrees.rs:64-81`）需按新需求反转为“弹出包含 `Open / New terminal / Open prompt / Copy path` 的菜单”；
   - 既往 `src/ui/left_panel/tests/git_worktrees.rs`、`src/ui/tests.rs`、`src/ui/left_panel/history.rs` 中断言已打开子项 `├─`/`└─` 前景色为 `Reset` 的测试需更新为 `Color::Cyan`；
   - 既往 `src/app/update/tests.rs` 或 `runtime` 测试中断言“Agent 退出后清空 `terminal_agent_title`”的测试需补充“无标题清空、有标题/绑定保留”的分支验证。
4. **最终验证命令**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`（含精准单测 + 全量回归）
