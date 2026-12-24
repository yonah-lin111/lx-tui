# `lx-agent-token-efficiency-and-autocd-fix` 代码评审报告（Review）

> 评审范围：`2fbb960bf01e6f8e33077360b78bddec2d41fc74..4d88711b`（共 12 个提交、71 个文件，+3122/-120 行）
> 评审方式：3 路并行 `explore` 只读子代理全量交叉核验（`auto-cd` / Plan 缓存 / Subagent；MCP 延迟加载代理；三层上下文治理 / DB v57 / 文档一致性）
> 状态：**全部 P0（1 项）、P1（10 项）、P2（9 项）与 P3（5 项）问题均已修复、补充外部回归测试并合并至 `dev`**

---

## 严重度总览

| 级别 | 数量 | 核心主题 |
|---|---:|---|
| **P0** | 1 | `exec_command` 原始大输出被三重落盘覆写销毁 |
| **P1** | 10 | 子代理持久化漏接、Plan 冷启动缓存击穿、`defer_threshold` 死配置、`mcp_call` Hook 绕过、并行只读校验缺口、`mcp_search` 模式泄露、落盘清理死代码、`write_stdin` 缺预截断落盘、Micro-Compact 落盘路径标记不匹配、跨轮 Idle TTL 永不触发 |
| **P2** | 9 | MCP 快照排序/并集缓存风险、`always_load` 误触发重启、`auto_compact` 封顶与防抖口径、缺失图片回放字节漂移、落盘路径碰撞、`mcp_search` CJK 检索、`exec --json`/TUI `mcp_call` 身份、Plan 文案矛盾、`PositionConflict` 降级测试缺失 |
| **P3** | 5 | `cache_diag` 误报、Explorer 总结步 Micro-Compact 与估算、`mcp_search` 大小写/空提示、日志与死分支、文档漂移与测试缺口 |

---

## P0（数据破坏 / 核心不变量失效）

### P0-1：`exec_command` 大输出三重落盘并覆盖销毁原始完整输出
- **关键点**：`src/chat/agent_loop/executor.rs:445-476`、`src/chat/agent_loop/tool_batch.rs:288-314`、`src/chat/process/mod.rs`
- **错误原因**：
  1. `execute_process` 先把未截断原始输出（如 100 KiB）写入 `~/.lx-t(-dev)/tool-outputs/<session>/<call_id>.txt`，再经 `rtk` 与 `enforce_output_bounds()` 截断为 25–50 KiB 并追加提示；
  2. 随后 `tool_batch.rs:289-302` 见截断后的 `proc_res.output.len() > 20 KiB`，再次调用 `spill_raw_output` 用**同一路径覆写**掉 100 KiB 原始文件；
  3. 紧接着 `tool_batch.rs:303-308` 又调用 `spill_if_oversized` **第三次覆写**同一 `<call_id>.txt`，最终落盘内容变成已被截断的副本，且预览文本出现两段互相矛盾的 `saved to:` 提示；
  4. 当输出在 `20..50 KiB` 且未被截断时，非 `tool_batch` 调用方还会留下孤儿文件。
- **修复方案**：在 `ProcessResult` 新增 `#[serde(skip)] pub spilled_raw_path: Option<PathBuf>` 与 `spilled_raw_bytes: Option<usize>`；`execute_process` 仅在 `raw_output_len > 20 KiB` 且真正发生截断（`result.truncated`）时落盘原始全文并记录路径；`tool_batch.rs` 若检测到 `spilled_raw_path.is_some()`，绝不覆写该文件，当格式化后 `content` 仍 >20 KiB 时直接基于已有路径生成头尾预览，彻底单一写入、零覆写、零孤儿文件。

---

## P1（严重功能缺陷 / 安全与生命周期边界漏洞）

### P1-1：`ExecSubagentHost` 未实现 `mark_tools_context_cleared`，无头子代理 Micro-Compact 与 DB/回放失步
- **关键点**：`src/chat/agent/exec/subagent/mod.rs:128-159`、`src/chat/agent/exec/subagent/turn.rs`
- **错误原因**：`ExecSubagentHost` 未覆写 `AgentHost::mark_tools_context_cleared`，静默继承默认 `Ok(())`。无头/daemon 子代理触发 Micro-Compact 后内存替换为占位符，但 DB `context_cleared_at_ms` 仍为 `NULL`，`send_input` / `resume` 续轮时 DB 回放会复活全部旧工具正文，击穿 Prompt Cache 并使上下文反弹。
- **修复方案**：新增 `ExecSubagentEvent::MarkToolsContextCleared`，覆写 `ExecSubagentHost::mark_tools_context_cleared` 并在 `ExecSubagentPool` 中持久化到 DB。

### P1-2：`ModelContext::replace_mcp_snapshot` 在主会话 Plan 模式下仍裁剪 MCP 工具，击穿 Build↔Plan 缓存
- **关键点**：`src/chat/agent_loop/context.rs:449-451`、`474-482`、`506-514`
- **错误原因**：`stream_start.rs` 与 `exec/mod.rs` 已取消主会话 Plan 模式工具列表裁剪，但 `replace_mcp_snapshot` 仍设 `let read_only_only = is_main_plan || is_btw || is_explorer;`。Plan 模式冷启动合并 MCP 快照时会输出裁剪版 `tools`（甚至漏注册 `mcp_search`/`mcp_call`），下一轮或切回 Build 立即触发 `tools_changed=true`。
- **修复方案**：改为 `let read_only_only = is_btw || is_explorer;`，主会话 Plan 模式统一由 `admission` 运行期硬拦截。

### P1-3：`defer_threshold` 配置未接入生产链路（死配置）
- **关键点**：`src/config/mcp.rs:42`、`src/mcp/manager/snapshot.rs:14,54-58`、`src/mcp/manager.rs:475-538`
- **错误原因**：`with_defer_threshold` 仅在 `#[cfg(test)]` 定义，生产代码从未从 `mcp.json` 读取 `defer_threshold` 写入 `McpToolSnapshot`，用户配置 `"defer_threshold": 0` 等全部无效。
- **修复方案**：在 `config::mcp` 解析生效 `defer_threshold`（项目级覆盖用户级，缺省回退 `DEFAULT_MCP_DEFER_THRESHOLD = 8`），并在 `McpManager` 刷新快照时透传写入 `McpToolSnapshot.defer_threshold`。

### P1-4：`mcp_call` 绕过真实 MCP 工具名的 `PreToolUse` / `PostToolUse` Hook matcher，且改写后未重判并发
- **关键点**：`src/chat/agent_loop/mod.rs:1052-1068`、`src/chat/agent_loop/tool_batch.rs:84-100`、`src/chat/hooks/matcher.rs:179-195`
- **错误原因**：`PreToolUse`/`PostToolUse` 仅以 `call.name == "mcp_call"` 与外层参数匹配，任何针对 `mcp__<server>__<tool>` 的 Hook 规则在延迟模式下全部被静默绕过；且若 `PreToolUse` 改写了 `mcp_call` 目标工具，已分批的并发批次不会重新评估安全性。
- **修复方案**：在 `tool_matcher_candidates` / Hook 触发点为 `mcp_call` 同步解析目标 `mcp__<server>__<tool>` 加入候选匹配名（并支持解包后的目标参数匹配）；若 `PreToolUse` 修改了 `mcp_call` 输入，重新校验 `admission`；在 `PreToolUse` 可能生效（`hooks_enabled`）时，仅当并发批内 `mcp_call` 未被改写目标才并发，改写则拒绝或安全退化。

### P1-5：`can_parallel_call` 仅信任上游 `read_only_hint`，未复用 `is_mcp_tool_read_only` 安全策略
- **关键点**：`src/chat/agent_loop/mod.rs:584-616`、`src/chat/tools/mcp_policy.rs:76-98`
- **错误原因**：`can_parallel_call` 仅检查 `entry.read_only_hint`，未检查 `!entry.destructive_hint`、`DENIED_READ_ONLY_TOOLS`、`has_denied_token` 与 `is_read_only_mcp_arguments`。上游误标 `readOnlyHint: true` 的高危写/执行工具会被并发执行。
- **修复方案**：复用 `crate::chat::tools::is_mcp_tool_read_only(entry)` 与 `is_read_only_mcp_arguments(&entry.qualified, target_args)`。

### P1-6：`execute_mcp_search` 硬编码 `read_only_only = false`，在 Plan / Explorer / BTW 模式泄露禁止调用的工具
- **关键点**：`src/chat/agent_loop/executor.rs:691-692`、`src/mcp/search.rs:36-63`
- **错误原因**：`search_mcp_tools` 的 `read_only_only` 参数在生产代码恒传 `false`，导致 Plan / Explorer / BTW 模式中 `mcp_search` 返回不可执行的写/破坏性工具 schema，诱导模型发起必被 `admission` 拒绝的调用。
- **修复方案**：将当前轮模式与 `PlanModeConfig` 透传给 `execute_mcp_search`：Explorer/BTW 传只读过滤，Plan 主轮按 `is_mcp_tool_allowed_in_plan` 过滤候选集。

### P1-7：落盘清理函数为死代码，未接入删会话与启动清理
- **关键点**：`src/platform/tool_output.rs:49-63`、`src/db/chat/mod.rs:705-729`、TUI/daemon 启动入口
- **错误原因**：`remove_session_tool_outputs` 与 `cleanup_stale_tool_outputs` 全仓 0 调用点，导致 `~/.lx-t(-dev)/tool-outputs/` 无限增长。
- **修复方案**：在 `delete_chat_session` 紧邻 `remove_session_images(&child)` 补调 `remove_session_tool_outputs(&child)`；在程序启动日志/临时目录初始化路径异步调用 `cleanup_stale_tool_outputs(DEFAULT_TOOL_OUTPUT_RETENTION)`。

### P1-8：`write_stdin` 缺失截断前原始输出落盘
- **关键点**：`src/chat/agent_loop/executor.rs:482-499`、`src/chat/process/manager/mod.rs:344,371`
- **错误原因**：`ProcessManager::interact` 内部先调用了 `enforce_output_bounds()`，导致 `write_stdin` 返回超长增量输出时中间行在到达落盘前已被丢弃。
- **修复方案**：让 `ProcessManager::interact` 返回未截断原始输出（由 `execute_process` 统一在 `enforce_output_bounds()` 之前执行 `spill_raw_output`），与 `exec_command` 保持一致。

### P1-9：`micro_compact::extract_spilled_path` 标记不匹配，丢失进程落盘路径
- **关键点**：`src/chat/agent_loop/micro_compact.rs:68-77`、`src/chat/agent_loop/executor.rs:473`、`src/chat/tools/spill.rs`
- **错误原因**：`extract_spilled_path` 仅查找 `"Full output saved to: "`，而 `executor.rs` 写入的是 `"Full untruncated command output (...) saved to: "`，Micro-Compact 清理该结果时会丢弃可回查路径。
- **修复方案**：在 `spill.rs` 导出统一的标记与解析函数 `extract_spilled_path`（同时兼容两种格式，并统一进程落盘提示文案）。

### P1-10：跨用户轮次 Idle TTL Micro-Compact 永不触发，且 `prompt_cache_ttl_1h` 与 `TransportKind` 硬编码
- **关键点**：`src/chat/agent_loop/mod.rs:666,686-696`、`src/chat/agent_loop/context.rs:306-308`
- **错误原因**：`last_response_at` 为单轮局部状态，新用户轮次重置为 `None`，导致用户离开数十分钟后回来的核心缓存过期场景永远不触发 Idle TTL Micro-Compact；且 `prompt_cache_ttl_1h` 硬编码 `false`、未按 `TransportKind` 判定。
- **修复方案**：在 `ModelContext` 记录跨轮 `previous_turn_finished_at_ms: Option<i64>`（从历史最后一条消息/轮次时间戳注入），轮首即可计算跨轮 `idle_elapsed_ms`；根据 `provider` 配置中的 `TransportKind` 与实际 cache TTL 选项计算 `idle_cache_ttl_ms`。

---

## P2（边界 Bug / 缓存与观测一致性缺陷）

### P2-1：`merge_monotonic` 与 `refresh_cached_snapshot` 排序键不一致，且 `always_load_servers` 只增不减
- **关键点**：`src/mcp/manager/snapshot.rs:190-193`、`src/mcp/manager.rs:531-535`
- **错误原因**：`merge_monotonic` 按 `qualified` 排序，而 `refresh_cached_snapshot` 按 `(server, raw_name)` 排序，前缀重叠 server（如 `a` 与 `a-b`）会翻转顺序击穿缓存；且 `always_load_servers.extend` 不会移除已取消 `always_load` 的 server。
- **修复方案**：两处统一按 `(server, raw_name, qualified)` 排序；`merge_monotonic` 对 `incoming.servers` 中的 server 先清除旧 `always_load_servers` 再按新值写入。

### P2-2：修改 `always_load` 会不必要地重启 MCP server 进程
- **关键点**：`src/mcp/manager.rs:652-663`
- **错误原因**：`fingerprint()` 直接序列化包含 `always_load` 的 `McpServerConfig`，切换纯展示开关会杀掉并重启 stdio 子进程。
- **修复方案**：计算连接指纹时排除 `always_load` 字段，仅在快照生成阶段读取最新 `always_load`。

### P2-3：`auto_compact` 子代理降级预算未封顶、防抖口径混用与锚点重置过乐观
- **关键点**：`src/chat/agent_loop/auto_compact.rs:328-338, 367, 459-476`、`src/chat/agent_loop/micro_compact.rs:244`
- **错误原因**：① L367 子代理降级裁剪用 `window * 90%` 未封顶 `DEFAULT_AUTO_COMPACT_CAP_TOKENS`；② 防抖比较拿压缩后 `estimated_tokens()` 对比压缩前 `predicted`（`measured_anchor + tail`），两套口径混用；③ `micro_compact` 清理后直接清零 `measured_anchor`，对高密度 token 可能低估剩余体积；④ `auto_compact_thrashing` 熔断时顺带跳过了 `maybe_micro_compact`。
- **修复方案**：L367 复用 `auto_compact_trigger_limit`；防抖前后统一用 `estimated_tokens()` 口径；`micro_compact` 清理后从锚点扣除估算回收量而非直接清零；熔断态仍允许执行零成本 `maybe_micro_compact`。

### P2-4：`replay.rs` 与内存 `micro_compact` 在缺失图片场景下占位符字节不一致
- **关键点**：`src/chat/context/replay.rs:544-584`、`src/chat/agent_loop/micro_compact.rs:146-147`
- **错误原因**：缺失图片在回放时会追加 `"\n[image no longer available]"`（+27B），内存 `micro_compact` 统计了该后缀长度，而次轮 `replay.rs` 在检查缺失图片前提前返回占位符，导致长度差 `27 * missing` 字节。
- **修复方案**：在 `micro_compact` 计算 `original_bytes` 前剔除尾部重复的 `"\n[image no longer available]"` 标记，与 `replay.rs` 使用的 `truncated_orig.len()` 字节级对齐。

### P2-5：`sanitize_path_component` 截断与字符替换无哈希后缀，存在碰撞风险
- **关键点**：`src/platform/tool_output.rs:97-108`
- **错误原因**：非 `[A-Za-z0-9-_]` 统一替换 `_` 并截断 96 字符，不同 `session_id` / `call_id` 可能映射到同一目录或文件。
- **修复方案**：当发生字符替换或长度超过 96 时，截断前缀并在末尾追加 8 位确定性 FNV-1a hex 哈希。

### P2-6：`mcp_search` 对中文/CJK 在 description / server / param 字段子串检索失效
- **关键点**：`src/mcp/search.rs:138-153, 279-284`
- **错误原因**：连续 CJK 字符串被当作单个 token，且 description/server/param 仅做整 token 精确匹配。
- **修复方案**：对非 ASCII token（或 CJK 查询）在 description / param 字段允许子串匹配。

### P2-7：`exec --json` 与 TUI 运行态对 `mcp_call` 丢失目标 `server` / `tool` 结构化身份
- **关键点**：`src/chat/agent/exec/events.rs:199-214,309-328,397-404`、`src/app/state/lx/chat/tool_view/mcp.rs:37-61`
- **错误原因**：仅识别 `mcp__*` 前缀，导致 `mcp_call` 在 `exec --json` 中退化为通用 `ToolCall`，在 TUI Pending/失败态丢失目标 `server`/`tool` 标题。
- **修复方案**：新增辅助函数解析 `mcp_call` 的 `arguments.tool`（支持 `mcp__<server>__<tool>` 与 `<server>:<tool>`），在 `events.rs` 与 `McpDetailView::from_arguments` 中复用。

### P2-8：Plan 模式提示文案与 `request_build` 描述和“恒定 `tools` 数组”策略自相矛盾
- **关键点**：`src/chat/work_mode.rs:536`、`src/chat/tools/schema.rs:199-205`
- **错误原因**：`work_mode.rs:536` 仍声称写工具被 hidden；`request_build` 描述未写明仅 Plan 模式可用。
- **修复方案**：更新两处英文提示文案，明确运行时拦截规则与 Plan 模式约束。

### P2-9：`begin_tool` 的 `PositionConflict` 降级顺延与 `sync_tool_position` 缺少回归测试
- **关键点**：`src/event/chat/tool_calls.rs:85-125`、`src/app/update/chat/tool_ack.rs`
- **错误原因**：新增测试仅覆盖了 `auto-cd` 预避让主路径，未覆盖 DB 已被占槽时触发 `PositionConflict` → 降级 `preferred_position = None` → `sync_tool_position` 同步内存的完整路径。
- **修复方案**：补充专门的外部单测覆盖该降级路径与内存同步行为。

---

## P3（细节优化 / 文档漂移 / 测试缺口）

### P3-1：`cache_diag` 误报 Explorer 无工具总结步缓存失效
- **关键点**：`src/chat/cache_diag.rs:216-221`
- **错误原因**：`observe_request` 未跳过 `RequestPurpose::SubagentFinalSummary`，触发假阳性 `tools_changed=true` 告警。
- **修复方案**：将 `RequestPurpose::SubagentFinalSummary` 加入跳过列表。

### P3-2：Explorer 总结步仍可能触发 Micro-Compact，且 `estimated_tokens()` 未尊重 `tools_explicitly_disabled`
- **关键点**：`src/chat/agent_loop/micro_compact.rs:186-195`、`src/chat/agent_loop/auto_compact.rs:30-32`
- **错误原因**：进入无工具总结步前若触发 Micro-Compact 会擦除待总结的旧工具证据；且 `estimated_tokens()` 仍把回退的内置工具 schema 计入体积。
- **修复方案**：`tools_explicitly_disabled` 为真时跳过非紧急 Micro-Compact，并在 `estimated_tokens()` 中跳过 `estimate_tools_chars`。

### P3-3：`mcp_search` 与 `resolve_mcp_call_target` 大小写语义不一致，且空结果提示与 schema 矛盾
- **关键点**：`src/mcp/search.rs:82-95,177-197,204`、`src/chat/tools/schema.rs:470`
- **错误原因**：`search_mcp_tools` 大小写不敏感而 `resolve_mcp_call_target` 严格区分大小写；空结果提示 `"or omit the query"` 与 schema `"required": ["query"]` 矛盾。
- **修复方案**：`resolve_mcp_call_target` 精确匹配失败后支持无歧义 ASCII 大小写不敏感回退；将空结果提示改为 `"or pass an empty string \"\" to list available tools"`。

### P3-4：`spill_raw_output` 静默吞掉 IO 错误 & `admission.rs` 残留 `"wait_agent"` 死分支
- **关键点**：`src/chat/tools/spill.rs:43-50`、`src/chat/agent_loop/admission.rs:254`
- **修复方案**：`spill_raw_output` 失败时记录 `tracing::warn!`；清理 `admission.rs:254` 死分支。

### P3-5：文档漂移与测试缺口收口
- **关键点**：`docs/feature/lx-agent-token-efficiency-and-autocd-fix/{design,task}.md`、`src/chat/context/mod.rs`、相关 `tests.rs`
- **错误原因**：`design.md`/`task.md` 中 `autoCompactMaxTokens` 与 `context::assemble()` 估算项存在文档漂移；3× 防抖熔断、恒定工具面 Plan 拦截、`read`/`search` 访问 `tool-outputs` 缺少回归单测。
- **修复方案**：补齐 `context::assemble()` 估算（或明确边界）与全部缺失单测，并同步更新 `design.md` 与 `task.md` 记录本次 Review 修复项。
