# 左侧栏 WS Loading / 主区聚焦 & Web 首页统一时间范围与 Todo 默认当日 — 设计文档

## 1. 背景与目标

本次需求包含三个相互独立但同属工作流体验优化的改动：

1. **左侧栏 Workspace 条目工作进行中 Loading + 状态标记右对齐**：
   - 当某个工作区内有任意 Agent（`lx`、`claude`、`codex`、`opencode`、`agy`）处于 `AgentState::Working` 时，左侧栏对应工作区条目显示动态盲文 loading 动画（`⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏`，100ms 帧率，绿色）。
   - 将原有的求助标记 `?`（`Blocked`）与新增的 loading 动画统一**右对齐到工作区行最右侧**（不再紧贴名称末尾），名称超宽时优先截断名称以保证状态符可见。
2. **左侧栏切换 Workspace / Agent 后自动聚焦主区域**：
   - 点击左侧栏 Active 工作区、未打开 worktree 或 Agents 列表项后，焦点统一落到主区域 `FocusedContainer::Panes`，便于用户切换后立即输入命令。
3. **Web 控制台首页统一时间范围（除绿墙外）+ Todo 页默认当日**：
   - 在 Home 页顶部 `.home-hero-right` 放置统一的时间范围切换器（`Today | 7d | 30d`，默认 `Today`，风格复用 Usage 页 `.range-group`），移除 Spend 卡片内原有的 `7d/30d` 局部切换器。
   - 联动 Spend、Tokens、Todo Completion 与 Focus Todos 卡片；365d 绿墙热力图、365d Activity 统计卡与 Runtime & Settings 保持原口径不变。
   - Web Todo 看板（`#/todo`）默认时间范围从 `7d` 调整为 `today`（当天）。

### 已确认边界（Grill-Me 决策记录）

| # | 决策项 | 确认结论 |
| --- | --- | --- |
| 1 | WS loading 触发范围 | 覆盖该工作区内**任意处于 `AgentState::Working` 的 Agent**（包含 `PaneView::Lx` 与所有终端 CLI Agent：`lx`/`claude`/`codex`/`opencode`/`agy`，与 `workspace_waiting_attention` 口径一致；远程工作区除外） |
| 2 | WS loading 样式、位置与优先级 | 单槽显示在**工作区行最右侧**（`?` 同步改为最右侧右对齐）；绿色盲文 spinner（`SESSION_RUNNING_FRAMES`，100ms 帧率）；优先级 **`Blocked (?) > Working (⠋)`**；折叠的 git worktree 父项向上冒泡隐藏子项状态（同样 `Blocked > Working`） |
| 3 | 左侧栏点击焦点规则 | 点击 Active 工作区（含当前已激活项）、未打开 worktree、Agents 条目（及 History 双击/回车打开）一律聚焦 `FocusedContainer::Panes`（无论原焦点在侧栏、Prompt、Todo、Docs 或 Web）；不触发切换的侧栏操作（点击空白处、折叠三角 `▾`/`▸`、History 单击/搜索框）保持 `Sidebar` 焦点 |
| 4 | Web 首页时间联动范围 | 顶部统一 `Today | 7d | 30d`（默认 `Today`）；联动 **Spend / Tokens / Todo Completion / Focus Todos**；**365d Activity** 与 **绿墙（Activity Heatmap）** 保持 365 天不变，**Runtime & Settings** 保持静态；Todo 页默认改为 `Today`（从 Home Focus Todos 点入仍保持 `'all'` 以防隐藏逾期项） |

---

## 2. 模块一：左侧栏 Workspace Loading 与状态标记右对齐

### 2.1 现状与核心盲区

1. **状态扫描缺口**：
   - `AppState::workspace_waiting_attention(&self, workspace_index: usize)`（`src/app/state/compact.rs:159-177`）只检查 `AgentState::Blocked`，没有暴露 `Working` 状态。
   - `AppState::has_streaming_lx(&self)`（`src/app/state/compact.rs:109-138`）只扫描内置 `PaneView::Lx` 窗格。而在 TUI 实际运行中，工作区窗格里的 `lx`、`claude`、`codex`、`opencode`、`agy` 均以**终端 CLI Agent** 形式存在（`pane.retained_terminal_agent()`），**不会触发 `has_streaming_lx()`**！
   - 若直接复用 `has_streaming_lx()` 驱动 100ms 定时器，终端内跑 `lx` / `claude` / `codex` 时侧栏 spinner 将永远停在第一帧不会转动。
2. **帧计数器归属**：
   - 当前仅有 `LxChat.loading_frame: usize`（挂在单个 `Lx` 窗格内），`left_panel::render` 只接收 `&AppState`，没有全局/侧栏级的动画帧计数。
3. **布局现状**：
   - `src/ui/left_panel/mod.rs:272-310` 当前将 ` ?` 直接拼在 `label` + `index_text` 后面（紧挨文字），没有在中间填充空白推到最右侧。

### 2.2 状态与数据结构设计

#### A. 工作区状态徽标枚举（`src/app/state/compact.rs`）

在 `src/app/state/compact.rs` 定义只读派生枚举与扫描方法（保持 `ui/` 纯渲染、无副作用）：

```rust
/// 侧栏工作区条目的右侧聚合状态（优先级：`Blocked > Working`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceAgentBadge {
    /// 至少有一个存活 Agent 处于 `Blocked`（等待用户确认/回答）。
    Blocked,
    /// 无 `Blocked`，但至少有一个存活 Agent 处于 `Working`（运行/流式处理中）。
    Working,
}
```

在 `impl AppState`（`src/app/state/compact.rs`）新增：

```rust
    /// 计算单个工作区的最高优先级 Agent 状态（纯内存只读扫描）。
    ///
    /// 远程工作区不计入；同时覆盖内置 `PaneView::Lx`（`lx.agent_state()`）与
    /// 终端存活 Agent（`pane.agent.is_some()` + `pane.retained_terminal_agent()`）。
    /// 遇到 `Blocked` 立即短路返回。
    pub fn workspace_agent_badge(&self, workspace_index: usize) -> Option<WorkspaceAgentBadge> {
        let workspace = self.workspaces.get(workspace_index)?;
        if workspace.is_remote() {
            return None;
        }
        let mut working = false;
        for tab in &workspace.tabs {
            for pane in tab.panes_iter() {
                let state = match pane.view {
                    super::PaneView::Lx => Some(pane.lx.agent_state()),
                    _ if pane.agent.is_some() => pane
                        .retained_terminal_agent()
                        .map(|(_, agent_state)| agent_state),
                    _ => None,
                };
                match state {
                    Some(crate::detect::AgentState::Blocked) => {
                        return Some(WorkspaceAgentBadge::Blocked);
                    }
                    Some(crate::detect::AgentState::Working) => {
                        working = true;
                    }
                    _ => {}
                }
            }
        }
        working.then_some(WorkspaceAgentBadge::Working)
    }

    /// 兼容既有调用：指定工作区是否存在 `Blocked` 等待求助状态。
    pub fn workspace_waiting_attention(&self, workspace_index: usize) -> bool {
        self.workspace_agent_badge(workspace_index) == Some(WorkspaceAgentBadge::Blocked)
    }

    /// 任意非远程工作区是否存在处于 `Working` 状态的 Agent（用于驱动侧栏 spinner 100ms 节拍）。
    ///
    /// 注意：若某工作区同时有 `Blocked` 与 `Working`，显示层会优先展示静态 `?`，
    /// 只有实际需要渲染动态 spinner（即存在可见工作区或折叠父组最终解析为 `Working`）时才需要重绘；
    /// 为避免在事件循环热路径构造 `workspace_rows()`，此处做零分配短路判断：
    /// 只要存在任意工作区 `workspace_agent_badge(idx) == Some(WorkspaceAgentBadge::Working)` 即返回 true。
    pub fn has_working_workspace_badge(&self) -> bool {
        (0..self.workspaces.len())
            .any(|idx| self.workspace_agent_badge(idx) == Some(WorkspaceAgentBadge::Working))
    }
```

> **关键点（性能与正确性）**：
> - 当工作区只有 `Blocked` 没有 `Working` 时，`has_working_workspace_badge()` 返回 `false`，不会白白触发 100ms 空转重绘。
> - 当工作区同时有 `Blocked` 和 `Working` 时，`workspace_agent_badge()` 短路返回 `Blocked`，该工作区显示静态 `?`，因此也不会触发不必要的 100ms 重绘。
> - **可见性门控**：事件循环与 `advance_sidebar_loading` 统一复用 `AppState::is_workspace_list_visible()`，仅在 `WorkspaceMode::Active`、`!sidebar_collapsed` 且（非紧凑布局或紧凑布局正显示 `CompactPanel::Left`）时推进帧，避免 History 模式或紧凑隐藏侧栏时后台空转。

#### B. 侧栏 Loading 帧计数与事件循环节拍

1. **`AppState` 新增字段**（`src/app/state.rs`）：
   ```rust
   /// 侧栏工作区 Working loading 动画帧计数（100ms 步进，渲染层取模 `SESSION_RUNNING_FRAMES`）。
   pub sidebar_loading_frame: usize,
   ```
   初始化为 `0`。
2. **更新函数**（`src/app/update/chat/loading.rs` 或 `src/app/update/workspace.rs`）：
   ```rust
   /// 推进侧栏工作区 loading 帧；仅当侧栏未折叠且存在 `Working` 工作区徽标时返回 `true`。
   pub fn advance_sidebar_loading(state: &mut AppState) -> bool {
       if state.sidebar_collapsed || !state.has_working_workspace_badge() {
           return false;
       }
       state.sidebar_loading_frame = state.sidebar_loading_frame.wrapping_add(1);
       true
   }
   ```
3. **事件循环驱动**（`src/event/mod.rs:586-599`）：
   ```rust
   // lx 与侧栏工作区 loading 转轮：任一动画源活跃时按 100ms 节拍推进（空闲不计时）。
   let lx_animating = state.has_streaming_lx();
   let sidebar_animating = !state.sidebar_collapsed && state.has_working_workspace_badge();
   if lx_animating || sidebar_animating {
       let at = spinner_at.get_or_insert_with(|| Instant::now() + LOADING_FRAME_INTERVAL);
       if Instant::now() >= *at {
           spinner_at = Some(*at + LOADING_FRAME_INTERVAL);
           if lx_animating && update::advance_lx_loading(state) {
               dirty = true;
           }
           if sidebar_animating && update::advance_sidebar_loading(state) {
               dirty = true;
           }
       }
   } else {
       spinner_at = None;
   }
   ```

### 2.3 样式与字形设计

- **字形复用**：直接使用 `text::SESSION_RUNNING_FRAMES`（`src/ui/text/chat.rs:56`，需确认 `ui::text` 导出路径，已为 `pub use chat::*` 或 `text::SESSION_RUNNING_FRAMES`）和 `text::TAB_ASK_MARKER`（`"?"`）。
- **颜色样式**（`src/ui/style.rs`）：
  - `Blocked (?)`：沿用 `style::tab_ask_marker()`（暖琥珀 `lx::CHAT_STEP_AMBER` `#de8f54`，去除 `DIM`）。
  - `Working (⠋)`：复用 `style::agent_status(AgentState::Working)`（`Color::Green` + Bold），封装为 `pub fn workspace_working_spinner() -> Style`，叠加 `highlight`（hover/drag 时仅叠背景色，保留绿色前景）。

### 2.4 右对齐渲染算法（`src/ui/left_panel/mod.rs`）

#### A. 折叠父项冒泡合并逻辑

```rust
fn merge_badge(
    current: Option<WorkspaceAgentBadge>,
    incoming: Option<WorkspaceAgentBadge>,
) -> Option<WorkspaceAgentBadge> {
    match (current, incoming) {
        (Some(WorkspaceAgentBadge::Blocked), _) | (_, Some(WorkspaceAgentBadge::Blocked)) => {
            Some(WorkspaceAgentBadge::Blocked)
        }
        (Some(WorkspaceAgentBadge::Working), _) | (_, Some(WorkspaceAgentBadge::Working)) => {
            Some(WorkspaceAgentBadge::Working)
        }
        (None, None) => None,
    }
}
```

对每个 `WorkspaceRowKind::Open`：
```rust
let badges: Vec<Option<WorkspaceAgentBadge>> = (0..ws_len)
    .map(|idx| state.workspace_agent_badge(idx))
    .collect();
// ...
let mut row_badge = badges.get(*index).copied().flatten();
if *parent && *collapsed {
    for member in state.workspace_block(*index) {
        if member != *index && !visible_open.get(member).copied().unwrap_or(false) {
            row_badge = merge_badge(row_badge, badges.get(member).copied().flatten());
        }
    }
}
```

#### B. 最右侧右对齐列宽计算

设整行可用列宽为 `width`（即 `list_area.width as usize`，在存在滚动条时已经扣除了滚动条列，由 `render` 中的 `list_area.width` 决定）：

```rust
let (badge_glyph, badge_style) = match row_badge {
    Some(WorkspaceAgentBadge::Blocked) => (
        Some(text::TAB_ASK_MARKER),
        highlight.patch(style::tab_ask_marker()),
    ),
    Some(WorkspaceAgentBadge::Working) => {
        let frames = text::SESSION_RUNNING_FRAMES;
        let glyph = frames[state.sidebar_loading_frame % frames.len()];
        (Some(glyph), highlight.patch(style::workspace_working_spinner()))
    }
    None => (None, Style::default()),
};

let prefix = format!("{marker}{group_prefix}");
let prefix_width = UnicodeWidthStr::width(prefix.as_str());
let remaining_after_prefix = width.saturating_sub(prefix_width);

// 右侧状态符宽度：正常需要 1 列前置间隔 + 状态符宽度（共 2 列）；极窄仅剩 1 列时退化为无间隔 1 列。
let (badge_slot_width, badge_min_gap) = match badge_glyph {
    Some(glyph) => {
        let gw = UnicodeWidthStr::width(glyph);
        if remaining_after_prefix >= gw + 1 {
            (gw, 1)
        } else if remaining_after_prefix >= gw {
            (gw, 0)
        } else {
            (0, 0)
        }
    }
    None => (0, 0),
};
let reserved_right = badge_slot_width + badge_min_gap;
let content_budget = remaining_after_prefix.saturating_sub(reserved_right);

let label = workspace_item_label(workspace, *child);
let index_text = child_index.map(|i| format!(" {i}")).unwrap_or_default();
let index_width = UnicodeWidthStr::width(index_text.as_str());
let show_index = !index_text.is_empty() && content_budget >= index_width;
let name_budget = if show_index {
    content_budget.saturating_sub(index_width)
} else {
    content_budget
};
let rendered_name = if name_budget > 0 {
    text::ellipsize_width(&label, name_budget)
} else {
    String::new()
};
let rendered_name_width = UnicodeWidthStr::width(rendered_name.as_str());
let left_used = prefix_width
    + rendered_name_width
    + if show_index { index_width } else { 0 };

let mut spans = Vec::new();
spans.push(Span::styled(marker, item_style));
if !group_prefix.is_empty() {
    spans.push(Span::styled(group_prefix, prefix_style));
}
if !rendered_name.is_empty() {
    spans.push(Span::styled(rendered_name, content_style));
}
if show_index {
    spans.push(Span::styled(index_text, mark_style));
}
if let Some(glyph) = badge_glyph
    && badge_slot_width > 0
{
    let pad = width.saturating_sub(left_used + badge_slot_width);
    if pad > 0 {
        spans.push(Span::styled(" ".repeat(pad), item_style));
    }
    spans.push(Span::styled(glyph, badge_style));
}
```

**视觉效果示例**（侧栏内部宽度 22 列）：
```text
❯ • lx-tui           ⠋
  ▾ backend          ?
    ├─ feat-auth     ⠋
    └─ main           
  ◈ prod-box          
```
- 名称较短时，`pad` 自动用空格把 `⠋` / `?` 推到最右侧第 22 列；
- 名称较长时，`ellipsize` 截断名称，保留至少 1 列间隔 + 最右侧 `⠋` / `?`；
- hover / 拖拽时 `item_style` 和 `badge_style` 都 `patch` 了 `highlight`，整行背景连贯无断裂。

---

## 3. 模块二：左侧栏切换 Workspace / Agent 后聚焦主区域

### 3.1 全部入口焦点流转核查

| 左侧栏操作 | 代码入口 | 现状焦点 | 目标焦点 | 改动说明 |
| --- | --- | --- | --- | --- |
| 点击 Agents 条目 | `src/event/mouse/hit.rs:65-85` | `Panes`（经 `activate_agent_item` → `focus_agent_pane` → `focus_pane`） | **`Panes`** | 保持不变；额外核实双击/无效 pane 时不误落 `Sidebar` |
| 点击 Active 工作区条目 | `src/event/mouse/hit.rs:95-103` | `Sidebar`（被第 97 行 `focus_sidebar` 强覆盖） | **`Panes`** | 将 `update::focus_sidebar(state)` 替换为 `update::focus_panes(state)` |
| 点击未打开 worktree（灰项） | `src/event/mouse/hit.rs:104-111` | `Sidebar`（被第 106 行 `focus_sidebar` 强覆盖） | 成功打开/切换时 **`Panes`**；缺失或待信任保持原焦点 | 移除 `hit.rs` 中的 `focus_sidebar`，交由 `worktree.rs` 仅在真正打开/切换成功时调用 `focus_panes(state)` |
| History 双击 / 回车打开 | `hit.rs:149-162` / `workspace_history/mod.rs:590-635` | `Panes`（内部已调 `focus_panes`） | **`Panes`** | 保持不变 |
| 点击工作区组折叠三角 `▾`/`▸` | `hit.rs:86-94` | 不变 | 保持不变 | 不触发切换，不抢主区焦点 |
| 点击 History 搜索框 / 单击选中 / 组折叠 | `hit.rs:124-154` | `Sidebar` | `Sidebar` | 保持 History 键盘搜索流不被打断 |
| 点击侧栏空白处 | `hit.rs:163-168` | `Sidebar` | `Sidebar` | 保持不变 |

### 3.2 关键点与边界细节

1. **拖拽工作区重排（`begin_workspace_drag`）与紧凑布局**：
   - 桌面布局下，`update::begin_workspace_drag(state, index)` 依赖 `state.workspace_drag`，不依赖 `FocusedContainer::Sidebar`；拖动（`mouse/drag.rs`）与松手（`mouse/drag.rs::handle_mouse_up_left`）均不修改焦点。
   - **紧凑布局（`view.compact`）下**，切回主区使用 `update::back_to_compact_chat(state)`（清理瞬态右侧面板与选区），且**不调用** `begin_workspace_drag`，避免侧栏收起后残留拖拽状态。
2. **未打开 worktree（已打开 / 缺失 / 未信任）**：
   - `open_unopened_worktree_with_action`（`src/app/update/worktree.rs:503-536`）在已打开分支内已调用 `focus_panes(state)`，信任通过后的 `open_worktree_checkout` 也会调用 `focus_panes(state)`。
   - 因此 `hit.rs` 不再无条件覆盖焦点：目录缺失或弹出 `Overlay::TrustWorkspace` 被取消时，焦点留在发起点击的侧栏，不把用户踢出侧栏。
3. **点击已激活工作区 + 右侧 Todo/Docs/Web 聚焦场景**：
   - 原 `switch_workspace`（`src/app/update/workspace.rs:413-432`）只在 `state.prompt_focused()` 时交回主区。
   - 改为在 `hit.rs:95-103` 显式调用 `update::focus_panes(state)` 后，无论之前焦点在 `Sidebar`、`Prompt`、`Todo`、`Docs`、`Web` 还是 `Files`，点击左侧栏工作区都会统一提交 Todo 行内编辑（`focus_panes` 内部已调用 `commit_todo_edit`）并将焦点交给主区 `Panes`。
   - **重要**：不要强改 `switch_workspace()` 本身的无条件 `focus_panes`，以防其它非侧栏调用方（如测试或 `Open prompt` 菜单项：先切工作区再 `focus_prompt`）产生意外副作用；不过 `Open prompt` 是先 `switch_workspace` 再 `focus_prompt`，所以两处都安全。将焦点决策留在 `hit.rs` 的用户点击入口最干净、副作用最小！
4. **紧凑布局（Compact Layout）确认**：
   - 紧凑布局下 `switch_workspace` / `activate_agent_item` 切完目标后调用 `focus_panes(state)` 与桌面布局一致；需检查 `src/event/mouse/hit.rs` 现有测试及 `src/ui/left_panel/tests/` 是否存在断言“点击工作区后 `sidebar_focused()` 为 true”的旧测试，同步更新为 `panes_focused()`。

### 3.3 关键代码改动（`src/event/mouse/hit.rs`）

```rust
    if let Some(index) = ui::workspace_item_at(view, state, column, row) {
        update::switch_workspace(state, index);
        if view.compact {
            update::back_to_compact_chat(state);
        } else {
            update::focus_panes(state);
            update::begin_workspace_drag(state, index);
        }
        ensure_workspace_visible(state, view);
        reveal_active_tab(state, view);
        *dirty = true;
        return true;
    }
    if let Some(target) = ui::workspace_unopened_at(view, state, column, row) {
        update::open_unopened_worktree(state, target);
        ensure_workspace_visible(state, view);
        reveal_active_tab(state, view);
        *dirty = true;
        return true;
    }
```

---

## 4. 模块三：Web 首页统一时间范围 + Todo 页默认当日

### 4.1 后端 API 与数据库设计

#### A. 统一时间范围枚举 `HomeRange`（`src/settings/service/home.rs`）

将原有仅作用于 Usage 的 `HomeUsageRange { Days7, Days30 }` 升级为首页统一范围 `HomeRange`：

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HomeRange {
    Today,
    Days7,
    Days30,
}

impl HomeRange {
    /// 解析首页时间范围参数：优先读取 `range`，兼容旧参数 `usageRange`（先各自 trim/去空再回退）；缺省为 `today`。
    fn parse(range: Option<&str>, legacy_usage_range: Option<&str>) -> Result<Self, String> {
        let normalize = |raw: Option<&str>| raw.map(str::trim).filter(|value| !value.is_empty());
        let raw = normalize(range).or_else(|| normalize(legacy_usage_range));
        match raw {
            None | Some("today") => Ok(Self::Today),
            Some("7d") => Ok(Self::Days7),
            Some("30d") => Ok(Self::Days30),
            Some(_) => Err("invalid query parameter 'range'".to_string()),
        }
    }

    fn days(self) -> i32 {
        match self {
            Self::Today => 1,
            Self::Days7 => 7,
            Self::Days30 => 30,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
        }
    }
}
```

响应顶层 `HomeOverviewResponse` 同时保留 `usageRange`（兼容旧字段名）并新增 `range`（统一字段名），二者值一致（`"today" | "7d" | "30d"`）：

```rust
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeOverviewResponse {
    date: String,
    range: &'static str,
    usage_range: &'static str,
    syncing: bool,
    heatmap: HomeHeatmapSection,
    usage: HomeUsageSection,
    todo: HomeTodoSection,
    settings: HomeSettingsSection,
}
```

`HomeTodoSection` 新增 `range: &'static str`（`"today" | "7d" | "30d"`），同时保留 `range_days: i32`（`1 | 7 | 30`）：

```rust
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HomeTodoSection {
    date: String,
    range: &'static str,
    range_days: i32,
    summary: HomeTodoSummary,
    items: Vec<HomeTodoItem>,
    error: Option<String>,
}
```

#### B. Usage 查询适配（`src/settings/service/home.rs::build_usage`）

`build_usage` 已经按 `let days = range.days(); let start_date = shift_date(today, -(days - 1));` 计算起点：
- `Today` (`days = 1`)：`start_date == today`，`db.local_day_start_ms(&today)` 得到本地今日 `00:00:00.000` 毫秒时间戳，`end_time_ms = Some(now_ms)`，与 Usage 页 `resolveTimeRange('today')` 口径完全一致！
- `Days7` (`days = 7`)：`start_date == today - 6`，同现行逻辑。
- `Days30` (`days = 30`)：`start_date == today - 29`，同现行逻辑。

#### C. Todo 查询适配（`src/db/todo/query.rs` + `src/settings/service/home.rs::build_todo`）

1. **Todo Completion 汇总**：
   - `build_todo(db, today, range)` 构造 `TodoFilter`：
     - `Today`：`start_date = Some(today)`, `end_date = Some(today)`
     - `Days7`：`start_date = Some(shift_date(today, -6))`, `end_date = Some(today)`
     - `Days30`：`start_date = Some(shift_date(today, -29))`, `end_date = Some(today)`
   - 调用现有 `db.query_todo_summary(&range_filter, today)` 即可得到窗口内精确的 `total` / `open` / `in_progress` / `done` 以及全局 `overdue`。

2. **Focus Todos 列表**：
   - **`Today` 范围**：继续调用 `db.query_todo_home(today, HOME_TODO_ITEM_LIMIT)`，返回「今日 + 历史逾期」未完成前 6 条（保持当下焦点不丢逾期任务）。
   - **`7d` / `30d` 范围**：在 `src/db/todo/query.rs` 新增只读方法 `query_todo_open_in_range(&self, start_date: &str, end_date: &str, limit: usize) -> Result<Vec<TodoItemRow>>`：
     ```rust
     /// 查询指定日期窗口 `[start_date, end_date]` 内未完成 Todo，按状态（`in_progress` → `todo`）、
     /// 优先级（P0→P3）、日期降序（窗口内最近优先）与位置排序，返回前 `limit` 条。
     pub fn query_todo_open_in_range(
         &self,
         start_date: &str,
         end_date: &str,
         limit: usize,
     ) -> Result<Vec<TodoItemRow>> {
         let limit = limit.clamp(1, 20);
         let sql = r#"SELECT t.id, t.workspace_key, t.entry_date, t.text, t.status, t.priority,
                             t.completed_date, t.position, t.group_id,
                             (SELECT t2.text FROM todo t2
                               WHERE t2.workspace_key = t.workspace_key
                                 AND t2.group_id = t.group_id
                               ORDER BY t2.entry_date ASC, t2.position ASC, t2.id ASC
                               LIMIT 1) AS group_label
                      FROM todo t
                      WHERE t.entry_date >= ?1 AND t.entry_date <= ?2 AND t.status != 'done'
                      ORDER BY CASE t.status
                                 WHEN 'in_progress' THEN 0
                                 WHEN 'todo' THEN 1
                                 ELSE 2
                               END,
                               CASE t.priority
                                 WHEN 'P0' THEN 0
                                 WHEN 'P1' THEN 1
                                 WHEN 'P2' THEN 2
                                 ELSE 3
                               END,
                               t.entry_date DESC, t.position ASC, t.id ASC
                      LIMIT ?3"#;
         // ... 映射为 Vec<TodoItemRow>
     }
     ```
   - `build_todo` 组装逻辑：
     ```rust
     fn build_todo(db: &Database, today: &str, range: HomeRange) -> HomeTodoSection {
         let days = range.days();
         let start_date = shift_date(today, -(days - 1));
         let range_filter = TodoFilter {
             start_date: Some(start_date.clone()),
             end_date: Some(today.to_string()),
             ..TodoFilter::default()
         };
         let overview_summary = match db.query_todo_summary(&range_filter, today) {
             Ok(summary) => summary,
             Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
         };
         let home = match db.query_todo_home(today, HOME_TODO_ITEM_LIMIT) {
             Ok(home) => home,
             Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
         };
         let items = match range {
             HomeRange::Today => home.items,
             HomeRange::Days7 | HomeRange::Days30 => {
                 match db.query_todo_open_in_range(&start_date, today, HOME_TODO_ITEM_LIMIT) {
                     Ok(rows) => rows,
                     Err(error) => return HomeTodoSection::failed(today, range, error.to_string()),
                 }
             }
         };

         let in_progress = match range {
             HomeRange::Today => home.in_progress,
             HomeRange::Days7 | HomeRange::Days30 => overview_summary.in_progress,
         };

         HomeTodoSection {
             date: today.to_string(),
             range: range.as_str(),
             range_days: days,
             summary: HomeTodoSummary {
                 today_open: home.today_open,
                 in_progress,
                 overdue: home.overdue,
                 total: overview_summary.total,
                 open: overview_summary.open,
                 done: overview_summary.done,
             },
             items: items.iter().map(HomeTodoItem::from).collect(),
             error: None,
         }
     }
     ```

### 4.2 前端 HTML / CSS / JS / i18n 设计

#### A. `assets/web.html` — Home 视图调整

1. **在 `.home-hero-right` 加入统一时间范围切换器**（紧邻 `Refresh` 按钮左侧，复用 `.range-group` / `.range-btn`，Glass 主题下 `.seg-pill` 自动生效）：
   ```html
   <div class="home-hero-right">
     <div class="range-group" role="group" aria-label="Time range" data-i18n-aria>
       <button type="button" class="range-btn active" data-home-range="today" aria-pressed="true" data-i18n>Today</button>
       <button type="button" class="range-btn" data-home-range="7d" aria-pressed="false" data-i18n>7d</button>
       <button type="button" class="range-btn" data-home-range="30d" aria-pressed="false" data-i18n>30d</button>
     </div>
     <span class="home-updated home-mono">
       <span id="home-last-updated">Loading…</span>
       <span id="home-status-spinner" class="status-spinner" aria-hidden="true"></span>
     </span>
     <button id="home-refresh" type="button" class="home-refresh" data-i18n>Refresh</button>
   </div>
   ```
2. **移除 Spend 卡内原有的 `7d/30d` 按钮组**，并将标题 `span` 加 id 以便动态显示当前范围：
   ```html
   <article class="home-card home-kpi">
     <div class="home-kpi-top">
       <span id="home-usage-spend-label" class="home-eyebrow">Spend (Today)</span>
     </div>
     <div id="home-usage-cost" class="home-kpi-val home-mono">--</div>
     <div id="home-usage-requests" class="home-kpi-sub home-mono">--</div>
   </article>
   ```
3. **KPI 2 (`Tokens`) 与 KPI 4 (`Todo Completion`) 初始静态文案改为 `(Today)`**：
   - `#home-usage-tokens-label`：`Tokens (Today)`
   - `#home-todo-completion-label`：`Todo Completion (Today)`
4. **Todo 视图默认选中 `Today`**（`assets/web.html:1747-1752`）：
   ```html
   <div class="range-group" role="group" aria-label="Date range" data-i18n-aria>
     <button type="button" class="range-btn active" data-range="today" aria-pressed="true" data-i18n>Today</button>
     <button type="button" class="range-btn" data-range="7d" aria-pressed="false" data-i18n>7d</button>
     <button type="button" class="range-btn" data-range="30d" aria-pressed="false" data-i18n>30d</button>
     <button type="button" class="range-btn" data-range="all" aria-pressed="false" data-i18n>All</button>
     <button type="button" class="range-btn" data-range="custom" aria-pressed="false" data-i18n>Custom</button>
   </div>
   ```

#### B. `assets/home.js` 调整

1. **状态字段**：`homeState.range = 'today'`（替换 `usageRange: '7d'`）。
2. **范围标签格式化 helper**：
   ```js
   function homeRangeLabel(range) {
     if (range === 'today') { return t('Today'); }
     if (range === '30d') { return t('30d'); }
     return t('7d');
   }
   ```
3. **统一更新卡片标题**（`homeRefreshStaticLabels` / `homeRenderUsage` / `homeRenderTodo`）：
   - `homeSetText('home-usage-spend-label', tf('Spend ({range})', {range: homeRangeLabel(range)}));`
   - `homeSetText('home-usage-tokens-label', tf('Tokens ({range})', {range: homeRangeLabel(range)}));`
   - `homeSetText('home-todo-completion-label', tf('Todo Completion ({range})', {range: homeRangeLabel(range)}));`
4. **Focus Todos meta 与单行日期显示**：
   - `Today` 范围：`meta.textContent = tf('{today} today · {overdue} overdue', {today: Number(summary.todayOpen || 0), overdue: overdue});`
   - `7d` / `30d` 范围：`meta.textContent = tf('{open} open in {range}', {open: Number(summary.open || 0) + Number(summary.inProgress || 0), range: homeRangeLabel(range)});`
   - 单行右侧时间标签（`homeRenderTodoItem(item, today, range)`）：
     - `Today` 范围：保持 `overdue` / `today`；
     - `7d` / `30d` 范围：若 `item.date === today` 显示 `t('today')`，否则显示短日期 `item.date.slice(5)`（如 `12-28`，无 overdue 红字误导，或若 `< today` 保持弱化色显示日期）。
5. **请求参数**：`apiGet('/api/home', {range: homeState.range})`。
6. **事件绑定**（`initHomeView`）：
   ```js
   for (const btn of document.querySelectorAll('#view-home [data-home-range]')) {
     btn.addEventListener('click', () => {
       const raw = btn.dataset.homeRange;
       const next = (raw === '7d' || raw === '30d') ? raw : 'today';
       if (homeState.range === next) { return; }
       homeState.range = next;
       homeToggleSegment('#view-home [data-home-range]', btn);
       loadHomeDashboard();
     });
   }
   ```

#### C. `assets/home.css` & `assets/theme.css` 检查

- `.home-hero-right` 增加 `flex-wrap: wrap; justify-content: flex-end;`，防止中等屏幕宽度下新增 `.range-group` 后与 `.home-hero-left` 挤压重叠。
- 检查 `assets/theme.css` 是否对 `#view-home .range-group` 有任何基于 `.home-kpi-top` 的限定选择器，确保移到 `.home-hero-right` 后 Glass 主题下的 `.seg-pill` 滑动胶囊完全正常。

#### D. `assets/i18n_dict.js` 补充词条

- `'Spend ({range})': '花费（{range}）'`
- `'{open} open in {range}': '{range}内 {open} 项未完成'`

#### E. `assets/todo.js` 默认时间调整

1. `todoState.rangePreset: 'today'`（原 `'7d'`，第 6 行）。
2. `resolveTodoRange` 最终兜底返回 `{startDate: today, endDate: today}`（原 `todoShiftDate(today, -6)`，第 68 行）。
3. 按钮点击回退值 `const preset = btn.dataset.range || 'today';`（原 `'7d'`，第 695 行）。
4. `todoFocusFromHome(text)`（第 617-648 行）**保持** `todoState.rangePreset = 'all'`，避免从 Home 点击逾期 Todo 进入 Todo 页时被当日范围过滤。

---

## 5. 风险与回滚策略

| 风险点 | 影响 | 缓解措施 |
| --- | --- | --- |
| 终端 Agent 长期处于 `Working` 导致 100ms 定时刷新增加 CPU | 仅在侧栏未折叠且存在 `Working` 工作区时运行，与现有 `has_streaming_lx()` 同源 100ms 节拍 | 折叠侧栏自动停止计时；`Blocked` 覆盖 `Working` 时不空转 |
| 旧测试断言“点击侧栏工作区后保持 `sidebar_focused()`” | 单元测试失败 | 检索并更新所有相关鼠标点击焦点测试，同时新增覆盖 Active ws / unopened worktree / Agent / 折叠三角 / 空白处 / History 单击的回归测试 |
| `/api/home` 默认从 `7d` 改为 `today` 影响既有集成测试 | `src/settings/service/home/tests.rs` 断言 `usageRange == "7d"` 失败 | 同步更新 `home/tests.rs` 默认断言为 `"today"`，并新增 `today` / `7d` / `30d` 与旧参数 `usageRange` 兼容测试 |
| Glass 主题下 `.home-hero-right .range-group` 胶囊指示器偏移 | 视觉错位 | 检查 `web.js` 的 `seg-pill` 挂载选择器与 `theme.css` 规则，确保 `.range-group` 自动受控 |
| 前端 JS 静态 ID 或语法回归 | 运行时报错 | 必跑 `cargo test --test web_assets`（校验全部 `getElementById` 与 `node --check`）与 `cargo test settings::service` |

---

## 6. 验证计划

1. **Rust 单元测试与集成测试**：
   - `cargo test ui::left_panel`（新增右对齐 `?` 与 `⠋`、优先级 `Blocked > Working`、折叠父项冒泡、极窄宽度降级测试）
   - `cargo test app::state` / `cargo test event::mouse`（验证点击 Active ws / unopened worktree / Agent 聚焦 `Panes`，非切换操作保持 `Sidebar`）
   - `cargo test db::todo`（新增 `query_todo_open_in_range` 单元测试）
   - `cargo test settings::service::home` & `cargo test settings::service::tests::page`（验证 `/api/home` 的 `today`/`7d`/`30d`、Focus Todos 范围过滤、页面静态契约）
   - `cargo test --test web_assets`（校验 `web.html` + 全部 JS 语法与 DOM ID 一致性）
2. **代码质量检查**：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
3. **人工视觉确认**（由用户运行 `cargo run` 确认）：
   - 左侧栏工作区运行中绿色 `⠋` 动画与 `?` 均贴最右侧，名称截断自然；
   - 点击工作区/Agent 后直接可在主区敲命令；
   - Web Home 顶部统一 `Today | 7d | 30d` 切换正常（Default & Glass 主题），绿墙不受影响；Todo 页打开默认高亮 `Today`。
