# 代码与文档评审报告：`fix-sse-max-frame-bytes`

> 评审范围：`ec50fcf4..HEAD`（分支 `fix/sse-max-frame-bytes`，工作区 `.worktrees/fix-sse-max-frame-bytes`）
> 评审方式：2 路并行 `explore` 只读子代理（SSE 解析器与下游协议边界、测试/文档/规范合规性）
> 评审日期：2026-12-05
> 整改状态：**全部 P1（2/2）、P2（4/4）与 P3（1/1）项已完成修复并通过验证。**

---

## 总体结论

- **P0（阻断级）**：0 项（Google/OpenAI/Responses/Anthropic 的 `MAX_TOOL_ARGUMENTS_BYTES = 1 MiB` 业务上限、日志截断、零 `unwrap`/`expect` 与英文错误码均验证无误）。
- **P1（高优先级）**：2 项（`SseParser::pending_cr` 只写不读导致 CRLF 多行帧提前切分并绕过 `frame_bytes`；V1 载荷不足以实证帧间 `frame_bytes` 归零且缺少归零单测）。
- **P2（中优先级）**：4 项（`== max_frame_bytes` 精确边界 off-by-one；`client::decode_frame` 超 `MAX_TOTAL_TEXT_BYTES` 时同帧前序 `fresh` 未刷给 `on_delta`；缺失 `design.md`/`task.md`；V1/V2 断言与服务端重试观测偏弱）。
- **P3（低优先级）**：1 项（注释心跳行不应消耗 `frame_bytes`、大行后 `self.line` 堆容量回收、及 `verification.md` 字节换算与 clippy 命令表述）。

---

## P0（阻断级）

无。

---

## P1（高优先级）

### P1-1：`SseParser::pending_cr` 只写不读，导致 CRLF 多行帧 / `event:+data:` 帧被提前切分并绕过 `frame_bytes`

- **关键点**：`src/chat/sse/mod.rs:34, 49-73, 99-120`。
- **错误原因**：`b'\r'` 分支调用 `complete_line` 并置 `self.pending_cr = true`，但紧随的 `b'\n'` 分支仅写了 `self.pending_cr = false`，从未跳过已处理的 CRLF 中的 `\n`，导致 `\n` 再次调用 `complete_line` 时因 `self.line` 为空被误判为帧结束空行，既提前切碎 `event:\r\ndata:\r\n\r\n` 与 `data: a\r\ndata: b\r\n\r\n`，又把 `frame_bytes` 清零从而绕过多行防 OOM 累计。
- **修复方案**：在 `b'\n'` 分支改为 `if self.pending_cr { self.pending_cr = false; continue; }`，并在 `src/chat/sse/tests.rs` 补充 CRLF 多行 `data:`、`event:+data:` 以及 CRLF 多行超限回归测试。

### P1-2：`frame_bytes` 帧间归零缺少真实失效防护测试

- **关键点**：`tests/sse_max_frame_verify.rs:70-106`、`src/chat/sse/tests.rs`、`docs/feature/fix-sse-max-frame-bytes/verification.md`。
- **错误原因**：V1 两帧合计约 286 KB，远小于 16 MiB，即便删除 `self.frame_bytes = 0` 仍可通过，且单测中缺少“连续两帧各自超 `0.5 * max_frame_bytes`、合计超 `max_frame_bytes`”的归零断言。
- **修复方案**：在 `src/chat/sse/tests.rs` 新增连续两帧各占 70% `max_frame_bytes` 的回归测试（证明空行后 `frame_bytes` 确实归零）与 `flush()` 后复用归零测试，并同步校准 `verification.md` 描述。

---

## P2（中优先级）

### P2-1：`SseParser` 恰好等于 `max_frame_bytes` 的单行在终止空行处误报 `FrameTooLarge`

- **关键点**：`src/chat/sse/mod.rs:65, 100-118`。
- **错误原因**：`feed` 允许首行达到 `max_frame_bytes` 字节，但 `complete_line` 吸收行后执行 `frame_bytes += line_len + 1`（变成 `max_frame_bytes + 1`），紧接着帧终止空行进入 `complete_line` 时在 `if line.is_empty()` 之前触发 `frame_bytes > max_frame_bytes`，导致合法的恰好 `max_frame_bytes` 长度帧在终止空行上失败。
- **修复方案**：在 `complete_line` 中**优先处理空行帧结束并归零 `frame_bytes`**，再校验非空行长度；并在 `src/chat/sse/tests.rs` 补充 `max_frame_bytes - 1` / `max_frame_bytes` / `max_frame_bytes + 1` 精确边界测试。

### P2-2：`client::decode_frame` 触发 `MAX_TOTAL_TEXT_BYTES` 时未刷出同帧前序 `fresh` 增量

- **关键点**：`src/chat/client/mod.rs:881-899`。
- **错误原因**：单帧放宽至 16 MiB 后，同一帧可能产出多个大 `ChatDelta`。当后续 `ChatDelta::Part` 超出 `MAX_TOTAL_TEXT_BYTES` 提前 `return Err(...)` 时，同帧前面已写入 `deltas`（`StreamOutcome.deltas`）的增量未调用 `timing.observe(&fresh); on_delta(&fresh);`，导致状态层与 `StreamOutcome.deltas` 出现分叉。
- **修复方案**：在 `return Err("response exceeds size limit".into())` 之前，若 `!fresh.is_empty()` 先执行 `timing.observe(&fresh); on_delta(&fresh);`。

### P2-3：缺失 `docs/feature/fix-sse-max-frame-bytes/{design.md,task.md}`

- **关键点**：`docs/feature/fix-sse-max-frame-bytes/`。
- **错误原因**：仓内其余 feature 目录均配备 `design.md` 与 `task.md`，本目录仅提交了 `verification.md`。
- **修复方案**：补齐精简准确的 `design.md` 与 `task.md`。

### P2-4：V1 断言偏弱且 V2 服务端仅 `accept` 一次

- **关键点**：`tests/sse_max_frame_verify.rs:147-204`。
- **错误原因**：V1 仅用 `contains` 未校验完整等值；V2 服务端只 `accept` 一次即退出，使 `connections == 1` 结构性恒真，且未断言未触发 `ChatDelta::Retrying`。
- **修复方案**：V1 改为精确校验 `text_out == text_a` 及反序列化 `tool_args[0]` 校验 `args["content"] == doc_b`；V2 服务端循环 `accept`（测试结束时 `abort()`）并同时断言 `connections == 1` 且无 `ChatDelta::Retrying`。

---

## P3（低优先级）

### P3-1：注释心跳行不应耗尽 `frame_bytes`、大行后回收 `self.line` 堆容量、校准 `verification.md`

- **关键点**：`src/chat/sse/mod.rs:79, 105, 117`、`docs/feature/fix-sse-max-frame-bytes/verification.md:28-29, 94`。
- **原因与修复**：
  1. 仅对实际吸收到帧内的 `data:` / `event:` 行累加 `frame_bytes`，忽略 `:` 注释心跳行，避免无空行心跳代理缓慢累加触发误报；
  2. 单行完成清空 `self.line` 后，若 `self.line.capacity() > 64 * 1024` 调用 `self.line = Vec::new()` 释放超大帧残留堆内存；
  3. 校准 `verification.md` 中的精确字节换算（`~150 KiB` / `~129 KiB`）与 `--all-targets` 门禁记录。
