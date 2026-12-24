# `lx` Agent Token 利用率优化、上下文三层治理、MCP 延迟加载与 `auto-cd` 位置冲突修复设计文档

> 状态：**已在 worktree 完成实现、3 路 Review 审查与 P0–P3 全量修复（待用户确认是否合并至 `dev`）**
> 关联任务清单：[task.md](task.md) · 评审报告：[review.md](review.md)
> 目标目录：`docs/feature/lx-agent-token-efficiency-and-autocd-fix/`
> 取证基线：当前 `dev` 分支源码（`codegraph` + `codebase-memory-mcp` + 3 路 `explore` 并行核验）+ `~/.lx-t-dev/db/lx.db` + `~/.lx-t-dev/logs/lx-tui.log.2026-12-23/24` + 2026 主流 Agent 联网调研

---

## 1. 实证取证与问题根因分析

### 1.1 会话 `sess-18f40c5c5a543498-88` 中断根因（100% 实锤）

- **会话概览**：`opencode-go / deepseek-v4.1-flash`，单轮（Turn 0）执行远程 SSH 与本地配置修改，累计 545,957 input / 9,729 output tokens；最终 `agent_message.status = 'failed'`，`error_code = 'tool call pending record failed · position conflict'`。
- **日志与数据库证据**（`~/.lx-t-dev/logs/lx-tui.log.2026-12-24:162-166` & `agent_tool_call`）：
  - `01:32:23.033`：LLM 响应 `req-56c85895` 结束，单次返回 **2 个同批工具调用**：
    1. `call_f2b7c6d8e9ed4a29bb5229e8`（`edit`）——流式阶段在内存中预分配 `position = 33`；
    2. `call_0b496b796bbe4570b298f5aa`（`mcp__ssh-manager__ssh_execute`）——流式阶段在内存中预分配 `position = 34`。
  - `01:32:23.087`：执行 `edit` 时，`src/chat/agent_loop/cwd_switch.rs:235-242` 触发写前自动切换工作目录，合成 `auto-cd:call_f2b7c6d8e9ed4a29bb5229e8`（`change_directory`）并调用 `host.begin_tool(cd_call)`。
  - `src/event/chat/tool_calls.rs:61-63` 为 `auto-cd:...` 查询 `tool_position_in_chat`，因合成工具不在流式步骤列表里返回 `preferred_position = None`。
  - `src/db/chat/tools.rs:195-212` 在 `preferred_position == None` 时执行 `SELECT COALESCE(MAX(position) + 1, 0)`，算得 `33 + 1 = 34`，**将 `auto-cd:...` 写入 DB `position = 34`**（实测 `agent_tool_call` 中 `edit` 在 `33`，`auto-cd` 在 `34`）。
  - `01:32:23.120`：`edit` 完成。
  - `01:32:23.122`：循环推进到同批下一个工具 `call_0b496b796bbe4570b298f5aa`（`mcp__ssh-manager__ssh_execute`），`tool_position_in_chat` 仍返回流式预分配的 `Some(34)`，`begin_tool_call_with_metadata` 检测到 `position = 34` 已被 `auto-cd` 占用，返回 `Err(DbError::PositionConflict)` → `HostError::Failed { code: "tool call pending record failed · position conflict" }` → **直接中止整轮并置消息为 `failed`**。

```text
流式预分配（内存）：
  reasoning(32) → edit(33) → mcp__ssh_execute(34)

执行与落库（DB）：
  1. begin_tool(edit, preferred=Some(33))            → DB 占用 33
  2. auto-cd 触发 begin_tool(auto-cd, preferred=None) → DB MAX+1 抢占 34  <-- 根因
  3. finish_tool(auto-cd), finish_tool(edit)          → 成功
  4. begin_tool(ssh_execute, preferred=Some(34))      → 34 已被占 → PositionConflict → 整轮 Failed
```

---

### 1.2 会话 `sess-18f3e8d567f530c0-0` 执行流程与 Token 利用率分析

#### 实测数据总览（`~/.lx-t-dev/db/lx.db` `usage_log` + `agent_message` + `agent_tool_call`）

| 维度 | 数值 | 关键发现 |
|---|---:|---|
| 主会话模型 / 轮次 | `google / gemini-4-neon`，15 轮（Turn 0–14） | 单轮最多 **156 次工具调用**（Turn 12） |
| 主会话请求数 / 总 Input / Output | **371 reqs** / **84,346,042 in** / **230,671 out** | 输入/输出比 **365:1**；主会话成本 **$23.30** |
| 主会话 Cache 命中 / 未命中 | 81,825,268 hit (**97.01%**) / 2,520,774 uncached | 10 次 `zero_cache_reqs`（单次 miss 最高 **389,678 tokens = $1.21**）；20 次 >10K uncached |
| 5 个 Explorer 子代理（`gemini-4-helium`） | **168 reqs** / **12,058,626 in** / **37,571 out** | 平均每个 Explorer 烧 **2.41M in**，产出报告仅 4.8–6.6 KB |
| 全树合计（含 1 次 Compaction） | **540 reqs** / **96.45M in** / **271K out** | 总成本 **$23.47**；输入/输出比 **356:1** |
| 上下文峰值 | **401,958 tokens**（`body_bytes = 1,445,683`） | 仅发生 **1 次** compact（seq 26）；之后从 145K 一路涨到 401K 未再压缩 |
| 工具定义静态开销 | **52 个工具**，首包 `body_bytes = 99,510`（`system = 31,338`，**工具 schema ≈ 68 KB ≈ 17K tokens**） | 371 步每步全量重发 |

#### 工具输出与调用形态热点（主会话 + 子代理）

- **单次超大工具输出直接塞入上下文**：
  - `mcp__codebase-memory-mcp__list_projects`：调用 2 次返回 **89,502 bytes**（单次 **44,751 bytes**，列出 100+ 历史项目全量 JSON）；
  - `read`：主会话 132 次（407 KB，存在大量重复读同一文件如 `tool.rs` 8 次、`tool_view.rs` 5 次、`mod.rs` 4 次），子代理 113 次（704 KB）；
  - `mcp__codegraph__codegraph_explore`：主+子 12 次共 **300 KB**；`search`：主+子 66 次共 **277 KB**；`web_search`：主+子 3 次共 **118 KB**；
  - `sess-18f40c5c5a543498-88` 中两次 `mcp__ssh-manager__ssh_execute` 均触达 **65,534 bytes** 截断上限（单次 ~16K tokens）。
- **工具串行度过高**：371 次主会话 LLM 请求共执行 ~355 次工具，平均 **< 1.0 工具/步**；Turn 14 在 400K 上下文下连续 9 次单步 `write`/`edit`（9 × 400K = 3.6M input tokens）。且 `PARALLEL_SAFE_TOOL_NAMES`（`src/chat/tools/types.rs:41-48`）仅含 6 个内置工具，所有只读 MCP 工具全部强制串行。
- **缓存前缀击穿**：日志记录 8 次 `WARN lx::cache: prompt cache prefix changed`，其中 **6 次是 `tools_changed=true`**（`enter_plan` / 退出 Plan 导致 `tools` 在 `52 → 24 → 52 → 26 → 52` 之间反复变更）。
- **已查证的源码缺陷**：
  1. `Explorer` 触顶调用 `ModelContext::disable_all_tools()`（`src/chat/agent_loop/context.rs:159-162`）后，`tools_explicitly_disabled` 未同步到 `ChatRequest`，导致 `ChatRequest::declared_tools()`（`src/chat/events.rs:355-367`）因 `self.tools.is_empty()` 回退重新序列化全部 5 个 Explorer 工具 schema；
  2. TUI 与 Exec 两条子代理入口（`src/event/chat/subagent/context.rs:671-675`、`src/chat/agent/exec/subagent/context.rs:334-343`）均遗漏 `.with_output_reserve(output_limit)`，且 Exec 子代理缺少 turn 起点预算裁剪；
  3. 预算估算函数 `context::assemble()`（`src/chat/context/mod.rs:253-271`）与 `auto_compact::estimated_tokens()`（`src/chat/agent_loop/auto_compact.rs:26-35`）均未计入 `tools` schema 与 `LX_SYSTEM_PROMPT` 体积。

---

### 1.3 与 2026 主流 Coding Agent 对比及改进判定

| 维度 | Claude Code (2.1.x) | OpenAI Codex CLI | OpenCode / Pi | `lx-tui` 现状 | 本次改进方案 |
|---|---|---|---|---|---|
| **MCP 工具加载** | 默认 `defer_loading` + `ToolSearch`（支持 `alwaysLoad`） | Responses 原生 `tool_search` + BM25 | Code Mode (`search`+`execute`) / 延迟加载 | 52 个工具全量直出（~68KB/步），无上限 | **统一 `mcp_search` + `mcp_call` 代理模式（>8 个自动延迟）+ server 级 `always_load`** |
| **模式切换与缓存** | 严格 append-only，不改 `tools` 与系统前缀 | 严格 append-only，权限/策略走尾消息 | 严格 append-only，变更以尾补丁追加 | `enter_plan` 删改 `tools` 导致 6 次缓存击穿 | **`tools` 会话级恒定（含 `request_build`）+ 运行时 `admission` 硬拦截** |
| **超大工具输出** | >30K chars 落盘 + 2KB 预览 + 路径 | 10K tokens 头尾截断（无落盘） | >50KB / 2000 行落盘 + 尾预览 + 路径 | 50–64 KiB 原地硬截断，不落盘、不可回查 | **>20 KiB 落盘至 `~/.lx-t(-dev)/tool-outputs/<session>/<call>.txt` + 头 2KB/尾 2KB 预览** |
| **旧工具结果清理（Micro-Compact）** | 缓存过期（65m 空闲）后清旧工具结果，保最近 12 条，≥20K 才触发 | 无（依赖 90% LLM 压缩） | 时间戳非破坏性标记隐藏，保最近 40K，≥20K 才触发 | **缺失** | **缓存感知 Micro-Compact（空闲 TTL 过期或 ≥200K 软红线触发）+ DB 非破坏性列 `context_cleared_at_ms`** |
| **1M 大窗口 Auto-Compact** | `window - min(max_out, 20K) - 13K` + 3 次防抖熔断 | `min(config, window * 90%)` | 步进治理：先 Prune 后 5 段摘要 | 固定 `window * 90%`（1M 拖到 900K 才压缩） | **默认 `min(window * 90%, 260K)` 封顶（可配置）+ 先 Micro-Compact 后 LLM 摘要** |
| **并发与预算细节** | 并发只读工具 + 精确预留 | 并发只读工具 + 4 bytes/tok | 并发 + 预留 | MCP 全串行；`disable_all_tools` 漏传；子代理漏 `output_reserve` | **只读 MCP（`readOnlyHint=true`）接入并行批 + 修复全部预算与 wire 漏洞** |

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 决策项 | 已确认结论 | 核心不变量 |
|---|---|---|---|
| Q1 | **本次 Feature 范围** | **选 B（全量一次闭环）**：覆盖 `auto-cd` 冲突修复 + MCP 延迟加载 + Plan 模式保缓存 + 三层上下文治理 + Explorer/Subagent 预算与只读 MCP 并行修复 | 所有用户可见文案、提示词、工具描述、错误码与占位符一律英文 |
| Q2 | **MCP 延迟加载架构** | **选 A（统一代理 + `always_load` 白名单）**：活跃 MCP 工具总数 > 8 时启用延迟模式，仅注册 `mcp_search` 与 `mcp_call`（`always_load = true` 的 server 工具继续直出） | 跨全部 4 条传输层（Anthropic / OpenAI Chat / OpenAI Responses / Gemini）行为 100% 一致；`tools` 数组永不因搜索 MCP 工具而变化 |
| Q3 | **三层上下文与工具输出治理** | **选 A（缓存感知三层）**：① >20 KiB 落盘 `~/.lx-t(-dev)/tool-outputs/<session_id>/<call_id>.txt` + 头 2KB/尾 2KB 预览；② 传输层自适应空闲 TTL（Anthropic 5m→6m / 1h→65m；OpenAI/Gemini/DeepSeek→10m）或突破 200K 软红线时触发零 LLM 成本 Micro-Compact（保最近 10 个工具，回收 ≥20K 才执行）；③ Auto-Compact 默认封顶 `min(window * 90%, 260K)` | 不对显式分页 `read` / 控制类工具做落盘；Micro-Compact 仅清理超出保护窗口且 ≥1 KiB 的大输出；优先 Micro-Compact，仍超 260K 才调 LLM 摘要 |
| Q4 | **`auto-cd` 位置冲突修复** | **选 A（预避让 + 冲突顺延双保险）**：`auto-cd` 分配避开内存中全部已预分配 `position`；同时 `begin_tool` 遇 `PositionConflict` 自动降级 `preferred_position = None` 并回写内存 `ToolCallView.position` | 无需改动 `agent_tool_call` 表唯一约束；覆盖 TUI 主轮、`exec` 无头模式与子代理 |
| Q5 | **Micro-Compact 跨轮持久化** | **选 A（非破坏性落库标记）**：`agent_tool_call` 新增可空列 `context_cleared_at_ms`（`SCHEMA_VERSION` 56 → 57）；原 `result_json` / `model_output` 丝毫不动 | `context::assemble()` 回放带标记行时生成与轮内内存清理**字节级完全一致**的占位符，保证跨轮 Prompt Cache 连续命中 |
| Q6 | **Plan 模式保缓存** | **选 A（`tools` 会话级恒定 + 运行时门禁）**：会话工具列表启动时即包含 `request_build` 且 Plan↔Build 切换及 `bound_docs` 变更时不再改写 `context.request.tools`，全部约束由尾部 `<turn_context>` + `admission` 硬拦截保证 | `lx::cache` 在 Plan↔Build 切换期间零 `tools_changed=true` 告警 |

---

## 3. 详细技术架构与关键代码设计

### 3.1 模块 A：`auto-cd` 位置冲突修复（根治 `sess-18f40c5c5a543498-88`）

#### 根因与不变量
- 同一 LLM 响应可产出多个并行/串行工具调用，流式解码阶段已在 `LxChat` 内存时间线为它们预分配连续的 `position`（例如 `33, 34`）。
- 写前 `auto-cd:<parent_call_id>` 在执行第 1 个工具（`33`）中途动态产生，不在流式列表内。UI 渲染（`src/app/state/lx/chat/steps.rs:715` `display_step_indices`）已通过 `auto_switch_parent_call_id` 把 `auto-cd:<cid>` 锚定在父工具前面展示，**完全不依赖其 `position` 数值紧贴父工具**。

#### 关键改动点
1. **`src/event/chat/timeline.rs`（新增辅助函数 `next_unreserved_position_in_chat`）**：
   - 计算当前 `assistant_id` 在内存 `LxChat` 中所有步骤（`Part` / `Tool` / `Hook` / `ContextInjection`）的最大 `position + 1`：
   ```rust
   pub(crate) fn next_unreserved_position_in_chat(chat: &LxChat, assistant_id: &str) -> Option<i64> {
       let msg = chat.messages.iter().find(|m| m.id == assistant_id)?;
       msg.steps.iter().map(|s| s.position()).max().map(|p| p + 1)
   }
   ```
2. **`src/event/chat/tool_calls.rs:61-91`（双保险分派与冲突顺延）**：
   - 若 `auto_switch_parent_call_id(&call.call_id).is_some()`，将 `preferred_position` 设为 `next_unreserved_position_in_chat(&pane.lx.chat, &assistant_id)`（绕过所有同批已预分配槽位，如 `33, 34` → 直接取 `35`）。
   - 若 `persistence.begin_tool_call_with_metadata(..., preferred_position, ...)` 在 `preferred_position.is_some()` 时仍返回 `Err(DbError::PositionConflict)`（例如 Hook/异步步骤抢占了预留位），记录 `tracing::warn!` 后**降级重试一次 `preferred_position = None`**（让 DB 按 `MAX(position) + 1` 分配新位置），并在成功后调用 `update::sync_tool_position(state, &key, &call.call_id, ticket.position)` 同步修正内存 `ToolCallView.position`，避免后续 `checkpoint_before_tool` 撞车。
3. **`src/event/chat/subagent/tool_calls.rs` 与 `src/chat/agent/exec/runner.rs:410`**：
   - 核验子代理与 `exec` 宿主 `begin_tool` 路径：若传入 `preferred_position` 冲突，同样降级 `None` 重试并同步内存位置。
4. **防回归不变量**：`DbError::ToolCallConflict`（重复 `call_id`）仍严格失败，绝不降级；仅对 `PositionConflict` 且调用方传入了 `Some(preferred_position)` 时允许自动顺延。

---

### 3.2 模块 B：MCP 延迟加载（统一 `mcp_search` + `mcp_call` 代理模式）

#### 配置扩展（`src/config/mcp.rs`）
在 `McpServerConfig`（`src/config/mcp.rs:42`）新增可序列化布尔字段：
```rust
/// 为 true 时该 server 工具不进入延迟搜索，始终直接展开到 `tools` 数组（适合单工具高频 server，如 codegraph）。
#[serde(default, skip_serializing_if = "is_false")]
pub always_load: bool,
```
并在 `McpSection`（`src/config/mcp.rs:34`）新增可选全局阈值（默认 `8`）：
```rust
/// MCP 工具总数超过该阈值时，非 `always_load` 的 MCP 工具切换为 `mcp_search` + `mcp_call` 延迟模式；0 表示强制全部延迟。
#[serde(default, skip_serializing_if = "Option::is_none")]
pub defer_threshold: Option<usize>,
```
常量：`pub const DEFAULT_MCP_DEFER_THRESHOLD: usize = 8;`

#### 快照与判定逻辑（`src/mcp/manager/snapshot.rs` & `src/chat/tools/schema.rs`）
- `McpToolSnapshot` 保存每个 server 的 `always_load: bool` 及每个工具的 `read_only_hint: bool`（从 MCP `ToolAnnotations.readOnlyHint` 提取）。
- **延迟触发判定**：统计 `deferred_candidates = snapshot.tools.iter().filter(|t| !server_always_load(&t.server))`；
  - 若 `deferred_candidates.count() <= threshold`：维持现有行为（全部 MCP 工具直出），不注册 `mcp_search`/`mcp_call`；
  - 若 `deferred_candidates.count() > threshold`：
    1. `always_load == true` 的 server 工具照常直出进 `tools`；
    2. 其余 MCP 工具**不进入 `tools` 数组**，改由 `tools` 注册 2 个固定内置代理工具：`mcp_search` 和 `mcp_call`；
    3. 系统提示 `## MCP servers` 段落仅渲染紧凑索引清单（`- <server>: <tool1>, <tool2>, ...` + 简短说明，单行不含 JSON Schema），大幅压缩系统提示与请求体体积。

#### 两个新内置工具契约（`src/chat/tools/schema.rs` — 全英文描述）
1. **`mcp_search`**（只读、加入 `PARALLEL_SAFE_TOOL_NAMES`、Plan 模式允许）：
   - 参数：`query: string`（关键词或空字符串列出分类，支持空格分词与 server 名前缀如 `"ssh"`、`"codebase-memory"`）、`server?: string`（可选限定 server）、`limit?: integer`（默认 `8`，上限 `20`）。
   - 检索引擎（新建 `src/mcp/search.rs`）：轻量化确定性 BM25 / 词元加权打分（字段权重：`tool_name` 3.0 > `server_name` 2.0 > `description` 1.0 > `param_keys` 0.8，同分按 `qualified_name` 字典序稳定排序，不引入重型外部依赖）。
   - 返回内容：每个命中工具的 `qualified_name`、简述、已清洗的紧凑 JSON Schema（复用 `sanitize_json_schema`）及只读提示，供模型随后通过 `mcp_call` 调用。
2. **`mcp_call`**（路由代理工具）：
   - 参数：`tool: string`（必填，`mcp__<server>__<tool>` 或 `<server>:<tool>` 规范名）、`arguments: object`（可选，默认 `{}`）。
   - **执行管线复用**（`src/chat/agent_loop/mod.rs` + `admission.rs` + `executor.rs`）：
     - 在 `agent_loop` 调度时解析 `tool` 目标名，查 `McpToolSnapshot` 校验存在性与工作模式准入（**Plan 模式下若目标 MCP 工具非只读/未在 plan 允许列表，由 `admission` 直接拒绝**）；
     - 触发 `PreToolUse` / `PostToolUse` Hook 时，同时匹配 `mcp_call` 与解析后的底层 `mcp__<server>__<tool>`；
     - 实际执行直接复用 `executor.execute_mcp_cancellable(target_qualified_name, arguments_json, ...)`，完整继承 300s 超时、取消传播、64 KiB/20 KiB 落盘与 `McpCallOutcome` 错误语义；
     - 若目标工具具备 `read_only_hint == true`，允许与其他只读工具一起进入并行批处理！
   - UI 展示（`src/ui/main_content/lx/history/tool/mcp.rs`）：识别 `mcp_call` 并提取目标 `server / tool` 名称渲染与原生 MCP 卡片一致的标题与折叠树；`mcp_search` 渲染紧凑命中列表。

#### 缓存稳定性保证
- `tools` 数组在会话生命周期内只包含 `[内置工具..., always_load MCP 工具..., mcp_search, mcp_call]`。
- 模型搜索 1 次还是 20 次 MCP 工具，结果只作为 `ToolResult` 追加在对话尾部，**`tools` 数组零变更，Prompt Cache 100% 保持命中**。

---

### 3.3 模块 C：Plan 模式保缓存（消除 `tools_changed=true` 缓存击穿）

#### 现状问题
- `src/chat/tools/schema.rs:511-594`（`filter_tools_for_work_mode_with_config`）在 Build 模式删掉 `request_build`，在 Plan 模式删掉 `write`/`edit`/`exec_command` 并缩窄 `inspect_command` 枚举；`enter_plan` 绑定 `bound_docs` 时又在 `src/chat/agent_loop/mod.rs:1133-1151` 原地改写 `context.request.tools`，导致 `sess-18f3e8d567f530c0-0` 出现 6 次 `tools_changed=true`。

#### 改造设计
1. **稳定工具声明（`src/chat/tools/schema.rs` & `src/chat/context/mod.rs`）**：
   - `Main` / `HybridMain` 会话在 `assemble()` 构建 `tools` 时，不再按 `WorkMode` 删减工具，也不再动态缩窄 `inspect_command` schema 枚举；`request_build` 常驻于主会话工具列表（其英文 description 明确声明：`"Only valid while in Plan mode to submit a plan for user approval; rejected in Build mode."`）。
   - 移除 `src/chat/agent_loop/mod.rs:1133-1151` 中 `enter_plan` 原地替换 `context.request.tools` 的代码，保留 `L1162-1170` 尾部追加 `<turn_context><runtime_context>` 的逻辑（append-only，不破缓存）。
2. **运行时准入门禁强化（`src/chat/agent_loop/admission.rs`）**：
   - 新增/强化 `WorkMode` 准入校验：
     - **Build 模式**：调用 `request_build` 返回 `ToolErrorCode::PermissionDenied`（`"request_build is only available in Plan mode; call enter_plan first."`）；
     - **Plan 模式**：调用 `exec_command` / `write_stdin` / 非只读 MCP / 未绑定到 `bound_docs` 的 `write`/`edit`/`apply_patch` / 超出 Plan 只读白名单的 `inspect_command` 子命令，均在执行 IO 前被 `admission` 硬拦截，并返回清晰英文错误提示模型遵循 Plan 约束或先绑定计划文档。
   - **保留**：Plan 模式下的 `hooks_enabled = false` 与 `bound_docs` 路径白名单校验（规范路径前缀匹配）逻辑不变。

---

### 3.4 模块 D：三层上下文与工具输出治理

#### 第 1 层：大工具输出落盘 + 头尾预览（新建 `src/chat/tools/spill.rs`）
- **落盘目录推导**（在 `src/platform/` 新增 `tool_output_dir(session_id: &str)`，遵循 `src/platform/log.rs`）：
  - 生产：`~/.lx-t/tool-outputs/<session_id>/<sanitized_call_id>.txt`
  - 开发：`~/.lx-t-dev/tool-outputs/<session_id>/<sanitized_call_id>.txt`
  - 测试环境通过 `test_home_override()` 隔离，不写真实 `$HOME`。
- **触发条件与豁免名单**：
  - 阈值常量：`pub const TOOL_OUTPUT_SPILL_THRESHOLD_BYTES: usize = 20 * 1024;`（20 KiB）；
  - 预览预算：`SPILL_HEAD_BYTES = 2 * 1024`，`SPILL_TAIL_BYTES = 2 * 1024`（UTF-8 字符边界安全截断，优先按换行对齐）；
  - **进程预截断落盘（`exec_command` / `write_stdin`）**：在 `execute_process` 调用 `rtk` 过滤与 `enforce_output_bounds` 之前，若原始输出 >20 KiB 且实际发生截断，先单次落盘完整原始输出至 `<call_id>.txt` 并附带统一标记 `Full output saved to: <path>`；外层 `tool_batch.rs` 检测到已有落盘路径后严禁覆写原文件，仍 >20 KiB 时直接基于既有路径生成头尾预览；
  - **路径安全防碰撞**：`sanitize_path_component` 在发生字符替换或超长截断时追加 8 位确定性 FNV-1a 哈希；
  - **豁免工具**（不落盘，走原有分页/结构化输出）：`read`（已有 `offset`/`limit` 分页控制）、`edit`、`write`、`apply_patch`、`update_plan`、`ask`、`ask_async`、`enter_plan`、`request_build`、`change_directory`、`mcp_search`；
  - **生效工具**：`exec_command`、`write_stdin`、`inspect_command`、`search`、`glob`、`web_search`、`mcp_call` 及所有直出 `mcp__*` 工具。
- **预览格式（纯英文、结构稳定）**：
  ```text
  [Output too large for inline context: 44,751 bytes (1,284 lines). Full output saved to: /Users/.../.lx-t-dev/tool-outputs/sess-.../call_xxx.txt — use `read` with offset/limit or `search` on that file to inspect specific sections.]

  --- Head preview ---
  <first ~2 KiB>

  ... [40,655 bytes omitted] ...

  --- Tail preview ---
  <last ~2 KiB>
  ```
- **持久化与权限**：
  - 落盘失败（磁盘满/只读）时优雅降级为现有 64 KiB 截断，不中断轮次；
  - `model_output` 存入上述预览文本（DB `result_json` 仍保留原有完整结构供 UI 展开查看）；
  - 确认 `read` / `search` 对 `~/.lx-t(-dev)/tool-outputs/` 具备只读放行（不触发沙箱拦截或 `auto-cd`）；
  - 会话删除（`delete_session`）时同步清理 `~/.lx-t(-dev)/tool-outputs/<session_id>/`，daemon/TUI 启动时异步清理 mtime > 7 天的旧目录。

#### 第 2 层：缓存感知 Micro-Compaction（新建 `src/chat/agent_loop/micro_compact.rs` + DB v57）
- **DB Schema 迁移（`SCHEMA_VERSION`: 56 → 57，`src/db/mod.rs` & `src/db/migration/`）**：
  ```sql
  ALTER TABLE agent_tool_call ADD COLUMN context_cleared_at_ms INTEGER;
  ```
  - 纯 `ALTER TABLE ADD COLUMN` 可空列，零表重建风险、完全向后兼容；
  - 新增 DB 方法：`mark_tool_calls_context_cleared(workspace, session_id, call_ids: &[String], cleared_at_ms: i64) -> Result<usize>`；
  - `ToolCallRecord`（`src/db/chat/tools.rs`）新增 `pub context_cleared_at_ms: Option<i64>`。
- **传输层自适应空闲 TTL（`src/chat/agent_loop/micro_compact.rs`）**：
  ```rust
  pub fn idle_cache_ttl_ms(transport: &TransportKind, prompt_cache_ttl_1h: bool) -> u64 {
      match transport {
          TransportKind::Anthropic if prompt_cache_ttl_1h => 65 * 60 * 1_000, // 65 min
          TransportKind::Anthropic => 6 * 60 * 1_000,                         // 6 min (past 5m TTL)
          TransportKind::OpenAi | TransportKind::Responses | TransportKind::Google => {
              10 * 60 * 1_000                                                 // 10 min
          }
      }
  }
  ```
- **触发条件（满足其一即尝试）**：
  1. **空闲缓存过期触发**：距上一次成功模型响应已过 `idle_cache_ttl_ms`，且可回收 token ≥ `MICRO_COMPACT_MIN_SAVINGS_TOKENS`（`20_000`）；
  2. **软上限压力触发**：`predicted_next_tokens >= soft_threshold`，其中 `soft_threshold = min(window * 65 / 100, 200_000)`，且可回收 token ≥ `10_000`。
- **保护窗与豁免规则**：
  - 保护最近 `MICRO_COMPACT_KEEP_RECENT_TOOL_CALLS = 10` 个工具调用不动；
  - 永久豁免（不清理）：`update_plan`、`enter_plan`、`request_build`、`ask`、`ask_async`、`spawn_agent`、`wait_agent`、`mcp_search` 及小于 `1024` bytes 的小结果；
  - 对命中的旧 `ModelItem::ToolResult`，替换为确定性紧凑占位符（**轮内替换函数与 `replay.rs` 回放函数共用同一纯函数 `format_cleared_tool_placeholder(name, summary_hint, original_bytes, spilled_path)`**，保证跨轮字节级 100% 一致）：
    ```text
    [Old tool result cleared: read src/ui/tooltip.rs (18,534 bytes). Re-read if needed.]
    ```
    （若原本已落盘，则在括号中附带 `saved at ~/.lx-t-dev/tool-outputs/...`）。
- **执行顺序**：先落库 `mark_tool_calls_context_cleared`（通过新 `AgentHostRequest::MarkToolsContextCleared`），落库成功后再原地替换 `ModelContext` 中的 `ModelItem::ToolResult` 并重置 `measured_anchor`；DB 写入失败时打 warn 并跳过（不破坏状态一致性）。

#### 第 3 层：Auto-Compact 触发上限与防抖（`src/chat/agent_loop/auto_compact.rs`）
- **1M 大窗口封顶**：
  - 新增常量：`pub const DEFAULT_AUTO_COMPACT_CAP_TOKENS: u64 = 360_000;`（对齐 Claude Code 1M 模型的 ~367K 平衡点，先让 200K 零成本 Micro-Compact 吸收大部分压力，后续可按需接入设置页配置）。
  - 有效触发阈值改为：
    ```rust
    let pct_limit = window.saturating_mul(AUTO_COMPACT_PERCENT) / 100;
    let trigger_limit = pct_limit.min(DEFAULT_AUTO_COMPACT_CAP_TOKENS);
    ```
  - 触发流水线改为：**在 `maybe_auto_compact` 入口（含防抖熔断态）均先执行零成本 `maybe_micro_compact`；若清理后 `predicted < trigger_limit` 则直接返回 `Ok(())`；仅在清理后仍超限时才发起 LLM 摘要压缩**；子代理降级预算裁剪同步套用同一 260K 封顶。
- **连续压缩防抖熔断**（参考 Claude Code 3 次熔断）：
  - 压缩前后统一以 `estimated_tokens()` 同一口径比较；若连续触发 Auto-Compact 达 3 次且每次净回收 < 10%，置位 `auto_compact_thrashing` 暂停软阈值自动摘要并发出英文告警，仅保留硬超限兜底。

---

### 3.5 模块 E：预算估算修正、Explorer Wire 修复与只读 MCP 并行

1. **修复 `Explorer` `disable_all_tools()` Wire 泄漏（`src/chat/events.rs:355-367` & `src/chat/agent_loop/context.rs:159-162`）**：
   - 在 `ChatRequest` 新增 `pub tools_disabled: bool`（默认 `false`）；
   - `ModelContext::disable_all_tools()` 同步置 `self.request.tools_disabled = true`；
   - `ChatRequest::declared_tools()` 首行检查：`if self.tools_disabled { return Cow::Borrowed(&[]); }`，彻底杜绝总结步仍重发 5 个 Explorer 工具 schema。
2. **补齐 Subagent `output_reserve` 与 Exec 子代理预算裁剪**：
   - 在 `src/event/chat/subagent/context.rs:671-675` 与 `src/chat/agent/exec/subagent/context.rs:334-343` 补齐 `.with_output_reserve(output_limit)`；
   - 在 `src/chat/context/mod.rs:253-271` 与 `src/chat/agent_loop/auto_compact.rs:26-35` 将 `system_prompt` 全文与序列化后的 `tools` schema 字节估算（`tools_bytes / 4`）计入预算与回退估算，避免大工具表低估上下文占用。
3. **只读 MCP 并行批处理（`src/chat/agent_loop/mod.rs:883-933` & `tool_batch.rs`）**：
   - `is_parallel_safe` 扩展为接受 `(call, mcp_snapshot)`：
     - 现有 6 个内置只读工具 + 新增 `mcp_search`；
     - `mcp_call`（解析目标工具）及直出 `mcp__*` 若在 `McpToolSnapshot` 中 `read_only_hint == true`，允许进入最多 `MAX_PARALLEL_TOOL_CALLS = 4` 的并行批处理。
4. **系统提示并行提示微调（`src/chat/prompt.rs` — 纯英文，同步递增 `PROMPT_VERSION` `lx-29` → `lx-30`）**：
   - 在工具使用规范段追加 2 句精炼英文指引：鼓励同一响应中批量并行发起互不依赖的只读/检索/编辑调用，避免已读过且未变更的文件反复整文件重读；引导使用 `mcp_search` + `mcp_call` 发现并调用延迟加载的 MCP 工具。

---

## 4. 模块影响面清单

| 模块 / 文件 | 变更类型 | 核心职责 |
|---|---|---|
| `src/event/chat/timeline.rs`、`tool_calls.rs`、`subagent/tool_calls.rs`、`src/chat/agent/exec/runner.rs`、`src/app/update/chat/tool_ack.rs` | 修改 | `auto-cd` 预避让 `position` + `PositionConflict` 降级顺延与内存同步 |
| `src/config/mcp.rs`、`src/mcp/manager/snapshot.rs`、`src/mcp/manager/connect.rs`、`src/mcp/search.rs` *(新增)* | 修改 / 新增 | `always_load` / `defer_threshold` 配置、提取 `readOnlyHint`、确定性 BM25 `mcp_search` |
| `src/chat/tools/schema.rs`、`src/chat/tools/types.rs`、`src/chat/agent/mod.rs`、`src/chat/agent_loop/admission.rs`、`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/tool_batch.rs`、`src/ui/main_content/lx/history/tool/mcp.rs` | 修改 | `mcp_search` / `mcp_call` 声明与代理路由、Plan 模式 `tools` 恒定与准入门禁、只读 MCP 并行批 |
| `src/platform/tool_output.rs` *(新增)*、`src/chat/tools/spill.rs` *(新增)*、`src/chat/agent_loop/tool_batch.rs`、`src/chat/tools/read.rs` / `sandbox` | 新增 / 修改 | >20 KiB 工具输出落盘 `~/.lx-t(-dev)/tool-outputs/<session>/<call>.txt` + 头尾预览 + 清理与只读放行 |
| `src/db/mod.rs`、`src/db/migration/`、`src/db/chat/tools.rs`、`src/db/service/chat.rs`、`src/chat/context/replay.rs`、`src/chat/context/mod.rs` | 修改 | `SCHEMA_VERSION` 56 → 57（`context_cleared_at_ms`）、非破坏性标记落库与跨轮一致占位符回放 |
| `src/chat/agent_loop/micro_compact.rs` *(新增)*、`src/chat/agent_loop/auto_compact.rs`、`src/chat/agent_loop/context.rs`、`src/chat/events.rs`、`src/chat/prompt.rs` | 新增 / 修改 | 缓存感知 Micro-Compact、260K Auto-Compact 封顶与防抖、`tools_disabled` wire 修复、Subagent `output_reserve` 与 `tools` 估算补齐 |

---

## 5. 风险、回滚与测试策略

### 5.1 关键风险与缓解
1. **DB 迁移风险（v56 → v57）**：严格采用单条 `ALTER TABLE agent_tool_call ADD COLUMN context_cleared_at_ms INTEGER`（不关外键、不重建表），迁移前按 `AGENTS.md` 在开发库副本验证 `user_version` 与 `PRAGMA integrity_check`。
2. **跨轮 Micro-Compact 前缀漂移**：占位符生成由单一纯函数 `format_cleared_tool_placeholder` 统一服务 `micro_compact.rs`（内存）和 `replay.rs`（DB 回放），并写单测断言**轮内清理后的 `ModelItem::ToolResult` 与下轮 `context::assemble()` 回放结果逐字节相等**。
3. **Plan 模式防越权**：取消 `tools` 数组过滤后，所有写/执行拦截完全依赖 `admission::check_tool_admission`；需补充完整单元测试覆盖 `write`/`edit`/`apply_patch`/`exec_command`/`write_stdin`/`mcp_call`（写工具）/`request_build`（Build 模式）全矩阵拦截。
4. **落盘文件读写权限**：确保 `read` / `search` 可读取 `~/.lx-t(-dev)/tool-outputs/<session_id>/` 而不会触发 workspace 沙箱拒绝，同时禁止写工具修改该目录。

### 5.2 外部测试组织（严格遵循 `AGENTS.md`）
- 所有新增单元测试均写在对应同层 `tests.rs` 或 `tests/` 子目录中，生产文件仅保留 `#[cfg(test)] mod tests;`，绝不内联 `#[test]`。
- 核心回归测试矩阵：
  1. `auto-cd` 多工具同批执行不再触发 `PositionConflict`（覆盖 TUI + Exec + Subagent）；
  2. MCP 工具数 ≤8 直出 vs >8 自动切换 `mcp_search` + `mcp_call`（含 `always_load = true` 豁免、BM25 排序确定性、Plan 模式拦截非只读 `mcp_call`、只读 `mcp_call` 并行批）；
  3. Plan↔Build 往返切换及 `bound_docs` 绑定过程中 `cache_diag` 断言 `tools_changed == false`；
  4. >20 KiB 工具输出落盘 + 头尾预览格式 + `read` 回豁免 + 磁盘失败降级；
  5. Micro-Compact（空闲 TTL 触发 / 200K 软上限触发 / 保护最近 10 条 / 豁免列表 / DB 落库与跨轮 `assemble()` 字节级一致）+ Auto-Compact 260K 封顶与 3 次防抖；
  6. `Explorer` `disable_all_tools()` wire 零工具声明 + Subagent `output_reserve` 生效。
