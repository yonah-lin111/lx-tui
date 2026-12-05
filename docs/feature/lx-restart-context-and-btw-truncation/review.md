# 代码与文档评审报告：`lx-restart-context-and-btw-truncation`

> 评审范围：`3b8f7ca2..HEAD`（分支 `fix/lx-restart-context-and-btw-truncation`，工作区 `.worktrees/lx-restart-context-and-btw-truncation`）
> 评审方式：3 路并行 `explore` 只读子代理（主会话/子 Agent 重放链路、`/compact` 与 `/btw` 链路、文档/测试/工程规范合规性）
> 评审日期：2026-12-05
> 整改状态：**全部 P1（4/4）与 P2（5/5）项已完成修复并通过精确测试、`cargo clippy --all-targets -- -D warnings` 与 `cargo fmt --check`。**

---

## 总体结论

- **P0（阻断级）**：0 项（四类协议编码、`shrink_once` 原子收缩、DB 迁移/状态约束、生产代码零 `unwrap`/`expect`、英文提示词约束均验证通过）。
- **P1（高优先级）**：4 项（`/btw` `context_limit == Some(0)` 预算跌落、`/btw` Level 2 裁剪误删锚点 QA 助手回复、`src/chat/btw/reference.rs` 内联测试违例、V4 验证口径与真实子 Agent 入口不一致）。
- **P2（中优先级）**：5 项（空白-only 助手文本未剥离、`format_turn_failed_marker` 控制字符与长度上限、`/btw` XML 闭合标签逃逸、文档与注释漂移、关键降级/子 Agent 含工具失败轮测试缺口与弱断言）。
- **P3（低优先级 / 观察项）**：3 项（旧版 `ChatRequest.turns` 标记归属、`/recap` 口径说明、`src/event/chat/subagent/context.rs` 974 行关注项）。

---

## P0（阻断级）

无。

---

## P1（高优先级）

### P1-1：`compute_reference_budget_chars` 未过滤 `Some(0)`，缺失 `context` 上限的模型预算跌落至 4 KiB 下限

- **关键点**：`src/chat/btw/reference.rs:122-142`（对比 `src/chat/agent_loop/context.rs:133` 与 `src/config/ai/catalog_refresh.rs:174-185`）。
- **错误原因**：当模型配置或目录刷新仅给出 `output` 而缺少 `context` 时，`catalog_refresh::parse_limit` 会写入 `ModelLimit { context: 0, output }`，`FrozenModel::resolve` 传入 `assemble_btw_context` 的 `context_limit` 为 `Some(0)`。主会话 `ModelContext::with_context_limit` 已使用 `limit.filter(|v| *v > 0)` 将 `0` 视作未知，但 `compute_reference_budget_chars` 仅匹配 `let Some(limit) = context_limit`，导致 `Some(0)` 被算作 `0` 字符并钳位到 `FLOOR_REFERENCE_CHARS`（4 KiB），而非兜底预算 `DEFAULT_REFERENCE_CHARS`（128 KiB），触发剧烈误裁剪。
- **修复方案**：改为 `let Some(limit) = context_limit.filter(|value| *value > 0) else { return DEFAULT_REFERENCE_CHARS; };`，并补充 `Some(0)` 单元测试。

### P1-2：`/btw` Level 2 裁剪仅保护锚点 `user` 消息，会先于 `btw_history` 丢弃锚点 QA 的 `assistant` 回复并错置截断标记

- **关键点**：`src/chat/btw/reference.rs:67-71, 235-274, 388-394`。
- **错误原因**：`qa_anchor_id` 恒为该 QA 的 `role = "user"` 消息，`build_entries` 仅将该条消息标为 `is_anchor = true`，而同一 QA 的 `assistant` 回复（及同轮后续消息）`is_anchor = false`（仅 `is_anchor_turn = true`）。Level 2 裁剪循环直接对 `main_entries` 删除 `!entry.is_anchor` 后才裁剪 `btw_entries`，导致预算紧张时**先丢弃当前锚点 QA 的助手回复、再保留旧 `<btw-history>`**；且删除位于 `u_anchor` 之后的 `a_anchor` 后却把 `<btw-context-truncated omitted-messages="N"/>` 放在 `<main-reference>` 顶部（`u_anchor` 之前），误导模型认为只省略了更早历史。
- **修复方案**：将 Level 2 拆为三阶段顺序裁剪：
  1. 先删 `main_entries` 中非锚点轮次（`!entry.is_anchor && !entry.is_anchor_turn`）的最老消息（严格早于锚点轮，顶部截断标注位置完全准确）；
  2. 若仍超预算，再删 `btw_entries` 中最老消息；
  3. 仅当非锚点主历史与全部 `btw_entries` 均清空后仍超预算时，才允许回退裁剪锚点轮内非 `is_anchor` 消息。
  补充对应单元测试验证“优先裁非锚点主历史 → 再裁 `<btw-history>` → 保留锚点 QA 的 `user` 与 `assistant`”。

### P1-3：`src/chat/btw/reference.rs` 内联 217 行单元测试，违反“生产实现与测试分离”规范

- **关键点**：`src/chat/btw/reference.rs:431-647`（依据 `docs/standards/code-writing-standards.md:76`）。
- **错误原因**：本次新增的生产子模块 `src/chat/btw/reference.rs` 将 217 行 `#[cfg(test)] mod tests { ... }` 直接内联在生产文件末尾，未按规范拆到 `src/chat/btw/reference/tests.rs`，使 `reference.rs` 膨胀至 647 行。
- **修复方案**：将测试迁出至 `src/chat/btw/reference/tests.rs`，`src/chat/btw/reference.rs` 仅保留 `#[cfg(test)] mod tests;`（生产代码降至 ~440 行）。

### P1-4：集成测试 V4 未调用真实子 Agent 上下文装配路径，与 `verification.md` 描述不一致

- **关键点**：`tests/restart_context_btw_verify.rs:743-855`、`docs/feature/lx-restart-context-and-btw-truncation/verification.md:20, 98-108`。
- **错误原因**：`assemble_child_context`（TUI）与 `ExecSubagentPool::child_context`（Exec）为 `pub(crate)` 内部函数，外部集成测试 `tests/restart_context_btw_verify.rs` 无法直接调用，于是 V4 实际调用了主会话 `chat::context::assemble`，仅验证了 DB 子会话持久化与 `format_turn_failed_marker` 转义，并未覆盖两条真实子 Agent 上下文回放路径（同时 `subagent_roles.rs` 和 `subagent_tests.rs` 仅测了零产出 `failed` 子轮，未测带工具 + 部分正文的 `failed` 子轮）。
- **修复方案**：
  1. 在 crate 内为 TUI 子 Agent（新增独立测试模块 `src/event/chat/tests/subagent_failed_replay.rs`，避免推高已达 1482 行的 `subagent_roles.rs`）与 Exec 子 Agent（`src/chat/agent/exec/tests/subagent_tests.rs`）补齐“含已完成工具 + 未终态工具 + 部分正文 + 特殊字符 `error_code` 的 `failed` 轮次”真实上下文装配测试；
  2. 同步修正 `verification.md` 中 V4 的覆盖范围表述，明确区分 DB 往返验证与 crate 内两条子 Agent 装配路径测试。

---

## P2（中优先级）

### P2-1：空白-only 助手文本未在 `failed` / `interrupted` 重放前剥离，存在 Anthropic HTTP 400 风险

- **关键点**：
  - `src/chat/context/replay.rs:120`
  - `src/event/chat/subagent/context.rs:882`
  - `src/chat/agent/exec/subagent/context.rs:160`
- **错误原因**：三处剥离零产出助手占位项的条件均为 `text.is_empty()`。若助手在失败/中断前仅流式输出了空白字符（如 `"\n"` 或 `"  "`），该 `ModelItem::AssistantText("\n")` 会被保留在 `UserText(<turn_failed>/<turn_aborted>)` 之前；Anthropic Messages API 会对仅含空白的 assistant text block 返回 HTTP 400。
- **修复方案**：三处统一改为 `text.trim().is_empty()`，并在 `src/chat/context/tests/legacy.rs` 补充空白-only 失败轮次测试（含 Anthropic 协议编码断言）。

### P2-2：`format_turn_failed_marker` 缺少 `error_code` 长度上限，且纯控制字符错误码会生成空白 `reason="   "`

- **关键点**：`src/chat/agent/prompts.rs:16-48`。
- **错误原因**：
  1. `error_code.trim()` 在 `escape_xml_attr` 之前执行，而 `escape_xml_attr` 将控制字符（如 `"\x00\x07\x1b"`）替换为空格 `' '`，导致纯控制字符错误码产出 `<turn_failed reason="   ">`，而非无 `reason` 的 `<turn_failed>`；
  2. `error_code` 无长度上限，上游未截断的长错误字符串（如 `reqwest` 错误）经 XML 转义（最高 6 倍膨胀）后会重复膨胀后续每一轮重放请求。
- **修复方案**：先做控制字符归一与空白折叠/裁剪，再按字符上限（如 `MAX_TURN_FAILED_REASON_CHARS = 200`，超限截断并加 `...`）裁剪后进行 XML 属性转义；裁剪后为空则省略 `reason` 属性。在 `src/chat/agent/tests/prompts.rs` 补充纯控制字符与超长 `error_code` 单测。

### P2-3：`/btw` 引用块正文与 `error_code` 未防护字面量 XML 闭合标签，存在包装标签逃逸风险

- **关键点**：`src/chat/btw/reference.rs:295-301, 321-385`。
- **错误原因**：`<main-reference>`、`<compact-summary>`、`<btw-history>` 内直接拼接 `summary_text`、消息正文、工具输出与 `[status: failed ({code})]`。当主对话或工具输出（例如 `read` 了 `src/chat/btw/reference.rs` 自身）包含字面量 `</main-reference>`、`</compact-summary>`、`</btw-history>` 或 `</btw-context>` 时，会提前闭合外层 XML 只读边界；且 `error_code` 含换行/控制字符时会破坏 `[status: failed (...)]` 单行结构。
- **修复方案**：在 `src/chat/btw/reference.rs` 新增轻量包装标签中和函数（仅转义 `</btw-context>`、`</main-reference>`、`</compact-summary>`、`</btw-history>`、`</agent-reference>`，不破坏普通代码/Markdown 中的 `<T>` 泛型），并对 `[status: failed ({code})]` 中的 `error_code` 归一控制字符并限长。补充单元测试。

### P2-4：生产注释与 `design.md` / `task.md` 文档漂移

- **关键点**：
  - `src/chat/compact.rs:82-85`：注释仍写 `只纳入可回放的完整轮次（user 与 assistant 均 complete）`，与下方 `playable_messages` 实现矛盾；
  - `src/chat/agent/exec/subagent/context.rs:1-2, 19`：文件头注释仅提及 `<turn_aborted>`，遗漏 `failed` / `<turn_failed>`；
  - `docs/feature/lx-restart-context-and-btw-truncation/design.md`：状态仍为 `待用户审核确认`；`escape_xml_attr` 伪代码仍写 Unicode 替换而非实际 XML 实体；`<turn_failed .../>` 自闭合写法与实际成对标签不符；`RenderedEntry` / `build_reference` 细节与实际实现及 §6 文件清单/行数统计不同步；
  - `docs/feature/lx-restart-context-and-btw-truncation/task.md`：状态仍为 `待用户审核确认`，T0.1–T4.1 完成复选框未勾选，测试文件路径与行数说明过时。
- **修复方案**：逐项同步注释与 `design.md`、`task.md`、`verification.md`，确保文档与代码 100% 一致。

### P2-5：降级边界测试缺口、断言偏弱及集成测试文件略超 1000 行建议值

- **关键点**：
  - `src/chat/btw/reference/tests.rs`（原内联测试）：缺少“`is_anchor_turn` 工具优先保留（非锚点轮已折叠而锚点轮工具仍完整）”与“`<btw-history>` Level 1 折叠 / Level 2 裁剪及 `<btw-context-truncated>` 输出”测试；
  - `tests/restart_context_btw_verify.rs`（1051 行，略超 1000 行建议上限）：V1 未校验部分正文/工具输出内容与含工具失败轮的 `shrink_once`，V3 未校验最老 QA1 已被丢弃，V10 未断言 `2` 个用户问题。
- **修复方案**：在 `src/chat/btw/reference/tests.rs` 补齐两类降级边界测试；精简并强化 `tests/restart_context_btw_verify.rs` 断言使其 ≤ 1000 行。

---

## P3（低优先级 / 观察项）

### P3-1：旧版 `ChatRequest.turns` 视图将 `<turn_failed>` / `<turn_aborted>` 归入 `role: "assistant"`

- **关键点**：`src/chat/context/replay.rs:122-126`、`src/event/chat/subagent/context.rs:884-887`、`src/chat/agent/exec/subagent/context.rs:109-120`。
- **原因与评估**：四类现役协议编码器仅在 `items.is_empty()` 时才回退读 `turns`，而 `assemble` 与 `child_context` 恒有非空 `items`，生产路径不会触发该分支；保持 `turns` 兼容性不变或延后随旧版 `turns` 字段一并清理。

### P3-2：`/recap` 过滤 `status == "complete"` 为预期设计边界（不纳入本分支修改）

- **关键点**：`src/app/update/chat/recap.rs:226, 292, 339, 410`。
- **原因与评估**：`/recap` 自动触发阈值与卡片挂载点设计上仅面向已完成问答轮次（失败轮不应触发离屏回顾卡片），不属于本 feature 的上下文截断缺陷，维持现状。

### P3-3：`src/event/chat/subagent/context.rs` 行数接近 1000 行上限

- **关键点**：当前 `974` 行（低于 1000 行硬上限，合规）。
- **建议**：本次仅修改 1 行判断，不增加行数；后续若继续扩展子 Agent 上下文构建，应按职责拆分 `history.rs`。
