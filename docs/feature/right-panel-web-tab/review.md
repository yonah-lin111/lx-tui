# 右侧容器 `Web` Tab 功能 Review 报告 (`review.md`)

- **特性目录**：`docs/feature/right-panel-web-tab/`
- **审查范围**：`0d06d2b3..HEAD`（分支 `feat/right-panel-web-tab`，含 T1–T10 全部改动及关联调用链）
- **审查方法**：结合 `codegraph`、`codebase-memory-mcp` 与全量静态调用链核查，对照 `design.md` / `task.md` 及项目开发规范逐项核验。
- **总览**：未发现 **P0** 级阻塞缺陷（无崩溃、无按键泄漏写 PTY、无 `/exit`/`Ctrl+D`/`Ctrl+C` 误退整应用）；共定位 **3 个 P1**、**5 个 P2**、**4 个 P3** 问题，按优先级排序如下。

---

## P0（阻塞 / 崩溃 / 数据损坏 / 安全边界破坏）

- 无。

---

## P1（核心交互与主流程功能失效）

### P1-1：`RightTab::Web` 聊天历史思考块（Thinking）悬停高亮完全失效
- **关键点**：`src/event/mouse/hover.rs:346-350`、`src/event/mouse/hit.rs:727-737`、`src/event/session.rs:89-91`
- **错误原因**：`geometry.rects` 先登记 `(state.prompt.id(), view.right_panel)`，而 `hit::lx_rects` 直接克隆 `rects` 并在尾部追加同矩形的 `(state.right_web_id, view.right_panel)`。`hover.rs:346` 调用 `pane_at(state, &lx_rects, mouse.column, mouse.row)`（顺序取第一个包含坐标的矩形），结果每次都优先命中 `state.prompt.id()`；随后 `.filter(|(pane, _)| state.pane_anywhere(*pane).is_some_and(...))` 因 `prompt.id()` 不属于 `Pane` 而丢弃，导致 `pointer` 恒为 `None`，思考块悬停高亮（`chat.hover`）在桌面三栏与紧凑模式下均完全失效。
- **修复方案**：将 `src/event/mouse/hover.rs:346-350` 改为调用 `lx_pane_at(state, rects, view, mouse.column, mouse.row)`（内部优先判定 `right_web_rect`），再过滤 `target.lx.task.is_none()`。

### P1-2：`RightTab::Web` 输入框内 `[Pasted ...]` 芯片解包与文本选区包裹右键菜单不可达
- **关键点**：`src/event/overlay.rs:867-900`
- **错误原因**：`open_right_click_menu` 中 `lx` 输入框右键分支仍调用 `pane_at(state, rects, column, row)` 而非 `lx_pane_at(state, rects, view, column, row)`。右键点击右侧 `Web` 输入框时，`pane_at` 返回 `state.prompt.id()`，导致 `state.is_lx_pane(pane)` 为 `false`，既无法弹出 `[Pasted ...]` 芯片的 `Remove tag` 菜单，也无法弹出文本选区的 `Wrap as text/code/log` 菜单，且命令面板/Ask 区域右键拦截同样被跳过。
- **修复方案**：将 `src/event/overlay.rs:867` 替换为 `super::mouse::hit::lx_pane_at(state, rects, view, column, row)`，并在 `state.is_right_web_pane(pane)` 未命中芯片/选区时直接返回 `false`。

### P1-3：`RightTab::Web` 有会话后按 `↓` 可误打开空 `TaskPage`，且 `TaskPage` 多处交互会抢走焦点或丢事件
- **关键点**：
  - 入口：`src/app/update/chat/task_page.rs:21-28`、`src/app/update/pane.rs:532-534`
  - 焦点窃取：`src/event/mouse/press/lx.rs:126,146,155,167`
  - 几何/拖拽/滚轮/粘贴遗漏：`src/event/mod.rs:633-637`、`src/event/mouse/wheel.rs:864-867`、`src/event/mouse/drag.rs:159,166,186,206`、`src/event/mouse/autoscroll.rs:507,512,516,582`、`src/event/input.rs:458-464`
- **错误原因**：
  1. `open_task_page` 仅检查 `session_id.is_none()`，未排除非本地对话入口（`!target.lx.entry.uses_local_chat()`）。右侧 `Web` 发过一轮消息或 `/resume` 绑定 `ai-web-*` 会话后，在输入末尾按 `↓` 会进入无本地进程/子 Agent 可列的空 `TaskPage`。
  2. `press/lx.rs` 在 TaskPage 滚动条分支仍硬编码 `update::focus_pane`（会抢回 `FocusedContainer::Panes`），`event/mod.rs` / `wheel.rs` / `drag.rs` / `autoscroll.rs` 仍传 `&geometry.rects` 而非 `&lx_rects` / `lx_pane_rect`，`event/input.rs:458-464` 为 `web_focused()` 单独短路而跳过了完整的 `Lx` 粘贴分派逻辑。
- **修复方案**：
  1. 在 `open_task_page`（`src/app/update/chat/task_page.rs:26`）拒绝 `!target.lx.entry.uses_local_chat()`；
  2. 同步补齐基础设施一致性：`press/lx.rs:126,146,155,167` 改用 `update::focus_lx_pane`；`event/mod.rs:633-637`、`wheel.rs:864-867`、`drag.rs:159,166,186,206`、`autoscroll.rs:507,512,516,582` 改用 `&lx_rects` / `lx_pane_rect`；`event/input.rs` 通过 `state.active_lx_pane_id()` 统一 `Lx` 粘贴分派，消除重复分支。

---

## P2（可见功能缺陷与反馈丢失）

### P2-1：独立 `lx chat --report-file` 在 `startup_trust` 之前消费文件并创建 2 秒 Toast，未信任目录会提前删文件并吞掉提示
- **关键点**：`src/main.rs:122-129,140-196`、`src/event/chat/web/report.rs:107-112`
- **错误原因**：`run_standalone_lx` 先调 `apply_standalone_chat_cli(&mut state, cli)`，再调 `event::startup_trust(&persistence, &mut state)?`。前者会立即读取并删除 `--report-file` 临时文件，并以 `Instant::now()` 创建仅 2 秒有效期的 `Report added to the main input` Toast。若目标工作区未信任，用户在信任页停留超过 2 秒确认（或拒绝退出），Toast 会在首轮 `tick` 立刻过期消失，或临时文件被提前删除。
- **修复方案**：将 `apply_standalone_chat_cli(&mut state, cli)` 移至 `startup_trust` 返回 `Ok(true)` 之后（`src/main.rs:129` 之后）执行。

### P2-2：右侧 `Web` `/resume` 重命名/删除非当前绑定会话失败时，错误 Toast 落入主区终端窗格并静默丢失
- **关键点**：`src/event/chat/web.rs:264-302`、`src/event/chat/web.rs:131-135`
- **错误原因**：`Effect::RenameChatSession` 与 `Effect::DeleteChatSession` 通过遍历 `all_lx_pane_ids()` 匹配 `chat.session_id == session_id` 反查 `owner`，找不到时回退 `.unwrap_or_else(|| state.active_tab().layout.focus())`。当右侧 `Web` 处于欢迎页或绑定会话 A、而在 `/resume` 编辑/删除另一条会话 B 失败时，`owner` 会退回主区终端窗格（`PaneView::Terminal`），`ActionFailed` 写入终端窗格不渲染的 `lx.toast`，导致报错静默丢失。
- **修复方案**：在 `src/event/chat/web.rs:275,293` 反查未命中时，优先回退 `state.active_lx_pane_id()` 与 `(!state.standalone_lx && state.right_tab == RightTab::Web).then_some(state.right_web_id)`，最后再回退 `state.active_tab().layout.focus()`。

### P2-3：`clear_expired_arms` 仍遍历 `all_pane_ids()`，右侧 `Web` 过期 `SlashPanel::Stop` 与双 `Esc` 待命永不清理
- **关键点**：`src/app/update/chat/rewind.rs:945-974`
- **错误原因**：主事件循环每拍调用的 `clear_expired_arms` 遍历 `state.all_pane_ids()` 而非 `state.all_lx_pane_ids()`，遗漏 `state.right_web_id`。导致在右侧 `Web` 流式生成中打开 `SlashPanel::Stop` 且流自然结束后面板不自动关闭，以及 `stop_armed_at` / `rewind.armed_at` 超时不复位。
- **修复方案**：将 `src/app/update/chat/rewind.rs:947` 的 `state.all_pane_ids()` 改为 `state.all_lx_pane_ids()`。

### P2-4：`RightTab::Web` 浮层面板下的 `chat.hover` 与 `jump_bottom_hover` 悬停残留
- **关键点**：`src/event/mouse/hover.rs:28-44`
- **错误原因**：鼠标移入 `right_web` 的 `/model` / `/resume` / `@` / 粘贴浮层时调用 `clear_lx_under_panel_hover(state, rects, dirty)`，但该函数只遍历不含 `right_web_id` 的 `&rects`，导致下层思考块或「回到底部」按钮的悬停高亮无法清除。
- **修复方案**：在 `clear_lx_under_panel_hover` 内改为遍历 `state.all_lx_pane_ids()`。

### P2-5：切离 `Web` Tab 或折叠右栏期间 `/report` 与异步 `AiWeb` Toast 不可见，且 `ui::toast::rect` 未识别 `right_web_id` 锚点
- **关键点**：`src/app/update/interaction.rs:180-187`、`src/ui/toast.rs:50-62`、`src/event/chat/web/report.rs:137,170,182`、`src/app/update/chat/web_report.rs:202`
- **错误原因**：
  1. 按设计允许在 `/report` 或 AI Web 流生成期间切到 `Prompt`/`Todo` Tab 或折叠右栏。此时 `show_lx_toast(state, state.right_web_id, ...)` 仍把完成/失败 Toast 写入不可见的 `state.right_web.lx.toast`，2 秒后静默过期，用户看不到跨容器结果或错误反馈。
  2. `ui::toast::rect` 仅识别 `id == state.prompt.id()` 与 `state.active_tab().pane(id)`，若全局 `AppState.toast` 锚定 `right_web_id` 会被 `active_tab().pane(id)?` 静默丢弃。
- **修复方案**：
  1. 在 `AppState` 新增 `is_right_web_visible(&self) -> bool`；在 `show_lx_toast` 中若 `state.is_right_web_pane(pane) && !state.is_right_web_visible()`，清除 `state.right_web.lx.toast` 并改走全局 `show_toast`（`anchor = None`）。
  2. 在 `src/ui/toast.rs:50-62` 增加 `Some(id) if state.is_right_web_pane(id)` 分支（可见时锚定 `view.right_panel`，否则返回 `None` 顶部居中显示）。

---

## P3（边缘态泄漏、代码一致性与文档漂移）

### P3-1：折叠右侧栏（`[▶]` / `TogglePrompt`）或紧凑切回 Chat 未清理 `right_web` 瞬态浮层，且折叠态仍触发 `@` 后台重扫
- **关键点**：`src/app/update.rs:72-84`、`src/app/update/compact_layout.rs:109-113`、`src/app/update/pane/popups.rs:91`、`src/app/update/interaction.rs:461`
- **错误原因**：折叠右栏或紧凑态退回 Chat 时未调用 `clear_right_web_transient_state(state)`；且 `take_lx_mention_scan_requests` 与 `next_deadline` 判断 `right_tab == RightTab::Web` 时未校验 `state.is_right_web_visible()`，导致不可见的 `@` 面板每 5 秒继续后台重扫。
- **修复方案**：将 `clear_right_web_transient_state` 提为 `pub(crate)` 并在 `Action::TogglePrompt` 折叠分支及 `back_to_compact_chat` 调用；`popups.rs:91` 与 `interaction.rs:461` 改用 `state.is_right_web_visible()` 门控。

### P3-2：`stop_active_selection_drags` 遗漏 `state.right_web.lx`
- **关键点**：`src/app/update/selection/mod.rs:246-285`
- **错误原因**：`stop_active_selection_drags` 只遍历 `state.workspaces` 内的窗格，未对 `state.right_web.lx` 执行 `finish_preview_selection()`、`clear_text_selection()` 等收尾，导致按 `Esc` 或跨紧凑阈值时可能残留 `preview_drag` 或空选区锚点。
- **修复方案**：抽取 `stop_lx_pane_selection_drags(&mut Lx)` 并同步作用于 `&mut state.right_web.lx`。

### P3-3：残留 `active_tab().layout.focus()`、独立 `AiWeb` 手敲 `/exit` 提示偏差与冗余常量压制
- **关键点**：
  - `src/event/config_reload/mod.rs:588`（`is_focused_lx_new_command`）与 `src/app/update/pane/external_model.rs:80`（`drain_pending_external_model`）仍写 `state.active_tab().layout.focus()`，未统一使用 `state.active_lx_pane_id()`。
  - `src/app/update/chat/web.rs:78-114`：未区分 `web_only`，导致独立 `lx` 窗口 `AiWeb` 模式下手动输入 `/exit` 回车也会被当作未开放命令提示（只有通过 `/` 面板采纳才退出）。
  - `src/ui/main_content/lx/brand.rs:36,108`：`WEB_LOGO_WIDTH` 定义后用 `let _ = WEB_LOGO_WIDTH;` 压制告警。
- **修复方案**：两处焦点查询改用 `state.active_lx_pane_id()`；`try_send_ai_web` 对 `!web_only && (exit | quit)` 转交 `SlashCommand::Exit`；`brand.rs` 直接复用 `WEB_LOGO_WIDTH`（去掉 `let _ =`）。

### P3-4：`design.md`、`task.md` 及 `docs/standards/*` 文档表述漂移与测试缺口
- **关键点**：
  - `docs/feature/right-panel-web-tab/{design.md:5,task.md:4}` 状态仍写 `待用户审核确认`；`design.md` 与 `task.md` 中若干字段/函数名与实际实现存在细微漂移（如 `LX_WEB_RIGHT_ALLOWED_CMDS` 实际无需新增、因 `text::LX_WEB_ALLOWED_CMDS` 已不含 `/exit`；`Pane::placeholder()` 实际为 `Pane::new()`；`active_terminal_cwd()` 实际为 `active_pane().and_then(|p| p.cwd.clone())`；`clear_transient_popups` 实际调用 `mention.suppress()`、`refer_suppressed = false`、`clear_text_selection()`；以及测试文件归属位置）。
  - `docs/standards/tui-design-requirements.md:25,50,190-194` 仍有 `Prompt / Todo`、`FocusedContainer（Sidebar/Panes/Prompt/Todo）` 等未含 `Web` 的旧描述；`docs/standards/project-directory-structure.md:47-80` 未补充 `state/lx/web.rs`、`update/chat/web.rs`、`update/chat/web_report.rs`。
  - 缺少针对上述 P1–P3 修复及紧凑态渲染 / `PromptPin` tooltip 隐藏的回归单测。
- **修复方案**：随修复同步校准 `design.md`、`task.md` 与 `docs/standards/*`，并在对应模块补充完整单元测试。
