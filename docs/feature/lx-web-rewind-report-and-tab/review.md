# Web DeepSeek 暂停 Rewind 修复、Web `/report` 与欢迎页 Tab 二级切换 — 代码 Review (`review.md`)

- **Review 日期**：2026-11-27
- **范围**：工作区分支 `feature/lx-web-rewind-report-and-tab` 相对 `dev` 的全部改动（T1–T11：三站点暂停 + `/rewind` 加固、Web `/report [note]` 与 `Native / Hybrid` 目标选择、欢迎页 `Tab` 与 Web 一/二级下划线切换）。
- **方法**：3 路并发对抗性静态代码审查（模块一驱动与事件层 / 模块二 Web `/report` 全链路 / 模块三欢迎页焦点与布局几何）+ 调用链核验 + 行数/规范审计。
- **结论**：共核实 **18 项问题**（**4 项 P0**、**3 项 P1**、**7 项 P2**、**4 项 P3**），**已全部修复并补齐回归测试**，通过 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与全量 `cargo test --lib`；2026-11-27 已合并至 `dev`（merge `881ec987`），worktree 与特性分支已清理。

---

## P0 — 合并前必须修复（核心功能损坏 / 竞态丢失 / 误操作）

### P0-1 `EDIT_INDEX === 0` 回退 `ensureFreshChat()` 晚于流采集器挂载与模型同步，页面重载会销毁采集器

- **位置**：`src/chat/web/deepseek_script.js:44-75, 767-778`、`src/chat/web/gemini_script.js:67-80, 446-475`
- **关键点**：`ensureFreshChat()` 在点击新对话失败时会回退整页导航（`openOrReuseTab(HOME)` / `location.assign(HOME)`），而 `installDomMarkdown()`、`window.__lxDeepSeekStream`（含 XHR/fetch 钩子）、`window.__lxGeminiStream` 以及模型/思考档位同步此前已经执行完毕。
- **错误原因**：整页导航会直接销毁已注入的 `window.__lx*Stream` 与 `window.__lxHtmlToMarkdown`；即使 SPA 切新对话未整页重载，新空白对话也可能重置模型与思考开关。后续提交后，DeepSeek 轮询因读不到 `stream.runId` 报 `DeepSeek stream was superseded by another pane`，Gemini 轮询在 `window.__lxGeminiStream` 为空时静默 `return` 导致 Rust 端报错 `ego-browser is not installed or unavailable`。
- **修复**：抽取可重入的流采集器初始化函数（DeepSeek `setupDeepSeekStream()` + 重新检查 `ensureDeepSeekComposer()` 与同步 DeepThink；Gemini `setupGeminiStream(false, 0)` + 重新执行 `ensureGeminiModelAndThinking()`），在 `EDIT_INDEX === 0` 触发 `ensureFreshChat()` 后重新同步模型/思考状态并重新挂载采集器与更新 `runId`。

### P0-2 DeepSeek `tryOpenDeepSeekEdit` 单按钮兜底 `|| btns[btns.length - 1]` 误点 Copy 按钮

- **位置**：`src/chat/web/deepseek_helpers.js:366-375`
- **关键点**：用户消息操作栏按钮顺序固定为 `btns[0]` = 复制（Copy）、`btns[1]` = 编辑（Edit）；代码使用 `const editBtn = btns[1] || btns[btns.length - 1]`。
- **错误原因**：当目标轮次刚停稳或不可编辑、仅渲染出 1 个 Copy 按钮时，`btns[1]` 为 `undefined`，兜底命中 `btns[0]` 并返回 `{ status: 'clicked' }`，直接跳过 `no_button` 重试与 `EDIT_INDEX === 0` 的 `ensureFreshChat()` 回退，120ms 后找不到 `textarea[name="user query"]` 抛出 `Failed to edit message in DeepSeek Web`。
- **修复**：删除 `|| btns[btns.length - 1]`；优先按编辑语义属性（`aria-label`/`title` 含 `edit`/`编辑` 或编辑图标）查找，否则严格要求 `btns.length >= 2` 才取 `btns[1]`，未命中时返回 `{ status: 'no_button' }`。

### P0-3 `missing_turn` / 第 0 轮回退底部输入框时静默丢失 `KEEP_FILES`，纯云端附件空正文必失败

- **位置**：`src/chat/web/deepseek_script.js:762-778, 817-848`、`src/chat/web/gemini_script.js:446-475`
- **关键点**：`/resume` 还原的云端附件本地无文件路径，`/rewind` 后经 `KEEP_FILES` 传入，仅在原消息编辑框中保留；底部输入框 `syncContainerAttachments(false)` 完全不处理 `KEEP_FILES`。
- **错误原因**：回退到底部普通发送时，带文本的轮次会静默丢弃云端附件导致 TUI 与网页历史分叉；若用户删除文本只保留云端附件（`PROMPT === "" && FILES.length === 0 && KEEP_FILES.length > 0`），DeepSeek 死等 8s 报提交失败、Gemini 报发送按钮不可用。
- **修复**：在 DeepSeek 与 Gemini 回退底部普通发送前检查 `KEEP_FILES.length > 0`；存在无法带入底部输入框的云端保留附件时，拒绝静默回退并直接 `emit({ event: 'error', message: '...' })` 明确提示用户重新附带本地文件或使用 `/new`。

### P0-4 事件层 `pending_stops` 存在同步取消空窗、屏障覆盖、非 chat 动作绕过与双倍超时问题

- **位置**：`src/event/chat/web/runner.rs:20-120`、`src/event/chat/web.rs:194-197, 693-696, 812-823`、`src/event/chat/mod.rs:469-478, 701-731`
- **关键点**：
  1. `CancelChatStream` / `reap_stale_streams` 仅异步发取消信号，`spawn_stop_action` 直到 `child.kill().await` 之后才写 `pending_stops`；流中 `/new` 或切站立即重发时新请求可穿过空窗先启动，随后迟到的 `stop` 反而停掉新轮次。
  2. `spawn_action("new")` 与 `run_query`（`load_session` / `delete_session` / `rename_session` / `list_sessions`）完全绕过站点屏障，且下一轮 `run_chat` 不等待 `new` 完成。
  3. `pending_stops()` 每站点只存单个 `watch::Receiver<bool>`，连续两次 `stop` 后者直接覆盖前者。
  4. `run_action_with_timeout` 对写入与等待各自套了一次 `timeout`（双倍超时），超时后未显式 `child.kill().await` 就放行屏障，且 `stop` 超时（8s）大于等待上限（6s）。
- **修复**：在 `src/event/chat/web/runner.rs` 改为按 `AiWebSite` 的**引用计数屏障 + 串行互斥锁**（`SiteBarrier` + RAII `SiteOpGuard`）：
  1. 取消 AI Web 流时在事件循环内同步登记 `SiteOpGuard`（经 `reserve_stop_guard(site)` 传给 `run_chat` / `spawn_stop_action`），彻底消除取消到登记的异步空窗；
  2. `spawn_stop_action`、`spawn_action("new")` 均持有 `SiteOpGuard` 并按站点 `tokio::sync::Mutex` 串行执行，避免并发覆盖与 `stop`/`new` 打架；
  3. `run_chat` 与 `run_query` 启动前均通过 `wait_site_idle` 等待该站点 `active == 0`（可被 `cancel` 打断）；
  4. `run_action_with_timeout` 改为单层总超时（`stop` 7s，等待上限 8s），超时后显式 `let _ = child.kill().await;` 再释放 `SiteOpGuard`。

---

## P1 — 高概率状态错误与 UI 指示失真

### P1-1 Web `/report` 生成中执行 `/rewind`、`/resume` 或删除当前会话未拦截/未清理 `web_report`

- **位置**：`src/app/update/chat/web.rs:309-319`、`src/app/update/chat/rewind.rs:159-178`、`src/app/update/chat/session.rs:306-318, 576-592`、`src/app/update/chat/web_report.rs:178-183`
- **关键点**：`rewind_ai_web` 与 `rewind::arm` 未检查 `web_report.is_some()`；`resume_session` 与 `on_session_deleted` 未清除 `web_report`；`on_web_report_finished` 未校验 `!loading_session && !request.is_busy()`。
- **错误原因**：
  1. 生成中执行 `/rewind` 后 `session_id` 未变，`ReportFinished` 到达会强行切离 Web 并把旧对话报告插到撤回草稿前；
  2. 生成中执行 `/resume` 选会话 B 时 `loading_session = true` 但 `session_id` 仍是 A，先到的 `ReportFinished` 会抢占切去 Native 并导致随后的 `SessionLoaded` 丢失；
  3. 删除当前正在生成报告的 Web 会话后 `web_report` 残留，导致 `has_streaming_lx()` 持续 10Hz 空转心跳。
- **修复**：`rewind::arm` 与 `rewind_ai_web` 在 `web_report.is_some()` 时提示 `LX_WEB_REPORT_RUNNING` 拦截；`resume_session`、`on_session_loaded_full`、`on_session_deleted` 统一清 `target.lx.web_report = None` 与 `ai_web_site_focus = false`；`on_web_report_finished` 增加 `&& !target.lx.chat.loading_session && !target.lx.chat.request.is_busy()` 守卫。

### P1-2 矮屏 / 竖排 / 多行输入下二级站点无下划线空间或未渲染时，`Web` 一级下划线仍被熄灭

- **位置**：`src/ui/main_content/lx/page_layout.rs:260-287`、`src/ui/main_content/lx.rs:422-434`
- **关键点**：`desired_below` 未给 `LxEntry::AiWeb` 预留站点行 + 下划线行（2 行）；`lx.rs` 在 `lay.inventory` 为 `None` 或 `height <= UNDERLINE_ROWS` 时依然将 `!web_sub_focus` 传为 `false`。
- **错误原因**：在 `80x15` / `80x14` / `24x27` 等矮屏或输入多行草稿时，`DeepSeek` 因 `can_underline == false` 或未渲染而无下划线，同时 `Web` 的下划线也被关闭，页面完全丢失下划线焦点指示。
- **修复**：在 `page_layout.rs` 的 `desired_below` 为 `LxEntry::AiWeb` 预留 `1 + brand::UNDERLINE_ROWS`；在 `lx.rs` 将 `web_sub_focus` 门控为 `lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus && lay.inventory.is_some_and(|r| r.height > brand::UNDERLINE_ROWS)`。

### P1-3 AI Web 首轮 `/rewind` 后处于“伪首页”撕裂态，点击当前站点会永久锁死 `ai_web_site_focus = true`

- **位置**：`src/event/mouse/press/lx.rs:350-356`、`src/app/update/pane/entry.rs:242-270`、`src/app/update/pane.rs:589`
- **关键点**：首轮 `/rewind` 清空 `messages` 但保留 `session_id`，此时屏幕渲染欢迎页但 `lx.is_home()` 为 `false`；`press/lx.rs` 绕过 `app::update` 直接置位 `ai_web_site_focus = true`，且同站点击在 `set_ai_web_site` 早退未关 `slash` 面板。
- **错误原因**：在首轮 `/rewind` 伪首页点击当前站点后，`ai_web_site_focus` 变为 `true`，但键盘 `Tab` / `←` / `→` / `Esc` 均因 `!is_home()` 失效，用户无法用键盘切站或退回一级。
- **修复**：新增 `app::update::select_ai_web_site_from_click(state, pane, site)` 统一收口鼠标点击站点逻辑——先关闭 `slash` 面板，调用 `set_ai_web_site`，并**仅在 `pane.lx.is_home()` 为真时**置位 `ai_web_site_focus = true`；同时 `pane.rs` 的 `LxInput::Escape` 退出 `ai_web_site_focus` 不再要求 `is_home()`，保证任意状态下 `Esc` 均可退回一级。

---

## P2 — 边界交互与防御性加固

### P2-1 Grok `ensureGrokIdle()` 晚于 `waitGrokHistoryReady()` 且 `ACTION === 'stop'` 不等停稳

- **位置**：`src/chat/web/grok_script.js:201-212`、`src/chat/web/grok_helpers.js:720-733`
- **关键点**：`grok_helpers.js` 的 `ACTION === 'stop'` 点击停止后直接 `emit('done')` 不等待 `grokActiveStop()` 消失；`grok_script.js` 先等最长 8s 的 `waitGrokHistoryReady()` 再 `ensureGrokIdle()`。
- **错误原因**：首轮刚发即停立刻重发时，`waitGrokHistoryReady()` 在生成未停期间白等 8s；且停稳后仅等 150ms 就拍 `baselineAssistants` 容易偏位。
- **修复**：在 `grok_script.js` 定义 `stopGrokGeneration(waitMs)` 并由 `grok_helpers.js` 的 `ACTION === 'stop'` 复用（同时减少 `grok_helpers.js` 行数）；在 `grok_script.js` 将 `await ensureGrokIdle()` 提到 `ensureFreshChat()` / `waitGrokHistoryReady()` 之前执行。

### P2-2 Gemini / DeepSeek 停止按钮选择器会命中隐藏/禁用或非生成按钮，且 `ensure*Idle()` 超时静默放行

- **位置**：`src/chat/web/gemini_helpers.js:488-534`、`src/chat/web/deepseek_helpers.js:295-330`、`src/chat/web/grok_script.js:67-86`
- **关键点**：`.blue-circle.stop-icon` 是图标子节点，`el.disabled` 恒为 `undefined`；`aria-label*="Stop"` / `includes('stop')` 未校验可见性也未排除非生成控件（如朗读/音频停止按钮）；三站点 `ensure*Idle()` 在 4s 未停稳时均静默返回。
- **修复**：Gemini / DeepSeek 停止按钮判定统一先取 `el.closest('button, [role="button"], .ds-button') || el`，校验 `!btn.disabled && btn.getAttribute('aria-disabled') !== 'true' && btn.getClientRects().length > 0`，排除 `speaking`/`listening`/`audio`/`朗读` 等非生成按钮并收紧词边界；`ensure*Idle()` 超时仍处于生成态时显式抛出明确错误中止本次提交。

### P2-3 `handle_lx_paste` 未拦截 `SlashPanel::WebReport` 等非过滤面板

- **位置**：`src/event/paste.rs:85-91`
- **关键点**：仅拦截了 `SlashPanel::Rewind(_)`，遗漏 `SlashPanel::WebReport(_)` / `Stop(_)` / `Report(_)` / `OpenClawQueue(_)`。
- **错误原因**：目标选择面板打开时粘贴短文本会污染底层输入框并随报告芯片进入 Native/Hybrid，粘贴长文本/路径会直接清掉 `self.slash` 顶掉面板。
- **修复**：在 `handle_lx_paste` 拦截所有非过滤型确认面板（`Rewind | Stop | Report | WebReport | OpenClawQueue`）。

### P2-4 `active_argument_hint("/report ")` 泄漏到 Native / Hybrid / Automation 主输入框且大小写不一致

- **位置**：`src/app/state/lx/slash/parse.rs:72-91`、`src/app/state/lx/slash/composer.rs:158-165`、`src/ui/main_content/lx/input.rs:232`
- **关键点**：`active_argument_hint` 无条件委托 `composer::argument_hint`，导致 Native / Hybrid / Automation 主输入框输入 `/report ` 也渲染灰色 `[note]` 提示；且 `composer::argument_hint` 区分大小写而 `parse_report_command` 不区分。
- **修复**：新增上下文感知方法 `Lx::active_argument_hint(&self)`（仅在 `self.entry == LxEntry::AiWeb || self.is_detail_composer()` 时开放 `/report ` 提示），`input.rs` 改调该方法；`composer::argument_hint` 改为 ASCII 大小写不敏感匹配。

### P2-5 `config::paste::RESERVED_PASTE_NAMES` 漏加 `"web-report"`

- **位置**：`src/config/paste.rs:20-21`
- **关键点**：`FoldedKind::from_name("web-report")` 返回 `None`，但设置校验仍允许用户创建名为 `web-report` 的自定义粘贴类型。
- **错误原因**：用户创建 `web-report` 自定义项后生成的 `<pasted-web-report lines="N">` 无法解析，退化为裸 XML 文本。
- **修复**：将 `"web-report"` 加入 `RESERVED_PASTE_NAMES` 并补齐单测。

### P2-6 `on_web_report_finished` 忽略 `insert_report_chip` 返回值，且跨入口未清 Shell 撤销快照

- **位置**：`src/app/update/chat/web_report.rs:218-230`、`src/app/update/pane/entry.rs:64-106`
- **关键点**：`insert_report_chip` 在 `Shell` 模式下返回 `false` 拒绝写入；`on_web_report_finished` 丢弃返回值照旧弹出 `LX_REPORT_FILLED`。
- **修复**：`on_web_report_finished` 写入芯片前先 `target.lx.exit_shell_mode()`，并校验 `insert_report_chip` 返回值（返回 `false` 时弹 Warning Toast `LX_REPORT_UNAVAILABLE`）；`set_lx_entry` 切入禁止 Shell 的入口（`AiWeb` / `Automation`）时将撤销/重做栈中的 `Shell` 模式快照归一化为 `Chat`。

### P2-7 Web 首页输入框非空时 `Tab` 仍可切 `ai_web_site_focus`，与 `←`/`→` 判空条件冲突

- **位置**：`src/app/update/pane.rs:646-663`
- **关键点**：`LxInput::Tab` 的 `home_nav_ready` 漏掉 `lx.input.is_empty()`，而 `←`/`→` 切站点要求 `lx.input.is_empty()`。
- **错误原因**：输入框已有文字时按 `Tab` 会把下划线移到 `DeepSeek`，但再按 `←`/`→` 实际移动文本光标而非切换站点，形成焦点假死陷阱。
- **修复**：在 `LxInput::Tab` 的 `home_nav_ready` 中补充 `&& lx.input.is_empty()`，与 `←`/`→` 完全对齐，并同步更新 `design.md` §6 E8。

---

## P3 — 代码质量、边界打磨与规范合规

### P3-1 非独立行采纳 `/report` / `/btw` 误报 `"Run /rename on its own line"`

- **位置**：`src/app/update/chat/slash.rs:633-651`
- **错误原因**：多行草稿非独立行采纳任意 `echo_prefix().is_some()` 命令时，硬编码弹出 `LX_RENAME_STANDALONE_FAILED`。
- **修复**：非 `/rename` 命令改用通用的 `text::detail::LX_DETAIL_COMMAND_STANDALONE`（`"Run this command on its own line"`）。

### P3-2 `web_report_transcript` 省略头未计入预算且跳过纯生成图片助手轮

- **位置**：`src/chat/compact.rs:543, 602-618`
- **错误原因**：省略头约占 64 字符未预留进 `MAX_TRANSCRIPT_CHARS` 预算，临界长度会反截最新轮次尾部；实时纯图片回答（`text` 为空但 `attachments` 非空）被误判为空轮跳过。
- **修复**：筛选 `kept` 时为省略头预留 80 字符余量；助手文本为空但 `attachments` 非空时用 `text::ai_web_generated_images_label(attachments.len())` 作为摘要文本纳入转写。

### P3-3 生产文件与测试文件行数余量合规

- **位置**：`src/app/state.rs`（1000 行，触达上限）、`src/app/update/chat/tests/hybrid.rs`（1543 行，超过测试文件 1500 行上限）。
- **修复**：将 `src/app/update/chat/tests/hybrid.rs` 中的首页键盘导航与 Tab 测试拆至 `src/app/update/chat/tests/home_nav.rs`；将 `src/app/state.rs` 中独立查询辅助方法拆出至子模块 `src/app/state/queries.rs`（或同类子模块），确保所有生产文件远低于 1000 行、测试文件低于 1500 行。

### P3-4 DeepSeek `userItems` 过滤增强

- **位置**：`src/chat/web/deepseek_helpers.js:338, 362`
- **错误原因**：仅排除 4 个选择器，极早中止的空/加载中/报错助手占位项可能误计入 `userItems`。
- **修复**：抽共用谓词 `isDeepSeekUserItem(el)`（在页面表达式中内联复用），额外排除 `.ds-loading`、`[class*="assistant"]` 与空内容无操作区占位节点。
