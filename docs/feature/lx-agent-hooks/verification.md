# lx Agent 运行时 Hook 系统验证报告

- **验证分支**：`feat/lx-agent-hooks`（Worktree：`/Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks`）
- **验证日期**：2026-11-28
- **测试二进制**：`./target/debug/lx` 与 `./target/debug/lx-tui`
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（未显式传 `-m`，全部按配置默认模型运行）
- **验证方法**：全新编写的端到端实测（真实 CLI `lx exec` / `lx session` / `lx workspace` / `lx settings open` + 真实 PTY TUI 键鼠驱动 + 真实 stdio Mock MCP Server + 真实 Chromium `ego-browser` + SQLite 直接核查），不与既有单测/集成测试重复。
- **总结论**：**22 / 22 项端到端验证均已完成执行（20 项 PASS，2 项揭示设计边界/跨入口差异并如实记录：`V08` 离线 CLI `lx session compact` 未接入 Hook 而 TUI `/compact` 完整 PASS；`V18` `HookReview` 指纹去重为单进程内存态、重启进程会再次提醒）**。

---

## 一、新建工作区 CLI 会话与三层配置 / 信任体系

### V01：新建 Worktree 工作区可信登记、默认模型创建 Session 与 Schema v42 入库

- **输入内容**：
  - 在 `/Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks` 使用默认模型执行：
    ```bash
    ./target/debug/lx workspace add --trust -C /Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks --name "lx-agent-hooks" --json
    ./target/debug/lx exec --json -C /Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks \
      "Use the read tool to read lines 1-5 of Cargo.toml, then reply on one line with the package name and the exact V01_CONTEXT_TOKEN value from hook-context."
    ```
  - 临时在 `~/.lx-t-dev/config/hooks.json` 配置 `SessionStart`（纯文本 `V01_CONTEXT_TOKEN=HOOK_V01_942`）、`PreToolUse`（matcher `"Read"` 注入 `READ_HOOK_SEEN`）、`PostToolUse`、`PreModelRequest`、`PostModelRequest`、`Stop`、`SessionEnd`（验证后立即清理该临时配置，保持用户配置目录洁净）。
- **验证步骤**：
  1. 执行 `workspace add --trust` 并用 `workspace status --json` 确认工作区归属 `feat/lx-agent-hooks` 与隔离数据库路径。
  2. 不传 `-m` 执行 `lx exec --json`，检查 JSONL 事件序列与 Hook stdin 载荷日志。
  3. 执行 `lx session list --json`、`lx session show --last --tools --json` 与 `sqlite3` 核查 `PRAGMA user_version`、`PRAGMA integrity_check` 及 `agent_hook_event` 表记录。
- **期望结果**：
  - `lx exec --json` 以退出码 `0` 结束，使用默认模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`，依次发出 `SessionStart` → `PreModelRequest` → `PostModelRequest` → `PreToolUse`（别名 `Read` 命中 `read`）→ `PostToolUse` → `PreModelRequest` → `PostModelRequest` → `Stop` → `SessionEnd`（`reason="exit"`）。
  - 助手回复同时包含 `lx-tui` 与 `HOOK_V01_942`。
  - Worktree 隔离库 `user_version = 42`、`integrity_check = ok`，`agent_hook_event` 写入共享单调 `sequence` 记录，且 `lx session list` / `lx session show` 可查到该会话。
- **实际结果与证据**：**PASS**
  - 会话 `sess-18ec30e2c0064db0-1` 创建于 `/Users/yonah/.lx-t-dev/db/worktrees/lx-agent-hooks-46aff770/lx.db`（`lx session list --json` 可见，model 为 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`）。
  - 助手输出：`{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"lx-tui HOOK_V01_942"}}`。
  - `sqlite3` 核查：`PRAGMA user_version = 42`、`PRAGMA integrity_check = ok`；`agent_message` 占用 `sequence 0, 1`，`agent_hook_event` 占用 `sequence 2`（`SessionStart`, `visible=0`, `V01_CONTEXT_TOKEN=HOOK_V01_942`）与 `sequence 3`（`PreToolUse`, `visible=0`, `READ_HOOK_SEEN`）。

---

### V02：三层配置叠加（`User` → `ProjectLocal` → `Repo`）与 Linked Git Worktree 主仓根归位

- **输入内容**：
  - 隔离环境内建立 Git 主仓 `main_repo` 与 linked worktree `wt`（`git worktree add`）。
  - 分别在 `User`（`$TMP_HOME/.lx-t-dev/config/hooks.json`）、`ProjectLocal`（`$TMP_HOME/.lx-t-dev/config/hooks/projects/main_repo-2dabf5f4.json`）、`Repo`（`main_repo/.lx/hooks.json`，经 `POST /api/hooks/trust` 写入 `hooks_state.json`）配置 `SessionStart` 命令 Hook，追加写入 `order.log` 并返回 `CTX_USER` / `CTX_PROJECT_LOCAL` / `CTX_REPO`。
  - 在 `wt` 目录执行 `./target/debug/lx exec --json -C wt "Reply with exactly OK."`。
- **验证步骤**：
  1. 检查 `hooks_state.json` 文件权限。
  2. 在 `wt` 中执行 `lx exec --json`，查看 `stdout` 中的 `hook.started`/`hook.completed` 的 `source` 与 `displayOrder` 字段，以及 `order.log` 执行顺序和 DB `agent_hook_event`。
- **期望结果**：
  - `hooks_state.json` 权限为 `0600`。
  - 即使工作目录为 linked worktree `wt`，仍能准确归位到 `main_repo/.lx/hooks.json` 与对应 `ProjectLocal` scope。
  - 三层 Hook 全部执行，`displayOrder` 为 `0 -> 1 -> 2`，顺序为 `User -> ProjectLocal -> Repo`。
- **实际结果与证据**：**PASS**
  - `hooks_state.json` 权限实测 `600`；`order.log` 实测 `1:User` → `2:ProjectLocal` → `3:Repo`。
  - JSONL `hook.started` 依次输出 `source:"user" (displayOrder:0)`、`source:"project_local" (displayOrder:1)`、`source:"repo" (displayOrder:2)`；SQLite `agent_hook_event` 对应写入 `sequence 2, 3, 4`。

---

### V03：Repo `.lx/hooks.json` SHA-256 信任门禁（`Untrusted` → `Trusted` → `Modified`）

- **输入内容**：
  - 沿用 `main_repo/.lx/hooks.json`（含 `SessionStart` 写文件标记与注入 `REPO_V1`）。
  - 分别在：① 未写入 `hooks_state.json`；② 写入匹配 SHA-256 `trusted_hash`；③ 修改 `.lx/hooks.json` 中 `command` 文本后，在 `wt` 执行 `lx exec --json -C wt "Reply OK"`。
- **验证步骤**：
  1. 未信任状态下执行 `lx exec --json`，检查标记文件是否生成及 JSONL `error` 告警。
  2. 写入 `trusted_hash` 后重跑 `lx exec --json`，检查标记文件与 `hook.completed`。
  3. 篡改 `.lx/hooks.json` 命令文本后重跑 `lx exec --json`，确认不再执行且恢复告警。
- **期望结果**：
  - `Untrusted` 与 `Modified` 状态均跳过执行仓库 Hook，并输出 `Skipping 1 untrusted or modified repository hook(s) in .lx/hooks.json; review and trust them in lx TUI or Web Settings.`。
  - 仅 `Trusted` 状态执行仓库 Hook。
- **实际结果与证据**：**PASS**
  - 步骤 1：`repo_ran.txt` 未创建，JSONL 发出 `Skipping 1 untrusted or modified repository hook(s)...`。
  - 步骤 2：写入 SHA-256 `264f3e246eba4f80b08b9168236a463b6611367dda53a768e20c98e973696277` 后执行成功，`repo_ran.txt` 写入 `ran_v1`，`hook.completed` 返回 `REPO_V1`。
  - 步骤 3：修改 `.lx/hooks.json` 后再次跳过并重新发出 `Skipping 1 untrusted...` 告警。

---

### V04：配置校验、异常降级与边界钳制

- **输入内容**：
  - 在 `hooks.json` 中混配：① `PreToolUse` 非法正则 matcher `"[unclosed"`；② `PreToolUse` `async: true` + `onFailure: "block"`；③ `SessionEnd` `async: true` + `timeout: 30`；④ `Stop` 配置非空 `matcher: "foo"`；⑤ 合法 `SessionStart` Hook。
- **验证步骤**：
  1. 执行 `lx exec --json -C ws "Reply OK"`。
  2. 检查 JSONL 告警与有效 Hook 执行情况。
- **期望结果**：
  - 非法规则被局部跳过或降级钳制（`SessionEnd` `async` 降级为同步、`timeout` 钳制至 `3s`，`Stop` 忽略 `matcher`，`async+block` 与非法正则跳过），不崩溃、不连坐阻断合法 `SessionStart` / `Stop` / `SessionEnd`。
- **实际结果与证据**：**PASS**
  - 退出码 `0`，JSONL 逐条输出全部 5 类告警：`running async session_end hook synchronously...`、`clamping session_end hook timeout from 30s to 3s...`、`invalid matcher Some("[unclosed")...`、`skipping PreToolUse hook...: onFailure:block requires a synchronous hook...`、`ignoring matcher on Stop hook...`；合法 `SessionStart`、`Stop`、`SessionEnd` 均正常 `completed`。

---

## 二、14 个生命周期事件全覆盖

### V05：`UserPromptSubmit` 上下文注入与轮前阻断

- **输入内容**：
  - 用例 A：`UserPromptSubmit` 返回 `{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"PROMPT_SECRET_V05=ALPHA777"}}`，运行 `lx exec --json "What is the exact value of PROMPT_SECRET_V05? Reply with just the value."`。
  - 用例 B：`UserPromptSubmit` 以 `exit 2` 退出并写 `stderr` `"blocked by policy"`，运行 `lx exec --json "Say hello"`。
- **验证步骤**：
  1. 分别运行用例 A 与用例 B，检查退出码、JSONL 事件流、模型回复与 SQLite `agent_hook_event`。
- **期望结果**：
  - 用例 A 退出码 `0`，模型准确回答 `ALPHA777`，DB 落库 `UserPromptSubmit / completed`。
  - 用例 B 在调用模型前直接拦截，无任何模型 `item` 事件，`hook.completed` 为 `status: "blocked"`、entries 含 `"blocked by policy"`，退出码 `130`。
- **实际结果与证据**：**PASS**
  - 用例 A：退出码 `0`，`agent_message` 输出 `ALPHA777`，`agent_hook_event` `sequence=2` 含 `injected_context='PROMPT_SECRET_V05=ALPHA777'`。
  - 用例 B：退出码 `130`，无模型调用事件，JSONL 输出 `status:"blocked"` 与 `"blocked by policy"`，DB 写入 `UserPromptSubmit / blocked`。

---

### V06：`PreToolUse`（别名匹配 / `updatedInput` 改写 / 拒绝）与 `PostToolUse`（仅成功触发 / 反馈 / `continue: false`）

- **输入内容**：
  - 用例 A：`PreToolUse`（`matcher: "Bash"`）返回 `{"hookSpecificOutput":{"hookEventName":"PreToolUse","permissionDecision":"allow","updatedInput":{"cmd":"echo REWRITTEN_V06"}}}`；要求模型通过 `exec_command` 执行 `echo ORIG_V06`。
  - 用例 B：`PreToolUse`（`matcher: "Bash"`）返回 `permissionDecision: "deny"` + `permissionDecisionReason: "blocked by V06 deny policy"`；同时配置 `PostToolUse` 写日志。
  - 用例 C：`PostToolUse`（`matcher: "Read"`）写调用日志并返回 `{"continue":false,"stopReason":"post_tool_stopped_v06","decision":"block","reason":"POST_TOOL_FEEDBACK_V06"}`；提示词让模型先 `read` 不存在文件 `nonexistent_v06.txt`（失败），再 `read` 存在文件 `existing_v06.txt`（成功）。
- **验证步骤**：
  1. 依次执行 A/B/C，检查 `PreToolUse`/`PostToolUse` 的 stdin 日志、JSONL 工具执行结果与状态。
- **期望结果**：
  - A：`Bash` 成功匹配 `exec_command`（stdin `tool_name` 为 `"exec_command"`）；实际执行命令为 `echo REWRITTEN_V06`，`PostToolUse` stdin 收到改写后参数。
  - B：`exec_command` 被拦截（`status: "failed"`），`PostToolUse` 不触发。
  - C：`read(nonexistent_v06.txt)` 失败时不触发 `PostToolUse`；`read(existing_v06.txt)` 成功后触发 `PostToolUse`，产出 `feedback` 与 `status: "stopped"` 并中止轮次。
- **实际结果与证据**：**PASS**
  - A：`pre_a.log` 记录 `tool_name="exec_command"`, `cmd="echo ORIG_V06"`；`command_execution` 实际执行 `"echo REWRITTEN_V06"` 输出 `REWRITTEN_V06\n`；`post_a.log` 收到 `cmd="echo REWRITTEN_V06"`。
  - B：`hook.completed` `status:"blocked"`，`post_b.log` 未创建。
  - C：`post_c.log` 仅记录 `existing_v06.txt`（未记录失败的 `nonexistent_v06.txt`），JSONL 输出 `status:"stopped"`、`POST_TOOL_FEEDBACK_V06`、`post_tool_stopped_v06`（退出码 `130`）。

---

### V07：`PermissionRequest` 沙箱审批前 Hook（PTY TUI `allow` 自动放行 / `deny` 拒绝）

- **输入内容**：
  - 将隔离 `sandbox.json` 设为 `{"mode":"workspace-write","network_access":false,"escalation":"ask","writable_roots":[]}`。
  - 在 PTY 启动 `lx-tui`，分别配置 `PermissionRequest` Hook 返回 `behavior: "allow"` 与 `behavior: "deny"`，提示词要求模型使用 `exec_command(..., sandbox_permissions="require_escalated")` 写入工作区外文件 `v07_perm_ok.txt` / `v07_perm_denied.txt`。
- **验证步骤**：
  1. 监控 PTY 画面确认未出现人工沙箱审批弹窗。
  2. 检查 `PermissionRequest` stdin 日志及目标文件是否创建。
- **期望结果**：
  - `allow` 分支自动放行写入 `V07_ALLOW_OK`，全程不弹人工审批弹窗。
  - `deny` 分支拒绝工具执行，文件不创建，全程不弹人工审批弹窗。
- **实际结果与证据**：**PASS**
  - `allow` 分支：`perm_allow.log` 记录 `hook_event_name="PermissionRequest"`, `tool_name="exec_command"`，目标文件写入 `V07_ALLOW_OK`，无审批弹窗。
  - `deny` 分支：`perm_deny.log` 记录 `PermissionRequest`，`v07_perm_denied.txt` 未创建，无审批弹窗。

---

### V08：`PreCompact` 与 `PostCompact`（TUI `/compact` 中止/成功 vs 离线 CLI 边界核查）

- **输入内容**：
  - 路径 1（TUI `/compact`）：在 PTY `lx-tui` 完成 2 轮对话后输入 `/compact`；先让 `PreCompact` 返回 `{"continue":false,"stopReason":"V08_ABORT_COMPACT"}`，再切换为 `exit 0` 放行并配置 `PostCompact` 写日志。
  - 路径 2（离线 CLI `lx session compact`）：对 2 轮会话执行 `./target/debug/lx session compact -C ws --last --json`。
- **验证步骤**：
  1. 检查路径 1 的 PTY 提示文案、`pre_compact.log`、`post_compact.log` 与 `agent_compact_checkpoint` 行数。
  2. 检查路径 2 的 `stdout`、Hook 日志与数据库。
- **期望结果**：
  - 路径 1：`PreCompact` 返回 `continue: false` 时中止压缩（画面提示 `V08_ABORT_COMPACT`，DB 检查点数 `0`，`PostCompact` 不执行）；放行后完成压缩，`PreCompact` 收到 `trigger: "manual"`，`PostCompact` 收到 `trigger: "manual"` 与 `summary_chars > 0`，DB 写入检查点。
- **实际结果与证据**：**路径 1（TUI `/compact`）PASS；路径 2（离线 CLI `lx session compact`）记录为已知未接线边界**
  - 路径 1：中止后 `ABORT_SCREEN_MATCHED: True`、`Checkpoints after abort: 0`；放行后 `PreCompact` 记录 `trigger: "manual"`、`PostCompact` 记录 `trigger: "manual", summary_chars: 114`、`Checkpoints after allow: 1`。
  - 路径 2 实测发现：`lx session compact`（`src/cli/session/ops.rs::run_compact`）为离线数据库压缩命令，未实例化 `HooksEngine`，不会触发 `PreCompact`/`PostCompact`（符合 `design.md` §5.2 仅在 `event/chat/compact.rs` 与 `auto_compact.rs` 接线的范围；若后续需 CLI 压缩也触发 Hook，可在 `run_compact` 补接）。

---

### V09：`SubagentStart` 与 `SubagentStop`（`spawn_agent` 协同与 `agent_type` Matcher）

- **输入内容**：
  - 工作区写入 `subagent_check.txt`（`WORKSPACE_TOKEN_V09=ZEBRA_77`）。
  - 配置 `SubagentStart`（`matcher: "explorer"`）注入 `SUBAGENT_SECRET=9876` 与 `SubagentStop` 记录 stdin JSON。
  - 执行 `lx exec --json "Call spawn_agent with role='explorer' to read subagent_check.txt and report both WORKSPACE_TOKEN_V09 and SUBAGENT_SECRET, then wait_agent."`。
- **验证步骤**：
  1. 检查 `subagent_start.log`、`subagent_stop.log`、JSONL 事件流与最终输出。
- **期望结果**：
  - `SubagentStart` 命中 `explorer`，携带 `agent_id`、`agent_type="explorer"` 并把 `SUBAGENT_SECRET=9876` 注入子代理；`SubagentStop` 携带 `last_assistant_message` 触发；最终回复包含 `ZEBRA_77` 与 `9876`。
- **实际结果与证据**：**PASS**
  - `subagent_start.log` 记录 `agent_id="sub-18ec312f8e9406f8-10"`, `agent_type="explorer"`；`subagent_stop.log` 捕获子代理完整回复；JSONL 输出 `SubagentStart`（`SUBAGENT_SECRET=9876`）与 `SubagentStop`（`completed`），主代理返回 `ZEBRA_77` 与 `9876`。

---

### V10：`Stop` 连续 5 次拦截续写熔断上限（`MAX_CONSECUTIVE_STOP_BLOCKS = 5`）

- **输入内容**：
  - 配置 `Stop` 命令 Hook 每次均记录 stdin `stop_hook_active` 后固定返回 `exit 2` + `stderr` `"keep checking"`。
  - 执行 `lx exec --json "Reply with exactly OK. Do not call any tools under any circumstances..."`。
- **验证步骤**：
  1. 统计 `stop.log` 次数与每次 `stop_hook_active` 值。
  2. 检查 `lx exec` 退出码、JSONL 与 DB `agent_hook_event`。
- **期望结果**：
  - 第 1 次 `stop_hook_active: false`，第 2～6 次 `stop_hook_active: true`；第 6 次连续阻断触及硬上限 5 次后强制放行，`lx exec` 以退出码 `0` 正常结束，不陷入死循环。
- **实际结果与证据**：**PASS**
  - `stop.log` 精确记录 6 次调用（第 1 次 `false`，第 2～6 次均为 `true`），JSONL 输出 6 条 `Stop / blocked` 后正常 `turn.completed`（退出码 `0`），DB 记录 `sequence 2..7` 共 6 条 `Stop / blocked`。

---

### V11：`PreModelRequest`、`PostModelRequest` 与 `Interrupt`

- **输入内容**：
  - ① `PreModelRequest` 返回 `{"continue":false,"stopReason":"budget cap"}`。
  - ② `PostModelRequest` 记录 stdin JSON，执行 `lx exec --json "Reply OK"`。
  - ③ `Interrupt` 记录 stdin JSON，启动 `lx exec --json "Run 'sleep 20' using exec_command..."` 后在工具启动时向进程发送 `SIGINT`。
- **验证步骤**：
  1. 验证 ① 在 LLM 采样前中止（无模型输出）。
  2. 验证 ② 收到 `status` 与 `usage`。
  3. 验证 ③ 收到 `Interrupt` Hook 执行与退出码 `130`。
- **期望结果**：
  - ① `status: "stopped"`（`"budget cap"`），退出码 `130`。
  - ② `PostModelRequest` 收到 `status: "completed"` 及 `usage.input_tokens` / `output_tokens`。
  - ③ `Interrupt` 触发并记录 `hook_event_name="Interrupt"`，退出码 `130`。
- **实际结果与证据**：**PASS**
  - ① `PreModelRequest` 输出 `status:"stopped"`、`budget cap`，无模型采样，退出码 `130`。
  - ② `post_model.log` 记录 `attempt_number:1`, `kind:"sampling"`, `status:"completed"`, `usage:{input_tokens:13242, output_tokens:13}`。
  - ③ 发送 `SIGINT` 后 `interrupt.log` 写入 `{"hook_event_name":"Interrupt",...}`，JSONL 输出 `Interrupt / completed` 与 `turn interrupted`，退出码 `130`。

---

### V12：`SessionEnd`（PTY TUI 会话切换 `switch` 与退出 `exit`）

- **输入内容**：
  - 配置 `SessionEnd`（`timeout: 3`）将 stdin JSON 追加到 `session_end.log`。
  - 在 PTY `lx-tui` 完成首轮对话后发送 `/new` 切换会话，再完成一轮后发送 `/exit` 退出。
- **验证步骤**：
  1. 检查 `session_end.log` 中的条数、各条 `session_id` 与 `reason`。
- **期望结果**：
  - `/new` 触发第一条 `SessionEnd`（`reason: "switch"`），`/exit` 触发第二条 `SessionEnd`（`reason: "exit"`），分别对应两个会话 ID。
- **实际结果与证据**：**PASS**
  - `session_end.log` 记录 2 条完整 JSON：
    1. `{"hook_event_name":"SessionEnd","reason":"switch","session_id":"sess-18ec319016f6a1f8-0",...}`
    2. `{"hook_event_name":"SessionEnd","reason":"exit","session_id":"sess-18ec319016f6a1f8-8",...}`

---

## 三、4 类 Handler 执行器、进程清理、超长落盘与边界隔离

### V13：`command` 进程树超时强杀、`BrokenPipe` 容忍、`async: true` 并发池与 >2500 Token 落盘

- **输入内容**：
  - (a) `UserPromptSubmit`（`timeout: 1`）执行 `sleep 30 & echo $! > grandchild.pid; wait`。
  - (b) `PreModelRequest` 配置 `/usr/bin/true`（不读 stdin 立即退出）。
  - (c) `PostToolUse`（`async: true`, `sleep 0.5`）输出 `additionalContext: "ASYNC_DRAINED_V13"`，连续调用 `read` 与 `curr_time`。
  - (d) `SessionStart` 输出 13,020 字符（`HEAD_V13D_` + 13000×`A` + `_TAIL_V13D`）的 `additionalContext`。
- **验证步骤**：
  1. (a) 运行结束后通过 `ps -p <grandchild_pid>` 检查孙进程是否存活。
  2. (b) 检查 JSONL `PreModelRequest` 状态。
  3. (c) 检查两次异步调用时间戳间隔与 `executionMode: "async"` 事件。
  4. (d) 检查 `$TMPDIR/lx-hook-outputs/<session_id>/` 落盘文件与模型看到的截断文本。
- **期望结果**：
  - (a) Hook 超时记 `failed`，且孙进程 `sleep 30` 被进程组一并强杀（无残留）。
  - (b) `BrokenPipe` 被容忍，`status: "completed"`。
  - (c) 不阻塞主轮同步等待 0.5s，后台并行完成并在轮次边界排空。
  - (d) 完整 13,020 字节落盘，`additionalContext` 呈 head/tail 截断并附 `Full hook output saved to:` 路径。
- **实际结果与证据**：**PASS**
  - (a) `durationMs: 1003`, `status: "failed"`, `"hook timed out after 1s"`；`grandchild.pid=45100`，`exec` 结束后 `ps -p 45100` 返回空。
  - (b) `/usr/bin/true` 返回 `status: "completed"`（`durationMs: 7`）。
  - (c) 两次 `PostToolUse` 启动仅差 `0.187s`（`1795864277.942` 与 `1795864278.129`），均发出 `executionMode:"async"`, `status:"completed"`, `ASYNC_DRAINED_V13`。
  - (d) 原文落盘至 `.../lx-hook-outputs/sess-18ec31109131b140-1/req-ea0ebca5.txt`（13,020 字节），注入文本含 `HEAD_V13D_`、`... [3200 chars truncated] ...`、`_TAIL_V13D` 与 `Full hook output saved to:`。

---

### V14：`mcp_tool` 执行器（同步 + `async: true` 与 `${...}` 占位符展开）

- **输入内容**：
  - 编写 Python stdio Mock MCP Server（实现 `initialize`、`tools/list`、`tools/call` 并记录入参到 `mcp_calls.log`），注册到隔离 `mcp.json`。
  - 配置同步 `UserPromptSubmit` `mcp_tool` Hook（`input: {"dir":"${cwd}","ev":"${hook_event_name}"}`）与异步 `PostToolUse` `mcp_tool` Hook（`async: true`, `input: {"dir":"${cwd}","ev":"${hook_event_name}","tool":"${tool_name}"}`）。
- **验证步骤**：
  1. 执行 `lx mcp probe mock_hook_srv` 验证连通。
  2. 执行 `lx exec --json "Use the read tool to read Cargo.toml, then reply with the exact text returned by UserPromptSubmit hook context."`。
- **期望结果**：
  - `mcp_calls.log` 收到完整展开后的 `cwd`、`hook_event_name`、`tool_name`（无未替换 `${...}`）。
  - JSONL 分别产出 `handlerType: "mcp_tool"` 的同步与异步 `hook.completed`，模型能读取 `MCP_OK_V14`。
- **实际结果与证据**：**PASS**
  - `lx mcp probe` 发现 `hook_probe` 工具；`mcp_calls.log` 实测收到 `{"dir": ".../v14/ws", "ev": "UserPromptSubmit"}` 与 `{"dir": ".../v14/ws", "ev": "PostToolUse", "tool": "read"}`；JSONL 产出同步与 `executionMode:"async"` 两条 `handlerType:"mcp_tool"` `completed` 事件。

---

### V15：`prompt` 与 `agent` LLM 执行器（默认模型判定与递归深度 0 防套娃）

- **输入内容**：
  - (a) `UserPromptSubmit` 配置 `prompt` Hook（无 `model` 字段，走默认模型），要求含 `FORBIDDEN_WORD` 时返回 `{"ok":false,"reason":"forbidden word detected"}`，否则 `{"ok":true}`；分别运行 `"Hello FORBIDDEN_WORD"` 与 `"Reply OK"`。
  - (b) 工作区写入 `check.txt`（`AGENT_HOOK_TOKEN=7711`，负向对照组改为 `WRONG_TOKEN=0000`）；同时配置记录所有工具调用的 `PreToolUse` 命令 Hook（写 `recursion_log.txt`）与 `Stop` `agent` Hook（`maxSteps: 4` 要求用只读工具核对 `check.txt`）。
- **验证步骤**：
  1. 检验 (a) 拦截与放行两分支的 JSONL `handlerType: "prompt"` 结果。
  2. 检验 (b) 正向放行与负向拦截结果，以及 `recursion_log.txt` 大小。
- **期望结果**：
  - (a) `"Hello FORBIDDEN_WORD"` 被 `prompt` Hook 拦截（`status: "blocked"`, `"forbidden word detected"`），`"Reply OK"` 正常放行。
  - (b) `agent` Hook 确实调用只读工具读取 `check.txt`（负向对照返回 `blocked` 说明确实读文件），同时 `recursion_log.txt` 保持 `0` 字节（证明递归深度 = 0，内部调用不触发 `PreToolUse`）。
- **实际结果与证据**：**PASS**
  - (a) 命中 `FORBIDDEN_WORD` 退出码 `130`、`status:"blocked"`；`"Reply OK"` 返回 `status:"completed"` 并输出 `OK`。
  - (b) 正向 `Stop` `agent` Hook 返回 `status:"completed"`（`durationMs: 2605`），负向返回 `status:"blocked"`（`"check.txt contains WRONG_TOKEN=0000; no AGENT_HOOK_TOKEN=7711"`），两组 `recursion_log.txt` 均为 `0` 字节。

---

### V16：`onFailure: "block"` Fail-Closed 策略与 `/btw` & AI Web 隔离边界

- **输入内容**：
  - Part 1：同步 `PreToolUse`（`matcher: "Read"`, `onFailure: "block"`）执行 `exit 1`（普通非零失败，非 exit 2），运行 `lx exec --json "Read Cargo.toml"`。
  - Part 2：在 PTY `lx-tui` 配置 `UserPromptSubmit`/`PreModelRequest`/`Stop` 写入 `btw_sentinel.log`；完成主会话种子轮后清空日志，执行 `/btw` + `Tab` 发送 `Reply with BTW_NO_HOOKS`。
  - Part 3：核查 `SlashCommand::AI_WEB_ALL`（`src/app/state/lx/slash.rs:161`）与事件层触发入口。
- **验证步骤**：
  1. 检查 Part 1 `read` 工具是否被阻止执行。
  2. 检查 Part 2 `/btw` 回复与 `btw_sentinel.log` 内容。
  3. 检查 Part 3 AI Web 斜杠面板是否屏蔽 `/hooks`。
- **期望结果**：
  - Part 1：`exit 1` 因 `onFailure: "block"` 折算为 `Blocked`，`read` 失败并阻止文件读取。
  - Part 2：`/btw` 正常回复 `BTW_NO_HOOKS`，`btw_sentinel.log` 为空（0 次 Hook 触发）。
  - Part 3：`AI_WEB_ALL` 仅含 7 个通用命令，不包含 `SlashCommand::Hooks`。
- **实际结果与证据**：**PASS**
  - Part 1：`PreToolUse` 产出 `status:"blocked"`, `"hook exited with code 1"`，`read` 返回 `status:"failed"`, `"sandbox_denied: hook exited with code 1"`。
  - Part 2：主轮先记录 `['UserPromptSubmit', 'PreModelRequest', 'Stop']`；清空后 `/btw` 回复 `BTW_NO_HOOKS`，`btw_sentinel.log` 保持空（`[]`）。
  - Part 3：`AI_WEB_ALL` 不含 `SlashCommand::Hooks`。

---

## 四、SQLite v42 持久化、`<hook-context>` 回放与 `session rewind`

### V17：`<hook-context>` XML 元字符转义、`lx exec resume --last` 回放与 `lx session rewind` 联动清理

- **输入内容**：
  - Turn 1 配置 `SessionStart` 注入 `XML_TEST=<a & "b"> & TOKEN_V17`，运行 `lx exec --json "Turn 1: reply OK."`。
  - Turn 2 改为 `UserPromptSubmit` 注入 `TURN2_CTX=V17B`，运行 `lx exec resume --last --json "Turn 2: what is XML_TEST? Reply with exact value."`。
  - 然后执行 `lx session rewind -C ws --last --mode delete-only --json`。
- **验证步骤**：
  1. 检查 Turn 2 模型是否准确还原含 `<`、`>`、`&`、`"` 的原始字符。
  2. `rewind` 前后分别用 `sqlite3` 查询 `agent_message` 与 `agent_hook_event` 的 `sequence` 分布。
- **期望结果**：
  - Turn 2 准确输出 `<a & "b"> & TOKEN_V17`（说明 XML 转义在落库/注入/模型侧往返无损）。
  - `rewind` 前 `agent_message`（0,1,3,4）与 `agent_hook_event`（2,5）共享单调递增 `sequence`；`rewind` 后 Turn 2 的 `sequence=5` `agent_hook_event` 与消息一并删除，保留 Turn 1 的 `sequence=2`。
- **实际结果与证据**：**PASS**
  - Turn 2 输出：`` `<a & "b"> & TOKEN_V17` ``。
  - `rewind` 返回 `"rewound":true, "session_deleted":false, "deleted":true`；DB 中 `agent_message` 仅余 `0, 1`，`agent_hook_event` 仅余 `sequence=2`（`sequence=5` 已清理）。

---

## 五、PTY TUI 交互（`HookReview`、`/hooks`、防闪烁与卡片折叠）

### V18：`Overlay::HookReview` 自动弹出、徽章识别、指纹去重与两步 `trust all`

- **输入内容**：
  - 工作区 `.lx/hooks.json` 预置未信任 `PreToolUse` 命令 Hook；在 PTY `lx-tui`（140×40）启动，按 `Esc` 跳过 → 执行 `/new` → 退出并重启 `lx-tui` → 修改 `.lx/hooks.json` 命令文本重启 → 连按两次 `t`。
- **验证步骤**：
  1. 观察首次弹出内容与按钮。
  2. 观察按 `Esc` 后的窗格 Toast、`/new` 后行为与重启后行为。
  3. 观察修改后的 `modified` 徽章及两步 `trust all` 落盘结果。
- **期望结果**：
  - 自动弹出 `Review repository hooks`，显示 `new` 徽章与 3 个按钮（`↵ review in /hooks`、`trust all`、`esc skip untrusted`）。
  - `Esc` 后提示 `Skipped untrusted repository hooks`，同进程内不重复弹出。
  - 修改后显示 `modified` 徽章；首按 `t` 切为 `confirm trust all`，再按 `t` 提示 `Approved repository hooks` 并写入 `hooks_state.json`。
- **实际结果与证据**：**PARTIAL PASS（同进程去重 & 信任流 PASS；跨进程重启行为实测记录）**
  - 首次弹窗、`new` 徽章、`Esc` 跳过 Toast 与同进程 `/new` 去重均 PASS；修改后出现 `modified` 徽章，两步 `t` 确认后写入 `hooks_state.json`（`trusted_hash: c4c5a6f960cd9059551360d8e4d291dabf460026e8b5bffd0e1cb956acbfa678`）并提示 `Approved repository hooks`。
  - **实测差异记录**：`Esc` 跳过后若**退出并重新启动** `lx-tui`（未信任状态下），`Overlay::HookReview` 会再次弹出，因为 `reviewed_hook_fingerprints` 仅存于进程内存状态，未持久化跳过记录至磁盘。

---

### V19：`/hooks` 两级斜杠面板导航、启停、信任与重载

- **输入内容**：
  - 配置同时包含 `User` 与未信任 `Repo` Hook；在 PTY `lx-tui` 保留草稿输入后打开 `/hooks` 面板，依次操作：`Enter`、`Space`、`t`、`r`、`←`、`Esc`。
- **验证步骤**：
  1. 核对一级 `Events` 14 事件与置顶排序。
  2. 核对二级 `Handlers` 状态图标（`[x]`/`[ ]`/`[!]`）、`Space` 切换写盘、对 `User` 条目按 `t` 提示、`r` 重载提示、`←` 返回与 `Esc` 关闭。
- **期望结果**：
  - 一级列出全部 14 事件且已配置事件置顶；二级 `Space` 切换 `[x]`/`[ ]` 并同步写 `hooks_state.json`；对非仓库 Hook 按 `t` 提示 `Only repository hooks require trust approval.`；`r` 提示 `Reloaded hook configuration`；`Esc` 关闭面板不清空输入框。
- **实际结果与证据**：**PASS**
  - 14 个事件完整渲染且已配置事件置顶；`Space` 切换持久化写入 `hooks_state.json`（`enabled: false` / `true`）；`t` / `r` Toast 与保留草稿 `KEEP_DRAFT` 均符合预期。

---

### V20：防闪烁状态机（`<300ms` / `≥300ms` / `≥600ms`）、时间线 `◆` 卡片折叠与 `/resume` 恢复

- **输入内容**：
  - (a) 50ms 快速静默 `UserPromptSubmit` Hook（`sleep 0.05`）。
  - (b) 550ms 慢速静默 `UserPromptSubmit` Hook（`sleep 0.55`, `statusMessage: "Slow check running..."`）。
  - (c) 4 行 stderr 阻塞 `UserPromptSubmit` Hook（`exit 2`），点击卡片正文展开后重启并 `/resume`。
- **验证步骤**：
  1. 对 (a) 和 (b) 以 50ms 步长连续采样 PTY 帧，统计 `Hook running` 与 `Slow check running...` 出现/消失时刻及是否留卡。
  2. 对 (c) 发送 SGR 左键点击卡片正文并重启 `/resume` 验证持久恢复。
- **期望结果**：
  - (a) 不出现 `Hook running` 闪烁，也不留卡。
  - (b) `Hook running` 在 `~300ms` 后才出现，总露出时长 `≥600ms`，退场后不留卡；底栏同步展示 `statusMessage`。
  - (c) 折叠态显示 `◆ Blocked by hook · UserPromptSubmit` 与 `… N more lines`，点击展开显示第 3～4 行，重启 `/resume` 后卡片恢复。
- **实际结果与证据**：**PASS**
  - (a) 1.5s 采样 `saw_hook_running=False`，无残卡，`fast_ran` 已记录。
  - (b) 底栏 `Slow check running...` 可见区间 `59.9ms..968.0ms`；历史区 `◇ Hook running · UserPromptSubmit` 在 `351.9ms` 露出、持续至 `968.0ms`（总露出 `616.1ms >= 600ms`），随后干净退场无残卡。
  - (c) 折叠隐藏 `ERR_LINE_4`，点击 `(row=13, col=11)` 后展开显示 `ERR_LINE_3` / `ERR_LINE_4`；重启后 `/resume` 恢复显示 `◆ Blocked by hook`。

---

## 六、Web 设置页 `Hooks` REST API、真实浏览器 UI 与热重载

### V21：Web 设置页 REST API（校验、权限门禁与只读保护）

- **输入内容**：
  - 分别对可信工作区 `TrustedWS`（含 `.lx/hooks.json`）与未信任工作区 `UntrustedWS` 启动 `./target/debug/lx settings open --no-open`。
  - 依次调用 `GET /api/hooks`、`POST /api/hooks/validate`、`PUT /api/hooks/user`（合法与非法正则）、`PUT /api/hooks/project`（可信与未信任）、`PUT /api/hooks/repo`、`POST /api/hooks/trust`、`POST /api/hooks/toggle`。
- **验证步骤**：
  1. 校验各 HTTP 状态码与返回 JSON，并核对 `.lx/hooks.json` 字节内容未被改动。
- **期望结果**：
  - `GET /api/hooks` 返回 `200`；`POST /api/hooks/validate` 合法返回 `valid:true`、非法返回 `valid:false` + `errors`。
  - `PUT /api/hooks/user` 非法返回 `400`，合法返回 `200`；`PUT /api/hooks/project` 可信返回 `200`，未信任返回 `403`。
  - `PUT /api/hooks/repo` 返回 `405` 且仓库 `.lx/hooks.json` 原文不变；`POST /api/hooks/trust` 与 `/toggle` 返回 `200` 并更新 `trustStatus/enabled/runnable`。
- **实际结果与证据**：**PASS**
  - 全部状态码实测命中：`GET 200`、`validate 200 (valid=true/false)`、`PUT user 400/200`、`PUT project 403/200`、`PUT repo 405`（`.lx/hooks.json` 字节一致）、`trust/toggle 200`（状态变为 `trusted`, `enabled=false`, `runnable=false`）。

---

### V22：真实浏览器（`ego-browser`）`Hooks` 标签页交互与 TUI `DiskConfigWatcher` 热重载

- **输入内容**：
  - 在隔离环境启动 `lx settings open --no-open -C ws`，通过 `ego-browser` 打开 `http://127.0.0.1:<port>/?token=...#/settings`。
  - 在 `Hooks` 页签中依次测试：`Repo (Read-only)` 表单禁用态与 `Approve Trust`、`User` 作用域新建 Hook、4 种 Handler 动态表单切换（`command` / `mcp_tool` / `prompt` / `agent`）、`Validate`、`Save`、`Theme: Glass` 与 `中文` i18n 切换；随后启动并保持 `lx-tui` PTY 运行，外部通过 `PUT /api/hooks/user` 修改 `hooks.json` 为 `echo HOT_RELOAD_V22_OK`。
- **验证步骤**：
  1. 检查 `ego-browser` 中 4 类表单控件可见性（`getComputedStyle().display`）、保存 Toast、磁盘 `hooks.json`/`hooks_state.json`、主题属性与中文翻译。
  2. 检查运行中的 `lx-tui` `/hooks` 面板是否热重载更新为 `HOT_RELOAD_V22_OK`。
- **期望结果**：
  - `Repo` 页签禁用输入且可正常审批信任写入 `hooks_state.json`。
  - 4 类 Handler 动态字段显隐精确切换；校验通过后保存成功并落盘 `hooks.json`；`Glass` 主题（`data-theme="glass"`）与中文（`用户` / `项目本机` / `仓库（只读）` / `校验`）切换正常。
  - 运行中的 `lx-tui` 在不重启的情况下经 `DiskConfigWatcher` 热重载更新 `/hooks` 列表。
- **实际结果与证据**：**PASS**
  - 浏览器 4 类表单实测：`command`（仅 `cmd`）、`mcp_tool`（仅 `mcp`）、`prompt`（仅 `llm`）、`agent`（`llm + maxSteps`）；保存输出 `"Hooks settings saved"` 并落盘 `echo EGO_WEB_HOOK_V22` 与 Repo `trusted_hash`。
  - `Theme: Glass` 下 `data-theme="glass"` 且 `#view-hooks` 正常可见；`中文` 切换返回 `zhStatus="2 条 Hook"`、`zhValidate="校验"`、`zhUser="用户"`、`zhProject="项目本机"`、`zhRepo="仓库（只读）"`。
  - 运行中 `lx-tui` `/hooks` 初始显示 `EGO_WEB_HOOK_V22`，后台更新磁盘配置 2s 后打开 `/hooks` 实时更新为 `HOT_RELOAD_V22_OK`。
