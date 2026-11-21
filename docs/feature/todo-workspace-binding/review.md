# Todo 工作区绑定与全局列表（`feat/todo-workspace-binding`）代码审查报告

> 审查范围：`.worktrees/todo-workspace-binding` 分支相对 `dev` 的全部已提交（10 commits）与未提交补充改动（覆盖 DB v38 迁移、作用域持久化、App 状态与生命周期、Prompt `/addTodo` 与底部 `todo_bar`、Todo 工具栏与作用域列表管理视图、右键 `Move to...` 弹窗、CLI `--workspace`/`--global`、以及 3 项补充改动：`yyyy/mm/dd · <ws>` 分割线、列表态 `Esc` 留焦点、`todo_bar` 水平居中）。
> 审查日期：2026-11-21
> 处置状态：**全部 17 项问题已修复，并随 `feat/todo-workspace-binding` 合入 `dev`（merge commit `ec524259`）**
> 严重级别定义：
> - **P0**：崩溃/Panic、迁移丢数据、数据损坏或阻塞主流程；
> - **P1**：核心功能失效、数据不变量破坏、跨容器交互越界；
> - **P2**：边界场景功能缺陷、状态/渲染不一致或特定布局下交互失效；
> - **P3**：轻量体验/统计偏差、死状态清理与文档漂移。

---

## 一、审查总览

- **无 P0 阻断缺陷**：Schema v38 迁移事务幂等且通过空白库与 v14–v37 升级路径验证；生产代码零 `unwrap()` / `expect()`；纯 UI 层无状态修改与 IO；所有用户可见文案均为英文；所有生产与测试文件均在行数上限内。
- 共定位 **17 项可执行问题**（**P1 × 4**、**P2 × 8**、**P3 × 5**），按 `P0` → `P3` 排序如下；**全部 17 项均已修复并通过定向回归校验**（`cargo fmt --check` 通过、`cargo clippy --all-targets -- -D warnings` 0 警告、受影响模块 560 条 lib 单测 + 12 条集成测试全过、生产代码零 `unwrap()/expect()`、生产文件 ≤ 983 行、测试文件 ≤ 1424 行）。

---

## 二、问题清单（按 P0–P3 排序）

### P0（阻断级）

- 无。

---

### P1（高优先级）

#### [P1-1] 启动恢复 `restore_active_workspaces` 后未同步 `TodoPanel` 作用域
- **状态**：已修复
- **涉及位置**：
  - `src/main.rs:88-96`
  - `src/db/service/active_workspaces.rs:216-228`
- **关键点**：冷启动恢复多工作区时，Todo 面板首帧及 `cwd == None` / `GitRefresh::Failed` 路径会停留在启动目录作用域而非恢复后的活动工作区。
- **错误原因**：
  `main.rs:88` 先执行 `persistence.load_todos(&mut state)`，此时 `state.workspaces` 仅含单个 `startup_ws` 且 `git == None`，`apply_todo_list` 按 `startup_cwd` 对齐了 `TodoPanel.active_scope`。随后 `main.rs:96` 执行 `persistence.restore_active_workspaces(&mut state)` 替换工作区列表、恢复 `state.active_workspace = target_active` 并同步填充 `ws.git`（使 linked worktree 的 `repo_key()` 变为 `repo_root`），但末尾仅调用了 `refresh_active_tab_lx_status` 与 `sync_mention_root`，遗漏 `update::sync_todo_scope_with_workspace(state, false)`。
- **修复方案**：
  在 `restore_active_workspaces` 恢复 `active_workspace` 与布局之后（`src/db/service/active_workspaces.rs`）调用 `update::sync_todo_scope_with_workspace(state, false)`，并补齐单元测试。

#### [P1-2] `ScopeList` 搜索框选区未接入全局单选区与 `Esc` 清选区机制，且切页/失焦残留悬停与拖拽态
- **状态**：已修复
- **涉及位置**：
  - `src/app/state/todo.rs:565-569`
  - `src/app/update/selection/mod.rs:228-235, 274-306, 370-379`
  - `src/app/update/right_panel.rs:22-26`
  - `src/app/update/todo.rs:70-82`
  - `src/app/update/todo/scope.rs:330-346`
- **关键点**：在作用域列表搜索框划选文字后点击其他容器，选区不被清除且按 `Esc` 会直接穿透到终端 PTY。
- **错误原因**：
  1. `TodoPanel::clear_selection` 只清理 `self.editing`，未清理 `self.scope_list.search`；
  2. `selection::has_visible_selection` 在 `RightTab::Todo` 分支仅检查 `state.todo.edit_input()`，遗漏 `TodoViewMode::ScopeList && state.todo.scope_list.search.has_selection()`；`stop_active_selection_drags` 同样遗漏未成范围的搜索框锚点清理；
  3. 当用户在 `ScopeList` 搜索框选区后点击终端窗格并按 `Esc`，`event/input.rs:41` 调用 `escape_clear_selection(state)` 返回 `false`，`\x1b` 直接写入 PTY 且搜索框选区残留，同时违背全局单选区不变量；
  4. `select_right_tab`、`blur_todo` 与 `open_todo_scope_menu` 未清理 `scope_list.hover` / `scope_list.scroll_drag`。
- **修复方案**：
  `TodoPanel::clear_selection` 同步清 `scope_list.search`；`has_visible_selection` 与 `stop_active_selection_drags` 补齐 `ScopeList` 搜索框分支；在 `select_right_tab`、`blur_todo` 与 `open_todo_scope_menu` 同步清理 `scope_list.hover` / `scroll_drag`，并补齐回归测试。

#### [P1-3] `move_all_scope_todos_to_global` 与 `move_todos_to_scope` 未处理目标作用域已有同 `group_id` 的碰撞及部分组拆分
- **状态**：已修复
- **涉及位置**：
  - `src/db/todo/scope.rs:21-74, 112-156`
  - `src/app/state/todo/scope.rs:256-393, 479-608`
  - `src/db/todo.rs:767-806`
- **关键点**：跨作用域批量/整组移动时，若目标作用域已存在相同 `group_id`（或从多人组中仅移动部分条目），会错误合并不同状态或不同日期的聚合组。
- **错误原因**：
  SQLite 允许不同作用域使用同一 `group_id`（例如直接 DB 操作或部分拆组后两边各剩 `>= 2` 条）。当前 `move_all_scope_todos_to_global` 与 `move_todos_to_scope(..., detach_group = false)` 直接修改 `workspace_key` 并原样保留 `group_id`；随后的 `compact_grouped_ids` 会把目标同日同 `group_id` 的条目吸并成混合状态组（破坏聚合组全员同状态不变量），若落在目标不同日期还会导致 `query_todo_groups` 按 `(workspace_key, group_id)` 跨日错误聚合。内存态 `TodoPanel` 存在同款问题。
- **修复方案**：
  在 DB（`src/db/todo/scope.rs`）与内存态（`src/app/state/todo/scope.rs`）执行 `move_all_scope_todos_to_global` 与 `move_todos_to_scope(!detach_group)` 时，检查目标作用域现有非空 `group_id` 集合（以及 `move_todos_to_scope` 下源侧未移走的同组剩余成员）；若发生碰撞或部分迁出，将该批次对应 `group_id` 统一重映射为新的 `new_todo_group_id()`，保持批内成组关系同时杜绝误合并。

#### [P1-4] `prompt_todo_body_rect` 宽度未随 `todo_bar` 无滚动条居中扩宽至整栏，最右列悬停闪烁且点击失灵
- **状态**：已修复
- **涉及位置**：
  - `src/ui/right_panel/prompt/frame.rs:547-565`
  - `src/ui/right_panel/prompt/todo_bar.rs:109-118, 175-177`
- **关键点**：无滚动条时底部 Todo 栏整行已按 `divider.width` 居中并铺满悬停底色，但鼠标命中矩形仍少最右 1 列。
- **错误原因**：
  `prompt_body_split_with_todo` 为可选滚动条固定预留最右 1 列，因此 `split.todo_text` 宽度为 `divider.width - 1`。`todo_bar::render` 在无溢出（`layout.rows.len() <= visible_rows`）时将 `paint_area` 扩展至 `divider.width` 渲染并铺悬停背景，但 `frame::prompt_todo_body_rect` 仍直接返回 `split.todo_text`，导致指针滑到最右 1 列时 `hover` 瞬间消失、左键点击被吞掉无法跳转到 Todo。
- **修复方案**：
  将 `frame::prompt_todo_body_rect` 改为与 `todo_bar::render` 共用一致的无滚动条扩宽规则（`layout.rows.len() <= split.todo_visible_rows` 时返回 `divider.width.max(todo_text.width)`），并补齐命中测试。

---

### P2（中优先级）

#### [P2-1] `Database::restore_todos` 跨作用域/跨日覆盖未重排旧分区，且内存跨作用域操作未失效受影响 `undo` 槽
- **状态**：已修复
- **涉及位置**：
  - `src/db/todo.rs:470-558`
  - `src/app/state/todo/scope.rs:256-393, 395-608`
- **关键点**：若某条待办在删除入撤销槽后，同组其他成员被移到另一作用域或另一日期，再执行 `restore_todos` 会使旧分区残留 `position` 空洞或单成员孤儿组。
- **错误原因**：
  `restore_todos` 执行 `INSERT OR REPLACE INTO todo` 时，SQLite 主键冲突会静默删掉旧 `(old_ws, old_date)` 中的原行，但事务末尾仅对新 `buckets` 重排与清理孤儿组，遗漏了受影响的旧 `(old_ws, old_date)` 分区；同时 `TodoPanel::move_items_to_scope` / `clear_scope_*` / `move_all_scope_todos_to_global` 未清空受影响的 `self.undo` 槽。
- **修复方案**：
  在 `restore_todos` 写入前查询已存在记录的原 `(workspace_key, entry_date)` 并纳入重排与 `cleanup_singleton_groups` 集合；在 `TodoPanel` 跨作用域迁移/清理方法中清理 `self.undo`。

#### [P2-2] `Persistence::todo_write` 写库失败写入 Toast 后分支仍返回 `false`，破坏 `pump()` 脏状态契约
- **状态**：已修复
- **涉及位置**：
  - `src/db/service/workspace.rs:115-186, 277-289`
- **关键点**：Todo 持久化落盘失败时写入了危险 Toast，但 `Persistence::pump()` 返回 `false`，依赖该返回值的调用方可能漏掉重绘。
- **错误原因**：
  `execute_workspace_effect` 中全部 10 个 Todo 写库分支调用 `self.todo_write(...)` 后硬编码返回 `false`，而 `todo_write` 在 `Err` 分支调用 `update::fail_todo_write(state)` 修改了 `state.toast`。
- **修复方案**：
  将 `todo_write` 返回值改为 `bool`（写失败写入 Toast 时返回 `true`，成功返回 `false`），由 `execute_workspace_effect` 直接透传返回。

#### [P2-3] `close_workspace` 关闭无关后台工作区时硬编码 `workspace_switched = true`，错误重置 `ExplicitWorkspace`
- **状态**：已修复
- **涉及位置**：
  - `src/app/update/workspace.rs:501-502, 600`
- **关键点**：用户在 Todo 手动切到 `ws-b`（`ExplicitWorkspace`）后关闭侧栏无关后台工作区 `ws-c`，Todo 会被意外弹回当前主工作区 `ws-a`。
- **错误原因**：
  `close_workspace` 已计算出 `removed_active` 与 `display_removed`，但第 600 行调用 `sync_todo_scope_with_workspace(state, true)` 无条件声明发生了工作区切换，触发 `ExplicitWorkspace` 复位为 `FollowWorkspace`。
- **修复方案**：
  改为 `sync_todo_scope_with_workspace(state, removed_active || display_removed)`，仅在真正关闭当前激活/显示的工作区时重置 `ExplicitWorkspace`。

#### [P2-4] `/addTodo` 与 `/gitWorkTree` 选择器处于占位行时按 `Enter` 穿透正文插入换行
- **状态**：已修复
- **涉及位置**：
  - `src/app/update/editor.rs:319-326`
  - `src/app/prompt/panel.rs:439`
- **关键点**：在 `/addTodo` 切到 `Workspace (none)` 或搜索无匹配显示占位行时按 `Enter`，会在命令行里插入换行符并破坏当前斜杠触发。
- **错误原因**：
  `slash_confirm()` 遇到 `SlashInsertion::Placeholder` 返回 `false`，`route_slash_panel` 直接原样返回 `false` 给 `apply_editor`，致使 `EditorCommand::Newline` 落入默认编辑分支执行 `state.prompt.newline()`。
- **修复方案**：
  在 `route_slash_panel` 中，当 `todo_chooser_open() || worktree_chooser_open()` 时消费 `EditorCommand::Newline`（无论确认是否命中真实项均返回 `true`，不穿透换行）。

#### [P2-5] `MoveTodoDialog` 滚轮滚动后双击候选行因首击清空 `viewport` 导致跳行失败
- **状态**：已修复
- **涉及位置**：
  - `src/app/overlay.rs:852-860`
- **关键点**：候选超过可视高度时滚轮下滚后双击条目，第一下点击会把列表拽回顶部，第二下点击命中错误行，双击移动失败。
- **错误原因**：
  `MoveTodoDialog::select(index)` 仅用于鼠标点击可视行，却无条件执行 `self.viewport = None`，使下一帧重算视口起点并把被点击行移离原坐标。
- **修复方案**：
  `MoveTodoDialog::select(index)` 保持 `self.viewport` 不变（仅键盘 `move_selection` 清空 `viewport` 以跟随焦点），保证滚轮浏览后双击同一行稳定命中。

#### [P2-6] `rollover_dismissed` 为全局单布尔并在 `select_scope` 中复位，切工作区后已忽略横幅反复弹出
- **状态**：已修复
- **涉及位置**：
  - `src/app/state/todo.rs:114-115`
  - `src/app/state/todo/scope.rs:186`
  - `src/app/state/todo/schedule.rs:47, 117-128, 171`
- **关键点**：在工作区 A 点 `[x]` 关闭顺延横幅后，切去 `Global` 或工作区 B 再切回 A，已关闭横幅重新出现。
- **错误原因**：
  `TodoPanel` 用单一 `rollover_dismissed: bool` 表达忽略态，且每次 `select_scope` 都重置为 `false`，未能按作用域独立记忆会话内忽略状态。
- **修复方案**：
  将 `rollover_dismissed: bool` 升级为 `dismissed_rollovers: BTreeSet<TodoScope>`（`replace` / `set_today_date` 清空，`clear_scope_all` / `move_all_scope_todos_to_global` 移除对应作用域，`select_scope` 不复位其他作用域记录）。

#### [P2-7] 右栏底边框与顶部 `todo_scope_label` 对手动改名工作区及多条目同 `repo_key` 显示名不一致
- **状态**：已修复
- **涉及位置**：
  - `src/ui/right_panel/mod.rs:246-328`
  - `src/app/update/todo/scope.rs:567-622`
- **关键点**：用户手动重命名非 linked 工作区（如目录 `blog-repo` 改名为 `MyBlog`）时，Todo 顶部分割线与列表显示 `MyBlog`，但底边框显示 `blog-repo`；若同一仓库有 linked worktree 排在主 checkout 之前，短名也会丢掉主 checkout 手动名。
- **错误原因**：
  `right_panel/mod.rs` 的 `todo_open_workspace_identity` 直接取 `Workspace::identity()`（恒用路径末段）而非复用 `workspace_scope_label`；且 `todo_scope_label` / `closed_workspace_label` 仅取 `.find()` 首个匹配项，未优先匹配同 `repo_key` 下的非 linked 主工作区/主历史项。
- **修复方案**：
  在 `todo_scope_label` 与 `build_todo_scope_rows` 中优先匹配非 linked 主条目；在 `right_panel/mod.rs` 中让 `todo_open_workspace_identity` 优先匹配非 linked 主工作区并用 `workspace_scope_label` 对齐 `project` 名，关闭态直接复用 `todo_scope_label`。

#### [P2-8] 紧凑模式（`view.compact`）下若桌面态折叠过右栏，Todo 与 `ScopeList` 可见但鼠标/滚轮/右键全失效
- **状态**：已修复
- **涉及位置**：
  - `src/event/mouse/{press,hover,wheel,drag}.rs`
  - `src/event/overlay.rs:721`
  - `src/ui/right_panel/todo.rs:544`
  - `src/ui/right_panel/todo/scope_list.rs:53`
- **关键点**：桌面态折叠右栏后缩窄进入紧凑全屏模式打开右栏 Todo，画面正常显示但点击、悬停、滚轮、滚动条拖拽和右键菜单均无响应。
- **错误原因**：
  渲染路径按 `!state.prompt_collapsed || view.compact` 决定显示，而上述鼠标/浮层事件守卫仅检查 `!state.prompt_collapsed`，遗漏 `|| view.compact`；`todo::scrollbar` / `scope_list::scrollbar` 同样硬检查 `state.prompt_collapsed`。
- **修复方案**：
  事件层右栏可见性守卫统一采用 `!state.prompt_collapsed || geo.view.compact`；`todo::scrollbar` / `scope_list::scrollbar` 在紧凑全屏或由调用方保证可见时不再误杀（或移除 `prompt_collapsed` 误判改由面板高度/区域决定）。

---

### P3（低优先级）

#### [P3-1] 从 `RightTab::Todo` 切回 `RightTab::Prompt` 未置 `prompt_resize_pending = true`
- **状态**：已修复
- **涉及位置**：`src/app/update/right_panel.rs:10-35`
- **关键点**：在 Todo 页增删或改长绑定待办导致底部 `todo_bar` 高度变化后切回 Prompt 页，编辑器内部视口高度滞后一拍。
- **错误原因**：`select_right_tab` 切回 `RightTab::Prompt` 时未标记 `state.prompt_resize_pending = true`，`event/session.rs` 因窗格矩形未变跳过 `resize_panes`。
- **修复方案**：在 `select_right_tab` 切入 `RightTab::Prompt` 时设置 `state.prompt_resize_pending = true`。

#### [P3-2] `apply_git_refresh` 异步回流后未刷新打开中的 `MoveTodoDialog` 候选列表
- **状态**：已修复
- **涉及位置**：`src/app/update/worktree.rs:174-177`
- **关键点**：打开新 worktree 后若在后台 Git 探测完成前打开 `MoveTodoDialog`，弹窗候选未随 `workspace.git` 与补开的主工作区刷新。
- **错误原因**：`apply_workspace_history` 调用了 `refresh_move_todo_targets`，但 `apply_git_refresh` 仅调用 `sync_todo_scope_with_workspace` 而遗漏 `refresh_move_todo_targets`。
- **修复方案**：在 `apply_git_refresh` 同步 Todo 作用域后补调 `super::todo::refresh_move_todo_targets(state)`。

#### [P3-3] CLI `lx-tui todo rollover --id <ID>` 对已在目标日期的条目虚报移动条数
- **状态**：已修复
- **涉及位置**：`src/cli/todo/exec.rs:542-606`
- **关键点**：对本就在 `--to` 目标日期的待办执行 `rollover --id`，DB 跳过更新（0 条）但 CLI 输出 `count: 1`。
- **错误原因**：`exec.rs` 未过滤 `item.entry_date == target` 且丢弃了 `db.rollover_todos_to_date` 返回的真实迁移数。
- **修复方案**：过滤掉 `item.entry_date == target` 的条目并仅统计/输出实际迁移条目。

#### [P3-4] Web 看板 `query_todos_page` 多工作区同日条目未按 `workspace_key` 聚合排序
- **状态**：已修复
- **涉及位置**：`src/db/todo/query.rs:134`
- **关键点**：多工作区在同日各有聚合组时，Web `Todos` 列表按 `position ASC` 将不同工作区的条目交错穿插，拆散同一聚合组。
- **错误原因**：`ORDER BY t.entry_date DESC, t.position ASC, t.id ASC` 缺少 `t.workspace_key ASC`。
- **修复方案**：改为 `ORDER BY t.entry_date DESC, t.workspace_key ASC, t.position ASC, t.id ASC`。

#### [P3-5] 极矮面板 `scope_list` 搜索框命中漏检 `header_rect`，且 `TodoScopeListState::return_scope` 为死字段
- **状态**：已修复
- **涉及位置**：
  - `src/ui/right_panel/todo/scope_list.rs:64-91`
  - `src/app/state/todo/scope.rs:108`
  - `src/app/update/todo/scope.rs:164, 180, 195`
- **关键点**：`panel.height <= 4` 时 `todo::render` 跳过渲染但 `search_char_at` / `search_drag_char_at` 仍命中隐形搜索框；`return_scope` 只写不读。
- **修复方案**：`search_char_at` 与 `search_drag_char_at` 前置 `super::super::geometry::header_rect(panel)?;`；删除未读取的 `return_scope` 字段及三处死赋值。

---

## 三、文档漂移清单（已同步更新）

以下漂移已同步更新至 `design.md` 与 `task.md`：
1. `task.md` 顶部状态仍停留在「待用户审核确认」，需更新并补齐 3 项补充需求（`yyyy/mm/dd · <ws>` 分割线、Todo 列表态 `Esc` 不失焦、`todo_bar` 水平居中）及本次 Review 修复阶段与实际拆分后的测试文件路径（`v38_todo_workspace.rs`、`db/todo/scope/tests.rs`、`event/tests/todo_scope.rs`、`event/tests/move_todo.rs`、`event/tests/prompt_todo.rs`）。
2. `design.md` 需补充 3 项补充需求设计、修正实际拆分文件清单与行数基线、去除 `return_scope` 死字段描述、同步 `Move all to Global` 行内确认、`MoveTodoDialog` 无方括号按钮与 `Entire group (N)` 标签、`/addTodo` 省略标题与窄屏 Tab 滑移、以及本次 P1–P3 修复后的行为约束。
