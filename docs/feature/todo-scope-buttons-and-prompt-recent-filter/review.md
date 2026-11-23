# 代码审查报告（Review）：Todo 快捷作用域按钮、Prompt Recent 空页过滤与 Move Todo 来源标注

> 审查对象：worktree `.worktrees/todo-scope-buttons-and-prompt-recent-filter`（分支 `feat/todo-scope-buttons-and-prompt-recent-filter`，审查基线 `dev..1331a255`，代码整改提交 `a0ae672c`、`da3f6be5`）
>
> 审查状态：**全部 P1–P3 审查项已完成修复、文档同步与回归验证**
>
> 合并状态：**已快进合入 `dev`（`fe584a61..762c4a6f`，2026-11-23），工作树与分支已移除；合并后 `cargo fmt` / `cargo clippy` / 受影响单测复验通过**
>
> 关联文档：
> - 设计文档：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/design.md`
> - 任务清单：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/task.md`
>
> 审查维度：状态机与边界条件、事件层聚焦与穿透、短屏/窄宽渲染安全、实时编辑与持久化一致性、文档代码一致性及项目开发规范（生产单文件 ≤ 1000 行、测试单文件 ≤ 1500 行、零 `unwrap()`/`expect()`、全英文 UI 文案、`app/` 与 `ui/` 读写边界）。

---

## 审查总览

| 优先级 | 数量 | 覆盖模块 | 处理状态 |
|---|---:|---|---|
| **P0**（阻塞级：崩溃 / Panic / 数据损坏） | 0 | — | 无发现 |
| **P1**（高优功能缺陷 / 渲染碰撞 / 状态不同步） | 3 | Part A、Part B、Part C | **3/3 已修复并验证** |
| **P2**（中优边界缺陷 / 选区与冗余重算 / 文档代码漂移） | 5 | Part A、Part B、Docs | **5/5 已修复并验证** |
| **P3**（低优防御加固 / 文档完整度） | 2 | Part C、Docs | **2/2 已修复并验证** |

---

## P0（阻塞级缺陷）

无。本次基线 `dev..1331a255` 未发现崩溃、panic、数据丢失或数据库迁移冲突。

---

## P1（高优功能缺陷）

### P1-1 · Part C：`Move todo` 短屏（`height == 4 | 5`）下 `render_title` 与搜索框同行重叠残留字符 `[已修复]`

- **位置**：
  - `src/ui/overlay/move_todo.rs`（`render_move_todo`、`render_title`）
  - 关联：`src/ui/widgets/modal.rs`（`layout`）、`src/ui/widgets/input.rs`（`render`）
- **关键点**：`widgets::modal::layout` 在 `area.height < 6` 时不再预留标题行与 1 行呼吸空白，直接将 `inner.y` 设为 `area.y + 1`。
- **错误原因**：
  - `render_move_todo` 改用 `widgets::modal::render_plain` 后自绘 `render_title`，但 `render_title` 仅检查 `shell.area.height < 4` 而未检查 `< 6`。
  - 当终端高度为 4 或 5 行时，`render_title` 在 `area.y + 1` 绘制 `Move todo · from <scope>`，紧接着 `render_input` 在同一行（`inner.y == area.y + 1`）绘制搜索框；`render_input` 仅覆写左侧 `> ` 与输入文本，右侧残留的标题文字会直接留在搜索框内，宽字符处甚至可能破坏半格。
- **修复结果（`a0ae672c`）**：将 `render_title` 守卫收紧为 `if shell.area.height < 6 || shell.area.width < 4 { return; }`，并在 `src/ui/overlay/move_todo/tests.rs` 新增 `short_screen_height_5_skips_title_and_keeps_search_row_clean` 回归测试。

### P1-2 · Part A：未聚焦 Todo 时左键点击禁用的 `[cur]`（或 `[sort]`）仍越权聚焦并置脏 `[已修复]`

- **位置**：
  - `src/event/mouse/press.rs`（`handle_mouse_down_left` Todo 面板分支）
  - 关联：`src/app/update/todo.rs`（`apply_todo_button`、`todo_button_enabled`）
- **关键点**：`apply_todo_button` 明确约定“无效按钮什么都不做：不聚焦、不置脏、不产生任何状态变化”，但事件层未对其门控后续的点击聚焦。
- **错误原因**：
  - `handle_mouse_down_left` 命中 `todo::button_at` 并执行 `changed = update::apply_todo_button(state, button)`（禁用态返回 `false`）后，仍无条件执行分支尾部的 `changed |= update::focus_todo_from_click(state)`。
  - 当焦点位于主区窗格且当前处于无路径工作区（`[cur]` 置灰禁用）或条目数 `<= 1`（`[sort]` 置灰禁用）时，鼠标点击禁用按钮会把焦点强行切走至 Todo 面板并标记 `dirty = true`。
- **修复结果（`a0ae672c`）**：在 `src/event/mouse/press.rs` 引入 `focus_on_click`，命中 `todo::button_at` 时按 `update::todo_button_enabled(state, button)` 赋值，仅在 `focus_on_click` 为真时调用 `focus_todo_from_click`（工具栏/列表空白点击仍聚焦，文件保持 999 行 `<= 1000`）；在 `src/event/tests/todo_scope.rs` 新增 `mouse_click_disabled_todo_buttons_keeps_panes_focus_while_toolbar_gap_focuses_todo` 回归测试。

### P1-3 · Part B：`select_slash` 在 `recent` 抽屉展开时触发非空 → 空转换漏同步抽屉 `[已修复]`

- **位置**：
  - `src/app/update/editor.rs`（`select_slash`）
  - 关联：`src/event/mouse/press.rs`（鼠标点选 `/` 面板）、`src/app/prompt.rs`（`undo`/`redo` 重新刷新 `/` 面板）、`src/app/update/prompt/save.rs`（`commit_prompt_buffer` 等值早退）
- **关键点**：`recent` 抽屉展开期间点击工具栏 `[←]` Undo / `[→]` Redo 会经 `Prompt::restore` → `settle` 重新激活 `/` 面板，随后鼠标点击 `/removeTodo` 或 `/addTodo` 经 `select_slash` 将仅含斜杠命令的正文清空为 `""`。
- **错误原因**：
  - `select_slash` 仅调用 `sync_bound_todo_after_prompt_edit`，遗漏了 `sync_recent_after_live_edit`（与 `apply_editor` 的 `route_panel` 分支不一致）。
  - 若该页 DB 中原保存正文已为空，800ms 自动保存时 `commit_prompt_buffer` 会因 `page.content == content && !pending` 直接早退，导致 `state.prompt_resize_pending` 永不置位、抽屉长期滞留旧高度与悬空 `recent_active`。
- **修复结果（`da3f6be5`）**：在 `select_slash` 变更前捕获 `before_blank` 与 `recent_target`，原地编辑分支补充调用 `sync_recent_after_live_edit(state, before_blank, recent_target)`；在 `src/app/update/prompt/recent/tests.rs` 新增 `select_slash_emptying_live_text_removes_page_from_recent_and_sets_resize_pending` 回归测试。

---

## P2（中优边界缺陷与文档漂移）

### P2-1 · Part A：`apply_todo_button` 在“同作用域但不同 `scope_mode`”场景存在不对称缺陷 `[已修复]`

- **位置**：`src/app/update/todo.rs`（`apply_todo_button`）
- **关键点**：`active_scope` 与 `scope_mode` 正交——`Global` 下可能处于 `FollowWorkspace`（无路径工作区回落），当前工作区下也可能处于 `ExplicitWorkspace(cur)`（如 `[≡]` 显式选入后 `sync_workspace_cwd` / `release_prompt_pin` / `apply_git_refresh` 使当前工作区路径与之重合）。
- **错误原因**：
  1. 无路径工作区（`active_scope == Global`、`scope_mode == FollowWorkspace`）下点击 `[global]`，因只判断 `active_scope().is_global()` 直接返回 `false`，未将模式切为 `PinnedGlobal`，后续切到有路径工作区时会跳离 `Global`。
  2. 当前工作区已激活但处于 `ExplicitWorkspace(cur)` 时，`[cur]` 按钮已呈青色激活态；若用户在编辑 Todo 中途误点 `[cur]`，因 `scope_mode != FollowWorkspace` 走入 `enter_todo_scope`，触发 `commit_todo_edit` 与瞬态清理，意外打断进行中的编辑。
- **修复结果（`a0ae672c`）**：同作用域下仅当 `scope_mode` 不匹配时原地调用 `state.todo.set_scope_mode(...)` 并返回 `true`，不走 `enter_todo_scope`、不提交也不中断编辑；在 `src/app/update/todo/tests.rs` 新增 `global_button_pins_pathless_workspace_and_current_button_reattaches_explicit_without_interrupting_edit` 回归测试。

### P2-2 · Part B：工具栏 `[←]` Undo / `[→]` Redo 按钮变更正文时未清除 Prompt 选区 `[已修复]`

- **位置**：`src/app/update/editor.rs`（`undo_prompt_editor`、`redo_prompt_editor`）
- **关键点**：键盘 `Ctrl/Cmd+Z/Y`（经 `apply_editor`）、模板/补充块 `[clean]`/`[delete]` 与标题状态点击均在变更正文前/后清理 `state.selection`。
- **错误原因**：新增的 `undo_prompt_editor` / `redo_prompt_editor` 未清理 `AppState.selection`；用户拖选 Prompt 正文后点击顶部工具栏 `[←]` 撤销，旧选区坐标会继续反显在新正文或空页占位上。
- **修复结果（`da3f6be5`）**：在 `undo_prompt_editor` 与 `redo_prompt_editor` 的 `if changed` 分支中，仅当 `super::prompt_selection_range(state).is_some()` 时调用 `clear_selection(state)`（不误清终端窗格选区）；在 `src/app/update/prompt/recent/tests.rs` 新增 `undo_and_redo_prompt_editor_clear_prompt_selection_without_clearing_terminal_selection` 回归测试。

### P2-3 · Part B：右键解包 `[Pasted ...]` 芯片（`UnwrapPasteTag`）在抽屉展开时漏同步 `recent` `[已修复]`

- **位置**：`src/app/update/menu/paste.rs`（`activate_paste_menu`）
- **关键点**：`recent` 抽屉展开时上方编辑区仍允许右键打开粘贴芯片菜单并执行 `MenuCommand::UnwrapPasteTag`。
- **错误原因**：若唯一芯片包含纯空白正文（如 `<pasted-text lines="1">   </pasted-text>`），`unwrap_paste_at` 会将正文由非空标签变为纯空白，而 `activate_paste_menu` 未调用 `sync_recent_after_live_edit`。
- **修复结果（`da3f6be5`）**：将 `sync_recent_after_live_edit` 提升为 `pub(super)`，在 `activate_paste_menu` 的 `UnwrapPasteTag` 分支前后捕获 `before_blank` / `recent_target` 并在变更后同步抽屉；在 `src/app/update/prompt/recent/tests.rs` 新增 `unwrap_paste_tag_to_whitespace_excludes_page_from_recent_and_sets_resize_pending` 回归测试。

### P2-4 · Part B：编辑 `Temp` 临时提示词时 `sync_recent_after_live_edit` 产生无效重算 `[已修复]`

- **位置**：`src/app/update/editor.rs`（`sync_recent_after_live_edit`）
- **关键点**：`recent_page_rows` 与 `recent_page_count` 仅统计 `PromptEditing::Item(_)` 下的 `PromptPageId::Saved(_)` 页，`Temp` 永不进入 `recent`。
- **错误原因**：`sync_recent_after_live_edit` 未校验当前编辑目标类型，在抽屉展开且编辑 `Temp` 提示词由空 ↔ 非空变化时仍触发 `sync_prompt_recent_selection` 与 `state.prompt_resize_pending = true`，引发无意义的 `resize_panes` / `resize_sessions`。
- **修复结果（`da3f6be5`）**：在 `sync_recent_after_live_edit` 入口增加 `matches!(current_editing_page_key(state), Some((_, PromptEditing::Item(_), PromptPageId::Saved(_))))` 守卫；在 `src/app/update/prompt/recent/tests.rs` 新增 `editing_temp_prompt_to_empty_does_not_set_resize_pending` 回归测试。

### P2-5 · Docs：`design.md` 与 `task.md` 存在实现细节与测试文件路径漂移 `[已修复]`

- **位置**：
  - `docs/feature/todo-scope-buttons-and-prompt-recent-filter/design.md`（Section 4.3.1 / 4.3.2 / 6.2）
  - `docs/feature/todo-scope-buttons-and-prompt-recent-filter/task.md`（Task 3.2）
- **关键点**：
  1. `design.md` Section 4.3.2 示例代码仍误写 `sync_bound_todo_after_prompt_edit`，实际正确实现为 `sync_bound_todo_for_undo`（撤销/重做不得反向改写已绑定 Todo 状态）。
  2. `design.md` Section 6.2 与 `task.md` Task 3.2 将新增 Todo 鼠标回归测试文件路径写为 `src/event/tests/todo.rs`，实际位于 `src/event/tests/todo_scope.rs`。
  3. `design.md` Section 4.3.1 仅引用 `hit.rs:657-665`，遗漏补充块分支 `hit.rs:686-709`。
- **修复结果**：已同步修正 `design.md` 与 `task.md` 中所有函数名、测试文件路径与行号引用。

---

## P3（低优防御加固与文档完整度）

### P3-1 · Part C：`Move todo` 标题渲染未归一化 `source_label` 中的控制字符/换行 `[已修复]`

- **位置**：`src/ui/overlay/move_todo.rs`（`render_title`）
- **关键点**：目录 basename 或 CLI 重命名后的工作区名可能含 `\t` / `\n` / 其他控制字符。
- **错误原因**：`render_title` 仅对 `dialog.source_label` 调用 `.trim()`，未替换内部控制字符；`\n` 会在单行 `Paragraph` 中提前断行吞掉后续文本且不触发 `…`，控制字符会直接落入终端单元格。
- **修复结果（`a0ae672c`）**：在 `render_title` 中先将 `c.is_control()` 映射为空格再 `.trim()`，在 `src/ui/overlay/move_todo/tests.rs` 新增 `title_sanitizes_control_characters_in_source_label` 回归测试。

### P3-2 · Docs：Part C（`Move todo · from <scope>`）在 `design.md` 与 `task.md` 中完整度不足 `[已修复]`

- **位置**：
  - `docs/feature/todo-scope-buttons-and-prompt-recent-filter/design.md`（顶部范围、第 1/2/5/6/7/8 节）
  - `docs/feature/todo-scope-buttons-and-prompt-recent-filter/task.md`（标题与 Phase 4/5）
- **错误原因**：Part C 作为补充需求仅以 3 行摘要附在 `design.md` 第 7 节与 `task.md` Phase 4，未纳入文件清单、测试矩阵、Grill Me 决策表与验证命令。
- **修复结果**：已在 `design.md` 完整补齐 Part C 的范围、Q6 决策、目标、第 7 节结构与关键代码、受影响文件与回归测试清单及第 8 节验证命令；在 `task.md` 拆细 Phase 4 并补全 Phase 5 Review 整改清单；同步更新 `docs/standards/tui-design-requirements.md`。

---

## 整改后验证结果（worktree 内执行）

- `rtk cargo fmt --check`：通过（0 差异）。
- `rtk cargo clippy --all-targets -- -D warnings`：通过（0 errors，0 lint warnings）。
- 受影响模块定向测试全部通过：
  - `rtk cargo test --lib todo`：524 passed
  - `rtk cargo test --lib recent`：89 passed
  - `rtk cargo test --lib tooltip`：35 passed
  - `rtk cargo test --lib right_panel`：247 passed
  - `rtk cargo test --lib move_todo`：20 passed
  - `rtk cargo test --lib move_dialog`：8 passed
  - `rtk cargo test --lib app::overlay::tests`：21 passed
  - `rtk cargo test --lib app::update::menu`：36 passed
  - `rtk cargo test --lib prompt`：1027 passed
- 文件行数合规核查：`src/event/mouse/press.rs`（999 行 `<= 1000`），其余改动生产文件均 `< 1000` 行，改动测试文件均 `< 1500` 行；改动范围生产代码零 `unwrap()`/`expect()`。
