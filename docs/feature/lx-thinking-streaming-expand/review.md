# `lx-thinking-streaming-expand` 代码与文档 Review 报告

> - **审查范围**：`a69078fa..HEAD` 中思考块流式展开、增量 Markdown 参数化与跨模块交互的全部实现、单测与文档
> - **审查方式**：3 个并行只读 `explore` subagent 对抗式源码审查 + 跨模块核查
> - **分级汇总**：P0: 0 ｜ P1: 1 ｜ P2: 3 ｜ P3: 2（已于 `cf7e26c5` 全部修复并合并到 `dev`）

---

## P0（阻塞 / 崩溃 / 数据损坏）

无。`draw_thinking` 视口跳行数学、空思考正文、选区复制与点击锚定均验证无误；生产代码 0 `unwrap()` / `expect()`。

---

## P1（严重：内存泄漏 / 绕过 32MB LRU 预算）

### P1-1：思考块展开后收起，`PaneCache::md_streams` 残留未释放且脱离 32MB 预算记账
- **位置**：
  - `src/ui/main_content/lx/history/cache.rs:556-570, 618-627, 684-707`
  - `src/ui/main_content/lx/history/snapshot.rs:841-857, 932-936`
- **错误原因**：
  - 思考块展开时通过 `PaneCache::thinking_block` 在 `self.md_streams` 中按 `BlockSlot` 保存 `IncrementalMarkdownState`（含完整 `stable_lines: Arc<Vec<MdLine>>`）；
  - 用户再次收起该思考块时，`reasoning_body_visible` 变为 `false`，回落 `PaneCache::block(...)` 写入空 `BlockPaint::Thinking`（`bytes == 0`），**但 `PaneCache::block` 未同步 `self.md_streams.remove(&slot)`**；
  - `self.md_streams` 仅在 `evict()` 中被移除，而收起后该槽位 `bytes == 0` 且 1 行头部仍在视口内每帧刷新 `mark_used`，导致即使总缓存超过 32MB 也永远无法淘汰该 `md_streams` 条目，大思考块内存长期泄漏。
- **修复方案**：
  - 在 `PaneCache::block` 覆写旧槽位时执行 `self.md_streams.remove(&slot);`，保证任意块从增量流式态回退为非增量/折叠态时立即释放增量前缀内存；
  - 在 `cache/tests.rs` 补充“展开流式大思考 → 收起后 `md_streams` 已释放”单测。

---

## P2（中等：窄宽退化、离屏指纹遗漏、跨页防御缺失）

### P2-1：极窄窗格 `width == 1` 或 `2` 时 `body_width == 0` 被夹为 `1`，生成大量不可见空白行
- **位置**：
  - `src/ui/main_content/lx/history/snapshot.rs:846-847`
  - `src/ui/markdown_render/incremental.rs:67`
  - `src/ui/main_content/lx/history/paint/thinking.rs:118-121, 136-141`
- **错误原因**：
  - 当 `width` 为 `1` 或 `2` 时，`thinking_body_indent(width) == 2`，`body_width = width.saturating_sub(2) == 0`；
  - `update_thinking` 内部 `width.max(1)` 将其夹为 1 列逐字符拆行，生成大量 `MdLine`，而 `draw_thinking` 因 `base_x >= rect.right()` 不画任何正文字符，`thinking_body_cols` 全返回 `None`，造成大量不可见不可点的空白占位行。
- **修复方案**：
  - 在 `snapshot.rs:841-847` 仅当 `body_width > 0` 时进入 `self.cache.thinking_block(...)`，`body_width == 0` 回落空 `BlockPaint::Thinking`（同步触发 `md_streams.remove(&slot)`）；
  - 补充 `width == 2` 展开思考块单测，断言仅占 1 行头部。

### P2-2：`non_stream_signature_source`（`skip_streaming_tail`）遗漏流式尾条的 `thinking_toggled`
- **位置**：`src/ui/main_content/lx/history/cache/signature.rs:127-147`
- **错误原因**：
  - 离屏流式合并（80ms 窗口）依赖 `non_stream_signature_source` 感知“流式尾条之外的结构/折叠态变化”，其中已哈希 `SUMMARY_SLOT_PREFIX`，但未哈希流式尾条的 `thinking_toggled`；若离屏窗口内通过状态联动改变流式尾条思考展开态，可能被延迟最多 80ms。
- **修复方案**：在 `signature.rs:136-144` 补充哈希 `source.chat.thinking_toggled` 中 `msg_idx == index && expanded` 的 `step_idx`。

### P2-3：`subagent_page.rs` 与 `hybrid_page.rs` 切换 `CardTarget::Thinking` 缺少 `PartKind::Reasoning` 校验
- **位置**：
  - `src/app/update/chat/subagent_page.rs:239-248`
  - `src/app/update/chat/hybrid_page.rs:95-104`
- **错误原因**：主对话（`viewport.rs:537-542`）与 BTW（`btw/mod.rs:709-720`）均校验目标步骤为 `PartKind::Reasoning`，而 Subagent 与 Hybrid 详情页仅校验了 `messages.get(message_index)`，过期 `CardTarget` 可能写入无效 `thinking_toggled`。
- **修复方案**：在 `subagent_page.rs` 与 `hybrid_page.rs` 补齐 `PartKind::Reasoning` 校验，与主对话/BTW 保持一致。

---

## P3（轻微：测试覆盖深度与文档/注释漂移）

### P3-1：单测缺少 `Arc::ptr_eq(&prefix)` 跨帧复用断言与“收起回归 1 行”断言
- **位置**：
  - `src/ui/main_content/lx/history/cache/tests.rs:901-960`
  - `src/ui/main_content/lx/history/tests/thinking_and_stats.rs:91-163`
- **错误原因**：`cache/tests.rs` 仅验证 `block_count() == 1`，未显式断言稳定前缀 `Arc::ptr_eq` 复用及收起后 `md_streams` 释放；`thinking_and_stats.rs` 未验证完成后再次点击收起回归 1 行。
- **修复方案**：补齐上述两处测试断言。

### P3-2：`design.md` / `task.md` 及两处代码头注释存在细微漂移
- **位置**：
  - `docs/feature/lx-thinking-streaming-expand/{design.md,task.md}`（`Option<RenderOptions>`、`pub(crate)`、函数签名与行号）
  - `src/ui/main_content/lx/history/cache/signature.rs:5-6`（旧注释仍称流式期间不排版）
  - `src/ui/markdown_render/incremental.rs:10-11`（旧注释未提 `update_thinking`）
- **修复方案**：同步更新文档与过期注释。
