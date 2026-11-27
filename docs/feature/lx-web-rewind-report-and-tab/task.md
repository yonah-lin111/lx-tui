# 任务清单：Web DeepSeek 暂停 Rewind 修复、Web `/report` 与欢迎页 Tab 二级切换 (`task.md`)

- **状态**：**T1–T12 已完成并合并至 `dev`（2026-11-27，merge `881ec987`），包含 [`review.md`](review.md) 全部 18 项 P0–P3 修复与回归测试；`cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test --lib`（7,237 passed）全绿；worktree 与特性分支已清理，TUI 交互/外观待用户实机 `cargo run` 验收**
- **设计文档**：[`design.md`](design.md)
- **数据库**：**无迁移**（纯内存会话与纯内存报告）
- **文件行数约束**：所有修改后的生产文件必须 `< 1000` 行（详见 `design.md` §7）

---

## 任务总览

| 任务 | 模块 | 核心内容 | 关键文件 | 核心验收 |
| :--- | :--- | :--- | :--- | :--- |
| **T1** | 暂停 Rewind 修复 | Rust 事件层按 `AiWebSite` 增加 `stop` 完成屏障，串行化 `stop` 与下一轮 `run_chat` | `src/event/chat/web/runner.rs`、`src/event/chat/web.rs` | 取消触发 `spawn_stop_action(site)`；下一轮 `run_chat` 先 `wait_pending_stop` 且可被取消即时打断；单元测试通过 |
| **T2** | 暂停 Rewind 修复 | 修复 DeepSeek `stop` 动作、增加发前停稳与历史挂载等待、`missing_turn` 对齐 Gemini 回退普通发送 | `src/chat/web/deepseek_helpers.js`、`src/chat/web/deepseek_script.js` | `stop` 不再误点主发送按钮且优先 React `onClick`；`missing_turn` 不再报错卡死（第 0 轮重置新对话，后续轮回退底部发送） |
| **T3** | 暂停 Rewind 修复 | Gemini 与 Grok 同源暂停竞态加固（发前停稳 + Gemini 历史挂载等待） | `src/chat/web/gemini_helpers.js`、`src/chat/web/gemini_script.js`、`src/chat/web/grok_script.js` | Gemini / Grok 暂停后立刻 `/rewind` 重发不因停止按钮残留报错；`grok_helpers.js` 保持 ≤ 999 行 |
| **T4** | Web `/report` | 新增 `FoldedKind::WebReport` 编解码、清理与青色芯片样式；新增 `web_report_header` | `src/app/paste/folded.rs`、`src/app/state/lx/folded.rs`、`src/ui/style.rs`、`src/chat/agent/report.rs` | `<pasted-web-report source="...">` 编解码往返正确；显示 `[Pasted web report N lines]`；`strip_report_chips` 自动清理 |
| **T5** | Web `/report` | 命令模型、目标选择面板与英文文案：`SlashCommand::Report`、`parse_report_command`、`WebReportPanel`、`WebReportRunning` | `src/app/state/lx/slash.rs`、`src/app/state/lx/slash/parse.rs`、`src/app/state/lx/report.rs`、`src/app/state/lx/web.rs`、`src/app/state/lx.rs`、`src/ui/text.rs`、`src/ui/text/detail.rs` | 仅 Web 露出 `/report`（Native/Hybrid/Automation 主列表不含）；回显 `/report ` 与 `[note]`；`SlashPanel::WebReport` 三项导航正确 |
| **T6** | Web `/report` | 内存态 transcript 构造与无 SQLite 共享一次性总结流 | `src/chat/compact.rs`、`src/event/chat/compact.rs`、`src/app/effects.rs`、`src/event/chat/web/report.rs`（新增）、`src/event/chat/web.rs` | 仅取完整问答轮次且遵守 120k 上限；复用 `report_request_from_transcript` 与共享 `run_one_shot_report_stream`；无模型立即回 `LX_CHAT_NO_MODEL` |
| **T7** | Web `/report` | 更新状态机、UI 面板渲染与 `chat_bar` 生成中动画接线 | `src/app/update/chat/web_report.rs`（新增）、`src/app/update/chat/{web.rs,slash.rs,mod.rs,session.rs}`、`src/app/update/pane.rs`、`src/app/update/pane/entry.rs`、`src/app/state.rs`、`src/ui/main_content/lx/{slash.rs,chat_bar.rs}` | 留原页生成显示 `Generating report... (Ns)`；成功切目标入口填芯片不自动发；失败留原页；切走/新会话丢弃迟到结果 |
| **T8** | 欢迎页 Tab 二级切换 | 状态与路由：移除 `Tab` 切一级 Agent；Web 下 `Tab` 切一/二级焦点、`←`/`→` 按焦点层切换、`Esc` 退回一级、鼠标联动 | `src/app/state/lx/web.rs`、`src/app/state/lx.rs`、`src/app/update/pane.rs`、`src/app/update/pane/entry.rs`、`src/app/update/chat/{web.rs,session.rs}`、`src/event/mouse/press/lx.rs` | 非 Web 页 `Tab` 不再切 Agent；Web 页 `Tab` 切 `ai_web_site_focus`；二级态 `←`/`→` 切 `DeepSeek↔Gemini↔Grok`；点击二级站同步进二级态 |
| **T9** | 欢迎页 Tab 二级切换 | 下划线互斥渲染：`draw_entries` 与 `draw_ai_web_sites` 按 `show_underline` 互斥绘制 | `src/ui/main_content/lx/brand.rs`、`src/ui/main_content/lx.rs` | Web 一级态仅 `Web` 有下划线；按 `Tab` 后 `Web` 下划线消失、仅选中站点有下划线；再按 `Tab` 还原且无布局抖动 |
| **T10** | 文档同步 | 更新三站点 Web 规范文档中 `/rewind`、停止保护与 `/report` 契约 | `docs/web/web-deepseek.md`、`docs/web/web-gemini.md`、`docs/web/web-grok.md` | 文档与实现 100% 一致 |
| **T11** | 测试与精确校验 | 补齐单元测试、同步更新受影响的既有测试、执行 `cargo fmt` / `clippy` / `test` | 见 §测试清单 | 全部新增与既有测试全绿，零 clippy warning，无生产文件超 1000 行 |
| **T12** | Review 修复 | 落实 [`review.md`](review.md) 全部 P0–P3 共 18 项修复（站点引用计数屏障、`ensureFreshChat` 重挂采集器、编辑按钮防误点、`KEEP_FILES` 拦截、`web_report` 生命周期与粘贴拦截、矮屏/伪首页下划线修复、`RESERVED_PASTE_NAMES` 与行数拆分） | 见 [`review.md`](review.md) | P0–P3 全量修复并补齐回归测试，`cargo fmt` / `clippy` / `test` 全绿，所有生产文件 < 1000 行、测试文件 < 1500 行 |

---

## 详细执行步骤与关键实现点

### T1：事件层站点级 `stop` 屏障
- **改动文件**：`src/event/chat/web/runner.rs`、`src/event/chat/web.rs`
- **实现细节**：
  1. 在 `runner.rs` 抽取 `run_action_with_timeout(site, params, timeout)`（供 `spawn_action` 与 `spawn_stop_action` 共用）。
  2. 新增 `pending_stops()`（`OnceLock<Mutex<HashMap<AiWebSite, watch::Receiver<bool>>>>`）、`spawn_stop_action(site)`（8s 超时）与 `wait_pending_stop(site, cancel)`（最多等 6s，可被 `cancel` 打断）。
  3. 在 `web.rs::run_chat` 入口最前面调用 `wait_pending_stop(site, cancel).await`，返回 `false` 时立即 `finished(&sender, key, StopReason::Cancelled)` 退出。
  4. `run_chat` 的 `cancel.changed()` 分支调用 `spawn_stop_action(site)` 替代 `spawn_action(site, stop)`。
- **验收**：单元测试验证 `pending_stops` 登记与唤醒语义（`stop` 未完成时等待、完成后立即放行、取消时立即中断等待）。

### T2：DeepSeek 驱动停止与 `/rewind` `missing_turn` 兜底
- **改动文件**：`src/chat/web/deepseek_helpers.js`、`src/chat/web/deepseek_script.js`
- **实现细节**：
  1. `deepseek_helpers.js`：
     - 新增 `stopDeepSeekGeneration(waitMs)`：仅匹配真正的停止按钮（移除 `.ds-button--primary:not(.ds-button--disabled)` 误点分支），优先 `__reactProps*.onClick`，点击后轮询等待 `.ds-icon-stop` 消失。
     - `ACTION === 'stop'` 调用 `await stopDeepSeekGeneration(2500)`。
     - 新增 `ensureDeepSeekIdle()` 与 `waitDeepSeekHistoryReady(minUserTurns)`。
  2. `deepseek_script.js`：
     - `ensureDeepSeekComposer()` 后调用 `await ensureDeepSeekIdle()`；当 `EDIT_INDEX >= 0` 时调用 `await waitDeepSeekHistoryReady(EDIT_INDEX + 1)`。
     - `EDIT_INDEX >= 0` 分支：
       - 若 `openedEdit.status === 'missing_turn'`：不再报错退出；若 `EDIT_INDEX === 0` 则 `await ensureFreshChat()`；刷新 `window.__lxDeepSeekStream.seenKeys` 为当前 DOM 键集合；保持 `submittedViaEdit = false` 回落到底部输入框普通发送。
       - 若 `openedEdit.status === 'no_button'`：调用 `await ensureDeepSeekIdle()` + 300ms 重试一次；仍失败且 `EDIT_INDEX === 0` 时同样 `ensureFreshChat()` 回退普通发送；`EDIT_INDEX > 0` 仍无编辑按钮时返回 `'DeepSeek edit button not found for /rewind'`。
- **验收**：脚本源码静态回归测试（断言不含 `.ds-button--primary:not(.ds-button--disabled)` 于 `stop`、包含 `ensureDeepSeekIdle`、`waitDeepSeekHistoryReady` 与 `missing_turn` 回退逻辑）。

### T3：Gemini / Grok 暂停竞态加固
- **改动文件**：`src/chat/web/gemini_helpers.js`、`src/chat/web/gemini_script.js`、`src/chat/web/grok_script.js`
- **实现细节**：
  1. `gemini_helpers.js`：新增 `stopGeminiGeneration(waitMs)` 与 `ensureGeminiIdle()`，`ACTION === 'stop'` 复用并在点击后轮询等待停止图标与 `[aria-busy="true"]` 消失。
  2. `gemini_script.js`：发送/编辑前调用 `await ensureGeminiIdle()`；`EDIT_INDEX >= 0` 时等待 `user-query` 挂载（最多 3000ms）再检查 `queries[EDIT_INDEX]`。
  3. `grok_script.js`：新增 `ensureGrokIdle()`（检测 `grokActiveStop()` 为真时点击停止按钮并轮询最多 4000ms 等待 `grokActiveStop()` 变 `false`），在提交前调用。不修改 `grok_helpers.js`（当前 999 行）。
- **验收**：脚本静态回归测试覆盖 `ensureGeminiIdle` 与 `ensureGrokIdle`。

### T4：`FoldedKind::WebReport` 与报告来源头
- **改动文件**：`src/app/paste/folded.rs`、`src/app/state/lx/folded.rs`、`src/ui/style.rs`、`src/chat/agent/report.rs`
- **实现细节**：
  1. `folded.rs`：新增 `FoldedKind::WebReport`（`tag_name = "pasted-web-report"`、`chip_word = "web report"`、`is_report() = true`、`from_name("web-report") = None`、`try_parse_token` 解析 `<pasted-web-report source="`、`compute_id` 判别值 `6`）。
  2. `state/lx/folded.rs`：`strip_report_chips` 判断改为 `tok.kind.is_report()`。
  3. `ui/style.rs`：`pasted_color_pair` 新增 `FoldedKind::WebReport => (Color::LightCyan, Color::Indexed(23))`。
  4. `chat/agent/report.rs`：新增 `pub fn web_report_header(site_label: &str, title: Option<&str>) -> String`。
- **验收**：编解码、转义、芯片展示文本、色板、清理与来源头单测全绿。

### T5：Web `/report` 命令模型、面板与文案
- **改动文件**：`src/app/state/lx/slash.rs`、`src/app/state/lx/slash/parse.rs`、`src/app/state/lx/report.rs`、`src/app/state/lx/web.rs`、`src/app/state/lx.rs`、`src/ui/text.rs`、`src/ui/text/detail.rs`
- **实现细节**：
  1. `slash.rs`：新增 `SlashCommand::Report`（不进 `ALL`），新增 `AI_WEB_COMMANDS` 常量供 `command_entries_for(LxEntry::AiWeb, query)` 使用；新增 `SlashPanel::WebReport(Box<WebReportPanel>)` 并接入所有 `SlashPanel` 导航方法。
  2. `slash/parse.rs`：新增 `parse_report_command(input: &str) -> Option<&str>`；`active_argument_hint` 保持对 `/report ` 返回 `Some("[note]")`。
  3. `report.rs`：新增 `WebReportTarget` 与 `WebReportPanel`。
  4. `web.rs` & `lx.rs`：新增 `WebReportRunning` 与 `Lx.web_report: Option<WebReportRunning>`。
  5. `ui/text.rs`：就地更新 `LX_WEB_ALLOWED_CMDS` 加入 `/report`（不增行数）；新文案常量全放 `ui/text/detail.rs`。
- **验收**：命令过滤、参数提示、解析、面板导航单测通过；Native/Hybrid/Automation 均不出现 `/report`。

### T6：内存 Transcript 与事件层无 SQLite 一次性总结流
- **改动文件**：`src/chat/compact.rs`、`src/event/chat/compact.rs`、`src/app/effects.rs`、`src/event/chat/web/report.rs`（新增）、`src/event/chat/web.rs`
- **实现细节**：
  1. `chat/compact.rs`：新增 `WebReportTranscript` 与 `web_report_transcript(&[ChatMessageView]) -> Option<WebReportTranscript>`（只纳入完整问答轮次，超 120k 字符丢最老轮并记录 `omitted_turns`）。
  2. `event/chat/compact.rs`：抽取 `pub(super) async fn run_one_shot_report_stream(...) -> Result<String, String>` 供 `run_compact` 与 `web/report.rs` 共用。
  3. `app/effects.rs`：新增 `Effect::GenerateWebReport { pane, operation_id, source_session_id, site, site_label, session_title, target_entry, note, transcript: WebReportTranscript }`。
  4. `event/chat/web/report.rs`：实现 `start(state, sender, ...)`，校验/冻结本地 API 模型，复用 `report_request_from_transcript` 与 `run_one_shot_report_stream`，回投 `AppEvent::AiWeb(AiWebEvent::ReportFinished { pane, operation_id, result })`。
  5. `event/chat/web.rs`：`is_ai_web_effect`、`apply_effect`、`AiWebEvent::ReportFinished` 与 `handle_event` 接线。
- **验收**：transcript 截断/过滤单测、无本地模型失败回投测试、mock 流成功回投测试全绿。

### T7：Web `/report` 状态机、UI 面板渲染与 `chat_bar` 动画
- **改动文件**：`src/app/update/chat/web_report.rs`（新增）、`src/app/update/chat/{web.rs,slash.rs,mod.rs,session.rs}`、`src/app/update/pane.rs`、`src/app/update/pane/entry.rs`、`src/app/state.rs`、`src/ui/main_content/lx/{slash.rs,chat_bar.rs}`
- **实现细节**：
  1. `web_report.rs`：实现 `try_submit`（预检 busy / running / note 长度 / 空历史 → 清输入并打开 `SlashPanel::WebReport`）、`apply_confirm`（Cancel 关面板；Native/Hybrid 设 `web_report`、弹 `Generating report…` Toast 并入队 `Effect::GenerateWebReport`）、`on_finished`（校验 operation_id/entry/site/session → 失败留原页弹 Toast；成功调 `set_lx_entry` 切目标入口并 `insert_report_chip(FoldedKind::WebReport, ..)` + 弹 `LX_REPORT_FILLED` Toast）。
  2. `chat/web.rs`：`try_send_ai_web` 优先调 `super::web_report::try_submit`；`chat/slash.rs` 放行 `SlashCommand::Report` 回显与 `SlashPanel::WebReport` 回车确认。
  3. `pane.rs`：`SlashPanel::WebReport` 的 `Esc` 关闭、吞掉无关编辑键、`Up/Down/Enter/Tab` 与鼠标点击走统一 `SlashPanel` 路径。
  4. `ui/main_content/lx/slash.rs`：新增 `SlashPanel::WebReport` 项构建与标题/右标/底栏渲染。
  5. `state.rs`、`chat/mod.rs`、`chat_bar.rs`：将 `lx.web_report` 纳入 `has_streaming_lx`、`advance_lx_loading` 与 `chat_bar` `Generating report... (Ns)` 动画。
  6. `entry.rs`、`session.rs`、`chat/web.rs`：切入口/切站点/新会话/加载云会话时清除 `web_report`。
- **验收**：完整状态机与渲染单测全绿（含成功切页填芯片、失败留原页、切走后迟到回执丢弃、重入拦截）。

### T8：欢迎页移除 `Tab` 切一级 Agent，改为 Web 一级/二级焦点切换
- **改动文件**：`src/app/state/lx/web.rs`、`src/app/state/lx.rs`、`src/app/update/pane.rs`、`src/app/update/pane/entry.rs`、`src/app/update/chat/{web.rs,session.rs}`、`src/event/mouse/press/lx.rs`
- **实现细节**：
  1. `state/lx/web.rs`：新增 `AiWebSite::next` / `AiWebSite::prev`。
  2. `state/lx.rs`：新增 `pub ai_web_site_focus: bool`（默认 `false`）。
  3. `update/pane.rs`：
     - `LxInput::Tab`：移除 `entry.next()`；当 `home_nav_ready` 时，仅 `lx.entry == LxEntry::AiWeb` 翻转 `lx.ai_web_site_focus`，其它入口静默无动作（不误触发 `queue_shell`）；非 `home_nav_ready` 保持 `queue_shell`。
     - `LxInput::Left | LxInput::Right`：当 `home_nav_ready && lx.input.is_empty()` 时，若 `lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus` 则调用 `entry::set_ai_web_site` 切换站点并保持 `ai_web_site_focus = true`，否则调用 `entry::set_lx_entry` 切一级入口。
     - `LxInput::Escape`：无选区/面板/展开芯片且 `lx.is_home() && lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus` 时置 `ai_web_site_focus = false` 退回一级。
  4. `update/pane/entry.rs`：`set_lx_entry` 始终将 `pane.lx.ai_web_site_focus = false`（即使重复点 `Web`）；`set_ai_web_site` 保持现有焦点态不变；鼠标点击站点（`press/lx.rs:350-352`）在调用 `set_ai_web_site` 后将 `pane.lx.ai_web_site_focus = true`。
  5. `chat/web.rs`（发送与会话加载）、`chat/session.rs`（`/new`）：复位 `ai_web_site_focus = false`。
- **验收**：键盘/鼠标全路径单测通过。

### T9：欢迎页下划线互斥渲染
- **改动文件**：`src/ui/main_content/lx/brand.rs`、`src/ui/main_content/lx.rs`
- **实现细节**：
  1. `brand::draw_entries` 新增 `show_underline: bool`，仅 `show_underline && *entry == selected` 画下划线。
  2. `brand::draw_ai_web_sites` 新增 `show_underline: bool`，仅 `show_underline && is_selected && can_underline` 画下划线。
  3. `lx.rs` 传入 `!web_sub_focus` 与 `web_sub_focus`（`web_sub_focus = lx.entry == LxEntry::AiWeb && lx.ai_web_site_focus`）。
- **验收**：UI 渲染测试验证一级态下仅 `Web` 有下划线、二级态下 `Web` 无下划线且仅当前选中站点有下划线。

### T10：Web 驱动规范文档同步
- **改动文件**：`docs/web/web-deepseek.md`、`docs/web/web-gemini.md`、`docs/web/web-grok.md`
- **内容**：补充站点级 `stop` 屏障、`ensure*Idle()` 停稳保护、DeepSeek `missing_turn` 回退普通发送机制与 Web `/report` 说明。

### T11：测试补齐与精确校验
- 运行受影响范围与全量校验，核对所有修改文件的行数均 `< 1000`。

---

## 测试清单

### 1. 需新增的测试

- **事件层 `stop` 屏障与 Web 脚本静态契约**（`src/event/chat/web/tests.rs`）：
  - `pending_stop_blocks_wait_until_released_and_honors_cancel`
  - `deepseek_stop_never_falls_back_to_primary_send_button`
  - `deepseek_rewind_missing_turn_falls_back_to_composer_send`
  - `all_web_drivers_ensure_idle_before_submit`
- **折叠芯片与来源头**（`src/app/paste/folded/tests.rs`、`src/ui/style/tests.rs`、`src/chat/agent/report.rs` 测试）：
  - `web_report_token_roundtrip_and_label`
  - `strip_report_chips_removes_web_report`
  - `web_report_header_formats_with_and_without_title`
- **内存态 transcript**（`src/chat/compact/tests.rs`）：
  - `web_report_transcript_filters_incomplete_and_truncates_oldest_turns`
- **Web `/report` 状态机与渲染**（`src/app/update/chat/web/tests.rs` 或拆分子文件 `tests/report.rs`、`src/ui/main_content/lx/tests/slash_panels.rs`）：
  - `web_slash_commands_include_report_and_local_entries_exclude_it`
  - `web_report_accept_echoes_prefix_with_note_hint`
  - `web_report_rejects_empty_history_busy_and_reentry`
  - `web_report_opens_target_picker_and_cancel_closes_without_effect`
  - `web_report_confirm_native_and_hybrid_emits_effect_and_keeps_web_view`
  - `web_report_finished_ok_switches_entry_and_inserts_folded_chip`
  - `web_report_finished_error_stays_on_web_without_losing_messages`
  - `web_report_finished_stale_after_entry_or_site_switch_is_dropped`
  - `web_report_panel_renders_native_hybrid_cancel`
- **欢迎页 `Tab` 与 Web 二级下划线**（`src/app/update/chat/tests/hybrid.rs`、`src/ui/main_content/lx/tests.rs`、`src/event/tests/lx_view.rs`）：
  - `home_tab_does_not_switch_primary_entries`（替换旧 `home_tab_cycles_all_four_entries_and_stops_once_chat_started`）
  - `home_tab_toggles_web_site_focus_and_arrows_cycle_sites_in_secondary_level`
  - `home_esc_and_primary_click_exit_web_site_focus`
  - `clicking_web_site_enters_secondary_focus_and_switches_site`
  - `web_home_underline_switches_exclusively_between_web_and_selected_site`

### 2. 需同步更新的既有测试（行为按本次需求刻意变更）

| 既有测试 | 文件与行号 | 调整原因 |
| :--- | :--- | :--- |
| `home_tab_cycles_all_four_entries_and_stops_once_chat_started` | `src/app/update/chat/tests/hybrid.rs:1171` | 需求已明确移除 `Tab` 切一级 Agent，改为验证非 Web 按 `Tab` 不切换、Web 按 `Tab` 切二级焦点 + `←`/`→` 切站点。 |
| `ai_web_entry_replaces_inventory_with_three_sites_and_brand_gradients` | `src/ui/main_content/lx/tests.rs:240` | 原测试断言默认一级态下 `DeepSeek` 也有下划线；改为断言默认一级态下仅 `Web` 有下划线、`DeepSeek` 无下划线，切 `ai_web_site_focus = true` 后 `Web` 下划线消失、`DeepSeek` 出现下划线。 |
| `model_command_opens_picker_and_unsupported_commands_are_rejected_in_ai_web` | `src/app/update/chat/web/tests.rs:107` | 引用 `text::LX_WEB_ALLOWED_CMDS` 常量（自动同步），补充 `/report` 放行校验。 |

---

## 校验命令与用户实机 TUI 验收清单

### 自动化校验
```bash
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

### 用户实机 `cargo run` 验收项（TUI 交互与浏览器实测）
1. **DeepSeek 暂停 + `/rewind`**：在 Web → DeepSeek 聊完第 1 轮后发第 2 轮，立刻双击 `Esc` 停止，马上 `/rewind` 改词重发；验证不再报 `DeepSeek /rewind target turn not found` 且能正常收到新回答（同时复测第 1 轮直接暂停 + `/rewind`、以及 Gemini / Grok 暂停后立刻 `/rewind` 重发）。
2. **Web `/report`**：在 DeepSeek / Gemini / Grok 聊完 ≥1 轮后输入 `/`，确认命令列表含 `/report`；选中回显 `/report ` + `[note]`；回车弹出 `Native Agent / Hybrid Agent / Cancel`；选中 `Native` 或 `Hybrid` 后原页显示 `Generating report...`；完成后自动切到对应入口空白页、输入框顶部出现 `[Pasted web report N lines]`（可展开查看，按回车正常发送给 Native/Hybrid Agent）。
3. **欢迎页 `Tab` 与下划线**：在 `Native / Hybrid / Automation` 首页按 `Tab` 无切换；切到 `Web` 后仅 `Web` 有下划线；按 `Tab` 后 `Web` 下划线消失、下划线移到 `DeepSeek` 底部，按 `←`/`→` 顺滑切换 `DeepSeek ↔ Gemini ↔ Grok`；再按 `Tab` 或 `Esc` 下划线回到 `Web` 底部，此时 `←`/`→` 切回其他一级 Agent；鼠标直接点 `Gemini` 下划线移至 `Gemini` 底部。

---

## T13：合并与收尾

- **合并**：`2026-11-27` 以 `--no-ff` 合并 `feature/lx-web-rewind-report-and-tab` 至 `dev`（merge `881ec987`），无冲突（分支基线即 `dev` `c86a29ea`）。
- **清理**：删除 worktree `.worktrees/lx-web-rewind-report-and-tab`、分支 `feature/lx-web-rewind-report-and-tab`，并同步删除隔离开发库 `~/.lx-t-dev/db/worktrees/lx-web-rewind-report-and-tab-caf0e209/`；删除前已停止该目录下运行的 `lx` 进程。
- **校验**：合并后 `dev` 与特性分支代码树一致，沿用分支上的 `cargo fmt --check` / `cargo clippy --all-targets -- -D warnings` / `cargo test --lib`（7,237 passed）结果。
- **遗留**：真实浏览器内三站点暂停 + `/rewind` DOM 行为与 TUI 下划线交互仍需用户 `cargo run` 实机确认。
