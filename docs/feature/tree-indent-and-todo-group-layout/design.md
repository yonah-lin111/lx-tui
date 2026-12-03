# `@` 命令面板、左侧 `Agents` 树形缩进与右侧 `Todo` 合并布局统一调整设计文档

> 状态：**已完成实现与验证（待用户确认是否合并至 `dev`）**
> 关联文档：[task.md](task.md)
> 目标目录：`docs/feature/tree-indent-and-todo-group-layout/`

---

## 1. 背景与目标

本次视觉与交互布局调整覆盖 TUI 中三处树形连接符（`├─` / `└─`）与分组排布，旨在统一全界面“二级信息对齐首行内容起点”的视觉节奏，并消除 `Todo` 合并组跨三处视图（Todo 面板主列表、Prompt 底部 Todo 栏、`/addTodo` 展开候选列表）的形态割裂：

1. **`@` 命令面板（`src/ui/right_panel/prompt/`、`src/ui/main_content/lx/`、`src/ui/mention.rs`、`src/ui/widgets/command_panel/`）**：
   - **现状**：`CommandItem::Stacked` 的第 2 行明细目前缩进为 `lead + marker`，紧贴首行图标（`•` / `▸` / `◆` / `●`）正下方；且仅 `Files` / `refDir` Tab 带 `└─ ` 前缀，`Skills` / `MCP` / `Subagents` / `External` Tab 为无连接符的纯描述文本。
   - **目标**：`CommandItem::Stacked` 带图标条目的第 2 行统一右移 2 列对齐到首行名称正下方；同时 `src/ui/mention.rs` 所有 Tab 的非空第 2 行（包括纯描述）统一添加 `└─ ` 前缀，形成全 Tab 一致的视觉结构：
     ```text
     • web.html
       └─ assets
     ◆ grill-me
       └─ Skill · 对架构设计、技术方案和开发计划进行盘问...
     ```
2. **左侧栏 `Agents` 条目（`src/ui/left_panel/agents.rs`、`src/ui/text/workspace.rs`）**：
   - **现状**：首行结构为 `[marker 2列][dot 2列][name]`（例如 `  ○ opencode   [T1 P1]` 或 `❯ ○ opencode   [T1 P1]`），第 2/3 行复用 `text::agent::TREE_BRANCH`（`"  ├─ "`）/ `TREE_LEAF`（`"  └─ "`），仅缩进 2 列，`├─`/`└─` 压在状态圆点 `○` 正下方，与上方 `Workspaces` 树形子项（`├─`/`└─` 对齐父项名称左缘）不一致。
   - **目标**：侧栏 `Agents` 独立使用 4 格前导缩进的树形前缀（`"    ├─ "` / `"    └─ "`），让 `├─`/`└─` 严格对齐首行名称（`opencode`）左缘，不改动 `lx` 聊天工具卡片共用的 `text::agent::TREE_BRANCH` / `TREE_LEAF`：
     ```text
     ❯ ○ opencode   [T1 P1]
         ├─ my title          [⇄]
         └─ wt: feat-x
     ```
3. **右侧 `Todo` 合并布局全链路重构（`src/ui/right_panel/todo/`、`src/ui/right_panel/prompt/todo_bar.rs`、`src/app/prompt/geometry.rs`、`src/ui/right_panel/prompt/panels/slash.rs`、`src/ui/widgets/command_panel/`、`src/app/markdown/slash.rs`、`src/app/state/todo/binding.rs`、`src/app/update/prompt/todo_bind.rs`）**：
   - **现状**：
     - Todo 面板主列表把状态框 `[ ]` 与唯一组级优先级 `P(n)` 放在中间锚点行 `offset == (count - 1) / 2`，所有成员右侧挂 `┌─ / ├─ / └─`；
     - Prompt 底部 Todo 栏正文把合并组画成 `┌─ / ├─ / └─`，无每条独立优先级；
     - `/addTodo` 展开列表把 `[ ] · P1 [current]` 拆成独立首行、下方最多 2 条 `• ` 成员。
   - **目标**：三处视图全面对齐为统一的“首条无 `┌─` + 首行保留组级最高 `P(n)` + 子项 `├─`/`└─` 对齐首条 `P(n)` 且不再重复 `P(n)`”树形结构：
     ```text
     [ ] P1 bug: aaaaa
         ├─ bug: bbbbb
         └─ bug: ccccc
     ```

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属模块 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| 1 | 右侧 `Todo` 主列表 | **状态框锚点与优先级归属** | **`[ ]` 与组级最高 `P(n)` 均移至首条共享整组；子项不展示 `P(n)`** | 状态框 `[ ]` 与组级最高优先级 `P(n)`（`group_priority`，并列取最靠前成员、忽略幽灵行）仅在首条（`offset == 0`）绘制并命中；子项 `├─`/`└─` 位于 `list.x + 6..9`，三条正文全部在 `list.x + 9` 严格同列对齐 |
| 2 | 右侧 `Todo` 主列表 | **折行续行与行内编辑对齐** | **`│  ` 与 `├─`/`└─` 同列，续行紧跟 `│  ` 之后** | 合并组首条与中间条折行续行在 `list.x + 6..9` 画 `│  `，末条画 `   `，所有续行正文统一从 `list.x + 9` 起（与首行正文严格同列）；延迟聚合新建幽灵行不画死 `P(n)` 徽标 |
| 3 | Prompt 底部 Todo 栏 | **分割线与展开正文分工** | **分割线保留 `todo · [ ] · P1`；正文不重复画 `[ ]` 与 `P(n)`，纯树形展示** | 收起与展开态分割线均维持 `todo · [ ] · P1`；展开正文单条保持纯正文居中；合并组去掉首行 `┌─ `，首条 `bug: aaaaa`、子项 `├─ bug: bbbbb` / `└─ bug: ccccc`，折行续行 `│  `/`   `，整体水平居中；树形符不参与鼠标拖选与复制 |
| 4 | Prompt `/addTodo` 列表 | **卡片形态、行数上限与绑定标签** | **取消独立元信息行；首行组级 `P(n)`、子项无 `P(n)`，单条 1–2 行，合并组最多 3 行（超出 `(+N)`）** | 单条直接 `[ ] P1 text [current]`（超宽折 2 行，续行对齐 `P1`）；合并组首行 `[ ] P1 m1 [current]`（组最高优先级）、次行 `    ├─ m2`、三行 `    └─ m3`（成员 `> 3` 时三行末追加 ` (+N)`）；`[current]`/`[bound]` 居首行右端，窄屏先截断首行正文、放不下再省略标签 |
| 5 | `@` 命令面板 & 左侧 `Agents` | **全 Tab 统一 `└─ ` 与缩进对齐** | **`CommandItem::Stacked` 带图标次行右移 2 列 + 全 `@` Tab 非空描述加 `└─ `；侧栏 `Agents` 右移 2 列至 4 空格** | `Files`/`refDir`/`Skills`/`MCP`/`Subagents`/`External` 全部非空次行统一加 `└─ ` 并对齐首行名称左缘；`MENTION_DETAIL_MARGIN` 相应增大以防右端溢裁；侧栏 `Agents` 用专用 4 空格前缀常量，严禁改动 `text::agent::TREE_BRANCH`/`TREE_LEAF` 以免破坏 `lx` 工具卡片 |

---

## 3. 总体架构、模块影响面与 1000 行红线预算

### 3.1 涉及文件与行数预算

经 `wc -l` 实测，所有涉及修改的生产代码文件修改后均严格控制在 **1000 行上限以内**，无需额外拆文件（`src/app/markdown/slash.rs` 当前 959 行，本次仅增约 15 行至 ~974 行，安全留有余量）：

| 文件路径 | 当前行数 | 预计增量 | 变更职责 |
|---|---|---|---|
| `src/ui/mention.rs` | 282 | +20 | `MENTION_DETAIL_MARGIN` 从 `5` 调为 `7`；抽 `format_tree_detail` / `format_tree_path`，让 `file_row`、`folder_row`、`skill_row`、`mcp_row`、`subagent_row`、`external_agent_row` 全部非空次行统一带 `└─ ` 前缀并按扣前缀后的列宽截断 |
| `src/ui/widgets/command_panel.rs` | 822 | +25 | `CommandItem::TreeRow` 结构升级为首行 `[ ] P(n) line0 [tag]` + 可选第 2/3 行（支持行内 `badge` 与 `suffix`）；`panel_width` 对 `CommandItem::Stacked` 计入图标缩进 `icon_indent`；`item_height` 适配新 `TreeRow`（1–3 行） |
| `src/ui/widgets/command_panel/items.rs` | 401 | +70 | `CommandItem::Stacked` 次行缩进增加 `icon_indent`（对齐首行名称）；`tree_row_width` 与 `render_item(TreeRow)` 重写为新合并布局（首行 `[ ]` + `P(n)` + 正文 + 右对齐绑定标签，次/三行 4 格空白 + `├─`/`└─` + `P(n)` + 正文 + 可选 `(+N)`） |
| `src/ui/text/workspace.rs` | — | +6 | 新增侧栏 Agents 专用 4 格缩进树形常量 `AGENT_TREE_BRANCH = "    ├─ "`、`AGENT_TREE_LEAF = "    └─ "`（不污染 `text::agent::TREE_*`） |
| `src/ui/left_panel/agents.rs` | 588 | ±5 | 第 2 行标题与第 3 行 `wt:` 改用 `text::AGENT_TREE_BRANCH` / `text::AGENT_TREE_LEAF`，保持 `[⇄]` 右对齐、hover 与命中区域不变 |
| `src/ui/right_panel/todo.rs` | 777 | +35 | 列几何函数从 `grouped: bool` 升级为按 `DisplayGroupRole`（独立 / 组首 / 组子项 / 幽灵子项）精确计算 `row_priority_x_for`、`row_branch_x`、`row_text_x_for`、`row_cont_x_for`；更新 `status_at`（锚定 `offset == 0`）、`priority_at`（支持任意真实成员独立命中）、`edit_input_char_at`、`edit_input_drag_char_at` |
| `src/ui/right_panel/todo/item.rs` | 747 | +25 | `DisplayGroupRole::is_status_anchor()` 改为 `offset == 0`；新增 `is_group_child()` / `has_next_sibling()`；`group_connector_glyph` 移除 `"┌─ "`，首条首行无连接符、首条与中间条续行 `"│  "`、子项首行 `"├─ "`/`"└─ "`；每个真实成员均渲染自己的 `record.priority`（独立与组内新建幽灵行不画死 `P(n)`）；更新 `render_wrapped_text` 与 `render_edit_item` 传参 |
| `src/app/prompt/geometry.rs` | 430 | +55 | `BoundTodoRow::Item` 新增 `priority: Option<TodoPriority>` 与 `text_offset: u16`（或推导方法），`bound_todo_layout` 针对合并组生成“首条无 `┌─` + 每条自带 `P(n)` + 子项 `├─`/`└─` + 续行 `│  `/`   `”布局，首/续行按不同剩余列宽精准折行 |
| `src/ui/right_panel/prompt/todo_bar.rs` | 629 | +55 | 渲染合并组每条 `P(n)` 徽标（复用 `style::todo_priority_badge` 并在非 Done 时 `cell.reset()` 防底色污染）；`todo_block_start_x`、`render`、`text_pos`、`unit_range_at` 统一走 `row.text_offset()`，确保树形符与 `P(n)` 均不参与拖选与复制 |
| `src/app/state/todo/binding.rs` | 370 | +18 | `TodoBindCandidate` 新增 `member_entries(&self) -> Vec<(TodoPriority, String)>` 导出每条成员各自的优先级与单行文本（保留 `priority()` 返回组最高优先级用于排序/摘要） |
| `src/app/markdown/slash.rs` | 959 | +15 | 新增 `TodoChooserMember { priority: TodoPriority, text: String }`；`TodoChooserEntry` 增加 `members: Vec<TodoChooserMember>`（或在构造处同步填充，兼容现有测试辅助函数） |
| `src/app/update/prompt/todo_bind.rs` | 841 | +12 | `build_todo_chooser_items_for_tab` 使用 `candidate.member_entries()` 填充 `TodoChooserEntry.members` |
| `src/ui/right_panel/prompt/panels/slash.rs` | 409 | +70 | 重写 `SlashInsertion::TodoBind` 到 `SlashRow::TodoTree` 的映射：单条 1–2 行（续行 4 格对齐 `P(n)`）、合并组最多 3 行（首条 `[ ] P0 m1` + `    ├─ P1 m2` + `    └─ P2 m3 (+N)`），按行独立计算正文截断宽度与绑定标签让位 |

> - **数据库 Schema 零变更**：不触碰 `src/db/migration.rs` 与 `SCHEMA_VERSION`。
> - **依赖方向严格合规**：`ui -> app` 只读访问状态与几何；`app` 不引入 `ui`（`TodoChooserMember` 与 `BoundTodoRow` 均只依赖 `crate::db::todo::TodoPriority`）。
> - **零第三方新依赖**，无 `unwrap()` / `expect()`，TUI 用户可见文案保持全英文。

---

## 4. 需求一详细设计：`@` 命令面板缩进与全 Tab `└─ ` 统一

### 4.1 坐标对比（Prompt 有边框 vs lx 无边框）

在 `CommandItem::Stacked`（`src/ui/widgets/command_panel/items.rs`）中，记：
- `lead = usize::from(!borderless)`（Prompt 为 `1`，lx 为 `0`）；
- `marker = marker_width(view)`（Prompt 为 `0`，lx 为 `2` 即 `"❯ "` / `"  "`）；
- `icon_indent = icon.map_or(0, |glyph| glyph.width() + 1)`（有单宽图标 `•`/`▸`/`◆`/`●` 时为 `2`，无图标时为 `0`）。

改造前后对齐关系对比：

```text
[改造前 - Prompt 有边框]       [改造后 - Prompt 有边框]
│  • web.html        │         │  • web.html          │
│  └─ assets         │         │    └─ assets         │
│  ◆ grill-me        │         │  ◆ grill-me          │
│  Skill · 盘问方案  │         │    └─ Skill · 盘问...│

[改造前 - lx 无边框]           [改造后 - lx 无边框]
❯ • web.html                   ❯ • web.html
  └─ assets                        └─ assets
  ◆ grill-me                     ◆ grill-me
  Skill · 盘问方案                 └─ Skill · 盘问方案
```

可以看到：无论有边框（Prompt / Docs）还是无边框（lx 主窗格 / Web / BTW），第 2 行 `└─ ` 的左缘都严格落在 `lead + marker + icon_indent` 列，与第 1 行名称（`web.html` / `grill-me`）完全同列对齐！

### 4.2 关键代码设计

#### 4.2.1 `src/ui/widgets/command_panel/items.rs` 与 `command_panel.rs`

在 `items.rs` 新增统一缩进助手，并在 `CommandItem::Stacked` 渲染与 `command_panel.rs::panel_width` 中共用同一口径：

```rust
// src/ui/widgets/command_panel/items.rs

/// `Stacked` 条目第 2 行相对第 1 行图标的附加缩进宽度（`icon` 宽 + 1 格间隔；无图标为 0）。
pub(super) fn stacked_detail_indent(icon: Option<&str>) -> usize {
    icon.map_or(0, |glyph| glyph.width() + 1)
}
```

渲染 `CommandItem::Stacked` 的第 2 行（`items.rs:321-326`）：

```rust
if !detail.is_empty() {
    let detail_indent = lead + marker + stacked_detail_indent(*icon);
    lines.push(Line::from(vec![
        Span::raw(" ".repeat(detail_indent)),
        Span::styled(*detail, style::muted()),
    ]));
}
```

自适应宽度计算 `panel_width`（`src/ui/widgets/command_panel.rs:651-658`）：

```rust
let detail = items
    .iter()
    .filter_map(|item| match item {
        CommandItem::Stacked { icon, detail, .. } if !detail.is_empty() => {
            Some(items::stacked_detail_indent(*icon) + detail.width())
        }
        _ => None,
    })
    .max()
    .unwrap_or(0);
```

> **回归检查**：`src/ui/right_panel/todo/type_panel.rs` 是除 `mention.rs` 外唯一使用 `CommandItem::Stacked` 的模块，其所有条目 `detail: ""`，受 `if !detail.is_empty()` 保护，宽度与渲染零受影响。

#### 4.2.2 `src/ui/mention.rs` 全 Tab 统一 `└─ ` 与列宽余量

1. 将 `MENTION_DETAIL_MARGIN` 从 `5` 调整为 `7`：
   - Prompt 有边框：左右边框 `2` + 左内边距 `1` + `lead 1` + `icon_indent 2` + 右留白/滚动条余量 `1` = `7`；
   - lx 无边框：`marker 2` + `icon_indent 2` + 滚动条/右侧安全余量 `1..=3` ≤ `7`。
2. 抽取两个纯格式化助手，确保 `file_row`、`folder_row`、`skill_row`、`mcp_row`、`subagent_row`、`external_agent_row` 全部走统一口径：

```rust
// src/ui/mention.rs

/// 父目录/描述明细相对面板宽度的留白（外框/标记 + 左侧内边距 + 图标对齐 2 列 + 滚动条余量）。
pub const MENTION_DETAIL_MARGIN: usize = 7;

/// 为路径类明细加 `└─ ` 前缀并按中间省略截断。
fn format_tree_path_detail(path: &str, detail_width: usize) -> String {
    let prefix = format!("{} ", text::WORKSPACE_TREE_LAST);
    let body_width = detail_width.saturating_sub(prefix.width());
    format!("{prefix}{}", text::ellipsize_middle(path, body_width))
}

/// 为纯描述类明细加 `└─ ` 前缀并按尾部截断（空串返回空串）。
fn format_tree_text_detail(body: &str, detail_width: usize) -> String {
    if body.is_empty() {
        return String::new();
    }
    let prefix = format!("{} ", text::WORKSPACE_TREE_LAST);
    let body_width = detail_width.saturating_sub(prefix.width());
    format!("{prefix}{}", text::truncate_to_width(body, body_width))
}
```

- `file_row`：非空 `directory` 调用 `format_tree_path_detail(directory, detail_width)`（根目录文件 `directory.is_empty()` 保持单行无明细）。
- `folder_row`：调用 `format_tree_path_detail(path, detail_width)`。
- `skill_row` / `mcp_row` / `subagent_row` / `external_agent_row`：均将原 `text::truncate_to_width(&detail, detail_width)` 替换为 `format_tree_text_detail(&detail, detail_width)`。
  - 注意 `external_agent_row` 第 263 行的 `label` 截断保持 `text::truncate_to_width(&label, detail_width.saturating_add(2))`（因为 `label` 自身没有额外的 2 列 `detail` 缩进），避免极窄屏下首行名称被多截 2 列。

---

## 5. 需求二详细设计：左侧栏 `Agents` 条目树形缩进调整

### 5.1 隔离常量，保护 `lx` 工具卡片

通过全仓检索确认：`text::agent::TREE_BRANCH`（`"  ├─ "`）与 `text::agent::TREE_LEAF`（`"  └─ "`）被 `src/ui/main_content/lx/history/tool/`（文件 diff、命令卡片、MCP 卡片、计划卡片）广泛引用，绝不能直接修改它们。

在 `src/ui/text/workspace.rs` 中新增侧栏 `Agents` 专用前缀常量：

```rust
// src/ui/text/workspace.rs

/// 左侧栏 Agents 第 2 行（存在第 3 行 worktree 时）树形分支前缀：4 格缩进，与首行 Agent 名称左缘对齐。
pub const AGENT_TREE_BRANCH: &str = "    ├─ ";
/// 左侧栏 Agents 末行（标题或 worktree 行）树形收口前缀：4 格缩进，与首行 Agent 名称左缘对齐。
pub const AGENT_TREE_LEAF: &str = "    └─ ";
```

### 5.2 列对齐关系与 `src/ui/left_panel/agents.rs` 改动

首行固定前缀列宽：`marker`（`"❯ "` 或 `"  "`，2 列）+ `dot`（`"○ "` 或 `"● "`，2 列）= **4 列**，因此 Agent 名称自第 4 列开始。

将 `src/ui/left_panel/agents.rs` 中第 2 行与第 3 行的树形前缀替换为新常量：

```rust
// src/ui/left_panel/agents.rs:514-520
let has_worktree = item.worktree.is_some();
let prefix = if has_worktree {
    text::AGENT_TREE_BRANCH
} else {
    text::AGENT_TREE_LEAF
};
```

```rust
// src/ui/left_panel/agents.rs:559-561
if let Some(worktree) = item.worktree.as_deref() {
    let wt_prefix = text::AGENT_TREE_LEAF;
    let wt_label = text::AGENT_WORKTREE_PREFIX;
```

渲染效果（含 2 行态、3 行 worktree 态、`[⇄]` 同步图标与未激活态）：

```text
列: 0123456789...
    ❯ ○ opencode   [T1 P1]
        └─ (no title)
      ● claude     [T2 P1]
        ├─ Fix bug       [⇄]
        └─ wt: feat-auth
```

### 5.3 宽度截断、Hover 与命中验证

- `prefix_w = prefix.width()` 自动从 `5` 变为 `7`（`4 空格 + 2 框线 + 1 空格`）；
- 第 3 行 `fixed_w = wt_prefix.width() + wt_label.width()` 自动从 `9` 变为 `11`（`7 + "wt: "(4)`）；
- 侧栏最小展开宽为 18 列（内容 16 列，带滚动条 15 列）：
  - 第 2 行带 `[⇄]` 时 `prefix_w(7) + icon_w(3) + gap_w(1) = 11 <= 15`，仍留 4–5 列展示标题，极窄时既有 `else if width >= icon_w` 降级逻辑完整保留 `[⇄]`；
  - 第 3 行 `11 <= 15` 仍可显示短 worktree 名，窄于 11 列时既有 `else` 回退截断逻辑照常工作；
- 鼠标命中（`agent_item_index_at`、`agent_sync_at`）按整行高度与右缘 `icon_w` 计算，与左侧前缀缩进解耦，无需改命中逻辑；
- 同步更新 `src/ui/left_panel/tests/` 中引用旧 2 格 `TREE_LEAF` 断言的用例，改为验证 4 格 `AGENT_TREE_LEAF` / `AGENT_TREE_BRANCH` 且 `└` 与 `opencode` 首字符同列。

---

## 6. 需求三详细设计：右侧 `Todo` 合并布局全链路重构

### 6.1 子模块 A：Todo 面板主列表（`src/ui/right_panel/todo.rs` & `todo/item.rs`）

#### 6.1.1 精确列坐标体系

以 `list.x` 为 0 列基准，各行类型的列分配表如下（每行行首均为 1 列 `❯`/` ` + 1 列间隔 = 2 列）：

| 行类型 | 列 0–1 | 列 2–5（4 列） | 列 6–8（3 列） | 列 9–11（3 列） | 列 12+ |
|---|---|---|---|---|---|
| **单条 · 首行** | `❯ ` | `[ ] ` | `P1 ` | 正文起（`text_x = 9`） | 正文 |
| **单条 · 续行** | `  ` | `    ` | 正文起（`cont_x = 6`） | 正文 | 正文 |
| **合并组 · 首条（`offset == 0`）· 首行** | `❯ ` | `[ ] ` | `P0 ` | 正文起（`text_x = 9`） | 正文 |
| **合并组 · 首条（`offset == 0`）· 续行** | `  ` | `    ` | `│  ` | 正文起（`cont_x = 9`） | 正文 |
| **合并组 · 中间子项（`0 < offset < count - 1`）· 首行** | `  ` | `    ` | `├─ ` | `P1 ` | 正文起（`text_x = 12`） |
| **合并组 · 中间子项 · 续行** | `  ` | `    ` | `│  ` | 正文起（`cont_x = 9`） | 正文 |
| **合并组 · 末项（`offset == count - 1`）· 首行** | `  ` | `    ` | `└─ ` | `P2 ` | 正文起（`text_x = 12`） |
| **合并组 · 末项 · 续行** | `  ` | `    ` | `   ` | 正文起（`cont_x = 9`） | 正文 |
| **合并组 · 新建幽灵子项（`edit.target == None`）· 首行** | `❯ ` | `    ` | `├─ ` / `└─ ` | 正文起（`text_x = 9`，无死 `P(n)`） | 正文 |
| **合并组 · 新建幽灵子项 · 续行** | `  ` | `    ` | `│  ` / `   ` | 正文起（`cont_x = 9`） | 正文 |

> **关键不变量**：
> 1. 独立新建幽灵行（`Single` + `target.is_none()`）与组内新建幽灵子项（`Member { offset >= 1 }` + `target.is_none()`）都不画不可点击的死 `P(n)` 徽标：
>    - 独立新建幽灵行保持原行为：首行 `text_x = 9`（保留与单条 `[ ]    new todo` 一致），或注意组内新建幽灵子项紧跟 `└─ ` 从列 9 开始写 `new todo`（与上行正文对齐，不留空洞）。
>    - 延迟聚合预演（对单条按 `Ctrl+Enter` 在其下方新建幽灵行）：原单条作为 `offset == 0` 留在列 2/6/9 原地不动，零视觉抖动；下方幽灵行直接呈现 `    └─ new todo`！
> 2. 既有条目进入行内编辑态（`edit.target.is_some()`）保留该条目自己的 `P(n)` 徽标，列坐标与非编辑态 100% 一致，双击进入编辑零跳动。

#### 6.1.2 `DisplayGroupRole` 与连接符函数重构（`src/ui/right_panel/todo/item.rs`）

```rust
// src/ui/right_panel/todo/item.rs

impl DisplayGroupRole {
    /// 是否属于聚合组子项（`count >= 2`）。
    pub(super) fn is_grouped(self) -> bool {
        matches!(self, Self::Member { .. })
    }

    /// 是否承载整组唯一的状态框 `[ ]`：单条恒为真；聚合组固定锚定在首条（`offset == 0`）。
    pub(super) fn is_status_anchor(self) -> bool {
        match self {
            Self::Single => true,
            Self::Member { offset, .. } => offset == 0,
        }
    }

    /// 是否属于聚合组的非首条子项（`offset >= 1`，承载 `├─ ` / `└─ `）。
    pub(super) fn is_group_child(self) -> bool {
        matches!(self, Self::Member { offset, .. } if offset > 0)
    }
}

/// 聚合组各行位于 `list.x + 6..list.x + 9` 的 3 列树形连接符（首条首行留给 `P(n)`，返回 `None`）。
pub(super) fn group_connector_glyph(
    offset: usize,
    count: usize,
    line_offset: usize,
) -> Option<&'static str> {
    if line_offset > 0 {
        return Some(if offset + 1 < count { "│  " } else { "   " });
    }
    if offset == 0 {
        None
    } else if offset + 1 < count {
        Some("├─ ")
    } else {
        Some("└─ ")
    }
}
```

#### 6.1.3 列坐标与独立优先级命中重构（`src/ui/right_panel/todo.rs`）

```rust
// src/ui/right_panel/todo.rs

/// 条目是否绘制独立优先级徽标：独立或组内新建幽灵行（无持久化条目）不画死徽标，其余真实成员一律绘制。
pub(super) fn item_has_priority_badge(state: &AppState, display: usize) -> bool {
    let ghost = state
        .todo
        .editing()
        .filter(|edit| edit.target.is_none())
        .map(|edit| edit.at);
    ghost != Some(display)
}

/// 某行 `P(n)` 徽标的起始列：单条与组首位于 `list.x + 6`，组非首条子项位于 `list.x + 9`（紧跟 `├─ ` / `└─ `）。
pub(super) fn row_priority_x_for(list: Rect, role: item::DisplayGroupRole) -> u16 {
    if role.is_group_child() {
        row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH)
    } else {
        row_priority_x(list)
    }
}

/// 某行树形连接符起始列（`list.x + 6`，与单条/组首的 `P(n)` 同列）。
pub(super) fn row_branch_x(list: Rect) -> u16 {
    row_priority_x(list)
}

/// 某行正文首行起始列：
/// - 单条与组首：`list.x + 9`（`❯ `[2] + `[ ] `[4] + `P0 `[3]）；
/// - 组子项（带 `P(n)`）：`list.x + 12`（`  `[2] + `    `[4] + `├─ `[3] + `P1 `[3]）；
/// - 组内新建幽灵子项（无 `P(n)`）：`list.x + 9`（紧跟 `├─ ` / `└─ `）。
pub(super) fn row_text_x_for(list: Rect, role: item::DisplayGroupRole, has_badge: bool) -> u16 {
    if role.is_group_child() {
        let after_branch = row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH);
        if has_badge {
            after_branch.saturating_add(PRIORITY_WIDTH).saturating_add(1)
        } else {
            after_branch
        }
    } else {
        row_priority_x(list).saturating_add(PRIORITY_WIDTH).saturating_add(1)
    }
}

/// 某行折行续行（`offset > 0`）起始列：
/// - 单条：`list.x + 6`（对齐 `P1`）；
/// - 聚合组（首条与子项统一）：`list.x + 9`（紧跟列 6..9 的 `│  ` / `"   "`）。
pub(super) fn row_cont_x_for(list: Rect, role: item::DisplayGroupRole) -> u16 {
    if role.is_grouped() {
        row_branch_x(list).saturating_add(GROUP_BRANCH_WIDTH)
    } else {
        row_priority_x(list)
    }
}
```

`priority_at` 改为支持任意真实成员的独立命中（返回被点击成员自身的 `display` 下标，直接交由既有 `click_todo_priority(state, display)` 单独循环该条优先级）：

```rust
// src/ui/right_panel/todo.rs

/// 命中某行的优先级徽标区域（返回被点击条目的显示下标；幽灵行与续行不命中）。
pub fn priority_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<usize> {
    let layout = layout_visible_items(panel, state);
    if !layout.list.contains((column, row).into()) {
        return None;
    }
    let item = layout.item_at(row)?;
    if row != item.y || !item_has_priority_badge(state, item.display) {
        return None;
    }
    let px = row_priority_x_for(layout.list, item.role);
    if column < px || column >= px.saturating_add(PRIORITY_WIDTH) {
        return None;
    }
    Some(item.display)
}
```

#### 6.1.4 `row_view` 与 `render_item` 关键变更（`src/ui/right_panel/todo/item.rs`）

- `row_view`：
  - 不再调用 `group_priority(...)` 覆盖每条的优先级，改为直接取 `record.priority`（幽灵行填 `TodoPriority::default()` 且 `has_badge = false`）；
  - 删除已不再需要的 `group_priority` 死代码（遵守实用主义与最小修改，不留僵尸代码，避免 clippy `dead_code` 告警）。
- `render_item`：
  - 状态框 `[ ]` 仍受 `if row.role.is_status_anchor()` 控制，现自然只绘制在单条或合并组第 1 条（`offset == 0`）；
  - 树形连接符循环调用 `if let Some(glyph) = group_connector_glyph(offset, count, line_offset)` 写入 `row_branch_x(list)`（列 6..9）；
  - 优先级徽标改为：
    ```rust
    if row.has_badge {
        render_priority_badge(
            buf,
            list,
            row_priority_x_for(list, row.role),
            item.y,
            row.priority,
            row.status,
        );
    }
    ```
  - `render_wrapped_text` 与 `render_edit_item` 接收 `(row.role, row.has_badge)`，调用更新后的 `row_text_x_for` / `row_line_x_for` / `text_width_for` / `cont_width_for`。
- `viewport_metrics`、`layout_visible_items`、`edit_input_char_at`、`edit_input_drag_char_at`（`todo.rs`）：同步改为传入 `(role, has_badge)`，保证行高测量、滚动计算、点击光标定位与拖拽选区 100% 同源！

> **行为联动确认**：
> - `src/app/update/todo.rs::click_todo_priority(state, display)` 原本就是按 `display` 定位单条并调用 `state.todo.cycle_priority(index)` + `Effect::SaveTodo { record }`，无需改动更新逻辑即可完美实现每条独立切换优先级！
> - `src/app/update/todo/tests/grouping.rs` 等既有测试中若有断言“非锚点行点击优先级无效 / 组内统一用最高优先级”，将在实现阶段同步更新为新契约。

---

### 6.2 子模块 B：Prompt 编辑区底部 Todo 栏（`src/app/prompt/geometry.rs` & `src/ui/right_panel/prompt/todo_bar.rs`）

#### 6.2.1 视觉效果与列宽模型

```text
[单条绑定（不变）]
├─ todo · [ ] · P1 ────[✕]─[↗]─[▼]─┤
            bug: aaaaa

[合并组绑定（新布局）]
├─ todo · [ ] · P0 ────[✕]─[↗]─[▼]─┤
         P0 bug: aaaaa 很长换行时
         │  第一条续行紧跟竖线
         ├─ P1 bug: bbbbb 很长换行时
         │  第二条续行紧跟竖线对齐 P1
         └─ P2 bug: ccccc 很长换行时
            末条续行无竖线对齐 P2
```

在 `src/app/prompt/geometry.rs` 中扩展 `BoundTodoRow::Item`：

```rust
// src/app/prompt/geometry.rs

/// 合并组内优先级徽标 + 间隔的固定列宽（`"P0 "` = 3 列）。
pub const PROMPT_TODO_PRIORITY_WIDTH: u16 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundTodoRow {
    Item {
        text: String,
        status: TodoStatus,
        /// 仅合并组各成员首行携带自身优先级徽标；单条与所有续行为 `None`。
        priority: Option<TodoPriority>,
        grouped: bool,
        /// 位于块左缘 `block_x` 的 3 列树形连接符（`""` / `"├─ "` / `"└─ "` / `"│  "` / `"   "`）。
        branch: &'static str,
        hard_break: bool,
        item_index: usize,
        prefix_offset: Option<usize>,
    },
    Missing,
}

impl BoundTodoRow {
    /// 正文起点相对内容块左缘 `block_x` 的列偏移（覆盖 `branch` 与 `priority` 徽标，选区与复制自动排除）。
    pub fn text_offset(&self) -> u16 {
        match self {
            Self::Missing => 0,
            Self::Item {
                branch, priority, ..
            } => {
                let branch_w = if branch.is_empty() {
                    0
                } else {
                    PROMPT_TODO_GROUP_BRANCH_WIDTH
                };
                let badge_w = if priority.is_some() {
                    PROMPT_TODO_PRIORITY_WIDTH
                } else {
                    0
                };
                branch_w.saturating_add(badge_w)
            }
        }
    }
}
```

#### 6.2.2 折行算法升级（`src/app/prompt/geometry.rs`）

原 `wrap_todo_lines(&record.text, text_w, max_rows)` 首行与续行等宽；现在合并组子项（`member_idx >= 1`）首行前面占 `branch(3) + priority(3) = 6` 列，续行只占 `branch(3) = 3` 列！
新增 `wrap_todo_lines_indented(text, first_w, cont_w, max_rows)`（逻辑行首行按 `first_w` 折行，后续软折行与 `\n` 后续逻辑行按 `cont_w` 折行，保持与现有 `wrap_todo_lines` 的 `\n` 保留、`hard_break` 与 `prefix_offset` 语义完全一致）：
- **单条 Todo**：`first_w = cont_w = width - 1`（`PROMPT_TODO_TEXT_OFFSET = 1`），零变化；
- **合并组 · 首条（`member_idx == 0`）**：
  - 首行：`branch = ""`, `priority = Some(record.priority)` → `text_offset = 3`；
  - 续行：`branch = if count > 1 { "│  " } else { "   " }`, `priority = None` → `text_offset = 3`；
  - `first_w = cont_w = width - 1 - 3`；
- **合并组 · 子项（`member_idx >= 1`）**：
  - 首行：`branch = if member_idx + 1 < count { "├─ " } else { "└─ " }`, `priority = Some(record.priority)` → `text_offset = 6`；
  - 续行：`branch = if member_idx + 1 < count { "│  " } else { "   " }`, `priority = None` → `text_offset = 3`；
  - `first_w = width - 1 - 6`，`cont_w = width - 1 - 3`。

#### 6.2.3 绘制、居中与拖选隔离（`src/ui/right_panel/prompt/todo_bar.rs`）

1. **水平居中起始列 `todo_block_start_x`**：
   ```rust
   let max_width = rows
       .iter()
       .filter_map(|row| match row {
           BoundTodoRow::Item { text, .. } => {
               Some(usize::from(row.text_offset()).saturating_add(text.width()))
           }
           BoundTodoRow::Missing => None,
       })
       .max()
       .unwrap_or(0);
   ```
2. **行绘制（`render`）**：
   - 若 `!branch.is_empty()`：在 `block_x` 绘制 `branch`（样式 `style::todo_group_connector(*status)`）；
   - 若 `let Some(prio) = *priority`：在 `badge_x = block_x + (if branch.is_empty() { 0 } else { 3 })` 逐格绘制 `prio.as_str()`（样式 `style::todo_priority_badge(prio, *status)`，非 `Done` 先 `cell.reset()` 防止背景色残留，与 Todo 面板 `render_priority_badge` 视觉完全同款）；
   - 正文在 `text_x = block_x + visual.text_offset()` 调用既有 `paint_body_row(...)`（继续支持 `<type>:` 跨软折行着色与选区反显）。
3. **选区坐标换算与复制**：
   - `text_pos` 与 `unit_range_at` 统一把 `let text_x = block_x.saturating_add(row.text_offset());` 替代原先的 `if *grouped { +3 } else { 0 }`；
   - 点击/拖拽落在 `branch` 或 `P(n)` 徽标列上时，`column < text_x` 自动吸附到正文列 0（单字符模式）或返回 `None` 清选区（词/行模式），绝不会把 `P0` 或 `├─` 纳入选区或剪贴板！

---

### 6.3 子模块 C：Prompt `/addTodo` 展开列表（`TodoChooser`）

#### 6.3.1 数据层：携带每条成员独立优先级

1. `src/app/state/todo/binding.rs`：
   ```rust
   /// 供 `/addTodo` 选择器展示的各成员 `(优先级, 单行文本)` 列表。
   pub fn member_entries(&self) -> Vec<(TodoPriority, String)> {
       match self {
           Self::Item { record, .. } => vec![(record.priority, single_line(&record.text))],
           Self::Group { records, .. } => records
               .iter()
               .map(|r| (r.priority, single_line(&r.text)))
               .collect(),
       }
   }
   ```
2. `src/app/markdown/slash.rs`：
   ```rust
   /// `/addTodo` 单个成员的展示快照（优先级 + 单行文本）。
   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct TodoChooserMember {
       pub priority: crate::db::todo::TodoPriority,
       pub text: String,
   }

   #[derive(Debug, Clone, PartialEq, Eq)]
   pub struct TodoChooserEntry {
       pub binding: crate::db::PromptTodoBinding,
       pub status: crate::db::todo::TodoStatus,
       /// 组级最高优先级（兼容摘要与单条回退）。
       pub priority: crate::db::todo::TodoPriority,
       /// 单条为 1 项，聚合组为各成员（顺序与 Todo 面板一致）。
       pub members: Vec<TodoChooserMember>,
       pub bind_state: TodoBindState,
   }
   ```
   （同步更新 `src/app/update/prompt/todo_bind.rs::build_todo_chooser_items_for_tab` 与相关单元测试构造器。）

#### 6.3.2 通用面板组件 `CommandItem::TreeRow` 升级

在 `src/ui/widgets/command_panel.rs` 中将 `CommandItem::TreeRow` 升级为结构化的“首行 + 可选最多 2 条续/子行”模型（总高 1–3 行）：

```rust
// src/ui/widgets/command_panel.rs

/// `TreeRow` 中第 2/3 行的结构化内容（单条折行续行或聚合组子成员行）。
#[derive(Debug, Clone, Copy)]
pub struct TreeSubLine<'a> {
    /// 行首固定前缀（单条续行 `"    "`；聚合组子项 `"    ├─ "` / `"    └─ "`）。
    pub prefix: &'a str,
    /// 可选子成员优先级徽标（单条续行为 `""`，聚合组子项为 `"P0"`..`"P3"`）。
    pub badge: &'a str,
    pub badge_style: Style,
    pub text: &'a str,
    /// 可选尾部溢出提示（如 `" (+2)"`，无溢出为 `""`）。
    pub suffix: &'a str,
}

// CommandItem::TreeRow
TreeRow {
    status: &'a str,
    status_style: Style,
    /// 已绑定时状态框左右方括号 `[` / `]` 的高亮样式（橙色）；未绑定为 `None`。
    bracket_style: Option<Style>,
    badge: &'a str,
    badge_style: Style,
    /// 第 1 行正文（紧跟 `[ ] P(n) `）。
    line1: &'a str,
    /// 第 1 行右端可选绑定标签（`"[current]"` / `"[bound]"`，未绑定为空串 `""`）。
    bind_tag: &'a str,
    bind_tag_style: Style,
    /// 可选第 2 行（单条折行续行，或合并组第 2 成员）。
    sub1: Option<TreeSubLine<'a>>,
    /// 可选第 3 行（合并组第 3 成员，超出 3 成员时带 `suffix: " (+N)"`）。
    sub2: Option<TreeSubLine<'a>>,
    prefix_style: Style,
    text_style: Style,
    suffix_style: Style,
}
```

- **卡片高度 `item_height`**：`1 + u16::from(sub1.is_some()) + u16::from(sub2.is_some())`（单条 1–2 行，2 成员组 2 行，3+ 成员组 3 行）。
- **卡片宽度 `tree_row_width`**（`items.rs`）：
  - 首行宽：`w0 = status.width() + 1 + badge.width() + 1 + line1.width() + (if bind_tag.is_empty() { 0 } else { 1 + bind_tag.width() })`；
  - 子行宽：`sub_width(sub) = sub.prefix.width() + (if sub.badge.is_empty() { 0 } else { sub.badge.width() + 1 }) + sub.text.width() + sub.suffix.width()`；
  - 返回 `Some(w0.max(w1).max(w2))`。
- **绘制（`items.rs::render_item`）**：
  - 首行：`[lead][marker][status(含可选橙色方括号)] [badge] [line1] [pad][bind_tag]`；
    - 其中若 `bind_tag` 非空且首行可用宽度充足（`avail_after_badge >= min_line1(4) + 1 + tag_w`），将 `line1` 截断到 `avail - tag_w - 1` 并右对齐绘制 `bind_tag`；若极端窄屏放不下 `4 + 1 + tag_w`，则省略 `bind_tag` 把全部剩余列宽留给 `line1`；
  - 子行（`sub1` / `sub2`）：`[lead][marker][sub.prefix(prefix_style)][可选 sub.badge(sub.badge_style) + " "][sub.text(text_style)][可选 sub.suffix(suffix_style)]`。
  - 注意：`Paragraph::new(lines).style(row_style)` 在有边框模式高亮选中项时会叠加 `overlay_selection()` 底色；对于未完成条目的 `badge`（带专属底色），保留 `Span::styled(badge, badge_style)` 显式前景/底色，与既有 `TreeRow` 行为完全一致。

#### 6.3.3 `src/ui/right_panel/prompt/panels/slash.rs` 映射逻辑

前缀常量定义（相对 `[ ]` 左缘偏移 4 列，即 `[ ] ` 正好 4 列）：
- `TODO_CHOOSER_CHILD_MIDDLE = "    ├─ "`（7 列）
- `TODO_CHOOSER_CHILD_LAST = "    └─ "`（7 列）
- `TODO_CHOOSER_SINGLE_CONT = "    "`（4 列，单条第 2 行对齐 `P(n)`）

1. **单条 Todo（`!matches!(entry.binding, PromptTodoBinding::Group(_))`）**：
   - 首行固定前缀宽度：`"[ ] "(4) + "P1 "(3) = 7` 列；若 `bind_tag` 非空且放得下，预留 `1 + bind_tag.width()`；
   - 首行正文预算 `first_w = content_avail.saturating_sub(7 + tag_reserve).max(1)`；
   - 续行正文预算 `cont_w = content_avail.saturating_sub(4).max(1)`；
   - 调用 `wrap_clamped_indented(raw, first_w, cont_w, 2)` 最多折 2 行：
     - `line1 = wrapped[0]`；
     - 若有 `wrapped[1]`：`sub1 = Some(TreeSubLine { prefix: "    ", badge: "", text: wrapped[1], suffix: "" })`；`sub2 = None`。
2. **合并组（`matches!(entry.binding, PromptTodoBinding::Group(_))`）**：
   - 第 1 成员（`members[0]`）：`badge = m0.priority.as_str()`，`line1 = truncate_to_width(&m0.text, first_w)`；
   - 第 2 成员（`members[1]`，若存在）：
     - 前缀：若 `members.len() == 2` 为 `"    └─ "`，若 `members.len() >= 3` 为 `"    ├─ "`；
     - 预算：`child_w = content_avail.saturating_sub(7 + 3).max(1)`（`prefix 7 + "P1 " 3 = 10`）；
     - `sub1 = Some(TreeSubLine { prefix, badge: m1.priority.as_str(), text: truncate_to_width(&m1.text, child_w), suffix: "" })`；
   - 第 3 成员（`members[2]`，若存在）：
     - 前缀固定 `"    └─ "`；
     - 若 `members.len() > 3`：`extra = members.len() - 3`，`suffix = format!(" (+{extra})")`，预算扣除 `suffix.width()`；
     - 否则 `suffix = ""`；
     - `sub2 = Some(TreeSubLine { prefix: "    └─ ", badge: m2.priority.as_str(), text: ..., suffix })`。

---

## 7. 边界与不变量检查表

1. **极窄面板防御**：
   - 左侧栏 `Agents` 缩窄至最小宽度 18 列（内容 15–16 列）或更窄：第 2 行 `[⇄]` 优先保留，第 3 行 `wt:` 安全截断，绝不 panic 或溢出边界；
   - 右侧 `Todo` 面板缩窄至 `< 12` 列：`text_width_for` / `cont_width_for` 均 `.max(1)` 钳制，`write_string_in` 严格按 `list.right()` 截断；
   - `/addTodo` 窄屏下 `[current]` / `[bound]` 标签不挤没第 1 行正文，必要时自动省略标签；
   - `@` 面板极窄时 `detail_width.saturating_sub(prefix.width())` 安全归零，只画 `└─ ` 不 panic。
2. **宽字符（CJK / Emoji）安全**：
   - 所有截断统一走 `text::truncate_to_width` / `text::ellipsize_middle` / `text::ellipsize_width`，绝不做字节切片；
   - Todo 面板与 Prompt 底栏 `P(n)` 徽标渲染继续走逐格写入 + 非 Done `cell.reset()`，避免宽字符或行高亮底色污染。
3. **无副作用隔离**：
   - `lx` 聊天工具卡片（`src/ui/main_content/lx/history/tool/`）完全不受 `AGENT_TREE_*` 改动影响；
   - Todo `/` 类型选择面板（`src/ui/right_panel/todo/type_panel.rs`）完全不受 `CommandItem::Stacked` 次行缩进改动影响；
   - `src/ui/overlay/referenced/search.rs` 已对齐 `x + 2`，无需改动；
   - 数据库结构、持久化格式、Prompt 绑定逻辑与键盘快捷键全部保持向后兼容。
4. **文档同步**：
   - 实现完成后按需同步更新 `docs/standards/tui-design-requirements.md` 中描述左侧 `Agents`（`    └─ ` / `    ├─ `）、`@` 面板（全 Tab `└─ ` + 对齐名称）与右侧 `Todo` 合并布局的相关段落，保持规范文档与实现一致。

---

## 8. 测试策略与验证计划

严格遵守「测试镜像被测模块」「单测试文件 ≤ 1000 行」规范：

1. **`@` 命令面板测试**：
   - `src/ui/widgets/command_panel/tests.rs`：验证 `CommandItem::Stacked` 带图标条目第 2 行相对首行图标右移 2 列对齐首行名称（有边框 & 无边框），且 `panel_width` 计入图标缩进；无图标 `Stacked` 不额外缩进；
   - `src/ui/right_panel/prompt/tests.rs` & `src/ui/right_panel/prompt/panels/tests.rs`：验证 Prompt `@` 面板 `Files` / `refDir` / `Skills` / `MCP` 均带 `└─ ` 且 `└` 与首行名称首字同列；
   - `src/ui/main_content/lx/tests/mention_and_slash.rs`、`slash_panels.rs`、`hybrid_mention.rs`：验证 lx `@` 面板全部 6 个 Tab（含 `Subagents` 与 `External` 纯描述）均带 `└─ ` 且对齐名称左缘，窄宽截断正确。
2. **左侧栏 `Agents` 测试**：
   - `src/ui/left_panel/tests/mod.rs`、`agent_worktrees.rs`、`agents_lifecycle.rs`、`pair_sync.rs`：更新并新增断言验证 `└─` / `├─` 处于 4 格缩进列（与首行 `opencode` / `claude` 首字母严格同列），2 行态、3 行 `wt:` 态、hover 铺底与 `[⇄]` 右对齐命中全部准确。
3. **右侧 `Todo` 面板主列表测试**：
   - `src/ui/right_panel/todo/tests/grouping.rs`：验证 2 条与 3 条合并组首条呈现 `[ ] P0 bug: aaaaa`（无 `┌─ `）、后续子项呈现 `    ├─ P1 bug: bbbbb` / `    └─ P2 bug: ccccc`、各成员独立 `P(n)` 显示与 `priority_at` 精确列命中（首条列 6..8、子项列 9..11）、状态框仅首条可点击、多行折行与编辑态竖线 `│  ` 与续行对齐；
   - `src/ui/right_panel/todo/tests/deferred_group.rs`：验证延迟聚合预演时首条原地不动、下方幽灵子项呈现 `    └─ new todo` 且无死 `P(n)` 徽标；
   - `src/app/update/todo/tests/grouping.rs`：同步验证组内各成员独立 `click_todo_priority` 互不影响且排序仍按组内最高优先级。
4. **Prompt 底部 Todo 栏测试**：
   - `src/app/prompt/geometry/tests.rs`：验证 `bound_todo_layout` 合并组首条无 `┌─` + 独立 `priority` + 子项 `├─`/`└─` + 折行续行 `│  `/`   ` 与 `text_offset()`；
   - `src/ui/right_panel/prompt/todo_bar/tests/mod.rs` & `selection.rs` & `type_prefix.rs`：验证分割线保留 `todo · [ ] · P0`、正文区合并组居中排布（首条 `P0 text`、子项 `├─ P1 text` / `└─ P2 text`）、`<type>:` 着色、以及拖选与复制严格排除 `P(n)` 与树形连接符。
5. **Prompt `/addTodo` 展开列表测试**：
   - `src/ui/widgets/command_panel/tests/tree_row.rs` & `src/ui/widgets/command_panel/tests.rs`：验证新 `CommandItem::TreeRow` 1–3 行高度、宽度计算、首行 `[ ] P(n) line1 [tag]`、子行 `    ├─ P(n) ...` / `    └─ P(n) ... (+N)` 及窄屏标签退避；
   - `src/ui/right_panel/prompt/panels/tests.rs` & `src/event/tests/prompt_todo/chooser.rs`：验证单条 1–2 行、2/3/5 条合并组独立 `P(n)` 渲染、`(+N)` 计数与卡片点击命中。
6. **验证命令**：
   - 优先针对受影响模块运行精准测试，全部通过后执行全量门禁：
     ```bash
     cargo fmt --check
     cargo clippy --all-targets -- -D warnings
     cargo test
     ```
   - TUI 视觉与鼠标交互最终交由用户执行 `cargo run` 实机验收。
