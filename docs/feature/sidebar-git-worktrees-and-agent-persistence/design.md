# 侧栏 Git 工作区展开切换与 Agents 记录持久化 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/sidebar-git-worktrees-and-agent-persistence/`
- **关联任务清单**：[`task.md`](task.md)
- **状态**：**已实现、完成评审修复并合入 `dev`（merge commit `df73eab8`，worktree、分支与隔离库已清理）**
- **规范依据**：
  - `AGENTS.md`
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`

---

## 0. 现状核实与事实基线

在进入方案设计前，已对当前代码库做全量核查（相关模块行号与当前文件行数如下）：

| 维度 | 现状实测 | 对本设计的影响 |
|---|---|---|
| **工作区行模型与渲染** | `src/app/state/workspace.rs:280-369`、`src/ui/left_panel/mod.rs:100-201`（792 行）：Active 列表的 `WorkspaceRow` 仅遍历已打开的 `AppState.workspaces`；只有当同 `repo_root` 已有 `>= 1` 个已打开的 `is_linked` worktree 时才成组显示父项箭头 `▾`/`▸`（`style::accent()`）；否则普通 Git 仓库渲染为平铺项，名称左侧（`❯ ` 右侧）显示 `• `（`WORKSPACE_ITEM_ICON`）。行最右端没有任何符号。 | 1. 后台 Git 刷新需保留该仓库完整的 `entries: Vec<git::WorktreeEntry>`，使单开主仓库也能识别“存在 linked worktree”；<br>2. 将该主项的 `• ` 替换为 `▸`/`▾`；<br>3. 未打开的 worktree 作为轻量预览行（`WorkspaceRowKind::UnopenedWorktree`）按需展开在父项下方，整行使用灰色（`style::muted_on_border()`/`style::muted()`）。 |
| **树形子项 `•` 渲染** | `src/ui/left_panel/mod.rs:158-163`（Active）与 `src/ui/left_panel/history.rs:216-221`（History，974 行）均在 `├─ ` / `└─ ` 之后追加了 `• `；`src/ui/tests.rs`、`src/ui/left_panel/tests.rs`、`src/ui/left_panel/history.rs` 均有对应断言。 | 按需求统一移除 Active 列表与 History (`[≡]`) 列表所有 `├─` / `└─` 子项后的 `• `，同步更新对应测试与 `tui-design-requirements.md`。 |
| **工作区右键菜单与 Trust** | `src/app/update/menu.rs`：工作区菜单固定顺序 `NewTerminal` →（`!git.is_linked && repo_has_linked_worktrees`）`ShowGitWorktrees` / `HideGitWorktrees` → `OpenPrompt` →（`cwd.is_some()`）`CopyPath` → `RenameWorkspace` →（`len > 1`）`CloseWorkspace`。打开未打开 worktree 走 `Effect::CheckTrust` + `TrustTrigger::OpenWorktree { path, branch, is_linked, repo_root, main_branch }`（`src/app/trust.rs`）。原冗余的 `OpenWorktree` 菜单项与 `WorktreeOpen` 弹窗已在收口重构中移除，打开工作区菜单时顺带异步 `request_git_refresh` 保持实时发现。 | 新增 `MenuCommand::ShowGitWorktrees` / `MenuCommand::HideGitWorktrees` 放在 `NewTerminal` 后（仅非 linked 且存在 linked worktree 的主仓库显示），固化菜单打开瞬间文案。点击未打开灰项直接走 `TrustTrigger::OpenWorktree` 打开。 |
| **Git 后台查询** | `src/event/git.rs:23-46`（88 行）已调用 `git::query_worktrees(&cwd)` 拿到完整 `WorktreeList`，但构造 `GitRefresh` 时丢弃了 `list.entries`。 | 让 `GitRefresh::Resolved` 一并携带 `(repo_root, entries)` 写入 `AppState.repo_worktrees`，零额外进程开销即可实时感知盘上所有 worktree。 |
| **Agents 分区与标题** | `src/app/state/compact.rs:24-58`、`src/app/state/pane.rs:54-133`、`src/app/state/lx.rs:446-454`：左侧 `Agents` 分区由当前激活工作区下各 `Tab` 的 `layout.pane_ids()` 树序派生，含 `SidebarAgentKind::Lx`（需 `has_active_session()`）与 `SidebarAgentKind::Terminal(AgentKind)`；标题覆盖 `AgentTitleOverride { text, prompt: Option<AgentPromptRef> }` 仅存内存。 | 必须完整记录每个工作区的 `Tab` 序列（名称、激活索引）、`TileLayout` 树、各窗格 `PaneView`、存活 `Lx`/`Terminal` Agent 的入口/命令/`session_id`/模型/标题与 Prompt 页绑定。 |
| **持久化与启动流程** | `src/db/mod.rs` 基线已由 `dev` 推进至 `SCHEMA_VERSION = 34`（整轮吞吐统计）；`src/db/workspace.rs`（978 行，接近 1000 行上限）；`src/event/mod.rs`（997 行，已逼近 1000 行上限）；`src/main.rs:76-90` 启动时仅构建单工作区单终端 `AppState::demo()`，没有任何 Tab/Pane/Agent 表与启动恢复逻辑；`src/ui/main_content/lx.rs:620` 仅在 `has_history(lx) || loading_session` 时绘制聊天历史。 | 1. 严守单文件 1000 行上限：DB 读写放新文件 `src/db/workspace_layout.rs`，服务执行放 `src/db/service/layout.rs`，事件编排放 `src/event/layout.rs`，测试放独立子模块；<br>2. 新增 `SCHEMA_VERSION = 35` 四张持久化表（避让 `dev` v34，外键级联到 `workspace(external_id)`）；<br>3. `Lx` 恢复时设置 `session_id` + `pending_lazy_load = true` 而不读消息表；用户实际查看/切到该窗格时后台懒加载。 |

---

## 1. 已确认决策汇总（Grill Me 全部 11 项结论 + 补充细则）

| 编号 | 决策维度 | 最终确认结论 |
|---|---|---|
| **D1** | **「显示 Git 工作区」点击行为** | 在侧栏 Active 列表该主工作区下方**轻量展开并列出磁盘上的全部 Git worktree**，默认不批量启动后台 PTY；点击未打开的 worktree 时走信任校验按需打开并激活。 |
| **D2** | **未打开与关闭后的灰色状态** | 显示但未打开的 Git worktree 整行字体颜色使用灰色（对齐 `lx` 底部状态栏上下文统计的 `style::muted()` / `style::muted_on_border()` 语义色）；当主工作区处于“打开 Git 工作区列表”状态时，用户关闭其中一个已打开的 linked worktree，**该 worktree 不从树中消失，而是原地变回灰色且保持不进入（不激活它）**。 |
| **D3** | **默认关闭与双向关闭能力** | 主工作区默认处于**关闭 Git 工作区列表**状态；开启后支持通过右键菜单再次关闭列表。 |
| **D4** | **小三角位置与颜色** | 放在 **`❯` 右侧、工作区名字左侧**（替换原 `•` 图标与现有分组折叠三角的同一列）。**未开启“显示 Git 工作区”时，小三角字体颜色为默认字体色；开启后变为蓝色（`style::accent()`）。** |
| **D5** | **触发资格与作用范围** | 仅作用于 Active 列表；只有**主 checkout（`!git.is_linked`）且所在仓库存在 `>= 1` 个 linked worktree** 时才把 `•` 换为 `▸`/`▾` 并提供右键菜单选项；普通目录、无 linked worktree 的单分支仓库、以及子 worktree 自己均不显示小三角和该菜单项。History (`[≡]`) 列表维持默认全展示。 |
| **D6** | **树形子项去掉 `•`** | 无论 Active 列表还是 History (`[≡]`) 列表，所有带 `├─` 或 `└─` 连接符的子项**均不再显示 `•` 小圆点**，直接渲染 `  ├─ <label>` / `  └─ <label>`；普通非分组顶层项仍保留 `• <label>`。 |
| **D7** | **两套状态分开管理与点击边界** | Active 列表内部将**「已打开 worktree 折叠/展开（`collapsed_groups`）」**与**「是否显示全部 Git 工作区（`shown_git_worktrees`）」**分开管理：<br>1. 右键 `Show git worktrees` / `Hide git worktrees` 专控是否列出全部（含未打开灰色）worktree 并控制小三角的默认色 / 蓝色；开启时同步展开该组以便立即可见；<br>2. 左键直接点击小三角 `▸`/`▾` 仅负责折叠/展开当前已有的可见子项（不影响蓝/默认色，且当未开启列表又无任何已打开子项时点击 `▸` 不自动拉出未打开的 worktree）。 |
| **D8** | **持久化覆盖的 Agent 类型** | **内置 `lx-*` Agent**（`lx-native` / `lx-hybrid` / `lx-automation` / `lx-web-*`）与**终端外部 CLI Agent**（`claude` / `codex` / `gemini` / `agy` / `opencode` / `cursor` / `pi` / `kimi`）两类全部持久化；重启后终端 Agent 在对应 Tab 和 Pane 自动重新执行启动命令拉起新进程。 |
| **D9** | **工作区恢复范围** | 按工作区目录路径独立保存与按需加载：**启动应用时只恢复当前启动工作区（若在 worktree 内启动含自动补开的主仓库）的 Tab / Pane / Agent**；后续从 History (`[≡]`) 或 Git worktree 打开其他工作区时，同步加载该工作区上次保存的布局与 Agent；不自动打开上次顺手点开过的无关工作区。 |
| **D10** | **顶部 Tab 与窗格结构保存粒度** | **完整保存工作区下所有顶部 Tab**（顺序、自定义 Tab 名、`active_tab`）、每个 Tab 的完整 BSP `TileLayout` 分屏树与聚焦窗格、每个窗格当前视图（`PaneView::Lx` / `PaneView::Terminal`）以及挂在窗格上的 Agent 记录（含不含 Agent 的普通 Tab/窗格一并保留，确保 `[Tn Pm]` 编号与位置 100% 一致）。 |
| **D11** | **`lx` 消息列表懒加载语义** | 启动应用时不加载任何 Agent 的聊天消息列表，仅恢复布局、`session_id`、入口模式、模型与标题；当用户**实际切到并查看某个未加载消息的 `lx-native` 窗格**时，自动在后台按 `session_id` 懒加载该会话的消息列表（若库中该会话已被删，则自动降级回空白会话）。 |
| **D12** | **标题细节与实时落盘时机** | 持久化同时保存标题文本 `text` 与可选的 Prompt Recent 页绑定 `AgentPromptRef { item_id, page_id }`（重启后状态色与 `Open prompt` 仍有效，原页已删则降级为纯文本标题）；采用**变更时实时同步落库 + 退出前兜底刷新**，避免进程被强杀后丢失布局与 Agent 记录。 |

---

## 2. 模块拆分与文件行数规划

严格遵守 `AGENTS.md` 与 `docs/standards/project-directory-structure.md` 的依赖方向与单文件 ≤ 1000 行红线：

```text
src/
  tiling.rs                          新增 TileNodeSnapshot / TileLayoutSnapshot（纯标准库，不引 serde）
  app/
    effects.rs                       新增 SaveWorkspaceLayoutSnapshot / RestoreWorkspaceLayout 效应
    overlay.rs                       MenuCommand 新增 ShowGitWorktrees / HideGitWorktrees（并移除 OpenWorktree / WorktreeOpen）
    state.rs                         AppState 新增 repo_worktrees、shown_git_worktrees、workspace_unopened_hover
    state/
      pane.rs                        Pane 新增 terminal_agent_command、restoring_agent
      lx/chat.rs & chat/queries.rs   LxChat 新增 pending_lazy_load: bool（按职责拆出 queries.rs 保持 ≤ 1000 行）
      workspace.rs                   Workspace 新增 layout_dirty、git_pending；WorkspaceRow 升级为含 Open / UnopenedWorktree；
                                     workspace_rows() 纳入 repo_worktrees 与 shown_git_worktrees
      workspace_layout.rs     [新建] Workspace ↔ PersistedWorkspaceLayout（DB DTO）转换与快照抽取
    update/
      menu.rs                        open_workspace_menu 追加 ShowGitWorktrees / HideGitWorktrees 并刷新 git；activate_menu 分派
      worktree.rs                    apply_git_refresh 写入 repo_worktrees；新增 toggle_git_worktrees / open_unopened_worktree；
                                     open_worktree_checkout 插入到同仓库组末尾后、继承历史自定义名；移除 WorktreeOpen 弹窗逻辑
      workspace.rs                   close_workspace 关闭首开主工作区前保存布局快照；tab/pane 变更标记 layout_dirty
      pane.rs & pane/runtime.rs      set_lx_entry / set_ai_web_site / toggle_pane_view / update_pane_agent / focus_agent_pane_view 标记脏位（拆出 runtime.rs 保持 ≤ 1000 行）
      agent_title.rs                 commit_agent_title / remove_agent_title 标记工作区 layout_dirty
      interaction.rs                 新增 set_workspace_unopened_hover；next_deadline 纳入 restoring_agent 截止时刻
      workspace_list.rs              clamp/scroll 对接完整 rows 长度
  db/
    mod.rs                           SCHEMA_VERSION 升为 35，重导出 workspace_layout 公共类型
    migration.rs                     新增 migrate_v35_workspace_layout（保留 dev v34）
    migration/schema.rs              新增 SCHEMA_V35_WORKSPACE_LAYOUT DDL
    workspace_layout.rs       [新建] 纯 DB 记录类型（PersistedWorkspaceLayout / PersistedTileLayout 等）与 SQLite CRUD（≤ 450 行）
    service.rs                       pump 调用 sync_dirty_workspace_layouts；shutdown 兜底同步；公开 pump_restore_layouts / restore_workspace_layout
    service/layout.rs         [新建] Persistence 对工作区布局/Agents 的装配、恢复与变更指纹对比缓存（≤ 450 行）
    service/chat.rs & chat_load.rs   load_chat_session_into_pane 拆出 chat_load.rs（≤ 1000 行）：懒加载失效静默降级、保留已恢复的 agent_title_override
  event/
    git.rs                           GitRefresh::Resolved 携带 repo_root 与 Vec<git::WorktreeEntry>（移除 WorktreeListed）
    layout.rs                 [新建] 启动/新开工作区后可见窗格 lx-native 懒加载派发（等待首次 git_pending 解析完成）
    session.rs                       poll_active_agents 增加 restoring_agent 5s 宽限保护；reconcile_sessions 在 PTY spawn 时刻锚定启动延迟与宽限
    mouse/hit.rs                     handle_sidebar_press 支持点击未打开灰项触发打开；workspace_group_toggle_at 受 can_toggle_collapse 门控
    mouse/hover.rs                   更新 workspace_unopened_hover
    overlay.rs                       open_right_click_menu 对未打开灰项返回 false（关闭旧菜单且不弹新菜单）
    mod.rs                           循环头部先执行 pump_restore_layouts 再 reconcile_sessions，并接入 event::layout（≤ 1000 行）
  main.rs                            run_tui 在 load_workspace_history 之后调用 persistence.restore_workspace_layout(&mut state, 0)
  ui/
    left_panel/mod.rs                workspace_items 适配新 WorkspaceRow（▸ 默认色/蓝色、UnopenedWorktree 灰字、子项去掉 `•`）
    left_panel/history.rs            paint_rows 子项去掉 `•`，同步 history tests 偏移
    left_panel/tests/mod.rs          原有 `└─ •` 断言更新；新增测试下沉至 tests/git_worktrees.rs
    left_panel/tests/git_worktrees.rs [新建] Git 工作区切换/灰字/三角颜色/关闭回灰专项测试
    overlay/menu.rs                  ShowGitWorktrees / HideGitWorktrees 映射 `Show git worktrees` / `Hide git worktrees`
    text/workspace.rs                新增 MENU_SHOW_GIT_WORKTREES / MENU_HIDE_GIT_WORKTREES（移除 WORKTREE_OPEN_*）
    tests.rs                         同步更新历史遗留的 `  ├─ • ` / `  └─ • ` 渲染断言并清理 WorktreeOpen 弹窗测试
```

> 说明：`src/ui/left_panel/tests.rs` 当前已有 1308 行。遵循 `code-writing-standards.md`“按场景聚类拆分，单文件建议 ≤ 1000 行、上限 1500 行”，新增的 Git 工作区专项测试放在独立子模块文件（如将 `src/ui/left_panel/tests.rs` 转为 `src/ui/left_panel/tests/mod.rs` + `git_worktrees.rs`，或直接在该 `tests.rs` 内声明 `mod git_worktrees;` 指向 `src/ui/left_panel/tests/git_worktrees.rs`）。

---

## 3. 特性一详细设计：侧栏 Git 工作区展示切换与树形图标调整

### 3.1 后台 Git 列表查询与缓存

当前 `src/event/git.rs` 调用 `git::query_worktrees(&cwd)` 后只提取了当前 checkout 的 `WorkspaceGit`，丢弃了同仓库的其他 `entries`。

改造方案：

```rust
// src/app/update/worktree.rs
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWorkspaceGit {
    pub checkout: Option<WorkspaceGit>,
    /// 非仓库时为空；为仓库时保存完整的 `git worktree list --porcelain`（过滤 bare 前或由应用层过滤）。
    pub repo_root: Option<PathBuf>,
    pub worktrees: Vec<git::WorktreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitRefresh {
    Resolved(ResolvedWorkspaceGit),
    Failed,
}
```

- 在 `src/event/git.rs` 中，当 `git::query_worktrees(&cwd)` 返回 `WorktreeQuery::Repository(list)` 时：
  - 将 `list.repo_root` 与 `list.entries` 一并塞入 `ResolvedWorkspaceGit`；
  - `NotRepository` 时 `checkout = None, repo_root = None, worktrees = Vec::new()`。
- 在 `AppState`（`src/app/state.rs`）新增两个仅存内存的状态字段：
  ```rust
  /// 按仓库主根 `repo_root` 缓存的磁盘 worktree 列表（后台 git 查询更新）。
  pub repo_worktrees: HashMap<PathBuf, Vec<git::WorktreeEntry>>,
  /// 通过右键菜单「Show git worktrees」开启了全量 worktree 展示的仓库根集合；默认空（关闭）。
  pub shown_git_worktrees: Vec<PathBuf>,
  /// 鼠标悬停的未打开（灰色）worktree 路径；仅用于高亮展示，不触发拖拽排序。
  pub workspace_unopened_hover: Option<PathBuf>,
  ```
- 在 `apply_git_refresh` 中：
  - `Resolved` 到达时若 `repo_root` 存在，更新 `state.repo_worktrees.insert(repo_root, resolved.worktrees)`（过滤保留非 bare 且可展示条目，或原样保存由 `workspace_rows` 过滤 `is_bare`）。
  - 注意：更新 `repo_worktrees` 仅刷新该仓库的 worktree 快照，**不自动加入 `shown_git_worktrees`**（保持默认关闭规则）。

### 3.2 状态组合真值表与 `workspace_rows()` 算法

定义每个非 linked 主工作区（若同一仓库有多个主 checkout，按现有规则取创建最早的作为父项 `parent`）的三项独立属性：

1. **是否具备 Git 工作区** `has_worktrees(repo_root)`：
   - `state.repo_worktrees.get(repo_root)` 中存在至少 1 条非 bare 且 `path != repo_root` 的 linked worktree，**或** `state.workspaces` 中已打开至少 1 个同 `repo_root` 的 `is_linked` 工作区。
2. **是否开启了“显示 Git 工作区”** `shown`：
   - `state.shown_git_worktrees.iter().any(|p| p == repo_root)`（默认 `false`）。
   - **唯一决定小三角颜色**：`false` → 默认字体色（`item_style`，无 hover 时即终端默认前景）；`true` → 蓝色（`highlight.patch(style::accent())`）。
3. **是否处于折叠态** `group_collapsed`：
   - `state.collapsed_groups.iter().any(|p| p == repo_root)`（默认 `false`）。
   - **重要边界处理**：如果 `shown == false` **且** 该仓库下**没有任何已打开的子 worktree**（`opened_children == 0`），则物理上没有任何可展开行：
     - 渲染小三角字形强制为 `▸`（`WORKSPACE_GROUP_COLLAPSED`），视觉上呈收起态；
     - `can_toggle_collapse = false`（左键点击小三角不切换 `collapsed_groups`，也不自动触发 `Show git worktrees`）。
   - 如果 `shown == true` **或** `opened_children > 0`：
     - 小三角字形严格跟随 `group_collapsed`（`▸` vs `▾`）；
     - `can_toggle_collapse = true`（点击小三角仅切换 `collapsed_groups`，不改变 `shown` 状态及颜色）。

#### 行模型定义（`src/app/state/workspace.rs`）

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkspaceRowKind {
    Open {
        index: usize,
        child: bool,
        parent: bool,
        collapsed: bool,
        /// 仅 `parent == true` 有效：是否开启了「Show git worktrees」（控制小三角蓝色 vs 默认色）。
        git_worktrees_shown: bool,
        /// 仅 `parent == true` 有效：是否允许点击小三角折叠/展开（`shown || opened_children > 0`）。
        can_toggle_collapse: bool,
        child_index: Option<u32>,
    },
    UnopenedWorktree {
        repo_root: PathBuf,
        path: PathBuf,
        branch: Option<String>,
        main_branch: Option<String>,
        label: String,
        child_index: Option<u32>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRow {
    pub kind: WorkspaceRowKind,
}
```

（为减少既有调用方改动，可在 `WorkspaceRow` 提供 `open_index(&self) -> Option<usize>`、`is_parent(&self) -> bool`、`is_child(&self) -> bool` 等只读辅助方法。）

#### `AppState::workspace_rows()` 组装规则

1. **成组父项判定 (`group_parents`)**：
   - 原逻辑要求“同仓库存在至少 1 个已打开 linked + 至少 1 个非 linked 主项”。
   - 新逻辑放宽为：**只要同 `repo_root` 存在非 linked 主项，且 `has_worktrees(repo_root)` 为真**（哪怕目前只打开了主工作区、磁盘上有 linked worktree），该主项即成为组父项（取 `workspace_created_key` 最小者）。
2. **输出父项及其子项**：
   - 遍历 `self.workspaces`：
     - 若 `index == parent`：
       - 计算 `shown = is_git_worktrees_shown(repo_root)`；
       - 计算该组已打开子项 `opened_children`（`i > parent && git.is_linked`）；
       - 若 `shown` 为真，从 `self.repo_worktrees.get(repo_root)` 中收集所有**未打开且非 bare、非主根**的磁盘 worktree（按 canonical 路径去重排除已存在于 `self.workspaces` 中任一成员的路径）；
       - 计算**未折叠状态下可见的总子项数量**：`total_visible_if_expanded = opened_children.len() + unopened_children.len()`；
       - 计算展示折叠状态：
         - `can_toggle = shown || !opened_children.is_empty()`；
         - `effective_collapsed = if !can_toggle { true } else { is_collapsed(repo_root) }`；
       - 推入父项行 `WorkspaceRowKind::Open { index, parent: true, collapsed: effective_collapsed, git_worktrees_shown: shown, can_toggle_collapse: can_toggle, .. }`；
       - 按固定顺序统一计算同名分支去重序号 `child_index`（先扫已打开子项、再扫未打开磁盘 worktree，保证关闭一个子项变灰时其他子项的去重序号不抖动或遵循同一编号规则）：
         - 若 `!effective_collapsed`：先按原顺序输出全部已打开子项（过滤规则不变），紧接着输出全部未打开预览子项（`UnopenedWorktree`）；
         - 若 `effective_collapsed`：只输出当前 `self.active_workspace` 命中的那个已打开子项（如有），隐藏其余已打开子项与全部未打开预览子项。
       - 注意：为避免后方循环重复输出属于此组的已打开子项（且**修复**当父项后面夹着另一个工作区时子项归位到父项下方显示的问题）：把同组已打开子项直接随父项发出并用 `emitted[child_idx] = true` 跳过（或保持现有索引大于 parent 的顺序——建议按“父项紧跟其组内子项”就近归位发出并记 `emitted` 标记，同时保证 `open_worktree_checkout` 插入新子项时也直接插入到该组尾部，彻底杜绝子项落到其他仓库下方！）。

### 3.3 右键菜单与英文文案

按项目规范（`AGENTS.md`：TUI 一律英文，文案集中在 `src/ui/text/`）：

1. **`src/ui/text/workspace.rs`** 新增常量：
   ```rust
   pub const MENU_SHOW_GIT_WORKTREES: &str = "Show git worktrees";
   pub const MENU_HIDE_GIT_WORKTREES: &str = "Hide git worktrees";
   ```
2. **`src/app/overlay.rs`**：
   - `MenuCommand` 新增 `ShowGitWorktrees` 与 `HideGitWorktrees`（无需二次确认，`requires_confirm()` 返回 `false`），同时移除已被侧栏直出取代的 `MenuCommand::OpenWorktree` 与 `Overlay::WorktreeOpen`。
   - `OverlayTarget::Workspace(usize)` 沿用；打开菜单时按当时状态选定 `ShowGitWorktrees` 或 `HideGitWorktrees`，菜单打开期间文案稳定不漂移。
3. **`src/app/update/menu.rs::open_workspace_menu`**：
   - 命令顺序：
     1. `NewTerminal`
     2. 若 `workspace.git.as_ref().is_some_and(|git| !git.is_linked && state.repo_has_linked_worktrees(&git.repo_root))`：`ShowGitWorktrees` / `HideGitWorktrees`
     3. `OpenPrompt`
     4. 若 `workspace.cwd.is_some()`：`CopyPath`
     5. `RenameWorkspace`
     6. 若 `state.workspaces.len() > 1`：`CloseWorkspace`
   - 若 `workspace.git.is_some()`，打开菜单时顺带异步调用 `request_git_refresh(state, cwd)`，保持磁盘 worktree 实时可见。
4. **`toggle_git_worktrees(state, target)`（`src/app/update/worktree.rs`）**：
   - 取 `target` 的 `git`（要求 `!git.is_linked`）；取 `repo_root = git.repo_root.clone()`。
   - 若 `repo_root` 当前不在 `state.shown_git_worktrees` 中：
     - `state.shown_git_worktrees.push(repo_root.clone())`；
     - 从 `state.collapsed_groups` 中移除 `repo_root`（打开即展开，立刻看到全部工作区）；
     - 顺便调用 `request_git_refresh(state, cwd)`，确保刚在外部终端用 `git worktree add` 新建的 worktree 也能被后台刷新补齐。
   - 若已存在：
     - 从 `state.shown_git_worktrees` 中移除 `repo_root`。

### 3.4 渲染规则、灰色样式与交互细节

1. **父项小三角渲染（`src/ui/left_panel/mod.rs`）**：
   - 字形：`▸`（`collapsed == true`）或 `▾`（`collapsed == false`），**绝不显示 `•`**。
   - 样式：
     ```rust
     let prefix_style = if row.parent {
         if row.git_worktrees_shown {
             highlight.patch(style::accent())
         } else {
             item_style // 即 style::text().patch(highlight) —— 默认字体颜色
         }
     } else ...
     ```
2. **子项去除小圆点 `•`（`src/ui/left_panel/mod.rs` 与 `src/ui/left_panel/history.rs`）**：
   - Active 列表（`src/ui/left_panel/mod.rs`）：
     - `Open` 子项（`child == true`）：`group_prefix` 改为 `format!("{:width$}{tree} ", "", width = WORKSPACE_ITEM_INDENT)`（即 `"  ├─ "` / `"  └─ "`，去掉 `• `）。
     - `UnopenedWorktree` 子项：`marker = "  "`、`group_prefix = "  ├─ "` / `"  └─ "`（`last` 按下一个可见行是否同 `repo_root` 的子项判定）。
     - `UnopenedWorktree` 整行（连接符、分支名、`child_index`）颜色统一使用：
       ```rust
       let unopened_style = highlight.patch(style::muted_on_border());
       ```
       说明：`style::muted_on_border()` 为 `Color::Reset + Modifier::DIM`（无 hover 时与 `lx` 底部状态栏上下文统计的 `style::chat_provider()` / `style::muted()` 显示效果完全一致的灰色；且在鼠标悬停 `highlight = style::selection()` 时保留暗灰前景不变成纯白，与 `flat_item` 灰点行为对齐）。
   - History 列表（`src/ui/left_panel/history.rs:216-221`）：
     - `row.child` 分支改为 `format!("{:width$}{tree} ", "", width = WORKSPACE_ITEM_INDENT)`（同样去掉 `• `），并保留 `entry.exists == false` 时的 `style::error()` 红色语义与缩进列对齐。
3. **关闭工作区回灰不进入（`src/app/update/workspace.rs::close_workspace`）**：
   - 当关闭一个 `git.is_linked` 工作区时，先收集其 `cwd` 与 `git` 信息；
   - 若关闭的是当前激活工作区：切换到相邻其他工作区（注意：已被移除的该 worktree 不再在 `state.workspaces` 中，因此**绝不会进入它**；若关闭的是非激活工作区，激活工作区索引仅按位置前移调整，同样不进入它）；
   - 若主工作区仍打开且该 `repo_root` 在 `state.shown_git_worktrees` 中，同时确保 `state.repo_worktrees[repo_root]` 包含这条被关 worktree（若原先不在缓存中则补入一条 `git::WorktreeEntry` 并可触发一次后台刷新核实磁盘存在性），使该条目立即以**灰色未打开子项**形态留在父项树下，且 `active_workspace` 停留在原处（不进入）。
- **左键点击未打开灰项（`src/event/mouse/hit.rs` & `src/app/update/worktree.rs`）**：
  - `ui::workspace_unopened_at(view, state, column, row) -> Option<UnopenedWorktreeTarget>` 命中未打开灰项行；
  - `handle_sidebar_press` 命中后调用 `update::open_unopened_worktree(state, target)`：
    - 若磁盘目录已删除（`!target.path.is_dir()`），清理 `repo_worktrees` 缓存、刷新主工作区并弹全局 Danger Toast `TOAST_DIRECTORY_NOT_FOUND`；
    - 否则发出 `Effect::CheckTrust { path, root: Some(repo_root), trigger: TrustTrigger::OpenWorktree { path, branch, is_linked, repo_root, main_branch } }`；
    - 信任通过后 `open_worktree_checkout` 继承历史自定义名称、按 `group_parent_index` + `workspace_block` **插入到同仓库组末尾成员之后**（避免受独立重复主 checkout 干扰）并激活它；
    - 因为 `repo_root` 仍在 `state.shown_git_worktrees` 中，列表继续展开显示，只是该行由灰色变为正常默认字体色并在行首显示 `❯`。
5. **右键与拖拽隔离**：
   - 右键落在 `UnopenedWorktree` 行上：不打开 `OverlayTarget::Workspace` 菜单（可忽略或保持原处，不误命中父项或下一行）；
   - 左键点击 `UnopenedWorktree` 行不触发 `begin_workspace_drag`；拖拽其他工作区块越过该行时，落点映射到该组或目标项对应的有效 `Open` 索引。
6. **小三角点击热区门控（`src/ui/left_panel/mod.rs::workspace_group_toggle_at`）**：
   - 仅当 `row.can_toggle_collapse()` 为 `true` 时返回 `Some(index)`；当 `shown == false && opened_children == 0` 时返回 `None`（此时点第 2 列等同于普通行点击：选中/切换该工作区，符合 Q6 方案 A）。

---

## 4. 特性二详细设计：Agents 记录、Tab/Pane 布局持久化与启动懒加载恢复

### 4.1 数据库 Schema 迁移（v35：`src/db/migration.rs` & `src/db/migration/schema.rs`）

将 `src/db/mod.rs` 的 `SCHEMA_VERSION` 递增为 `35`（`v34` 已由 `dev` 整轮吞吐统计使用）。所有新表外键均指向 `workspace(external_id) ON DELETE CASCADE`（与 `workspace_folder`、`workspace_prompt`、`agent_session` 一致，在历史列表删除工作区时自动级联清理）。

```sql
-- src/db/migration/schema.rs: SCHEMA_V35_WORKSPACE_LAYOUT
CREATE TABLE IF NOT EXISTS workspace_layout_state (
    workspace_id TEXT PRIMARY KEY
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    active_tab INTEGER NOT NULL DEFAULT 0 CHECK (active_tab >= 0),
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS workspace_tab (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    name TEXT,
    layout_json TEXT NOT NULL,
    UNIQUE(workspace_id, position)
);
CREATE INDEX IF NOT EXISTS idx_workspace_tab_ws
    ON workspace_tab(workspace_id, position);

CREATE TABLE IF NOT EXISTS workspace_pane (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    tab_position INTEGER NOT NULL CHECK (tab_position >= 0),
    pane_ordinal INTEGER NOT NULL CHECK (pane_ordinal >= 0),
    view TEXT NOT NULL CHECK (view IN ('lx', 'terminal')),
    kind TEXT NOT NULL CHECK (kind IN ('terminal', 'placeholder')),
    lx_entry TEXT NOT NULL CHECK (lx_entry IN ('native', 'hybrid', 'automation', 'ai_web')),
    ai_web_site TEXT NOT NULL CHECK (ai_web_site IN ('deepseek', 'gemini', 'grok')),
    UNIQUE(workspace_id, tab_position, pane_ordinal)
);

CREATE TABLE IF NOT EXISTS workspace_agent (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL
        REFERENCES workspace(external_id) ON DELETE CASCADE,
    tab_position INTEGER NOT NULL CHECK (tab_position >= 0),
    pane_ordinal INTEGER NOT NULL CHECK (pane_ordinal >= 0),
    slot TEXT NOT NULL CHECK (slot IN ('lx', 'terminal')),
    -- lx slot 字段
    lx_entry TEXT CHECK (lx_entry IS NULL OR lx_entry IN ('native', 'hybrid', 'automation', 'ai_web')),
    ai_web_site TEXT CHECK (ai_web_site IS NULL OR ai_web_site IN ('deepseek', 'gemini', 'grok')),
    lx_session_id TEXT,
    lx_session_title TEXT,
    model_provider TEXT,
    model_id TEXT,
    model_variant TEXT,
    -- terminal slot 字段
    terminal_agent_kind TEXT,
    terminal_command TEXT,
    -- 通用侧栏 Agent 标题与 Prompt 绑定（两类共有）
    title TEXT,
    prompt_item_id INTEGER,
    prompt_page_id INTEGER,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(workspace_id, tab_position, pane_ordinal, slot)
);
CREATE INDEX IF NOT EXISTS idx_workspace_agent_ws
    ON workspace_agent(workspace_id, tab_position, pane_ordinal);
```

迁移实现 `migrate_v35_workspace_layout(&mut self) -> Result<()>`（`src/db/migration.rs`）：
- 单事务执行 `SCHEMA_V35_WORKSPACE_LAYOUT`（均为 `CREATE TABLE IF NOT EXISTS` / `CREATE INDEX IF NOT EXISTS`，幂等安全）；
- `ensure_no_foreign_key_violation(&transaction)?;`
- `transaction.pragma_update(None, "user_version", 35)?;`
- 提交事务。

### 4.2 BSP 布局快照（`src/tiling.rs`）

`tiling.rs` 保持“仅依赖 ratatui 几何与标准库”，不引入 `serde`：使用 `pane_ids()` 树序下标 `0..n` 编码叶节点与焦点/折叠窗格。

```rust
// src/tiling.rs
/// 平铺树节点的纯数据快照（叶节点以树序 0 基下标表示）。
#[derive(Debug, Clone, PartialEq)]
pub enum TileNodeSnapshot {
    Pane(usize),
    Split {
        horizontal: bool,
        ratio: f32,
        first: Box<TileNodeSnapshot>,
        second: Box<TileNodeSnapshot>,
    },
}

/// 平铺布局的纯数据快照：树结构、焦点叶序与可选折叠叶序。
#[derive(Debug, Clone, PartialEq)]
pub struct TileLayoutSnapshot {
    pub root: TileNodeSnapshot,
    pub focus: usize,
    pub collapsed: Option<usize>,
}

impl TileLayout {
    /// 导出可持久化的拓扑快照；按 `pane_ids()` 顺序为每个叶节点分配 0 基序号。
    pub fn snapshot(&self) -> TileLayoutSnapshot {
        let ids = self.pane_ids();
        let ordinal_of = |target: PaneId| ids.iter().position(|id| *id == target).unwrap_or(0);
        fn snap_node(node: &Node, ordinal_of: &dyn Fn(PaneId) -> usize) -> TileNodeSnapshot {
            match node {
                Node::Pane(id) => TileNodeSnapshot::Pane(ordinal_of(*id)),
                Node::Split { direction, ratio, first, second } => TileNodeSnapshot::Split {
                    horizontal: *direction == Direction::Horizontal,
                    ratio: *ratio,
                    first: Box::new(snap_node(first, ordinal_of)),
                    second: Box::new(snap_node(second, ordinal_of)),
                },
            }
        }
        TileLayoutSnapshot {
            root: snap_node(&self.root, &ordinal_of),
            focus: ordinal_of(self.focus),
            collapsed: self.collapsed.map(ordinal_of),
        }
    }

    /// 从快照重建 `TileLayout` 并分配全新的 `PaneId` 列表（下标与 `pane_ordinal` 一一对应）。
    /// 快照叶序不合法（如空树、越界或重复序号）时返回 None，由调用方安全降级。
    pub fn from_snapshot(snap: &TileLayoutSnapshot) -> Option<(Self, Vec<PaneId>)> {
        let mut leaves = Vec::new();
        let root = build_node(&snap.root, &mut leaves)?;
        if leaves.is_empty() || snap.focus >= leaves.len() {
            return None;
        }
        // 按存储序号排序回 PaneId 列表，要求严格覆盖 0..leaves.len()。
        leaves.sort_by_key(|(ord, _)| *ord);
        for (expected, (ord, _)) in leaves.iter().enumerate() {
            if *ord != expected {
                return None;
            }
        }
        let ids: Vec<PaneId> = leaves.into_iter().map(|(_, id)| id).collect();
        let focus = ids[snap.focus];
        let collapsed = snap.collapsed.and_then(|ord| ids.get(ord).copied()).filter(|id| *id != focus);
        Some((Self { root, focus, collapsed }, ids))
    }
}
```

### 4.3 `Pane` 与 `LxChat` 新增运行时状态字段

1. **`src/app/state/pane.rs` 中的 `Pane`**：
   ```rust
   /// 终端 CLI Agent 的实际启动命令（`New agent` 写入或从 `launch_names(kind)[0]` 推导），
   /// 供持久化并在重启后于对应 Tab/Pane 自动重新拉起。
   pub terminal_agent_command: Option<String>,
   /// 启动恢复期间的终端 Agent 保护期截止时刻与预期种类：
   /// shell 刚启动尚未把前台进程切换为 `claude`/`codex` 前（如前 5 秒），
   /// `poll_active_agents` 不清掉已恢复的 `agent` 快照与 `terminal_agent_title`。
   pub restoring_agent: Option<(AgentKind, Instant)>,
   ```
   - 保护期规则：
     - `create_agent_tab` 与恢复逻辑写入 `terminal_agent_command`；
     - 恢复时设置 `pane.agent = Some(PaneAgentSnapshot { kind, state: AgentState::Idle, title: None })`、`pane.terminal_agent_title = restored_title`、`pane.pending_launch = Some(PendingAgentLaunch { command, at: Instant::now() + AGENT_LAUNCH_DELAY })` 与 `pane.restoring_agent = Some((kind, Instant::now() + Duration::from_secs(5)))`；
     - `poll_active_agents`（`src/event/session.rs`）检测到匹配 `kind` 时清除 `restoring_agent`（已正常接管）；若 `snapshot` 为 `None` 且 `Instant::now() < deadline` 则跳过清除；若超期仍为 `None` 或换成了其它 `AgentKind`，正常走 `update_pane_agent` 清理。
2. **`src/app/state/lx/chat.rs` 中的 `LxChat`**：
   ```rust
   /// 启动/打开工作区时从持久化布局恢复了 `session_id`，但尚未从 SQLite 加载消息列表；
   /// 当用户切到并查看该 `lx-native` 窗格时触发一次后台懒加载并复位为 false。
   pub pending_lazy_load: bool,
   ```
   - `reset_session_view()` 同步置 `pending_lazy_load = false`。

### 4.4 持久化数据模型与 SQLite 读写（`src/app/state/workspace_layout.rs` & `src/db/workspace_layout.rs`）

在 `src/db/workspace_layout.rs` 定义纯记录类型（`app/` 可安全引用）：

```rust
#[derive(Debug, Clone, PartialEq)]
pub struct PersistedWorkspaceLayout {
    pub active_tab: usize,
    pub tabs: Vec<PersistedTab>,
    pub agents: Vec<PersistedAgent>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PersistedTab {
    pub position: usize,
    pub name: Option<String>,
    pub layout: crate::tiling::TileLayoutSnapshot,
    pub panes: Vec<PersistedPane>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedPane {
    pub pane_ordinal: usize,
    pub view: String,        // "lx" | "terminal"
    pub kind: String,        // "terminal" | "placeholder"
    pub lx_entry: String,    // "native" | "hybrid" | "automation" | "ai_web"
    pub ai_web_site: String, // "deepseek" | "gemini" | "grok"
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedAgent {
    pub tab_position: usize,
    pub pane_ordinal: usize,
    pub slot: PersistedAgentSlot,
    pub lx_entry: Option<String>,
    pub ai_web_site: Option<String>,
    pub lx_session_id: Option<String>,
    pub lx_session_title: Option<String>,
    pub model_provider: Option<String>,
    pub model_id: Option<String>,
    pub model_variant: Option<String>,
    pub terminal_agent_kind: Option<String>,
    pub terminal_command: Option<String>,
    pub title: Option<String>,
    pub prompt_item_id: Option<i64>,
    pub prompt_page_id: Option<i64>,
}
```

#### 从内存 `Workspace` 抽取快照（`src/app/state/workspace_layout.rs`）

关键过滤与提取规则：
1. **Tab 与 Pane 遍历**：按 `workspace.tabs.iter().enumerate()` 与 `tab.layout.pane_ids().into_iter().enumerate()` 一一对应输出 `PersistedTab` 和 `PersistedPane`。
2. **`Lx` Agent 抽取**：
   - 当 `pane.lx.has_active_session()` 为真时，记录 `slot = Lx`：
     - 取 `lx_session_id = pane.lx.chat.session_id.clone()`；
     - 边界处理：若 `has_active_session()` 为真但 `session_id` 尚为 `None`（例如仅在提交途中或跑本地 `!` shell），不写入无效的空 `session_id` 记录（等下一帧 `on_turn_committed` 拿到 `session_id` 后自动落库）；
     - 记录 `lx_entry`、`ai_web_site`、`session_title`、`selection`（provider/model/variant）以及 `pane.lx.chat.agent_title_override`（`text` 与 `PromptPageId::Saved(page_id)`）。
3. **`Terminal` Agent 抽取**：
   - 若 `pane.agent` 为 `Some(snap)`（或仍有待执行的 `pane.pending_launch` 且能由 `detect::identify_agent(&launch.command)` 识别出 `kind`）：
     - 记录 `slot = Terminal`；
     - `terminal_agent_kind = Some(agent_kind_key(kind))`；
     - `terminal_command = pane.terminal_agent_command.clone().or_else(|| pane.pending_launch.as_ref().map(|l| l.command.clone())).or_else(|| Some(detect::launch_names(kind)[0].to_string()))`；
     - 若 `pane.terminal_agent_title` 与当前 `kind` 匹配，记录 `title` 与 `prompt_item_id / prompt_page_id`。

#### SQLite 事务写入（`src/db/workspace_layout.rs::save_workspace_layout`）

1. 通过 `self.ensure_workspace(workspace_path)` 确保 `workspace` 行存在并查得其 `external_id`（复用 `workspace_row_path` 按 canonical 等价匹配已有工作区行，避免与现有历史名称发生冲突）。
2. 在单个 `BEGIN IMMEDIATE` 写事务中：
   - `INSERT INTO workspace_layout_state (...) ON CONFLICT(workspace_id) DO UPDATE ...`
   - `DELETE FROM workspace_tab WHERE workspace_id = ?` → 按 `tabs` 插入最新行；
   - `DELETE FROM workspace_pane WHERE workspace_id = ?` → 按 `panes` 插入最新行；
   - `DELETE FROM workspace_agent WHERE workspace_id = ?` → 按 `agents` 插入最新行。
   （整工作区布局与 Agent 通常仅数条至数十条记录，单事务全量替换简洁、幂等且无残留孤儿行！）

#### SQLite 读取与状态装配（`src/db/service/layout.rs::restore_workspace_layout`）

1. **去重防呆**：调用方确认 `state.workspaces` 中没有**另一个已打开工作区**占用了同一个 canonical `cwd`（防止 `[+]` 复制出一个同目录工作区时重复拉起同一组 `claude` / 争抢同一 `session_id`）。
2. 查询 `db.load_workspace_layout(cwd)`；若返回 `None` 或 `tabs.is_empty()` 直接返回 `false`（保持默认单标签空白窗格）。
3. 按 `PersistedTab` 逐个还原：
   - `TileLayout::from_snapshot(&tab.layout)`；若快照损坏返回 `None` 则安全跳过或降级单窗格（绝不 panic / `unwrap`）；
   - 按 `pane_ordinal` 对照新分配的 `PaneId` 构建 `Pane`：
     - 还原 `kind`、`view`、`lx.entry`、`lx.ai_web_site`；
     - 还原 `Lx` Agent（若存在且 `session_id` 存在）：
       - `pane.lx.chat.session_id = Some(sid)`；
       - `pane.lx.chat.session_title = agent.lx_session_title`；
       - `pane.lx.chat.selection = ...`；
       - `pane.lx.chat.agent_title_override = restored_title`；
       - **`pane.lx.chat.pending_lazy_load = (pane.lx.entry == LxEntry::Native)`**（AI Web 无本地消息表，不需懒加载）；
       - **注意**：此时**不读** `agent_message` / `agent_message_part` / `agent_tool_call`！
     - 还原 `Terminal` Agent（若存在）：
       - 强制 `pane.kind = PaneKind::Terminal`（防止异常状态导致无法起 PTY）；
       - `pane.terminal_agent_command = Some(cmd.clone())`；
       - `pane.agent = Some(PaneAgentSnapshot { kind, state: AgentState::Idle, title: None })`；
       - `pane.terminal_agent_title = restored_title.map(|t| (kind, t))`；
       - `pane.pending_launch = Some(PendingAgentLaunch { command: cmd, at: Instant::now() + AGENT_LAUNCH_DELAY })`；
       - `pane.restoring_agent = Some((kind, Instant::now() + Duration::from_secs(5)))`。
4. 写回 `workspace.tabs = restored_tabs` 与 `workspace.active_tab = persisted.active_tab.min(len - 1)`，同时刷新 `cached_layouts` 避免还原后立刻无谓回写 DB。

### 4.5 变更实时同步与退出兜底（`src/db/service/layout.rs`）

- 在 `Workspace` 上增加 `pub layout_dirty: bool`（默认 `false`），在下列变更点置为 `true`（集中小助手 `mark_workspace_layout_dirty(state, ws_index)` / `mark_pane_layout_dirty(state, pane_id)`）：
  1. Tab 增删改切：`create_tab`、`create_terminal_tab`、`create_agent_tab`、`close_tab`、`switch_tab`、`commit_rename`（`RenameTarget::Tab`）；
  2. Pane 布局与视图：`split_pane`、`close_pane`、`toggle_pane_view`、`focus_pane`（包含 `focus_agent_pane_view`）、`TileLayout::resize_boundary` 拖拽松开时；
  3. Agent 生命周期：`on_turn_committed`、`on_session_loaded_full`、`new_session`、`set_lx_entry`、`set_ai_web_site`、`on_ai_web_session_loaded`、`update_pane_agent`（仅当 `kind_changed` 时写库，状态圆点闪烁 `Idle <-> Working` **不**触发写库！）、`set_agent_title_override`（`commit_agent_title` / `remove_agent_title`）、`close_agent`。
- **落库执行路径**：
  - `Persistence::pump(state)` 末尾调用 `self.sync_dirty_workspace_layouts(state)`：只检查 `ws.layout_dirty == true` 的工作区，导出 `PersistedWorkspaceLayout`，若与 `self.cached_layouts.get(canon_path)` 不同则写库并更新缓存，随后复位 `ws.layout_dirty = false`；
  - `close_workspace(state, target)` 在 `state.workspaces.remove(target)` 之前，若目标为该 canonical 目录的首个打开实例且存在 `cwd`，将该工作区当前快照通过 `Effect::SaveWorkspaceLayoutSnapshot { path, layout }` 推入效应队列（后开副本不覆盖主记录）；
  - `Persistence::shutdown(state)` 遍历所有在开工作区再做一次最终 diff 同步（确保即使窗口分屏拖动比例等未置脏的小变更也安全落盘）。

### 4.6 恢复接入点与 `lx-native` 按需懒加载

1. **所有打开工作区入口统一接入恢复**：
   - **启动主工作区**（`src/main.rs:89`）：`persistence.load_workspace_history(&mut state);` 之后立即执行 `persistence.restore_workspace_layout(&mut state, 0);`；
   - **后续动态打开的工作区**（`ensure_main_workspace`、`open_new_history_workspace`、`open_worktree_checkout`、`create_workspace_with_cwd`）：发出 `Effect::RestoreWorkspaceLayout { path }`，由事件循环头部 `persistence.pump_restore_layouts(state)` 在 `reconcile_sessions` 之前优先执行（并在 `persistence.pump` 触发恢复后同步对齐 PTY 与懒加载，避免为临时空白窗格多起无意义 shell PTY）。
2. **`lx-native` 按需懒加载（`src/event/layout.rs`）**：
   - 在事件循环每轮检查当前激活工作区、当前激活标签内处于可见态且 `view == PaneView::Lx` 的窗格（若 `ws.git.is_none() && ws.git_pending` 则暂缓，待 `GitRefreshed` 解析出真实 `repo_root` 后立即触发）：
     - 若 `pane.lx.entry == LxEntry::Native && pane.lx.chat.pending_lazy_load` 且当前未在加载/未运行流：
       - 若存在 `session_id`：清 `pending_lazy_load = false`，置 `loading_session = true`，入队 `Effect::LoadChatSession { pane, session_id }`；
       - 在 `pending_lazy_load || loading_session` 期间，`try_send`、`/compact`、`/fork`、`/rewind` 与 `!shell` 统一拦截并触发加载等待历史完整回填后再执行；
       - **其余非当前激活标签、或当前停在 `PaneView::Terminal` 的窗格，保持 `pending_lazy_load = true`，启动及空闲期完全不读取其消息列表**！
3. **`load_chat_session_into_pane` 兼容懒加载边界（`src/db/service/chat.rs`）**：
   - 当 `on_session_loaded_full` 到达时：因为恢复阶段已经预置了 `pane.lx.chat.session_id = Some(sid)`，`session_changed` 为 `false`，所以已恢复的 `agent_title_override` **不会被清空**，完美保留侧栏标题与绑定！
   - 若懒加载时发现库中该 `session_id` 已不存在（`!db.is_native_session` 或 `messages` 为空且会话行已删）：
     - 若此前因 `pending_lazy_load` 触发，**静默清理**：复位 `loading_session = false`、`pending_lazy_load = false`、`session_id = None`、`agent_title_override = None`（并置 `layout_dirty = true` 清掉失效记录），让窗格干净降级为空白欢迎页，不弹令人困惑的 `"Session busy"` 错误 toast。

---

## 5. 边界条件、不变量与既有测试调整

### 5.1 核心不变量

1. **父项永不画 `•`，子项绝不画 `•`**：任何带 `▸`/`▾` 或 `├─`/`└─` 的工作区行均不得包含 `WORKSPACE_ITEM_ICON`。
2. **颜色职责分离**：Active 列表父项小三角颜色只由 `shown_git_worktrees` 决定（未显示时默认字体色、显示后 `style::accent()` 蓝色）；灰字未打开子项无论是否 hover 始终保持 dim 灰前景（`style::muted_on_border()`）。
3. **关闭子 worktree 不进入**：关闭已打开 linked worktree 时，若主工作区已开启 Git 工作区展示，它以灰色未打开形态原地留存，且 `active_workspace` 绝不切换进被关闭条目。
4. **重复同目录工作区安全隔离**：同一时间打开两个相同 `cwd` 的工作区时，第二个工作区不自动拉起重复 CLI Agent 或抢占同一 `lx` 会话；写入布局快照以首个工作区为准。
5. **非阻塞与无 `unwrap()`**：Git 查询全部走 `tokio::task::spawn_blocking`；`TileLayout::from_snapshot` 与 DB 反序列化任何坏数据均安全降级并返回 `Option`/`Result`，生产代码严禁 `unwrap()` / `expect()`。
6. **Agent 标题绑定兜底**：恢复时携带的 `AgentPromptRef { item_id, page_id }` 若对应页面已被删除，`agent_title_status` 与 `agent_title_prompt` 安全返回 `None`，仅保留快照文本且自动隐藏 `Open prompt`。

### 5.2 既有测试受影响清单（因 Q4 去掉子项 `•`）

需将以下既有测试中对 `  ├─ • ` / `  └─ • ` 的断言同步更新为 `  ├─ ` / `  └─ `（Prompt 树 `right_panel/prompt/tree/tests.rs` 保持不变）：
- `src/ui/tests.rs`：Lines 2685、2716、2721、2776、2780、3040、3041、3053；
- `src/ui/left_panel/tests.rs`：Lines 1201、1252；
- `src/ui/left_panel/history.rs`：Lines 572（`name_x` 列偏移由 `+ 9` 改为 `+ 7`）、586；
- `docs/standards/tui-design-requirements.md`：更新工作区树形子项格式说明、右键菜单 `Show/Hide git worktrees` 与 Agents 持久化说明。

---

## 6. 验证策略与测试矩阵

### 6.1 单元测试与集成测试

1. **Git 工作区与渲染命中（`src/ui/left_panel/tests/git_worktrees.rs`、`src/app/update/worktree.rs`、`src/app/update/menu/tests.rs`）**：
   - 单开存在 linked worktree 的主仓库时默认关闭列表：父项显示默认色 `▸`（无 `•`），菜单含 `Show git worktrees`；
   - 无 linked worktree 的纯 Git 仓库与非 Git 目录仍显示 `•` 且菜单无该项；
   - 点击 `Show git worktrees` 后：小三角变蓝 `▾`，展示全部 worktree，未打开项为 `style::muted_on_border()` 灰字；菜单变为 `Hide git worktrees`；
   - 点击未打开灰项触发 `TrustTrigger::OpenWorktree` 打开并切至正常字体色、保持列表展开；
   - 主工作区开启列表时关闭其中一个已打开 linked worktree：原地变回灰色且 `active_workspace` 不进入它；
   - 两套状态分离：未开启列表但有已打开子项时点击 `▾`/`▸` 只折叠已打开子项且小三角保持默认色；未开启列表且无已打开子项时点击 `▸` 不展开未打开 worktree；开启列表后点击蓝色 `▾` 可折叠而小三角保持蓝色；
   - Active 与 History 列表树子项均无 `•`。
2. **布局快照与 DB 迁移/CRUD（`src/tiling.rs`、`src/db/migration/tests.rs`、`src/db/workspace_layout.rs`）**：
   - `TileLayout::snapshot` / `from_snapshot` 多层横纵分屏、比例、焦点、折叠与非法快照安全降级；
   - Migration v34 → v35 幂等升级、外键约束、删除工作区时 CASCADE 清理；
   - `save_workspace_layout` / `load_workspace_layout` 完整往返（含空 Tab 保留、自定义 Tab 名、双槽 Agent、Custom 与 Prompt 绑定标题）。
3. **恢复、懒加载与终端保护窗（`src/db/service/layout.rs`、`src/event/session.rs`、`src/event/tests/`）**：
   - 重启恢复 3 个 Tab（含无 Agent Tab、分屏窗格、1 个 `lx-native`、1 个 `lx-web-deepseek`、1 个 `claude`）后的 `[Tn Pm]`、标题与状态；
   - 启动时 `lx-native` `pending_lazy_load == true` 且不加载 DB 消息；切到非激活的该 `lx-native` 标签页后触发 `LoadChatSession` 且 `agent_title_override` 保留；库中会话已删时静默回退空白页；
   - 终端 `claude` 在 5 秒启动宽限窗内不被 `poll_active_agents` 清空标题，接管后保留标题，超期未启动自动收敛；
   - 增量变更实时写库与 `shutdown` 兜底。

### 6.2 验证命令

按影响范围执行：

```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test ui::left_panel
cargo test ui::tests
cargo test db::
cargo test app::
cargo test event::
```
