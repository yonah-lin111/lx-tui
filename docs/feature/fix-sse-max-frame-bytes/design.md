# SSE 单帧上限对齐 `opencode-v2`（16 MiB）与 `SseParser` 帧边界修复设计

> 状态：已合并至 `dev` 分支（详见 [task.md](task.md)、[verification.md](verification.md)、[review.md](review.md)）
> 复现现场：`~/.lx-t-dev/db/lx.db` 会话 `sess-18ee390da71899e0-50` Turn 3（`msg-18ee499b227e1f40-2`、`req-244b9957`），`google/gemini-4-neon` 写入长文档时报错 `frame exceeds size limit`
> 参考实现：`opencode-v2`（`packages/ai/src/route/framing.ts`、`packages/cli-rs/crates/api/src/sse.rs`、`packages/ai/src/route/transport/websocket.ts`）

---

## 1. 根因分析

1. **传输层上限与业务层上限倒挂**：
   - `src/chat/events.rs` 原先定义 `MAX_FRAME_BYTES = 64 * 1024`（64 KiB），但业务层允许单个工具参数达 `MAX_TOOL_ARGUMENTS_BYTES = 1 MiB`、单轮累计正文达 `MAX_TOTAL_TEXT_BYTES = 2 MiB`。
   - Google Gemini `streamGenerateContent` SSE 不拆分 `functionCall.args`，整次 `write` 工具调用（含中文 UTF-8 3 字节/字、JSON 转义、`thoughtSignature` 与外层信封）集中在单条 `data: {...}` 行内下发，~2 万字文档即突破 64 KiB，导致 `SseParser::feed` 在进入解码器前直接失败且不重试。
2. **对齐 `opencode-v2` 分层原则**：
   - 传输帧上限仅承担防 OOM 兜底（`opencode-v2` Rust SSE 与 WebSocket 统一为 **16 MiB**）；
   - 业务体积控制继续由 `MAX_TOOL_ARGUMENTS_BYTES`（1 MiB）与 `MAX_TOTAL_TEXT_BYTES`（2 MiB）承担。
3. **`SseParser` 与 `client::decode_frame` 边界缺陷（评审发现并一并修复）**：
   - `SseParser::pending_cr` 只写不读，CRLF 多行帧会被提前切分并清零 `frame_bytes`；
   - `frame_bytes` 跨行累计需优先处理终止空行，避免恰好 `max_frame_bytes` 长度的单行在收尾空行处 off-by-one 误报；
   - 注释心跳行（`:` 开头）不应消耗 `frame_bytes`，超大行结束后应回收 `self.line` 堆容量；
   - `client::decode_frame` 触发 `MAX_TOTAL_TEXT_BYTES` 前需将同帧前序已写入 `deltas` 的 `fresh` 增量同步刷给 `on_delta`。

---

## 2. 修改方案

1. `src/chat/events.rs`：`MAX_FRAME_BYTES` 调整为 `16 * 1024 * 1024`（16 MiB）。
2. `src/chat/sse/mod.rs`：
   - 修复 `b'\n'` 分支消费 `pending_cr` 去重 CRLF；
   - 新增 `frame_bytes: usize` 统计当前帧内已吸收的 `data:` / `event:` 字节数，空行成帧与 `flush()` 归零；
   - `complete_line` 先判空行结束并归零，再校验非空行上限，统一精确边界语义；
   - 单行结束后若 `self.line.capacity() > 64 * 1024`，释放多余堆容量。
3. `src/chat/client/mod.rs`：`decode_frame` 触发 `MAX_TOTAL_TEXT_BYTES` 返回错误前先刷出同帧前序 `fresh`。
4. `src/chat/sse/tests.rs` & `tests/sse_max_frame_verify.rs`：补全 CRLF 多行帧、精确边界、`frame_bytes` 跨帧/注释/`flush` 归零、>64 KiB Google 单帧 `write` 与 >16 MiB 多行拒收无重试测试。
