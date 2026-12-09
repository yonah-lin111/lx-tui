# 验证报告：`lx` 委派等待对齐、写前智能识别、`plan`/工具流式渲染与上下文统计修复

- **执行日期**：2026-12-09
- **工作区 / 分支**：`.worktrees/lx-delegation-write-guard-plan-and-context-stats`（`feat/lx-delegation-write-guard-plan-and-context-stats`）
- **关联文档**：[design.md](design.md) / [task.md](task.md)
- **相关提交**：`a4f2db21`、`96b65dd6`、`897d9f2d`、`e28a91eb`、`54649fbd`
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
| **合计** | 覆盖全部 4 项新增/改造能力 | **11 项** | **11 / 11 全通过** |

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
