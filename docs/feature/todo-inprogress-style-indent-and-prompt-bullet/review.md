# 代码审查报告（Review）：Todo 进行中配色、P(n) 后缩进对齐与 Prompt 圆点列表格式

> - **状态**：已全部修复、验证通过并合并至 `dev`
> - **审查范围**：`dev..HEAD`（分支 `feat/todo-inprogress-style-indent-and-prompt-bullet`，工作区 `.worktrees/todo-inprogress-style-indent-and-prompt-bullet`）
> - **审查方式**：3 路并行只读 `explorer`（Todo 列表与样式、Prompt Todo 栏与 `/addTodo`、文档与规范一致性）交叉核验
> - **关联文档**：`design.md`、`task.md`

---

## 审查结论总览

| 优先级 | 数量 | 摘要 |
| --- | --- | --- |
| **P0** | 0 | 无崩溃、无数据损坏、无核心功能违背需求 |
| **P1** | 1 | Prompt 底部 Todo 栏在极窄宽度（`paint_area.width <= 2`）下 `text_pos` 仍命中不可见正文并返回 `Some(col = 0)` |
| **P2** | 3 | Todo 几何包装函数残留冗余 `grouped` 参数；`BoundTodoRow::Item::grouped` 死字段；多处旧 9/6 缩进与 `├─/└─/│` 树形连线过时注释 |
| **P3** | 2 | 边界配色与极窄命中测试覆盖缺口；feature 文档未入 worktree 分支且测试清单有出入 |

---

## P0（阻断性缺陷）

无。

---

## P1（交互/边界缺陷）

### P1-1：Prompt 底部 Todo 栏极窄宽度（`paint_area.width <= 2`）下 `text_pos` 命中不可见正文

- **关键位置**：
  - `src/ui/right_panel/prompt/todo_bar.rs:258-277`（`text_pos`）
  - `src/ui/right_panel/prompt/todo_bar.rs:307-321`（`text_cell_at` / `text_cell_at_clamped`）
  - `src/app/prompt/geometry.rs:86-91, 104-107`（`text_offset()` / `text_w`）
- **错误原因**：
  1. 统一改为圆点列表后，`BoundTodoRow::text_offset()` 恒为 `PROMPT_TODO_BULLET_WIDTH`（`2`），而 `bound_todo_layout` 将 `text_w` 钳制为 `.max(1)`。
  2. 当 `paint_area.width <= 2` 时，`block_x == paint_area.x`，正文起始列 `text_x = block_x + 2 >= paint_area.right()`。
  3. 渲染路径 `paint_body_row` 在 `x >= right` 时安全 `break` 不绘制任何正文字符；`unit_range_at` 的 `Word`/`Line` 模式也会通过 `if column < text_x { return None; }` 拒绝；但 `text_pos` 未检查 `text_x >= paint.right()`，导致在 `width = 1` 或 `2` 时点击 `"•"` / `"• "` 区域仍返回 `Some(TodoTextPos::new(index, 0))`，对不可见字符建立选区状态。
- **修复方案**：
  - 在 `todo_bar::text_pos` 计算 `text_x` 后立即增加守卫：`if text_x >= paint.right() { return None; }`。
  - 在 `src/ui/right_panel/prompt/todo_bar/tests/selection.rs` 补充 `paint_area.width <= 2` 时的 `text_cell_at` / `text_cell_at_clamped` 返回 `None` 回归测试。

---

## P2（架构整洁度、死代码与过时注释）

### P2-1：Todo 面板几何函数残留无用 `grouped` 参数与冗余包装

- **关键位置**：
  - `src/ui/right_panel/todo.rs:286-314, 419, 521-531, 556-578`
  - `src/ui/right_panel/todo/item.rs:13-14, 308-309, 510-547, 645-728`
  - `src/ui/right_panel/todo/tests/grouping.rs:96, 486`、`src/ui/right_panel/todo/tests/type_prefix.rs:278, 294`
- **错误原因**：
  - 单条与聚合组续行已统一为 `row_text_x(list)`（`list.x + 9`）与 `text_width(list)`，但实现仍保留 `row_cont_x_for(list, _grouped)`、`row_line_x_for(list, grouped, offset)`、`cont_width_for(list, grouped)` 并在 `todo.rs`、`item.rs` 多个调用点继续传递无实际作用的 `grouped: bool`（与 `design.md §4.2.1` 简化目标不一致）。
- **修复方案**：
  - 移除 `row_cont_x_for`、`row_line_x_for`、`cont_width_for`，所有调用方统一使用 `row_text_x(list)` 与 `text_width(list)`，并移除 `render_wrapped_text` / `render_edit_item` 等仅为此保留的冗余 `grouped` 参数。

### P2-2：`BoundTodoRow::Item::grouped` 成为只写不读的死字段

- **关键位置**：
  - `src/app/prompt/geometry.rs:72, 113, 117, 127, 141`
  - `src/app/prompt/geometry/tests.rs`、`src/app/prompt/todo_selection/tests.rs`、`src/ui/right_panel/prompt/todo_bar/tests/mod.rs`
- **错误原因**：
  - 单条与聚合组统一为 `"• "` / `"  "` 后，渲染、选区与复制路径不再区分 `grouped`，该字段在生产代码中已无任何读取点，仅增加数据结构与测试夹具噪音。
- **修复方案**：
  - 从 `BoundTodoRow::Item` 与 `push_todo_item_rows` 中移除 `grouped` 字段，同步简化相关测试构造与模式匹配。

### P2-3：多处过时注释仍描述旧 9/6 缩进与 Prompt `├─ / └─ / │` 树形连线

- **关键位置**：
  - `src/ui/right_panel/todo/item.rs:525, 527, 637`（仍写 `单条 9/6、聚合组 9/9` 及 `Done` 删除线）
  - `src/ui/right_panel/todo/tests.rs:1144, 1148`（仍写 `续行左侧 6 列缩进区`）
  - `src/ui/right_panel/prompt/todo_bar.rs:2, 111, 256, 306, 323, 401, 459`（仍写 `树形条目`、`聚合组树形`、`树形连接符`、`树形连线`）
  - `src/app/prompt/todo_selection.rs:1, 264`（仍写 `树形连接符`）
  - `src/ui/right_panel/prompt/todo_bar/tests/selection.rs:119, 144, 281`、`src/ui/right_panel/prompt/todo_bar/tests/type_prefix.rs:343, 356`、`src/ui/right_panel/todo/tests/type_prefix.rs:266`（仍写旧 `│  `/`└─ `、`block_x + 3`、`cont_width = 15`）
- **错误原因**：
  - 实现与测试断言更新后，未彻底清扫相关模块级注释与行内说明，导致注释与真实行为冲突。
- **修复方案**：
  - 全部更新为与当前实现一致的注释（统一 9 列缩进、统一 `"• "` / `"  "` 圆点前缀、无删除线压暗）。

---

## P3（测试覆盖与文档同步）

### P3-1：边界场景测试覆盖缺口

- **关键位置与缺失点**：
  1. `src/ui/right_panel/todo/tests/binding.rs`：已绑定 `InProgress` 项仅验证 Amber 方括号 + 黄色 `~`，未验证正文保持默认色。
  2. `src/ui/right_panel/todo/tests/type_prefix.rs`：`InProgress` 带 `<type>:` 前缀项未验证前缀后的正文保持默认色。
  3. `src/ui/right_panel/todo/tests/grouping.rs`：拖拽源行置灰仅覆盖 `TodoStatus::Todo`，未覆盖 `TodoStatus::InProgress`（验证 `[~]` / 连接符 / 正文均置灰）。
  4. `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`：`InProgress` 默认正文色仅在聚合组测试中断言，缺少**单条** `InProgress` 绑定 Todo 的同类断言。
  5. `src/ui/right_panel/prompt/panels/tests.rs`：聚合组 `BoundCurrent` + `InProgress` 的 `/addTodo` 渲染测试未显式断言 `[~]` 黄色、连接符与正文默认色。
- **修复方案**：
  - 按上述 5 处逐一补充精确断言（连同 P1-1 的 `width <= 2` 极窄命中测试）。

### P3-2：Feature 文档同步至 worktree 分支并修正清单出入

- **关键位置**：`docs/feature/todo-inprogress-style-indent-and-prompt-bullet/{design.md,task.md,review.md}`
- **错误原因**：
  - `design.md` 与 `task.md` 此前生成于主工作区，尚未同步进当前 worktree 分支；且测试文件清单漏列了 `src/app/prompt/todo_selection/tests.rs`，设计文档未记录 `GROUP_BRANCH_WIDTH` 与 `BoundTodoRow::Item::grouped` 清理。
- **修复方案**：
  - 在当前 worktree 的 `docs/feature/todo-inprogress-style-indent-and-prompt-bullet/` 写入更新后的 `design.md`、`task.md` 及本 `review.md`，并随分支提交。
