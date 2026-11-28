# 内部 `lx` 跨工作区隔离与侧栏 Agents 会话绑定：Code Review 报告

> 分支：`feat/lx-worktree-isolation-and-agent-session-binding`（基线 `0d06d2b3..b3a55bf7`，含后续 `dev` 冲突合入 `bd05f7f7`）
> 日期：2026-11-28
> 状态：**已全部按 P0 → P3 修复并完成回归测试，已合并至 `dev` 主分支并清理 worktree 与特性分支**
> 结论：共发现 **17 项问题**（**P0: 3 项**、**P1: 6 项**、**P2: 5 项**、**P3: 3 项**），核心集中在宿主数据库继承边界、跨进程文件锁作用域、非本地 `lx` 模式上报、运行中会签/切会话竞态、命令剥离与 Codex rollout 标题解析，已按 P0 → P3 顺序全部修复并补齐回归测试。

---

## 问题总览（按 P0 → P3 排序）

| 优先级 | 编号 | 关键点 | 主要涉及位置 |
|---|---|---|---|
| **P0** | P0-1 | 窗格内重编/调试其他 worktree 时 `LX_TUI_HOST_DB` 优先级高于 `CARGO_MANIFEST_DIR` 与 `LX_TUI_ENV`，反向写坏宿主库 | `src/db/mod.rs`、`scripts/lx`、`src/pty/mod.rs` |
| **P0** | P0-2 | 宿主 `lx-tui` 与嵌套 `lx`/CLI 的跨进程锁落入互不相交目录，会话锁与路径锁失效 | `src/platform/lock.rs` |
| **P0** | P0-3 | `sync_session_osc` 在 `AiWeb` / `Automation`（OpenClaw）模式下上报非本地 ID，点击重开必败 | `src/event/standalone.rs` |
| **P1** | P1-1 | linked worktree 执行 `lx chat --session <ID>` 首帧 `git` 元数据未就绪，子 Agent 与 Hybrid 外部会话查询错键丢失 | `src/event/standalone.rs`、`src/app/update/chat/session.rs` |
| **P1** | P1-2 | `activate_agent_item` 未清残留 OSC 标题且 `maybe_schedule_sync` 未跳过 `restoring_agent`，旧会话标题反咬覆盖新绑定 | `src/app/update/bind_session.rs`、`src/event/agent_session.rs` |
| **P1** | P1-3 | `activate_agent_item` 向运行中非 shell（如 `vim`/`ssh`）盲注入命令，且缺失 `terminal_agent_command` 时硬编码回落易报 `command not found` | `src/app/update/bind_session.rs`、`src/app/update/pane/runtime.rs`、`src/event/session.rs` |
| **P1** | P1-4 | `manual: true` 未参与匹配仲裁、Level 3 `last_seen_ts == 0` 哨兵/多路 `working` 掉入 `focused` 抢绑、过期 `AgentSessionSynced` 跨进程覆盖 | `src/agent_session/matcher.rs`、`src/event/agent_session.rs`、`src/app/update/bind_session.rs` |
| **P1** | P1-5 | `parse_session_from_argv` 将无参后接 flag 误作 `session_id`；`strip_resume_args` / `build_resume_command` 未剥离无参 `resume` / `--continue` 导致命令损坏 | `src/agent_session/mod.rs` |
| **P1** | P1-6 | Codex rollout 真实格式使用 `item_completed`（`UserMessage`）与 `response_item`（`role: "user"`），现有只认 `user_message` 导致标题普遍丢失 | `src/agent_session/discovery.rs` |
| **P2** | P2-1 | `resolve_host_lx_exe` 未校验同目录 `lx` 修改时间与可执行权限，常规 `cargo run` 易注入陈旧 `lx` | `src/pty/mod.rs`、`src/detect/mod.rs` |
| **P2** | P2-2 | `lx` 异步生成标题或 `/rename` 后无法同步侧栏；`unbind_agent_session` 未清理 `terminal.lx_session_id`；退出后手动重启裸进程误沿用旧绑定 | `src/app/update/pane/runtime.rs`、`src/app/update/bind_session.rs` |
| **P2** | P2-3 | `opencode` 未按 `MAX(time_updated, time_viewed)` 排序截断、`parse_utc_datetime_ms` 忽略非 `+00:00` 偏移、`file_uri_to_path` 未处理 `file://localhost/`、SQLite 标题未做单行净化 | `src/db/external_agents.rs`、`src/agent_session/discovery.rs` |
| **P2** | P2-4 | `CustomPasteItem` 保留 `#[serde(deny_unknown_fields)]` 存在共享配置退回风险；`WorkspaceContext::db_path()` 与 `workspace status` 漏掉 `LX_TUI_HOST_DB` | `src/config/paste.rs`、`src/cli/context.rs`、`src/cli/workspace/exec.rs` |
| **P2** | P2-5 | `AgentSessionTracker` 按未归一化 `ws_cwd` 分组；`BindSession` 遗漏手势清理、鼠标确认未滚动工作区列表及 `(bound)` 选中前景色被覆盖 | `src/event/agent_session.rs`、`src/app/update/{selection/mod.rs,quit.rs,agent_title.rs}`、`src/event/mouse/press.rs`、`src/ui/overlay/bind_session.rs` |
| **P3** | P3-1 | `title_matches` 未优先精确匹配；`sync_pane_agent_session` 在 `title == None` 时擦除已有标题 | `src/agent_session/matcher.rs`、`src/app/update/bind_session.rs` |
| **P3** | P3-2 | Codex `MAX_CODEX_SCAN_FILES = 300` 先截断后过滤项目；`resolve_process_name` `-r` 状态粘滞及 Linux `cmdline` 丢弃空串 | `src/agent_session/discovery.rs`、`src/platform/process.rs` |
| **P3** | P3-3 | 死常量 `AGENT_EXITED_LABEL`、`src/db/tests.rs` 超 1500 行上限、`src/db/mod.rs` 逼近 1000 行红线及规范/feature 文档差异 | `src/ui/text/workspace.rs`、`src/db/{mod.rs,tests.rs}`、`docs/` |

---

## 详细审查发现与根因分析

### P0（阻塞性隔离缺陷与必败路径）

#### [P0-1] 嵌套窗格重编或调试其他 worktree 时 `LX_TUI_HOST_DB` 覆盖 `CARGO_MANIFEST_DIR` 隔离，反向污染宿主数据库
- **关键点**：`default_db_path_with` 对 `LX_TUI_HOST_DB` 的无条件优先 + `scripts/lx` 重编路径未清 `LX_TUI_HOST_DB` + `PtySession::spawn_with_host` 未清理残余变量。
- **错误原因**：
  1. 宿主机打开子 PTY 时注入 `LX_TUI_PANE=1` 与 `LX_TUI_HOST_DB=<宿主 DB>`。当开发者在窗格内切到另一个 linked worktree（例如带有更高 `SCHEMA_VERSION`）执行 `LX_TUI_REBUILD=1 lx`、`cargo run --bin lx -- chat`，或因宿主 `LX_TUI_HOST_EXE` 失效使 `scripts/lx` 回退到当前目录 `cargo build` 时，新构建的二进制虽通过 `CARGO_MANIFEST_DIR` 算出自己的 worktree 隔离根，却在 `default_db_path_with`（`src/db/mod.rs:926-940`）被 `LX_TUI_HOST_DB` 提前拦截，直接打开并升级宿主的 `~/.lx-t-dev/db/lx.db`，进而导致主工作区内部 `lx` 启动报 `UnsupportedSchema`。
  2. 同理，在窗格内显式设置 `LX_TUI_ENV=dev` / `prod` 也会被 `LX_TUI_HOST_DB` 吞掉；且当外层进程本身处于 `env -u LX_TUI_PANE` 的环境且 `host_exe`/`host_db` 为 `None` 时，`PtySession::spawn_with_host` 未执行 `env_remove`，会泄漏外层残留变量。
- **修复方案**：
  - `PtyHostContext` 增加 `host_manifest_dir: Option<String>`（注入 `LX_TUI_HOST_MANIFEST_DIR`），`spawn_with_host` 对 `None` 字段显式 `env_remove`。
  - `inherited_host_db_path()` 仅在（1）`LX_TUI_PANE` 激活、（2）未显式设置 `LX_TUI_ENV`/`LX_ENV`、（3）`LX_TUI_HOST_MANIFEST_DIR` 为空或与当前二进制 `env!("CARGO_MANIFEST_DIR")` 一致时生效。
  - `scripts/lx` 在未走 `LX_TUI_HOST_EXE` 快速直通路径（`LX_TUI_REBUILD=1` 或回退编译）时执行 `unset LX_TUI_HOST_DB LX_TUI_HOST_EXE LX_TUI_HOST_MANIFEST_DIR`。

#### [P0-2] 宿主 `lx-tui` 与嵌套 `lx`/CLI 的跨进程锁目录分裂，并发写保护失效
- **关键点**：`lock_root()` 在默认入口与 `inherited_host_db_path()` 入口返回两套互不相交的目录。
- **错误原因**：
  - 宿主 `lx-tui` 未设置 `LX_TUI_DB_PATH` 也未处于 `LX_TUI_PANE=1`，因此 `src/platform/lock.rs:67-91` 返回 `~/.lx-t-dev/locks`（即使运行在 worktree 隔离库上）。
  - 窗格内 `lx` 或 CLI 命中 `inherited_host_db_path()`，进入 `db_scoped_lock_root`（`src/platform/lock.rs:93-98`），返回 `~/.lx-t/locks/db-<hash>`。
  - 结果：同一份 SQLite 数据库上的 `try_lock_session` 与 `lock_paths` 落在两个完全不同的目录，互斥锁形同虚设，并在 dev 模式下向 `~/.lx-t/locks` 写入。
- **修复方案**：
  - `lock_root()` 统一根据进程实际打开/解析的目标数据库路径计算：若目标路径为标准默认主 dev 库（`~/.lx-t-dev/db/lx.db`）走 `~/.lx-t-dev/locks`，为标准默认 prod 库（`~/.lx-t/db/lx.db`）走 `~/.lx-t/locks`，其余隔离 worktree 库或显式 `LX_TUI_DB_PATH` 一律走按 DB 路径哈希隔离的锁目录（`~/.lx-t[-dev]/locks/db-<hash>`）；同时在 `Database::open_default`（非测试环境）将已打开的 DB 路径缓存到进程级 `OnceLock`，避免 `lock_paths` 高频调用反复触发 `git`。

#### [P0-3] `sync_session_osc` 在 `AiWeb` / `Automation`（OpenClaw）模式下发射非本地会话 ID，重开必败
- **关键点**：`sync_session_osc` 未检查 `pane.lx.entry.uses_local_chat()`。
- **错误原因**：
  - `src/event/standalone.rs:847-862` 无条件读取 `pane.lx.chat.session_id`。当用户在内部 `lx` 切换到 `AiWeb`（生成 `ai-web-*`）或 `Automation`（生成 `openclaw:*`）并发起对话时，`OSC 777;lx-session` 会将非本地 ID 写入外层 `pane.terminal_agent_session`。
  - 退出后通过点击或 `Restart` 以 `lx chat --session ai-web-...` 拉起时，`load_chat_session_into_pane` 只认本地 SQLite `source = 'native'`，必然失败并弹 `"Session not found"`。
- **修复方案**：`sync_session_osc` 仅当 `pane.lx.entry.uses_local_chat()` 为真时才输出 `session_id`，切换到 `AiWeb`/`Automation` 时按 `None` 处理（曾上报过本地会话则发出 `none` 清除外层绑定）。

---

### P1（核心功能缺陷：数据丢失、切会话串号与命令损坏）

#### [P1-1] linked worktree 执行 `lx chat --session <ID>` 首帧以 worktree 路径而非 `repo_root` 查询子 Agent 与 Hybrid 外部会话
- **关键点**：`standalone::run_loop` 初始化时 `workspace.git` 尚未异步刷新，首帧 `Effect` 拿错工作区键。
- **错误原因**：
  - `src/event/standalone.rs:150-153` 先 `seed_git_requests(state)`（仅入队、未填充 `workspace.git`），紧接着执行 `restore_standalone_session`。
  - `restore_standalone_session` 加载消息时入队的 `Effect::ListSubagents` 与 `Effect::LoadExternalAgents` 在第 1 帧（`standalone.rs:268-274`）就被消费，而 `git::pump_git_queries`（`290` 行）尚未运行。由于 `workspace.git` 为 `None`，`state.chat_session_key_for_pane` 退化返回 linked worktree 自身目录而非 `repo_root`，导致恢复会话时子 Agent 卡片与 Hybrid 外部历史为空；仓库外路径的 linked worktree 还会使 `set_project_root` 首帧偏离仓库根。
- **修复方案**：在 `restore_standalone_session` 同步获取到 `git::list_worktrees` 后立即把主仓与分支信息写入 `state`（同步完成 `apply_git_refresh` 语义），确保 `resume_chat_session_into_pane` 与第 1 帧全部后续 `Effect` 均使用正确的 `repo_root`。

#### [P1-2] `activate_agent_item` 未清理陈旧 OSC 标题且 `maybe_schedule_sync` 未跳过 `restoring_agent`，新绑定被旧标题反咬改回
- **关键点**：存活 shell 重开期间，旧 `OSC 0` 标题触发后台匹配在子进程起来前反覆覆盖刚绑定的 `session_id`。
- **错误原因**：
  - 底层 shell 仍存活的窗格在上一轮 Agent 退出时，虽然 `tracker.clear_pane` 清除了 `last_osc_titles`，但 `pane.terminal.title()` 仍停留在上一轮的标题（如 `"OC | Old"`）。
  - 点击或 `Bind session` 改绑 `ses_new` 并写入 `pending_launch` + `restoring_agent` 后，`maybe_schedule_sync`（`src/event/agent_session.rs:142-165`）未跳过 `pane.restoring_agent.is_some()` 或 `pane.pending_launch.is_some()` 的窗格，发现 `last_osc_titles` 与 `terminal.title()` 不同立刻跑 Level 2，在新进程尚未接管标题前把 `ses_new` 改回 `ses_old`。
- **修复方案**：`activate_agent_item` 在复用存活 shell 拉起前清理旧终端追踪状态（并引入窗格会话切换代数/清除旧 `osc_title` 快照），`maybe_schedule_sync` 跳过 `pane.restoring_agent.is_some() || pane.pending_launch.is_some()` 的启动期窗格。

#### [P1-3] `activate_agent_item` 向运行中非 shell 程序盲注入命令，且手动启动的 `lx-tui`/别名缺失命令回退失败
- **关键点**：未判定前台进程是否回到空闲 shell，且缺失命令时硬编码回落 `launch_names(kind)[0]`。
- **错误原因**：
  1. `opencode`/`claude` 退出到 shell 后，若用户在同窗格运行 `vim`/`less`/`ssh` 等交互程序，此时 `pane.exited == false` 且 `pane.agent.is_none()`；点击侧栏已退出项直接写 `pending_launch` 会把 resume 命令行直接敲进 `vim`/`ssh`。
  2. 若 PTY 写入失败时 `activate_agent_item` 已把 `pane.agent` 设为 `Some` 并挂上 5 秒 `restoring_agent`，会导致侧栏出现 5 秒假运行态。
  3. 用户在无 `lx` 只有 `/path/to/lx-tui` 或 `opencode2` 的环境下手动在 shell 启动过 Agent 时，`terminal_agent_command` 缺省会硬编码回退 `"lx"` / `"opencode"`，点击重开或 `Restart` 报 `command not found`。
- **修复方案**：
  - 在 `Pane` 增加内存态 `terminal_in_shell: bool`（由 `poll_active_agents_with_tracker` 根据 `foreground_process_info` 是否为空或常见 shell 维护；同时在识别到前景 Agent 且 `terminal_agent_command.is_none()` 时从非通用运行时 `argv[0]` 提取实际命令）。
  - `activate_agent_item` 仅在 `!pane.exited && pane.terminal_in_shell` 时直写存活 shell，否则走 `restart_terminal_agent` 重建干净 PTY。
  - 基础命令回退：`AgentKind::Lx` 优先 `resolve_host_lx_exe(current_exe)`，外部 Agent 优先匹配 `state.installed_agents`，最后回退 `launch_names(kind)[0]`。

#### [P1-4] `AgentSessionBinding.manual` 未参与匹配、Level 3 哨兵/并发歧义与过期回投存在串号和漏绑
- **关键点**：`manual` 标志形同虚设、`last_seen_activity_ts == 0` 哨兵语义冲突、多 `working` 掉入 `focused`、过期异步结果跨进程覆盖。
- **错误原因**：
  1. `PaneProbeInput` 缺失 `manual: bool`，`sync_pane_agent_session` 写死 `manual: false`，导致用户 `Bind session` 手动绑定的历史会话会被同工作区任意 Level 3 增量抢绑覆盖。
  2. `last_seen_activity_ts == 0` 混用“未初始化”与“空工作区基线”，新工作区第一条会话创建时会被当成基线吞掉，首轮不绑。
  3. Level 3 当 `working.len() >= 2` 时掉进 `else` 分支按 `focused.len() == 1` 错绑；且 `unresolved` 未过滤已有 `current_session_id` 的窗格；`matcher.rs:274` 提前推进 `last_seen_activity_ts` 且全员退出后基线未清理。
  4. `maybe_schedule_sync` 未校验任务代次与目标 `pid`，同窗格退出旧进程立即重开新进程时，在途 `AgentSessionSynced` 会污染新进程；`clear_pane` 也未清除 `consumed_argv`。
- **修复方案**：
  - `PaneProbeInput` 增加 `manual: bool`；Level 3 禁止覆盖 `manual == true` 或已有绑定且存在未绑定窗格的目标；`sync_pane_agent_session` 在同 `session_id` 刷新标题时保留原 `manual` 值。
  - `last_seen_activity_ts` 改为 `Option<i64>`，工作区无存活同类窗格时清理其基线；`working.len() > 1` 直接放弃本次归属；仅在产出真实更新或确认全部未命中非歧义状态时推进基线。
  - `AgentSessionTracker` 为每次后台同步生成递增 `sync_generation` 并随更新携带 `expected_pid`，在 `apply_sync_updates` 中核对 `pane.terminal_agent_pid == expected_pid`；进程换 PID 或退出时清理 `consumed_argv`。

#### [P1-5] `parse_session_from_argv` 与 `strip_resume_args`/`build_resume_command` 在无参标志与 `--continue` 下损坏命令
- **关键点**：缺少 `-` 前缀校验与无参标志/`--continue` 剥离不彻底。
- **错误原因**：
  1. `src/agent_session/mod.rs:180-218` 仅 Codex 检查了 `!candidate.starts_with('-')`，对 `claude --resume --model opus` 等会把 `--model` 解析成 `session_id`。
  2. 原命令为 `codex resume`、`claude --resume` 或含 `-c`/`--continue` 时，在拼装特定 `session_id` 的恢复命令时未剥离旧的无参标志或 `--continue`，生成 `codex resume resume <id>`、`claude --resume --resume <id>`、`claude --continue --resume <id>` 等错误命令。
- **修复方案**：
  - `parse_session_from_argv` 为所有 Agent 的空格分隔值参数统一校验 `!candidate.starts_with('-')`。
  - 当 `build_resume_command` 传入 `Some(id)` 需要拼接具体会话恢复命令时，在剥离带参旧恢复标志的基础上同步剥离无参 `resume` / `--resume` / `-r` / `-s` / `--session` / `--conversation` 及冲突的 `-c` / `--continue`；当 `session_id` 为 `None` 时保留 `strip_resume_args` 原有语义（不误删交互式 `claude --resume`）。

#### [P1-6] Codex rollout 标题提取与真实格式不匹配
- **关键点**：`parse_codex_rollout_meta` 仅认旧式 `payload.type == "user_message"`。
- **错误原因**：真实 `~/.codex/sessions/.../rollout-*.jsonl` 中前几行是 `<INSTRUCTIONS>` / `<environment_context>` 注入块，真实用户输入主要出现在 `event_msg`（`payload.type == "item_completed"`, `payload.item.type == "UserMessage"`, `item.content[].text`）与 `response_item`（`payload.type == "message"`, `payload.role == "user"`, `content[].text`），且可能位于前 40 行内较靠后位置。现有逻辑导致无 `history.jsonl` 命中时 Codex 会话标题全部为 `None`。
- **修复方案**：扩展 `parse_codex_rollout_meta` 支持 `UserMessage` 与 `response_item`（`role == "user"`）正文提取，过滤 `<` 开头或 `# AGENTS.md` 系统提示注入块，并将探测行数提升到 80 行。

---

### P2（排序、同步滞后、路径/时区与交互收尾缺陷）

#### [P2-1] `resolve_host_lx_exe` 未校验同目录 `lx` 新鲜度与可执行权限
- **关键点**：`cargo run` 默认只编译 `lx-tui`，若同目录残留旧 `lx` 会被误选为宿主可执行文件。
- **错误原因**：`src/pty/mod.rs:37-47` 只判断 `sibling.is_file()`，未核对可执行权限与修改时间是否早于 `current_exe`。`src/detect/mod.rs:51, 74-88` 若 PATH 中存在旧版 `lx-tui` 也会跳过 `with_builtin_lx` 兜底。
- **修复方案**：`resolve_host_lx_exe` 在同目录存在 `lx` 时额外校验可执行权限（Unix `mode & 0o111 != 0`）及 `sibling_mtime >= exe_mtime`（若 `lx` 旧于 `current_exe` 则直接回退 `current_exe`）；`installed_agents_with_builtin_lx` 优先保证内置 `lx` 走当前二进制路径或快速直通命令。

#### [P2-2] `lx` 异步生成的标题与 `/rename` 无法同步侧栏；`unbind_agent_session` 漏清 `lx_session_id`；同窗格退出后重开裸进程沿用旧绑定
- **关键点**：`lx` 标题二次更新盲区、`lx_session_id` 复活与同种 Agent 手动裸重启残留旧绑定。
- **错误原因**：
  1. `TitleGenerated` 与 `/rename` 只更新 `OSC 0` 不触发 `OSC 777;lx-session`，`feed_pane` 与 `maybe_schedule_sync` 均不刷新已有 `Lx` 绑定的标题。
  2. `unbind_agent_session` 未调用 `pane_state.terminal.clear_lx_session_id()`。
  3. 已退出保留态下用户在 shell 手动执行无参同类型 Agent 时，`update_pane_agent` 因种类未变而保留上一轮死掉的 `terminal_agent_session`。
- **修复方案**：
  - `feed_pane` 在已绑定 `AgentKind::Lx` 时若捕获到有效的 `lx-* · <title>` 变化，同步更新 `binding.title`（保持 `manual`）并标脏。
  - `unbind_agent_session` 同步调用 `pane_state.terminal.clear_lx_session_id()`。
  - `update_pane_agent` 在 `was_exited == true` 且非本次 `pending_launch` / `restoring_agent` 触发（即用户在 shell 手动新启进程）且进程无显式 resume `argv` 时，清理残留的旧 `terminal_agent_session` 与 `lx_session_id`。

#### [P2-3] `opencode` 未按 `time_viewed` 排序、`parse_utc_datetime_ms` 忽略非 UTC 偏移、`file_uri_to_path` 忽略 `file://localhost/` 与标题未净化换行
- **关键点**：SQL 排序截断、本地时区偏移、RFC 8089 URI 与多行标题渲染宽度失真。
- **错误原因**：
  - `src/db/external_agents.rs:129-171` 中 `session_v2` SQL 只按 `time_updated DESC` 排序并在 `limit` 处 `break`，切入早期历史会话（只刷新 `time_viewed`）超过 `limit` 时会被丢弃。
  - `parse_utc_datetime_ms` 抛弃 `+HH:MM`/`-HH:MM` 偏移量。
  - `file_uri_to_path` 未识别 `file://localhost/`。
  - `lx` / `opencode` / `agy` 标题未折叠 `\n`/`\r`/`\t` 等空白，导致 UI 单行截断与对齐宽度失准。
- **修复方案**：`session_v2` SQL 改为 `ORDER BY MAX(time_updated, COALESCE(time_viewed, 0)) DESC`（且 `discover_opencode_sessions_at` 统一走 `finalize_summaries` 排序）；`parse_utc_datetime_ms` 解析并换算 `±HH:MM`/`±HHMM` 时区偏移；`file_uri_to_path` 兼容 `file://localhost/`；`external_agents.rs` 统一折叠多行空白至单行（上限 120 字符）。

#### [P2-4] `CustomPasteItem` 保留 `#[serde(deny_unknown_fields)]` 与 `WorkspaceContext::db_path()` 遗漏覆写链
- **关键点**：共享配置兼容性隐患与 CLI 路径打印/实际打开不一致。
- **错误原因**：`src/config/paste.rs:155` 使用 `#[serde(deny_unknown_fields)]`；`src/cli/context.rs:90-94` 的 `WorkspaceContext::db_path()` 直接调用 `db::database_path(...)`、未走 `db::default_db_path(...)`，`src/cli/workspace/exec.rs:461-471` 的 `database_file` 亦漏掉 `LX_TUI_HOST_DB`。
- **修复方案**：移除 `CustomPasteItem` 的 `#[serde(deny_unknown_fields)]`；`WorkspaceContext::db_path()` 与 `database_file()` 统一委托 `db::default_db_path`。

#### [P2-5] `AgentSessionTracker` 路径键未归一化、`BindSession` 收尾遗漏与 `(bound)` 选中颜色被覆盖
- **关键点**：`ws_cwd` 分组分裂、弹窗手势/滚动条残留、鼠标确认缺 `ensure_workspace_visible`、选中行 `(bound)` 前景色失真。
- **错误原因**：
  - `src/event/agent_session.rs:153-188` 直接用未归一化的 `PathBuf` 作为分组与 `last_seen_ts` 键。
  - `stop_active_selection_drags` / `clear_active_gestures` / `close_agent_overlays_for_pane` 遗漏清理 `bind_session_scroll_drag` / `bind_session_click`。
  - `src/event/mouse/press.rs:113-118` 对 `NewAgent` / `BindSession` 确认后未调用 `ensure_workspace_visible`。
  - `src/ui/overlay/bind_session.rs:390` 的 `style::accent().patch(highlight)` 让 `overlay_selection().fg` 覆盖了强调色。
- **修复方案**：统一对 `ws_cwd` 做 `normalize_fs_path` 后建键（分组仍保留原代表 `PathBuf` 供 discovery 使用）；补全三处 `bind_session` 手势清理；鼠标确认调用 `ensure_workspace_visible`；改为 `highlight.patch(style::accent())`。

---

### P3（边缘情况、死代码、文件行数与文档同步）

#### [P3-1] `title_matches` 未优先精确匹配 & `sync_pane_agent_session` 在 `title == None` 时擦除已有标题
- **位置**：`src/agent_session/matcher.rs:220-229`、`src/app/update/bind_session.rs:342-355`
- **根因**：`title_matches` 允许 ≥12 字符前缀命中但未将精确匹配排在前缀匹配之前；`sync_pane_agent_session` 若在 `session_id` 相同且 `title == None` 时写入会覆盖原有非空 `current.title`。
- **修复方案**：候选排序引入 `exact_match` 最高优先级（位于 `unclaimed` 与 `is_current` 之间或之前）；`sync_pane_agent_session` 在 `session_id` 不变且入参 `title.is_none()` 时保留现有 `current.title`。

#### [P3-2] Codex `MAX_CODEX_SCAN_FILES = 300` 先截断后过滤 & `resolve_process_name` `-r` 粘滞 / Linux `cmdline` 丢弃空串
- **位置**：`src/agent_session/discovery.rs:158-163`、`src/platform/process.rs:198-214, 454-462`
- **根因**：Codex rollout 目录全局先截断 300 文件再按工作区 `cwd` 过滤，跨项目总文件数多时会漏掉旧项目；`script_arg` 将 `-r`/`--require` 视作永久 `eval` 开关而非仅跳过其后 1 个值参数；Linux `process_argv` 过滤空切片会丢弃中间空字符串参数。
- **修复方案**：将 `MAX_CODEX_SCAN_FILES` 适度放宽至仅跳过明显不匹配或扩大全局上限（如 `1000` 并仅在收集到足够多目标项目条目时早停）；`script_arg` 区分永久求值标志（`-e`/`--eval`/`-p`/`--print`/`-c`）与单值参数标志（`-r`/`--require`/`--import`/`--loader`/`-m`）；Linux `cmdline` 只剔除末尾因 NUL 结尾产生的空尾项。

#### [P3-3] 死常量清理、测试文件行数拆分及规范/Feature 文档同步
- **位置**：`src/ui/text/workspace.rs:291`、`src/db/mod.rs`（1000 行）、`src/db/tests.rs`（1696 行）、`docs/standards/{project-directory-structure.md,tui-design-requirements.md}`、`docs/feature/lx-worktree-isolation-and-agent-session-binding/{design.md,task.md}`
- **根因**：`AGENT_EXITED_LABEL` 已无引用；`src/db/mod.rs` 贴近 1000 行红线、`src/db/tests.rs` 超出 1500 行测试上限；文档中部分目录说明、通用确认命令及结构字段描述滞后。
- **修复方案**：删除 `AGENT_EXITED_LABEL`；从 `src/db/mod.rs` 拆出 `src/db/paths.rs`（含 `src/db/paths/tests.rs`），把路径/环境隔离逻辑与相关测试迁入其中，使 `src/db/mod.rs` 降至 < 920 行、`src/db/tests.rs` 降至 < 1500 行；同步更新 `docs/standards/` 与 feature `design.md` / `task.md`。
