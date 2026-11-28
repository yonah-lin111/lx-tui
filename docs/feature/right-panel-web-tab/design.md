# 右侧容器新增 `Web` Tab（复用 `lx` Web 完整能力）— 详细设计 (`design.md`)

- **特性目录**：`docs/feature/right-panel-web-tab/`
- **关联任务**：[`task.md`](task.md)
- **当前状态**：**已实现并完成 Review 修复（待用户 `cargo run` 验收与合并）**（Grill Me 6 项核心边界已确认；T1–T10 及 Review P1–P3 已全部落地）
- **目标定位**：在 `@src/ui/right_panel/` 新增第 3 个标签页 `Web`（无需在终端手动输入 `lx` 命令启动），100% 复用 `src/ui/main_content/lx/` 与 `src/event/chat/web.rs` 的 Web 对话完整能力（DeepSeek / Gemini / Grok 流式思考与正文、Markdown 保真、生图预览与原图下载、`@` 本地文件/图片上传、`/model`、`/resume`、`/new`、`/rewind`、`/rename`、`/report`）。
- **硬性约束**：
  - 不新增 SQLite 表或迁移（Web 对话为纯内存 + 云端同步，与独立 `lx` 一致）；
  - 严格遵守 `app/`（纯状态与更新）、`ui/`（纯只读渲染）、`event/`（IO / 子进程 / 终端事件）、`input/`（纯按键路由）边界；
  - 所有生产代码单文件行数严格控制在 **1000 行以内**（对当前已超/临近上限的文件优先抽取子模块，不堆砌）；
  - 所有用户可见文案一律英文，中文仅用于代码注释与日志。

---

## 0. 代码库现状核验（基于 `codegraph` 与 `codebase-memory-mcp`）

| 事实维度 | 文件与行号 | 当前行数 | 对本设计的关键约束 |
| :--- | :--- | ---: | :--- |
| **右栏 Tab 与焦点枚举** | `src/app/state/interaction.rs:83-87,151-161` | 181 | `RightTab` 仅有 `Prompt / Todo`；`FocusedContainer` 仅有 `Sidebar / Panes / Prompt / Todo`。 |
| **AppState 窗格查找与焦点派生** | `src/app/state.rs:380-409,598-609,746-914` | 925 | `pane_anywhere`/`pane_mut_anywhere` 仅遍历 `workspaces`；`all_pane_ids()` 语义固定为“工作区窗格”（`state/tests.rs:170` 断言不含非工作区槽位）；`compact_panel()` 穷尽匹配 `FocusedContainer`。 |
| **右栏切换与焦点函数** | `src/app/update/right_panel.rs:10-64`、`src/app/update/focus.rs:28-41`、`src/app/update/compact_layout.rs:36-73,124-131` | 64 / 41 / 134 | `focus_right_tab` 穷尽匹配 `RightTab`；`select_right_tab` 的 `else` 分支默认“非 Prompt 即 Todo”；`focus_pane` 无条件 `focus_panes()`。 |
| **右栏容器渲染与底边框** | `src/ui/right_panel/mod.rs:24-195`、`src/ui/controls/panels.rs:112-200`、`src/ui/tooltip.rs:106-165` | 329 / 228 / 306 | `tab_rects` 硬编码 `[Prompt, Todo]`；`render_prompt_pin` 与 `prompt_pin_at` 不区分 Tab（需在 `RightTab::Web` 隐藏 `[pin]`）；`ui/mod.rs:119` 调用 `right_panel::render` 当前未传入 `cache: &mut RenderCache`。 |
| **文案文件上限** | `src/ui/text.rs`（999）、`src/ui/text/workspace.rs:100-102`（756）、`src/ui/text/detail.rs`（92） | 999 / 756 / 92 | `text.rs` 已 999 行禁止新增；`RIGHT_TAB_WEB_LABEL` 放 `text/workspace.rs`，Web `/report` 与命令提示放 `text/detail.rs`。 |
| **主循环已具备完整 lx / Web 泵** | `src/event/mod.rs:348-365,515,607-654`、`src/event/dispatch.rs:33,68,192` | 877 / 292 | 工作区主事件循环**已持有** `ChatStreams`、`pump_chat_streams`、`AppEvent::AiWeb`、`AppEvent::ChatNet`、`AppEvent::LxMentionScanned`、`advance_lx_loading`、`resolve_lx_history`、`resolve_lx_rewind_center` 与 `RenderCache`，无需另造第二套事件泵。 |
| **输入路由静默兜底风险** | `src/input/mod.rs:182-234`、`src/event/input.rs:48-57,307-360,435-511`、`src/event/paste.rs:68-160` | 662 / 726 / 508 | `route_for_pane` 是 `if` 链而非 `match`，不加 `FocusedContainer::Web` 分支会把按键静默编码发给终端 PTY；`apply_lx_input` 与 `handle_lx_paste` 当前硬编码取 `active_tab().layout.focus()`。 |
| **鼠标路由与几何闸门** | `src/event/mouse/press.rs`（1009）、`press/lx.rs:34`（723）、`hit.rs:819-833`（904）、`wheel.rs:587-664,889`（967）、`hover.rs:81-92,248-448`（515）、`drag.rs:559-659`（979） | 1009 / 723 / 904 / 967 / 515 / 979 | `press.rs:554` 对 `!prompt_panel_active` 一律吞点击；`hit.rs:826` 对非 Prompt 返回 `Rect::ZERO`；`press/lx.rs:34` 无条件 `update::focus_pane`；`press.rs` 已达 1009 行，必须借机外提辅助函数使行数回落至 ≤1000。 |
| **`lx` 欢迎页、斜杠与 Web 报告** | `src/app/state/lx.rs`（977）、`lx/slash.rs:157-166,559-570`（763）、`ui/main_content/lx.rs`（855）、`page_layout.rs`（391）、`brand.rs`（655）、`update/pane.rs`（920）、`update/chat/web.rs`（841）、`web_report.rs`（249）、`event/chat/web.rs`（959）、`web/report.rs`（85） | — | `lx.rs` 仅余 23 行；`page_layout` 与 `brand` 共享布局/命中；`SlashCommand::AI_WEB_ALL` 含 `Exit`；`web_report::on_web_report_finished` 目前原地切同一窗格的 `LxEntry`。 |
| **独立 `lx` CLI 与新标签启动** | `src/cli/mod.rs:29-34,135-158`（190）、`src/main.rs:65-67,111-136`（145）、`src/app/update/workspace.rs:255-266`、`src/detect/mod.rs:86-107` | 190 / 145 / — / 431 | `lx chat` 目前仅支持 `-C/--cd`；`create_agent_tab` 将同一条命令同时写入 `terminal_agent_command`（持久）与 `pending_launch.command`（150ms 后写入 PTY）。 |

---

## 1. 目标、非目标与 Grill Me 确认决策

### 1.1 目标

1. 在右侧统一容器顶边框新增 `Web` Tab（`Prompt │ Todo │ Web`），无需终端输入命令即可点击打开并直接使用完整 Web 对话能力。
2. 完整复用 `src/ui/main_content/lx/` 的渲染/交互/滚动/选区/浮层/Toast 与 `src/event/chat/web.rs`、`src/app/update/chat/web.rs` 的业务状态机，杜绝复制粘贴第二套聊天代码。
3. 支持右侧 `Web` 的专属体验优化：纯 Web 欢迎页（`LX Web` 字标 + 直接展示 `DeepSeek · Gemini · Grok` 且 `←`/`→` 直切）、全局单实例保活、隐藏 `/exit`、保留 `/report [note]` 并跨容器在当前激活工作区新建 `Native`/`Hybrid` 独立 `lx` 标签页填入折叠报告芯片。

### 1.2 非目标

- 不改独立 `lx` 窗口（`lx` / `lx chat`）既有 4 入口欢迎页、`Tab` 二级焦点、`/exit` 或同窗格 `/report` 行为。
- 不新增 SQLite 表或迁移（Web 聊天继续纯内存 + 云端同步；`right_tab` 继续不持久化、启动恒为 `Prompt`）。
- 不修改 `Prompt` 与 `Todo` Tab 的既有功能、快捷键或存储语义。
- 不修改 `src/chat/web/*.js` 浏览器驱动脚本协议（直接复用）。

### 1.3 Grill Me 已确认决策汇总

| 编号 | 决策主题 | 已确认结论 |
| :--- | :--- | :--- |
| **D1** | 欢迎页形态与入口锁定 | 右侧 `Web` Tab 永久锁死为纯 Web 视图：隐藏 4 个一级入口行（`Native · Hybrid · Automation · Web`），欢迎页直接展示 `LX` 像素图标（**右侧添加 `Web` 字样**，窄屏放不下则隐藏图标）+ Tip + `DeepSeek · Gemini · Grok` 站点行（首页常驻下划线，空输入 `←`/`→` 或点击直接切站，无需 `Tab` 下沉）。 |
| **D2** | 作用域与生命周期 | **全局共享一份实例**：切左侧工作区或切 `Prompt`/`Todo`/`Web` Tab 时，站点选择、对话记录、草稿、模型配置与后台生成流均保活不断；`@` 文件扫描根与发送文件相对路径基准动态跟随当前激活工作区（优先焦点终端实时 cwd，回退当前激活工作区 cwd）。 |
| **D3** | `/report [note]` 跨容器交接 | **保留 `/report [note]`** 与 `Native Agent / Hybrid Agent / Cancel` 目标选择面板；本地 API 模型总结成功后，通过一次性 `0o600` 临时 handoff 文件 + CLI 参数在**当前激活工作区**新建终端 Tab 启动独立 `lx`，自动进入所选 `Native`/`Hybrid` 空白会话并在输入框顶部插入 `[Pasted web report N lines]` 折叠芯片（不自动发送）。 |
| **D4** | `/report` 成功后焦点与右侧状态 | 新建的 `lx` 终端标签页在当前激活工作区自动激活并获得焦点（焦点切回 `FocusedContainer::Panes`）；右侧 `Web` Tab **原样保留原 Web 对话不清空**，仍停留在 `Web` Tab 上。 |
| **D5** | `/exit` 与退出快捷键边界 | 右侧 `Web` Tab **隐藏 `/exit`**，斜杠命令面板仅展示 6 个可用命令（`/model`、`/resume`、`/new`、`/rewind`、`/rename`、`/report`）；手敲 `/exit`、空输入 `Ctrl+D` / 双击 `Ctrl+C` 均不退出整个 `lx-tui` 应用。 |
| **D6** | 右侧容器外框排布与底边框 | 顶边框 Tab 顺序为 `Prompt │ Todo │ Web`（极窄从尾部依次丢弃 `Web` → `Todo` → `Prompt`）；`Web` Tab 下底边框左侧显示**当前激活工作区身份**（如 `lx-tui · b:dev`，同 `Prompt` 格式），右侧仅保留 `[▶]` 折叠按钮（隐藏仅作用于 Prompt 的 `[pin]`）。 |

---

## 2. 总体架构与核心数据流

### 2.1 核心架构选择：全局 `AppState.right_web_id` + `AppState.right_web: Pane`

为实现**零业务逻辑复制**且不破坏既有窗格/PTY/布局不变量，右侧 `Web` Tab 在 `AppState` 中持有一对全局专属字段（与 `AppState.prompt` 同级）：

- `pub right_web_id: PaneId`（由 `PaneId::alloc()` 在 `AppState::demo()` 分配，全局唯一）
- `pub right_web: Pane`（经 `Pane::right_web()` 构造：`kind = PaneKind::Placeholder`、`view = PaneView::Lx`、`lx = Lx::web_only()`、`terminal = TerminalState::new(1, 1)`）

```text
┌─────────────────────────────────────────────────────────────────────────┐
│                              AppState                                   │
│  workspaces: Vec<Workspace>          (工作区 PTY 窗格树)                 │
│  prompt: Prompt (id = P_prompt)      (全局 Prompt 编辑器，按工作区换内容) │
│  todo: TodoState                     (全局 Todo 面板)                    │
│  right_web_id: PaneId (P_web) ──┐    (全局 Web 面板，跨工作区/Tab 保活)   │
│  right_web: Pane (Lx::web_only) ┘                                       │
│  right_tab: RightTab::{Prompt | Todo | Web}                             │
│  focused: FocusedContainer::{Sidebar | Panes | Prompt | Todo | Web}     │
└─────────────────────────────────────────────────────────────────────────┘
         │
         ├── pane_anywhere(id) / pane_mut_anywhere(id)
         │     └─ 先匹配 is_right_web_pane(id) → Some(&self.right_web)
         │        → 所有 app::update::chat::* / event::chat::web::* /
         │          show_lx_toast / RenderCache 天然透明命中！
         │
         ├── all_pane_ids()               → 仅工作区窗格（保持现有不变量与单测不变）
         ├── all_active_pty_pane_ids()    → 仅活跃工作区窗格（永不为 right_web 起 PTY）
         ├── workspace_for_pane(id)       → 对 right_web 返回 None（不误绑 DB/git 键）
         ├── all_lx_pane_ids()            → all_pane_ids() + [right_web_id]（非 standalone）
         │     └─ 统一驱动 loading 心跳 / toast 过期与悬停 / slash 时钟 /
         │        @ 扫描根同步 / RenderCache retain / AI Web 改名删会话广播
         │
         └── active_lx_pane_id()
               ├─ web_focused() && right_tab == Web → Some(right_web_id)
               └─ 否则 → 当前标签焦点窗格（仅 PaneView::Lx）
                     └─ 统一路由 keyboard (Routed::Lx)、paste、copy/cut 选区
```

### 2.2 为什么 `geometry.rects` 保持只登记 `state.prompt.id()`（不重复 push `right_web_id`）

- `geometry.rects` 中的 `(state.prompt.id(), view.right_panel)` 承担右栏分割线拖拽（`prompt_boundary_hit`）、全局 Toast 锚点（`ui::toast::rect`）和 `last_rects` 变更检测。若把同一个 `view.right_panel` 矩形再 push 一次给 `right_web_id`，会导致 `pane_at` 撞矩形与分割线判定错乱。
- 因此 `geometry.rects` **保持完全不动**；在所有需要按 `PaneId` 查 lx 几何的路径（`resize_panes`、`resolve_lx_history`、`resolve_lx_rewind_center`、`hover`、`drag`、`wheel`、`autoscroll`、`copy_lx_selection`、`lx_toast_at`）通过统一只读辅助函数 `right_web_visible_rect(state, view) -> Option<Rect>` 获取右栏矩形（条件：`!state.standalone_lx && state.right_tab == RightTab::Web && (!state.prompt_collapsed || view.compact) && view.right_panel.width > 2 && view.right_panel.height > 2`），内框为 `tiling::pane_inner_rect(view.right_panel)`。

### 2.3 右侧 `Web` 端到端渲染与事件流

```text
用户点击顶边框 [ Web ] Tab
  └─ press.rs → update::select_right_tab(state, RightTab::Web)
        ├─ state.set_focus(FocusedContainer::Web)
        ├─ 提交 Todo 编辑、清 Prompt/Todo 瞬时面板与选区
        ├─ 触发 state.prompt_resize_pending = true（确保 right_web.lx 立即同步最新右栏宽/高）
        └─ 下一帧 ui::render_cached
              └─ right_panel::render(frame, &view, state, cache)
                    ├─ 外框 Block::bordered()（focused = state.web_focused()）
                    ├─ paint_tabs: ┌ Prompt │ Todo │ Web ───┐
                    ├─ render_bottom: └lx-tui · b:dev───[▶]┘（无 [pin]）
                    └─ right_panel::web::render(inner, buf, state, cache)
                          └─ ui::main_content::lx::render_with_paste_items(
                               inner, buf, &state.right_web.lx, state.web_focused(),
                               web_selection, cache.pane(state.right_web_id), ...
                             )
```

---

## 3. 模块一：右侧容器外框与焦点 / 状态模型

### 3.1 枚举与 `AppState` 扩展

#### (1) `src/app/state/interaction.rs`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightTab {
    #[default]
    Prompt,
    Todo,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FocusedContainer {
    Sidebar,
    #[default]
    Panes,
    Prompt,
    Todo,
    Web,
}
```

#### (2) `src/app/state/pane.rs`

为 `Pane` 新增构造器 `Pane::right_web()`（避免业务层手拼占位字段）：

```rust
impl Pane {
    /// 构造右侧容器全局 `Web` 面板专用的纯内存 `Lx` 占位窗格（不启动 PTY）。
    pub fn right_web() -> Self {
        let mut pane = Self::new();
        pane.kind = PaneKind::Placeholder;
        pane.view = PaneView::Lx;
        pane.terminal = Terminal::new(1, 1);
        pane.lx = Lx::web_only();
        pane
    }
}
```

#### (3) `src/app/state.rs`（当前 925 行，预计增 ~35 行 → ~960 行）

- 字段：`pub right_web_id: PaneId,` 与 `pub right_web: Pane,`（在 `AppState::demo()` 中初始化为 `right_web_id: PaneId::alloc()`、`right_web: Pane::right_web()`，并立即调用一次 `apply_ai_web_status` 填充默认状态行 `"DeepSeek"`，确保首帧打开即有完整底栏状态）。
- 新增只读/派生方法：

```rust
/// 右侧 Web 面板是否持有键盘焦点。
pub fn web_focused(&self) -> bool {
    self.focused == FocusedContainer::Web
}

/// 指定标识是否为全局右侧 `Web` 面板（独立 `lx` 窗口模式下恒为 false）。
pub fn is_right_web_pane(&self, id: PaneId) -> bool {
    !self.standalone_lx && id == self.right_web_id
}

/// 当前接收 `Lx` 输入/粘贴/选区复制的目标窗格标识。
pub fn active_lx_pane_id(&self) -> Option<PaneId> {
    if !self.standalone_lx && self.web_focused() && self.right_tab == RightTab::Web {
        return Some(self.right_web_id);
    }
    let id = self.active_tab().layout.focus();
    self.pane_anywhere(id)
        .filter(|pane| pane.view == PaneView::Lx)
        .map(|_| id)
}

/// 全部可能承载 `Lx` 视图的窗格标识：工作区窗格 + 全局右侧 `Web` 面板。
pub fn all_lx_pane_ids(&self) -> Vec<PaneId> {
    let mut ids = self.all_pane_ids();
    if !self.standalone_lx {
        ids.push(self.right_web_id);
    }
    ids
}

/// AI Web 路径引用（`@` 扫描与发送文件解析）的工作目录基准。
/// 右侧 `Web` 全局共享，动态跟随当前激活工作区（优先焦点终端实时 cwd，回退工作区 cwd）。
pub fn web_reference_root_for_pane(&self, id: PaneId) -> Option<PathBuf> {
    if self.is_right_web_pane(id) {
        return self
            .active_terminal_cwd()
            .or_else(|| self.active_workspace().cwd.clone());
    }
    self.pane_anywhere(id)
        .and_then(|pane| pane.cwd.clone())
        .or_else(|| self.workspace_cwd_for_pane(id))
}
```

- 同步修改：
  - `compact_panel()`：`FocusedContainer::Prompt | FocusedContainer::Todo | FocusedContainer::Web => Some(CompactPanel::Right)`
  - `pane_anywhere(id)` / `pane_mut_anywhere(id)`：入口先判 `if self.is_right_web_pane(id) { return Some(&self.right_web); }`
  - `has_streaming_lx()`：改为遍历 `self.all_lx_pane_ids()`（使右侧 Web 即使切回 `Prompt`/`Todo` 也能驱动后台 loading 帧与最终结算）

### 3.2 右栏切换、焦点与紧凑模式

#### (1) `src/app/update/right_panel.rs`

```rust
pub fn select_right_tab(state: &mut AppState, tab: RightTab) -> bool {
    let changed = focus_right_tab(state, tab);
    if state.right_tab == tab {
        return changed;
    }
    let prev = state.right_tab;
    commit_todo_edit(state);
    state.right_tab = tab;
    state.right_tab_hover = None;
    state.prompt_drag = None;
    state.todo_hover = None;
    state.todo_drag = None;
    state.todo_scroll_drag = None;
    state.todo_row_click = None;
    state.todo_input_drag = false;
    state.todo.scope_list.hover = None;
    state.todo.scope_list.scroll_drag = None;
    if prev == RightTab::Web {
        clear_right_web_transient_state(state);
    }
    match tab {
        RightTab::Prompt => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
        }
    if prev == RightTab::Prompt {
        clear_selection(state); // prompt 选区
        state.prompt.clear_panel(); // 块/斜杠/提及/引用/粘贴面板
        state.prompt_tree_hover = None; // 列表悬停行
        state.prompt_recent_hover = None; // recent 抽屉悬停行
    } else if prev == RightTab::Web {
        clear_right_web_transient_state(state);
    }
    match tab {
        RightTab::Prompt => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
        }
        RightTab::Todo => {}
        RightTab::Web => {
            state.prompt_resize_pending = true;
            state.todo.scope_list.search.clear_selection();
            super::chat::web::apply_ai_web_status(&mut state.right_web.lx);
        }
    }
    true
}

/// 切离或折叠右侧 `Web` Tab 时只收起指向可见位置的瞬时浮层/选区/拖拽现场；
/// 对话记录、草稿、选中站点、模型配置与在途流/报告全量保活。
pub(crate) fn clear_right_web_transient_state(state: &mut AppState) {
    let web_id = state.right_web_id;
    state.right_web.lx.clear_transient_popups();
    if state.lx_selection.as_ref().is_some_and(|s| s.pane() == web_id) {
        state.lx_selection = None;
    }
    if state.lx_input_drag == Some(web_id) {
        state.lx_input_drag = None;
    }
    if state.lx_history_scroll_drag.is_some_and(|(id, _)| id == web_id) {
        state.lx_history_scroll_drag = None;
    }
    if state.lx_scroll_drag.is_some_and(|(id, _)| id == web_id) {
        state.lx_scroll_drag = None;
    }
    if state.lx_card_press.as_ref().is_some_and(|(id, _)| *id == web_id) {
        state.lx_card_press = None;
    }
    state.right_web.lx.chat.hover = None;
    state.right_web.lx.chat.jump_bottom_hover = false;
}

fn focus_right_tab(state: &mut AppState, tab: RightTab) -> bool {
    state.set_focus(match tab {
        RightTab::Prompt => FocusedContainer::Prompt,
        RightTab::Todo => FocusedContainer::Todo,
        RightTab::Web => FocusedContainer::Web,
    })
}

/// 右侧 Web 面板当前是否处于激活可见态（桌面未折叠或紧凑正展示右栏）。
pub fn web_panel_active(state: &AppState) -> bool {
    state.is_right_web_visible()
}
```

> **`Lx::clear_transient_popups()`**（放在 `src/app/state/lx/web.rs`）：清 `panel = None`、`refer = None`、`refer_suppressed = false`、`slash = None`、`mention.suppress()`（保留缓存）、`paste_cancel()`、`text_paste_cancel()`、`clear_preview_selection()`、`clear_text_selection()`，**不动** `input`、`cursor`、`undo/redo`、`chat`、`ai_web_site`、`ai_web_config`、`web_report`。

#### (2) `src/app/update/focus.rs`

新增 `focus_right_web(state)` 与 `focus_lx_pane(state, id)`：

```rust
/// 聚焦右侧 `Web` 面板（要求容器未折叠且停在 `Web` Tab，或在紧凑态全屏打开右栏）。
pub fn focus_right_web(state: &mut AppState) -> bool {
    if state.standalone_lx || state.right_tab != RightTab::Web {
        return false;
    }
    super::todo::commit_todo_edit(state);
    state.prompt.clear_panel();
    state.set_focus(FocusedContainer::Web)
}

/// 聚焦任意 `Lx` 窗格：右侧全局 Web 面板切到 `FocusedContainer::Web`，其余切回工作区窗格。
pub fn focus_lx_pane(state: &mut AppState, id: PaneId) {
    if state.is_right_web_pane(id) {
        focus_right_web(state);
    } else {
        focus_pane(state, id);
    }
}
```

#### (3) `src/app/update/compact_layout.rs` & `src/ui/widgets/compact_header.rs`

- `compact_layout.rs:38`：`FocusedContainer::Prompt | FocusedContainer::Todo | FocusedContainer::Web`
- `compact_layout.rs:68`：补充 `FocusedContainer::Web => state.right_tab = RightTab::Web,`
- `compact_layout.rs:125`：`if state.prompt_focused() || state.todo_focused() || state.web_focused()`
- `compact_header.rs:35`：`let right_active = state.prompt_focused() || state.todo_focused() || state.web_focused();`

### 3.3 右侧容器渲染、底边框与 `[pin]` 隐藏

#### (1) `src/ui/text/workspace.rs`

```rust
pub const RIGHT_TAB_PROMPT_LABEL: &str = "Prompt";
pub const RIGHT_TAB_TODO_LABEL: &str = "Todo";
pub const RIGHT_TAB_WEB_LABEL: &str = "Web";
```

#### (2) `src/ui/right_panel/mod.rs` & `src/ui/mod.rs`

- `tab_label`: 新增 `RightTab::Web => text::RIGHT_TAB_WEB_LABEL`
- `tab_rects`: `for tab in [RightTab::Prompt, RightTab::Todo, RightTab::Web]`（宽度不足自然从尾部依次丢弃 `Web` → `Todo` → `Prompt`）
- `render(frame, view, state, cache: &mut super::RenderCache)`（`src/ui/mod.rs:119` 同步把 `cache` 传入）：
  - `focused` 匹配新增 `RightTab::Web => state.web_focused()`
  - 面板体分发新增 `RightTab::Web => web::render(frame, area, state, cache)`（`web::render` 内部调用 `tiling::pane_inner_rect(panel)`）
- `render_bottom`:
  - `RightTab::Web` 端留白跳过 `prompt_pin_button`，只给 `[▶]` 折叠按钮留位：`area.right().saturating_sub(PANEL_BUTTON_WIDTH + PANEL_BUTTON_MARGIN + 1)`；
  - 左侧取当前激活工作区身份：`state.workspaces.get(state.active_workspace).map(Workspace::identity)` → `paint_identity_spans`。

#### (3) `[pin]` 按钮在 `RightTab::Web` 下的三处隐藏闸门

1. `src/ui/controls/panels.rs::render_prompt_pin`: `if state.prompt_collapsed || state.right_tab == RightTab::Web { return; }`
2. `src/ui/controls/panels.rs::prompt_pin_at`: 增加 `&& state.right_tab != RightTab::Web`
3. `src/ui/tooltip.rs:106`: 增加 `&& state.right_tab != RightTab::Web`

#### (4) 新建 `src/ui/right_panel/web.rs`（~40 行）

```rust
//! 右侧统一容器 `Web` 面板体：直接复用 `ui::main_content::lx` 渲染全局 `state.right_web`。

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::state::AppState;
use crate::ui::{RenderCache, main_content};

pub(super) fn render(
    frame: &mut Frame<'_>,
    panel: Rect,
    state: &AppState,
    cache: &mut RenderCache,
) -> Option<(u16, u16)> {
    let inner = tiling::pane_inner_rect(panel);
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let pane_id = state.right_web_id;
    let selection = state
        .lx_selection
        .as_ref()
        .filter(|sel| sel.pane() == pane_id);
    main_content::lx::render_with_paste_items(
        inner,
        frame.buffer_mut(),
        &state.right_web.lx,
        state.web_focused(),
        selection,
        cache.pane(pane_id),
        state.effective_sandbox_for_pane(pane_id).mode,
        None,
        &state.paste_config.custom_items,
    )
    .map(|(row, col)| (inner.x.saturating_add(col), inner.y.saturating_add(row)))
}
```

---

## 4. 模块二：`Lx::web_only` 欢迎页、纯 Web 导航与命令裁剪

### 4.1 `Lx.web_only` 状态与构造

- `src/app/state/lx.rs`（977 行，仅加 3 行）：在 `Lx` 结构体 `entry: LxEntry` 后新增 `pub web_only: bool,`；`Lx::build` 中初始化 `web_only: false`。
- `src/app/state/lx/web.rs`：新增 `Lx::web_only()` 与 `Lx::clear_transient_popups()`：

```rust
impl Lx {
    /// 构造仅承载 Web 模式的 `Lx` 实例（右侧 `Web` Tab 使用）：
    /// 锁定 `LxEntry::AiWeb`，隐藏一级入口行与 `/exit`，支持首页 `←`/`→` 直切站点。
    pub fn web_only() -> Self {
        let mut lx = Self::new();
        lx.entry = LxEntry::AiWeb;
        lx.web_only = true;
        lx
    }
}
```

### 4.2 `LX Web` 像素字标锁排与纯 Web 欢迎页布局

#### (1) `src/ui/main_content/lx/brand.rs`

- 常量与布局宽：
  - `LX` 像素画宽 `LOGO_WIDTH = 20`，高 `LOGO_ROWS = 7`；
  - 右侧间隔 1 列 + `text::LX_ENTRY_AI_WEB`（`"Web"`，3 列）→ 组合总宽 `WEB_LOGO_WIDTH = 24`。
- `place_icon_with_wordmark(tip_y, region_top, content_x, content_w, web_only)`:
  - `let total_w = if web_only { WEB_LOGO_WIDTH } else { LOGO_WIDTH };`
  - `if content_w < total_w { return None; }`（窄右栏 `< 24` 列时优雅隐藏图标，保住 Tip + 站点行 + 输入框）；
  - `let x = content_x + content_w.saturating_sub(total_w) / 2;`
  - 保留 `place_icon` 作为 `web_only = false` 的薄包装，零破坏既有调用与单测。
- `draw_web_wordmark(grid, ix, iy)`:
  - 在 `wx = ix + LOGO_WIDTH + 1`、`wy = iy + LOGO_ROWS - 1`（与 `LX` 像素底边基线对齐）逐字符绘制 `"Web"`，采用 `style::lx_entry_label_style(LxEntry::AiWeb, pos, len, true)`（Web 品牌天蓝→粉渐变 + 加粗）。

#### (2) `src/ui/main_content/lx/page_layout.rs`

- `Layout` 结构体新增 `pub web_row: Option<Rect>,`（`Layout::empty` 置 `None`）。
- 在 `layout_with_openclaw` 中当 `lx.web_only == true` 时：
  1. `entries` 留空（彻底隐藏 4 个一级入口 `Native · Hybrid · Automation · Web`）；
  2. 主槽高度 `entries_h = ENTRY_HEIGHT`（1 行），紧随 `brand::UNDERLINE_ROWS`（1 行），`desired_below = 0`（无二级行），使 `DeepSeek · Gemini · Grok` 精确落在原一级入口的视觉居中槽位；
  3. `entries_ok` 成立时写入 `out.web_row = Some(Rect::new(content_x, entries_top, content_w, ENTRY_HEIGHT + brand::UNDERLINE_ROWS))`，`out.inventory = None`；
  4. `out.icon` 改为调用 `brand::place_icon_with_wordmark(tip_y, region_top, content_x, content_w, lx.web_only)`。

```text
┌ Prompt │ Todo │ Web ─────────────────────┐
│                                          │
│         [20×7 LX 像素字标] Web            │   ← 整体居中（宽 24；<24 隐藏）
│                                          │
│   Tip: Chat with DeepSeek / Gemini / ... │   ← Tip 行（单行居中截断）
│                                          │
│       DeepSeek  ·  Gemini  ·  Grok       │   ← web_row 主槽（直接居中）
│       ────────                           │   ← 首页常驻下划线（is_home()）
│                                          │
│ ──────────────────────────────────────── │
│ > Ask anything…                          │
│ ──────────────────────────────────────── │
│ DeepSeek · think                         │   ← lx 底部状态栏
└lx-tui · b:dev────────────────────────[▶]─┘   ← 容器底边框（无 [pin]）
```

#### (3) `src/ui/main_content/lx.rs`

- 渲染分支（`lx.rs:411-458`）：
  ```rust
  if let Some((ix, iy)) = lay.icon {
      brand::draw_icon(&mut grid, ix, iy, lx.entry);
      if lx.web_only {
          brand::draw_web_wordmark(&mut grid, ix, iy);
      }
  }
  ...
  if lx.web_only {
      if let Some(rect) = lay.web_row {
          brand::draw_ai_web_sites(&mut grid, rect, lx.ai_web_site, lx.is_home());
      }
  } else {
      brand::draw_entries(&mut grid, lx.entry, &lay.entries, lay.horizontal, !web_sub_focus);
      if let Some(rect) = lay.inventory { ... }
  }
  ```
- 命中函数 `ai_web_site_hit(area, lx, column, row)`：
  ```rust
  if !lx.web_only && lx.entry != LxEntry::AiWeb {
      return None;
  }
  let lay = layout(area, lx);
  let row_rect = lay.web_row.or(lay.inventory)?;
  brand::place_ai_web_sites(row_rect)
      .into_iter()
      .find(|(_, rect)| rect.contains((column, row).into()))
      .map(|(site, _)| site)
  ```
- `entry_hit_with_openclaw`: `lx.web_only` 时 `lay.entries` 为空，天然返回 `None`（永不触发一级入口切换）。

### 4.3 首页键盘导航与入口锁定

#### (1) `src/app/update/pane.rs`

抽出公共纯函数 `home_nav_ready(lx: &Lx, panel_open: bool) -> bool`（消除原 551-561 与 647-656 两处重复代码）：

- **`Left` / `Right`**（在 `home_nav_ready && lx.input.is_empty()` 时）：
  - 若 `lx.web_only || (lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus)` → 直接调用 `entry::set_ai_web_site(state, pane_id, next)`；
  - 否则 → `entry::set_lx_entry(state, pane_id, next)`。
- **`Tab`**（在 `home_nav_ready` 时）：
  - 若 `lx.web_only` → **静默无动作**（已直接位于站点层，无需下沉）；
  - 否则按原逻辑在 `AiWeb` 下翻转 `ai_web_site_focus`。
- **`Esc`**：`web_only` 下 `ai_web_site_focus` 恒为 `false`，直接走原有清空展开芯片 / 停止流逻辑。

#### (2) `src/app/update/pane/entry.rs`

- `set_lx_entry(state, pane, entry)` 开头加保护：
  ```rust
  if state.pane_anywhere(pane).is_some_and(|p| p.lx.web_only) && entry != LxEntry::AiWeb {
      return;
  }
  ```
- `set_ai_web_site(state, pane, site)`：`web_only` 时保持 `ai_web_site_focus = false`（下划线直接由 `lx.is_home()` 驱动，无需二级焦点位）。

### 4.4 斜杠命令裁剪（隐藏 `/exit`）

- `src/app/state/lx/slash.rs`：
  - 新增常量：
    ```rust
    /// 右侧纯 Web 面板可用命令集合（不含 `/exit`，避免误导或退出整应用）。
    pub const RIGHT_WEB_ALL: [SlashCommand; 6] = [
        SlashCommand::Model,
        SlashCommand::Resume,
        SlashCommand::New,
        SlashCommand::Rewind,
        SlashCommand::Rename,
        SlashCommand::Report,
    ];
    ```
  - 新增 `SlashPanel::command_entries_for_mode(entry, web_only, query)`（原 `command_entries_for(entry, query)` 委托它）：`web_only == true` 时在 `RIGHT_WEB_ALL` 中匹配，其余保持原集合。
- `src/app/update/chat/slash.rs`：
  - `refresh_slash_panel` 改为传 `lx.web_only`；
  - `apply_slash_command`（`341-367`）与 `try_send_ai_web`（`src/app/update/chat/web.rs:78-123`）：
    - 当 `web_only == true` 且命令为 `SlashCommand::Exit` 时，按不支持命令拒绝，弹出 `InputHintLevel::Warning` + 既有的 `text::LX_WEB_ALLOWED_CMDS`（`"Only /model, /new, /resume, /rename, /rewind, and /report are available in Web"`），绝不退出应用；
    - 当 `web_only == false` 且独立窗口 `AiWeb` 手敲 `/exit` 时，仍走 `SlashCommand::Exit`。

---

## 5. 模块三：事件循环、输入路由与键鼠 / 滚动 / 选区 / Toast 全链路接线

### 5.1 键盘与粘贴路由

1. **`src/input/mod.rs:222` 之后**：
   ```rust
   if focus == FocusedContainer::Web {
       return lx_input_key(key).map(Routed::Lx);
   }
   ```
   > **关键安全不变量**：此分支必须放在 `if pane_lx` 与 `encode_key_with_super_c` 之前；否则右侧 `Web` 持焦点时按键会泄漏进主区终端 PTY。
2. **`src/app/update/pane.rs::apply_lx_input`**：
   - 将 `let pane_id = state.active_tab().layout.focus();` 改为 `let Some(pane_id) = state.active_lx_pane_id() else { return false; };`；
   - 后续全部通过 `state.pane_mut_anywhere(pane_id)` 读取目标窗格（而非 `state.active_pane_mut()`）。
3. **`src/event/input.rs`**：
   - `Routed::Lx(command)`（307-360 行）：将 `state.active_pane()` / `state.active_tab().layout.focus()` 全部改为 `state.active_lx_pane_id()` + `state.pane_anywhere(pane_id)`；
   - `copy_lx_selection` / `cut_lx_selection`（536-640 行）：将目标窗格改为 `state.active_lx_pane_id()`，并在取窗格矩形时通过 `lx_pane_rect(state, rects, view, pane)` 兼容右侧 `Web`（返回 `view.right_panel`）；
   - `handle_paste_event`（458-505 行）：通过 `state.active_lx_pane_id()` 统一工作区 `Lx` 窗格与右侧 `Web` 面板的粘贴分派（调用 `paste::handle_lx_paste_for`）。
4. **`src/event/paste.rs`**：
   - 将 `handle_lx_paste(state, text)` 拆出 `pub(super) fn handle_lx_paste_for(state: &mut AppState, pane_id: PaneId, text: String) -> bool`（通过 `state.pane_mut_anywhere(pane_id)`），原 `handle_lx_paste` 保留为测试辅助。

### 5.2 鼠标左键 / 右键 / 悬停 / 滚轮 / 拖拽 / 自动滚动

统一在 `src/event/mouse/hit.rs` 提供纯几何助手（避免散落重复条件）：

```rust
/// 右侧 `Web` Tab 当前可见时返回其外框矩形；不可见返回 None。
pub(crate) fn right_web_rect(state: &AppState, view: &ui::layout::ViewLayout) -> Option<Rect> {
    if state.standalone_lx || state.right_tab != RightTab::Web {
        return None;
    }
    if state.prompt_collapsed && !view.compact {
        return None;
    }
    (view.right_panel.width > 2 && view.right_panel.height > 2).then_some(view.right_panel)
}

/// 按 `PaneId` 查 `Lx` 窗格的外框矩形（兼容工作区窗格与全局右侧 `Web`）。
pub(crate) fn lx_pane_rect(
    state: &AppState,
    rects: &[(PaneId, Rect)],
    view: &ui::layout::ViewLayout,
    pane: PaneId,
) -> Option<Rect> {
    if state.is_right_web_pane(pane) {
        return right_web_rect(state, view);
    }
    rects.iter().find(|(id, _)| *id == pane).map(|(_, rect)| *rect)
}
```

逐文件接线：

| 文件 | 精准改动点 |
| :--- | :--- |
| **`src/event/mouse/press.rs`**（当前 1009 行） | 在 `RightTab::Todo` 块（553 行）之后、`!prompt_panel_active` 吞点击（554 行）之前新增 6 行分派：命中 `right_web_rect` 内框 → 委托 `lx::handle_lx_pane_mouse_down_left(mouse, state, state.right_web_id, inner, cache, dirty)`；右键在 `handle_mouse_down_right` 同位置处理 `Ctrl+RightClick` 或吞掉。同时把 `press.rs` 中一段独立的 Todo 点击处理提取到 `press/todo.rs`（或复用已有 helper），使 `press.rs` 净减少行数回落至 **≤ 980 行**。 |
| **`src/event/mouse/press/lx.rs`** | 第 34 行 `update::focus_pane(state, pane);` 改为 `update::focus_lx_pane(state, pane);`；其余所有点击（站点切换、输入框定位/拖选、历史卡片展开/折叠、代码块 `[❐]` 复制、生图原图下载、`Ctrl+Click` 打开超链接、回到底部、滚动条、`@`/`/`/粘贴/WebReport 面板）直接按 `pane` + `inner` 100% 复用！ |
| **`src/event/mouse/hit.rs`** | `lx_toast_at` 与 `dismiss_lx_toast_outside` 额外检查 `right_web_rect` + `state.right_web_id`，使右侧 Web 内 Toast 的点击关闭、悬停暂停与窗格隔离完全生效。 |
| **`src/event/mouse/hover.rs`** | 第 86 行 `all_pane_ids()` 改 `all_lx_pane_ids()`；lx 面板/回到底部/卡片折叠悬停（248-366 行）构建 `lx_rects` 时若 `right_web_rect` 为 `Some(rect)` 则追加 `(state.right_web_id, rect)`。 |
| **`src/event/mouse/wheel.rs`** | 1) `wheel_lx_selection` 改用 `lx_pane_rect`；2) `pane == state.prompt.id()`（587 行）与 compact 兜底（889 行）：若 `state.right_tab == RightTab::Web`，直接落入同一份 lx 滚轮处理逻辑（滚动 `/`、`@`、历史、输入框）。 |
| **`src/event/mouse/drag.rs` & `autoscroll.rs`** | 所有 `lx_selection`、`lx_input_drag`、`lx_history_scroll_drag`、`lx_input_scroll_drag`、`lx_card_press` 的矩形查询均改用 `hit::lx_pane_rect(state, rects, view, pane)`，使历史拖选、边缘自动滚动、拖拽滚动条 thumb 全部无缝工作。 |

### 5.3 事件循环、尺寸同步与生命周期接线

| 文件 | 精准改动点 |
| :--- | :--- |
| **`src/app/update/pane.rs::resize_panes`** | `*id == state.prompt.id()` 分支内同步调整 `state.right_web.lx` 尺寸：`let (lx_cols, lx_rows) = tiling::lx_input_size(*rect); state.right_web.lx.resize(lx_cols, lx_rows);`（面板尺寸变化时若 `right_web` 尺寸改变则清理旧的 `lx_selection`）。 |
| **`src/event/mod.rs:627-642`** | 在 `resolve_lx_rewind_center` 与 `resolve_lx_history` 前，若 `hit::right_web_rect(state, &geometry.view)` 为 `Some(rect)`，将 `(state.right_web_id, rect)` 纳入 `lx_rects` 一并解析，确保置顶用户消息行、视口行数与双击 `Esc` 居中定位准确无误。 |
| **`src/event/session.rs:127`** | `let alive = state.all_lx_pane_ids(); ui_cache.retain_panes(&alive);`（保活 `right_web_id` 的渲染缓存）。 |
| **`src/app/update/pane/popups.rs`** | `lx_mention_root_for_pane` 委托 `state.web_reference_root_for_pane(pane)`；`sync_all_lx_mention_roots` 与 `mark_all_lx_mention_cache_dirty` 改遍历 `all_lx_pane_ids()`；`take_lx_mention_scan_requests` 额外检查 `state.right_web_id`（当 `state.right_tab == RightTab::Web` 时发起扫描）。 |
| **`src/app/update/chat/web.rs:155`** | `try_send_ai_web` 的 `reference_root` 改为 `state.web_reference_root_for_pane(pane).unwrap_or_else(|| PathBuf::from("."))`（确保右侧 Web 的 `@` 相对路径与 `@` 面板扫描根 100% 一致）。 |
| **`src/app/update/resume_edit.rs:210,355-370`** | `discard_stale_resume_edit` 放行 `edit.pane == state.right_web_id && state.right_tab == RightTab::Web`；`all_pane_ids()` 改 `all_lx_pane_ids()`。 |
| **`src/app/update/selection/mod.rs`** | `clear_selection` 清理 `state.lx_selection` 时包含 `right_web_id`；`has_visible_selection` 的 `match state.right_tab` 新增 `RightTab::Web => state.lx_selection.as_ref().is_some_and(|s| s.pane() == state.right_web_id && !s.is_empty()) || state.right_web.lx.has_input_selection()`。 |
| **`src/app/update/interaction.rs`、`chat/loading.rs`、`chat/session.rs`、`chat/viewport.rs`、`event/chat/web.rs`** | 所有面向 `lx` 窗格的遍历（toast 过期/到期唤醒、slash 面板时钟、loading 心跳、`refresh_all_lx_status`、云端会话重命名/删除广播）将 `all_pane_ids()` 切换为 `all_lx_pane_ids()`。 |

---

## 6. 模块四：右侧 Web `/report [note]` 跨容器交接

### 6.1 完整交互与数据流

```text
[右侧 Web Tab（DeepSeek / Gemini / Grok，已有 ≥1 轮完整对话）]
  │
  ├─ 用户执行 `/report` 或 `/report <note>`
  ├─ 打开 SlashPanel::WebReport（Native Agent / Hybrid Agent / Cancel）
  ├─ 选中 Native Agent 或 Hybrid Agent → 登记 lx.web_report → Effect::GenerateWebReport
  │     （生成期间留在右侧 Web，chat_bar 展示 `Generating report... (Ns)`）
  │
  ├─ 本地 API 模型总结完成 → AiWebEvent::ReportFinished { pane: right_web_id, operation_id, result }
  │
  └─ app/update/chat/web_report.rs::on_web_report_finished:
        ├─ 校验 operation_id / entry / site / session_id，清空 target.lx.web_report = None
        ├─ 若 Err(msg) → 留在右侧 Web 弹 Toast，原对话无损
        └─ 若 Ok(body) && state.is_right_web_pane(pane):
              ├─ **不清空、不重置** state.right_web 的对话内容，不切换 right_tab
              └─ 入队 Effect::LaunchWebReportTab {
                   pane,
                   workspace: state.active_workspace,
                   target_entry: pending.target_entry, // Native | Hybrid
                   source,                             // "{site}:{session_id}"
                   body,
                 }
                    │
                    ▼
[事件层 src/event/chat/web/report.rs::launch_report_tab]
  1. 清理 ~/.lx-t[-dev]/tmp/ 中超过 1 小时的陈旧 web-report-*.json
  2. 原子写入 0o600 临时文件 ~/.lx-t[-dev]/tmp/web-report-<id>.json：
       { "entry": "native" | "hybrid", "source": "...", "body": "..." }
  3. 组装两条命令（使用 current_exe() + platform::shell_quote_path，兜底 "lx"）：
       - persisted_cmd = "<quoted_exe> chat"（落入 terminal_agent_command，重启/恢复不带已删临时文件）
       - launch_cmd    = "<quoted_exe> chat --entry native --report-file <quoted_path>"
  4. 调用 update::create_agent_tab_with_launch_command(state, ws, &persisted_cmd, &launch_cmd)
       ├─ 在当前激活工作区新建终端标签页并激活
       ├─ 焦点自动切回 FocusedContainer::Panes（新标签页根窗格）
       └─ 150ms 后 PTY 写入 launch_cmd\r
  5. 右侧 Web 弹 Default Toast `Report opened in new tab`
                    │
                    ▼
[新标签页 PTY 启动独立 lx（src/cli/mod.rs + src/main.rs）]
  1. parse_chat 解析 `--entry native|hybrid` 与 `--report-file <path>`
  2. run_standalone_lx:
       ├─ 设置 pane.lx.entry = entry（并刷新 status）
       ├─ 读取并立即删除 report_file（失败仅记 warn，不崩溃）
       ├─ 调用 pane.lx.insert_report_chip(FoldedKind::WebReport, &source, &body)
       └─ 弹 Default Toast `Report added to input`（芯片已躺输入框顶部、不自动发送）
```

### 6.2 关键代码设计

#### (1) `src/app/effects.rs`

```rust
/// 右侧 Web `/report` 总结完成：写一次性 handoff 文件并在当前激活工作区新建终端 Tab 启动独立 `lx`。
LaunchWebReportTab {
    pane: PaneId,
    workspace: usize,
    target_entry: crate::app::state::LxEntry,
    source: String,
    body: String,
},
```

#### (2) `src/app/update/workspace.rs`

拆分 `create_agent_tab` 为薄包装 + `create_agent_tab_with_launch_command`：

```rust
pub fn create_agent_tab(state: &mut AppState, workspace: usize, command: &str) -> Option<PaneId> {
    create_agent_tab_with_launch_command(state, workspace, command, command)
}

/// 新建终端标签并分别登记持久重拉命令与本次一次性启动命令。
pub fn create_agent_tab_with_launch_command(
    state: &mut AppState,
    workspace: usize,
    persisted_command: &str,
    launch_command: &str,
) -> Option<PaneId> {
    let pane = create_terminal_tab(state, workspace)?;
    let target = state.pane_mut_anywhere(pane)?;
    target.agent = None;
    target.terminal_agent_command = Some(persisted_command.to_string());
    target.pending_launch = Some(PendingAgentLaunch {
        command: launch_command.to_string(),
        at: Instant::now() + AGENT_LAUNCH_DELAY,
    });
    mark_workspace_layout_dirty(state, workspace);
    Some(pane)
}
```

#### (3) `src/cli/mod.rs` & `src/main.rs`

```rust
// src/cli/mod.rs
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatCli {
    pub cwd: Option<PathBuf>,
    pub entry: Option<crate::app::state::LxEntry>,
    pub report_file: Option<PathBuf>,
}
```

- `parse_chat` 新增 `--entry <native|hybrid|automation|web>`（大小写不敏感解析为 `LxEntry`，非法值报清晰错误）与 `--report-file <path>`（用于内部 handoff，同步更新 `help.rs` 中 chat 帮助说明）。
- `run_standalone_lx` 构造完 `AppState::standalone_lx()` 后：
  - 若 `cli.entry` 为 `Some(entry)`，设置 `pane.lx.entry = entry` 并刷新状态行；
  - 若 `cli.report_file` 为 `Some(path)`，读取 JSON (`WebReportHandoff { entry, source, body }`) 并立即 `std::fs::remove_file(&path)`：
    - 若 JSON 携带有效 `entry` 则兜底同步；
    - 调用 `pane.lx.insert_report_chip(FoldedKind::WebReport, &handoff.source, &handoff.body)`；
    - 写入 `pane.lx.toast` 提示 `text::detail::LX_REPORT_FILLED`。

#### (4) 临时 Handoff 文件安全约束（`src/event/chat/web/report.rs`）

- 目录：`crate::config::user_data_root()?.join("tmp")`（与生产 `~/.lx-t` / 开发 `~/.lx-t-dev` 隔离一致）。
- 权限：经 `crate::platform::write_file_atomic` 写入，并在 Unix 下通过 `crate::platform::restrict_file_permissions` 收紧为 `0o600`（防止多用户环境泄露报告内容）。
- 清理：每次写入前尽力扫描同目录 `web-report-*.json`，删除 mtime 超过 1 小时的陈旧文件；正常启动消费后由子进程立即删除。

---

## 7. 边界条件、失败模式与不变量

| 编号 | 场景 / 失败模式 | 预期处理与不变量 |
| :--- | :--- | :--- |
| **E1** | 右侧 `Web` 正在流式生成（DeepSeek/Gemini/Grok），用户切去 `Prompt` 或 `Todo` Tab 或切工作区 | `right_web` 位于 `AppState` 全局，流不被取消；`has_streaming_lx()` 与 `advance_lx_loading()` 通过 `all_lx_pane_ids()` 持续推进；切回 `Web` Tab 即刻看到最新流式/完成结果。 |
| **E2** | 右侧 `Web` 持焦点时敲键盘、粘贴或按 `Ctrl+C`/`Ctrl+D` | `input::route_for_pane` 优先命中 `FocusedContainer::Web => Routed::Lx`，绝不泄漏进主区终端 PTY；无 `standalone.rs` 的 `Ctrl+D`/双击 `Ctrl+C` 退出逻辑，绝不误退整个 `lx-tui`。 |
| **E3** | 右侧 `Web` 输入 `/exit` 或在 `/` 面板搜索 `exit` | `RIGHT_WEB_ALL` 不含 `Exit`，面板无此项；手敲 `/exit` 回车触发 Warning 提示且不置 `should_quit`。 |
| **E4** | 右侧 `Web` 欢迎页按 `←`/`→`/`Tab` | 空输入且无浮层时 `←`/`→` 直接循环切 `DeepSeek / Gemini / Grok`，`Tab` 静默无动作；非空输入时 `←`/`→` 正常移动输入光标。 |
| **E5** | 右侧 `Web` 打开 `/resume` 并按 `Shift+Enter` 打开编辑模态 | `discard_stale_resume_edit` 识别 `edit.pane == right_web_id && right_tab == Web`，弹窗不被误关闭；提交改名/删除后经 `all_lx_pane_ids()` 同步更新右侧 Web 会话标题或清空当前会话；弹窗关闭后 Toast 正确落入 `right_web.lx.toast`。 |
| **E6** | 右侧 `Web` 使用 `@` 选文件上传后，用户切换左侧工作区 | `sync_all_lx_mention_roots` 每帧追踪 `web_reference_root_for_pane(right_web_id)`（当前激活工作区/焦点终端 cwd），切换工作区后自动刷新 `@` 文件扫描根，发送时文件解析基准同源。 |
| **E7** | 右侧 `Web` 执行 `/report` 后，用户在总结生成期间切到 `Prompt` Tab | 总结在后台继续执行；完成后校验 `operation_id / site / session_id` 仍匹配（不强制要求当前停在 `Web` Tab！），成功后照常在当前激活工作区新建 `Native`/`Hybrid` 标签页并切焦点；若用户在生成期间在 `Web` Tab 内执行 `/new` 或切站点，则 `web_report` 被清空、迟到结果静默丢弃。 |
| **E8** | `/report` 写临时 handoff 文件失败，或目标工作区已被关闭 | 写文件失败时留在右侧 `Web` 弹 Danger Toast，不创建半成品标签页；若 `workspace` 下标因工作区关闭越界，自动回退 `state.active_workspace`。 |
| **E9** | 窄右栏（`< 24` 列或放不下 `Web` Tab）与紧凑布局（`< 100` 列） | 宽度不足依次从尾部丢弃 `Web` → `Todo` → `Prompt`；内容宽 `< 24` 列隐藏 `LX Web` 图标保留 Tip + 站点行 + 输入框；紧凑模式下 `FocusedContainer::Web` 映射 `CompactPanel::Right`，`[panel]` 高亮并正常全屏展开/收起。 |
| **E10** | 主区与右栏通过 `<>` 交换左右位置（`prompt_left = true`） | 整个右侧容器（含 `Web` Tab）随 `view.right_panel` 搬到左侧，`right_web_rect` 与所有鼠标/滚动/Toast 坐标全部取自 `view.right_panel`，行为完全一致。 |
| **E11** | 右侧 `Web` 拖选文本复制或点代码块 `[❐]` 复制 | `copy_lx_selection` 经 `active_lx_pane_id()` 与 `lx_pane_rect()` 取 `right_web_id` 与 `view.right_panel`，复制成功 Toast 落入 `right_web.lx.toast`（夹在右栏内部，不横穿主区）。 |
| **E12** | 新建 `lx` 标签页的持久化与重启 | `terminal_agent_command` 只保存干净的 `<exe> chat`（不含已删除的 `--report-file`），关闭重启或 `Restart` 菜单不会报文件不存在。 |

---

## 8. 文件行数预算与拆分策略（严格 ≤ 1000 行）

| 文件 | 现有行数 | 预计变动 | 改后预计 | 拆分 / 控行策略 |
| :--- | ---: | ---: | ---: | :--- |
| `src/ui/text.rs` | 999 | **0** | **999** | 新文案放 `text/workspace.rs`（756 → ~758）与 `text/detail.rs`（92 → ~100） |
| `src/event/mouse/press.rs` | **1009** | **-80 ~ -100** | **~920** | 将 `RightTab::Todo` 左键分派块抽出至 `src/event/mouse/press/todo.rs`（~130 行），同时加入 6 行 `RightTab::Web` 分派，顺手把 `press.rs` 压回 1000 行安全区 |
| `src/app/state/lx.rs` | 977 | +3 | **~980** | `Lx::web_only()` 与 `clear_transient_popups()` 写在 `src/app/state/lx/web.rs` |
| `src/event/mouse/drag.rs` | 979 | +8 | **~987** | 复用 `hit::lx_pane_rect`，不写重复判断 |
| `src/event/mouse/wheel.rs` | 967 | +14 | **~981** | 复用既有 lx 滚轮处理分支 |
| `src/event/chat/web.rs` | 959 | +8 | **~967** | `LaunchWebReportTab` 落 `src/event/chat/web/report.rs`（85 → ~170） |
| `src/app/state.rs` | 925 | +38 | **~963** | 仅放核心字段与 4 个小方法 |
| `src/app/update/pane.rs` | 920 | +10 | **~930** | 抽 `home_nav_ready` 去重抵消新增行数 |
| `src/event/mouse/hit.rs` | 904 | +26 | **~930** | 集中放 `right_web_rect` 与 `lx_pane_rect` |
| `src/ui/right_panel/web.rs` | 新增 | +40 | **~40** | 薄渲染适配器，测试放 `src/ui/right_panel/web/tests.rs` |
| `src/event/mouse/press/todo.rs` | 新增 | ~130 | **~130** | 从 `press.rs` 拆出 Todo 左键点击处理 |

---

## 9. 文档同步与测试验证计划

### 9.1 文档同步

实施完成后同步更新：
- `docs/standards/project-directory-structure.md`：更新 `ui/right_panel/` 描述（`Prompt`/`Todo`/`Web` 与 `right_panel/web.rs`）。
- `docs/standards/tui-design-requirements.md`：更新右侧统一容器段，补充 `Web` Tab 顶边框顺序、底边框工作区身份与隐藏 `[pin]`、纯 Web 欢迎页与 `LX Web` 字标、全局保活与 `/report` 新建 `lx` 标签页语义。

### 9.2 测试与校验矩阵

- **单元测试（随被测模块拆分）**：
  - `src/app/state/tests.rs`：`all_pane_ids` 仍不含 `right_web_id`；`all_lx_pane_ids` 包含 `right_web_id`；`pane_anywhere`/`pane_mut_anywhere` 透明命中 `right_web_id`；`workspace_for_pane(right_web_id) == None`；`active_lx_pane_id` 与 `compact_panel` 映射正确。
  - `src/app/update/right_panel/tests.rs`（或既有右栏测试）：`select_right_tab(Web)` 聚焦 `FocusedContainer::Web`；切走 `Web` 收起瞬时面板/选区但完整保留消息、草稿、站点与在途流；`focus_lx_pane(right_web_id)` 聚焦 `FocusedContainer::Web` 不改主区焦点。
  - `src/app/update/chat/web/tests.rs` & `web_report/tests.rs`：`web_only` 隐藏 `/exit` 并拒绝手敲 `/exit`；首页 `←`/`→` 直切站点、`Tab` 空操作、`set_lx_entry(Native)` 被拒；右侧 `Web` `/report` 成功后发出 `Effect::LaunchWebReportTab` 且保留原 Web 对话不清空。
  - `src/ui/main_content/lx/tests.rs`：`Lx::web_only()` 隐藏 4 入口、渲染 `LX Web` 组合字标、窄屏 `< 24` 隐藏图标、主槽渲染 `DeepSeek · Gemini · Grok` 且 `is_home()` 下划线常亮、`ai_web_site_hit` 精确命中。
  - `src/ui/right_panel/tests.rs` & `src/ui/right_panel/web/tests.rs`：顶边框渲染 `Prompt │ Todo │ Web`、窄屏尾部丢弃顺序（先 `Web` 再 `Todo`）、`Web` Tab 底边框显示激活工作区身份且隐藏 `[pin]`、内容区正常渲染 Web 欢迎页与硬件光标。
  - `src/input/tests.rs`：`FocusedContainer::Web` 按键路由为 `Routed::Lx`，绝不泄漏进 `Routed::Pane`。
  - `src/cli/tests/args_and_help_tests.rs`：`lx chat --entry native --report-file <path>` 解析与非法 `--entry` 报错。
  - `src/event/tests/`：点击 `Web` Tab 切换并聚焦、点击 Web 内容区不穿透、点击站点切换、滚轮/悬停/拖拽选区复制、`/report` 写临时文件并创建 `PendingAgentLaunch`、`/resume` 编辑弹窗不被 `discard_stale_resume_edit` 误关闭。
- **精确编译与规范校验**：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - 按受影响模块定向运行 `cargo test` 及最终全量 `cargo test`
- **人工实机确认**：用户运行 `cargo run` 验证右侧 `Web` Tab 外观（`LX Web` 字标、站点切换、底边框无 `[pin]`）、DeepSeek/Gemini/Grok 实际流式对话、切 Tab 后台保活与 `/report` 新开 `Native`/`Hybrid` 标签页体验。
