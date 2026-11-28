# 右侧容器新增 `Web` Tab — 执行任务清单 (`task.md`)

- **关联设计**：[`design.md`](design.md)
- **关联审查**：[`review.md`](review.md)
- **当前状态**：**已完成 T1–T10 与 Review 修复（待用户 `cargo run` 验收与合并）**

---

## T1. 核心状态与焦点模型扩展（`app/state`）

**目标**：建立 `RightTab::Web`、`FocusedContainer::Web` 与全局 `AppState.right_web_id` / `AppState.right_web`，统一 `all_lx_pane_ids()` / `active_lx_pane_id()` / `web_reference_root_for_pane()`。

- [x] `src/app/state/interaction.rs`：`RightTab` 新增 `Web`；`FocusedContainer` 新增 `Web`。
- [x] `src/app/state/lx.rs`：`Lx` 结构体新增 `pub web_only: bool`（`Lx::build` 默认 `false`）。
- [x] `src/app/state/lx/web.rs`：新增 `Lx::web_only()` 与 `Lx::clear_transient_popups()`。
- [x] `src/app/state/pane.rs`：新增 `Pane::right_web()`（`PaneKind::Placeholder` + `PaneView::Lx` + `Lx::web_only()`）。
- [x] `src/app/state.rs`：
  - 新增字段 `pub right_web_id: PaneId`、`pub right_web: Pane`（`demo()` 中初始化并写入默认 `DeepSeek` 状态行）；
  - 新增 `web_focused()`、`is_right_web_pane(id)`、`active_lx_pane_id()`、`all_lx_pane_ids()`、`web_reference_root_for_pane(id)`；
  - `pane_anywhere` / `pane_mut_anywhere` 优先匹配 `is_right_web_pane(id)`；
  - `compact_panel()` 将 `FocusedContainer::Web` 映射到 `Some(CompactPanel::Right)`；
  - `has_streaming_lx()` 改为遍历 `all_lx_pane_ids()`；
  - 确保 `all_pane_ids()` / `all_active_pty_pane_ids()` / `workspace_for_pane()` 行为不变。

**验收**：`cargo test` 通过 `app::state::tests`（含 `all_pane_ids` 仍不含 `right_web_id`、`pane_anywhere` 命中 `right_web_id`、`workspace_for_pane` 返回 `None` 等新单测）。

---

## T2. 右栏切换、焦点、紧凑布局与选区状态机（`app/update`）

**目标**：打通 `Prompt`/`Todo`/`Web` 三态切换、焦点迁移、紧凑模式与选区生命周期。

- [x] `src/app/update/right_panel.rs`：
  - `focus_right_tab` 新增 `RightTab::Web => FocusedContainer::Web`；
  - `select_right_tab` 支持切入/切离 `RightTab::Web`（切离时仅调 `clear_right_web_transient_state`，保留消息/草稿/站点/在途流；切入时置 `prompt_resize_pending = true` 并同步 `apply_ai_web_status`）；
  - 新增 `web_panel_active(state)`。
- [x] `src/app/update/focus.rs`：新增 `focus_right_web(state)` 与 `focus_lx_pane(state, id)`。
- [x] `src/app/update/compact_layout.rs`：同步 `FocusedContainer::Web` 与 `RightTab::Web` 的展开保持、回写及 `toggle_compact_right`。
- [x] `src/app/update/selection/mod.rs`：
  - `clear_selection` 清理 `right_web_id` 的选区；
  - `has_visible_selection` 新增 `RightTab::Web` 分支（覆盖 `lx_selection` 与 `right_web.lx.has_input_selection()`）。
- [x] `src/app/update/resume_edit.rs`：`discard_stale_resume_edit` 放行 `right_web_id && right_tab == Web`；窗格广播改用 `all_lx_pane_ids()`。
- [x] `src/app/update/interaction.rs`、`src/app/update/chat/{loading.rs,session.rs,viewport.rs}`、`src/app/update/pane/popups.rs`：
  - lx 窗格级遍历统一切换为 `all_lx_pane_ids()`；
  - `lx_mention_root_for_pane` 委托 `web_reference_root_for_pane`；
  - `take_lx_mention_scan_requests` 支持在 `right_tab == RightTab::Web` 时拉取 `right_web_id` 的扫描请求。
- [x] `src/app/update/chat/web.rs`：`try_send_ai_web` 的 `reference_root` 改用 `state.web_reference_root_for_pane(pane)`。

**验收**：右栏切换/焦点/选区/resume_edit 单元测试全绿。

---

## T3. `Lx::web_only` 欢迎页、首页导航与 `/exit` 裁剪

**目标**：实现纯 Web 欢迎页（`LX Web` 字标 + 主槽 `DeepSeek · Gemini · Grok`）、空输入 `←`/`→` 直切站点、`Tab` 空操作、隐藏 `/exit`。

- [x] `src/ui/text/workspace.rs`：新增 `RIGHT_TAB_WEB_LABEL = "Web"`。
- [x] `src/ui/text/detail.rs`：新增 `LX_REPORT_OPENED_TAB`（命令拦截直接复用已含 6 命令文案的 `text::LX_WEB_ALLOWED_CMDS`，不改动 999 行的 `src/ui/text.rs`）。
- [x] `src/ui/main_content/lx/brand.rs`：
  - 新增 `WEB_LOGO_WIDTH`（24）、`place_icon_with_wordmark(..., web_only)` 与 `draw_web_wordmark(grid, ix, iy)`（`Web` 品牌渐变加粗，基线对齐 `LX` 像素底行）。
- [x] `src/ui/main_content/lx/page_layout.rs`：
  - `Layout` 新增 `pub web_row: Option<Rect>`；
  - `lx.web_only` 时隐藏 `entries`、在主槽放置 `web_row`（含下划线行）、`inventory = None`、`icon` 走 `place_icon_with_wordmark`。
- [x] `src/ui/main_content/lx.rs`：
  - `build_with_paste_items` 在 `lx.web_only` 下绘制 `LX` + `Web` 字标及 `web_row` 站点行（`show_underline = lx.is_home()`）；
  - `ai_web_site_hit` 优先检查 `lay.web_row.or(lay.inventory)`。
- [x] `src/app/state/lx/slash.rs`：新增 `SlashCommand::RIGHT_WEB_ALL`（6 项，不含 `Exit`）及按 `web_only` 裁剪的候选方法。
- [x] `src/app/update/chat/slash.rs` & `src/app/update/chat/web.rs`：`web_only` 下隐藏并拦截 `/exit`（弹英文 Warning 提示，不退出应用）。
- [x] `src/app/update/pane.rs` & `src/app/update/pane/entry.rs`：
  - 抽取 `home_nav_ready(lx, panel_open)` 去重；
  - `apply_lx_input` 目标窗格改用 `state.active_lx_pane_id()`；
  - `web_only` 下首页 `←`/`→` 直切站点、`Tab` 无动作、`set_lx_entry` 拒绝离开 `AiWeb`；
  - `resize_panes` 在 `*id == state.prompt.id()` 分支同步 `state.right_web.lx.resize(lx_cols, lx_rows)`。

**验收**：`ui::main_content::lx::tests`、`app::update::chat::web::tests` 覆盖 `web_only` 布局、字标、命中、导航与 `/exit` 拒绝。

---

## T4. 右侧容器外框、底边框、`[pin]` 隐藏与面板体渲染（`ui/`）

**目标**：渲染 `Prompt │ Todo │ Web` 顶边框、Web 底边框工作区身份（隐藏 `[pin]`）、Web 面板体及硬件光标。

- [x] `src/ui/right_panel/web.rs`（新建）：调用 `ui::main_content::lx::render_with_paste_items` 渲染 `state.right_web.lx` 并换算绝对光标坐标。
- [x] `src/ui/right_panel/mod.rs`：
  - 注册 `mod web;`；
  - `tab_label` / `tab_rects` 加入 `RightTab::Web`（尾端）；
  - `render` 接收 `cache: &mut super::RenderCache`，聚焦态与面板体分发支持 `RightTab::Web`；
  - `render_bottom` 在 `RightTab::Web` 下不预留 `[pin]` 宽度，左侧绘制当前激活工作区身份。
- [x] `src/ui/mod.rs`：`render_cached` 向 `right_panel::render` 传入 `cache`。
- [x] `src/ui/controls/panels.rs` & `src/ui/tooltip.rs`：`RightTab::Web` 下隐藏 `[pin]` 绘制、命中与 tooltip。
- [x] `src/ui/widgets/compact_header.rs`：`right_active` 纳入 `state.web_focused()`。

**验收**：`ui::right_panel::tests` 与新建 `src/ui/right_panel/web/tests.rs` 覆盖 3 Tab 渲染/窄屏丢弃/底边框无 `[pin]`/光标定位。

---

## T5. 键盘与粘贴路由（`input/` & `event/`）

**目标**：右侧 `Web` 持焦点时所有键盘与系统粘贴安全路由到 `right_web_id`，零按键泄漏至终端 PTY。

- [x] `src/input/mod.rs`：`route_for_pane` 在 `FocusedContainer::Todo` 后新增 `if focus == FocusedContainer::Web { return lx_input_key(key).map(Routed::Lx); }`。
- [x] `src/event/paste.rs`：抽取 `handle_lx_paste_for(state, pane, text)`，避免硬编码 `active_pane_mut()`。
- [x] `src/event/input.rs`：
  - `Routed::Lx`、`copy_lx_selection`、`cut_lx_selection` 改用 `state.active_lx_pane_id()` 与 `hit::lx_pane_rect`；
  - `handle_paste_event` 新增 `state.web_focused() && state.right_tab == RightTab::Web` 分流至 `handle_lx_paste_for(state, state.right_web_id, &text)`。

**验收**：`input` 与 `event::tests::focus_and_paste` 回归测试覆盖 Web 焦点键盘/粘贴路由且不写 PTY。

---

## T6. 鼠标左/右键、悬停、滚轮、拖拽、自动滚动与事件循环接线

**目标**：让右侧 `Web` 的所有鼠标交互与主循环渲染前 resolve 与独立 `lx` 100% 等价，同时把 `press.rs` 行数降回 ≤1000。

- [x] `src/event/mouse/hit.rs`：新增 `right_web_rect`、`lx_pane_rect`；`lx_toast_at` 与 `dismiss_lx_toast_outside` 覆盖 `right_web_id`。
- [x] `src/event/mouse/press/todo.rs`（新建）+ `src/event/mouse/press.rs`：
  - 将 `press.rs` 内 `RightTab::Todo` 左键分派块无损拆至 `press/todo.rs`（压回 ≤980 行）；
  - 在 `RightTab::Todo` 之后、`!prompt_panel_active` 吞点击之前加入 `RightTab::Web` 左键分派（委托 `lx::handle_lx_pane_mouse_down_left`）及右键处理。
- [x] `src/event/mouse/press/lx.rs`：第 34 行改为 `update::focus_lx_pane(state, pane)`。
- [x] `src/event/mouse/hover.rs`：Toast 悬停改用 `all_lx_pane_ids()`；lx 面板/卡片/回到底部悬停在 `right_web_rect` 可见时纳入 `(right_web_id, rect)`。
- [x] `src/event/mouse/wheel.rs`：`wheel_lx_selection` 改用 `lx_pane_rect`；`prompt.id()` 分支与 compact 兜底分支对 `RightTab::Web` 委托 lx 滚轮处理。
- [x] `src/event/mouse/drag.rs` & `src/event/mouse/autoscroll.rs`：lx 选区/输入拖选/滚动条拖拽矩形查询改用 `hit::lx_pane_rect`。
- [x] `src/event/mod.rs` & `src/event/session.rs`：
  - `resolve_lx_rewind_center` 与 `resolve_lx_history` 在 `right_web_rect` 可见时一并解析 `right_web_id`；
  - `ui_cache.retain_panes(&state.all_lx_pane_ids())`。
- [x] `src/event/chat/web.rs`：会话重命名/删除广播改用 `all_lx_pane_ids()`。

**验收**：事件层鼠标/滚轮/悬停/拖拽选区复制回归测试全部通过，且 `press.rs`、`drag.rs`、`wheel.rs` 均严格 `< 1000` 行。

---

## T7. 右侧 Web `/report [note]` 跨容器交接（CLI + 临时 Handoff + 新建 Tab）

**目标**：保留 `/report [note]`，生成总结后自动在当前激活工作区新建终端 Tab 启动独立 `lx`（直接进入 `Native`/`Hybrid` 填入 `[Pasted web report N lines]`），右侧 Web 对话保持不动。

- [x] `src/app/effects.rs`：新增 `Effect::LaunchWebReportTab { pane, workspace, target_entry, source, body }`。
- [x] `src/app/update/workspace.rs`：拆分 `create_agent_tab_with_launch_command(state, workspace, persisted_cmd, launch_cmd)`。
- [x] `src/app/update/chat/web_report.rs`：`on_web_report_finished` 在 `state.is_right_web_pane(pane)` 时不清空/切走原对话，改为入队 `Effect::LaunchWebReportTab`（同时允许用户生成期间切去其他右栏 Tab 而不误丢弃结果）。
- [x] `src/event/chat/web.rs` & `src/event/chat/web/report.rs`：
  - 消费 `Effect::LaunchWebReportTab`；
  - 清理 `~/.lx-t[-dev]/tmp/web-report-*.json`（>1h 过期文件），以 `0o600` 原子写入临时 handoff JSON；
  - 拼接 `persisted_cmd`（`<exe> chat`）与 `launch_cmd`（`<exe> chat --entry native|hybrid --report-file <path>`）；
  - 调用 `create_agent_tab_with_launch_command`，成功在右侧 Web 弹 `Report opened in new tab`，失败弹 Danger Toast。
- [x] `src/cli/mod.rs` & `src/cli/help.rs`：`ChatCli` 新增 `entry: Option<LxEntry>` 与 `report_file: Option<PathBuf>`，解析 `--entry` 与 `--report-file`。
- [x] `src/main.rs`：`run_standalone_lx` 应用 `--entry`，读取并删除 `--report-file` 写入 `FoldedKind::WebReport` 芯片与成功 Toast。

**验收**：CLI 参数解析单测、handoff 文件读写/删除单测、右侧 Web `/report` 完成产生 `LaunchWebReportTab` 且保留原 Web 对话单测全绿。

---

## T8. 补充完整单元测试与回归测试

- [x] `src/app/state/tests.rs`（`right_web` 隔离与派生谓词测试）
- [x] `src/ui/right_panel/tests.rs` & `src/ui/right_panel/web/tests.rs`（3 Tab 渲染、窄屏丢弃、底边框与 `[pin]` 隐藏、Web 欢迎页渲染与光标）
- [x] `src/ui/main_content/lx/tests.rs`（`web_only` 布局、`LX Web` 字标、窄屏隐藏、命中）
- [x] `src/app/update/chat/web/tests.rs`、`src/app/update/chat/tests/home_nav.rs` & `web_report/tests.rs`（`/exit` 屏蔽、首页直切、`/report` 跨容器交接与保活）
- [x] `src/input/tests/mod.rs`（`FocusedContainer::Web` 路由）
- [x] `src/cli/tests/args_and_help_tests.rs`（`lx chat --entry --report-file`）
- [x] `src/event/tests/right_web.rs` & `src/event/chat/web/tests.rs`（点击 Web Tab/站点、按键不写 PTY、滚轮/选区复制、thinking 悬停、芯片/选区右键菜单、handoff 文件、`LaunchWebReportTab`）

---

## T9. 规范文档同步

- [x] 更新 `docs/standards/project-directory-structure.md`（补充 `ui/right_panel/web.rs` 与 `Web` Tab 描述）。
- [x] 更新 `docs/standards/tui-design-requirements.md`（补充右侧容器 `Web` Tab、底边框隐藏 `[pin]`、`LX Web` 欢迎页、全局保活与 `/report` 行为）。

---

## T10. 精确校验与行数审计

- [x] 核查全部改动与新增生产文件行数均 `<= 1000`。
- [x] 运行 `cargo fmt --check`。
- [x] 运行 `cargo clippy --all-targets -- -D warnings`。
- [x] 运行 `cargo test` 全部通过（lib 7269/7269 全绿；集成测试除 linked worktree 下既有的 `tests/prompt_copy.rs` 信任归位问题外全绿）。
- [ ] 交付用户执行 `cargo run` 进行交互与视觉验收。

---

## T11. Review 问题清零（`review.md` P1–P3）

- [x] **P1-1**：`src/event/mouse/hover.rs` 聊天卡片悬停改用 `lx_pane_at`，修复 `RightTab::Web` 思考块悬停失效。
- [x] **P1-2**：`src/event/overlay.rs` 右键菜单命中改用 `lx_pane_at` 并阻止 `right_web` 落入工作区窗格菜单，修复芯片解包/选区包裹菜单不可达。
- [x] **P1-3**：`src/app/update/chat/task_page.rs` 阻止非本地入口打开空 `TaskPage`，并同步收口 `press/lx.rs`、`event/mod.rs`、`wheel.rs`、`drag.rs`、`autoscroll.rs`、`event/input.rs` 一致性。
- [x] **P2-1**：`src/main.rs` 将 `apply_standalone_chat_cli` 移至 `startup_trust` 之后执行，避免未信任目录提前删文件或 Toast 过期。
- [x] **P2-2**：`src/event/chat/web.rs` `RenameChatSession`/`DeleteChatSession` 反查回退优先取 `active_lx_pane_id()` / `right_web_id`，修复跨会话操作报错丢失。
- [x] **P2-3**：`src/app/update/chat/rewind.rs` `clear_expired_arms` 改用 `all_lx_pane_ids()`，修复 `right_web` `SlashPanel::Stop` 与双 `Esc` 待命不超时。
- [x] **P2-4**：`src/event/mouse/hover.rs` `clear_lx_under_panel_hover` 改用 `all_lx_pane_ids()`，修复浮层下 `chat.hover`/`jump_bottom_hover` 残留。
- [x] **P2-5**：`src/app/state.rs` 新增 `is_right_web_visible()`，`show_lx_toast` 不可见时自动降级全局 Toast，`src/ui/toast.rs` 识别 `right_web_id` 锚点。
- [x] **P3-1 ~ P3-4**：清理折叠/紧凑切离瞬态浮层与折叠态 `@` 唤醒、`stop_active_selection_drags` 覆盖 `right_web`、残留 `active_tab().layout.focus()` 与独立 `AiWeb` 手敲 `/exit`、校准文档与补充回归单测。
