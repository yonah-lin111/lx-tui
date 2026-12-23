# `lx` 思考块流式展开显示与防卡顿增量渲染设计

> - **状态**：已实施（T1–T3 已在 `.worktrees/lx-intermediate-commentary-governance` 完成提交）
> - **日期**：2026-12-23
> - **目标模块**：`src/ui/markdown_render/incremental.rs`、`src/ui/main_content/lx/history/{cache.rs,cache/signature.rs,snapshot.rs,paint.rs,paint/thinking.rs}`
> - **相关规范**：
>   - `docs/standards/tui-design-requirements.md`
>   - `docs/standards/lx-message-block-display.md`
>   - `docs/standards/code-writing-standards.md`
> - **参考实现**：`/Users/yonah/projects/agent/opencode-v2`（`packages/cli-rs/crates/tui/src/routes/session/messages/reasoning.rs`、`list.rs`）、Claude Code（2026 实时流式思考展示）、OpenAI Codex CLI（2026 reasoning summary）
> - **数据库变更**：无

---

## 1. 背景与问题诊断

### 1.1 现状痛点

当前 `lx-tui` 的思考块（`PartKind::Reasoning`）虽然支持点击展开/收起，但**流式生成期间被硬性禁止显示正文**：
- `src/ui/main_content/lx/history/cache/signature.rs:341-348`：
  ```rust
  pub(super) fn reasoning_body_visible(
      source: HistorySource<'_>,
      message_index: usize,
      step_index: usize,
  ) -> bool {
      source.chat.reasoning_expanded(message_index, step_index)
          && !source.chat.reasoning_streaming(message_index, step_index)
  }
  ```
- 即使用户在长推理任务中主动点击 `● Thinking` 头部展开，界面也只变色不展示任何思考正文，必须等到思考完全结束（`completed_at_ms.is_some()`）后才一次性弹出全文。

### 1.2 为何不能“直接删掉 `!reasoning_streaming`”

直接放开流式思考正文会立刻触发严重卡顿（O(N²) 退化）：
1. **每帧全量 Markdown 重排**：目前 `BlockPaint::Thinking { body: Vec<MdLine> }` 走的是非增量缓存 `PaneCache::block(...)` + `markdown_render::render_wrapped_spaced(&part.content, ...)`。只要 `step_signature` 在流式展开态纳入 `part.content`，最高 60fps 的流式 delta 每次都会令块缓存失效，对**整段思考全文**反复执行块级解析、代码/表格测宽与软换行。
2. **渲染绘制未做 O(1) 视口跳行**：`draw_thinking`（`paint/thinking.rs:89-96`）目前从 `offset = 0` 线性遍历整个 `body` 跳过 `row < scroll` 的行，在长思考（数千行）滚离顶部时每帧做无谓扫描。
3. **增量引擎硬编码选项**：现有 `IncrementalMarkdownState`（`src/ui/markdown_render/incremental.rs:65, 82`）仅支持 `RenderOptions::ASSISTANT`（带代码块边框 `code_chrome = true`），尚未参数化支持 `RenderOptions::THINKING`（无边框、块间空行 `block_spacing = true`）。

---

## 2. 已确认的产品与工程边界（Grill Me 收口结论）

| 编号 | 决策项 | 已确认结论 | 关键取舍与不变量 |
| :--- | :--- | :--- | :--- |
| **S1** | 默认状态与开关 | **维持默认折叠，不新增全局开关** | 零配置负担；折叠态（默认）下不哈希 `part.content`，维持 0 重排、0 分配的零开销不变量 |
| **S2** | 流式展开与完成态 | **点击即完整实时流式展示，完成后保持展开**（对齐 `opencode-v2`） | 不限高、不截断、不自动收起；用户可随时点击头部或正文收起；收起后按既有规则重新参与 `ToolSummary` 折叠 |
| **S3** | 流畅不卡架构底线 | **复用增量 Markdown 前缀缓存 + 视口索引跳行 + 既有节流/锚点** | 仅展开中的流式思考触发增量更新，每帧仅重排尾部未固化行（均摊 O(1)）；折叠态完全零成本 |

---

## 3. 外部标杆对比摘要（2026）

| 维度 | `opencode-v2`（Rust & TS TUI） | Claude Code（2026） | OpenAI Codex CLI（2026） | `lx-tui`（本次设计后） |
| :--- | :--- | :--- | :--- | :--- |
| **默认状态** | 默认折叠单行（`hide`），支持逐块点击展开 | 默认折叠（`Thought for 8s`），`Ctrl+O` 切详细流 | 受 `hide_agent_reasoning` / summary 档位控制 | **默认折叠单行**，逐块点击随时展开/收起 |
| **流式思考** | 展开态实时流式渲染 Markdown（`theme.text.muted`），完成后**不自动收起** | 详细模式下实时流式渲染灰斜体思考 | 流式显示精简摘要或受控隐藏 | **点击即完整实时流式渲染**（`style::muted()` 压暗 Markdown），完成后**保持展开** |
| **防卡顿机制** | Delta 合并 + 双向视口裁剪 + `Pin` 锚定（但 `reasoning.rs` 仍全量 `set_markdown`） | 全屏 alt-screen 缓冲 + 默认折叠 | 摘要控量 + 折叠活动块 | **增量 Markdown 前缀 `Arc<Vec<MdLine>>` 跨帧复用（优于 `opencode-v2` 全量重排）** + 折叠态零哈希 + 16ms 帧节流 + 80ms 离屏合并 + 32MB LRU + 视口索引跳行 |

---

## 4. 详细设计

### 4.1 增量 Markdown 引擎参数化（`src/ui/markdown_render/incremental.rs`）

1. 在 `IncrementalMarkdownState` 增加字段 `options: RenderOptions`（`Default` 默认为 `RenderOptions::ASSISTANT`）。
2. 将原 `update(&mut self, source: &str, width: u16)` 拆为：
   - `pub(crate) fn update(&mut self, source: &str, width: u16)` → 委托 `update_with_options(source, width, RenderOptions::ASSISTANT)`（保持现有全部调用方零改动）。
   - `pub(crate) fn update_thinking(&mut self, source: &str, width: u16)` → 委托 `update_with_options(source, width, RenderOptions::THINKING)`。
3. `reset_if_needed(&mut self, source: &str, width: u16, options: RenderOptions)` 增加 `self.options == options` 校验，选项变化时完整重置。
4. `render_blocks_stateful` 调用点（原第 65、82 行）由硬编码 `RenderOptions::ASSISTANT` 改为传入 `options`。
5. **一致性验证**：补充单测将 `update_thinking` 按多段流式切片喂入的结果（`prefix + tail`）与全量 `render_wrapped_spaced` 逐行比对，覆盖：普通段落、标题、列表、围栏代码块（含空行与闭合/未闭合态）、表格、流程图与宽字符折行。

### 4.2 放开流式可见性与指纹精准控制（`src/ui/main_content/lx/history/cache/signature.rs`）

1. **`reasoning_body_visible`（L341–348）**：
   ```rust
   pub(super) fn reasoning_body_visible(
       source: HistorySource<'_>,
       message_index: usize,
       step_index: usize,
   ) -> bool {
       source.chat.reasoning_expanded(message_index, step_index)
   }
   ```
2. **折叠态零开销不变量保持**：
   - 检查 `step_signature` 中 `PartKind::Reasoning` 分支（L405–425）：
     ```rust
     PartKind::Reasoning => {
         let streaming = source.chat.reasoning_streaming(message_index, step_index);
         let expanded = source.chat.reasoning_expanded(message_index, step_index);
         let body_visible = expanded;
         h.write_u8(u8::from(streaming));
         h.write_u8(u8::from(expanded));
         h.write_u8(u8::from(body_visible));
         if !streaming {
             h.write_opt_i64(part.started_at_ms);
             h.write_opt_i64(part.ended_at_ms);
             h.write_opt_i64(part.completed_at_ms);
         }
         if body_visible {
             h.write_usize(part.content.len());
             h.write_edges(part.content.as_bytes());
         }
     }
     ```
   - 当思考块**未展开**（默认态或被 `ToolSummary` 吸收）时：`body_visible == false`，`part.content` **完全不进入指纹**，流式思考 delta 依然 **0 快照重建、0 Markdown 重排**！
   - 当用户**点击展开**正在流式的思考块时：`body_visible == true`，指纹纳入 `len + edges`，仅该块走增量前缀缓存更新尾部。

### 4.3 `BlockPaint::Thinking` 升级为增量前缀/尾部结构（`paint.rs` / `paint/thinking.rs` / `cache.rs` / `snapshot.rs`）

1. **`BlockPaint::Thinking`（`src/ui/main_content/lx/history/paint.rs:327`）**：
   ```rust
   Thinking {
       prefix: Arc<Vec<MdLine>>,
       prefix_bytes: usize,
       tail: Vec<MdLine>,
   },
   ```
   - `rows()`：`1 + prefix.len() + tail.len()`
   - `bytes()`：`prefix_bytes.saturating_add(md_bytes(tail))`
   - `thinking_body_cols(prefix: &[MdLine], tail: &[MdLine], width: u16)`：通过 `prefix.iter().chain(tail.iter()).enumerate()` 计算逐行点击列区间，零额外 `Vec<MdLine>` 拼接拷贝。

2. **`PaneCache::thinking_block`（`src/ui/main_content/lx/history/cache.rs`）**：
   - 与 `PaneCache::markdown_block` 完全对称，按 `BlockSlot` 复用 `self.md_streams`：
     - 命中 `(slot, key.sig)` 直接返回缓存 `Arc<BlockPaint>`；
     - 未命中时先 `remove(&slot)` 释放旧 `Arc`（确保 `Arc::make_mut` 原地追加零克隆），再调用 `state.update_thinking(content, content_width)` 产出 `BlockPaint::Thinking { prefix, prefix_bytes, tail }` 并计入 32MB LRU 字节账本。
   - **折叠态清理**：当 `reasoning_body_visible == false` 时，`Builder::build_step` 产出空 `BlockPaint::Thinking { prefix: Arc::new(Vec::new()), prefix_bytes: 0, tail: Vec::new() }`（走 `self.block(...)`，极轻量）。

3. **`Builder::build_step`（`src/ui/main_content/lx/history/snapshot.rs:915-928`）**：
   ```rust
   AssistantStepView::Part { part, .. }
       if !is_user && part.kind == crate::chat::events::PartKind::Reasoning
           && reasoning_body_visible(history, message_index, step_index) =>
   {
       let body_width = width.saturating_sub(super::thinking_body_indent(width));
       let paint = self.cache.thinking_block(key, &part.content, body_width);
       let rows = paint.rows();
       SnapBlock {
           start: 0,
           rows,
           paint,
           key,
           source: block_source,
       }
   }
   ```

4. **`draw_thinking` 视口 O(1) 跳行（`src/ui/main_content/lx/history/paint/thinking.rs`）**：
   - 接收 `prefix: &[MdLine], tail: &[MdLine]`。
   - 与 `draw_markdown` 一致，直接从 `scroll.saturating_sub(start.saturating_add(1))..total` 循环绘制，跳过所有视口上方行，避免长思考滚离顶部时每帧线性遍历 `0..offset`：
     ```rust
     let body_start = start.saturating_add(1);
     let total = prefix.len().saturating_add(tail.len());
     for offset in scroll.saturating_sub(body_start)..total {
         let row = body_start.saturating_add(offset);
         if row >= viewport_end {
             break;
         }
         let Some(y) = visible_row(rect, scroll, row) else {
             continue;
         };
         let line = if offset < prefix.len() {
             &prefix[offset]
         } else {
             &tail[offset.saturating_sub(prefix.len())]
         };
         // tree connector at offset == 0 + muted spans ...
     }
     ```

### 4.4 既有性能护栏协同

- **折叠态（默认）**：`reasoning_body_visible == false` → `streaming_thinking_deltas_do_not_rebuild` 依然 100% 成立（零快照重建、零排版）。
- **展开态且贴底跟流**：16ms 帧节流 + `IncrementalMarkdownState::update_thinking` 均摊 O(1) 尾部重排 + 视口跳行绘制。
- **展开态且未贴底（用户滚上去看历史）**：
  - 思考块在视口下方时：`offscreen_stream_throttled`（80ms 合并）自动限流；
  - 思考块在视口上方增长时：既有 `HistoryAnchor` 锚点补偿自动保持当前阅读位置不跳动。
- **展开态流式结束瞬间**：`completed_at_ms` 写入，`streaming` 从 `true` → `false`，头部从呼吸 `● Thinking` 平滑切换为静态 `● Thought · 6.3s`，正文已固化在 `stable_lines` 中几乎零重排，且**保持展开不收起**。
- **`ToolSummary` 联动**：既有 `scan_summary_group_in` 在 `!expanded && reasoning_expanded(...)` 时已自动让手动展开的思考块独立于折叠组外；点击展开正在流式的思考块会自然独立流式展示，点击收起后若相邻有可折叠工具则平滑归回折叠组。

---

## 5. 架构合规性与风险分析

| 风险 / 边界 | 影响 | 缓解措施 |
| :--- | :---: | :--- |
| 既有测试 `streaming_thinking_deltas_do_not_rebuild` 或点击思考测试假设流式展开时不显示正文 | 中 | 核查 `cache/tests.rs` 与 `thinking_and_stats.rs`：保留“折叠态流式不重建”断言，新增“展开态流式增量更新并复用稳定前缀”断言 |
| `RenderOptions::THINKING`（`code_chrome = false`）下未闭合围栏代码块跨帧空行延迟行为不一致 | 中 | 在 `markdown_render/tests/` 新增流式分片一致性测试，逐行断言 `update_thinking` == `render_wrapped_spaced` |
| 展开长思考块时点击正文区域需要稳定收起而不误触拖动选区 | 低 | 复用既有 `CardKind::Thinking` + `thinking_body_cols`（适配 `prefix + tail`），未拖动点击收起、拖动走选区复制逻辑不变 |

---

## 6. 验证策略

1. **增量 Markdown 一致性单测**：`rtk cargo test --lib ui::markdown_render`（覆盖 `update_thinking` 与 `render_wrapped_spaced` 逐行等价）。
2. **缓存与零重建单测**：`rtk cargo test --lib ui::main_content::lx::history::cache`（验证折叠态流式思考 0 重建；展开态流式思考复用稳定前缀 `Arc`、仅重排尾部、且流式结束保持展开）。
3. **思考渲染与点击单测**：`rtk cargo test --lib ui::main_content::lx::history::tests::thinking_and_stats`（验证点击流式 `● Thinking` 即刻显示压暗流式正文，追加 delta 实时增长，完成后切 `● Thought · Xs` 且保持展开，再次点击收起）。
4. **门禁校验**：`rtk cargo fmt --check`、`rtk cargo clippy --lib --tests -- -D warnings`。
5. **人工交互复核（`cargo run`）**：开启长思考任务，分别验证：① 默认折叠不卡；② 流式期间点击 `● Thinking` 实时流式滚动顺滑；③ 流式完成切 `● Thought · Xs` 保持展开；④ 再次点击正文/头部收起。
