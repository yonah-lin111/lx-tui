# 验证报告：`fix-sse-max-frame-bytes`

> 验证工作区：`.worktrees/fix-sse-max-frame-bytes`（分支 `fix/sse-max-frame-bytes`）
> 隔离验证库：`~/.lx-t-dev/db/worktrees/fix-sse-max-frame-bytes-7a4b8fd9/lx.db`
> 实网默认模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（`openai-compatible`）
> 验证日期：2026-12-05
> 验证原则：全部 4 项验证均为**重新编写的真实 HTTP/1.1 SSE 端到端集成测试（`tests/sse_max_frame_verify.rs`）与本工作区 CLI 默认 DeepSeek 新建会话实测**，不与 `src/chat/sse/tests.rs` 既有单测重复，完整覆盖 `MAX_FRAME_BYTES = 16 MiB` 放宽、`SseParser::frame_bytes` 跨行累计与归零、及真实流式工具调用链路。

---

## 验证总览

| 编号 | 覆盖改动面 | 验证方式 | 结论 |
| --- | --- | --- | --- |
| **V1** | 真实 HTTP/1.1 SSE → `client::run_stream("google", ...)` 连续接收两帧各 > 128 KiB（正文 + `write` `functionCall`）逐字节无损交付（帧间 `frame_bytes` 归零由 `src/chat/sse/tests.rs::frame_bytes_resets_across_consecutive_frames_and_flush` 精确护航） | 新增集成测试 `tests/sse_max_frame_verify.rs::verify_v1_http_sse_accepts_multiple_over_64k_google_frames` | ✅ 通过 |
| **V2** | 真实 HTTP/1.1 SSE → `client::run_stream` 跨多行 `data:` 累计超 16 MiB 触发 `frame exceeds size limit` 防 OOM 且不重试（`connections == 1`） | 新增集成测试 `tests/sse_max_frame_verify.rs::verify_v2_http_sse_rejects_over_16m_multi_line_frame_without_retry` | ✅ 通过 |
| **V3** | **CLI 实测（DeepSeek）**：新工作区 `./target/debug/lx exec` 新建会话流式读取并核验 `MAX_FRAME_BYTES` / `frame_bytes` / 业务上限分层 | `./target/debug/lx exec --json`（会话 `sess-18ee4af0b162df60-1`） | ✅ 通过 |
| **V4** | **CLI 实测（DeepSeek）**：新工作区 `./target/debug/lx exec` 新建会话执行多段大文档 `write` 工具调用与回读核验 | `./target/debug/lx exec -C <tmp_ws> --json`（会话 `sess-18ee4afa2951d9a0-1`） | ✅ 通过 |

---

## 详细验证项

### V1：本地 HTTP/1.1 SSE 连续下发多帧 > 128 KiB Google 载荷与 `frame_bytes` 帧间归零

- **输入内容**：
  - 本地 `127.0.0.1` HTTP/1.1 `text/event-stream` 服务器按 `8192` 字节分块推送同一响应内的两条 SSE 帧：
    - 帧 1：`~150 KiB` UTF-8 中文正文（`DESIGN_ANALYSIS_中文段落` × 5,500），以空行结束；
    - 帧 2：`~129 KiB` Google `functionCall`（`name = "write"`, `path = "task.md"`, `content = "TASK_PART_B_中文内容"` × 5,500，`finishReason = "STOP"`），以空行结束。
- **验证步骤**：
  1. 执行 `rtk cargo test --test sse_max_frame_verify verify_v1_http_sse_accepts_multiple_over_64k_google_frames`；
  2. 通过 `lx_tui::chat::client::run_stream("google", ...)` 消费完整 HTTP SSE 流并收集 `ChatDelta::Part` 与 `ChatDelta::ToolInputEnded`；
  3. 断言终止状态、正文长度/内容与 `write` 工具 `arguments_json` 完整性。
- **期望结果**：
  - 不触发 `frame exceeds size limit`，`outcome.stop == StopReason::Complete`；
  - 帧 1 正文无损到达（`> 128 KiB`，包含 `DESIGN_ANALYSIS_中文段落`）；
  - 帧 2 经帧间 `frame_bytes` 归零后无损解析为 1 条 `ToolInputEnded`，包含 `task.md` 与 `TASK_PART_B_中文内容`。
- **实际结果**：✅ 通过（`0.06s` 内通过）。

---

### V2：本地 HTTP/1.1 SSE 单事件跨多行 `data:` 累计超 16 MiB 防 OOM 拒绝且不重试

- **输入内容**：
  - 本地 `127.0.0.1` HTTP/1.1 `text/event-stream` 服务器在**同一未闭合事件**内连续写入 17 行各 `1 MiB` 的 `data:` 行（无空行分隔，单行均远小于 16 MiB，但帧内累计 `> 16 MiB`），并统计服务端收到的 TCP 连接次数 `connections`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test sse_max_frame_verify verify_v2_http_sse_rejects_over_16m_multi_line_frame_without_retry`；
  2. 通过 `lx_tui::chat::client::run_stream("google", ...)` 消费该异常流；
  3. 断言返回的 `StopReason` 与服务端连接计数 `connections`。
- **期望结果**：
  - 累计跨过 `MAX_FRAME_BYTES`（16 MiB）时立即中止流并返回 `StopReason::Failed { code: "frame exceeds size limit" }`；
  - `connections == 1`（确认 `frame exceeds size limit` 保持非临时错误，绝不触发自动重试）。
- **实际结果**：✅ 通过。

---

### V3（CLI 实测 · DeepSeek）：新工作区新建会话核验 `MAX_FRAME_BYTES` 与 `frame_bytes` 实现

- **输入内容**：
  - 在 `.worktrees/fix-sse-max-frame-bytes` 中执行 `./target/debug/lx exec --json`，向默认 DeepSeek 模型提问：
    `Use the read tool to inspect MAX_FRAME_BYTES in src/chat/events.rs (lines 360-380) and frame_bytes in src/chat/sse/mod.rs (lines 20-125). Then reply concisely in 3 bullet points stating: (1) the exact value of MAX_FRAME_BYTES in MiB, (2) how SseParser tracks and resets frame_bytes, and (3) what business-layer constants still bound tool arguments and total text.`
- **验证步骤**：
  1. 在工作区构建最新二进制 `cargo build --bin lx`；
  2. 执行上述 `./target/debug/lx exec --json` 命令，观察新建会话事件流与最终答复。
- **期望结果**：
  - 成功在工作区隔离库创建新会话并完成并行 `read` 工具调用与流式 SSE 回复；
  - 模型准确答出：`MAX_FRAME_BYTES = 16 MiB`（`16,777,216` 字节）、`frame_bytes` 在 `feed`/`complete_line` 跨行累加并在空行与 `flush()` 归零、业务层上限仍为 `MAX_TOOL_ARGUMENTS_BYTES = 1 MiB` 与 `MAX_TOTAL_TEXT_BYTES = 2 MiB`。
- **实际结果**：✅ 通过。
  - 新建会话：`sess-18ee4af0b162df60-1`（`input_tokens = 54,074`，`cached_input_tokens = 23,040`，`output_tokens = 651`），并行完成 2 次 `read` 工具调用，3 点核验结论与代码逐行一致。

---

### V4（CLI 实测 · DeepSeek）：新工作区新建会话执行多段文档 `write` 工具调用与回读

- **输入内容**：
  - 在独立临时目录 `/private/var/folders/8p/m6b108k50m7d4xgb37c5dxnh0000gn/T/opencode/sse-verify-v4` 中执行 `./target/debug/lx exec -C "$TMP_WS" --json`，要求默认 DeepSeek 模型调用 `write` 工具创建包含 10 个编号技术章节（每节 3 句、总计 > 3 KB）的 `sse_write_check.md`，随后用 `read` 回读前 5 行并统计字节数与章节数。
- **验证步骤**：
  1. 清空并新建临时工作目录 `$TMP_WS`；
  2. 执行 `./target/debug/lx exec -C "$TMP_WS" --json "<prompt>"`；
  3. 宿主机执行 `wc -c "$TMP_WS/sse_write_check.md"` 复核落盘文件大小。
- **期望结果**：
  - 新建会话顺利完成长参数 `write` 流式工具调用、`read` 回读与校验，无 SSE 帧错误或截断；
  - 落盘文件存在且大于 3 KB，包含完整 10 个编号章节。
- **实际结果**：✅ 通过。
  - 新建会话：`sess-18ee4afa2951d9a0-1`（`input_tokens = 125,355`，`output_tokens = 4,155`）；
  - 宿主机 `wc -c` 实测 `sse_write_check.md` 为 **`6,318` 字节**，10 个编号章节每节严格 3 句，全程零错误。

---

## 静态门禁与合规复核

- `cargo fmt --check`：通过
- `rtk cargo test --lib chat::sse::`：`19 passed, 0 failed`
- `rtk cargo test --test sse_max_frame_verify`：`2 passed, 0 failed`
- `rtk cargo clippy --all-targets -- -D warnings`：`0 errors`
