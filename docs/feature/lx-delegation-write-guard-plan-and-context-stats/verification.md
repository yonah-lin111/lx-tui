# 验证报告：`lx` 委派等待对齐、写前智能识别、`plan`/工具流式渲染与上下文统计修复

- **执行日期**：2026-12-09
- **工作区 / 分支**：`.worktrees/lx-delegation-write-guard-plan-and-context-stats`（`feat/lx-delegation-write-guard-plan-and-context-stats`）
- **关联文档**：[design.md](design.md) / [task.md](task.md) / [review.md](review.md)
- **相关提交**：`a4f2db21`、`96b65dd6`、`897d9f2d`、`e28a91eb`、`54649fbd`、`70d93f66`、`c1e81b86`、`5de7c840`、`e96e9970`、`6b1079ab`、`530734c2` 及本次 Review P0–P3 全量修复提交
- **构建产物**：`./target/debug/lx`、`./target/debug/lxc`
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`
- **工作区隔离库**：`~/.lx-t-dev/db/worktrees/lx-delegation-write-guard-plan-and-context-stats-0dd7ebfc/lx.db`
- **保留的 CLI 验收会话**：`sess-18ef72817bdaf4e0-0`（可在该工作区执行 `./target/debug/lx session show sess-18ef72817bdaf4e0-0 --tools` 或 `./target/debug/lx chat -s sess-18ef72817bdaf4e0-0` 直接验收）

---

## 总结论

| 类别 | 覆盖范围 | 验证项 | 结果 |
|---|---|---|---|
| 静态与规范检查 | 格式、Clippy、双二进制构建、单文件 ≤ 1000 行、零 schema 改动 | `V0-1` ~ `V0-4` | **4 / 4 通过** |
| 全新端到端集成验证（`tests/lx_delegation_write_guard_plan_and_context_stats_verify.rs`） | Daemon 首轮实时上下文统计与快照挂载、无上限降级与立即重算、整屏 `TestBackend` 渲染屏蔽裸 JSON、写前智能识别（A2）完整工作流、`hybrid_agent` 自动唤醒引导 | `V1` ~ `V5` | **5 / 5 通过** |
| 工作区真实 CLI + 默认模型实测 | 新建隔离库会话（Turn 1 `update_plan` + `search` + 首轮用量落库）、`exec resume` 续轮（Turn 2 多轮用量累计与持久化核验） | `V6` ~ `V7` | **2 / 2 通过** |
| `external` 运行时、Daemon 隔离与 Review P0–P3 专项验证 | `Failed` 自动唤醒、显式 `wait` 让路与重启静默、`user_stop` 早唤醒与双池清单、`Running` 排队续跑与 `interrupt=true` 打断改向、Daemon 多工作区隔离/保活回收/纯附件提交、瘦客户端防误恢复与全库启动恢复、`ExternalAgentUpdated` 实时同步、`ask` 错误兜底与 MCP 屏蔽裸 JSON | `V8` ~ `V15` | **8 / 8 通过** |
| **合计** | 覆盖全部 4 项初始能力 + 后续演进特性 + `review.md` P0–P3 全部 14 项修复 | **19 项** | **19 / 19 全通过** |

> 说明：本次新建的 `tests/lx_delegation_write_guard_plan_and_context_stats_verify.rs` 为独立端到端验证测试，与 `src/` 内既有的模块单元测试无重复；`V6`–`V7` 为基于本工作区真实 `./target/debug/lx` 与默认模型的线上实测。

---

## 1. 静态与规范检查（`V0`）

### `V0-1` 代码格式检查
- **输入内容**：本分支全部新增与修改的 Rust 源码与集成测试文件。
- **验证步骤**：在工作区根目录执行 `cargo fmt --check`。
- **期望结果**：退出码 `0`，无未格式化差异。
- **实测结果**：通过（退出码 `0`，零差异）。

### `V0-2` 全目标 Clippy 静态检查
- **输入内容**：工作区全部 lib / bin / test targets。
- **验证步骤**：执行 `rtk cargo clippy --all-targets -- -D warnings`。
- **期望结果**：`0 errors`，代码级 `0 warnings`。
- **实测结果**：通过（`0 errors`，仅 Cargo 清单既有的多 bin 共享 `src/main.rs` 提示，无任何代码告警）。

### `V0-3` CLI 与独立窗格二进制构建
- **输入内容**：当前工作区源码树。
- **验证步骤**：执行 `rtk cargo build --bin lx --bin lxc`。
- **期望结果**：`./target/debug/lx` 与 `./target/debug/lxc` 均构建成功，退出码 `0`。
- **实测结果**：通过（`0 errors`）。

### `V0-4` 生产文件行数红线与数据库 Schema 不变量
- **输入内容**：本次改动与新增的 26 个生产 `.rs` 文件与 `src/db/mod.rs`。
- **验证步骤**：对全部 26 个生产文件执行 `wc -l`，并确认 `git diff dev -- src/db/` 为空。
- **期望结果**：全部生产文件严格 ≤ 1000 行；无新增 `unwrap()`/`expect()`；`SCHEMA_VERSION` 零变更。
- **实测结果**：通过（最大文件为 `src/event/chat/subagent/mod.rs` 982 行，其余均 ≤ 970 行；`src/db/` 零改动）。

---

## 2. 全新端到端集成测试验证（`V1` ~ `V5`）

测试文件：`tests/lx_delegation_write_guard_plan_and_context_stats_verify.rs`
执行命令：`rtk cargo test --test lx_delegation_write_guard_plan_and_context_stats_verify`

### `V1` Daemon 首轮实时 `ContextUsageUpdated`、多步覆盖刷新与中途挂载快照渲染
- **输入内容**：
  - `SessionCoordinator::begin_run` 启动首轮 `sess-v1`（模型上下文上限 `100_000`）；
  - 步骤 1 连续两次调用 `emit_context_usage("sess-v1", 18_500)`（含重复值去重验证）；
  - 步骤 2 调用 `emit_context_usage("sess-v1", 42_000)`；
  - 终端 A 通过 SSE 订阅接收帧，终端 B 中途拉取 `coord.session_snapshot("sess-v1")`。
- **验证步骤**：
  1. 运行 `v1_daemon_live_context_usage_and_snapshot_attach_render_on_first_turn`；
  2. 断言重复 `18_500` 仅广播 1 条 `ContextUsageUpdated`；
  3. 分别经 `ratatui::TestBackend` 整屏渲染终端 A（步骤 1、步骤 2）与中途挂载的终端 B。
- **期望结果**：
  - 终端 A 在首轮步骤 1 状态栏即显示 `18.5k(19%)`；
  - 步骤 2 自动更新为 `42k(42%)`（按最新单步覆盖，不累加为 `60.5k`）；
  - `LiveTurnSnapshot.context_tokens == Some(42_000)`，终端 B 中途挂载后状态栏直接还原 `42k(42%)`。
- **实测结果**：通过（整屏渲染确认 `TestModel · 18.5k(19%)` → `TestModel · 42k(42%)` 及终端 B 快照水合一致）。

### `V2` 缺失/零 `context_limit` 降级显示与 `SessionExecutionSettled` 立即重算
- **输入内容**：
  - 两组模型配置：`limit: None` 与 `limit: Some(ModelLimit { context: 0, output: 4_096 })`；
  - 向绑定窗格投递 `SessionExecutionStarted` 与 `SessionExecutionSettled { input_tokens: Some(12_000), output_tokens: Some(340) }`（不执行后续 `LoadChatSession`）。
- **验证步骤**：
  1. 运行 `v2_missing_context_limit_degrades_and_settled_event_recomputes_immediately`；
  2. 直接通过 `TestBackend` 整屏渲染状态栏并检查文本。
- **期望结果**：两种无上限配置下状态栏均立即显示精确 token 数 `12.3k`，且不包含无效百分比后缀 `12.3k(`。
- **实测结果**：通过。

### `V3` 整屏 `TestBackend` 渲染验证 `update_plan`/`ask` 等待态与流式富工具裸 JSON 屏蔽
- **输入内容**：
  - 单条 `streaming` assistant 消息内依次包含：
    1. 已完成的 `update_plan` + 运行中的 `update_plan`（`detail: None`，含 `LEAK_PLAN_JSON` 原始参数，构成 `GroupMode::Snapshot`）；
    2. 运行中的 `ask`（`detail: None`，含 `LEAK_ASK_JSON`）；
    3. `InputStreaming` 阶段的 `web_search`（含 `LEAK_WEB_JSON`）、`spawn_agent`（含 `LEAK_SUBAGENT_JSON`）、`hybrid_agent`（含 `LEAK_HYBRID_JSON`）。
- **验证步骤**：
  1. 运行 `v3_full_tui_render_shows_waiting_labels_and_suppresses_raw_json_for_all_rich_tools`；
  2. 调用完整 `lx_tui::ui::render` 输出 100×40 屏幕缓冲区并校验文案。
- **期望结果**：
  - 屏幕可见 `Plan`、`2 updates`、`running`、`Ask`、`waiting for you`；
  - 屏幕中绝不包含 `LEAK_PLAN_JSON`、`LEAK_ASK_JSON`、`LEAK_WEB_JSON`、`LEAK_SUBAGENT_JSON`、`LEAK_HYBRID_JSON` 中任意裸 JSON 片段。
- **实测结果**：通过。

### `V4` 写前智能识别（A2）完整多场景工作流
- **输入内容**：临时工作区内预置 8 个文件（`direct_edit.rs`、`patch_edit.rs`、`patch_del.rs`、`cas_guard.rs`、0 字节 `empty.txt`、`searched.txt`、`resumed.txt`、`untouched.txt`），共用会话级 `ReadRegistry`。
- **验证步骤**：
  1. 运行 `v4_smart_write_before_read_guard_full_workflow`；
  2. 未 `read` 直接执行 `edit`（replace）与 `apply_patch`（`Update` + `Delete`）；
  3. 对 `cas_guard.rs` 先 `read`、再外部改盘、随后尝试 `edit` 与 `write`；
  4. 对 `empty.txt`（0 字节）、`searched.txt`（经 `search` 命中）、`resumed.txt`（经 `seed_known_path` 登记）执行 `write`；
  5. 对完全未接触过的非空文件 `untouched.txt` 执行 `write`；
  6. 向 `write` 传入 `untouched.txt:1-20` 与 `untouched.txt:42`。
- **期望结果**：
  - 未读 `edit` 与 `apply_patch` 直接成功落盘；
  - 已读文件外部改盘后 `edit`/`write` 均返回 `ToolErrorCode::StaleRead` 且零写入；
  - 空文件、`search` 命中、已知历史/`@` 路径均被 `write` 智能放行；
  - 未接触的非空文件仍返回 `ToolErrorCode::StaleRead` 且原文不变；
  - 误传行选择器返回 `ToolErrorCode::InvalidArguments` 且不创建带冒号废文件。
- **实测结果**：通过。

### `V5` `hybrid_agent` 工具规格与 `HybridOutcome` 自动唤醒引导对齐
- **输入内容**：`hybrid_agent_spec()`、`HybridOutcome::Spawned` 与 `HybridOutcome::InputSent` 模型输出。
- **验证步骤**：运行 `v5_hybrid_schema_and_outcomes_guide_auto_wake_instead_of_mandatory_wait`，检查英文描述与模型文本。
- **期望结果**：均明确告知外部代理完成/失败后将通过 `<external_agent_report>` 自动唤醒主 Agent，仅在严格需要本轮同步阻塞时才调用 `wait`（全英文无过时强制 `wait` 要求）。
- **实测结果**：通过（`V1`–`V5` 共 5/5 passed，耗时 `0.21s`）。

---

## 3. 工作区真实 CLI + 默认模型端到端实测（`V6` ~ `V7`）

### `V6` 新建工作区隔离库 CLI 会话（Turn 1：`update_plan` + `search` + 首轮用量落库）
- **输入内容**：
  - 确认隔离库：`./target/debug/lx workspace status --json`
  - 提示词（未传 `-m`，使用默认模型）：
    `Use update_plan with 2 steps (1: check drain_external_reports via search, 2: summarize findings), then use search to locate drain_external_reports in src/event/chat/hybrid/settle.rs, mark both steps completed with update_plan, and reply in 2 concise sentences.`
- **验证步骤**：
  1. 在工作区执行 `./target/debug/lx exec -C . --json "<prompt>"`；
  2. 执行 `./target/debug/lx session show sess-18ef72817bdaf4e0-0 --tools --json` 核验持久化消息与工具记录。
- **期望结果**：
  - 自动落入本工作区隔离库（`~/.lx-t-dev/db/worktrees/lx-delegation-write-guard-plan-and-context-stats-0dd7ebfc/lx.db`），不污染主库；
  - 自动选用默认模型；
  - 首轮成功执行 `update_plan`、`search`、`read`、`update_plan` 并完成，JSONL 输出 `turn.completed` 携带非零 `input_tokens` 与 `output_tokens`。
- **实测结果**：通过。
  - 会话 ID：`sess-18ef72817bdaf4e0-0`
  - 模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`
  - 首轮用量：`input_tokens = 105361`，`cached_input_tokens = 1152`，`output_tokens = 488`
  - `session show --tools` 确认 `update_plan`（`revision: 1` → 完成态）、`search`、`read` 全部状态 `completed`。

### `V7` CLI 续轮（Turn 2：`exec resume` 多轮上下文用量更新与会话列表核验）
- **输入内容**：
  - 续轮提示词：`In one sentence, confirm what tool name manages external ACP agents in this codebase.`
- **验证步骤**：
  1. 执行 `./target/debug/lx exec resume sess-18ef72817bdaf4e0-0 -C . --json "<prompt>"`；
  2. 执行 `./target/debug/lx session list --limit 3 --json` 核验会话汇总字段。
- **期望结果**：
  - `exec resume` 复用同一会话 `sess-18ef72817bdaf4e0-0` 并正确回答 `hybrid_agent`；
  - Turn 2 输出最新单轮 `usage`，`session list` 累计用量更新为两轮之和。
- **实测结果**：通过。
  - Turn 2 用量：`input_tokens = 55754`，`cached_input_tokens = 23808`，`output_tokens = 394`
  - `session list` 汇总：`total_input_tokens = 161115`（`105361 + 55754`），`total_output_tokens = 882`（`488 + 394`），`status = "active"`。

---

## 4. `external`（`hybrid_agent`）运行时专项验证（`V8` ~ `V10`）

测试模块：`src/event/chat/hybrid/tests/external_verify.rs`（与 Phase 4 既有 `wait.rs` 单测无重复）
执行命令：`rtk cargo test --lib -- event::chat::hybrid::tests::external_verify`

### `V8` 外部代理 `Failed` 终态自动唤醒空闲父会话与幂等防重
- **输入内容**：
  - Hybrid 会话下 `spawn` 一个长跑外部代理（`task: "hold"`，title: `"Build check"`）；
  - 将父窗格置为 `RequestState::Idle`（模拟派发后暂停等待），并注入默认模型配置；
  - 向事件层投递 `HybridAcpEvent::TurnFinished { result: Err("cargo build failed with exit 1") }`。
- **验证步骤**：
  1. 运行 `v8_external_failure_auto_wakes_idle_parent_and_delivers_once`；
  2. 检查 `streams.hybrid.undelivered_terminal_runs`、父窗格 `RequestState` 与自动入队的报告消息信封；
  3. 将父窗格重新置回 `Idle` 后再次调用 `drain_external_reports`。
- **期望结果**：
  - 外部代理失败后立即从 `undelivered_terminal_runs` 消费并自动唤醒父会话进入 `Streaming`；
  - 信封包含 `<external_agent_report ... status="failed">` 与错误详情 `cargo build failed with exit 1`；
  - 二次调用 `drain_external_reports` 返回 `false`（幂等不重复唤醒）。
- **实测结果**：通过。

### `V9` 显式 `PendingExternalWait` 让路与重启加载历史严格静默
- **输入内容**：
  - 场景 A：对运行中外部代理显式调用 `hybrid::wait(WaitMode::All)`（登记 `PendingExternalWait`），父窗格处于 `Idle`；
  - 场景 B：上述代理完成落库后，构造全新 `AppState` 与空 `ChatStreams` 模拟重启进程并调用 `handle_load_external_agents`。
- **验证步骤**：
  1. 运行 `v9_external_auto_wake_defers_to_explicit_wait_and_history_reload_is_silent`；
  2. 场景 A 中调用 `drain_external_reports`，随后结束代理验证显式 `wait` 收到结果；
  3. 场景 B 中加载历史 `external_runs` 后检查 `undelivered_terminal_runs` 并调用 `drain_external_reports`。
- **期望结果**：
  - 场景 A：`drain_external_reports` 返回 `false` 让路给显式 `wait`，显式 `wait` 正常收到 `timed_out: false` 结果；
  - 场景 B：历史重载后 `undelivered_terminal_runs` 为空，`drain_external_reports` 返回 `false`，父窗格保持 `Idle`（严格静默）。
- **实测结果**：通过。

### `V10` `hybrid::wait` 响应 `user_stop` 提前唤醒与跨池运行兄弟清单
- **输入内容**：
  - 同一 Hybrid 会话下并行启动两个长跑外部代理 `Alpha worker`（A）与 `Beta worker`（B）；
  - 对 A 发起 10 秒超时的 `hybrid::wait(WaitMode::All)`，随后调用 `handle_stop_external_agents` 停止 A。
- **验证步骤**：
  1. 运行 `v10_external_wait_wakes_on_user_stop_and_sibling_list_tracks_running_external`；
  2. 停止前检查 `collect_running_external_siblings` 输出；
  3. 停止 A 后在 2 秒内等待 `reply_rx` 回执并再次检查 `collect_running_external_siblings`。
- **期望结果**：
  - 停止前兄弟清单包含 A 与 B 两条运行中外部代理；
  - 停止 A 后 `hybrid::wait` 在 2 秒内提前唤醒（远小于 10 秒超时），`timed_out == false` 且 `stopped_by_user == true`；
  - 停止后兄弟清单仅保留仍在运行的 B，不再包含已停止的 A。
- **实测结果**：通过（`V8`–`V10` 共 3/3 passed，耗时 `1.67s`）。

### `V11` `external` 运行中 `send(interrupt=false)` 入队自动续跑
- **输入内容**：
  - Hybrid 会话 `spawn` 一个耗时 `slow:0.2` 的外部代理；
  - 在其 `Running` 期间调用 `hybrid_agent(action="send", message="followup:after_queue", interrupt=false)`。
- **验证步骤**：
  1. 运行 `v11_external_send_while_running_queues_and_auto_continues`；
  2. 断言 `send` 立即返回 `InputSent { status: "queued" }`（不再报 `external_agent_busy`）；
  3. 调用 `hybrid_agent(action="wait")` 等待全部轮次结束。
- **期望结果**：首轮完成后自动从 `queued_messages` 弹出追问启动第二轮，最终进入 `idle` 并返回 `ack=after_queue`。
- **实测结果**：通过。

### `V12` `external` 运行中 `send(interrupt=true)` 立即打断并改向新指令
- **输入内容**：
  - Hybrid 会话 `spawn` 一个阻塞长跑 `hold` 的外部代理；
  - 在其 `Running` 期间调用 `hybrid_agent(action="send", message="followup:redirected", interrupt=true)`。
- **验证步骤**：
  1. 运行 `v12_external_send_with_interrupt_redirects_running_agent_immediately`；
  2. 断言 `send` 立即取消原轮并返回 `InputSent { status: "running" }`；
  3. 在 5 秒内 `wait` 验证新指令完成。
- **期望结果**：不阻塞在原 `hold` 轮，立即改向执行新提示并返回包含 `ack=redirected` 的结果。
- **实测结果**：通过。

### `V13` Daemon 附件透传消除进程分裂与多工作区虚拟窗格隔离
- **输入内容**：
  - 两个不同工作区 `/tmp/lx-ws-alpha` 与 `/tmp/lx-ws-beta` 共享同一 Daemon 引擎（并发调用 `allocate_virtual_pane`）；
  - `StartTurnRequest` 携带 `attachments` 经 `DaemonBridge::pump_effects` 路由（移除 `attachments.is_empty()` 限制）。
- **验证步骤**：
  1. 运行 `daemon::coordinator::engine::tests::allocate_virtual_pane_isolates_distinct_workspaces_without_clobbering_cwd` 及全量 `daemon` 测试（25 项）；
  2. 核验 `state.workspace_cwd_for_pane(pane_a)` 与 `state.workspace_cwd_for_pane(pane_b)` 各自独立且互不覆写。
- **期望结果**：不同工作区在共享同一 Daemon 时各自拥有独立 `Workspace`，并发轮次互不串扰；含 `@external`/`@file`/图片附件的轮次统一走 Daemon，消除 `lx-chat` ↔ `daemon` 进程分裂。
- **实测结果**：通过（`daemon` 25 / 25 passed，`0.25s`）。

### `V14` 已连接 Daemon 的瘦客户端加载外部代理列表不得误中断运行中 `external`
- **输入内容**：
  - Daemon 侧 `spawn` 一个运行中外部代理并落库 `status = "running"`；
  - 模拟已连接 Daemon 的 TUI 瘦客户端（`client_state.daemon.connected = true`，本地 `client_streams.hybrid.runs` 为空）调用 `handle_load_external_agents`。
- **验证步骤**：
  1. 运行 `v14_daemon_connected_client_load_external_agents_does_not_interrupt_live_run`；
  2. 检查客户端 UI 视图状态与 SQLite `agent_external_run.status`。
- **期望结果**：客户端 UI 与 DB 记录均保持 `running`，绝不触发 `recover_stale_external_runs` 将其改写为 `interrupted`。
- **实测结果**：通过（`external_verify` 6 / 6 passed，`3.31s`）。

### `V15` Code Review（`review.md` P0–P3）全量修复验证
- **输入内容**：
  - `daemon::coordinator::engine::tests`（多工作区隔离、后台 `external` 保活与跨工作区回收、空文本+附件 `try_send_with_prebuilt_attachments`）；
  - `event::chat::hybrid::tests::external_verify::v15_interrupt_clears_queue_and_daemon_enabled_guard_with_startup_recovery`（`interrupt` 清空 `queued_messages`、`daemon.enabled=true && connected=false` 防误恢复、`Database::recover_all_stale_external_runs` 启动全库恢复）；
  - `ui::main_content::lx::history::tool::ask::tests::failed_without_detail_renders_error_line_and_is_not_expandable`、`plan::tests`、`wait`、`daemon_sync` 及 E2E 套件。
- **验证步骤**：
  1. 执行定向单元测试（6 个测试模块共 43 项）与独立 E2E 集成测试（5 项）；
  2. 执行 `cargo fmt`、`rtk cargo clippy --all-targets -- -D warnings` 与 `rtk cargo build --bin lx --bin lxc`；
  3. 核验拆分后全部生产文件行数（`mod.rs` 966、`daemon.rs` 922、`engine.rs` 988、`hybrid_attention.rs` 295、`pane_lifecycle.rs` 92、`stream.rs` 586、`sync.rs` 446，全部 ≤ 1000 行）。
- **期望结果**：全部单测、E2E、Clippy 与二进制构建零报错通过。
- **实测结果**：通过（定向单测 **43 / 43 passed**，E2E **5 / 5 passed**，Clippy **0 errors**，双二进制构建成功）。
