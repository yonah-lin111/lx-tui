# 代码审查报告：`lx` 后台 Shell 闪烁、汇报唤醒、移动会话展开与补充增强

> 审查范围：`git diff dev...HEAD`（工作区 `.worktrees/lx-bg-shell-flicker-report-and-move-expand`，分支 `fix/lx-bg-shell-flicker-report-and-move-expand`）
> 修复状态：**全部 8 项 P1 与 5 项 P2 均已完成修复并通过验证（`cargo clippy --all-targets -- -D warnings` 0 errors，受影响范围单测 234 passed, 0 failed）**
> 审查方式：3 路并行只读 `explore` subagent 分域对抗式审查（Bug 1/3、Bug 2、Phase 5–7）
> 审查基线：生产代码零 `unwrap()`/`expect()`、单文件 `≤ 1000` 行、`ui/` 纯只读渲染、英文用户/模型文案

---

## 汇总统计

| 级别 | 数量 | 说明 |
|---|---:|---|
| **P0** | 0 | 无崩溃、无数据损坏、无生产 `unwrap()`/`expect()` 违规 |
| **P1** | 8 | 状态边界/DB 校验/进程清理/Daemon 镜像与保活缺陷，均需立即修复 |
| **P2** | 5 | 内存清理、指纹口径统一、焦点竞态、文件 1000 行红线治理与锁竞态 |

---

## P0（阻塞级）

无。

---

## P1（高优先级功能与正确性缺陷）

### P1-1：`select_latest` 遇到运行中 `user_shell` 过早 `return None`，误屏蔽更晚系统事件
- **文件**：`src/app/update/chat/rewind.rs:220-273`
- **关键点**：`select_latest` 按统一 `sequence` 选出最新可撤回项。
- **错误原因**：在统计完 `Turn` 后就立刻判断运行中 `user_shell` 的 `sequence >= latest`，此时 `Compact` / `ModelSwitch` / `Recap` / `Usage` 尚未参与 `consider_latest`。若用户在后台 `!cmd` 运行期间执行了 `/model`、`/compact`、`/usage` 或生成 recap，`/rewind` 会被提前拦截而无法撤回更新的系统事件。
- **修复方案**：先记录运行中 `user_shell` 的 `running_shell_seq: Option<i64>`，待 5 类候选全部完成 `consider_latest` 后，再检查若 `running_shell_seq` 大于等于 `latest` 的 `sequence` 才返回 `None`。

### P1-2：`Database::delete_user_shell_message` 缺少「无更晚时间线条目」校验与 `operation_id` 幂等保护
- **文件**：`src/db/chat/user_shell.rs:400-467`
- **关键点**：`/rewind` 删除系统事件（如 `revert_compact`）必须在事务内保证目标确为最新且幂等。
- **错误原因**：`delete_user_shell_message` 仅校验了 `revision`、`kind = 'user_shell'` 与 `status != 'streaming'`，未校验目标 `sequence` 之后是否存在更新的 `agent_message`、活跃 `agent_compact_checkpoint` 或 `agent_model_switch`，也未对同 `operation_id` 做幂等返回。状态竞态下可能误删历史中间的 `!cmd`。
- **修复方案**：在事务内先查 `agent_rewind_operation` 判同 `operation_id` 幂等返回；再查出目标 `sequence`，校验不存在 `sequence` 更晚的消息、活跃检查点或模型切换（否则返回 `DbError::RewindTargetChanged`）。

### P1-3：会话切换（`on_session_loaded_full`）与 `/new`（`new_session`）未清空 `TaskPage` 双源进程快照
- **文件**：`src/app/update/chat/session.rs:103-126, 489-492`
- **关键点**：`TaskPage` 新增了 `local_processes` 与 `daemon_processes` 双源缓存。
- **错误原因**：切会话时仅重置了 `agents_window` / `agents_focus`，未清空 `local_processes`、`daemon_processes`、`processes`、`output`、`output_scroll`、`window`、`focus`；`/new` 将 `session_id` 置 `None` 后也未清理 `target.lx.task`，导致旧会话的 Daemon 进程与输出在新会话/空白草稿中残留。
- **修复方案**：在 `TaskPage` 新增 `clear_processes(&mut self)` 方法，在 `on_session_loaded_full`（`session_changed`）与 `new_session` 中调用清理。

### P1-4：Daemon 断连且存在本地 `!cmd` 时，原高亮 Daemon 进程的旧输出残留
- **文件**：`src/app/update/chat/daemon.rs:88-106`、`src/app/state/lx/task.rs:838-850`
- **关键点**：`DaemonClientEvent::Disconnected` 清空 Daemon 进程后同步清理输出区。
- **错误原因**：当 `local_processes = [L1]`、`daemon_processes = [D1]` 且当前高亮 `D1` 时，断连先调用 `on_process_listed_for(Daemon, [])` 将高亮钳制到 `L1`，紧接着调用 `on_task_output_for(Daemon, [])` 时因当前高亮已归属 `Local` 而直接返回 `false`，导致 `D1` 的旧输出残留在 `L1` 下方直到下次 500ms 轮询。
- **修复方案**：断连清空 `Daemon` 列表前先记录原高亮是否属于 `Daemon`；若属于 `Daemon`，直接清空 `page.output` 并压入 `Effect::ListSessionProcesses { pane }` 立即拉回本地输出。

### P1-5：`contiguous_cwd_group` 未过滤流式暂缓渲染的 `permission_switch` 与无 `message_id` `hook`
- **文件**：`src/app/update/chat/cwd_switch.rs:232-239`（对比 `src/ui/main_content/lx/history/timeline.rs:67-72, 110-123`）
- **关键点**：点击合并分组逻辑必须与 `timeline()` 渲染分组 1:1 严格一致。
- **错误原因**：`timeline()` 在流式忙碌期间暂缓渲染 `sequence > streaming_seq` 的权限切换与 `message_id.is_none() && sequence > streaming_seq` 的 Hook；`contiguous_cwd_group` 未做同款 `streaming_seq` 过滤，导致流式期间点击相邻同来源 `User`/`Move` 卡片可能只翻转其中一条、折叠状态分裂。
- **修复方案**：在 `contiguous_cwd_group` 中计算与 `timeline()` 完全一致的 `streaming_seq`，跳过暂缓渲染的 `permission_switch` 与无 `message_id` 的 `hook`。

### P1-6：`write_stdin` 对运行中的非 TTY（`Stdio::null()`）进程误报 `process_exited`
- **文件**：`src/chat/process/manager/mod.rs:447-453`
- **关键点**：Phase 3 将 `tty: false` 的 `stdin` 改为 `Stdio::null()`，因此运行期间 `handle.stdin_slot` 恒为 `None`。
- **错误原因**：`ProcessManager::write_stdin` 在确认进程未终态后，只要 `stdin_slot` 为 `None` 就一律返回 `ProcessError::new("process_exited", "stdin is no longer writable")`，导致模型误判正在运行的后台非 TTY 进程已退出。
- **修复方案**：当 `!handle.state().is_terminal()` 且 `!handle.tty`（或 `stdin_slot` 为 `None`）时返回明确错误 `ProcessError::new("stdin_unavailable", "stdin is closed for non-tty processes; start with tty=true for interactive input")`。

### P1-7：`spawn_pty_supervisor` 线程创建失败时泄漏子进程、`master` PTY 与沙箱临时文件
- **文件**：`src/chat/process/manager/spawn.rs:399-484`
- **关键点**：`portable_pty::Child` 无 `kill_on_drop` 语义。
- **错误原因**：`std::thread::Builder::new().spawn(...)` 失败时，闭包被丢弃，但其中的 `child` 未被杀掉/reap，`synthetic_targets` 与 `spec_file` 未调用 `cleanup_spawn_artifacts` 清理，`handle.stop` 未复位。
- **修复方案**：用 `Arc<Mutex<Option<...>>>`（或先持有 `killer`、`synthetic_targets`、`spec_file` 引用）在 `Err` 分支显式强杀子进程、清理沙箱临时文件、释放 `stdin_slot` 与 `stop` 槽后再 `handle.settle(ProcessState::Failed { ... })`。

### P1-8：Daemon 引擎 `proc_rx` 缺少活跃工具/进程计数镜像、`has_active_background_work` 漏检 `background_alive` 与 DB 待投汇报、`SubagentFinished`/`HybridAcp` 未走统一排空
- **文件**：`src/daemon/coordinator/engine.rs:189-207, 881, 981`、`src/daemon/coordinator/engine/pane_lifecycle.rs:20-53`
- **关键点**：Daemon 引擎需与客户端保持实时工具状态、进程计数及虚拟窗格生命周期同步。
- **错误原因**：
  1. `proc_rx` 收到 `ProcessUiEvent::Output`/`Exited` 更新 `ToolCallView` 后未调 `mirror_all_tools_of_active_message` 与 `sync_session_process_counts`，导致客户端工具卡实时状态延迟；
  2. `has_active_background_work` 仅查 `running_count() > 0`，漏检脱离进程组存活（`background_alive`）以及 DB 中尚未投递的 `pending_reports`；
  3. `SubagentFinished` 与 `HybridAcp` 仍直调 `cleanup_idle_virtual_panes` 而未先执行 `drain_daemon_background_reports`。
- **修复方案**：在 `pane_lifecycle.rs` 扩展 `has_active_background_work` 覆盖 `background_alive`（新增 `ProcessManager::has_active_processes()`）与 DB `pending_reports`；在 `background.rs` 新增 `mirror_active_session_tools_after_process_event` 供 `proc_rx` 调用并同步进程计数；`SubagentFinished`/`HybridAcp` 统一改走 `drain_daemon_background_reports`（同时保证 `engine.rs` `≤ 1000` 行）。

---

## P2（中低优先级质量与红线治理）

### P2-1：`running_command_started_at` 只插不删（历史记录，后续已随 Phase 7 规则在 `lx-shell-tool-unfold-and-test-organization` 中整体移除）
- **文件**：`src/app/state/lx/chat/queries.rs:122-160`
- **错误原因**：命令进入终态或已晋升到 `promoted_long_commands` 后未从 `running_command_started_at` 清理，单会话内只增不减。
- **修复方案**：在 `promote_long_running_commands` 末尾用 `retain` 仅保留当前仍处于运行态且未晋升的 `call_id`。

### P2-2：`signature.rs` 工具大折叠展开位哈希与 `LxChat::is_summary_collapsible_tool` 口径对齐（历史记录，其中 `is_unfolded_long_command` 后续已随 Phase 7 一并移除）
- **文件**：`src/ui/main_content/lx/history/cache/signature.rs:429-435`
- **错误原因**：`tool_summary::is_collapsible_tool(call)` 仅判断工具名，未排除 `is_unfolded_long_command` 与异常 Hook，导致已移出大折叠的长命令多写一份无效折叠位。
- **修复方案**：补充 `!source.chat.is_unfolded_long_command(call) && !message.has_anomalous_tool_hooks(&call.call_id)`。

### P2-3：双源并存时 `[open]` 定位 Daemon 进程可能被先到达的本地空/本地快照提前消费
- **文件**：`src/app/state/lx/task.rs:641-658`、`src/app/update/chat/task_page.rs:221-223`
- **错误原因**：本地 `list_session_processes` 同步先于 Daemon HTTP 返回；若本地列表非空但不含目标 Daemon `session_id`，`resolve_focus()` 会立刻 `focus.take()` 并回落第 0 项，等 Daemon 回包到达时 `focus` 已丢失。
- **修复方案**：新增 `resolve_focus_for(&mut self, source: ProcessListSource, daemon_connected: bool)`：当 `source == Local && daemon_connected` 且目标 `session_id` 未在当前列表命中时保留 `self.focus`，待 `Daemon` 回包到达后再最终消费或回落首项。

### P2-4：生产文件 `src/app/state/lx/chat.rs` 超 1000 行红线（当前 1018 行）
- **文件**：`src/app/state/lx/chat.rs`
- **错误原因**：累加新增字段后超过项目级 1000 行红线。
- **修复方案**：将 `ModelsSnapshot` 或独立纯数据子结构下沉到 `src/app/state/lx/chat/` 子模块，使 `chat.rs` 严格 `≤ 1000` 行。

### P2-5：`AgentTools::execute_process` 中 `on_spawn` 的 `tokio::spawn` 回退存在快退/取消竞态
- **文件**：`src/chat/agent_loop/executor.rs:421-432`
- **错误原因**：`try_lock()` 失败后 `tokio::spawn` 异步写 `observe_spawned(session_id)` 可能晚于命令快退后的 `observe()`（留下过期 `active_interaction`）或晚于取消时的 `stop_targets()` 采样。
- **修复方案**：检查 `TurnExecution` 的锁使用范围，若无跨 `.await` 持锁则改为 `std::sync::Mutex<TurnExecution>`，实现 `on_spawn` 零竞态同步登记。
