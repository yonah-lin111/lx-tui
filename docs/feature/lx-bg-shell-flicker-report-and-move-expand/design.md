# `lx` 后台 Shell 显示闪烁、主 Agent 漏收 Shell 汇报与移动会话消息展开修复设计文档

> 状态：**已实施完成并合并至 `dev`（含审查报告 [review.md](review.md) 与全部 P1/P2 修复）**
> 关联任务清单：[task.md](task.md)
> 目标目录：`docs/feature/lx-bg-shell-flicker-report-and-move-expand/`
> 取证基线：当前 `dev` 分支源码（`codegraph` + `codebase-memory-mcp` + 3 路 `explore` subagent 并行只读核验）

---

## 1. 已确认的设计边界（Grill Me 决策记录）

| 序号 | 所属问题 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| Q1 | Bug 1（后台 shell 显示闪烁） | **修复范围** | **两处同时根治**：① `TaskPage`（后台任务面板）在 Daemon 模式下的 500ms 周期性清空→回填闪烁；② 主对话历史区命令卡片运行态无效缓存失效与事件循环无条件 `dirty = true` | `ui/` 保持纯渲染无 IO；`TaskPage` 本地 `!cmd` 与 Daemon `exec_command` 共存时互不覆盖列表与输出 |
| Q2 | Bug 2（主 agent 等待 shell 不返回） | **Daemon 唤醒链路 + `tty: false` `stdin` 处理** | ① **必修复 Daemon 引擎后台汇报唤醒与虚拟窗格保活**；② **`tty: false` 管道进程 `stdin` 改为 `Stdio::null()`**（仅 `tty: true` 开放 `stdin` 与 `write_stdin` 交互，同步更新 `stdin_write_is_delivered_verbatim_without_newline` 单测为 `tty: true`） | Windows 沙箱 PTY（`PTY_USES_WRAPPER_PIPES` + `OutputSource::Pty`）虽复用 `spawn_pipe_target`，但属于 `tty: true`，必须保留 `Stdio::piped()` |
| 补充分析 | Bug 2（Shell 汇报内容） | **是否需要中间层 LLM 总结** | **不需要且不应引入**：直接传递 `exit_code`、`duration_ms`、`state` 与已截断的 `snapshot.tail` | 保持报错行号/退出码零失真、零额外延迟与故障点、与前台 `exec_command` 契约一致 |
| Q3 | Bug 2（后台进程寿命） | **未指定 `timeout_ms` 的后台进程是否加默认强杀上限** | **不设默认强杀上限**（仅调用方显式传 `timeout_ms` 时到期强杀） | 避免误杀长跑构建/dev server；真正挂死时用户可在 `TaskPage` 一键停止 |
| Q4 | Bug 3（移动会话消息展开） | **连续 `/move` 的合并与点击展开规则** | **选项 A**：保持与 `timeline.rs` 及 `/cd` 一致的「同来源连续合并成一条 `xN`、点击整体展开/折叠」，将 `contiguous_cwd_group` 对齐为按被点条目 `source`（`User` / `Move`）过滤并补齐可见 `hook` 阻塞项 | 单次 `/move` 点击自由展开/折叠（体验同 `compact`）；连续多次同来源 `/move` 与渲染层分组 1:1 严格对齐 |

---

## 2. 模块影响面与 1000 行红线预算

生产代码严格遵守单文件 `≤ 1000` 行约束；对逼近红线的文件（`engine.rs` 968 行、`daemon.rs` 951 行）控制净增量或下沉辅助逻辑到子模块：

| 文件路径 | 当前行数 | 预计变动 | 职责与红线管控 |
|---|---:|---:|---|
| `src/app/state/lx/task.rs` | 850 | +55 | 新增 `ProcessListSource`（`Local` / `Daemon`）与分源缓存字段 `local_processes` / `daemon_processes`，提供 `set_processes_for_source` 与按来源归属校验的 `set_output_for_source`（~905 行） |
| `src/app/update/chat/task_page.rs` | 381 | +25 | 调整 `on_process_listed` / `on_task_output`（或新增 `on_process_listed_for` / `on_task_output_for`）按来源路由，保持原有公共签名兼容单测（~406 行） |
| `src/app/update/chat/daemon.rs` | 951 | +8 | `SessionProcessesLoaded` 改调 `on_process_listed_for(Daemon)` / `on_task_output_for(Daemon)`；移除 `if response.processes.is_empty() { return false; }` 提前返回，允许空列表正常清空 `daemon_processes` 而不影响 `local_processes`；`Disconnected` 时清空各窗格 `daemon_processes`（~959 行） |
| `src/event/chat/process_page.rs` | 448 | +10 | `list_session_processes` 改调 `on_process_listed_for(Local)` / `on_task_output_for(Local)`（~458 行） |
| `src/ui/main_content/lx/history/cache/tool_signature.rs` | 361 | +12 | `ToolDetailView::Command` 在 `view.state.is_running()` 时跳过不可见的 `output_tail` / `truncated` / `dropped_bytes` 哈希（~373 行） |
| `src/ui/main_content/lx/history/cache/signature.rs` | 657 | +14 | `shell_signature` 在 `shell.is_running()` 时跳过不可见的 `shell.output` / `dropped_bytes` / `truncated` / `revision` 哈希（~671 行） |
| `src/event/mod.rs` | 863 | +6 | `process_receiver.recv()` 与 `try_recv()` 累加 `handle_process_event` 返回的 `bool`，仅在 `changed == true` 时置 `dirty = true`（~869 行） |
| `src/event/standalone.rs` | 791 | +6 | 同 `event/mod.rs`，累加 `handle_process_event` 返回值再决定 `dirty`（~797 行） |
| `src/daemon/coordinator/engine/pane_lifecycle.rs` | 92 | +45 | ① `has_active_background_work` 增加运行中进程与 `pending_shell_reports` 检查；② 抽出 `drain_daemon_background_reports` 公共辅助函数（消费 `apply_subagent_effects` + `persistence.pump` + `pump_chat_streams` + `mirror_background_started_runs` + `cleanup_idle_virtual_panes`），避免撑爆 `engine.rs`（~137 行） |
| `src/daemon/coordinator/engine.rs` | 968 | +15 | 在 `proc_rx.recv()`、`ChatNetEvent::Finished` 与 `tick` 分支调用 `drain_daemon_background_reports`，严格 ≤ 985 行 |
| `src/chat/process/manager/spawn.rs` | 545 | +22 | ① `spawn_pipe_target` 增加 `pipe_stdin: bool` 参数（`spawn_pipe` 传 `false` → `Stdio::null()`；`spawn_pty` 的 Windows 沙箱包装器传 `true` → `Stdio::piped()`）；② PTY supervisor 线程创建失败不再 `.ok()` 静默吞掉，改为清理句柄并 `handle.settle(ProcessState::Failed { ... })`（~567 行） |
| `src/chat/agent_loop/executor.rs` | 620 | +4 | `on_spawn` 回调改用短临界区阻塞锁 `lock()`（`turn` 锁仅包裹 `HashSet` 插入，无跨 `.await` 持锁），消除 `try_lock()` 失败漏登记取消目标的竞态 |
| `src/app/update/chat/cwd_switch.rs` | 253 | +18 | `contiguous_cwd_group` 按被点条目自身的 `source`（允许 `User` / `Move`）过滤同来源连续区间，并将跨来源 `cwd_switch` 与可见 `hook` 事件纳入 `blocking`（~271 行） |

---

## 3. 详细技术设计

### 3.1 Bug 1：后台运行 Shell 命令时命令显示区域闪烁和刷新

#### 3.1.1 根因拆解

1. **主闪烁源：`TaskPage` 在 Daemon 模式下的 500ms 周期性清空→重现**
   - 触发链：`src/event/mod.rs:460-463` 每 `500ms`（`TASK_PAGE_REFRESH_INTERVAL`）调用 `refresh_open_task_pages` → 压入 `Effect::ListSessionProcesses { pane }`。
   - `src/event/daemon.rs:109-134` 拦截该 Effect 时**镜像**一份异步 HTTP 请求 `list_client.list_session_processes(&session_id, active)`，但仍把原 Effect 留在 `state.effects` 中交给本地消费。
   - 同帧内 `src/event/chat/process_page.rs:68-70` 立即执行 `list_session_processes`：由于 Agent 的 `exec_command` 运行在 Daemon 进程内，客户端本地 `streams.runtimes` 为空，于是调用：
     - `update::on_process_listed(state, pane, Vec::new())` → **瞬间清空 `page.processes`**；
     - `update::on_task_output(state, pane, Vec::new())` → **瞬间清空 `page.output`**（界面闪现 `no running processes` / `no output yet`）。
   - 数毫秒后 HTTP 返回 `DaemonClientEvent::SessionProcessesLoaded`，`src/app/update/chat/daemon.rs:272-290` 再把 Daemon 进程与 `response.output_lines` 写回 `page.processes` / `page.output`。
   - 此外，当本地 `!cmd` 与 Daemon `exec_command` 并存时，两边还会互相覆盖对方的列表与高亮输出；且 `daemon.rs:269` 的 `if response.processes.is_empty() { return false; }` 导致最后一个 Daemon 进程退出后若没有本地清空就会残留僵尸项。

2. **次闪烁/重绘风暴源：主对话历史区运行态卡片指纹与无条件 `dirty`**
   - `src/ui/main_content/lx/history/tool/command.rs:395-399` 在 `view.state.is_running()` 时只渲染静态引导行 `TASK_OPEN_GUIDE`（`"open task panel · live output"`），**完全不渲染** `output_tail` / `truncated` / `dropped_bytes`。
   - `src/ui/main_content/lx/history/user_shell.rs:81-84` 在 `shell.is_running()` 时 `output_section` 直接返回 `None`，**完全不渲染** `shell.output` / `dropped_bytes` / `truncated`。
   - 然而 `tool_signature.rs:152-155` 与 `signature.rs:353-357` 仍无条件把这些运行期不可见字段（及每次输出递增的 `shell.revision`）写入缓存指纹，导致后台每吐出一行日志就令 `PaneCache::snapshot` 失效并触发全量 `snapshot::build`。
   - 同时 `src/event/mod.rs:706-715` 与 `src/event/standalone.rs:453-470` 忽略 `handle_process_event` 返回的 `bool`，只要收到 `ProcessUiEvent::Output` 就无条件 `dirty = true`，以最高 60fps（16ms）触发整屏 `tui.draw`。

#### 3.1.2 核心改造设计

**A. `TaskPage` 双源隔离合并（`src/app/state/lx/task.rs` + `task_page.rs` + `daemon.rs` + `process_page.rs`）**

```rust
// src/app/state/lx/task.rs

/// 后台进程快照的来源：客户端本地（`!cmd` 或无 Daemon 模式）与 Daemon 远端（`exec_command`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessListSource {
    Local,
    Daemon,
}
```

在 `TaskPage` 中新增两个私有的分源缓存槽（构造初始化为空 `Vec::new()`）：
```rust
    /// 最近一次本地进程快照（用于与 Daemon 快照无闪烁合并）。
    local_processes: Vec<ProcessEntry>,
    /// 最近一次 Daemon 进程快照（用于与本地快照无闪烁合并）。
    daemon_processes: Vec<ProcessEntry>,
```

合并与更新逻辑：
```rust
impl TaskPage {
    /// 按来源更新进程列表并合并为最终展示列表；仅在合并结果发生变化时返回 `true`。
    pub fn set_processes_for_source(
        &mut self,
        source: ProcessListSource,
        entries: Vec<ProcessEntry>,
        now_ms: i64,
    ) -> bool {
        let slot = match source {
            ProcessListSource::Local => &mut self.local_processes,
            ProcessListSource::Daemon => &mut self.daemon_processes,
        };
        if *slot == entries {
            // 当前来源未变，仍刷新 `now_ms` 保持一致性，但合并列表不变直接返回 false。
            self.now_ms = now_ms;
            return false;
        }
        *slot = entries;
        let merged = self.merge_process_sources();
        self.set_processes(merged, now_ms)
    }

    /// 合并 `local_processes` 与 `daemon_processes`（按 `session_id` 去重，保持稳定顺序）。
    fn merge_process_sources(&self) -> Vec<ProcessEntry> {
        let mut merged = Vec::with_capacity(self.local_processes.len() + self.daemon_processes.len());
        merged.extend(self.local_processes.iter().cloned());
        for entry in &self.daemon_processes {
            if !merged.iter().any(|existing| existing.session_id == entry.session_id) {
                merged.push(entry.clone());
            }
        }
        merged
    }

    /// 判断当前高亮进程是否归属指定来源（用于在多源并存时防止非归属来源误清输出区）。
    pub fn selected_belongs_to(&self, source: ProcessListSource) -> bool {
        let Some(selected) = self.selected() else {
            return false;
        };
        match source {
            ProcessListSource::Local => self
                .local_processes
                .iter()
                .any(|p| p.session_id == selected.session_id),
            ProcessListSource::Daemon => self
                .daemon_processes
                .iter()
                .any(|p| p.session_id == selected.session_id),
        }
    }

    /// 按来源更新高亮进程的输出尾部：
    /// - 合并列表为空时清空输出；
    /// - 仅当当前高亮进程归属该来源时才更新 `self.output`，杜绝另一来源的空输出覆盖。
    pub fn set_output_for_source(
        &mut self,
        source: ProcessListSource,
        output: Vec<String>,
    ) -> bool {
        if self.processes.is_empty() {
            return self.set_output(Vec::new());
        }
        if !self.selected_belongs_to(source) {
            return false;
        }
        self.set_output(output)
    }
}
```

接入点改造：
1. `src/app/update/chat/task_page.rs`：新增 `on_process_listed_for(state, pane, source, processes)` 与 `on_task_output_for(state, pane, source, output)`；保留 `on_process_listed` / `on_task_output`（内部委托 `ProcessListSource::Local` 或直接兼容既有单测）。
2. `src/event/chat/process_page.rs:261-263`：`list_session_processes` 调用 `on_process_listed_for(..., ProcessListSource::Local, entries)` 与 `on_task_output_for(..., ProcessListSource::Local, output)`。
   - **关键细节**：当窗口无绑定 `session_id` 时（L227），同时清空 `Local` 与 `Daemon` 两个来源。
3. `src/app/update/chat/daemon.rs:269-290`：
   - 删除 `if response.processes.is_empty() { return false; }`；
   - 将 `response.processes` 转换为 `Vec<ProcessEntry>`，调用 `on_process_listed_for(state, pane, ProcessListSource::Daemon, daemon_entries)` 与 `on_task_output_for(state, pane, ProcessListSource::Daemon, response.output_lines)`；
   - 在 `DaemonClientEvent::Disconnected` 时，对所有打开了 `TaskPage` 的窗格执行 `on_process_listed_for(state, pane, ProcessListSource::Daemon, Vec::new())`（配合 `on_task_output_for`），避免断连残留过期 Daemon 项。

**B. 主历史区运行态缓存指纹精确化（`tool_signature.rs` + `signature.rs`）**

1. `src/ui/main_content/lx/history/cache/tool_signature.rs:146-160`：
```rust
        Some(ToolDetailView::Command(view)) => {
            hash.write_u8(1);
            hash.write_str(&view.command);
            hash.write_str(&view.cwd);
            hash.write_u8(u8::from(view.tty));
            process_state_signature(hash, view.state);
            // 运行中历史卡片仅渲染静态引导行 `TASK_OPEN_GUIDE`，不展示输出正文/截断计数；
            // 跳过高频变化的输出字段，避免后台持续吐日志时每帧触发 HistorySnapshot 全量重建。
            if !view.state.is_running() {
                hash.write_u8(u8::from(view.truncated));
                hash.write_u64(view.dropped_bytes);
                hash.write_usize(view.output_tail.len());
                hash.write_edges(&view.output_tail);
            }
            hash.write_i64(view.started_at_ms.unwrap_or(-1));
            hash.write_i64(view.ended_at_ms.unwrap_or(-1));
            hash.write_u64(view.duration_ms.unwrap_or(u64::MAX));
            hash.write_u64(view.process_session_id.unwrap_or(u64::MAX));
        }
```

2. `src/ui/main_content/lx/history/cache/signature.rs:349-358`（`shell_signature`，同时服务于 `shell_block_signature`）：
```rust
    hash.write_str(&shell.command);
    hash.write_str(shell.state.as_str());
    hash.write_i64(shell.exit_code.map_or(-1, i64::from));
    hash.write_u64(shell.duration_ms.unwrap_or(u64::MAX));
    // 运行中 `!cmd` 卡片隐藏输出区（只显示 `TASK_OPEN_GUIDE`），不将高频变化的 output/revision 计入指纹。
    if !shell.is_running() {
        hash.write_usize(shell.output.len());
        hash.write_edges(&shell.output);
        hash.write_u64(shell.dropped_bytes);
        hash.write_u8(u8::from(shell.truncated));
        hash.write_u64(shell.revision);
    }
```

**C. 事件循环尊重 `handle_process_event` 脏标志（`src/event/mod.rs` + `src/event/standalone.rs`）**

```rust
process_event = process_receiver.recv() => {
    if let Some(event) = process_event {
        let mut changed = chat::handle_process_event(state, &mut chat_streams, persistence, event);
        while let Ok(event) = process_receiver.try_recv() {
            changed |= chat::handle_process_event(state, &mut chat_streams, persistence, event);
        }
        if changed {
            dirty = true;
        }
    }
}
```
> 说明：当 `ProcessUiEvent::Output` 到达时，若对应卡片已运行中且处于后台（且 `apply_process_output` 仍更新内存中的 `output_tail` 供退出或快照使用），`TaskPage` 本身通过 500ms 轮询拉取输出；而对于历史区，即便 `changed` 为 `true`，因为指纹未变，`PaneCache` 也会直接命中缓存，不会触发 `snapshot::build` 重排；当收到迟到/无关/已清理会话的事件返回 `false` 时，直接免除整帧重绘。

---

### 3.2 Bug 2：主 Agent 执行 Shell 命令停止回复等待汇报，但 Shell 不返回

#### 3.2.1 根因拆解

1. **根因 A（Daemon 模式必现）：后台 Shell 汇报唤醒链路在 Daemon 引擎中完全缺失**
   - 当 `exec_command` 转后台（`background: true`、`Ctrl+B`、或 120s 超时转后台），模型收到 `You will be notified automatically via <background-result kind="shell"> when it completes. Do not poll.` 后主动结束当前轮次进入 `Idle`。
   - `src/daemon/coordinator/engine.rs:189-193` 收到 `proc_rx.recv()` 时仅执行了：
     ```rust
     proc_ev = proc_rx.recv() => {
         if let Some(ev) = proc_ev {
             chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
         }
     }
     ```
     `handle_process_event` 把 `PendingShellReport` 放入 `streams.pending_shell_reports` 并压入 `Effect::DrainSubagentReports { pane }`，但 `engine.rs` **从未调用** `chat::apply_subagent_effects`，也没有 `persistence.pump`、`chat::pump_chat_streams` 或 `mirror_background_started_runs`！
   - 同理，当后台 shell 在主 agent 即将结束当前流（`ChatNetEvent::Finished`，`engine.rs:574-625`）时恰好退出，`update::on_stream_finished` 也会压入 `Effect::DrainSubagentReports { pane }`，但 `engine.rs` 同样未消费它。

2. **根因 B（Daemon 非根虚拟窗格必现）：`has_active_background_work` 未检查后台进程与待投 Shell 汇报**
   - `src/daemon/coordinator/engine/pane_lifecycle.rs:16-41` 的 `has_active_background_work` 仅检查了 `streams.subagents` 与 `streams.hybrid`，漏掉了：
     - `streams.runtimes.get(session_id)` 中仍在运行的进程（`running_count() > 0`）；
     - `streams.pending_shell_reports.get(session_id)` 中尚未投递的汇报。
   - 结果：非根会话在后台 shell 运行期间结束主轮次后，`cleanup_idle_virtual_panes` 会**立即销毁该会话的虚拟窗格**；随后 shell 退出时 `process_events.rs:198` 在 `state.all_pane_ids()` 中已找不到对应窗格，汇报彻底丢弃。

3. **根因 C（命令挂死）：`tty: false` 管道模式长期持有 `stdin` 管道不关闭**
   - `src/chat/process/manager/spawn.rs:86` 无条件 `.stdin(Stdio::piped())` 并由 `spawn_stdin_task` 持有 `ChildStdin`。非交互命令一旦读 stdin（交互确认/密码提示/`read`），永远收不到 `EOF`，120s 转后台后永远不退出、永不触发汇报。

4. **根因 D（健壮性隐患）**
   - `src/chat/process/manager/spawn.rs:393-468`：PTY supervisor 线程创建失败被 `.ok()` 吞掉，导致 `handle.settle(...)` 永不调用。
   - `src/chat/agent_loop/executor.rs:424`：`on_spawn` 回调使用 `turn.try_lock()`，极端竞态下可能漏登记进程 `session_id`，导致取消本轮时漏杀进程。

#### 3.2.2 核心改造设计

**A. 虚拟窗格保活与 Daemon 统一后台汇报泵（`src/daemon/coordinator/engine/pane_lifecycle.rs` + `engine.rs`）**

1. 在 `pane_lifecycle.rs` 中补齐 `has_active_background_work`：
```rust
pub(super) fn has_active_background_work(streams: &ChatStreams, session_id: &str) -> bool {
    streams
        .subagents
        .values()
        .any(|h| h.root_session == session_id || h.parent.session == session_id)
        || streams
            .hybrid
            .runs
            .values()
            .any(|h| h.parent_session == session_id && h.status == ExternalAgentStatus::Running)
        || streams
            .hybrid
            .pending_spawns
            .values()
            .any(|(_, s)| s == session_id)
        || streams
            .hybrid
            .pending_resumes
            .values()
            .any(|(_, s)| s == session_id)
        || streams
            .hybrid
            .undelivered_terminal_runs
            .values()
            .any(|s| s == session_id)
        || streams
            .runtimes
            .get(session_id)
            .is_some_and(|rt| rt.manager().running_count() > 0)
        || streams
            .pending_shell_reports
            .get(session_id)
            .is_some_and(|reports| !reports.is_empty())
}
```

2. 在 `pane_lifecycle.rs` 中抽出 Daemon 后台汇报排空辅助函数 `drain_daemon_background_reports`（避免 `engine.rs` 超过 1000 行）：
```rust
/// 消费 `state.effects` 中的后台汇报唤醒效应（含后台 shell / subagent / external），
/// 落库、拉起新流并镜像到 `SessionCoordinator` 供外部 TUI/Web 客户端实时同步。
#[allow(clippy::too_many_arguments)]
pub(super) fn drain_daemon_background_reports(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    ev_tx: &mpsc::UnboundedSender<AppEvent>,
    coordinator: &SessionCoordinator,
    session_panes: &mut HashMap<String, PaneId>,
    steer_rxs: &mut HashMap<String, mpsc::UnboundedReceiver<super::super::SteerCommand>>,
    root_pane: PaneId,
) {
    if chat::apply_subagent_effects(state, streams, persistence) {
        persistence.pump(state);
        chat::pump_chat_streams(state, streams, ev_tx, persistence);
        super::mirror_background_started_runs(state, coordinator, session_panes, steer_rxs);
    }
    cleanup_idle_virtual_panes(state, streams, coordinator, session_panes, root_pane);
}
```
> 注意：`mirror_background_started_runs` 目前在 `engine.rs` 中定义，只需将其可见性改为 `pub(super)` 即可由 `pane_lifecycle.rs` 调用。

3. 在 `src/daemon/coordinator/engine.rs` 三个时机接入：
   - **`proc_rx.recv()` 分支**（L189-193）：
     ```rust
     proc_ev = proc_rx.recv() => {
         if let Some(ev) = proc_ev {
             chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
             // 批量排空同批在途进程事件，减少重复泵送。
             while let Ok(ev) = proc_rx.try_recv() {
                 chat::handle_process_event(&mut state, &mut streams, &persistence, ev);
             }
             persistence.pump(&mut state);
             drain_daemon_background_reports(
                 &mut state,
                 &mut streams,
                 &mut persistence,
                 &ev_tx,
                 &coordinator,
                 &mut session_panes,
                 &mut steer_rxs,
                 root_pane,
             );
         }
     }
     ```
   - **`ChatNetEvent::Finished` 分支**（L616-625）：在 `streams.finish(&key)`、`steer_rxs.remove(&key.session)` 之后，用 `drain_daemon_background_reports(...)` 替换原先孤立的 `cleanup_idle_virtual_panes(...)`，确保主轮结束瞬间若已有 `pending_shell_reports` 就绪，立即开启自动回合投递而不回收虚拟窗格。
   - **`tick` 分支**（L250 附近）：若 `state.effects` 中仍有待消费的 `Effect::DrainSubagentReports`（兜底防漏），同样调用 `drain_daemon_background_reports(...)`。

**B. `tty: false` 关闭 `stdin`（`Stdio::null()`）与 PTY supervisor 兜底（`src/chat/process/manager/spawn.rs`）**

1. 修改 `spawn_pipe_target` 签名增加 `pipe_stdin: bool`：
   - `spawn_pipe`（`tty: false`）调用 `self.spawn_pipe_target(handle, target, cwd, OutputSource::Stdout, false)`；
   - `spawn_pty` 的 Windows 沙箱分支（`tty: true` + `PTY_USES_WRAPPER_PIPES`）调用 `self.spawn_pipe_target(handle, target, cwd, OutputSource::Pty, true)`；
   - `spawn_pipe_target` 内部：
     ```rust
     command
         .args(target.args)
         .current_dir(cwd)
         .stdin(if pipe_stdin {
             std::process::Stdio::piped()
         } else {
             std::process::Stdio::null()
         })
         .stdout(std::process::Stdio::piped())
         .stderr(std::process::Stdio::piped())
         .kill_on_drop(true);
     ```
   - 当 `pipe_stdin == false` 时，`child.stdin.take()` 为 `None`，不启动 `spawn_stdin_task`，子进程读 `stdin` 立即收到 `EOF`；若模型仍对 `tty: false` 进程调用 `write_stdin` 发送非空 `chars`，`write_stdin` 中检查 `handle.stdin_slot` 为 `None` 会返回清晰的英文错误（提示该进程未开启交互 stdin，应使用 `tty: true`）。

2. 修复 PTY supervisor 线程创建失败被 `.ok()` 吞掉（`src/chat/process/manager/spawn.rs:393-468`）：
   - 将 `std::thread::Builder::new().spawn(...)` 的 `Err(error)` 显式处理：记录 `tracing::error!`、关闭 `handle.stdin_slot` 并调用 `handle.settle(ProcessState::Failed { message: format!("failed to spawn pty supervisor: {error}") })`，确保绝不出现永久挂死的 `Running` 句柄。

3. 修复 `on_spawn` 登记竞态（`src/chat/agent_loop/executor.rs:424`）：
   - `self.turn` 为 `Arc<std::sync::Mutex<TurnContext>>`，仅在内存集合中做微秒级 `HashSet::insert`，无跨 `.await` 持锁；将 `try_lock()` 改为 `lock().unwrap_or_else(|e| e.into_inner())`（或配合 `if let Ok(mut turn) = turn.lock()`，遵循禁止 `unwrap` 规范），杜绝并发锁竞争导致漏登记取消目标。

---

### 3.3 Bug 3：`lx` 移动会话后无法像 `compact` 一样点击展开移动消息内容

#### 3.3.1 根因拆解

移动会话 `/move` 写入 `agent_cwd_switch` 表时 `source = CwdSwitchSource::Move`，生成 6 行英文 `<system-update>` 正文：
- `timeline.rs:102-109, 249-283`：已支持 `CwdSwitchSource::Move`，且按「索引紧邻 + 同来源 + 无阻塞事件」合并分组；
- `cwd_switch.rs`（UI）与 `snapshot/switches.rs`：已正常生成 `SystemCard`（6 > 2 行，带 `ClickSpan`）并注册 `CardKind::CwdSwitch { switch_id, expanded }`；
- `history_hit.rs:825-827` 与 `event/mouse/`：已正常命中并派发 `update::toggle_lx_card` → `cwd_switch::toggle_cwd_switch`；
- **唯一断点**：`src/app/update/chat/cwd_switch.rs:187-253` 的 `contiguous_cwd_group` 仍停留在旧版只支持 `/cd` 的实现：
  1. 硬编码只过滤 `switch.source == CwdSwitchSource::User`，导致 `Move` 记录直接查找失败返回空 `Vec`，`toggle_cwd_switch` 返回 `false`；
  2. `blocking` 列表漏掉了可见的 `lx.hooks.events`（而 `timeline.rs:269` 已将 `next_hook` 作为阻塞边界）。

#### 3.3.2 核心改造设计

修改 `src/app/update/chat/cwd_switch.rs` 中的 `contiguous_cwd_group`：

```rust
/// 找出 `switch_id` 所属的连续合并目录切换/会话迁移区间（支持 `User` 与 `Move`，仅同来源合并）。
fn contiguous_cwd_group(lx: &Lx, switch_id: &str) -> Vec<String> {
    let Some(target_source) = lx
        .cwd_switch
        .switches
        .iter()
        .find(|switch| switch.id == switch_id)
        .map(|switch| switch.source)
        .filter(|source| matches!(source, CwdSwitchSource::User | CwdSwitchSource::Move))
    else {
        return Vec::new();
    };
    let same_source: Vec<(usize, &CwdSwitchNoticeView)> = lx
        .cwd_switch
        .switches
        .iter()
        .enumerate()
        .filter(|(_, switch)| switch.source == target_source)
        .collect();
    let Some(idx) = same_source
        .iter()
        .position(|(_, switch)| switch.id == switch_id)
    else {
        return Vec::new();
    };
    let mut blocking = Vec::new();
    let messages = &lx.chat.messages;
    for message in messages {
        let is_legacy_report = message.role == "user"
            && !message.reports.is_empty()
            && !messages
                .iter()
                .any(|other| other.turn_index == message.turn_index && other.role == "assistant");
        if !is_legacy_report {
            blocking.push(message.sequence);
        }
    }
    for notice in &lx.chat.notices {
        blocking.push(notice.sequence);
    }
    for checkpoint in &lx.compact.checkpoints {
        blocking.push(checkpoint.sequence);
    }
    for switch in &lx.model_switch.switches {
        blocking.push(switch.sequence);
    }
    for switch in &lx.permission_switch.switches {
        blocking.push(switch.sequence);
    }
    for hook in &lx.hooks.events {
        if hook.visible {
            blocking.push(hook.sequence);
        }
    }
    for switch in &lx.cwd_switch.switches {
        if switch.source != target_source {
            blocking.push(switch.sequence);
        }
    }
    let has_blocker = |prev_seq: i64, next_seq: i64| -> bool {
        blocking
            .iter()
            .any(|&seq| seq > prev_seq && seq <= next_seq)
    };
    let is_adjacent_group = |left: usize, right: usize| -> bool {
        let (left_raw, left_item) = same_source[left];
        let (right_raw, right_item) = same_source[right];
        left_raw + 1 == right_raw && !has_blocker(left_item.sequence, right_item.sequence)
    };
    let mut start = idx;
    while start > 0 && is_adjacent_group(start - 1, start) {
        start -= 1;
    }
    let mut end = idx;
    while end + 1 < same_source.len() && is_adjacent_group(end, end + 1) {
        end += 1;
    }
    same_source[start..=end]
        .iter()
        .map(|(_, switch)| switch.id.clone())
        .collect()
}
```

关键不变量：
- 与 `timeline.rs:259` 保持完全同源的双重判定：`left_raw + 1 == right_raw`（在原始 `switches` 中下标紧邻，自动阻断夹在中间的 `Tool` 或另一来源切换）且无任何其他时间线阻塞事件（含可见 `hook`）；
- `CwdSwitchSource::Tool` 依然不渲染也不可点击（`filter` 拦截返回空 `Vec`）。

---

## 4. 验证与回归测试策略

遵循「修复 bug 先补复现测试，再改代码」及「精确校验优先、最终全量校验」原则：

1. **Bug 1 单元测试**：
   - `TaskPage` 双源合并测试（`src/app/update/chat/tests/task_page.rs`）：
     - Daemon 进程已存在时，本地 `Local` 回投空列表不清空 `page.processes` 与 `page.output`（无闪空，且返回 `false` 不置脏）；
     - `Local`（`!cmd`）与 `Daemon`（`exec_command`）并存时，各自更新互不覆盖对方列表与选中输出；
     - Daemon 进程全部退出回投空列表时正确移除 Daemon 项且保留本地项。
   - 历史缓存指纹测试（`src/ui/main_content/lx/history/cache/tests.rs`）：
     - 运行中 `ToolDetailView::Command` 变化 `output_tail` / `dropped_bytes` 时指纹不变；变为终态后指纹变化；
     - 运行中 `UserShellView` 变化 `output` / `revision` 时指纹不变；变为终态后指纹变化。
2. **Bug 2 单元测试**：
   - Daemon 引擎与虚拟窗格保活测试（`src/daemon/coordinator/engine/tests.rs`）：
     - `has_active_background_work` 在存在运行中 shell 进程或 `pending_shell_reports` 时返回 `true`，`cleanup_idle_virtual_panes` 不回收该虚拟窗格；
     - 模拟后台 shell 退出写入 `pending_shell_reports` + `Effect::DrainSubagentReports`，验证 `drain_daemon_background_reports` 消费汇报并拉起自动续轮。
   - `tty: false` EOF 测试（`src/chat/process/manager/tests.rs`）：
     - `tty: false` 下执行 `read line` 立即收到 EOF 退出，不再阻塞超时；
     - 原 `stdin_write_is_delivered_verbatim_without_newline` 改为 `tty: true` 验证交互写入正常。
3. **Bug 3 单元测试**：
   - `src/app/update/chat/tests/`（`cwd_switch` 测试）：
     - 单条 `CwdSwitchSource::Move` 调用 `toggle_cwd_switch` 返回 `true` 并翻转展开/折叠状态；
     - 连续两条 `Move` 合并组切换展开；`Move` 与 `User` 相邻或中间夹杂可见 `hook` 时不跨组误合并。
4. **最终命令校验**：
   - `cargo fmt`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test`（先定向单测，最终全量确认无回归）
   - TUI 视觉与交互由用户 `cargo run` 最终确认。

---

## 5. 补充需求设计（Phase 5 & Phase 6）

### 5.1 补充 Grill Me 决策记录

| 序号 | 所属需求 | 决策项 | 已确认结论 | 关键约束与不变量 |
|---|---|---|---|---|
| S-Q1 | 补充需求 1（后台快捷键说明） | **提示位置与显示时机** | 加在运行中 `exec_command` 与 `!cmd` 卡片引导行末尾（`open task panel · live output · ctrl+b background`），**仅在前台运行态显示**，转入后台后自动隐去 `ctrl+b background`（保留 `chat_bar` 现有提示） | `exec_command` 以 `view.state.is_running() && matches!(call.status, ToolStatus::Pending \| ToolStatus::Running)` 判前台；`!cmd` 以 `shell.is_foreground_running()` 判前台；`shell.backgrounded` 进缓存指纹确保按 `Ctrl+B` 立刻刷新 |
| S-Q2 | 补充需求 2（前后台切换分析） | **参考 `opencode-v2` 的切换机制** | 确认现状：`lx-tui` 与 `opencode-v2` 均完整支持「前台 → 后台」单向切换（显式 `background` / 超时自动转后台 / `Ctrl+B`），均不支持反向「后台 → 前台」阻塞 | 无需新增反向切回前台能力，查看实时输出与停止统一走后台任务面板 |
| S-Q3 | 补充需求 3（`You run command` 撤回与菱形图标） | **撤回动作、运行态边界与图标** | ① `You run command` 图标由 `■`/`□` 替换为系统事件菱形 `◆`/`◇`（`STEP_MARK_DIAMOND_FILLED` / `STEP_MARK_DIAMOND_HOLLOW`）；② 纳入 `/rewind` 与 `compact`/`recap`/`usage` 同类（按 `sequence` 逐条选中最新已完成项 + 卡片选中高亮），动作仅 `Delete command` / `Cancel`，只删对话记录不碰文件；③ 运行中 `!cmd` 禁止撤回 | 复用 `RewindTargetKind::UserShell`、`RewindAction::DeleteUserShell`、`Effect::DeleteUserShell`，不改数据库 `SCHEMA_VERSION` |

### 5.2 Phase 5 关键设计（运行中 Shell 卡片 `Ctrl+B` 快捷键说明）

- `src/ui/text/agent.rs`：新增 `TASK_OPEN_AND_BACKGROUND_GUIDE = "open task panel · live output · ctrl+b background"` 与纯函数 `running_task_guide(can_background: bool) -> &'static str`。
- `src/ui/main_content/lx/history/tool/command.rs`：`view.state.is_running()` 时，依据 `matches!(call.status, ToolStatus::Pending | ToolStatus::Running)` 决定是否附带 `ctrl+b background`。
- `src/ui/main_content/lx/history/user_shell.rs`：`shell.is_running()` 时，依据 `shell.is_foreground_running()` 决定是否附带 `ctrl+b background`。
- `src/ui/main_content/lx/history/cache/signature.rs`：`shell_signature` 补写 `hash.write_u8(u8::from(shell.backgrounded))`，保证 `!cmd` 按 `Ctrl+B` 转后台瞬间触发卡片重绘隐藏快捷键提示。

### 5.3 Phase 6 关键设计（`You run command` 菱形 `◆` 图标与 `/rewind` 撤回）

- **菱形图标与选中高亮**：
  - `src/ui/main_content/lx/history/user_shell.rs`：`header_mark` 全部改用 `STEP_MARK_DIAMOND_FILLED` (`◆`) / `STEP_MARK_DIAMOND_HOLLOW` (`◇`)。
  - `src/ui/main_content/lx/history/paint/legacy.rs`：`BlockSource::Shell` 接入 `selected_rewind == Some(message.id.as_str())` 背景高亮（`style::chat_user_target_bg()`）。
- **`/rewind` 状态机、事件与 DB 闭环**（严格对齐 `DeleteUsageCard`）：
  - `src/app/state/lx/rewind.rs`：新增 `RewindAction::DeleteUserShell`、`RewindTargetKind::UserShell`、`RewindScope::UserShell`、`RewindPanel::for_user_shell()`。
  - `src/app/effects.rs` & `src/db/service.rs`：新增 `UserShellDeleteRequest` 与 `Effect::DeleteUserShell`。
  - `src/app/update/chat/rewind.rs` & `rewind_system.rs`：`arm()` 与 `select_latest()` 将最新已完成 `user_shell`（`!s.is_running()`）纳入统一 `sequence` 竞争；若最新 `user_shell` 仍在运行中则阻止对该条撤回；新增 `select_user_shell`、`apply_user_shell_enter`、`on_user_shell_deleted`。
  - `src/db/chat/user_shell.rs` & `src/event/chat/rewind.rs`：新增 `Database::delete_user_shell_message` 校验 `kind = 'user_shell'`、`status <> 'streaming'` 且无更晚消息/检查点，原子删除 `agent_message` 行（级联删 `agent_message_part`）、写入 `agent_rewind_operation` 并递增 `agent_session.revision`。
  - `src/ui/text.rs` & `src/ui/main_content/lx/slash.rs`：新增英文文案 `Delete command` / `Deletes this command record only · files untouched` / `Command removed`。

### 5.4 Phase 7 关键设计（前台长任务命令满 5s 自动移出大折叠且不再折回）

> 后续状态：本规则已被 `docs/feature/lx-shell-tool-unfold-and-test-organization/` 取代，代码已移除 `promoted_long_commands` / `is_unfolded_long_command` / `promote_long_running_commands`；所有 shell 命令工具恢复始终留在大折叠内。以下为历史记录。

- **已确认规则（Grill Me）**：阈值 `LONG_COMMAND_UNFOLD_MS = 5_000`（5 秒）；前台运行满 5s 自动移出大折叠并粘性保持（后续转后台或结束均不再折回）；仍在运行中的后台 `exec_command`（含显式 `background: true`）同样直接独立展示；`/resume` 重载历史时按 `duration_ms >= 5_000`（或 `ended_at_ms - started_at_ms >= 5_000`）保持一致。
- **实现位置**：
  - `src/app/state/lx/chat.rs`：`LxChat` 新增 `promoted_long_commands: BTreeSet<String>`（`clear()` 同步清空）；
  - `src/app/state/lx/chat/queries.rs`：新增 `LONG_COMMAND_UNFOLD_MS`、`LxChat::is_unfolded_long_command`、`LxChat::promote_long_running_commands`，并在 `LxChat::is_summary_collapsible_tool` 中排除被移出的长任务命令；
  - `src/app/update/chat/loading.rs`：`tick_loading_frame` 在流式每帧（100ms）调用 `promote_long_running_commands(now_ms)`，达到 5s 立即触发重绘；
  - `src/ui/main_content/lx/history/cache/signature.rs`：`step_signature` 纳入 `source.chat.is_unfolded_long_command(call)` 确保移出瞬间失效重建。

