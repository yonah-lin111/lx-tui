# 左侧栏 WS Loading / 主区聚焦 & Web 首页统一时间范围与 Todo 默认当日 — 执行清单

> 对应设计文档：`docs/feature/sidebar-ws-loading-focus-and-web-home-range/design.md`  
> 评审报告：`docs/feature/sidebar-ws-loading-focus-and-web-home-range/review.md`  
> 状态：**主体已完成，正在执行 Review 修复（P1–P3）**

---

## 阶段一：左侧栏 Workspace Loading 与状态标记右对齐

### T1. 扩展 `AppState` 工作区聚合状态与侧栏 Loading 帧计数
- **涉及文件**：
  - `src/app/state/compact.rs`（约 156–200 行）
  - `src/app/state.rs`（`AppState` 结构体与初始化）
  - `src/app/update/chat/loading.rs`（或 `src/app/update/workspace.rs`）与 `src/app/update/mod.rs`（导出）
- **改动要点**：
  1. 在 `src/app/state/compact.rs` 新增 `pub enum WorkspaceAgentBadge { Blocked, Working }` 并从 `src/app/state.rs` 重导出。
  2. 新增 `AppState::workspace_agent_badge(&self, workspace_index: usize) -> Option<WorkspaceAgentBadge>`：
     - 远程工作区直接返回 `None`；
     - 扫描工作区全部标签与窗格：内置 `PaneView::Lx` 取 `pane.lx.agent_state()`，终端窗格在 `pane.agent.is_some()` 时取 `pane.retained_terminal_agent()`；
     - 遇 `Blocked` 立即短路返回 `Some(WorkspaceAgentBadge::Blocked)`，否则若存在 `Working` 返回 `Some(WorkspaceAgentBadge::Working)`。
  3. 简化 `workspace_waiting_attention()` 为 `self.workspace_agent_badge(idx) == Some(WorkspaceAgentBadge::Blocked)`。
  4. 新增 `AppState::has_working_workspace_badge(&self) -> bool`（零分配短路扫描）。
  5. 在 `AppState` 新增 `pub sidebar_loading_frame: usize`（初始值 `0`），并在 `update` 新增 `pub fn advance_sidebar_loading(state: &mut AppState) -> bool`（侧栏折叠或无 `Working` 徽标时返回 `false`）。
- **验收标准**：
  - 同一工作区同时存在 `Blocked` 与 `Working` Agent 时返回 `Blocked`；
  - 仅存在 `Working` 终端 Agent（如 `lx`/`claude`/`codex`）时 `has_working_workspace_badge()` 为 `true`。

### T2. 接入事件循环 100ms 动画节拍
- **涉及文件**：
  - `src/event/mod.rs`（约 586–599 行）
- **改动要点**：
  - 将 `let streaming = state.has_streaming_lx();` 扩展为同时判定 `sidebar_animating = !state.sidebar_collapsed && state.has_working_workspace_badge()`。
  - 当 `lx_animating || sidebar_animating` 时维护 `spinner_at`（100ms 间隔），到点分别按需调用 `update::advance_lx_loading(state)` 与 `update::advance_sidebar_loading(state)` 并置 `dirty = true`；两者皆空时清零 `spinner_at`。
- **验收标准**：
  - 仅终端 Agent `Working` 且侧栏展开时，每 100ms 推进 `sidebar_loading_frame`；
  - 侧栏折叠或无 `Working` 工作区时，不触发空闲定时器唤醒。

### T3. 左侧栏工作区条目右对齐渲染 `?` 与绿色盲文 Loading
- **涉及文件**：
  - `src/ui/style.rs`（约 200 / 357 行附近）
  - `src/ui/left_panel/mod.rs`（`workspace_items`，约 132–312 行）
- **改动要点**：
  1. 在 `src/ui/style.rs` 新增 `pub fn workspace_working_spinner() -> Style`（复用 `agent_status(AgentState::Working)` 绿色加粗）。
  2. 在 `workspace_items` 中：
     - 将 `waiting_flags` 升级为 `badges: Vec<Option<WorkspaceAgentBadge>>`；
     - 折叠父工作区通过 `merge_badge` 向上冒泡隐藏子项状态（优先级 `Blocked > Working`）；
     - 渲染 `Blocked` 为 `text::TAB_ASK_MARKER`（`style::tab_ask_marker()`），`Working` 为 `text::SESSION_RUNNING_FRAMES[state.sidebar_loading_frame % frames.len()]`（`style::workspace_working_spinner()`）；
     - 计算 `pad = width.saturating_sub(left_used + badge_slot_width)`，插入空格将 `?` / `⠋` 精确推至最右侧；名称超宽时先 `ellipsize` 截断名称，保留至少 1 列间隔（极窄退化为 0 间隔）与状态符；hover/drag 叠加 `highlight` 背景不破坏前景。
- **验收标准**：
  - `?` 与 `⠋` 均严格位于 `list_area` 最右列；
  - 名称过长时截断名称且状态符不丢失；
  - 折叠父项隐藏子项中含 `Working` / `Blocked` 时正确冒泡显示。

### T4. 补充阶段一单元测试
- **涉及文件**：
  - `src/ui/left_panel/tests/mod.rs`（或新建 `src/ui/left_panel/tests/workspace_status.rs` 并在 `mod.rs` 声明，遵守测试外部文件规范）
- **测试用例**：
  1. 终端 Agent（`lx` / `claude`）处于 `Working` 时，工作区行最右侧渲染绿色盲文帧，推进 `sidebar_loading_frame` 后字形按 `SESSION_RUNNING_FRAMES` 变化；
  2. 同时存在 `Blocked` 与 `Working` 时最右侧仅渲染 `?`；
  3. 折叠 git worktree 父项时，隐藏子项的 `Working` 冒泡到父项，子项含 `Blocked` 时父项显示 `?`；
  4. 窄宽度下优先截断工作区名称，最右侧状态符仍完整可见；
  5. 远程工作区不显示任何状态符。

---

## 阶段二：左侧栏切换 Workspace / Agent 后焦点聚焦主区域

### T5. 更新侧栏点击分派的焦点切换逻辑
- **涉及文件**：
  - `src/event/mouse/hit.rs`（约 65–112 行）
- **改动要点**：
  1. `ui::workspace_item_at` 分支（第 95–103 行）：将 `update::focus_sidebar(state)` 替换为 `update::focus_panes(state)`。
  2. `ui::workspace_unopened_at` 分支（第 104–111 行）：将 `update::focus_sidebar(state)` 替换为 `update::focus_panes(state)`。
  3. 核查 `ui::agent_item_index_at` 分支（第 65–85 行）已通过 `activate_agent_item` → `focus_agent_pane` → `focus_pane` 聚焦 `Panes`，确认无回退到 `Sidebar` 的路径。
  4. 保持 `workspace_group_toggle_at`、History 搜索框/单击、侧栏空白处点击的原有焦点行为不变。
- **验收标准**：
  - 点击任意 Active 工作区（含当前已激活项）、未打开 worktree、Agent 项后，`state.panes_focused() == true`；
  - 从 `Prompt` / `Todo` / `Docs` / `Web` 聚焦态点击左侧栏工作区后，焦点切回 `Panes`（Todo 行内编辑正常提交）；
  - 点击侧栏空白处、折叠三角、History 单击/搜索框不误切焦点到 `Panes`。

### T6. 更新并补充阶段二焦点回归测试
- **涉及文件**：
  - 检查并更新受影响的既有测试（搜索 `focus_sidebar` / `sidebar_focused` 相关鼠标点击测试）
  - 在对应鼠标事件测试外部文件新增：点击 Active ws、点击未打开 worktree、点击 Agent、从 Todo 聚焦点 ws、点击侧栏空白/折叠三角/History 单击的焦点断言测试。

---

## 阶段三：Web 首页统一时间范围（除绿墙外）+ Todo 页默认当日

### T7. 扩展 DB Todo 范围未完成查询
- **涉及文件**：
  - `src/db/todo/query.rs`
  - `src/db/todo/query/tests.rs`
- **改动要点**：
  1. 在 `src/db/todo/query.rs` 新增 `pub fn query_todo_open_in_range(&self, start_date: &str, end_date: &str, limit: usize) -> Result<Vec<TodoItemRow>>`：
     - 过滤 `entry_date >= start_date AND entry_date <= end_date AND status != 'done'`；
     - 排序：`in_progress` 优先于 `todo`，再按 `P0..P3`、`entry_date DESC`、`position ASC`、`id ASC`，`LIMIT` 钳制 `1..=20`。
  2. 在 `src/db/todo/query/tests.rs` 新增单元测试验证窗口边界、状态/优先级排序、排除 `done` 与 `limit` 截断。

### T8. 升级 `/api/home` 后端支持统一 `range=today|7d|30d`
- **涉及文件**：
  - `src/settings/service/home.rs`
  - `src/settings/service/home/tests.rs`
- **改动要点**：
  1. 将 `HomeUsageRange` 重构为 `HomeRange { Today, Days7, Days30 }`：
     - 解析优先读 `range`，兼容旧参数 `usageRange`，缺省返回 `HomeRange::Today`；非法值返回 HTTP 422。
  2. `HomeOverviewResponse` 输出 `range` 与 `usageRange`（同值）；`HomeTodoSection` 新增 `range` 字段并按 `range.days()` 设置 `range_days`（`1 | 7 | 30`）。
  3. `build_usage` 接入 `HomeRange`（`Today` 起点为本地今日 `00:00:00.000`）。
  4. `build_todo` 接入 `HomeRange`：
     - `query_todo_summary` 使用 `[shift_date(today, -(days - 1)), today]`；
     - `Focus Todos`：`Today` 沿用 `query_todo_home`（今日 + 逾期未完成），`7d` / `30d` 使用 `query_todo_open_in_range`。
  5. `build_heatmap` 保持固定 `HEATMAP_DAYS = 365`，`build_settings` 保持静态。
  6. 更新并扩充 `src/settings/service/home/tests.rs`（覆盖默认 `today`、`7d`、`30d`、旧参数 `usageRange` 兼容、非法值 422、Todo Completion 与 Focus Todos 随范围变化、Heatmap 恒为 365 天）。

### T9. 调整 Web 前端 Home 视图与样式（`web.html` / `home.js` / `home.css` / `theme.css` / `i18n_dict.js`）
- **涉及文件**：
  - `assets/web.html`（约 75–127 行、1747–1753 行）
  - `assets/home.js`
  - `assets/home.css`（及核查 `assets/theme.css`）
  - `assets/i18n_dict.js`
- **改动要点**：
  1. `assets/web.html`：
     - `.home-hero-right` 新增 `.range-group`（`Today | 7d | 30d`，`data-home-range="today|7d|30d"`，默认 `Today` 激活）；
     - 移除 Spend 卡内原有的 `7d/30d` 按钮组，给 Spend 标题添加 `id="home-usage-spend-label"`，并将 Spend / Tokens / Todo Completion 初始标题改为 `(Today)`；
     - Todo 视图 `.range-group` 将 `active` 与 `aria-pressed="true"` 从 `7d` 移至 `today`。
  2. `assets/home.js`：
     - `homeState.range = 'today'`，请求 `apiGet('/api/home', {range: homeState.range})`；
     - 新增 `homeRangeLabel(range)`，联动更新 Spend / Tokens / Todo Completion 标题及 Focus Todos meta / 单行日期显示；
     - 绑定 `[data-home-range]` 点击切换与 `homeToggleSegment`；
     - 严禁引入 `.innerHTML`（继续保持纯 `domEl` / `textContent`）。
  3. `assets/home.css` / `assets/theme.css`：
     - `.home-hero-right` 允许 `flex-wrap: wrap; justify-content: flex-end;`；
     - 确认 Glass 主题 `.range-group` 滑动胶囊 `.seg-pill` 在 `.home-hero-right` 内正常工作。
  4. `assets/i18n_dict.js`：
     - 新增 `'Spend ({range})'` 与 `'{open} open in {range}'` 中文映射。

### T10. 调整 Web Todo 页默认时间为当天
- **涉及文件**：
  - `assets/todo.js`（约 5–8、68、695 行）
- **改动要点**：
  - `todoState.rangePreset` 默认改为 `'today'`；
  - `resolveTodoRange` 未知预设兜底改为 `{startDate: today, endDate: today}`；
  - 按钮点击回退值改为 `'today'`；
  - 保留 `todoFocusFromHome` 中 `todoState.rangePreset = 'all'`（从 Home 点击逾期项跳转仍可命中）。

### T11. 更新 Web 静态资源与页面契约测试
- **涉及文件**：
  - `src/settings/service/tests/page.rs`（检查并补充对 Home 统一范围切换器与 Todo 默认 `today` 的断言）
  - `tests/web_assets.rs`（运行校验）

---

## 阶段四：精确验证与收尾

### T12. 按影响范围执行校验
```bash
rtk cargo fmt --check
rtk cargo test ui::left_panel
rtk cargo test event::mouse
rtk cargo test db::todo
rtk cargo test settings::service::home
rtk cargo test settings::service::tests::page
rtk cargo test --test web_assets
rtk cargo clippy --all-targets -- -D warnings
```

### 文档同步（若规范有变动）
- 核对 `docs/standards/tui-design-requirements.md` 中关于侧栏工作区状态符与点击焦点的描述，必要时同步更新。

---

## 阶段五：Review 修复（对应 `review.md` P1–P3）

- **R1（P1-1 + P2-1 + P3-1）**：`src/ui/left_panel/mod.rs` 改用 `text::ellipsize_width` 修复 CJK 宽字符截断；`src/app/state/compact.rs` 新增 `is_workspace_list_visible()` 并简化 `pane.agent.as_ref()`；`src/event/mod.rs` 与 `advance_sidebar_loading` 接入可见性门控避免 History/紧凑隐藏态 100ms 空转。
- **R2（P1-2 + P2-2 + P3-3）**：`src/event/mouse/hit.rs` 紧凑布局切工作区改走 `back_to_compact_chat` 且不调 `begin_workspace_drag`；移除未打开 worktree 分支的无条件 `focus_panes`，由 `worktree.rs` 仅在真正打开/切换成功时聚焦主区。
- **R3（P1-3 + P2-3 + P2-4 + P3-2）**：`src/settings/service/home.rs` 修复 `HomeRange::parse` 空串回退与 `Today` 模式 `summary.in_progress` 口径一致；`assets/home.css` 将 `.home-hero-right` 改为 `flex: 0 1 auto; min-width: 0;`；`assets/home.js` 切换范围时立即刷新 KPI 标题；更新旧注释。
- **R4（P2-5）**：补齐 `workspace_status.rs`、`focus_and_paste.rs`、`home/tests.rs` 回归测试并执行全套受影响验证 + `fmt` + `clippy`。
