# Todo 进行中配色、缩进对齐与 Prompt 绑定 Todo 圆点列表格式设计

> - **状态**：已实施 & Review 修订中
> - **归属目录**：`docs/feature/todo-inprogress-style-indent-and-prompt-bullet/`
> - **关联文档**：`docs/feature/todo-inprogress-style-indent-and-prompt-bullet/task.md`、`docs/feature/todo-inprogress-style-indent-and-prompt-bullet/review.md`
> - **涉及模块**：
>   - `src/ui/style/todo.rs`
>   - `src/ui/right_panel/todo.rs`
>   - `src/ui/right_panel/todo/item.rs`
>   - `src/ui/right_panel/prompt/panels/slash.rs`
>   - `src/app/prompt/geometry.rs`
>   - `src/ui/right_panel/prompt/todo_bar.rs`
>   - `docs/standards/tui-design-requirements.md`
> - **遵循规范**：`docs/standards/code-writing-standards.md`、`docs/standards/tui-design-requirements.md`

---

## 1. 背景、代码事实与目标

当前右侧 Todo 面板、`/addTodo` 选择器与 Prompt 底部固定 Todo 栏在视觉层级和排版上存在三处体验问题：

1. **进行中（`InProgress`）整行发黄导致视觉噪音过大**：
   - `TodoStatus::InProgress` 时不仅 `[~]` 状态框为黄色，整行正文以及聚合组树形连接符（`├─ / └─ / │`）全部染成 `Color::Yellow`，与 `<type>:` 彩色前缀叠加后层次混乱、阅读疲劳。
2. **Todo 单条多行续行落在 `P(n)` 下方，与首行正文错位**：
   - 单条 Todo 首行正文从 `list.x + 9`（`❯ [ ] P1 ` 后）开始，而第 2/3 行续行却从 `list.x + 6`（对齐 `P1`）开始，与首行正文不齐，也与聚合组（续行统一从 `list.x + 9` 开始）不一致。`/addTodo` 选择器的单条第 2 行存在同样问题（4 空格对齐 `P(n)`，而非 7 空格对齐 `P(n)` 后正文）。
3. **Prompt 底部绑定 Todo 栏使用 `├─ / └─ / │` 树形连线过于冗余**：
   - Prompt 底部 Todo 栏已在分割线中展示 `├todo · [ ] · P1───[▼]┤` 摘要，正文中再画 `├─ / └─ / │` 树形连线会占用 3 列宽度且首条无前缀、子项有前缀导致视觉割裂，单条与聚合组格式也不统一。

---

## 2. 已确认的架构与交互决策（Grill Me 结论）

| 决策项 | 确认结论 | 影响范围 |
| --- | --- | --- |
| **进行中颜色边界** | 仅状态框 `[~]` 保持黄色（已绑定方括号仍为 Amber、`~` 为黄色）；正文与聚合组树形连接符（`├─ / └─ / │`）均改为默认正文色 `style::text()`；`Done` 仍保持灰色 `style::todo_status_done()`；三处统一覆盖（Todo 列表、Prompt 底部 Todo 栏、`/addTodo` 选择器） | `style/todo.rs`、`todo/item.rs`、`prompt/todo_bar.rs`、`prompt/panels/slash.rs` |
| **Todo 续行缩进** | Todo 列表单条续行（含行内编辑）由 `list.x + 6` 调整到 `list.x + 9`（`P(n)` 后面，对齐首行正文），与聚合组完全统一；`/addTodo` 选择器单条第 2 行同步由 4 空格改为 7 空格（对齐 `"[ ] P1 "` 之后） | `todo.rs`、`todo/item.rs`、`prompt/panels/slash.rs` |
| **Prompt 绑定 Todo 格式范围** | 单条与聚合组**全部统一**使用圆点列表格式：首行 `"• "`（2 列）、续行 `"  "`（2 空格，2 列），不再使用 `├─ / └─ / │` 树形缩进 | `app/prompt/geometry.rs`、`prompt/todo_bar.rs` |
| **Prompt 绑定 Todo 对齐与圆点样式** | 保留 `todo_block_start_x` 整块水平居中、块内左对齐；`"• "` 跟随正文默认色（`Todo`/`InProgress` 为 `style::text()`，`Done` 为 `style::todo_status_done()`），且排除在拖选与复制之外 | `app/prompt/geometry.rs`、`prompt/todo_bar.rs` |

---

## 3. 视觉效果对比（Before -> After）

### 3.1 右侧 Todo 列表面板（单条折行 + 进行中配色）

Before:
```text
❯ [~] P1 refactor: 1111111111111   (整行黄色，续行对齐 P1 列 6)
      11111111
```

After:
```text
❯ [~] P1 refactor: 1111111111111   (仅 [~] 黄色，正文默认色，续行对齐列 9)
         11111111
```

### 3.2 `/addTodo` 选择器（单条第 2 行 + 进行中配色）

Before:
```text
[~] P1 refactor: 111111111111111   (正文黄色，第 2 行 4 空格对齐 P1)
    11111111
```

After:
```text
[~] P1 refactor: 111111111111111   (仅 [~] 黄色，正文默认色，第 2 行 7 空格对齐 P1 后)
       11111111
```

### 3.3 Prompt 底部绑定 Todo 栏（单条 & 聚合组统一圆点格式）

Before:
```text
├todo · [~] · P1─────────[✕]─[↗]─[▼]┤
  refactor: 1111111111111111
  │  11111111
  └─ add: 22222222222222222233
```

After:
```text
├todo · [~] · P1─────────[✕]─[↗]─[▼]┤
  • refactor: 1111111111111111
    11111111
  • add: 22222222222222222233
```

---

## 4. 详细模块设计与关键代码

### 4.1 共享语义样式层：`src/ui/style/todo.rs`
- `todo_status_active()` 语义收窄为进行中 `[~]` 状态框黄色高亮。
- `todo_group_connector(status)`：`Todo | InProgress => todo_status_open()`，`Done => todo_status_done()`。

### 4.2 右侧 Todo 列表面板：`src/ui/right_panel/todo.rs` & `src/ui/right_panel/todo/item.rs`
- 移除未再使用的 `GROUP_BRANCH_WIDTH`，并彻底删除冗余包装 `row_cont_x_for` / `row_line_x_for` / `cont_width_for` 及调用方（`viewport_metrics`、`layout_visible_items`、`edit_input_char_at`、`edit_input_drag_char_at`、`render_rows`、`render_wrapped_text`、`render_edit_item`）无用的 `grouped` 参数传递，全部统一使用 `row_text_x(list)`（`list.x + 9`）与 `text_width(list)`。
- `item::text_style(status)`：`Todo | InProgress => style::text()`，`Done => style::todo_status_done()`；`status_style(InProgress)` 保持黄色（已绑定方括号仍为 Amber）。

### 4.3 `/addTodo` 选择器：`src/ui/right_panel/prompt/panels/slash.rs`
- `TODO_CHOOSER_SINGLE_CONT = "       "`（7 空格，对齐 `"[ ] P(n) "` 后正文）。
- `SlashInsertion::TodoBind` 中 `text_style` 在 `InProgress` 时改为 `style::text()`，`prefix_style` 随 `todo_group_connector` 保持默认色。

### 4.4 Prompt 底部绑定 Todo 栏：`src/app/prompt/geometry.rs` & `src/ui/right_panel/prompt/todo_bar.rs`
- 移除 `PROMPT_TODO_GROUP_BRANCH_WIDTH`、`group_branch_glyph` 与死字段 `BoundTodoRow::Item::grouped`。
- 新增 `PROMPT_TODO_BULLET_WIDTH = 2`、`PROMPT_TODO_BULLET_FIRST = "• "`、`PROMPT_TODO_BULLET_CONT = "  "`；`BoundTodoRow::Item` 持 `prefix: &'static str`，`text_offset()` 恒返回 `2`。
- `todo_bar::render` 使用 `text_style(*status)` 绘制 `"• "`（`Done` 压暗），保留 `todo_block_start_x` 整块水平居中，分割线 `[~]` 保持黄色。
- **Review P1-1 加固**：`todo_bar::text_pos` 在 `text_x >= paint.right()`（即 `paint_area.width <= 2` 无正文可见列）时直接返回 `None`，避免点击 `"•"` / `"• "` 区域在不可见正文上启动选区。

### 4.5 规范文档同步：`docs/standards/tui-design-requirements.md`
- 同步更新右侧 Todo 面板、`/addTodo` 与 Prompt 底部固定 Todo 栏规范条目。

---

## 5. 测试矩阵

| 测试文件 | 覆盖点 |
| --- | --- |
| `src/ui/right_panel/todo/tests.rs` | 单条 9 列续行缩进、3 行截断、行内编辑光标/点击/拖选、未绑定 `InProgress` 配色 |
| `src/ui/right_panel/todo/tests/binding.rs` | 已绑定 `InProgress` 条目 Amber 方括号 + 黄色 `~` + 默认正文色 |
| `src/ui/right_panel/todo/tests/type_prefix.rs` | `InProgress` 下 `<type>:` 前缀染色且后续正文保持默认色 |
| `src/ui/right_panel/todo/tests/grouping.rs` | 聚合组统一 `text_width` 与 `InProgress` 拖拽源行置灰 |
| `src/ui/right_panel/prompt/panels/tests.rs` | `/addTodo` 单条 7 空格续行、单条及聚合组 `InProgress` 配色 |
| `src/app/prompt/geometry/tests.rs` | 单条与聚合组统一 `"• "`/`"  "`、`text_offset() == 2`、跨折行 `prefix_offset` |
| `src/app/prompt/todo_selection/tests.rs` | 圆点列表布局下选区与复制拼接 |
| `src/ui/right_panel/prompt/todo_bar/tests/{mod.rs,selection.rs,type_prefix.rs}` | 单条与聚合组居中、单条/聚合组 `InProgress` 默认色与分割线黄色、宽字符裁剪、`width <= 2` 命中返回 `None` |
| `src/event/tests/prompt_todo/{multi_click.rs,selection.rs}` | 双击/三击/跨行拖选跳过 `"• "` 前缀 |

---

## 6. 验收与验证命令

- `cargo fmt --check`
- `rtk cargo clippy --all-targets -- -D warnings`
- `rtk cargo test --lib app::prompt::geometry`
- `rtk cargo test --lib app::prompt::todo_selection`
- `rtk cargo test --lib ui::right_panel::todo`
- `rtk cargo test --lib ui::right_panel::prompt`
- `rtk cargo test --lib event::tests::prompt_todo`
