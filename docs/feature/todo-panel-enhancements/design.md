# 右侧 Todo 面板体验增强、Web 设置分组重组与 Prompt 底部 Todo 栏交互对齐：详细设计方案

> 特性目录：`docs/feature/todo-panel-enhancements/`
> 配套执行清单：[task.md](./task.md)
> 代码审查记录：[review.md](./review.md)
> 分支 / 工作区：`feat/todo-panel-enhancements`（`.worktrees/todo-panel-enhancements`，基于 `dev` `042a27ae`；已合入 `dev` merge commit `f821fc2b`，工作树与分支已移除）
> 状态：**已合入 `dev`（merge commit `f821fc2b`）；核心功能、补充打磨及 Review P1–P3 全部 26 项整改与回归验证均已完成**
> 日期：2026-11-22
> 规范依据：`AGENTS.md`、`docs/standards/project-directory-structure.md`、`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`、`docs/standards/html-assets.md`

---

## 1. 背景与目标

围绕右侧 Todo 面板、Web Settings 导航以及 Prompt 底部绑定 Todo 栏，补齐 5 项核心能力并完成交互一致性对齐：

1. **Todo 类型前缀与 `@Types` 命令面板（含独立配置与热重载）**：行首输入 `@` 唤起对齐 Prompt 风格的 `@Types` 命令面板，支持 6 个只读内置类型 + 用户自定义类型（10 色安全预设调色板），以零迁移的 `<type>: ` 纯文本前缀存储并在 Todo 列表、行内编辑与 Prompt 底部 Todo 栏动态着色。
2. **Web Settings 左侧导航重组（`Right Panel` 可折叠分组）**：左侧菜单新增可折叠分组 `Right Panel`，展开包含 `Prompt`（承接原 `Commands`）与 `Todo`（承接原 `General` 下的 `Todo Types`）；同时重命名顶栏 Todo 看板视图容器为 `#view-todo-page` 消除 ID 冲突。
3. **Todo 显式排序规则升级**：`sort_by_priority`、`/addTodo` 候选与 Web 首页待办按 `InProgress (0) → Todo (1) → Done (2)` 优先，再按聚合组最高优先级（`P0..P3`）与原位置稳定排序；勾选状态或拖拽不触发自动重排。
4. **绑定 Todo 琥珀色 `[ ]` 标识与右键 `Open prompt` / `Unbind prompt`**：跨工作区维护绑定快照索引；已绑定条目/聚合组锚点 `[ ]` 渲染为琥珀色（`Color::Indexed(214)`），右键菜单新增 `Open prompt`（优先当前工作区 / 最新 `updated_at`）与带行内确认（`Confirm unbind`）的 `Unbind prompt`（跨工作区全量解绑）。
5. **Todo 新建快捷键精简与延迟聚合组**：统一保留 `Shift+Enter`（新建独立项，在聚合组成员上触发时落于整组之后）与 `Ctrl+Enter`（新建同组项，独立项触发时延迟至非空提交才创建 `group_id`），屏蔽 `Shift+Ctrl/Cmd+Enter` / `Cmd+Enter`。
6. **Prompt 底部绑定 Todo 栏按钮与 `lx` 对齐复制交互**：右上角分割线按钮调整为 `[↗]─[▼]` / `[↗]─[▲]`（1 列横线间隔、无悬停底色、保留 tooltip、`Missing` 或窄宽先省略 `[↗]`）；正文取消点击跳转与悬停，完整对齐 `lx` 消息列表选区复制逻辑（单字拖选、双击选词 + 按词拖拽、三击逻辑行 + 按行拖拽、拖拽中滚轮与边缘自动滚动、松开保留高亮不自动复制、`Ctrl/Cmd+C` 复制并弹右侧面板 Toast、`Esc`/外部点击清除、右键抑制编辑器菜单）。

---

## 2. 核心设计决策

| # | 维度 | 最终设计方案 |
| --- | --- | --- |
| D1 | Todo 类型存储与着色 | 不新增数据库列（零 Schema 迁移），直接使用 `TodoRecord.text` 开头 `<type>: ` 前缀。6 个只读内置类型（`add`/`bug`/`fix`/`refactor`/`docs`/`chore`）与自定义类型共存于 `config/todo.json`（上限 50 项、名称纯 ASCII 小写 ≤ 24 字符、10 色预设调色板）。在 Todo 列表、行内编辑与 Prompt 底部 Todo 栏统一着色（`Done` 叠加 `DIM \| CROSSED_OUT`，跨软折行连续着色，不对记录内 `\n` 次行二次匹配）。 |
| D2 | `@Types` 命令面板交互 | 仅在 Todo 行内编辑首 token 键入 `@` 触发，采纳时仅替换 `0..cursor`（及至多 1 个紧邻空格）并受 `MAX_TODO_TEXT_CHARS (500)` 上限保护，保留光标后正文。视觉、半高上限、底部提示 `COMMAND_PANEL_FOOTER`、滚动条、键盘（`↑/↓/Enter/Tab/Esc`）与鼠标（悬停/滚轮/左键采纳/右键吞噬）对齐 Prompt 命令面板；鼠标点击或拖选移动光标同步刷新 `sync_type_panel()`。 |
| D3 | 配置热重载与 Web Settings | 后端提供 `GET / PUT /api/todo/types`，通过 `config_write_lock` 原子写盘并发送 `SettingsEvent::TodoTypesUpdated`，主循环调用 `disk_config.mark_synced(state)` 避免二次重载；外部改盘由 `DiskConfigWatcher::reload_todo` 增量同步。Web 侧 `Right Panel` 分组收纳 `Prompt`（兼容 `?tab=commands` 重定向）与 `Todo`（按需懒加载 + 错误内联展示 + Glass 主题隐藏子项胶囊防丢失）。 |
| D4 | 显式排序口径 | `TodoStatus::sort_rank()` 定义 `InProgress = 0`、`Todo = 1`、`Done = 2`。`TodoPanel::sort_by_priority`、`TodoPanel::bind_candidates_for_scope` 与 `Database::query_todo_home` 统一采用 `(status_rank, group_min_priority, original_order)`，保持聚合组连续不拆分。 |
| D5 | 跨工作区绑定索引与 `Open/Unbind prompt` | `AppState::todo.saved_prompt_bindings` 缓存全库 `PromptTodoBindingEntry`（`workspace_path` 加载时一次性 canonical 化），叠加已打开工作区内存树与临时页。删除工作区历史、删除文件夹/Prompt/Page 均同步驱逐索引。`Open prompt` 支持同页短路（保留撤销栈/光标）并清理 Recent 抽屉、命令面板与旧选区；`Unbind prompt` 经 `Confirm unbind` 跨工作区清内存与 DB。 |
| D6 | Todo 快捷键与延迟聚合组 | `input::todo_key` 对 `Enter` 仅精确匹配裸 `Enter`、`Shift+Enter`（`SHIFT`）、`Ctrl+Enter`（`CONTROL`），其余修饰组合返回 `None` 吞掉。独立项按 `Ctrl+Enter` 进入 `TodoEditTarget::AfterGrouped` 并记录 `pending_group_anchor` 渲染幽灵预览行，放弃或空提交零副作用；偶数已绑定组插入幽灵行落为状态锚点时继承组绑定琥珀色 `[ ]`。 |
| D7 | Prompt 底部 Todo 栏按钮与选区复制 | 按钮固定为 `[↗]─[▼]` / `[↗]─[▲]`，由 `todo_bar::divider_buttons` 作为唯一几何真源，独立计算 `[↗]` 宽度，Tooltip 为全小写 `jump to todo` / `collapse todo` / `expand todo`。选区模型 `TodoBarSelection` 对齐 `Selection`（`origin` + `SelectionUnit::{Character, Word, Line}` + `dragging`），复用 `next_click_count`、`char_class` 与 `DragScrollSurface::PromptTodoSelection` 边缘自动滚动；`cell_slice` 正确挂靠零宽组合字符，`selection_text` 过滤行尾留白起拖产生的孤立前导/尾随 `\n`；`recent` 抽屉同屏展开时仍允许 `Ctrl/Cmd+C` 复制 Todo 栏选区。 |

---

## 3. 模块归属与边界

严格遵循 `app/`（纯状态与更新）→ `db/`（唯一 SQLite 访问）→ `event/`（IO 与编排）→ `ui/`（纯只读渲染）单向边界：

```text
src/
  config/
    todo.rs                           Todo 内置/自定义类型、10 色安全调色板、config/todo.json 原子读写与前缀匹配
  db/
    todo.rs                           TodoStatus::sort_rank()
    todo/query.rs                     query_todo_home 按 InProgress -> Todo -> Done 排序
    prompt_todo.rs                    list_all_prompt_todo_bindings（含 workspace_path 规范化）与全库解绑
    service.rs                        DeleteFolder / DeletePrompt / DeletePage / UnbindAllPromptTodoPages 索引同步
    service/workspace.rs              DeleteWorkspaceHistory 级联刷新 saved_prompt_bindings
  app/
    prompt/
      geometry.rs                     BoundTodoRow 携带条目首行前缀跨软折行元数据
      todo_selection.rs               TodoBarSelection（Character/Word/Line、dragging、zero-width cell_slice、selection_text）
    state/
      interaction.rs                  DragScrollSurface::PromptTodoSelection
      todo.rs                         TodoEditTarget / TodoEdit（adopt_type 500 字符上限）/ 类型配置
      todo/type_panel.rs              TodoTypePanelState（查询、高亮、滚动、dismissed）
      todo/group.rs                   sort_by_priority（InProgress -> Todo -> Done）
      todo/binding.rs                 bind_candidates_for_scope 排序对齐
      todo/prompt_binding.rs          跨工作区绑定索引、早退 is_todo_record_bound 与 Open prompt 目标解析
    update/
      prompt/{items,pages_view,todo_bind}.rs  同页短路、Recent/选区清理、begin_prompt_todo_selection_range
      selection/mod.rs                全局单选区与拖拽/自动滚动收束
      todo.rs / todo/{key,prompt}.rs  Shift+Enter / Ctrl+Enter、@Types 键盘、Open/Unbind prompt、apply_todo_list 清理
      workspace.rs                    close_workspace 同步清理 pending_todo_prompt_open
  input/
    mod.rs                            TodoKey::{Enter, ShiftEnter, CtrlEnter} 精确修饰匹配
  event/
    config_reload/mod.rs              config/todo.json 热重载与自写盘去重
    input.rs                          Routed::Copy（含 recent 抽屉同屏场景）
    overlay.rs                        @Types 面板与 Prompt Todo 栏右键菜单抑制
    mouse/{press,drag,wheel,hover,autoscroll}.rs  多击选区、浮层/绑定守卫、边缘自动滚动、横滚防护、sync_type_panel
    tests/prompt_todo/                按场景拆分为 mod.rs / buttons.rs / selection.rs / multi_click.rs / chooser.rs
  settings/
    service/todo_types.rs             GET/PUT /api/todo/types + SettingsEvent::TodoTypesUpdated
  ui/
    right_panel/todo/{item,type_panel}.rs     琥珀色 [ ]（含幽灵锚点与字符安全拆分）、跨折行前缀着色、@Types 面板
    right_panel/prompt/{todo_bar,frame}.rs    [↗]─[▼]/[▲] 唯一几何、跨折行前缀着色、选区命中与渲染
    style/todo.rs / text/{todo,workspace}.rs  琥珀色样式与全英文小写 Tooltip/菜单文案
assets/
  web.html / web.js / settings.js / settings.css / settings_todo_types.js / theme.css / todo.js / todo_charts.js
```

---

## 4. 验证策略

- **格式与静态检查**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`，所有生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、生产代码零 `unwrap()`/`expect()`。
- **自动化测试**：覆盖 `config::todo`、`db::prompt_todo`、`db::todo::query`、`db::service`、`app::prompt::todo_selection`、`app::state::todo`、`app::update::todo`、`input::tests`、`event::config_reload`、`event::mouse`、`event::tests::prompt_todo`、`settings::service`、`ui::right_panel::todo`、`ui::right_panel::prompt::todo_bar`、`ui::tooltip` 及集成测试 `tests/web_assets.rs`。
- **人工交互确认**：由用户在 `.worktrees/todo-panel-enhancements` 运行 `cargo run` 实测 TUI 与 Web 设置页交互后决定合并。
