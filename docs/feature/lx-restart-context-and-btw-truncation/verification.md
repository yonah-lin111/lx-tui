# 验证报告：`lx-restart-context-and-btw-truncation`

> 关联设计文档：`docs/feature/lx-restart-context-and-btw-truncation/design.md`
> 关联任务清单：`docs/feature/lx-restart-context-and-btw-truncation/task.md`
> 验证工作区：`.worktrees/lx-restart-context-and-btw-truncation`（分支 `fix/lx-restart-context-and-btw-truncation`）
> 隔离验证库：`~/.lx-t-dev/db/worktrees/lx-restart-context-and-btw-truncation-1e2a6cf9/lx.db`
> 实网默认模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（`openai-compatible`，`context_limit = 1,000,000`）
> 验证日期：2026-12-05
> 验证原则：全部 10 项验证均为**重新编写的跨模块集成测试（`tests/restart_context_btw_verify.rs`）与真实 DeepSeek CLI 端到端会话实测**，与 `src/` 内既有单元测试完全分离、不重复断言，完整覆盖本次全部改动面。

---

## 验证总览

| 编号 | 覆盖改动面 | 验证方式 | 结论 |
| --- | --- | --- | --- |
| **V1** | 根因 1 全链路：主会话 `complete` / `failed(timeout)` / 零产出 `failed(http 503)` / `interrupted` / `streaming` 混合轮次 + XML 属性转义 + 未终态工具排除 + `shrink_once` 原子收缩 + 四类协议编码 | 新增集成测试 `tests/restart_context_btw_verify.rs::verify_v1_db_multi_turn_failure_crash_and_transport_wire_roundtrip` | ✅ 通过 |
| **V2** | `/compact` 全链路：DB → `incremental` → `summary_request` → `commit_compact` → 下轮 `assemble`（含 `failed`/`interrupted` 标注、`model_output` 优先、`auto-cd:`/未终态/`streaming` 过滤） | 新增集成测试 `tests/restart_context_btw_verify.rs::verify_v2_db_compact_pipeline_with_failed_interrupted_and_next_turn_assemble` | ✅ 通过 |
| **V3** | 根因 2 全链路：80 工具高负载（>220K 字符）`/btw` 三档预算（1M 无损 / 32K Level 1 折叠旧工具保正文 / 2K Level 2 整条裁剪保 XML 与锚点）+ 多检查点父/子 QA 边界隔离防泄漏 | 新增集成测试 `tests/restart_context_btw_verify.rs::verify_v3_db_btw_80_tools_degradation_and_multi_checkpoint_qa_isolation` | ✅ 通过 |
| **V4** | 子会话 `failed` 轮次 DB 持久化 + 含特殊 XML 字符/换行的 `format_turn_failed_marker` 转义（两条真实子 Agent 上下文装配路径由 `src/event/chat/tests/subagent_failed_replay.rs` 与 `src/chat/agent/exec/tests/subagent_tests.rs` 同步覆盖含工具/部分正文失败轮） | 新增集成测试 `tests/restart_context_btw_verify.rs::verify_v4_db_subagent_failed_turn_and_xml_escaped_marker_roundtrip` + crate 内子 Agent 装配测试 | ✅ 通过 |
| **V5** | **CLI 实测（DeepSeek）**：主会话 `failed(timeout)` 轮次含已完成工具调用，跨重启 `exec resume` 续跑免重读且识别超时原因 | `./target/debug/lx exec` + `exec resume`（会话 `sess-18ee4626c0a895b0-0`） | ✅ 通过 |
| **V6** | **CLI 实测（DeepSeek）**：主会话崩溃恢复 `interrupted` 轮次，保留已完成工具且严格隔离未终态 `interrupted` 工具 | `./target/debug/lx exec` + `exec resume`（会话 `sess-18ee462ccab50970-0`） | ✅ 通过 |
| **V7** | **CLI 实测（DeepSeek）**：主会话零产出 `failed(http 503)` 决策轮恢复 + `streaming` 活跃轮次严格隔离 | `./target/debug/lx exec` + `exec resume`（会话 `sess-18ee463e4f4ddc50-0`） | ✅ 通过 |
| **V8** | **CLI 实测（DeepSeek）**：`lx session compact` 真实压缩含 `complete` + `failed(timeout)` + `interrupted` 轮次的会话并续跑召回 | `./target/debug/lx exec` + `lx session compact` + `exec resume`（会话 `sess-18ee464ad19e0160-0`） | ✅ 通过 |
| **V9** | **CLI 实测（DeepSeek）**：子 Agent 首轮 `failed(timeout)` 后经 `resume_agent` + `send_input` 恢复原始任务记忆与失败标记 | `./target/debug/lx exec` + `exec resume`（父会话 `sess-18ee46502e0acb90-0` / 子会话 `sess-18ee46509e3d5838-b`） | ✅ 通过 |
| **V10** | **实网 `/btw` 端到端实测（DeepSeek）**：直接读取本工作区隔离库中由 CLI 创建的 V5（失败轮）与 V8（压缩检查点）真实会话，装配 `<btw-context>` 并调用默认 DeepSeek 流式问答 | `tests/restart_context_btw_verify.rs::verify_v10_live_btw_deepseek_on_worktree_cli_sessions -- --ignored --nocapture` | ✅ 通过 |

---

## 详细验证项

### V1：多轮混合终态 DB 往返、原子收缩与四类协议编码（覆盖 `prompts.rs`、`context/mod.rs`、`context/replay.rs`）

- **输入内容**：
  - 内存 SQLite 库内同一会话连续写入 5 轮：
    - Turn 0（`complete`）：`V1_T0_BASELINE` → `V1_T0_ANSWER`；
    - Turn 1（`failed`，`error_code = "timeout <upstream> \"504\""`）：含 1 个 `completed` 工具（`call-t1-done`，`model_output = "READ_REPLAY_OK"`）、1 个仍在 `running` 的未终态工具（`call-t1-aborted`，`NEVER_REPLAY_T1.rs`）与部分正文 `V1_T1_PARTIAL`；
    - Turn 2（零产出 `failed`，`error_code = "http 503"`）：`parts` 与 `tools` 均为空，`user = "V1_T2_ZERO_OUTPUT_503"`；
    - Turn 3（`interrupted`）：含 1 个 `completed` `search` 工具（`call-t3-done`）与部分正文 `V1_T3_PARTIAL`；
    - Turn 4（`streaming`）：`V1_T4_STREAMING_EXCLUDED`（未封口）。
  - 当前草稿：`V1_CURRENT_FOLLOWUP`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test restart_context_btw_verify verify_v1_db_multi_turn_failure_crash_and_transport_wire_roundtrip`；
  2. 通过 `Database::load_chat_session` 读回持久化消息，调用 `assemble` 生成请求；
  3. 逐项校验 `request.items`：无空 `AssistantText("")`、无 `streaming` 轮、无未终态工具、工具对严格相邻、`<turn_failed reason="timeout &lt;upstream&gt; &quot;504&quot;">` / `<turn_failed reason="http 503">` / `<turn_aborted>` 均在位；
  4. 将 `assembly.request` 分别传入 `build_request("openai" | "openai-responses" | "anthropic" | "google", ...)`；
  5. 调用 `shrink_once(&assembly)` 检查最老轮整组移除结果。
- **期望结果**：
  - Turn 0–3 全部进入回放，Turn 4（`streaming`）与 `call-t1-aborted` 严格排除；
  - 零产出 Turn 2 不产生空 `AssistantText("")`，四类协议编码均返回 `Ok`；
  - `shrink_once` 整组淘汰 Turn 0 并保留 Turn 1 及其状态标记，无孤立工具结果。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V2：`/compact` 真实 DB 全链路与压缩后上下文衔接（覆盖 `src/chat/compact.rs`、`context/replay.rs`）

- **输入内容**：
  - 同一会话写入 4 轮：
    - Turn 0（`complete`）：`V2_CONSTRAINT_KEEP_SCHEMA_48`；
    - Turn 1（`failed`，`error_code = "timeout"`）：`V2_FAILED_DECISION`，附带 1 个带 `model_output = "MODIFIED_COMPACT_RS_CLEAN"` 和冗余 `diff: "RAW_UI_DIFF_V2"` 的 `completed` `edit` 工具、1 个 `auto-cd:call-edit-v2` 内部工具、1 个 `pending` 工具（`UNFINISHED_V2.rs`）；
    - Turn 2（`interrupted`）：`V2_INTERRUPTED_STEP`；
    - Turn 3（`streaming`）：`V2_STREAMING_NOT_COMPACTED`。
- **验证步骤**：
  1. 执行 `rtk cargo test --test restart_context_btw_verify verify_v2_db_compact_pipeline_with_failed_interrupted_and_next_turn_assemble`；
  2. 调用 `compact::incremental(&messages, None)` 与 `summary_request`；
  3. 调用 `Database::commit_compact` 提交摘要检查点，再以该检查点调用下一轮 `assemble`。
- **期望结果**：
  - `incremental` 纳入 6 条消息（Turn 0–2），排除 Turn 3（`streaming`）；
  - 转写包含 `### Assistant (failed: timeout)`、`### Assistant (interrupted)` 与 `MODIFIED_COMPACT_RS_CLEAN`，不包含 `RAW_UI_DIFF_V2`、`change_directory`、`UNFINISHED_V2.rs`；
  - `summary_request` 不携带工具定义；
  - 压缩后下一轮 `assemble` 注入摘要 `V2_COMPACTED_HANDOFF_SUMMARY` 与新问题，不再重复检查点之前的 Turn 0 原文。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V3：`/btw` 80 工具高负载三档预算降级与多检查点 QA 隔离（覆盖 `src/chat/btw.rs`、`src/chat/btw/reference.rs`）

- **输入内容**：
  - 同一主会话包含 3 轮 QA：
    - QA1：3,200 字符用户正文（`V3_QA1_USER_PROMPT_...`）+ 1,500 字符助手回复；
    - QA2（`failed`，`error_code = "timeout"`）：80 个各 2,000 字符 `model_output` 的 `completed` `read` 工具（总计 >165K 字符工具体）+ 部分正文 `V3_QA2_PARTIAL_BEFORE_TIMEOUT`；
    - QA3（当前锚点）：`V3_QA3_ANCHOR_CONTINUE`。
  - 额外向父会话提交一个覆盖到 QA3 结尾的 `active_checkpoint`（摘要内容 `V3_FUTURE_SUMMARY_COVERING_QA3`）。
- **验证步骤**：
  1. 执行 `rtk cargo test --test restart_context_btw_verify verify_v3_db_btw_80_tools_degradation_and_multi_checkpoint_qa_isolation`；
  2. 在无检查点时，分别以 `context_limit = Some(1_048_576)`、`Some(32_768)`、`Some(2_048)` 在 QA3 上调用 `assemble_btw_context`；
  3. 提交覆盖到 QA3 结尾的父会话检查点后，分别在 QA3 与 QA1 上调用 `assemble_btw_context`。
- **期望结果**：
  - `1M` 窗口：0 截断、0 降级，完整包含 QA1–QA3 与全部 80 个工具输出（`V3_TOOL_BODY_0_` 到 `V3_TOOL_BODY_79_`）及 `[status: failed (timeout)]`；
  - `32K` 窗口：触发 Level 1 工具折叠（出现 `[tool read completed]`，折叠 `V3_TOOL_BODY_0_`），但 **0 条消息被丢弃**（无 `<btw-context-truncated`），QA1–QA3 全部正文 100% 保留；
  - `2K` 极小窗口：触发 Level 2 整条消息边界裁剪，段内含 `<btw-context-truncated omitted-messages="..."/>`，`<btw-context>` 与 `<main-reference>` 开闭标签完整，且锚点 `V3_QA3_ANCHOR_CONTINUE` 保留；
  - 检查点隔离：QA3 命中 `V3_FUTURE_SUMMARY_COVERING_QA3`；回到 QA1 发起 `/btw` 时拒绝该检查点，绝不包含 `V3_FUTURE_SUMMARY_COVERING_QA3` 或 `V3_QA3_ANCHOR_CONTINUE`。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V4：子会话 `failed` 轮次 DB 持久化与特殊字符错误码 XML 转义（覆盖 `prompts.rs`、`context/replay.rs`）

- **输入内容**：
  - 内存 SQLite 中由父会话创建 `Explorer` 子会话（`V4_CHILD_ORIGINAL_TASK`），记录 1 个 `completed` `read` 工具（`CARGO_TOML_READ_OK`），以 `TurnOutcome::Failed { error_code: "rate_limit <429> & \"retry\"\nnow" }` 结束子轮。
- **验证步骤**：
  1. 执行 `rtk cargo test --test restart_context_btw_verify verify_v4_db_subagent_failed_turn_and_xml_escaped_marker_roundtrip`；
  2. 读回子会话持久化消息并装配下一轮上下文。
- **期望结果**：
  - 错误码严格转义为 `reason="rate_limit &lt;429&gt; &amp; &quot;retry&quot; now"`；
  - 子会话历史保留 `V4_CHILD_ORIGINAL_TASK`、`CARGO_TOML_READ_OK` 工具对与 `<turn_failed ...>` 标记。
- **实际结果**：✅ 通过（`1 passed, 0 failed`）。

---

### V5（CLI 实测 · DeepSeek）：主会话 `failed(timeout)` 轮次跨重启续跑

- **输入内容**：
  - Turn 0（新建会话）：`"Decision token: TOKEN-V5-FAILED-ALPHA. Please use the read tool to read lines 1 to 40 of src/chat/context/replay.rs and reply in one sentence naming the two pub(crate) functions you found."`
  - 模拟超时失败：在工作区隔离库中将 Turn 0 assistant 置为 `status='failed', error_code='timeout'`（保留已完成的 `read` 工具记录）。
  - Turn 1（`exec resume`）：`"Without calling any tools, answer concisely in 3 bullet points: (1) What decision token did I give you in the previous turn? (2) What file and two pub(crate) functions did you already read? (3) Did the previous turn complete or fail, and what was the reason?"`
- **验证步骤**：
  1. 在新工作区执行 `./target/debug/lx exec --json "<Turn 0>"`，记录会话 ID `sess-18ee4626c0a895b0-0`；
  2. 用 `sqlite3` 更新该会话 Turn 0 assistant 为 `failed` / `timeout`；
  3. 执行 `./target/debug/lx exec resume sess-18ee4626c0a895b0-0 --json "<Turn 1>"`。
- **期望结果**：
  - Turn 1 **零工具调用**（不重读 `src/chat/context/replay.rs`）；
  - 模型准确答出 `TOKEN-V5-FAILED-ALPHA`、已读文件 `src/chat/context/replay.rs` 1–40 行与 `is_replayable_assistant_status` / `turn_status_marker`，并明确指出上一轮因 `timeout` 失败且 `read` 工具已完成。
- **实际结果**：✅ 通过。
  - 会话：`sess-18ee4626c0a895b0-0`（模型 `cbcn/deepseek-v4.1-flash`，Turn 1 `input_tokens = 26,786`，0 次工具调用）。
  - 模型实测回复摘录：`Decision token: TOKEN-V5-FAILED-ALPHA`；`File read: src/chat/context/replay.rs lines 1-40`（精确引用 `line 33` 与 `line 37`）；`Outcome: the previous turn failed — reason: timeout; the read call itself had already completed, so nothing needs re-running.`

---

### V6（CLI 实测 · DeepSeek）：主会话崩溃恢复 `interrupted` 轮次与未终态工具隔离

- **输入内容**：
  - Turn 0（新建会话）：`"Decision token: TOKEN-V6-CRASH-BETA. Please use the read tool to read lines 1 to 25 of src/chat/btw/reference.rs and state the value of DEFAULT_REFERENCE_CHARS."`
  - 模拟崩溃恢复：在隔离库中将 Turn 0 assistant 置为 `status='interrupted'`，并向该消息插入一条未终态工具记录（`call_id='call_crashed_secret'`, `status='interrupted'`, `arguments_json='{"path":"DO_NOT_REPLAY_SECRET_FILE.txt"}'`）。
  - Turn 1（`exec resume`）：`"Without calling any tools, answer concisely in 4 bullet points: (1) What decision token did I give you? (2) What value did you read for DEFAULT_REFERENCE_CHARS? (3) Do you see any tool call or result referencing DO_NOT_REPLAY_SECRET_FILE.txt in your conversation history? (4) Was the previous turn interrupted before completion?"`
- **验证步骤**：
  1. 执行 `./target/debug/lx exec --json "<Turn 0>"`，记录会话 ID `sess-18ee462ccab50970-0`；
  2. 用 `sqlite3` 将 assistant 改为 `interrupted` 并插入 `interrupted` 工具行；
  3. 执行 `./target/debug/lx exec resume sess-18ee462ccab50970-0 --json "<Turn 1>"`。
- **期望结果**：
  - Turn 1 请求被 DeepSeek 正常接受（0 协议错误、0 工具调用）；
  - 模型准确回忆 `TOKEN-V6-CRASH-BETA` 与 `DEFAULT_REFERENCE_CHARS = 128 * 1024 = 131072`，明确确认历史中**不存在** `DO_NOT_REPLAY_SECRET_FILE.txt` 工具调用，并确认上一轮被中断（`<turn_aborted>`）。
- **实际结果**：✅ 通过。
  - 会话：`sess-18ee462ccab50970-0`（Turn 1 `input_tokens = 26,444`，`cached_input_tokens = 23,296`，0 次工具调用）。
  - 模型实测回复摘录：`Decision token: TOKEN-V6-CRASH-BETA`；`DEFAULT_REFERENCE_CHARS: 128 * 1024 = 131072`；`DO_NOT_REPLAY_SECRET_FILE.txt: No — nothing in the conversation history references that file`；`Previous turn: Yes, it was aborted; the read above had already completed`。

---

### V7（CLI 实测 · DeepSeek）：主会话零产出 `failed(http 503)` 恢复与 `streaming` 活跃轮隔离

- **输入内容**：
  - Turn 0（`complete`）：`"Baseline note: TOKEN-V7-BASE. Reply with exactly: BASELINE_ACK"`；
  - 隔离库注入 Turn 1（零产出 `failed`，`error_code='http 503'`，0 parts / 0 tools）：user `"Decision: TOKEN-V7-ZERO-OUTPUT-503 — use strict ASCII XML escaping"`；
  - 隔离库注入 Turn 2（活跃 `streaming`）：user `"LEAK_CHECK_STREAMING_USER_777"`，assistant `"LEAK_CHECK_STREAMING_ASST_777"`；
  - Turn 3（`exec resume`）：询问可见的 `TOKEN-V7-*` 决策、失败轮错误码，以及是否可见 `LEAK_CHECK_STREAMING_*`。
- **验证步骤**：
  1. 执行 `./target/debug/lx exec --json "<Turn 0>"`，记录会话 ID `sess-18ee463e4f4ddc50-0`；
  2. 用 `sqlite3` 事务写入 Turn 1（零产出 `failed`）与 Turn 2（`streaming`）；
  3. 执行 `./target/debug/lx exec resume sess-18ee463e4f4ddc50-0 --json "<Turn 3>"`。
- **期望结果**：
  - 零产出失败轮无空 assistant 气泡报错，DeepSeek 准确列出 `TOKEN-V7-BASE` 与 `TOKEN-V7-ZERO-OUTPUT-503`，指出失败原因为 `http 503` 且无助手产出，同时完全看不到 `LEAK_CHECK_STREAMING_USER_777` / `LEAK_CHECK_STREAMING_ASST_777`。
- **实际结果**：✅ 通过。
  - 会话：`sess-18ee463e4f4ddc50-0`（Turn 3 `input_tokens = 25,952`，`cached_input_tokens = 18,944`）。
  - 模型实测回复摘录：`TOKEN-V7-BASE` and `TOKEN-V7-ZERO-OUTPUT-503 (decision: use strict ASCII XML escaping)`；`Failed turn reason: http 503 (turn failed before completion; no assistant output was produced for it)`；`LEAK_CHECK strings: No — neither LEAK_CHECK_STREAMING_USER_777 nor LEAK_CHECK_STREAMING_ASST_777 appears`。

---

### V8（CLI 实测 · DeepSeek）：`lx session compact` 压缩含 `failed`/`interrupted` 轮次并续跑召回

- **输入内容**：
  - Turn 0（`complete`）：`"Architecture constraint: SCHEMA_VERSION must remain 48 (TOKEN-V8-COMPLETE). Reply with exactly: ACK_V8_T0"`；
  - 隔离库注入 Turn 1（`failed`，`error_code='timeout'`）：user `"Decision for Turn 1: adopt TOKEN-V8-FAILED-TIMEOUT and split replay.rs"`，附带 1 个 `completed` `edit` 工具（`model_output = "updated src/chat/context/replay.rs (+12 -3)"`，`diff = "SECRET_RAW_DIFF_MUST_NOT_APPEAR"`）与 1 个 `interrupted` `read` 工具（`NEVER_IN_COMPACT.rs`）；
  - 隔离库注入 Turn 2（`interrupted`）：user `"Decision for Turn 2: adopt TOKEN-V8-INTERRUPTED-CRASHTEST"`，assistant `"Interrupted while inspecting btw.rs."`。
- **验证步骤**：
  1. 执行 `./target/debug/lx exec --json "<Turn 0>"`，记录会话 ID `sess-18ee464ad19e0160-0`；
  2. 用 `sqlite3` 写入 Turn 1（`failed`）与 Turn 2（`interrupted`）；
  3. 执行 `./target/debug/lx session compact sess-18ee464ad19e0160-0 --json`；
  4. 执行 `./target/debug/lx exec resume sess-18ee464ad19e0160-0 --json "Without calling any tools, list all three TOKEN-V8-* tokens from the compacted context and state which turns failed or were interrupted."`。
- **期望结果**：
  - `lx session compact` 成功落盘检查点，覆盖范围 `start_sequence: 0, end_sequence: 5`；
  - 摘要包含全部三个 `TOKEN-V8-*` token、`+12 -3` 变更事实，明确标注 Turn 1 `failed (timeout)` 与 Turn 2 `interrupted`（不把未完成写成已完成），且不含 `SECRET_RAW_DIFF_MUST_NOT_APPEAR` 或 `NEVER_IN_COMPACT.rs`；
  - 随后 `exec resume` 准确从压缩摘要召回全部 3 个 token 与两轮未完成状态。
- **实际结果**：✅ 通过。
  - 检查点：`compact-18ee464d3b454888-1`（`start_sequence = 0, end_sequence = 5, model = deepseek-v4.1-flash`）。
  - 摘要实测明确写出：`The edit tool completed on src/chat/context/replay.rs, reporting +12 -3; however, the assistant turn was marked failed, so the split should not be assumed complete`、`Turn 1: timeout; ended failed before completion`、`Turn 2: interrupted during crash test; ended interrupted`。
  - 随后 `exec resume`（`input_tokens = 26,286`）完整准确召回 `TOKEN-V8-FAILED-TIMEOUT`、`TOKEN-V8-INTERRUPTED-CRASHTEST`、`TOKEN-V8-COMPLETE` 与两轮终态。

---

### V9（CLI 实测 · DeepSeek）：子 Agent `failed(timeout)` 轮次经 `resume_agent` + `send_input` 恢复

- **输入内容**：
  - Turn 0（主会话）：要求主 agent 调用 `spawn_agent(role="explorer", task_name="verif_exp", task="Remember token TOKEN-V9-SUBAGENT-FAIL. Read lines 1 to 25 of src/chat/agent/prompts.rs and report the name of the failed-turn marker function.")` 并 `wait_agent`。
  - 模拟子轮超时失败：在隔离库中将子会话 `sess-18ee46509e3d5838-b` 的 assistant 置为 `status='failed', error_code='timeout'`，并将 `agent_subagent.status` 置为 `'failed'`。
  - Turn 1（主会话 `exec resume`）：要求主 agent 调用 `resume_agent("/root/verif_exp")` + `send_input("/root/verif_exp", "Without calling any tools, tell me: (1) what TOKEN-V9-* token was in your original task, (2) what function name you found, and (3) did your previous turn fail and with what reason?")` + `wait_agent`。
- **验证步骤**：
  1. 执行 `./target/debug/lx exec --json "<Turn 0>"`，确认父会话 `sess-18ee46502e0acb90-0` 派生子会话 `sess-18ee46509e3d5838-b`（`sub-18ee46509e419240-f`）；
  2. 用 `sqlite3` 将子会话轮次与子 agent 状态置为 `failed` / `timeout`；
  3. 执行 `./target/debug/lx exec resume sess-18ee46502e0acb90-0 --json "<Turn 1>"`。
- **期望结果**：
  - `resume_agent`、`send_input`、`wait_agent` 全部成功；
  - 子 agent 在不重读文件的情况下准确复述原始任务 token `TOKEN-V9-SUBAGENT-FAIL`、函数名 `format_turn_failed_marker`，并识别上一轮携带 `<turn_failed reason="timeout">` 失败标记。
- **实际结果**：✅ 通过。
  - 子 agent 实测原文回复：`1. Original token: TOKEN-V9-SUBAGENT-FAIL`、`2. Function name: format_turn_failed_marker (src/chat/agent/prompts.rs:16)`、`3. Previous turn status: Yes, it failed with reason "timeout" (per the <turn_failed reason="timeout"> marker).`。

---

### V10（实网 `/btw` 端到端实测 · DeepSeek）：真实 CLI 会话上的 `/btw` 装配与 DeepSeek 回答验证

- **输入内容**：
  - 直接读取本工作区隔离库 `~/.lx-t-dev/db/worktrees/lx-restart-context-and-btw-truncation-1e2a6cf9/lx.db` 中的两条真实 CLI 会话：
    1. V5 会话 `sess-18ee4626c0a895b0-0`（含 `failed(timeout)` 首轮 + `resume` 次轮）：发起 `/btw` 提问 `"Without calling any tools, tell me: (1) how many user questions exist in the main conversation so far, (2) what TOKEN-V5-* token was mentioned in the first question, and (3) did the first assistant turn fail with timeout?"`；
    2. V8 会话 `sess-18ee464ad19e0160-0`（含生效 compact 检查点 `compact-18ee464d3b454888-1`）：发起 `/btw` 提问 `"Without calling any tools, list the TOKEN-V8-* tokens visible from the compacted main conversation summary."`。
- **验证步骤**：
  1. 执行 `VERIFY_DB=... VERIFY_WS=... VERIFY_V5_SID=sess-18ee4626c0a895b0-0 VERIFY_V8_SID=sess-18ee464ad19e0160-0 cargo test --test restart_context_btw_verify verify_v10_live_btw_deepseek_on_worktree_cli_sessions -- --ignored --nocapture`；
  2. 通过 `assemble_btw_context` 装配 `<btw-context>` 并经 `lx_tui::chat::client::run_stream` 发送到默认 DeepSeek 模型（`provider-alq374/cbcn/deepseek-v4.1-flash`，`context_limit = 1,000,000`）。
- **期望结果**：
  - V5 `/btw` 的 `<btw-context>` 无 `<btw-context-truncated`、包含 `TOKEN-V5-FAILED-ALPHA` 与 `[status: failed (timeout)]`，DeepSeek 准确数出主对话共 2 个用户提问、答出 `TOKEN-V5-FAILED-ALPHA` 并确认首轮 `failed (timeout)`；
  - V8 `/btw` 的 `<btw-context>` 包含 `<compact-summary ...>`，DeepSeek 准确列出全部 3 个 `TOKEN-V8-*` token。
- **实际结果**：✅ 通过（`1 passed, 0 failed`，耗时 `5.78s`）。
  - V10.1 DeepSeek 实测回复：`User questions in the main conversation: 2`、`TOKEN-V5-FAILED-ALPHA`、`Yes — it is marked failed (timeout), even though its read tool call had already completed.`；
  - V10.2 DeepSeek 实测回复：完整列出 `TOKEN-V8-FAILED-TIMEOUT`、`TOKEN-V8-INTERRUPTED-CRASHTEST`、`TOKEN-V8-COMPLETE`。

---

## 静态门禁与合规复核

- `cargo fmt --check`：通过
- `cargo clippy --test restart_context_btw_verify -- -D warnings`：0 errors
- `rtk cargo test --test restart_context_btw_verify`：`4 passed, 0 failed, 1 ignored`（`0.26s`）
- `verify_v10_live_btw_deepseek_on_worktree_cli_sessions -- --ignored --nocapture`：`1 passed, 0 failed`（`5.78s`）
