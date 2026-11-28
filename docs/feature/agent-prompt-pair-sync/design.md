# Agent ↔ Prompt 双向配对标识与点击同步 — 设计文档

## 1. 背景与目标

当前 `lx-tui` 已支持将左侧栏 `Agents` 条目与右侧栏 `Prompt` 的某一已保存页建立 1:1 绑定（`AgentPromptRef { item_id, page_id }`），并在标题修改时自动同步标题与模板状态色。但此前存在两个体验痛点：

1. **缺乏直观配对状态反馈**：用户在主区查看某个 Agent 窗格、同时在右侧浏览 Prompt 时，无法一眼判断“当前正在看的 Agent”与“右侧正在编辑的 Prompt 页”是否为已配对的同一组。
2. **快速同步入口不够直达**：缺少常驻可视的同步按钮以及统一的“同步两端状态”右键入口（原 `Open prompt` 只切右侧 Prompt、原 `Open agent` 只切主区）。

### 核心目标

- 在左侧 `Agents` 条目与右侧 `Prompt` 编辑器标题分割线上引入统一的**配对同步按钮 `[⇄]`**，通过双态着色直观区分「已绑定且两侧同时打开配对」与「已绑定但当前未同步」，并在悬停时展示对应英文 Tooltip。
- 点击任一端的 `[⇄]` 按钮**立刻同步两端**（激活目标 Agent 窗格 + 展开并定位到绑定 Prompt 页），并将键盘焦点切换至对端。
- 将 Agents 右键菜单的 `Open prompt` 与 Prompt 编辑器右键菜单的 `Open agent`（`OpenBoundAgent`）替换为语义一致的快速同步项 `Sync prompt`（`MenuCommand::SyncBoundPrompt`）与 `Sync agent`（`MenuCommand::SyncBoundAgent`），保留 `Unbind agent` 及工作区/窗格/Todo 菜单中的 `OpenPrompt`。

---

## 2. 已确认的需求边界（Grill Me 结论）

| 维度 | 确认方案 |
|---|---|
| **同步配对判定（Synced）** | 严格实时配对：<br>1. 左侧：该 Agent 为当前激活工作区、当前激活 Tab 的聚焦窗格（`tab_index == active_tab && pane_id == focused`），且主区未折叠（`!state.panes_collapsed`）；<br>2. 右侧：右侧栏未折叠（`!state.prompt_collapsed`）、停留在 `RightTab::Prompt`、处于 `PromptMode::Editor` 视图，且当前编辑的 `(item_id, page_id)` 等于该 Agent 绑定的 `AgentPromptRef`，同时工作区作用域一致（同工作区或同仓库 peer worktree，`workspaces_share_prompt_scope`）；<br>3. 单栏紧凑模式（`state.compact_restore.is_some()`）下左右栏无法同时同屏展示，不计为 `Synced`（维持 `Bound` 态，仍可点击同步）。 |
| **显示范围** | 仅**已存在有效绑定**的对象显示 `[⇄]`：<br>- 左侧 `Agents` 列表：每条已绑定有效已保存 Prompt 页的 Agent 条目显示 `[⇄]`；未绑定不显示。<br>- 右侧 `Prompt` 区域：仅 `PromptMode::Editor` 视图下，当前打开页已绑定 Agent 时在标题分割线显示 `[⇄]`；`Tree` / `Pages` 视图及未绑定页不显示。 |
| **图标与配色** | 统一使用按钮 `[⇄]`（3 列宽）：<br>- **已同步配对（`Synced`）**：品红加粗（`Color::Magenta` + `Modifier::BOLD`，显式移除 `DIM`），不与运行绿、阻塞黄、强调青冲突；<br>- **已绑定未同步（`Bound`）**：与 Prompt 工具栏未打开 `[rec]` 按钮同色（列表内 `style::text()`；边框分割线上 `style::agent_prompt_bound_on_border()`，显式重置前景并移除 `DIM`/`BOLD`）。 |
| **Hover Tooltip** | 悬停 `[⇄]` 按钮按当前配对状态展示英文 Tooltip（紧凑模式下不触发）：<br>- 左侧 Agent `[⇄]`：`Bound` 时为 `"sync with bound prompt"`，`Synced` 时为 `"focus bound prompt"`；<br>- 右侧 Prompt `[⇄]`：`Bound` 时为 `"sync with bound agent"`，`Synced` 时为 `"focus bound agent"`。 |
| **摆放位置与窄宽截断** | - **左侧 `Agents` 条目**：放在**第 2 行最右侧**（`└─ <title>  [⇄]`）。宽度不足时优先截断第 2 行标题，保证 `[⇄]` 始终保留。<br>- **右侧 `Prompt` 标题分割线**：放在**同行最右侧**（`├条目名 · 页名────[⇄]┤`，紧贴右端 `┤` 之前）。宽度不足且仍放得下 `[⇄]` 时优先保留 `[⇄]`（含左侧 1 列间隔），再按原有优先级截断（条目名 → 页名）；若面板过窄连 `[⇄]` 都放不下（`sync_rect == None`），不扣除预留宽度；`status_rect` 页名点击区同步扣除实际绘制时的预留宽度，避免重叠。 |
| **点击交互与焦点归属** | - **点左侧任意已绑定 Agent 的 `[⇄]`**：无论该 Agent 当前是否激活，立刻激活该 Agent 窗格（切 Tab、若主区或单窗格折叠则展开）**并**在右侧打开它绑定的 Prompt 页（若 Prompt 钉在别的工作区则释放钉住、若右侧折叠则展开、切到 `Prompt` 标签页与 `Editor` 视图），同步完成后键盘焦点交给**右侧 Prompt 编辑器**，两侧 `[⇄]` 立刻变品红。<br>- **点右侧 `Prompt` 标题行最右的 `[⇄]`**：立刻切换并激活绑定的 Agent 窗格（跨工作区时切回目标工作区、若未钉住则同步在目标工作区打开绑定页、若主区折叠则展开），键盘焦点交给**主区该 Agent 窗格**，两侧 `[⇄]` 立刻变品红。 |
| **右键菜单快速同步与清理** | - 左侧 Agent 右键菜单（`open_agent_menu`）：移除旧 `Open prompt`，仅在已绑定有效 Prompt 页时在 `Edit title` 后提供 `Sync prompt`（`MenuCommand::SyncBoundPrompt`，无需确认，行为与左侧 `[⇄]` 一致）；保留工作区、未打开 worktree、窗格、Todo 条目右键菜单里的 `OpenPrompt`。<br>- 右侧 Prompt 编辑器右键菜单（`open_prompt_editor_menu`）：移除旧 `Open agent`（`OpenBoundAgent`），仅在当前页已绑定 Agent 时在 `Fork Page` 后提供 `Sync agent`（`MenuCommand::SyncBoundAgent`，无需确认，行为与右侧 `[⇄]` 一致），保留 `Unbind agent`（并支持跨同仓库 peer worktree 解绑）。 |

---

## 3. 架构与数据流设计

### 3.1 模块边界（严格遵守 `app/` 与 `ui/` 分离）

```text
src/app/state/sidebar_agents.rs     ── 只读查询：AgentPromptPairState（单一真源）
src/app/state.rs                    ── 导出 AgentPromptPairState
src/app/tooltip.rs                  ── TooltipTarget::AgentPromptSync { index } / PromptAgentSync
src/app/overlay.rs                  ── MenuCommand::SyncBoundPrompt / SyncBoundAgent（替换 OpenBoundAgent）
src/app/update/agent_title.rs       ── sync_agent_with_prompt / sync_agent_target_with_prompt / sync_prompt_with_agent / 跨 peer 查询与解绑
src/app/update/pane/runtime.rs      ── focus_agent_pane 解除目标窗格单窗格折叠并返回真实聚焦结果
src/app/update/menu.rs              ── open_agent_menu 注入 SyncBoundPrompt；activate_menu / close_overlay 清理 tooltip
src/app/update/prompt/pages_view.rs ── open_prompt_editor_menu 注入 SyncBoundAgent
src/db/service/workspace.rs         ── ensure_tree_loaded 同时保证 prompt_workspace 与 active_workspace 树加载

src/ui/text/workspace.rs            ── AGENT_PROMPT_SYNC_ICON = "[⇄]" / MENU_AGENT_SYNC_PROMPT / MENU_PAGE_SYNC_AGENT
src/ui/text/tooltip.rs              ── tooltip_hint 对两端 [⇄] 返回动态英文提示
src/ui/style.rs                     ── 语义 Token：agent_prompt_synced / agent_prompt_bound / agent_prompt_bound_on_border
src/ui/overlay/menu.rs              ── 渲染 MenuCommand::SyncBoundPrompt / SyncBoundAgent 标签
src/ui/left_panel/agents.rs         ── 从 left_panel/mod.rs 拆出 Agents 分区：第 2 行最右 [⇄] 渲染 + agent_sync_rects / agent_sync_at
src/ui/left_panel/mod.rs            ── 保留 Workspaces 渲染并重导出 agents::*
src/ui/mod.rs                       ── 重导出 agent_sync_at / agent_sync_rects
src/ui/right_panel/prompt/header.rs ── 标题分割线最右渲染 [⇄] + sync_rect + status_rect 宽度避让
src/ui/right_panel/prompt/frame.rs  ── prompt_sync_rect / prompt_sync_at + 传递 pair_state
src/ui/tooltip.rs                   ── targets() 注册左侧 agent_sync_rects 与右侧 prompt_sync_rect

src/event/mouse/hit.rs              ── handle_sidebar_press 优先检测 agent_sync_at → sync_agent_with_prompt
src/event/mouse/press.rs            ── 右侧标题行优先检测 prompt_sync_at → sync_prompt_with_agent
src/event/mouse/press/right_click.rs ─ 从 press.rs 拆出右键按下处理并在入口清理 tooltip
src/event/mouse/wheel.rs            ── Agents 列表滚轮后重算悬停并刷新/清理 tooltip
```

> **文件行数约束**：为严格遵守单文件生产代码 ≤ 1000 行规范，Agents 分区已拆至 `src/ui/left_panel/agents.rs`（`mod.rs` 573 行、`agents.rs` 451 行），鼠标右键按下逻辑已拆至 `src/event/mouse/press/right_click.rs`（`press.rs` 957 行、`right_click.rs` 88 行）。

### 3.2 配对状态单一真源（`AgentPromptPairState`）

在 `src/app/state/sidebar_agents.rs` 定义枚举并在 `AppState` 上提供两个对称的只读查询方法，供渲染、点击命中与 Tooltip 共用：

```rust
/// Agent ↔ Prompt 绑定同步标识状态（左侧 Agents 条目与右侧 Prompt 标题行共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentPromptPairState {
    /// 存在有效绑定，但当前未同时打开配对（点击可立刻同步）。
    Bound,
    /// 存在有效绑定，且两侧正同时打开并配对上（品红加粗高亮）。
    Synced,
}
```

#### 左侧 Agent 条目查询：`AppState::agent_prompt_pair_state`

- 先通过 `agent_title_prompt(self, workspace, tab, pane, kind)` 验证绑定页有效（当 `workspace` 未加载树时会回退检查同仓库已加载的 peer worktree）；
- `left_open`：`workspace == self.active_workspace && !self.panes_collapsed` 且该工作区当前激活 Tab 的聚焦窗格就是 `pane`；
- `right_open`：`!self.prompt_collapsed && self.compact_restore.is_none() && self.right_tab == RightTab::Prompt` 且 `prompt_matches_ref` 为真（当前显示工作区与 `workspace` 共享 Prompt 作用域、处于 `PromptMode::Editor` 且打开着同一 `(item_id, page_id)`）；
- 两者皆真返回 `Some(Synced)`，否则返回 `Some(Bound)`。

#### 右侧 Prompt 编辑器查询：`AppState::prompt_agent_pair_state`

- 仅在 `PromptMode::Editor`、当前编辑目标为 `PromptEditing::Item(item_id)` 且 `active_page.saved()?` 有效时继续；
- 调用 `find_agent_bound_to_prompt_in_scope(self, prompt_ws, prompt_ref)` 在同仓库作用域内查找绑定 Agent（优先匹配 `self.active_workspace`，再依次查找 `sync_target_workspaces`）；
- 当 `!self.prompt_collapsed && self.compact_restore.is_none() && self.right_tab == RightTab::Prompt && !self.panes_collapsed` 且 `bound_ws == self.active_workspace` 对应激活 Tab 聚焦窗格正是 `bound_pane` 时返回 `Some(Synced)`，否则返回 `Some(Bound)`。

> **关键点（跨工作区 / 同仓库 peer worktree 一致性）**：
> - `find_agent_bound_to_prompt_in_scope` 优先检查 `state.active_workspace`（当其与 `workspace` 共享 `repo_key` 时），防止同仓多个 worktree 绑定同一页时左右两端出现不对称判断；
> - `ensure_tree_loaded` 在加载 `prompt_workspace()` 的同时也会保证 `active_workspace` 树就绪，`mirror_loaded_peer_tree_if_needed` 在尚未经历 DB pump 周期时也会将已加载 peer 树镜像到目标 worktree。

---

## 4. 关键实现细节与关键代码

### 4.1 语义样式与文案常量

**`src/ui/text/workspace.rs`**：

```rust
pub const MENU_AGENT_SYNC_PROMPT: &str = "Sync prompt";
pub const MENU_PAGE_SYNC_AGENT: &str = "Sync agent";
/// Agent ↔ Prompt 绑定同步图标（左侧 Agents 条目第 2 行最右 & 右侧 Prompt 标题行最右共用）。
pub const AGENT_PROMPT_SYNC_ICON: &str = "[⇄]";
```

同时删除不再使用的 `MENU_PAGE_OPEN_AGENT`。

**`src/ui/style.rs`**：

```rust
/// Agent ↔ Prompt 配对同步图标（已同步态）：品红加粗，显式移除 DIM 防止继承边框暗灰。
pub fn agent_prompt_synced() -> Style {
    Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::BOLD)
        .remove_modifier(Modifier::DIM)
}

/// Agent ↔ Prompt 配对同步图标（未同步态，列表行内）：与未打开的 `[rec]` 按钮同色。
pub fn agent_prompt_bound() -> Style {
    text()
}

/// Agent ↔ Prompt 配对同步图标（未同步态，边框分割线上）：重置前景并移除 DIM/BOLD，
/// 视觉上与工具栏未打开的 `[rec]`（默认前景色）保持一致。
pub fn agent_prompt_bound_on_border() -> Style {
    Style::default()
        .fg(Color::Reset)
        .remove_modifier(Modifier::DIM)
        .remove_modifier(Modifier::BOLD)
}
```

---

### 4.2 左侧 Agents 条目渲染与命中（`src/ui/left_panel/agents.rs`）

1. **`AgentListItem<'a>`**：新增 `pair_state: Option<AgentPromptPairState>`，由 `agent_items` 调用 `state.agent_prompt_pair_state(...)` 填充。
2. **第 2 行渲染（右对齐 `[⇄]`，优先保留按钮）**：
   - 当 `width >= prefix_w + icon_w`：保留 `gap_w = usize::from(width > prefix_w + icon_w)`，标题按 `width - prefix_w - icon_w - gap_w` 截断，中间空格填充，末尾绘制 `Span::styled(icon, icon_style)`；
   - 当 `icon_w <= width < prefix_w + icon_w`：标题省略，仅右对齐绘制 `[⇄]`；
   - 样式：`Synced` 使用 `highlight.patch(style::agent_prompt_synced())`（悬停保留灰底、前景保持品红加粗），`Bound` 使用 `highlight.patch(style::agent_prompt_bound())`（非悬停默认前景色，悬停亮白字 + 灰底）。
3. **共享几何与命中**：
   - `pub fn agent_sync_rects(view, state) -> Vec<(usize, Rect)>`：遍历当前滚动窗口内的可见条目，计算第 2 行最右 `icon_w` 列（如有滚动条自动再左移 1 列），为有绑定的条目输出 `(slot, Rect)`；
   - `pub fn agent_sync_at(view, state, column, row) -> Option<usize>`：直接基于 `agent_sync_rects` 命中检测，保证渲染、点击与 Hover Tooltip 三者几何完全一致。

---

### 4.3 右侧 Prompt 标题分割线渲染与命中（`src/ui/right_panel/prompt/header.rs` & `frame.rs`）

1. `TitleRowData<'a>` 新增 `pair_state: Option<AgentPromptPairState>`。
2. `sync_rect(area, data)` 计算标题内宽最右侧 `icon_w` 列（放不下 `[⇄]` 时返回 `None`）。
3. `title_content_rect(area, sync_rect(area, data).is_some())` 仅在 `[⇄]` 实际绘制时扣除 `icon_w + 1`（预留 1 列间隔），否则保留完整内宽避免极窄面板误扣宽度。
4. `status_rect` 与 `paint_title_row` 统一使用 `title_content_rect`；`paint_title_row` 在 `sync_rect` 绘制 `[⇄]`（`Synced` 为品红加粗、`Bound` 为 `agent_prompt_bound_on_border`）。
5. `frame.rs` 在 `TitleSource::Editor` 中注入 `state.prompt_agent_pair_state()`，并提供 `prompt_sync_rect` 与 `prompt_sync_at`。

---

### 4.4 双向即时同步逻辑（`src/app/update/agent_title.rs`）

```rust
/// 点击左侧 Agents 条目的 `[⇄]` 按钮或右键 `Sync prompt`：立刻同步激活该 Agent 窗格并
/// 在右侧打开其绑定的 Prompt 页，最终将键盘焦点交给右侧 Prompt 编辑器。
pub fn sync_agent_with_prompt(state: &mut AppState, index: usize) -> bool {
    let Some(entry) = state.agent_entries().get(index).copied() else {
        return false;
    };
    sync_agent_target_with_prompt(
        state,
        state.active_workspace,
        entry.tab_index,
        entry.pane_id,
        entry.kind,
    )
}

/// 按显式 `(workspace, tab, pane, kind)` 同步 Agent 窗格与绑定 Prompt 页。
pub fn sync_agent_target_with_prompt(
    state: &mut AppState,
    workspace: usize,
    tab: usize,
    pane: PaneId,
    kind: AgentKind,
) -> bool {
    if agent_title_prompt(state, workspace, tab, pane, kind).is_none() {
        return false;
    }
    if state.active_workspace != workspace {
        super::workspace::switch_workspace(state, workspace);
    }
    if state.panes_collapsed {
        state.panes_collapsed = false;
    }
    if let Some(restore) = state.compact_restore.as_mut() {
        restore.panes_collapsed = false;
        restore.prompt_collapsed = false;
    }
    super::pane::focus_agent_pane(state, pane);
    open_agent_prompt(state, workspace, tab, pane, kind)
}
```

- `sync_prompt_with_agent(state)` 读取右侧 `Editor` 当前页并调用 `open_bound_agent_for_prompt(state, workspace, owner, page)`：
  - 若绑定的 Agent 位于同仓库 peer worktree 且当前未钉住（`prompt_pinned.is_none()`），切换工作区后同步在该工作区打开 `(item_id, page)` 再聚焦主区 Agent 窗格，确保两边立刻达成 `Synced`。
- `focus_agent_pane`（`src/app/update/pane/runtime.rs`）在聚焦前会先解除目标窗格的单窗格折叠状态并返回真实的 `layout.focus() == pane`。

---

### 4.5 鼠标事件与 Hover Tooltip 接入

1. **左键点击**：
   - `src/event/mouse/hit.rs`（`handle_sidebar_press`）优先检查 `ui::agent_sync_at(...)` → 调用 `update::sync_agent_with_prompt`；
   - `src/event/mouse/press.rs` 在右侧标题行分支中优先于 `prompt_status_at` 与 `prompt_title_at` 检查 `prompt_sync_at(...)` → 调用 `update::sync_prompt_with_agent`。
2. **右键与滚轮的 Tooltip 同步**：
   - `src/event/mouse/press/right_click.rs`（`handle_mouse_down_right`）以及 `src/app/update/menu.rs`（`activate_menu` / `close_overlay`）清理 `state.tooltip`，防止悬停 `[⇄]` 后右键再用键盘操作菜单时旧提示残留复活；
   - `src/event/mouse/wheel.rs` 在 Agents 列表滚轮滚动后重新计算悬停与 `ui::tooltip::target_at`，同步刷新/清除 Tooltip。
3. **Tooltip 注册与文案**：
   - `src/app/tooltip.rs` 新增 `TooltipTarget::AgentPromptSync { index: usize }` 与 `TooltipTarget::PromptAgentSync`；
   - `src/ui/tooltip.rs` 的 `targets()` 注册 `left_panel::agent_sync_rects(view, state)` 与 `prompt_sync_rect(view.right_panel, state)`；
   - `src/ui/text/tooltip.rs` 按当前 `AgentPromptPairState` 返回 `"sync with bound prompt"` / `"focus bound prompt"` 与 `"sync with bound agent"` / `"focus bound agent"`。

---

### 4.6 右键菜单快速同步与清理

1. **`src/app/update/menu.rs`**：
   - `open_agent_menu` 移除 `MenuCommand::OpenPrompt`，在 `prompt_target.is_some()` 时于 `EditAgentTitle` 后插入 `MenuCommand::SyncBoundPrompt`（`"Sync prompt"`）；
   - `activate_menu` 为 `OverlayTarget::Agent` 处理 `MenuCommand::SyncBoundPrompt`（调用 `sync_agent_target_with_prompt`），为 `OverlayTarget::PromptPage` 处理 `MenuCommand::SyncBoundAgent`（调用 `open_bound_agent_for_prompt`）与 `MenuCommand::UnbindBoundAgent`。
2. **`src/app/update/prompt/pages_view.rs`**：
   - `open_prompt_editor_menu` 使用 `find_agent_bound_to_prompt_in_scope` 检查绑定，将 `OpenBoundAgent` 替换为 `MenuCommand::SyncBoundAgent`（`"Sync agent"`），并保留 `MenuCommand::UnbindBoundAgent`。
3. **`src/app/overlay.rs` / `src/ui/overlay/menu.rs`**：
   - 新增 `MenuCommand::SyncBoundPrompt` 与 `MenuCommand::SyncBoundAgent`（均无需行内二次确认），删除已废弃的 `MenuCommand::OpenBoundAgent`。
   - 保留工作区、未打开 worktree、窗格、Todo 条目右键菜单中的 `MenuCommand::OpenPrompt`。

---

## 5. 边界条件与风险控制

1. **滚动条出现时的列偏移**：`agent_sync_rects` 与 `render_agents` 使用同一套 `agent_scrollbar_for` 宽度扣减，保证 `[⇄]` 渲染在滚动条左邻 3 列且命中与 Tooltip 锚点精准。
2. **滚动偏移（`state.agent_scroll > 0`）**：`agent_sync_rects` 按当前视口范围 `start..end` 计算可见行偏移，与 `ListState::with_offset` 一致。
3. **极窄宽度**：
   - 左侧宽度不足以容纳标题时先截断标题保留 `[⇄]`；
   - 右侧标题分割线宽度不足以同时放 `条目名 · 页名` 和 `[⇄]` 时，先截断页名、再截断条目名；仅在 `[⇄]` 自身也放不下时才放弃绘制且不扣减文字宽度。
4. **模板状态点击区不冲突**：右侧 `status_rect` 使用 `title_content_rect`（已扣除 `[⇄]` 与 1 列间隔），点击 `[⇄]` 不会误触模板状态循环。
5. **同仓多 worktree 隔离与共享**：不同仓库严格按 `repo_key` 隔离；同仓库 peer worktree 间支持配对检测、跨 worktree 同步与跨 worktree 解绑。
