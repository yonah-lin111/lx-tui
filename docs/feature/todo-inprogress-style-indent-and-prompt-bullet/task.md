# Todo 进行中配色、缩进对齐与 Prompt 绑定 Todo 圆点列表实施任务清单

> - **状态**：已合并至 `dev`（工作区与分支已清理）
> - **归属目录**：`docs/feature/todo-inprogress-style-indent-and-prompt-bullet/`
> - **关联文档**：`design.md`、`review.md`
> - **实施约束**：
>   - 遵循 `docs/standards/code-writing-standards.md` 与 `docs/standards/tui-design-requirements.md`
>   - 生产代码禁止 `unwrap()` / `expect()`；渲染层只读 `&AppState`；测试写在外部 `tests.rs` / `tests/*.rs`
>   - 用户可见文案保持英文；中文仅用于代码注释与日志
>   - 在 `.worktrees/todo-inprogress-style-indent-and-prompt-bullet` 工作区执行，每完成一个 task 提交一次

---

## 阶段 1–5（已完成）

- [x] **T1.1** `src/ui/style/todo.rs`：`todo_group_connector(InProgress)` 改默认色（`5012756`）
- [x] **T1.2** `src/ui/right_panel/todo.rs`：单条续行对齐 `P(n)` 后 col 9（`afbe244`）
- [x] **T1.3** `src/ui/right_panel/todo/item.rs`：`InProgress` 正文改默认色（`0c5126e`）
- [x] **T2.1** `src/ui/right_panel/prompt/panels/slash.rs`：`/addTodo` 单条第 2 行 7 空格缩进与 `InProgress` 默认正文色（`bbb0d15`）
- [x] **T3.1** `src/app/prompt/geometry.rs`：`BoundTodoLayout` 改统一 `"• "` / `"  "` 圆点列表（`a7df3e2`）
- [x] **T3.2** `src/ui/right_panel/prompt/todo_bar.rs`：圆点前缀渲染与 `InProgress` 默认正文色（`1ed4b8e`）
- [x] **T4.1–T4.4** 更新 `todo`、`/addTodo`、`geometry`、`todo_selection`、`todo_bar`、`event::tests::prompt_todo` 测试并完成 `fmt`/`clippy` 验证（`da018db`、`94bb432`、`cf57290`、`8a7cb07`）
- [x] **T5.1** 同步 `docs/standards/tui-design-requirements.md`（`0e349bf`）

---

## 阶段 6：Review 修复（按 `review.md` P1 → P3 顺序执行）

- [x] **T6.1（P1-1）** 修复 `src/ui/right_panel/prompt/todo_bar.rs` 的 `text_pos` 在 `text_x >= paint.right()`（`paint_area.width <= 2`）时返回 `None`，并在 `todo_bar/tests/selection.rs` 补充极窄宽度命中回归测试。
- [x] **T6.2（P2-1）** 清理 `src/ui/right_panel/todo.rs`、`item.rs` 及 `todo/tests/{grouping.rs,type_prefix.rs}` 中冗余的 `row_cont_x_for`、`row_line_x_for`、`cont_width_for` 与无用 `grouped` 参数传递，统一使用 `row_text_x(list)` 与 `text_width(list)`。
- [x] **T6.3（P2-2）** 移除 `src/app/prompt/geometry.rs` 中只写不读的 `BoundTodoRow::Item::grouped` 死字段，同步精简 `geometry/tests.rs`、`todo_selection/tests.rs`、`todo_bar/tests/mod.rs`。
- [x] **T6.4（P2-3）** 清扫 `todo/item.rs`、`todo/tests.rs`、`todo/tests/type_prefix.rs`、`todo_bar.rs`、`todo_selection.rs`、`todo_bar/tests/{selection.rs,type_prefix.rs}` 中残留的旧 9/6 缩进与 `├─/└─/│` 树形连线过时注释。
- [x] **T6.5（P3-1）** 补齐 5 处边界测试覆盖：
  1. `todo/tests/binding.rs`（已绑定 `InProgress` 正文默认色）
  2. `todo/tests/type_prefix.rs`（`InProgress` `<type>:` 后正文默认色）
  3. `todo/tests/grouping.rs`（`InProgress` 拖拽源行置灰）
  4. `prompt/todo_bar/tests/mod.rs`（单条 `InProgress` 绑定 Todo 仅分割线黄色、`•` 与正文默认色）
  5. `prompt/panels/tests.rs`（聚合组 `InProgress` `/addTodo` 渲染 `[~]` 黄色、连接符与正文默认色）
- [x] **T6.6（验证）** 运行 `cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings` 及 5 组精确单测确认全绿。
