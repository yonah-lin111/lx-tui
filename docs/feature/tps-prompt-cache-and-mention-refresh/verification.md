# 验收记录（verification.md）

- **分支**：`tps-prompt-cache-mention`（worktree：`.worktrees/tps-prompt-cache-mention`）
- **基线**：`dev @ 726af1d3`，`SCHEMA_VERSION` 33 → **34**
- **执行门禁**：`cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全绿

## 1. 交付内容

### Phase 1 — DB v34

- `agent_message` 新增 `turn_output_tokens` / `decode_ms` / `turn_duration_ms` / `turn_context`；
  `agent_tool_call` 新增 `model_output`（纯 `ALTER TABLE`，可空列，旧库原地升级）。
- `ChatMessage` 增加 `turn_stats` 与 `turn_context`；`ToolCallRecord` / `ToolCallResult` 增加 `model_output`。
- fork / 子 agent 复制同步保留新列；`Usage` 增加 `reasoning`（不改变 `context_tokens` 口径）。
- 迁移测试：v33 结构（DROP COLUMN 模拟）升级到 v34，数据零丢失、外键无违规。

### Phase 2 — Token 速度（opencode v2 口径）

- 单次成功尝试记录 `request_ms`、`decode_ms`、`has_first_token`、`streamed_reasoning`；
  重试退避从 `usage_log.duration_ms` 与 `decode_ms` 中剔除。
- 四种 transport 解析推理 token（OpenAI / Responses / Anthropic / Google）。
- `TurnThroughput` 按步累加 `Σ(output+reasoning)` 与 `Σ(decode_ms)`；隐藏未流式思考回退
  `request_ms`；`steer` 分段重置吞吐。
- 主会话 / Subagent / BTW 三条结算链路均落库 v34 三列，重启后页脚与结算时一致。
- 页脚：`out` 取整轮输出；`tok/s` 仅在非 `failed`、`decode_ms ≥ 250ms`、`speed ≥ 0.05` 时显示；
  旧历史（无 `decode_ms`）不拿墙钟伪算。

### Phase 3 — Prompt Cache

- 环境快照移除分钟级 `<time>`；`compose_system_prompt` 不再现场采集环境；
  `PromptParts` 稳定段（identity → instructions → skills → mcp）在前、环境在后。
- 主会话 / exec / BTW 的环境快照改挂到当前用户轮（`<turn_context>` 独立 `UserText` 项），
  并写入 `agent_message.turn_context`；历史回放读取同一字段，前缀字节稳定。
- 自动压缩摘要从系统提示移到历史首项，压缩不再改写 `tools + system` 前缀。
- 工具结果：同轮 `format_for_model` 文本经 `truncate_result_for_replay` 后随 `FinishTool`
  落库 `model_output`；回放优先使用它，旧行回退 `strip_ui_diff_json(result_json)`。
- `/permission` 切换不再裁剪 `exec_command` schema（删除 `trim_escalation_parameters`）。
- Anthropic：最多 4 个 `cache_control: {"type":"ephemeral"}`（末工具 / system / 最新消息可缓存块，
  不标记 thinking）；OpenAI 官方 Chat / Responses 发送 `prompt_cache_key`，兼容端点与
  ChatGPT 后端跳过。
- 新增 `lx::cache` 前缀指纹诊断（tools + system 变化时告警，不记录提示正文）。

### Phase 4 — `@` 文件列表 SWR

- `LxMention`（主输入框 / Subagent 追问 / BTW）与 `MentionState`（右侧 Prompt）统一：
  `cache_dirty` + `cached_at` + 5s TTL；重扫期间保留旧缓存，零 `scanning…` 闪烁。
- 新 `@` 会话、Esc/压制/会话结束、根变化均置脏；后台结果按 `path` 保持当前高亮。
- 事件层新增 `mark_mention_caches_dirty`：主/子 agent 工具结算、子 agent 终态、
  本地 `!cmd` 终态、进入 Agent/BTW 编辑、切回 lx 视图均置脏。
- 测试覆盖：置脏后 SWR 重扫、新文件进入面板、高亮按路径保持、旧缓存重扫期间可用。

## 2. 验证结果

| 检查 | 结果 |
| :--- | :--- |
| `cargo fmt` | 通过 |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo test` | 6103 lib 测试 + 全部集成测试通过，0 failed |
| 生产文件行数 | 本轮触及的大文件均 ≤ 1000：`db/chat/mod.rs` 958、`agent_loop/mod.rs` 946、`context/mod.rs` 978 |

拆分记录：

- `src/db/chat/finish.rs`：终态写入与 v34 统计/上下文（248 行）
- `src/chat/agent_loop/summary.rs`：`TurnSummary` / `TurnThroughput`（94 行）
- `src/chat/context/limits.rs`：工具回放上限与截断（独立模块）

## 3. 与 design.md 的偏差（已知限制）

1. **子 agent 系统提示仍内联环境快照**：子会话走独立装配器（`event/chat/subagent/context.rs`），
   本轮只把主会话 / exec / BTW 的环境迁到用户轮；子会话多轮缓存收益低于主会话，未在本次改动。
2. **未实现 `turn_context` 增量 diff**：当前每轮写入完整环境快照（已移除时间字段），
   前缀稳定性不受影响，仅多约 200 token/轮。
3. **运行时摘要（进程/计划/子 agent 列表）仍按旧路径并入最后一条用户项**：不影响系统前缀，
   但会在上一轮用户消息处造成一次局部 cache 断点。
4. **cache 诊断仅覆盖 tools + system 指纹**：未实现逐消息前缀哈希比对。
5. **旧库历史工具结果**：`model_output IS NULL` 时仍回退 JSON 投影，无法与当年实时文本逐字节一致。

## 4. 手工验证建议（TUI）

- 多步工具轮次（中间跑 20s 命令）：页脚 `tok/s` 只反映模型生成速度，总耗时仍是整轮墙钟。
- 重启后打开同一会话：`out` / `tok/s` / 耗时与结算时一致。
- 连续 3 轮对话 + 工具调用：日志 `lx::cache` 不应出现 `prompt cache prefix changed`（除权限/模型切换）。
- 主输入框、Subagent 追问、BTW、右侧 Prompt 四处：Agent `write` 新文件后立即输入 `@` 可看到；
  已缓存面板再次输入 `@` 无闪烁、后台更新不打乱高亮。
