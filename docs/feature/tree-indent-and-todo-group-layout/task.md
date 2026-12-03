# 任务执行清单：`@` 命令面板、左侧 `Agents` 树形缩进与右侧 `Todo` 合并布局统一调整

> 状态：**已完成实现、Review 并合并至 `dev`**
> 关联设计文档：[design.md](design.md)
> 纪律：生产单文件严格 ≤ 1000 行；生产代码禁止 `unwrap()` / `expect()`；TUI 用户可见文案保持全英文；严禁修改 `text::agent::TREE_BRANCH`/`TREE_LEAF` 影响 `lx` 工具卡片。

---

## Phase 1：需求一 —— `@` 命令面板树形缩进与全 Tab `└─ ` 统一

### 1.1 `CommandItem::Stacked` 对齐首行名称
- [x] 修改 `src/ui/widgets/command_panel/items.rs`：
  - 新增 `pub(super) fn stacked_detail_indent(icon: Option<&str>) -> usize`（有图标返回 `icon.width() + 1`，无图标返回 `0`）；
  - `render_item` 的 `CommandItem::Stacked` 分支将第 2 行缩进由 `lead + marker` 改为 `lead + marker + stacked_detail_indent(*icon)`，使有边框（Prompt / Docs）与无边框（lx）下 `└─` 均与首行名称左缘同列。
- [x] 修改 `src/ui/widgets/command_panel.rs`：
  - `panel_width` 计算 `detail` 最大宽度时，为非空 `Stacked.detail` 计入 `items::stacked_detail_indent(*icon)`，确保自适应面板右边框不裁切明细。

### 1.2 `src/ui/mention.rs` 全 Tab 非空明细统一加 `└─ `
- [x] 修改 `src/ui/mention.rs`：
  - 将 `MENTION_DETAIL_MARGIN` 从 `5` 更新为 `7`；
  - 抽取 `format_tree_path_detail(path, detail_width)` 与 `format_tree_text_detail(body, detail_width)`；
  - `file_row`（非空父目录）与 `folder_row` 改调 `format_tree_path_detail`；
  - `skill_row`、`mcp_row`、`subagent_row`、`external_agent_row` 全部改调 `format_tree_text_detail` 统一前置 `└─ ` 并按扣前缀后的列宽截断（`external_agent_row` 首行 `label` 保持不扣额外明细缩进）。

### 1.3 Phase 1 单元测试
- [x] 更新/补充 `src/ui/widgets/command_panel/tests.rs`（验证有边框/无边框 `Stacked` 带图标对齐名称、无图标不额外缩进与 `panel_width`）。
- [x] 更新/补充 `src/ui/right_panel/prompt/tests.rs`、`src/ui/right_panel/prompt/panels/tests.rs`、`src/ui/main_content/lx/tests/mention_and_slash.rs`、`slash_panels.rs`、`hybrid_mention.rs`（验证全部 `@` Tab 均带 `└─ ` 且与首行名称左缘同列）。

---

## Phase 2：需求二 —— 左侧栏 `Agents` 条目树形缩进调整

### 2.1 侧栏 `Agents` 专用 4 格前缀常量与渲染更新
- [x] 修改 `src/ui/text/workspace.rs`（并在 `src/ui/text.rs` 确认重导出可见）：
  - 新增 `pub const AGENT_TREE_BRANCH: &str = "    ├─ ";` 与 `pub const AGENT_TREE_LEAF: &str = "    └─ ";`；
  - 确认不修改 `text::agent::TREE_BRANCH` / `TREE_LEAF`。
- [x] 修改 `src/ui/left_panel/agents.rs`：
  - `agent_list_items` 第 2 行标题前缀改为 `text::AGENT_TREE_BRANCH` / `text::AGENT_TREE_LEAF`；
  - 第 3 行 `wt:` 前缀改为 `text::AGENT_TREE_LEAF`；
  - 核查 `[⇄]` 同步图标右对齐、超宽截断与 hover 整块铺底逻辑。

### 2.2 Phase 2 单元测试
- [x] 更新/补充 `src/ui/left_panel/tests/mod.rs`、`agent_worktrees.rs`、`agents_lifecycle.rs`、`pair_sync.rs`：
  - 断言 `└─` / `├─` 列坐标与首行 Agent 名称首字符严格一致（4 格缩进）；
  - 验证 2 行态、3 行 `wt:` 态、窄侧栏截断、`[⇄]` 命中列与 hover 前景色保持。

---

## Phase 3：需求三（A）—— 右侧 `Todo` 面板主列表合并布局重构

### 3.1 角色语义、列几何与点击命中重构
- [x] 修改 `src/ui/right_panel/todo/item.rs`：
  - `DisplayGroupRole::is_status_anchor()` 改为 `offset == 0`（单条恒真，合并组仅首条承载 `[ ]`）；
  - 新增 `DisplayGroupRole::is_group_child(self) -> bool`（`offset > 0`）；
  - 重写 `group_connector_glyph(offset, count, line_offset) -> Option<&'static str>`：首条首行返回 `None`，首条与非末条续行返回 `Some("│  ")`，末条续行返回 `Some("   ")`，非末子项首行返回 `Some("├─ ")`，末子项首行返回 `Some("└─ ")`；
  - `RowView` 增加 `has_badge: bool`（幽灵行 `false`，所有真实成员 `true`）；`row_view` 直接取 `record.priority` 而非组级最高优先级，移除死代码 `group_priority`；
  - `render_item`、`render_wrapped_text`、`render_edit_item` 改为基于 `(row.role, row.has_badge)` 绘制每条独立 `P(n)`、树形连接符及折行续行。
- [x] 修改 `src/ui/right_panel/todo.rs`：
  - 新增 `item_has_priority_badge`、`row_priority_x_for`；
  - 将 `row_branch_x` 调整到 `list.x + 6`（与单条/组首 `P(n)` 同列）；
  - 更新 `row_text_x_for`、`row_cont_x_for`、`row_line_x_for`、`text_width_for`、`cont_width_for` 接收 `(role, has_badge)`：
    - 单条首行 `9` / 续行 `6`；
    - 合并组首条首行 `9` / 续行 `9`；
    - 合并组子项（带 `P(n)`）首行 `12` / 续行 `9`；
    - 合并组新建幽灵子项（无 `P(n)`）首行 `9` / 续行 `9`；
  - 更新 `status_at`（锚定首条）、`priority_at`（任意真实成员首行独立命中其自身 `row_priority_x_for`）、`viewport_metrics`、`layout_visible_items`、`edit_input_char_at`、`edit_input_drag_char_at`。

### 3.2 Phase 3 单元测试
- [x] 更新/补充 `src/ui/right_panel/todo/tests/grouping.rs`：
  - 2 条与 3 条合并组首条 `[ ] P0 ...`、子项 `    ├─ P1 ...` / `    └─ P2 ...`；
  - 组内各成员独立优先级显示与 `priority_at` 命中（首条列 6..8、子项列 9..11）；
  - 状态框仅首条可点击；
  - 多行折行与编辑态竖线 `│  `、续行对齐列及编辑区点击/拖拽字符索引换算。
- [x] 更新/补充 `src/ui/right_panel/todo/tests/deferred_group.rs` 与 `src/app/update/todo/tests/grouping.rs`：
  - 延迟聚合幽灵子项显示 `    └─ new todo`（无死 `P(n)`），原首条位置不动；
  - 组内非首条独立 `click_todo_priority` 仅切换自身优先级。

---

## Phase 4：需求三（B）—— Prompt 编辑区底部 Todo 栏合并布局重构

### 4.1 布局几何与折行升级
- [x] 修改 `src/app/prompt/geometry.rs`：
  - 新增常量 `PROMPT_TODO_PRIORITY_WIDTH = 3`；
  - `BoundTodoRow::Item` 新增 `priority: Option<TodoPriority>`，并实现 `BoundTodoRow::text_offset(&self) -> u16`；
  - 新增 `wrap_todo_lines_indented(text, first_w, cont_w, max_rows)`；
  - 重写 `bound_todo_layout` 的 `ResolvedTodoBinding::Group` 分支：
    - 首条首行 `branch = ""`、`priority = Some(record.priority)`，续行 `branch = "│  "`、`priority = None`；
    - 子项首行 `branch = "├─ "` / `"└─ "`、`priority = Some(record.priority)`，续行 `branch = "│  "` / `"   "`、`priority = None`；
    - 精确按 `first_w` / `cont_w` 折行，单条分支行为保持不变。

### 4.2 底栏渲染与拖选隔离
- [x] 修改 `src/ui/right_panel/prompt/todo_bar.rs`：
  - `todo_block_start_x` 改用 `row.text_offset() + text.width()` 计算整块最大宽度；
  - `render` 在绘制 `branch` 后、正文前，为 `priority: Some(prio)` 逐格绘制 `P(n)` 徽标（复用 `style::todo_priority_badge` 并在非 Done 时 `cell.reset()`），正文起点改用 `block_x + visual.text_offset()`；
  - `text_pos` 与 `unit_range_at` 统一使用 `row.text_offset()`，确保鼠标拖选与复制严格跳过树形符与 `P(n)` 徽标。

### 4.3 Phase 4 单元测试
- [x] 更新/补充 `src/app/prompt/geometry/tests.rs`（验证合并组首条无 `┌─` + `priority` + 子项 `├─`/`└─` + 折行 `│  `/`   ` + `text_offset`）。
- [x] 更新/补充 `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`、`selection.rs`、`type_prefix.rs`（验证分割线保留 `todo · [ ] · P0`、合并组居中与各成员独立 `P(n)` 徽标、`<type>:` 着色、以及拖选/复制排除 `P(n)` 与树形符）。

---

## Phase 5：需求三（C）—— Prompt `/addTodo` 展开列表（`TodoChooser`）重构

### 5.1 候选数据扩展与 `CommandItem::TreeRow` 升级
- [x] 修改 `src/app/state/todo/binding.rs`：新增 `TodoBindCandidate::member_entries(&self) -> Vec<(TodoPriority, String)>`。
- [x] 修改 `src/app/markdown/slash.rs`（严控总行数 ≤ 1000）：新增 `TodoChooserMember` 并在 `TodoChooserEntry` 中携带 `members: Vec<TodoChooserMember>`。
- [x] 修改 `src/app/update/prompt/todo_bind.rs`：`build_todo_chooser_items_for_tab` 填充 `members`。
- [x] 修改 `src/ui/widgets/command_panel.rs` & `src/ui/widgets/command_panel/items.rs`：
  - 新增 `TreeSubLine<'a>` 并升级 `CommandItem::TreeRow` 为首行 `[ ] P(n) line1 [tag]` + 可选 `sub1` / `sub2`；
  - 更新 `item_height`、`tree_row_width` 与 `render_item(TreeRow)`（含窄屏绑定标签退避与橙色已绑定方括号保留）。

### 5.2 `slash.rs` 候选行组装
- [x] 修改 `src/ui/right_panel/prompt/panels/slash.rs`：
  - 替换原 `TODO_CHOOSER_BULLET` 逻辑，新增 `TODO_CHOOSER_CHILD_MIDDLE = "    ├─ "`、`TODO_CHOOSER_CHILD_LAST = "    └─ "`、`TODO_CHOOSER_SINGLE_CONT = "    "`；
  - 单条 Todo 映射为 1–2 行（首行 `[ ] P1 text [tag]`，续行 `"    "` 对齐 `P1`）；
  - 合并组映射为最多 3 行（首行 `[ ] P0 m1 [tag]`，次行 `    ├─ P1 m2` 或 `    └─ P1 m2`，三行 `    └─ P2 m3` + 超出 3 项时 ` (+N)`）。

### 5.3 Phase 5 单元测试
- [x] 更新/补充 `src/ui/widgets/command_panel/tests/tree_row.rs` 与 `src/ui/widgets/command_panel/tests.rs`（覆盖新 `TreeRow` 1–3 行布局、每行独立徽标、右对齐绑定标签与窄屏退避）。
- [x] 更新/补充 `src/ui/right_panel/prompt/panels/tests.rs` 与 `src/event/tests/prompt_todo/chooser.rs`（覆盖单条、2/3/5 条合并组独立优先级、`(+N)` 计数与卡片点击命中）。

---

## Phase 6：规范文档同步与全量验证

- [x] 检查所有修改过的生产文件行数均严格 ≤ 1000 行，无 `unwrap()` / `expect()`，无新增中文 TUI 界面文案。
- [x] 按需同步更新 `docs/standards/tui-design-requirements.md` 中涉及 `@` 面板、左侧 `Agents` 与右侧 `Todo` 合并布局的描述。
- [x] 执行精确测试与全量门禁校验：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
## Phase 7：补充需求调整 —— 合并组子项去除 `P(n)` 统一收敛

- [x] Todo 面板主列表（`src/ui/right_panel/todo.rs`、`todo/item.rs`）：仅首条显示并点击命中组级最高优先级 `P(n)`（恢复 `group_priority`），子项不展示 `P(n)`，单条与合并组所有首行/合并组续行正文统一对齐 `list.x + 9`。
- [x] Prompt 底部 Todo 栏（`src/app/prompt/geometry.rs`、`src/ui/right_panel/prompt/todo_bar.rs`）：分割线保留 `todo · [ ] · P1`，展开正文区去除重复 `P(n)` 改为纯树形（首条无 `┌─ `、子项 `├─ `/`└─ `、续行 `│  `/`   `）。
- [x] Prompt `/addTodo` 列表（`src/ui/widgets/command_panel*`、`src/ui/right_panel/prompt/panels/slash.rs`、`panels.rs`、`mod.rs`、`frame.rs`）：首行使用组级最高优先级 `entry.priority`，子项去除 `P(n)`（精简 `TreeSubLine` / `SlashRowSubLine`）；同步支持单条（含跨 2 行软折行续行）与合并组各成员行首 `<type>:`（如 `add:`、`bug:` 及自定义类型）字体颜色高亮。
- [x] 同步更新三处单元测试及 `docs/standards/tui-design-requirements.md`、`design.md`、`task.md`，验证 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与受影响模块全量测试通过，并完成合并至 `dev` 与工作区清理。

