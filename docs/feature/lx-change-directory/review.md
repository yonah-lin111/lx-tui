# lx 会话工作目录切换（`change_directory` 工具与 `/cd` 命令）— Review 与修复清单 (`review.md`)

- **特性目录**：`docs/feature/lx-change-directory/`
- **Review 基线**：`feat/lx-change-directory`（worktree `.worktrees/lx-change-directory`，分支基点 `e33fcaca` 至 `1c3e5e3d` 共 15 个提交及后续 UI/E2E/Review/Bug 修复提交 `79e234f5`、`e26c7554`、`f866a89a`）
- **合并提交**：`59ff6171`（`merge: add session working directory switching (change_directory and /cd) (feat/lx-change-directory)`；已顺延数据库迁移为 `v43` 并清理 worktree 与隔离库）
- **关联文档**：
  - [design.md](design.md)
  - [task.md](task.md)
  - [verification.md](verification.md)
  - 项目规范：`docs/standards/{project-directory-structure,code-writing-standards,tui-design-requirements,lx-message-block-display}.md`
- **Review 范围**：
  - 数据库 v42 迁移、`agent_cwd_switch` 持久化、`/rewind` 与 `/fork` 事务一致性
  - 工具契约、`resolve_target_directory` / D3 分层授权、`agent_loop` 串行执行与 `RwLock<SandboxPlan>` 同轮热更新、无头 `exec` 路径
  - 事件层 `change_directory` 工具异步审批闭环、手动 `/cd`、`stream_start`、子 Agent、`/btw`、`!` Shell 与 Hybrid 同步
  - App 状态与 `/cd` 斜杠解析、`lx` 输入框顶边路径、审批面板、`■ Change directory` 工具卡片与 `◆ Working directory` 系统卡片
- **Review 方式**：`codegraph` + `codebase-memory-mcp` 检索调用链，另委派 3 个并行 `complex-task` 子 Agent 分别审计「DB / Tools / `agent_loop` / `exec`」「事件层 / 子 Agent / `stream_start` / `rewind` / `btw` / `shell`」「App 状态 / `/cd` / 历史缓存与 `lx` UI」。
- **结论**：发现 **0 个 P0、4 个 P1、2 个 P2、4 个 P3**，已全部按优先级在 `.worktrees/lx-change-directory` 完成修复并通过全量静态检查与精准/全库测试。

---

## 0. 优先级汇总

| 级别 | 数量 | 判定标准 | 状态 |
| :--- | :---: | :--- | :---: |
| **P0** | 0 | — | 无 |
| **P1** | 4 | 切目录后 `agent_process` 落库失败、子 Agent 违背 D5 与跨 `/new` 泄漏、活跃会话目录删除未回退、工具 Schema 误导模型 | 已修复 |
| **P2** | 2 | `/permission` `<writable_root>` 仍用旧启动目录、无头 `ExecSubagentPool` 角色/指令根漂移 | 已修复 |
| **P3** | 4 | `revert_only` 误清会话批准、`/cd` 并发草稿竞态、首轮落库吞错/`result_json` 解码/`exec` 错误吞并、展示规范文档同步 | 已修复 |

---

## 1. P1（核心功能与数据正确性）

### [P1-1] `streams.runtime_for` 传入执行 `cwd` 而非 DB 工作区键，导致切目录后 `exec_command` 进程状态与输出无法更新到数据库

- **位置**：`src/event/chat/stream_start.rs:423`、`src/event/chat/user_shell.rs:280`、`src/event/chat/subagent/launch.rs:242`、`src/event/chat/btw/run.rs:182`（联动 `src/event/chat/process_events.rs:82`、`src/db/chat/process.rs:132-143,172-184`）
- **关键点**：
  - `register_process_record`（`src/event/chat/tool_calls.rs`）和 `begin_user_shell_with_mode` 使用 DB 归属键（`session_key` / `workspace`）向 `agent_process` 插入初始 `'starting'` 行；
  - 但上述 4 处首次创建 `SessionRuntime` 时调用 `streams.runtime_for(...)` 却传入了切换后的执行目录 `cwd`，使 `runtime.manager.owner().workspace` 被冻结为执行目录。
- **错误原因**：
  - `handle_process_event` 与退出/孤儿回收时的 `persist_terminal_snapshots` 均从 `runtime.manager.owner().workspace` 取路径去调用 `update_process_output` / `finish_process`。
  - `db/chat/process.rs` 强校验 `workspace_external_id(workspace)` 与 `agent_session.workspace_id = ?`。一旦会话在草稿态 `/cd`、`/resume` 已切目录会话或切目录后派发子 Agent 时运行 `exec_command`，后续快照与退出终态更新全部报 `WorkspaceMissing` 或命中 0 行，导致进程记录永远停在 `'starting'` / `'running'`。
- **修复**：
  - 四处 `streams.runtime_for(...)` 统一改为传入 DB 工作区键（`session_key` / `workspace`），真实执行目录仍通过 `exec_observed(..., &cwd, ...)` 独立传递。
- **验证**：
  - `src/event/chat/tests/cwd_switch_lifecycle.rs` & `src/event/chat/tests/user_shell.rs`（验证切目录后主轮与 `!` Shell 进程快照与终态正确落库）。

### [P1-2] `subagent/runner.rs` 未按子会话冻结 `cwd`（违背 D5），且后台排队续轮未校验根会话归属导致跨会话 `cwd` 泄漏

- **位置**：`src/event/chat/subagent/{mod.rs,launch.rs,runner.rs,context.rs,model_resolve.rs}`
- **关键点**：
  - `SubagentHandle`（`subagent/mod.rs:79-129`）与子会话在创建时未保存子 Agent 自身冻结的 `cwd`；
  - `send_input`、`resume` 与 `schedule_next_queued_input_with_done` 均实时读取活动窗格的 `state.session_cwd_for_pane(parent_key.pane)`；
  - 当主会话在 `dir_A` 创建子 Agent 并随后切换至 `dir_B`，或主窗格执行 `/new` / `/resume` 切到新会话后，旧会话后台子 Agent 消费队列时会直接套用新目录甚至新会话的配置。
- **错误原因**：
  - 未利用已存在的 `agent_session.cwd`（以及内存句柄 `SubagentHandle.cwd`）对每个子会话独立冻结工作目录，导致 D5（“新 `spawn_agent` 继承新路径，已运行/既有子 Agent 保持原路径”）失效；
  - `schedule_next_queued_input_with_done` 缺少 `pane_bound`（`pane.lx.chat.session_id == root_session`）校验，在用户切走主会话后会错误读取新会话窗格状态。
- **修复**：
  - `SubagentHandle` 新增 `pub cwd: PathBuf`；`launch_child_turn` 在 `is_new_agent == true` 时持久化 `database.set_session_cwd(workspace, &record.child_session_id, Some(cwd))`。
  - `spawn` 若由子 Agent（协调器）调用则继承调用者自身冻结 `cwd`，否则继承主窗格当前 `session_cwd`；`send_input` / `resume` / `schedule_next_queued_input_with_done` 通过 `resolve_child_cwd` 优先读取句柄或子会话持久化 `cwd`。
  - `launch.rs`、`context.rs` 与 `model_resolve.rs` 补齐 `pane_bound` 根会话归属守卫，窗格切走后仅回退 DB 与全局配置。
- **验证**：
  - `src/event/chat/tests/cwd_switch_lifecycle.rs`（验证主会话切路径及 `/new` 后，既有/排队/恢复子 Agent 均维持原有冻结 `cwd` 与独立配置）。

### [P1-3] 活跃会话中 `active_cwd` 在磁盘被删除后，`stream_start`、`user_shell` 与 `commit_tool_move` 未校验 `.is_dir()`

- **位置**：`src/event/chat/stream_start.rs:59-65,558-639`、`src/event/chat/user_shell.rs:227-244`、`src/event/chat/cwd_switch.rs:386-392`
- **关键点**：
  - D8 目录存在性检查仅在 `/resume` 加载（`chat_load.rs`）时执行；活跃 TUI 会话期间若外部删除了 `active_cwd`（如移除 git worktree），或审批面板停留期间删除了目标目录，后续发消息或 `!` 命令会直接把不存在的目录交给 `prepare_turn` / `SandboxPlan` / `ProcessManager`。
- **错误原因**：
  - 假定会话打开后的内存态 `active_cwd` 与审批通过后的 `target` 始终在磁盘上持续存在，缺少实时失效自愈分支。
- **修复**：
  - 提取共享 `validate_pane_active_cwd`（在 `stream_start` 与 `user_shell` 前置调用）：检测到 `active_cwd` 不存在时自动清理 DB `set_session_cwd(..., None)`、同会话全部窗格回退 `active_cwd = None`、刷新 `@` 提及根与状态栏并弹出窗格内 Warning Toast（`text::cwd_missing_reverted_toast`），以 `startup_cwd` 继续执行。
  - `commit_tool_move` 在落库前再次校验 `if !target.is_dir()`，缺失时返回 `ToolErrorCode::NotFound` 拒绝。
- **验证**：
  - `src/event/chat/tests/cwd_switch_lifecycle.rs`、`src/event/chat/tests/user_shell.rs`、`src/event/chat/tests/cwd_switch.rs::tool_change_directory_rejects_when_target_deleted_during_approval_wait`。

### [P1-4] `schema.rs`（及 `subagent.rs`）工具描述仍声明 `exec_command` / `read` / `search` / `write` 默认使用 `"frozen workspace root"`，误导模型

- **位置**：`src/chat/tools/schema.rs:45,94-96,338,367,464,493`、`src/chat/tools/subagent.rs:250`
- **关键点**：
  - 实际运行期 `exec_command`、`read`、`search`、`write` 与 `local_image` 均按热更新后的 `ModelContext.cwd`（即当前会话工作目录）解析相对路径，但工具 Schema 与参数描述仍沿用旧文案 `"frozen workspace root"` / `"workspace root"`。
  - CLI 实机验证（V09）中亦观测到默认模型在思考链中因看到 `"frozen workspace root"` 描述而产生困惑。
- **错误原因**：
  - 接入 `change_directory` 并更新 `prompt.rs`（`lx-22`）时未同步刷新其余工具 Schema 描述。
- **修复**：
  - 将 `exec_command`、`read`、`search`、`write` 与 `subagent` `local_image.path` 中指代相对路径解析根的旧措辞统一更新为 `"current session working directory"` / `"session working directory"`，保留 `change_directory` 描述中对沙箱与启动工作区的区分语义。
- **验证**：
  - `src/chat/tools/schema/tests.rs::file_and_exec_schemas_refer_to_session_working_directory`。

---

## 2. P2（上下文一致性与无头子 Agent 对齐）

### [P2-1] 手动 `/permission` 切换沙箱模式时注入的 `<system-update>` 仍使用 `workspace_cwd_for_pane`

- **位置**：`src/app/update/chat/permission_switch.rs:192`
- **关键点**：
  - `apply_permission_selection` 构造 `PermissionSwitchCommit.injected_prompt` 时读取 `state.workspace_cwd_for_pane(pane)` 传入 `render_permission_switch_update`。
- **错误原因**：
  - 会话已切换至子目录或外部目录后，用户执行 `/permission` 切档，真实 `SandboxPlan` 使用 `session_cwd` 作为 `<writable_root>`，但注入给模型的 `<system-update>` 却仍宣称启动目录可写，造成上下文与真实沙箱矛盾。
- **修复**：
  - `src/app/update/chat/permission_switch.rs:192` 改为 `state.session_cwd_for_pane(pane)`。
- **验证**：
  - `src/app/update/chat/tests/cwd_switch.rs::permission_switch_after_cd_emits_writable_root_for_switched_cwd`。

### [P2-2] 无头 `ExecSubagentPool` 未保留 `startup_cwd`，角色发现与 `AGENTS.md` 加载口径与 TUI 不一致

- **位置**：`src/chat/agent/exec/subagent/mod.rs:159-207`、`src/chat/agent/exec/subagent/context.rs:255-261`、`src/chat/agent/exec/runner.rs:574-578`
- **关键点**：
  - `ExecSubagentPool` 仅保存一个 `cwd` 字段并直接用它调用 `merge_project_roles_for_paths` 与 `load_instructions`。
- **错误原因**：
  - `exec resume` 恢复已切离目录的会话或主轮 `change_directory` 更新 `subagents.set_cwd` 后，无头子 Agent 会去新目录而非启动目录查找 `.lx/agents/*.json` 与 `AGENTS.md`，违背 D6 静态指令锚点且与 TUI 侧行为漂移。
- **修复**：
  - 为 `ExecSubagentPool` 增加 `startup_cwd: PathBuf`（由 `exec/runner.rs` 传入），项目角色合并与 `load_instructions` 使用 `startup_cwd`，`<cwd>`、`ModelContext.cwd` 与 `exec_subagent_sandbox_plan` 继续使用 `self.cwd`。
- **验证**：
  - `src/chat/agent/exec/tests/subagent_tests.rs::subagent_pool_preserves_startup_cwd_for_roles_and_instructions_while_using_session_cwd`。

---

## 3. P3（边界守卫、可观测性与文档规范）

### [P3-1] `RevertOnly`（仅恢复文件）的 `/rewind` 也清空内存 `approved_external_dirs`

- **位置**：`src/event/chat/rewind.rs:487-495`
- **关键点**：同函数内 `sandbox_mode` 与 `sandbox_rules` 的回滚均受 `if deleted` 保护，但 `sync_session_cwd_after_rewind` 无条件执行并清空 `approved_external_dirs`。
- **错误原因**：仅恢复文件内容而不删除对话历史时，当前目录并未回退，清空会话级外部目录批准与既有沙箱状态恢复口径不一致。
- **修复**：将 `sync_session_cwd_after_rewind` 纳入 `if deleted { ... }` 分支。
- **验证**：`src/event/chat/tests/cwd_switch_lifecycle.rs`。

### [P3-2] 手动 `/cd` 异步解析期间缺少输入修订号校验，存在清空新草稿竞态

- **位置**：`src/app/effects.rs:243`、`src/app/update/chat/slash.rs:607-621`、`src/event/chat/host.rs:139`、`src/event/chat/cwd_switch.rs:516-520,570-582`
- **关键点**：`finish_manual_cd` 回投成功时无条件调用 `target_pane.lx.clear()`。
- **错误原因**：未携带 `target.lx.revision()`；若慢盘解析期间用户继续输入新内容或切入 `!` Shell 模式，回投会误清用户新输入。
- **修复**：在 `Effect::ChangeSessionCwd` 与 `AgentHostEvent::FinishManualCd` 携带 `draft_revision: u64`，仅当 `target_pane.lx.revision() == draft_revision` 时才 `clear()`。
- **验证**：`src/event/chat/tests/cwd_switch.rs::manual_cd_draft_revision_mismatch_preserves_new_input_and_shell_mode`。

### [P3-3] 三处错误处理与编码回放口径不一致

- **位置**：`src/db/service/chat.rs:547-559`、`src/chat/agent/exec/mod.rs:186-191`、`src/event/chat/tool_calls.rs:467-487`
- **关键点**：
  1. `BeginChatTurn` 草稿态落库 `set_session_cwd` 使用 `let _ =` 静默吞错；
  2. `exec/mod.rs` 读取 `cwd_switches` 使用 `.unwrap_or_default()` 吞掉 DB 错误；
  3. `tool_calls::detail_of` 直接从内存枚举构造 `ToolDetailView::Cwd` 而非从 `settled_result_json` 解码。
- **错误原因**：分别违反 `code-writing-standards.md` 禁止静默吞错及 `design.md` 实时与历史重载同口径原则。
- **修复**：`BeginChatTurn` 失败时记录 `tracing::warn!`；`exec/mod.rs` 显式 `.map_err(...)?` 传播；`detail_of` 优先 `ToolDetailView::from_result_json(settled_result_json)` 解码并保留枚举回退。

### [P3-4] `docs/standards/lx-message-block-display.md` 与 `design.md`/`task.md` 规范同步

- **位置**：`.worktrees/lx-change-directory/docs/standards/lx-message-block-display.md`、`docs/feature/lx-change-directory/{design,task}.md`
- **关键点**：新增工具 `change_directory`（直接展开树形、首行浅黄 `reason:`、不合并、不折叠摘要、`^o` 为 no-op）与 `Working directory` 系统事件卡片未写入 `lx-message-block-display.md`；`design.md`/`task.md` 仍停留在编码前状态与初版折叠卡片描述。
- **修复**：补齐 `lx-message-block-display.md`（§1/§2/§3/§4/§5.12/§6.7/§7）并同步更新 `design.md` 与 `task.md`。

---

## 4. 修复与合并后全量验证结果

在合并 `dev`（顺延 `SCHEMA_VERSION = 43`）并在主工作区 `dev`（`59ff6171`）验证：
1. `rtk cargo fmt --check` → 通过
2. `CARGO_INCREMENTAL=0 rtk cargo clippy --all-targets -- -D warnings` → **0 errors**
3. `CARGO_INCREMENTAL=0 rtk cargo test --lib` → **7429 passed, 7 ignored**
4. `CARGO_INCREMENTAL=0 rtk cargo test --test lx_cwd_switch_e2e` → **6 passed**
5. 生产文件行数与禁用项核查：全部改动生产文件均 `<= 1000` 行，新增/修改生产代码中 `.unwrap()` / `.expect()` / `println!` / `eprintln!` 为 `0`。
