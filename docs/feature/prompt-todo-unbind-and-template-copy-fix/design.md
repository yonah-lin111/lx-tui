# Prompt Todo 栏解绑按钮与模板块复制误删修复 — 设计文档

## 1. 背景与目标

本次改动聚焦 `src/ui/right_panel/prompt/` 及其对应的事件/模型支撑模块，解决两个明确问题：

1. **Prompt 底部绑定 Todo 栏新增移除（取消绑定）按钮**：
   - 现状：Prompt 编辑页绑定 Todo 后，底部固定 Todo 栏分割线右侧仅有 `[↗]─[▼]`（折叠态 `[↗]─[▲]`，失效绑定态隐藏 `[↗]` 仅留 `[▼]`/`[▲]`）。用户若要解除当前页的 Todo 绑定，只能输入 `/removeTodo` 斜杠命令，缺少直观的鼠标一键解绑入口（尤其是当绑定的 Todo 已被删除、显示 `Bound todo no longer exists` 时）。
   - 目标：在底部 Todo 栏分割线右侧新增 `[✕]` 解绑按钮，按钮顺序固定为 **`[✕]─[↗]─[▼]`**（折叠态 `[✕]─[↗]─[▲]`，失效绑定态隐藏 `[↗]` 后为 **`[✕]─[▼]`** / **`[✕]─[▲]`**）；单击立即取消当前页 Todo 绑定（复用现有 `/removeTodo` 状态流），并提供英文 hover tooltip `unbind todo`。

2. **修复模板块复制时 `- 内容:` / `- 内容：` 列表项消失的 Bug**：
   - 现状：在模板块（`&&&`）或补充块（`+++`）中点击复制按钮 `[❐]`（或执行 `copy_template_block` / `copy_supple_block`）时，内部调用 `copy_template_content` -> `clean_template_content`。当前 `clean_template_content` 会把**任意缩进层级**中满足 `is_placeholder_label`（以 `:` / `：` 结尾且前面不含冒号）的列表项都当作“未填写的模板占位字段”，且仅把紧随其后、缩进更深的**列表项**视为子内容。
   - 复现场景：
     ```markdown
     - Requirements:
       - 在external后台消息列表中，工具调用使用折叠逻辑，如下：
       » Thought for 1.1s, ran 3 shell commands
     ```
     由于 `  - 在external后台消息列表中，工具调用使用折叠逻辑，如下：` 以中文冒号 `：` 结尾、前面无冒号，且下一行 `  » Thought...` 不是 `-`/`*`/`+` 列表项，导致该条用户正文被误判为未填写占位标签并整行删除。
   - 目标：收紧 `clean_template_content` 的占位字段清理边界，使其只清理**顶层（`indent == 0`）**且下方没有任何更深缩进有效内容的占位标签；所有缩进子项（`indent > 0`）一律保留，且顶层字段下方的任意更深缩进非空行（包括普通续行、引用、代码块等）均视为已填写。该修复同时作用于模板块复制（`copy_template_content`）与清理按钮 `[⌫]`（`clean_template_block` / `clean_supple_block`）。

---

## 2. 已确认的边界与设计决策

| 决策项 | 确认结论 |
| --- | --- |
| 模板块空字段清理范围 | 仅**顶层（`indent == 0`）**占位标签参与空字段清理；缩进子项（`indent > 0`）一律视为用户填写的正文内容，即使以 `:` / `：` 结尾也绝不删除。 |
| 顶层字段“已填写”判定 | 顶层占位标签下方只要存在更深缩进的任意非空内容行（非空子列表项，或非列表的缩进正文/引用/代码块等），即视为已填写并保留；空子列表项（如 `  - `）仍不计为已填写并照常清理。 |
| 模板清理修复生效范围 | 统一修复 `clean_template_content`，同时覆盖模板/补充块「复制」与「`[⌫]` 清理按钮」（以及复用该函数的 `/title` 正文提炼）。 |
| Todo 栏移除按钮字形与顺序 | 字形使用 `[✕]`（与 `MODAL_CLOSE`、`TEMPLATE_BUTTON_DEL` 统一，显示宽 3 列）；顺序为 **`[✕]─[↗]─[▼]`**（折叠态 `[✕]─[↗]─[▲]`）。 |
| 失效绑定态（`Missing`）按钮显示 | `ResolvedTodoBinding::Missing` 时继续隐藏 `[↗]`，但 **`[✕]` 保持显示**，呈现为 **`[✕]─[▼]`**（折叠态 `[✕]─[▲]`），方便用户直接清理失效绑定。 |
| 窄宽降级策略 | 从左到右依次隐藏，折叠钮始终贴右缘：`[✕]─[↗]─[▼]` -> `[↗]─[▼]` -> `[▼]` -> 无按钮；失效态：`[✕]─[▼]` -> `[▼]` -> 无按钮。 |
| 点击 `[✕]` 交互与反馈 | 单击立即解绑，**无二次确认弹窗、无额外 Toast**；直接复用 `update::set_current_page_todo_binding(state, None)`。 |
| Tooltip 文案 | 鼠标悬停 `[✕]` 显示全英文 tooltip `unbind todo`，遵守项目 TUI 英文文案规范。 |

---

## 3. 详细技术设计

### 3.1 模块一：Prompt 底部 Todo 栏移除按钮 `[✕]`

#### 3.1.1 文本常量与 Tooltip 定义

1. **`src/ui/text/workspace.rs`**：
   在 `PROMPT_TODO_JUMP_TOOLTIP` 旁新增常量：
   ```rust
   /// 取消绑定 Todo 按钮 `[✕]`：位于跳转钮左侧（失效绑定时位于折叠钮左侧，窄宽优先隐藏）。
   pub const PROMPT_TODO_UNBIND_LABEL: &str = TEMPLATE_BUTTON_DEL;
   pub const PROMPT_TODO_UNBIND_TOOLTIP: &str = "unbind todo";
   ```
   > 复用 `TEMPLATE_BUTTON_DEL`（`"[✕]"`，U+2715），确保与模态关闭钮、模板块删除钮字形及宽度（3 列）完全一致。

2. **`src/app/tooltip.rs`**：
   在 `TooltipTarget` 枚举中新增变体（紧邻 `PromptTodoJump`）：
   ```rust
   /// Prompt 底部固定 Todo 栏右上角 `[✕]` 取消绑定按钮。
   PromptTodoUnbind,
   ```

3. **`src/ui/text/tooltip.rs`**：
   在 `tooltip_hint` 穷尽匹配中新增分支，并在文件顶部导入 `PROMPT_TODO_UNBIND_TOOLTIP`：
   ```rust
   TooltipTarget::PromptTodoUnbind => PROMPT_TODO_UNBIND_TOOLTIP,
   ```

#### 3.1.2 分割线按钮布局与渲染（`src/ui/right_panel/prompt/todo_bar.rs`）

1. **`DividerButtons` 结构扩展**：
   ```rust
   /// 分割线右上角按钮组：折叠钮贴右缘，跳转钮在其左侧，解绑钮位于最左侧，
   /// 按钮间各隔 1 列横线（`[✕]─[↗]─[▼]` / `[✕]─[↗]─[▲]`；失效绑定为 `[✕]─[▼]` / `[✕]─[▲]`）。
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub struct DividerButtons {
       pub collapse: Rect,
       pub jump: Option<Rect>,
       pub unbind: Option<Rect>,
   }
   ```

2. **`divider_buttons(divider: Rect, show_jump: bool) -> Option<DividerButtons>` 几何推导**：
   从右往左依次锚定，严格保证最左按钮左侧至少留出 `min_label_right`（即 `todo` 标题 + 1 列横线，条件 `btn_x > min_label_right`）：
   ```rust
   pub fn divider_buttons(divider: Rect, show_jump: bool) -> Option<DividerButtons> {
       let collapse_width = u16::try_from(text::AGENTS_COLLAPSE_LABEL.width()).ok()?;
       let jump_width = u16::try_from(text::PROMPT_TODO_JUMP_LABEL.width()).unwrap_or(3);
       let unbind_width = u16::try_from(text::PROMPT_TODO_UNBIND_LABEL.width()).unwrap_or(3);
       let min_label_right = divider
           .x
           .saturating_add(border_text::EDGE_DASHES)
           .saturating_add(u16::try_from(text::PROMPT_TODO_SECTION_LABEL.trim().width()).ok()?)
           .saturating_add(border_text::TEXT_PAD * 2);

       // 1. 折叠钮贴右缘
       let collapse_x = divider.right().checked_sub(collapse_width)?;
       if collapse_x <= min_label_right {
           return None;
       }
       // 2. 跳转钮在折叠钮左侧隔 BUTTON_GAP 列（仅有效绑定时参与）
       let jump = show_jump
           .then(|| collapse_x.checked_sub(jump_width.saturating_add(BUTTON_GAP)))
           .flatten()
           .filter(|jump_x| *jump_x > min_label_right)
           .map(|jump_x| Rect::new(jump_x, divider.y, jump_width, 1));

       // 3. 解绑钮在最左已放置按钮的左侧隔 BUTTON_GAP 列（有效/失效绑定均参与）
       let left_anchor = jump.map_or(collapse_x, |rect| rect.x);
       let unbind = left_anchor
           .checked_sub(unbind_width.saturating_add(BUTTON_GAP))
           .filter(|unbind_x| *unbind_x > min_label_right)
           .map(|unbind_x| Rect::new(unbind_x, divider.y, unbind_width, 1));

       Some(DividerButtons {
           collapse: Rect::new(collapse_x, divider.y, collapse_width, 1),
           jump,
           unbind,
       })
   }
   ```
   **宽度边界核对**（`EDGE_DASHES = 0`, `TEXT_PAD = 0`, `"todo".width() = 4`, 按钮宽 `3`, `BUTTON_GAP = 1`）：
   - `show_jump = true`：
     - `divider.width >= 16`：`[✕]─[↗]─[▼]`（`todo` 4 + `─` 1 + `[✕]` 3 + `─` 1 + `[↗]` 3 + `─` 1 + `[▼]` 3 = 16）
     - `12 <= divider.width < 16`：`[↗]─[▼]`（先隐藏 `[✕]`）
     - `8 <= divider.width < 12`：`[▼]`（再隐藏 `[↗]`）
     - `divider.width < 8`：无按钮，仅保底渲染 `todo`
   - `show_jump = false`（`Missing` 态）：
     - `divider.width >= 12`：`[✕]─[▼]`（`todo` 4 + `─` 1 + `[✕]` 3 + `─` 1 + `[▼]` 3 = 12）
     - `8 <= divider.width < 12`：`[▼]`（先隐藏 `[✕]`）
     - `divider.width < 8`：无按钮

   > 注意：当 `show_jump = true` 且 `12 <= divider.width < 16` 时，`jump` 为 `Some`，`left_anchor` 为 `jump.x`，`unbind_x` 会 `<= min_label_right`，因此 `unbind` 自然降级为 `None`；当 `8 <= divider.width < 12` 时，`jump` 已为 `None`，`left_anchor = collapse_x`，`unbind_x = collapse_x - 4 <= min_label_right`，`unbind` 也必然为 `None`，绝不会出现跳级显示 `[✕]─[▼]` 的异常。

3. **`render` 中的标题上限与按钮绘制**：
   - 标题右侧截止列 `limit_x` 取最左可见按钮的左缘：
     ```rust
     let limit_x = buttons.map_or(divider.right(), |buttons| {
         buttons
             .unbind
             .or(buttons.jump)
             .map_or(buttons.collapse.x, |leftmost| leftmost.x)
     });
     ```
   - 绘制新增 `unbind` 按钮：
     ```rust
     if let Some(unbind) = buttons.unbind {
         paint_divider_button(buf, unbind, text::PROMPT_TODO_UNBIND_LABEL);
     }
     ```
   - 渲染完全只读，不触碰任何状态或 IO，严格遵守 `app/` 与 `ui/` 边界规范。

#### 3.1.3 命中导出、Tooltip 注册与点击分发

1. **`src/ui/right_panel/prompt/frame.rs`**：
   紧邻 `prompt_todo_jump_rect` / `prompt_todo_jump_at` 新增导出函数：
   ```rust
   /// 底部固定 Todo 栏右上角 `[✕]` 取消绑定按钮矩形；窄宽放不下时为 None。
   pub fn prompt_todo_unbind_rect(panel: Rect, state: &AppState) -> Option<Rect> {
       prompt_todo_buttons(panel, state)?.unbind
   }

   /// 命中底部固定 Todo 栏 `[✕]` 取消绑定按钮。
   pub fn prompt_todo_unbind_at(panel: Rect, state: &AppState, column: u16, row: u16) -> bool {
       prompt_todo_unbind_rect(panel, state).is_some_and(|area| area.contains((column, row).into()))
   }
   ```

2. **`src/ui/tooltip.rs`**：
   在 `targets()` 中紧邻 `PromptTodoJump` 注册 `PromptTodoUnbind`：
   ```rust
   if let Some(rect) =
       ui::right_panel::prompt::frame::prompt_todo_unbind_rect(view.right_panel, state)
   {
       targets.push((TooltipTarget::PromptTodoUnbind, rect));
   }
   ```

3. **`src/event/mouse/press.rs`**：
   在 `handle_mouse_down_left` 的底部 Todo 栏按钮分支中，紧邻 `prompt_todo_jump_at` 新增 `prompt_todo_unbind_at` 分支：
   ```rust
   } else if ui::right_panel::prompt::frame::prompt_todo_unbind_at(
       view.right_panel,
       state,
       mouse.column,
       mouse.row,
   ) {
       // 底部固定 Todo 栏 `[✕]`：立即解除当前页的 Todo 绑定（复用 `/removeTodo` 路径）。
       if update::set_current_page_todo_binding(state, None) {
           *dirty = true;
       }
   ```
   **数据流核对**：
   调用 `update::set_current_page_todo_binding(state, None)`（`src/app/update/prompt/todo_bind.rs:123-210`）时会自动完成：
   - Saved 页：清空内存 `page.todo_binding`、推送 `Effect::SetPromptPageTodoBinding { binding: None, .. }` 落库、更新 `state.todo.set_saved_prompt_binding(..., None, ...)` 反向绑定索引。
   - Temp 页：清空内存 `page.todo_binding`。
   - 公共清理：重置 `ws.prompt_panel.todo_scroll = 0`、清空 `state.prompt_todo_selection` 与 `state.prompt_todo_scroll_drag`、置 `state.prompt_resize_pending = true`（下帧编辑区自动扩展回完整高度）、调用 `sync_prompt_todo_bound_flag(state)` 将 `page_todo_bound` 置为 `false`（`/removeTodo` 候选同步隐藏）。
   - 注意：点击按钮前 `handle_mouse_down_left` 不会误触发 `prompt_todo_body_rect` 或 `prompt_todo_contains`，也不会误切 `RightTab` 或聚焦变更。

---

### 3.2 模块二：修复模板块复制 `- 内容:` 消失 Bug

#### 3.2.1 根因分析（`src/app/markdown/template.rs`）

原实现（第 270–339 行）：
```rust
let Some(item) = template_list_item(line) else {
    continue;
};
if item.body.is_empty() {
    remove[index] = true;
    continue;
}
if !is_placeholder_label(item.body) {
    continue;
}
let mut filled = false;
for child in lines.iter().skip(index + 1) {
    if subblock_start(child) {
        break;
    }
    let Some(child_item) = template_list_item(child) else {
        break;
    };
    if child_item.indent <= item.indent {
        break;
    }
    if !child_item.body.is_empty() && !is_placeholder_label(child_item.body) {
        filled = true;
        break;
    }
}
```
存在三个叠加缺陷：
1. **未限定顶层缩进**：`item.indent > 0` 的嵌套子列表项（如 `- Requirements:` 下的 `  - 在external后台消息列表中，工具调用使用折叠逻辑，如下：`）也会进入 `is_placeholder_label` 检查，被误判成模板占位标签。
2. **子内容判定仅认列表项**：`let Some(child_item) = template_list_item(child) else { break; };` 遇到非列表行（如 `  » Thought for 1.1s...`、缩进段落、缩进代码块）立即 `break`，误判为无子内容。
3. **子项再次调用 `is_placeholder_label`**：`!is_placeholder_label(child_item.body)` 会导致当 `- Requirements:` 下面唯一一条子项以冒号结尾（例如 `  - 如下：`）时，父级 `- Requirements:` 也被误判为未填写而连带删除。

#### 3.2.2 修复方案（`src/app/markdown/template.rs`）

修改 `clean_template_content` 的占位标签检查与子内容扫描逻辑：

```rust
pub fn clean_template_content(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut remove = vec![false; lines.len()];
    let mut inside_subblock = false;
    for (index, line) in lines.iter().enumerate() {
        if subblock_start(line) {
            inside_subblock = true;
            continue;
        }
        if inside_subblock {
            if subblock_end(line) {
                inside_subblock = false;
            }
            continue;
        }
        let Some(item) = template_list_item(line) else {
            continue;
        };
        if item.body.is_empty() {
            remove[index] = true;
            continue;
        }
        // 仅顶层（无缩进）列表项参与模板占位字段检查；
        // 缩进子项（indent > 0）一律视为用户填写的正文内容，即使以中英文冒号结尾也不删除。
        if item.indent > 0 || !is_placeholder_label(item.body) {
            continue;
        }
        // 扫描归属当前顶层占位标签的更深缩进内容：
        // - 遇到子块起始行或非空且缩进 <= item.indent 的行时结束；
        // - 空行不终止扫描也不计为已填写；
        // - 更深缩进的非空子列表项或任意非列表缩进正文均视为已填写。
        let mut filled = false;
        let mut child_end = index + 1;
        for (offset, child) in lines[index + 1..].iter().enumerate() {
            if subblock_start(child) {
                break;
            }
            if child.trim().is_empty() {
                continue;
            }
            let child_indent = line_indent(child);
            if child_indent <= item.indent {
                break;
            }
            child_end = index + 1 + offset + 1;
            match template_list_item(child) {
                Some(child_item) if child_item.body.is_empty() => {}
                _ => {
                    filled = true;
                    break;
                }
            }
        }
        if filled {
            continue;
        }
        remove[index] = true;
        for (offset, child) in lines[index + 1..child_end].iter().enumerate() {
            if template_list_item(child).is_some() {
                remove[index + 1 + offset] = true;
            }
        }
    }
    let joined = lines
        .iter()
        .enumerate()
        .filter(|(index, _)| !remove[*index])
        .map(|(_, line)| *line)
        .collect::<Vec<_>>()
        .join("\n");
    collapse_blank_lines(&joined)
        .trim_start_matches('\n')
        .trim_end()
        .to_string()
}
```

辅助函数 `line_indent`（放在 `template_list_item` 附近）：
```rust
/// 行首空白缩进宽度（兼容空格与制表符，与 `template_list_item` 保持一致）。
fn line_indent(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}
```
同时 `template_list_item` 中首行缩进也可复用 `line_indent(line)`，保证父项与子项缩进口径完全一致。

#### 3.2.3 边界场景验证矩阵

| 场景 | 输入示例 | 期望结果 |
| --- | --- | --- |
| 复现 Bug（截图场景） | `- Requirements:\n  - 工具调用使用折叠逻辑，如下：\n  » Thought for 1.1s` | `- Requirements:`、带中文冒号的缩进子项、以及 `  » Thought...` 全部保留 |
| 缩进子项以英文冒号结尾 | `- Requirements:\n  - note:` | 父项与 `  - note:` 均保留 |
| 顶层字段下只有非列表缩进正文 | `- Example:\n  » Thought for 1.1s` | `- Example:` 与缩进正文均保留 |
| 顶层字段下有空行后接缩进代码块 | `- Example:\n\n  code line` | `- Example:` 与缩进内容均保留 |
| 顶层空字段（无子项） | `- Reference: \n- Location: here` | `- Reference: ` 被移除，`- Location: here` 保留 |
| 顶层空字段下只有空子列表项 | `- Notes:\n  - \n- Location: here` | `- Notes:` 与 `  - ` 一并移除 |
| 顶层字段下有空子项 + 非空子项 | `- Notes:\n  - \n  - real note` | `- Notes:` 与 `  - real note` 保留，空 `  - ` 移除 |
| 顶层空字段后空行再接另一顶层项 | `- Reference:\n\n- Location: here` | `- Reference:` 被移除，空行按 `collapse_blank_lines` 正常折叠 |
| 嵌套 `+++` / `%%%` 子块 | `- Reference:\n+++ supple --start\n- Notes:\n  - \n+++ supple --end` | 子块内部保持原样，外层 `- Reference:` 被移除 |

---

## 4. 影响范围与受影响测试

### 4.1 生产代码修改清单

1. `src/ui/text/workspace.rs` — 新增 `PROMPT_TODO_UNBIND_LABEL`、`PROMPT_TODO_UNBIND_TOOLTIP`
2. `src/app/tooltip.rs` — `TooltipTarget` 新增 `PromptTodoUnbind`
3. `src/ui/text/tooltip.rs` — `tooltip_hint` 映射 `TooltipTarget::PromptTodoUnbind`
4. `src/ui/right_panel/prompt/todo_bar.rs` — `DividerButtons` 新增 `unbind: Option<Rect>`；更新 `divider_buttons` 布局与 `render` 标题截断/绘制
5. `src/ui/right_panel/prompt/frame.rs` — 新增 `prompt_todo_unbind_rect`、`prompt_todo_unbind_at`
6. `src/ui/tooltip.rs` — `targets()` 注册 `TooltipTarget::PromptTodoUnbind`
7. `src/event/mouse/press.rs` — `handle_mouse_down_left` 新增 `prompt_todo_unbind_at` 点击分发
8. `src/app/markdown/template.rs` — 修复 `clean_template_content` 及新增 `line_indent`

### 4.2 需同步更新与新增的测试

1. **`src/ui/right_panel/prompt/todo_bar/tests/mod.rs`**：
   - 更新受 3 按钮宽度影响的历史用例断言（如 `collapsed_divider_renders_expand_glyph_and_jump_button` 变为 `─[✕]─[↗]─[▲]┤`、`missing_binding_hides_jump_button_and_keeps_collapse_flush_right` 变为 `─[✕]─[▼]┤`、`narrow_divider_degrades_meta_and_hides_jump_before_collapse` 与 `divider_title_degrades_before_leftmost_jump_button` 调整宽度覆盖 3 按钮完整态与逐级降级态）。
   - 新增精确的窄宽三级降级测试：`[✕]─[↗]─[▼]` -> `[↗]─[▼]` -> `[▼]` -> 无按钮，以及 Missing 态 `[✕]─[▼]` -> `[▼]` -> 无按钮。
2. **`src/event/tests/prompt_todo/buttons.rs`**：
   - 新增点击 `[✕]` 解绑测试：
     - Saved 页点击 `[✕]` 立即清空 `todo_binding`、发出 `Effect::SetPromptPageTodoBinding { binding: None, .. }`、底部 Todo 栏消失、`page_todo_bound` 置 `false`、不切 `RightTab`。
     - Missing 失效绑定态点击 `[✕]` 也能成功解绑。
     - 折叠态点击 `[✕]` 同样可解绑。
   - 更新 `body_hover_has_no_tooltip_while_jump_and_collapse_do`：补充悬停 `[✕]` 命中 `TooltipTarget::PromptTodoUnbind` 且文案为 `"unbind todo"`。
3. **`src/app/markdown/template/tests.rs`**：
   - 新增回归测试覆盖截图场景（缩进子项以中文冒号 `：` / 英文冒号 `:` 结尾 + 非列表续行 `» Thought...`）、顶层字段下非列表缩进正文、以及 `copy_template_content` 与 `clean_template_content` 双路径验证。

---

## 5. 风险与回滚

- **风险 1**：`clean_template_content` 改为仅对 `indent == 0` 生效后，若用户手动写了缩进的子占位空壳（如 `  - SubKey:` 后无内容），将不再被自动清理。这是本次明确确认的预期行为（宁可保留用户缩进正文，绝不误删带冒号的列表项）。
- **风险 2**：Todo 栏从 2 个按钮变为 3 个按钮，分割线右侧多占 4 列（`[✕]─`），较窄面板下标题元信息会比之前提早 4 列降级隐藏优先级/状态；已通过 `limit_x` 取最左按钮左缘保证不会与标题重叠。
- **回滚**：所有改动均无数据库 schema 变更，完全为纯逻辑/UI 改动，可直接回退对应提交。
