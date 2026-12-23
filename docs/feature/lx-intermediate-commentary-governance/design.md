# `lx` 中间正文独白治理与 `ToolSummary` 智能分层设计

> - **状态**：已实施（T1–T4 已在 `.worktrees/lx-intermediate-commentary-governance` 完成提交）
> - **日期**：2026-12-23
> - **目标模块**：`src/chat/prompt.rs`、`src/app/state/lx/chat/queries.rs`、`src/ui/main_content/lx/history/{render.rs,paint.rs,tool_summary.rs}`
> - **相关规范**：
>   - `docs/standards/code-writing-standards.md`
>   - `docs/standards/tui-design-requirements.md`
>   - `docs/standards/lx-message-block-display.md`
> - **参考实现**：OpenAI Codex CLI（GPT-5.2+ / `phase=commentary`）、OpenCode（`gpt.txt` / `gpt-6.2.txt`）、Claude Code（Opus 5 / `Concise` Output Style）
> - **数据库变更**：无（不新增列或表；全部 UI 分层判定基于现有 `ChatMessageView.steps` 与 `PartKind::Text` 在视图/快照层实时计算）

---

## 1. 背景、量化诊断与本次改动范围

### 1.1 真实会话量化诊断（`sess-18f3d17fd6c76f30-0`）

对 `~/.lx-t-dev/db/lx.db` 中 `sess-18f3d17fd6c76f30-0`（标题 `v4-lx长任务`，模型 `google/gemini-4-neon(high)`）的全量消息与工具时间线进行统计，结果如下：

| 指标 | `sess-18f3d17fd6c76f30-0` (`v4-lx长任务`) | 对照：`sess-18f3bd7298a18338-0` (`v3-lx长任务`) | 对照：10 个 `explorer` 子代理会话 |
| :--- | :---: | :---: | :---: |
| 工具调用总数 | 54 | 39 | 15–34 / 会话 |
| 中间正文段数（`pos < last_tool_pos`） | **54** | **33** | **0** |
| 每工具调用对应的中间正文段数 | **1.00 段/工具** | **0.85 段/工具** | **0.00 段/工具** |
| 中间正文字符数 | **6,537 chars** | **16,154 chars** | 0 chars |
| 最终回答正文字符数（`pos > last_tool_pos`） | 89 chars（1 段） | 226 chars | 101–9,371 chars |
| 中间正文占全部可见正文比例 | **98.7%** | **98.6%** | 0.0% |
| Reasoning 思考块数量 / 字符数 | 27 段 / 21,499 chars | — | — |

在 `seq=6`（40 次工具调用、40 段中间正文）的时间线中，可见模型几乎在**每一次** `read` / `search` / `mcp__codegraph__codegraph_explore` 之前都输出一段 1 行机械播报：

```text
pos=0  reasoning (639ch)
pos=1  text (235ch, 3L)  -> 调研汇总后的核查清单（高价值里程碑）
pos=2  tool:search
pos=3  text (138ch, 1L)  -> "在 opencode-v2/packages/cli-rs 中发现了 selected_text() 入口，立即搜索..."
pos=4  tool:search
pos=5  text (130ch, 1L)  -> "继续精确定位 opencode-v2/packages/cli-rs 中的 selected_text 实现..."
pos=6  tool:search
pos=7  reasoning (353ch)
pos=8  text (169ch, 1L)  -> "进一步查看 opencode-v2 Rust TUI 的 features/selection.rs..."
pos=9  tool:read
...
pos=45 text (26ch, 1L)   -> "快速搜索 restore_plan 的校验条件。"
pos=48 text (557ch, 7L)  -> "已完成当前代码库...调研，并核实了关键现状：\n- **大折叠现状**：..."（关键发现）
```

### 1.2 双层根因定位

1. **Prompt 层诱因（`src/chat/prompt.rs:53, 69-71`）**：
   - 第 53 行：`Be concise, precise, helpful, and keep the user informed.`
   - 第 69–71 行（`## Responsiveness`）：`Send a brief 1-2 sentence preamble before related tool calls (skip trivial reads); never end after a preamble without issuing calls.`
   - 缺失三项关键门控：① 未禁止播报常规读/搜/改/查图动作；② 未限定仅在阶段切换、实质发现、权衡或阻塞时发中间更新；③ 未明确内部推理留在 reasoning 通道且最终回答必须自包含。对照组中不含 preamble 指令的 `EXPLORER_PROMPT` 在 10 个真实会话中全部为 `0.00` 段中间正文，直接印证该指令是主要诱因。
2. **UI 层放大器（`src/app/state/lx/chat/queries.rs:220` + `src/ui/main_content/lx/history/paint.rs:916-1009`）**：
   - `LxChat::scan_summary_group_in` 在扫描 `ToolSummary` 大折叠时，仅透传空白 `PartKind::Text`；**任意非空 `PartKind::Text` 都会直接 `break` 截断大折叠**。结果 54 段 1 行独白把 54 次工具调用切碎成 54 个无法合并折叠的孤岛。
   - 渲染层 `draw_markdown` 不区分中间正文与最终回答，所有过程独白与最终结论共享同等高亮的 `#dce2ec`（Crisp Slate）与 `●` 标记，严重稀释信噪比。

### 1.3 本次改动范围

- **纳入范围**：
  1. `src/chat/prompt.rs`：重写 `## Responsiveness`（事件驱动阶段播报 + 禁播常规工具 + 思考通道归位）与补充 `## Presenting your work and final message`（最终回答自包含），递增 `PROMPT_VERSION`（`lx-28` → `lx-29`）。
  2. `src/app/state/lx/chat/queries.rs`：新增纯判定函数 `is_absorbable_commentary_step`，扩展 `scan_summary_group_in` 与 `toggle_summary_group` 实现 U2 智能吸收（仅吸收夹在可折叠工具之前/之间的短非结构化独白，保护多行/结构化关键发现与非折叠工具前正文）。
  3. `src/ui/main_content/lx/history/{render.rs,paint.rs}`：被 `ToolSummary` 吸收并在展开态绘制的短独白正文，按 `style::muted()` 压暗渲染；独立展示的中间正文（关键发现）保持标准 `#dce2ec`。
  4. `docs/standards/` 相关规范条目同步更新。
- **明确不改**：
  - 不修改 SQLite 表结构（无迁移）。
  - 不修改子代理提示词（`src/chat/agent/prompts.rs`：`EXPLORER_PROMPT` / `EXECUTOR_PROMPT` / `MONITOR_PROMPT` 实测中间正文为 0，保持现状）。
  - 不修改 `ToolSummary` 折叠头文案结构与 3 行上限（仅确保统计扫描与展开态底色/压暗与新吸收步骤无缝兼容）。

---

## 2. 已确认的产品与工程边界（Grill Me 收口结论）

| 编号 | 决策项 | 已确认结论 | 关键取舍与不变量 |
| :--- | :--- | :--- | :--- |
| **D1** | 改造范围 | **Prompt + UI 双层联动** | Prompt 治本（省 token、降频）；UI 兜底历史会话（如 `sess-18f3d17fd6c76f30-0`）及模型偶发播报，零 DB 变更 |
| **D2** | UI 折叠分层策略 | **U2 智能分层**（短独白并入 `ToolSummary`，保留关键发现） | 仅吸收“夹在可折叠工具前/间、且为短非结构化文本”的独白；多行/结构化关键发现、流式末尾正文、及紧邻 `ask`/`edit`/`write`/`update_plan`/`subagent` 前的正文强制独立可见 |
| **D3** | Prompt 中间正文节奏 | **阶段/发现驱动**（对标 OpenCode + Codex） | 首轮多步任务前最多 1 句定调；严禁播报常规 `read`/`search`/`edit`/查图/常规命令；仅在进入新主要阶段、实质发现、权衡或阻塞时发 1 句含结论更新；推理留 thinking；最终回答自包含 |
| **D4** | 中间正文视觉样式 | **独立关键发现 `#dce2ec`，展开折叠内短独白 `style::muted()`** | 独立留在主时间线的均属高价值内容，保持高可读；展开 `ToolSummary` 内的短独白与组内 `Thought` 视觉统一，避免喧宾夺主 |

---

## 3. 外部标杆对比摘要（2026 最新）

| 维度 | OpenAI Codex CLI (`gpt-5.2+` / `gpt-5.6-sol`) | OpenCode (`gpt.txt` / `gpt-6.2.txt`) | Claude Code (Opus 5 / `Concise` Style) | `lx-tui`（本次设计后） |
| :--- | :--- | :--- | :--- | :--- |
| **Prompt 节奏规则** | 仅在新主要阶段或计划变更时发 1–2 句，须含具体结论；禁播常规工具 | 显式禁止 `Do not narrate routine reads, searches, or edits`；仅发现/权衡/阻塞时发 | 首轮工具前最多 1 句；途中仅重要发现或改方向时更新；`Concise` 可彻底关闭 | **阶段/发现驱动**：首步前最多 1 句，禁播常规读/搜/改/查图，仅新阶段/发现/权衡/阻塞发 1 句含结论更新 |
| **最终回答自包含** | 强约束：最终回答必须完全自包含 | 强约束：`The final answer must always be fully self-contained` | 结论先行（BLUF），不依赖过程叙述 | 写入 `## Presenting your work and final message`，明确最终回答自包含 |
| **UI 中间正文处理** | 协议 `phase=commentary`，终稿后自动折叠历史 commentary | TUI 保留可见，依赖 Prompt 降频 | `thinking` 吸收推理，工具紧凑聚合 | **U2 智能分层**：短独白并入 `ToolSummary`（展开时 `muted()`），关键发现与关键工具前说明保持 `#dce2ec` 独立可见 |
| **历史会话兼容** | 依赖新协议字段 `phase` | 无历史折叠补救 | 无历史折叠补救 | 无需协议/DB 新字段，直接基于现有步骤序列生效，立即可修复旧会话 |

---

## 4. 详细设计

### 4.1 Prompt 层治理（`src/chat/prompt.rs`）

#### 4.1.1 版本号与预算约束

- `PROMPT_VERSION`：`lx-28` → **`lx-29`**（`src/chat/prompt.rs:28`，同步更新 `src/chat/prompt/tests.rs:25`）。
- 遵循 `docs/standards/code-writing-standards.md`：
  - 全部模型可见提示词保持纯英文，不提及第三方品牌。
  - 总长度维持 ≤ 12 KiB（含环境快照 ≤ 16 KiB），分片后单条系统消息 ≤ 2000 UTF-16 code units（由既有单测锁定）。

#### 4.1.2 精确文案修改（`LX_SYSTEM_PROMPT`）

1. **首行（line 53）**：去掉容易诱发过度播报的 `"and keep the user informed"` 泛化表述：
   ```text
   Before: You are lx, a terminal coding agent in the user's workspace. Be concise, precise, helpful, and keep the user informed.
   After:  You are lx, a terminal coding agent in the user's workspace. Be concise, precise, and direct.
   ```

2. **`## Responsiveness`（lines 69–71）** — 核心改造点：
   ```markdown
   ## Responsiveness

   - Before the first tool call of a multi-step task, you may send at most one brief sentence stating your initial direction; skip it for simple or single-step lookups.
   - Do not narrate routine reads, searches, code-graph lookups, edits, or verification commands—tool cards already show those actions. Keep working-out-loud reasoning in the thinking channel, not in visible text.
   - Send a brief 1-sentence progress update during work only when it adds real information: starting a new major phase, reporting a concrete discovery, flagging a tradeoff or blocker, or changing plan. Never end after a preamble without issuing tool calls.
   ```

3. **`## Presenting your work and final message`（lines 93–95）** — 补充自包含约束：
   ```markdown
   ## Presenting your work and final message

   - Make your final message fully self-contained (the user should not need to read earlier progress updates to understand the outcome). Lead with the outcome, then key changes and why. Backtick paths, commands, and identifiers (`path:line`); never paste large files or raw tool payloads. End with a concise next step if natural.
   ```

> **净字节变化**：新增约 +380 bytes，远低于 12 KiB 预算上限，且全部位于稳定前缀段（不影响 `tail` 环境变量缓存稳定性）。

---

### 4.2 UI 状态层：`ToolSummary` 智能吸收规则（`src/app/state/lx/chat/queries.rs`）

#### 4.2.1 短独白判定函数：`is_absorbable_commentary_step`

在 `src/app/state/lx/chat/queries.rs` 中新增纯函数（与 `is_invisible_text_step` / `is_bridge_step` 同层，保持 `app/` 纯状态无渲染依赖）：

```rust
/// 判定单步是否属于可被 `ToolSummary` 吸收的“短过程独白”（U2 智能分层）。
///
/// 满足全部条件才返回 `true`（保守宁漏勿误，避免吞掉关键发现）：
/// 1. 为非空助手 `PartKind::Text`（空白文本走 `is_invisible_text_step` 透传）；
/// 2. 非当前正在流式输出的末尾步骤（避免打字机过程中途消失）；
/// 3. 非空行数 <= 2 且字符数 <= 220；
/// 4. 不含结构化 Markdown（标题、列表、代码块、表格、引用块、流程图干线）。
pub(crate) fn is_absorbable_commentary_step(
    message: &ChatMessageView,
    step_index: usize,
) -> bool {
    if message.role == "user" {
        return false;
    }
    if message.status == "streaming" && step_index + 1 == message.steps.len() {
        return false;
    }
    let Some(AssistantStepView::Part { part, .. }) = message.steps.get(step_index) else {
        return false;
    };
    if part.kind != PartKind::Text {
        return false;
    }
    is_short_plain_commentary(&part.content)
}

fn is_short_plain_commentary(content: &str) -> bool {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 220 {
        return false;
    }
    if trimmed.contains("```") || trimmed.contains("|---") || trimmed.contains("| ---") {
        return false;
    }
    let mut non_empty_lines = 0usize;
    for line in trimmed.lines() {
        let s = line.trim_start();
        if s.is_empty() {
            continue;
        }
        non_empty_lines += 1;
        if non_empty_lines > 2 {
            return false;
        }
        if s.starts_with('#')
            || s.starts_with("- ")
            || s.starts_with("* ")
            || s.starts_with("+ ")
            || s.starts_with("> ")
            || s.starts_with('│')
            || s.starts_with("├─")
            || s.starts_with("└─")
            || s.starts_with('▼')
            || starts_with_ordered_list_marker(s)
        {
            return false;
        }
    }
    non_empty_lines > 0
}

fn starts_with_ordered_list_marker(s: &str) -> bool {
    let digits = s.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && s.as_bytes().get(digits) == Some(&b'.')
        && s.as_bytes().get(digits + 1).is_some_and(|b| *b == b' ' || *b == b'\t')
}
```

#### 4.2.2 `scan_summary_group_in` 扫描规则更新（位置安全不变量）

核心不变量：**短独白只有在“后面紧跟（可跨过 `Reasoning` / 正常内联 `Hook` / 空白桥接 / 其它短独白）至少一个可折叠工具”时才会被吸收**；绝对不会吸收“最后一个可折叠工具之后的短正文”（例如 1 行最终回答，或 `ask` / `edit` / `write` / `update_plan` / `subagent` 之前的简短说明）。

1. **前导探测阶段（`first_tool_index`，原 `queries.rs:139-176`）**：
   - 将 `first_step` 允许的起始候选扩展为：
     `Reasoning` | `is_absorbable_inline_hook` | **`is_absorbable_commentary_step(message, start)`**。
   - `probe` 循环同步允许跨过 `is_absorbable_commentary_step(message, probe)`。
   - 仅当 `steps.get(probe)` 命中 `self.is_summary_collapsible_tool(message, call)` 时才成立，否则直接 `return None`（确保独立短正文或紧邻非折叠工具前的短正文**永不误吸**）。

2. **后向扩展阶段（原 `queries.rs:193-222`）**：
   - 追踪 `has_pending_commentary: bool = false`：
     - 遇到 `CollapsibleTool`：`last_absorbed_end = cursor + 1; has_pending_commentary = false; cursor += 1;`（正式提交此前挂起的短独白进入组内）。
     - 遇到 `is_absorbable_commentary_step(message, cursor)`：**只设置 `has_pending_commentary = true; cursor += 1;`（不推进 `last_absorbed_end`！）**。
     - 遇到 `Reasoning` 或 `is_absorbable_inline_hook`：
       - 若 `!has_pending_commentary`：与现有逻辑完全一致，立即推进 `last_absorbed_end = cursor + 1`（尾部思考仍被立即吸收防抖动）；
       - 若 `has_pending_commentary`：只推进 `cursor += 1`，等待后续命中 `CollapsibleTool` 后一起提交——这样 `[tool, short_text, reasoning, ask]` 绝不会把 `short_text` 连带吸进前一个折叠组！
     - 遇到 `is_bridge_step`：保持 `cursor += 1`。
     - 其它（非折叠工具、结构化/长正文、流式末尾正文、手动展开的 `Reasoning`）：`break`。

```text
Step 序列示例                                           扫描结果
──────────────────────────────────────────────────────────────────────────
[short_text, read, short_text, search]                 -> 整段合并为 1 个 ToolSummary
[read, short_text, ask]                                -> [read] 折叠；short_text 独立可见；ask 独立可见
[read, short_text, reasoning, edit]                    -> [read] 折叠；short_text / reasoning / edit 均独立可见
[read, multi_line_finding, search]                     -> [read] 折叠；multi_line_finding 独立可见；[search] 折叠
[read, short_final_answer] (消息末尾)                  -> [read] 折叠；short_final_answer 独立可见
[streaming_short_text] (流式末尾)                      -> 独立可见（流式结束后若后续出现 read 再并入）
```

#### 4.2.3 `toggle_summary_group` 对称同步（`queries.rs:240-322`）

`toggle_summary_group` 在收起/展开时会对 `anchor_step` 做前向 + 后向扫描，以清理组内其它工具残留的 `summary:<other_key>` 槽位和 `thinking_toggled` 记录：
- **前向回溯（`probe > 0`）**：新增 `step_idx = probe - 1` 命中 `is_absorbable_commentary_step(message, step_idx)` 时 `probe -= 1; start = probe;`。
- **后向扩展（`cursor`）**：采用与 `scan_summary_group_in` 完全一致的 `has_pending_commentary` 逻辑，保证两者计算的 `[start, last_absorbed_end)` 区间 100% 一致。

#### 4.2.4 `sess-18f3d17fd6c76f30-0` 实测模拟效果

将上述 U2 规则直接跑在真实库 `sess-18f3d17fd6c76f30-0` 的全部 3 条助手消息上：
- `seq=1`：吸收 **2** 段短独白，保留 **2** 段（`enter_plan` 首句 + 4 行调研清单）；
- `seq=4`：吸收 **6** 段短独白，保留 **5** 段（4 行计划 + 3 个 subagent 启动前说明 + 最终回复）；
- `seq=6`：吸收 **32** 段 1 行读/搜/查图独白，保留 **8** 段（3 行核查清单、7 行关键发现 `pos=48`、2 轮 `ask` 前过渡、246 字快捷键根因发现 `pos=67`、`enter_plan`/`write`/`request_build` 里程碑）。
- **汇总**：历史会话中 **40 / 54（74.1%）** 机械独白自动收敛进 `ToolSummary`，**所有关键发现与非折叠工具前说明 100% 保留**。

---

### 4.3 UI 渲染层：展开态压暗与缓存零侵入（`render.rs` / `paint.rs` / `tool_summary.rs`）

#### 4.3.1 零侵入缓存方案（不改动 `BlockKey` / `PaneCache` / `part_block_signature`）

现有 `HistorySnapshot` 在构建展开的 `ToolSummary` 时（`src/ui/main_content/lx/history/snapshot/steps.rs:58-85`），已经按升序记录了所有展开组的正文行范围：
`snapshot.summary_expanded_ranges: Vec<ExpandedSummaryRange>`（含 `body_start..body_end`）。

因此，在 `src/ui/main_content/lx/history/render.rs` 的 `render_source_inner` 绘制循环中，只需用 O(log N) 二分查找判定当前块是否落在展开的 `ToolSummary` 正文区内：

```rust
fn is_in_expanded_summary(
    ranges: &[super::snapshot::ExpandedSummaryRange],
    row: usize,
) -> bool {
    let idx = ranges.partition_point(|range| range.body_end <= row);
    ranges
        .get(idx)
        .is_some_and(|range| row >= range.body_start && row < range.body_end)
}
```

然后将其作为参数 `muted_body: bool` 透传给 `BlockPaint::draw` → `draw_markdown`（`src/ui/main_content/lx/history/paint.rs:916-1009`）：

```rust
// draw_markdown 内：
let dot_style = if muted_body {
    style::muted()
} else {
    mark.style(StepKind::Body, false)
};
if offset == 0 {
    grid.put_char(
        rect.x,
        y,
        mark.glyph(StepKind::Body, history.chat.loading_frame, history.animating),
        dot_style,
    );
}
// ...
for (value, span_style) in &line.spans {
    let draw_style = if muted_body {
        span_style.patch(style::muted())
    } else {
        *span_style
    };
    for ch in value.chars() {
        // ...
        grid.put_char(cx, y, ch, draw_style);
        cx = cx.saturating_add(cell);
    }
}
```

**优势**：
1. 同一段被吸收的短正文在折叠/展开切换时，无需修改 `BlockKey` 或重复排版 `PaneCache` 里的 `MdLine` 缓存；
2. 独立展示的中间正文（不在任何 `ExpandedSummaryRange` 内）`muted_body == false`，保持 Crisp Slate `#dce2ec` 高可读；
3. 展开 `ToolSummary` 内的短独白自动同时获得 `Indexed 235` 浅灰底色（由既有 `tint_expanded_summary_rows` 负责）+ `style::muted()` 压暗前景（与组内 `Thought` 和工具输出 100% 视觉一致）。

#### 4.3.2 `tool_summary.rs` 兼容性核查

检查 `src/ui/main_content/lx/history/tool_summary.rs` 中对 `message.steps[group.start..group.end]` 的统计函数（`collect_stats`）：
- `AssistantStepView::Part { part, .. }` 中仅 `PartKind::Reasoning` 计入 `thought_count`；`PartKind::Text` 在统计中自然忽略（不在摘要头额外增加无意义的 `"3 notes"` 噪音，折叠头保持专注展示工具与思考计数）。
- `tool_summary_header_signature`（`cache/signature.rs`）：需核对是否仅对 `group.start..group.end` 的工具与思考哈希；被吸收短独白不改变折叠头文案，不会触发多余重绘。

---

### 4.4 规范文档同步

实施完成后同步更新：
- `docs/standards/code-writing-standards.md`：在 `模型提示词` 节补充 `PROMPT_VERSION` 变更与“阶段/发现驱动的中间正文纪律、最终回答自包含”。
- `docs/standards/tui-design-requirements.md` 与 `docs/standards/lx-message-block-display.md`：在 `ToolSummary` 大折叠可吸收步骤说明中补充“夹在可折叠工具前/间的短非结构化过程独白（展开态按 `style::muted()` 压暗）”。

---

## 5. 架构合规性与风险分析

### 5.1 架构合规检查

| 规范要求 | 本设计合规情况 |
| :--- | :--- |
| `app/` 纯状态、`ui/` 纯渲染 | `is_absorbable_commentary_step` 与 `scan_summary_group_in` 在 `app/state/lx/chat/queries.rs`；压暗渲染在 `ui/main_content/lx/history/{render,paint}.rs`，渲染只读状态 |
| 模型提示词全英文、无第三方品牌、≤12KiB/≤2000 UTF-16 | `src/chat/prompt.rs` 全英文，递增 `PROMPT_VERSION = "lx-29"`，由现有 `prompt::tests` 全量护航 |
| 禁止 `unwrap()` / `expect()` | 所有切片与下标访问使用 `.get()` / `saturating_*` |
| 单测写外部文件 | 所有新增单测放 `src/chat/prompt/tests.rs`、`src/app/state/lx/chat/tests/`、`src/ui/main_content/lx/history/tests/` |
| 空行只由 `history::snapshot` 累加 | 未在绘制路径新增任何空行计算 |

### 5.2 风险与缓解矩阵

| 风险 | 概率 | 影响 | 缓解措施 |
| :--- | :---: | :---: | :--- |
| 短关键发现（如 1 行 40 字的根因结论）夹在两次 `read` 之间被收进 `ToolSummary` | 低 | 中 | Prompt 层要求最终回答必须 100% 自包含关键结论；且用户随时可点击 `»` 展开查看组内所有短播报；此外多行/带列表/带标题的发现一律不吸收 |
| `toggle_summary_group` 与 `scan_summary_group_in` 边界不一致导致点击展开/收起残留孤儿槽位 | 中 | 中 | 两者共用 `is_absorbable_commentary_step` 与相同的 `has_pending_commentary` 提交语义，并用定向单测锁死 `[short_text, read, short_text, search]` 展开→收起往返 |
| 流式输出时首段短独白刚打字完还没发工具、随后工具到达瞬间被吸进 `ToolSummary` | 低 | 低 | 这与现有 `Thought` 被后续工具吸收行为一致；且 Prompt 改造后新会话常规读前已不再输出机械独白，发生频率极低 |
| `PROMPT_VERSION` 递增影响外部硬编码断言 | 低 | 低 | 全局 `grep` 核实当前仅 `src/chat/prompt/tests.rs:25` 断言 `lx-28`，同步更新即可 |

---

## 6. 验证策略

1. **复现测试先行**：
   - 在 `src/app/state/lx/chat/tests/` 新增单测复现 `[short_text, read, short_text, search]` 被切碎的现象，以及 `[read, short_text, ask]`、`[read, multi_line_finding, search]`、`[read, short_final_answer]` 不误吸的边界断言。
   - 在 `src/ui/main_content/lx/history/tests/` 新增快照与渲染测试，验证展开 `ToolSummary` 内被吸收的短正文单元格前景色为 `style::muted().fg`，而独立正文保持 Crisp Slate 前景色。
2. **受影响模块精确校验**（优先经 `rtk` 封装）：
   - `rtk cargo test chat::prompt::tests`
   - `rtk cargo test app::state::lx::chat`
   - `rtk cargo test ui::main_content::lx::history`
3. **代码质量门禁**：
   - `rtk cargo fmt --check`
   - `rtk cargo clippy --all-targets -- -D warnings`
4. **人工交互复核（用户运行 `cargo run`）**：
   - 打开历史会话 `sess-18f3d17fd6c76f30-0`：确认 `seq=6` 的 32 段 1 行读文件独白已收进 `ToolSummary`，而 `pos=48`（7 行关键发现）与 `ask` 前过渡说明保持 `#dce2ec` 独立可见；展开 `ToolSummary` 确认组内短独白呈压暗色 + 浅灰底。
   - 新建会话用 `gemini-4-neon` 跑一次多步调研任务：确认常规 `read`/`search`/查图不再逐次播报，仅在首步与阶段/发现处发简短更新。
