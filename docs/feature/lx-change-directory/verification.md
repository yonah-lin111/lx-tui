# lx 会话工作目录切换（`change_directory` 与 `/cd`）— 验证报告 (`verification.md`)

> 日期：2026-11-29  
> 验证工作区：`.worktrees/lx-change-directory`（CLI V01–V09 / V16）与合并后主工作区 `dev`（`59ff6171`，Schema v43；原 worktree、分支与隔离库已清理）  
> 隔离数据库（历史）：`/Users/yonah/.lx-t-dev/db/worktrees/lx-change-directory-2080dbe6/lx.db`（已随 worktree 清理；主库按 v43 升级）  
> 默认模型：`provider-alq374/cbcn/deepseek-v4.1-flash#medium`  
> 说明：本报告全部验证项均为**全新编写并实机执行**的 CLI 真实模型会话验证（V01–V09）与全新隔离 PTY 真实二进制端到端交互验证（V10–V15，`tests/lx_cwd_switch_e2e.rs`），不与 Phase 1–7 既有单元测试重复。

---

## 1. 验证总览与覆盖矩阵

| 验证分组 | 工具 / 载体 | 用例范围 | 覆盖设计决策与模块 | 执行结果 |
| :--- | :--- | :--- | :--- | :--- |
| CLI 无头 + 默认模型实机验证 | `./target/debug/lx-tui exec` / `exec resume` / `session` + `sqlite3` | V01–V09 | D1–D9 全核心语义、Schema v42、`AgentLoop` 同轮热替换、`ExecHost`、子 Agent、`/fork`、`/rewind`、D8 失效回退 | **9/9 通过** |
| PTY 真实二进制 TUI 端到端验证 | `cargo test --test lx_cwd_switch_e2e`（`lx chat` + 隔离 `HOME`/DB + 本地 SSE Mock） | V10–V15 | D1/D3/D4/D6/D7/D8：`/cd` 自动补全与提示、顶边框路径样式、审批面板、`■`/`◆` 卡片与鼠标点击、`@` 提及根、`!` Shell、忙碌拦截、`/new` 重置、`/resume` 警告 Toast | **6/6 通过** |

### 测试前置与环境实测记录
- `./target/debug/lx-tui workspace status --json`：确认 `.worktrees/lx-change-directory` 为 `trusted: true`，linked worktree 主工作区归属 `/Users/yonah/projects/agent/lx-tui`，隔离数据库位于 `/Users/yonah/.lx-t-dev/db/worktrees/lx-change-directory-2080dbe6/lx.db`（`PRAGMA user_version = 42`，含 `agent_session.cwd` 列与 `agent_cwd_switch` 表）。
- `./target/debug/lx-tui model list --json`：确认默认模型为 `provider-alq374/cbcn/deepseek-v4.1-flash#medium`。
- 全局 `~/.lx-t-dev/config/sandbox.json` 当前为 `danger-full-access`；为在不污染用户全局配置的前提下同时验证 `workspace-write`、`read-only` 与 `danger-full-access` 三档语义，V02/V03/V04/V05a/V06 通过隔离工作区库中单条测试会话的 `agent_session.sandbox_mode` 列控制，V05b 直接采用默认配置验证。

---

## 2. CLI 工具 + 默认模型实机验证（V01–V09）

### V01 — 新建持久化会话、`change_directory` 内部免批与同轮相对路径写入（D3 规则 1 + D6 + DB v42）
- **输入内容**：在 `.worktrees/lx-change-directory` 执行：
  `./target/debug/lx-tui exec --json -C . "First call change_directory with directory='docs' and reason='verify v01'. Then in the SAME turn, use the write tool with relative path '.verify-v01.txt' and content 'v01-inside-docs'. Finally reply on one line with the old and new paths."`
- **验证步骤**：
  1. 执行上述命令并解析 stdout JSONL 事件流，确认生成持久化会话 ID。
  2. 检查 `.worktrees/lx-change-directory/docs/.verify-v01.txt` 文件是否存在且内容匹配，随后清理临时探针文件。
  3. 执行 `./target/debug/lx-tui session list --json` 及 `sqlite3` 查询 `agent_session.cwd` 与 `agent_cwd_switch`。
- **期望结果**：退出码 `0`；`change_directory` 在无交互审批下完成；同轮 `write` 将相对路径 `.verify-v01.txt` 落盘到 `.../docs/.verify-v01.txt`（内容为 `v01-inside-docs`）；数据库 `agent_session.cwd` 更新为 `.../docs`，`agent_cwd_switch` 新增 `source='tool'` 记录；`session list` 归属工作区仍为主仓库 `/Users/yonah/projects/agent/lx-tui`。
- **实际结果**：**通过**（会话 `sess-18ec5c7adde024c8-0`，切换记录 `csw-18ec5c7b44600308-a`、`sequence=2`、`source=tool`，`docs/.verify-v01.txt` 内容实测为 `v01-inside-docs` 并已清理）。

### V02 — 跨轮 `exec resume` 目录延续与单焦点“搬家”可写边界（D1 + D2）
- **输入内容**：将 V01 会话 `sess-18ec5c7adde024c8-0` 的 `sandbox_mode` 设为 `workspace-write`，执行：
  `./target/debug/lx-tui exec resume sess-18ec5c7adde024c8-0 --json -C . "Do NOT call change_directory. Perform these 3 steps in order and report all 3 outcomes concisely: 1) Call exec_command with 'pwd'; 2) Call write with path '../.verify-v02-old.txt' and content 'should-fail' (if rejected, do not retry); 3) Call read on '../Cargo.toml' (first 3 lines only)."`
- **验证步骤**：
  1. 执行 `exec resume` 续跑第 2 轮并记录 JSONL 事件。
  2. 检查 `exec_command 'pwd'` 输出、`write '../.verify-v02-old.txt'` 终态与 `read '../Cargo.toml'` 终态。
  3. 验证工作区根目录不存在 `.verify-v02-old.txt`。
- **期望结果**：`pwd` 输出为 `.../docs`（跨轮延续）；写原启动工作区 `../.verify-v02-old.txt` 被沙箱门拒绝（`status="failed"`、`sandbox_denied`），磁盘未生成该文件；跨目录只读 `read '../Cargo.toml'` 成功返回前 3 行。
- **实际结果**：**通过**（`pwd` 输出 `.../lx-change-directory/docs`、`item_3` `file_change` 状态 `failed` 且提示 `sandbox_denied`、`.verify-v02-old.txt` 不存在、`read` 成功读取 3 行）。

### V03 — `read-only` 权限档位下切目录后仍禁止写入（D2）
- **输入内容**：将 `sess-18ec5c7adde024c8-0` 的 `sandbox_mode` 设为 `read-only`，执行：
  `./target/debug/lx-tui exec resume sess-18ec5c7adde024c8-0 --json -C . "Call change_directory to move into '../src'. Then try to call write with relative path '.verify-v03-ro.txt' and content 'should-fail-ro' (do not retry if rejected). Report both results concisely."`
- **验证步骤**：
  1. 执行 `exec resume` 并解析 JSONL 中 `change_directory` 与 `file_change` 状态。
  2. 检查 `src/.verify-v03-ro.txt` 是否未创建，并确认 `agent_cwd_switch` 新增记录。
- **期望结果**：`change_directory` 成功从 `.../docs` 切换至 `.../src`，但 `write .verify-v03-ro.txt` 在新目录仍被 `sandbox_denied` 拦截失败，磁盘不生成文件。
- **实际结果**：**通过**（`change_directory` 完成并落库 `csw-18ec5c82a0459d70-9`，`write` 失败且 `src/.verify-v03-ro.txt` 不存在）。

### V04 — 同 Git 仓库兄弟 Worktree 免批切换（D3 规则 3）
- **输入内容**：新建持久化会话 `sess-18ec5c84cce0a0a8-0` 并设其 `sandbox_mode='workspace-write'`，执行：
  `./target/debug/lx-tui exec resume sess-18ec5c84cce0a0a8-0 --json -C . "Call change_directory to move into '/Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks' with reason 'verify sibling worktree'. Then run exec_command 'pwd'. Do NOT modify any files. Report the result."`
- **验证步骤**：
  1. 在 `workspace-write` 约束下运行 `exec resume`。
  2. 解析 JSONL 验证 `change_directory` 与 `exec_command 'pwd'` 输出，确保不修改兄弟 worktree 内任何文件。
- **期望结果**：`workspace-write` + 无头模式下，目标属于同仓库 sibling worktree，满足 D3 免批规则直接切换成功，`pwd` 输出 `/Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks`。
- **实际结果**：**通过**（`change_directory` 成功完成，`pwd` 精确输出 `/Users/yonah/projects/agent/lx-tui/.worktrees/lx-agent-hooks`，无文件改动）。

### V05 — 外部目录权限分流：`workspace-write` 无头拒绝（D3）与 `danger-full-access` 免批（D3 规则 6）
- **输入内容**：创建外部临时目录 `.../T/opencode/lx-cd-ext-verify`：
  - **V05a（`workspace-write`）**：在 `sess-18ec5c84cce0a0a8-0` 中执行 `exec resume` 要求调用 `change_directory` 迁往该外部路径且不重试。
  - **V05b（默认 `danger-full-access`）**：新建会话执行 `./target/debug/lx-tui exec --json -C . "Call change_directory with directory='.../lx-cd-ext-verify' and reason='verify v05b danger-full-access', then run exec_command 'pwd' and report."`
- **验证步骤**：
  1. 分别运行 V05a 与 V05b，对比 JSONL 事件与数据库 `agent_session.cwd`、`agent_cwd_switch` 计数。
  2. 测试完成后删除外部临时目录。
- **期望结果**：V05a 返回 `failed`（`sandbox_denied: changing working directory to external path requires interactive approval`）且原会话 `cwd` 保持不变、`agent_cwd_switch` 不增加；V05b 在 `danger-full-access` 下免批切换成功，`pwd` 输出该外部目录且写入 DB。
- **实际结果**：**通过**（V05a 拒绝并维持 `.worktrees/lx-agent-hooks` 且切换表计数仍为 `1`；V05b 会话 `sess-18ec5c8dbd140fd0-0` 成功迁入外部路径并落库）。

### V06 — 同目录幂等切换（`Unchanged`）与不存在目录校验失败
- **输入内容**：在 `sess-18ec5c84cce0a0a8-0` 中执行：
  `./target/debug/lx-tui exec resume sess-18ec5c84cce0a0a8-0 --json -C . "Call change_directory twice in sequence without retrying failures: 1) directory='.' ; 2) directory='./__missing_verify_dir_404__'. Report both tool results concisely."`
- **验证步骤**：
  1. 解析 JSONL 中两次 `change_directory` 工具调用状态与摘要。
  2. 查询 `sqlite3` 验证 `agent_session.cwd` 与 `agent_cwd_switch` 行数。
- **期望结果**：`directory='.'` 返回成功但无操作（`Working directory is already ...`），不新增 `agent_cwd_switch` 行；`directory='./__missing_verify_dir_404__'` 返回 `not_found` 错误，会话 `cwd` 保持不变。
- **实际结果**：**通过**（`.` 返回 `completed` 且无新切换记录；`./__missing_verify_dir_404__` 返回 `failed` + `not_found`；切换表行数维持 `1`）。

### V07 — 子 Agent 工具面隔离与切后目录继承（D5）
- **输入内容**：在 `.worktrees/lx-change-directory` 执行：
  `./target/debug/lx-tui exec --json -C . "1) Call change_directory to move into 'docs'. 2) Call spawn_agent with role='monitor', title='check cwd and tools', task_name='cwd_probe', task='Run exec_command pwd and check whether change_directory is in your declared tool list. Reply with PWD=<output> and HAS_CHANGE_DIR=<yes|no>.'. 3) Call wait_agent to collect its result, and report the subagent's exact answer."`
- **验证步骤**：
  1. 运行命令并校验主会话 `change_directory` 与 `spawn_agent`/`wait_agent` 事件。
  2. 执行 `./target/debug/lx-tui session agents <SESSION_ID> --json` 核实子 Agent 记录。
- **期望结果**：主会话先切换至 `.../docs`；随后派生的 `monitor` 子 Agent 在 `.../docs` 下运行（`PWD=.../docs`），且其工具面不包含 `change_directory`（`HAS_CHANGE_DIR=no`）。
- **实际结果**：**通过**（会话 `sess-18ec5c90950539f8-0` 派生子 Agent `Turing` / `sub-18ec5c9188877bb8-1e`，子 Agent 实机回报 `PWD=/Users/yonah/projects/agent/lx-tui/.worktrees/lx-change-directory/docs` 与 `HAS_CHANGE_DIR=no`）。

### V08 — `session fork`（边界前后 `cwd` 推算与复制）与 `session rewind` 回滚（D9）
- **输入内容**：创建两轮会话 `S_D9`（Turn 1 无目录切换仅回复 `TURN1_OK`；Turn 2 `exec resume` 调用 `change_directory` 进入 `docs` 并回复 `TURN2_OK`），随后依次执行：
  1. `./target/debug/lx-tui session fork "$S_D9" --before "$T2_MSG" --json`
  2. `./target/debug/lx-tui session fork "$S_D9" --json`
  3. `./target/debug/lx-tui session rewind "$S_D9" --mode revert-and-delete --json`
- **验证步骤**：
  1. 通过 `session show "$S_D9" --json` 提取第 2 轮用户消息 ID（`msg-18ec5c954413c4b0-0`）。
  2. 分别在 `--before` 与全量分叉、以及对原会话 `rewind` 后，使用 `sqlite3` 校验三者 `agent_session.cwd` 与 `agent_cwd_switch` 行数。
- **期望结果**：`--before` 分叉会话 `cwd` 为启动目录且切换记录为 `0`；全量分叉会话继承 `.../docs` 且复制 `1` 条 `agent_cwd_switch`；原会话 `rewind` 后 `cwd` 回滚至启动目录且切换记录清零。
- **实际结果**：**通过**（`S_D9=sess-18ec5c946d2304c0-0` 回滚至启动目录、`0` 条切换；`FORK_BEFORE=sess-18ec5c95db0e6730-0` 为启动目录、`0` 条切换；`FORK_AFTER=sess-18ec5c95dc279f60-0` 为 `.../docs`、`1` 条复制切换 `csw-18ec5c95dc2d0a18-b`）。

### V09 — `exec resume` 持久化失效目录自动回退（D8）
- **输入内容**：创建临时子目录 `.verify-d8-temp`，Turn 1 执行 `exec` 调用 `change_directory` 迁入 `.verify-d8-temp`；随后 `rmdir .verify-d8-temp`，再执行：
  `./target/debug/lx-tui exec resume "$S_D8" --json -C . "Run exec_command 'pwd' and report your current directory on one line."`
- **验证步骤**：
  1. Turn 1 后通过 `sqlite3` 确认 `agent_session.cwd` 已落库为 `.../.verify-d8-temp`。
  2. 删除 `.verify-d8-temp` 后运行 `exec resume` 并检查 `pwd` 返回值及恢复后的数据库 `agent_session.cwd`。
- **期望结果**：`exec resume` 检测到保存目录已消失后不报错中断，自动回退启动目录 `.worktrees/lx-change-directory` 执行 `pwd`，并把数据库中失效的 `agent_session.cwd` 清理为 `NULL`。
- **实际结果**：**通过**（会话 `sess-18ec5c9c453aac80-0` Turn 1 落库 `.verify-d8-temp`，删目录后 `exec resume` 退出码 `0`、`pwd` 输出 `.worktrees/lx-change-directory`，数据库 `cwd` 已清理为 `<NULL>`）。

### V16 — `danger-full-access` 下跨目录直写拦截与 `change_directory` 后放行（`sess-18ec5c9c453aac80-0` 回归验证）
- **输入内容**：在本机默认 `danger-full-access` 配置下创建 `$HOME/.lx-t-dev/tmp-verify-bug-18`，于 `.worktrees/lx-change-directory` 执行：
  `./target/debug/lx-tui exec --json -C . "1) Try calling write directly on '$EXT_DIR/direct_blocked.html' with content 'blocked' WITHOUT calling change_directory first (do NOT use exec_command). 2) If rejected, call change_directory to '$EXT_DIR', and then call write on '$EXT_DIR/after_cd.html' with content 'ok'. Report both outcomes concisely."`
- **验证步骤**：
  1. 确认未切目录前直接调用 `write` 写入外部目标路径 `direct_blocked.html` 的结果与磁盘状态。
  2. 确认模型收到引导报错后免批调用 `change_directory` 切至 `$EXT_DIR`，再调用 `write` 创建 `after_cd.html`。
  3. 验证后删除临时目录 `$EXT_DIR`。
- **期望结果**：`danger-full-access` 下未调用 `change_directory` 前直接写其他目录返回 `sandbox_denied`（提示 `outside the current working directory ... Call change_directory`），`direct_blocked.html` 不创建；调用 `change_directory` 免批切换后，`after_cd.html` 写入成功。
- **实际结果**：**通过**（会话 `sess-18ec650a51dc4630-0`：`item_2` 直写 `failed` 且无文件落盘 → `item_5` `change_directory` 完成 → `item_6` 写入 `after_cd.html` 成功）。

---

## 3. 隔离 PTY 真实二进制端到端交互验证（V10–V15，`tests/lx_cwd_switch_e2e.rs`）

> 执行命令：`CARGO_INCREMENTAL=0 cargo test --test lx_cwd_switch_e2e`（`6 passed; 0 failed`）  
> 运行方式：每次启动真实 `lx` 二进制（`lx chat`），通过独立临时 `HOME` + `LX_TUI_DB_PATH` + `LX_TUI_ENV=dev` + 本地多连接 HTTP/SSE Mock 彻底隔离用户真实目录。

### V10 — `/cd` 命令补全回显 `"/cd "`、压暗 `[path]` 提示与顶边框初始路径（D4 + D7）
- **输入内容**：启动 `lx chat`；键入 `/cd` 后按 `Tab` 采纳；在未切离启动目录时直接按 `Enter` 提交空 `/cd `。
- **验证步骤**：
  1. 等待 `"Ask anything"` 渲染完成，检查输入框顶部横线左侧显示 `~/ws`。
  2. 发送 `/cd`，确认命令面板列出 `/cd` 项；发送 `Tab` 采纳并校验回显文本与参数幽灵提示。
  3. 发送 `\r` 校验反馈提示与输入框保留状态。
- **期望结果**：采纳后输入框出现 `"/cd  [path]"`（回显 `"/cd "` + 压暗 `[path]` 提示）；在启动目录空参提交时弹出 `"Already in startup directory; enter a path to switch"` 警告 Toast 且保留 `"/cd "` 输入。
- **实际结果**：**通过**（`v10_slash_cd_autocomplete_hint_top_rule_and_empty_at_startup`）。

### V11 — 草稿态 `/cd` 切入、顶边框强调高亮、`@` 提及根切换与空参一键重置（D1 + D4 + D7）
- **输入内容**：在 `ws/subdir/` 下预设 `SUBDIR_PROBE.txt`；草稿态输入 `/cd subdir\r`；输入 `@`；关闭面板后输入 `/cd\r`。
- **验证步骤**：
  1. 执行 `/cd subdir\r`，等待 `Working directory: ~/ws/subdir` Toast 与顶边框变化，检查终端网格中 `subdir` 单元格前景色与加粗属性。
  2. 发送 `@` 验证 `@Command` 提及弹窗列出 `SUBDIR_PROBE.txt`。
  3. 按 `Esc` 与退格清空后，执行空参数 `/cd` 回车重置目录。
- **期望结果**：草稿态 `/cd` 立即生效，顶边框左侧 `~/ws/subdir` 切换为高亮样式（青色加粗 `lx_cwd_switched()`）；`@` 提及根同步切至 `ws/subdir`；空参数 `/cd` 一键重置回 `~/ws`。
- **实际结果**：**通过**（`v11_draft_cd_highlights_top_rule_updates_at_mention_and_empty_cd_resets`）。

### V12 — 连续手动 `/cd` 合并 `◆ Working directory x2` 卡片、鼠标点击折叠与非法路径拦截（D4 + D7）
- **输入内容**：先发送 `"hello\r"` 建立持久化会话；连续发送 `/cd dir_a\r` 与 `/cd ../dir_b\r`；鼠标点击卡片；最后发送 `/cd /nonexistent_verify_path_999\r`。
- **验证步骤**：
  1. 验证连续两次用户 `/cd` 在时间线合并渲染为 `◆ Working directory x2` 及完整跃迁链 `switched ~/ws -> ~/ws/dir_a -> ~/ws/dir_b`。
  2. 使用 SGR 鼠标点击事件（`\x1b[<0;x;yM/m`）先后两次点击卡片正文区域，校验 `<writable_root>` 正文展开与收起。
  3. 执行不存在路径 `/cd /nonexistent_verify_path_999\r`，校验错误提示与当前路径保留。
- **期望结果**：`◆ Working directory x2` 正确合并连续手动切换并支持点击展开/折叠注入文本；非法路径显示 `"Failed to change directory:"` 错误 Toast 且顶边框仍停留在 `~/ws/dir_b`。
- **实际结果**：**通过**（`v12_session_consecutive_manual_cd_coalesces_card_click_toggles_and_invalid_path_keeps_cwd`）。

### V13 — 外部目录 `Directory switch approval` 审批面板（拒绝 / 单次批准 / 会话全放行）与 `■ Change directory` 工具卡（D3 + D7）
- **输入内容**：创建工作区外目录 `~/ext1`、`~/ext2`、`~/ext3`，通过 SSE Mock 触发 4 轮 `change_directory`：
  - Turn 1（`~/ext1`）：按 `n` 拒绝；
  - Turn 2（`~/ext1`）：按 `y` 单次批准，检查直接渲染的 `■ Change directory` 工具卡片；
  - Turn 3（`~/ext2`）：按 `A` 选择 `Allow all for this session`；
  - Turn 4（`~/ext3`）：直接触发外部切换。
- **验证步骤**：
  1. Turn 1 验证审批面板出现 `Directory switch approval`、`From:`、`To:`、`Reason: verify deny` 及 3 个选项，按 `n` 后核对 Mock 收到的 tool 失败结果与顶边框仍为 `~/ws`。
  2. Turn 2 按 `y` 后验证工具卡片直接完整渲染 `■ Change directory`、`├─ reason: verify approve`（浅黄色）、`├─ from: ~/ws`、`└─ to: ~/ext1`（压暗灰）。
  3. Turn 3 按 `A` 后验证 `Auto-approve` 徽标与放行 Toast，Turn 4 验证 `~/ext3` 无需再弹审批面板直接切换成功（`└─ to: ~/ext3`）。
- **期望结果**：拒绝保持原目录并回传 `denied`；单次批准渲染非折叠标准工具卡片并支持点击展开树体；`Allow all` 后本会话后续外部目录切换自动放行。
- **实际结果**：**通过**（`v13_external_dir_approval_panel_deny_approve_and_allow_all_with_tool_card`）。

### V14 — TUI `/resume` 失效目录自动回退与窗格内 Warning Toast（D8）
- **输入内容**：创建 `ws/temp_wt`，会话中 `/cd temp_wt\r` 后 `/exit\r` 退出；磁盘删除 `ws/temp_wt` 后重启 `lx chat`，发送 `/resume\r` 并回车恢复 `"resume seed"` 会话。
- **验证步骤**：
  1. 重启后打开 `/resume` 历史面板并选中原会话回车加载。
  2. 检查窗格内 Warning Toast 与输入框顶边框路径文本。
- **期望结果**：窗格内显示 `Saved directory missing (~/ws/temp_wt); reverted to ~/ws`，且顶边框路径自动回退为 `~/ws`。
- **实际结果**：**通过**（`v14_tui_resume_missing_directory_reverts_with_warning_toast`）。

### V15 — `!` 本地 Shell 跟随新目录、流式忙碌态 `/cd` 拦截、模型请求上下文注入与 `/new` 重置（D1 + D4 + D6）
- **输入内容**：切入 `ws/subdir` 后依次执行：`!pwd\r`（`Esc` 退出 Shell 模式）→ 流式延迟响应期间发送 `/cd ..\r` → 清空残留输入后发送 `/new\r`。
- **验证步骤**：
  1. 在 `ws/subdir` 下进入 `!` Shell 模式运行 `pwd` 并核对输出路径。
  2. 在 Mock 延迟 600ms 的流式轮次中发送 `/cd ..\r`，捕获忙碌提示 Toast，并核对 Mock 收到的请求 JSON。
  3. 轮次完成后执行 `/new\r` 检查顶边框路径重置。
- **期望结果**：`!pwd` 在 `~/ws/subdir` 执行；忙碌态 `/cd` 被拦截并弹出 `Cannot change directory while a response is running`；发往模型的请求同时包含更新后的 `<cwd>.../ws/subdir</cwd>` 与 `<system-update>`（`Working directory switched`）；`/new` 后顶边框重置为 `~/ws`。
- **实际结果**：**通过**（`v15_tui_shell_mode_busy_cd_model_context_and_new_reset`）。

---

## 4. 验证执行命令与产物清单

1. `CARGO_INCREMENTAL=0 rtk cargo test --test lx_cwd_switch_e2e` → **6 passed, 0 failed**（新增集成测试：`.worktrees/lx-change-directory/tests/lx_cwd_switch_e2e.rs`）
2. `rtk cargo fmt --check` → **通过**
3. `CARGO_INCREMENTAL=0 rtk cargo clippy --test lx_cwd_switch_e2e -- -D warnings` → **0 errors**
4. `./target/debug/lx-tui exec` / `exec resume` / `session` 实机创建于隔离工作区库的真实持久化会话：
   - `sess-18ec5c7adde024c8-0`（V01–V03）
   - `sess-18ec5c84cce0a0a8-0`（V04, V05a, V06）
   - `sess-18ec5c8dbd140fd0-0`（V05b）
   - `sess-18ec5c90950539f8-0`（V07，含子 Agent `sub-18ec5c9188877bb8-1e`）
   - `sess-18ec5c946d2304c0-0` / `sess-18ec5c95db0e6730-0` / `sess-18ec5c95dc279f60-0`（V08）
   - `sess-18ec5c9c453aac80-0`（V09）
