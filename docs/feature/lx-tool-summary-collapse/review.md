# lx 消息列表工具调用折叠摘要 — 代码与文档 Review 报告

- **审查分支**：`feat/lx-tool-summary-collapse`（相对 `dev`，覆盖 38 个变更文件）
- **工作区**：`.worktrees/lx-tool-summary-collapse`
- **审查日期**：2026-11-24
- **审查范围**：全量新增/改动源码、`docs/feature/lx-tool-summary-collapse/{design,task,verification}.md`、`docs/standards/{lx-message-block-display,project-directory-structure}.md`、`AGENTS.md` 红线核查。
- **总体结论**：未发现 **P0** 级崩溃/数据损坏/缓存撞槽问题；发现 **5 项 P1**、**3 项 P2**、**4 项 P3** 问题，按优先级排序如下并逐项修复闭环。

---

## P0（阻断级：崩溃 / 数据损坏 / 死循环 / 槽位冲突）

- **无**。已核查所有改动生产文件零 `unwrap()`/`expect()`、零数据库 schema 改动、`SUMMARY_GROUP_SLOT_BASE = (usize::MAX / 8) * 3` 与其余槽位无冲突、窄宽与 `width == 0` 边界无死循环或越界，所有生产文件 ≤ 932 行（上限 1000）、测试文件 ≤ 1133 行（上限 1500）。

---

## P1（高优先级：功能逻辑缺陷 / 规范与验证报告失真，必须修复）

### P1-1：`effective_status` 漏判后台进程终态失败（`TimedOut` / `Interrupted` / `Failed`），导致折叠摘要隐藏异常
- **关键点**：
  - `src/ui/main_content/lx/history/tool/group.rs:355-372`（`effective_status`）
  - 调用方：`src/ui/main_content/lx/history/tool_summary.rs:223-233`、`tool/group.rs:375-415`、`tool/tree.rs:444-464`
  - 写入方：`src/app/update/chat/process.rs:196,212,260,335,439-468`
- **错误原因**：
  `exec_command` / `write_stdin` 后台运行时工具调用已先结算为 `call.status = ToolStatus::Completed`，后续进程发生超时、被中断或启动失败时，update 层刻意保留 `call.status == Completed`、只更新 `CommandView.state` / `ProcessInteractionView.state` 为 `ProcessStateView::{TimedOut, Interrupted, Failed}`。但 `effective_status` 仅在 `view.state.is_running()` 时返回 `Running`，终态分支直接回落为 `call.status`（`Completed`），导致后台超时/中断/失败命令在折叠摘要行中静默显示为 `» Ran 1 shell command` 而丢失 `· 1 failed` / `· 1 interrupted`（违背 Q4「异常绝不隐藏」）。
- **修复方案**：在 `effective_status` 中对 `Command` / `Interaction` 补全终态映射：`TimedOut | Failed => ToolStatus::Failed`、`Interrupted => ToolStatus::Interrupted`，保持非零退出 `Exited { code: Some(n) }` 与 `Stopped` 回落 `call.status`（不误报失败）。
- **状态**：待修复

### P1-2：`Ctrl+O` 与 `Alt+↑/↓` 仍会选中并静默切换被折叠摘要组隐藏的不可见工具卡
- **关键点**：
  - `src/app/update/chat/process.rs:607-769`（`open_task_for_selected_tool`、`select_adjacent_tool`、`expandable_cards`、`latest_expandable`）
  - `src/app/state/lx/chat/queries.rs`
- **错误原因**：
  `expandable_cards(chat)` 未过滤「正处于未展开折叠摘要组内、屏幕上不可见」的工具，且 `open_task_for_selected_tool` 未检查 `selected_tool` 当前是否已被折叠隐藏。当消息顺序为 `[edit, search]` 或 `[edit, read]`，或用户收起曾选中过内卡的摘要组后按 `Ctrl+O` 时，会跳过可见的 `■ Edit` / `Compact`，静默切换不可见卡片的 `detail_expanded`（甚至先 `pin_lx_viewport` 破坏 `follow_bottom` 却画面零变化），`Alt+↑/↓` 也会在不可见工具间空转。
- **修复方案**：在 `src/app/state/lx/chat/queries.rs` 提供纯状态查询 `is_summary_collapsible_tool_name(name: &str) -> bool` 与 `LxChat::tool_hidden_by_collapsed_summary(message_id, call_id) -> bool`（与 `tool_summary::scan_group` 共用同一分类唯一来源，避免 `app -> ui` 反向依赖）；在 `expandable_cards(chat)` 过滤被折叠隐藏的工具，并在 `open_task_for_selected_tool` 中跳过指向隐藏工具的陈旧 `selected_tool`。
- **状态**：待修复

### P1-3：`toggle_btw_card` 在校验 `changed` 前且无 `visible > 0 && total_rows > 0` 保护即解除 `follow`，可能误解除跟随或跳回第 0 行
- **关键点**：
  - `src/app/update/chat/btw/mod.rs:711-768`（`toggle_btw_card`）
  - `src/app/update/chat/subagent_page.rs:298-306`（`toggle_agent_card`）
- **错误原因**：
  1. `toggle_btw_card` 在 `match target` 执行前就解除了 `thread.follow`；点击未处理变体（如 `CardTarget::Compact`）或无效目标返回 `false` 时会误解除跟随。
  2. `btw/mod.rs` 缺少 `thread.visible > 0 && thread.total_rows > 0` 保护（`subagent_page.rs` 也缺少 `run.total_rows > 0` 保护）；在首帧同步前或清空 `total_rows` 后切换会把 `scroll` 算成 `0` 并置 `follow = false`，触发下一帧锚点补偿跳回第 0 行。
  3. `toggle_btw_card` 在 `changed == true` 时未调用 `clear_lx_selection_for(state, pane)`，与主对话及 Subagent 不一致。
- **修复方案**：将 `btw/mod.rs` 的 `follow` 解除移入 `if changed { ... }` 内，并在 `btw/mod.rs` 与 `subagent_page.rs` 统一加上 `visible > 0 && total_rows > 0` 保护与 `clear_lx_selection_for(state, pane)`。
- **状态**：待修复

### P1-4：规范文档与源码注释残留旧展开符号 `▾`
- **关键点**：
  - `docs/standards/lx-message-block-display.md:152`
  - `src/ui/main_content/lx/history/cards.rs:63`
- **错误原因**：提交 `11614b2b` 将展开态前缀从 `"▾ "` 切换为 `"« "` 时漏改这两处，导致规范与注释与实际代码（`SUMMARY_EXPANDED_PREFIX = "« "`）冲突。
- **修复方案**：统一更新为 `«`。
- **状态**：待修复

### P1-5：`design.md` / `task.md` / `verification.md` 与当前实现存在滞后与不一致
- **关键点**：
  - `docs/feature/lx-tool-summary-collapse/design.md:60, 109, 200, 252-269, 656`
  - `docs/feature/lx-tool-summary-collapse/task.md:54-56, 94, 176-211, 236`
  - `docs/feature/lx-tool-summary-collapse/verification.md:8, 15-24, 192-238`
- **错误原因**：
  1. `design.md` 仍写预实施占位名（`SummaryBucket`、`same_anchor_block`、旧行数估算、未列 `chat/cards.rs` 与全部新增测试文件、`curr_time` 漏写运行中复数形态）。
  2. `task.md` 漏记 `SUMMARY_COLLAPSED_PREFIX = "» "` 及后续补充的测试文件（`tool_summary/tests.rs`、`queries/tests.rs`、`event/tests/lx_tool_summary.rs`、`btw_list.rs`、`open_entry.rs`）。
  3. `verification.md` 记录的文件行数（872 vs 实际 890+）过时，且 V-10 在 `11614b2b` 改符号后未重编译二进制复验。
- **修复方案**：在完成全部代码修复后，统一同步 `design.md`、`task.md` 与 `verification.md`，并在最终代码上重新跑通全量验证门禁与更新验证记录。
- **状态**：待修复

---

## P2（中优先级：状态竞态、锚点稳定性与测试覆盖缺口）

### P2-1：`CardTarget::ToolSummary` / `CardKind::ToolSummary` 携带冻结的 `(first_step, count)`，流式追加后收起会漏清内层 `thinking_toggled`
- **关键点**：
  - `src/app/state/lx/chat/cards.rs:57-62`
  - `src/ui/main_content/lx/history/cards.rs:64-70`
  - `src/app/state/lx/chat/queries.rs:26-48`
  - `src/ui/main_content/lx/history_hit.rs:786-797`
- **错误原因**：
  `(first_step, count)` 在点击按下时冻结。若展开态摘要组在按下与松开之间因流式增量在尾部追加了新的 `Reasoning` + `Tool`，释放鼠标调用 `toggle_summary_group(..., first_step, count)` 只清理旧区间，漏清新增 `Reasoning` 的 `thinking_toggled`，导致收起后该组被残余展开的 `Thought` 撕裂成两半；此外 `toggle_summary_group` 未校验 `anchor_call_id` 确为可折叠工具。
- **修复方案**：移除 `CardKind::ToolSummary` 与 `CardTarget::ToolSummary` 中的 `(first_step, count)`（仅保留 `message_id` 与 `anchor_call_id`）；`toggle_summary_group` 内部基于当前实时 `message.steps` 计算 `anchor_call_id` 所属最大连续 `(Reasoning | CollapsibleTool)` 区间（止于最后一个可折叠工具）并清理区间内全部 `thinking_toggled`，同时校验锚点工具确为可折叠工具。
- **状态**：待修复

### P2-2：`anchor.rs` 按 `first_step` 匹配 `ToolSummaryHeader`，吸收手动展开前导 `Thought` 时锚点失配导致视口跳行
- **关键点**：
  - `src/ui/main_content/lx/history/paint.rs:46-51`
  - `src/ui/main_content/lx/history/anchor.rs:117-133`
  - `src/ui/main_content/lx/history/snapshot/steps.rs:99-104`
- **错误原因**：
  当消息为 `[Thought(0, 手动展开), Tool(1), Tool(2)]` 时，折叠态 `first_step = 1`，展开态吸收 `Thought(0)` 后 `first_step = 0`；`same_anchor_source` 比较 `first_step` 失配后退回旧 `anchor.block` 下标，导致非跟随态展开时视口错位跳过 `«` 组头行。
- **修复方案**：在 `BlockSource::ToolSummaryHeader` 中新增稳定的 `anchor_step: usize`（组内首个可折叠工具下标，不随前导 `Thought` 进出或尾部追加而变），`same_anchor_source` 改按 `(message_index, anchor_step)` 匹配。
- **状态**：待修复

### P2-3：测试覆盖缺口（多屏锚点、后台进程失败、隐藏工具 `Ctrl+O`、块级缓存失效、`v03` 复制正文等）
- **关键点**：
  - `src/ui/main_content/lx/history/tests/tool_summary.rs`
  - `src/event/tests/lx_tool_summary.rs`
  - `src/app/state/lx/chat/queries/tests.rs`
- **错误原因**：
  1. `v05` 测试高度不足 1 屏，未真正验证多屏非跟随态（`total_rows > visible + 1 && !follow`）下的锚点防跳动。
  2. 缺少后台进程终态 `TimedOut`/`Interrupted`/`Failed` 摘要后缀测试、缺少 `[edit, search]` 顺序下 `Ctrl+O`/`Alt+↑/↓` 跳过折叠隐藏工具测试、缺少 `tool_summary_header_signature` 变更与 `skip_streaming_tail` 展开→收起缓存复位测试。
  3. 缺少 `write_stdin` 与 `exec_command` 同组展开、MCP resources 端到端合并、同消息多摘要组互不干扰、窄宽展开态 `« ...` 截断及 `v03` 复制文本内容断言。
- **修复方案**：在对应测试文件中逐项补齐回归用例。
- **状态**：待修复

---

## P3（低优先级：边界硬化与代码/规范整洁度）

### P3-1：`mcp_server_name` 与未知工具名未做单行净化，且 `segments_cols` 与 `Grid::put_clipped` 存在 ZWJ emoji 宽度分歧
- **关键点**：`src/ui/main_content/lx/history/tool_summary.rs:134-147, 263, 373-448`
- **错误原因**：`mcp.rs` 与 `header.rs` 对原始 server/工具名都执行了 `single_line(..., TEXT_SAMPLE_CHARS)`，而 `tool_summary.rs` 直接透传，含 `\n`/`\t` 或超长名称时表现不一致；同时 `segments_cols` 用 `UnicodeWidthStr::width` 而 `fit_single_line` 与 `Grid::put_clipped` 按逐字符 `ch.width()` 累加，ZWJ emoji 下会导致裁切、命中列与绘制偏移微小偏差。
- **修复方案**：对 `mcp_server_name` 与未知工具名复用 `single_line(..., TEXT_SAMPLE_CHARS)`；在 `tool_summary.rs` 统一用逐字符 `ch.width().unwrap_or(0)` 计算列宽。
- **状态**：待修复

### P3-2：`tool_summary_header_signature` 缺失时间戳哨兵不统一 & 空 `call_id` 兜底硬化
- **关键点**：
  - `src/ui/main_content/lx/history/cache/signature.rs:423-424`
  - `src/app/state/lx/chat/queries.rs:11-14`、`src/ui/main_content/lx/history/tool_summary.rs:92-95`
- **错误原因**：`tool_summary_header_signature` 使用 `.unwrap_or(0)` 而 `step_signature` 使用 `.unwrap_or(-1)`，`None` 与 `Some(0)` 会签名碰撞；历史空 `call_id` 若同消息出现两次会共享 `"summary:"` 槽位。
- **修复方案**：时间戳哨兵统一改为 `.unwrap_or(-1)`；新增 `summary_anchor_key(call: &ToolCallView) -> String`，空 `call_id` 回退 `format!("pos:{}", call.position)`。
- **状态**：待修复

### P3-3：`src/ui/text/agent.rs` 内联测试未按规范拆至子测试文件
- **关键点**：`src/ui/text/agent.rs:226, 667-790`
- **错误原因**：`docs/standards/code-writing-standards.md:76` 规定单元测试体与实现分离（如 `src/ui/text/todo/tests.rs`）；同时 `:226` 注释写 `ToolSummary 聚合层` 易与 `app::state::ToolSummary` 混淆。
- **修复方案**：将内联测试迁至 `src/ui/text/agent/tests.rs`，主文件仅保留 `#[cfg(test)] mod tests;`，并修正 `:226` 注释为 `tool_summary`。
- **状态**：待修复

### P3-4：规范文档杂项修整、函数可见性收窄与双组吸并取舍说明
- **关键点**：
  - `docs/standards/lx-message-block-display.md:3, 133`
  - `src/ui/main_content/lx/history/tool_summary.rs:275, 373`
  - `docs/feature/lx-tool-summary-collapse/design.md` §3.2
- **错误原因**：`lx-message-block-display.md` 顶行日期未更新、`:133` 逗号漏空格；`tool_summary.rs` 的 `build_segments` / `fit_single_line` 仅模块内与子测试调用可收窄为私有 `fn`；双组被中间手动展开 `Thought` 分隔时展开前组会吸并后组的边界取舍未在 `design.md` 显式记述。
- **修复方案**：同步修正文档细节、收窄模块内私有函数可见性，并在 `design.md` 补记双组吸并边界取舍。
- **状态**：待修复
