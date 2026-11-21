# Todo 工作区绑定、全局 Todo、列表管理与 `/addTodo` 顶部 Tab：详细设计方案

> 特性目录：`docs/feature/todo-workspace-binding/`
> 配套执行清单：[task.md](./task.md)
> 代码审查记录：[review.md](./review.md)
> 状态：**已合入 `dev`（merge commit `ec524259`），`.worktrees/todo-workspace-binding` 工作树与 `feat/todo-workspace-binding` 分支已移除；实施、补充需求打磨、Review P1–P3 全部修复及回归验证均已完成**
> 日期：2026-11-21
> 项目：`/Users/yonah/projects/agent/lx-tui`
> 代码检索：`codegraph`（indexed）+ `codebase-memory-mcp`（project `Users-yonah-projects-agent-lx-tui`，ready）
> 规范依据：`AGENTS.md`、`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`

---

## 0. 现状核实与代码基线

通过 `codegraph` 与 `codebase-memory-mcp` 完成全链路核查，现状基线如下：

| 维度 | 现状实测（文件:行号） | 对本设计的影响 |
| --- | --- | --- |
| DB Schema 版本 | `src/db/mod.rs:37` `SCHEMA_VERSION = 37`；v15 建 `todo` 表、v21 增 `entry_date/priority/completed_date` 与 `UNIQUE(entry_date, position)`、v27 增 `group_id` 与 `idx_todo_date_group` | 新增 **v38** 迁移：加 `workspace_key TEXT NOT NULL DEFAULT ''` 列并重建作用域级唯一与分组索引 |
| Todo 持久化 | `src/db/todo.rs`（754 行）所有写路径（`shift_positions_from` / `renumber_date` / `sync_date_todos` / `reorder_todos` / `rollover_todos_to_date` / `restore_todos` / `cleanup_singleton_groups`）均仅按 `entry_date` 过滤 | 所有读写与位置重排必须加 `AND workspace_key = ?`，避免跨工作区撞唯一索引或误清聚合组 |
| Todo 运行时状态 | `src/app/state.rs:322` `pub todo: TodoPanel` 单实例；`src/app/state/todo.rs` 仅含一维按日存储 `items` + `other_dates: BTreeMap<String, Vec<TodoRecord>>` | 升级为二维存储 `(TodoScope, entry_date)`，同时保留当前活跃作用域+当前日期 `items` 的 `position == index` 不变式 |
| 工作区唯一键 | `src/app/state/workspace.rs:301` `Workspace::repo_key()`（Git 取 `repo_root`，非 Git 取 `cwd`）；`src/app/state.rs:687` `prompt_workspace()`（尊重 `prompt_pinned`） | Todo 复用 `Workspace::repo_key()` 作为工作区归属键；遵循 `prompt_workspace()` 与 `[pin]` |
| Todo 工具栏 | `src/ui/right_panel/todo.rs:46-51` `LEFT_BUTTONS = [(New, 3)]`，`RIGHT_BUTTONS = [(Sort, 6)]`；`TodoButton { New, Sort }`（`src/app/tooltip.rs:87`） | 新增 `TodoButton::List` 放左侧（`[≡]`/`[/]`），将 `[+]` 移到右侧紧邻 `[sort]` 左侧（`[+] [sort]`） |
| 右栏底边框 | `src/ui/right_panel/mod.rs:155-205` `render_bottom()` 恒读 `prompt_identity(state)` | `RightTab::Todo` 时改为展示当前 Todo 作用域（`Global` 或对应工作区身份/`(closed)`）；切回 `RightTab::Prompt` 恢复 Prompt 身份 |
| Todo 右键菜单 | `src/app/update/todo.rs:493-541`：`Edit` / 组操作 / `Cycle priority` / `Delete` | 条目菜单新增 `Move to...`（位于 `Cycle priority` 与 `Delete` 之间）；列表管理页新增作用域右键菜单 |
| 模态弹窗模式 | `src/app/overlay.rs`（735 行）+ `src/ui/overlay/new_agent.rs`（320 行：搜索框 + 分割线 + 滚动列表 + 底部胶囊按钮） | 新增 `Overlay::MoveTodo(MoveTodoDialog)`，完整复用 `NewAgent` 视觉与滚动规范，并支持聚合组顶部单条/整组切换 |
| `/addTodo` 选择器 | `src/app/markdown/slash.rs:685` `SlashPanelKind::TodoChooser` 无 Tab；`src/app/state/todo/binding.rs:207` `bind_candidates()` 仅取全局今日；`src/ui/widgets/command_panel.rs:69` 已原生支持 `PanelTab` 与 `tab_at` | `SlashPanelKind::TodoChooser` 增加 `tab` + `workspace_empty` 状态，复用 `command_panel::PanelTab` 渲染顶栏双 Tab 与点击命中 |
| Prompt 页绑定 Todo | `workspace_prompt_page.todo_binding_kind/id` 存全局唯一 Todo ID / `group_id`；`resolve_bound_todo` 与 `jump_to_bound` 在单作用域查 | 升级为全作用域查找；点击底部 `todo_bar` 跳转自动切换到目标 Todo 实际所在作用域与日期 |
| CLI & Web 看板 | `src/cli/todo.rs` / `exec.rs` 无工作区参数；`src/db/todo/query.rs` / `settings/service/todo.rs` 全表聚合 | CLI 补齐可选 `--workspace` / `--global` 与 JSON `workspace` 字段；Web 保持全量聚合零破坏 |

### 单文件行数基线与拆分约束（严守生产 ≤ 1000 行）

| 文件 | 现状行数 | 风险等级 | 本次拆分/控制策略 |
| --- | --- | --- | --- |
| `src/db/migration/schema.rs` | **993** | 红线（余 7 行） | **前置拆分**：转为目录模块 `src/db/migration/schema/{mod.rs, legacy.rs, recent.rs, v38_todo_workspace.rs}` |
| `src/ui/right_panel/prompt/panels.rs` | **987** | 红线（余 13 行） | **前置拆分**：将 Slash / `/addTodo` 面板渲染与命中逻辑抽到 `src/ui/right_panel/prompt/panels/slash.rs`（381 行） |
| `src/db/mod.rs` | **970** | 高（余 30 行） | 仅改常量 `SCHEMA_VERSION = 38` 与 `SCHEMA_VERSION_FOR_TESTS = 38`（净增 0 行，现 970 行） |
| `src/app/state.rs` | **968** | 高（余 32 行） | 不向 `AppState` 散落新增裸字段；Todo 列表管理与移动交互态收敛到 `TodoPanel`（`TodoScopeListState`）与 `Overlay::MoveTodo` 内部 |
| `src/event/mouse/drag.rs` | **919** | 中 | 增加 `move_todo_scroll_drag` 与 `todo_scope_scroll_drag` 分支及紧凑模式守卫，实测 **983 行**（≤ 1000 上限） |
| `src/app/update/menu.rs` | **905** | 中 | 新增 Todo 菜单动作转发给 `super::todo::scope` / `super::todo::move_dialog`，实测 923 行 |
| `src/app/prompt.rs` | **895** | 中 | `PromptTodoAction` 变体扩展，辅助方法放 `src/app/prompt/panel.rs`（794 行） |
| `src/app/markdown/slash.rs` | **874** | 中 | 新增 `TodoChooserTab` 枚举与辅助方法，实测 932 行 |
| `src/db/todo.rs` | **754** | 中 | 核心 CRUD 加 `workspace_key` 过滤与 `restore_todos` 旧分区清理（879 行）；跨作用域移动与批量清理拆入 **`src/db/todo/scope.rs`** |
| `src/app/state/todo.rs` | **645** | 低 | 新增子模块 **`src/app/state/todo/scope.rs`** 承载 `TodoScope` / `TodoScopeMode` / `TodoViewMode` / `TodoScopeRow` / `TodoScopeListState` 与多作用域索引操作；`rollover_dismissed` 升级为 `BTreeSet<TodoScope>` |
| `src/app/update/todo.rs` | **662** | 低 | 新增子模块 **`src/app/update/todo/scope.rs`** 与 **`src/app/update/todo/move_dialog.rs`** |
| `src/ui/right_panel/todo.rs` | **642** | 低 | 新增子模块 **`src/ui/right_panel/todo/scope_list.rs`**，并扩展 `src/ui/right_panel/todo/schedule.rs` 分割线 `yyyy/mm/dd · <ws>` 共享布局 |
| `src/ui/overlay/move_todo.rs` | 新建 | 低 | 独立模块（404 行），单测放 `src/ui/overlay/move_todo/tests.rs` |

---

## 1. 已确认决策汇总（Grill Me Q1–Q8 全部结论）

| # | 决策维度 | 最终确认结论 |
| --- | --- | --- |
| D1 | 工作区绑定粒度 | 复用 `Workspace::repo_key()`：同一 Git 仓库主目录与所有 linked worktree 共享同一份工作区 Todo；非 Git 目录按 `cwd` 独立绑定。DB 侧用规范化路径文本作为 `workspace_key`，不建 `workspace` 外键约束。 |
| D2 | 切换工作区跟随规则与存量迁移 | ① **默认跟随右栏工作区**（`state.prompt_workspace()`，即未 `[pin]` 时随侧栏切换，已 `[pin]` 时停留在被钉住的工作区）；② 手动切入 **`Global`** 后保持停留在 `Global`，左侧栏切工作区不强行切走；手动切入另一工作区 B 后若在左侧栏主动切工作区（未 `[pin]`）则恢复跟随；③ **存量旧数据**在 v38 迁移时统一归入 `Global`（`workspace_key = ''`）；④ `RightTab::Todo` 时右栏底边框显示当前 Todo 作用域（`Global` 或对应工作区身份），切回 `RightTab::Prompt` 恢复 Prompt 身份。 |
| D3 | 工具栏布局与列表管理视图（`[≡]` / `[/]`） | ① 工具栏布局：左侧固定 `[≡]`（列表态变为 `[/]`），右侧 `[+] [sort]`（`[+]` 紧邻 `[sort]` 左侧，列表态隐藏两者，窄屏优先丢 `[sort]` 再丢 `[+]`，`[≡]`/`[/]` 永不丢弃）；支持 `Ctrl/Cmd+L` 切换；② 列表视图结构对齐 Prompt 树视图：顶部搜索框 + 分割线 + 列表；条目固定置顶 `Global`（0 条也常显），其下按 `repo_key` 去重列「已打开工作区（侧栏序）」+「未打开但有 ≥1 条 Todo 的历史工作区（压暗标注 `(closed)`）」；右侧显示 `open/total` 计数，当前查看作用域加标记；③ 左键点击或 `Enter` 直接切入该作用域待办页，`Esc` 或 `[/]` 返回；右键菜单：`Open` / `Clear completed`（行内确认）/ `Move all to Global`（仅非空工作区）/ `Clear all todos`（行内确认，历史工作区清空后自动从列表消失）。 |
| D4 | 右键 `Move to...` 与聚合组移动 | Todo 条目右键菜单新增单一项 `Move to...`；若目标为独立条目，弹窗不显示模式切换；若目标属于聚合组，弹窗顶部显示可切换选项 `This item` / `Entire group`（默认 `This item`，鼠标点击或键盘切换）。移动保留原 `entry_date` 并追加到目标作用域该日期末尾；单条移动自动拆出原组（原组只剩 1 条自动解散为独立条目）；整组移动保持原 `group_id` 与内部顺序。 |
| D5 | `Move to...` 目标列表范围 | 包含 `Global`（置顶）+ 已打开工作区（侧栏顺序）+ 数据库全部历史工作区（按 `repo_key` 去重，排除当前所在作用域，历史未打开项压暗标注 `(closed)`）；复用 `NewAgent` 弹窗模式：顶部搜索框实时过滤 + 分割线 + 滚动列表 + 底部胶囊按钮 `[↵ move] [esc cancel]`。 |
| D6 | `/addTodo` 顶部 Tab 交互 | 复用 `command_panel::PanelTab`：左 Tab 为 `Workspace`（无工作区绑定或工作区今日无待办时显示 `Workspace (none)`），右 Tab 为 `Global`。仅在**首次打开 `/addTodo` 面板**时自动判定：若左 Tab 为 `(none)` 则默认选中 `Global`，否则选中 `Workspace`；打字输入过滤词期间不自动跳 Tab；支持鼠标点击顶部 Tab 与键盘 `←` / `→` 切换。 |
| D7 | Prompt 绑定跨作用域与跳转 | Prompt 页绑定的 `todo_binding_kind/id` 跨所有作用域保持有效（不因待办在 `Global` 或被移走而变 `Missing`），与 `&&&` 模板块双向状态同步照常生效；点击底部 `todo_bar` 跳转到 `RightTab::Todo` 时，自动切到该 Todo 实际所在的作用域与日期（若在列表管理态则自动退回待办视图）并高亮选中。 |
| D8 | CLI 与 Web 看板范围 | 无破坏兼容：DB 全面作用域化；CLI（`lx-tui todo`）新增可选 `--workspace <path>` / `--global` 标志并在 `todo_json` 增 `workspace` 字段，既有调用不破坏；Web 看板（`/api/todo/*`、`assets/todo.js`）维持全量聚合、收紧组查询作用域安全，本次不大改前端布局。 |

---

## 2. 模块与依赖边界规划

严格遵守依赖方向：`app`（纯内存、无 IO、不引用 `ui`）→ `db`（唯一 rusqlite）→ `event`（唯一 IO/编排）→ `ui`（只读渲染、不改状态）。

```text
src/
  db/
    mod.rs                            [修改] SCHEMA_VERSION = 38
    migration.rs                      [修改] 追加 migrate_v38_todo_workspace()
    migration/
      schema/
        mod.rs                        [拆分] 聚合导出各版本 DDL 常量
        legacy.rs                     [拆分] 历史版本（v1–v22）建表与迁移 DDL
        recent.rs                     [拆分] 近期版本（v23–v37）DDL
        v38_todo_workspace.rs         [新建] v38 作用域级索引 DDL 常量
    todo.rs                           [修改] TodoRecord 增 workspace_key；全部 CRUD/重排加 workspace_key 过滤；restore_todos 清理旧分区；确定性 resolve_collision_group_id
    todo/
      scope.rs                        [新建] move_todos_to_scope / clear_scope_completed / clear_scope_all / move_all_scope_todos_to_global（含 group_id 碰撞/部分拆组确定性重映射）
      query.rs                        [修改] 兼容全量聚合，收紧 group_label 与 query_todo_groups 作用域条件，列表排序增 workspace_key ASC 防多工作区组交错
    service/
      active_workspaces.rs            [修改] restore_active_workspaces 恢复后同步 Todo 作用域
      workspace.rs                    [修改] 适配带 workspace_key 的 Todo Effect 与新增 4 个批量/移动 Effect；todo_write 写失败返回脏标记 true
  app/
    actions.rs                        [修改] 配合 Todo 作用域与面板动作
    effects.rs                        [修改] 补齐 Todo Effect 的 workspace_key；新增 MoveTodosToScope / ClearScopeCompleted / ClearScopeAll / MoveAllScopeTodosToGlobal
    tooltip.rs                        [修改] TodoButton 新增 List 变体
    overlay.rs                        [修改] 新增 OverlayKind::MoveTodo / Overlay::MoveTodo(MoveTodoDialog)（select 保持滚轮视口）/ OverlayTarget::TodoScope / MenuCommand::{MoveTodo, OpenTodoScope, ClearScopeCompleted, MoveScopeToGlobal, ClearScopeAll}
    markdown/
      slash.rs                        [修改] 新增 TodoChooserTab；SlashPanelKind::TodoChooser 携带 tab + workspace_empty
    prompt.rs                         [修改] PromptTodoAction 区分 OpenChooser / RefreshChooser / SwitchTab / SetBinding
    prompt/
      panel.rs                        [修改] open_todo_chooser / todo_chooser_tab / switch_todo_chooser_tab / set_todo_chooser_state
    state/
      todo.rs                         [修改] 升级为多作用域存储，clear_selection 覆盖 scope_list.search，rollover_dismissed 升级为 BTreeSet<TodoScope>
      todo/
        scope.rs                      [新建] TodoScope / TodoScopeMode / TodoViewMode / TodoScopeRow / TodoScopeListState 与多作用域读写原语（含 group_id 碰撞确定性重映射与 undo 失效）
        schedule.rs                   [修改] 周带/顺延仅统计当前作用域，按 TodoScope 追踪顺延横幅忽略态
        binding.rs                    [修改] 全作用域 resolve_bound_todo / set_bound_status / jump_to_bound + 按作用域 bind_candidates_for_scope
    update/
      right_panel.rs                  [修改] 切页清理 scope_list 瞬态，切回 Prompt 置 prompt_resize_pending = true
      selection/mod.rs                [修改] 将 ScopeList 搜索框选区纳入全局 has_visible_selection / stop_active_selection_drags / clear_selection
      todo.rs                         [修改] 工具栏按钮（List/New/Sort）、条目菜单加 MoveTodo、blur_todo 清 scope_list 瞬态
      todo/
        scope.rs                      [新建] 作用域跟随、todo_scope_label（优先非 linked 主条目）、列表管理视图开关/搜索/选择/点击/右键管理（Clear/MoveAll）
        move_dialog.rs                [新建] MoveTodoDialog 打开/候选构建/过滤/单条整组切换/滚动/确认移动
        key.rs                        [修改] Ctrl/Cmd+L 切列表；列表管理态按键路由；常规列表态 Esc 留在 Todo 不失焦（保留 `q` 退回主区）
      workspace.rs                    [修改] switch_workspace / create_workspace_with_cwd / create_terminal_tab / close_workspace（仅关闭活动/显示工作区时传 switched = true） / sync_workspace_cwd 触发 sync_todo_scope
      worktree.rs                     [修改] open_worktree_checkout 与 apply_git_refresh 触发 sync_todo_scope 及 refresh_move_todo_targets
      editor.rs                       [修改] release_prompt_pin 触发 sync_todo_scope；route_slash_panel 支持 TodoChooser `←/→` 切 Tab 与占位行吞掉 Enter；switch_todo_chooser_tab
      menu.rs                         [修改] 转发 Todo 新菜单命令（MoveTodo + Scope 管理命令）
      dialog.rs                       [修改] Overlay::MoveTodo 键盘/粘贴/剪切路由
      prompt/
        todo_bind.rs                  [修改] OpenChooser 自动选中逻辑、SwitchTab、RefreshChooser、jump_to_current_page_bound_todo 跨作用域跳转
      workspace_history/mod.rs        [修改] open_new_history_workspace 同步 Todo 作用域；apply_workspace_history 回流刷新打开中的 MoveTodoDialog
  ui/
    text/
      todo.rs                         [修改] 英文常量：列表按钮/分割线 ` · `/搜索占位/空态/菜单项/Move 弹窗文案/Toast/Tab 文案
      tooltip.rs                      [修改] TodoButton::List tooltip（"open todo list (^l)" / "back to todos (^l)"）
    tooltip.rs                        [修改] 注册 TodoButton::List 命中
    right_panel/
      mod.rs                          [修改] render_bottom() 按 state.right_tab 显示 Prompt 身份或 Todo 作用域身份（优先非 linked 主工作区手动名，关闭态复用 todo_scope_label）
      todo.rs                         [修改] 重排工具栏（左 `[≡]`/`[/]`，右 `[+] [sort]`）；按 TodoViewMode 分派渲染与命中；scrollbar 兼容紧凑模式
      todo/
        schedule.rs                   [修改] 共享 divider_layout 绘制 `yyyy/mm/dd · <ws>` 与 4 级窄屏降级，与 `< DD-DD >` 命中同源
        scope_list.rs                 [新建] Todo 列表管理视图渲染（搜索框/分割线/Global+工作区行/计数/滚动条）与坐标命中（极矮面板前置 header_rect 守卫）
      prompt/
        frame.rs                      [修改] prompt_todo_body_rect 在无滚动条时扩宽至整栏内宽与 todo_bar 居中区域对齐
        todo_bar.rs                   [修改] 底部固定 Todo 栏正文按最宽行在容器内块级水平居中（无滚动条按 divider.width 居中并铺满悬停）
        panels.rs                     [修改] 保留 mention/block/paste/refer，委派 slash 给子模块
        panels/
          slash.rs                    [新建] 从 panels.rs 迁出 Slash 渲染与命中，接入 PanelTab（有 Tab 时省略冗余 title）与 slash_tab_at
    overlay.rs                        [修改] 分派 Overlay::MoveTodo 渲染
    overlay/
      menu.rs                         [修改] OverlayTarget::TodoScope 标题与新增 MenuCommand 文案
      move_todo.rs                    [新建] MoveTodoDialog 模态渲染与几何命中（含条件单条/整组切换条）
  input/
    mod.rs                            [修改] TodoKey 增 ToggleList（Ctrl/Cmd+L）；overlay_key 增 OverlayKind::MoveTodo
  event/
    input.rs                          [修改] Todo 列表态搜索选区复制/剪切；Overlay::MoveTodo 路由
    overlay.rs                        [修改] MoveTodo 点击/输入命中/滚轮；TodoScope 列表右键菜单入口（兼容紧凑模式）
    mouse/
      press.rs                        [修改] Todo 列表态点击/滚动条（兼容紧凑模式）；Prompt `/addTodo` 顶部 `slash_tab_at` 点击
      hover.rs                        [修改] Todo 列表态行悬停（兼容紧凑模式）
      wheel.rs                        [修改] Todo 列表态与紧凑模式 Todo 滚轮；MoveTodo 弹窗滚轮
      drag.rs                         [修改] Todo 列表态滚动条拖拽（兼容紧凑模式）；MoveTodo 滚动条拖拽
      hit.rs                          [修改] 新增 slash_tab_at 包装与 handle_todo_scrollbar_press 分流
  cli/
    args.rs                           [修改] `--workspace` 注册进 VALUE_OPTIONS
    help.rs                           [修改] 更新 TODO_HELP 文档
    todo.rs                           [修改] 解析可选 --workspace / --global；todo_json 增 workspace 字段
    todo/exec.rs                      [修改] 按作用域路由读写与 resolve 消歧；rollover --id 跳过已在目标日期条目
```

---

## 3. 核心数据模型与数据库迁移（v38）

### 3.1 `TodoScope` 与 `workspace_key` 规范

```rust
// src/app/state/todo/scope.rs（或 DB 共享纯字符串约定）
/// 数据库中表示「全局 Todo（不属于任何工作区）」的哨兵值。
/// 刻意使用空串 `""` 而非 `NULL`，因为 SQLite 唯一索引将多个 `NULL` 视为互不相等，
/// 无法约束 `UNIQUE(workspace_key, entry_date, position)`。
pub const GLOBAL_WORKSPACE_KEY: &str = "";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum TodoScope {
    #[default]
    Global,
    /// 工作区规范化路径键（与 `Workspace::repo_key()` 一致：Git 为 `repo_root`，非 Git 为 `cwd`）。
    Workspace(PathBuf),
}

impl TodoScope {
    pub fn from_db_key(key: &str) -> Self {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            Self::Global
        } else {
            Self::Workspace(PathBuf::from(trimmed))
        }
    }

    pub fn to_db_key(&self) -> String {
        match self {
            Self::Global => String::new(),
            Self::Workspace(path) => path.to_string_lossy().into_owned(),
        }
    }

    pub fn is_global(&self) -> bool {
        matches!(self, Self::Global)
    }

    pub fn workspace_path(&self) -> Option<&Path> {
        match self {
            Self::Global => None,
            Self::Workspace(path) => Some(path.as_path()),
        }
    }
}
```

**关键点**：
1. **为什么不加 `FOREIGN KEY (workspace_key) REFERENCES workspace(path)`**：
   - `Global` 使用 `""` 哨兵，在 `workspace` 表无对应行；
   - 用户从工作区历史中删除某工作区记录时，不应在无 Todo 确认的情况下静默级联销毁用户的待办事项（用户可在 Todo 列表管理页显式 `Move all to Global` 或 `Clear all todos`）；
   - 启动/同步目录时 `RecordWorkspace` 异步/顺次入库，不设外键可杜绝首帧新建 Todo 偶发 `FOREIGN KEY constraint failed`。
2. **路径规范化**：进入 `TodoScope::Workspace` 的路径由 `Workspace::repo_key()`（已在打开/同步/git 查询阶段 canonicalize）或 `db::workspace::workspace_row_path` 归位，避免同一目录因为尾斜杠或 symlink 分裂成两条工作区 Todo 列表。`ui/` 层不做任何文件系统 `canonicalize`。

### 3.2 Schema v38 迁移设计

`src/db/mod.rs`：
- `pub const SCHEMA_VERSION: i64 = 38;`
- `pub const SCHEMA_VERSION_FOR_TESTS: i64 = 38;`

`src/db/migration/schema/v38_todo_workspace.rs`（新建，解决 `schema.rs` 993 行红线）：

```rust
/// v38：todo 表新增 `workspace_key` 作用域列并重建作用域级索引。
/// - `workspace_key = ''` 表示全局 Todo（升级前全部存量数据默认落入全局）；
/// - `workspace_key = '<repo_key path>'` 表示绑定到该工作区的独立 Todo；
/// - 废弃仅按日期唯一的 `idx_todo_date_position`，改为 `(workspace_key, entry_date, position)` 唯一。
pub(in crate::db::migration) const SCHEMA_V38_TODO_WORKSPACE_INDEXES: &str = r#"
DROP INDEX IF EXISTS idx_todo_date_position;
DROP INDEX IF EXISTS idx_todo_date_status;
DROP INDEX IF EXISTS idx_todo_date_group;
CREATE UNIQUE INDEX IF NOT EXISTS idx_todo_scope_date_position
    ON todo(workspace_key, entry_date, position);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_status
    ON todo(workspace_key, entry_date, status);
CREATE INDEX IF NOT EXISTS idx_todo_scope_date_group
    ON todo(workspace_key, entry_date, group_id);
CREATE INDEX IF NOT EXISTS idx_todo_workspace_key
    ON todo(workspace_key);
"#;
```

`src/db/migration.rs` 追加（严守「每步独立事务、仅推进到 38、幂等 `column_exists`、无文件操作」）：

```rust
if version < 38 {
    self.migrate_v38_todo_workspace()?;
}

/// v38：为 `todo` 表增量增加 `workspace_key` 列（默认空串即 Global）并重建作用域级索引。
fn migrate_v38_todo_workspace(&mut self) -> Result<()> {
    let transaction = self.write_transaction()?;
    if !column_exists(&transaction, "todo", "workspace_key")? {
        transaction.execute_batch(
            "ALTER TABLE todo ADD COLUMN workspace_key TEXT NOT NULL DEFAULT '';",
        )?;
    }
    transaction.execute_batch(SCHEMA_V38_TODO_WORKSPACE_INDEXES)?;
    ensure_no_foreign_key_violation(&transaction)?;
    transaction.pragma_update(None, "user_version", 38)?;
    transaction.commit()?;
    Ok(())
}
```

**迁移安全性分析**：
- 无需关闭外键或整表重建：`ALTER TABLE todo ADD COLUMN workspace_key TEXT NOT NULL DEFAULT ''` 是 SQLite 原生 O(1) 常量默认加列；
- 存量行的 `(entry_date, position)` 在 v21–v37 下已经唯一，全部加上相同的 `workspace_key = ''` 后，`(workspace_key, entry_date, position)` 必然保持 100% 唯一，绝不会触发 `UNIQUE constraint failed`；
- 迁移测试覆盖：空库直建 v38、v37 含多日/聚合组/Prompt 绑定数据升级至 v38、重复运行幂等性校验、`PRAGMA integrity_check` 与外键校验。

### 3.3 `TodoRecord` 与 DB 写路径（`src/db/todo.rs` + `src/db/todo/scope.rs`）

`TodoRecord` 新增字段：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoRecord {
    pub id: String,
    /// 所属作用域键：`""` 为全局 Todo，非空为规范化工作区 `repo_key` 路径。
    pub workspace_key: String,
    pub entry_date: String,
    pub text: String,
    pub status: TodoStatus,
    pub priority: TodoPriority,
    pub completed_date: Option<String>,
    pub position: i64,
    pub group_id: Option<String>,
}
```

- 既有构造 `TodoRecord::new` / `TodoRecord::new_on` 默认 `workspace_key: String::new()`（保持全仓库既有单测零破坏），补充 builder：
  `pub fn with_workspace_key(mut self, key: impl Into<String>) -> Self`

**`src/db/todo.rs` 必改作用域条件清单**（缺一就会串工作区或撞唯一索引）：

| 方法 / 辅助函数 | 修改要点 |
| --- | --- |
| `map_todo_row` | 列序扩展为 9 列：`id, workspace_key, entry_date, text, status, priority, completed_date, position, group_id` |
| `list_todos` | `ORDER BY workspace_key ASC, entry_date ASC, position ASC, id ASC`（启动一次性全载入内存） |
| `list_todos_by_scope_date(workspace_key, entry_date)` | `WHERE workspace_key = ?1 AND entry_date = ?2 ORDER BY position ASC, id ASC`（保留 `list_todos_by_date` 仅查 `''` 或按需委派） |
| `save_todo` | 先查 `SELECT workspace_key, entry_date FROM todo WHERE id = ?1`：同作用域同日仅 `UPDATE` 业务字段；**跨作用域或跨日**均走迁移分支——先在目标 `(workspace_key, entry_date)` `shift_positions_from`，更新行，再分别对源/目标 `(workspace_key, entry_date)` 执行 `renumber_scope_date` + `cleanup_singleton_groups` |
| `delete_todo` | 先查 `(workspace_key, entry_date)`，`DELETE`，再只对该 `(workspace_key, entry_date)` 执行 `renumber_scope_date` + `cleanup_singleton_groups` |
| `sync_date_todos(workspace_key, entry_date, records)` | 所有 `WHERE` 严格限定 `workspace_key = ? AND entry_date = ?` |
| `restore_todos(records)` | 按 `(workspace_key, entry_date)` 分桶恢复，每个桶内独立 `RENUMBER_OFFSET`/`RESTORE_OFFSET` 与 `cleanup_singleton_groups` |
| `reorder_todos(workspace_key, entry_date, ordered_ids)` | `WHERE workspace_key = ? AND entry_date = ?` |
| `rollover_todos_to_date(workspace_key, ids, target_date)` | 仅顺延该 `workspace_key` 下条目，源日期与目标日期均限定同一 `workspace_key` |
| `shift_positions_from` / `renumber_scope_date` / `compact_grouped_ids` / `cleanup_singleton_groups` | 全部增加 `workspace_key: &str` 参数，确保 `RENUMBER_OFFSET`、`RESTORE_OFFSET` 与孤儿组清理永不跨越作用域 |

**`src/db/todo/scope.rs`（新建，~240 行）核心方法**：

```rust
impl Database {
    /// 将指定的一条或多条 Todo（同源作用域、同日）移动到目标作用域，保留各自 `entry_date`
    /// 并追加到目标作用域该日期的列表末尾。
    /// - `detach_group = true`（单条移动）：将移动记录的 `group_id` 置 `NULL`；
    /// - `detach_group = false`（整组移动）：保留原 `group_id` 与相对顺序。
    /// 源与目标 `(workspace_key, entry_date)` 事务收尾均执行 `renumber_scope_date` + `cleanup_singleton_groups`。
    pub fn move_todos_to_scope(
        &self,
        ids: &[String],
        target_workspace_key: &str,
        detach_group: bool,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let now = now_ms();
        let tx = self.write_transaction()?;
        let mut touched: BTreeSet<(String, String)> = BTreeSet::new();
        for (offset, id) in ids.iter().enumerate() {
            let row: Option<(String, String)> = tx
                .query_row(
                    "SELECT workspace_key, entry_date FROM todo WHERE id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((src_key, entry_date)) = row else { continue; };
            if src_key == target_workspace_key {
                continue;
            }
            touched.insert((src_key, entry_date.clone()));
            touched.insert((target_workspace_key.to_string(), entry_date.clone()));
            // 先落入 RESTORE_OFFSET + offset，避开目标作用域现有 position 唯一约束，
            // 随后的 renumber_scope_date 将其按相对顺序追加到目标日期末尾并归拢 0..n。
            let temp_pos = RESTORE_OFFSET + offset as i64;
            if detach_group {
                tx.execute(
                    "UPDATE todo
                     SET workspace_key = ?1, group_id = NULL, position = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![target_workspace_key, temp_pos, now, id],
                )?;
            } else {
                tx.execute(
                    "UPDATE todo
                     SET workspace_key = ?1, position = ?2, updated_at_ms = ?3
                     WHERE id = ?4",
                    params![target_workspace_key, temp_pos, now, id],
                )?;
            }
        }
        for (ws_key, date) in touched {
            renumber_scope_date(&tx, &ws_key, &date)?;
            cleanup_singleton_groups(&tx, &ws_key, &date)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// 清理指定作用域下所有 `status = 'done'` 的 Todo，并重排受影响日期。
    pub fn clear_scope_completed(&self, workspace_key: &str) -> Result<usize> { /* ... */ }

    /// 清空指定作用域下全部 Todo。
    pub fn clear_scope_all(&self, workspace_key: &str) -> Result<usize> { /* ... */ }

    /// 将指定工作区下全部 Todo 按原 `entry_date` 追加移入 Global（`""`），保留各自组结构。
    pub fn move_all_scope_todos_to_global(&self, source_workspace_key: &str) -> Result<usize> { /* ... */ }
}
```

> **巧妙的 `RESTORE_OFFSET` 复用**：在 `move_todos_to_scope` 与 `move_all_scope_todos_to_global` 中，先给搬迁记录写入 `position = RESTORE_OFFSET + offset`（远大于现存 `0..n`），再调用 `renumber_scope_date`。因为 `renumber_scope_date` 先把原有 `< RENUMBER_OFFSET` 的行整体 `+ RENUMBER_OFFSET`（`1_000_000 + old_pos`），而搬迁行在 `2_000_000 + offset`，按 `position ASC` 排序后**天然严格排在目标日期原有条目的末尾**，且保持搬迁批次内部的原有顺序，最终落回 `0..m` 且绝不撞唯一索引！

### 3.4 `src/db/todo/query.rs` 兼容性收紧

- `query_todos_page` / `query_todo_home` / `query_todo_groups` 中，`group_label` 子查询与分组聚合从 `WHERE t2.group_id = t.group_id` 收紧为 `WHERE t2.workspace_key = t.workspace_key AND t2.group_id = t.group_id`（`GROUP BY workspace_key, group_id`）；
- `query_todos_page`、`query_todo_home` 的 `SELECT` 补上 `workspace_key` 列以匹配扩展后的 `map_todo_row`；
- Web API `/api/todo/*` 签名与 JSON 响应字段保持 100% 向后兼容，继续聚合展示所有作用域待办。

---

## 4. App 状态模型与更新流

### 4.1 多作用域状态结构（`src/app/state/todo/scope.rs`，新建）

```rust
/// Todo 面板的作用域跟踪策略（对应决策 D2）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TodoScopeMode {
    /// 默认：跟随 `state.prompt_workspace()`（未 `[pin]` 时随侧栏激活工作区变化，已 `[pin]` 时留在被钉住的工作区）。
    #[default]
    FollowWorkspace,
    /// 用户显式切入 Global：侧栏切换工作区时保持停留，直到用户重新选定某个工作区。
    PinnedGlobal,
    /// 用户在列表中显式切入某特定工作区（可能为已打开其他工作区或历史关闭工作区）；
    /// 之后只要在侧栏主动切换工作区（且未 `[pin]`），即恢复 `FollowWorkspace`。
    ExplicitWorkspace(PathBuf),
}

/// Todo 面板当前显示的视图模式（对应决策 D3，对齐 `PromptMode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TodoViewMode {
    /// 常规按日待办列表视图（含 7 日周带、顺延横幅、待办条目）。
    #[default]
    Items,
    /// 作用域列表管理视图（搜索框 + Global + 工作区列表 + 计数 + 右键管理）。
    ScopeList,
}

/// 列表管理视图中的单行快照（只读投影，由 `update` 层基于内存状态计算，UI 绝不做 IO）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoScopeRow {
    pub scope: TodoScope,
    /// 显示名：Global 为 `"Global"`，工作区取侧栏名或历史目录末段名。
    pub label: String,
    /// 是否属于当前未打开的历史工作区（UI 追加压暗 `(closed)` 标签）。
    pub closed: bool,
    /// 是否为 Todo 面板当前正在查看的作用域。
    pub current: bool,
    /// 该作用域下所有日期的未完成条目数（`status != Done`）。
    pub open_count: usize,
    /// 该作用域下所有日期的总条目数。
    pub total_count: usize,
}

/// 列表管理视图交互态（内嵌于 `TodoPanel`，不污染 `AppState`）。
#[derive(Debug, Default)]
pub struct TodoScopeListState {
    pub search: crate::app::overlay::TextInput,
    pub selected: usize,
    pub scroll: usize,
    pub hover: Option<usize>,
    pub scroll_drag: Option<u16>,
    pub visible_rows: usize,
}
```

### 4.2 `TodoPanel` 升级（`src/app/state/todo.rs`）

保留现有 `items` + `other_dates` 表示**当前作用域**的切片，新增 `other_scopes` 存放其他作用域全部日期的记录：

```rust
pub struct TodoPanel {
    /// 当前正在查看的作用域（`Global` 或 `Workspace(repo_key)`）。
    active_scope: TodoScope,
    /// 作用域跟随模式（FollowWorkspace / PinnedGlobal / ExplicitWorkspace）。
    scope_mode: TodoScopeMode,
    /// 当前视图模式（Items / ScopeList）。
    view_mode: TodoViewMode,
    /// 列表管理视图状态。
    pub scope_list: TodoScopeListState,

    selected_date: String,
    today_date: String,
    /// 当前作用域 + 当前选中日期的切片（严格保持 `position == index` 不变式）。
    items: Vec<TodoRecord>,
    /// 当前作用域的其它日期归档。
    other_dates: BTreeMap<String, Vec<TodoRecord>>,
    /// 其它作用域的全部日期归档：`scope -> (entry_date -> Vec<TodoRecord>)`。
    other_scopes: BTreeMap<TodoScope, BTreeMap<String, Vec<TodoRecord>>>,

    // 以下既有字段完全保留：
    selected: Option<usize>,
    scroll: usize,
    editing: Option<TodoEdit>,
    undo: Option<Vec<TodoRecord>>,
    pending_g: bool,
    rows: usize,
    item_rows: Vec<u16>,
    edit_text_width: usize,
    edit_cont_width: usize,
    follow_selected: bool,
    rollover_dismissed: bool,
}
```

**为什么采用「当前切片 + `other_dates` + `other_scopes`」而非直接改写全部调用点为 `scopes[&active_scope][&selected_date]`**：
1. 现有 `TodoPanel`、`group.rs`、`schedule.rs`、`item.rs` 及数百个单元测试对 `self.items`、`self.other_dates` 的切片借用（`&[TodoRecord]`）与 `position == index` 不变式完全零破坏；
2. 切换作用域 `select_scope(next_scope)` 只需 O(1) 指针交换（把 `items` 放回 `other_dates`，把 `other_dates` 存入 `other_scopes[old_scope]`，再从 `other_scopes.remove(&next_scope)` 取出新作用域的 `other_dates` 并切出 `selected_date`），自动继承全部组归一化与视口清理逻辑；
3. **关键不变量**：任意时刻 `other_scopes` 永不包含 `active_scope`，`other_dates` 永不包含 `selected_date`，所有存储桶都满足组归拢 + `position == index`，且每条 `record.workspace_key == 所属桶的 scope.to_db_key()`！

`select_scope` 核心代码：

```rust
impl TodoPanel {
    /// 切换当前活跃作用域（保留 `selected_date` 方便横向对照不同工作区同一天的任务）。
    pub fn select_scope(&mut self, target: TodoScope) -> bool {
        if target == self.active_scope {
            return false;
        }
        // 1. 结算当前作用域：将 `items` 写回 `other_dates`，再整体归档到 `other_scopes`。
        let old_scope = std::mem::replace(&mut self.active_scope, target.clone());
        let mut old_dates = std::mem::take(&mut self.other_dates);
        let mut old_items = std::mem::take(&mut self.items);
        if !old_items.is_empty() {
            normalize_slice_groups_and_positions(&mut old_items, &self.selected_date, &self.today_date);
            old_dates.insert(self.selected_date.clone(), old_items);
        } else {
            old_dates.remove(&self.selected_date);
        }
        if !old_dates.is_empty() {
            self.other_scopes.insert(old_scope, old_dates);
        } else {
            self.other_scopes.remove(&old_scope);
        }

        // 2. 载入目标作用域。
        let mut next_dates = self.other_scopes.remove(&target).unwrap_or_default();
        self.items = next_dates.remove(&self.selected_date).unwrap_or_default();
        self.other_dates = next_dates;
        self.normalize_positions();

        // 3. 复位瞬时编辑与视口态。
        self.selected = (!self.items.is_empty()).then_some(0);
        self.scroll = 0;
        self.editing = None;
        self.undo = None;
        self.pending_g = false;
        self.item_rows.clear();
        self.follow_selected = true;
        self.rollover_dismissed = false;
        true
    }
}
```

### 4.3 工作区切换与跟随数据流

```text
侧栏点击切工作区 / 新建工作区 / 关闭工作区 / [unpin] / git 元数据晚到 / Sync ws cwd
        │
        ▼
update::todo::scope::sync_todo_scope_with_workspace(state, workspace_switched: bool)
        │
        ├─ todo.scope_mode() == PinnedGlobal ────────────────────► 保持 Global 不动
        │
        ├─ todo.scope_mode() == ExplicitWorkspace(_)
        │     ├─ workspace_switched && prompt_pinned.is_none() ──► 切回 FollowWorkspace，同步目标 repo_key
        │     └─ 否则（仅 git 刷新等） ──────────────────────────► 保持显式工作区
        │
        └─ todo.scope_mode() == FollowWorkspace
              └─ target = prompt_owner().repo_key()
                          .map(TodoScope::Workspace)
                          .unwrap_or(TodoScope::Global)
                 └─ 若 target != todo.active_scope()：
                    1. commit_todo_edit(state)
                    2. 清空 todo_hover / todo_drag / todo_scroll_drag / todo_row_click
                    3. state.todo.select_scope(target)
```

**边界情况**：
- **启动首帧**：`main.rs` 构造初始工作区后、`load_todos` 回填时，先按初始 `prompt_owner().repo_key()` 设定 `active_scope`（若无路径则落 `Global`），`apply_todo_list` 按每条 `record.workspace_key` 分桶归入 `items` / `other_dates` / `other_scopes`。
- **Git 元数据异步晚到**（`apply_workspace_git`）：一个 linked worktree 启动时初始 `repo_key` 是 worktree 自己的 `cwd`，几毫秒后 `git worktree list` 返回后 `repo_key` 变为 `repo_root`。`apply_workspace_git` 调用 `sync_todo_scope_with_workspace(state, false)` 立即把 Todo 面板平滑对齐到 `repo_root` 作用域（与 `ensure_tree_loaded` 对齐 Prompt 树的机制完全一致）。
- **关闭工作区**（`close_workspace`）：如果当前 `ExplicitWorkspace(p)` 恰好就是刚关闭的且该工作区 0 条 Todo，不再强行留空壳，切回 `FollowWorkspace` 跟随新的 `prompt_workspace()`；若仍有 Todo 则留在 `ExplicitWorkspace(p)` 或切回跟随——按 D2“侧栏切换工作区恢复跟随”，关闭工作区会触发激活工作区切换，因此 `FollowWorkspace` 与 `ExplicitWorkspace` 均平滑切到新的激活工作区，只有 `PinnedGlobal` 保持不动。

### 4.4 跨作用域绑定解析与跳转（`src/app/state/todo/binding.rs`）

对应决策 D7：

```rust
impl TodoPanel {
    /// 全作用域解析 Prompt 页绑定的 Todo（返回绑定目标及它所在的实际作用域）。
    pub fn resolve_bound_todo_with_scope(
        &self,
        binding: &PromptTodoBinding,
    ) -> Option<(TodoScope, ResolvedTodoBinding)> {
        // 1. 当前作用域（当前日 → 其它日）
        if let Some(res) = resolve_in_slice(&self.selected_date, &self.items, binding) {
            return Some((self.active_scope.clone(), res));
        }
        for (date, list) in &self.other_dates {
            if let Some(res) = resolve_in_slice(date, list, binding) {
                return Some((self.active_scope.clone(), res));
            }
        }
        // 2. 其它全部作用域
        for (scope, dates) in &self.other_scopes {
            for (date, list) in dates {
                if let Some(res) = resolve_in_slice(date, list, binding) {
                    return Some((scope.clone(), res));
                }
            }
        }
        None
    }

    pub fn resolve_bound_todo(&self, binding: &PromptTodoBinding) -> ResolvedTodoBinding {
        self.resolve_bound_todo_with_scope(binding)
            .map(|(_, resolved)| resolved)
            .unwrap_or(ResolvedTodoBinding::Missing)
    }

    /// 收集指定作用域今天（`today_date`）的 `/addTodo` 候选（聚合组合并为一条）。
    pub fn bind_candidates_for_scope(&self, scope: &TodoScope) -> Vec<TodoBindCandidate> {
        let mut out = Vec::new();
        if *scope == self.active_scope {
            if self.selected_date == self.today_date {
                collect_slice_candidates(&self.today_date, &self.items, false, &mut out);
            } else if let Some(today_items) = self.other_dates.get(&self.today_date) {
                collect_slice_candidates(&self.today_date, today_items, false, &mut out);
            }
        } else if let Some(today_items) = self
            .other_scopes
            .get(scope)
            .and_then(|dates| dates.get(&self.today_date))
        {
            collect_slice_candidates(&self.today_date, today_items, false, &mut out);
        }
        out
    }

    /// 全作用域设定绑定 Todo 的状态，返回所有发生变更的记录（携带各自 `workspace_key` 供落库）。
    pub fn set_bound_status(
        &mut self,
        binding: &PromptTodoBinding,
        next_status: TodoStatus,
    ) -> Vec<TodoRecord> {
        // 依次检索 self.items → self.other_dates → self.other_scopes，命中即整组更新状态与 completed_date
    }

    /// 跳转到绑定 Todo 所在的实际作用域与日期并选中（自动退出列表管理视图）。
    pub fn jump_to_bound(&mut self, binding: &PromptTodoBinding) -> bool {
        let Some((scope, resolved)) = self.resolve_bound_todo_with_scope(binding) else {
            return false;
        };
        let (date, target_id) = match resolved {
            ResolvedTodoBinding::Item { date, record } => (date, record.id),
            ResolvedTodoBinding::Group { date, records, .. } => {
                let Some(first) = records.first() else { return false; };
                (date, first.id.clone())
            }
            ResolvedTodoBinding::Missing => return false,
        };
        self.view_mode = TodoViewMode::Items;
        if scope != self.active_scope {
            self.scope_mode = match &scope {
                TodoScope::Global => TodoScopeMode::PinnedGlobal,
                TodoScope::Workspace(path) => TodoScopeMode::ExplicitWorkspace(path.clone()),
            };
            self.select_scope(scope);
        }
        if date != self.selected_date {
            self.select_date(date);
        }
        let Some(index) = self.items.iter().position(|item| item.id == target_id) else {
            return false;
        };
        self.selected = Some(index);
        self.follow_selected = true;
        self.scroll_into_view(self.rows);
        true
    }
}
```

> 注意：`jump_to_current_page_bound_todo` 切到目标作用域后，如果目标作用域恰好等于当前 `state.prompt_owner().repo_key()`，应将 `scope_mode` 归位为 `FollowWorkspace`（避免不必要的 `ExplicitWorkspace` 粘滞）。

### 4.5 `Effect` 枚举扩展（`src/app/effects.rs`）

现有 3 个按日 Todo Effect 补齐 `workspace_key: String`，并新增 4 个作用域批量/移动 Effect：

```rust
// 既有变更（加 workspace_key）：
ReorderTodos {
    workspace_key: String,
    entry_date: String,
    ordered_ids: Vec<String>,
},
RolloverTodos {
    workspace_key: String,
    ids: Vec<String>,
    target_date: String,
},
SyncDateTodos {
    workspace_key: String,
    entry_date: String,
    records: Vec<crate::db::TodoRecord>,
},

// 新增：
MoveTodosToScope {
    ids: Vec<String>,
    target_workspace_key: String,
    detach_group: bool,
},
ClearScopeCompleted {
    workspace_key: String,
},
ClearScopeAll {
    workspace_key: String,
},
MoveAllScopeTodosToGlobal {
    source_workspace_key: String,
},
```

（`SaveTodo { record }`、`RestoreTodos { records }` 已通过 `record.workspace_key` 携带作用域；`DeleteTodo { id }` 通过唯一主键 `id` 定位原行并反查其 `workspace_key`。）

---

## 5. 工具栏重排、列表管理视图与底边框

### 5.1 工具栏按钮布局（`src/ui/right_panel/todo.rs`）

```text
常规待办视图（TodoViewMode::Items）：
┌ Prompt │ Todo ────────────────────────┐
│ [≡]                        [+] [sort] │  ← toolbar_rect (1 行)
├2026/11/21 · lx-tui──────────< 16-22 >─┤  ← divider_rect (1 行，`yyyy/mm/dd · <ws>`)
│ ‹  M  T  W  T  F  S• S  ›             │  ← week_strip_rect (1 行)
│ ❯ [ ] P1  ...                         │
└lx-tui · b:dev─────────────[pin]─[▶]───┘  ← bottom border（显示当前 Todo 完整作用域身份）

列表管理视图（TodoViewMode::ScopeList）：
┌ Prompt │ Todo ────────────────────────┐
│ [/]                                   │  ← toolbar_rect（仅左端 [/]，隐藏 [+]/[sort]）
├───────────────────────────────────────┤  ← divider_rect（纯横线，无日期/周跨度）
│ > search workspaces…                  │  ← search_rect (1 行)
├───────────────────────────────────────┤  ← search_divider (1 行)
│ ❯ Global                          2/4 │
│   lx-tui ●                        3/5 │
│   my-blog                         0/0 │
│   demo-app (closed)               2/2 │
└Global─────────────────────[pin]─[▶]───┘
```

**顶部分割线 `yyyy/mm/dd · <ws>` 与窄屏降级**（`src/ui/right_panel/todo/schedule.rs`）：
- 由共享纯函数 `divider_layout` 同时驱动绘制与 `<`/`>` 翻周按钮命中：左侧以 `style::border_title()` 绘 `yyyy/mm/dd`，随后以 `style::border_label_value()` 绘 ` · <ws>`（`<ws>` 来自 `update::todo_scope_label`，取短名，不含分支与 `(closed)`）；
- 4 级窄屏降级（`MIN_DIVIDER_SCOPE_WIDTH = 4`）：
  1. 优先保留完整 `yyyy/mm/dd` + `< DD-DD >`，将剩余列宽分配给 `<ws>`（超长经 `ellipsize_width` 截断）；
  2. `<ws>` 可用宽不足 4 列时降级为 `yyyy/mm/dd · <ws>` + 纯周跨度 `DD-DD`（隐藏翻周按钮与命中）；
  3. 仍放不下时隐藏周跨度，保留 `yyyy/mm/dd · <ws>`；
  4. 极端窄屏连 `yyyy/mm/dd · ` + 最小可读 `<ws>` 都放不下时省略 ` · <ws>`，保底显示 `yyyy/mm/dd`。
- **常规列表态 `Esc` 留焦规则**（`src/app/update/todo/key.rs`）：`TodoViewMode::Items` 列表态按 `Esc` 仅清理 `pending_g` 并停留在 Todo 面板（不调用 `blur_todo` 切回主内容区），避免连按 `Esc` 退出行内编辑或列表管理时误失焦；保留 `'q'` 与鼠标点击作为主动切回主区入口。

**精确宽度与降级阶梯**（`src/ui/right_panel/todo.rs`）：

```rust
const LIST_WIDTH: u16 = 3;   // "[≡]" / "[/]"
const NEW_WIDTH: u16 = 3;    // "[+]"
const SORT_WIDTH: u16 = 6;   // "[sort]"
const BUTTON_GAP: u16 = 1;

const LEFT_BUTTONS: [(TodoButton, u16); 1] = [(TodoButton::List, LIST_WIDTH)];
const RIGHT_BUTTONS: [(TodoButton, u16); 2] = [
    (TodoButton::New, NEW_WIDTH),
    (TodoButton::Sort, SORT_WIDTH),
];
```

- `TodoViewMode::ScopeList` 下：`button_rect(panel, state, button)` 仅对 `TodoButton::List` 返回矩形，`New` / `Sort` 返回 `None`（不可见且不可命中）。
- `TodoViewMode::Items` 下右侧降级规则：
  - `avail_right = bar.width.saturating_sub(LIST_WIDTH + BUTTON_GAP)`
  - `avail_right >= NEW_WIDTH + BUTTON_GAP + SORT_WIDTH`（即 `bar.width >= 14`）：显示 `[+] [sort]`（`[+]` 在 `[sort]` 左侧相邻 1 列）；
  - `avail_right >= NEW_WIDTH`（即 `7 <= bar.width < 14`）：隐藏 `[sort]`，保留 `[+]` 贴右缘；
  - `bar.width < 7`：隐藏全部右侧按钮，仅保留左侧 `[≡]`（只要 `bar.width >= 3`）。
- **Tooltip**（`src/app/tooltip.rs` + `src/ui/tooltip.rs` + `src/ui/text/tooltip.rs`）：
  - `TodoButton::List`：`Items` 态 `"open todo list (^l)"`，`ScopeList` 态 `"back to todos (^l)"`；
  - `TodoButton::New` / `TodoButton::Sort` 沿用现有文案。

### 5.2 Todo 列表管理视图（`src/ui/right_panel/todo/scope_list.rs` + `src/app/update/todo/scope.rs`）

**条目构建规则**（`build_todo_scope_rows(state: &AppState) -> Vec<TodoScopeRow>`，纯函数、无 IO）：
1. 统计各作用域计数 `counts: BTreeMap<TodoScope, (usize /* open */, usize /* total */)>`（遍历 `state.todo` 全内存数据，O(N) 极快）。
2. 首项固定加入 **`Global`**（`closed: false`，0 条也常显）。
3. 遍历 `state.workspaces`（保持侧栏顺序），取每个工作区的 `repo_key()`，按 `TodoScope::Workspace(key)` 去重加入（`label` 优先取 `workspace.identity().project`，回退 `workspace.name`；`closed: false`）。
4. 补齐**未打开但有 ≥1 条 Todo 的历史工作区**：
   - 先遍历 `state.workspace_history.entries`（按历史顺序），算出其 `repo_key`（Git 取 `entry.git.repo_root`，非 Git 取 `entry.path`），若不在已打开集合中 **且** `total_count > 0`，加入（`label = entry.name`，`closed: true`）；
   - 再遍历 `counts` 中剩余的 `TodoScope::Workspace(path)`（防止某工作区已从 `workspace_history` 删除但库里仍留有 Todo），若 `total_count > 0`，加入（`label` 取目录末段名，`closed: true`）。
5. 关键词过滤：当 `state.todo.scope_list.search.text().trim()` 非空时，按小写子串匹配 `row.label`（以及工作区路径末尾）；`Global` 同样参与过滤。

**交互规则**：
- **打开列表视图**：点击 `[≡]` 或聚焦 Todo 时按 `Ctrl/Cmd+L` → 先 `commit_todo_edit(state)`，清搜索词，切 `view_mode = TodoViewMode::ScopeList`，若 `!state.workspace_history.loaded` 则推 `Effect::LoadWorkspaceHistory`；默认高亮当前 `active_scope` 所在行并滚入可见。
- **返回待办视图**：点击 `[/]`、`Esc` 或 `Ctrl/Cmd+L` → 切回 `TodoViewMode::Items`（不改变当前 `active_scope`）。
- **切入某作用域**：左键单击行或按 `Enter` →
  - 选 `Global`：`scope_mode = TodoScopeMode::PinnedGlobal`，`select_scope(TodoScope::Global)`，`view_mode = Items`；
  - 选工作区 `path`：若 `Some(path.as_path()) == state.prompt_owner().repo_key()`，则 `scope_mode = TodoScopeMode::FollowWorkspace`，否则 `scope_mode = TodoScopeMode::ExplicitWorkspace(path)`；`select_scope(TodoScope::Workspace(path))`，`view_mode = Items`。
- **列表右键菜单**（`OverlayTarget::TodoScope { scope, label }`）：
  - `MenuCommand::OpenTodoScope`（`"Open"`，无确认）
  - `MenuCommand::ClearScopeCompleted`（`"Clear completed"`，仅 `completed_count > 0` 时显示，`requires_confirm = true` 行内二次确认）
  - `MenuCommand::MoveScopeToGlobal`（`"Move all to Global"`，仅工作区项且 `total_count > 0` 时显示，`requires_confirm = true` 行内二次确认）
  - `MenuCommand::ClearScopeAll`（`"Clear all todos"`，仅 `total_count > 0` 时显示，`requires_confirm = true` 行内二次确认）
- **键盘（列表态）**：`Up`/`Down` 移动选中、`Enter` 切入、`Esc` 返回（有搜索选区时优先清选区，且搜索选区已接入全局单选区与 `escape_clear_selection`）、`Ctrl/Cmd+C` 复制搜索选区或清空搜索、`Ctrl/Cmd+X` 剪切搜索选区、其余文本键输入搜索框（与 Prompt 树视图 100% 对齐）。
- **行渲染布局**（`src/ui/right_panel/todo/scope_list.rs`）：
  - 第 0 行：`> `（accent）+ 搜索输入或占位 `"search workspaces…"`（muted）；
  - 第 1 行：贯穿分割线 `├────┤`（复用 `super::prompt::render_rule`）；
  - 第 2..N 行：每行 1 行高度，列布局：
    `[marker 2 cols: "❯ " / "  "] [label (截断留位)] [可选 " (closed)" muted] [可选 " ●" accent (current)] [右对齐 "{open}/{total}" muted]`
  - 悬停铺 `style::selection()`，选中只显示 `❯` 标记（对齐 Prompt 树与引用目录弹窗规范）；溢出时右侧 1 列绘制 `widgets::scrollbar`；极矮面板（`header_rect == None`）直接跳过搜索命中。

### 5.3 右栏底边框（`src/ui/right_panel/mod.rs`）

`render_bottom()` 根据 `state.right_tab` 分流：
- `RightTab::Prompt`：沿用 `prompt_identity(state)`。
- `RightTab::Todo`：
  - `TodoScope::Global`：在 `avail >= 2` 时左对齐绘制 `Global`；
  - `TodoScope::Workspace(path)`：优先匹配同 `repo_key` 的打开工作区（非 `prompt_workspace` 时优先非 linked 主工作区，且对手动改名的非 linked 工作区以手动名覆盖 `identity.project`，确保与顶部分割线一致）；无打开工作区时复用 `update::todo_scope_label` 并在空间足够（`avail > closed_w + 2`）时附压暗 ` (closed)`，极窄时省略 `(closed)`。

---

## 6. 右键 `Move to...` 模态弹窗

### 6.1 模型定义（`src/app/overlay.rs`）

```rust
/// 移动 Todo 的范围模式（仅聚合组成员可见）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MoveTodoMode {
    /// 只移动当前单条（自动拆出原组，原组仅剩 1 条自动解散）。
    #[default]
    SingleItem,
    /// 移动整个聚合组（保留原 `group_id` 与内部顺序）。
    EntireGroup,
}

/// 移动目标候选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveTodoTarget {
    pub scope: crate::app::state::todo::TodoScope,
    pub label: String,
    pub closed: bool,
}

/// Todo 移动模态弹窗状态（视觉与交互对齐 `NewAgentDialog`）。
#[derive(Debug)]
pub struct MoveTodoDialog {
    /// 被右键的 Todo ID。
    pub todo_id: String,
    /// 该 Todo 当前所在作用域（候选列表自动排除）。
    pub source_scope: crate::app::state::todo::TodoScope,
    /// 若该 Todo 属于聚合组，记录其 `group_id` 与组内条目数（`>= 2`）。
    pub group: Option<(String, usize)>,
    /// 当前移动模式（独立条目恒为 `SingleItem`）。
    pub mode: MoveTodoMode,
    /// 全部目标候选（Global + 已打开 + 历史，已排除 `source_scope`）。
    pub targets: Vec<MoveTodoTarget>,
    /// 顶部搜索输入。
    pub query: TextInput,
    /// 过滤结果中的高亮索引。
    pub selected: usize,
    /// 滚轮显式视口起点；键盘导航清空。
    pub viewport: Option<usize>,
    /// 滚动条拖拽抓取偏移。
    pub scroll_drag: Option<u16>,
    /// 双击判定记录。
    pub last_click: Option<(usize, std::time::Instant)>,
}
```

`Overlay` 枚举与编译强制扩展清单：
- `OverlayKind::MoveTodo`
- `Overlay::MoveTodo(MoveTodoDialog)`
- `Overlay::kind()` / `input()` / `input_mut()` / `has_selection()` / `clear_selection()` 全覆盖（搜索框支持点击/拖选/粘贴/剪切/`Ctrl+C`/`Esc` 优先清选区）
- `MenuCommand::MoveTodo`（`requires_confirm() == false`；条目右键菜单位于 `CycleTodoPriority` 与 `DeleteTodo` 之间，文案 `"Move to..."`）

### 6.2 布局与渲染（`src/ui/overlay/move_todo.rs`，新建，~290 行）

```text
┌Move todo─────────────────────────────────────┐
│                                              │
│   This item    Entire group (3)              │  ← 仅 group.is_some() 时渲染（2 行含空行）
│  > search workspace…                         │  ← modal_input 暗底输入框
│  ──────────────────────────────────────────  │
│  ❯ Global                                   ▐│
│    my-blog                                   │
│    demo-app (closed)                         │
│                                              │
│   ↵ move    esc cancel                       │  ← 实心胶囊按钮（无候选时 move 置灰）
└──────────────────────────────────────────────┘
```

- 宽度：`MOVE_TODO_WIDTH = 48`（同 `NEW_AGENT_WIDTH`），最大列表可视行 `MOVE_TODO_MAX_ENTRIES = 8`；
- 聚合组切换条（仅 `dialog.group.is_some()` 时绘制）：
  - 两个可点击实心/文本标签：`This item` 与 `Entire group (N)`（选中项用主按钮高亮，未选中用 `style::muted()`）；
  - 鼠标点击直接切换 `MoveTodoMode`，键盘使用 `Tab` / `BackTab` 切换（不占用搜索框左右移光标）；
- 搜索框：`render_input` 复用 `ui/overlay/dialog.rs` 统一样式，硬件光标同步到输入框；
- 列表行：`❯ ` 标记 + 目标名 + 可选压暗 ` (closed)`；选中行铺 `style::overlay_selection()`；空态居中 `"No other workspaces"` / `"No matching workspaces"`；溢出右缘绘制 `widgets::scrollbar`；鼠标点击可视行保持当前滚轮 `viewport` 不跳动，确保滚动后双击稳定命中确认；
- 跨作用域迁移时，若目标作用域已存在同 `group_id` 或仅部分拆出原组，内存与 DB 均经确定性 `resolve_collision_group_id`（`~1`/`~2`）重映射以保证双侧一致且不合并异态/异日组。

### 6.3 执行移动与副作用链（`src/app/update/todo/move_dialog.rs`，新建）

用户按 `Enter` / 点 `move` / 双击候选行触发 `confirm_move_todo(state)`：
1. 取目标 `target_scope`、`source_scope`、`mode`；
2. 在内存 `state.todo` 中定位要移动的 `ids: Vec<String>`：
   - `MoveTodoMode::SingleItem`：仅 `[todo_id]`，`detach_group = true`；
   - `MoveTodoMode::EntireGroup`：取该 `group_id` 同作用域同日的全部成员按 `position` 升序收集为 `ids`，`detach_group = false`；
3. 调用 `state.todo.move_items_to_scope(&ids, &target_scope, detach_group)`（纯内存原子迁移：从源作用域移除并归一化源日组与 position，清掉 `group_id`（若 `detach_group`），更新 `workspace_key = target_scope.to_db_key()`，追加到目标作用域同日期末尾并归一化）；
4. 推 `Effect::MoveTodosToScope { ids, target_workspace_key: target_scope.to_db_key(), detach_group }`；
5. 调用 `super::prompt::sync_all_bound_pages_from_todos(state)`（若移动涉及单条拆组导致原 2 条组解散，受影响的组绑定页将如实更新显示）；
6. 关闭模态弹窗：`state.overlay = None`；
7. **Toast 归属（严守 `AGENTS.md` 模态关闭归属规则）**：因关闭后 `state.overlay == None` 且源容器为右侧 Todo 面板，调用 `show_toast_at(state, Some(state.prompt.id()), Toast::info(format!("Moved to {}", target.label)))`（整组移动为 `"Moved {n} todos to {label}"`）。

---

## 7. Prompt `/addTodo` 顶部 Tab 选择器

### 7.1 数据结构（`src/app/markdown/slash.rs` & `src/app/prompt.rs`）

```rust
// src/app/markdown/slash.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoChooserTab {
    Workspace,
    Global,
}

impl TodoChooserTab {
    pub fn toggle(self) -> Self {
        match self {
            Self::Workspace => Self::Global,
            Self::Global => Self::Workspace,
        }
    }

    pub fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::Workspace),
            1 => Some(Self::Global),
            _ => None,
        }
    }
}

pub enum SlashPanelKind {
    Commands,
    WorktreeChooser { block_end_line: usize, line: String },
    TodoChooser {
        tab: TodoChooserTab,
        /// 当前工作区未绑定或今日待办为空（左 Tab 显示 `Workspace (none)`）。
        workspace_empty: bool,
    },
}
```

`PromptTodoAction`（`src/app/prompt.rs`）：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptTodoAction {
    /// 首次打开 `/addTodo`：由 update 层判定工作区是否为空/未绑定并决定默认 Tab。
    OpenChooser,
    /// 过滤词变化：保持当前 Tab 不变，仅按新 query 重算候选。
    RefreshChooser(String),
    /// 切换 Tab（鼠标点击或 `←/→`）：更新 Tab 并按当前 query 重算候选。
    SwitchTab(crate::app::markdown::TodoChooserTab),
    /// 绑定或解绑当前编辑页。
    SetBinding(Option<crate::db::PromptTodoBinding>),
}
```

### 7.2 自动选中与过滤状态机（`src/app/update/prompt/todo_bind.rs`）

```rust
pub fn flush_prompt_todo_action(state: &mut AppState) -> bool {
    let Some(action) = state.prompt.take_todo_action() else {
        return false;
    };
    match action {
        PromptTodoAction::OpenChooser => {
            let ws_scope = state.prompt_owner().repo_key().map(|p| TodoScope::Workspace(p.to_path_buf()));
            let ws_empty = match &ws_scope {
                Some(scope) => state.todo.bind_candidates_for_scope(scope).is_empty(),
                None => true,
            };
            let initial_tab = if ws_empty {
                TodoChooserTab::Global
            } else {
                TodoChooserTab::Workspace
            };
            let items = build_todo_chooser_items_for_tab(state, initial_tab, "");
            state.prompt.set_todo_chooser_state(initial_tab, ws_empty, items);
            true
        }
        PromptTodoAction::RefreshChooser(query) => {
            let Some(tab) = state.prompt.todo_chooser_tab() else { return false; };
            let ws_empty = current_prompt_workspace_todos_empty(state);
            let items = build_todo_chooser_items_for_tab(state, tab, &query);
            state.prompt.set_todo_chooser_state(tab, ws_empty, items);
            true
        }
        PromptTodoAction::SwitchTab(tab) => {
            let query = state
                .prompt
                .slash_panel()
                .map(|p| p.trigger().query.clone())
                .unwrap_or_default();
            let ws_empty = current_prompt_workspace_todos_empty(state);
            let items = build_todo_chooser_items_for_tab(state, tab, &query);
            state.prompt.set_todo_chooser_state(tab, ws_empty, items);
            true
        }
        PromptTodoAction::SetBinding(binding) => set_current_page_todo_binding(state, binding),
    }
}
```

**边界校验（对应决策 D6）**：
- 打开 `/addTodo` 时，若当前 Prompt 无工作区路径（`repo_key() == None`）或当前工作区今日待办列表为空 → `ws_empty = true`，左 Tab 文案为 `Workspace (none)`，**自动高亮选中 `Global` Tab**，列表展示全局今日待办；
- 若用户手动切回 `Workspace (none)` Tab，显示不可选占位 `"No todos for today"`；
- 若当前工作区今日有待办（`ws_empty = false`），左 Tab 文案为 `Workspace`，默认选中 `Workspace`；用户输入过滤词 `/addTodo foo` 时走 `RefreshChooser("foo")`，**保持停留在当前 Tab**，无匹配时显示 `"No matching todos"`，不会中途强跳 Tab；
- 用户按 `←` / `→`（`route_slash_panel` 在 `todo_chooser_open()` 时拦截 `EditorCommand::Left/Right`）或鼠标点击顶部 Tab（`slash_tab_at` → `update::switch_todo_chooser_tab(state, index)`），触发 `SwitchTab` 并保留当前 `query` 重算候选。

### 7.3 渲染与点击命中（`src/ui/right_panel/prompt/panels/slash.rs`，从 `panels.rs` 拆分）

```rust
struct SlashPanelData {
    rows: Vec<SlashRow>,
    active: usize,
    current: Option<usize>,
    anchor: usize,
    viewport: Option<usize>,
    anchor_row: u16,
    title: &'static str,
    placeholder: bool,
    is_todo_chooser: bool,
    tabs: Option<[command_panel::PanelTab<'static>; 2]>,
}
```

在 `slash_panel_data` 中：
```rust
let tabs = match panel.kind() {
    SlashPanelKind::TodoChooser { tab, workspace_empty } => Some([
        command_panel::PanelTab {
            label: if *workspace_empty {
                text::TODO_CHOOSER_TAB_WORKSPACE_EMPTY // "Workspace (none)"
            } else {
                text::TODO_CHOOSER_TAB_WORKSPACE       // "Workspace"
            },
            active: *tab == TodoChooserTab::Workspace,
        },
        command_panel::PanelTab {
            label: text::TODO_CHOOSER_TAB_GLOBAL,      // "Global"
            active: *tab == TodoChooserTab::Global,
        },
    ]),
    _ => None,
};
```

在 `slash_view` 中当 `data.tabs.is_some()` 时显式置 `title: None`（直接在顶栏展示 `Workspace · Global` 双 Tab，省出标题列宽避免标准 120 列窗口右栏挤掉 `Global`；极窄宽度由 `command_panel` 的 Tab 滑移窗口保证当前激活 Tab 可见），并透传 `tabs: data.tabs.as_ref().map(|t| &t[..])`，同时新增 `slash_tab_at`：

```rust
pub fn slash_tab_at(prompt: &Prompt, area: Rect, column: u16, row: u16) -> Option<usize> {
    let layout = slash_layout(prompt, area)?;
    command_panel::tab_at(&layout, column, row)
}
```

在 `src/event/mouse/press.rs` 中（位于 `slash_item_at` 之前）：
```rust
} else if let Some(tab) = slash_tab_at(state, view, mouse.column, mouse.row) {
    update::switch_todo_chooser_tab(state, tab);
    *dirty = true;
} else if let Some(index) = slash_item_at(state, view, mouse.column, mouse.row) {
```

### 7.4 Prompt 底部固定 `todo_bar` 水平居中（`src/ui/right_panel/prompt/todo_bar.rs` & `frame.rs`）

- 当绑定 Todo 未溢出滚动条（`layout.rows.len() <= visible_rows`）时，`todo_bar::render` 与 `frame::prompt_todo_body_rect` 统一采用整栏内宽 `divider.width` 作为渲染、悬停底色与点击命中区域，消除右侧预留 1 列滚动条槽引起的偏左与末列悬停闪烁；溢出时收敛在正文列 `area` 内与滚动条隔离。
- 按全部视觉行的最大显示宽度计算块起点 `block_x = paint_area.x + (paint_area.width - block_w) / 2`，使单条正文（如 `global`）严格水平居中，多行折行与聚合组树形连接符（`┌─ / ├─ / └─`）块内保持左对齐且上下滚动不左右抖动。

---

## 8. CLI 与 Web 控制台无破坏兼容

### 8.1 CLI（`src/cli/todo.rs` & `src/cli/todo/exec.rs`）
- 新增可选参数：
  - `--global`：显式指定 `workspace_key = ""`；
  - `--workspace <path>`：按 `WorkspaceContext` 同款路径解析（Git 仓库取主 checkout `repo_root`，非 Git 取 canonical `cwd`），指定工作区作用域；
  - 两者互斥，同时传入返回参数校验错误。
- 默认行为（兼容既有脚本）：
  - `todo list` / `todo stats`：未传 `--workspace` 且未传 `--global` 时，保持默认列出全量（与旧版一致）；传入任一标志时按作用域过滤；
  - `todo add` / `todo rollover` / `todo reorder`：未传 `--workspace` 时默认 `Global`（`""`）；
  - `todo update` / `done` / `start` / `reopen` / `delete` / `group` / `ungroup`：通过 `resolve` 查到原记录后，使用**原记录自身的 `workspace_key`** 执行同作用域操作（`sync_group_status`、`reorder` 严格限定在原记录所属 `workspace_key` 内，绝不串区）；
  - `todo_json(todo)` 增 `"workspace": if todo.workspace_key.is_empty() { Value::Null } else { Value::String(todo.workspace_key.clone()) }`，不改动任何既有字段名与类型。

### 8.2 Web 控制台（`src/db/todo/query.rs` & `src/settings/service/todo.rs`）
- 保持 `/api/todo/overview`、`/api/todo/items`、`/api/todo/home` 路由、查询参数、响应结构与 `assets/todo.js` 不变；
- 仅在 `query.rs` 内部收紧 `group_label` 子查询与 `query_todo_groups` 的分组键为 `(workspace_key, group_id)`，并同步 `map_todo_row` 列序，确保多工作区并存时图表、分页与 Home 摘要 100% 稳定。

---

## 9. 风险、回滚与验证计划

| 风险 | 影响 | 缓解与验证措施 |
| --- | --- | --- |
| `UNIQUE(workspace_key, entry_date, position)` 临时位置冲突 | 移动或跨日同步时报 SQLite 约束错 | 全部写路径加 `AND workspace_key = ?`；迁移复用 `RESTORE_OFFSET` + `renumber_scope_date`；编写并发/多工作区同日同位置单测 |
| `schema.rs`（993 行）与 `panels.rs`（987 行）超 1000 行规范红线 | 违反 `AGENTS.md` 硬性约束 | Phase 1 第一步先完成两文件无行为变更的模块拆分，再叠新功能 |
| 历史工作区列表未加载就点 `Move to...` 或 `[≡]` | 看不到未打开的历史工作区 | 打开列表或弹窗时若 `!workspace_history.loaded` 立即发 `Effect::LoadWorkspaceHistory`；`apply_workspace_history` 回流时自动刷新打开中的 `MoveTodoDialog` 候选 |
| Git 元数据异步晚到导致 worktree 键变化 | Todo 初始落错在 worktree `cwd` 而非 `repo_root` | `apply_workspace_git` 调用 `sync_todo_scope_with_workspace` 同步切换作用域 |
| 模态弹窗 Toast 归属错误 | Toast 弹错位置或被压暗 | 关闭 `MoveTodo` 后统一走 `show_toast_at(state, Some(state.prompt.id()), ...)`，符合 `AGENTS.md` 规范 |
| 开发库升级回滚 | 若需退回旧分支二进制 | 遵循 `AGENTS.md`：迁移前备份 `~/.lx-t-dev/db/lx.db.v37.bak`，在副本上跑通 v37→v38 与 `PRAGMA integrity_check` |

### 验证清单
1. 静态检查：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`；
2. 单元测试：`rtk cargo test` 覆盖 DB v38 迁移、多作用域 CRUD/移动/清空、`TodoPanel` 状态与绑定跳转、工具栏重排与列表管理视图渲染/命中、`MoveTodoDialog` 渲染/键鼠、`/addTodo` 双 Tab 渲染/自动选中/点击与键盘切换、CLI 作用域兼容；
3. 行数审计：`wc -l` 确认所有修改/新增生产文件 ≤ 1000 行，测试文件 ≤ 1500 行；
4. 交互外观：完成后由用户运行 `cargo run` 实际确认 TUI 视觉与交互。
