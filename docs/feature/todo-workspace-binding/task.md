# Todo 工作区绑定、全局 Todo、列表管理与 `/addTodo` 顶部 Tab：执行任务清单

> 特性目录：`docs/feature/todo-workspace-binding/`
> 详细设计：[design.md](./design.md)
> 审查记录：[review.md](./review.md)
> 状态：**已合入 `dev`（merge commit `ec524259`），`.worktrees/todo-workspace-binding` 工作树与 `feat/todo-workspace-binding` 分支已移除；Phase 1–8（含补充需求与 Review P1–P3 全部修复）与验证均已完成**
> 日期：2026-11-21

### 硬性约束
- 生产代码单文件 ≤ 1000 行（拆分后子文件目标 ~500 行）；测试文件按模块下沉拆分（建议 ≤ 1000 行，上限 1500 行）。
- 生产代码禁止 `unwrap()` / `expect()`；错误使用 `Result` + `?`。
- 日志统一用 `tracing`，禁止 `println!` / `eprintln!`。
- TUI 全部用户可见文案一律英文，集中定义在 `src/ui/text/`，禁止中文泄漏到界面。
- 严格分层：`app/` 纯内存无 IO、`ui/` 只读渲染不改状态、`db/` 唯一使用 rusqlite、`event/` 唯一 IO 与编排。
- 未获用户明确授权，禁止修改 Git 状态（提交/切换分支/reset 等）。
- 终端命令优先使用 `rtk` 封装。

---

## 0. 开工门禁

- [x] **门禁**：用户已审阅并明确确认 `docs/feature/todo-workspace-binding/design.md` 与本 `task.md`，允许进入代码实施。

---

## 1. 需求与边界确认清单（Grill Me Q1–Q8）

- [x] **Q1**：工作区绑定粒度复用 `Workspace::repo_key()`（同一 Git 仓库主目录与全部 linked worktree 共享同一份工作区 Todo；非 Git 目录按 `cwd` 独立）。
- [x] **Q2**：Todo 面板默认跟随 `state.prompt_workspace()`（遵循 `[pin]`）；手动切入 `Global` 后跨工作区切换保持停留；手动切入其他工作区在侧栏切工作区后恢复跟随；存量旧 Todo 迁移后归入 `Global`；`RightTab::Todo` 时底边框显示当前 Todo 作用域，切回 `RightTab::Prompt` 恢复 Prompt 身份。
- [x] **Q3**：工具栏左侧新增 `[≡]` / `[/]` 列表按钮，右侧 `[+]` 调整至 `[sort]` 左侧相邻位置（列表态隐藏 `[+]`/`[sort]`）；列表管理视图参考 Prompt 列表交互（搜索框 + 分割线 + `Global` 置顶 + 已打开工作区 + 有 Todo 的历史 `(closed)` 工作区 + `open/total` 计数 + 右键管理 `Open` / `Clear completed` / `Move all to Global` / `Clear all todos`）。
- [x] **Q4**：Todo 右键菜单新增 `Move to...`；独立条目弹窗直接选目标；聚合组成员弹窗顶部增加 `This item` / `Entire group` 切换（默认 `This item`）；保留原 `entry_date` 追加至目标作用域该日期末尾；单条移动自动拆组并清理孤儿组，整组移动保留 `group_id`。
- [x] **Q5**：`Move to...` 目标列表包含 `Global` + 已打开工作区 + 历史工作区（按 `repo_key` 去重、排除当前作用域、顶部搜索框 + 滚动条，复用 `NewAgent` 弹窗风格）。
- [x] **Q6**：Prompt `/addTodo` 面板顶部新增 `Workspace`（无内容或未绑定显示 `Workspace (none)`）与 `Global` 双 Tab（复用 `command_panel::PanelTab`）；首次打开时若左 Tab 为空/未绑定则自动选中 `Global`；打字过滤不自动跳 Tab；支持鼠标点击与 `←` / `→` 切换。
- [x] **Q7**：Prompt 页绑定跨作用域保持有效，双向状态同步照常生效；点击底部 `todo_bar` 跳转自动切到该 Todo 所在实际作用域与日期并选中。
- [x] **Q8**：CLI（`lx-tui todo`）与 Web 看板（`/api/todo/*`、`assets/todo.js`）做无破坏兼容，本次不大改 Web 前端布局。

---

## 2. 分阶段实施步骤

### Phase 1：高危大文件前置拆分 + DB v38 迁移与作用域持久化

> 目标：在零超限前提下完成 `todo` 表作用域化升级、v38 迁移与全量 DB 写路径改造。

- [x] **前置拆分 `src/db/migration/schema.rs`（993 行）**
  - 转为目录模块 `src/db/migration/schema/{mod.rs, legacy.rs, recent.rs, v38_todo_workspace.rs}`，将 `SCHEMA_V38_TODO_WORKSPACE_INDEXES` 独立存放在 `v38_todo_workspace.rs`。
- [x] **前置拆分 `src/ui/right_panel/prompt/panels.rs`（987 行）**
  - 抽离 Slash / `/addTodo` 面板渲染与命中逻辑至 `src/ui/right_panel/prompt/panels/slash.rs`，保持现有行为与测试 100% 不变。
- [x] **DB Schema v38 迁移**
  - 修改 `src/db/mod.rs`：`SCHEMA_VERSION = 38`、`SCHEMA_VERSION_FOR_TESTS = 38`。
  - 修改 `src/db/migration.rs`：在 `migrate()` 尾部追加 `if version < 38 { self.migrate_v38_todo_workspace()?; }`（`ALTER TABLE todo ADD COLUMN workspace_key TEXT NOT NULL DEFAULT ''` + 执行 `SCHEMA_V38_TODO_WORKSPACE_INDEXES` + `ensure_no_foreign_key_violation` + `user_version = 38`）。
- [x] **`TodoRecord` 与核心 CRUD 作用域化**
  - 修改 `src/db/todo.rs`：
    - `TodoRecord` 新增 `pub workspace_key: String` 与 `with_workspace_key()`；
    - 更新 `map_todo_row`（9 列）、`list_todos`、`list_todos_by_scope_date`、`list_past_incomplete_todos`；
    - `save_todo` 支持跨作用域或跨日迁移（双侧 `renumber_scope_date` + `cleanup_singleton_groups`）；
    - `delete_todo`、`sync_date_todos`、`restore_todos`、`reorder_todos`、`rollover_todos_to_date` 及全部私有辅助（`shift_positions_from` / `renumber_scope_date` / `compact_grouped_ids` / `cleanup_singleton_groups`）严格加 `AND workspace_key = ?`。
- [x] **新增跨作用域移动与批量管理 DB 方法**
  - 新建 `src/db/todo/scope.rs`：实现 `move_todos_to_scope`（支持单条拆组/整组保 `group_id`，使用 `RESTORE_OFFSET` 追加到目标日期末尾并重排）、`clear_scope_completed`、`clear_scope_all`、`move_all_scope_todos_to_global`。
- [x] **Web 查询层兼容收紧**
  - 修改 `src/db/todo/query.rs`：同步 `map_todo_row` 列序，收紧 `group_label` 子查询与 `query_todo_groups` 为 `(workspace_key, group_id)` 作用域安全。
- [x] **Phase 1 测试**
  - 新建 `src/db/migration/tests/v38_todo_workspace.rs` 覆盖 v37→v38 升级（存量入 Global、索引唯一性、幂等性与外键/integrity_check）。
  - 在 `src/db/todo/tests.rs` 与新建 `src/db/todo/scope/tests.rs` 覆盖多作用域同日同位置独立写入、单条移动拆组+孤儿组清理、整组移动与 `group_id` 碰撞确定性重映射、`clear_scope_completed` / `clear_scope_all` / `move_all_scope_todos_to_global` 与 `restore_todos` 跨分区覆盖清理。

---

### Phase 2：App 多作用域状态模型、生命周期联动与 DB Service

> 目标：升级 `TodoPanel` 为二维 `(TodoScope, date)` 存储，打通工作区切换/Git 晚到/Pin 跟随与 Effect 落库。

- [x] **新建 `src/app/state/todo/scope.rs`**
  - 定义 `GLOBAL_WORKSPACE_KEY`、`TodoScope`、`TodoScopeMode`、`TodoViewMode`、`TodoScopeRow`、`TodoScopeListState`。
  - 实现 `TodoPanel::select_scope`、`scope_counts`、`move_items_to_scope`、`clear_scope_completed`、`clear_scope_all`、`move_all_scope_todos_to_global` 等纯内存状态转换与不变量校验。
- [x] **更新 `src/app/state/todo.rs`、`group.rs`、`schedule.rs`、`binding.rs`**
  - `TodoPanel` 持有 `active_scope`、`scope_mode`、`view_mode`、`scope_list`、`other_scopes`。
  - `replace(items)` 按 `record.workspace_key` 分桶归入 `items` / `other_dates` / `other_scopes`。
  - `insert` 自动写入 `record.workspace_key = self.active_scope.to_db_key()`。
  - `schedule.rs` 的 7 日统计与过往未完成顺延保持只作用于当前 `active_scope`。
  - `binding.rs` 实现 `resolve_bound_todo_with_scope`、全作用域 `resolve_bound_todo` / `set_bound_status` / `jump_to_bound`（含自动切作用域与退出列表态）、以及 `bind_candidates_for_scope(&TodoScope)`。
- [x] **扩展 `Effect` 与 DB Service**
  - 修改 `src/app/effects.rs`：`ReorderTodos` / `RolloverTodos` / `SyncDateTodos` 补齐 `workspace_key`；新增 `MoveTodosToScope` / `ClearScopeCompleted` / `ClearScopeAll` / `MoveAllScopeTodosToGlobal`。
  - 修改 `src/db/service/workspace.rs`：`handles()` 与 `execute_workspace_effect()` 分派上述全部 Effect。
  - 检查 `src/db/service.rs::load_todos`：加载前按当前 `prompt_owner().repo_key()` 同步初始 `active_scope`。
- [x] **工作区生命周期联动**
  - 新建 `src/app/update/todo/scope.rs`：实现 `sync_todo_scope_with_workspace(state, workspace_switched)`（落实 D2 跟随/PinnedGlobal/ExplicitWorkspace 规则）。
  - 修改 `src/app/update/workspace.rs`（`switch_workspace` / `create_workspace_with_cwd` / `close_workspace` / `sync_workspace_cwd`）、`src/app/update/editor.rs`（`release_prompt_pin`）、`src/app/update/worktree.rs`（`apply_workspace_git`）：接入 `sync_todo_scope_with_workspace`。
- [x] **Phase 2 测试**
  - 在 `src/app/state/todo/tests.rs`（及新子测试模块）覆盖 `select_scope` 往返保序、二维存储不变量、全作用域 `resolve_bound_todo` / `jump_to_bound`、跟随模式状态机（Follow / PinnedGlobal / ExplicitWorkspace + `[pin]` + Git 晚到）。

---

### Phase 3：Todo 工具栏重排、列表管理视图与右栏底边框

> 目标：重排工具栏为左 `[≡]`/`[/]` + 右 `[+] [sort]`，实现列表管理视图（搜索、切作用域、右键管理）与底边框作用域展示。

- [x] **文案与 Tooltip**
  - 修改 `src/ui/text/todo.rs`：新增英文常量 `TODO_LIST_LABEL = "[≡]"`、`TODO_BACK_LABEL = "[/]"`、`TODO_SCOPE_GLOBAL = "Global"`、`TODO_SCOPE_CLOSED_TAG = " (closed)"`、`TODO_SCOPE_SEARCH_PLACEHOLDER = "search workspaces…"`、`TODO_SCOPE_NO_MATCHES = "no matching workspaces"`、`MENU_TODO_MOVE = "Move to..."`、`MENU_TODO_SCOPE_OPEN = "Open"`、`MENU_TODO_SCOPE_CLEAR_DONE = "Clear completed"`、`MENU_TODO_SCOPE_MOVE_GLOBAL = "Move all to Global"`、`MENU_TODO_SCOPE_CLEAR_ALL = "Clear all todos"` 及对应 confirm / toast 文案。
  - 修改 `src/app/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/text/tooltip.rs`：新增 `TodoButton::List` 及双态 tooltip 文案。
- [x] **工具栏重排与列表视图 UI**
  - 修改 `src/ui/right_panel/todo.rs`：`LEFT_BUTTONS = [(List, 3)]`，`RIGHT_BUTTONS = [(New, 3), (Sort, 6)]`；`button_rect` / `button_at` 接收 `&AppState`（或 `TodoViewMode`）并在 `ScopeList` 态隐藏右侧 `[+]`/`[sort]`；`render` 按 `view_mode` 分派常规视图或 `scope_list::render`。
  - 新建 `src/ui/right_panel/todo/scope_list.rs`：实现列表视图几何（搜索行 + 分割线 + 行区 + 滚动条）、`render`、`row_at`、`search_char_at`、`scrollbar`。
  - 修改 `src/ui/right_panel/mod.rs`：`render_bottom()` 在 `RightTab::Todo` 时渲染 `Global` 或当前作用域工作区身份（历史关闭项附 `(closed)`），切回 `RightTab::Prompt` 恢复 `prompt_identity(state)`。
- [x] **列表管理视图交互与右键菜单**
  - 完善 `src/app/update/todo/scope.rs`：实现 `build_todo_scope_rows`、`toggle_todo_scope_list`、`enter_todo_scope`、`move_todo_scope_selection`、`apply_todo_scope_search`、`open_todo_scope_menu`、`clear_todo_scope_completed`、`move_todo_scope_all_to_global`、`clear_todo_scope_all`、`scroll_todo_scope_list`、`set_todo_scope_scroll`。
  - 修改 `src/app/overlay.rs`、`src/app/update/menu.rs`、`src/ui/overlay/menu.rs`：接入 `OverlayTarget::TodoScope` 与 `MenuCommand::{OpenTodoScope, ClearScopeCompleted, MoveScopeToGlobal, ClearScopeAll}`（含行内二次确认）。
  - 修改 `src/input/mod.rs`、`src/app/update/todo/key.rs`、`src/event/input.rs`：新增 `TodoKey::ToggleList`（`Ctrl/Cmd+L`），在 `ScopeList` 态完整路由搜索输入、选区复制/剪切、`↑`/`↓`、`Enter`、`Esc`。
  - 修改 `src/event/mouse/{press,hover,wheel,drag,hit}.rs` & `src/event/overlay.rs`：接入列表视图点击、悬停、滚轮、滚动条拖拽、搜索框点击拖选与右键菜单。
- [x] **Phase 3 测试**
  - 更新 `src/ui/right_panel/todo/tests.rs` 与 `src/ui/right_panel/todo/tests/schedule.rs` 工具栏按钮坐标、窄屏降级与分割线 `yyyy/mm/dd · <ws>` 断言。
  - 新建 `src/ui/right_panel/todo/scope_list/tests.rs` 与 `src/event/tests/todo_scope.rs`：验证 `Global` 置顶、去重、`(closed)` 过滤、`open/total` 计数、底边框切换、工具栏隐藏、右键行内确认菜单、`Ctrl/Cmd+L` 往返与紧凑模式交互。

---

### Phase 4：右键 `Move to...` 模态弹窗

> 目标：在 Todo 条目右键菜单增加 `Move to...`，弹出带搜索过滤与聚合组单条/整组切换的模态选择框。

- [x] **Overlay 模型与路由**
  - 修改 `src/app/overlay.rs`：新增 `MoveTodoMode`、`MoveTodoTarget`、`MoveTodoDialog`、`OverlayKind::MoveTodo`、`Overlay::MoveTodo(MoveTodoDialog)`、`MenuCommand::MoveTodo`；补齐 `kind/input/input_mut/has_selection/clear_selection`。
  - 修改 `src/app/update/todo.rs`：条目右键菜单在 `CycleTodoPriority` 后、`DeleteTodo` 前加入 `MenuCommand::MoveTodo`。
  - 修改 `src/app/update/menu.rs`：`MenuCommand::MoveTodo` 调用 `super::todo::move_dialog::open_move_todo_dialog(state, id)`。
- [x] **弹窗逻辑**
  - 新建 `src/app/update/todo/move_dialog.rs`：
    - `open_move_todo_dialog`：构建 `Global` + 已打开 + 历史目标列表（按 `repo_key` 去重、排除 `source_scope`），若 `!workspace_history.loaded` 推 `Effect::LoadWorkspaceHistory`；检测目标是否属聚合组填充 `group: Option<(String, usize)>`；
    - `refresh_move_todo_targets`（供 `apply_workspace_history` 晚到刷新）；
    - `toggle_move_todo_mode` / `set_move_todo_mode` / `move_todo_selection` / `apply_move_todo_key` / `confirm_move_todo`（内存迁移 + `Effect::MoveTodosToScope` + `sync_all_bound_pages_from_todos` + 源容器 Toast `Some(state.prompt.id())`）。
  - 修改 `src/app/update/workspace_history/mod.rs`：`apply_workspace_history` 回流时刷新打开中的 `MoveTodoDialog`。
- [x] **弹窗渲染与键鼠 wiring**
  - 新建 `src/ui/overlay/move_todo.rs`：实现 `move_todo_shell`、`move_todo_mode_rects`、`move_todo_search_rect`、`move_todo_rows_rect`、`move_todo_scrollbar`、`move_todo_row_at`、`move_todo_button_at` 与 `render`。
  - 修改 `src/ui/overlay.rs`、`src/ui/overlay/menu.rs`：分派 `Overlay::MoveTodo` 渲染与 `MenuCommand::MoveTodo` 文案。
  - 修改 `src/input/mod.rs`（`OverlayKind::MoveTodo` 放行 `Tab`、`Up/Down`、`Enter`、`Esc` 与搜索框编辑键）、`src/app/update/dialog.rs`、`src/event/overlay.rs`、`src/event/mouse/{press,wheel,drag}.rs`。
- [x] **Phase 4 测试**
  - 新建 `src/ui/overlay/move_todo/tests.rs`、`src/app/update/todo/move_dialog/tests.rs` 与 `src/event/tests/move_todo.rs`：覆盖独立条目隐藏切换条、聚合组显示 `This item` / `Entire group (N)`、搜索过滤、滚动条、禁用主按钮态、滚动后双击确认、单条拆组/整组移动、排除当前作用域、关闭后 Toast 落在右侧面板槽位以及移动后 Prompt 绑定有效。

---

### Phase 5：Prompt `/addTodo` 顶部 Tab 选择器与跨作用域跳转

> 目标：`/addTodo` 面板支持 `Workspace` / `Workspace (none)` 与 `Global` 双 Tab、首次打开自动选中、键盘 `←/→` 与鼠标点击切换，以及跨作用域 `todo_bar` 跳转。

- [x] **模型与动作扩展**
  - 修改 `src/app/markdown/slash.rs`：新增 `TodoChooserTab`；`SlashPanelKind::TodoChooser { tab, workspace_empty }`；新增 `todo_chooser_tab()` / `set_todo_chooser_state()`。
  - 修改 `src/app/prompt.rs` & `src/app/prompt/panel.rs`：扩展 `PromptTodoAction`（`OpenChooser` / `RefreshChooser` / `SwitchTab` / `SetBinding`）；`open_todo_chooser` 登记 `OpenChooser`；新增 `todo_chooser_switch_tab` / `todo_chooser_set_tab` / `set_todo_chooser_state`。
- [x] **候选生成与自动选中逻辑**
  - 修改 `src/app/update/prompt/todo_bind.rs`：
    - `flush_prompt_todo_action` 处理 `OpenChooser`（工作区未绑定或今日为空则设 `workspace_empty = true` 并默认选 `Global`，否则选 `Workspace`）、`RefreshChooser`（保持当前 Tab 不自动跳）、`SwitchTab`（带当前 query 重算）；
    - `jump_to_current_page_bound_todo` 切到 `RightTab::Todo` 时同步 `scope_mode`（目标即当前工作区时归位 `FollowWorkspace`）并定位目标条目。
- [x] **渲染与交互 wiring**
  - 修改 `src/ui/right_panel/prompt/panels/slash.rs`：为 `TodoChooser` 组装 `[PanelTab(Workspace / Workspace (none)), PanelTab(Global)]`；导出 `slash_tab_at`。
  - 修改 `src/ui/text/todo.rs`：新增 `TODO_CHOOSER_TAB_WORKSPACE = "Workspace"`、`TODO_CHOOSER_TAB_WORKSPACE_EMPTY = "Workspace (none)"`、`TODO_CHOOSER_TAB_GLOBAL = "Global"`。
  - 修改 `src/app/update/editor.rs`：`route_slash_panel` 在 `todo_chooser_open()` 时拦截 `Left` / `Right` 切换 Tab；新增 `switch_todo_chooser_tab(state, index)`。
  - 修改 `src/event/mouse/hit.rs` & `src/event/mouse/press.rs`：在 `slash_item_at` 前增加 `slash_tab_at` 命中并调用 `update::switch_todo_chooser_tab`。
- [x] **Phase 5 测试**
  - 在 `src/ui/right_panel/prompt/panels/tests.rs`、`src/app/update/prompt/todo_bind/tests.rs` 与 `src/event/tests/prompt_todo.rs` 覆盖双 Tab 渲染、`Workspace (none)` 显示、宽窄屏 `slash_tab_at` 鼠标点击命中、默认自动选中、过滤不跳 Tab、占位行 `Enter` 吞掉换行、`←/→` 切 Tab、底部 `todo_bar` 水平居中与整栏悬停/点击跨作用域跳转。

---

### Phase 6：CLI 无破坏兼容与外部调用点核验

> 目标：保证 `lx-tui todo` CLI 与 Web 控制台在 v38 多作用域 schema 下零回归。

- [x] **CLI 适配**
  - 修改 `src/cli/todo.rs`：支持 `--workspace <path>` 与 `--global`（互斥校验）；`todo_json` 增加 `workspace` 字段。
  - 修改 `src/cli/todo/exec.rs`：各子命令按作用域调用 `Database` 方法（`update/done/start/reopen/delete/group/ungroup` 遵循目标记录既有 `workspace_key`）。
- [x] **Web 看板接口核验**
  - 核查 `src/settings/service/todo.rs`、`src/settings/service/home.rs` 与 `tests/web_assets.rs` 全部通过。
- [x] **Phase 6 测试**
  - 补充/更新 `src/cli/` todo 相关单测，覆盖 `--global` / `--workspace` 隔离与 `todo_json` 兼容。

---

### Phase 7：全量校验与行数审计

- [x] 运行格式化检查：`rtk cargo fmt --check`
- [x] 运行 Lint 检查：`rtk cargo clippy --all-targets -- -D warnings`
- [x] 运行测试套件：`rtk cargo test`
- [x] 执行单文件行数审计，确认所有改动/新增生产文件 ≤ 1000 行、测试文件 ≤ 1500 行，且无 `unwrap()`/`expect()` 与中文 UI 文案泄漏。

---

### Phase 8：补充需求打磨与对抗审查（P1–P3 修复）

- [x] **补充需求 1（Todo 分割线 `yyyy/mm/dd · <ws>`）**：
  - 暴露 `todo_scope_label`，新增 `TODO_DIVIDER_SEP = " · "`，在 `src/ui/right_panel/todo/schedule.rs` 统一 `divider_layout` 实现 `yyyy/mm/dd · <ws>` 绘制与 4 级窄屏降级（先截断 `<ws>`，不足 4 列依次降级 `< DD-DD >` → `DD-DD` → 隐藏周跨度 → 纯日期）；底边框维持完整作用域身份。
- [x] **补充需求 2（Todo 列表态 `Esc` 不切回主内容区）**：
  - `src/app/update/todo/key.rs` 列表态 `TodoKey::Esc` 清 `pending_g` 后留在 Todo 面板内（不调用 `blur_todo`），保留 `'q'` 主动退回主区与编辑态/`ScopeList`/选区清除 `Esc` 行为。
- [x] **补充需求 3（Prompt 底部 `todo_bar` 正文水平居中）**：
  - `src/ui/right_panel/prompt/todo_bar.rs` 按最宽行块级水平居中（多行折行与聚合组树线内部左对齐，无滚动条时按 `divider.width` 全宽居中与悬停），并同步扩宽 `frame::prompt_todo_body_rect`（P1-4）。
- [x] **对抗审查与 `review.md` P1–P3 全部修复（共 17 项，详见 [review.md](./review.md)）**：
  - **P1**：冷启动 `restore_active_workspaces` 同步 Todo 作用域（P1-1）；`ScopeList` 搜索框选区接入全局选区与 `Esc` 清理并补清悬停/拖拽残留（P1-2）；跨作用域迁移 `group_id` 碰撞与部分拆组确定性重映射（P1-3）；`prompt_todo_body_rect` 无滚动条扩宽对齐（P1-4）。
  - **P2**：`restore_todos` 跨分区旧区重排与跨作用域操作清 `undo`（P2-1）；`todo_write` 失败写 Toast 透传脏标记（P2-2）；`close_workspace` 仅在关闭活动/显示工作区时重置 `ExplicitWorkspace`（P2-3）；`/addTodo` 与 `/gitWorkTree` 占位行吞掉 `Enter`（P2-4）；`MoveTodoDialog::select` 保留滚动 `viewport`（P2-5）；`rollover_dismissed` 升级为按 `TodoScope` 追踪的 `BTreeSet`（P2-6）；底边框与 `todo_scope_label` 优先非 linked 主工作区手动名（P2-7）；紧凑模式 `view.compact` 下 `prompt_collapsed == true` 完整支持 Todo/`ScopeList` 鼠键与滚动条（P2-8）。
  - **P3**：切回 `RightTab::Prompt` 置 `prompt_resize_pending`（P3-1）；`apply_git_refresh` 刷新打开中的 `MoveTodoDialog`（P3-2）；CLI `rollover --id` 跳过已在目标日期条目（P3-3）；Web `query_todos_page` 增加 `workspace_key ASC` 排序防多工作区组交错（P3-4）；极矮面板 `scope_list` 搜索命中前置 `header_rect` 守卫并删除死字段 `return_scope`（P3-5）。
- [x] **同步更新文档与最终回归**：更新 `design.md`、`task.md`、`review.md`，通过 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、560 条定向 lib 单测 + 12 条集成测试与行数/`unwrap` 审计。
- [x] 汇总变更与审查结果，经用户确认后合入 `dev`（merge commit `ec524259`），并移除 `.worktrees/todo-workspace-binding`、`feat/todo-workspace-binding` 分支及其隔离开发库。

---

## 3. 验证命令

```bash
rtk cargo fmt --check
rtk cargo clippy --all-targets -- -D warnings
rtk cargo test
```
