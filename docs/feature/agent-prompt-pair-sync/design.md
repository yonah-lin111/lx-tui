# Agent ↔ Prompt 双向配对标识与点击同步 — 设计文档

## 1. 背景与目标

当前 `lx-tui` 已支持将左侧栏 `Agents` 条目与右侧栏 `Prompt` 的某一已保存页建立 1:1 绑定（`AgentPromptRef { item_id, page_id }`），并在标题修改时自动同步标题与模板状态色。但目前存在两个体验痛点：

1. **缺乏直观配对状态反馈**：用户在主区查看某个 Agent 窗格、同时在右侧浏览 Prompt 时，无法一眼判断“当前正在看的 Agent”与“右侧正在编辑的 Prompt 页”是否为已配对的同一组。
2. **跳转路径藏在右键菜单里**：需要右键 Agent 条目点击 `Open prompt` 或右键 Prompt 编辑区点击 `Open agent` 才能跳转到对端，操作链路长且割裂。

### 核心目标

- 在左侧 `Agents` 条目与右侧 `Prompt` 编辑器标题分割线上引入统一的**配对同步按钮 `[⇄]`**，通过双态着色直观区分「已绑定且两侧同时打开配对」与「已绑定但当前未同步」，并在悬停时展示对应 Tooltip。
- 点击任一端的 `⇄` 图标**立刻同步两端**（激活目标 Agent 窗格 + 展开并定位到绑定 Prompt 页），并将键盘焦点切换至对端。
- 移除左侧 `Agents` 条目右键菜单中的 `Open prompt` 与右侧 `Prompt` 编辑器右键菜单中的 `Open agent`（保留 `Unbind agent` 以及工作区/窗格/Todo 菜单中的 `Open prompt`）。

---

## 2. 已确认的需求边界（Grill Me 结论）

| 维度 | 确认方案 |
|---|---|
| **同步配对判定（Synced）** | 严格实时配对：<br>1. 左侧：该 Agent 为当前激活工作区、当前激活 Tab 的聚焦窗格（`tab_index == active_tab && pane_id == focused`），且主区未折叠（`!state.panes_collapsed`）；<br>2. 右侧：右侧栏未折叠（`!state.prompt_collapsed`）、停留在 `RightTab::Prompt`、处于 `PromptMode::Editor` 视图，且当前编辑的 `(item_id, page_id)` 等于该 Agent 绑定的 `AgentPromptRef`，同时工作区作用域一致（同工作区或同仓库 peer worktree，`workspaces_share_prompt_scope`）；<br>3. 单栏紧凑模式（`state.compact_restore.is_some()`）下左右栏无法同时同屏展示，不计为 `Synced`（维持 `Bound` 态，仍可点击同步）。 |
| **显示范围** | 仅**已存在有效绑定**的对象显示 `⇄`：<br>- 左侧 `Agents` 列表：每条已绑定有效已保存 Prompt 页的 Agent 条目显示 `⇄`；未绑定不显示。<br>- 右侧 `Prompt` 区域：仅 `PromptMode::Editor` 视图下，当前打开页已绑定 Agent 时在标题分割线显示 `⇄`；`Tree` / `Pages` 视图及未绑定页不显示。 |
| **图标与配色** | 统一使用按钮 `[⇄]`（3 列宽）：<br>- **已同步配对（`Synced`）**：品红加粗（`Color::Magenta` + `Modifier::BOLD`，显式移除 `DIM`），不与运行绿、阻塞黄、强调青冲突；<br>- **已绑定未同步（`Bound`）**：与 Prompt 工具栏未打开 `[rec]` 按钮同色（列表内 `style::text()`；边框分割线上 `style::agent_prompt_bound_on_border()`，显式重置前景并移除 `DIM`/`BOLD`）。 |
| **Hover Tooltip** | 悬停 `[⇄]` 按钮按当前配对状态展示英文 Tooltip（紧凑模式下不触发）：<br>- 左侧 Agent `[⇄]`：`Bound` 时为 `"sync with bound prompt"`，`Synced` 时为 `"focus bound prompt"`；<br>- 右侧 Prompt `[⇄]`：`Bound` 时为 `"sync with bound agent"`，`Synced` 时为 `"focus bound agent"`。 |
| **摆放位置与窄宽截断** | - **左侧 `Agents` 条目**：放在**第 2 行最右侧**（`└─ <title>  ⇄`）。宽度不足时优先截断第 2 行标题，保证 `⇄` 始终保留。<br>- **右侧 `Prompt` 标题分割线**：放在**同行最右侧**（`├条目名 · 页名────⇄┤`，紧贴右端 `┤` 之前）。宽度不足时优先保留 `⇄`（含左侧 1 列间隔），再按原有优先级截断（条目名 → 页名），`status_rect` 页名点击区同步扣除右侧预留宽度，避免重叠。 |
| **点击交互与焦点归属** | - **点左侧任意已绑定 Agent 的 `⇄`**：无论该 Agent 当前是否激活，立刻激活该 Agent 窗格（切 Tab、若主区折叠则展开）**并**在右侧打开它绑定的 Prompt 页（若 Prompt 钉在别的工作区则释放钉住、若右侧折叠则展开、切到 `Prompt` 标签页与 `Editor` 视图），同步完成后键盘焦点交给**右侧 Prompt 编辑器**，两侧 `⇄` 立刻变品红。<br>- **点右侧 `Prompt` 标题行最右的 `⇄`**：立刻切换并激活绑定的 Agent 窗格（跨工作区时切回目标工作区、若主区折叠则展开），键盘焦点交给**主区该 Agent 窗格**，两侧 `⇄` 立刻变品红。 |
| **右键菜单快速同步与清理** | - 左侧 Agent 右键菜单（`open_agent_menu`）：移除旧 `Open prompt`，仅在已绑定有效 Prompt 页时在 `Edit title` 后提供 `Sync prompt`（`MenuCommand::SyncBoundPrompt`，无需确认，行为与左侧 `[⇄]` 一致）；保留工作区、未打开 worktree、窗格、Todo 条目右键菜单里的 `OpenPrompt`。<br>- 右侧 Prompt 编辑器右键菜单（`open_prompt_editor_menu`）：移除旧 `Open agent`（`OpenBoundAgent`），仅在当前页已绑定 Agent 时在 `Fork Page` 后提供 `Sync agent`（`MenuCommand::SyncBoundAgent`，无需确认，行为与右侧 `[⇄]` 一致），保留 `Unbind agent`。 |

---

## 3. 架构与数据流设计

### 3.1 模块边界（严格遵守 `app/` 与 `ui/` 分离）

```text
src/app/state/sidebar_agents.rs   ── 只读查询：AgentPromptPairState（单一真源）
src/app/update/agent_title.rs     ── 状态变更：sync_agent_with_prompt / sync_prompt_with_agent / 跨 peer 查询
src/app/update/menu.rs            ── 移除 OverlayTarget::Agent 的 OpenPrompt 与 PromptPage 的 OpenBoundAgent
src/app/update/prompt/pages_view.rs ─ 移除 open_prompt_editor_menu 中的 OpenBoundAgent
src/app/overlay.rs                ── 移除死枚举项 MenuCommand::OpenBoundAgent

src/ui/text/workspace.rs          ── 常量 AGENT_PROMPT_SYNC_ICON = "⇄"；移除 MENU_PAGE_OPEN_AGENT
src/ui/style.rs                   ── 语义 Token：agent_prompt_synced / agent_prompt_bound / agent_prompt_bound_on_border
src/ui/overlay/menu.rs            ── 移除 MenuCommand::OpenBoundAgent 渲染分支
src/ui/left_panel/mod.rs          ── 左侧第 2 行最右渲染 ⇄ + agent_sync_at 命中检测
src/ui/right_panel/prompt/header.rs ─ 标题分割线最右渲染 ⇄ + sync_rect + status_rect 宽度避让
src/ui/right_panel/prompt/frame.rs  ─ prompt_sync_rect / prompt_sync_at + 传递 pair_state

src/event/mouse/hit.rs            ── handle_sidebar_press 优先检测 agent_sync_at → sync_agent_with_prompt
src/event/mouse/press.rs          ── 右侧标题行优先检测 prompt_sync_at → sync_prompt_with_agent
```

> **文件行数约束**：`src/ui/left_panel/mod.rs` 当前约 900 行，严格不超过 1000 行上限；新增代码控制在 60 行以内（若接近上限则把 Agents 列表渲染与命中抽入 `src/ui/left_panel/agents.rs`）。

### 3.2 配对状态单一真源（`AgentPromptPairState`）

在 `src/app/state/sidebar_agents.rs` 定义枚举并在 `AppState` 上提供两个对称的只读查询方法，供渲染与命中层共用：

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

```rust
impl AppState {
    /// 查询当前工作区指定 Agent 条目的 Prompt 配对同步状态；无有效绑定返回 None。
    pub fn agent_prompt_pair_state(
        &self,
        workspace: usize,
        tab: usize,
        pane: PaneId,
        kind: crate::detect::AgentKind,
    ) -> Option<AgentPromptPairState> {
        let prompt = crate::app::update::agent_title_prompt(self, workspace, tab, pane, kind)?;
        let left_open = workspace == self.active_workspace
            && !self.panes_collapsed
            && self
                .workspaces
                .get(workspace)
                .is_some_and(|ws| {
                    ws.active_tab == tab
                        && ws
                            .tabs
                            .get(tab)
                            .is_some_and(|t| t.layout.focus() == pane)
                });
        let right_open = !self.prompt_collapsed
            && self.compact_restore.is_none()
            && self.right_tab == super::RightTab::Prompt
            && self.prompt_matches_ref(workspace, prompt);
        if left_open && right_open {
            Some(AgentPromptPairState::Synced)
        } else {
            Some(AgentPromptPairState::Bound)
        }
    }

    /// 右侧 Prompt 面板当前是否正处于 `Editor` 模式并打开着 `workspace` 作用域下的 `prompt`。
    fn prompt_matches_ref(&self, workspace: usize, prompt: super::AgentPromptRef) -> bool {
        let prompt_ws = self.prompt_workspace();
        if !crate::app::update::workspaces_share_prompt_scope(self, workspace, prompt_ws) {
            return false;
        }
        let Some(ws) = self.workspaces.get(prompt_ws) else {
            return false;
        };
        let panel = &ws.prompt_panel;
        panel.mode == crate::app::prompt::PromptMode::Editor
            && panel.editing == Some(crate::app::prompt::PromptEditing::Item(prompt.item_id))
            && panel
                .tree
                .item(prompt.item_id)
                .is_some_and(|item| item.active_page == prompt.page_id)
    }
}
```

#### 右侧 Prompt 编辑器查询：`AppState::prompt_agent_pair_state`

```rust
impl AppState {
    /// 查询右侧 Prompt 面板当前打开页的 Agent 配对同步状态；
    /// 非 `Editor` 模式、临时草稿、未入库页或无绑定 Agent 时返回 None。
    pub fn prompt_agent_pair_state(&self) -> Option<AgentPromptPairState> {
        let prompt_ws = self.prompt_workspace();
        let panel = &self.workspaces.get(prompt_ws)?.prompt_panel;
        if panel.mode != crate::app::prompt::PromptMode::Editor {
            return None;
        }
        let Some(crate::app::prompt::PromptEditing::Item(item_id)) = panel.editing else {
            return None;
        };
        let (_, active_page) = panel.editing_pages()?;
        if active_page.saved().is_none() {
            return None;
        }
        let prompt_ref = super::AgentPromptRef {
            item_id,
            page_id: active_page,
        };
        let (bound_ws, bound_tab, bound_pane, _) =
            crate::app::update::find_agent_bound_to_prompt_in_scope(self, prompt_ws, prompt_ref)?;
        let synced = !self.prompt_collapsed
            && self.compact_restore.is_none()
            && self.right_tab == super::RightTab::Prompt
            && !self.panes_collapsed
            && bound_ws == self.active_workspace
            && self
                .workspaces
                .get(bound_ws)
                .is_some_and(|ws| {
                    ws.active_tab == bound_tab
                        && ws
                            .tabs
                            .get(bound_tab)
                            .is_some_and(|t| t.layout.focus() == bound_pane)
                });
        if synced {
            Some(AgentPromptPairState::Synced)
        } else {
            Some(AgentPromptPairState::Bound)
        }
    }
}
```

> **关键点（跨工作区 / 同仓库 peer worktree 一致性）**：
> - `find_agent_bound_to_prompt_in_scope(state, prompt_ws, prompt_ref)` 先查 `prompt_ws` 本身，未命中再遍历 `sync_target_workspaces(state, prompt_ws)` 中的同仓库 peer worktree。
> - 这样当用户把 Prompt 钉在 worktree A、同时在同仓库 worktree B 打开绑定该页的 Agent 时，两侧的 `Synced` 判定与点击同步完全对称；而不同仓库（`repo_key` 不同或 `cwd == None`）严格隔离，绝不误配。

---

## 4. 关键实现细节与关键代码

### 4.1 语义样式与文案常量

**`src/ui/text/workspace.rs`**：

```rust
/// Agent ↔ Prompt 绑定同步图标（左侧 Agents 条目第 2 行最右 & 右侧 Prompt 标题行最右共用）。
pub const AGENT_PROMPT_SYNC_ICON: &str = "[⇄]";
```

同时删除不再使用的 `pub const MENU_PAGE_OPEN_AGENT: &str = "Open agent";`。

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

### 4.2 左侧 Agents 条目渲染与命中（`src/ui/left_panel/mod.rs`）

#### 数据模型扩展

`AgentListItem<'a>` 新增字段：

```rust
pub struct AgentListItem<'a> {
    // ... 原有字段 ...
    /// 与右侧 Prompt 页的配对同步状态；无有效绑定时为 None。
    pub pair_state: Option<crate::app::state::AgentPromptPairState>,
}
```

在 `agent_items(state)` 中填充：

```rust
let pair_state = state.agent_prompt_pair_state(
    state.active_workspace,
    entry.tab_index,
    entry.pane_id,
    entry.kind,
);
```

#### 第 2 行渲染（右对齐 `⇄`，优先保留图标）

```rust
let title = item
    .title
    .filter(|title| !title.is_empty())
    .unwrap_or(text::AGENT_NO_TITLE);
let prefix = text::agent::TREE_LEAF;
let prefix_w = prefix.width();
let title_style = style::template_page_title(item.status);

if let Some(pair_state) = item.pair_state {
    let icon = text::AGENT_PROMPT_SYNC_ICON;
    let icon_w = icon.width();
    let icon_style = match pair_state {
        AgentPromptPairState::Synced => highlight.patch(style::agent_prompt_synced()),
        AgentPromptPairState::Bound => highlight.patch(style::agent_prompt_bound()),
    };
    if width >= prefix_w + icon_w {
        // 至少预留 1 列间隔（空间足够时）避免标题文字紧贴 `⇄`。
        let gap_w = usize::from(width > prefix_w + icon_w);
        let title_budget = width.saturating_sub(prefix_w + icon_w + gap_w);
        let clipped_title = text::ellipsize_width(title, title_budget);
        let pad_w = width.saturating_sub(prefix_w + clipped_title.width() + icon_w);
        lines.push(Line::from(vec![
            Span::styled(prefix, style::muted().patch(highlight)),
            Span::styled(clipped_title, highlight.patch(title_style)),
            Span::styled(" ".repeat(pad_w), Style::default().patch(highlight)),
            Span::styled(icon, icon_style),
        ]));
    } else if width >= icon_w {
        // 极端窄宽：优先保留最右侧 `⇄`。
        let pad_w = width.saturating_sub(icon_w);
        lines.push(Line::from(vec![
            Span::styled(" ".repeat(pad_w), Style::default().patch(highlight)),
            Span::styled(icon, icon_style),
        ]));
    } else {
        lines.push(Line::default());
    }
} else {
    let clipped_title = text::ellipsize_width(title, width.saturating_sub(prefix_w));
    let title_padding = width.saturating_sub(prefix_w + clipped_title.width());
    lines.push(Line::from(vec![
        Span::styled(prefix, style::muted().patch(highlight)),
        Span::styled(clipped_title, highlight.patch(title_style)),
        Span::styled(" ".repeat(title_padding), Style::default().patch(highlight)),
    ]));
}
```

> **样式叠加关键点**：
> - `highlight` 在非悬停时为 `Style::default()`，悬停时为 `style::selection()`（亮白字 + `Indexed(240)` 灰底）。
> - `highlight.patch(style::agent_prompt_synced())`：灰底保留，前景覆盖为 `Magenta + BOLD`。
> - `highlight.patch(style::agent_prompt_bound())`：`style::text()` 不设前景，非悬停时默认前景、悬停时亮白字 + 灰底，可读性完美。

#### 左侧 `⇄` 点击命中：`agent_sync_at`

```rust
/// Agents 条目第 2 行最右侧 `⇄` 同步图标命中：命中返回条目索引（与 `agent_entries()` 一一对应）。
pub fn agent_sync_at(
    view: &layout::ViewLayout,
    state: &AppState,
    column: u16,
    row: u16,
) -> Option<usize> {
    let list = agents_list_rect(view, state)?;
    let content = agent_content_rect(list);
    if !content.contains((column, row).into()) {
        return None;
    }
    let total = state.agent_entry_count();
    let content_width = match agent_scrollbar_for(list, state, total) {
        Some(_) => content.width.saturating_sub(1),
        None => content.width,
    };
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    if content_width < icon_w {
        return None;
    }
    let rel_y = usize::from(row - content.y);
    // `⇄` 固定在第 2 行（奇数偏移）。
    if rel_y % 2 == 0 {
        return None;
    }
    let icon_x = content.x.saturating_add(content_width.saturating_sub(icon_w));
    if column < icon_x || column >= content.x.saturating_add(content_width) {
        return None;
    }
    let slot = state.agent_scroll.saturating_add(rel_y / 2);
    let entry = state.agent_entries().get(slot).copied()?;
    state
        .agent_prompt_pair_state(
            state.active_workspace,
            entry.tab_index,
            entry.pane_id,
            entry.kind,
        )
        .map(|_| slot)
}
```

并在 `src/ui/mod.rs` 中重导出 `agent_sync_at`。

---

### 4.3 右侧 Prompt 标题分割线渲染与命中（`src/ui/right_panel/prompt/header.rs` & `frame.rs`）

#### 数据结构扩展

`TitleRowData<'a>` 新增 `pair_state` 字段：

```rust
pub struct TitleRowData<'a> {
    pub title: Option<&'a str>,
    pub draft: bool,
    pub page: Option<PageHeaderData<'a>>,
    pub pair_state: Option<AgentPromptPairState>,
}
```

#### 布局与宽度避让（`sync_rect` + `title_content_rect`）

在 `header.rs` 中抽出统一辅助函数，确保 `paint_title_row`、`status_rect`、`sync_rect` 三者使用完全一致的坐标计算：

```rust
/// 标题行最右侧 `⇄` 图标矩形；无绑定或宽度不足时返回 None。
pub fn sync_rect(area: Rect, data: &TitleRowData<'_>) -> Option<Rect> {
    data.pair_state?;
    if area.width == 0 || area.height == 0 {
        return None;
    }
    let title_area = title_text_rect(area);
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    if title_area.width < icon_w {
        return None;
    }
    let x = title_area.right().saturating_sub(icon_w);
    Some(Rect::new(x, title_area.y, icon_w, 1))
}

/// 标题文字可用区：当右侧存在 `⇄` 时扣除图标宽度与 1 列分隔间距，避免标题/页名撞上图标。
fn title_content_rect(area: Rect, has_sync: bool) -> Rect {
    let title_area = title_text_rect(area);
    if !has_sync {
        return title_area;
    }
    let icon_w = u16::try_from(text::AGENT_PROMPT_SYNC_ICON.width()).unwrap_or(1);
    let reserved = icon_w.saturating_add(1);
    Rect {
        width: title_area.width.saturating_sub(reserved),
        ..title_area
    }
}
```

- `status_rect(area, data)` 改用 `title_content_rect(area, data.pair_state.is_some())` 计算 `border_text`，保证页名点击区永不与 `⇄` 重叠。
- `paint_title_row(buf, area, data, status)`：
  1. 在 `title_content_rect(area, data.pair_state.is_some())` 内绘制 `条目名 · 页名`；
  2. 若 `let (Some(pair_state), Some(rect)) = (data.pair_state, sync_rect(area, data))`，在 `rect` 位置绘制 `text::AGENT_PROMPT_SYNC_ICON`，样式为：
     - `Synced` → `style::agent_prompt_synced()`
     - `Bound` → `style::agent_prompt_bound_on_border()`

#### `frame.rs` 对外命中接口

```rust
/// 标题行最右侧 `⇄` 同步图标矩形（渲染与点击命中共用）；仅 Editor 视图且当前页绑定了 Agent 时非空。
pub fn prompt_sync_rect(panel: Rect, state: &AppState) -> Option<Rect> {
    if state.prompt_collapsed || state.right_tab != RightTab::Prompt {
        return None;
    }
    let area = title_row(panel)?;
    let TitleSource::Editor {
        title,
        draft,
        page,
        pair_state,
        ..
    } = title_source(state)
    else {
        return None;
    };
    let data = super::TitleRowData {
        title: title.as_deref().or(Some("")),
        draft,
        page: page_header_data(page.as_ref()),
        pair_state,
    };
    super::sync_rect(area, &data)
}

/// 命中标题行最右侧 `⇄` 同步图标时返回其矩形。
pub fn prompt_sync_at(panel: Rect, state: &AppState, column: u16, row: u16) -> Option<Rect> {
    let rect = prompt_sync_rect(panel, state)?;
    rect.contains((column, row).into()).then_some(rect)
}
```

---

### 4.4 点击同步更新逻辑（`src/app/update/agent_title.rs`）

#### 1. 左侧点击 `⇄`：`sync_agent_with_prompt`

```rust
/// 点击左侧 Agents 条目的 `⇄` 图标：立刻同步激活该 Agent 窗格并在右侧打开其绑定的 Prompt 页，
/// 最终将键盘焦点交给右侧 Prompt 编辑器（与原 `Open prompt` 习惯一致）。
pub fn sync_agent_with_prompt(state: &mut AppState, index: usize) -> bool {
    let Some(entry) = state.agent_entries().get(index).copied() else {
        return false;
    };
    let workspace = state.active_workspace;
    if agent_title_prompt(state, workspace, entry.tab_index, entry.pane_id, entry.kind).is_none() {
        return false;
    }
    if state.panes_collapsed {
        state.panes_collapsed = false;
    }
    // 先把主区切到目标 Agent 窗格（切 Tab + 聚焦窗格），再打开并聚焦右侧绑定 Prompt 页。
    super::pane::focus_agent_pane(state, entry.pane_id);
    open_agent_prompt(state, workspace, entry.tab_index, entry.pane_id, entry.kind)
}
```

> **为什么顺序不能反**：
> 1. `focus_agent_pane` 会把 `active_tab` 和 `tab.layout.focus` 切到 `entry.pane_id`，并把焦点先放到主区；
> 2. 紧接着 `open_agent_prompt` 释放 `prompt_pinned`（如有）、展开右侧栏、切到 `RightTab::Prompt` 并打开 `(item_id, page_id)` 到 `PromptMode::Editor`，最终把键盘焦点落到 Prompt 编辑器；
> 3. 两步完成后：主区当前聚焦窗格 == `entry.pane_id` 且右侧当前编辑页 == 绑定页 → 两侧 `⇄` 立刻同时亮起品红色！

#### 2. 右侧点击 `⇄`：`sync_prompt_with_agent`

```rust
/// 在 `workspace` 及其同仓库 peer 工作区中查找绑定到 `prompt` 的 Agent（优先当前工作区）。
pub fn find_agent_bound_to_prompt_in_scope(
    state: &AppState,
    workspace: usize,
    prompt: AgentPromptRef,
) -> Option<(usize, usize, PaneId, AgentKind)> {
    for ws_idx in sync_target_workspaces(state, workspace) {
        if let Some((tab_index, pane_id, kind)) = find_agent_bound_to_prompt(state, ws_idx, prompt)
        {
            return Some((ws_idx, tab_index, pane_id, kind));
        }
    }
    None
}

/// 点击右侧 Prompt 标题行最右侧的 `⇄` 图标：立刻切换到绑定的 Agent 窗格并聚焦主区。
pub fn sync_prompt_with_agent(state: &mut AppState) -> bool {
    let workspace = state.prompt_workspace();
    let Some((owner, page)) = state.workspaces.get(workspace).and_then(|ws| {
        if ws.prompt_panel.mode != PromptMode::Editor {
            return None;
        }
        let owner = ws.prompt_panel.editing?;
        let (_, active) = ws.prompt_panel.editing_pages()?;
        Some((owner, active))
    }) else {
        return false;
    };
    open_bound_agent_for_prompt(state, workspace, owner, page)
}
```

同时升级 `open_bound_agent_for_prompt` 内部使用 `find_agent_bound_to_prompt_in_scope(state, workspace, prompt)`，使跨同仓库 peer worktree 的绑定也能一键切回目标工作区与窗格！

---

### 4.5 鼠标事件接入（`src/event/mouse/hit.rs` & `src/event/mouse/press.rs`）

1. **`src/event/mouse/hit.rs` (`handle_sidebar_press`)**：
   在 `ui::agent_target_at(...)` **之前**拦截 `ui::agent_sync_at(...)`：
   ```rust
   if let Some(index) = ui::agent_sync_at(view, state, column, row) {
       if update::sync_agent_with_prompt(state, index) {
           ensure_workspace_visible(state, view);
           reveal_active_tab(state, view);
           *dirty = true;
       }
       return true;
   }
   ```
2. **`src/event/mouse/press.rs`**：
   在 `prompt_status_at` 与 `prompt_title_at` 之间（或紧邻 `prompt_status_at`）拦截 `prompt_sync_at`：
   ```rust
   } else if !state.prompt_collapsed
       && ui::right_panel::prompt::frame::prompt_sync_at(
           view.right_panel,
           state,
           mouse.column,
           mouse.row,
       )
       .is_some()
   {
       if update::sync_prompt_with_agent(state) {
           ensure_workspace_visible(state, view);
           reveal_active_tab(state, view);
           *dirty = true;
       }
   ```

---

### 4.6 右键菜单清理清单

1. **`src/app/update/menu.rs`**：
   - `open_agent_menu`：删除 `if prompt_target.is_some() { commands.push(MenuCommand::OpenPrompt); }`。
   - `activate_menu`：
     - 删除 `(Some(MenuCommand::OpenPrompt), OverlayTarget::Agent { .. })` 分支；
     - 将 `(Some(cmd @ (MenuCommand::OpenBoundAgent | MenuCommand::UnbindBoundAgent)), OverlayTarget::PromptPage { .. })` 精简为仅处理 `MenuCommand::UnbindBoundAgent`。
2. **`src/app/update/prompt/pages_view.rs`**：
   - `open_prompt_editor_menu`：删除 `commands.push(MenuCommand::OpenBoundAgent);`，仅保留 `commands.push(MenuCommand::UnbindBoundAgent);`。
   - `bound_agent` 判定同步升级为 `find_agent_bound_to_prompt_in_scope`（与 `prompt_agent_pair_state` 保持一致）。
3. **`src/app/overlay.rs` / `src/ui/overlay/menu.rs` / `src/ui/text/workspace.rs`**：
   - 删除死枚举项 `MenuCommand::OpenBoundAgent`、其显示标签分支与 `MENU_PAGE_OPEN_AGENT` 常量。
   - 注意：**不要**删除 `MenuCommand::OpenPrompt`（工作区、未打开 worktree、窗格、Todo 条目右键菜单仍在使用）。

---

## 5. 边界条件与风险控制

1. **滚动条出现时的列偏移**：左侧 Agents 列表条目超出视口时最右 1 列为滚动条，`list_area.width = content.width - 1`。`agent_sync_at` 与 `render_agents` 使用同一套 `agent_scrollbar_for` 宽度扣减，保证 `⇄` 渲染在滚动条左邻 1 列且命中精准。
2. **滚动偏移（`state.agent_scroll > 0`）**：`agent_sync_at` 按 `state.agent_scroll + rel_y / 2` 计算槽位索引，与 `agent_item_index_at` 一致。
3. **极窄宽度**：
   - 左侧宽度不足以容纳标题时先截断标题保留 `⇄`；
   - 右侧标题分割线宽度不足以同时放 `条目名 · 页名` 和 `⇄` 时，先截断页名、再截断条目名，始终保留最右侧 `⇄`。
4. **模板状态点击区不冲突**：右侧 `status_rect` 使用 `title_content_rect`（已扣除 `⇄` 与 1 列间隔），因此点击 `⇄` 不会误触模板状态循环，点击页名也不会误触同步。
5. **Prompt 面板折叠 / 切到 Todo / 切到 Tree 或 Pages / 紧凑单栏模式**：
   - 任一条件触发时，左侧 `⇄` 自动从品红（`Synced`）退回默认前景色（`Bound`），点击左侧 `⇄` 仍可一键展开并恢复 `Synced`。
6. **既有测试更新**：
   - 现有单测中直接测试 Agent 右键菜单包含 `MenuCommand::OpenPrompt` 或 Prompt 编辑器菜单包含 `MenuCommand::OpenBoundAgent` 的用例（如 `src/app/update/menu/tests.rs`、`src/event/tests/agent_menu.rs`、`src/app/update/prompt/pages_view/tests.rs`、`src/app/overlay/tests.rs`）需同步更新，改为断言菜单不再包含这两项，并补充 `⇄` 点击同步测试。
