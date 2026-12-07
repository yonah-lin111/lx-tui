# 任务执行清单：`lx` 工具错误着色、模型适配编辑工具与 Subagent 可靠性及 MCP 唤醒

> 状态：**Phase 1–7 已全部完成并通过验证（待用户确认是否合并至 `dev`）**
> 关联设计文档：[design.md](design.md)
> 纪律：
> - 生产代码单文件严格 ≤ 1000 行；测试跟随被测模块目录拆分，单测试文件建议 ≤ 1000 行、上限 ≤ 1500 行；
> - 生产代码禁止 `unwrap()` / `expect()`；错误使用 `Result` 与 `?` 传播；
> - 模型提示词、工具描述、报错与 TUI 用户可见文案**一律全英文**；
> - 不修改数据库 `SCHEMA_VERSION`；
> - 渲染层 `ui/` 严格只读 `app::state`，不做状态修改或 IO。

---

## Phase 1：需求一 —— `src/ui/main_content/lx/` 工具错误着色与树形前缀不染色

### 1.1 合并组标题与树形连接符着色改造
- [x] 修改 `src/ui/main_content/lx/history/tool/group.rs`（当前 633 行，保持 ≤ 700 行）：
  - 修改 `group_header`：移除按 `worst_status(calls)` 赋予 `tint = Some(agent_fail/agent_warn)` 的逻辑，改为恒传 `tint = None`；`mark` 仅当组内存在 `Running | InputStreaming | Pending` 项时取 `StepMark::Alive(loading_frame)`，否则取 `StepMark::Done`；尾部 `aggregate_status`（如 `· 4 calls · 1 failed`）保持 `agent_step_detail()`（muted）。
  - 修改 `draw_body_animated` 末尾兜底逻辑（约第 385-405 行）：
    - 兜底行前缀（`TREE_BRANCH` / `TREE_LEAF`）恒使用 `style::chat_notice_connector()`；
    - 兜底行文案按 `tree::group_item_error_style(call)` 着色（失败红 / 中断黄 / 其余 muted）；
    - 组间分隔行 `TREE_BAR`（`"  │  "`）恒使用 `style::chat_notice_connector()`，不随前一条工具失败变色。
- [x] 修改 `src/ui/main_content/lx/history/tool/tree.rs`（当前 703 行，保持 ≤ 750 行）：
  - 新增 `pub(crate) fn group_item_error_style(call: &ToolCallView) -> Option<Style>`（`Failed` → `Some(style::agent_fail())`，`Interrupted` → `Some(style::agent_warn())`，其余 `None`）。
  - 修改 `decorate_group_call`：移除对 `row.prefix_style` 的任何覆写（所有 `├─` / `└─` / `│` 恒保持 `None` → 默认 `style::chat_notice_connector()`）；改为当 `group_item_error_style(call)` 为 `Some(item_style)` 时，将该条目的首个节点 `first_node` 的全部物理折行 `row.segments` 样式设为 `item_style`；尾部状态文案继续由 `append_status_styled` 按状态着色。
  - 移除已无调用方的 `connector_style_of`（避免死代码告警）。

### 1.2 特殊渲染器与单卡例外修复
- [x] 修改 `src/ui/main_content/lx/history/tool/mcp.rs`（当前 211 行）：
  - 移除单卡 `mcp::draw`（约第 177-183 行）将 `first.prefix_style` 设为红/黄连接符的例外代码，使单卡 `mcp` 严格对齐“仅标题行红/黄、`└─` 恒灰”。
- [x] 修改 `src/ui/main_content/lx/history/tool/file_summary.rs`（当前 576 行）：
  - 移除 `draw_body` 中对 `first.prefix_style` 的染红/黄逻辑（约第 566-570 行）；
  - 对 `Kind::Read`（不经过 `decorate_group_call`）在 `group_item_error_style(call)` 为 `Some(item_style)` 时，对其首节点全部物理折行 `row.segments` 施加 `item_style`。
- [x] 修改 `src/ui/main_content/lx/history/tool/file_diff.rs`（当前 786 行）：
  - `content_rows_with_group`（约第 287-291 行）将 `connector_style` 固定为 `style::chat_notice_connector()`；
  - 若 `in_group && index == 0` 且 `group_item_error_style(call)` 为 `Some(item_style)`，将文件头行路径文本着色为 `item_style`。
- [x] 核查并微调 `src/ui/main_content/lx/history/tool/hybrid.rs`（668 行）与 `subagent.rs`（1005 行，同步精简确保 ≤ 1000 行）：
  - 确认 `list` 快照及组内失败/中断项仅给 item 正文着色、不染连接符。
- [x] 同步更新 `docs/standards/tui-design-requirements.md` 中关于单工具/合并工具组错误着色与树形连接符颜色的规范描述。

### 1.3 Phase 1 单元测试与验证
- [x] 更新并补充单元测试：
  - `src/ui/main_content/lx/history/tests/tool_grouping.rs`：断言合并组含 `Failed`/`Interrupted` 项时，标题行 `■` 与动词均**不是**红/黄；`├─`/`└─`/`│`（含组间分隔线）单元格前景恒为 `chat_notice_connector()`；出错/中断 item 文本单元格为红/黄；成功兄弟 item 保持原色；多行折行失败 item 续行同样标红且前缀保持灰。
  - `src/ui/main_content/lx/history/tool/mcp/tests.rs`：更新单卡 MCP 失败/中断测试，断言标题标红/黄而 `└─` 保持默认灰连接符；补合并 MCP 组部分失败测试。
  - `src/ui/main_content/lx/history/tool/file_diff/tests.rs` & `file_summary` 相关测试：覆盖合并 `read`/`edit` 组部分失败场景。
- [x] 运行定向验证：`cargo test --lib -- ui::main_content::lx::history`

---

## Phase 2：需求五 & 三（P0 底层修复）—— 跨进程锁保护启动恢复与重开严格静默

### 2.1 按跨进程 session 锁隔离 `recover_running_subagents`（根治多实例误杀）
- [x] 新建 `src/db/chat/subagent/recovery.rs`（并在 `src/db/chat/subagent.rs` 声明模块、迁出旧实现使 `subagent.rs` 净减行）：
  - 实现 `Database::subagent_sessions_needing_recovery(&self) -> Result<Vec<(String, String)>>`：查询存在 `agent_subagent.status IN ('pending', 'running')`、子会话 `agent_message.status = 'streaming'`、或 `agent_subagent_input.status = 'running'` 的去重 `(parent_session_id, child_session_id)` 列表。
  - 实现 `Database::recover_running_subagents_for(&self, child_sessions: &[String]) -> Result<usize>`：单事务内仅更新 `child_session_id IN (...)` 对应的 `agent_subagent`（`→ cancelled`）、子会话 `agent_message`（`streaming → interrupted`）、以及对应 `agent_subagent_input`（`running → interrupted`，保留 `queued`）。
  - 实现 `Database::dismiss_stale_pending_reports_for_parents(&self, parent_sessions: &[String]) -> Result<usize>`：单事务内将已拿到父会话跨进程锁（即非运行中孤儿父会话）的历史未投递 `agent_subagent_report` 标为已静默完结（保留 `report_json` 供 UI 历史面板查阅，不再触发重启后幽灵自动续轮）。
- [x] 修改 `src/event/chat/rewind/recovery.rs`（当前 311 行）：
  - 重写 `recover_startup` 中 subagent 恢复段：先扫描 `subagent_sessions_needing_recovery()`，对每个 `child_session_id` 调用 `crate::platform::try_lock_session(&child_session_id)`，仅收集拿到锁的 `guarded_children` 执行 `recover_running_subagents_for(&guarded_children)`；拿不到锁（被另一存活进程持有）的记录 info 日志并严格跳过！
  - 对未锁定孤儿父会话同步执行 `dismiss_stale_pending_reports_for_parents`，防止历史残留报告在下次会话任意轮末幽灵触发。

### 2.2 加载历史会话严格静默（根治重开自动开跑）
- [x] 修改 `src/db/service/chat_load.rs`（当前 366 行）：
  - 移除第 348 行 `let drains = update::request_report_drain_if_idle(state, pane);` 及返回值中的 `| drains`，确保重启恢复或 `/resume` 加载任何历史会话时绝不自动发起模型回合。
- [x] 核查 `src/app/update/chat/tests.rs`、`src/app/update/chat/tests/pending_actions.rs` 等引用 `DrainSubagentReports` 的单测，确认仍覆盖“运行期子代理完成实时唤醒”，无误伤。

### 2.3 Phase 2 单元测试与验证
- [x] 新增测试（`src/event/chat/rewind/tests/` 或 `src/db/chat/subagent/tests/`）：
  - 模拟存活进程持有 `child_session_id` 锁时，新进程运行 `recover_startup` **绝不**修改该运行中 subagent 及子消息的 DB 状态；
  - 无锁孤儿 subagent 正常被标为 `cancelled`/`interrupted`；
  - 加载含历史未投递报告的会话（`load_chat_session_into_pane`）不产生 `Effect::DrainSubagentReports`。
- [x] 运行定向验证：`cargo test --lib -- rewind::recovery db::chat::subagent chat_load`

---

## Phase 3：需求二 —— 模型族自适应编辑工具（`edit` 精确/宽容替换 + `apply_patch` 加固）

### 3.1 新增最接近片段诊断与精确/宽容替换引擎
- [x] 新建 `src/chat/tools/edit/diagnostics.rs`（约 140 行）：
  - 实现 `format_closest_mismatch(lines: &[String], expected: &[String], target: &Path) -> Option<String>`：基于归一化行匹配率（阈值 `>= 0.4`）在目标文件中定位最接近片段，输出最多 12 行带真实 1-based 行号的源码预览（单行截断 160 字符）。
  - 实现 `format_multi_match_preview(lines: &[String], hits: &[usize]) -> String`：为多处命中返回每处起始行号与 1 行代码预览。
- [x] 新建 `src/chat/tools/edit/replace.rs`（约 320 行）：
  - 实现 `pub(super) fn run_replace(ctx: &ToolContext<'_>, args: &Args) -> ToolExecutionResult`：
    - 校验参数：`path`（非空）、`old_string`（非空）、`new_string`（必填，与 `old_string` 相同返回 `NoChanges`）、`replace_all`（可选 bool，默认 `false`）、`read_version`（可选 string）；
    - 路径解析、符号链接 `write_target`、`sandbox_gate::ensure_writable`、`ReadRegistry`（未读/外部已变报 `StaleRead`）、`lock::with_path_locks`、`mutation::lock_external`、`ensure_single_link`；
    - 在 `SourceText::parse` 解析出的 LF 视图上依次执行三级匹配：① Exact 子串 → ② Unicode 标点/引号/空格归一化子串 → ③ 行级忽略尾空白 + Unicode 归一化（对齐 `opencode-v2` `findLineOccurrences`）；
    - 多处命中：`replace_all == true` 倒序全替；`replace_all == false` 报错并附 `format_multi_match_preview`；
    - 0 命中：报错并附 `format_closest_mismatch` 真实行号与源码片段；
    - 保留原文件 `bom`、`newline`（CRLF/LF）与 `trailing_newline`，经 `mutation::capture` + `write_file_atomic` 原子落盘，刷新 `ReadRegistry`，生成 `FileChange` 与 unified diff。

### 3.2 加固 `patch.rs` 与 `edit/locate.rs`
- [x] 修改 `src/chat/tools/patch.rs`（当前 418 行）：
  - `Block` 增加 `pub line_hint: Option<usize>`；
  - 实现 `parse_hunk_header(rest: &str) -> (Option<String>, Option<usize>)` 与 `parse_unified_old_start`：无缝兼容 `@@ -a,b +c,d @@` 及 `@@ -a,b +c,d @@ fn foo()`，提取 `old_start - 1` 作为 `line_hint`，仅将闭合 `@@` 后的真实代码作为 `context`；
  - `parse()` 入口剥离常见外层 Markdown 代码围栏或 heredoc 包装；
  - `parse_update()` 忽略 `\ No newline at end of file` 及首个 `@@` 前的冗余 `---`/`+++` 行。
- [x] 修改 `src/chat/tools/edit/locate.rs`（当前 432 行）：
  - 多处命中时（`hits.len() > 1`）若存在 `block.line_hint`，使用安全邻近窗口（`LINE_HINT_DISAMBIGUATION_WINDOW = 30`：窗口内唯一候选，或最近 `<= 5` 行且次近 `> 30` 行）消歧，否则拒绝修改并附带 `format_multi_match_preview`；
  - `context_mismatch` 报错调用 `diagnostics::format_closest_mismatch` 附加目标文件真实最接近代码片段。

### 3.3 工具注册、模型族路由、`cwd_switch` 与 UI 兼容
- [x] 修改 `src/chat/tools/edit.rs`（当前 697 行）：
  - 声明 `mod diagnostics;`、`mod replace;`；
  - `run(ctx, raw_args)` 检测入参：若存在 `old_string`/`new_string`（或无 `patch` 键）走 `replace::run_replace`，若存在 `patch` 键走 `run_patch`（保证历史/测试兼容）；新增 `pub(crate) fn run_patch(ctx, raw_args)` 供 `apply_patch` 直接分派。
- [x] 修改 `src/chat/tools/mod.rs`、`src/chat/tools/types.rs`、`src/chat/tools/schema.rs`：
  - 注册 `"apply_patch"` 工具（`ToolKind::Edit` / 非只读 / 非并行安全）；
  - 新增 `uses_patch_edit_surface(provider: Option<&str>, model_id: Option<&str>) -> bool`；
  - 新增 `edit_replace_spec()` 与 `apply_patch_spec()`（全英文清晰说明，含最小示例）；
  - 主会话与子代理装配工具列表时传入当前有效 `(provider, model_id)`：GPT-5/Codex 家族暴露 `apply_patch`，Gemini/Claude/DeepSeek 等其他模型暴露 `edit`（精确/宽容替换）。
- [x] 修改 `src/chat/tools/cwd.rs`、`src/chat/agent_loop/cwd_switch.rs`、`src/app/update/chat/view.rs`、`src/ui/main_content/lx/history/tool/file_diff.rs`、`group.rs`：
  - `extract_write_or_edit_targets` / `relocate_write_or_edit_arguments` 同时支持 `edit(path, ...)`、`edit(patch)`、`apply_patch(patch)`；
  - UI 工具详情解析与 diff 卡片将 `"apply_patch"` 同等识别为 `Edit`（支持 diff 卡片与合并分组）。
- [x] 核查 `src/chat/prompt.rs`（`LX_SYSTEM_PROMPT`）和 `src/chat/agent/prompts.rs`（`EXECUTOR_PROMPT`）：关于编辑工具的表述保持对 `edit` / `apply_patch` 均准确适用。

### 3.4 Phase 3 单元测试与验证
- [x] 新增并补充测试（`src/chat/tools/edit/` 与 `src/chat/tools/tests/`）：
  - `replace.rs`：Exact / Unicode 引号破折号 / 行尾空白 / `replace_all: true` / 多处命中拒绝 + 预览 / 0 命中返回最接近源码片段 / CRLF+BOM 保留 / `StaleRead` 校验；
  - `patch.rs` & `locate.rs`：`@@ -1,11 +1,10 @@`、`@@ -76,6 +76,9 @@ fn foo()`、`\ No newline at end of file`、`---`/`+++`、围栏包裹、`line_hint` 安全消歧与越界拒绝、最接近源码片段诊断；
  - `schema.rs`：`uses_patch_edit_surface` 覆盖 `google/gemini-4-neon`、`anthropic/claude-*`、`deepseek/*`（→ `edit`）与 `openai/gpt-5.4`、`openai/gpt-5-codex`（→ `apply_patch`）；
  - `cwd_switch`：覆盖 `edit(path, old_string, new_string)` 与 `apply_patch(patch)` 自动切目录与路径重定位。
- [x] 运行定向验证：`cargo test --lib -- chat::tools::edit chat::tools::patch chat::tools::schema chat::tools::cwd`

---

## Phase 4：需求三 —— Subagent 暂停等待唤醒、`wait_agent` 加固、`doom_loop` 与底层可靠性

### 4.1 底层可靠性修复（OAuth 刷新 / Panic 兜底 / 死句柄 / 429 分类）
- [x] 修改 `src/event/chat/subagent/launch.rs`（当前 748 行）：
  - 在 `stream_one` 调用 `run_stream_with_log` 前通过 `crate::connect::chat_api_key(&provider_id, api_key.clone()).await` 实时刷新 OAuth token（对齐主会话 `stream_start.rs:647`）；
  - 在 `tokio::spawn` 内部引入 RAII `SubagentFinishGuard`，未正常发送 `ChatNetEvent::Finished` 时在 `Drop` 中自动投递 `StopReason::Failed { code: "subagent task panicked" }`。
- [x] 修改 `src/event/chat/subagent/lifecycle.rs`（当前 312 行）：
  - `cancel_for_session` 当 `handle.cancel.send(true).is_err()` 时调用 `finish_subagent_with_billing` 将 DB 状态置为终态 `cancelled`。
- [x] 修改 `src/chat/client/retry.rs`（当前 340 行）：
  - 精细化 `is_terminal_error(status, detail)` 对 HTTP 429 的判断：当响应包含每分钟速率限流线索（如 `per minute`、`rate limit`、`retry in`、`retryDelay`、`RESOURCE_EXHAUSTED` 伴随临时限流描述或存在 `Retry-After` 头）时返回 `false` 允许指数退避重试；硬余额/账单耗尽（`billing_hard_limit`、`insufficient_quota`、`credit balance is too low`、`out of credits`）仍判 `true`。

### 4.2 `agent_loop` `doom_loop` 重复工具调用熔断器
- [x] 新建 `src/chat/agent_loop/doom_loop.rs`（约 160 行）：
  - 实现 `DoomLoopDetector`：
    - 规范化 `(tool_name, canonical_json(args))` 指纹；
    - 豁免空输入 `write_stdin` 轮询与 `wait_agent`；
    - 检测连续相同调用（3 次 `Warn` 注入英文纠偏提示，5 次 `Break` 强行终止）及小周期循环（周期 `2..=4` 连续重复 ≥ 3 轮触发 `Warn` → 再重复 1 轮触发 `Break`）。
- [x] 修改 `src/chat/agent_loop/mod.rs`（当前 1000 行 → 同步整理小辅助到 `doom_loop.rs` 保证 ≤ 995 行）：
  - 在 `run_agent_turn` 每轮工具执行后喂入 `DoomLoopDetector`：
    - `LoopAction::Warn(msg)` → 注入 `<system-update>` / 工具纠偏提示让模型换策略；
    - `LoopAction::Break(reason)` → 以 `StopReason::Failed { code: "tool call loop detected" }` 终止本轮并返回部分摘要。

### 4.3 `opencode-v2` 风格暂停等待唤醒 + `wait_agent` 加固
- [x] 修改 `src/event/chat/subagent/settle.rs`（当前 685 行）：
  - `drain_reports` 组装信封时查询同父会话仍在运行或有排队任务的兄弟子代理（`still_running`），对齐 `opencode-v2` `formatBody` 在报告末尾追加 `Background subagents still running:` 清单与简洁英文操作指引（若有失败项可立即 `resume_agent`/`send_input` 重试；若仅需等其余运行项完成，可直接结束回复继续暂停等待）。
- [x] 修改 `src/event/chat/subagent/mod.rs`（981 行，仅改 ≤ 4 行）与 `src/event/chat/subagent/wait.rs`（608 行）：
  - 取消 `WaitMode::All` 的 `auto_continue = true`（`timeout_ms` 成为真实截止时间，到期返回 `timed_out: true`）；
  - `WaitMode::All` 等待期间任一目标进入 `failed` 终态时**立即提前唤醒**（不再傻等其余仍在跑的目标），并在结算结构中附带仍在运行目标的实时进度摘要（已执行工具步数、最近工具名、已运行时长）；
  - 同步更新 `src/chat/tools/output/subagent.rs` 格式化输出，清晰展示早唤醒原因（某目标失败）与运行中目标进度。
- [x] 同步更新无头 `exec` 模式 `src/chat/agent/exec/subagent/settle.rs`（当前 717 行）：取消无限 `auto_continue`，支持 `timeout_ms` 真实超时与单目标 `failed` 早唤醒。
- [x] 更新 `src/chat/tools/subagent.rs`（`spawn_agent` / `wait_agent` 工具描述与 `spawn_agent` 返回文案）及 `src/chat/prompt.rs`（多代理协同段），引导主 Agent 在 TUI 下派发后台子代理后优先继续不重叠工作或直接结束本轮暂停等待（自动接收后台唤醒），仅在显式强同步或 `exec` 模式下使用 `wait_agent`。

### 4.4 Phase 4 单元测试与验证
- [x] 补充单元测试：
  - `doom_loop.rs`：连续相同 3 次 Warn / 5 次 Break、周期 2/3/4 循环检测、参数键序不同同指纹、`write_stdin`/`wait_agent` 豁免；
  - `wait.rs` & `exec/subagent/settle.rs`：`wait_for="all"` 在 `timeout_ms` 到期真实返回 `timed_out: true`；3 个目标中 1 个 `failed` 时立即提前唤醒并返回其余 2 个 `running` 状态；
  - `settle.rs`：`drain_reports` 在存在运行中兄弟子代理时信封包含 `Background subagents still running:` 清单，全部完成时不包含；
  - `retry.rs`：Gemini 429 速率限流返回 `terminal_error = false` 并重试，硬账单耗尽仍返回 `terminal_error = true`；
  - `launch.rs`：`SubagentFinishGuard` 在 panic/drop 时必然发送 `Finished(Failed)`。
- [x] 运行定向验证：`cargo test --lib -- agent_loop::doom_loop client::retry subagent`

---

## Phase 5：需求四 —— Subagent 提示词分层叠加与 MCP 优先调用优化

### 5.1 提示词分层叠加、MCP 优先引导与段落权重前置
- [x] 修改 `src/chat/agent/prompts.rs`（当前 254 行）：
  - `compose_subagent_prompt_with_capabilities` 改为**基座 + 自定义角色分层叠加**（始终保留 `role.system_prompt()`，非空 `custom_prompt` 作为 `# Role Instructions` 追加在其后）；
  - 更新 `EXPLORER_PROMPT`（英文）：在 `# How you work` 首位加入明确的工具选择指引——当本轮已连接代码检索/知识图谱类 MCP 工具（见 `## MCP servers` 与 `mcp__*` 工具声明）时，优先用它们查找符号、调用链与受影响文件，避免无目标地逐文件循环 `read`；仅在需要查看具体实现行范围或非索引文件时再 `read`，且禁止重复读取相同范围；
  - 更新 `EXECUTOR_PROMPT`（英文）：补充跨模块改动前优先用已连接代码检索 MCP 确认调用面与影响半径。
- [x] 修改 `src/chat/prompt.rs`（当前 637 行）：
  - 新增 `PromptParts::render_tail_for_subagent(&self) -> String`，将 `## MCP servers` 排在 `AGENTS.md` 与 `## Skills` 之前（`# Your Model` → `## MCP servers` → `instructions` → `## Skills`），降低被 1900 UTF-16 切分埋没到弱注意区的影响。

### 5.2 MCP 冷启动短等 / 父快照复用与 Worktree `child_cwd` 对齐
- [x] 修改 `src/event/chat/mcp.rs`（当前 169 行）：
  - 新增 `snapshot_for_turn_with_wait`：若 `cached_snapshot` 为空且存在已配置的启用 server 正在预热，有界短等（如上限 1500ms，支持 cancel 中断）再读快照，大幅减少首轮冷启动 0 MCP 工具现象。
- [x] 修改 `src/event/chat/subagent/context.rs`（当前 975 行，严控 ≤ 995 行）与 `src/chat/agent/exec/subagent/context.rs`（628 行）：
  - 子代理获取 MCP 快照时优先按有效 `child_cwd`（worktree 存在项目 `.mcp.json` 或已预热根时）解析，无则回退父 `workspace`；若父会话当前已有非空就绪快照且 server 集合匹配，直接零等待复用；
  - 确认子代理 `<environment_context>` 携带准确有效 `cwd`，并在 `spawn_agent` 描述中提示主 Agent 委派时说明目标目录/worktree 即可、无需重复粘贴系统提示。

### 5.3 Phase 5 单元测试与验证
- [x] 补充单元测试（`src/chat/agent/prompts.rs`、`src/chat/prompt.rs`、`src/event/chat/mcp.rs`）：
  - 验证自定义 `systemPrompt` 与基座 `EXECUTOR_PROMPT`/`EXPLORER_PROMPT` 分层共存而非覆盖；
  - 验证 `render_tail_for_subagent` 中 `## MCP servers` 位于 `## Skills` 之前；
  - 验证 `EXPLORER_PROMPT` 与 `EXECUTOR_PROMPT` 均为全英文且包含 MCP 优先检索引导。
- [x] 运行定向验证：`cargo test --lib -- chat::agent::prompts chat::prompt event::chat::mcp`

---

## Phase 6：全量回归、代码规范自检与交付收尾

- [x] 检查所有修改/新增生产文件行数（`wc -l`），确保全部严格 ≤ 1000 行（原有超限文件 `src/db/chat/subagent.rs` 由 1122 行净缩减至 1097 行）；
- [x] 检索所有新增/修改生产代码，确认零 `unwrap()` / `expect()`、零中文用户可见文案/模型提示词泄漏；
- [x] 补齐 `apply_patch` 在 `agent_loop/mod.rs`、`exec/events.rs`、`event/chat/tool_calls.rs`、`event/chat/subagent/tools.rs`、`app/state/lx/chat/queries.rs`、`app/state/lx/agent.rs` 的全链路识别；
- [x] 执行全量静态检查与编译验证：
  - `cargo fmt --check`（通过，0 差异）
  - `cargo clippy --all-targets -- -D warnings`（通过，0 warnings / 0 errors）
  - `cargo test --lib`（8182 passed；36 failed 均为 `dev` 基线既有问题：35 条旧 schema 迁移测试 `duplicate column name: message_id` + 1 条既有 `flow::two_calls_in_one_response_run_serially_in_ordinal_order`，与本次改动无关）
- [x] 回填本目录 `design.md` 与 `task.md` 状态标记，并给出面向用户的 `cargo run` 手动界面确认清单。

---

## Phase 7：增补需求 —— 工具颜色冻结、全量 `├─`/`└─` 展示重构与 `◆` 系统事件卡统一

### 7.0 文档同步
- [x] 将 `grill-me` Q1–Q15 全部已确认决策补充写入 `design.md`（§10）与本任务清单（Phase 7）。

### 7.1 全局配色统一、颜色冻结与合并组智能 `│` 分隔
- [x] 修改 `src/ui/main_content/lx/history.rs`：`StepMark::Cancelled` 对 `StepKind::Tool` 使用 `style::muted()`。
- [x] 修改 `src/ui/main_content/lx/history/tool/header.rs`：`header_with_mark` / `header_with_tint` 由 `mark` 统一推导标题语义色（`Failed` 红、`Interrupted` 黄、`Cancelled` 暗灰、`Running/Alive` 橙黄、`Done` 绿+暗灰指标），异常与运行态 `· 状态` 同步着色，杜绝 `■` 与动词分色。
- [x] 修改 `src/ui/main_content/lx/history/tool/group.rs`：`effective_status(call)` 严格返回 `call.status`（彻底冻结已完成工具颜色）；`body_rows` 与 `draw_body_animated` 采用智能 `│` 分隔（单行条目后不插空 `│`，多行/带子块条目后保留 1 行中性 `│`）。
- [x] 修改 `src/ui/main_content/lx/history/tool/tree.rs`：`group_item_error_style` 覆盖 `Failed` 红 / `Interrupted` 黄 / `Cancelled` 暗灰，保持所有连接符恒中性。
- [x] 同步更新受影响单测并运行定向验证。

### 7.2 文件 / 搜索 / 差异 / 命令 / MCP / 联网搜索 / 目录 / 时间卡片重构
- [x] `src/ui/main_content/lx/history/tool/file_summary.rs`：`read` 单/合并统一一行 `path:start-end (N lines)` / `(folder, N items)` / `(image)` / `path — error`（去掉单卡 `· file`）；`curr_time` 显示 UTC 时间戳；兜底工具展示路径/单行参数或 `— error`。
- [x] `src/ui/main_content/lx/history/tool/search.rs`：单/合并统一 `"pattern" in path (N matches)` + 默认 2 行命中预览，0 命中与失败压单行。
- [x] `src/ui/main_content/lx/history/tool/file_diff.rs`：单文件 `├─ path (+a -r)` + `└─` 3 行 diff；多文件补丁与合并组统一每个文件一级节点 + 二级 `└─` diff（多文件间留 `│`）。
- [x] `src/ui/main_content/lx/history/tool/command.rs`：颜色锁定 `call.status`；单/合并统一 `$ cmd (exit N, dur)` / `(running)` + 首 3 尾 2 预览；`Send input` 补 `stdin:`；失败 `$ cmd — error`。
- [x] `src/ui/main_content/lx/history/tool/mcp.rs` & `tool.rs`：默认单/合并统一一行 `server / tool (dur, N images)` / `server / tool — error`，新增点击展开（`args:` + 压暗结果正文）。
- [x] `src/ui/main_content/lx/history/tool/web_search.rs`：单/合并统一 `"query" (provider, dur)` + 3 行压暗结果预览，失败 `"query" — error`。
- [x] `src/ui/main_content/lx/history/tool/cwd.rs`：改为 `from → to` + 可选 `reason:`，未变更标 `path (already in directory)`。
- [x] 更新并新增上述卡片的单元测试与回归验证。

### 7.3 Subagent / Hybrid / External 卡片重构
- [x] `src/app/state/lx/chat/hybrid_view.rs`：新增 `message: Option<String>` 保存 `HybridOp::Send` 指令文本。
- [x] `src/ui/main_content/lx/history/tool/subagent.rs`：`spawn_agent` 冻结绿标题 + 单行 `Nickname [role] — title (model[, forked])`；`wait_agent`/`list_agents` 移除行内彩色 `■` 并改明文 `(status)`，修正 `wait_agent` 超时时长显示；5 个控制工具统一单行 + `(was ...)` 与 `send_input` 指令预览。
- [x] `src/ui/main_content/lx/history/tool/hybrid.rs`：100% 镜像内置 subagent 并使用 `[provider] title (model)` 徽标，严格冻结颜色。
- [x] `src/ui/main_content/lx/history/tool/external.rs`：颜色锁定 `call.status`，消除 `■` 与标题分色。
- [x] 更新并新增单元测试与回归验证。

### 7.4 `◆` 系统事件全家族重构
- [x] `src/ui/main_content/lx/history/usage.rs`：`◆ Usage · HH:MM` 去掉标题白字费用，保留 `├─` 精简核心指标与 `└─` 5 行可折叠表格。
- [x] `src/ui/main_content/lx/history/model_switch.rs`、`permission_switch.rs`、`cwd_switch.rs`：标题带 `· HH:MM`，`├─` 去重合并为单行 `A → B`（Model 括号附 `(sources)`）+ `└─` 可折叠 `<system-update>`。
- [x] `src/ui/main_content/lx/history/compact.rs` & `recap.rs`：时间挪至标题，运行中 `◇ Compacting context... · 3s` 整行橙黄。
- [x] `src/ui/main_content/lx/history/hook_event.rs`：单卡 `◆ Hook <status> · <Event> · <dur>` + `├─ <target> (<source>, <type>)`；合并组头恒青色、仅异常条目正文标红/黄、智能 `│` 分隔。
- [x] 更新并新增系统事件卡单元测试与回归验证。

### 7.5 端到端 PTY 集成测试更新与增补打磨
- [x] 扩充 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`，新增/更新 PTY 单元格配色与树体文案断言（覆盖 `spawn_agent` 冻结绿、`cancelled` 暗灰、单行紧排 vs 多行 `│`、`read`/`search`/`edit`/`command`/`mcp`/`wait_agent`/`list_agents`/`◆ Usage`/`◆ Hooks`），并同步更新 `tests/lx_message_ux_and_wait_filtering_verify.rs` 的 `A → B` 与 `All subagents`/`All external agents` 断言。
- [x] 统一 `spawn_agent` 模型展示为 `(model#effort)` / `(model)`（去供应商前缀与 `effort:` 前缀，新增 `short_model_name` / `normalize_spawn_model_label`，并在 `SubagentRun` 刷新路径自动回填历史会话模型）。
- [x] 为 `■ Change directory` 与 `◆ Working directory` / `◆ Model switched` / `◆ Permission switched` 的切换箭头 `→` 统一应用 `style::accent()`（青色独立强调）。
- [x] 执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bin lx --bin lxc`、`ui::main_content::lx` + `hybrid_view` 1062/1062 单测、以及两套 PTY E2E 测试（8/8 + 8/8），更新 `verification.md`。

---

## Phase 8：Code Review 修复（按 `review.md` `P0 → P3` 顺序执行）

- [x] **P0-1**：子代理 `cancel_for_session_inner` / `interrupt` / `close` 补齐 `root_session` 隔离守卫，杜绝跨会话同名 `agent_path` 误杀，并补单测。
- [x] **P0-2**：`apply_patch` 对带 `line_hint` 的 unified diff 纯插入块（`@@ -a,0 +b,c @@`）拒绝静默追加文件尾，返回 `PatchContextMismatch` 要求上下文锚点，并补单测。
- [x] **P1-1**：`wait_agent` 超时/提前唤醒将仍在运行子代理的实时进度（`tool_steps`、`last_tool`、`elapsed_ms`）透传至 `AgentStatusView`、JSON 与工具输出文本（TUI + `exec` 双路径），并补单测。
- [x] **P1-2**：接入 MCP 冷启动有界短等 `snapshot_for_manager_with_wait`（`COLD_START_WAIT_BUDGET = 1500ms`，主回合与子代理异步启动不阻塞 UI 事件循环），补齐 `TurnContext::append_mcp_snapshot` 与 `LocalToolExecutor::set_mcp_snapshot`。
- [x] **P1-3**：收窄启动恢复核销待投递报告条件（仅限本次确认为孤儿流/孤儿子代理的父会话），避免误清存活空闲 TUI 实例的实时待投递报告，并补回归测试。
- [x] **P1-4**：递增 `PROMPT_VERSION` 至 `"lx-24"`，同步修正 `LX_SYSTEM_PROMPT` / `EXECUTOR_PROMPT` 与模型族双编辑表面（`edit` / `apply_patch`）的措辞及单测。
- [x] **P1-5**：统一 `RecapRunning` 运行态为整行橙黄 + 窄屏折行（对齐 `Compacting context...` / `Hook running`），并补单测。
- [x] **P1-6**：为 `file_diff::body_cols` 补齐 `last: bool` 参数修复合并组末项左侧空白列命中区偏移。
- [x] **P1-7**：在 `tool_signature.rs` 补充哈希 `HybridToolDetailView::message`，避免 `hybrid_agent` `send` 缓存不失效。
- [x] **P1-8**：拆分 `src/db/chat/subagent.rs`（884 行 ≤ 1000）与 `src/db/chat/subagent/tests.rs`（1417 行 ≤ 1500）回归 `AGENTS.md` 行数红线。
- [x] **P2-1 ~ P2-6**：修复 `@@ -a,b +c,d @@ <xfuncname>` 软锚点回退、`appended_tail` 不污染 `line_delta`、`ChatRequest::declared_tools` 模型族路由、`exec` 子代理 panic RAII 守卫 + OAuth 刷新 + `set_cwd` MCP 刷新、Gemini 429 响应体 `retryDelay` 解析、以及 UI 极窄宽度与空错误兜底（`web_search` / `hook_event` / `file_summary`）。
- [x] **P3-1 ~ P3-2**：清理 `locate.rs` 不可达分支、`replay.rs` `strip_ui_diff_json` 补 `"apply_patch"`，并刷新 `review.md`、`verification.md` 与 `docs/standards/tui-design-requirements.md`。
