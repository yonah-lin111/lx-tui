# `lx` 思考块流式展开显示与防卡顿增量渲染任务清单

> - **对应设计文档**：`docs/feature/lx-thinking-streaming-expand/design.md`
> - **状态**：已完成并合并到 `dev`（T1–T4 及 review 修复已全部提交）
> - **数据库迁移**：无

---

## 执行阶段总览

```text
Phase 1 [T1]: 增量 Markdown 引擎支持 RenderOptions::THINKING + 一致性单测
        │
        ▼
Phase 2 [T2]: 思考块增量缓存与流式展开渲染（signature / cache / snapshot / paint）+ 单测
        │
        ▼
Phase 3 [T3]: 规范文档同步（tui-design-requirements.md / lx-message-block-display.md）
        │
        ▼
Phase 4 [T4]: 精确回归校验（cargo fmt / clippy / targeted cargo test）
```

---

## 任务明细

### T1：增量 Markdown 引擎参数化支持 `RenderOptions::THINKING`

- **涉及文件**：
  - `src/ui/markdown_render/incremental.rs`
  - `src/ui/markdown_render/tests.rs`（或对应外部测试模块）
- **实施步骤**：
  1. 在 `IncrementalMarkdownState` 增加 `options: Option<RenderOptions>` 字段与 `update_with_options(&mut self, source: &str, width: u16, options: RenderOptions)`。
  2. `update` 保持默认 `RenderOptions::ASSISTANT`；新增 `pub(crate) fn update_thinking(&mut self, source: &str, width: u16)` 使用 `RenderOptions::THINKING`。
  3. `reset_if_needed` 纳入 `self.options == Some(options)` 校验。
  4. 在 `src/ui/markdown_render/incremental/tests.rs` 新增流式分片一致性单测：对含段落、标题、列表、围栏代码块（含空行）、表格与宽字符的思考文本逐字符喂入 `update_thinking`，断言 `prefix + tail == render_wrapped_spaced(full, width)`。
- **验收标准**：
  - `rtk cargo test --lib ui::markdown_render` 全绿。

---

### T2：思考块流式展开可见性、增量缓存与视口跳行绘制

- **涉及文件**：
  - `src/ui/main_content/lx/history/cache/signature.rs`
  - `src/ui/main_content/lx/history/cache.rs`
  - `src/ui/main_content/lx/history/snapshot.rs`
  - `src/ui/main_content/lx/history/paint.rs`
  - `src/ui/main_content/lx/history/paint/thinking.rs`
  - `src/ui/main_content/lx/history/cache/tests.rs`
  - `src/ui/main_content/lx/history/tests/thinking_and_stats.rs`
- **实施步骤**：
  1. `signature.rs`：将 `reasoning_body_visible` 更新为 `source.chat.reasoning_expanded(message_index, step_index)`；保持折叠态下 `step_signature` 不哈希 `part.content`。
  2. `paint.rs` & `paint/thinking.rs`：
     - 将 `BlockPaint::Thinking` 升级为 `{ prefix: Arc<Vec<MdLine>>, prefix_bytes: usize, tail: Vec<MdLine> }`；
     - 同步更新 `rows()`、`bytes()`、`thinking_body_cols`（链式遍历 `prefix + tail`）与 `draw_thinking`（基于 `scroll.saturating_sub(body_start)..total` 视口跳行绘制）。
  3. `cache.rs` & `snapshot.rs`：
     - 新增 `PaneCache::thinking_block`（复用 `md_streams` + `update_thinking`）；
     - `Builder::build_step` 在 `reasoning_body_visible` 为真时调用 `cache.thinking_block`，折叠态产出空 `Thinking` 块。
  4. 补充与更新单测：
     - `cache/tests.rs`：保留折叠态流式思考 0 重建断言；新增展开态流式思考逐增量更新、稳定前缀 `Arc` 跨帧复用、以及流式结束后保持展开的单测；
     - `tests/thinking_and_stats.rs`：验证流式 `● Thinking` 点击展开实时渲染压暗 Markdown 正文、追加 delta 实时增长、完成后切 `● Thought · Xs` 且保持展开、点击头部/正文收起。
- **验收标准**：
  - `rtk cargo test --lib ui::main_content::lx::history::cache` 全绿；
  - `rtk cargo test --lib ui::main_content::lx::history::tests::thinking_and_stats` 全绿。

---

### T3：同步项目规范文档

- **涉及文件**：
  - `docs/standards/tui-design-requirements.md`
  - `docs/standards/lx-message-block-display.md`
- **实施步骤**：
  1. 补充说明：思考块默认折叠，流式生成期间点击 `● Thinking` 可实时流式展开显示（走增量 Markdown 前缀缓存 + 压暗渲染），完成后保持展开态直至用户手动收起；折叠态下不触发正文排版。
- **验收标准**：
  - 规范描述与代码实现完全一致。

---

### T4：精确回归校验与交付检查

- **执行命令**：
  1. `rtk cargo fmt --check`
  2. `rtk cargo clippy --lib --tests -- -D warnings`
  3. `rtk cargo test --lib ui::markdown_render`
  4. `rtk cargo test --lib ui::main_content::lx::history::cache`
  5. `rtk cargo test --lib ui::main_content::lx::history::tests::thinking_and_stats`
  6. `rtk cargo test --lib ui::main_content::lx::history::tests::tool_summary`
