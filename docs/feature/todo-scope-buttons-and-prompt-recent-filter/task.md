# Todo 快捷作用域切换按钮、Prompt Recent 空页过滤与 Move Todo 来源标注实施任务

- 状态：**已随 `feat/todo-scope-buttons-and-prompt-recent-filter` 快进合入 `dev`（`fe584a61..762c4a6f`，2026-11-23），Review P1–P3 整改完成，工作树与分支已移除**
- 关联设计：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/design.md`
- 审查报告：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/review.md`
- 日期：2026-11-23

---

## 1. 需求与边界确认（Grill Me 已完成）

- [x] **Q1（位置、顺序与文案）**：在 Todo 工具栏左上角列表按钮 `[≡]` 右侧相邻（间隔 1 列）新增 `[global]` 与 `[cur]`，排列为 `[≡] [global] [cur] ... [+] [sort]`；`ScopeList` 模式下隐藏 `[global]` 和 `[cur]`，仅留 `[/]`。
- [x] **Q2（高亮与语义）**：参考 Prompt 工具栏 `[rec]` 按钮——当前激活作用域用 `style::accent()`，可切换的非当前作用域用 `style::text()`，当前工作区无有效路径时 `[cur]` 用 `style::muted()` 置灰不可点；点 `[global]` 进 `Global`（`PinnedGlobal`），点 `[cur]` 进当前工作区（`FollowWorkspace`），已在目标状态时不打断编辑/选区。
- [x] **Q3（窄屏降级）**：单调隐藏顺序为先藏 `[sort]`（<29 列）→ 再成对藏 `[global] [cur]`（<22 列）→ 再藏 `[+]`（<7 列）→ 永不丢 `[≡]`（≥3 列）。
- [x] **Q4（Prompt Recent 空页判定）**：统一以 `content.trim().is_empty()` 判定；纯空与纯空白页不进入 `recent`，含未删除模板块或任何可见文本的页正常进入 `recent`。
- [x] **Q5（生效时机与范围）**：在 `recent_page_rows` / `recent_page_count` 投影层按实时正文统一过滤；删模板块变空后立即从 `recent` 消失并同步抽屉高度/选中，空正文仍正常落库；底部 `recent` 抽屉、高度/滚动条与 Agents `Edit title` 弹窗全处一致。
- [x] **Q6（Move Todo 弹窗来源标注）**：在 `Move todo` 弹窗首行标题内联显示 `Move todo · from <scope>`（`strong` / `muted` / `accent`），不增加弹窗高度；超宽按显示列截断 `<scope>`，短屏（`< 6` 行）跳过标题避免与搜索框碰撞。

---

## 2. 实施步骤拆解

### Phase 1：Todo 工具栏 `[global]` / `[cur]` 按钮（Part A）

#### Task 1.1：扩展 `TodoButton` 枚举、英文文案与 Tooltip 映射

**涉及文件：**
- `src/app/tooltip.rs`
- `src/ui/text/todo.rs`
- `src/ui/text/tooltip.rs`
- `src/ui/tooltip.rs`

**步骤：**
- [x] 在 `src/app/tooltip.rs` 的 `TodoButton` 枚举中新增 `Global`、`Current` 两个变体（位于 `List` 之后、`New` 之前）。
- [x] 在 `src/ui/text/todo.rs` 新增按钮文案与 Tooltip 常量：
  ```rust
  pub const TODO_GLOBAL_LABEL: &str = "[global]";
  pub const TODO_CURRENT_LABEL: &str = "[cur]";
  pub const TODO_TOOLTIP_GLOBAL: &str = "switch to global todos";
  pub const TODO_TOOLTIP_CURRENT: &str = "switch to current workspace todos";
  ```
- [x] 在 `src/ui/text/tooltip.rs` 的 `tooltip_hint` 补齐 `TodoButton::Global` 与 `TodoButton::Current` 分支。
- [x] 在 `src/ui/tooltip.rs` 的 `targets()` 循环中将 `TodoButton::Global`、`TodoButton::Current` 紧跟 `TodoButton::List` 登记，保证与 `button_rect` 同源显隐。

---

#### Task 1.2：实现 Todo 按钮状态查询与点击切换逻辑

**涉及文件：**
- `src/app/update/todo.rs`

**步骤：**
- [x] 新增纯查询函数 `current_workspace_todo_scope(state: &AppState) -> Option<TodoScope>`，复用 `desired_workspace_scope(state)`：仅当结果为 `TodoScope::Workspace(path)` 时返回 `Some`，否则（无路径占位工作区）返回 `None`。
- [x] 新增纯查询函数 `todo_button_active(state: &AppState, button: TodoButton) -> bool`：
  - `ScopeList` 模式下恒返回 `false`；
  - `TodoButton::Global` 当 `state.todo.active_scope().is_global()` 时为 `true`；
  - `TodoButton::Current` 当 `current_workspace_todo_scope(state)` 等于 `active_scope` 时为 `true`；
  - 其余按钮返回 `false`。
- [x] 更新 `todo_button_enabled(state, button)`：
  - `TodoButton::Global => items_view`
  - `TodoButton::Current => items_view && current_workspace_todo_scope(state).is_some()`
- [x] 更新 `apply_todo_button(state, button)`：
  - `TodoButton::Global`：若已在 `Global` 则返回 `false`（仅触发前置 `focus_todo`，不打断当前编辑/选区）；否则调用 `enter_todo_scope(state, TodoScope::Global)`；
  - `TodoButton::Current`：取 `current_workspace_todo_scope(state)`，若已在目标作用域且为 `TodoScopeMode::FollowWorkspace` 则返回 `false`；否则调用 `enter_todo_scope(state, target)`。

**关键代码核对点：**
```rust
TodoButton::Global => {
    if state.todo.active_scope().is_global() {
        false
    } else {
        enter_todo_scope(state, crate::app::state::todo::TodoScope::Global)
    }
}
TodoButton::Current => {
    let Some(target) = current_workspace_todo_scope(state) else {
        return changed;
    };
    if *state.todo.active_scope() == target
        && *state.todo.scope_mode() == crate::app::state::todo::TodoScopeMode::FollowWorkspace
    {
        false
    } else {
        enter_todo_scope(state, target)
    }
}
```

---

#### Task 1.3：重构 Todo 工具栏几何、单调窄屏降级与渲染样式

**涉及文件：**
- `src/ui/right_panel/todo.rs`

**步骤：**
- [x] 新增宽度常量 `GLOBAL_WIDTH = 8`、`CURRENT_WIDTH = 5` 及推导出的 4 档最小内宽常量：
  - `TOOLBAR_FULL_MIN_WIDTH = 29`（全显 `[≡] [global] [cur] [+] [sort]`）
  - `TOOLBAR_WITH_SCOPES_MIN_WIDTH = 22`（藏 `[sort]`：`[≡] [global] [cur] [+]`）
  - `TOOLBAR_WITH_NEW_MIN_WIDTH = 7`（成对藏 `[global] [cur]`：`[≡] [+]`）
  - `LIST_WIDTH = 3`（保底 `[≡]`）
- [x] 将 `BUTTONS` 更新为 5 元数组 `[List, Global, Current, New, Sort]`，移除过时的 `LEFT_BUTTONS` / `RIGHT_BUTTONS` / `left_width` / `right_button_count` 死代码（避免 `LEFT_BUTTONS[0].1` 单按钮假设残留）。
- [x] 新增 `toolbar_visibility(width: u16, mode: TodoViewMode) -> ToolbarVisibility`，并重写 `button_rect_for_mode`：
  - `ScopeList` 下 `scopes / new / sort` 全为 `false`，仅保留 `List`；
  - `Global` 位于 `bar.x + LIST_WIDTH + BUTTON_GAP`；
  - `Current` 位于 `Global.right() + BUTTON_GAP`；
  - `New` 与 `Sort` 保持右对齐贴 `bar.right()`。
- [x] 更新 `render_toolbar`：
  - 补齐 `TodoButton::Global`（`text::TODO_GLOBAL_LABEL`）与 `TodoButton::Current`（`text::TODO_CURRENT_LABEL`）文案分支；
  - 样式按按钮分类：
    - `Global` / `Current`：`!enabled => style::muted()`，`todo_button_active => style::accent()`，其余 `style::text()`（对齐 Prompt `[rec]`）；
    - `List` / `New` / `Sort`：保持 `enabled => style::accent()` / `else => style::muted()`。

---

### Phase 2：Prompt Recent 空页过滤与实时同步（Part B）

#### Task 2.1：统一 `recent_page_rows` 与 `recent_page_count` 的空页过滤口径

**涉及文件：**
- `src/app/prompt/recent.rs`

**步骤：**
- [x] 新增私有辅助 `has_recent_content(content: &str) -> bool`（`!content.trim().is_empty()`）与 `effective_page_content<'a>(item_id, page, live) -> &'a str`。
- [x] `recent_page_rows` 在读取 `content = effective_page_content(...)` 后，若 `!has_recent_content(content)` 直接 `continue` 跳过。
- [x] 将 `recent_page_count` 签名更新为 `pub fn recent_page_count(panel: &PromptPanel, live: Option<LiveEditor<'_>>) -> usize`，使用完全一致的 `page.id.saved().is_some() && has_recent_content(effective_page_content(...))` 过滤条件。

---

#### Task 2.2：统一所有 `recent_page_count` 与实时正文调用点

**涉及文件：**
- `src/app/update/prompt/recent.rs`
- `src/app/update/pane.rs`
- `src/app/update/prompt/mod.rs`
- `src/ui/right_panel/prompt/frame.rs`

**步骤：**
- [x] 在 `src/app/update/prompt/recent.rs` 中抽取 `pub(crate) fn prompt_live_editor<'a>(state: &'a AppState, workspace: usize) -> Option<LiveEditor<'a>>`，供 `prompt_recent_rows_for_workspace` 复用；新增 `pub fn prompt_recent_count(state: &AppState) -> usize`。
- [x] `src/ui/right_panel/prompt/frame.rs` 中 `prompt_split` 改为：
  ```rust
  let recent_count = crate::app::prompt::recent_page_count(panel_state, live_editor(state));
  ```
- [x] `src/app/update/pane.rs` 中 `resize_panes` 改为调用 `super::prompt::prompt_recent_count(state)`。
- [x] `src/app/update/prompt/mod.rs` 中 `clamp_prompt_list_scroll` 改为在获取 `&mut workspace` 前先算 `let recent_len = recent::prompt_recent_count(state).min(MAX_RECENT_PAGES);`。

---

#### Task 2.3：补齐实时空 ↔ 非空切换时的抽屉同步与重算触发

**涉及文件：**
- `src/app/update/editor.rs`
- `src/event/mouse/press.rs`
- `src/app/update/prompt/save.rs`

**步骤：**
- [x] 在 `src/app/update/editor.rs` 新增 `sync_recent_after_live_edit` 与 `edit_prompt_with_recent_sync`：当编辑前后 `state.prompt.text().trim().is_empty()` 发生变化且 `prompt_recent_open(state)` 为真时，调用 `sync_prompt_recent_selection(state, recent_target)` 并设置 `state.prompt_resize_pending = true`。
- [x] 将 `clean_template_block`、`delete_template_block`、`clean_supple_block`、`delete_supple_block` 接入 `edit_prompt_with_recent_sync`。
- [x] 在 `src/app/update/editor.rs` 新增 `undo_prompt_editor(state)` 与 `redo_prompt_editor(state)`（包裹 `edit_prompt_with_recent_sync` 并保留 bound todo 状态同步），将 `src/event/mouse/press.rs` 的 `PromptToolbarButton::Undo` / `Redo` 改为调用这两个更新函数。
- [x] 在 `src/app/update/prompt/save.rs` 的 `commit_prompt_buffer` 中，记录更新前后的 `before_blank` / `after_blank`；保存写入内存后若 `before_blank != after_blank && recent::prompt_recent_open(state)`，置 `state.prompt_resize_pending = true`。空正文仍照常发出 `Effect::SavePromptContent` 落库。

---

### Phase 3：适配既有测试、补齐回归测试与校验

#### Task 3.1：更新受影响的既有测试

**涉及文件：**
- `src/ui/right_panel/todo/tests.rs`
- `src/ui/right_panel/tests.rs`
- `src/ui/text/todo/tests.rs`
- `src/ui/right_panel/todo/scope_list/tests.rs`
- `src/app/prompt/recent/tests.rs`

**步骤：**
- [x] `src/ui/right_panel/todo/tests.rs`：
  - 更新 `toolbar_puts_list_on_left_and_actions_on_right`：验证 `[≡]` 贴左、`[global]` 紧邻 `[≡]` 右侧 1 列、`[cur]` 紧邻 `[global]` 右侧 1 列、`[+]` / `[sort]` 贴右且与 `[cur]` 至少隔 1 列；
  - 更新 `toolbar_drops_sort_then_new_keeping_list`（可重命名为更准确的语义或保留名更新断言）：覆盖内宽 `38 / 29 / 28 / 22 / 21 / 7 / 6 / 3` 全部临界档位，并验证 `ScopeList` 仅保留 `[List]`；
  - 更新 `button_hit_matches_button_rect_boundaries`：覆盖全部 5 个按钮两端边界、相邻 1 列空档不命中，以及 `ScopeList` 下 `Global`/`Current`/`New`/`Sort` 均不命中。
- [x] `src/ui/right_panel/tests.rs`：`todo_panel_renders_toolbar_and_placeholder` 增加 `[global]`、`[cur]` 文案渲染断言。
- [x] `src/ui/text/todo/tests.rs`：将 `TODO_GLOBAL_LABEL` / `TODO_CURRENT_LABEL` 与 `TODO_TOOLTIP_GLOBAL` / `TODO_TOOLTIP_CURRENT` 加入 ASCII 校验数组。
- [x] `src/ui/right_panel/todo/scope_list/tests.rs`：补充 `Items` 态包含 `TodoButton::Global` / `Current` Tooltip 目标、`ScopeList` 态不包含二者的断言。
- [x] `src/app/prompt/recent/tests.rs`：将 `rows_are_capped_at_twenty` 与 `count_includes_only_saved_pages` 的种子页正文改为非空内容，并适配 `recent_page_count(&panel, None)` 签名。

---

#### Task 3.2：新增功能与边界回归测试

**涉及文件：**
- `src/app/update/todo/tests.rs`
- `src/ui/right_panel/todo/tests.rs`
- `src/event/tests/todo_scope.rs`
- `src/app/prompt/recent/tests.rs`
- `src/app/update/prompt/recent/tests.rs`
- `src/event/tests/prompt_recent.rs`

**步骤：**
- [x] **Todo 按钮状态与动作单测（`src/app/update/todo/tests.rs`）**：
  - 当前工作区下 `todo_button_active(Current) == true`、`Global == false`；点 `Global` 切至 `Global (PinnedGlobal)` 后高亮翻转；点 `Current` 切回当前工作区 (`FollowWorkspace`)；
  - 处于第 3 个 `ExplicitWorkspace` 时两按钮均 `active == false` 且 `enabled == true`，点 `Current` 一键回到当前工作区；
  - 无路径占位工作区下 `todo_button_enabled(Current) == false`，点击不聚焦不置脏；
  - 已在目标作用域且处于编辑态时，重复点对应按钮不提交不中断编辑；
  - `ScopeList` 模式下 `Global` / `Current` 均 `enabled == false`。
- [x] **Todo 按钮视觉样式单测（`src/ui/right_panel/todo/tests.rs`）**：
  - 验证 `[global]` / `[cur]` 激活态单元格样式为 `style::accent()`、未激活可点击态为 `style::text()`、无路径工作区 `[cur]` 为 `style::muted()`。
- [x] **Todo 鼠标事件端到端测试（`src/event/tests/todo_scope.rs`）**：
  - 点击 `[global]` / `[cur]` 矩形完成作用域切换；在 `ScopeList` 下点击同坐标不触发切换。
- [x] **Prompt Recent 空页过滤单测（`src/app/prompt/recent/tests.rs`）**：
  - 空串 `""`、纯空格/换行 `"  \n\t "` 不出现在 `recent_page_rows` 且不计入 `recent_page_count`；
  - 含未删除 `&&&` 模板块的页正常出现；
  - 实时正文变空时立即从 `recent_page_rows` 与 `recent_page_count` 排除，实时正文从空变非空时立即出现。
- [x] **Prompt 模板块添加→保存→删除端到端测试（`src/app/update/prompt/recent/tests.rs` & `src/event/tests/prompt_recent.rs`）**：
  - 新建空白页不在 `recent` → 插入模板块并 `commit_prompt_buffer` 后进入 `recent` → 展开 `recent` 抽屉后调用 `delete_template_block` 删空 → 断言立即从 `prompt_recent_rows` / `prompt_recent_count` 消失、`prompt_resize_pending == true`、`recent_active` 与抽屉高度正确收敛；
  - 随后 `commit_prompt_buffer` 仍发出 `Effect::SavePromptContent` 落空串到库，且落库后仍不在 `recent`；
  - 点击工具栏 `[←]` Undo 恢复模板块后立即重新回到 `recent`；
  - 验证 `open_agent_title_dialog` 快照同样过滤空页。

---

#### Task 3.3：文档同步与验证

**步骤：**
- [x] 如需同步总规范，检查 `docs/standards/tui-design-requirements.md` 中 Todo 工具栏与 Prompt Recent 描述并保持一致。
- [x] 执行 `cargo fmt --check`。
- [x] 执行 `cargo clippy --all-targets -- -D warnings`。
- [x] 执行精准测试：`cargo test todo`、`cargo test recent`、`cargo test tooltip`、`cargo test right_panel`。
- [x] 更新 `docs/feature/todo-scope-buttons-and-prompt-recent-filter/` 中文档状态并向用户汇报结果。

---

### Phase 4（补充需求）：Move Todo 弹窗标题注明当前所属作用域

#### Task 4.1：状态与异步刷新
- [x] `src/app/overlay.rs`：`MoveTodoDialog` 新增 `pub source_label: String` 并扩展 `MoveTodoDialog::new`。
- [x] `src/app/update/todo/move_dialog.rs`：`open_move_todo_dialog` 经 `todo_scope_label` 填充 `source_label`；`refresh_move_todo_targets` 在历史与 git 元数据回流时同步刷新 `source_label`（即使 `targets` 未变，仅 `source_label` 变化也返回 `true`）。

#### Task 4.2：标题文案与自绘降级渲染
- [x] `src/ui/text/todo.rs`：新增 `pub const MOVE_TODO_FROM_PREFIX: &str = " · from ";`。
- [x] `src/ui/overlay/move_todo.rs`：改为 `widgets::modal::render_plain` + `render_title`，渲染 `Move todo · from <scope>`（`strong` / `muted` / `accent`），支持超宽显示列截断与窄屏退化为 `Move todo`。

#### Task 4.3：测试适配与回归
- [x] 适配 `src/app/overlay/tests.rs` 与 `src/ui/overlay/move_todo/tests.rs` 的 `MoveTodoDialog::new` 调用。
- [x] `src/app/update/todo/move_dialog/tests.rs` 新增已打开工作区（默认项目名与手动改名）、`Global` 及历史回流刷新 `source_label` 回归测试。
- [x] `src/ui/overlay/move_todo/tests.rs` 新增三段样式、`Global` 来源、超长 CJK 截断与窄屏退化回归测试；同步 `docs/standards/tui-design-requirements.md`。

---

### Phase 5：代码审查（Review）P1–P3 整改与回归验证

#### Task 5.1：Part A & Part C 审查项修复（P1-1 / P1-2 / P2-1 / P3-1）
- [x] **P1-1 & P3-1（`src/ui/overlay/move_todo.rs` & `tests.rs`）**：将 `render_title` 高度守卫收紧为 `shell.area.height < 6` 避免短屏（4/5 行）覆盖搜索输入行；将 `source_label` 中的控制字符映射为空格再 `.trim()`；补齐短屏 5 行与控制字符/换行回归测试。
- [x] **P1-2（`src/event/mouse/press.rs` & `src/event/tests/todo_scope.rs`）**：Todo 工具栏命中按钮时按 `todo_button_enabled` 门控 `focus_todo_from_click`，点击禁用 `[cur]`/`[sort]` 不聚焦、不置脏（文件保持 999 行 `<= 1000`）；补齐事件层回归测试。
- [x] **P2-1（`src/app/update/todo.rs` & `tests.rs`）**：同作用域下点击 `[global]` / `[cur]` 仅在 `scope_mode` 不匹配时原地 `set_scope_mode`（不调用 `enter_todo_scope`、不打断在途编辑）；补齐无路径钉住 `PinnedGlobal` 与 `ExplicitWorkspace(cur)` 编辑中恢复 `FollowWorkspace` 单元测试。

#### Task 5.2：Part B 审查项修复（P1-3 / P2-2 / P2-3 / P2-4）
- [x] **P2-4（`src/app/update/editor.rs`）**：将 `sync_recent_after_live_edit` 提升为 `pub(super)` 并守卫 `PromptEditing::Item(_) + PromptPageId::Saved(_)`，避免编辑 `Temp` 临时提示词时误触发 `prompt_resize_pending`。
- [x] **P1-3（`src/app/update/editor.rs`）**：`select_slash` 原地编辑变更后补充调用 `sync_recent_after_live_edit`。
- [x] **P2-2（`src/app/update/editor.rs`）**：`undo_prompt_editor` / `redo_prompt_editor` 变更后在 Prompt 有选区时调用 `clear_selection(state)`（不误清终端选区）。
- [x] **P2-3（`src/app/update/menu/paste.rs`）**：`activate_paste_menu` 的 `UnwrapPasteTag` 分支接入 `sync_recent_after_live_edit`。
- [x] `src/app/update/prompt/recent/tests.rs` 补齐 P1-3 / P2-2 / P2-3 / P2-4 4 项回归测试。

#### Task 5.3：文档同步与最终校验（P2-5 / P3-2）
- [x] 修正 `design.md` / `task.md` 中 `sync_bound_todo_for_undo`、`todo_scope.rs`、`hit.rs` 引用并补全 Part C 与 Phase 5 内容；同步 `docs/standards/tui-design-requirements.md` 与 `review.md`。
- [x] 全量执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与全套受影响模块回归测试。
