# Todo 快捷作用域切换按钮、Prompt Recent 空页过滤与 Move Todo 来源标注设计

- 状态：**已快进合入 `dev`（`fe584a61..762c4a6f`，2026-11-23），Review P1–P3 全部清零，工作树与分支已移除**
- 关联任务：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/task.md`
- 审查报告：`docs/feature/todo-scope-buttons-and-prompt-recent-filter/review.md`
- 日期：2026-11-23
- 范围：
  - **Part A（Todo 工具栏快捷切换）**：`src/app/tooltip.rs`、`src/app/update/todo.rs`、`src/ui/text/todo.rs`、`src/ui/text/tooltip.rs`、`src/ui/tooltip.rs`、`src/ui/right_panel/todo.rs`、`src/event/mouse/press.rs` 及对应测试
  - **Part B（Prompt Recent 空页过滤）**：`src/app/prompt/recent.rs`、`src/app/update/prompt/recent.rs`、`src/app/update/prompt/mod.rs`、`src/app/update/prompt/save.rs`、`src/app/update/editor.rs`、`src/app/update/menu/paste.rs`、`src/app/update/pane.rs`、`src/ui/right_panel/prompt/frame.rs`、`src/event/mouse/press.rs` 及对应测试
  - **Part C（Move Todo 弹窗来源标注）**：`src/app/overlay.rs`、`src/app/update/todo/move_dialog.rs`、`src/ui/text/todo.rs`、`src/ui/overlay/move_todo.rs` 及对应测试

---

## 0. 背景与代码现状核验

在编写设计前，已通过 `codegraph` 与 `codebase-memory-mcp` 核验当前代码库真实实现：

### 0.1 Todo 工具栏现状

1. **工具栏布局（`src/ui/right_panel/todo.rs:64-217`）**：
   - 左侧组 `LEFT_BUTTONS` 仅包含 `[≡]`（`TodoButton::List`，宽 3 列，位于 Todo 面板工具栏**左上角** `bar.x`），列表管理态（`TodoViewMode::ScopeList`）下文案切换为 `[/]`。
   - 右侧组 `RIGHT_BUTTONS` 包含 `[+]`（`TodoButton::New`，宽 3 列）和 `[sort]`（`TodoButton::Sort`，宽 6 列），列表管理态下隐藏；窄屏时按从右向左依次丢弃 `[sort]` → `[+]`，永不丢弃 `[≡]`。
   - 现有 `left_width()` 与 `button_rect_for_mode()` 隐含了“`LEFT_BUTTONS` 只有 1 个按钮”的假设（直接取 `LEFT_BUTTONS[0].1`），扩展左侧组时必须重构为统一几何布局，避免宽度算错或重叠。
2. **作用域状态机（`src/app/state/todo/scope.rs:20-70` & `src/app/update/todo/scope.rs:22-213`）**：
   - `TodoScope` 分为 `Global` 与 `Workspace(PathBuf)`。
   - `TodoScopeMode` 分为 `FollowWorkspace`（跟随 `state.prompt_workspace()` 的 `repo_key()`，无路径则回落 `Global`）、`PinnedGlobal`（钉在 `Global`，侧栏切换工作区不切走）、`ExplicitWorkspace(PathBuf)`（经 `[≡]` 列表显式切入其它工作区）。
   - `desired_workspace_scope(state)` 计算当前 Prompt 所属工作区（已 `[pin]` 时为被钉住的工作区，否则为侧栏激活工作区）对应的目标作用域；无路径返回 `TodoScope::Global`。
   - `enter_todo_scope(state, scope)` 会提交当前编辑、清瞬时状态、切换 `scope_mode` 与 `active_scope`、复位列表态为 `Items`，但**无条件返回 `true`**（即便目标作用域与当前一致也会打断编辑与选区并触发重绘）。
3. **事件与 Tooltip 接线**：
   - `src/event/mouse/press.rs:423-433`（`ScopeList`）与 `:504-507`（`Items`）已完整通过 `todo::button_at` → `update::apply_todo_button` 分派，新增 `TodoButton` 变体后事件层无需加分支。
   - `src/ui/tooltip.rs:138-142` 硬编码了 `[List, New, Sort]` 三元数组，新增按钮必须同步登记，否则悬停无 Tooltip。
   - `src/ui/text/todo/tests.rs` 校验英文 ASCII 文案与 Tooltip 非空 ASCII 规范。

### 0.2 Prompt Recent 现状

1. **派生存取模型（无独立数据库表）**：
   - `src/app/prompt/recent.rs:31-76` 的 `recent_page_rows(panel, live, now_secs)` 遍历当前工作区 `panel.tree.items()` 下的全部已入库页（`page.id.saved().is_some()`），当前编辑页取实时文本 `live`，其余页取已保存正文 `page.content`，按 `updated_at` 降序（同刻按 `page_id` 降序）截断至 `MAX_RECENT_PAGES = 20`。
   - **现状缺陷**：过滤条件只判断 `page.id.saved().is_none()`，完全不判断正文是否为空。因此：
     - 新建 Prompt 或新建页生成的空页（`content == ""`）会直接进入 `recent`；
     - 在某页添加 `&&&` 模板块（自动保存刷新 `updated_at`）后点击删除模板块，页面回到空白（或仅剩换行/空白），再次自动保存刷新 `updated_at`，该空白页不仅仍在 `recent` 中，还会被顶到第一条。
2. **高度/滚动条计数与行列表脱节风险**：
   - `recent_page_count(panel)`（`src/app/prompt/recent.rs:79-91`）目前不接收 `live`，且只统计 `page.id.saved().is_some()`。它有 3 个调用点：
     - `src/ui/right_panel/prompt/frame.rs:217`（`prompt_split`，用于命中测试、抽屉高度、滚动条与正文区裁剪）
     - `src/app/update/pane.rs:862`（`resize_panes`，用于计算 `recent_visible` 并 resize 编辑器视口）
     - `src/app/update/prompt/mod.rs:281`（`clamp_prompt_list_scroll`，用于钳制 `recent_scroll`）
   - 若仅过滤 `recent_page_rows` 而不让 `recent_page_count` 使用完全一致的 `(panel, live)` 过滤逻辑，抽屉高度、滚动条与实际绘制行数会立即错位。
3. **实时空 ↔ 非空切换时的抽屉同步缺失**：
   - 抽屉展开时，鼠标点击上方编辑区里的模板块按钮（`delete_template_block` / `clean_template_block`）、补充块按钮（`delete_supple_block` / `clean_supple_block`）或工具栏撤销/重做（`PromptToolbarButton::Undo` / `Redo`）仍可修改实时正文；
   - 目前这些路径与 `commit_prompt_buffer` 都不会在“空 ↔ 非空”变化时把 `state.prompt_resize_pending` 置为 `true`，且模板块删除未调用 `sync_prompt_recent_selection`，会导致已展开的抽屉保留旧高度或旧高亮下标。
4. **消费方共享单一事实来源**：
   - 底部 `recent` 抽屉（`src/ui/right_panel/prompt/frame.rs` & `src/app/update/prompt/recent.rs`）与侧栏 Agents `Edit title` 弹窗（`src/app/update/agent_title.rs:58` → `prompt_recent_rows_for_workspace`）共用 `recent_page_rows`。

---

## 1. Grill Me 已确认决策汇总

| 编号 | 决策项 | 已确认结论 |
| --- | --- | --- |
| Q1 | Todo 按钮位置、顺序与文案 | 紧贴左上角列表按钮 `[≡]` 右侧（间隔 1 列），顺序为 **`[≡] [global] [cur]`**（右侧维持 `[+] [sort]`）；`ScopeList` 模式下隐藏 `[global]` 和 `[cur]`，仅保留 `[/]` |
| Q2 | 高亮样式与切换语义 | 参考 Prompt 工具栏 `[rec]` 按钮：当前所处作用域用 `style::accent()`（青色高亮），非当前可点击态用 `style::text()`（默认亮白），无有效工作区路径时 `[cur]` 用 `style::muted()`（灰字不可点）。点 `[global]` 切至 `Global`（`PinnedGlobal`）；点 `[cur]` 切至当前 Prompt 所属工作区（`FollowWorkspace`）；已在目标状态时不触发数据重置/不打断编辑 |
| Q3 | Todo 窄屏降级顺序 | 单调递减：**先藏 `[sort]` → 再成对藏掉 `[global] [cur]` → 再藏 `[+]` → 永不丢 `[≡]`**（阈值：全显 ≥29 列、藏 `[sort]` ≥22 列、藏 `[global][cur]` ≥7 列、保底 `[≡]` ≥3 列） |
| Q4 | Prompt Recent 空页判定口径 | 统一按 **`content.trim().is_empty()`** 判定；纯空或仅含空白/换行/制表符的页不进入 `recent`；仍保留未删除模板块（`&&& ...`）或其他可见文本的页正常进入 `recent` |
| Q5 | 空页过滤生效时机与作用范围 | 在 `recent_page_rows` / `recent_page_count` 投影层按实时正文统一过滤：历史空页自动隐藏（无需改库）；删掉模板块变空后**立即**从 `recent` 消失并同步抽屉高度/选中项，空正文仍正常落库保存；Prompt 底部 `recent` 抽屉、高度/滚动条计算与 Agents `Edit title` 弹窗全处一致 |
| Q6 | Move Todo 弹窗来源工作区展示 | 内联于弹窗标题行：**`Move todo · from <scope>`**（`Move todo` 粗体、` · from ` 压暗、`<scope>` 强调色），复用 `todo_scope_label`，不增加弹窗高度；超宽按显示列截断 `<scope>`，短屏（`< 6` 行）跳过标题避免与搜索框重叠 |

---

## 2. 目标与非目标

### 2.1 目标

1. Todo 面板在待办列表模式（`TodoViewMode::Items`）下，在 `[≡]` 右侧提供 `[global]` 与 `[cur]` 两个一键切换作用域的快捷按钮，并支持悬停 Tooltip 与精确窄屏降级。
2. Todo 面板在作用域列表模式（`TodoViewMode::ScopeList`）下自动隐藏 `[global]` 与 `[cur]`（不绘制、不命中、不注册 Tooltip）。
3. Prompt 的 `recent` 列表及其计数在实时态与持久化态下均严格排除空页（`content.trim().is_empty()`），解决“新建空页”和“添加模板块后删除”仍占据 `recent` 的问题。
4. 实时删除/清理模板块、斜杠命令清空、解包空白粘贴芯片或撤销/重做导致当前已入库页在空 ↔ 非空之间切换时，展开中的 `recent` 抽屉立即同步选中项、滚动条与高度，不出现幽灵行或高度滞后。
5. `Move todo` 移动弹窗在标题行明确注明当前待移动条目所属作用域（`Move todo · from <scope>`），并在历史工作区/git 元数据异步回流时自动刷新来源名称。

### 2.2 非目标

- 不修改数据库表结构、不新增 SQLite 迁移（无需改 `SCHEMA_VERSION`）。
- 不阻止空正文落库：`commit_prompt_buffer` 仍会将用户清空/删块后的空正文持久化到 DB，保证重启后不复活旧内容。
- 不改变 Prompt 页列表视图（`PromptMode::Pages`）或树视图（`PromptMode::Tree`）对空白页的展示与“新建页复用已有空白页”规则。
- 不改变 `TodoScopeMode` 的已有生命周期策略（侧栏切换工作区时 `PinnedGlobal` 保持不动、`FollowWorkspace` 自动跟随、`ExplicitWorkspace` 在未 `[pin]` 时恢复跟随）。
- 不新增第三方依赖。

---

## 3. Part A 详细设计：Todo 工具栏 `[global]` 与 `[cur]` 快捷按钮

### 3.1 按钮枚举与英文文案规范

#### 3.1.1 枚举扩展（`src/app/tooltip.rs`）

```rust
/// Todo 工具栏按钮（渲染几何与命中、tooltip 目标共用一份定义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TodoButton {
    List,
    Global,
    Current,
    New,
    Sort,
}
```

#### 3.1.2 文案与 Tooltip 常量（`src/ui/text/todo.rs` & `src/ui/text/tooltip.rs`）

所有用户可见文案遵循项目规范（纯英文 ASCII）：

```rust
// src/ui/text/todo.rs
/// 工具栏按钮。
pub const TODO_LIST_LABEL: &str = "[≡]";
pub const TODO_BACK_LABEL: &str = "[/]";
pub const TODO_GLOBAL_LABEL: &str = "[global]";
pub const TODO_CURRENT_LABEL: &str = "[cur]";
pub const TODO_NEW_LABEL: &str = "[+]";
pub const TODO_SORT_LABEL: &str = "[sort]";

// Tooltip 提示
pub const TODO_TOOLTIP_GLOBAL: &str = "switch to global todos";
pub const TODO_TOOLTIP_CURRENT: &str = "switch to current workspace todos";
```

`src/ui/text/tooltip.rs` 中 `tooltip_hint` 补全两个分支：

```rust
TooltipTarget::TodoButton(button) => match button {
    crate::app::tooltip::TodoButton::List => {
        if state.todo.view_mode() == crate::app::state::todo::TodoViewMode::ScopeList {
            TODO_TOOLTIP_BACK
        } else {
            TODO_TOOLTIP_LIST
        }
    }
    crate::app::tooltip::TodoButton::Global => TODO_TOOLTIP_GLOBAL,
    crate::app::tooltip::TodoButton::Current => TODO_TOOLTIP_CURRENT,
    crate::app::tooltip::TodoButton::New => TODO_TOOLTIP_NEW,
    crate::app::tooltip::TodoButton::Sort => TODO_TOOLTIP_SORT,
},
```

`src/ui/tooltip.rs` 中 `targets()` 同步登记：

```rust
for button in [
    crate::app::tooltip::TodoButton::List,
    crate::app::tooltip::TodoButton::Global,
    crate::app::tooltip::TodoButton::Current,
    crate::app::tooltip::TodoButton::New,
    crate::app::tooltip::TodoButton::Sort,
] {
    if let Some(area) = ui::right_panel::todo::button_rect(view.right_panel, state, button) {
        targets.push((TooltipTarget::TodoButton(button), area));
    }
}
```

> 说明：因为 `targets()` 通过 `button_rect(...)` 查询，当处于 `ScopeList` 模式或窄屏隐藏时，`button_rect` 返回 `None`，Tooltip 自动同步隐藏，渲染/命中/Tooltip 三者严格共享同一份几何。

---

### 3.2 工具栏几何布局与单调窄屏降级（`src/ui/right_panel/todo.rs`）

#### 3.2.1 视觉布局示意

```text
正常宽 (width >= 29):
┌ Prompt │ Todo ─────────────────────┐
│[≡] [global] [cur]        [+] [sort]│
├2026/11/23 · lx-tui───────< 23-29 >─┤

偏窄 (22 <= width < 29):
│[≡] [global] [cur]  [+]│

很窄 (7 <= width < 22):
│[≡]             [+]│

极窄 (3 <= width < 7):
│[≡]  │

列表模式 (TodoViewMode::ScopeList, 任意 width >= 3):
│[/]                                 │
```

#### 3.2.2 精确列宽与阈值公式

各按钮宽度与间隔常量：

- `LIST_WIDTH = 3`（`[≡]` / `[/]`）
- `GLOBAL_WIDTH = 8`（`[global]`）
- `CURRENT_WIDTH = 5`（`[cur]`）
- `NEW_WIDTH = 3`（`[+]`）
- `SORT_WIDTH = 6`（`[sort]`）
- `BUTTON_GAP = 1`

复合宽度常量（全部由基础宽度推导，禁止魔数）：

```rust
/// 快捷作用域双按钮成对总宽：`[global]`(8) + 1 + `[cur]`(5) = 14。
const SCOPE_PAIR_WIDTH: u16 = GLOBAL_WIDTH + BUTTON_GAP + CURRENT_WIDTH;
/// 左侧完整组宽：`[≡]`(3) + 1 + 14 = 18。
const LEFT_WITH_SCOPES_WIDTH: u16 = LIST_WIDTH + BUTTON_GAP + SCOPE_PAIR_WIDTH;
/// 右侧完整组宽：`[+]`(3) + 1 + `[sort]`(6) = 10。
const RIGHT_FULL_WIDTH: u16 = NEW_WIDTH + BUTTON_GAP + SORT_WIDTH;

/// 档位 1（全显）：`[≡] [global] [cur] [+] [sort]` = 18 + 1 + 10 = 29。
const TOOLBAR_FULL_MIN_WIDTH: u16 = LEFT_WITH_SCOPES_WIDTH + BUTTON_GAP + RIGHT_FULL_WIDTH;
/// 档位 2（隐藏 `[sort]`）：`[≡] [global] [cur] [+]` = 18 + 1 + 3 = 22。
const TOOLBAR_WITH_SCOPES_MIN_WIDTH: u16 = LEFT_WITH_SCOPES_WIDTH + BUTTON_GAP + NEW_WIDTH;
/// 档位 3（成对隐藏 `[global] [cur]`）：`[≡] [+]` = 3 + 1 + 3 = 7。
const TOOLBAR_WITH_NEW_MIN_WIDTH: u16 = LIST_WIDTH + BUTTON_GAP + NEW_WIDTH;
```

#### 3.2.3 关键代码：纯几何可见性与定位

用显式 `ToolbarVisibility` 结构体替代原 `right_button_count` + `LEFT_BUTTONS[0].1` 假设，单调性由分支顺序在结构上保证（宽度变小不会让已藏的 `[sort]` 反弹重现）：

```rust
/// 全部工具栏按钮（命中与渲染遍历用，按从左到右视觉顺序排列）。
const BUTTONS: [(TodoButton, u16); 5] = [
    (TodoButton::List, LIST_WIDTH),
    (TodoButton::Global, GLOBAL_WIDTH),
    (TodoButton::Current, CURRENT_WIDTH),
    (TodoButton::New, NEW_WIDTH),
    (TodoButton::Sort, SORT_WIDTH),
];

/// 工具栏可见按钮组合：单调降级 `[sort] → ([global]+[cur]) → [+] → 保留 [≡]`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ToolbarVisibility {
    list: bool,
    scopes: bool,
    new: bool,
    sort: bool,
}

fn toolbar_visibility(width: u16, mode: TodoViewMode) -> ToolbarVisibility {
    let list = width >= LIST_WIDTH;
    if mode == TodoViewMode::ScopeList || !list {
        return ToolbarVisibility {
            list,
            scopes: false,
            new: false,
            sort: false,
        };
    }
    if width >= TOOLBAR_FULL_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: true,
            new: true,
            sort: true,
        }
    } else if width >= TOOLBAR_WITH_SCOPES_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: true,
            new: true,
            sort: false,
        }
    } else if width >= TOOLBAR_WITH_NEW_MIN_WIDTH {
        ToolbarVisibility {
            list: true,
            scopes: false,
            new: true,
            sort: false,
        }
    } else {
        ToolbarVisibility {
            list: true,
            scopes: false,
            new: false,
            sort: false,
        }
    }
}

/// 按指定视图模式计算工具栏按钮矩形；放不下或列表管理态隐藏时返回 None。
pub fn button_rect_for_mode(panel: Rect, mode: TodoViewMode, button: TodoButton) -> Option<Rect> {
    let bar = super::geometry::toolbar_rect(panel)?;
    let vis = toolbar_visibility(bar.width, mode);
    match button {
        TodoButton::List => vis.list.then_some(Rect::new(bar.x, bar.y, LIST_WIDTH, 1)),
        TodoButton::Global => {
            if !vis.scopes {
                return None;
            }
            let x = bar.x.saturating_add(LIST_WIDTH).saturating_add(BUTTON_GAP);
            Some(Rect::new(x, bar.y, GLOBAL_WIDTH, 1))
        }
        TodoButton::Current => {
            if !vis.scopes {
                return None;
            }
            let x = bar
                .x
                .saturating_add(LIST_WIDTH)
                .saturating_add(BUTTON_GAP)
                .saturating_add(GLOBAL_WIDTH)
                .saturating_add(BUTTON_GAP);
            Some(Rect::new(x, bar.y, CURRENT_WIDTH, 1))
        }
        TodoButton::New => {
            if !vis.new {
                return None;
            }
            let right_total = if vis.sort { RIGHT_FULL_WIDTH } else { NEW_WIDTH };
            let x = bar.right().saturating_sub(right_total);
            Some(Rect::new(x, bar.y, NEW_WIDTH, 1))
        }
        TodoButton::Sort => {
            if !vis.sort {
                return None;
            }
            let x = bar.right().saturating_sub(SORT_WIDTH);
            Some(Rect::new(x, bar.y, SORT_WIDTH, 1))
        }
    }
}
```

**几何不变量验证**：
- `bar.width == 29`, `bar.x == 1`, `bar.right() == 30`:
  - `List`: `1..4` (`[≡]`), 空档 `4`
  - `Global`: `5..13` (`[global]`), 空档 `13`
  - `Current`: `14..19` (`[cur]`), 空档 `19`
  - `New`: `20..23` (`[+]`), 空档 `23`
  - `Sort`: `24..30` (`[sort]`)
- `bar.width == 22`, `bar.x == 1`, `bar.right() == 23`:
  - `List`: `1..4`, `Global`: `5..13`, `Current`: `14..19`, 空档 `19`, `New`: `20..23`, `Sort`: `None`
- `bar.width == 21`, `bar.x == 1`, `bar.right() == 22`:
  - `List`: `1..4`, `Global`: `None`, `Current`: `None`, `New`: `19..22`, `Sort`: `None`
- 任何合法宽度下 5 个按钮矩形均严格互不相交、不越界、相邻间隔 ≥ 1 列。

---

### 3.3 状态判定、高亮样式与点击动作（`src/app/update/todo.rs` & `src/ui/right_panel/todo.rs`）

#### 3.3.1 状态真值表

设当前 Prompt 所属工作区（`state.prompt_workspace()`）对应的独立工作区作用域为 `current_ws = current_workspace_todo_scope(state)`（有 `repo_key()` 时为 `Some(TodoScope::Workspace(path))`，无路径占位工作区时为 `None`）。

| 场景 | 当前 `active_scope` | `[global]` 样式 | `[cur]` 样式 | 点 `[global]` 行为 | 点 `[cur]` 行为 |
| --- | --- | --- | --- | --- | --- |
| 普通工作区，正在看当前工作区 | `Workspace(cur)` | `text`（白） | `accent`（青） | 切至 `Global` (`PinnedGlobal`) | 仅聚焦（若已是 `FollowWorkspace` 不重置数据） |
| 普通工作区，正在看全局 | `Global` | `accent`（青） | `text`（白） | 仅聚焦（不打断编辑/选区） | 切至 `Workspace(cur)` (`FollowWorkspace`) |
| 普通工作区，正在看第 3 个工作区 | `Workspace(other)` | `text`（白） | `text`（白） | 切至 `Global` (`PinnedGlobal`) | 切至 `Workspace(cur)` (`FollowWorkspace`) |
| 无路径工作区，正在看全局 | `Global` | `accent`（青） | `muted`（灰/禁用） | 仅聚焦（不打断编辑/选区） | 禁用无响应（不聚焦、不置脏） |
| 无路径工作区，正在看历史工作区 | `Workspace(other)` | `text`（白） | `muted`（灰/禁用） | 切至 `Global` (`PinnedGlobal`) | 禁用无响应（不聚焦、不置脏） |
| 列表模式（`ScopeList`） | 任意 | 隐藏 | 隐藏 | 不命中 | 不命中 |

> 说明：若当前正在编辑某条 Todo 时点击切换到了**不同作用域**，`enter_todo_scope` 会先调用 `commit_todo_edit(state)` 保存当前编辑再切换作用域，不会丢字；若点击的是**当前已激活作用域**按钮，不调用 `enter_todo_scope`，不中断编辑与滚动位置。

#### 3.3.2 关键代码：`app/update/todo.rs`

```rust
/// 当前 Prompt 所属工作区对应的独立工作区 Todo 作用域；无路径（仅能回落 Global）时返回 `None`。
pub fn current_workspace_todo_scope(state: &AppState) -> Option<crate::app::state::todo::TodoScope> {
    match desired_workspace_scope(state) {
        crate::app::state::todo::TodoScope::Workspace(path) => {
            Some(crate::app::state::todo::TodoScope::Workspace(path))
        }
        crate::app::state::todo::TodoScope::Global => None,
    }
}

/// `[global]` / `[cur]` 是否处于当前激活高亮态（与 Prompt 工具栏 `[rec]` 同口径）。
pub fn todo_button_active(state: &AppState, button: TodoButton) -> bool {
    if state.todo.view_mode() != crate::app::state::todo::TodoViewMode::Items {
        return false;
    }
    match button {
        TodoButton::Global => state.todo.active_scope().is_global(),
        TodoButton::Current => current_workspace_todo_scope(state)
            .is_some_and(|scope| *state.todo.active_scope() == scope),
        TodoButton::List | TodoButton::New | TodoButton::Sort => false,
    }
}

/// 工具栏按钮是否可用（与渲染层的置灰口径必须一致）。
pub fn todo_button_enabled(state: &AppState, button: TodoButton) -> bool {
    let items_view = state.todo.view_mode() == crate::app::state::todo::TodoViewMode::Items;
    match button {
        TodoButton::List => true,
        TodoButton::Global => items_view,
        TodoButton::Current => items_view && current_workspace_todo_scope(state).is_some(),
        TodoButton::New => items_view,
        TodoButton::Sort => items_view && state.todo.len() > 1 && !state.todo.is_editing(),
    }
}

/// 工具栏按钮动作。
///
/// 无效按钮**什么都不做**：不聚焦、不置脏、不产生任何状态变化。
/// 有效按钮先隐式聚焦（与点击行同口径），再执行动作。
pub fn apply_todo_button(state: &mut AppState, button: TodoButton) -> bool {
    if !todo_button_enabled(state, button) {
        return false;
    }
    let mut changed = focus_todo(state);
    changed |= match button {
        TodoButton::List => toggle_todo_scope_list(state),
        TodoButton::Global => {
            if state.todo.active_scope().is_global() {
                if *state.todo.scope_mode()
                    == crate::app::state::todo::TodoScopeMode::PinnedGlobal
                {
                    false
                } else {
                    state
                        .todo
                        .set_scope_mode(crate::app::state::todo::TodoScopeMode::PinnedGlobal);
                    true
                }
            } else {
                enter_todo_scope(state, crate::app::state::todo::TodoScope::Global)
            }
        }
        TodoButton::Current => {
            let Some(target) = current_workspace_todo_scope(state) else {
                return changed;
            };
            if *state.todo.active_scope() == target {
                if *state.todo.scope_mode()
                    == crate::app::state::todo::TodoScopeMode::FollowWorkspace
                {
                    false
                } else {
                    state
                        .todo
                        .set_scope_mode(crate::app::state::todo::TodoScopeMode::FollowWorkspace);
                    true
                }
            } else {
                enter_todo_scope(state, target)
            }
        }
        TodoButton::New => begin_todo_edit(state, TodoEditTarget::New),
        TodoButton::Sort => sort_todos(state),
    };
    changed
}
```

#### 3.3.3 关键代码：渲染层样式（`src/ui/right_panel/todo.rs`）

保持 `ui/` 纯只读：直接复用 `crate::app::update::todo_button_enabled` 与 `crate::app::update::todo_button_active`，对齐 `prompt::paint_recent_button` 的 `accent` / `text` 配色：

```rust
fn render_toolbar(panel: Rect, buf: &mut Buffer, state: &AppState) {
    let scope_list = state.todo.view_mode() == TodoViewMode::ScopeList;
    for (button, _) in BUTTONS {
        let Some(rect) = button_rect(panel, state, button) else {
            continue;
        };
        let enabled = crate::app::update::todo_button_enabled(state, button);
        let label = match button {
            TodoButton::List => {
                if scope_list {
                    text::TODO_BACK_LABEL
                } else {
                    text::TODO_LIST_LABEL
                }
            }
            TodoButton::Global => text::TODO_GLOBAL_LABEL,
            TodoButton::Current => text::TODO_CURRENT_LABEL,
            TodoButton::New => text::TODO_NEW_LABEL,
            TodoButton::Sort => text::TODO_SORT_LABEL,
        };
        let button_style = match button {
            TodoButton::Global | TodoButton::Current => {
                if !enabled {
                    style::muted()
                } else if crate::app::update::todo_button_active(state, button) {
                    style::accent()
                } else {
                    style::text()
                }
            }
            TodoButton::List | TodoButton::New | TodoButton::Sort => {
                if enabled {
                    style::accent()
                } else {
                    style::muted()
                }
            }
        };
        // 按原逻辑清格并写入字符...
    }
}
```

---

## 4. Part B 详细设计：Prompt Recent 空页过滤与实时同步

### 4.1 统一过滤规则（`src/app/prompt/recent.rs`）

#### 4.1.1 单一过滤口径

提取两个纯函数 `has_recent_content` 和 `effective_page_content`，让 `recent_page_rows` 和 `recent_page_count` 100% 共享同一判定逻辑：

```rust
/// 页面正文是否具备进入 `recent` 的资格：去首尾空白后非空。
///
/// 覆盖：新建空白页、添加模板块后删除变空、手动清空正文（含仅剩空格/换行/制表符）。
fn has_recent_content(content: &str) -> bool {
    !content.trim().is_empty()
}

/// 读取页面参与 `recent` 投影的有效正文：
/// 当前正在编辑的已入库页优先读实时编辑器正文，其余页读已保存正文。
fn effective_page_content<'a>(
    item_id: i64,
    page: &'a super::PromptPage,
    live: Option<LiveEditor<'a>>,
) -> &'a str {
    match live {
        Some((PromptEditing::Item(live_item), live_page, text))
            if live_item == item_id && live_page == page.id =>
        {
            text
        }
        _ => page.content.as_str(),
    }
}
```

#### 4.1.2 `recent_page_rows` 与 `recent_page_count` 同步更新

```rust
/// 汇总当前工作区全部非空已入库页，按 `updated_at` 倒序（同刻按页 id 倒序），截断到 20 条。
pub fn recent_page_rows(
    panel: &PromptPanel,
    live: Option<LiveEditor<'_>>,
    now_secs: i64,
) -> Vec<RecentPageRow> {
    let mut rows = Vec::new();
    for item in panel.tree.items() {
        for (index, page) in item.pages.iter().enumerate() {
            if page.id.saved().is_none() {
                continue;
            }
            let content = effective_page_content(item.id, page, live);
            if !has_recent_content(content) {
                continue;
            }
            let (_, status) = page_title_status(content);
            let current = matches!(
                live,
                Some((PromptEditing::Item(item_id), page_id, _))
                    if item_id == item.id && page_id == page.id
            );
            rows.push(RecentPageRow {
                item_id: item.id,
                page_id: page.id,
                prompt_name: item.name.clone(),
                page_title: page_display_title(page, index, content),
                status,
                updated_at: page.updated_at,
                time_label: format_relative_time(page.updated_at, now_secs),
                current,
            });
        }
    }
    rows.sort_by(|left, right| {
        right
            .updated_at
            .cmp(&left.updated_at)
            .then_with(|| right.page_id.saved().cmp(&left.page_id.saved()))
    });
    rows.truncate(MAX_RECENT_PAGES);
    rows
}

/// 具备进入 `recent` 资格的非空已入库页总数（与 `recent_page_rows` 使用同一过滤口径）。
///
/// 抽屉几何会按 `MAX_RECENT_PAGES` 截断后再计算高度。
pub fn recent_page_count(panel: &PromptPanel, live: Option<LiveEditor<'_>>) -> usize {
    panel
        .tree
        .items()
        .iter()
        .map(|item| {
            item.pages
                .iter()
                .filter(|page| {
                    page.id.saved().is_some()
                        && has_recent_content(effective_page_content(item.id, page, live))
                })
                .count()
        })
        .sum()
}
```

**关键收益**：
- `recent_page_count(panel, live).min(MAX_RECENT_PAGES) == recent_page_rows(panel, live, now).len()` 成为**严格数学不变量**；
- Agents 标题弹窗（`src/app/update/agent_title.rs:58` → `prompt_recent_rows_for_workspace` → `recent_page_rows`）零额外代码自动获得相同空页过滤；
- 历史数据库中已有空页自动过滤，无需迁移。

---

### 4.2 统一调用点传入 `live`

#### 4.2.1 `src/app/update/prompt/recent.rs`

抽取共用辅助 `prompt_live_editor` 与 `prompt_recent_count`：

```rust
/// 读取指定工作区的实时编辑正文上下文；非当前显示工作区或处于树视图时为 None。
pub(crate) fn prompt_live_editor<'a>(
    state: &'a AppState,
    workspace: usize,
) -> Option<crate::app::prompt::LiveEditor<'a>> {
    let workspace_state = state.workspaces.get(workspace)?;
    let panel = &workspace_state.prompt_panel;
    if workspace != state.prompt_workspace() || panel.mode == PromptMode::Tree {
        return None;
    }
    panel.editing.and_then(|editing| {
        let page = match editing {
            PromptEditing::Item(id) => panel.tree.item(id)?.active_page,
            PromptEditing::Temp(id) => panel.temp(id)?.active_page,
        };
        Some((editing, page, state.prompt.text()))
    })
}

/// 指定工作区的最近页面行；仅当该工作区正在显示时带入实时正文。
pub fn prompt_recent_rows_for_workspace(state: &AppState, workspace: usize) -> Vec<RecentPageRow> {
    let Some(workspace_state) = state.workspaces.get(workspace) else {
        return Vec::new();
    };
    recent_page_rows(
        &workspace_state.prompt_panel,
        prompt_live_editor(state, workspace),
        crate::platform::current_unix_secs(),
    )
}

/// 当前工作区具备进入 `recent` 资格的非空已入库页总数。
pub fn prompt_recent_count(state: &AppState) -> usize {
    let workspace = state.prompt_workspace();
    let Some(workspace_state) = state.workspaces.get(workspace) else {
        return 0;
    };
    crate::app::prompt::recent_page_count(
        &workspace_state.prompt_panel,
        prompt_live_editor(state, workspace),
    )
}
```

#### 4.2.2 全部 3 处 `recent_page_count` 调用点对齐

1. **`src/ui/right_panel/prompt/frame.rs:212-226`（`prompt_split`）**：
   ```rust
   let recent_count = crate::app::prompt::recent_page_count(panel_state, live_editor(state));
   ```
2. **`src/app/update/pane.rs:858-865`（`resize_panes`）**：
   ```rust
   let (recent_open, todo_collapsed) = {
       let panel = &state.prompt_owner().prompt_panel;
       (panel.recent_open, panel.todo_collapsed)
   };
   let recent_count = super::prompt::prompt_recent_count(state);
   ```
3. **`src/app/update/prompt/mod.rs:280-285`（`clamp_prompt_list_scroll`）**：
   ```rust
   // 先于 &mut workspace 借用计算实时 recent 数量，避免借用冲突。
   let recent_len = recent::prompt_recent_count(state).min(MAX_RECENT_PAGES);
   // ...
   if panel.recent_open {
       panel.recent_scroll = panel
           .recent_scroll
           .min(recent_len.saturating_sub(panel.recent_visible.max(1)));
   }
   ```

---

### 4.3 实时空 ↔ 非空转换同步（模板块删除/清理、撤销/重做、自动保存）

#### 4.3.1 问题场景回放

当底部 `recent` 抽屉处于**展开状态**时，用户仍可以：
1. 点击上方编辑区中模板块的 `[delete]` / `[clean]` 按钮（`src/event/mouse/hit.rs:646-666` → `update::delete_template_block` / `clean_template_block`）或补充块的 `[delete]` / `[clean]` 按钮（`src/event/mouse/hit.rs:686-709`）；
2. 点击顶部工具栏的 `[←]` Undo / `[→]` Redo 按钮（`src/event/mouse/press.rs:703-704`）；
3. 通过重新激活的 `/` 命令面板鼠标点选清空指令（`select_slash`）或右键解包纯空白粘贴芯片（`activate_paste_menu` 的 `UnwrapPasteTag`）；
4. 自动保存定时器触发 `commit_prompt_buffer`（`src/app/update/prompt/save.rs:26-110`）。

若上述操作让当前正在编辑的**已入库正式条目页**（`PromptEditing::Item(_)` + `PromptPageId::Saved(_)`；`Temp` 临时提示词永不进入 `recent`，不触发无效重算）从**非空变为纯空**（如删掉唯一的模板块），或从**纯空变为非空**（如点 `[←]` 撤销删除把模板块恢复回来），`recent` 列表长度会实时 ±1。此时必须同步两件事：
- 调用 `sync_prompt_recent_selection(state, recent_target)`，更新 `recent_active`、`recent_scroll` 与 `prompt_recent_hover`（如果减到 0 条，自动清成 `None` / `0` 并展示空态）；
- 置 `state.prompt_resize_pending = true`，让事件循环在下一帧渲染前运行 `resize_panes` 重算抽屉高度与 `recent_visible`（例如从 3 条缩成 2 条，或从 1 条缩成空态 2 行，避免高度与可见条数滞后）。

#### 4.3.2 关键代码：`src/app/update/editor.rs` 与 `src/app/update/menu/paste.rs`

新增紧凑同步辅助函数与工具栏撤销/重做更新入口：

```rust
/// 编辑器实时正文变化后，若当前已入库条目页在空 ↔ 非空之间切换且 recent 抽屉已展开，
/// 立即同步抽屉选中/滚动并请求按新条数重算抽屉高度（`Temp` 不进入 recent，直接跳过）。
pub(super) fn sync_recent_after_live_edit(
    state: &mut AppState,
    before_blank: bool,
    recent_target: Option<(i64, crate::app::prompt::PromptPageId)>,
) {
    let after_blank = state.prompt.text().trim().is_empty();
    if before_blank == after_blank || !super::prompt::prompt_recent_open(state) {
        return;
    }
    if !matches!(
        current_editing_page_key(state),
        Some((_, PromptEditing::Item(_), crate::app::prompt::PromptPageId::Saved(_)))
    ) {
        return;
    }
    super::prompt::sync_prompt_recent_selection(state, recent_target);
    state.prompt_resize_pending = true;
}

/// 包装单步编辑区修改并在空 ↔ 非空切换时同步 recent 抽屉。
fn edit_prompt_with_recent_sync(
    state: &mut AppState,
    edit: impl FnOnce(&mut AppState) -> bool,
) -> bool {
    let before_blank = state.prompt.text().trim().is_empty();
    let recent_target = super::prompt::current_recent_target(state);
    let changed = edit(state);
    if changed {
        sync_recent_after_live_edit(state, before_blank, recent_target);
    }
    changed
}

/// 工具栏 `[←]` 撤销按钮：撤销编辑器、清理 Prompt 选区、按撤销口径对齐绑定 Todo 并同步 recent 抽屉。
pub fn undo_prompt_editor(state: &mut AppState) -> bool {
    let changed = edit_prompt_with_recent_sync(state, |state| {
        let before = state.prompt.revision();
        state.prompt.undo();
        state.prompt.revision() != before
    });
    if changed {
        if super::prompt_selection_range(state).is_some() {
            clear_selection(state);
        }
        super::prompt::sync_bound_todo_for_undo(state);
    }
    changed
}

/// 工具栏 `[→]` 重做按钮：重做编辑器、清理 Prompt 选区、按撤销口径对齐绑定 Todo 并同步 recent 抽屉。
pub fn redo_prompt_editor(state: &mut AppState) -> bool {
    let changed = edit_prompt_with_recent_sync(state, |state| {
        let before = state.prompt.revision();
        state.prompt.redo();
        state.prompt.revision() != before
    });
    if changed {
        if super::prompt_selection_range(state).is_some() {
            clear_selection(state);
        }
        super::prompt::sync_bound_todo_for_undo(state);
    }
    changed
}
```

> 同理，`clean_template_block`、`delete_template_block`、`clean_supple_block`、`delete_supple_block` 均经 `edit_prompt_with_recent_sync` 包装；`apply_editor`、`select_slash` 与 `src/app/update/menu/paste.rs` 的 `MenuCommand::UnwrapPasteTag` 分支均在原地编辑变更后调用 `sync_recent_after_live_edit`。

#### 4.3.3 关键代码：`src/event/mouse/press.rs` 与 `src/app/update/prompt/save.rs`

1. `src/event/mouse/press.rs:703-704`：
   ```rust
   PromptToolbarButton::Undo if editor_view => {
       update::undo_prompt_editor(state);
   }
   PromptToolbarButton::Redo if editor_view => {
       update::redo_prompt_editor(state);
   }
   ```
2. `src/app/update/prompt/save.rs`（`commit_prompt_buffer`）：
   ```rust
   let (before_blank, after_blank) = {
       let Some(page) = state
           .workspaces
           .get_mut(workspace)
           .and_then(|workspace| workspace.prompt_panel.tree.item_mut(id))
           .and_then(|item| item.page_mut(PromptPageId::Saved(page_id)))
       else {
           return;
       };
       if page.content == content && !pending {
           // 内容与库中一致且无未确认保存：直接确认对应修订，避免空转自动保存。
           state.prompt.confirm_saved(revision);
           return;
       }
       let before_blank = page.content.trim().is_empty();
       let after_blank = content.trim().is_empty();
       page.content.clone_from(&content);
       page.touch(now);
       (before_blank, after_blank)
   };
   if workspace == state.prompt_workspace() {
       recent::sync_prompt_recent_selection(state, recent_target);
       if before_blank != after_blank && recent::prompt_recent_open(state) {
           state.prompt_resize_pending = true;
       }
   }
   ```

> 关键点：空正文仍照常发出 `Effect::SavePromptContent` 写库，因此用户“添加模板块 → 自动保存 → 删除模板块”后重启应用，数据库里的正文就是空串，不会复活旧模板块；同时因为 `recent_page_rows` / `recent_page_count` 过滤了空正文，该页绝不会出现在 `recent` 中。

---

## 5. 边界条件与风险矩阵

| 风险 / 边界场景 | 预期行为 | 保障机制 |
| --- | --- | --- |
| Todo 处于 `ScopeList` 模式 | `[global]` / `[cur]` 不渲染、不命中、不注册 Tooltip、`todo_button_enabled` 返回 `false` | `toolbar_visibility` 对 `ScopeList` 直接置 `scopes = false`；`todo_button_enabled` 校验 `items_view` |
| Todo 面板从 29 列缩到 21 列 | `[sort]` 在 <29 列先隐藏；`[global]`/`[cur]` 在 <22 列成对隐藏，`[sort]` 不会反弹 | `toolbar_visibility` 严格阶梯分支 |
| 右侧面板启用 `[pin]` 钉住工作区 A，此时侧栏切到工作区 B | `[cur]` 代表 `state.prompt_workspace()`（即工作区 A）；在 Global 下点 `[cur]` 回到工作区 A | 复用 `desired_workspace_scope(state)`，与 Todo 其余作用域逻辑完全同源 |
| 当前工作区无路径（占位工作区） | `[cur]` 置灰不可点，未聚焦时点击也不聚焦、不置脏；`[global]` 高亮，点击后切为 `PinnedGlobal` 不打断编辑 | `current_workspace_todo_scope` 返回 `None`，`press.rs` 按 `todo_button_enabled` 门控 `focus_todo_from_click`，`apply_todo_button` 同作用域仅调 `set_scope_mode` |
| 正在编辑 Todo 时点当前已激活的 `[global]` 或 `[cur]`（含 `ExplicitWorkspace(cur)`） | 不提交/不中断当前编辑，不重置选区与滚动；若 `scope_mode` 尚未对齐则原地切为 `PinnedGlobal` / `FollowWorkspace` | `apply_todo_button` 同作用域直接原地 `set_scope_mode`，不走 `enter_todo_scope` |
| 正在编辑 Todo 时点另一个作用域按钮 | 先提交当前编辑，再平滑切换作用域 | 调用 `enter_todo_scope`（内部先 `commit_todo_edit`） |
| Prompt 页仅含空格/空行/制表符（如删掉模板块残留 `"\n  \n"`） | 视为“空 prompt”，不进入 `recent` | `content.trim().is_empty()` |
| Prompt 页插入模板块后未等 800ms 自动保存立即删掉 | 删掉瞬间从 `recent` 消失；因内存页仍为空且 `!pending`，自动保存甚至无需空转写库 | `recent_page_rows` 读实时正文 + `commit_prompt_buffer` 原有等值短路 |
| Prompt 页插入模板块 → 等待自动保存 → 再删除模板块 | 删块瞬间从 `recent` 消失；若 `recent` 抽屉开着则同步选中并触发 `prompt_resize_pending`；800ms 后空串正常落库，重启后依然为空且不在 `recent` | `delete_template_block` 调 `edit_prompt_with_recent_sync` + `commit_prompt_buffer` 照常落库 |
| 抽屉打开时全部页被删空（`recent` 从 1 条变 0 条） | `recent_active` 清为 `None`、`recent_scroll` 清为 `0`、抽屉收缩为空态 2 行并显示 `no recent pages` | `sync_prompt_recent_selection` + `prompt_resize_pending = true` + `prompt_split` 使用实时 `recent_page_count` |
| 抽屉打开时编辑 `Temp` 临时提示词空 ↔ 非空切换 | 不触发无意义的 `sync_prompt_recent_selection` 与 `prompt_resize_pending` | `sync_recent_after_live_edit` 守卫 `PromptEditing::Item(_) + PromptPageId::Saved(_)` |
| 侧栏 Agents `Edit title` 弹窗读取 recent 候选 | 不出现空白页 | 共享 `prompt_recent_rows_for_workspace` → `recent_page_rows` |
| `Move todo` 弹窗短屏（`height == 4 \| 5`）或来源名含控制字符/超长 CJK | 短屏跳过标题避免覆盖搜索框；控制字符映射空格不换行；超长名仅截断 `<scope>` 不压右边框 | `render_title` 守卫 `shell.area.height < 6` + `c.is_control()` 归一化 + `text::ellipsize_width` |
| 既有测试中使用 `""` 造测试页验证 recent | 2 个单元测试假设空页进入 recent，需同步更新测试夹具为非空正文并补充空页排除测试 | 见第 6 节影响测试清单 |

---

## 6. 受影响文件与测试清单

### 6.1 生产代码改动文件

1. `src/app/tooltip.rs`：`TodoButton` 新增 `Global`、`Current`
2. `src/ui/text/todo.rs`：新增 `TODO_GLOBAL_LABEL`、`TODO_CURRENT_LABEL`、`TODO_TOOLTIP_GLOBAL`、`TODO_TOOLTIP_CURRENT`、`MOVE_TODO_FROM_PREFIX`
3. `src/ui/text/tooltip.rs`：`tooltip_hint` 补全 `TodoButton::Global`、`TodoButton::Current`
4. `src/ui/tooltip.rs`：`targets()` 登记 `TodoButton::Global`、`TodoButton::Current`
5. `src/app/update/todo.rs`：新增 `current_workspace_todo_scope`、`todo_button_active`，更新 `todo_button_enabled`、`apply_todo_button`（含同作用域原地 `set_scope_mode`）
6. `src/ui/right_panel/todo.rs`：重构工具栏几何为 `ToolbarVisibility` + 5 按钮布局，更新 `render_toolbar` 渲染与 `[rec]` 同款高亮样式
7. `src/app/prompt/recent.rs`：新增 `has_recent_content` / `effective_page_content`，更新 `recent_page_rows` 与 `recent_page_count(panel, live)`
8. `src/app/update/prompt/recent.rs`：新增 `prompt_live_editor`、`prompt_recent_count`
9. `src/app/update/pane.rs`：`resize_panes` 改为调用 `super::prompt::prompt_recent_count(state)`
10. `src/app/update/prompt/mod.rs`：`clamp_prompt_list_scroll` 改为调用 `recent::prompt_recent_count(state)`
11. `src/ui/right_panel/prompt/frame.rs`：`prompt_split` 改为传入 `live_editor(state)` 给 `recent_page_count`
12. `src/app/update/editor.rs`：新增 `sync_recent_after_live_edit`（含 `Item + Saved` 守卫）/ `edit_prompt_with_recent_sync` / `undo_prompt_editor` / `redo_prompt_editor`（清 Prompt 选区 + `sync_bound_todo_for_undo`），接入 `apply_editor`、`select_slash` 及模板块/补充块删清
13. `src/app/update/menu/paste.rs`：`activate_paste_menu` 的 `UnwrapPasteTag` 分支接入 `sync_recent_after_live_edit`
14. `src/event/mouse/press.rs`：Prompt 工具栏 `Undo` / `Redo` 改调 `update::undo_prompt_editor` / `redo_prompt_editor`；Todo 工具栏禁用按钮点击门控 `focus_todo_from_click`
15. `src/app/update/prompt/save.rs`：`commit_prompt_buffer` 在空 ↔ 非空切换且 `recent_open` 时置 `state.prompt_resize_pending = true`
16. `src/app/overlay.rs`：`MoveTodoDialog` 新增 `source_label: String`
17. `src/app/update/todo/move_dialog.rs`：`open_move_todo_dialog` 经 `todo_scope_label` 填充 `source_label`，`refresh_move_todo_targets` 在历史/git 刷新回流时同步更新 `source_label`
18. `src/ui/overlay/move_todo.rs`：改用 `widgets::modal::render_plain` + 自绘 `render_title` 渲染 `Move todo · from <scope>`（`height >= 6` 守卫、控制字符归一化、显示列截断、窄屏退化）

### 6.2 受影响的既有测试与新增回归测试

- **必须适配的既有测试**：
  1. `src/ui/right_panel/todo/tests.rs`：`toolbar_puts_list_on_left_and_actions_on_right`、`toolbar_drops_sort_then_new_keeping_list`（覆盖内宽 38/29/28/22/21/7/6/3 与 `ScopeList`）、`button_hit_matches_button_rect_boundaries`（覆盖全部 5 个按钮边界与间隔空档）
  2. `src/ui/right_panel/tests.rs`：`todo_panel_renders_toolbar_and_placeholder` 补充 `[global]` 与 `[cur]` 的渲染文案与样式断言
  3. `src/ui/text/todo/tests.rs`：`todo_buttons_are_ascii_words` 与 `todo_tooltips_are_non_empty_ascii` 补入新常量
  4. `src/ui/right_panel/todo/scope_list/tests.rs`：`scope_list_tooltips_and_bottom_border_switch_between_views` 补入 `Global`/`Current` 在 `Items` 下可见、在 `ScopeList` 下不可见断言
  5. `src/app/prompt/recent/tests.rs`：`rows_are_capped_at_twenty` 与 `count_includes_only_saved_pages` 改为非空正文并适配 `recent_page_count(&panel, None)` 签名
  6. `src/app/overlay/tests.rs`、`src/ui/overlay/move_todo/tests.rs`：适配 `MoveTodoDialog::new` 新增的 `source_label` 参数
- **新增核心回归测试**：
  1. Todo 工具栏样式、状态机与事件测试（`src/app/update/todo/tests.rs` + `src/ui/right_panel/todo/tests.rs` + `src/event/tests/todo_scope.rs`）：
     - `[cur]` / `[global]` 高亮随 `active_scope` 切换（当前工作区 / 全局 / 第 3 工作区 / 无路径占位工作区置灰禁用）；
     - 无路径工作区点 `[global]` 原地钉住 `PinnedGlobal`、`ExplicitWorkspace(cur)` 编辑中点 `[cur]` 原地回 `FollowWorkspace` 且不打断编辑；
     - 鼠标点击 `[global]` / `[cur]` 切换作用域、`ScopeList` 下同坐标不切换、未聚焦时点击禁用 `[cur]`/`[sort]` 不聚焦不置脏。
  2. Prompt Recent 空页过滤与实时同步测试（`src/app/prompt/recent/tests.rs` + `src/app/update/prompt/recent/tests.rs` + `src/event/tests/prompt_recent.rs`）：
     - 空串与纯空白页不进入 `recent_page_rows` 与 `recent_page_count`；含未删除模板块的页正常进入；
     - “添加模板块 → 自动保存 → 删除模板块 → 再落库 → `[←]` Undo 恢复”全链路；
     - `select_slash` 清空、`UnwrapPasteTag` 解包纯空白芯片、工具栏 Undo/Redo 清 Prompt 选区、`Temp` 临时提示词不触发 `prompt_resize_pending`；
     - Agents `Edit title` 弹窗快照同样排除空页。
  3. Move Todo 来源标注测试（`src/app/update/todo/move_dialog/tests.rs` + `src/ui/overlay/move_todo/tests.rs`）：
     - 已打开工作区（默认项目名与手动改名）、`Global`、历史关闭工作区回流刷新 `source_label`；
     - `Move todo · from <scope>` 三段样式（`strong` / `muted` / `accent`）、超长中英文按显示列截断、窄屏退化为 `Move todo`、`height == 5` 短屏跳过标题不与搜索框碰撞、控制字符/换行归一化。

---

## 7. 补充需求（Part C）：Move Todo 弹窗注明当前所属作用域

### 7.1 数据结构与异步刷新（`src/app/overlay.rs` & `src/app/update/todo/move_dialog.rs`）

- `MoveTodoDialog` 新增 `pub source_label: String` 字段，`ui/overlay/move_todo.rs` 只读 `dialog`，不破坏 `ui/` 与 `AppState` 的隔离边界。
- `open_move_todo_dialog` 经既有 `super::scope::todo_scope_label(state, &source_scope)` 计算来源短名（`Global` / 非 linked 手动改名工作区名 / 项目名 / 历史工作区名 / 兜底目录基名）。
- `refresh_move_todo_targets`（同时被 `apply_workspace_history` 与 `apply_git_refresh` 调用）同步重算 `new_source_label`；即使 `targets` 未变化，只要 `source_label` 变化仍更新字段并返回 `true` 触发重绘。

### 7.2 标题行渲染与边界降级（`src/ui/text/todo.rs` & `src/ui/overlay/move_todo.rs`）

- 新增常量 `pub const MOVE_TODO_FROM_PREFIX: &str = " · from ";`。
- `render_move_todo` 改用 `widgets::modal::render_plain(frame, &shell)` 绘框并由专用 `render_title` 渲染首行多段样式标题，避免增加弹窗高度（独立条目 9..16 行、聚合组 11..18 行均保持不变）：

```rust
fn render_title(frame: &mut Frame<'_>, shell: &widgets::modal::ModalShell, dialog: &MoveTodoDialog) {
    if shell.area.height < 6 || shell.area.width < 4 {
        return;
    }
    let width = shell.area.width.saturating_sub(4);
    let area = Rect::new(shell.area.x + 2, shell.area.y + 1, width, 1);
    let avail = usize::from(width);
    let base_w = text::MOVE_TODO_TITLE.width();
    let prefix_w = text::MOVE_TODO_FROM_PREFIX.width();
    let cleaned: String = dialog
        .source_label
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let source = cleaned.trim();
    let line = if !source.is_empty() && avail > base_w.saturating_add(prefix_w) {
        let max_source = avail - base_w - prefix_w;
        let fitted_source = text::ellipsize_width(source, max_source);
        Line::from(vec![
            Span::styled(text::MOVE_TODO_TITLE, style::strong()),
            Span::styled(text::MOVE_TODO_FROM_PREFIX, style::muted()),
            Span::styled(fitted_source, style::accent()),
        ])
    } else {
        Line::from(Span::styled(
            text::ellipsize_width(text::MOVE_TODO_TITLE, avail),
            style::strong(),
        ))
    };
    frame.render_widget(Paragraph::new(line), area);
}
```

- **短屏防碰撞**：与 `widgets::modal::layout` 的 `area.height >= 6` 预留标题行规则一致，`height < 6` 时 `inner.y == area.y + 1`，跳过标题渲染，不与搜索框重叠。

---

## 8. 验证方案

修改完成后，按项目规范执行精准与完整校验：
1. `cargo fmt --check`
2. `cargo clippy --all-targets -- -D warnings`
3. 针对受影响模块运行定向测试：`cargo test --lib todo`、`cargo test --lib recent`、`cargo test --lib tooltip`、`cargo test --lib right_panel`、`cargo test --lib move_todo`、`cargo test --lib move_dialog`、`cargo test --lib app::overlay::tests`、`cargo test --lib app::update::menu`
4. 交互与视觉外观由用户执行 `cargo run` 最终确认（Agent 不运行交互式 TUI）。
