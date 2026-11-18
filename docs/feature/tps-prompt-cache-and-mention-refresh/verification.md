# 验证报告（verification.md）

- **分支**：`dev`（merge commit `cbdc4815`；原分支 `tps-prompt-cache-mention` 与 worktree `.worktrees/tps-prompt-cache-mention` 已清理）
- **验证环境**：工作区隔离库 `~/.lx-t-dev/db/worktrees/tps-prompt-cache-mention-0085828f/lx.db`（`user_version = 34`，CLI 实测后已随 worktree 清理）
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`
- **CLI 会话 ID**：`sess-18e8fe814a8950a0-0`（全链路两轮 `exec` / `exec resume` / `session show/fork/delete`）与 `sess-18e900fe877f7e10-0`（评审修复后 `<turn_context>` 增量去重实测）

---

## 一、CLI 实测验证项（默认模型，当前 worktree）

### V1. DB v34 Schema 与就地升级

- **输入内容**：打开当前工作区隔离库，运行 `v33_database_upgrades_to_v34_with_turn_metric_columns`。
- **验证步骤**：检查 `PRAGMA user_version`、`agent_message` / `agent_tool_call` 列结构及外键完整性。
- **期望结果**：`user_version = 34`；新增 5 列全可空，旧行保持 `NULL`，外键零违规（已通过：`PRAGMA user_version = 34`、单测通过）。

### V2. 多步工具轮 `tok/s` 与跨步账单持久化

- **输入内容**：`./target/debug/lx-tui exec --json "Use the read tool to read Cargo.toml lines 1 to 5, then run exec_command with 'sleep 1 && echo VERIFY_OK', then reply in one short sentence with the package name."`
- **验证步骤**：执行命令后查询 `agent_message`、`agent_session` 与 `usage_log`。
- **期望结果**：
  - `decode_ms` 剔除 1028ms 工具耗时与 TTFT，`turn_output_tokens` 跨步求和，`turn_duration_ms` 保留整轮墙钟；
  - 实测值：`input_tokens=24057`、`output_tokens=26`、`turn_output_tokens=136`、`decode_ms=602`（≈ `225.9 tok/s`）、`turn_duration_ms=4870`、`agent_session.total_output_tokens=136`；`usage_log.duration_ms=1901`（不含退避）。

### V3. 短窗口 / 失败轮 / 旧历史 `tok/s` 护栏

- **输入内容**：`./target/debug/lx-tui exec resume sess-18e8fe814a8950a0-0 --json "Reply with only the package name from Cargo.toml you just read."` 及单测 `stats_line_hides_tps_without_decode_window_or_on_failure`。
- **验证步骤**：对比第 2 轮 DB 记录与 `stats_line` 渲染输出。
- **期望结果**：第 2 轮 `turn_output_tokens=4`、`decode_ms=135`（`< 250ms`）；页脚隐藏 `tok/s`（`failed` 轮与无 `decode_ms` 旧历史同理），`out` 显示整轮输出。

### V4. 静态系统前缀、`<turn_context>` 增量持久化与无 `<time>`

- **输入内容**：两轮 CLI 会话 `sess-18e900fe877f7e10-0`（`exec` 读 `Cargo.toml` → `exec resume` 续轮）及 `sess-18e8fe814a8950a0-0`。
- **验证步骤**：查询两轮 `user` 消息的 `turn_context`，并检查 `~/.lx-t-dev/logs/lx-tui.log.2026-11-18` 的 `lx::cache` 日志。
- **期望结果**：第 0 轮写入 `<turn_context><environment_context>...</turn_context>`（1084 bytes，不含 `<time>`），第 1 轮环境未变化时 `turn_context` 为 `NULL`（0 冗余 token，输入仅 +14 tok）；全程无 `lx::cache` 前缀断裂告警。

### V5. 工具 `model_output` 落库与 `exec resume` 续轮回放

- **输入内容**：V2 触发的 `read` 与 `exec_command` 工具调用 + V3 `exec resume` + `lx-tui session show sess-18e8fe814a8950a0-0 --tools --json`。
- **验证步骤**：比对 `agent_tool_call.result_json` 与 `model_output`，并验证第 2 轮能准确答出 `lx-tui`。
- **期望结果**：`read`（`result_len=446` / `model_out_len=445`）与 `exec_command`（`result_len=431` / `model_out_len=180`）均独立落库 `model_output`；`exec resume` 正确回答 `lx-tui`。

### V6. Session Fork 保留 v34 字段

- **输入内容**：`./target/debug/lx-tui session fork sess-18e8fe814a8950a0-0 --json`
- **验证步骤**：查询新会话 `sess-18e8fe8785945ea0-0` 的 `agent_message` 与 `agent_tool_call`，随后 `session delete` 清理。
- **期望结果**：新会话完整保留 `turn_output_tokens`（136 / 4）、`decode_ms`（602 / 135）、`turn_duration_ms`（4870 / 1781）、`turn_context`（1053 / 1053）及 `model_output`（445 / 180）。

---

## 二、自动化单测覆盖项（非 CLI 直接触达部分）

### V7. TTFT 分离、推理 token 解析与隐藏推理保护

- **输入内容**：`metrics_separate_ttft_from_decode_window`、`throughput_accumulates_steps_and_falls_back_for_hidden_reasoning`。
- **验证步骤**：`cargo test --lib chat::client`、`cargo test --lib chat::agent_loop`、`cargo test --lib chat::transport`。
- **期望结果**：TTFT 不计入 `decode_ms`；四类 transport 填充 `Usage.reasoning`；隐藏未流式思考回退 `request_ms`；`steer` 分段重置吞吐（全部通过）。

### V8. `exec` 与 Subagent / BTW 结算落库链路

- **输入内容**：`exec_persists_turn_context_stats_and_billing`、`exec_keeps_static_tool_schema_and_loads_db_sandbox_rules` 及 `app::update::chat` / `event::chat` 测试集。
- **验证步骤**：`cargo test --lib chat::agent::exec`、`cargo test --lib event::chat`、`cargo test --lib app::update::chat`。
- **期望结果**：主会话 / `exec` / Subagent / BTW 均透传 `TurnThroughput` 与 `TurnStats`；`exec_command` 保持静态 schema 不裁剪（全部通过）。

### V9. 历史前缀字节稳定、`auto_compact` 与 Provider Cache 提示

- **输入内容**：`cache_stability` 3 轮 4 类 Transport 字节前缀对比、`tool_replay_prefers_persisted_model_output`、`explicit_cache_breakpoints_are_capped_and_never_mark_thinking`、`cache_control_marks_system_instructions_and_skips_empty_blocks`、`prompt_cache_key_only_for_official_endpoints`、`prompt_cache_policy_supports_model_and_provider_overrides`。
- **验证步骤**：`cargo test --lib chat::context`、`cargo test --lib chat::transport`、`cargo test --lib chat::btw`、`cargo test --lib config::ai`。
- **期望结果**：`ModelContext::next_request` / `shrink_once` 透传缓存选项；3 轮（含权限/运行时变更与工具调用）前缀字节跨 4 类 Transport 100% 稳定；手动与自动压缩摘要均置入 `items` 首项且子 agent 不内联环境；Anthropic 优先标记 `messages[0]` 静态尾段且断点 ≤ 4、不标 `thinking` 或空文本；OpenAI 官方端点发 `prompt_cache_key` 并支持 `promptCache`/`promptCacheKey` 配置覆盖；`lx::cache` 4 段哈希与消息前缀诊断生效（全部通过）。

### V10. 四处 `@` 文件列表 SWR 刷新与主动置脏

- **输入内容**：`dirty_cache_rescans_and_preserves_highlight_by_path`、`next_rescan_deadline_and_ttl_swr`、`swr_apply_entries_preserves_anchor_and_viewport`、`default_and_suppress_mark_cache_dirty_and_reset_session` 及 `mark_mention_caches_dirty` 调用点（工具完成 / 子 agent 终态 / `!cmd` 退出 / 进入编辑 / 视图与工作区切换 / 聚焦恢复）。
- **验证步骤**：`cargo test --lib app::state::lx::mention`、`cargo test --lib app::prompt`、`cargo test --lib app::update`。
- **期望结果**：置脏或超 5s TTL 到期唤醒后台重扫，重扫期间保留旧缓存无 `Loading` 闪烁，新结果到达按 `path` 保持高亮、`anchor` 与显式滚轮 `viewport`（全部通过）。

---

## 三、门禁与已知限制

- **编译与测试门禁**：`dev` 合入后 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`（`6124` lib + `64` integration = `6188 passed; 0 failed; 8 ignored`）全绿。
- **已知限制**：TUI 交互渲染、审批阻塞扣除实时计时与四处 `@` 实时按键效果仍建议在工作区运行 `cargo run` 目视确认；6 个历史遗留 >1000 行生产文件与 4 个 >1500 行测试文件保持最小必要改动，待后续专项重构拆分。
