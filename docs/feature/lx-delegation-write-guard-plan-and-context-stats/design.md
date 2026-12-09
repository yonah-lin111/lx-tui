# `lx` 委派等待对齐、写前智能识别、`plan`/工具流式渲染与上下文统计修复设计文档

> 状态：**已完成编码与定向/clippy 验证（工作区分支 `feat/lx-delegation-write-guard-plan-and-context-stats`，待用户确认是否合并）**
> 关联任务清单：[task.md](task.md)
> 目标目录：`docs/feature/lx-delegation-write-guard-plan-and-context-stats/`
> 取证基线：当前 `dev` 分支源码（`codegraph` + `codebase-memory-mcp` 检索与直读核验）

---

## 1. 背景与四大问题根因取证

本次改造覆盖 `lx` 聊天与工具执行链路的四个紧密关联痛点：

### 1.1 痛点一：`external`（`hybrid_agent`）与 `subagent` 委派及等待逻辑不对齐
- **现状对比**：
  - **`subagent`**（8 个独立工具，暴露于 `Main` / `HybridMain` / `ExecMain` / `ExecutorCoordinator`）：
    - `runner::spawn`（`src/event/chat/subagent/runner.rs:28`）在事件循环内同步创建子会话并立即返回 `SubagentOutcome::Spawned`；
    - 采用**推送自动唤醒（Push）+ 可选同步等待（Pull）**双轨制：`finish_subagent_with_billing`（`src/event/chat/subagent/settle.rs:43`）完成后若父会话空闲，通过 `drain_reports_with_streams`（`settle.rs:468`）拼装 `[local runtime] subagent reports:` + `Background subagents still running:` 并自动发起父回合续跑；
    - `wait_agent`（`src/event/chat/subagent/wait.rs:20`）在 `WaitMode::All` 下遇到任一目标进入 `failed` 终态立即提前唤醒（`L148`），并订阅 `streams.subscribe_user_stop()`（`L199`）使用户停止的目标立即结算。
  - **`external` / `hybrid_agent`**（1 个多路复用工具，仅暴露于 `ToolSurface::HybridMain`）：
    - `spawn_resume::spawn`（`src/event/chat/hybrid/spawn_resume.rs:37`）异步 `tokio::spawn` 执行 `prepare_new_acp_session`（`AcpClientPool` 建连、`initialize`、`session/new`），`SpawnReady` 后才返回 `HybridOutcome::Spawned` 并启动 `session/prompt`；
    - **纯拉取（Pull-only）**：`handle_turn_finished`（`src/event/chat/hybrid/stream.rs:277`）仅将实例置为 `Idle`（成功）或 `Failed`（失败移除并放入 `undelivered_terminal_runs`）、更新 `external_runs` 表、置 `handle.done` 并广播 UI 更新，**没有自动唤醒空闲父会话的机制**；`HybridOutcome::Spawned` / `InputSent`（`src/chat/hybrid/outcome.rs:280-291`）甚至显式要求模型必须再调 `hybrid_agent(action="wait")`；
    - `hybrid::wait`（`src/event/chat/hybrid/wait.rs:43`）保留了外部审批/提问期间暂停超时倒计时的 `sleep_with_pause`（`L529`），但 `WaitMode::All` 下不会因单个外部代理失败而提前唤醒，也未订阅 `user_stop` 广播。
- **架构可行性**：
  - `ExternalRunHandle`（`src/event/chat/hybrid/mod.rs:183`）已具备 `wait_result_delivered`、`last_report`、`parent_pane`、`parent_session` 及 `streams.hybrid.undelivered_terminal_runs`，`HybridToolDetailView` 与 UI 卡片（`src/ui/main_content/lx/history/tool/hybrid.rs`）已镜像 `subagent.rs`。在不强拆 `hybrid_agent` 工具、不合并 `subagents`/`external_runs` DB 表、不丢失 `AcpClientPool` 与 `sleep_with_pause` 的前提下，完全可以对齐核心委派等待语义。

### 1.2 痛点二：写工具前强制要求先调 `read` 的死设置
- **现状**（`src/chat/tools/read_version.rs` + `write.rs` + `edit.rs` + `edit/replace.rs`）：
  - **新建文件**（目标不存在）已通过 `require_missing` 豁免；
  - **已存在文件**：无论 `write`（整文件覆写）还是 `edit` / `apply_patch`（局部替换），只要当前进程内存 `ReadRegistry` 中没有该规范路径的记录，即无条件报 `ToolErrorCode::StaleRead`（`"has no recorded read version; read it first, then retry the write"`）。
  - **痛点**：① `edit` / `apply_patch` 已要求 `old_string` / patch 上下文精确匹配，本身就是文件内容已知证明，却仍被未 `read` 硬拦截；② 用户通过 `@filepath` 附件注入内容、模型通过 `search` 命中过、或 `/resume` / 重启恢复历史会话（`ReadRegistry` 仅存进程内存，重启即空）后，仍强制再调一轮 `read`；③ 对比主流 coding agent：`opencode-v2` / `codex-main` / `oh-my-pi-main` 均不做硬性 `read`-before-`write` 阻塞，`oh-my-pi` 额外拦截把 `read` 选择器（如 `foo.rs:1-20`）误传给 `write` 的误操作；`openclaude-main` 仅对覆盖已有文件的 `FileWriteTool` 保留守卫。

### 1.3 痛点三：`plan`（及 `ask` 等工具）等待期无提醒、直接展示裸 JSON 再渲染
- **现状取证**：
  - **`update_plan`**：`ToolDetailView::Plan` 仅在 `finish_tool`（`src/event/chat/tool_calls.rs:421`）或历史重载时构建；在 `InputStreaming | Pending | Running` 期间 `call.detail` 为 `None`，`tool.rs` 与 `group.rs` 落入 `file_summary.rs`。此时 `file_summary::title_status` 返回 `None`（标题只有裸 `■ Plan`，无任何等待提醒），且 `other_param_nodes`（`file_summary.rs:705`）调用 `compact_arguments_fallback` 把半截或完整参数 JSON（`{"plan":[...]}`）直接绘制成树体，直到结算才突变为步骤列表。
  - **全工具排查发现的同类渲染缺陷**：
    1. **`ask`（完全同款 Bug）**：`ask.rs:82-94` 已实现 `status_of` 在 `InputStreaming | Pending | Running` 返回 `"waiting for you"`，注释也明确写明「运行中只写 `waiting for you`，不解析、不猜题数」；但 `tool.rs:161` 只特判了 `None if call.name == "change_directory"`，漏了 `ask`，导致等待用户回答时同样跌入 `file_summary.rs` 暴露裸 JSON（`{"questions":[...]}`）；
    2. **`web_search` / 8 个 `subagent` 工具 / `hybrid_agent`**：它们在 `accept_arguments`（进入 `Pending`/`Running`）才生成 `detail`，而在 `InputStreaming` 接收流式参数阶段 `detail` 为 `None`，同样会落入 `compact_arguments_fallback` 短暂闪烁半截裸 JSON。

### 1.4 痛点四：`lx` 输入框下方上下文统计异常（第一轮 QA 不显示 & 自动更新缺失）
- **现状取证**：
  - 显示位置：`src/ui/main_content/lx.rs:299-304` 调用 `status::render_with_openclaw`，`status.rs:455-465` (`context_text`) 格式化为 `258.7k(26%)`。
  - **四重根因**：
    1. **Daemon 模式（Native/Hybrid 默认路径）流式与工具循环完全丢弃上下文用量**：`DaemonEvent`（`src/daemon/protocol.rs:280-365`）没有任何携带 `input_tokens` / `context_tokens` 的事件；`engine.rs:693-701` 收到 `ChatDelta::Usage` 时丢弃 `input`/`cache_read`/`cache_write`，只发 `LoadingPhaseUpdated { output_tokens }`，而 `daemon.rs:468-479` 仅更新 `phase_label`，完全不动 `LxChat.context_tokens`。这导致**整个第一轮 QA 期间**（含多步工具调用）`context_tokens` 恒为 `None`（完全不显示），第二轮起全程滞留在上一轮旧值，不会自动更新；
    2. **Daemon 结算事件 `SessionExecutionSettled`（`src/app/update/chat/daemon.rs:577-625`）漏算**：写入 `msg.input_tokens`/`msg.output_tokens` 后直接调用 `super::refresh_lx_status`（`L617`），**漏调 `target.lx.chat.recompute_context_tokens(&target.lx.compact)`**，全靠后续 `Effect::LoadChatSession`（`L619`）重算（若存在排队消息/steer 触发 `is_busy()`，则 `on_session_loaded_full` 在 `session.rs:440-450` 直接早退跳过，导致首轮结束后仍不显示）；此外 `LiveTurnSnapshot`（`protocol.rs:180`）也未携带 `context_tokens`，断线重连/中途挂载无法还原；
    3. **进程内模式 `on_stream_finished`（`src/app/update/chat/mod.rs:858-908`）延迟刷新**：在 `L859` 设置 `target.lx.chat.context_tokens = Some(context)` 后未调用 `refresh_lx_status`，若供应商只在终态返回 usage，需拖到 `on_finish_ack` 才更新状态栏；
    4. **`status.rs:455` 缺失 `context_limit` 时整段隐藏**：当 `input_tokens > 0` 但自定义/中转模型未配置 `limit.context`（`None` 或 `0`）时，`context_text` 返回 `None` 导致整段隐藏。

---

## 2. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属模块 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | `hybrid_agent` / `subagent` | **对齐范围与等待模型** | **选 A**：保持 `hybrid_agent` 单工具、ACP 进程池（`AcpClientPool`）与 `external_runs` 表结构，对齐核心委派与等待语义：① 新增 `drain_external_reports` 在外部代理完成后且父会话空闲时自动唤醒主 Agent（附带运行中外部代理与子代理清单），更新 `HybridOutcome`/`schema` 提示可结束本轮暂停等待；② `hybrid::wait` 对齐 `WaitMode::All` 单目标失败早唤醒与 `user_stop` 广播中止，保留 `sleep_with_pause` | 不拆分 `hybrid_agent` 为 8 个工具；不改 `SCHEMA_VERSION`；重启加载历史会话严格静默，绝不自动唤醒 |
| Q2 | `chat/tools` | **写前必读智能识别（A2）** | **选 A2**：① `edit` / `apply_patch` 取消「必须先 `read`」硬拦截（`old_string`/patch 本身校验原文），保留「若 `ReadRegistry` 已有记录（或显式传 `read_version`）且磁盘外部变更则报 `StaleRead`」的并发防覆盖保护；② `write` 覆盖已存在文件时智能放行：目标不存在/0 字节空文件、本会话或 `/resume` 历史曾 `read`/`edit`/`write`、本会话或历史曾 `@filepath` 附件引用、本会话曾 `search` 命中；仅对完全未接触过的非空已存在文件仍拦截并提示先 `read` 或改用 `edit`；同时补充误传 `path:1-20` 选择器拦截 | 保留 `ReadRegistry` 的 CAS 外部篡改检测（已读过后外部改盘必拦）；全部报错全英文；不改变新建文件直接放行规则 |
| Q3 | `ui/main_content/lx/history` | **`plan` 等工具等待渲染与屏蔽裸 JSON** | **选 A**：① `update_plan` 在 `InputStreaming \| Pending \| Running` 且未结算时直走 `plan` 渲染器，标题显示等待状态（`receiving input` / `pending` / `running`），正文仅保留等待态、不渲染裸 JSON；② `ask` 补齐 `tool.rs` `None if call.name == "ask"` 分派，恢复 `■ Ask · waiting for you`；③ `web_search` / `subagent` / `hybrid_agent` 在 `InputStreaming` 期间同样屏蔽 `compact_arguments_fallback` 裸 JSON，展示动词 + `receiving input` | `rows` 与 `draw` 严格同源；遵循 `lx-message-block-display.md` 字形与颜色冻结规范；同步支持快照合并组中的等待态 |
| Q4 | `daemon` / `app` / `ui` | **上下文统计第一轮显示与自动更新** | **选 A**：① `DaemonEvent` 新增 `ContextUsageUpdated`（及 `LiveTurnSnapshot` 新增 `context_tokens`，均带 `#[serde(default)]` 兼容），每次 `ChatDelta::Usage` 实时同步至 TUI 刷新状态栏；② 修复 `SessionExecutionSettled` 写入 token 后立即调 `recompute_context_tokens` + `refresh_lx_status`，修复进程内 `on_stream_finished` 立即调 `refresh_lx_status`；③ 当 `input_tokens > 0` 但 `context_limit` 缺失或为 `0` 时，降级展示绝对 token 数（如 `12.3k` 不带 `(%)`） | 保持「上下文占用只认最后一次模型响应 `input + output`，不跨工具步累加」；同步更新 `status/tests.rs` |

---

## 3. 模块影响面与 1000 行红线预算

经 `wc -l` 实测，涉及修改与新增的生产文件严格控制在 **1000 行以内**（利用拆分子模块避免擦边文件超限）：

| 文件路径 | 当前行数 | 预计变动 | 职责与红线管控 |
|---|---:|---:|---|
| `src/event/chat/hybrid/settle.rs` *(新增)* | 0 | +240 | 独立实现 `drain_external_reports`（收集未投递的外部完成/失败结果、跨 `subagents`+`hybrid` 运行中兄弟清单、自动唤醒父会话并同步标注 `wait_result_delivered`），避免撑爆已达 930 行的 `stream.rs` 和 `mod.rs` |
| `src/event/chat/hybrid/mod.rs` | 930 | +4 | 声明 `mod settle;` 并重导出 `drain_external_reports`（保持 ~934 行 ≤ 1000） |
| `src/event/chat/hybrid/stream.rs` | 930 | +8 | `handle_turn_finished` 完成后触发 `super::settle::drain_external_reports`（保持 ~938 行 ≤ 1000） |
| `src/event/chat/hybrid/wait.rs` | 573 | +70 | `WaitMode::All` 单目标 `failed` 早唤醒、接入 `streams.subscribe_user_stop()`、保留 `sleep_with_pause`（~643 行 ≤ 1000） |
| `src/event/chat/subagent/mod.rs` | 981 | +8 | 在 `Effect::DrainSubagentReports` 与主会话回 Idle 时联动检查 `hybrid::settle::drain_external_reports`（~989 行 ≤ 1000） |
| `src/event/chat/subagent/settle.rs` | 835 | +25 | `collect_still_running_siblings` 同步追加同父会话仍在运行的外部代理清单（~860 行 ≤ 1000） |
| `src/chat/hybrid/outcome.rs` & `schema.rs` & `parse.rs` | 469 / 169 | +25 / +25 | 更新 `Spawned`/`InputSent` 提示词与 `hybrid_agent` schema 描述（支持异步唤醒与 `send.interrupt` 参数） |
| `src/event/chat/hybrid/sync.rs` *(新增拆分)* | 0 | ~446 | 从 `stream.rs` 拆出会话加载同步（`daemon.enabled \|\| daemon.connected` 守卫）、停止/取消与空闲 LRU/TTL 回收 |
| `src/daemon/coordinator/engine/hybrid_attention.rs` *(新增)* | 0 | ~293 | Daemon 无头模式 `PermissionAsked`/`ElicitationAsked` 桥接，杜绝死锁 |
| `src/daemon/coordinator/engine/pane_lifecycle.rs` *(新增)* | 0 | ~92 | 后台任务存在时虚拟窗格保活与跨工作区回收 |
| `src/chat/tools/read_version.rs` | 237 | +95 | `ReadRegistry` 增加 `known_paths`（记录 `@` 附件 / `search` 命中 / `/resume` 历史已接触路径）及 `allow_edit_or_known_write` 分层校验方法（~332 行 ≤ 1000） |
| `src/chat/tools/write.rs` | 190 | +45 | 对已存在文件改走智能识别（0 字节空文件直接放行，其余走 `check_write_eligibility`）；新增 mis-dispatched `path:1-20` 选择器防护（~235 行 ≤ 1000） |
| `src/chat/tools/edit.rs` & `edit/replace.rs` | 714 / 412 | +10 / +10 | 将硬性 `require_read_version` 替换为 `check_optional_read_version`（仅当 `ReadRegistry` 已有记录或显式传入 `read_version` 时防外部篡改） |
| `src/chat/tools/search.rs` & `agent_loop/executor.rs` | 398 / 450 | +18 / +22 | `search` 成功命中文件自动登记为 `known_paths`；`AgentTools` 初始化与回合准备时将用户 `@` 附件与已加载历史读写/`@` 路径注入 `ReadRegistry` |
| `src/event/chat/stream_start.rs` | 847 | +59 | 启动流及 `/resume` 续轮时通过 `seed_known_paths_from_history` 将历史消息的 `read`/`edit`/`write`/`search` 与 `attachments` 路径种子写入 `read_registry(&session_id)` |
| `src/ui/main_content/lx/history/tool.rs` | 936 | +22 | 补齐 `None if call.name == "update_plan"`、`None if call.name == "ask"` 以及 `InputStreaming` 期间 `web_search`/`subagent`/`hybrid_agent` 的路由分派（~958 行 ≤ 1000） |
| `src/ui/main_content/lx/history/tool/plan.rs` | 678 | +35 | `status_of` 在 `InputStreaming\|Pending\|Running` 返回 `text::tool_status_label(call.status)`；`rows`/`draw`/`draw_body` 在无 `detail` 等待期只绘标题等待态、不绘裸 JSON（~713 行 ≤ 1000） |
| `src/ui/main_content/lx/history/tool/group.rs` & `file_summary.rs` | 744 / 915 | +25 / +12 | 快照组与 `file_summary::other_param_nodes` 对 `update_plan`/`ask`/`InputStreaming` 屏蔽 `compact_arguments_fallback` 裸 JSON（~769 / ~927 行 ≤ 1000） |
| `src/daemon/protocol.rs` | 365 | +15 | 新增 `DaemonEvent::ContextUsageUpdated`；`LiveTurnSnapshot` 新增 `#[serde(default)] pub context_tokens: Option<u64>` |
| `src/daemon/coordinator.rs` & `coordinator/engine.rs` | 844 / 781 | +25 / +40 | 新增 `emit_context_usage`；`mirror_deltas_after_state_update` 在 `ChatDelta::Usage` 时推送最新 `context_tokens` 并更新 `live.context_tokens`；处理后台唤醒回合 `begin_run` 镜像 |
| `src/app/update/chat/daemon.rs` | 808 | +35 | 处理 `ContextUsageUpdated`、`attach_live_turn_snapshot` 恢复 `context_tokens`，并在 `SessionExecutionSettled` 立即调 `recompute_context_tokens`（~843 行 ≤ 1000） |
| `src/app/update/chat/mod.rs` | 966 | +4 | 进程内 `on_stream_finished` 设置 `context_tokens` 后立即调用 `refresh_lx_status`（~970 行 ≤ 1000） |
| `src/ui/main_content/lx/status.rs` | 550 | +10 | `context_text` 在 `input_tokens > 0` 但 `context_limit` 缺失或为 `0` 时降级显示 `token_count_precise(used)` |

---

## 4. 需求一详细设计：`external`（`hybrid_agent`）对齐 `subagent` 委派与等待逻辑

### 4.1 推送自动唤醒（`src/event/chat/hybrid/settle.rs`）

1. **触发时机**（严格限于当前存活进程的实时运行期，禁止在历史加载/重启恢复时触发）：
   - `handle_turn_finished`（`src/event/chat/hybrid/stream.rs`）在外部实例完成（转入 `Idle`）或失败（调用 `finalize_removed_handle` 放入 `undelivered_terminal_runs`）后，若**当前没有活跃的 `PendingExternalWait` 正在监听该 `agent_id`**，调用 `super::settle::drain_external_reports(state, streams, persistence, view_pane)`。
   - `Effect::DrainSubagentReports { pane }` 执行时及主会话回到 `RequestState::Idle`（`user_shell_terminal` / `on_finish_ack`）时，若存在未消费的外部报告且无子代理报告抢先发起回合，同样尝试 `drain_external_reports`。
   - **重开静默守卫**：`load_chat_session_into_pane` / `handle_load_external_agents` 从数据库加载历史 `external_runs` 时，只填充 UI 视图，绝不写入 `undelivered_terminal_runs` 且置 `wait_result_delivered = true`，严禁重启自动开跑。

2. **收集与防重逻辑**：
   ```rust
   // src/event/chat/hybrid/settle.rs
   pub(crate) fn drain_external_reports(
       state: &mut AppState,
       streams: &mut ChatStreams,
       persistence: &Persistence,
       pane: PaneId,
   ) -> bool
   ```
   - 前置校验（对齐 `subagent/settle.rs::parent_idle`）：
     1. 父窗格存在、`!target.lx.chat.main_stopped`；
     2. 父窗格 `RequestState::Idle`、`queue.is_empty()`、`!has_running_shell()`、`pending_actions.is_empty()`、`pending_steers.is_empty()`；
     3. 当前会话没有活跃的 `PendingExternalWait`（若模型正在显式执行 `hybrid_agent(action="wait")`，由 `wait` 消费，避免冲突）；
     4. 解析出 `session_id`、`workspace`、`effective_selection` 与 `database`。
   - 收集未交付报告（两处来源去重）：
     - **存活句柄**（`streams.hybrid.runs`）：`handle.parent_session == session_id && handle.status != ExternalAgentStatus::Running && !handle.wait_result_delivered && !streams.hybrid.user_stopped.contains(&handle.agent_id)`（注意排除仅做过 `resume` 恢复但本轮未交互的句柄，即 `resume` 保持 `wait_result_delivered = true`）；
     - **已移除终态句柄**（`streams.hybrid.undelivered_terminal_runs`）：`run.parent_session == session_id && !streams.hybrid.user_stopped.contains(&run.agent_id)`。
   - 标记消费：一旦准备投递，**先将收集到的 `runs` 置 `wait_result_delivered = true` 并从 `undelivered_terminal_runs` 摘除**（防止重复唤醒或随后再调 `wait` 重复领取）。

3. **信封格式与双池兄弟运行清单（全英文）**：
   - 格式化单条外部报告：
     ```xml
     <external_agent_report agent_id="ext-..." provider="claude" title="..." status="idle|failed|completed">
     ...last_report or error...
     </external_agent_report>
     ```
   - 收集同一父会话下**仍在运行的外部代理**（`streams.hybrid.runs` 中 `status == Running`）与**仍在运行的内部子代理**（`streams.subagents` 中 `parent_session == session_id`）：
     - 若仍有运行中代理，在信封末尾追加 `Background agents still running:` 清单及提示：
       `"Note: If any external agent above failed and needs retry, use hybrid_agent(action=\"send\" or \"resume\" or \"spawn\"). If you are waiting for the remaining running agents above, do NOT call wait — briefly note your status and end your response to stay paused; you will be woken automatically when they finish."`
   - 事务落库与发起自动回合：
     - 复用 `database.begin_turn(&workspace, Some(&session_id), &envelope, &model)`（不改 `SCHEMA_VERSION`）+ `update::on_turn_committed(state, pane, &committed)`；
     - 同步确保 `subagent::settle::collect_still_running_siblings` 也能感知 `streams.hybrid.runs` 里正在跑的外部代理（在 Hybrid 模式下混派子代理与外部代理时不会漏报仍在跑的外部代理）。

### 4.2 `hybrid::wait` 对齐（`src/event/chat/hybrid/wait.rs`）

1. **`WaitMode::All` 单目标 `failed` 立即提前唤醒**：
   - 构造 `receivers` 后，若 `mode == WaitMode::All` 且目标集合中**任一目标已经处于 `Failed`（或已进入 `undelivered_terminal_runs` 且状态为 `Failed`）**，立即按当前状态结算返回，不阻塞等待其余还在跑的兄弟外部代理；
   - 在后台 `tokio::spawn` 循环中，每次任一目标通过 `done` 唤醒时：若 `mode == WaitMode::All`，通过共享标记或事件回投检查该目标是否转为 `Failed`（`handle.status == Failed` 或已从 `runs` 移入 `Failed` 终态）；或者更简洁地：**在 `handle_turn_finished` 转 `Failed` 或 `user_stopped` 发生时，由事件层通过一个小 `mpsc`/广播通知等待循环**，一旦在 `WaitMode::All` 下收到任一 watched target 的失败通知，立即跳出等待并触发 `HybridAcpEvent::WaitReady` 早唤醒！
2. **接入 `streams.subscribe_user_stop()`**：
   - 对齐 `subagent/wait.rs:199`，在 `tokio::spawn` 前订阅 `let mut user_stops = streams.subscribe_user_stop();`。用户在 UI 停止某外部代理时立即从 `active` 移除并视 `WaitMode` 结算。
3. **保留 `waiting_interaction` 暂停倒计时**：
   - 保留现有 `sleep_with_pause(timeout, paused_rxs)`，外部 CLI 弹出审批/提问时不扣减 `wait` 超时预算。
4. **工具返回值与 Schema 引导同步**（`src/chat/hybrid/outcome.rs`、`src/chat/hybrid/schema.rs`、`src/chat/prompt.rs`）：
   - `HybridOutcome::Spawned` 与 `HybridOutcome::InputSent` 文案更新为（全英文）：
     `"The external agent is running in the background. You will be woken automatically with an <external_agent_report> message when it finishes or fails. Work on non-overlapping tasks, or briefly tell the user what you launched and end your response. Only call hybrid_agent with action=\"wait\" when you strictly need synchronous blocking within this turn."`
   - `hybrid_agent_spec` 描述同步更新，移除「必须调 `wait`」的旧指令。

### 4.3 Daemon 后台唤醒镜像（`src/daemon/coordinator/engine.rs`）
- 在 `engine.rs` 的 `AppEvent::HybridAcp` 与 `AppEvent::ChatNet` / `AppEvent::SubagentWaitReady` 泵送 `persistence.pump` + `chat::pump_chat_streams` 之后，检查 `session_panes` 对应会话：若某会话此前在 `coordinator` 中处于无活跃轮次状态（`live.is_none()`），而此刻 `pane.lx.chat.request` 因后台报告唤醒变成了 `RequestState::Streaming`，则调用 `coordinator.begin_run(...)` 并登记 `steer_rxs`，保证 TUI 客户端实时收到 `SessionExecutionStarted` 与后续流式增量。

---

## 5. 需求二详细设计：智能识别代替「写前必读」死设置（A2）

### 5.1 策略矩阵

| 工具 | 目标场景 | 改造后策略 | 外部篡改并发保护（CAS） |
|---|---|---|---|
| `edit` / `apply_patch` (`Update`/`Delete`) | 已存在文件 | **直接放行，不再要求先调 `read`**（`old_string`/patch 上下文匹配本身校验原文） | 若 `ReadRegistry` 已有记录或模型显式传 `read_version`/`read_versions`，仍校验磁盘当前 hash 与记录一致，不一致报 `StaleRead` |
| `write` | 不存在文件（新建） | **直接放行**（`require_missing`） | 若已存在且非空，见下行 |
| `write` | **已存在但 0 字节空文件** | **直接放行**（空文件不存在丢失内容风险） | 无 |
| `write` | **已存在且非空**，但**满足任一已知来源**：<br>1. 本会话或 `/resume` 历史曾 `read`/`edit`/`write`；<br>2. 本会话或历史通过 `@filepath` 附件引用过；<br>3. 本会话 `search` 工具命中过该文件 | **智能放行** | 若来自实际读/写（有 `followed`/`entry` token），继续校验磁盘未被外部篡改；若仅来自 `@` 附件或 `search` 命中（无完整文件版本 token），允许直接覆盖并刷新 `ReadRegistry` |
| `write` | **已存在且非空，且完全无任何接触记录** | **拦截提示**（返回 `StaleRead`，提示先 `read` 或改用 `edit`） | — |
| `write` | 误传 read 选择器（如 `foo.rs:1-20` 且目标不存在） | **拦截提示**（参考 `oh-my-pi` 守卫，防创建带冒号废文件） | — |

### 5.2 关键数据结构与接口（`src/chat/tools/read_version.rs`）

```rust
// src/chat/tools/read_version.rs
#[derive(Debug, Default)]
pub struct ReadRegistry {
    /// 已读取或已写入文件的精确版本 token（用于防外部并发篡改）。
    entries: Mutex<HashMap<String, ReadVersion>>,
    /// 已通过 `@filepath`、`search` 命中或历史记录感知的文件规范键（可放行 `write`）。
    known_paths: Mutex<HashSet<String>>,
}
```
新增核心方法：
1. `ReadRegistry::mark_known(&self, canonical_key: &str)`：供 `search` 命中文件、`@` 附件注入、`/resume` 历史种子调用。
2. `ReadRegistry::seed_known_path(&self, cwd: &Path, raw_or_abs: &str)`：`/resume` 或新建 turn 加载历史消息时调用——对历史 `read`/`edit`/`write`/`search` 工具路径与 `@` 附件路径标为 `known_paths`（避免跨重启后旧版本误卡死或被迫重读）。
3. `require_read_version_if_tracked(registry, key, display_path, current) -> Result<Option<String>, ToolFailure>`：
   - 供 **`edit` / `apply_patch`** 使用：
   - 若 `registry.views_for(key)` 为 `None` → 返回 `Ok(None)`（**放行，不拦截未读编辑**）；
   - 若为 `Some((followed, entry))` → 比对 `version_token_of(current)`，不一致则报 `StaleRead`（`"{display_path} changed on disk since it was read; read it again before editing"`），确保已读文件被外部进程/用户改过时绝不盲改！
4. `require_write_eligibility(registry, key, display_path, before: &RawImage) -> Result<Option<String>, ToolFailure>`：
   - 供 **`write`** 使用：
   - 若 `before.kind == RawKind::Missing` 或 `before.bytes.is_empty()` → `Ok(None)`（新建或空文件直接放行）；
   - 若 `registry.views_for(key)` 为 `Some(...)` → 走严格版本比对（若磁盘被外部改过仍报 `StaleRead`）；
   - 若 `registry.is_known(key)` 为 `true`（本会话/历史中通过 `@` 引用、`search` 命中或历史读写过）→ `Ok(None)` 放行；
   - 否则返回 `ToolFailure::new(ToolErrorCode::StaleRead, format!("{display_path} already exists and has not been read, referenced, or searched in this session; read it first before overwriting, or use edit for partial changes"))`。

### 5.3 智能来源采集与 `write` 选择器防护
1. **`search` 自动登记**（`src/chat/tools/search.rs`）：
   - `search` 成功执行并收集到 `matches` 后，若 `ctx.reads` 为 `Some(reads)`，对命中去重文件路径调用 `reads.mark_known(&read_version::canonical_key(&abs_path))`。
2. **`@filepath` 附件与历史读写自动种子**（`src/event/chat/stream_start.rs` & `src/db/service/chat_load.rs`）：
   - 会话开始前（`stream_start.rs` 注入 `ReadRegistry` 时）与 `/resume` 加载会话时，扫描当前消息历史中的：
     - `attachments`（`AttachmentKind::File` → `mark_known`）；
     - 已完成的 `read` / `edit` / `apply_patch` / `write` 工具调用目标路径 → `mark_known`；
     - 已完成的 `search` 工具命中路径 → `mark_known`。
   - 为避免大历史耗时，仅对去重路径集做字符串规范化（必要时对不存在于内存 `entries` 的路径只记 `known_paths`，零多余磁盘 IO）。
3. **误传 read 选择器防护**（`src/chat/tools/write.rs`）：
   - 在 `run_inner` 校验路径时，若目标字面路径在磁盘上不存在，且 `path` 末尾匹配 `:<start>-<end>` 或 `:<line>`（且不含路径分隔符在冒号之后，即非 Windows 盘符），同时文件内容为空或明显误调用时，拦截提示 `"write target '{raw_path}' looks like a read line selector; use read instead, or pass a plain file path"`。
4. **系统提示与工具描述同步**（`src/chat/tools/schema.rs`、`src/chat/prompt.rs`）：
   - 更新 `write_spec` / `edit_spec` 描述（全英文）：不再声称「写入任何已有文件前必须调用 `read`」，改为说明 `edit` 可直接修改已知文本、`write` 对已参照/搜索或空/新文件可直接写入，仅对未知的非空已有文件建议先 `read` 或用 `edit`。

---

## 6. 需求三详细设计：`plan` 工具等待提醒、屏蔽裸 JSON 与全工具排查修复

### 6.1 `update_plan` 等待期展示规范

| 状态 | 头部显示 | 树体内容 | 合并组（快照合并） |
|---|---|---|---|
| `InputStreaming` | `■ Plan · receiving input`（橙黄呼吸） | 空（不展示裸 JSON） | `■ Plan · N updates · receiving input`（仅最新一条仍流式时） |
| `Pending` | `■ Plan · pending`（橙黄呼吸） | 空（不展示裸 JSON） | `■ Plan · N updates · pending` |
| `Running` | `■ Plan · running`（橙黄呼吸） | 空（不展示裸 JSON） | `■ Plan · N updates · running` |
| `Completed`（非空） | `■ Plan · 1/3 completed`（柔玉绿） | `[x]` / `[>]` / `[ ]` 步骤树 | `■ Plan · N updates · 1/3 completed` |
| `Completed`（清空） | `■ Plan`（柔玉绿） | `Plan cleared` | `■ Plan · N updates` + `Plan cleared` |
| `Failed` / `Interrupted` / `Cancelled` | `■ Plan · failed` / `interrupted` / `cancelled` | 单行错误原因（不露裸 JSON） | 同常规合并组异常 item 规则 |

### 6.2 关键代码设计

1. **`src/ui/main_content/lx/history/tool.rs` 补全分派**：
   - 在 `rows_with_group`（`L161`）与 `draw_animated`（`L487`）以及 `group.rs` 中，对 `call.detail == None` 补充匹配：
     ```rust
     None if call.name == "update_plan" => plan::rows(call, width, folds.body),
     None if call.name == crate::chat::tools::ask::ASK_TOOL => ask::rows(call, width, folds.body),
     ```
     （`draw_animated` 同理分派至 `plan::draw` / `ask::draw`；`group.rs` 的 `draw_body_animated` 与 `group_header` 同步识别 `update_plan` 快照组在最后一条无 `detail` 时显示等待状态。）

2. **`src/ui/main_content/lx/history/tool/plan.rs` 支持无 `detail` 等待态与异常态**：
   ```rust
   pub(super) fn status_of(call: &ToolCallView) -> Option<String> {
       if matches!(
           call.status,
           ToolStatus::InputStreaming | ToolStatus::Pending | ToolStatus::Running
       ) {
           return Some(text::tool_status_label(call.status).to_string());
       }
       let view = match call.detail.as_deref() {
           Some(crate::app::state::ToolDetailView::Plan(view)) => view,
           _ => return None,
       };
       (!view.is_empty()).then(|| text::agent::plan_progress(view.completed(), view.steps.len()))
   }
   ```
   - 在 `plan::rows`、`plan::draw`、`plan::draw_body` 中：当 `call.detail` 不是 `Some(ToolDetailView::Plan(_))` 时：
     - 若处于 `InputStreaming | Pending | Running` → 仅渲染标题等待行（0 个树体节点，不渲染裸 JSON）；
     - 若处于 `Failed | Interrupted` 且存在 `call.error` → 渲染单行错误节点 `└─ <error>`（与 `ask`、`cwd` 一致）。

3. **`src/ui/main_content/lx/history/tool/group.rs` 快照组修复**：
   - `snapshot_header`（或 `group_header` 的 `GroupMode::Snapshot`）：当 `latest`（最后一个 `update_plan`）处于 `InputStreaming | Pending | Running` 时，除了 `· N updates` 之外追加 `· receiving input` / `· pending` / `· running`；`draw_body_animated` 在 `latest.name == "update_plan"` 且无 `detail` 时调用 `plan::draw_body`（不再落回 `file_summary::draw_body` 吐裸 JSON）。

4. **`src/ui/main_content/lx/history/tool/file_summary.rs` 屏蔽流式工具裸 JSON**：
   - 在 `other_param_nodes` 中通过 `suppresses_raw_json_fallback` 显式拦截 `update_plan`、`ask`、`web_search`、`hybrid_agent`、`SUBAGENT_TOOL_NAMES` 及 MCP/Resource 工具（`crate::mcp::is_mcp_or_resource_tool`）：**绝不调用 `compact_arguments_fallback(&call.arguments_json, ...)`**；
   - 在 `InputStreaming` 阶段改为返回 `fallback_node(call).or_else(|| cancelled_node(call))`，避免把半截 JSON 露给用户；
   - `ask.rs` 对 `detail: None` 且失败/中断的场景同样通过 `fallback_error_nodes` 展示 `call.error`；`tool.rs` 在 `has_expandable_content_with_group` 与 `card_regions_with_group` 中对 `detail: None` 的 `update_plan`/`ask` 直接早退。

---

## 7. 需求四详细设计：`lx` 上下文统计第一轮显示修复与全链路自动更新

### 7.1 根因与数据流修复全貌

```text
LLM Stream (ChatDelta::Usage)
  ├─ [In-Process] on_stream_delta -> absorb_usage_delta -> refresh_lx_status (实时)
  │                 on_stream_finished -> context_tokens = Some(...) -> 立即 refresh_lx_status [新增修复]
  └─ [Daemon]     engine::handle_engine_event:
                    1. ChatDelta::Usage -> update::on_stream_delta (Daemon AppState 已更新 context_tokens)
                       -> mirror_deltas_after_state_update 读取最新 context_tokens
                       -> coordinator.emit_context_usage(session_id, generation, context_tokens) [新增]
                       -> LiveTurnSnapshot.context_tokens 同步保留 [新增]
                    2. SSE ContextUsageUpdated -> TUI daemon.rs: 更新 target.lx.chat.context_tokens + refresh_lx_status [新增]
                    3. SessionExecutionSettled -> TUI daemon.rs: 写入 msg.input_tokens/output_tokens 后
                       立即调用 recompute_context_tokens(&compact) + refresh_lx_status [新增修复]
```

### 7.2 关键代码设计

1. **`src/daemon/protocol.rs`**：
   - `LiveTurnSnapshot` 新增：
     ```rust
     #[serde(default)]
     pub context_tokens: Option<u64>,
     ```
   - `DaemonEvent` 新增变体（向后兼容旧 client/server SSE 反序列化）：
     ```rust
     ContextUsageUpdated {
         session_id: String,
         generation: u64,
         context_tokens: u64,
     },
     ```

2. **`src/daemon/coordinator.rs` & `src/daemon/coordinator/engine.rs`**：
   - `SessionCoordinator` 新增 `emit_context_usage(&self, session_id: &str, generation: u64, context_tokens: u64)`：
     - 更新内存中对应 `LiveRun.snapshot.context_tokens = Some(context_tokens)`（供 `/resume` 挂载与重连快照 `SessionSnapshot` 使用）；
     - 广播 `DaemonEvent::ContextUsageUpdated { session_id, generation, context_tokens }`（仅在值相对上次变化时广播，避免无意义刷屏）。
   - `engine.rs::mirror_deltas_after_state_update`（`L693-701`）：
     ```rust
     crate::chat::events::ChatDelta::Usage(usage) => {
         if let Some(ctx_tokens) = pane.lx.chat.context_tokens {
             coordinator.emit_context_usage(&key.session, key.generation, ctx_tokens);
         }
         if let Some(out) = usage.output.and_then(|v| u64::try_from(v).ok()) {
             coordinator.apply_phase(
                 &key.session,
                 crate::ui::text::chat::LOADING_LABEL.to_string(),
                 out,
             );
         }
     }
     ```

3. **`src/app/update/chat/daemon.rs`**：
   - `attach_live_turn_snapshot`（`L194`）：若 `live.context_tokens.is_some()`，同步写入 `target.lx.chat.context_tokens = live.context_tokens` 并由随后的 `refresh_lx_status` 刷新。
   - `apply_daemon_envelope` 处理 `DaemonEvent::ContextUsageUpdated { session_id, context_tokens, .. }`：
     ```rust
     for pane in panes_bound_to_session(state, &session_id) {
         if let Some(target) = state.pane_mut_anywhere(pane) {
             target.lx.chat.context_tokens = Some(context_tokens);
         }
         crate::app::update::mark_pane_layout_dirty(state, pane);
         super::refresh_lx_status(state, pane);
     }
     ```
   - `DaemonEvent::SessionExecutionSettled`（`L587-625`）：
     - 在写入 `msg.input_tokens` / `msg.output_tokens` 并退出循环后、调用 `super::refresh_lx_status(state, pane)` **之前**，补充：
       ```rust
       if let Some(target) = state.pane_mut_anywhere(pane) {
           target.lx.chat.recompute_context_tokens(&target.lx.compact);
       }
       ```
       确保即使后续 `Effect::LoadChatSession` 因排队消息早退跳过，首轮结算后上下文统计也立即可见！

4. **`src/app/update/chat/mod.rs`（进程内路径）**：
   - `on_stream_finished`（`L858-860`）：当 `usage.context_tokens()` 更新了 `target.lx.chat.context_tokens` 后，在 `FinishChatTurn` 入队路径也立即调用 `refresh_lx_status(state, key.pane)`。

5. **`src/ui/main_content/lx/status.rs`（缺失 `context_limit` 降级）**：
   ```rust
   fn context_text(status: &ChatStatus) -> Option<String> {
       let used = status.input_tokens.filter(|tokens| *tokens > 0)?;
       match status.context_limit.filter(|limit| *limit > 0) {
           Some(limit) => {
               let percent = used.saturating_mul(100).saturating_add(limit / 2) / limit;
               Some(format!(
                   "{}({}%)",
                   text::token_count_precise(used),
                   percent.min(100)
               ))
           }
           None => Some(text::token_count_precise(used)),
       }
   }
   ```
   - 同步更新 `src/ui/main_content/lx/status/tests.rs` 中的 `context_without_usage_is_hidden_entirely`（`context_limit: None, input_tokens: Some(10)` 断言为 `Some("10")`；`input_tokens: None | Some(0)` 仍断言 `None`）。

### 7.3 「是否会自动更新上下文使用情况」结论对照

| 时机 | 修复前 | 修复后 |
|---|---|---|
| 首轮 QA 流式 & 多步工具循环期间（Daemon） | **不更新**（`DaemonEvent` 丢弃 `input`，恒为 `None` 不显示） | **自动实时更新**（每步 `ChatDelta::Usage` 经 `ContextUsageUpdated` 推送刷新） |
| 首轮 QA 结束瞬间（Daemon `SessionExecutionSettled`） | **漏算**（需等 `LoadChatSession`；若忙则跳过） | **立即重算并刷新**（`recompute_context_tokens` + `refresh_lx_status`） |
| 进程内模式终态（仅终态返回 usage 的模型） | 延迟到 `on_finish_ack` | **立即刷新** |
| 第 2+ 轮多步工具调用期间（Daemon） | 卡在上一轮旧值直到整轮结束 | **每步自动更新**为最新一次 LLM 响应 `input + output` |
| `/compact`、`/rewind`、`/resume`、切会话 | 已自动更新（`recompute_context_tokens`） | 保持自动更新（且中途挂载快照同步还原 `context_tokens`） |
| 缺失 `limit.context` 的自定义模型 | 整段隐藏不显示 | 降级显示精确绝对 token 数（如 `12.3k`） |

---

## 8. 规范与文档同步

1. 已更新 `docs/standards/lx-message-block-display.md`：补充 `update_plan` / `ask` 等待态与流式裸 JSON 屏蔽约束。
2. 严禁修改数据库 `SCHEMA_VERSION`（全部改造均无需新增或修改表结构）。
3. 全部生产代码单文件严格 ≤ 1000 行，测试跟随对应子模块拆分（单测试文件 ≤ 1500 行），零 `unwrap()`/`expect()`，模型提示词与用户可见文案全英文。
4. 写守卫低风险边界说明（设计权衡内预期行为）：`seed_known_paths_from_history` 使用当前轮 `cwd` 解析历史相对路径；`write` 对外部截断为 0 字节的空文件直接放行；`looks_like_read_line_selector` 对不存在且形如 `name:<digits>` 的新建路径给出防误触拦截。

---

## 9. 后续演进与 Review 架构加固（Daemon 隔离、`external` 运行中注入与实时同步）

1. **Daemon 附件透传与多工作区隔离**：
   - `StartTurnRequest` 新增 `#[serde(default)] pub attachments: Vec<MessageAttachmentInput>`，`DaemonBridge::pump_effects` 不再因存在附件退回本地进程（消除 `lx-chat` ↔ `daemon` 进程分裂）；
   - `app::update::chat::try_send_with_prebuilt_attachments` 支持「空文本 + 非空附件」直接提交并复用客户端已准备附件；
   - `allocate_virtual_pane` 按 `req.env.workspace` 分配独立 `Workspace` 防止多工作区互覆 `cwd`；`engine/pane_lifecycle.rs` 在会话存在运行中 `subagent`/`external` 或待交付汇报时保留虚拟窗格与 `session_panes` 映射（保证后台自动唤醒与 SSE 镜像），彻底空闲后跨工作区精确回收避免泄漏。
2. **`external` 运行中提示词注入（排队续跑与 `interrupt` 打断改向）**：
   - `hybrid_agent(action="send")` 新增 `interrupt: bool`（默认 `false`）：`Running` 状态下 `interrupt == false` 写入 `ExternalRunHandle.queued_messages`（上限 16）并在本轮结束后自动续跑；`interrupt == true` 取消当前轮次与审批/提问、清空队列并立即改向；
   - `lifecycle::interrupt` 显式清空 `queued_messages`；运行中轮次失败时将丢弃队列条数记录进 transcript Notice。
3. **Daemon 外部交互桥接与实时流式同步**：
   - `engine/hybrid_attention.rs` 截获 Daemon 无头模式下的 `AcpEvent::PermissionAsked` 与 `ElicitationAsked`，优先按沙箱策略裁决、需人工确认且父会话活跃时经 `coordinator.raise_attention` 广播到客户端，父会话空闲或不可表示时安全回绝并写 Notice，彻底杜绝死锁；
   - `settle::maybe_flush_live_transcript` 对运行中 `transcript_json` 按 400ms 节流落库，`engine.rs` 在落库、`ProcessExited`、生命周期变更及变更型 `HybridAgent` 工具操作时广播 `DaemonEvent::ExternalAgentUpdated`，TUI 客户端去重入队 `Effect::LoadExternalAgents` 实时刷新面板与卡片，并在句柄结束/退出时清理 `last_transcript_flush`；
   - `DaemonUiState.enabled` 配合 `connected` 防止 TUI 启动初期或 SSE 断线重连期间误将 Daemon 运行中 `external` 标为 `interrupted`；Daemon 启动阶段调用 `Database::recover_all_stale_external_runs` 统一收口上次异常退出残留。
