# `lx` 会话执行链路修复、`ask` 限额与面板重构、Steer `Esc` 撤销根治及 `Build Approval` 压缩执行设计文档

> **状态**：已实施并完成多轮代码评审（详见 [`review.md`](./review.md) 与 [`task.md`](./task.md)）
> **归属目录**：`docs/feature/lx-session-flow-ask-steer-and-build-compact/`
> **依据会话**：`sess-18f3249e87a2c500-0`、`sess-18f33173d36a8770-1c`、`sess-18f33445b3f6bad8-e4`、`sess-18f334f23c485c28-37f`、`sess-18f33aee68f85320-0`

---

## 1. 背景、问题全景与已确认决策（Grill-Me 收口）

本设计基于对真实生产开发会话 `sess-18f3249e87a2c500-0` 的全链路取证（10 条消息、5 个 Turn、43 次工具调用、46 条 `usage_log`、累计 `4,976,711` input tokens / `54,038` output tokens、末轮上下文 `196,029` tokens），结合 `codegraph` / `codebase-memory-mcp` 代码图谱核查，以及 2026 年 Claude Code / OpenCode / Codex 主流实现对比，一次性解决以下 **5 大核心模块**的缺陷与体验短板：

1. **会话执行链路缺陷修复（`sess-18f3249e87a2c500-0` 复盘发现）**
   - 子代理汇报唤醒父回合缺失 `agent_turn_file_scope`，导致首个 `write`/`edit` 报 `failed to persist file snapshot: rewind unavailable`；
   - 被 `steer` 切段封口的 assistant 消息未写入 usage 统计（`input_tokens/output_tokens/cache_read_tokens` 全为 `NULL`）；
   - Turn 0 MCP 冷启动等待在任意 1 个快 server 就绪后即提前返回，漏等仍在连接中的慢 server（导致首轮工具面缺失与次轮全量 prompt cache 失效）；
   - 并行子代理逐个完成即刻唤醒父会话，引发多次空转回合与 token/cache 浪费。
2. **`ask` 工具参数校验对齐 Claude Code**：`id` 与 `option.description` 均为可选，`preview` 支持 Markdown 且移除紧行列数硬拦截，仅保留防 DoS 字节/字符上限与核心结构校验，彻底消除正常中文 `header`/`description` 或省略 `description` 触发 `invalid_arguments` 的问题。
3. **`ask` 底部交互面板视觉与布局重构**：采用**全宽横向选项列表 + 底部独立可滚 `─ Preview ───` Markdown 预览区**（去 `item:`/`description:`/`preview:` 机械前缀、高度上限扩至 `80%`、离开有预览项即收起、无 `(no preview)`、列表与预览独立滚动）。
4. **Steer `Esc` 撤销失效、回显被清与事后幽灵发送根治**：修复 headless daemon engine 双重写入 `daemon_steer_ids` 的索引错位主因，并闭合并发 HTTP 乱序、50ms tick 竞态、按计数误删与会话切换残留等全部次生竞态。
5. **`Build Approval` 压缩上下文执行、`◆ Build approved` 系统卡片与 Plan 模式增强**：
   - 参考 Claude Code `ExitPlanMode`，新增 `Compact context (XX% used) and build`（含带草稿变体），按上下文占用 `>= 40%` 动态置顶；复用 `/compact` 管线事务化执行；
   - 批准切 Build 后的英文交接提示词改用 `<build_approved ...>...</build_approved>` 包裹并在历史区渲染为可折叠 `◆ Build approved` 系统事件卡片（绝不渲染为普通 `> ` 用户气泡，不入 `prompt_history`）；
   - 补齐 Plan 模式运行时 `<plan_mode>` 上下文注入、Plan 内复用 `enter_plan(bound_docs=[...])` 绑定文档并同轮恢复写工具、清除 `spawn_agent` 结果中诱导 `wait_agent` 的残留提示，并修正 `LX_SYSTEM_PROMPT` 框线内嵌标题范例（`PROMPT_VERSION = "lx-26"`）。

### 1.1 已锁定的 6 项核心决策（Invariants & Decisions）

| 编号 | 决策主题 | 已确认方案 | 不可违背的不变量 |
| :--- | :--- | :--- | :--- |
| **D1** | 会话执行链路修复范围 | 全量纳入：P0 `begin_turn_scope` + P1a Steer 切段 usage（仅写消息行、由整轮 `finish` 统一累加会话总额防重复计费） + P1b Turn 0 MCP 全量短等（绑定有效根、`merge_monotonic` 单调合并、`COLD_START_WAIT_BUDGET = 3000ms`） + P2 并行子代理按批唤醒（`follow_up_subagents` 独立跟踪、空闲与忙碌态共用屏障） | 任何开启新 Turn 的 DB 事务都必须成对拥有 `agent_turn_file_scope`；MCP 等待绝不超出既有有界超时且不丢已就绪 server |
| **D2** | 并行子代理完成唤醒策略 | 按 `agent_subagent.spawn_message_id` 分批屏障（空闲唤醒与忙碌态 steer 注入统一生效）：同批次非 `monitor` 初始子代理全齐再醒；任一批次齐 / 任意子代理 `failed`/`interrupted` / `monitor` / 真实续跑（`follow_up_subagents`）完成均立即唤醒并捎带所有已就绪汇报 | 跨时段批次绝不互相阻塞；DB 待投记录永不丢唤醒 |
| **D3** | `ask` 参数校验与 schema 策略 | 对齐 Claude Code 宽容校验 + 防 DoS 护栏：`id` 与 `option.description` 均可选，`preview` 支持 Markdown 且不设行列数硬拒绝；防 DoS 上限为 `questions: 4`、`options: 0..=4`、`header: 200`、`question: 8000`、`label: 1000`、`description: 4000`、`preview: 16KiB / 总 64KiB` | 提示词与 schema 全英文；保留非空白、去重、非法控制字符与防 DoS 字节校验 |
| **D4** | `ask` 底部面板布局 | **全宽横向选项列表 + 底部独立可滚 Markdown 预览区**：永不左右分栏、去掉 `item:`/`description:`/`preview:` 机械前缀、高度上限 **80%**（`LX_ASK_HEIGHT_PERCENT = 80`）；仅当前高亮选项带非空 `preview` 时在所有选项下方以 `─ Preview ───` 展示独立可滚 Markdown 预览，离开即收起，无 `(no preview)` | 遵循 `lx-tui` 透明底清底、不铺模态背景、极矮窗格保底至少 1 行可操作、全英文控件文案、选项与预览双区独立滚轮 |
| **D5** | Steer `Esc` 撤销修复 | 修复 `engine.rs` 与 `steer.rs` 双重 push 导致 `daemon_steer_ids` 错位 + `DaemonBridge` 按会话串行化 steer HTTP 操作（本地 `Submit+Cancel` 消解） + engine 立即响应 `SteerCommand` + `TurnSegmentStarted` 携带 `consumed_steer_ids` 与被封口段 usage | 任意时刻恒满足 `daemon_steer_ids.len() == pending_steers.len()`；快速 `Enter -> Esc` 绝不乱序 |
| **D6** | `Build Approval` 压缩执行与 Plan 增强 | 复用 `/compact` LLM 摘要 + `<build_approved>` 显式计划交接（历史区渲染为 `◆ Build approved` 系统事件卡，不入 `prompt_history`）；`used_percent >= Some(40)` 时压缩项置顶；Plan 模式注入 `<plan_mode>` 上下文并支持 Plan 内复用 `enter_plan(bound_docs)` 绑定 `.md`/`.txt` 文档 | 压缩前与批准前均核验文档 SHA-256；压缩失败留在 Plan 且还原冻结草稿、不丢待审批单 |

---

## 2. 模块一：会话 `sess-18f3249e87a2c500-0` 执行流程深度复盘与修复设计

### 2.1 会话取证证据链

| 序号 | 观测现象（来自 `~/.lx-t-dev/db/lx.db`） | 代码根因位置 | 影响 |
| :--- | :--- | :--- | :--- |
| **E1** | `tool_call #40`（`write docs/feature/prompt-send-slash-command/design.md`）在生成 `13,527` output tokens 后报 `failed to persist file snapshot: rewind unavailable` | `src/db/chat/subagent/report.rs:38-151` `begin_report_batch_with_ids` 未调 `begin_turn_scope`，导致 `agent_turn_file_scope` 缺行；`src/db/chat/rewind.rs:394-403` `prepare_mutations` 返回 `DbError::RewindUnavailable` | 任何由子代理汇报自动唤醒的父回合都无法写/改文件，必须等人类发新消息开新 scope 才能写入 |
| **E2** | `msg seq=8`（`msg-18f324ec808e6000-2856`，`stop_reason='steer'`）的 `input_tokens`/`output_tokens`/`cache_read_tokens`/`turn_output_tokens` 全为 `NULL` | `src/db/chat/steer.rs:60-66` (`begin_steer_turn`) 与 `src/db/chat/steer.rs:182-187` (`begin_steer_report_turn`) 仅 `SET status='complete', stop_reason='steer', completed_at_ms=?1`，未写入已采集的 usage/turn_stats | 历史加载与 `recompute_context_tokens` 丢失该段真实用量，UI 消息底部统计与总计失真 |
| **E3** | Turn 0 思维链称 `codebase-memory` 未连接，仅调用了 `codegraph`；Turn 1 `Turing` 返回后突然出现 `codebase-memory-mcp` 并导致 `usage_log #11` 出现 `in=35095, cr=0` 全量 cache 失效 | `src/event/chat/mcp.rs:100, 146` `pending_wait_spec` / `snapshot_for_manager_with_wait` 判断 `if !cached.servers().is_empty() \|\| !cached.tools().is_empty()` 即跳过等待；快 server (`codegraph`) 先就绪导致漏等慢 server (`codebase-memory-mcp`) | 首轮工具面残缺 + 次轮工具列表变化击穿上游 prompt cache |
| **E4** | Turn 0 派发 3 个并行 `explorer`（99.5s / 122.5s / 209.7s），父会话在 Turn 1/2/3 被独立唤醒 3 次；Turn 1/2 仅输出“等待其余子代理”，额外消耗 `64,462 + 67,919 = 132,381` input tokens（且 Turn 2 `cr=6,781` 近 90% cache miss） | `src/event/chat/subagent/settle.rs:412` 每次单子代理结束直接调用 `background_reports::drain_if_idle`，无同批次合并屏障 | 并行调研/执行频繁空转唤醒父会话，浪费 token 与延迟 |

### 2.2 修复 1A（P0）：子代理汇报唤醒轮次补齐 `begin_turn_scope`

- **涉及文件**：`src/db/chat/subagent/report.rs`
- **关键改动**：在 `Database::begin_report_batch_with_ids` 插入完 `user_message_id` 与 `assistant_message_id` 之后、更新 `agent_session` 与 `transaction.commit()` 之前，调用 `super::super::rewind::begin_turn_scope(&transaction, session_id, &user_message_id, now)?;`（与 `src/db/chat/steer.rs:258` 的 `begin_steer_report_turn` 保持完全一致）。
- **关键代码**：
```rust
// src/db/chat/subagent/report.rs — Database::begin_report_batch_with_ids
super::super::rewind::begin_turn_scope(&transaction, session_id, &user_message_id, now)?;
super::super::update_session_selection(
    &transaction,
    session_id,
    &workspace_external,
    model,
    now,
)?;
```
- **边界与回滚核查**：
  - `Database::finish` 与 `Database::begin_steer_turn` 均已通过 `rewind::seal_turn_scope(&transaction, session_id, assistant_message_id)` 按 `turn_index` 匹配对应 `user_message_id` 封口 `state = 'complete'`，无需额外修改封口 SQL；
  - 崩溃恢复路径 `Database::sessions_needing_recovery` / `seal_recovered_scopes` 也会自动封口残留的 `capturing` scope；
  - 需核对 `rewind` 候选查询（`latest_undoable_turn`）：子代理汇报轮次若带有 `subagent_report_json IS NOT NULL`，不改变现有“不可作为普通人类消息撤回”的规则，但其在途 `write`/`edit`/`apply_patch` 的快照保护与 `agent_file_mutation` 记录全部正常工作。

### 2.3 修复 1B（P1a）：Steer 切段封口 assistant 消息持久化 Usage 与 TurnStats

- **涉及文件**：
  - `src/db/chat/steer.rs`（`begin_steer_turn`、`begin_steer_report_turn` 新增可选/显式 usage + turn_stats 参数或专用入参结构体 `SteerSealStats`）
  - `src/db/service/chat.rs`（同步透传包装方法）
  - `src/event/chat/steer.rs`（`deliver`、`deliver_child`、`deliver_background_report_steer` 从当前运行中会话/窗格的 `step_usage` 与 `turn_metrics` 提取快照并传入 DB，同时回写内存态 `ChatMessageView`）
  - `src/event/chat/mod.rs` / `src/chat/agent_loop/mod.rs`（核实 `ChatStreams` 在每步响应结束时是否保存当前 assistant 片段累计 `TurnMetrics` / 最新 `Usage`）
- **数据流与关键代码**：
```rust
/// Steer 切段封口前一段 streaming assistant 时一并落库的用量与耗时快照。
#[derive(Debug, Clone, Default)]
pub struct SteerSealStats {
    pub usage: crate::chat::events::Usage,
    pub turn_stats: crate::db::chat::TurnStats,
}
```
在 `src/db/chat/steer.rs` 中将两处 `UPDATE agent_message` 升级为：
```rust
let closed = transaction.execute(
    r#"UPDATE agent_message
       SET status = 'complete',
           stop_reason = 'steer',
           input_tokens = ?1,
           output_tokens = ?2,
           cache_read_tokens = ?3,
           cache_write_tokens = ?4,
           turn_output_tokens = ?5,
           decode_ms = ?6,
           turn_duration_ms = ?7,
           completed_at_ms = ?8
       WHERE external_id = ?9 AND session_id = ?10 AND status = 'streaming'"#,
    params![
        seal.usage.input.map(|v| v as i64),
        seal.usage.output.map(|v| v as i64),
        seal.usage.cache_read.map(|v| v as i64),
        seal.usage.cache_write.map(|v| v as i64),
        seal.turn_stats.output_tokens,
        seal.turn_stats.decode_ms,
        seal.turn_stats.duration_ms,
        now,
        previous_assistant_id,
        session_id,
    ],
)?;
```
**会话计费防重复**：`begin_steer_turn` / `begin_steer_report_turn` **只写入**被封口 `agent_message` 行的 usage/stats，**不**在切段时累加 `agent_session.total_input_tokens` / `total_output_tokens`；整轮跨段累计 `billing` 由 `agent_loop` 持续持有并在轮末 `finish` 一次性累加到 `agent_session`，彻底杜绝重复计费（且被封口的中间段 `duration_ms` 置 `None`）。
- **前端/内存同步**：`deliver` 封口旧 `ChatMessageView` 时同步赋值 `input_tokens` / `output_tokens` / `cache_read_tokens` / `cache_write_tokens` / `turn_stats`，切段后立即重置当前片段累计计时器，确保重新加载会话与在线渲染完全一致。

### 2.4 修复 1C（P1b）：Turn 0 MCP 冷启动等待覆盖全部未结算启用 Server

- **涉及文件**：
  - `src/mcp/manager.rs`（暴露只读查询：`has_pending_enabled_servers(&self, project_root: &Path, servers: &[EffectiveServer], disabled: &BTreeSet<String>) -> bool`）
  - `src/event/chat/mcp.rs`（重构 `pending_wait_spec` 与 `snapshot_for_manager_with_wait`）
  - `src/event/chat/stream_start.rs` / `src/event/chat/subagent/launch.rs`（沿用现有 `COLD_START_WAIT_BUDGET`，并在 `refreshed` 返回后按最新快照**合并/替换**本轮 MCP 工具与指令，避免重复追加）
- **根因修正逻辑**：
  - 现网逻辑错在：`if !cached.servers().is_empty() || !cached.tools().is_empty() { return None; }`——只要 `codegraph` 1 个 server 先就绪，就误判“全部就绪”，放弃等待仍在 `Connecting` 态的 `codebase-memory-mcp`。
  - 新判据：遍历 `effective_for_root(persistence, root)` 中所有 `server.config.enabled && !disabled_servers.contains(&server.name)` 的 server，检查它在 `McpManager` 中是否已**结算**：
    - 已在 `cached_snapshot` 中（`Ready`），或
    - 已在 `slots` 中进入终态（`Failed` / `NeedsLogin` / 已有最近一次失败错误时间戳且在退避期内）。
  - 只要仍有**任意 1 个**启用 server 处于 `Unstarted` 或 `Connecting` 状态，`pending_wait_spec` 即返回 `Some(PendingMcpWait)`，进入既有 `COLD_START_WAIT_BUDGET` 有界等待；超时后立刻用已就绪子集继续开跑，绝不无限阻塞。
  - **关键防重复追加检查**：`stream_start.rs:621` 当前写的是 `prepared.context.append_mcp_snapshot(&refreshed)`；当同步初始 `cached_snapshot` 已包含 `codegraph`、等待后 `refreshed` 包含 `{codegraph, codebase-memory-mcp}` 时，必须提供/使用 `replace_mcp_snapshot(&refreshed)`（或按 server 去重替换 `context` 中的 MCP 工具声明与 `## MCP servers` 指令段），严禁把 `codegraph` 的工具和指令重复塞入两次！

```rust
// src/mcp/manager.rs — 判定指定项目是否存在尚未结算的启用 MCP server
pub fn has_unsettled_enabled_servers(
    &self,
    project_root: &Path,
    servers: &[EffectiveServer],
    disabled: &BTreeSet<String>,
) -> bool {
    let norm = normalize_root(project_root);
    let cached = self.cached_snapshot(&norm);
    // 短锁读取 slot 终态集合（同步原子/StdMutex 镜像，不跨 .await）
    let settled_terminal = self.settled_terminal_servers(&norm);
    servers.iter().any(|s| {
        s.config.enabled
            && !disabled.contains(&s.name)
            && cached.server(&s.name).is_none()
            && !settled_terminal.contains(&s.name)
    })
}
```
*(注：`McpManager` 需维护轻量 `StdMutex<HashMap<PathBuf, HashSet<String>>>` 记录已失败/`NeedsLogin` 的 server 名，在 `prewarm`/`reconcile` 结算时更新、配置变化或手动重连时清理，避免跨 `.await` 锁 `slots` 导致同步方法无法调用。)*

### 2.5 修复 1D（P2）：并行子代理按 `spawn_message_id` 分批合并唤醒

- **涉及文件**：
  - `src/event/chat/background_reports.rs`（新增批次就绪判据 `should_defer_idle_drain` / `has_ready_wakeup_trigger`）
  - `src/event/chat/subagent/settle.rs`（`finish_subagent_with_billing` 调用带触发上下文的唤醒入口，并记录是否为续跑 `resumed_or_follow_up` 与是否非成功终态）
  - `src/db/chat/subagent/tree.rs`（已有 `list_subagents` / `list_subagent_tree` 返回 `spawn_message_id`、`role`、`status`）
- **完整状态机与路由规则**：

```text
Subagent finishes (status, role, spawn_message_id, is_follow_up)
  │
  ├── parent is BUSY ──▶ keep report in DB (delivered_at_ms IS NULL)
  │                      (will be drained at parent step-boundary or when parent becomes idle)
  │
  └── parent is IDLE
        │
        ├── immediate wake triggers:
        │     • status != "completed" (failed / interrupted / budget_exceeded / step_limit)
        │     • role == AgentRole::Monitor
        │     • is_follow_up == true (from send_input / resume_agent)
        │     • spawn_message_id is None
        │     • external ACP / background shell report is also pending
        │     ──▶ drain_if_idle() IMMEDIATELY (collects ALL ready reports across batches)
        │
        └── normal completion (completed, non-monitor, has spawn_message_id = B):
              query DB + live streams for sibling subagents where:
                parent_session_id == session_id
                AND role != Monitor
                AND spawn_message_id == B
                AND status == "running" (still active in streams or DB)
              │
              ├── sibling running count > 0
              │     ──▶ DEFER wakeup (report stays pending in DB; UI task panel shows completed)
              │         (ALSO check: does ANY OTHER batch B' already have pending reports
              │          with 0 running siblings? If yes, drain_if_idle() immediately!)
              │
              └── sibling running count == 0 (batch B is 100% settled!)
                    ──▶ drain_if_idle() IMMEDIATELY
                        (collects batch B + piggybacks any already-completed reports from other batches)
```

- **边界场景逐项核验**：
  1. **时段 a 派发 `{A1, A2}`（`msg_A`），时段 b 派发 `{B1, B2, B3}`（`msg_B`）**：
     - 若 `A1` 先完、`A2` 仍在跑：批次 `msg_A` 有 1 个 running 兄弟 → 暂缓；
     - 随后 `B1, B2, B3` 全完成：批次 `msg_B` 的 running 兄弟数为 `0` → **立即唤醒**，`collect_pending` 一次性投递 `B1 + B2 + B3 + A1`；
     - 之后 `A2` 完成：批次 `msg_A` 的 running 兄弟数为 `0` → 立即唤醒投递 `A2`。
  2. **手动 `close_agent` / 用户停止某个兄弟子代理**：
     - 停止/关闭一个子代理时，其状态离开 `running`；在关闭/停止回调末尾也调用一次 `drain_if_idle_if_batch_ready`，防止剩下的已完成兄弟永远没人唤醒（杜绝“最后一个未完成兄弟被取消后发生丢唤醒”）。
  3. **父会话忙转闲（`on_finish_ack` / `finish`）**：
     - 当父会话刚结束一轮变为空闲时，同样按上述分批判据检查：只有存在“已全齐的批次”或“立即唤醒类待投汇报”时才 `drain_if_idle`；避免父会话刚派发完 `A1/A2/A3` 结束 Turn 0 瞬间若 `A1` 已秒完就把 `A1` 单独唤醒。
  4. **单子代理场景**：同 `spawn_message_id` 只有它自己，完成时 running 兄弟数为 `0` → 零延迟立即唤醒，行为与现网完全一致。

---

## 3. 模块二：`ask` 工具字符上限调整（对齐主流 Agent）

### 3.1 现状与主流 Agent 对比

| 字段 | 现网 `lx` (`src/chat/tools/ask.rs`) | Claude Code (2026) | OpenCode (2026) | **本次调整后 `lx`** |
| :--- | :--- | :--- | :--- | :--- |
| `questions` 数量 | `1..=3` | `1..=4` | 无硬限 | **`1..=4`** |
| `options` 数量 | `0..=4` | `2..=4` | 无硬限 | **`0..=4`**（保留纯自由文本题） |
| `header` 字符数 | `12`（硬拒绝） | 无硬拒绝（文案软提示 12） | 无硬拒绝（文案软提示 30） | **`40`**（文案软提示 `<= 16 chars`，UI Tab 截断加 `…`） |
| `question` 字符数 | `500`（硬拒绝） | 无硬拒绝 | 无硬拒绝 | **`2000`** |
| `label` 字符数 | `80`（硬拒绝） | 无硬拒绝（软提示 1-5 words） | 无硬拒绝 | **`160`**（UI 自动折行，不截断） |
| `description` 字符数 | `200`（硬拒绝） | 无硬拒绝 | 无硬拒绝 | **`800`**（UI 自动折行） |
| `id` 字符数 | `64` | — | — | **`64`**（不变） |
| `preview` 单条字节 / 行数 / 单行字符 | `4096B` / `40行` / `400字符` | 无硬拒绝 | 无硬拒绝 | **`16384B` (16KiB) / `80行` / `500字符`** |
| `preview` 总字节 | `24576B` (24KiB) | 无硬拒绝 | 无硬拒绝 | **`65536B` (64KiB)** |
| 单题手写答案上限 | `8192B` | — | — | **`8192B`**（不变） |

### 3.2 涉及文件与关键代码

1. **`src/chat/tools/ask.rs`**（常量区 L20–42）：
```rust
/// 单次 `ask` 允许的最大题目数（对齐主流 Agent 1..=4）。
pub const MAX_ASK_QUESTIONS: usize = 4;
/// 单题允许的最大选项数（0 个选项表示纯自由文本题）。
pub const MAX_ASK_OPTIONS: usize = 4;
/// 题目短标签（tab header）安全字符上限；提示词软引导 <= 16 字符，UI 按显示宽度截断加 `…`。
pub const MAX_ASK_HEADER_CHARS: usize = 40;
/// 题干安全字符上限。
pub const MAX_ASK_QUESTION_CHARS: usize = 2000;
/// 选项标题安全字符上限；UI 支持自动折行。
pub const MAX_ASK_LABEL_CHARS: usize = 160;
/// 选项说明安全字符上限；UI 支持自动折行。
pub const MAX_ASK_DESC_CHARS: usize = 800;
/// 题目稳定 id 字符上限。
pub const MAX_ASK_ID_CHARS: usize = 64;
/// 单条 preview 最大 UTF-8 字节数（16 KiB）。
pub const MAX_ASK_PREVIEW_BYTES: usize = 16 * 1024;
/// 单条 preview 最大行数。
pub const MAX_ASK_PREVIEW_LINES: usize = 80;
/// 单条 preview 单行最大字符数。
pub const MAX_ASK_PREVIEW_LINE_CHARS: usize = 500;
/// 单次 `ask` 全部 preview 合计最大 UTF-8 字节数（64 KiB）。
pub const MAX_ASK_PREVIEW_TOTAL_BYTES: usize = 64 * 1024;
```
2. **`src/chat/tools/schema.rs`**（`ask` 工具描述 L120–131 与 `ask_parameters` L969–1036，全英文）：
   - 更新题目数描述 `1-4 questions`；
   - `header` 描述改为软引导 + 明确上限：`"Short tab label (recommended <= 16 characters, max 40; longer labels are ellipsized in the tab bar)."`；
   - `label` 描述改为：`"Concise option title (recommended <= 60 characters, max 160)."`；
   - `description` 描述改为：`"Explanation of trade-offs or implications (recommended <= 240 characters, max 800)."`；
   - `question` 描述同步引用 `MAX_ASK_QUESTION_CHARS`。
3. **`src/chat/prompt.rs`**（L170–173，全英文）：
   - 更新 `1-3` → `1-4` 题，保持“简洁但不必为了凑字数牺牲清晰度”的英文指引；
   - 注意核验系统提示总字节预算（`< 12 KiB` / 完整提示 `< 16 KiB`，且 `SystemPromptParts::split` 首段 `<= 2000` UTF-16 码元）。
4. **`src/chat/hybrid/acp/elicitation.rs`**：
   - `MAX_ELICITATION_HEADER_CHARS = 24` 与新 `MAX_ASK_HEADER_CHARS = 40` 完全兼容，无需下调。

---

## 4. 模块三：`ask` 底部交互面板布局重构（方案 B：紧凑单栏卡片流）

### 4.1 视觉目标与完整 ASCII 布局规范

针对当前 `ask` 面板贴行挤成文字墙、题干与选项无区分、`label` 单行截断、Tab 无已答状态、预览沉底等 5 处痛点，按已确认的 **方案 B（全宽单栏卡片流 + 焦点下挂带框预览）** 重构 `src/ui/main_content/lx/ask.rs` 与 `src/ui/main_content/lx/ask/render.rs`：

```text
─ Ask · Q2/3 ──────────────────────────────────────────────────────────
  ✓ 1 命令与范围   [ 2 交互界面形态 ]   ○ 3 投递后行为   Submit

  触发发送流程后，希望用居中模态弹窗还是停留在右侧 Prompt 的内联面板？

❯ 1. (•) 居中分步模态弹窗 (Recommended)
         复用 NewAgent 风格，宽约 58 列，支持搜索过滤与步骤回退。
         ┌ Preview ──────────────────────────────────────────────────┐
         │ ┌Send prompt to agent───────────────────────────────────┐ │
         │ │ Step 1/3: Agent   [lx] > Model > Target               │ │
         │ └───────────────────────────────────────────────────────┘ │

  2. ( ) 右侧 Prompt 内联多级 SlashPanel
         留在编辑区光标下方，通过多级列表逐级切换。
┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄┄
  ( ) Other...
───────────────────────────────────────────────────────────────────────
⇆ tab · 1-2 / ↑↓ select · ↵ confirm                          esc cancel
```

#### 特殊状态变体
1. **单题单选（无 Tab 行）**：
   - 顶线显示 `─ Ask ──────────`（或外部来源 `─ Ask · claude · 1/2 ──`）；省略 Tab 行与 Tab 下空行，直接进入加粗题干 → 空行 → 选项卡片流。
2. **纯自由文本题（0 选项）**：
   - 顶线 →（可选 Tab）→ 加粗题干 → 空行 → 无 `┄` 分隔线，直接展示 `> Type your answer…` 1–3 行软折行输入区 → 底线 → 底栏 `type answer · ↵ submit`。
3. **`Submit` 汇总确认页**：
   - 顶线显示 `─ Ask · Review ──────────`；
   - Tab 栏高亮 `Submit`；
   - 列表区按题逐块展示，题间留 1 空行：
     - 首行：`✓ 1. <header>`（已答 `style::accent()` + `style::strong()`）或 `○ 1. <header>`（未答 `style::warning()`/`style::muted()`）
     - 次行（缩进 3 列）：题干摘要（`style::muted()`，最多 1 行截断）
     - 答案行（缩进 3 列）：`→ <answers>`（`style::text()`，折行）或 `(no answer)`（`style::muted()`）。
4. **外部 Agent 来源或排队多条 `ask`**：
   - 直接嵌入顶线左侧与右侧，**不再额外占用 1 行 `header`**：
     - 左侧：`─ Ask · <provider · title> `（`Ask` 用 `style::border_title()`，来源名 `style::strong()`）
     - 右侧：` 1/N ─`（排队数 `> 1` 时显示，`style::muted()`）；单条多题时右侧/左侧显示 `Q2/3`。

### 4.2 关键几何与视觉元素详细规格

| 区块 | 高度规则 | 样式 Token & 细节 | 极矮窗格降级规则 |
| :--- | :--- | :--- | :--- |
| **1. Top Rule** | 恒 1 行 | `─` 为 `style::border_title()`；左侧嵌入 ` Ask · Q{cur}/{total} `（`Submit` 为 ` Ask · Review `，单题为 ` Ask `），外部来源追加 ` · {source}`，排队 `> 1` 时右端嵌 ` {1}/{queue_total} ` | 永远保留（宽度不足按右→左截断来源） |
| **2. Tabs 行** | `tab_len() > 1` 时 1 行，否则 0 行 | 每项格式：已答 `" ✓ {n} {short_header} "` / 未答 `" ○ {n} {short_header} "` / `Submit` `" Submit "`；`short_header` 封顶 **18 显示列**（超出截断加 `…`）；激活项用 `style::selected_item()`，已答未激活 `✓` 用 `style::accent()` + 文字 `style::text()`，未答用 `style::muted()`；总宽溢出时采用**横向滑窗居中当前 Tab**，左右端溢出时显示 `‹ ` / ` ›`（`style::muted()`），点击命中同步 | `available < 2` 时省略 |
| **3. Tab/Question 间距** | 正常 1 空行 | 纯空白行 | 剩余高度不足容纳全部选项+底栏时优先回收为 0 行 |
| **4. Question 题干** | 正常最多 **4 行**（`MAX_QUESTION_ROWS = 4`） | **`style::strong()`**（加粗白，彻底区别于选项），左缩进 2 列（与列表视觉对齐） | 先保留至少 1 行选项；空间紧张时压至 1–2 行，极矮窗格降为 0 行 |
| **5. Question/List 间距** | 正常 1 空行 | 纯空白行 | 空间紧张时回收为 0 行 |
| **6. 选项卡片流（统一可滚视口）** | 自适应，总面板高不超过 `70%` | 详见下述行模型 `RowKind`：前缀布局 `❯ 1. (•) `（宽 9 列：`ROW_PREFIX_NUMBERED = 9`：游标 2 + 编号 `1. ` 3 + 标记 `(•)` 3 + 空格 1；无选项纯自由文本为 2 列 `> `）；**`option.label` 完整软折行**（不再单行截断！首行在列 9 起排，续行同列 9 对齐，高亮项用 `style::accent()` 游标/标记 + `style::strong()` 标题，非高亮 `style::text()`）；`description` 缩进同列 9、`style::muted()` 完整折行；**相邻选项之间插 `RowKind::OptionGap`（1 空行）** | 高度紧张（总行数超可视区且需滚动）时保留选项间距以维持可读性，视口自带右缘 `▐` 滚动条 |
| **7. 焦点下挂带框 `Preview`** | 仅当前高亮选项有非空 `preview` 时渲染 | 紧跟该高亮选项最后一个描述行下方，缩进 9 列（与正文左缘对齐），宽取 `width - 9`（窄于 24 列时退回缩进 2 列）；顶框 `┌ Preview ───┐`、内容行 `│ <line> │`（复用 `diagram::render_preview_diagram` 两阶段框线闭合与配色）、底框 `└────────┘`；**完全移除 `(no preview)` 占位行**（无 preview 的选项不占任何预览空间） | 随选项区同一视口滚动；超长预览可自由用 `↑`/`↓`/`PageUp`/`PageDown`/滚轮浏览 |
| **8. `Other...` 分隔与行内输入** | 1 行 `┄` 细虚线（有预设选项时）+ 1–3 行 `Other` 输入区 | `┄` 铺满列表宽度用 `style::muted_on_border()`；`Other` 行首在列 2 对齐选项标记位置（无数字编号，列 0–1 为 `❯ `、列 2–4 为 `(•)`/`[x]` 或 `> `、正文在列 6 或列 9 对齐）；编辑态 1–3 行软折行滑窗 + 硬件光标 | 极矮时优先保证 `Other` 1 行可见 |
| **9. Bottom Rule + Footer** | 1 行细线 `─`（高度充裕时）+ 1 行底栏 | 底线 `─` 用 `style::muted_on_border()`；底栏左侧按模式展示键位提示（含 `1-N` 提示），右侧 `esc cancel` / `esc again to cancel`，均 `style::muted()` | 高度不足时先省底线 `─`，底栏永远保留 |

### 4.3 关键数据结构与核心函数设计

1. **`src/ui/main_content/lx/ask.rs` — 新 `RowKind` 与 Tab 滑窗**：
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowKind {
    /// 选项标题折行第 `line` 行（0 基）；`line == 0` 绘制游标 + 编号 + 单/多选标记。
    OptionLabel { index: usize, line: usize },
    /// 选项描述折行第 `line` 行（0 基）。
    OptionDesc { index: usize, line: usize },
    /// 当前高亮选项正下方的带框预览顶边 `┌ Preview ───┐`。
    PreviewTop { index: usize },
    /// 带框预览内容第 `line` 行 `│ ... │`。
    PreviewLine { index: usize, line: usize },
    /// 带框预览底边 `└────────┘`。
    PreviewBottom { index: usize },
    /// 相邻选项块之间的 1 行呼吸留白。
    OptionGap,
    /// 预设选项与 `Other...` 之间的轻虚线分隔 `┄┄┄`。
    OtherDivider,
    /// 原地 `Other...` 行（或 0 选项自由文本编辑框）第 `line` 行。
    Other { line: usize },
    /// `Submit` 汇总页：题目头 / 题干摘要 / 答案行 / 题间留白。
    ReviewHeader { index: usize },
    ReviewAnswer { index: usize, line: usize },
    ReviewGap,
}
```
2. **Tab 横向滑窗算法（`place_tabs`）**：
   - 计算所有 Tab 的显示项（含已答态：`ask.is_question_answered(i)` — 需在 `AskState` 暴露只读方法，判断 `selected[i]` 非空或 `custom_on[i]` 且草稿非空）；
   - 对每个 `question.header` 使用 `truncate_to_width(&q.header, MAX_TAB_HEADER_COLS)`（`MAX_TAB_HEADER_COLS = 18`），超出部分以 `…` 截断；
   - 若所有 Tab 总宽 ≤ `width`：从左依次摆放，间距 2 列；
   - 若总宽 > `width`：以当前激活 Tab（`active_tab_idx`）为中心向左右扩张，左右分别预留 2 列给 `‹ ` / ` ›` 指示符，确保当前激活 Tab 100% 完整可见且点击命中矩形与渲染完全一致！
3. **点击命中与编辑器宽同步**：
   - `RowKind::OptionLabel { index, .. }` / `OptionDesc { index, .. }` / `PreviewTop/PreviewLine/PreviewBottom { index }` 命中均映射为 `Some(AskHit::Option(index))`（点预览框不误触其他选项）；
   - `RowKind::OptionGap` / `OtherDivider` / `Review*` 命中为 `None`；
   - 同步更新 `src/tiling.rs:LX_ASK_EDITOR_INSET`（`Other` 行正文左缩进）以匹配新的列对齐常数，保证 `AskEditor` 折行宽度与 `ask_editor_cell_at` 鼠标定位光标完全一致。
4. **文案常量更新（`src/ui/text/agent.rs`）**：
   - 新增英文常量（遵循项目全英文 UI 规范）：
     - `ASK_TITLE = "Ask"`、`ASK_TITLE_REVIEW = "Review"`、`ASK_PREVIEW_TITLE = "Preview"`
     - `ASK_TAB_DONE = "✓"`、`ASK_TAB_TODO = "○"`
     - 更新底栏快捷键提示（有选项时包含数字提示，如 `"⇆ tab · 1-N / ↑↓ select · ↵ confirm"`，单题单选 `"1-N / ↑↓ select · ↵ submit"`）。
5. **同步更新 `docs/standards/tui-design-requirements.md`**：
   - 将 L132 的 `ask` 面板规范更新为方案 B（单栏卡片流 + 焦点下挂带框预览 + 无 `(no preview)` 占位）。

---

## 5. 模块四：Steer `Esc` 撤销失效、清回显与事后幽灵发送根治

### 5.1 完整根因链路还原

```text
[Client] User presses Enter while streaming
  ├── pending_steers.push(S1)             ──▶ len = 1
  ├── daemon_steer_ids.push(Some("steer-1")) ──▶ len = 1
  └── Effect::SubmitDaemonSteer("steer-1") ──▶ tokio::spawn(POST /api/sessions/{sid}/steer)
                                                   │
[Daemon Headless Engine] (50ms tick) ◀─────────────┘
  ├── state.daemon.connected == FALSE (headless AppState::standalone_lx!)
  ├── update::try_send(&mut state, pane)
  │     └── steer::try_submit():
  │           ├── pending_steers.push(S1)      ──▶ len = 1
  │           └── daemon_steer_ids.push(None)  ──▶ [None] (len = 1)   ◀── BUG POINT 1
  └── engine.rs:230-238:
        ├── pending_steers.len() > before (1 > 0)
        ├── while (1 + 1 < 1) skipped!
        └── daemon_steer_ids.push(Some("steer-1"))
                                               ──▶ [None, Some("steer-1")] (len = 2)  ◀── BUG POINT 2!

[Client] User presses Esc
  ├── steer::recall_last():
  │     ├── pending_steers.pop()  ──▶ 视觉上从 steer_strip 移除
  │     ├── import_full_text(S1)  ──▶ 此时其实已回显进输入框！
  │     └── Effect::CancelDaemonSteer("steer-1") ──▶ tokio::spawn(DELETE /steer/steer-1)
                                                          │
[Daemon Headless Engine] (50ms tick) ◀────────────────────┘
  ├── daemon_steer_ids.rposition("steer-1") ──▶ Some(idx = 1)
  ├── idx < pending_steers.len()  ──▶ 1 < 1 == FALSE!!  ◀── 必失败！
  └── reply(false) ──▶ HTTP 409 Conflict ("steer already delivered")
                             │
[Client] ◀───────────────────┘
  ├── DaemonClientEvent::SteerCancelRejected { recalled_text: S1 }
  ├── target.lx.input == recalled_text ──▶ target.lx.clear()  ◀── 清空了回显！
  └── Toast("Steer was already delivered")
        ... 几秒后到达 step boundary ...
[Daemon agent_loop]
  └── deliver() 消费仍留在 daemon pending_steers[0] 的 S1
        └── 写入 DB + 发给 LLM + 广播 TurnSegmentStarted ──▶ 幽灵消息出现在消息列表！
```

### 5.2 五点根治方案（主缺陷 + 全部次生竞态）

#### 根治 1：彻底消除 `daemon_steer_ids` 双重写入，维护 1:1 强不变量
- **文件**：`src/daemon/coordinator/engine.rs:226-240`、`src/app/update/chat/steer.rs:188-191`、`src/event/chat/steer.rs:315-318`
- **做法**：
  - 在 `engine.rs` 处理 `SteerCommand::Push { steer_id, text }` 时，`update::try_send(&mut state, pane)` 内部 `steer::try_submit` 已经把 `pending_steers` 推进了 1 格并往 `daemon_steer_ids` 推进了对应的 `None` 槽位。
  - 因此 `engine.rs` **绝不再 `push`**，而是**覆写最后一个元素**（并做长度断言与自愈对齐）：
```rust
// src/daemon/coordinator/engine.rs — SteerCommand::Push
if let Some(target) = state.pane_mut_anywhere(pane)
    && target.lx.chat.pending_steers.len() > before
{
    let expected_len = target.lx.chat.pending_steers.len();
    target.lx.chat.daemon_steer_ids.resize(expected_len, None);
    if let Some(last) = target.lx.chat.daemon_steer_ids.last_mut() {
        *last = steer_id;
    }
    debug_assert_eq!(
        target.lx.chat.daemon_steer_ids.len(),
        target.lx.chat.pending_steers.len()
    );
}
```
  - 同步检查 `SteerCommand::Cancel`（`engine.rs:243-265`）：移除 `idx` 后确保 `daemon_steer_ids.len() == pending_steers.len()`；
  - 同步检查 `src/event/chat/steer.rs:315-318`（`deliver`）：记录本次 `drain(..take)` 被消费掉的 `consumed_steer_ids: Vec<String>`（供下文根治 4 使用），并断言两向量等长。

#### 根治 2：`DaemonBridge` 按会话串行化 Steer HTTP 操作 + 未发即撤本地消解
- **文件**：`src/event/daemon.rs:284-334`
- **根因**：现网对 `SubmitDaemonSteer` 和 `CancelDaemonSteer` 各自独立 `tokio::spawn`，快速 `Enter → Esc` 时 `DELETE /steer/:id` 可能比 `POST /steer` 先到达 daemon，产生真竞态 409 并把已撤销的 steer 重新入队！
- **做法**：
  - 在 `DaemonBridge` 中增加按 `session_id` 索引的串行队列通道 `steer_workers: HashMap<String, mpsc::UnboundedSender<SteerOp>>`（或单个有序任务队列，按 `session_id` 顺序 await 执行）：
    - `SteerOp::Submit { pane, session_id, steer_id, text }`
    - `SteerOp::Cancel { pane, session_id, steer_id, recalled_text }`
  - 更进一步：worker 每次取出一批待发操作时，如果队头 `Submit(id)` 尚未发出且队列后面已经存在同 `id` 的 `Cancel(id)`，可以直接**本地抵消**（两者都无需发 HTTP），彻底零延迟、零竞态！
  - 若 `Submit(id)` 已在途，worker 严格等待 `POST` 完成后再发 `DELETE`，确保 daemon 先收到 `Push` 再收到 `Cancel`。

#### 根治 3：消除 Daemon Engine 的 50ms 轮询窗口
- **文件**：`src/daemon/coordinator/engine.rs`、`src/daemon/coordinator.rs`
- **根因**：`engine.rs:125, 216-268` 只在 50ms `tick` 时排空 `steer_rxs`，而 `agent_loop` 的 `HasPendingSteers` / `SteerInputs` 在 `ev_rx.recv()` 立即触发；用户按下 `Esc` 后即使 HTTP 已到 coordinator，最多仍要等 50ms 才被 engine 处理，期间 `agent_loop` 可能抢先拿走该 steer！
- **做法**：
  1. 在 `SessionCoordinator` 投递 `SteerCommand`（`Push` / `Cancel`）时，通过共享 `Arc<tokio::sync::Notify>`（`steer_notify`）立即唤醒 `run_engine_loop` 的 `tokio::select!` 分支（不再干等 50ms tick）；
  2. 在 `handle_engine_event` 处理 `AppEvent::AgentHost(AgentHostEvent::HasPendingSteers | SteerInputs)` **之前**，先同步执行一次 `drain_steer_commands(...)` 把所有已到达的 `Push`/`Cancel` 全部落账，再让 `agent_loop` 检查/取走 `pending_steers`！这两步结合，从根本上消灭 `Esc` 撤销与 `SteerInputs` 投递之间的时间窗口竞态。

#### 根治 4：`TurnSegmentStarted` 按 `consumed_steer_ids` 精确扣减客户端队列
- **文件**：
  - `src/daemon/protocol.rs`（`DaemonEvent::TurnSegmentStarted` 增加 `#[serde(default)] pub consumed_steer_ids: Vec<String>`）
  - `src/daemon/coordinator.rs` & `src/daemon/coordinator/engine.rs`（`deliver` 消耗后透传精确 ID 列表）
  - `src/app/update/chat/daemon.rs:567-578`（优先按 `consumed_steer_ids` 精准移除客户端对应槽位；若为空再兼容旧计数扣减）
- **收益**：即便极端情况下发生“用户本地已撤 S1 并新排 S2，同时 daemon 刚好已投递 S1”的真实边界竞态，客户端收到 `TurnSegmentStarted(consumed_steer_ids = ["steer-1"])` 时不会误删尚未投递的 `S2`！

#### 根治 5：边角状态清理补齐
- `src/app/update/chat/steer.rs:373-392`（`discard_for_session_change`）：同步清空 `daemon_steer_ids` 与 `daemon_accepted_steers`；
- `src/app/update/chat/steer.rs:234-245`（`recall_last`）：即使 `state.daemon.connected` 瞬时重连抖动，只要 `steer_id.is_some()` 且会话曾受 daemon 托管（`daemon.enabled`），仍发出 `Effect::CancelDaemonSteer`（由 `DaemonBridge` 串行队列尝试投递，失败时安全降级），避免断线重连瞬间静默跳过取消。

---

## 6. 模块五：`Build Approval` 添加压缩上下文并按计划执行（参考 Claude Code）

### 6.1 交互形态与动态排序（对齐 D6）

#### 1) 标准 `Build Approval` 面板（`/build` 或 `request_build` 触发）

- 上下文占用百分比由 `lx.chat.context_used_percent()` 计算（`status.input_tokens * 100 / status.context_limit`，钳位 `0..=100`；任一缺失返回 `None`）。
- 阈值常量：`pub const BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT: u8 = 40;`。
- **场景 A：上下文占用 `>= 40%`（如 `sess-18f3249e87a2c500-0` 达 196k / 78%）——压缩项动态置顶为第 1 项（默认高亮）**：
```text
┌─ Build Approval ────────────────────────── 2 docs · v:f0241a91 ─┐
│ plan  Prompt /send 斜杠命令设计与任务拆解                        │
│ docs  docs/feature/prompt-send-slash-command/design.md, ...      │
│ ──────────────────────────────────────────────────────────────── │
│ ❯ Compact context (78% used) and build                           │
│     Summarize plan conversation, then implement the reviewed plan│
│   Approve and build                                              │
│     Keep current context and implement the reviewed plan         │
│   Request changes                                                │
│     Stay in Plan mode and provide revision feedback              │
│   Stay in plan                                                   │
│     Close review panel and remain in Plan mode                   │
└──────────────────────────────────────────────────────────────────┘
```
- **场景 B：上下文占用 `< 40%` 或无百分比读数——`Approve and build` 排第 1 项（默认高亮），压缩项排第 2 项**：
  1. `Approve and build` — `"Keep current context and implement the reviewed plan"`
  2. `Compact context (18% used) and build`（无百分比时 `"Compact context and build"`）— `"Summarize plan conversation, then implement the reviewed plan"`
  3. `Request changes`
  4. `Stay in plan`

#### 2) 带草稿拦截弹窗（`for_review_with_draft`，用户在待审态输入消息按回车）
- 同样按 `used_percent >= Some(40)` 动态排序：
  - `Compact context (XX% used) and build with message` — `"Summarize plan conversation, then implement with your message"`
  - `Approve and build with message` — `"Keep current context and implement with your message"`
  - `Send as plan feedback`
  - `Stay in plan`

#### 3) 空白 Plan 退出面板（`for_empty_plan`）
- 无计划可实施，保持原 2 项不变（`Return to build without starting work` / `Stay in plan`）。

### 6.2 事务化状态机与失败回滚设计（Fail-Closed）

```text
User selects CompactAndBuild / CompactAndBuildWithDraft
  │
  ▼ [app/update/chat/work_mode.rs]
  ├── Validate pane idle (not busy / not already compacting / no running shell)
  ├── Close BuildReview panel
  └── Emit Effect::ResolveBuildReview {
        decision: CompactAndBuild | CompactAndBuildWithMessage { message }, ...
      }
  │
  ▼ [event/chat/work_mode.rs :: resolve_build_review]
  ├── Step 1 (Fail-Closed Pre-Check BEFORE wasting LLM compact):
  │     • load_pending_build_review(session_id, epoch)
  │     • If ReviewBody::Documents: verify_bound_documents(&root, &rels)
  │       SHA-256 mismatch / missing cwd ──▶ invalidate & show stale toast, STAY IN PLAN!
  │     • Snapshot `PendingBuildAfterCompact { pane, session_id, request_id, epoch,
  │         content_version, operation_id, review_title, review_body, custom_message }`
  │
  ├── Step 2 (Trigger Compact while STILL in Plan mode):
  │     • Store `PendingBuildAfterCompact` on `pane.lx.pending_build_after_compact`
  │       (keyed by compact `operation_id`)
  │     • Trigger existing `compact_command` / `Effect::ExecuteCompact(CompactRequest)`
  │       (if model missing / nothing to compact pre-check ──▶ jump directly to Step 3!)
  │
  ▼ [event/chat/compact.rs :: handle_compact_finished]
  ├── Always run normal `on_compact_finished` (updates checkpoints, revision, context tokens)
  ├── Check `pane.lx.take_pending_build_after_compact(compact_operation_id)`:
  │     │
  │     ├── Outcome::Succeeded OR Outcome::Empty (too short to compact → lossless fallback):
  │     │     └── Step 3: Call `finalize_approve_and_build(...)`:
  │     │           • Re-verify bound docs SHA-256 (guards against file edit during compact!)
  │     │           • DB transactional `approve_build_review(...)` (Plan → Build, epoch+1)
  │     │           • `sync_work_mode_across_panes` + `Effect::NotifyDaemonWorkModeSync`
  │     │           • Show lx toast ("Compacted & approved — switched to Build mode")
  │     │           • Build explicit plan handoff prompt (see 6.3) & call `update::try_send`
  │     │
  │     └── Outcome::Failed / Cancelled / Session switched / Pane closed:
  │           • Clear `pending_build_after_compact`
  │           • STAY IN PLAN mode; `pending_build_review` remains intact for retry
  │           • Show lx warning/danger toast explaining compact failed
```

### 6.3 显式计划交接提示词（Plan Handoff Prompt — 全英文）

现网 `src/event/chat/work_mode.rs:294` 仅发固定文本 `"Approved. Proceed with implementing the reviewed plan in Build mode."`，且批准后已清空 `plan_bound_docs`——压缩上下文后模型极易遗忘文档精确路径或审定提案细节。

本次为 **`ApproveAndBuild`、`ApproveAndBuildWithMessage`、`CompactAndBuild`、`CompactAndBuildWithMessage` 四条批准路径统一构造显式计划交接提示词**（独立纯函数 `build_approved_execution_prompt` 放在 `src/chat/work_mode.rs`，全英文，遵循 `AGENTS.md`）：

```rust
// src/chat/work_mode.rs
/// 构造审批通过后的 Build 实施首轮指令（显式携带已审定计划文档路径或提案正文）。
pub fn build_approved_execution_prompt(
    title: &str,
    body: &ReviewBody,
    content_version: &str,
    custom_message: Option<&str>,
    compacted: bool,
) -> String {
    let short_ver: String = content_version.chars().take(8).collect();
    let mut lines = Vec::new();
    if compacted {
        lines.push(
            "Approved after compacting context. Switch to Build mode and implement the reviewed plan."
                .to_string(),
        );
    } else {
        lines.push(
            "Approved. Proceed with implementing the reviewed plan in Build mode.".to_string(),
        );
    }
    let clean_title = title.trim();
    if !clean_title.is_empty() {
        lines.push(format!("Reviewed plan title: {clean_title} (v:{short_ver})"));
    }
    match body {
        ReviewBody::Documents { files } => {
            lines.push("Reviewed plan documents (read and follow these files as the source of truth):".to_string());
            for file in files {
                lines.push(format!("- {}", file.path));
            }
        }
        ReviewBody::Proposal { text } => {
            lines.push("Reviewed plan proposal:".to_string());
            lines.push(text.trim().to_string());
        }
    }
    if let Some(msg) = custom_message.map(str::trim).filter(|s| !s.is_empty()) {
        lines.push(String::new());
        lines.push(format!("Additional user instructions:\n{msg}"));
    }
    lines.join("\n")
}
```

- **长度与安全检查**：
  - 文档模式仅列出相对路径（极短，稳定可控）；
  - 提案模式若 `text` 极长导致整体超出 `MAX_MESSAGE_BYTES`，做安全截断保护（不过 `request_build` 提案本身已有上限）。
- **草稿保护**：
  - `ApproveAndBuild` / `CompactAndBuild`（无草稿变体）在调用 `update::try_send` 前暂存用户输入框中可能存在的无关草稿，发完后原样恢复（沿用现网 `src/event/chat/work_mode.rs:285-302` 的保护语义）；
  - `CompactAndBuildWithMessage` 在触发压缩时就已冻结并清空草稿（若压缩失败则将冻结草稿安全还原回输入框，或避免误丢用户输入：仅当 `target.lx.input.is_empty()` 时还原冻结草稿并 toast 提醒！）。
- **Daemon 协同**：
  - `/compact` 与 `ResolveBuildReview` 均由客户端事件循环驱动写库并通过 `Effect::NotifyDaemonWorkModeSync` 同步给 daemon；随后 `update::try_send` 走正常发送管线（在 daemon 模式下 `handle_start_turn` 会从 SQLite 重新读取最新 `compact_checkpoint` 与权威 `work_mode = Build`，天然无缝衔接！）。

### 6.4 关键类型变更清单

1. **`src/chat/work_mode.rs`**：
   - `BuildReviewDecision` 新增 `CompactAndBuild`、`CompactAndBuildWithMessage { message: String }`；
   - 新增纯函数 `build_approved_execution_prompt(...)`。
2. **`src/app/state/lx/chat/usage.rs`**：
   - 新增 `LxChat::context_used_percent(&self) -> Option<u8>`。
3. **`src/app/state/lx/work_mode.rs`**：
   - `BuildReviewOption.label`: `&'static str` → `String`（支持动态嵌入 `(XX% used)`）；
   - `BuildReviewOptionKind` 新增 `CompactAndBuild`、`CompactAndBuildWithDraft`；
   - 新增 `BUILD_REVIEW_COMPACT_RECOMMEND_PERCENT: u8 = 40`；
   - `BuildReviewPanel::for_review_with_usage(req, used_percent: Option<u8>)` 与 `for_review_with_draft_and_usage(req, used_percent: Option<u8>)`（旧 `for_review` / `for_review_with_draft` 委托传入 `None` 保持测试兼容）；
   - 新增 `PendingBuildAfterCompact` 状态结构体，挂载在 `Lx`（`src/app/state/lx.rs`），会话切换或 `/new` 时清空。
4. **`src/ui/text/work_mode.rs`**（全英文文案）：
   - `LX_BUILD_REVIEW_COMPACT_PREFIX = "Compact context"`
   - `LX_BUILD_REVIEW_COMPACT_SUFFIX = "and build"`
   - `LX_BUILD_REVIEW_COMPACT_WITH_MSG_SUFFIX = "and build with message"`
   - `LX_BUILD_REVIEW_COMPACT_DESC = "Summarize plan conversation, then implement the reviewed plan"`
   - `LX_BUILD_REVIEW_COMPACT_WITH_MSG_DESC = "Summarize plan conversation, then implement with your message"`
   - `LX_BUILD_REVIEW_APPROVE_DESC = "Keep current context and implement the reviewed plan"`
   - `LX_WORK_MODE_COMPACT_APPROVED_BUILD = "Compacted & approved — switched to Build mode"`
   - `LX_WORK_MODE_COMPACT_FAILED_STAY_PLAN = "Compaction failed — staying in Plan mode"`
5. **`src/ui/main_content/lx/slash.rs`**：
   - `BuildReview` 渲染处改为读取 `&option.label`（`String` 引用，兼容 `CommandPanelItem`）。
6. **`src/app/update/chat/work_mode.rs`**：
   - 所有构造 `BuildReviewPanel::for_review` / `for_review_with_draft` 的入口（含 `apply_build_command`、拦截手动发送、`request_build` 弹窗打开、`daemon` 投影重连打开）统一传入 `target.lx.chat.context_used_percent()`；
   - `apply_build_review_enter` 路由 `CompactAndBuild` / `CompactAndBuildWithDraft`。
7. **`src/event/chat/work_mode.rs` & `src/event/chat/compact.rs`**：
   - 抽取共享 `finalize_approve_and_build(...)` 供即时批准与压缩后回调复用；
   - `handle_compact_finished` 在 `on_compact_finished` 之后检查并推进 `pending_build_after_compact`。

---

## 7. 边界、兼容、风险与测试策略

### 7.1 跨模块边界与不变量检查

- **DB Schema**：**零 Schema 迁移**（不递增 `SCHEMA_VERSION`，全部复用现有表列 `agent_turn_file_scope`、`agent_message` usage 列、`agent_subagent.spawn_message_id`、`agent_compact_checkpoint`、`agent_build_review`）。
- **Protocol 兼容**：`DaemonEvent::TurnSegmentStarted` 的新字段 `consumed_steer_ids: Vec<String>` 标记 `#[serde(default)]`，保持前向/后向 JSON 兼容。
- **Toast 归属规范**：所有新增反馈均发生在 `lx` 窗格内且无居中模态打开，统一使用 `update::show_lx_toast(state, pane, ...)` 落入 `pane.lx.toast`，绝不写全局 `AppState.toast`。
- **测试组织规范**：全部新增单元测试写在外部 `tests.rs` 或 `tests/<topic>.rs`，严禁在实现文件内联 `#[cfg(test)] mod tests { ... }`；生产代码严禁 `unwrap()` / `expect()`。

### 7.2 潜在风险与缓解

| 风险点 | 缓解措施 |
| :--- | :--- |
| `CompactAndBuild` 执行压缩期间（可能耗时 10–30s），用户在磁盘修改了 `design.md`/`task.md` 或切走了会话 | 压缩完成后在 `finalize_approve_and_build` **二次核验** `session_id` 匹配 + `verify_bound_documents` SHA-256 一致，不一致则 Fail-Closed 留在 Plan 并弹 stale toast |
| `CompactAndBuild` 在极短 Plan 会话触发 `CompactOutcome::Empty` | `handle_compact_finished` 将 `CompactOutcome::Empty` 视为无损可继续，直接推进 `finalize_approve_and_build`（并标 `compacted = false`） |
| 某批次子代理中最后一个运行中兄弟被用户手动停止/关闭，导致已完成兄弟无人唤醒 | 在子代理手动停止与 `close_agent` 结算路径末尾同步触发批次唤醒检查 |
| `ask` 面板 `label` 改为多行折行后，鼠标点击或 `Other` 编辑器行号偏移 | 所有命中（`hit`、`ask_editor_cell_at`、`ask_editor_drag_cell_at`）统一派生自同一个 `AskLayout::compute`，并补齐长折行标签 + 预览展开态的鼠标定位回归测试 |
| `DaemonBridge` 串行队列在 daemon 断连/重启时堆积 | 会话结束或断开时清理该会话 worker，HTTP 失败按既有 `SteerSubmitFailed` / `SteerCancelRejected` 上报，不阻塞其他会话 |

### 7.4 后续实测演进与架构同步（增补记录）

在 Phase 1–6 交付后，基于真实开发测试会话（`sess-18f33173d36a8770-1c`、`sess-18f33445b3f6bad8-e4`、`sess-18f334f23c485c28-37f`、`sess-18f33aee68f85320-0`）完成了以下增补演进：

1. **子代理 `follow_up_subagents` 与空闲/忙碌统一屏障**：新增 `ChatStreams.follow_up_subagents` 严格区分真实续跑（`!is_new_agent`）与初始 `spawn`（`resumed_subagents`），并让忙碌态步边界（`has_pending_for_session` / `steer::deliver`）与空闲唤醒（`drain_if_idle`）共用同一套按 `spawn_message_id` 的分批屏障。
2. **Worktree MCP 有效根绑定、`merge_monotonic` 与 `3000ms` 预算**：`pending_wait_spec_for_snapshot` 严格绑定解析后的有效根 `snapshot.project()`（linked worktree 无独立 `.mcp.json` 时继承主仓快照）；新增 `McpToolSnapshot::merge_monotonic` 禁止局部或跨根快照覆盖已有已就绪 server；将 `COLD_START_WAIT_BUDGET` 提升至 `3000ms` 覆盖 `npx` 型 MCP 冷启动。
3. **Plan 模式 `<plan_mode>` 上下文注入与 Plan 内 `enter_plan` 绑定文档**：
   - `stream_start.rs` 在 `WorkMode::Plan` 时向 `<runtime_context>` 注入 `render_plan_mode_context(&plan_bound_docs)`（明确只读边界、已绑定文档与 `request_build` 闭环），并抑制 Build 专属的 `executor`/`monitor` 委派引导；
   - Plan 模式下保留 `enter_plan` 工具并允许通过 `merge_bound_docs` 追加绑定 `.md`/`.txt` 文档，绑定成功后当步通过 `ensure_plan_bound_write_tools` 立即恢复 `write` + `edit`/`apply_patch`；
   - 清除 `src/chat/tools/output/subagent.rs` 残留的 `wait_agent` 误导文案，更新 `LX_SYSTEM_PROMPT`（`PROMPT_VERSION = "lx-26"`）修正 `Layout sketches` 框线范例与 `ask` Markdown 预览说明。
4. **`ask` 校验与全宽面板定版**：
   - `id` 与 `option.description` 改为可选，移除紧字符/行列数硬拒绝，保留结构校验与防 DoS 字节上限（`16KiB / 64KiB`）；
   - 面板采用无机械字段前缀的全宽选项列表 + 底部独立可滚 `─ Preview ───` Markdown 预览区（`markdown_render::render_wrapped`，高度上限 `80%`，独立 `AskWheelZone::Preview` 滚轮与 `preview_scroll`）。
5. **Plan → Build `◆ Build approved` 系统事件卡片**：
   - `build_approved_execution_prompt` 输出以 `<build_approved version="..." [compacted="true"]>...</build_approved>` 系统标签包裹（零 Schema 迁移），批准切 Build 走 `try_send_synthetic`（不入 `prompt_history`、不入 `/fork`）；
   - 历史区由 `src/ui/main_content/lx/history/build_approved.rs` 渲染为可折叠 `◆ Build approved` `SystemCard`（`MessageRows.is_user = false`，不画 `> ` 用户气泡、不被置顶行钉住）。
6. **Review 缺陷跟踪**：所有代码审查发现的 P1–P3 问题均已归档至 [`review.md`](./review.md) 并纳入 [`task.md`](./task.md) Phase 7 执行修复。

### 7.3 验证标准

- 针对各模块先写复现/契约单测，再改代码，覆盖全部模块与 `review.md` 缺陷修复（详见 [`task.md`](./task.md)）；
- 修改完成后执行：
  1. `cargo fmt --check`
  2. `cargo clippy --all-targets -- -D warnings`
  3. 精准模块 `cargo test` 回归测试
  4. 用户运行 `cargo run` 交互验证 `ask` 全宽布局 + 底部 Markdown 预览、Steer `Esc` 撤销、Plan 内绑定文档及 `◆ Build approved` 卡片。
