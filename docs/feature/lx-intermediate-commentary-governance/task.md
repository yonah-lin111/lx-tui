# `lx` 中间正文独白治理与 `ToolSummary` 智能分层任务清单

> - **对应设计文档**：`docs/feature/lx-intermediate-commentary-governance/design.md`
> - **状态**：已完成并合并到 `dev`（T1–T5 及 review 修复已全部提交）
> - **数据库迁移**：无

---

## 执行阶段总览

```text
Phase 1 (并行)
  ├─ Track A [T1]: Prompt 层治理（src/chat/prompt.rs + prompt/tests.rs）
  └─ Track B [T2]: UI 状态层 U2 智能吸收（src/app/state/lx/chat/queries.rs + 单测）
        │
        ▼
Phase 2 [T3]: UI 渲染层展开态压暗（src/ui/main_content/lx/history/{render.rs,paint.rs} + 单测）
        │
        ▼
Phase 3 [T4]: 规范文档同步（docs/standards/*.md）
        │
        ▼
Phase 4 [T5]: 精确回归校验（cargo fmt / clippy / targeted cargo test）
```

---

## 任务明细

### T1：Prompt 层阶段/发现驱动改造与版本递增

- **涉及文件**：
  - `src/chat/prompt.rs`
  - `src/chat/prompt/tests.rs`
- **实施步骤**：
  1. 更新 `PROMPT_VERSION` 从 `"lx-28"` 至 `"lx-29"`。
  2. 修改 `LX_SYSTEM_PROMPT` 首行，移除泛化的 `"and keep the user informed"`，改为 `"Be concise, precise, and direct."`。
  3. 重写 `## Responsiveness` 节：
     - 多步任务首轮工具调用前最多 1 句简短方向说明，简单/单步查询跳过；
     - 显式禁止播报常规 `read` / `search` / code-graph / `edit` / 验证命令，明确过程推理留在 thinking 通道；
     - 仅在开启新主要阶段、汇报具体发现、提示权衡/阻塞或改变计划时发 1 句更新；严禁发完 preamble 不调工具直接结束。
  4. 更新 `## Presenting your work and final message` 节，补充最终回答必须自包含（`Make the final message self-contained`）的约束，并精简 `Plan-first workflow` 冗余措辞以守住 `12 KiB` 预算（最终 `12,152 bytes`）。
  5. 更新 `src/chat/prompt/tests.rs`：
     - 将 `PROMPT_VERSION` 断言同步为 `"lx-29"`；
     - 新增断言锁定 `Do not narrate routine reads`、`keep reasoning in the thinking channel`、`Make the final message self-contained` 等关键门控文案存在；
     - 确认 12 KiB / 16 KiB 体积上限与 `SystemPromptParts::split` ≤ 2000 UTF-16 分片测试全部通过。
- **验收标准**：
  - `rtk cargo test chat::prompt::tests` 全绿。

---

### T2：UI 状态层 `ToolSummary` U2 智能吸收实现

- **涉及文件**：
  - `src/app/state/lx/chat/queries.rs`
  - `src/app/state/lx/chat/tests/`（现有 `ToolSummary` 测试文件或新增外部子模块）
- **实施步骤**：
  1. 先编写复现单测：
     - `[lead_text, read, short_text, search]`：首句 `lead_text` 独立保留，`[read, short_text, search]` 合并为一个 `SummaryGroupSpan`（`start=1, end=4, anchor_step=1`）；
     - `[read, short_text, ask]` 不吸收 `short_text`（`end=1`）；
     - `[read, short_text, reasoning, edit]` 不吸收 `short_text` 与 `reasoning`（`end=1`）；
     - `[read, multi_line_or_bulleted_finding, search]` 与缩进代码块/表格/无空格引用/水平线/字符框图在关键发现处截断为两个独立 `ToolSummary`，结构化内容独立保留；
     - `[read, short_final_answer]`（消息末尾）与 `[streaming_short_text]`（流式末尾）不被吸收；
     - `toggle_summary_group` 展开→收起往返能正确清理跨短独白的 `stale_slots` 与 `thinking_toggled`。
  2. 在 `src/app/state/lx/chat/queries.rs` 实现 `is_absorbable_commentary_step`、`is_short_plain_commentary`、`is_horizontal_rule`、`starts_with_ordered_list_marker`。
  3. 改造 `scan_summary_group_in`：
     - 前导探测保持不吸收前导短正文（保留首句方向说明）；
     - 后向扩展引入 `has_pending_commentary` 机制，仅在后续命中可折叠工具时才推进 `last_absorbed_end`。
  4. 对称更新 `toggle_summary_group` 的后向扩展逻辑，与 `scan_summary_group_in` 保持完全一致。
- **验收标准**：
  - `rtk cargo test app::state::lx::chat` 全绿。

---

### T3：UI 渲染层展开 `ToolSummary` 短独白压暗渲染

- **涉及文件**：
  - `src/ui/main_content/lx/history/render.rs`
  - `src/ui/main_content/lx/history/paint.rs`
  - `src/ui/main_content/lx/history/tests/`（外部测试文件）
- **实施步骤**：
  1. 在 `src/ui/main_content/lx/history/render.rs` 新增 `is_in_expanded_summary(ranges, row)`（基于 `partition_point` 的 O(log N) 区间判定）。
  2. 将 `muted_body: bool` 从 `render_source_inner` 透传至 `BlockPaint::draw` → `draw_markdown`（不改动 `BlockKey`、`PaneCache` 与 `part_block_signature`）。
  3. 在 `draw_markdown` 中：当 `muted_body == true` 时，`StepKind::Body` 圆点使用 `style::muted()`，正文所有 span 使用 `span_style.patch(style::muted())`；当 `muted_body == false` 时保持原有 `#dce2ec` 不变。
  4. 核对 `tool_summary.rs` 的 `collect_stats` 与 `cache/signature.rs`，确认组内吸收的 `PartKind::Text` 不污染摘要头计数且不触发多余重绘。
  5. 新增渲染单测：
     - 折叠态：`[short_text, read, short_text, search]` 仅渲染 1 条 `» ...` 摘要行；
     - 展开态：组内 `short_text` 单元格前景色为 `style::muted().fg`，背景色为 `chat_summary_expanded_bg()`；
     - 独立关键发现（如多行带列表文本）与最终正文保持标准正文前景色且无展开底色。
- **验收标准**：
  - `rtk cargo test ui::main_content::lx::history` 全绿。

---

### T4：同步项目规范文档

- **涉及文件**：
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`
  - `docs/standards/lx-message-block-display.md`
- **实施步骤**：
  1. `code-writing-standards.md`：在 `模型提示词` 节补充中间正文“阶段/发现驱动”与“最终回答自包含”原则。
  2. `tui-design-requirements.md` 与 `lx-message-block-display.md`：在 `ToolSummary` 可吸收步骤规则中补充“夹在可折叠工具前/间的短非结构化过程独白（≤2 行、≤220 字符、无结构化 Markdown），展开态按 `style::muted()` 压暗”。
- **验收标准**：
  - 规范文档与实际实现 100% 一致，无过时表述冲突。

---

### T5：精确校验与交付前检查

- **执行命令**（优先 `rtk` 封装）：
  1. `rtk cargo fmt --check`
  2. `rtk cargo clippy --all-targets -- -D warnings`
  3. `rtk cargo test chat::prompt::tests`
  4. `rtk cargo test app::state::lx::chat`
  5. `rtk cargo test ui::main_content::lx::history`
- **人工验收项（用户 `cargo run` 确认）**：
  - 查看 `sess-18f3d17fd6c76f30-0` 历史会话：大折叠恢复聚合、关键发现保留、展开短独白压暗；
  - 新开 `gemini-4-neon` 会话跑多步任务：中间独白明显收敛为阶段/发现级更新。
