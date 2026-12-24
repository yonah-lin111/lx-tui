# `lx` Agent Token 利用率优化、上下文三层治理、MCP 延迟加载与 `auto-cd` 位置冲突修复任务清单

> 状态：**Phase 1–6 已在 worktree 完成实现、3 路 Review 审查与 P0–P3 全量修复（待用户确认合并）**
> 关联设计文档：[design.md](design.md) · 评审报告：[review.md](review.md)
> 验证基准：每阶段完成后按影响范围运行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 与定向 `cargo test`；全量交付前运行完整 `cargo test`。

---

## Phase 1：根治 `sess-18f40c5c5a543498-88` `auto-cd` 位置冲突与基础缺陷

### Task 1.1：`auto-cd` 预避让与 `PositionConflict` 降级顺延
- [x] 在 `src/event/chat/timeline.rs` 新增 `next_unreserved_position_in_chat(chat, assistant_id) -> Option<i64>`，返回当前内存助手消息所有步骤 `max(position) + 1`。
- [x] 修改 `src/event/chat/tool_calls.rs` `begin_tool`：
  - 对 `auto_switch_parent_call_id(&call.call_id).is_some()` 使用 `next_unreserved_position_in_chat` 作为 `preferred_position`；
  - 若 `begin_tool_call_with_metadata` 在 `preferred_position.is_some()` 时仍返回 `DbError::PositionConflict`，打 `tracing::warn!` 后以 `preferred_position = None` 重试一次，并在成功后调用 `update::sync_tool_position` 同步内存 `ToolCallView.position`。
- [x] 在 `src/app/update/chat/tool_ack.rs` 补齐 `sync_tool_position`（仅更新匹配 `call_id` 的 `ToolCallView.position`，保持 `auto-cd` 显示顺序不变）。
- [x] 核验并同步修复 `src/event/chat/subagent/tool_calls.rs` 与 `src/chat/agent/exec/runner.rs` 的 `begin_tool` 冲突顺延逻辑。
- [x] 外部单测（`src/event/chat/tests/cwd_switch/auto_before_write.rs`）：复现同批 `[edit, mcp__ssh_execute]` 且 `edit` 触发 `auto-cd` 场景，断言 `auto-cd`、父 `edit` 与后续工具全部成功落库、无 `PositionConflict`。

### Task 1.2：Explorer `disable_all_tools()` Wire 泄漏与 Subagent 预算修复
- [x] 在 `src/chat/events.rs` 为 `ChatRequest` 新增 `pub tools_disabled: bool`（默认 `false`），在 `ChatRequest::declared_tools()` 开头拦截 `if self.tools_disabled { return Cow::Borrowed(&[]); }`。
- [x] 在 `src/chat/agent_loop/context.rs` `disable_all_tools()` 中同步设置 `self.request.tools_disabled = true`。
- [x] 在 `src/event/chat/subagent/context.rs` 与 `src/chat/agent/exec/subagent/context.rs` 补齐 `.with_output_reserve(output_limit)`，并为 Exec 子代理补充历史工具图片裁剪与基础预算对齐。
- [x] 在 `src/chat/context/mod.rs` 与 `src/chat/agent_loop/auto_compact.rs` 将 `system_prompt` 长度与 `tools` schema 序列化估算纳入上下文预算与无锚点回退估算。
- [x] 外部单测（`src/chat/agent_loop/tests/` & `src/chat/context/tests/`）：验证 `disable_all_tools()` 后 `declared_tools()` 为空、Subagent 携带非零 `output_reserve`、`tools` schema 计入估算。

---

## Phase 2：Plan 模式保缓存（消除 `tools_changed=true` 缓存击穿）

### Task 2.1：保持 `tools` 数组会话级恒定
- [x] 修改 `src/chat/tools/schema.rs`：主会话（`Main` / `HybridMain`）工具集合常驻包含 `request_build`（英文描述写明仅 Plan 模式可用），不再按 `WorkMode` 删减工具或动态缩窄 `inspect_command` schema。
- [x] 修改 `src/chat/agent_loop/mod.rs`：移除 `enter_plan` 成功后原地修改 `context.request.tools` 的逻辑，保留尾部 `<turn_context><runtime_context>` 追加。

### Task 2.2：运行时 `admission` 工作模式硬拦截
- [x] 修改 `src/chat/agent_loop/admission.rs`：
  - Build 模式下拦截 `request_build` 返回 `PermissionDenied`（英文错误）；
  - Plan 模式下拦截 `exec_command`、`write_stdin`、非只读 MCP 工具、超出 `bound_docs` 的 `write`/`edit`/`apply_patch` 以及非只读 `inspect_command` 子命令。
- [x] 外部单测（`src/chat/agent_loop/tests/` & `src/chat/context/tests/cache_stability.rs`）：
  - 验证 Build → Plan → 绑定 `bound_docs` → Build 全程 `tools` 指纹不变、`cache_diag` 零 `tools_changed=true`；
  - 验证 Plan 模式与 Build 模式各自的越权工具调用均在 IO 前被拦截。

---

## Phase 3：MCP 延迟加载（统一 `mcp_search` + `mcp_call` 代理模式）

### Task 3.1：MCP 配置与快照扩展
- [x] 修改 `src/config/mcp.rs`：`McpServerConfig` 新增 `always_load: bool`（默认 `false`），`McpSection` 新增 `defer_threshold: Option<usize>`（默认 `DEFAULT_MCP_DEFER_THRESHOLD = 8`）。
- [x] 修改 `src/mcp/manager/connect.rs` 与 `snapshot.rs`：从 MCP 工具 `annotations.readOnlyHint` 提取 `read_only_hint: bool` 并携带 server 的 `always_load` 标志；支持生成延迟模式的紧凑 server/工具名清单（不含全量 schema）。

### Task 3.2：确定性本地 `mcp_search` 引擎与 `mcp_call` 代理路由
- [x] 新建 `src/mcp/search.rs`（及外部 `src/mcp/search/tests.rs`）：实现确定性 BM25 / 词元加权检索（`name > server > description > param_keys`，同分按 `qualified_name` 排序），返回清洗后的紧凑 schema。
- [x] 在 `src/chat/tools/schema.rs`、`types.rs`、`src/chat/agent/mod.rs` 注册 `mcp_search` 与 `mcp_call` 工具声明（全英文），仅当非 `always_load` MCP 工具数超过 `defer_threshold` 时启用延迟模式（直出 `always_load` 工具 + `mcp_search` + `mcp_call`）。
- [x] 在 `src/chat/agent_loop/mod.rs`、`admission.rs`、`executor.rs`、`tool_batch.rs` 实现：
  - `mcp_search` 执行（加入 `PARALLEL_SAFE_TOOL_NAMES`，Plan 模式允许）；
  - `mcp_call` 参数解析、目标工具存在性校验、Plan 模式只读校验、Hook 双匹配（`mcp_call` + 目标 `mcp__*`）及底层 `execute_mcp_cancellable` 复用；
  - 具备 `read_only_hint == true` 的 `mcp_call` 与直出只读 `mcp__*` 接入并发只读批处理（上限 `MAX_PARALLEL_TOOL_CALLS = 4`）。
- [x] 更新 `src/ui/main_content/lx/history/tool/mcp.rs`：为 `mcp_search` 与 `mcp_call` 提供清晰英文标题与折叠树展示。
- [x] 更新 `src/chat/prompt.rs`（`PROMPT_VERSION` 递增至 `lx-30`）：补充简短英文指引（鼓励并行调用互不依赖工具、避免重复整读未变更文件、说明 `mcp_search` + `mcp_call` 用法）。
- [x] 外部单测：覆盖阈值边界（≤8 vs >8）、`always_load` 豁免、BM25 排序、`mcp_call` 正常/报错/Plan 拦截/只读并发、4 种传输层序列化零 `tools` 变更。

---

## Phase 4：三层上下文与工具输出治理

### Task 4.1：第 1 层——>20 KiB 工具输出落盘 + 头尾预览
- [x] 新建 `src/platform/tool_output.rs`（及外部 `tests.rs`）：实现 `tool_output_dir(session_id)`（生产 `~/.lx-t/tool-outputs/<session_id>/`，开发 `~/.lx-t-dev/tool-outputs/<session_id>/`，支持 `test_home_override`）、会话删除清理与 >7 天过期目录清理。
- [x] 新建 `src/chat/tools/spill.rs`（及外部 `tests.rs`）：实现 `spill_if_oversized(session_id, call_id, tool_name, content)`（20 KiB 阈值、头 2 KiB + 尾 2 KiB UTF-8 安全预览、豁免列表、IO 失败降级）。
- [x] 在 `src/chat/agent_loop/tool_batch.rs`（`commit_result_with_notes`）接入 `spill_if_oversized`，落盘路径注入英文预览提示，不影响 DB `result_json`。
- [x] 确认并补充单测验证 `read` / `search` 对 `tool-outputs` 目录只读放行（不触发沙箱拒绝或 `auto-cd`）。

### Task 4.2：第 2 层——DB v57 迁移与缓存感知 Micro-Compact
- [x] 数据库迁移（`src/db/mod.rs` `SCHEMA_VERSION` 56 → 57，`src/db/migration/`）：
  - `ALTER TABLE agent_tool_call ADD COLUMN context_cleared_at_ms INTEGER;`
  - 更新 `ToolCallRecord` 查询与新增 `mark_tool_calls_context_cleared`（`src/db/chat/tools.rs` & `src/db/service/chat.rs`）。
  - 在开发库副本验证迁移后 `user_version = 57`、`PRAGMA integrity_check = ok` 与存量数据无损。
- [x] 新建 `src/chat/agent_loop/micro_compact.rs`（及外部 `tests.rs`）：
  - 实现传输层自适应 `idle_cache_ttl_ms`（Anthropic 5m→6m / 1h→65m；OpenAI/Gemini/DeepSeek→10m）；
  - 实现触发判定（空闲超 TTL 且可回收 ≥20K tokens，或 `predicted >= min(window * 65%, 200K)` 且可回收 ≥10K tokens）；
  - 实现保护最近 10 个工具调用、豁免工具清单、单一纯函数 `format_cleared_tool_placeholder`；
  - 新增 `AgentHostRequest::MarkToolsContextCleared`，先落库再替换内存 `ModelItem::ToolResult` 并重置 `measured_anchor`。
- [x] 修改 `src/chat/context/replay.rs`：回放带 `context_cleared_at_ms.is_some()` 的 `ToolCallRecord` 时调用同一 `format_cleared_tool_placeholder`，确保跨轮字节级前缀一致。

### Task 4.3：第 3 层——Auto-Compact 260K 封顶与防抖熔断
- [x] 修改 `src/chat/agent_loop/auto_compact.rs`：
  - 将默认自动压缩触发阈值改为 `min(window * 90%, DEFAULT_AUTO_COMPACT_CAP_TOKENS)`（`360_000`，Micro-Compact 软上限仍为 `200_000`）；
  - 在发起 LLM 摘要前先尝试 `maybe_micro_compact`，若清理后已低于触发线则跳过 LLM 摘要；
  - 增加 3 次连续无效压缩防抖熔断（3 步内连续触发 3 次且净回收 < 10% 时暂停自动压缩并记录英文告警）。
- [x] 外部单测：验证 1M 窗口在 200K 先触发 Micro-Compact、260K 封顶触发 Auto-Compact、跨轮 `assemble()` 占位符逐字节一致、3 次防抖生效。

---

## Phase 5：精准验证与交付收口

- [x] 运行 `cargo fmt --check`
- [x] 运行 `cargo clippy --all-targets -- -D warnings`
- [x] 按模块运行定向 `cargo test`（`cwd_switch`、`mcp`、`admission`、`cache_stability`、`spill`、`micro_compact`、`auto_compact`、`db::migration`）
- [x] 运行全量 `cargo test` 确认零回归
- [x] 在真实开发库副本验证 v56 → v57 迁移完整性
- [x] 更新 `docs/feature/lx-agent-token-efficiency-and-autocd-fix/` 文档状态与验证记录

---

## Phase 6：3 路 Review 审查与 P0–P3 全量修复（见 [review.md](review.md)）

- [x] **P0-1 / P1-8 / P1-9**：修复 `exec_command` 三重落盘覆写销毁原始输出问题，补齐 `write_stdin` 截断前落盘（`ProcessManager::interact_raw`），统一 `SPILLED_OUTPUT_MARKER` 与 `spill::extract_spilled_path`，并为 `spill_raw_output` 补充 IO 失败告警日志。
- [x] **P1-7 / P2-5**：接入 `remove_session_tool_outputs`（`delete_chat_session`）与启动异步 `cleanup_stale_tool_outputs`；为 `sanitize_path_component` 增加 FNV-1a 防碰撞后缀。
- [x] **P1-2 / P1-3 / P2-1 / P2-2**：修复 `replace_mcp_snapshot` 在主会话 Plan 模式下误裁剪工具的问题；全链路接通 `defer_threshold`（`effective_defer_threshold` + `McpManager::set_defer_threshold`）；统一 `merge_monotonic` 与 `refresh_cached_snapshot` 排序键并修复 `always_load_servers` 替换语义；将 `always_load` 排除出 `McpManager::fingerprint` 避免热切换误重启。
- [x] **P1-4 / P1-5 / P1-6 / P2-6 / P2-7 / P2-8 / P3-3 / P3-4**：`mcp_call` 透传目标 `mcp__*` 工具名与解包参数至 `PreToolUse` / `PostToolUse` Hook；`can_parallel_call` 复用 `is_mcp_tool_read_only` + `is_read_only_mcp_arguments`；`execute_mcp_search_for_context` 按 Explorer/BTW/Plan/Build 过滤候选集；补齐 `mcp_search` CJK 子串匹配、`resolve_mcp_call_target` 大小写不敏感回退、`exec --json`/TUI `mcp_call` 结构化身份、Plan 模式与 `request_build` 文案修正及 `admission.rs` 死分支清理。
- [x] **P1-1 / P1-10 / P2-3 / P2-4 / P3-1 / P3-2**：补齐 `ExecSubagentHost::mark_tools_context_cleared` DB 持久化；支持跨用户轮次 Idle TTL（`previous_turn_finished_at_ms` + 真实 `transport`）；修复 `auto_compact` 260K 降级封顶、同口径防抖比较、锚点保守扣减与熔断态允许 Micro-Compact；对齐缺失图片回放占位符字节数；`cache_diag` 跳过 `SubagentFinalSummary`；`tools_explicitly_disabled` 跳过非紧急 Micro-Compact 与工具 schema 估算。
- [x] **P3-5**：补齐上述 P0–P3 外部回归单测并同步更新 `design.md`、`task.md`、`review.md`。
