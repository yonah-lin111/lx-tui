# Gemini 思考签名、原生传输去标签、Subagent 报告与 Read 诊断 Code Review

> - 状态：全部 P0–P3 已修复并通过 274 项受影响模块单测与 `clippy -D warnings`
> - 评审范围：`git diff dev...HEAD`（工作区 `.worktrees/gemini-thinking-signature-and-subagent-report-integrity`）
> - 评审方式：3 个并行只读 `explore` subagent 分域审查（DB/回放/agent_loop、Transport/TagSplitter、Subagent 结算/Read 工具/文档一致性）
> - 规范核对：生产代码无新增 `unwrap()` / `expect()`；模型/UI 可见文案无中文泄漏；所有测试均位于外部测试文件

---

## 问题总览（按 P0 → P3 排序）

| 编号 | 级别 | 模块 | 关键点 |
|---|---|---|---|
| P0-1 | **P0** | `view_map.rs` / `steps.rs` / `view.rs` / `update/chat` | `ChatMessageView` 缺 `model_provider`/`model_id`、`ToolCallView` 缺 `provider_metadata_json`，导致 TUI 主聊回放 `is_same_model` 恒为 `false` |
| P1-1 | **P1** | `src/chat/tools/read.rs` | `diagnose_missing_folder` 与浅层子目录探测直接用未归一化路径 `starts_with(&ctx.cwd)`，可被 `../` 词法绕过工作区边界 |
| P1-2 | **P1** | `src/chat/agent_loop/mod.rs` / `context.rs` | `response_parts` + `push_response_parts` 将单步全部 `Part` 提前到全部 `ToolCall` 之前，破坏 `Part`/`ToolCall` 交错顺序 |
| P1-3 | **P1** | `src/app/state/lx/chat/stream.rs` | `append_stream_delta` 对无同 `kind` 前驱的空文本签名 delta 直接丢弃，导致独立 `thoughtSignature` 丢失 |
| P1-4 | **P1** | `replay.rs` / `event` & `exec` `subagent/context.rs` | 三处中断/失败清理 `items.retain(...)` 未过滤空/纯空白 `AssistantSignedText` |
| P1-5 | **P1** | `src/chat/transport/google/mod.rs` | `fit_thinking_budget` 在 `max_tokens < 1024` 时返回 `512`，可能超过 `max_tokens` 或超过请求的 `budget` |
| P1-6 | **P1** | `src/chat/thinking/mod.rs` | `TagSplitter` 反引号开围栏未校验 CommonMark info string 禁含反引号，行首 ```` ```<think>``` ```` 误进围栏吞掉后续全文 |
| P2-1 | **P2** | `src/chat/tools/read.rs` | 步骤 2 的 `same_ext`（`rank = 2`）在同扩展名文件 ≥ 5 个时占满槽位，饿死步骤 3 的一级子目录精确同名探测 |
| P2-2 | **P2** | `src/chat/agent/exec/runner.rs` | `append_deltas_to_parts` 合并同 `kind` delta 时忽略元数据边界，连续带签名 chunk 会覆盖丢失前一个签名 |
| P2-3 | **P2** | `src/chat/context/replay.rs` | 中断消息剥离尾部正文签名用 `idx == last_index` 而非 `!has_following_output[idx]`，尾部含被跳过工具/孤立思考时未剥离 |
| P2-4 | **P2** | `src/chat/transport/google/mod.rs` | `contents_of` 无条件回放 `HistoryBlock::Reasoning`，遇到无 Google 签名的空块或跨供应商元数据块会发出空 `thought: true` |
| P2-5 | **P2** | `src/chat/transport/openai/mod.rs` | `reasoning_details` 在 `text: ""` 时吞掉同对象 `summary`；`splitter.is_in_reasoning()` 内晚到结构化推理时 `</think>` 泄漏进正文 |
| P2-6 | **P2** | `event` & `exec` `subagent/settle.rs` | `last_text_segment` / `last_text_body` 跨 `Reasoning` 拼接 `Text` 时直接 `concat()`，无边界空白时文字粘连 |
| P3-1 | **P3** | `src/chat/transport/google/mod.rs` | `extract_google_signature` 未 `.trim()`，与 `encode_google_signature_value` 校验不一致 |
| P3-2 | **P3** | `src/chat/tools/read.rs` | 步骤 3 在 `sort()` 前截断 64 个目录导致非确定性；`max_dist` 按字节长度而非字符数计算 |
| P3-3 | **P3** | `src/chat/tools/read.rs` | 步骤 2 对显式绝对路径扫描父目录的语义需在注释中与工作区边界隔离表述对齐 |
| P3-4 | **P3** | `docs/feature/.../design.md` & `task.md` | 实现演化（`AssistantSignedText`、`saw_structured_reasoning`、`read.rs`、`tool_positions`）需同步回填文档 |

---

## 详细问题分析与修复方案

### P0-1：`view_map.rs` 丢弃 `model_provider` / `model_id` 与工具 `provider_metadata_json`
- **位置**：`src/db/chat/view_map.rs:62,116-117`、`src/app/state/lx/chat/steps.rs`、`src/app/update/chat/view.rs`、`src/app/update/chat/mod.rs:761`、`src/app/update/chat/subagent.rs:210`、`src/app/update/chat/daemon/projection.rs`
- **错误原因**：TUI 主聊每轮上下文装配通过 `chat_message_views_to_db` 将内存 `ChatMessageView` 转为 `ChatMessage` 传入 `context::assemble`。但 `ChatMessageView` 未保存 `model_provider`/`model_id`、`ToolCallView` 未保存 `provider_metadata_json`，`view_map.rs` 全部填 `None`，导致 `replay.rs::is_same_model` 恒为 `false`，TUI 主聊跨轮完全无法回放同模型思考与 `thoughtSignature`。
- **修复方案**：
  1. `ChatMessageView` 增加 `model_provider: Option<String>`、`model_id: Option<String>`，在 `view_message_of` 与创建流式/本地消息处填充，在 `chat_message_views_to_db` 透传；
  2. `ToolCallView` 增加 `provider_metadata_json: Option<String>`，在 `ToolInputEnded`（`app/update/chat/mod.rs`、`subagent.rs`、`stream.rs`）与 `tool_view_of` 填充，在 `chat_message_tool_views` 透传。

### P1-1：`read.rs` 未归一化 `..` 导致词法绕过工作区边界
- **位置**：`src/chat/tools/read.rs:592,597,756`
- **错误原因**：`path::resolve` 不做 `..` 折叠，`ctx.cwd.join("../outside/x")` 仍满足 `Path::starts_with(&ctx.cwd)`，导致 `diagnose_missing_folder` 与浅层子目录探测越界读取工作区外目录。
- **修复方案**：新增词法归一化辅助 `normalize_lexical(path: &Path) -> PathBuf`（折叠 `.` 与 `..`），在 `diagnose_missing_folder` 与步骤 3 中统一对比 `normalize_lexical(dir).starts_with(&normalize_lexical(&ctx.cwd))`，彻底阻断 `..` 逃逸。

### P1-2：`agent_loop` 单步内 `Part` 与 `ToolCall` 相对顺序被重排
- **位置**：`src/chat/agent_loop/mod.rs:778-779,1392-1478`、`src/chat/agent_loop/context.rs:336-355`
- **错误原因**：`response_parts` 跳过工具事件把所有 `Part` 提前合并，`push_response_parts` 再追加全部 `ToolCall`。若单步含 `Reasoning1 -> ToolCall1 -> Reasoning2 -> ToolCall2`，顺序会错乱且跨工具的正文/空签名会错误粘连。
- **修复方案**：将 `response_parts` 与 `push_response_parts` 统一为按 `outcome.deltas` 真实事件顺序构造 `Vec<ModelItem>`：在 `ToolInputEnded` 对应位置冲刷当前文本/思考缓冲并原地插入该 `AssistantToolCall`（仅纳入 `ready_for_context` 中合法对象的调用）。

### P1-3：`stream.rs::append_stream_delta` 丢弃独立空签名块
- **位置**：`src/app/state/lx/chat/stream.rs:74-110`
- **错误原因**：当空文本 + `Some(metadata)` 到达且末尾 step 非同 `kind`（或已有签名）时直接返回，静默丢弃 `thoughtSignature`，导致无法落库供 `/resume` 回放。
- **修复方案**：若末尾 step 为同 `kind` 且 `provider_metadata_json.is_none()` 则原地绑定；否则关闭开放思考块并新建保留 `provider_metadata_json` 的空 `ChatPartView`。

### P1-4：三处 `turn_status_marker` 清理漏滤空/纯空白 `AssistantSignedText`
- **位置**：`src/chat/context/replay.rs:172-177`、`src/event/chat/subagent/context.rs:903-906`、`src/chat/agent/exec/subagent/context.rs:161-164`
- **错误原因**：`retain` 只匹配 `ModelItem::AssistantText`，遗漏 `ModelItem::AssistantSignedText`。
- **修复方案**：在 `replay.rs` 提供共用 `pub(crate) fn is_blank_assistant_text(item: &ModelItem) -> bool`，三处统一调用。

### P1-5：`google::fit_thinking_budget` 在 `max_tokens < 1024` 时越界
- **位置**：`src/chat/transport/google/mod.rs:75-88`
- **错误原因**：`half.max(MIN_THINKING_BUDGET)` 在 `max_tokens <= 512` 时返回 `512 >= max_tokens`，甚至在 `budget = 300, max_tokens = 500` 时放大到 `512`。
- **修复方案**：当 `max_tokens <= MIN_THINKING_BUDGET as u64` 时返回 `0`（关闭思考以免耗尽输出预算）；否则返回 `budget.min(half.max(MIN_THINKING_BUDGET)).min((max_tokens - 1) as i64)`。

### P1-6：`TagSplitter` 未按 CommonMark 校验反引号围栏 info string
- **位置**：`src/chat/thinking/mod.rs:119-129`
- **错误原因**：行首 ```` ```<think>``` ```` 实际是 3 反引号行内代码（CommonMark §4.5 禁止反引号围栏 info string 含反引号），当前直接进入 `fenced_code` 且无法闭合，吞掉后续全部真实 `<think>`。
- **修复方案**：`ch == '`'` 且 `at_line_start && leading_spaces <= 3 && run_len >= 3` 时向后扫描至 `\n`：未见 `\n` 则暂存 `pending`；若 `\n` 前出现 `` ` ``，改按 `inline_code_ticks = run_len` 处理。

### P2-1：`read.rs` 步骤 2 `same_ext` 饿死步骤 3 浅层子目录精确同名探测
- **位置**：`src/chat/tools/read.rs:736-757`
- **修复方案**：步骤 2 先只将 `rank <= 1` 推入 `suggestions`，再执行步骤 3（一级子目录精确同名文件），仍有空位时再补填 `rank == 2`（`same_ext`）。

### P2-2：`exec/runner.rs::append_deltas_to_parts` 合并覆盖元数据边界
- **位置**：`src/chat/agent/exec/runner.rs:977-991`
- **修复方案**：与 `stream.rs::append_stream_delta` 对齐，仅在无元手续写或空签名绑定到无元数据同 `kind` 块时原地合并，否则关闭旧块并新建 `ChatPart`。

### P2-3：`replay.rs` 中断尾部正文签名判断应使用 `!has_following_output[idx]`
- **位置**：`src/chat/context/replay.rs:342,371`
- **修复方案**：将 `!(is_cut && idx == last_index)` 改为 `!(is_cut && !has_following_output[idx])`。

### P2-4：`google::contents_of` 过滤无 Google 签名的空/跨供应商 `Reasoning`
- **位置**：`src/chat/transport/google/mod.rs:218-227`
- **修复方案**：当 `sig.is_none() && (text.is_empty() || provider_metadata_json.is_some())` 时跳过该 `HistoryBlock::Reasoning`。

### P2-5：`openai::Decoder` `reasoning_details` `summary` 回退与晚到切换保护
- **位置**：`src/chat/transport/openai/mod.rs:376-398`
- **修复方案**：分别对 `text` 与 `summary` 提取非空串后再 `.or_else(...)`；仅在 `!self.splitter.is_in_reasoning()` 时切换到 `saw_structured_reasoning = true`。

### P2-6：`last_text_segment` / `last_text_body` 跨 `Reasoning` 拼接补充段落分隔
- **位置**：`src/event/chat/subagent/settle.rs:870-892`、`src/chat/agent/exec/subagent/settle.rs:805-841`
- **修复方案**：记录相邻已收集 `Text` 之间是否跨越了 `Reasoning`；若跨越了 `Reasoning` 且拼接边界两侧均非空白/换行，插入 `"\n\n"`；相邻无 `Reasoning` 阻隔（如因签名拆分）仍用 `""` 直连，并跳过非内部前置纯空白 `Text`。

### P3-1 ~ P3-4（顺手清理）
- `google::extract_google_signature` 补 `.map(str::trim)`；
- `read.rs` 步骤 3 先收集（上限 512）排序再截断 64，且 `max_dist` 改用 `chars().count() / 2`，并明确步骤 2 注释边界；
- 同步更新 `design.md` 与 `task.md`。
