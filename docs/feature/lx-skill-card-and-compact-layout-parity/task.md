# `lx` 已注册 Skill 工具卡片（方案 B）与小宽度单列增强布局（样式 2）：任务清单

> 对应设计文档：`docs/feature/lx-skill-card-and-compact-layout-parity/design.md`
> 状态：**全部完成（T1–T9 已逐项提交并验证）**
> 数据库迁移：**无**（`result_json` 仅新增向后兼容可选 `skill` 字段，不改 SQLite schema）

---

## 执行阶段总览

```text
Phase 1：Skill 数据底座与三路派生（模块一）
  ├─> [x] T1: SkillReadMeta 路径匹配（canonical + 纯内存）与 read 结算元数据写入
  └─> [x] T2: SkillDetailView 模型与实时 / DB 重载 / Daemon 三路派生接线
  │
  ▼
Phase 2：Skill 方案 B 渲染、合并、大折叠与缓存指纹（模块一）
  ├─> [x] T3: ui/main_content/lx/history/tool/skill.rs 两行身份卡渲染与点击展开
  └─> [x] T4: 同工具合并组、ToolSummary 独立计数与 cache/tool_signature.rs 哈希
  │
  ▼
Phase 3：小宽度样式 2 顶栏升级与右栏 5-Tab 水平滚动（模块二）
  ├─> [x] T5: 紧凑顶栏升级（[ws*]、动态右栏页名、渐进 [EXIT]/[x]、修复 Files 高亮）
  └─> [x] T6: 右栏 5-Tab 窄宽 [<]/[>] 水平滚动与鼠标点击/悬停/自动揭示联动
  │
  ▼
Phase 4：小宽度宽布局全量对齐修复（模块二）
  ├─> [x] T7: 修复 Files 滚轮兜底、恢复底边 [pin] 与悬停 Tooltip
  └─> [x] T8: ToggleSidebar / TogglePrompt 紧凑态切左右栏与 Alt+1/Alt+2 快捷键
  │
  ▼
Phase 5：测试对齐、精确验证与文档收尾
  └─> [x] T9: 更新既有紧凑态回归测试、运行 cargo fmt / clippy / 精确单测并同步规范文档
```

> 说明：Phase 1–2（模块一）与 Phase 3–4（模块二）文件集合完全无重叠，进入 Build 模式后可按模块并行委派实现。

---

## Phase 1：Skill 数据底座与三路派生

### T1. 新增 `SkillReadMeta` 路径匹配与 `read` 工具结算写入可选 `skill` 元数据

- **涉及文件**：
  - `src/skills/mod.rs`
  - `src/skills/tests.rs`（或既有同级测试文件）
  - `src/chat/tools/mod.rs`
  - `src/chat/tools/read.rs`
  - `src/chat/tools/output.rs`
  - `src/chat/tools/tests/`（外部测试目录）
- **实施步骤**：
  1. 在 `src/skills/mod.rs` 新增 `pub struct SkillReadMeta { name, description, scope, source }`（derive `Serialize`, `Deserialize`, `Debug`, `Clone`, `PartialEq`, `Eq`）及 `SkillReadMeta::from_entry(&SkillEntry)`。
  2. 新增两个路径匹配函数：
     - `pub fn match_registered_skill_path(target: &Path) -> Option<SkillReadMeta>`：仅当 `is_skill_file_name(file_name)` 为真时，用 `target` 原路径与 `std::fs::canonicalize(target).ok()` 双匹配 `cached_entries()`（规避 Codex #34054 symlink 别名失配）；
     - `pub fn match_registered_skill_path_cached(raw_path: &str) -> Option<SkillReadMeta>`：纯内存零 IO，支持 `~/` 展开、精确路径匹配与已知 skill 根下的唯一父目录别名匹配（重名歧义返回 `None`）。
  3. 在 `ToolExecutionResult::Read` 变体新增 `skill: Option<crate::skills::SkillReadMeta>` 字段，并在 `src/chat/tools/read.rs::read_file` 中仅对 `ReadKind::File` 调用 `match_registered_skill_path(target)`（目录/图片保持 `None`）。
  4. 在 `src/chat/tools/output.rs::to_result_json`（L801-836）中：仅 `skill.is_some()` 时写入 `"skill"` 键；确保普通文件读取的 `result_json` 与所有 `format_for_model` 文本零变化。
  5. 编写外部单元测试覆盖：
     - 精确路径命中 / symlink 别名命中 / 大小写变体 `skill.md` 命中；
     - 同目录下 `scripts/build.sh` 与 `references/a.md` 返回 `None`；
     - 未注册的普通项目 `SKILL.md` 返回 `None`；
     - `to_result_json` 在 `skill: None` 时不含 `"skill"` 键，在 `Some` 时序列化完整字段且 `format_for_model` 输出不变。
- **验收命令**：
  - `rtk cargo test skills::`
  - `rtk cargo test chat::tools::read`

---

### T2. 新增 `SkillDetailView` 并接入实时流、DB 重载与 Daemon 三路派生

- **涉及文件**：
  - `src/app/state/lx/chat/tool_view/skill.rs`（新建）
  - `src/app/state/lx/chat/tool_view.rs`
  - `src/app/state/lx/chat/steps.rs`
  - `src/event/chat/tool_calls.rs`
  - `src/app/update/chat/view.rs`
  - `src/app/update/chat/daemon/projection.rs`
  - `src/app/state/lx/chat/tool_view/tests/`（外部测试）
- **实施步骤**：
  1. 新建 `src/app/state/lx/chat/tool_view/skill.rs`，定义 `SkillDetailView`（`name`、`description`、`scope`、`source`、`path`、`range`、`read_lines`、`total_lines`、`truncated`、`preview_lines`、`preview_more`）。
  2. 实现 `SkillDetailView::from_arguments(arguments_json: &str) -> Option<Self>`：提取 `path`/`offset`/`limit`，调用纯内存 `match_registered_skill_path_cached(&path)`，支持流式早期即展示 `□ Skill`。
  3. 实现 `SkillDetailView::from_result_json(result_json: &str, arguments_json: &str) -> Option<Self>`：
     - 校验 `tool == "read"` 且 `kind == "file"`；
     - 优先读取 `result_json["skill"]`，缺失时回退按 `path` 调用 `match_registered_skill_path_cached`（无缝兼容旧库历史记录）；
     - 剥离 `content` 中的 YAML frontmatter 与 `{line}: ` 行号前缀，最多保留 `PREVIEW_LINE_CAP = 64` 行并计算 `preview_more`。
  4. 在 `src/app/state/lx/chat/tool_view.rs`：
     - `ToolDetailView` 新增 `Skill(SkillDetailView)` 变体；
     - `preserves_on_empty_settle` 纳入 `ToolDetailView::Skill(_)`（失败/中断/取消不丢失卡片身份）；
     - `from_tool` / `from_result_json` 对 `read` 优先尝试 `SkillDetailView::from_result_json`。
  5. 补齐三路派生接线：
     - `src/app/state/lx/chat/steps.rs:170`（`accept_arguments`）：`self.name == "read"` 尝试 `SkillDetailView::from_arguments`；
     - `src/event/chat/tool_calls.rs:410`（`detail_of`）：`ToolExecutionResult::Read { skill: Some(_), .. }` 构造 `ToolDetailView::Skill`；
     - 核查 `src/app/update/chat/view.rs:162` 与 `src/app/update/chat/daemon/projection.rs:398` 均经 `derive_tool_detail` -> `from_tool` 自动产出 `ToolDetailView::Skill`。
  6. 编写外部单元测试覆盖：流式 `from_arguments`、结算 `from_result_json`、旧库无 `skill` 字段回退、YAML frontmatter 剥离与截断计数、失败空结算保留 `SkillDetailView`。
- **验收命令**：
  - `rtk cargo test app::state::lx::chat::tool_view`
  - `rtk cargo test app::update::chat`

---

## Phase 2：Skill 方案 B 渲染、合并、大折叠与缓存指纹

### T3. 实现 `tool/skill.rs` 两行工具树身份卡渲染与独立展开交互

- **涉及文件**：
  - `src/ui/text/agent.rs`
  - `src/ui/main_content/lx/history/tool/skill.rs`（新建）
  - `src/ui/main_content/lx/history/tool.rs`
  - `src/ui/main_content/lx/history/tool/skill/tests.rs`（新建外部测试）
- **实施步骤**：
  1. 在 `src/ui/text/agent.rs` 新增常量：`VERB_SKILL = "Skill"`、`SUMMARY_SKILL_SINGULAR = "skill"`、`SUMMARY_SKILL_PLURAL = "skills"`、`SUMMARY_LOADING_SKILL = "Loading skill…"`。
  2. 参考 `src/ui/main_content/lx/history/tool/mcp.rs` 实现 `src/ui/main_content/lx/history/tool/skill.rs`：
     - 折叠态：标题 `■ Skill`（`header_with_verb`）+ 单行 `identity_node`（`<name>` 用 `chat_tool_param()`，元信息 `(<source> · <lines>)` / `(loading…)` / `— <error>` / `(cancelled)` 用 `agent_step_detail()`）；
     - 展开态：点击切换 `folds.body`，在 `identity_node` 下依次输出 `description`（若有）、home 缩短路径 + 可选 `:range`、以及压暗 Markdown 正文 `muted_markdown_lines`（上限 `DETAIL_MAX_ROWS = 24`，内容列铺 `chat_expanded_bg()`，树连接符列不铺底色）；
     - 完整支持单卡（5 列树）与合并组内嵌套（8 列二级子树，展开某一项不影响同组其他项）；
     - 导出 `rows_with_group`、`draw`、`draw_body`、`body_rows`、`card_regions_with_group`、`has_expandable`。
  3. 在 `src/ui/main_content/lx/history/tool.rs` 的 `rows_with_group`、`draw_animated`、`has_expandable_content_with_group`、`card_regions_with_group` 接入 `Some(ToolDetailView::Skill(view))`。
  4. 编写外部单元测试（`skill/tests.rs`）：
     - 折叠态 2 行与样式色板断言；
     - 运行态 / 切片续读态 / 失败态 / 取消态文案与图标断言；
     - 展开态 description + 路径 + 压暗正文灰底（且连接符无灰底）与 24 行上限断言；
     - 窄宽（含 CJK 简介与长路径）下 `rows_with_group == draw` 严格行高一致断言。
- **验收命令**：
  - `rtk cargo test ui::main_content::lx::history::tool::skill`

---

### T4. 接入同工具合并组、`ToolSummary` 独立计数与 `tool_signature` 缓存哈希

- **涉及文件**：
  - `src/ui/main_content/lx/history/tool/group.rs`
  - `src/ui/main_content/lx/history/tool_summary.rs`
  - `src/ui/main_content/lx/history/cache/tool_signature.rs`
  - `src/ui/main_content/lx/history/tool/tests/` & `src/ui/main_content/lx/history/tool_summary/tests.rs`
- **实施步骤**：
  1. `src/ui/main_content/lx/history/tool/group.rs`：
     - 新增 `const SKILL_GROUP_KEY: &str = "skill";`
     - `group_key` 对 `ToolDetailView::Skill(_)` 返回 `"skill"`（与普通 `"read"` 隔离）；
     - `display_verb` 返回 `VERB_SKILL`；
     - `body_rows` / `draw_body_animated` / `body_card_regions` 接入 `ToolDetailView::Skill(view)`。
  2. `src/ui/main_content/lx/history/tool_summary.rs`：
     - `SummaryStats` 新增 `skill_done: usize`；
     - `collect_stats` 对 `ToolDetailView::Skill(_)` 累加 `skill_done`（不再累加 `read_done`），运行态设 `first_busy = Some(("skill", None))`；
     - `compose_summary_body` 输出 `1 skill` / `N skills`，尚无落定项且运行中输出 `Loading skill…`。
  3. `src/ui/main_content/lx/history/cache/tool_signature.rs`：
     - 为 `ToolDetailView::Skill(view)` 增加独立 tag 与全字段哈希，避免状态结算/展开前后复用陈旧缓存。
  4. 补充外部单测：
     - 连续 2 次已注册 Skill 读取合并为 `■ Skill · 2 calls`，且与相邻普通 `■ Read` 不互相合并；
     - 合并组内展开第 1 个 Skill，第 2 个保持折叠；
     - `ToolSummary` 混合 1 skill + 2 reads 显示 `» 1 skill, 2 reads`，单运行态显示 `» Loading skill…`；
     - 结算前后 `tool_signature` 哈希发生变化。
- **验收命令**：
  - `rtk cargo test ui::main_content::lx::history::tool`
  - `rtk cargo test ui::main_content::lx::history::tool_summary`

---

## Phase 3：小宽度样式 2 顶栏升级与右栏 5-Tab 水平滚动

### T5. 升级紧凑顶栏（`[ws*]`、动态右栏页名、渐进 `[EXIT]/[x]`、修复 `Files` 高亮）

- **涉及文件**：
  - `src/app/state/compact.rs`
  - `src/ui/text/compact.rs`
  - `src/ui/layout.rs`
  - `src/ui/controls/exit.rs`
  - `src/ui/widgets/compact_header.rs`
  - `src/ui/mod.rs`
  - `src/event/mouse/press.rs`、`src/event/mouse/hover.rs`、`src/event/mouse/wheel.rs`（同步所有调用 `layout::compute_with_panel` 的布局入口）
- **实施步骤**：
  1. 在 `src/app/state/compact.rs` 新增 `pub fn has_active_workspace_agent(&self) -> bool`，遍历 `0..self.workspaces.len()` 检查是否存在 `AgentState::Working | Blocked` 的 Agent。
  2. 在 `src/ui/text/compact.rs` 新增 `COMPACT_LEFT_ACTIVE_LABEL = "[ws*]"`、`COMPACT_EXIT_SHORT_LABEL = "[x]"`、`compact_right_label(RightTab) -> &'static str`（`[Prompt]`/`[Docs]`/`[Todo]`/`[Web]`/`[Files]`）及 `compact_exit_label(area_width: u16) -> Option<&'static str>`（`>=54` -> `[EXIT]`、`>=28` -> `[x]`、`<28` -> `None`）。
  3. 在 `src/ui/layout.rs`：
     - `ViewLayout` 新增 `pub compact_exit_button: Rect`；
     - 新增 `CompactHeaderSpec::from_state(state, area_width)` 与 `compute_for_state(area, config, state)`（保留既有 `compute` / `compute_with_panel` 默认兼容）；
     - 紧凑布局按 `[ws*]` -> `│` -> `tab_bar` -> `│` -> `[Files]` -> `│` -> `[EXIT]/[x]` 计算互不重叠矩形，并在极端窄宽下优先收缩 `tab_bar` 再隐去 `[x]`，确保零重叠。
  4. 在 `src/ui/controls/exit.rs` 与 `src/ui/mod.rs:111`：
     - `exit_button(view)` 紧凑态返回 `Some(view.compact_exit_button)`（非空时）；
     - `render_exit_button` 按矩形宽度绘制 `[EXIT]` 或 `[x]`；
     - 移除 `src/ui/mod.rs:111` 的 `if !view.compact` 拦截。
  5. 在 `src/ui/widgets/compact_header.rs`：
     - **修复 Bug**：`right_active = state.compact_panel() == Some(CompactPanel::Right)`（含 `Files`）；
     - 渲染 `[ws]` / `[ws*]`（非激活态 `*` 暖橙高亮）、动态 `compact_right_label(state.right_tab)` 与右侧退出按钮前分隔符 `│`。
  6. 将 `src/ui/mod.rs` 及 `src/event/` 中构造 `ViewLayout` 的主路径切换至 `layout::compute_for_state`（确保渲染与鼠标命中 100% 同源）。
- **验收命令**：
  - `rtk cargo test ui::layout`
  - `rtk cargo test ui::widgets::compact_header`
  - `rtk cargo test ui::controls`

---

### T6. 实现右栏 5-Tab 窄宽 `[<]`/`[>]` 水平滚动与鼠标/自动揭示联动

- **涉及文件**：
  - `src/app/state.rs`
  - `src/app/update/right_panel.rs`
  - `src/ui/right_panel/mod.rs`
  - `src/event/mouse/press.rs`
  - `src/event/mouse/hover.rs`
  - `src/ui/right_panel/tests.rs` & `src/ui/right_panel/files/tests.rs`
- **实施步骤**：
  1. 在 `AppState`（`src/app/state.rs:218` 附近）新增 `pub right_tab_scroll: usize`（默认 `0`）。
  2. 在 `src/ui/right_panel/mod.rs` 新增：
     - `pub const ALL_RIGHT_TABS: [RightTab; 5]`；
     - `pub struct RightTabBarLayout { tabs, scroll_left, scroll_right, effective_scroll, max_scroll }`；
     - `pub enum RightTabHit { Tab(RightTab), ScrollLeft, ScrollRight }`；
     - `pub fn tab_bar_layout(panel: Rect, active: RightTab, scroll: usize) -> RightTabBarLayout`：宽屏放下全部 5 Tab 时与旧布局逐格一致；窄宽溢出时启用 `[<]`/`[>]` 滚动按钮并夹紧窗口，确保 `active` Tab 与后续 `Files` 可达；
     - 更新 `paint_tabs` 绘制可见 Tab、`│` 分隔符及 `[<]`/`[>]`（到头变 `style::muted()`，可点用 `style::accent()`）。
  3. 在 `src/app/update/right_panel.rs` 新增 `scroll_right_tabs_left`、`scroll_right_tabs_right`、`reveal_active_right_tab`（并在 `select_right_tab` 后自动揭示）。
  4. 在 `src/event/mouse/press.rs:298-318` 改为命中 `right_panel::tab_hit(...)` 分派切 Tab / 左滚 / 右滚；在 `src/event/mouse/hover.rs:396-403` 同步改为带 `state.right_tab` 与 `state.right_tab_scroll` 的命中。
  5. 编写外部单元测试覆盖：
     - 宽右栏（>=42 列）无滚动按钮、5 Tab 全显；
     - 窄右栏（30–40 列）显示 `[<]`/`[>]`，向右滚动可命中 `Files`，激活 `Files` 时自动揭示可见；
     - 极窄（<20 列）降级仅显当前激活 Tab 不 panic、不越界。
- **验收命令**：
  - `rtk cargo test ui::right_panel`

---

## Phase 4：小宽度宽布局全量对齐修复

### T7. 修复 `Files` 滚轮兜底、恢复底边 `[pin]` 与悬停 Tooltip

- **涉及文件**：
  - `src/event/mouse/wheel.rs`
  - `src/ui/controls/panels.rs`
  - `src/ui/right_panel/mod.rs`
  - `src/app/tooltip.rs`
  - `src/ui/text.rs`
  - `src/ui/tooltip.rs`
  - `src/ui/mod.rs`
  - `src/event/mouse/hover.rs`
- **实施步骤**：
  1. **修复 `Files` 滚轮兜底（`src/event/mouse/wheel.rs:610-635`）**：在 `else if view.compact` 分支补齐 `RightTab::Files` 滚轮滚动转发（与主路径复用同一滚动函数）。
  2. **恢复底边 `[pin]`/`[unpin]`**：
     - 在 `src/ui/controls/panels.rs` 新增 `pub fn prompt_pin_button_in(panel: Rect, pinned: bool, compact: bool) -> Option<Rect>`（紧凑态右缘贴 `panel.right() - PANEL_BUTTON_MARGIN`）；保留 `prompt_pin_button` 委托 `compact = false`；
     - 移除 `prompt_pin_at` 与 `render_panel_buttons` 中屏蔽 `[pin]` 的 `!view.compact`；
     - 在 `src/ui/right_panel/mod.rs::render_bottom`（L192-207）中，当 `compact && matches!(state.right_tab, RightTab::Prompt | RightTab::Todo)` 时为 `prompt_pin_button_in(area, ..., true)` 预留右侧宽度。
  3. **恢复紧凑态悬停 Tooltip**：
     - 移除 `src/ui/mod.rs:137,142`、`src/ui/tooltip.rs:27,43,100`、`src/event/mouse/hover.rs:501` 的 `view.compact` 总屏蔽；
     - `src/ui/tooltip.rs::targets` 中仅对 `ui::swap_button(view)` 保留 `!view.compact` 保护，`prompt_pin_button_in` 传入 `view.compact`；
     - 在 `src/app/tooltip.rs` 与 `src/ui/text.rs` 新增 4 个英文 Tooltip 目标与文案：`CompactLeft`（`"Toggle workspaces panel (Alt+1)"`）、`CompactRight`（`"Toggle right panel (Alt+2)"`）、`RightTabScrollLeft`（`"Scroll right tabs left"`）、`RightTabScrollRight`（`"Scroll right tabs right"`），并接入 `tooltip::targets`。
- **验收命令**：
  - `rtk cargo test ui::tooltip`
  - `rtk cargo test ui::controls`
  - `rtk cargo test event::tests::compact`

---

### T8. 紧凑态复用 `ToggleSidebar`/`TogglePrompt` 切左右栏并绑定 `Alt+1`/`Alt+2`

- **涉及文件**：
  - `src/app/update.rs`
  - `src/input/mod.rs`
  - `src/app/update/compact_layout/tests.rs`
  - `src/input/tests/mod.rs`
- **实施步骤**：
  1. 在 `src/app/update.rs:82-113`：
     - `Action::ToggleSidebar`：当 `state.compact_restore.is_some()` 时调用 `compact_layout::toggle_compact_left(state)`（不改 `state.sidebar_collapsed`）；
     - `Action::TogglePrompt`：当 `state.compact_restore.is_some()` 时调用 `compact_layout::toggle_compact_right(state)`（不改 `state.prompt_collapsed`）；
     - `Action::TogglePanes` 维持紧凑态忽略不变。
  2. 在 `src/input/mod.rs::route_for_pane`（L186 之后、`focus == Sidebar` 吞键之前）：
     - 当 `overlay.is_none() && (focus != FocusedContainer::Panes || pane_lx)` 时，将纯 `KeyModifiers::ALT` 的 `'1'` 路由为 `Routed::Action(Action::ToggleSidebar)`、`'2'` 路由为 `Routed::Action(Action::TogglePrompt)`；
     - 保持 `focus == FocusedContainer::Panes && !pane_lx`（原生 PTY 终端）不拦截，避免干扰终端内 shell/tmux 快捷键。
  3. 编写外部单测：
     - `compact_layout/tests.rs`：验证紧凑态调用 `ToggleSidebar` / `TogglePrompt` 在 Chat <-> Left <-> Right 间往返切换，退出紧凑态后原桌面 `sidebar_collapsed`/`prompt_collapsed` 快照完好无损；
     - `input/tests/mod.rs`：验证 `Alt+1`/`Alt+2` 在 `Sidebar` / `Lx` / `Prompt` / `Docs` / `Todo` / `Web` / `Files` 下正确路由，在 Overlay 打开或原生 PTY 终端焦点下不误拦截。
- **验收命令**：
  - `rtk cargo test app::update::compact_layout`
  - `rtk cargo test input::tests`

---

## Phase 5：测试对齐、精确验证与文档收尾

### T9. 既有单测对齐、全量静态检查与规范文档同步

- **涉及文件**：
  - `src/ui/layout/tests.rs`
  - `src/ui/widgets/compact_header/tests.rs`
  - `src/ui/controls/tests.rs`
  - `src/ui/tooltip/tests.rs`
  - `src/ui/right_panel/files/tests.rs`
  - `src/ui/tab_bar/tests.rs`
  - `docs/standards/tui-design-requirements.md`（同步补充 `■ Skill` 卡片与样式 2 紧凑布局规范条目）
- **实施步骤**：
  1. 逐一核对并更新因有意升级而变化的既有紧凑态断言（详见 `design.md §6` 清单）。
  2. 在 `docs/standards/tui-design-requirements.md` 补充记录 `■ Skill` 身份卡样式与紧凑布局样式 2 规则。
  3. 执行窄到宽精确验证：
     - `rtk cargo fmt --check`
     - `rtk cargo clippy --all-targets -- -D warnings`
     - 按模块运行所有受影响 `cargo test` 套件，确认 0 失败、0 警告。
  4. 更新本 `task.md` 勾选状态并在最终总结中提供清晰的手工 `cargo run` 验证项。
