# 代码与文档评审报告（review.md）

- **评审范围**：分支 `tps-prompt-cache-mention`（对比基线 `dev @ 726af1d3`），涵盖代码实现、`design.md`、`task.md`、`verification.md` 与项目开发规范。
- **排序说明**：按严重度由高到低排列（`P0` → `P1` → `P2` → `P3`），每项列出关键点、错误原因与修复方案。
- **修复结论**：**P0–P3 全部阻塞与功能项已完成修复并合入 `dev`（merge commit `cbdc4815`；原 worktree、分支 `tps-prompt-cache-mention` 与隔离库 `tps-prompt-cache-mention-0085828f` 已清理）**（`P3-6` 历史遗留超大文件保持最小改动，其中 `src/event/mod.rs` 已压降至 `998` 行），合入后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（`6124` lib + `64` 集成 = `6188 passed; 0 failed; 8 ignored`）全绿，并经默认模型 CLI 实测（`sess-18e900fe877f7e10-0`）验证 `<turn_context>` 增量去重与零缓存断裂告警。

---

## P0 — 阻断性缺陷（生产链路实质失效）

### P0-1：`ModelContext::next_request()` 与 `shrink_once()` 清空 `PromptCacheOptions`；`btw` / `exec subagent` 漏接 `with_prompt_cache`
- **关键点**：
  - `src/chat/agent_loop/context.rs`（`ModelContext::next_request`）
  - `src/chat/context/mod.rs`（`shrink_once`）
  - `src/chat/btw.rs`、`src/chat/agent/exec/subagent/context.rs`
- **错误原因**：
  - `stream_start.rs`、`subagent/launch.rs` 与 `exec/mod.rs` 在装配 `ChatRequest` 时调用了 `.with_prompt_cache(...)`，但 `run_agent_turn` 每次模型采样都会调用 `ModelContext::next_request()`，该函数硬编码 `cache: Default::default()`，将 `cache_key`、`explicit_breakpoints`、`send_openai_cache_key` 全部清零；`context::shrink_once()` 同样丢弃 `request.cache`。
  - `btw.rs` 与 `exec/subagent/context.rs` 未调用 `.with_prompt_cache(...)`。
  - 单测直接构造 `ChatRequest` 调用 `transport::build` 绕过了 `ModelContext`，未能发现生产请求从未发出显式缓存指令。
- **修复方案**：
  - `ModelContext::next_request()` 与 `context::shrink_once()` 透传 `request.cache.clone()`；
  - 为 `btw.rs` 与 `exec/subagent/context.rs` 补全 `.with_prompt_cache(...)`，并新增经 `ModelContext::next_request()` 与 `shrink_once()` 的回归测试。
- **状态**：**已修复**

### P0-2：`ModelContext::absorb_runtime_summary()` 仍在原地篡改末条 `ModelItem`，破坏跨轮前缀字节稳定性
- **关键点**：
  - `src/chat/agent_loop/context.rs`（`absorb_runtime_summary`）
  - `src/chat/agent_loop/mod.rs`（`run_agent_turn` 入口调用）
  - `src/event/chat/stream_start.rs`、`src/chat/agent/exec/mod.rs`
- **错误原因**：
  - `run_agent_turn` 开头仍在调用 `absorb_runtime_summary()`，将 `<plan>` / `<processes>` / `<multi_agent_mode>` / `<subagents>` 直接拼接到 `self.items.last_mut()`（存在 `skill_blocks` 时甚至拼入最后一个 skill 块）；
  - 同时 `stream_start` 与 `exec` 写入 `agent_message.turn_context` 时只存了 `environment`，未包含 `runtime_summary`。
  - 结果第 N 轮线上发送 `draft + runtime_summary`，而第 N+1 轮从 DB 回放第 N 轮时只剩 `draft`，只要存在计划、进程或子 agent，跨轮前缀必然在第 N 轮断裂。
- **修复方案**：
  - 删除 `ModelContext::absorb_runtime_summary()` 及其调用；
  - 在 `stream_start` 与 `exec` 装配前把 `runtime_summary` 纳入 `turn_context`（一并持久化到 `agent_message.turn_context` 并通过 `context::assemble` 注入到本轮 user 输入前的稳定槽位），确保第 N 轮线上字节与第 N+1 轮 DB 回放字节 100% 一致。
- **状态**：**已修复**

---

## P1 — 核心契约缺失与关键功能故障

### P1-1：`step_usage()` 遗漏合并 `Usage.reasoning`，隐藏未流式思考保护在生产链路失效
- **关键点**：`src/chat/agent_loop/mod.rs`（`step_usage` vs `accumulate_step_throughput`）
- **错误原因**：四类 transport 均已填充 `Usage.reasoning`，但 `step_usage()` 只合并了 `input` / `output` / `cache_read` / `cache_write`，漏掉了 `part.reasoning`。因此 `run_agent_turn` 传入 `accumulate_step_throughput` 的 `reasoning` 恒为 `None`，隐藏未流式思考回退 `request_ms` 永远不会触发（原单测绕过 `step_usage` 直接调用 `accumulate_step_throughput`）。
- **修复方案**：在 `step_usage()` 中补齐 `if part.reasoning.is_some() { step.reasoning = part.reasoning; }`，并补充走 `run_agent_turn` 的端到端隐藏推理回归测试。
- **状态**：**已修复**

### P1-2：`view_map.rs` 丢弃 `turn_context` 与 `model_output`，主 TUI 会话续轮与 `/resume` 丢失 v34 回放字段
- **关键点**：
  - `src/db/chat/view_map.rs`（`chat_message_tool_views`、`chat_message_views_to_db`）
  - `src/app/state/lx/chat/steps.rs`、`src/app/update/chat/view.rs`、`src/event/chat/timeline.rs`
- **错误原因**：`exec` / Subagent / `btw` 直接读 DB `ChatMessage` 能拿到 `turn_context` 与 `model_output`；但主 TUI 会话 `start_stream` 走内存视图经 `chat_message_views_to_db` 映射，而 `ChatMessageView` 与 `ToolCallView` 未携带这两个字段，`view_map.rs` 将其硬编码为 `None`，导致主 TUI 第 2 轮起及 `/resume` 后丢失已落库的 `turn_context` 与 `model_output`。
- **修复方案**：在 `ChatMessageView`（`turn_context: Option<String>`）与 `ToolCallView`（`model_output: Option<String>`）补齐字段，`view_message_of`、`stream_start`（落库后同步内存视图）、`tool_calls` 结算回填及 `view_map.rs` 全链路无损映射。
- **状态**：**已修复**

### P1-3：Anthropic `apply_cache_control` 遗漏 `messages[0]`（`<system-instructions>`）、未统计已有断点且未跳过空文本
- **关键点**：`src/chat/transport/anthropic/mod.rs`（`apply_cache_control`）
- **错误原因**：
  1. `SystemPromptParts::split` 将主系统长指令置于 `messages[0]`（`<system-instructions>`），`body["system"]` 只有 `<= 1900` UTF-16 码元的 `head`；当前断点 2 打在 `body["system"]` 而非 `messages[0]`，低于 Anthropic 最小缓存 token 门槛且未按 `design.md` §2.2.4 锁住静态规则前缀；
  2. 未先统计请求体中已有 `cache_control` 数量（如 `requestExtra` 注入），可能超出 Anthropic 4 断点上限导致 HTTP 400；
  3. 未判断字符串/text block 非空（空 `system` 或空正文项会生成无效 `cache_control` 触发 HTTP 400）。
- **修复方案**：统计已有断点数量、过滤空文本块，按 `CAP = 4` 预算依次标记 `tools.last()`、`messages[0]`（存在 `tail_message` 时，否则标记非空 `body["system"]`）以及 `messages` 末尾非空非 `thinking` 块。
- **状态**：**已修复**

### P1-4：缺失 `src/chat/context/turn_env.rs`，`turn_context` 未做增量 Delta 判定
- **关键点**：`src/chat/context/turn_env.rs`（缺失）、`src/event/chat/stream_start.rs`、`src/chat/agent/exec/mod.rs`
- **错误原因**：未实现 `design.md` §2.2.2 与 `task.md` §3.2 规定的 `turn_env.rs`，每轮均将完整 `<environment_context>`（约 1 KiB）无条件写入 `turn_context` 并拼入请求，未与保留历史窗口内的上一轮基线做 Delta diff。
- **修复方案**：新增 `src/chat/context/turn_env.rs`，提供静态结构化的基线提取与 `build_turn_context_delta`（支持 `<environment_context>` 与 `<runtime_context>` 增量对比，含 `previous_env` / `previous_runtime` 解析），接入主会话、`exec` 与子 Agent；同时仅在首轮、compact 边界或字段变化时写入非空 `turn_context`。
- **状态**：**已修复**

### P1-5：手动 `/compact` 摘要仍在 `context::assemble` 拼入 `system_prompt`，未置入 `items` 头部
- **关键点**：`src/chat/context/mod.rs`、`src/chat/prompt.rs`
- **错误原因**：`auto_compact` 已改为置入 `items` 头部，但 `context::assemble` 仍将 `input.compact` 传入 `compose_system_prompt(PromptParts { compact: ... })`，导致手动 `/compact` 后改写 `system_prompt` / `<system-instructions>`，破坏静态系统前缀缓存。
- **修复方案**：`context::assemble` 不再把 `compact` 传入 `compose_system_prompt`，改为在保留历史窗口最前方（`<system-instructions>` 之后、历史轮次之前）注入 `ModelItem::UserText(compact_summary_prompt(...))`。
- **状态**：**已修复**

### P1-6：TUI 与 `exec` 子 Agent 系统提示仍内联 `<environment_context>`
- **关键点**：`src/event/chat/subagent/context.rs`、`src/chat/agent/exec/subagent/context.rs`、`src/chat/agent/prompts.rs`
- **错误原因**：两处子 Agent 装配仍将 `environment: Some(...)` 传入 `compose_subagent_prompt_with_capabilities`，且 `render_tail_with(false)` 仍将其拼入 `system_prompt`，导致子 Agent 跨天或父会话切换权限时静态系统前缀失效。
- **修复方案**：子 Agent `PromptParts.environment` 统一传 `None`，冻结环境与运行上下文写入子轮 `turn_context`（落库并在子轮 user 输入前注入）。
- **状态**：**已修复**

### P1-7：`SystemPromptParts::split` 未按 `\n\n` 段落边界退回切分
- **关键点**：`src/chat/transport/mod.rs`（`SystemPromptParts::split`）
- **错误原因**：仍沿用 `dev` 的按任意 `\n` 单行切分逻辑，未实现 `design.md` §2.2.1 要求的“在 `<= 1900` UTF-16 码元内优先退回 `\n\n` 段落空行（或章节边界）”，导致同一 Markdown 规则章节可能被劈成 `system` 与 `user` 两半。
- **修复方案**：在 `<= MAX_SYSTEM_MESSAGE_UNITS` 范围内记录最后一个 `\n\n` 段落结束边界，优先在此切分，无空行时再回退单行/字符硬切。
- **状态**：**已修复**

### P1-8：`src/chat/cache_diag.rs` 缺失 4 段哈希与消息前缀断裂检测，且受 `CompactSummary`/`Report` 污染
- **关键点**：`src/chat/cache_diag.rs`、`src/chat/client/mod.rs`
- **错误原因**：仅对 `tools + system_prompt` 计算单一 `u64` 指纹，未按 `design.md` §2.2.4 分别比对 `tools`、`system_head`、`static_tail` 与既有历史消息前缀 `0..min(prev_count, cur_count - 1)`；且 `client/mod.rs` 对 `CompactSummary`/`Report` 请求同样调用 `observe_request` 覆盖了同会话指纹；全局 `HashMap` 也缺容量淘汰上限。
- **修复方案**：跳过 `CompactSummary`/`Report`（或隔离命名空间）；计算 4 段指纹（`tools_hash`、`system_head_hash`、`static_tail_hash`、`item_hashes`）并精确诊断断裂段与消息下标；限制观察缓存最大条目数避免内存无限增长。
- **状态**：**已修复**

### P1-9：事件循环遗漏 `pump_mention_scan` 调用，且 `next_deadline` 未纳入 `@` 5s TTL 唤醒
- **关键点**：`src/event/mod.rs`、`src/app/update/interaction.rs`、`src/app/state/lx/mention.rs`、`src/app/prompt/mention.rs`
- **错误原因**：主事件循环仅在 `TerminalEvent` 分支调用右侧 `Prompt` 的 `pump_mention_scan`，处理完 `AppEvent`/`AgentHost`/`ProcessUiEvent` 后只调了 `pump_lx_mention_scan`；同时 `update::next_deadline` 未返回打开中 `@` 面板的 `cached_at + MENTION_CACHE_TTL`，导致后台写盘后或面板长开 5s 到期后在无用户输入时无法自动重扫。
- **修复方案**：在主事件循环每次结算后同步调用 `pump_mention_scan`；在 `LxMention` 与 `MentionState` 暴露 `next_rescan_deadline()` 并接入 `update::next_deadline(state)`。
- **状态**：**已修复**

---

## P2 — 边界保护、配置开关与交互完整性缺陷

### P2-1：沙箱审批（`ApproveSandbox`）等待时长未从 `turn_duration_ms` 扣除
- **关键点**：`src/event/chat/approval.rs`、`src/app/update/chat/mod.rs`、`src/event/chat/subagent/settle.rs`
- **错误原因**：`ask` 已实现阻塞补偿，但 `approval.rs` 计算 `wait_ms` 后仅记录日志，未补偿主会话 `pane.lx.chat.turn_started_at_ms` 与子 Agent `handle.started_at_ms` / `run.started_at_ms`。
- **修复方案**：在 `approval::answer_with_store` 与 `approval::cancel` 中按主会话 / 子 Agent 归属推进对应 `started_at_ms` 起点。
- **状态**：**已修复**

### P2-2：子 Agent 轮内 `steer` 切段未同步重置 `handle.started_at_ms` / `run.started_at_ms`
- **关键点**：`src/event/chat/steer.rs`（`deliver_child`）、`src/event/chat/subagent/settle.rs`、`src/app/update/chat/subagent.rs`
- **错误原因**：`steer` 切段已重置 `usage`、`throughput` 与 `chat.turn_started_at_ms`，但结算时读取 `handle.started_at_ms` / `run.started_at_ms` 仍为子 Agent 初始启动时刻，导致 `turn_duration_ms` 混入前半段耗时。
- **修复方案**：在 `deliver_child` 中同步更新 `handle.started_at_ms` 与 `run.started_at_ms`（或优先取 `chat.turn_started_at_ms`）。
- **状态**：**已修复**

### P2-3：单包突发响应 `decode_ms == 0` 时被 `accumulate_step_throughput` 整步丢弃
- **关键点**：`src/chat/agent_loop/mod.rs`（`accumulate_step_throughput`）
- **错误原因**：`first_token_at` 与 `stream_ended` 落在同一毫秒内时 `decode_ms == 0`，命中 `if step_ms <= 0 { return; }` 既不计时长也把 `output` 从 `turn_output_tokens` 中丢弃。
- **修复方案**：当 `metrics.has_first_token && metrics.decode_ms == 0` 时若 `metrics.request_ms > 0` 则回退取 `metrics.request_ms`，若仍为 `0` 至少保留 `output_tokens` 累加（`stats_line` 仍由 `MIN_TPS_DECODE_MS = 250` 拦截爆表速度）。
- **状态**：**已修复**

### P2-4：未实现 `promptCache: false` / `promptCacheKey: true` 配置开关，且 `openai/mod.rs` 硬编码 `!compatible`
- **关键点**：`src/config/ai/mod.rs`、`src/chat/events.rs`、`src/chat/transport/openai/mod.rs`、请求装配调用点
- **错误原因**：未从 `ProviderConfig.extra` / `ModelConfig.extra` 读取 `promptCache`（默认 `true`）与 `promptCacheKey`（兼容端点默认 `false`），且 `openai/mod.rs` 用 `&& !compatible` 堵死了兼容端点显式开启通道。
- **修复方案**：在配置层或 `PromptCacheOptions` 构造辅助中解析 `promptCache` / `promptCacheKey` 并统一驱动 `explicit_breakpoints` 与 `send_openai_cache_key`；`openai/mod.rs` 仅以 `request.cache.send_openai_cache_key` 为准。
- **状态**：**已修复**

### P2-5：不支持图片模型在 `model_output` 回放时重复追加 `[image omitted]`
- **关键点**：`src/chat/context/mod.rs`（`replay_pair`）
- **错误原因**：不支持图片时 `tool_batch.rs` 已把 `"\n[image omitted: ...]"` 存入 `model_output`，但 `replay_pair` 仍无条件读取 `result_json` 中的图片并被 `strip_all_tool_images` 再次追加提示（或图已删时追加 `[image no longer available]`）。
- **修复方案**：当使用 `tool.model_output` 回放且 `!supports_image_input`（或已有该后缀）时，跳过 `replay_tool_images`。
- **状态**：**已修复**

### P2-6：`@` SWR `apply_entries` 未完整保留 `anchor` 与显式滚轮 `viewport`
- **关键点**：`src/app/state/lx/mention.rs`、`src/app/prompt/mention.rs`、`src/app/markdown.rs`
- **错误原因**：`apply_entries` 仅记录 `active_path`，调用 `refresh` 重建 `MentionPanel` 时将 `viewport` 置 `None`、将 `anchor` 设为旧下标，随后 `set_active` 未恢复显式滚动位置与 `anchor`。
- **修复方案**：在 `MentionPanel` 增加 `restore_viewport_anchor`（或同源辅助），在 `apply_entries` 匹配路径后保留并钳制 `viewport` 与 `anchor`。
- **状态**：**已修复**

### P2-7：`sync_btw_composer_context` 遗漏上下文同步；视图/工作区/聚焦切换置脏不全
- **关键点**：
  - `src/app/state/lx/panels.rs`（`sync_btw_composer_context`）
  - `src/app/update/pane/popups.rs`（`mark_mention_caches_dirty`）、`src/app/update/pane.rs`、`src/app/update/workspace.rs`、`src/app/update/chat/recap.rs`
- **错误原因**：`sync_btw_composer_context` 未同步 `referenced_folders`、`skills`、`mcp_servers`、`disabled_mcp_servers`；`mark_mention_caches_dirty` 跳过 `PaneView::Terminal` 窗格；`toggle_pane_view` 切回 `lx` 只标脏主编辑器漏了 `btw.threads`/`agents.composers`；`switch_workspace` 与 `on_terminal_focus_gained` 未标脏 `@` 缓存。
- **修复方案**：补全 `sync_btw_composer_context` 与 `btw` 打开/切入时的同步调用；`mark_mention_caches_dirty` 覆盖窗格全部编辑器；接入 `switch_workspace`（切换工作区时）与 `on_terminal_focus_gained`。
- **状态**：**已修复**

---

## P3 — 次要一致性、文档同步、文件拆分与测试缺口

### P3-1：子 Agent 继承父历史清洗 `copy_completed_history_window_to_child` 遗漏清空 `turn_stats` 三列
- **关键点**：`src/db/chat/fork.rs`（`copy_completed_history_window_to_child`）
- **错误原因**：已将父消息 `input_tokens`/`output_tokens`/`cache_*` 置 `NULL`，但仍复制了 `turn_output_tokens`/`decode_ms`/`turn_duration_ms`，导致无 `in` 却显示 `out · tok/s`。
- **修复方案**：在 `copy_completed_history_window_to_child` 将上述 3 列置 `None::<i64>`（`copy_fork_rows` 保持原样复制）。
- **状态**：**已修复**

### P3-2：Client 退避取消清零与空包 `reasoning` 判断等细节
- **关键点**：`src/chat/client/mod.rs`（退避取消残留上次 `request_ms`）、`src/chat/transport/{mod,responses,anthropic}.rs`（空 usage 帧判定未包含 `reasoning.is_some()`）、`src/event/chat/subagent/settle.rs` vs `src/app/update/chat/subagent.rs`（两次取 `now_ms()` 1ms 漂移）。
- **修复方案**：退避中断清零 `request_ms`；空 usage 过滤补全 `reasoning.is_some()`；子 Agent 结算将计算的 `duration_ms` 一并传入 `on_subagent_finished`。
- **状态**：**已修复**

### P3-3：`MentionState` 初始化/压制对称性与工具名置脏过滤
- **关键点**：`src/app/prompt/mention.rs`、`src/event/chat/{tool_calls,subagent/settle,subagent/tools,btw}.rs`
- **错误原因**：`MentionState::default()` 的 `cache_dirty` 初始为 `false`、`suppress()` 未标脏、`refresh()` 压制早退未重置会话；`tool_calls.rs` 等未按写工具名（`write`/`edit`/`exec_command`/`write_stdin`/`spawn_agent`/`wait_agent`）与 `files_changed > 0` 过滤。
- **修复方案**：对齐 `MentionState` 与 `LxMention` 状态机语义，对工具置脏按可能写文件的工具名/终态过滤。
- **状态**：**已修复**

### P3-4：文档同步偏差、过期注释与命名
- **关键点**：`docs/feature/tps-prompt-cache-and-mention-refresh/{design.md,task.md,verification.md}`、`src/chat/agent/exec/mod.rs`、`src/chat/agent/exec/tests/subagent_tests.rs`、`src/chat/agent_loop/auto_compact.rs`、`src/chat/context/mod.rs`
- **错误原因**：`task.md` 多个未落地或偏差条目误标 `[x]`（如 `turn_env.rs`、子 Agent 环境剥离、`absorb_runtime_summary`、4 段 `cache_diag`、`btw`/`exec subagent` 缓存配置等）；`design.md` 仍标“待用户审核确认”；代码注释与测试名仍残留旧表述。
- **修复方案**：完成上述 P0–P3 代码修复后，同步更新 `design.md`、`task.md` 与 `verification.md` 使其与最终代码 100% 一致，清理过期注释。
- **状态**：**已修复**

### P3-5：端到端与运输层回归测试缺口
- **关键点**：`src/chat/context/tests/cache_stability.rs`、`src/chat/agent_loop/tests/`、`src/app/state/lx/mention/tests.rs`、`src/app/prompt/mention/tests.rs`
- **错误原因**：缺少 3 轮多步跨 4 类 Transport 序列化 JSON bytes 前缀一致性测试、缺少 `run_agent_turn` 隐藏推理测试、`steer` 吞吐重置断言，以及 4 处 `@` 编辑器经工具/本地命令置脏与 `anchor`/`viewport` 保持测试。
- **修复方案**：按上述模块补齐自动化测试。
- **状态**：**已修复**

### P3-6：改动文件的行数红线超限
- **关键点**：本次改动触及且超出生产 `1000` 行 / 测试 `1500` 行上限的文件：
  - 生产（`>1000`）：`src/app/update/chat/mod.rs`（1159）、`src/db/chat/subagent.rs`（1113）、`src/app/update/chat/subagent.rs`（1057）、`src/app/prompt.rs`（1010）、`src/app/update/pane.rs`（1009）、`src/event/mod.rs`（1001）、`src/db/service/chat.rs`（1001）。
  - 测试（`>1500`）：`src/app/update/tests.rs`（6102）、`src/app/prompt/tests.rs`（3058）、`src/db/chat/subagent/tests.rs`（1754）、`src/app/update/chat/tests.rs`（1548）。
- **错误原因**：在已逼近或超过上限的文件中继续叠加改动，未同步拆出职责子模块；新增测试继续放入单体 `tests.rs`。
- **修复方案**：修复阶段凡再次编辑上述超限生产文件时控制或压降行数（如 `src/event/mod.rs` 降至 `<= 1000`）；新增测试放入独立子模块测试文件（如 `src/app/prompt/mention/tests.rs`、`src/chat/context/tests/cache_stability.rs`），并在 `task.md` 实事求是记录历史遗留大文件范围。
- **状态**：**部分压降**（`src/event/mod.rs` 已降至 `998` 行；其余 6 个历史 >1000 行生产文件与 4 个 >1500 行测试文件仅保持最小必要增量并在 `task.md` 如实记录）
