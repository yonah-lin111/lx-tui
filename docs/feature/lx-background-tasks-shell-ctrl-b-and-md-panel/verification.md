# 验证报告：`lx-background-tasks-shell-ctrl-b-and-md-panel`

- **验证工作区**：`.worktrees/lx-background-tasks-shell-ctrl-b-and-md-panel`（分支 `feat/lx-background-tasks-shell-ctrl-b-and-md-panel`）
- **验证二进制**：`./target/debug/lx-tui`
- **默认验证模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`
- **External 验证代理与模型**：`opencode v2.4.3`（`opencode-go/deepseek-v4.1-flash`）
- **新增独立端到端验证测试**：`src/event/chat/tests/background_tasks_verification.rs`（与既有单元测试完全独立，不重复）

---

## 验证项明细

### V1：Subagent 非阻塞后台运行、去 `wait_agent` 与等待期间用户即时提问（Live CLI）

- **输入内容**：
  1. 首轮提示词：`"Use spawn_agent with role explorer to inspect the first 5 lines of src/chat/background_result.rs. After spawning, do not wait or poll; briefly tell me the spawned agent_id and end your response."`
  2. 同会话追问：`"Quick user question while background work runs: what is 2 + 2? Answer in one short sentence."`
- **验证步骤**：
  1. 在新工作区执行 `./target/debug/lx-tui exec --json "<首轮提示词>"` 创建真实 session（默认 DeepSeek 模型）。
  2. 检查 JSON 事件流，确认 `spawn_agent` 立即完成返回，且全程未出现 `wait_agent` 调用。
  3. 对同一 session 执行 `./target/debug/lx-tui exec resume <SESSION_ID> --json "<追问>"`，验证等待期间用户输入可即时得到回答。
  4. 执行 `./target/debug/lx-tui session list` 核对工作区隔离 DB 中已持久化该 session 及模型快照。
- **期望结果**：
  1. 使用默认 `provider-alq374/cbcn/deepseek-v4.1-flash` 创建 session 并成功派发 `explorer` 子代理。
  2. 主轮不阻塞、不调用 `wait_agent`，简短告知 `agent_id` 后直接结束本轮。
  3. 同一 session 追问立刻返回 `"2 + 2 = 4."`，不受后台子代理阻塞。
- **实际结果**：
  - 创建会话 `sess-18ef881b5c0f95a8-1`（`provider-alq374/cbcn/deepseek-v4.1-flash#medium`），成功派发 `spawn_agent`（`agent_id: sub-18ef881bcf8ec8c8-11`，nickname `Turing`，role `explorer`），全程无 `wait_agent` 调用，主轮直接结束并告知用户。
  - `exec resume sess-18ef881b5c0f95a8-1` 立即回答 `"2 + 2 = 4."`（`output_tokens: 9`）。
- **结论**：**符合期望（PASS）**

---

### V2：Shell (`exec_command`) 前台等待完成与 `background: true` 后台运行（Live CLI）

- **输入内容**：
  - 提示词：`"Run two exec_command calls: (1) foreground command 'echo FG_VERIFY_OK'; (2) background command 'sleep 2 && echo BG_VERIFY_OK' with background=true. Do NOT call write_stdin. Report both outcomes briefly."`
- **验证步骤**：
  1. 在新工作区执行 `./target/debug/lx-tui exec --json "<提示词>"`（默认 DeepSeek 模型）。
  2. 检查 JSON 事件流中两条 `command_execution` 记录的状态、退出码与输出。
  3. 检查全程是否未调用 `write_stdin` 轮询。
- **期望结果**：
  1. 前台命令 `echo FG_VERIFY_OK` 同步等待完成，返回 `exit_code: 0` 与 `aggregated_output: "FG_VERIFY_OK\n"`。
  2. 后台命令 `sleep 2 && echo BG_VERIFY_OK`（`background: true`）被 `parse_exec_request` 正确接受并立即以 `status: "in_progress"` 返回，模型不调用 `write_stdin` 轮询，并告知用户完成后将自动通知。
- **实际结果**：
  - **首次实测发现真实缺陷**：`parse_exec_request` 与 `parse_exec_args_from` 遗漏 `"background"` 字段白名单，导致返回 `unknown argument 'background'`（会话 `sess-18ef881b6b79b0c8-0`）。
  - **修复提交**：`f576d83b`（`fix(shell): allow background parameter in parse_exec_request and parse_exec_args_from`）并重新编译后复测。
  - **复测结果（会话 `sess-18ef882fa5f57688-0`）**：
    - `echo FG_VERIFY_OK` -> `exit_code: 0`，`aggregated_output: "FG_VERIFY_OK\n"`，`status: "completed"`；
    - `sleep 2 && echo BG_VERIFY_OK`（`background: true`）-> 立即返回 `status: "in_progress"`，全程零 `write_stdin` 调用，模型明确回复“已启动，`process_state: running`，完成时会自动通知”。
- **结论**：**修复后完全符合期望（PASS）**

---

### V3：External Agent（`opencode` + DeepSeek）非阻塞契约与实机连通性（Live CLI + 场景测试）

- **输入内容**：
  1. Live CLI：`opencode run -m opencode-go/deepseek-v4.1-flash "Reply with exactly: EXTERNAL_OPENCODE_DEEPSEEK_OK"`
  2. `hybrid_agent` 工具参数：
     - `{"action":"spawn","agent":"opencode","title":"Verify deepseek external","task":"Reply OK","model":"opencode-go/deepseek-v4.1-flash"}`
     - `{"action":"wait","targets":["ext-1"]}`
- **验证步骤**：
  1. 执行 `which opencode && opencode --version` 确认本机外部代理可用。
  2. 使用 `opencode` 调用 `opencode-go/deepseek-v4.1-flash` 验证外部代理模型实机可用。
  3. 运行 `verify_v7_external_opencode_deepseek_spawn_and_wait_rejection`，验证 `hybrid_agent(spawn)` 对 `opencode` + `deepseek` 解析成功，且 `hybrid_agent(action="wait")` 被拒绝并返回 `<background-result kind="external">` 引导文案。
- **期望结果**：
  1. `opencode` 使用 `deepseek-v4.1-flash` 正常返回 `EXTERNAL_OPENCODE_DEEPSEEK_OK`。
  2. `hybrid_agent(spawn)` 正确解析为 `HybridOp::Spawn`，`hybrid_agent(action="wait")` 返回包含 `no longer available` 与 `<background-result kind="external">` 的英文错误。
- **实际结果**：
  - `opencode v2.4.3` 返回 `> build · deepseek-v4.1-flash` / `EXTERNAL_OPENCODE_DEEPSEEK_OK`。
  - `verify_v7_external_opencode_deepseek_spawn_and_wait_rejection` 通过。
- **结论**：**符合期望（PASS）**

---

### V4：`Ctrl+B` 手动切后台快捷键（Agent `exec_command` + 用户 `!cmd`）（端到端场景测试）

- **输入内容**：
  - 在 `lx` 窗格内同时存在：
    1. 正在前台运行的 Agent `exec_command` 工具调用（`call-v4`，`ToolStatus::Running`）；
    2. 正在前台运行的用户 `!sleep 30` 命令（`shell-v4`，`ProcessStateView::Running`，`backgrounded: false`）。
  - 触发按键动作：`LxInput::BackgroundShell`（由 `Ctrl+B` 映射）。
  - 随后投递一条新的 `!cmd` 输出快照（`revision: 2`，`output: "tick\n"`）。
- **验证步骤**：
  1. 执行 `verify_v4_ctrl_b_backgrounds_agent_exec_and_user_shell_unblocking_queue`。
  2. 断言按键前 `has_running_shell() == true` 且 `has_running_exec_command() == true`。
  3. 派发 `apply_lx_input(&mut state, LxInput::BackgroundShell)`。
  4. 断言效应队列发出 `Effect::BackgroundRunningShell { pane }`、`has_running_shell()` 立刻变为 `false`（解除阻塞）、反馈 toast 落在 `pane.lx.toast` 而全局 `state.toast` 为空。
  5. 投递后续 `apply_user_shell_snapshot`，断言 `backgrounded = true` 被保留，不会回退为阻塞态。
- **期望结果**：
  - 一次 `Ctrl+B` 同时切后台 Agent `exec_command`（发效应由 `ProcessManager` 唤醒前台等待且不杀进程）与用户 `!cmd`（立即解除队列阻塞），toast 严格限定在 lx 窗格内，后续输出快照不覆盖后台标记。
- **实际结果**：`verify_v4_ctrl_b_backgrounds_agent_exec_and_user_shell_unblocking_queue` 通过。
- **结论**：**符合期望（PASS）**

---

### V5：后台运行期间模型名与统计栏显示 + 多汇报合并投递（端到端场景测试）

- **输入内容**：
  - 已完成一轮主回复（`model_label: "P / M"`，`input_tokens: 1200`，`output_tokens: 45`，`duration_ms: 1100`），同时挂载一个正在运行的子 agent（`sub-v5`，nickname `Euler`，`status: "running"`）。
  - 随后入队两条后台 Shell 完成汇报（`sh_301`: `cargo check`，`sh_302`: `cargo test --lib`）。
- **验证步骤**：
  1. 执行 `verify_v5_mixed_reports_steer_and_stats_bar_visible_while_background_running`。
  2. 渲染历史区到 `Buffer`，检查主回复下方是否渲染了 `P / M` 与 `1.2k in`。
  3. 调用 `background_reports::drain_if_idle`，检查两条后台汇报是否合并进同一条历史消息的 `reports`（2 张 `BackgroundResultKind::Shell` 折叠卡）。
- **期望结果**：
  1. 即使子 agent 仍在后台运行，已完成消息下方依然完整显示模型名称 `P / M` 与数据统计栏 `1.2k in`（对齐 `opencode-v2`）。
  2. 多条后台汇报合并为单批投递，不分裂为多次唤醒。
- **实际结果**：`verify_v5_mixed_reports_steer_and_stats_bar_visible_while_background_running` 通过。
- **结论**：**符合期望（PASS）**

---

### V6：`lx` 输入框 Markdown 命令面板全宽无边框样式与鼠标交互闭环（端到端场景测试）

- **输入内容**：
  - 在 `96x28` 的 `lx` 窗格输入框输入 `#` 触发 Markdown 命令面板；
  - 依次执行鼠标悬停 `index = 2`、鼠标滚轮向下滚动 `delta = 1`、鼠标点击采纳 `index = 1`（`Heading 2`）。
- **验证步骤**：
  1. 执行 `verify_v6_lx_markdown_command_panel_full_width_and_mouse_interaction`。
  2. 获取 `input_rect` 与 `block_panel_layout`，断言 `panel.rect.width == input.width`、`panel.rect.x == input.x`、`panel.rect.bottom() == input.y`。
  3. 依次调用 `hover_lx_panel`、`scroll_lx_panel`、`select_lx_panel`，检查高亮更新、滚轮不丢高亮、点击后输入框写入 `"## "` 且面板关闭。
- **期望结果**：
  - Markdown 命令面板宽度拉满至输入框最大宽度、紧贴输入框上沿、风格对齐 `@` / `/` 无边框顶部蓝线面板，且鼠标悬停、滚轮与点击采纳完整可用。
- **实际结果**：`verify_v6_lx_markdown_command_panel_full_width_and_mouse_interaction` 通过。
- **结论**：**符合期望（PASS）**

---

### V8：Subagent & External ACP 统一 `delivery: "steer" | "queue" | "interrupt"` 与工具边界软切换（端到端场景测试）

- **输入内容**：
  - `send_input`：`{"target":"sub-1","message":"focus on tests","delivery":"steer"}`、`{"target":"sub-1","message":"stop and pivot","delivery":"interrupt"}`、冲突组合 `{"delivery":"steer","interrupt":true}`；
  - `hybrid_agent(action="send")`：`{"action":"send","target":"ext-1","message":"check edge cases","delivery":"steer"}`、`{"action":"send","target":"ext-1","message":"next turn","delivery":"queue"}`、冲突组合 `{"delivery":"steer","interrupt":true}`。
- **验证步骤**：
  1. 执行 `verify_v8_unified_delivery_mode_parsing_for_subagent_and_external`。
  2. 验证 `delivery: "steer"` 分别映射为 `SubagentOp::SteerInput`（运行中压入 `run.chat.pending_steers` 由 `deliver_child` 在下一 step 边界无损注入）与 `HybridOp::Steer`（有在途工具时暂存 `pending_steers`，待 `ToolCallUpdate` 终态边界一到即 `session/cancel` + 续发 `session/prompt`；无在途工具时立即软切换且保留 `queued_messages`）。
  3. 验证非法冲突组合（如 `delivery: "steer"` 与 `interrupt: true`）在解析层直接拒绝。
- **期望结果**：
  - Subagent 与 External ACP 暴露统一的 `delivery: "steer" | "queue" | "interrupt"` 契约，兼容旧 `interrupt: bool`，冲突组合给出清晰英文错误。
- **实际结果**：`verify_v8_unified_delivery_mode_parsing_for_subagent_and_external` 通过，`cargo clippy --all-targets -- -D warnings` 0 errors。
- **结论**：**符合期望（PASS）**

---

## 总结

| 验证项 | 类型 | 覆盖范围 | 结果 |
|---|---|---|---|
| V1 | Live CLI（默认 DeepSeek） | Subagent 非阻塞后台派发、去 `wait_agent`、等待期间用户即时提问回答 | **PASS** |
| V2 | Live CLI（默认 DeepSeek） | `exec_command` 前台完成 + `background: true` 后台运行（并现场捕获修复 `parse_exec_request` 缺 `background` 白名单） | **PASS** |
| V3 | Live CLI + 场景测试（`opencode` DeepSeek） | External `opencode` DeepSeek 连通性、`hybrid_agent(spawn)` 正常与 `wait` 拒绝引导 | **PASS** |
| V4 | 端到端场景测试 | `Ctrl+B` 同时切后台 Agent `exec_command` 与用户 `!cmd`、解除阻塞、lx 窗格内 toast、快照保活 | **PASS** |
| V5 | 端到端场景测试 | 后台运行期间消息下方显示模型名与统计栏 + 多汇报合并投递 | **PASS** |
| V6 | 端到端场景测试 | `lx` Markdown 命令面板全宽最大宽度、无边框对齐 `@`/`/`、鼠标悬停/滚轮/点击闭环 | **PASS** |
| V8 | 端到端场景测试 | Subagent & External ACP 统一 `delivery: "steer" \| "queue" \| "interrupt"` 与工具边界软切换 | **PASS** |

**总体结论**：全部 7 项验证（Live CLI + 独立端到端场景测试）均 **100% 符合期望**；所有测试及 `cargo clippy --all-targets -- -D warnings` 均无错误。
