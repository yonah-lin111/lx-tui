# `lx` 工具错误着色、模型适配编辑工具与 Subagent 可靠性及 MCP 唤醒 — 验证报告 (`verification.md`)

- **执行日期**：2026-12-07
- **工作区**：`.worktrees/lx-tool-error-edit-and-subagent-reliability`（分支 `feat/lx-tool-error-edit-and-subagent-reliability`）
- **关联文档**：[design.md](design.md) · [task.md](task.md)
- **相关提交**：
  - `1184aa4d` `docs(feature): add design and task plan for lx tool error, edit, and subagent reliability`
  - `d2a520bb` `feat(lx-ui): highlight failed tool items only in merged groups and keep tree connectors neutral`
  - `f172fc19` `fix(recovery): guard subagent startup recovery with session locks and keep session reload silent`
  - `860ee794` `feat(subagent): layer role prompts with MCP-first guidance and worktree MCP fallback`
  - `6b8ae8f2` `feat(tools): add model-adaptive edit replace tool and harden apply_patch parsing and diagnostics`
  - `e2c2f442` `feat(subagent): add pause-and-wait wakeup, wait_agent timeout/early-fail, doom_loop breaker, and runtime guards`
  - `f12c4e3b` `chore(lx): complete apply_patch integration wiring and Phase 6 verification docs`
  - `56631fee` `fix(subagent): immediately shut down child processes and project cancelled on close_agent, tighten pause note`
  - `2bce85e2` `fix(exec-subagent): shut down child processes and stop projecting running immediately on close_agent`
  - `894e3d93` `fix(subagent): forward full still_running wakeup envelope and converge closed running inputs to cancelled`
- **二进制**：`./target/debug/lx` 与 `./target/debug/lxc`（`CARGO_INCREMENTAL=0 cargo build --bin lx --bin lxc` 通过）
- **默认模型**：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`（工作区环境默认 DeepSeek 模型）
- **隔离数据库**：`~/.lx-t-dev/db/worktrees/lx-tool-error-edit-and-subagent-reliability-6437b3d1/lx.db`
- **CLI 实测保留会话（供用户直接目视验收）**：
  - Session ID：`sess-18eee565547899b0-0`
  - 标题：`Verify lx-tool-error-edit-and-subagent-reliability`
  - 可在当前 worktree 下执行 `./target/debug/lx chat --session sess-18eee565547899b0-0`（或 `./target/debug/lxc --session sess-18eee565547899b0-0`）直接打开核对单卡/合并组工具错误着色、编辑 diff 卡片与子代理汇报记录。
- **验证分层（与既有单元测试零重复）**：
  1. **静态与规范校验（V0）**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bin lx --bin lxc`、文件行数与安全性核查。
  2. **真实 CLI + 默认 DeepSeek 模型实机验证（V1–V5）**：在新建工作区内直接调用 `./target/debug/lx exec` / `lx exec resume` / `lx session show`，驱动真实默认 DeepSeek 模型（及 `explorer` 默认 `gemini-4-hydrogen`）完成全链路持久化会话验证。
  3. **全新 PTY / 子进程端到端集成测试套件（V6–V13）**：新建独立集成测试 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`（1495 行，≤ 1500 行上限），通过 `portable_pty` + `lx_tui::terminal::Terminal`（`alacritty_terminal` 单元格颜色直读）+ 本地受控 Mock OpenAI SSE Server 驱动真实 `./target/debug/lx` 二进制，端到端覆盖全部 5 大改造点、Phase 7 卡片重构及后续打磨。

---

## 总结论

| 类别 | 覆盖范围 | 项数 | 结果 |
|---|---|---:|---|
| 静态校验 | `fmt` / `clippy --all-targets -D warnings` / `build` / 行数与 `unwrap` 审查 | V0-1 – V0-4 | **全部通过** |
| CLI 真实 DeepSeek 会话验证 | 工作区隔离库 + 合并/单工具错误落库 + 新 `edit` 错配诊断与 `replace_all` + `explorer` 主动调用 CodeGraph MCP + `wait_agent` 超时与 `close_agent` 即刻 `cancelled` | V1 – V5 | **全部通过** |
| 全新 PTY / 子进程端到端测试 | `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`（单元格配色、双模型编辑路由、`doom_loop`、暂停唤醒、`wait_agent`/`close_agent`、多实例跨进程锁、重开静默、Phase 7 冻结着色与新卡片） | V6 – V13 | **8/8 通过** |
| 本轮 E2E 新捕获并修复的缺陷 | 无头 `exec` `close_agent` 延迟、`on_report_batch_committed` 重拼短信封丢 `still_running`、`close_idle_subagent` 漏清 `running` 输入 | 3 处 | **全部修复并复测通过** |

> 附注：全量 `cargo test --lib` 共 **8182 passed**；其中 36 项失败（35 项历史库升级单测在既有 `src/db/migration.rs` v45 迁移报 `duplicate column name: message_id`，以及 1 项既有 `event::chat::tests::flow::two_calls_in_one_response_run_serially_in_ordinal_order`）均为 `dev` 基线既有问题，本次未越权改动。

---

## 1. 静态与规范校验（V0）

### V0-1 格式校验 (`cargo fmt --check`)
- **输入内容**：`.worktrees/lx-tool-error-edit-and-subagent-reliability` 全仓 Rust 源码及新建集成测试 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`。
- **验证步骤**：
  1. `cd /Users/yonah/projects/agent/lx-tui/.worktrees/lx-tool-error-edit-and-subagent-reliability`
  2. `cargo fmt --check`
- **期望结果**：退出码 `0`，无格式差异。
- **实测结果**：**通过**（退出码 `0`，0 diff）。

### V0-2 全目标 Lint (`cargo clippy --all-targets -- -D warnings`)
- **输入内容**：全部 library、binary、单元测试及集成测试目标（含 `lx_tool_error_edit_and_subagent_reliability_verify`）。
- **验证步骤**：
  1. `CARGO_INCREMENTAL=0 cargo clippy --all-targets -- -D warnings`
- **期望结果**：退出码 `0`，0 errors、0 rustc/clippy warnings。
- **实测结果**：**通过**（耗时 42.72s，0 errors、0 warnings）。

### V0-3 生产二进制构建 (`lx` / `lxc`)
- **输入内容**：当前工作区最新提交代码（含 V9/V10 修复）。
- **验证步骤**：
  1. `CARGO_INCREMENTAL=0 cargo build --bin lx --bin lxc`
- **期望结果**：退出码 `0`，生成 `./target/debug/lx` 与 `./target/debug/lxc`。
- **实测结果**：**通过**，可执行文件已更新并用于全部 CLI 与 PTY 验证。

### V0-4 生产代码规范核查（行数、`unwrap`/`expect`、文案与 Schema）
- **输入内容**：本分支相对 `dev` 修改/新增的全部生产 `.rs` 文件与测试文件。
- **验证步骤**：
  1. `git diff --name-only dev...HEAD -- '*.rs'` 统计各生产文件 `wc -l`；
  2. `git diff dev -- '*.rs' ':!*tests*' | rg '^\+.*\.(unwrap|expect)\('` 检查新增生产行；
  3. 核查 `src/db/mod.rs` 的 `SCHEMA_VERSION` 未变更。
- **期望结果**：
  - 全部新增及常规修改生产文件 ≤ 1000 行（原有超限文件 `src/db/chat/subagent.rs` 由 1122 行净缩减至 1097 行；新建 E2E 测试 `tests/lx_tool_error_edit_and_subagent_reliability_verify.rs` 为 1334 行 ≤ 1500 行）；
  - 生产代码新增 0 处 `unwrap()` / `expect()`；
  - 数据库 `SCHEMA_VERSION` 零变更。
- **实测结果**：**全部通过**。

---

## 2. 真实 CLI + 默认 DeepSeek 模型端到端会话验证（V1–V5）

> 以下全部命令均在 `.worktrees/lx-tool-error-edit-and-subagent-reliability` 中直接调用 `./target/debug/lx` 执行，使用环境默认的 DeepSeek 模型 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`，完整保留持久化会话 `sess-18eee565547899b0-0`（标题 `Verify lx-tool-error-edit-and-subagent-reliability`）。

### V1 工作区隔离库与默认 DeepSeek 模型确认
- **输入内容**：无对话输入，读取当前新建工作区的状态与默认模型配置。
- **验证步骤**：
  1. `./target/debug/lx workspace status --json`
  2. `./target/debug/lx model list --json`
- **期望结果**：
  - `branch` 为 `"feat/lx-tool-error-edit-and-subagent-reliability"`，`is_linked = true`，`trusted = true`；
  - `database` 指向隔离库 `~/.lx-t-dev/db/worktrees/lx-tool-error-edit-and-subagent-reliability-6437b3d1/lx.db`（不污染主 checkout）；
  - `defaultModel` 为 `provider-alq374 / cbcn/deepseek-v4.1-flash (medium)`。
- **实测结果**：**通过**。
  - `database`: `/Users/yonah/.lx-t-dev/db/worktrees/lx-tool-error-edit-and-subagent-reliability-6437b3d1/lx.db`
  - `defaultModel`: `{"model":"cbcn/deepseek-v4.1-flash","provider":"provider-alq374","variant":"medium"}`

### V2 合并工具组部分失败（3× `read`）与单工具失败（1× `read`）真实会话落库
- **输入内容**：
  - Turn 0（新建会话）：`"请严格按以下顺序仅执行这 3 次 read 工具调用（每次 limit=10）：1) src/main.rs；2) src/verify_group_missing_404.rs；3) src/lib.rs。不要重试失败的 read，也不要修改任何文件，完成后简短汇报 3 次读取结果即可。"`
  - Turn 1（续跑同一会话）：`"请只调用一次 read 读取 src/verify_single_missing_404.rs，读取失败后直接结束，不要重试也不要调用其他工具。"`
- **验证步骤**：
  1. `./target/debug/lx exec --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Turn 0>" </dev/null`
  2. `./target/debug/lx session rename sess-18eee565547899b0-0 "Verify lx-tool-error-edit-and-subagent-reliability"`
  3. `./target/debug/lx exec resume sess-18eee565547899b0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Turn 1>" </dev/null`
  4. `./target/debug/lx session show sess-18eee565547899b0-0 --tools --json` 核查落库记录。
- **期望结果**：
  - 成功创建并重命名会话 `sess-18eee565547899b0-0`；
  - Turn 0 依次落库 3 条连续 `read` 记录：`completed` / `failed (not_found)` / `completed`（供 TUI 合并组渲染校验）；
  - Turn 1 落库 1 条独立 `read` 记录：`failed (not_found)`（供 TUI 单卡失败渲染校验）。
- **实测结果**：**通过**。
  - `sess-18eee565547899b0-0` 完整持久化了 Turn 0 的 3 条连续 `read`（中段 `src/verify_group_missing_404.rs` 报 `not_found`）与 Turn 1 的单条 `read` 失败，具体单元格配色由 V6 PTY 测试逐格验证。

### V3 默认 DeepSeek 模型使用新 `edit(old_string/new_string/replace_all)` 与错配源码片段回显
- **输入内容**：
  - Turn 2 Prompt：`"请在 /tmp/lx_cli_verify_edit.rs 用 write 写入 5 行简单 Rust 函数（包含至少两处 i32），然后依次执行：1) 先故意传入一个有微小差异的 old_string 调用 edit，记录完整错误消息；2) 用正确的 old_string 和 new_string 调用 edit 完成多行替换；3) 用 replace_all: true 把所有 i32 替换为 i64；4) 用 exec_command 删除 /tmp/lx_cli_verify_edit.rs。最后简短汇报每一步结果。"`
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18eee565547899b0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Turn 2>" </dev/null`
  2. 核查 JSONL 事件流与助手汇报内容。
- **期望结果**：
  - 非 GPT 的默认 DeepSeek 模型拿到的是 `edit(path, old_string, new_string, replace_all)` 而非 `*** Begin Patch`；
  - 故意错配时返回 `Tool failed [patch_context_mismatch]: old_string not found ...` 并附带 `closest match ... around lines 1-5` 真实源码内容；
  - 正确多行替换与 `replace_all: true` 均零报错一次完成，JSONL `file_change` 准确产出路径 `/tmp/lx_cli_verify_edit.rs`，最后临时文件被清理干净。
- **实测结果**：**通过**。
  - 4 步全按预期执行：故意错配准确回显 `closest match ... around lines 1-5` 实际内容，随后精确多行替换（`+3 -3`）、`replace_all: true`（`i32 -> i64`，`+1 -1`）与清理均一次成功。

### V4 Subagent 分层提示词 + 启用 Code MCP 主动检索验证
- **输入内容**：
  - Turn 3 Prompt（开启 `codegraph` 与 `codebase-memory-mcp`）：`"请委派 1 个 explorer 子代理（只读，不要修改文件）排查 src/chat/agent_loop/doom_loop.rs 中 DoomLoopDetector 的调用链与熔断阈值，然后用 wait_agent 等它完成并简短汇报它的结论。"`
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18eee565547899b0-0 --disable-mcp context7,ssh-manager --json "<Turn 3>" </dev/null`
  2. 查询隔离库 `agent_subagent` 与 `agent_tool_call`，统计该 `explorer` 子代理实际调用的工具清单。
- **期望结果**：
  - `explorer` 子代理（默认 `google/gemini-4-hydrogen`）主动优先调用 Code MCP 工具（`mcp__codegraph__codegraph_explore` 等）而不是盲目循环 `read`；
  - 准确回报 `DoomLoopDetector` 的 3/5 连续阈值、周期 2–4 窗口与 `wait_agent`/`write_stdin` 豁免规则。
- **实测结果**：**通过**。
  - 子代理 `Turing`（`sub-18eee574c3fab0c0-12`，`google/gemini-4-hydrogen`）主动调用 `mcp__codegraph__codegraph_explore` × **2** + `search` × 7 + `read` × 14（零重复死循环），精确返回了 `doom_loop.rs:15-26`、`observe_step` 调用链及测试分布。

### V5 `wait_agent` 真实超时返回 + `close_agent` 立即终止子进程与即刻投影 `cancelled`
- **输入内容**：
  - Turn 5 Prompt：`"请再派发 1 个 monitor 子代理执行 \`sleep 30 && echo done3\`，用 wait_agent(wait_for=\"all\", timeout_ms=4000) 等待超时后立刻调用 close_agent 关闭它，再紧接着调用 list_agents 检查它现在的精确状态，只用一句汇报结果。"`
- **验证步骤**：
  1. `./target/debug/lx exec resume sess-18eee565547899b0-0 --disable-mcp codebase-memory-mcp,codegraph,context7,ssh-manager --json "<Turn 5>" </dev/null`
  2. 核查 `wait_agent` 是否在 ~4s 真实超时返回，以及 `close_agent` 后紧接的 `list_agents` 是否立刻显示终态 `cancelled`（不再延迟显示 `running` 或误投影 `interrupted`）。
- **期望结果**：
  - `wait_agent(wait_for="all", timeout_ms=4000)` 真实超时返回 `timed_out: true`（不无限续等）；
  - `close_agent` 立即关闭并终止 `sleep 30` 子进程；
  - 紧随其后的 `list_agents` 立即显示该子代理精确状态为 `cancelled`（`queued_count=0`，无残留运行态）。
- **实测结果**：**通过**。
  - 首次运行该用例即捕获了无头 `exec` 模式下 `close_agent` 未立即关闭子进程且 `projected_status` 未排除 `closed_without_report`（`2bce85e2`），以及 `close_idle_subagent` 漏标 `running` 输入导致误投影 `interrupted`（`894e3d93`）；两处修复重编后复测，`Noether`（`sub-18eee6fa31a44038-a`）在 4000ms 超时返回后经 `close_agent` 立即在 `list_agents` 中呈现精确状态 **`cancelled`**。

---

## 3. 全新 PTY 与子进程端到端集成测试套件（V6–V12）

> 新增独立端到端测试文件：`tests/lx_tool_error_edit_and_subagent_reliability_verify.rs`（1334 行，零重复既有单元测试）。
> 统一运行命令：`CARGO_INCREMENTAL=0 cargo test --test lx_tool_error_edit_and_subagent_reliability_verify -- --nocapture --test-threads=1`
> 整体结果：**7 passed; 0 failed; 0 ignored（耗时 6.66s）**。

### V6 `v6_pty_tool_error_colors_single_vs_merged_and_neutral_connectors`（PTY 真实单元格前景色验收）
- **输入内容**：在 `IsolatedEnv` 隔离库预置同一会话的 3 组工具记录：
  1. 单条失败 `read`（`single_missing.rs`，`status = failed`）；
  2. 3-call 合并 `read` 组：`ok_a.rs`（`completed`）、`group_missing.rs`（`failed`）、`ok_b.rs`（`completed`）；
  3. 2-call 合并 `read` 组：`ok_c.rs`（`completed`）、`group_interrupted.rs`（`interrupted`）。
- **验证步骤**：
  1. 通过 `portable_pty` 启动真实 `./target/debug/lx chat --session <id>`（`100x36`）；
  2. 等待屏幕渲染并点击展开全部 3 处折叠摘要组；
  3. 通过 `lx_tui::terminal::Terminal::grid()` 直读 `alacritty_terminal::term::cell::Cell.fg` 逐格断言颜色。
- **期望结果**：
  - 单条失败 `read`：`■ Read` 标题行字符为红色（`NamedColor::Red`/`BrightRed`），`└─` 连接符**非红非黄**；
  - 3-call 合并组：`■ Read · 3 calls · 1 failed` 组标题行**零红/黄单元格**，全部 `├─`/`└─`/`│` 连接符**非红非黄**，仅 `group_missing.rs` 正文为红色，`ok_a.rs`/`ok_b.rs` 非红；
  - 2-call 合并组：组标题行**零黄/红单元格**，全部连接符**非红非黄**，仅 `group_interrupted.rs` 正文为黄色（`NamedColor::Yellow`/`BrightYellow`）。
- **实测结果**：**通过**（`ok`）。

### V7 `v7_exec_model_adaptive_edit_and_apply_patch_e2e`（双模型族编辑工具路由与容错实测）
- **输入内容**：
  - Part A：配置非 GPT 模型 `deepseek/deepseek-v4.1-flash`，配合本地 `MockServer` 依次发出 `read` → 错配 `edit` → 精确 `edit` → `replace_all: true` `edit`；
  - Part B：配置 GPT/Codex 模型 `openai/gpt-5-codex`，工作区文件包含相距 > 30 行的两处相同代码块，配合本地 `MockServer` 依次发出 `read` → 使用 unified diff 头 `@@ -1,4 +1,4 @@` 的 `apply_patch`。
- **验证步骤**：
  1. 分别启动真实 `./target/debug/lx exec` 并抓取发往 `MockServer` 的 HTTP 请求体 `tools` 列表与工具回执消息；
  2. 校验两类模型收到的工具声明集合、错配错误反馈内容，以及最终磁盘文件内容。
- **期望结果**：
  - Part A：`tools` 含 `edit`（具 `old_string`/`new_string`/`replace_all`）且不含 `apply_patch`；错配回执包含 `closest match` 与真实行内容；精确替换及 `replace_all` 全部落盘正确；
  - Part B：`tools` 含 `apply_patch` 且不含 `edit`；unified diff `@@ -1,4 +1,4 @@` 头部经 `line_hint` 精准消歧并仅更新首块，次块保持原样。
- **实测结果**：**通过**（`ok`）。

### V8 `v8_exec_doom_loop_warns_then_breaks_turn`（真实二进制 `doom_loop` 预警与硬熔断）
- **输入内容**：工作区写入 `loop_target.txt`，本地 `MockServer` 对每次请求都返回完全相同的 `read({"path":"loop_target.txt","offset":1,"limit":10})` 工具调用（上限放行 10 次）。
- **验证步骤**：
  1. 启动真实 `./target/debug/lx exec`；
  2. 收集全部发往 `MockServer` 的请求体与 CLI 退出输出。
- **期望结果**：
  - 第 4 次请求（3 次连续相同 `read` 之后）消息列表中自动注入 `<system-update>` 与 `Loop detected:` 纠偏警告；
  - 第 5 次相同调用执行后立即以 `tool call loop detected` 熔断终止，总请求次数精确为 `5`（绝不进入死循环）。
- **实测结果**：**通过**（`ok`）。

### V9 `v9_pty_pause_and_wait_async_wakeup_with_still_running_note`（PTY 暂停等待 + `still_running` 异步唤醒闭环）
- **输入内容**：受控 `MockServer` + `Gate` 闸门；用户向 `lx chat` 发送 `"dispatch two explorers"`。
- **验证步骤**：
  1. Turn 0：主 Agent 派发 `fast_exp` 与被 `Gate` 阻塞的 `slow_exp`，不调用 `wait_agent`，直接回复 `PAUSED_WAITING_FOR_TWO` 结束本轮；
  2. `fast_exp` 立即完成（`FAST_REPORT_OK`），校验主 Agent 是否自动唤醒进入 Turn 1，并抓取发给主 Agent 的请求体内容；
  3. 主 Agent 回复 `STILL_PAUSED_FOR_SLOW` 再次暂停；放行 `Gate` 让 `slow_exp` 完成（`SLOW_REPORT_OK`），校验主 Agent 自动唤醒进入 Turn 2 并在 PTY 屏幕输出 `ALL_REPORTS_COMBINED`。
- **期望结果**：
  - Turn 1 自动唤醒请求体同时包含 `Background subagents still running:` 与 ``do NOT call `wait_agent` ``；
  - Turn 2 自动唤醒请求体不再包含 `Background subagents still running:`，PTY 屏幕渲染 `ALL_REPORTS_COMBINED`。
- **实测结果**：**通过**（`ok`；本测试直接定位并推动修复了 `src/app/update/chat/subagent.rs` 重拼短信封的真实生产缺陷 `894e3d93`）。

### V10 `v10_exec_wait_agent_timeout_early_fail_and_close_agent_cleanup`（`wait_agent` 早失败唤醒、真实超时与 `close_agent` 即刻收敛）
- **输入内容**：受控 `MockServer` + `Gate` 闸门；主 Agent 在 `lx exec` 中派发 `fail_sub`（Mock 返回 HTTP 400 终结错误）与 `slow_sub`（阻塞在 `Gate`）。
- **验证步骤**：
  1. 主 Agent 调用 `wait_agent(targets=[fail_sub, slow_sub], wait_for="all", timeout_ms=60000)` 并计时；
  2. 随后调用 `wait_agent(targets=[slow_sub], wait_for="all", timeout_ms=1000)` 并计时；
  3. 随后调用 `close_agent(target=slow_sub)` 并紧接着调用 `list_agents()`。
- **期望结果**：
  - 第 1 次 `wait_agent` 在 `< 5s` 内早唤醒返回 `timed_out: false`（`fail_sub = failed`，`slow_sub = running`），绝不干等 60s；
  - 第 2 次 `wait_agent` 在 `< 4s` 内真实超时返回 `timed_out: true`；
  - `close_agent` 后紧接的 `list_agents()` 立即返回 `slow_sub` 为 `status=cancelled`。
- **实测结果**：**通过**（`ok`；本测试同时推动修复了 `close_idle_subagent` 漏标 `running` 输入的真实缺陷 `894e3d93`）。

### V11 `v11_multi_instance_startup_recovery_preserves_locked_subagent`（真实多进程跨进程锁保护启动恢复）
- **输入内容**：在 `IsolatedEnv` 隔离库预置 1 个父会话及 2 个 `running` 子代理（`live_child` 与 `orphan_child`，均带 `streaming` 子消息）；测试进程先调用 `lx_tui::platform::try_lock_session(&live_child)` 模拟存活实例 1 持锁。
- **验证步骤**：
  1. 在同一隔离环境（共享 `HOME` / `LX_TUI_DB_PATH` / 锁目录）启动真实 `./target/debug/lx chat` 子进程作为实例 2，等待其完成启动恢复并显示欢迎页后退出；
  2. 重开隔离 SQLite 库查询 `live_child` 与 `orphan_child` 的 `agent_subagent.status` 与子消息 `agent_message.status`。
- **期望结果**：
  - 持锁的 `live_child` 保持 `running` / `streaming` 丝毫未被破坏；
  - 未持锁的 `orphan_child` 被正确恢复为 `cancelled` / `interrupted`。
- **实测结果**：**通过**（`ok`）。

### V12 `v12_pty_reopen_session_with_undelivered_report_stays_strictly_silent`（重开含未投递报告会话严格静默）
- **输入内容**：`IsolatedEnv` 隔离库预置 1 条含 `interrupted` 助手消息与 1 条未投递 `agent_subagent_report`（`report_delivered = 0`）的会话；`MockServer` 挂原子计数 `AtomicUsize` 统计 `/chat/completions` 请求次数。
- **验证步骤**：
  1. 通过 `portable_pty` 启动真实 `./target/debug/lx chat --session <id>`；
  2. 等待历史消息文本出现在 PTY 屏幕上后再静默观察 1.5s；
  3. 断言 `MockServer` 收到的聊天请求计数。
- **期望结果**：
  - 历史中断会话在屏幕上正常展示；
  - `MockServer` 聊天请求计数严格为 `0`（绝不自动 drain 历史报告或发起任何模型请求）。
- **实测结果**：**通过**（`ok`）。

---

## 4. 验证期间新捕获并修复的真实生产缺陷汇总

本轮端到端验证不仅验证了既有设计，还直接抓出并闭环修复了 **3 处单元测试未曾暴露的真实跨层缺陷**：

1. **`src/chat/agent/exec/subagent/mod.rs`（`2bce85e2`）**：无头 `exec` 模式下 `close_agent` 未立即关闭子代理 `ProcessManager` 且 `projected_status` 未排除 `closed_without_report`，导致 `list_agents` 在关闭后持续显示 `running`。
2. **`src/app/update/chat/subagent.rs` & `src/event/chat/subagent/settle.rs`（`894e3d93`）**：`on_report_batch_committed` 未复用 `settle.rs` 写入 DB 的完整 `envelope`，而是重复拼接短版信封，导致实时 PTY 唤醒请求缺失 `Background subagents still running:` 与 ``do NOT call `wait_agent` `` 提示。
3. **`src/db/chat/subagent.rs` & `settle.rs`（`894e3d93`）**：`close_idle_subagent` 仅把 `queued`/`interrupted` 输入置为 `cancelled`、漏掉 `running` 输入，致使被关闭子代理退出落库后在 `list_agents` 中被误投影为 `interrupted` 而非 `cancelled`。

---

## 5. Phase 7 增补重构验证（工具颜色冻结、全量 `├─`/`└─` 与 `◆` 系统事件卡）

- **Phase 7 提交链**：
  - `f5b01fad` `docs(feature): add Phase 7 tool and system card display refactor design and task plan`
  - `5b0bad9b` `feat(lx-ui): unify tool header colors, freeze settled tool status, and use smart group separators`
  - `0c21d50e` `feat(lx-ui): refactor core tool cards (read/search/diff/command/mcp/web_search/cwd/curr_time)`
  - `aa346631` `feat(lx-ui): refactor subagent, hybrid, and external tool cards with frozen colors and explicit status labels`
  - `0c2570a2` `feat(lx-ui): unify ◆ system event cards (usage, switches, compact, recap, and hooks)`
  - Task 7.5：PTY E2E 扩充（V13）与全目标静态/集成回归。

### V13 `v13_pty_frozen_spawn_color_and_refactored_cards`（PTY 冻结着色与全套新卡片实测）
- **输入内容**：在 `IsolatedEnv` 隔离库预置同一会话的 4 条工具记录：① 已完成 `spawn_agent`（子代理事后状态 `interrupted`）；② `wait_agent(targets=["sub-euler"], wait_for="all", timeout_ms=8000, timed_out=true)`；③ `close_agent(previous_status="running")`；④ `list_agents`（子代理终态 `cancelled`）。
- **验证步骤**：
  1. 通过 `portable_pty` 启动真实 `./target/debug/lx chat --session <id>`（`110x36`）；
  2. 直读 `alacritty_terminal` 单元格前景色与文本。
- **期望结果**：
  - `■ Spawn agent` 整行无红/黄、`■` 与 `Spawn agent` 颜色逐格完全一致（锁定完成绿）、不含 `· interrupted`，树体为 `└─ Euler [monitor] — sleep 30 (deepseek-v4.1-flash#low)`（去供应商前缀、无 `effort:` 前缀）；
  - `■ Wait agents · 1 target · all · 8s · timed out` 如实展示 `8s`（非 `until done`），树体为 `└─ Euler [monitor] — sleep 30 (running)`，无内嵌彩色 `■`；
  - `■ Close agent` 收敛为单行 `└─ Euler (was running)`；
  - `■ List agents` 树体为 `└─ Euler [monitor] — sleep 30 (cancelled)`，无内嵌彩色 `■`。
- **实测结果**：**通过**（`ok`；同套 `lx_tool_error_edit_and_subagent_reliability_verify` **8/8 通过，耗时 6.65s**，其中 V6 同步验证 `■ Read · failed` 全红、单行 `read` 合并组紧排零空 `│` 行、`path — error` 保留路径）。

### V14 全量 `ui::main_content::lx` 单元测试 + `lx_message_ux_and_wait_filtering_verify` 回归 + 静态检查
- **输入内容**：全量 `ui::main_content::lx` 与 `app::state::lx::chat::hybrid_view` 单元测试、PTY 回归套件 `tests/lx_message_ux_and_wait_filtering_verify.rs`（含 `◆ Usage · HH:MM`、`◆ Model switched · HH:MM`、`◆ Permission switched · HH:MM`、`◆ Working directory · HH:MM` 及 `wait_agent`/`hybrid wait`）、`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo build --bin lx --bin lxc`。
- **验证步骤**：
  1. `cargo test --lib -- ui::main_content::lx app::state::lx::chat::hybrid_view`
  2. `cargo test --test lx_message_ux_and_wait_filtering_verify -- --nocapture --test-threads=1`
  3. `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo build --bin lx --bin lxc`
  4. 核查全部 23 个修改/新增生产文件行数。
- **期望结果**：全部单元测试与 PTY 回归 0 失败，`fmt` 0 差异，`clippy --all-targets -D warnings` 0 warnings，全部生产文件 ≤ 1000 行。
- **实测结果**：**全部通过**：
  - `ui::main_content::lx` + `hybrid_view`：**1062 passed; 0 failed**；
  - `lx_tool_error_edit_and_subagent_reliability_verify`：**8 passed; 0 failed**（6.65s）；
  - `lx_message_ux_and_wait_filtering_verify`：**8 passed; 0 failed**（8.71s）；
  - `cargo fmt --check`：0 diff；`cargo clippy --all-targets -- -D warnings`：0 warnings / 0 errors；
  - 全部受影响生产文件均 ≤ 964 行（`subagent.rs` 669 行、`db/chat/subagent.rs` 拆出 `tree.rs` 后压至 884 行），E2E 测试文件 1495 行 ≤ 1500 行，`db/chat/subagent/tests.rs` 拆出 `tests/tree.rs` 后压至 1417 行 ≤ 1500 行。
