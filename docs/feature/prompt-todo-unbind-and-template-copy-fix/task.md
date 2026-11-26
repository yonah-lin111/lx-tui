# Prompt Todo 栏解绑按钮与模板块复制误删修复 — 任务拆解

> 对应设计文档：`docs/feature/prompt-todo-unbind-and-template-copy-fix/design.md`

## 任务总览

- [x] **阶段 1**：Prompt 底部 Todo 栏新增 `[✕]` 解绑按钮（文案、Tooltip、布局渲染、命中与事件分发）
- [x] **阶段 2**：修复 `clean_template_content` 误删 `- 内容:` / `- 内容：` Bug
- [x] **阶段 3**：补充与更新单元测试、事件测试并执行定向校验
- [x] **阶段 4**：Review、文档更新、合并入 `dev` 并清理 worktree

---

## 阶段 1：Prompt 底部 Todo 栏 `[✕]` 解绑按钮

### [x] Task 1.1：新增按钮标签、Tooltip 目标与文案映射
- **涉及文件**：
  - `src/ui/text/workspace.rs`
  - `src/app/tooltip.rs`
  - `src/ui/text/tooltip.rs`
- **关键改动**：
  1. 在 `src/ui/text/workspace.rs` 新增：
     - `pub const PROMPT_TODO_UNBIND_LABEL: &str = TEMPLATE_BUTTON_DEL;`（`"[✕]"`）
     - `pub const PROMPT_TODO_UNBIND_TOOLTIP: &str = "unbind todo";`
  2. 在 `src/app/tooltip.rs` 的 `TooltipTarget` 枚举新增 `PromptTodoUnbind`。
  3. 在 `src/ui/text/tooltip.rs` 的 `tooltip_hint` 匹配分支中返回 `PROMPT_TODO_UNBIND_TOOLTIP`。
- **验收标准**：编译通过，所有 TUI 可见文案均为英文。

### [x] Task 1.2：更新 `todo_bar.rs` 分割线按钮几何与渲染
- **涉及文件**：
  - `src/ui/right_panel/prompt/todo_bar.rs`
- **关键改动**：
  1. `DividerButtons` 新增 `pub unbind: Option<Rect>`。
  2. `divider_buttons(divider, show_jump)` 按从右向左顺序计算 `collapse` -> `jump`（仅 `show_jump == true`）-> `unbind`（无论 `show_jump` 真假，均锚定在最左已放按钮左侧隔 `BUTTON_GAP` 列），保证顺序为 `[✕]─[↗]─[▼]`（失效态 `[✕]─[▼]`），窄宽按从左到右顺序降级隐藏（先 `[✕]`，再 `[↗]`，最后 `[▼]`）。
  3. `render()` 中：
     - `limit_x` 取 `buttons.unbind.or(buttons.jump).map_or(buttons.collapse.x, |leftmost| leftmost.x)`。
     - 当 `buttons.unbind` 为 `Some(rect)` 时，调用 `paint_divider_button(buf, rect, text::PROMPT_TODO_UNBIND_LABEL)` 绘制 `[✕]`。
- **验收标准**：
  - 正常宽屏显示 `[✕]─[↗]─[▼]`（折叠态 `[✕]─[↗]─[▲]`）。
  - 失效绑定态显示 `[✕]─[▼]`（折叠态 `[✕]─[▲]`）。
  - 窄宽下按钮与 `todo` 标题永不重叠。

### [x] Task 1.3：导出命中函数、注册 Tooltip 与接入左键点击事件
- **涉及文件**：
  - `src/ui/right_panel/prompt/frame.rs`
  - `src/ui/tooltip.rs`
  - `src/event/mouse/press.rs`
- **关键改动**：
  1. `src/ui/right_panel/prompt/frame.rs` 新增 `prompt_todo_unbind_rect` 与 `prompt_todo_unbind_at`。
  2. `src/ui/tooltip.rs` 的 `targets()` 中将 `prompt_todo_unbind_rect` 映射为 `TooltipTarget::PromptTodoUnbind`。
  3. `src/event/mouse/press.rs` 的 `handle_mouse_down_left` 中新增 `prompt_todo_unbind_at` 分支，命中时调用 `update::set_current_page_todo_binding(state, None)` 并在返回 `true` 时置 `*dirty = true`。
- **验收标准**：
  - 单击 `[✕]` 立即解除当前页 Todo 绑定（Saved 页落库、Temp 页清内存），无弹窗、无额外 Toast。
  - 鼠标悬停 `[✕]` 返回 `TooltipTarget::PromptTodoUnbind`。

---

## 阶段 2：修复模板块复制 `- 内容:` 消失 Bug

### [x] Task 2.1：修正 `clean_template_content` 的占位标签与子内容判定
- **涉及文件**：
  - `src/app/markdown/template.rs`
- **关键改动**：
  1. 新增 `fn line_indent(line: &str) -> usize` 统一计算行首缩进（空格/制表符），`template_list_item` 复用该函数。
  2. 在 `clean_template_content` 中：
     - 占位标签检查仅对 `item.indent == 0 && is_placeholder_label(item.body)` 生效；`item.indent > 0` 的缩进子项直接保留。
     - 顶层占位标签向后扫描子内容时：
       - 遇 `subblock_start(child)` 终止；
       - 遇空行跳过不终止；
       - 遇非空且 `line_indent(child) <= item.indent` 终止；
       - 遇更深缩进的非空子列表项（不再过滤 `is_placeholder_label`）或任意非列表缩进正文，置 `filled = true` 并终止。
     - 未填写时仅删除当前顶层标签及其范围内的空子列表项，不误删无关空行。
- **验收标准**：
  - 截图复现文本经 `copy_template_content` 与 `clean_template_content` 后，`  - 在external后台消息列表中，工具调用使用折叠逻辑，如下：` 及其后续 `  » Thought for 1.1s, ran 3 shell commands` 完整保留。
  - 顶层未填写的 `- Reference:`、`- Notes:\n  -` 仍正常清理。

---

## 阶段 3：测试与精确校验

### [x] Task 3.1：更新与新增 Todo 栏渲染及交互测试
- **涉及文件**：
  - `src/ui/right_panel/prompt/todo_bar/tests/mod.rs`
  - `src/event/tests/prompt_todo/buttons.rs`
- **测试点**：
  1. 正常展开/折叠态渲染 `[✕]─[↗]─[▼]` / `[✕]─[↗]─[▲]`。
  2. Missing 失效绑定态隐藏 `[↗]` 但保留 `[✕]─[▼]`。
  3. 窄宽逐级降级（正常态 3 -> 2 -> 1 -> 0；Missing 态 2 -> 1 -> 0）及标题与最左按钮留白校验。
  4. 点击 `[✕]` 解绑（正常 Saved 页、失效绑定页、折叠态）立即清除绑定并产生 `Effect::SetPromptPageTodoBinding { binding: None, .. }`，不切换右侧 Tab。
  5. 悬停 `[✕]` 命中 `TooltipTarget::PromptTodoUnbind` 且提示文本为 `"unbind todo"`。

### [x] Task 3.2：新增模板块清理与复制回归测试
- **涉及文件**：
  - `src/app/markdown/template/tests.rs`
- **测试点**：
  1. 截图完整场景：`+++ supplement` 含 `- Reference:`、`- Requirements:` 下带中文冒号 `：` 的子项及 `  » Thought...`、`- Notes:\n  - `，经 `copy_template_content` 后保留带冒号子项与续行，仅清理空 `- Reference:` 和空 `- Notes:`。
  2. 缩进子项以英文冒号 `:` 结尾（包括作为父项唯一子项）时父子均保留。
  3. 顶层占位字段下紧跟非列表缩进内容（含中间夹空行）时保留。
  4. 现有 `clean_template_content_*`、`copy_template_content_*`、`template_title_source_*` 用例全部保持通过。

### [x] Task 3.3：执行验证
- 运行格式化与静态检查：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
- 运行受影响模块的精确测试：
  - `cargo test todo_bar`
  - `cargo test prompt_todo`
  - `cargo test markdown::template`
  - `cargo test prompt_copy`
  - `cargo test prompt_template_commands`
