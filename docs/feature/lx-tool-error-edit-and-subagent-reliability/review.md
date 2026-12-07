# Code Review — `lx-tool-error-edit-and-subagent-reliability`

> 审查范围：`dev...HEAD`（共 19 个提交，127 个变更文件），由 3 路并行只读 `explore` 审查（运行时/子代理/恢复、工具/编辑/提示词、UI 卡片/文档一致性）逐行核验后汇总。
> 排序规则：按严重度 `P0 → P1 → P2 → P3` 排序，先修数据损坏/跨会话误杀，再修功能缺口与红线违例，最后处理边界一致性与文档漂移。
> **修复状态：P0-1 ~ P3-2 全部 18 项已修复并验证通过**（`cargo fmt --check` 0 diff、`cargo clippy --all-targets -- -D warnings` 0 warnings、受影响定向单元测试 297/297 通过、PTY E2E 8/8 + 8/8 通过）。

---

## P0 — 严重缺陷（跨会话误杀 / 静默错写文件）

### P0-1：子代理 `cancel_for_session_inner` / `interrupt` / `close` 按 `agent_path` 匹配时未校验 `root_session`，跨会话同名路径会误杀

- **位置**：
  - `src/event/chat/subagent/lifecycle.rs:128-163`
  - `src/event/chat/subagent/mod.rs:347-362`
  - `src/event/chat/subagent/mod.rs:438-456`
- **关键点**：
  - `agent_path`（如 `/root/turing`）仅在同一棵 `root_session` 会话树内唯一；不同窗格/主会话共享固定昵称池，极易同时出现 `/root/turing`。
  - 中断、关闭或删除一个会话中的 `/root/turing` 时，会误取消或静默抑制另一个无关窗格中正在运行的 `/root/turing`。
- **错误原因**：
  - `cancel_for_session_inner` 收集 `seeds` 仅存 `agent_path: String`，遍历全局 `streams.subagents` 时只按 `selected(&handle.agent_path)` 过滤，未绑定 `handle.root_session`；
  - `interrupt` 与 `close` 遍历全局 `streams.subagents` 时同样只检查 `agent_path` / `subtree`，缺少 `handle.root_session == tree.root_session` 守卫。
- **修复方案**：
  - `interrupt` 与 `close` 强制校验 `handle.root_session == tree.root_session`；
  - `cancel_for_session_inner` 同步记录并校验目标 `root_session`（`seeds` 存 `(root_session, agent_path)`，当外部显式传入 `agent_path` 时先按 `session_id`/`agent_id` 定位其所属 `root_session`，仅在同树内匹配），并补充跨会话同名路径回归单测。

### P0-2：`apply_patch` 对带 `line_hint` 的 unified diff 纯插入块（`@@ -a,0 +b,c @@`）静默追加到文件末尾

- **位置**：
  - `src/chat/tools/patch.rs:467-492`
  - `src/chat/tools/edit/locate.rs:236-243`
- **关键点**：
  - 当模型提交 unified diff 纯插入 hunk（如 `@@ -10,0 +11,2 @@` 且仅有 `+` 行、无上下文行）时，`apply_patch` 不会插在第 10 行附近，而是静默追加到文件末尾并返回成功，造成静默文件错写。
- **错误原因**：
  - `parse_hunk_header` 对 `@@ -10,0 +11,2 @@` 返回 `(context: None, line_hint: Some(9))`；
  - `locate_block_with_hint` 在 `old_lines.is_empty()` 时只判断 `if block.context.is_none() { return Ok(lines.len()); }`，未区分“原生 Codex 裸 `@@` 尾插”与“携带 `line_hint` 的 unified diff 定点插入”。
- **修复方案**：
  - 当 `old_lines.is_empty()` 且 `block.context.is_none()` 时，若 `block.line_hint.is_some()`，拒绝落入 `Ok(lines.len())`：返回 `PatchContextMismatch` 要求至少提供一行上下文行锚定插入位置（仅裸 `@@` 或 `*** End of File` 走文件尾追加），并补单测覆盖。

---

## P1 — 功能缺口、渲染/缓存缺陷与规范红线

### P1-1：`wait_agent` 实时运行进度（`tool_steps` / `last_tool` / `elapsed_ms`）仅写日志，未返回给主模型

- **位置**：
  - `src/event/chat/subagent/wait.rs:534-556`
  - `src/chat/agent/exec/subagent/settle.rs:662-684`
  - `src/chat/agent/mod.rs:485-528`
  - `src/chat/tools/output/subagent.rs:125-158`
- **关键点**：
  - `design.md` §2 Q2 / §6.4 要求 `wait_agent` 超时返回或因单目标 `failed` 提前唤醒时，把仍在运行目标的实时进度（工具步数、最近工具、已运行时长）附带返回给主模型，方便其决定继续等待、补充指引还是中止。
- **错误原因**：
  - TUI `wait.rs` 与 `exec/subagent/settle.rs` 调用 `collect_running_progress` 后只做了 `tracing::info!`，未写入 `AgentStatusView`、`SubagentOutcome::Waited::to_json()` 或 `format_subagent()`。
- **修复方案**：
  - 在 `AgentStatusView` 增加可选进度字段（`tool_steps`、`last_tool`、`elapsed_ms`），在 TUI 与 `exec` 双路径结算 running 目标时填充，并在 JSON 与工具文本输出中渲染（如 `3 tool steps, last: read, 12s elapsed`）。

### P1-2：MCP 冷启动短等 `snapshot_for_turn_with_wait` 为死代码，TUI 主回合与子代理未接入且子代理未继承父快照

- **位置**：
  - `src/event/chat/mcp.rs:80-175`
  - `src/event/chat/stream_start.rs:131-135`
  - `src/event/chat/subagent/context.rs:265-270`
  - `src/event/chat/subagent/launch.rs:148-158`
- **关键点**：
  - `snapshot_for_turn_with_wait` 仅标了 `#[allow(dead_code)]` 在单测中调用；生产路径在冷启动预热未完成或 worktree 拥有独立 `.mcp.json` 时仍可能冻结空 MCP 快照贯穿整轮。
- **错误原因**：
  - `stream_start.rs` 与 `subagent/context.rs` 均在同步路径直接调用 `snapshot_for_turn_with_disabled` / `snapshot_for_cwd_or_workspace_with_disabled`（仅触发 `prewarm` 并立刻读取当前缓存）；
  - 子代理也未在共享配置时复用父回合已就绪的快照。
- **修复方案**：
  - 移除 `#[allow(dead_code)]`；当目标根已配置启用 MCP server 且当前快照为空时，在异步启动任务内（`stream_start.rs` / `launch.rs` 的 `tokio::spawn` 中）调用 `snapshot_for_turn_with_wait`（有界短等，不阻塞 UI 事件循环），刷新 `mcp_snapshot`、`tools` 与提示词中的 `## MCP servers` 段；子代理与父工作区共享配置且缓存未就绪时优先继承父级已就绪快照。

### P1-3：启动恢复仅靠 `try_lock_session(&parent)` 核销待投递报告，可能误清另一存活空闲 TUI 实例的实时报告

- **位置**：
  - `src/event/chat/rewind/recovery.rs:130-175`
  - `src/db/chat/subagent/recovery.rs:90-141`
  - `src/event/chat/stream_start.rs:381-396`
- **关键点**：
  - 多实例场景下，若实例 A 的父会话处于空闲（例如正在跑用户 shell 或有 queued 输入，未持有流式锁）且已有待投递子代理报告，新启动的实例 B 会误将其报告标为已核销。
- **错误原因**：
  - `lx-tui` 仅在流式回合活跃期间持有 `try_lock_session(&session_id)`，空闲态不持锁；`recover_subagents_and_stale_reports` 在子代理已达终态时仅凭 `try_lock_session(&parent)` 成功即判定父会话为已退出的孤儿会话。
- **修复方案**：
  - 收窄启动核销条件：只有当父会话**本次确实存在由本进程恢复清理的孤儿流或孤儿子代理**（或其上已无任何存活实例锁且待投递报告已超过安全宽限期/属于已中断孤儿树）时，才在启动恢复中核销该父会话的遗留未投递报告；同时仍保持“打开历史会话严格静默、不自动触发 `drain_reports`”，避免误杀存活空闲实例的新鲜报告。

### P1-4：`LX_SYSTEM_PROMPT` 语义变化未递增 `PROMPT_VERSION`，且静态提示词与模型族双编辑表面冲突

- **位置**：
  - `src/chat/prompt.rs:27-28, 88, 148-175`
  - `src/chat/agent/prompts.rs:229-233`
- **关键点**：
  - `# Subagents` 策略已从默认 `wait_agent` 改为后台自动唤醒，但 `PROMPT_VERSION` 仍停留在 `"lx-23"`，违反常量契约；
  - `LX_SYSTEM_PROMPT` 与 `EXECUTOR_PROMPT` 仍写死 `` `edit` applies exact context patches ``，与 GPT-5/Codex 暴露 `apply_patch`、非 GPT 暴露 `edit(old_string/new_string)` 的实际工具面矛盾。
- **错误原因**：
  - Phase 3/4/5 改动时未同步递增 `PROMPT_VERSION`，也未泛化提示词中的编辑工具措辞。
- **修复方案**：
  - 递增 `PROMPT_VERSION` 至 `"lx-24"`，并将 `LX_SYSTEM_PROMPT` 与 `EXECUTOR_PROMPT` 中关于编辑工具的描述更新为兼容双表面的准确表述（涵盖 `edit` / `apply_patch`），同步更新 `src/chat/prompt/tests.rs`。

### P1-5：`RecapRunning` 运行态卡片仍使用青色 `style::accent()` 且未做窄屏折行

- **位置**：
  - `src/ui/main_content/lx/history/snapshot/tail.rs:175-186`
  - `src/ui/main_content/lx/history/recap.rs:43-51`
- **关键点**：
  - Phase 7 已约定所有运行中 `◇` 系统事件统一为整行橙黄并支持折行（`Compacting context...`、`Hook running` 均已对齐），唯独 `RecapRunning` 遗漏。
- **错误原因**：
  - `snapshot/tail.rs` 仍以 `BlockPaint::Static { style: style::accent() }` 单行绘制 `◇ Generating recap... · Ns`。
- **修复方案**：
  - 在 `recap.rs` 提供 `running_rows` / `draw_running`（复用 `wrap_spans` + `chat_step_mark_alive()` / `chat_step_label_alive()`），并在 `snapshot/tail.rs` 与 `paint/legacy.rs` 接入绘制及补单测。

### P1-6：`file_diff::body_cols` 未传入组内 `last: bool`，合并组末项左侧空白列命中区偏移

- **位置**：
  - `src/ui/main_content/lx/history/tool/file_diff.rs:133-143`
  - `src/ui/main_content/lx/history/tool.rs:897-901`
- **关键点**：
  - 当 `file_diff` 是合并组最后一项时，实际绘制的续行左侧为全空白（无 `│`），但 `body_cols` 仍按 `Some(false)` 计算，导致第 2–7 列肉眼空白区域响应点击折叠。
- **错误原因**：
  - `file_diff::body_cols` 签名缺少 `last: bool`，内部硬编码 `in_group.then_some(false)`。
- **修复方案**：
  - 为 `file_diff::body_cols` 增加 `last: bool` 参数，透传 `in_group.then_some(last)` 并在 `tool.rs:900` 传入 `last`。

### P1-7：`tool_signature` 遗漏 `HybridToolDetailView::message`，可能导致 `hybrid_agent` `send` 卡片缓存不失效

- **位置**：
  - `src/ui/main_content/lx/history/cache/tool_signature.rs:220-248`
  - `src/app/state/lx/chat/hybrid_view.rs:17`
- **关键点**：
  - `hybrid_agent` `send` 卡片已改为渲染 `view.message`，但渲染缓存指纹未将其纳入哈希。
- **错误原因**：
  - Phase 7.3 给 `HybridToolDetailView` 新增 `message` 字段时遗漏更新 `tool_signature.rs`。
- **修复方案**：
  - 在 `tool_signature.rs` 对 `ToolDetailView::Hybrid(view)` 补充哈希 `view.message.as_deref().unwrap_or("")`。

### P1-8：`src/db/chat/subagent.rs`（1097 行）与 `src/db/chat/subagent/tests.rs`（1760 行）超出 `AGENTS.md` 行数红线

- **位置**：
  - `src/db/chat/subagent.rs`（1097 行 > 1000 行上限）
  - `src/db/chat/subagent/tests.rs`（1760 行 > 1500 行上限）
- **关键点**：
  - 本分支修改了上述文件，但仍超出项目规范硬上限。
- **错误原因**：
  - 本次仅拆出了 27 行恢复逻辑，树检索/路径统计/私聊转录查询及对应单测仍堆积在根文件中。
- **修复方案**：
  - 将树检索与路径/转录查询拆入 `src/db/chat/subagent/tree.rs`（压至 `<= 900` 行），并将 `src/db/chat/subagent/tests.rs` 按职责拆出子测试文件（单文件 `<= 1200` 行）。

---

## P2 — 边界情况、双端一致性与健壮性

### P2-1：`@@ -a,b +c,d @@ <xfuncname>` 把 unified diff 函数签名摘要强制当作整行精确锚点

- **位置**：`src/chat/tools/patch.rs:467-478`、`src/chat/tools/edit/locate.rs:176-219`
- **关键点**：`git diff` 风格的 `@@ -76,6 +76,9 @@ fn foo(` 后缀常为截断签名或非精确行，且同函数多 hunk 时后续 hunk 位于函数头下方，强制整行匹配会导致合法补丁误报 `context '...' not found`。
- **错误原因**：`parse_hunk_header` 将 unified diff 的 trailing 文本直接写入 `block.context`，`locate_block_with_hint` 将其视为强约束锚点。
- **修复方案**：当 `block.line_hint.is_some()` 且 `block.context.is_some()` 时，若 `find_context_hits` 未命中或因多命中无法安全消歧，回退为忽略 `xfuncname` 后缀，改由 `line_hint` + `old_lines` 定位与唯一性校验。

### P2-2：`try_apply_sequential` 在文件尾纯追加后仍累加 `line_delta`

- **位置**：`src/chat/tools/edit/locate.rs:86-93`
- **关键点**：前一个块为纯文件尾追加（`appended_tail == true`）时，`line_delta` 仍按 `+inserted` 累加，会偏移后续针对文件前半部分的 hunk `line_hint`。
- **错误原因**：第 91-93 行无条件更新 `line_delta`，未排除 `appended_tail`。
- **修复方案**：仅在 `if !appended_tail` 时更新 `line_delta`。

### P2-3：`ChatRequest::declared_tools` 空工具列表回退未使用模型族路由

- **位置**：`src/chat/events.rs:341-350`
- **关键点**：`self.tools.is_empty()` 回退路径直接调用 `builtin_tools(surface)`，GPT-5/Codex 下会退回 `edit` 而非 `apply_patch`。
- **错误原因**：未传入 `(&self.model.provider, &self.model.model)`。
- **修复方案**：改为调用 `builtin_tools_for_model(surface, None, Some((&self.model.provider, &self.model.model)))`。

### P2-4：无头 `exec` 模式缺少子代理 Panic RAII 兜底与 OAuth 刷新；TUI 主回合仅启动前刷新一次 OAuth；`exec` `set_cwd` 未刷新 MCP 快照

- **位置**：
  - `src/chat/agent/exec/subagent/turn.rs:243-290`
  - `src/chat/agent/exec/runner.rs:90-116`
  - `src/event/chat/stream_start.rs:649-678`
  - `src/chat/agent/exec/subagent/context.rs:270-275`
- **关键点**：TUI 与 `exec` 可靠性不对等：长回合 OAuth 过期或 `exec` 子代理 panic 仍可能挂起/401。
- **错误原因**：Phase 5 的 RAII 守卫与按次采样刷新 OAuth 仅落在 TUI 子代理路径，未同步到 `exec` 与 TUI 主回合。
- **修复方案**：
  - 为 `exec/subagent/turn.rs` 增加 `Drop` 守卫，panic 时补发 `ExecSubagentEvent::Finished`；
  - 将 TUI `stream_start.rs` 的 `connect::chat_api_key` 移入 `stream_one` 每次采样前，并在 `exec/runner.rs` 同样按需刷新 OAuth；
  - 在 `ExecSubagentPool::set_cwd` 时按新目录刷新 `mcp_snapshot`。

### P2-5：Gemini 429 响应体 `retryDelay` / `retry in <secs>s` 未解析为 `meta.retry_after`

- **位置**：`src/chat/client/mod.rs:625-642`、`src/chat/client/retry.rs:154, 218-268`
- **关键点**：当 Gemini 429 仅在 JSON 响应体中返回 `"retryDelay": "38s"` 或 `"Please retry in 38.2s"` 而无 `Retry-After` HTTP 头时，`compute_retry_delay` 仍按 `200ms..3.2s` 快速退避，6 秒内打满 5 次失败。
- **错误原因**：`meta.retry_after` 仅从 HTTP Header 提取，未回退解析错误体中的重试等待秒数。
- **修复方案**：当 `status == 429 && meta.retry_after.is_none()` 时，从错误体解析 `retryDelay` / `retry in <secs>s`（同样受 `RETRY_AFTER_MAX` 封顶），并补单测。

### P2-6：UI 极窄宽度与空错误兜底边界缺陷（`web_search` / `hook_event` / `file_summary`）

- **位置**：
  - `src/ui/main_content/lx/history/tool/web_search.rs:247-295`
  - `src/ui/main_content/lx/history/hook_event.rs:256-258`
  - `src/ui/main_content/lx/history/tool/file_summary.rs:251-269, 344-354, 563-574`
  - `src/ui/main_content/lx/history/tool/tree.rs:497-511`
- **关键点**：
  1. `web_search` 在 `width = 6..=8` 时，独立排版的 `queries_layout` 与总 `layout` 对嵌套树前缀的判定口径相反，导致点击区行数与实际渲染行数不一致；
  2. `hook_event::build_group` 在 `width <= 8` 时仍无条件插入 `connector_spacer()`（`"  │  "`），在隐藏树体时留下孤立竖线；
  3. `file_summary` 合并组内目标与错误文本均为空时，`read` 渲染空白行，`search`/`Other` 渲染带前导中点的 `" · failed"`。
- **修复方案**：
  1. `web_search` 直接从合并后的 `layout` 按 `row.node` 切片计算点击区行数与列区间；
  2. `hook_event::build_group` 仅在 `usize::from(width) > TREE_NESTED_COLS` 时插入 `connector_spacer()`；
  3. `file_summary` 在 `(None, None)` 失败/中断分支回退 `tool_status_label(call.status)`，并在 `tree::append_status_styled` 中对全空首行跳过前导 `" · "`。

---

## P3 — 代码清理与文档同步

### P3-1：`locate.rs` 不可达分支与 `replay.rs` `apply_patch` 裁剪对齐

- **位置**：
  - `src/chat/tools/edit/locate.rs:285-300`
  - `src/chat/context/replay.rs:315-318`
- **关键点**：
  1. `disambiguate_with_line_hint` 中 `best.0 <= 5 && second.0 > 30` 分支永远不可达（窗口半径 30 下 `in_window.len() == 1` 已提前返回）；
  2. `replay.rs:317` 的 `strip_ui_diff_json` 仅匹配 `"edit" | "write" | "error"`，遗漏 `"apply_patch"`。
- **修复方案**：删除不可达分支，并在 `strip_ui_diff_json` 补充 `"apply_patch"`。

### P3-2：特性文档与项目 UI 标准文档同步

- **位置**：
  - `docs/feature/lx-tool-error-edit-and-subagent-reliability/design.md`
  - `docs/feature/lx-tool-error-edit-and-subagent-reliability/task.md`
  - `docs/feature/lx-tool-error-edit-and-subagent-reliability/verification.md`
  - `docs/standards/tui-design-requirements.md`
- **关键点**：
  - `design.md` 顶部状态仍写 `Phase 1–6`；§4 表格提及 `o3`/`o4`（实际仅 `gpt-5`/`codex`）；§10 缺少 Phase 7 后续补充的 `spawn_agent` `(model#effort)` 去供应商前缀 + `SubagentRun` 回填、`→` 箭头 `style::accent()` 强调色、`send_input` 展开完整 Markdown 正文；
  - `task.md` 缺少上述 post-Phase-7 变更与本次 Review 修复阶段（Phase 8）；
  - `verification.md` 顶部汇总表仍写 `7/7`、V13 期望文本仍写 `(effort:low)`、文件行数统计未刷新；
  - `docs/standards/tui-design-requirements.md` 第 147、176 行仍保留 Phase 7 重构前的旧卡片约定。
- **修复方案**：同步更新以上 4 份文档，并在完成 P0–P3 全部修复后刷新 `review.md` 与 `verification.md` 的最终状态与实测数据。
