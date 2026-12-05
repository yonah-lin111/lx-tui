# SSE 单帧上限对齐 `opencode-v2` 与 `SseParser` 边界修复任务清单

> 状态：全部任务（T1–T4）已完成验证并合并至 `dev` 分支（详见 [design.md](design.md)、[verification.md](verification.md)、[review.md](review.md)）

## 任务拆解

- [x] **T1**：将 `src/chat/events.rs` 的 `MAX_FRAME_BYTES` 提升至 `16 MiB`，对齐 `opencode-v2` 防 OOM 兜底层级；保留 `MAX_TOOL_ARGUMENTS_BYTES`（1 MiB）与 `MAX_TOTAL_TEXT_BYTES`（2 MiB）业务限制。
- [x] **T2**：完善 `src/chat/sse/mod.rs` 的 `SseParser`：
  - 新增 `frame_bytes` 跨多行 `data:`/`event:` 帧字节累计与成帧/`flush()` 归零；
  - 修复 `pending_cr` 在 `\n` 分支未消费导致的 CRLF 多行提前切帧与 `frame_bytes` 绕过；
  - 修复 `== max_frame_bytes` 终止空行 off-by-one；
  - 忽略注释心跳行对 `frame_bytes` 的累加，并在超大行结束后回收 `self.line` 堆容量。
- [x] **T3**：修复 `src/chat/client/mod.rs::decode_frame` 触发 `MAX_TOTAL_TEXT_BYTES` 提前返回前未刷出同帧前序 `fresh` 增量的问题。
- [x] **T4**：补齐单元与跨模块 HTTP SSE 验证（`src/chat/sse/tests.rs`、`tests/sse_max_frame_verify.rs`）、新工作区 CLI 默认 DeepSeek 实测（V3–V4）、`verification.md` 与 `review.md`，通过 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与受影响测试套件。
