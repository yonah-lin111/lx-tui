# Gemini 思考签名往返、原生传输去标签与 Subagent 报告完整性任务清单

> - 状态：全部阶段（T1.1–T4.3、T6.1–T6.6）已完成并通过精确校验，合入 `dev`
> - 设计依据：`docs/feature/gemini-thinking-signature-and-subagent-report-integrity/design.md`、`review.md`
> - 代码规范：`docs/standards/code-writing-standards.md`（生产代码禁止 `unwrap()`/`expect()`；所有单元测试必须放外部 `tests.rs` 或 `tests/` 目录）

---

## 阶段一：数据库迁移 v56 与核心数据模型扩展

### T1.1 新增 DB 迁移 v56（`agent_tool_call.provider_metadata_json`）
- **涉及文件**：
  - `src/db/mod.rs`
  - `src/db/migration.rs`
  - `src/db/migration/v56_tool_call_provider_metadata.rs`（新建）
  - `src/db/migration/schema/legacy.rs`（或新建库建表 SQL）
- **关键改动**：
  1. `SCHEMA_VERSION` 从 `55` 顺延至 `56`。
  2. 新增 `migrate_to_v56`：先用 `has_column(conn, "agent_tool_call", "provider_metadata_json")?` 幂等检查，不存在时执行 `ALTER TABLE agent_tool_call ADD COLUMN provider_metadata_json TEXT`。
  3. 在 `migration.rs` 中注册 `version < 56` 升级分支并推进 `user_version` 至 `56`。
  4. 新建库初始化表结构同步包含 `provider_metadata_json TEXT`。

### T1.2 DB 读写与 Fork 透传 `agent_tool_call.provider_metadata_json`
- **涉及文件**：
  - `src/db/chat/mod.rs`
  - `src/db/chat/tools/`（工具调用写入与更新模块）
  - `src/db/chat/fork/rows.rs`
- **关键改动**：
  1. `ToolCallRecord` 新增 `pub provider_metadata_json: Option<String>`。
  2. `load_chat_session` 查询 `agent_tool_call` 增加 `provider_metadata_json` 字段读取。
  3. 工具调用写入/落库函数接受并持久化 `provider_metadata_json`。
  4. `fork/rows.rs` 在复制 `agent_tool_call` 时保留 `provider_metadata_json`。

### T1.3 扩展 `ChatDelta::ToolInputEnded`、`ModelItem` 与 `HistoryBlock`
- **涉及文件**：
  - `src/chat/events.rs`
  - `src/chat/transport/tools/mod.rs`
  - `src/chat/cache_diag.rs`
  - `src/chat/agent_loop/auto_compact.rs`
  - 全仓所有 `ChatDelta::ToolInputEnded` / `ModelItem` / `HistoryBlock` 匹配点
- **关键改动**：
  1. `ChatDelta::ToolInputEnded` 新增 `provider_metadata_json: Option<String>`（`openai` / `anthropic` / `responses` 传 `None`，`google` 传提取的命名空间签名）。
  2. `ModelItem` 新增 `AssistantReasoning { text: String, provider_metadata_json: Option<String> }`，并为 `AssistantText`、`AssistantToolCall` 增加 `provider_metadata_json: Option<String>`（提供辅助构造器保持测试简洁）。
  3. `HistoryBlock` 新增 `Reasoning { text, provider_metadata_json }`，并为 `Text`、`ToolCall` 增加 `provider_metadata_json`。
  4. `openai/mod.rs`、`anthropic/mod.rs`、`responses/mod.rs` 忽略 `HistoryBlock::Reasoning` 与工具 `provider_metadata_json`；`cache_diag.rs` 与 `auto_compact.rs` 补全 `AssistantReasoning` 处理。

### T1.4 阶段一单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/db/migration/v56_tool_call_provider_metadata/tests.rs`（新建）
  - `src/db/chat/tests.rs` / `src/db/chat/fork/tests.rs`
- **关键用例**：
  1. v55 旧库升级至 v56 幂等性校验、`user_version == 56`、旧工具行 `provider_metadata_json` 为 `NULL`。
  2. 新库写入与加载带 `provider_metadata_json` 的 `agent_tool_call` 往返一致。
  3. `fork` 后子会话完整继承 `agent_tool_call.provider_metadata_json`。

---

## 阶段二：Gemini 原生协议对齐 `opencode-v2` 与 `sameModel` 上下文回放

### T2.1 `google/mod.rs` 移除 `TagSplitter`、补齐 `thoughtSignature` 采集与 `thinkingBudget` 限幅
- **涉及文件**：
  - `src/chat/transport/google/mod.rs`
- **关键改动**：
  1. 移除 `Decoder.splitter: TagSplitter`，`thought == false` 正文直接发 `PartKind::Text`，`finish()` 返回 `Vec::new()`。
  2. 新增 `encode_google_signature` / `extract_google_signature`（命名空间 `{"google":{"thoughtSignature":"..."}}`）与 `fit_thinking_budget`（上限 `max_tokens / 2`，正数下限 `MIN_THINKING_BUDGET = 512`，`<= 0` 原样透传）。
  3. `decode_frame` 从每个 `part` 提取 `thoughtSignature`：
     - `functionCall` → 写入 `ChatDelta::ToolInputEnded.provider_metadata_json`；
     - `thought: true` → 写入 `PartKind::Reasoning`（含 `text == ""` 且带签名的尾部空块）；
     - `thought: false`/缺省 → 写入 `PartKind::Text`（含 `text == ""` 且带签名的尾部空块）。
  4. `contents_of` 完整回放 `HistoryBlock::Reasoning`（`thought: true` + `thoughtSignature`）、`HistoryBlock::Text`（assistant 附带 `thoughtSignature`）、`HistoryBlock::ToolCall`（优先真实签名；同 model turn 尚无真实签名时兜底 `skip_thought_signature_validator`，已有真实签名后兄弟无签名调用不补哨兵）。

### T2.2 历史回放 `sameModel` 隔离与中断尾部保护
- **涉及文件**：
  - `src/chat/context/replay.rs`
  - `src/chat/context/mod.rs`（调用 `assistant_items` 传入目标 `(provider, model_id)` 的入口）
- **关键改动**：
  1. `assistant_items` 接入目标模型 `ReplayModel { provider, model_id }`，计算 `same_model` 与 `is_cut = message.status != "complete"`。
  2. `same_model == true`：回放 `AssistantReasoning`（丢弃 `is_cut` 尾部无后续输出的孤立思考，保留带签名的空思考块）、带签名 `AssistantText`（`is_cut` 尾部剥离签名）、带签名 `AssistantToolCall`。
  3. `same_model == false`：跳过所有历史 `reasoning`（决策 5 A2），并剥离 `AssistantText` 与 `AssistantToolCall` 的 `provider_metadata_json`。

### T2.3 本轮内多步循环（`agent_loop`）与状态层签名透传
- **涉及文件**：
  - `src/chat/agent_loop/context.rs`
  - `src/chat/agent_loop/`（响应收集与工具落库调用点）
  - `src/app/state/lx/chat/stream.rs`（核对非空文本 + `Some(metadata)` 的 part 合并/绑定边界）
- **关键改动**：
  1. `ReadyToolCall` 新增 `provider_metadata_json: Option<String>`，在工具调用结束事件中保存并写入 DB。
  2. `agent_loop` 在单步响应收尾时按顺序收集本步的 `AssistantReasoning` / `AssistantText` / `AssistantToolCall`（均带 `provider_metadata_json`）并经 `push_response` 写入 `TurnContext.items`，确保同轮下一步立即携带真实 `thoughtSignature`。
  3. 确认 `append_stream_delta` 对 Gemini 末尾空文本签名 delta 及带签名非空 delta 均不丢元数据。

### T2.4 阶段二单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/chat/transport/google/tests.rs`
  - `src/chat/context/tests/model_switch.rs`（或新增 `src/chat/context/tests/gemini_signature.rs`）
  - `src/chat/agent_loop/tests/context.rs`
- **关键用例**：
  1. 原生 Google 正文含 `` `<think>` `` / `<think>` 字面量时 100% 保持 `PartKind::Text`，绝不误切进 `Reasoning`。
  2. `decode_frame` 正确采集 `thought` / `text` / `functionCall` 与空文本尾部 part 的 `thoughtSignature`。
  3. `contents_of` 正确回放带签名 `reasoning` / `text` / `functionCall`；并发调用首个带签名时兄弟无签名调用不补哨兵；首个无签名时补 `skip_thought_signature_validator`。
  4. `fit_thinking_budget` 覆盖 `<= 0`、无 `max_tokens`、超 `max_tokens / 2`、触发 `MIN_THINKING_BUDGET = 512` 边界。
  5. `sameModel` 与跨模型切换（如 DeepSeek → Gemini）：跨模型跳过历史 `reasoning` 且剥离签名；同模型保留签名且对 `interrupted` 消息尾部孤立思考/尾部签名做剥离。

---

## 阶段三：移除其余原生传输 `TagSplitter` 并升级 `TagSplitter` Markdown 代码感知

### T3.1 从 `anthropic` 与 `responses` 移除 `TagSplitter`
- **涉及文件**：
  - `src/chat/transport/anthropic/mod.rs`
  - `src/chat/transport/responses/mod.rs`
- **关键改动**：
  1. 移除两个 `Decoder` 中的 `splitter: TagSplitter` 字段与 `TagSplitter` 引入。
  2. `text_delta` / `response.output_text.delta` 直接发出 `PartKind::Text`；`finish()` 返回 `Vec::new()`。

### T3.2 升级 `TagSplitter` 支持 Markdown 行内代码与围栏代码块（供 `openai` 使用）
- **涉及文件**：
  - `src/chat/thinking/mod.rs`
- **关键改动**：
  1. 为 `TagSplitter` 增加 `at_line_start`、`leading_spaces`、`fenced_code`、`inline_code_ticks`、`consecutive_newlines` 状态字段。
  2. 在围栏代码块（```` ``` ```` / `~~~`）与行内代码（`` `...` ``）内屏蔽 `OPEN_TAGS` / `CLOSE_TAGS` 匹配，原样输出字面量标签。
  3. 正确处理跨 chunk 拆分的反引号/波浪线与半截标签；遇到 `\n\n` 空行时重置未闭合的 `inline_code_ticks`，防止孤立反引号永久屏蔽后续真实 `<think>` 标签。

### T3.3 阶段三单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/chat/thinking/tests.rs`
  - `src/chat/transport/anthropic/tests.rs`
  - `src/chat/transport/responses/tests.rs`
  - `src/chat/transport/openai/tests.rs`
- **关键用例**：
  1. `TagSplitter` 在行内代码（单反引号 `` `<think>` ``、双反引号 ```` ``<thinking>`` ````）与围栏代码块（```` ```xml\n<think>\n``` ````、`~~~`）内不翻转状态、不剥离标签。
  2. 跨 chunk 逐字节喂入（1-byte chunking）时围栏与行内代码状态与整段喂入完全等价。
  3. 孤立未闭合反引号在 `\n\n` 段落边界后恢复识别真实 `<think>...</think>`。
  4. `anthropic` 与 `responses` 正文包含裸 `<think>` / `` `<think>` `` 时均保持 `PartKind::Text`。

---

## 阶段四：统一 Subagent 报告正文提取逻辑

### T4.1 修复 `event/chat/subagent/settle.rs::last_text_segment`
- **涉及文件**：
  - `src/event/chat/subagent/settle.rs`
- **关键改动**：
  1. 逆序遍历 `message.steps` 时跳过 `PartKind::Reasoning`（仅在 `AssistantStepView::Tool { .. }` 且 `found == true` 时 `break`），收集并正序拼接最后一次工具调用之后的全部非空 `Text` part。

### T4.2 修复 `exec/subagent/settle.rs::last_text_body` 与工具边界记录
- **涉及文件**：
  - `src/chat/agent/exec/subagent/mod.rs`（或 `ChildHandle` 定义与工具事件记录处）
  - `src/chat/agent/exec/subagent/settle.rs`
- **关键改动**：
  1. 在 `ChildHandle` 记录 `tool_part_boundaries: Vec<usize>`（每次工具调用发生时记录当前 `handle.parts.len()`）。
  2. 重写 `last_text_body(parts, &handle.tool_part_boundaries)`，按工具边界分段，取最后一个包含非空 `kind == "text"` 的分段内全部 `text` part 正序拼接，跳过 `reasoning` part，与 `event` 路径完全对齐。

### T4.3 阶段四单元测试补全（外部测试文件）
- **涉及文件**：
  - `src/event/chat/subagent/tests/`（或既有外部测试文件）
  - `src/chat/agent/exec/tests/subagent_tests.rs`
- **关键用例**：
  1. 终轮被 `provider_metadata_json` 拆成多段 `Text` part → 完整拼接无截断。
  2. 终轮为 `Text -> Reasoning -> Text` → 跳过 `Reasoning` 并拼接前后两段 `Text`。
  3. 含工具调用 `Text(独白) -> Tool -> Text(报告)` → 仅提取工具后的最终报告。
  4. 结尾全为工具 `Text(报告) -> Tool` → 回退提取工具前的报告。

---

## 阶段六：桌面实测补充修复与 Code Review（P0–P3）修复

### T6.1 OpenAI 结构化推理旁路与 `read` 工具 `NotFound` 诊断（已完成）
- `0bea190f`：`openai::Decoder` 增加 `saw_structured_reasoning` 旁路 `TagSplitter`。
- `abef47e9`：`read.rs` 增加 `cwd` 提示、缺失目录诊断与 1 级子目录建议。

### T6.2 Review P0-1 修复：TUI `view_map` 透传 `model_provider`/`model_id` 与工具 `provider_metadata_json`
- 涉及文件：`src/app/state/lx/chat/steps.rs`、`src/app/update/chat/view.rs`、`src/app/update/chat/mod.rs`、`src/app/update/chat/subagent.rs`、`src/app/state/lx/chat/stream.rs`、`src/db/chat/view_map.rs`、`src/app/update/chat/daemon/projection.rs`。

### T6.3 Review P1-2 / P1-3 / P1-4 / P2-2 / P2-3 修复：流式签名顺序、空签名保留与中断清理
- 涉及文件：`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/context.rs`、`src/app/state/lx/chat/stream.rs`、`src/chat/agent/exec/runner.rs`、`src/chat/context/replay.rs`、`src/event/chat/subagent/context.rs`、`src/chat/agent/exec/subagent/context.rs`。

### T6.4 Review P1-5 / P1-6 / P2-4 / P2-5 / P3-1 修复：Google/OpenAI 协议边界与 `TagSplitter` CommonMark 围栏
- 涉及文件：`src/chat/transport/google/mod.rs`、`src/chat/transport/openai/mod.rs`、`src/chat/thinking/mod.rs`。

### T6.5 Review P1-1 / P2-1 / P2-6 / P3-2 / P3-3 修复：`read.rs` 路径归一化与优先级、Subagent 跨思考分隔符
- 涉及文件：`src/chat/tools/read.rs`、`src/event/chat/subagent/settle.rs`、`src/chat/agent/exec/subagent/settle.rs`。

### T6.6 Review 修复单元测试与全量精确校验
- 补齐上述全部 P0–P3 修复对应的外部单元测试并运行 `cargo fmt`、`cargo clippy --lib --tests -- -D warnings` 与目标 `cargo test`。

## 阶段五：精确校验与收尾

1. `rtk cargo fmt --check`
2. `rtk cargo clippy --all-targets -- -D warnings`
3. 按影响范围运行目标单元测试：`rtk cargo test chat::thinking chat::transport::google chat::transport::anthropic chat::transport::responses chat::transport::openai chat::context db::migration::v56 subagent`
4. 视需要运行全量 `rtk cargo test` 确认无跨模块回归。
