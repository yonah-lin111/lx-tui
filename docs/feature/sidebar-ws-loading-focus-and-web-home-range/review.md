# 代码评审报告（Review）

- **审查分支**：`feat/sidebar-ws-loading-focus-and-web-home-range`（对比基线 `dev`）
- **审查范围**：模块一（左侧栏 WS Loading 与右对齐）、模块二（左侧栏切换聚焦主区）、模块三（Web 首页统一时间范围 + Todo 默认当日）以及 `design.md` / `task.md`
- **审查方式**：3 路并行只读 `explore` subagent 对抗式检索 + 静态调用链与契约核验

---

## 问题总览（按 P0–P3 排序）

| 编号 | 级别 | 模块 | 位置 | 摘要 | 状态 |
| --- | --- | --- | --- | --- | --- |
| P0 | P0 | — | — | 无阻断性安全/崩溃/数据损坏问题 | — |
| P1-1 | **P1** | 模块一 | `src/ui/left_panel/mod.rs:322` | 宽字符（CJK）工作区名称用 `ellipsize`（按字符数）截断，导致最右侧 `?` / `⠋` 被裁出屏幕 | **已修复** |
| P1-2 | **P1** | 模块二 | `src/event/mouse/hit.rs:95-103` | 紧凑布局点击工作区切回 Chat 后仍调用 `begin_workspace_drag`，导致残留拖拽态与窄屏拖拽异常 | **已修复** |
| P1-3 | **P1** | 模块三 | `src/settings/service/home.rs:40-51` | `HomeRange::parse` 在 `range=""` 时未回退到 `usageRange`，静默落回 `today` | **已修复** |
| P2-1 | **P2** | 模块一 | `src/event/mod.rs:588`、`src/app/update/chat/loading.rs:174` | 紧凑布局隐藏侧栏或 `WorkspaceMode::History` 模式下，100ms spinner 仍空转重绘 | **已修复** |
| P2-2 | **P2** | 模块二 | `src/event/mouse/hit.rs:104-111` | 点击缺失/未信任的未打开 worktree 时无条件 `focus_panes`，失败或取消信任仍抢走侧栏焦点 | **已修复** |
| P2-3 | **P2** | 模块三 | `src/settings/service/home.rs:544-565` | `Today` 模式下 `summary.in_progress` 仅计当日而 `items` 含逾期进行中条目，二者口径错位 | **已修复** |
| P2-4 | **P2** | 模块三 | `assets/home.css:117-124` | `.home-hero-right` 为 `flex: 0 0 auto`，在 721–960px 视口无法收缩触发 `flex-wrap` | **已修复** |
| P2-5 | **P2** | 全部 | `workspace_status.rs` / `focus_and_paste.rs` / `home/tests.rs` | 缺失宽字符截断、`PaneView::Lx`、History/紧凑态停表、紧凑布局点 ws、未打开 worktree、`range=""` 回退及 `7d/30d` 排除窗外逾期 Todo 等回归测试 | **已修复** |
| P3-1 | **P3** | 模块一 | `src/app/state/compact.rs:180` | `pane.agent.is_some()` 后再调 `retained_terminal_agent()` 冗余，可直接读取 `pane.agent.as_ref().map(|s| s.state)` | **已修复** |
| P3-2 | **P3** | 模块三 | `assets/home.js:493`、`assets/todo.js:616`、`src/settings/service/home.rs:3` | 切换范围时未立即刷新 KPI 标题文本；两处旧注释仍残留 `7d/30d` / `默认 7d` | **已修复** |
| P3-3 | **P3** | 模块二 | `src/event/mouse/hit.rs:97` | 紧凑布局切工作区应走 `back_to_compact_chat(state)`，确保同步清理瞬态右侧面板与选区 | **已修复** |
| P3-4 | **P3** | 文档 | `design.md` / `task.md` | `tab_ask_marker` 色值描述偏差、引用不存在的 `mouse/release.rs`、`design.md` §3.1/3.2 矛盾、`task.md` 状态未更新 | **已修复** |

---

## 详细分析与修复方案

### P1-1：宽字符（CJK）工作区名称截断导致右侧状态符被裁切
- **关键点**：`src/ui/left_panel/mod.rs:322-345` 使用 `UnicodeWidthStr::width` 按显示列宽分配 `name_width`，但调用了按 Unicode 标量数计数的 `text::ellipsize(&label, name_width)`（`src/ui/text.rs:944`）。
- **错误原因**：例如 `"项目工作区"` 含 5 个字符但占 10 列，当 `name_width = 8` 时 `ellipsize` 原样返回 10 列文本，导致 `left_used` 超过 `width - badge_width`、`pad` 饱和为 0、整行超出 `list_area.width`，最右侧 `?` / `⠋` 被 ratatui 裁切。
- **修复方案**：改用仓库已有的按显示列宽截断函数 `text::ellipsize_width(&label, name_width)`。

### P1-2：紧凑布局点击 Active 工作区后仍启动拖拽状态
- **关键点**：`src/event/mouse/hit.rs:95-103` 在调用 `focus_panes(state)` 后无条件执行 `update::begin_workspace_drag(state, index)`。
- **错误原因**：紧凑布局下 `compact_panel()` 完全由 `state.focused` 派生（`Panes => None`），切焦点后下一帧侧栏宽度立即变为 0，拖拽必然在 `drag.rs:393-399` 被中止，且单击后若 Up 事件丢失会残留 `workspace_drag` 抑制悬停。
- **修复方案**：仅在桌面布局（`!view.compact`）调用 `update::begin_workspace_drag(state, index)`；紧凑布局点击工作区直接调用 `update::back_to_compact_chat(state)` 切回聊天区。

### P1-3：`HomeRange::parse` 在 `range` 为空串时未回退 `usageRange`
- **关键点**：`src/settings/service/home.rs:40-51` 先执行 `range.or(legacy_usage_range)` 再 `trim` + 过滤空串。
- **错误原因**：`?range=&usageRange=30d` 时 `range` 为 `Some("")`，`Option::or` 不会回退到 `legacy_usage_range`，随后过滤空串变 `None`，静默降级为 `Today`。
- **修复方案**：先分别对 `range` 和 `legacy_usage_range` 做 `.map(str::trim).filter(|v| !v.is_empty())`，再执行 `.or(...)`。

### P2-1：工作区列表不可见时 100ms spinner 仍空转重绘
- **关键点**：`src/event/mod.rs:588` 与 `src/app/update/chat/loading.rs:174` 仅判断 `!state.sidebar_collapsed && state.has_working_workspace_badge()`。
- **错误原因**：
  1. 紧凑布局进入后 `sync_compact_layout` 会将 `sidebar_collapsed` 置为 `false`，在 Chat 或右栏全屏视图时工作区列表根本未渲染；
  2. 侧栏切到 `WorkspaceMode::History` 时渲染的是历史列表，不显示工作区 spinner。
- **修复方案**：在 `AppState` 新增 `pub fn is_workspace_list_visible(&self) -> bool`，同时校验 `WorkspaceMode::Active`、`!sidebar_collapsed` 以及 `compact_restore.is_none() || compact_panel() == Some(CompactPanel::Left)`，事件循环与 `advance_sidebar_loading` 统一复用该函数。

### P2-2：点击缺失或未信任的未打开 worktree 时误切焦点到主区
- **关键点**：`src/event/mouse/hit.rs:104-111` 在 `update::open_unopened_worktree(state, target)` 后无条件调用 `update::focus_panes(state)`。
- **错误原因**：`open_unopened_worktree_with_action`（`src/app/update/worktree.rs:503-536`）在已打开分支内部**已经**调用了 `focus_panes(state)`，信任通过后的 `open_worktree_checkout` 也会调用 `focus_panes(state)`；而在目录缺失或发起 `Effect::CheckTrust` 时，`hit.rs` 的无条件 `focus_panes` 会把焦点提前踢出侧栏（紧凑模式下直接关闭侧栏）。
- **修复方案**：移除 `hit.rs:106` 的无条件 `update::focus_panes(state)`，由 `worktree.rs` 仅在真正打开/切入工作区时聚焦主区。

### P2-3：`Today` 模式下 `todo.summary.inProgress` 与 `todo.items` 口径错位
- **关键点**：`src/settings/service/home.rs:544-565` 将 `summary.in_progress` 统一改为 `overview_summary.in_progress`。
- **错误原因**：`Today` 模式下 `items` 来自 `home.items`（包含 `entry_date <= today` 的逾期 `in_progress` 条目），而 `overview_summary.in_progress` 仅统计 `entry_date == today`，导致列表里出现进行中任务但计数为 0。
- **修复方案**：`HomeRange::Today` 下 `in_progress` 取 `home.in_progress`；`Days7 | Days30` 取 `overview_summary.in_progress`（与同窗 `items` 一致）。

### P2-4：`.home-hero-right` 在中等视口无法收缩换行
- **关键点**：`assets/home.css:117-124` 保留了 `flex: 0 0 auto;`。
- **错误原因**：`flex-shrink: 0` 禁止容器收缩，在 721–960px 宽度下会挤压 `.home-hero-left` 而不是在 `.home-hero-right` 内部换行。
- **修复方案**：改为 `flex: 0 1 auto; min-width: 0;`。

### P2-5：回归测试覆盖补齐
- `src/ui/left_panel/tests/workspace_status.rs`：补充 CJK 宽字符截断、`PaneView::Lx` 窗格、hover 背景连续性、History/紧凑态隐藏侧栏不推进帧等测试。
- `src/event/tests/focus_and_paste.rs`：补充紧凑布局点工作区不残留拖拽、未打开 worktree 缺失目录不抢焦点、Todo 聚焦点已激活 Agent 置脏并切主区、折叠三角不抢焦点测试。
- `src/settings/service/home/tests.rs`：补充 `range=&usageRange=30d` 回退、`Today` 模式 `requestCount` / `todo.summary`（含逾期 `in_progress` 口径）、以及 `7d`/`30d` 排除窗口外逾期 Todo 的断言。

### P3-1 ~ P3-4：代码洁癖与文档同步
- P3-1：`src/app/state/compact.rs:180` 简化为 `pane.agent.as_ref().map(|snapshot| snapshot.state)`。
- P3-2：`assets/home.js` 点击范围按钮时立即调用 `homeRefreshStaticLabels()`；同步更新 `src/settings/service/home.rs:3` 与 `assets/todo.js:616` 的旧注释。
- P3-3：`src/event/mouse/hit.rs:97` 紧凑布局下走 `update::back_to_compact_chat(state)`。
- P3-4：同步修订 `design.md` 与 `task.md`，消除色值、文件名与边界描述漂移。
