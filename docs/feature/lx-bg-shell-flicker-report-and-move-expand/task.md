# 任务执行清单：`lx` 后台 Shell 显示闪烁、主 Agent 漏收 Shell 汇报与移动会话消息展开修复

> 状态：**已实施完成并合并至 `dev`（含审查报告 [review.md](review.md) 与全部 P1/P2 修复）**
> 关联设计文档：[design.md](design.md)
> 纪律：
> - **生产代码单文件严格 ≤ 1000 行**（重点控制 `src/daemon/coordinator/engine.rs` 968 行、`src/app/update/chat/daemon.rs` 951 行）；
> - 生产代码禁止 `unwrap()` / `expect()`，错误使用 `Result` 与 `?` 传播；
> - 遵循「修复 bug 先补复现测试，再改代码」；
> - `ui/` 渲染层严格只读 `app::state`，不做 IO 或状态修改；
> - TUI 用户可见文案与模型可见英文提示词一律英文，中文仅用于代码注释与日志。

---

## Phase 1：Bug 3 —— 修复 `lx` 移动会话后无法点击展开移动消息内容

### 1.1 先补复现测试
- [x] 在 `src/app/update/chat/cwd_switch.rs` 对应测试模块中新增复现单测：
  - 单条 `CwdSwitchSource::Move` 记录调用 `toggle_cwd_switch` 应返回 `true` 并翻转 `expanded`（修复前复现返回 `false`）；
  - 连续两条无间隔 `CwdSwitchSource::Move` 记录应作为同一组同步展开/折叠；
  - `User` 与 `Move` 相邻、或两条 `Move` 之间夹杂可见 `HookEventView` 时，不应跨边界合并。

### 1.2 实现修复
- [x] 修改 `src/app/update/chat/cwd_switch.rs` 的 `contiguous_cwd_group`：
  - 按被点 `switch_id` 对应条目的 `source` 判定目标来源（仅放行 `CwdSwitchSource::User | CwdSwitchSource::Move`，`Tool` 直接返回空）；
  - 记录原始索引 `(usize, &CwdSwitchNoticeView)`，仅合并原始下标紧邻（`left_raw + 1 == right_raw`）且同来源的条目；
  - 将 `lx.hooks.events` 中 `hook.visible == true` 的 `sequence` 以及所有非 `target_source` 的 `cwd_switch.sequence` 加入 `blocking`，与 `src/ui/main_content/lx/history/timeline.rs` 完全对齐。

### 1.3 Phase 1 定向校验
- [x] 运行 `cargo test --lib -- cwd_switch` 确认新增与既有测试全绿。

---

## Phase 2：Bug 1 —— 根治后台运行 Shell 命令时的显示区域闪烁与高频无效刷新

### 2.1 先补复现测试
- [x] 在 `src/app/update/chat/tests/task_page.rs` 新增复现单测：
  - Daemon 进程已回投后，本地 `Local` 回投空列表不会清空 `page.processes` 与 `page.output` 且返回 `false`；
  - `Local` 与 `Daemon` 进程并存时，各自更新列表与输出互不覆盖对方；
  - Daemon 回投空列表时清除已退出的 Daemon 进程但保留 `Local` 进程。
- [x] 在 `src/ui/main_content/lx/history/cache/` 对应测试模块新增复现单测：
  - 运行中 `ToolDetailView::Command` 更新 `output_tail` / `dropped_bytes` / `truncated` 后指纹不变，转为终态后指纹变化；
  - 运行中 `UserShellView` 更新 `output` / `revision` / `dropped_bytes` 后指纹不变，转为终态后指纹变化。

### 2.2 实现 `TaskPage` 双源隔离合并
- [x] 修改 `src/app/state/lx/task.rs`：
  - 新增 `pub enum ProcessListSource { Local, Daemon }`；
  - 在 `TaskPage` 新增 `local_processes: Vec<ProcessEntry>` 与 `daemon_processes: Vec<ProcessEntry>`；
  - 新增 `set_processes_for_source`、`merge_process_sources`、`selected_belongs_to`、`set_output_for_source`。
- [x] 修改 `src/app/update/chat/task_page.rs`：
  - 新增 `on_process_listed_for` 与 `on_task_output_for`；保留现有 `on_process_listed` / `on_task_output` 供单测与本地单源场景复用。
- [x] 修改 `src/event/chat/process_page.rs`：
  - `list_session_processes` 改用 `ProcessListSource::Local` 回投本地列表与输出；无绑定会话时清空双源。
- [x] 修改 `src/app/update/chat/daemon.rs`：
  - `SessionProcessesLoaded` 移除 `if response.processes.is_empty() { return false; }`，改为统一通过 `ProcessListSource::Daemon` 回投合并列表与输出；
  - `Disconnected` 时清空各窗格 `TaskPage` 的 `ProcessListSource::Daemon` 槽位。

### 2.3 实现历史区指纹精确化与事件循环 `dirty` 判定
- [x] 修改 `src/ui/main_content/lx/history/cache/tool_signature.rs`：
  - `ToolDetailView::Command` 在 `view.state.is_running()` 时跳过 `truncated` / `dropped_bytes` / `output_tail` 哈希。
- [x] 修改 `src/ui/main_content/lx/history/cache/signature.rs`：
  - `shell_signature` 在 `shell.is_running()` 时跳过 `output` / `dropped_bytes` / `truncated` / `revision` 哈希。
- [x] 修改 `src/event/mod.rs` 与 `src/event/standalone.rs`：
  - `process_receiver.recv()` 与 `try_recv()` 累加 `handle_process_event` 返回的 `changed: bool`，仅在 `changed` 为真时置 `dirty = true`。

### 2.4 Phase 2 定向校验
- [x] 运行 `cargo test --lib -- task_page history::cache process_tools` 确认全绿。

---

## Phase 3：Bug 2 —— 修复主 Agent 等待 Shell 汇报不返回

### 3.1 先补复现测试
- [x] 在 `src/daemon/coordinator/engine/tests.rs` 新增复现单测：
  - 存在运行中后台 shell 进程或待投 `pending_shell_reports` 时，`has_active_background_work` 返回 `true` 且 `cleanup_idle_virtual_panes` 保留对应虚拟窗格；
  - 模拟后台 shell 退出生成 `PendingShellReport` 与 `Effect::DrainSubagentReports`，验证 `drain_daemon_background_reports` 消费待投汇报并启动自动回合。
- [x] 在 `src/chat/process/manager/tests.rs`：
  - 新增 `tty_false_closes_stdin_so_read_exits_immediately` 测试（`tty: false` 下执行 `read line` 立即收到 EOF 退出而非超时挂起）；
  - 将 `stdin_write_is_delivered_verbatim_without_newline` 调整为 `tty: true`（验证交互式 PTY 写入仍按契约送达）。

### 3.2 实现 Daemon 后台汇报唤醒闭环与虚拟窗格保活
- [x] 修改 `src/daemon/coordinator/engine/pane_lifecycle.rs`：
  - `has_active_background_work` 增加 `streams.runtimes` 运行中进程与 `streams.pending_shell_reports` 非空检查；
  - 新增 `drain_daemon_background_reports` 封装 `chat::apply_subagent_effects` → `persistence.pump` → `chat::pump_chat_streams` → `mirror_background_started_runs` → `cleanup_idle_virtual_panes`。
- [x] 修改 `src/daemon/coordinator/engine.rs`：
  - 将 `mirror_background_started_runs` 可见性调整为 `pub(super)`；
  - 在 `proc_rx.recv()` 分支（批量排空 `try_recv` 后）、`ChatNetEvent::Finished` 分支及 `tick` 兜底处调用 `drain_daemon_background_reports`；
  - 核对文件总行数严格 `≤ 1000`。

### 3.3 实现 `tty: false` `Stdio::null()` 与进程监管健壮性修补
- [x] 修改 `src/chat/process/manager/spawn.rs`：
  - `spawn_pipe_target` 增加 `pipe_stdin: bool` 参数（`spawn_pipe` 传 `false` → `Stdio::null()`；`spawn_pty` 的 Windows 沙箱包装器分支传 `true` → `Stdio::piped()`）；
  - PTY supervisor 线程创建失败不再 `.ok()` 吞掉，改为记录错误日志、清理 `stdin_slot` 并调用 `handle.settle(ProcessState::Failed { ... })`。
- [x] 修改 `src/chat/agent_loop/executor.rs`：
  - `on_spawn` 回调使用 `try_lock()` 失败时异步补派 `tokio::spawn` 登记，消除并发锁竞争漏登记取消目标的隐患。

### 3.4 Phase 3 定向校验
- [x] 运行 `cargo test --lib -- coordinator::engine chat::process` 确认全绿。

---

## Phase 4：全量验证与红线核查

- [x] 执行 `wc -l` 核对本次修改的所有生产文件均严格 `≤ 1000` 行；
- [x] 执行 `cargo fmt`；
- [x] 执行 `cargo clippy --all-targets -- -D warnings`（0 errors）；
- [x] 执行受影响范围全套单元测试（142 passed，0 failed）；
- [x] 更新 `design.md` 与 `task.md` 状态为已完成，并提示用户通过 `cargo run` 进行 TUI 交互与视觉确认。

---

## Phase 5：补充需求 1 —— 运行中 Agent/用户 Shell 卡片添加 `Ctrl+B` 后台运行快捷键说明

- [x] 修改 `src/ui/text/agent.rs`：新增 `TASK_OPEN_AND_BACKGROUND_GUIDE` 与 `running_task_guide(can_background: bool)`；
- [x] 修改 `src/ui/main_content/lx/history/tool/command.rs`：前台运行中 `exec_command` 展示 `open task panel · live output · ctrl+b background`，已转后台隐藏 `ctrl+b background`；
- [x] 修改 `src/ui/main_content/lx/history/user_shell.rs` 与 `src/ui/main_content/lx/history/cache/signature.rs`：前台运行中 `!cmd` 展示 `ctrl+b background`、转后台后隐藏，且 `shell.backgrounded` 纳入缓存指纹；
- [x] 补充单元测试（前台显示、后台隐藏、指纹随 `backgrounded` 变化）；
- [x] 定向校验 `cargo test --lib -- user_shell history::tool::command history::cache` 并提交。

---

## Phase 6：补充需求 3 —— `You run command` 替换菱形 `◆` 图标并支持 `/rewind` 撤回

- [x] 修改 `src/ui/main_content/lx/history/user_shell.rs` 与 `src/ui/main_content/lx/history/paint/legacy.rs`：图标替换为菱形 `◆`/`◇`，接入 `/rewind` 选中背景高亮；
- [x] 修改 `src/app/state/lx/rewind.rs`、`src/app/effects.rs`、`src/db/service.rs`：新增 `RewindTargetKind::UserShell`、`RewindAction::DeleteUserShell`、`RewindScope::UserShell`、`Effect::DeleteUserShell`；
- [x] 修改 `src/app/update/chat/rewind.rs`、`src/app/update/chat/rewind_system.rs`、`src/event/chat/rewind.rs`、`src/db/chat/user_shell.rs`、`src/ui/text.rs`、`src/ui/main_content/lx/slash.rs`：打通 `/rewind` 选中、校验（仅终态可撤回）、物理删除与状态回写全链路；
- [x] 补充单元测试（菱形图标、`/rewind` 选中最新已完成 `You run command`、运行中不可撤回、DB 删除与 revision 递增）；
- [x] 定向校验 + `cargo fmt` + `cargo clippy --all-targets -- -D warnings` 并提交。

---

## Phase 7：补充需求 4 —— 前台长任务命令满 5s 自动移出大折叠且不再折回

> 后续状态：本阶段规则已被 `docs/feature/lx-shell-tool-unfold-and-test-organization/` 取代（代码已移除相关状态/函数）；以下为历史记录。

- [x] 修改 `src/app/state/lx/chat.rs` 与 `src/app/state/lx/chat/queries.rs`：新增 `LONG_COMMAND_UNFOLD_MS = 5_000`、`promoted_long_commands`、`is_unfolded_long_command`、`promote_long_running_commands`，并在 `is_summary_collapsible_tool` 中排除已移出/运行中后台/耗时 ≥ 5s 的命令；
- [x] 修改 `src/app/update/chat/loading.rs` 与 `src/ui/main_content/lx/history/cache/signature.rs`：流式 tick 巡检提升并写入历史缓存指纹；
- [x] 补充单元测试（`src/app/state/lx/chat/queries/tests.rs` 覆盖未满 5s 折叠、满 5s 移出、结束后不折回、`/resume` 耗时 ≥ 5s 与运行中后台独立展示）；
- [x] 定向校验 + `cargo fmt` + `cargo clippy --all-targets -- -D warnings` 并提交。

---

## Phase 8：Review 修复清单（对应 [review.md](review.md) P1-1..P1-8 & P2-1..P2-5）

### 8.1 P1 修复（`/rewind`、`TaskPage`、`cwd_switch`）
- [x] **P1-1**：修改 `src/app/update/chat/rewind.rs`（`select_latest`），延迟到全部 5 类候选统计完毕后再判定运行中 `user_shell` 是否屏蔽最新项；
- [x] **P1-2**：修改 `src/db/chat/user_shell.rs`（`delete_user_shell_message`），增加 `operation_id` 幂等返回与 `NOT EXISTS` 校验确保无更晚消息/活跃检查点/模型切换；
- [x] **P1-3**：修改 `src/app/state/lx/task.rs` 与 `src/app/update/chat/session.rs`，新增 `TaskPage::clear_processes` 并在 `on_session_loaded_full`（`session_changed`）及 `new_session` 中清空双源进程缓存与输出；
- [x] **P1-4**：修改 `src/app/update/chat/daemon.rs`（`Disconnected`），断连前高亮归属 Daemon 时立即清空输出并触发本地刷新；
- [x] **P1-5**：修改 `src/app/update/chat/cwd_switch.rs`（`contiguous_cwd_group`），复用 `timeline.rs` 的 `streaming_seq` 过滤暂缓渲染的权限切换与无 `message_id` Hook；

### 8.2 P1 修复（进程管理与 Daemon 引擎）
- [x] **P1-6**：修改 `src/chat/process/manager/mod.rs`（`write_stdin`），对运行中的非 TTY 进程返回 `stdin_unavailable` 英文错误而非误报 `process_exited`；
- [x] **P1-7**：修改 `src/chat/process/manager/spawn.rs`（`spawn_pty_supervisor`），线程创建失败时显式强杀子进程、清理沙箱临时文件并复位 `stdin_slot`/`stop` 槽；
- [x] **P1-8**：修改 `src/chat/process/manager/mod.rs`、`src/daemon/coordinator/engine/pane_lifecycle.rs`、`background.rs`、`engine.rs`：
  - 新增 `ProcessManager::has_active_processes()` 覆盖 `!is_terminal() || background_alive`；
  - `has_active_background_work` 补齐 `has_active_processes()` 与 DB `pending_reports` 判定；
  - `proc_rx` 补齐活跃工具镜像与进程计数即时同步；
  - `SubagentFinished` 与 `HybridAcp` 改走 `drain_daemon_background_reports`，且 `engine.rs` 严格 `≤ 1000` 行；

### 8.3 P2 修复（内存卫生、焦点竞态、红线治理）
- [x] **P2-1**：修改 `src/app/state/lx/chat/queries.rs`，`promote_long_running_commands` 末尾 `retain` 清理已结束/已晋升的 `running_command_started_at`（历史记录，后续已随 Phase 7 在 `lx-shell-tool-unfold-and-test-organization` 中整体移除）；
- [x] **P2-2**：修改 `src/ui/main_content/lx/history/cache/signature.rs`，对齐大折叠展开位哈希与 `LxChat::is_summary_collapsible_tool`（历史记录，其中 `is_unfolded_long_command` 后续已随 Phase 7 移除）；
- [x] **P2-3**：修改 `src/app/state/lx/task.rs` 与 `src/app/update/chat/task_page.rs`，新增 `resolve_focus_for` 避免双源并存时本地快照提前消费 Daemon `[open]` 定位；
- [x] **P2-4**：将 `src/app/state/lx/chat.rs` 中 `ModelsSnapshot` 拆出至 `src/app/state/lx/chat/models.rs`，使 `chat.rs` 严格 `≤ 1000` 行（750 行）；
- [x] **P2-5**：将 `AgentTools::execute_process` 中 `on_spawn` 改为纳秒级有界自旋 `try_lock`，彻底消除 `tokio::spawn` 乱序竞态；

### 8.4 Phase 8 回归测试与校验
- [x] 为上述 P1/P2 修复补充对应单元测试；
- [x] 核查全部改动生产文件 `wc -l ≤ 1000`；
- [x] 执行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`（0 errors）与受影响范围全部单测（234 passed, 0 failed）并提交。

