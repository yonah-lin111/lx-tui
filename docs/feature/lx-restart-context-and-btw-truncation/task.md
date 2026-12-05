# lx 重启后 Agent 上下文丢失与 `/btw` 参考上下文截断修复任务拆解

> 状态：全部阶段（T0.1–T4.1 + 评审修复 R1）已完成验证并合并至 `dev` 分支（详见 [verification.md](verification.md)、[review.md](review.md)）
> 设计依据：[design.md](design.md)
> 执行原则：遵循 TDD（先补复现测试，再改生产代码）；严格遵守单生产文件 ≤ 1000 行规范；每阶段完成后执行精确范围测试，全部完成后执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

## 完成进度总览

- [x] **T0.1** 新增失败轮英文标记原语（`format_turn_failed_marker`，含控制字符归一、200 字符上限与标准 XML 实体转义）
- [x] **T0.2** 拆分 `src/chat/context/replay.rs` 与公共终态原语
- [x] **T1.1** 主会话历史回放支持 `failed` / `interrupted` 轮次及零产出/纯空白剥离
- [x] **T1.2** TUI 与 Exec 子 Agent 历史回放对齐 `failed` 轮次（含零产出与含工具/部分正文场景）
- [x] **T2.1** `/compact` 纳入 `failed` / `interrupted` 轮次并拆分 `src/chat/compact/tests.rs`
- [x] **T3.1** `/btw` 动态预算（含 `Some(0)` 过滤）、两级结构化降级（三阶段保护锚点轮）与 XML 闭合标签中和（测试拆至 `src/chat/btw/reference/tests.rs`）
- [x] **T3.2** `src/chat/btw.rs` 接入父/子会话 Compact 检查点（含 QA 隔离）与端到端 DB 测试
- [x] **T4.1** 行数审查、格式化、Clippy、跨模块验证（V1–V10）与 3 路只读评审整改（[review.md](review.md)）

---

## 阶段 0：模块拆分与公共终态标记原语

### T0.1 新增失败轮英文标记原语（`format_turn_failed_marker`）

**涉及文件**

- `src/chat/agent/prompts.rs`
- `src/chat/agent/prompts.rs` 对应测试（或 `src/chat/context/tests/`）

**关键实现点**

1. 保留 `SUBAGENT_TURN_ABORTED_MARKER` 逐字不变（避免破坏任何子 agent 既有测试）。
2. 在 `src/chat/agent/prompts.rs` 新增 `pub fn format_turn_failed_marker(error_code: Option<&str>) -> String`：
   ```rust
   pub fn format_turn_failed_marker(error_code: Option<&str>) -> String {
       let reason = error_code
           .map(str::trim)
           .filter(|code| !code.is_empty())
           .map(escape_xml_attr);
       let open = match reason {
           Some(code) => format!("<turn_failed reason=\"{code}\">"),
           None => "<turn_failed>".to_string(),
       };
       format!(
           "{open}\n\
            The previous turn failed before completion. Any tool calls shown above were already \
            executed; do not repeat completed edits. Follow the new instructions below.\n\
            </turn_failed>"
       )
   }
   ```
3. `escape_xml_attr` 转义 `<`、`>`、`"`、`'`、`&`（标准 XML 实体）并将控制字符归一为空格、折叠首尾空白并限长 200 字符，防止错误码破坏 XML 标签或膨胀重放。
4. 在 `src/chat/agent/mod.rs` 重导出 `format_turn_failed_marker`（与 `SUBAGENT_TURN_ABORTED_MARKER` 同位置）。

**验证**

```bash
cargo test chat::agent
```

**完成标准**：有原因码、无原因码、含特殊 XML 字符原因码均通过单测；生产代码无 `unwrap`/`expect`。

**依赖**：无。

---

### T0.2 拆分 `src/chat/context/replay.rs`（消除 1006 行超限债务）

**涉及文件**

- `src/chat/context/mod.rs`
- `src/chat/context/replay.rs`（新增）

**关键实现点**

1. 将 `src/chat/context/mod.rs` 中的轮次规划与工具回放逻辑整体无损迁入 `src/chat/context/replay.rs`：
   - `PlannedTurn`
   - `plan_turns`、`plan_turn`、`planned_tokens`、`plan_user_shell`
   - `assistant_items`、`replay_pair`、`failure_content`、`strip_ui_diff_json`、`describe_change_json`、`replay_tool_images`
   - `item_tokens`、`message_text_of`
2. 在 `src/chat/context/replay.rs` 定义两个全库共用函数并通过 `src/chat/context/mod.rs` 重导出（`pub(crate)`）：
   ```rust
   pub(crate) fn is_replayable_assistant_status(status: &str) -> bool {
       matches!(status, "complete" | "interrupted" | "failed" | "cancelled")
   }

   pub(crate) fn turn_status_marker(status: &str, error_code: Option<&str>) -> Option<String> {
       match status {
           "interrupted" | "cancelled" => {
               Some(crate::chat::agent::SUBAGENT_TURN_ABORTED_MARKER.to_string())
           }
           "failed" => Some(crate::chat::agent::format_turn_failed_marker(error_code)),
           _ => None,
       }
   }
   ```
3. 导出 `pub(crate) use replay::{assistant_items, is_replayable_assistant_status, strip_ui_diff_json, turn_status_marker};`（供子 agent、`/compact`、`/btw` 复用 `strip_ui_diff_json` 等）。
4. 确认 `src/chat/context/mod.rs` 行数降至 ~490 行，`src/chat/context/replay.rs` 约 ~530 行。

**验证**

```bash
cargo test chat::context
```

**完成标准**：纯重构阶段现有全部 `chat::context` 测试全绿；两文件行数均 < 600 行。

**依赖**：T0.1。

---

## 阶段 1：根因 1 — 主会话与子 Agent 对 `failed` / `interrupted` 轮次的回放

### T1.1 主会话上下文回放支持 `failed` / `interrupted` 轮次（含复现测试）

**涉及文件**

- `src/chat/context/replay.rs`
- `src/chat/context/tests/legacy.rs`
- `src/chat/context/tests/tools.rs`
- `src/chat/context/tests/roundtrip.rs`

**关键实现点**

1. **先补复现测试**（在 `legacy.rs`、`tools.rs`、`roundtrip.rs`）：
   - 复现 `sess-18ee390da71899e0-50` 场景：Turn 2（`user` 为 `complete`，`assistant` 为 `failed` 且 `error_code = Some("timeout")`，含多个 `completed` 工具与正文），Turn 3 发 `"继续执行"` → 断言 Turn 2 的用户消息、正文、全部已完成工具对均保留在 `request.items` 中，且末尾携带 `<turn_failed reason="timeout">`。
   - 复现崩溃重启场景：`assistant.status = "interrupted"`，同时含 1 个 `completed` 工具和 1 个 `interrupted` 工具 → 断言 `completed` 工具对保留、`interrupted` 工具绝不进入 `items`，且末尾携带 `<turn_aborted>`。
   - 零产出失败/中断轮（`parts` 为空、`tools` 为空）→ 断言保留 `user` + `<turn_failed>`/`<turn_aborted>`，且 `items` 中**不包含**空 `AssistantText("")`。
   - `streaming` 轮次 → 断言仍被严格排除，绝不重复进入请求。
   - `shrink_once` 与 token 预算裁剪 → 断言失败/中断轮作为一个完整 `ContextGroup` 原子淘汰，不遗留孤立 `<turn_failed>`/`<turn_aborted>`。
   - 补充四类 transport（OpenAI / Responses / Anthropic / Google）对「零产出失败轮后紧跟新用户输入」的编码冒烟断言，确认 `build_request` 全部返回 `Ok`。
2. **修改生产代码**（`src/chat/context/replay.rs`）：
   - `plan_turns` 条件改为 `if user.status != "complete" || !is_replayable_assistant_status(&assistant.status) { continue; }`。
   - `plan_turn` 中调用 `turn_status_marker(&assistant.status, assistant.error_code.as_deref())`：
     - 剥离空 `AssistantText("")`；
     - 向 `items` 追加 `ModelItem::UserText(marker.clone())`；
     - 向 `assistant_text` 追加 `marker`（同步维护 `turns` 视图）。
   - 更新 `src/chat/context/mod.rs` 顶部文档注释不变量说明。
3. **更新既有 3 处旧断言测试**（按新口径改写断言与注释）：
   - `src/chat/context/tests/legacy.rs:52`（原 `interrupted_and_failed_turns_are_excluded`）与 `:76`（原 `interrupted_assistant_turn_is_excluded_from_both_views`）
   - `src/chat/context/tests/tools.rs:596`（原 `tools_of_failed_turn_are_not_replayed`）
   - `src/chat/context/tests/roundtrip.rs:141`（原 `resume_view_keeps_interrupted_tool_visible_but_not_replayed`）

**验证**

```bash
cargo test chat::context
cargo test event::chat::tests::resume
```

**完成标准**：新增复现测试与全部 `chat::context`（含 `cache_stability`）及 `resume` 集成测试全绿。

**依赖**：T0.2。

---

### T1.2 对齐 TUI 子 Agent 与 Exec 子 Agent 的 `failed` 轮次回放

**涉及文件**

- `src/event/chat/subagent/context.rs`
- `src/chat/agent/exec/subagent/context.rs`
- `src/event/chat/tests/subagent_roles.rs`（或子 agent context 单元测试）
- `src/chat/agent/exec/tests/subagent_tests.rs`

**关键实现点**

1. `src/event/chat/subagent/context.rs`（`plan_child_historical_turns`，L853-886）：
   - 用 `crate::chat::context::is_replayable_assistant_status(&assistant.status)` 替代原先只认 `complete | interrupted | cancelled` 的判断；
   - 用 `crate::chat::context::turn_status_marker(&assistant.status, assistant.error_code.as_deref())` 替代硬编码 `SUBAGENT_TURN_ABORTED_MARKER`，统一覆盖 `interrupted`/`cancelled`/`failed`。
2. `src/chat/agent/exec/subagent/context.rs`（`ExecSubagentPool::child_context`，L86-115, L152-161）：
   - 同上替换，保持 `turns` 与 `items` 行为一致。
3. 补齐子 agent `failed` 轮次回放单测（断言 `user` + 已完成工具 + `<turn_failed reason="...">` 均进入下一轮 `send_input` 上下文；原有 `<turn_aborted>` 测试零回归）。

**验证**

```bash
cargo test event::chat::subagent
cargo test event::chat::tests::subagent_roles
cargo test chat::agent::exec::tests::subagent_tests
```

**完成标准**：TUI 与 Exec 子 agent 均正确回放 `failed` 与 `interrupted` 轮次；`src/event/chat/subagent/context.rs` 行数保持 < 1000。

**依赖**：T1.1。

---

## 阶段 2：`/compact` 与主会话回放口径对齐

### T2.1 拆出 `src/chat/compact/tests.rs` 并更新 `playable_messages` 与 `render_group`

**涉及文件**

- `src/chat/compact.rs`
- `src/chat/compact/tests.rs`（新增）

**关键实现点**

1. 将 `src/chat/compact.rs` 末尾 `#[cfg(test)] mod tests { ... }`（L636-990）完整迁出到 `src/chat/compact/tests.rs`，`src/chat/compact.rs` 末尾仅保留 `#[cfg(test)] mod tests;`。
2. 更新 `playable_messages`（`src/chat/compact.rs:115-160`）：
   - `assistant` 判定改为 `crate::chat::context::is_replayable_assistant_status(&message.status)`；
   - 保持排除 `streaming` 与旧版 `/report` 轮次。
3. 更新 `render_group` 与 `render_tool`（`src/chat/compact.rs:223-295`）：
   - 非 `complete` assistant 标题输出 `### Assistant (failed: <code>)` / `### Assistant (interrupted)`；
   - 工具循环中跳过 `status != "completed" && status != "failed"` 以及 `auto-cd:<cid>` 内部工具；
   - `render_tool` 优先使用 `tool.model_output`（空或 `None` 时回退 `tool.result_json` 经 `strip_ui_diff_json` 剥离 diff）；
   - 非 `complete` assistant 末尾追加 `[note: assistant turn ended with status \`...\` before completion]\n`。
4. 更新并补充 `src/chat/compact/tests.rs`：
   - 更新原 `incomplete_turns_are_not_part_of_the_transcript` 为「`failed` / `interrupted` 轮次纳入转写并带状态标注，未终态工具跳过；`streaming` 轮次仍排除」；
   - 新增测试：`failed` 轮带 1 个 `completed` 工具 + 1 个 `interrupted` 工具 → 转写含 `### Assistant (failed: timeout)`、含 `completed` 工具、不含 `interrupted` 工具、含尾注。

**验证**

```bash
cargo test chat::compact
cargo test event::chat::tests::compact
cargo test app::update::chat::tests::compact
```

**完成标准**：`src/chat/compact.rs` 行数 < 700 行；全部 compact 单元测试与事件层测试全绿。

**依赖**：T0.2。

---

## 阶段 3：根因 2 — `/btw` 动态预算、Compact 检查点与两级结构化裁剪

### T3.1 新增 `src/chat/btw/reference.rs`（动态预算 + 两级结构化降级引擎）

**涉及文件**

- `src/chat/btw/reference.rs`（新增）

**关键实现点**

1. 常量与动态预算函数 `compute_reference_budget_chars(context_limit: Option<u64>, fixed_prompt_chars: usize) -> usize`：
   - `MIN_REFERENCE_CHARS = 48 * 1024`
   - `DEFAULT_REFERENCE_CHARS = 128 * 1024`
   - `MAX_REFERENCE_CHARS = 512 * 1024`
   - `FLOOR_REFERENCE_CHARS = 4 * 1024`
   - `OUTPUT_AND_TOOL_RESERVE_TOKENS = 16 * 1024`（对小模型按 `limit / 4` 封顶）
   - `60%` 可用 token × `4 chars/token`，钳制至 `[FLOOR_REFERENCE_CHARS, MAX_REFERENCE_CHARS]`（大窗口下至少 `MIN_REFERENCE_CHARS`）。
2. 结构化消息与工具渲染（`build_entries`）：
   - 过滤 `message.status == "streaming" || message.kind != "chat"`；
   - 标记 `is_anchor = message.external_id == qa_anchor_id` 与 `is_anchor_turn = message.turn_index == anchor_turn_index`；
   - 对非 `complete` assistant 附加 `[status: failed (<code>)]` / `[status: interrupted]` 行；
   - 工具跳过 `auto-cd:<cid>` 与非 `completed`/`failed` 工具；
   - 工具结果优先 `tool.model_output`，回退 `error_text` / `strip_ui_diff_json(result_json)`；
   - 每工具保存 `compact_line`（`[tool <name> <status>]\n`）与 `full_block`（含截断至 `MAX_TOOL_RESULT_CHARS = 2048` 的结果正文）。
3. 两级降级算法（`build_reference`）：
   - **Pass 0**：若总字符 `<= budget`，全量无损输出；
   - **Pass 1（Level 1 — 保正文、压旧工具）**：依次折叠非锚点主轮次工具 → 锚点主轮次工具 → BTW 历史工具，直到 `<= budget`；
   - **Pass 2（Level 2 — 整条消息边界裁剪）**：仍超预算时，先按序移除最老非锚点主消息（计 `omitted_main`），再移除最老 BTW 历史消息（计 `omitted_btw`），**永不移除 `is_anchor == true` 的消息**；
   - **XML 组装**：确保 `<btw-context ...>`、`<main-reference>`、`<agent-reference>`、`<btw-history>` 全部完整闭合；有省略时在对应段首插入 `<btw-context-truncated omitted-messages="N"/>`；有生效 compact 检查点时在对应段首插入 `<compact-summary model="...">...</compact-summary>`。

**验证**

```bash
cargo test chat::btw
```

**完成标准**：`src/chat/btw/reference.rs` 行数 ≤ 500 行（单元测试独立拆分至 `src/chat/btw/reference/tests.rs`），无 `unwrap`/`expect`，所有 XML 属性均转义且中和字面量外层闭合标签。

**依赖**：T0.2。

---

### T3.2 改造 `src/chat/btw.rs` 接入 Compact 检查点与 `reference::build_reference` 并补全复现测试

**涉及文件**

- `src/chat/btw.rs`
- `src/chat/btw/tests.rs`

**关键实现点**

1. 在 `src/chat/btw.rs::assemble_btw_context` 中：
   - 计算当前 QA 区间最大 sequence：`max_main_seq = main_messages.last().map(|m| m.sequence).unwrap_or(i64::MIN)`；
   - 查询父会话 `database.active_checkpoint(workspace, parent_session_id)`，**严格过滤 `cp.end_sequence <= max_main_seq`**（防止后续主 QA 的 compact 摘要泄漏进早期 QA 的 `/btw`）；
   - 查询 BTW 子会话 `database.active_checkpoint(workspace, child_session_id)`，严格过滤 `cp.end_sequence < current_btw_seq`；
   - 先构造 `environment`、`system_prompt`、`refs_block`，汇总固定开销 `fixed_prompt_chars = system_prompt.chars().count() + environment.chars().count() + input.question.chars().count() + refs_block_chars`；
   - 调用 `reference::build_reference(ReferenceInput { ... })` 替代旧的 `render_messages` + `trim_reference`。
2. 删除 `src/chat/btw.rs` 中已废弃的 `MAX_REFERENCE_CHARS`、`render_messages`、`trim_reference` 等旧函数，使 `src/chat/btw.rs` 保持精简（约 ~210 行）。
3. 在 `src/chat/btw/tests.rs` 新增完整测试矩阵：
   - **复现 `sess-18ee390da71899e0-50` 场景（多轮问答 + 64 个大工具结果，总计 > 200K 字符）**：
     - `context_limit = Some(1_048_576)`：全部 4 轮用户问题（含第 1 轮与 `继续执行`）与工具结果完整保留，无 `<btw-context-truncated`。
     - `context_limit = Some(32_768)`：Level 1 触发，旧轮工具折叠为 `[tool read completed]`，**全部 4 轮用户问题与助手回复 100% 保留**，无消息丢弃，XML 开闭标签完整。
     - `context_limit = Some(4_096)` + 多轮超长对话正文：Level 2 触发，段内含 `<btw-context-truncated omitted-messages="..."/>`，`<btw-context>` 与 `<main-reference>` 均完整闭合，当前 QA 锚点保留。
   - **父会话 Compact 检查点接入与防泄漏测试**：
     - 检查点覆盖 QA1（`end_sequence` 落在 QA1 结束），在 QA2 上 `/btw` → 包含 `<compact-summary>` 且不重复出现 QA1 原文、保留 QA2 原文；
     - 检查点覆盖到 QA2（`end_sequence` 晚于 QA1），回到 QA1 上 `/btw` → **不使用该检查点**，不包含 QA2 内容！
   - **BTW 子会话 Compact 检查点测试**：BTW 线程执行 `/compact` 后再提问 → `<btw-history>` 包含 `<compact-summary>` 且只含检查点之后的 BTW 历史。
   - **工具优先读取 `model_output` 测试**：确认有 `model_output` 时不倾倒含 `diff` 的原始 `result_json`。

**验证**

```bash
cargo test chat::btw
cargo test event::chat::tests::btw
```

**完成标准**：原有 4 个 + 新增全部 BTW 单测及事件层 BTW 集成测试全绿。

**依赖**：T3.1。

---

## 阶段 4：全量校验与合规检查

### T4.1 行数审查、格式化、Clippy 与全量回归测试

**涉及文件**：本次全部新增与修改文件

**关键检查点**

1. 核查所有改动生产文件行数均 ≤ 1000（核心文件 ~210–655 行）：
   ```bash
   wc -l src/chat/agent/prompts.rs src/chat/context/mod.rs src/chat/context/replay.rs src/event/chat/subagent/context.rs src/chat/agent/exec/subagent/context.rs src/chat/compact.rs src/chat/compact/tests.rs src/chat/btw.rs src/chat/btw/reference.rs src/chat/btw/tests.rs
   ```
2. 执行完整门禁验证：
   ```bash
   cargo fmt --check
   cargo clippy --all-targets -- -D warnings
   cargo test
   ```
3. 核查 `git status` / `git diff --stat` 确认无无关文件污染、无 `unwrap()`/`expect()` 泄漏进生产代码、无中文泄漏进模型可见文本或 UI。

**完成标准**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test` 全部零警告、零失败。

**依赖**：T1.2、T2.1、T3.2。
