# 代码与文档评审报告（review.md）

- **评审范围**：
  - 第一轮：分支 `feat/agent-worktree-binding-cleanup-and-lx-usage`（基线 `7cba7c74` 至 `c6f7f6b7`），涵盖 Phase 1–3 与规范合规性（`P0-1`–`P0-4`、`P1-1`–`P1-13`、`P2-1`–`P2-8`、`P3-1`–`P3-6`）。
  - 第二轮：分支 `fix/agent-worktree-auto-bind`（基线 `dev` = `dcf5d451`，评审提交 `98ce6bc9`），涵盖跨 linked worktree 外部会话发现、OpenCode 省略号截断 OSC 标题匹配、同步分组排序与未缓存 `cwd` 即时刷新（`P1-14`–`P1-19`、`P2-9`–`P2-12`、`P3-7`–`P3-8`）。
- **排序说明**：按严重度由高到低排列（`P0` → `P1` → `P2` → `P3`），每项列出关键点、错误原因与修复方案。
- **当前状态**：**第一轮与第二轮 `P0`–`P3` 全部已修复并合入 `dev`**（`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 全绿，受影响模块 79 项测试全绿，无 `P0` 缺陷；`.worktrees/fix-agent-worktree-auto-bind`、分支 `fix/agent-worktree-auto-bind` 及对应隔离库已清理）。

---

## P0 — 阻断性缺陷（功能失效 / 进程误杀 / 状态永久卡死）

### P0-1：`AppEvent::AgentWorktreeCwdsSynced` 在 `run_loop` `recv()` 首条分支被丢弃，会话 cwd 轮询首轮即卡死
- **关键点**：
  - `src/event/mod.rs`（`run_loop`：`recv()` 首条消息分支 `:830-850` vs `try_recv()` 排空循环 `:881-887`）
  - `src/event/dispatch.rs`（`handle_app_event` `:354`）
  - `src/event/agent_worktree.rs`（`AgentWorktreeMonitor`、`finish_sync`、`apply_cwd_updates`）
- **错误原因**：
  - `run_loop` 仅在 `while let Ok(message) = receiver.try_recv()` 循环中拦截 `AppEvent::AgentWorktreeCwdsSynced` 调用 `finish_sync` 与 `apply_cwd_updates`；而 `message = receiver.recv()` 拿到的队列首条消息未处理该变体，直接走 `handle_app_event`，其在 `dispatch.rs:354` 是空操作 `{}`。
  - 后台 1.5s cwd 同步完成后通常作为空闲唤醒首条事件到达，导致 `finish_sync` 永不执行、`inflight_sync` 永久保持 `true`，`lx` / `opencode` / `claude` / `codex` 会话目录探测在首个周期后永久停摆。
- **修复方案**：
  - 抽取统一分派逻辑，使 `receiver.recv()` 首条消息路径（`handle_app_event` 之前）与 `receiver.try_recv()` 循环同等处理 `AppEvent::AgentWorktreeCwdsSynced`。
- **状态**：**已修复**

### P0-2：`close_workspace` / `close_tab` / `close_pane` 仍并发推送 `Effect::CancelExternalAgents`，绕过 `surviving_sessions` 守卫误杀共享会话的外部 ACP 实例
- **关键点**：
  - `src/app/update/workspace.rs`（`close_workspace:632-643`、`close_tab:769-794`、`close_pane:823-839`）
  - `src/event/mod.rs:571-578`
  - `src/event/cleanup.rs`（`release_panes:128-178`）
  - `src/event/chat/hybrid/stream.rs:564-568`
- **错误原因**：
  - 三处关闭入口在推送 `Effect::ReleasePanes` 的同时，仍保留旧逻辑无条件推送 `Effect::CancelExternalAgents { pane: Some(pane_id), session_id, agent_id: None }`。
  - 事件循环先执行 `chat::pump_chat_streams`（按 `h.parent_pane == pane_id` 立即终止外部 ACP），后执行 `cleanup::apply_cleanup_effects`，使 `release_panes` 中的 `!surviving_sessions.contains(session_id)` 保护完全失效。
- **修复方案**：
  - 移除 `close_workspace` / `close_tab` / `close_pane` 中冗余的 `Effect::CancelExternalAgents` 入队，统一交由 `ReleasePanes` -> `cleanup::release_panes` 决定；
  - 若关闭 `pane_id` 后仍有其他存活窗格绑定同一 `session_id`，将 `streams.hybrid.runs` 中 `parent_pane == pane_id` 的句柄重新锚定到存活窗格。
- **状态**：**已修复**

### P0-3：`PtySession::terminate` 与 `shutdown_all_ptys` 存在 `try_reap()` 后 PID 复用误杀风险，且 Windows 跳过进程组强杀
- **关键点**：
  - `src/pty/mod.rs`（`is_own_group:250-254`、`terminate:289-320`）
  - `src/event/cleanup.rs`（`shutdown_all_ptys:254-278`）
  - `src/platform/process.rs:66-92`
- **错误原因**：
  - `shutdown_all_ptys` 在 200ms 轮询中使用 `try_reap()` 收割已退出进程（`self.reaped = true`，PID 归还 OS），随后仍对全部会话调用 `terminate(true)`。`terminate` 未检查 `self.reaped`，且 `is_own_group` 使用 `|| process_group_has_members(pid)`，一旦 OS 将已回收 PID 复用给新进程组，`SIGKILL` 或 `child.kill()`（`SIGHUP`）会误杀无关进程。
  - Windows 下 `process_start_time` 恒返回 `None`、`process_group_has_members` 恒返回 `false`，导致 `is_own_group` 恒为 `false`，`taskkill /PID /T [/F]` 永远不会触发。
- **修复方案**：
  - `PtySession::terminate` 在 `self.reaped` 为 `true` 时直接跳过组信号与 `child.kill()`（`shutdown_all_ptys` 仅对未收割会话调用 `terminate(true)`）；在 `terminate` 末尾收割成功才置 `reaped = true`。
  - 在 `#[cfg(windows)]` 下，`is_own_group` 基于 `!self.reaped` 允许执行 `taskkill /T`。
- **状态**：**已修复**

### P0-4：`stop_all_subagents_for_session` 对“通道已关闭但未结算”句柄直接移除导致 DB 卡死，且缺少无 DB 传递遍历与阻塞/重插守卫
- **关键点**：
  - `src/event/chat/subagent/launch.rs:579-627`
  - `src/event/chat/subagent/lifecycle.rs:231-259`
  - `src/event/chat/subagent/settle.rs:54-60, 231-237, 335-346`
- **错误原因**：
  - `handle.cancel.send(true).is_err()`（子 loop 已退出、`SubagentFinished` 尚在通道排队）时，`launch.rs:616-625` 直接从 `streams.subagents` 删除句柄而未结算，导致后续 `finish_subagent_with_billing` 查不到句柄直接返回 `false`，`agent_subagent` / `agent_message` 永久滞留在 `running`/`streaming`。
  - 仅靠 DB `resolve_session_tree_root` + `root_session` 匹配，当无 `workspace`/无 DB 或传入子会话 ID 时无法沿 `parent.session -> child_session_id` 递归停止全部后代；未唤醒 `chat::ask` 与 `chat::hybrid::wait`；`settle.rs` 在 `was_closed == true` 时仍可能触发 `budget_hit` 或 `saved_frozen` 重插。
- **修复方案**：
  - 对 `cancel.send(true).is_err()` 的死句柄改调 `finish_subagent_with_billing(..., StopReason::Cancelled, ...)` 立即结算终态（对齐 `lifecycle.rs:246-259`）；
  - 在 `stop_all_subagents_for_session` 增加基于 `HashSet<String>` 防环的 `handle.parent.session` 内存传递闭包收集，并同步取消 `chat::ask` 与 `chat::hybrid::wait`；
  - 在 `settle.rs` 中当 `was_closed == true` 时跳过 `saved_frozen` 重插与 `budget_hit` 恢复标记写入，并清理 `subagent_budgets` / `pinned_subagent_models` / `frozen`。
- **状态**：**已修复**

---

## P1 — 严重逻辑、泄漏、竞态与交互缺陷

### P1-1：`Pane::retained_terminal_agent()` 遗漏 `terminal_agent_worktree` 导致已退出 Agent 隐身，且各清理路径不对称
- **关键点**：
  - `src/app/state/pane.rs:295-308`
  - `src/app/update/agent_title.rs:120-126, 271-278, 366-369`
  - `src/app/update/bind_session.rs:321-327`
  - `src/app/update/agent_worktree.rs:186-189`
  - `src/db/service/layout.rs:248-253`
- **错误原因**：
  - `update_pane_agent`、`to_persisted_layout`、`restore_workspace_layout` 与 `accepts_agent_title` 均将 `terminal_agent_worktree` 作为已退出保留态依据，但 `Pane::retained_terminal_agent()` 仅检查 `terminal_agent_title` 与 `terminal_agent_session`，导致仅有 worktree 绑定的已退出 Agent 在侧栏消失。
  - 反之，标题/会话清除逻辑只检两项就把 `terminal_agent_exited` 置 `false`；而 git 刷新清掉失效 worktree 后未检查是否已无保留元数据从而复位 `terminal_agent_exited` 与 `terminal_agent_command`。
- **修复方案**：
  - 在 `Pane` 抽出 `has_retained_agent_metadata(&self, kind: Option<AgentKind>)` 统一覆盖 `title` / `session` / `worktree` 三者；
  - 更新 `retained_terminal_agent()` 及全部标题/会话/worktree 清理分支与空白窗格判定共用该方法。
- **状态**：**已修复**

### P1-2：`BindWorktreeDialog` 滚动条拖拽 `bind_worktree_scroll_drag` 缺少释放与清理路径，松手后永久卡住
- **关键点**：
  - `src/event/mouse/drag.rs:693-716, 809`
  - `src/event/mouse/press.rs:60-70`
  - `src/app/update/quit.rs:88-89`
  - `src/app/update/selection/mod.rs:207-208`
  - `src/app/update/compact_layout.rs:97-106`
- **错误原因**：
  - `overlay_scrollbar.rs:110` 按下时设置 `state.bind_worktree_scroll_drag = Some(grab)`，但 `handle_mouse_up_left`、`handle_mouse_down_left`、`clear_active_gestures`、`stop_active_selection_drags` 与 `clear_compact_transition_drags` 均漏掉清理该字段。拖拽一次滚动条后，弹窗内后续鼠标移动/拖动持续被滚动条劫持。
- **修复方案**：
  - 在上述五处与 `bind_session_scroll_drag` 对齐补齐 `bind_worktree_scroll_drag` 的清空逻辑。
- **状态**：**已修复**

### P1-3：Worktree 自动归属规则 B 跳过 linked worktree 工作区与已绑定 Agent，并行场景会错绑
- **关键点**：
  - `src/app/update/agent_worktree.rs:241-271`
- **错误原因**：
  - 规则 B 在统计 `working_candidates` 时直接跳过 `is_linked_ws` 与已绑定 worktree 的 Agent。当同仓库子 worktree 工作区中的 Agent B 或已绑定 Agent C 创建新 worktree 时，它们被排除导致主仓库唯一未绑定的 `Working` Agent A 满足 `len == 1` 而被错误归属。
- **修复方案**：
  - 先统计同仓库**所有**工作区（含 linked worktree 工作区与已绑定 Agent）的活跃 `Working`（含 10s 宽限期）总人数作歧义守卫；仅当全仓库活跃工作 Agent 总数 **恰好等于 1**、且该唯一 Agent 位于主仓库工作区且未绑定时才执行规则 B 归属。
- **状态**：**已修复**

### P1-4：`apply_cwd_updates` 覆写实时 `terminal_agent_cwd` 引发乒乓，且缺少防串台校验
- **关键点**：
  - `src/event/agent_worktree.rs:234-274`
  - `src/app/state/pane.rs`
  - `src/event/session.rs:247-256`
- **错误原因**：
  - 静态会话元数据（`claude` pid json / `codex` rollout 首行等）与前台 `process_cwd(pid)` 共用 `pane.terminal_agent_cwd`，当 Agent 已进入 worktree 而会话元数据仍为仓库根目录时每 1.5s 发生乒乓覆写；且回投未校验 `expected_pid` / `expected_session_id` 与重启/pending 跳过。
- **修复方案**：
  - 在 `Pane` 新增独立的 `terminal_session_cwd: Option<PathBuf>`，与前台 `terminal_agent_cwd` 拆分；规则 A 按 `[terminal_agent_cwd, terminal_session_cwd, pane.cwd]` 优先级（或在两者间优先更精确的实时前台 cwd）探测；
  - `collect_session_cwd_targets` 跳过 `restoring_agent`/`pending_launch`，`apply_cwd_updates` 校验 `expected_pid` 与 `expected_session_id`；重启 Agent 时同步清空两字段。
- **状态**：**已修复**

### P1-5：`◆ Usage` 挂接到 `user_shell` 或 `reports` 消息时在历史渲染中完全丢失
- **关键点**：
  - `src/app/update/chat/usage.rs:45-51`
  - `src/ui/main_content/lx/history/snapshot.rs:370-378, 782-992`
  - `src/ui/main_content/lx/history/source.rs:218-235`
- **错误原因**：
  - `snapshot.rs:370-378` 仅在普通消息分支调用 `self.tail(...)`，`reports` 与 `shell` 分支跳过 `tail`；同时 `usage_command` 未跳过不进时间线的旧版残留汇报行，且 `HistorySource::has_history` 未计入 `usage_cards`。
- **修复方案**：
  - 从 `tail` 抽出专门渲染 `usage_cards`（及系统尾卡）的辅助逻辑，确保 `reports` 与 `shell` 分支在存在 `usage_cards` 时也能正常绘制；
  - `usage_command` 跳过旧版残留汇报行；`HistorySource::has_history` 补充 `usage_cards` 判空。
- **状态**：**已修复**

### P1-6：`◆ Usage` 改用 Markdown 多表格后，表格行与边框拦截鼠标点击，无法点击展开/折叠
- **关键点**：
  - `src/ui/main_content/lx/selection.rs:339-343, 394-404`
  - `src/ui/main_content/lx/history/usage.rs`
- **错误原因**：
  - `press_content_hit` 对所有 `in_table == true` 的行（包括表格边框与单元格）将 `raw_card` 置 `None`。重构为多表格后，`◆ Usage` 折叠区与预览行绝大部分均属于表格行，导致点击主卡片区无法折叠/展开。
- **修复方案**：
  - 在 `probe_row_cell` / `press_content_hit` 中对表格边框行（`TableLineKind::Border`）放行卡片命中；且对 `CardTarget::Usage` 允许普通单击折叠/展开（保持选区拖拽兼容：`press` 返回 `CardTarget::Usage`，仅在无拖拽移动的单击释放时切换）。
- **状态**：**已修复**

### P1-7：`load_subagent_tree` 递归 CTE 缺少深度上限与防环保护
- **关键点**：
  - `src/db/chat/usage_card.rs:614-625`（对比 `src/db/chat/mod.rs:719`、`src/db/chat/subagent.rs:941-962`）
- **错误原因**：
  - `WITH RECURSIVE ... UNION ALL` 未设 `depth < N` 限制，一旦数据库出现 2 跳及以上环路，SQLite 游标死循环将直接卡死事件主循环。
- **修复方案**：
  - 补充 `depth` 列并限制 `WHERE t.depth < 32`（与防环去重配合）。
- **状态**：**已修复**

### P1-8：`load_external_summary` 漏统计 `idle` 与 `interrupted` 状态的外部 ACP 运行实例
- **关键点**：
  - `src/db/chat/usage_card.rs:716-734`
  - `src/chat/hybrid/mod.rs:88-97`
  - `src/ui/main_content/lx/history/usage.rs:205-226`
- **错误原因**：
  - `agent_external_run.status` 实际值为 `running` / `idle` / `completed` / `failed` / `interrupted` / `cancelled`，但聚合 match 漏掉了 `idle` 与 `interrupted`，导致总运行次数包含它们而分桶列渲染为空白。
- **修复方案**：
  - 在 `ExternalProviderRow` / `ExternalUsageSummary` 中将 `"idle"` 计入活跃或独立展示、`interrupted` 归类展示（如增设 `idle` / `interrupted` 字段或明确归类并在 `By Scope` 非空兜底 `"-"`）。
- **状态**：**已修复**

### P1-9：`/rewind` 选中态高亮未区分 `RewindTargetKind`，同消息共存 `◆ Recap` 与 `◆ Usage` 时双卡同时高亮
- **关键点**：
  - `src/ui/main_content/lx/history/source.rs:113-117`
  - `src/ui/main_content/lx/history/paint.rs:480-499, 623`
  - `src/ui/main_content/lx/history_hit.rs:129-157`
- **错误原因**：
  - `HistorySource` 只传 `selected_user_message: Option<&str>` 不含目标类型，`paint.rs` 对 `Turn` / `Recap` / `Usage` 用同一个 ID 比较，造成同消息多卡或用户消息与尾卡同时高亮。
- **修复方案**：
  - 在 `HistorySource` 增加 `selected_rewind_kind: Option<RewindTargetKind>`（或直接透传 `selected_rewind: Option<(RewindTargetKind, &str)>`），严格按目标类型匹配高亮。
- **状态**：**已修复**

### P1-10：`PtySession::terminate(false)` 无宽限直接强杀、孤立僵尸进程与 `reader` 线程阻塞风险
- **关键点**：
  - `src/pty/mod.rs:168-195, 289-325`
  - `src/event/session.rs:360, 397`
- **错误原因**：
  - `terminate(false)` 发送 `SIGTERM` 后未等待直接发 `SIGKILL`；`SIGKILL` 异步回收导致单次 `try_wait()` 返回 `None` 后丢弃 `PtySession` 产生僵尸进程；`spawn_with_host` 后续失败路径也未清理 `child`；阻塞式 `reader.read` 在脱组孙进程持有 slave fd 时线程无法退出。
- **修复方案**：
  - 对同步关闭路径保留 `terminate(true)` 或轻量异步收割线程（`child.wait()` 在后台收割，避免僵尸进程且不阻塞事件循环）；`spawn_with_host` 失败路径补齐 `child.kill()` + `wait()`；对需要优雅关闭的常规关窗先发组 `SIGTERM` 并交由短暂异步等待/收割任务升级 `SIGKILL` 与 `wait()`。
- **状态**：**已修复**

### P1-11：`McpManager::retain_roots` 竞态、未组杀 `starting` 进程及路径变换旧根滞留
- **关键点**：
  - `src/mcp/manager.rs:380-392, 681-686, 750-792`
  - `src/event/cleanup.rs:183-192`
  - `src/event/mod.rs:434-439, 555-564`
- **错误原因**：
  - 脱管 `tokio::spawn` 调 `retain_roots` 可能晚于后续新工作区 `prewarm` 执行造成误杀；`finish_start` / `mark_failed` 仅调 `stop()` 未调 `kill_group()`；`sync_workspace_cwd` 或子目录工作区 `GitRefreshed` 收敛为 `repo_root` 时未触发 `retain_roots`；已删目录符号链接无法通过 `canonical_or_raw` 匹配。
- **修复方案**：
  - 在 `McpManager` 引入单调根配置代次或串行协调任务防止 `retain_roots` 与 `prewarm` 乱序互踩；`finish_start` / `mark_failed` 丢弃连接时补调 `kill_group()`；`slots`/`snapshot_cache` 键在入表前统一规范化；工作区根变化收敛时同步触发 `ReconcileMcpRoots`。
- **状态**：**已修复**

### P1-12：`process_snapshot_at`、`subagent_budgets`/`frozen` 与工作区清单缓存存在条件性内存泄漏
- **关键点**：
  - `src/event/chat/user_shell.rs:456-492`
  - `src/event/chat/process_events.rs:48-69`
  - `src/event/chat/subagent/settle.rs:54-367`
  - `src/event/inventory.rs:555-692`
- **错误原因**：
  - `UserShell` 终态提前返回跳过 `clear_process_snapshot`；子代理正常结束时 `subagent_budgets`、`frozen` 与 `pinned_subagent_models` 未在终态释放且关窗前已结束的子代理后续不再被 `stop_all_subagents_for_session` 扫描；`agents_md_inventory` / `skill_inventory` / `hooks_catalog` 未按存活工作区裁剪。
- **修复方案**：
  - 在 `user_shell::handle_process_event` 终态与 `ProcessesReaped` 补清 `process_snapshot_at`；
  - 在 `finish_subagent_with_billing` 确认无待续队列时清理 `subagent_budgets`；在 `release_panes` 释放会话时同步清理归属该会话的子代理残余状态（`subagent_budgets` / `frozen` / `pinned_subagent_models`）并裁剪工作区清单缓存。
- **状态**：**已修复**

### P1-13：`hooks::shutdown_for_exit` 遗漏已关闭会话的缓存引擎，且外层 500ms 超时截断异步池清理
- **关键点**：
  - `src/event/chat/hooks.rs:710-745`
  - `src/event/cleanup.rs:229-233`
- **错误原因**：
  - 仅收集尚在 `streams.hooks.sessions` 中的引擎，已提前关会话但缓存于 `streams.hooks.engines` 的 `AsyncHookPool` 漏关；外层 500ms 超时先于 `join_all(end_futs)` 之后才执行的 `engine.shutdown()` 截断整个 future。
- **修复方案**：
  - 为 `SessionEnd` 派发设定独立短超时（如 350ms），超时后无条件继续对 `streams.hooks.engines` 全部缓存引擎执行 `engine.shutdown().await`。
- **状态**：**已修复**

### P1-14：`is_same_or_under_normalized_path` 在 `base` 为空串时误匹配任意绝对路径
- **关键点**：
  - `src/db/external_agents.rs:50-58, 153-157`
  - `src/agent_session/discovery.rs:213-218`
- **错误原因**：
  - `candidate.strip_prefix("")` 恒返回 `Some(candidate)`，随后 `rest.starts_with('/') || rest.starts_with('\\')` 对任意 Unix 绝对路径或 Windows 根路径均成立，导致 `is_same_or_under_normalized_path("/other/repo", "") == true`；且 `list_opencode_sessions_in_scope` 与 `SessionDirScope::new` 未过滤规范化后的空路径。
- **修复方案**：
  - 在 `is_same_or_under_normalized_path` 入口处加入 `if base.is_empty() { return candidate.is_empty(); }` 守卫，并在 `SessionDirScope::new` 与 `list_opencode_sessions_in_scope` 过滤空规范化路径。
- **状态**：**已修复**

### P1-15：`discover_claude_sessions_in_scope` 遗漏 linked worktree 子目录的 `.jsonl` 会话文件
- **关键点**：
  - `src/agent_session/discovery.rs:380-400`
  - `src/agent_session/discovery/tests.rs:163-179`
- **错误原因**：
  - Claude 按完整启动目录编码为 `~/.claude/projects/<encode(cwd)>/<session-id>.jsonl`，`discover_claude_sessions_in_scope` 仅遍历 `scope.all_roots()`（主目录及各 linked worktree 根），漏扫 `<linked_worktree>/<subdir>` 编码目录；当子目录会话超出 `history.jsonl` 2 MiB 尾部窗口或依赖 `.jsonl` 内 `summary` 标题时会彻底丢失。
- **修复方案**：
  - 除精确扫描 `scope.all_roots()` 对应的项目目录外，对 `projects_dir` 中以 `format!("{encoded_wt}-")` 开头的子目录读取 `.jsonl` 内 `cwd` 字段（单趟同时提取 `cwd` 与 `title`），通过 `scope.matches(Path::new(&cwd))` 精确归属，避免 `-wt-1` 误命中 `-wt-1-extra`。
- **状态**：**已修复**

### P1-16：`ws.git == None` 冷启动排序失效，且主仓库 Level 3 仍可跨工作区抢占已打开 linked worktree 的活跃会话
- **关键点**：
  - `src/event/agent_session.rs:208-221, 291-294, 356-389`
  - `src/agent_session/matcher.rs:313-390`
- **错误原因**：
  - `maybe_schedule_sync` 仅依赖 `ws.git.is_linked` 判定子工作区，冷启动 `ws.git == None` 时退化为路径长度排序，若 linked worktree 路径短于主仓库则主仓库先执行并抢占会话；
  - 即使 linked worktree 先执行，当其因多窗格并发歧义、冷启动建基线、`restoring_agent`/`pending_launch` 或 `Idle` 未产出 `updates` 时，活跃会话未进 `claimed_by_kind`，主仓库后续仍会拉入该 worktree 会话并通过 Level 3 误抢。
- **修复方案**：
  - 在 `spawn_blocking` 内基于 `git::list_worktrees` + `git::checkout`（按唯一目录去重缓存）精确识别 `is_linked` 并排序；
  - 主仓库自动同步扩展 linked worktree 作用域时，排除当前已作为独立子工作区打开且持有同 `kind` 存活/过渡态 Agent 的 linked worktree 目录（手动 `Bind session` 仍展示全部 linked worktree），彻底消除跨区 Level 3 抢占。
- **状态**：**已修复**

### P1-17：会话切换、解绑、退出与快重启未清理 `terminal_session_cwd` 与自动 worktree 绑定，导致残留旧绑定或跳过新信号
- **关键点**：
  - `src/app/update/bind_session.rs:65-81, 290-371`
  - `src/app/update/pane/runtime.rs:39-68, 162-230, 295-381`
  - `src/event/session.rs:315-333`
  - `src/event/agent_worktree.rs:187-194`
- **错误原因**：
  - `sync_pane_agent_session`（切到不同 `session_id`）、`commit_selected_agent_session`（手动换绑重启）、`unbind_agent_session`、`feed_pane`（`OSC 777;lx-session` 切会话或 `/new`）、`update_pane_agent`（退出/跨类重开）、`activate_agent_item` 与 `apply_polled_pane_agent`（300ms 快重启）未清空 `pane.terminal_session_cwd`，且切换/解绑会话时未清除非手动（`manual == false`）的旧自动 worktree 绑定。
  - 结果：解绑或切回主仓库会话后滞留的 `terminal_session_cwd` 会在下次 git 刷新把旧 `wt_A` 重新绑回；而换绑同 worktree 新会话时，`apply_cwd_updates` 又因 `pane.terminal_session_cwd == Some(&update.cwd)` 跳过 `apply_agent_cwd_signal`。
- **修复方案**：
  - 在上述所有会话变更/解绑/退出/快重启/原地重开路径统一清空 `pane.terminal_session_cwd = None`；在切换到不同 `session_id` 或解绑会话时同步清除非手动（`!manual`）的 `terminal_agent_worktree`（保留手动绑定）。
- **状态**：**已修复**

### P1-18：`GitRefreshMonitor::pump_requests_with` 在 `repo_root` 处于 `inflight` 时静默丢弃外部 `request_git_refresh`
- **关键点**：
  - `src/event/git.rs:308-315`
  - `src/app/update/agent_worktree.rs:119-124`
- **错误原因**：
  - 当 5s 周期刷新在新建 worktree 前发起且仍在途时，`apply_agent_cwd_signal` 触发的 `request_git_refresh` 命中 `if !self.inflight.insert(query_key.clone()) { continue; }` 被直接丢弃；随后 `terminal_session_cwd` 已不变，无法再次触发补刷，绑定被迫推迟到下一周期。
- **修复方案**：
  - 在 `pump_requests_with` 中区分本批重复键与既有在途键：对已处于 `inflight`（非本批刚派发）的请求，登记进 `pending_urgent`（保留最早到期时间），待在途任务 `finish_refresh` 后立即补发一次最新刷新。
- **状态**：**已修复**

### P1-19：`sync_agent_worktrees_on_git_refresh` 清理磁盘已删除的 worktree 后，规则 A/B 同帧将其重新绑定
- **关键点**：
  - `src/app/update/agent_worktree.rs:52-73, 216-243, 254-274, 284-334`
  - `src/git/mod.rs:148-172`
- **错误原因**：
  - `git worktree list --porcelain` 在目录被 `rm -rf` 但尚未 `git worktree prune` 时仍保留该记录；步骤 1 通过 `alive_on_disk = !repo_dir_exists || binding.path.is_dir()` 清掉失效绑定后，步骤 2/3（及 `apply_agent_cwd_signal`）未校验 `entry.path.is_dir()`，会立刻按残留 cwd 在同帧把刚删掉的 worktree 重新绑回。
- **修复方案**：
  - 当 `repo_root.is_dir()` 为真时，规则 A/B 与 `apply_agent_cwd_signal` 过滤掉 `!entry.path.is_dir()` 的失效 worktree 条目（保留 `repo_root` 不存在时的纯路径单元测试兼容）。
- **状态**：**已修复**

---

## P2 — 中等逻辑一致性、索引漂移与边界缺陷

### P2-1：`AgentWorktreeMonitor` 1s 去抖跃迁丢事件；后台工作区冻结 `Working` 状态触发空转与误判
- **关键点**：`src/event/agent_worktree.rs:39-131`、`src/event/session.rs:202-211`、`src/app/update/agent_worktree.rs:242-270`
- **错误原因**：`Working -> Idle` 跃迁被 1s 去抖拦截时直接清空 `was_working` 且不安排到期重试，导致本应触发的 git 刷新丢失；同时 `poll_active_agents` 只探测当前激活工作区，切走后残留 `Working` 状态引发每 5s 空转刷新并干扰规则 B 计数。
- **修复方案**：为仓库维护 `pending_transition_at` 并在 `next_deadline` 纳入唤醒；将后台工作区仍标为 `Working` 的 PTY 窗格也纳入轮询刷新。
- **状态**：**已修复**

### P2-2：`restart_terminal_agent` 漏清 `terminal_agent_cwd` / `agent_last_working_at` 与 `tracker.clear_pane`
- **关键点**：`src/app/update/pane/runtime.rs:316-328`、`src/event/session.rs:358-362`、`src/app/update/bind_session.rs:288-295`
- **错误原因**：重启 Agent 或手动切换绑定不同会话时保留了旧 `terminal_agent_cwd`、`terminal_session_cwd` 与 `last_osc_titles`，新进程尚未探测前若发生 git 刷新会错绑回旧 worktree。
- **修复方案**：在 `restart_terminal_agent` 与切不同会话绑定时清空 `terminal_agent_cwd` / `terminal_session_cwd` / `agent_last_working_at`，`apply_pty_effects_with_host` 重启时调用 `tracker.clear_pane(pane)`。
- **状态**：**已修复**

### P2-3：`sync_agent_worktrees_on_git_refresh` 跨工作区共用 `changed` 标志导致误标 `layout_dirty`
- **关键点**：`src/app/update/agent_worktree.rs:135, 151-230`
- **错误原因**：`changed` 声明在工作区循环外层，一个工作区变动会导致同仓库其余未变更工作区全部标脏写库。
- **修复方案**：改为每工作区独立的局部 `ws_changed` 控制 `mark_workspace_layout_dirty`。
- **状态**：**已修复**

### P2-4：工作区增删/重排路径漏移 `pending_prompt_titles` / `pending_todo_prompt_open`；`clear_pane_interaction_state` 漏清悬停与分屏拖拽
- **关键点**：`src/app/update/worktree.rs:254-270, 368-383`、`src/app/update/workspace_list.rs:212-225`、`src/app/update/workspace_history/mod.rs:299-316`、`src/app/update/workspace.rs:526-590`
- **错误原因**：`ensure_main_workspace`、`open_worktree_checkout`、`drag_workspace_to`、`sync_active_order_to_history` 改变 `workspaces` 下标时未同步重映射 `pending_prompt_titles` 与 `pending_todo_prompt_open`；`clear_pane_interaction_state` 漏清引用该 `PaneId` 的 `resizing_pane` / `pane_hover` / `selection` / `selection_click`。
- **修复方案**：抽出统一重映射 helper 覆盖全部工作区增删重排路径；在 `clear_pane_interaction_state` 补清命中 `pane` 的交互字段。
- **状态**：**已修复**

### P2-5：事件循环 I/O 错误早退跳过 `shutdown_for_exit` 与冗余 `apply_pty_effects` 调用
- **关键点**：`src/event/mod.rs:544-548, 640, 731, 799`、`src/event/standalone.rs:161, 353, 402`
- **错误原因**：`run_loop` 内几何查询、绘制或事件读取出错时直接 `?` 返回，绕过末尾的 `cleanup::shutdown_for_exit`；且 `event/mod.rs:548` 紧跟 `:544` 重复调用 `apply_pty_effects`。
- **修复方案**：记录错误并 `break` 出循环统一执行 `shutdown_for_exit`；删除重复调用。
- **状态**：**已修复**

### P2-6：`usage_block_signature` 与 `list_signature` 指纹字段不全，存在缓存不失效风险
- **关键点**：`src/ui/main_content/lx/history/cache/block_signature.rs:101-113`、`src/ui/main_content/lx/history/cache/signature.rs:196-208`
- **错误原因**：仅哈希基础字段，若同毫秒刷新或仅上下文占用、工具失败数、花费、明细表内容变更，渲染缓存不会失效。
- **修复方案**：抽出共用 `hash_usage_card` 完整哈希 `SessionUsageSnapshot` 全部展示维度。
- **状态**：**已修复**

### P2-7：`usage_log` / `agent_tool_call` 聚合存在 `IN (...)` 未分片、`fresh_input_tokens` 跨行抵消偏差及遗漏 BTW 工具统计
- **关键点**：`src/db/chat/usage_card.rs:427-443, 472-475, 513-535`
- **错误原因**：`IN` 占位符未按批次分片；先聚合求和再减导致异常行负数抵消正常请求 `fresh_input_tokens`；`tool_sessions` 未包含使用只读工具的 BTW 子会话。
- **修复方案**：对会话列表按 500 条分批查询；SQL 内逐行计算 `SUM(MAX(0, input_tokens - cache_read_tokens - cache_write_tokens))`；将 `btw_ids` 纳入 `tool_sessions`。
- **状态**：**已修复**

### P2-8：窄窗格（`body_width < 21`）下 `◆ Usage` 5 列表格强制最小宽导致边框撕裂
- **关键点**：`src/ui/main_content/lx/history/usage.rs:173`、`src/ui/markdown_render/table.rs:156-171`
- **错误原因**：5 列表格最小宽度 21 列大于最窄窗格可用宽度，强行折行破坏表框与元数据。
- **修复方案**：当 `inner_width < 21` 时 `build_tables_markdown` 自动切换为无边框紧凑 Markdown 列表格式。
- **状态**：**已修复**

### P2-9：`apply_agent_cwd_signal` 缺少窗格存在性与 Agent 种类守卫，且对 `repo_root` 与普通子目录误触发 `request_git_refresh`
- **关键点**：`src/app/update/agent_worktree.rs:98-146`
- **错误原因**：`pane_anywhere` 缺失或 `pane.agent` 已退出/已切换种类时仍可能触发 `request_git_refresh` 或错误返回 `true` 并标脏布局；未命中缓存时仅比对 `!same_checkout_path(cwd, &checkout_path)`，导致 linked 工作区回跳主根 `repo_root` 或进入 `/repo/src` 等普通子目录也无条件拉起 `git worktree list`。
- **修复方案**：入口先校验 `pane_anywhere` 存在且 `pane.agent` 种类与 `kind` 一致；补刷条件排除 `repo_root`，对磁盘上真实存在且位于 `checkout_path` 内的子目录仅在检测到独立 `.git` 边界时触发刷新。
- **状态**：**已修复**

### P2-10：后台同步重复拉起 `git` 子进程、`resolve_main_linked_worktrees` 未排除 bare/prunable 条目、`limit == 0` 越界与路径规范化边界
- **关键点**：`src/event/agent_session.rs:356-389`、`src/agent_session/discovery.rs:175-200`、`src/db/external_agents.rs:33-47, 185-204`
- **错误原因**：同仓库多 Agent 种类在单轮 1.5s 同步内重复执行 `git worktree list`；`resolve_main_linked_worktrees` 未跳过 `bare` 主仓库与磁盘已删（prunable）worktree；`list_opencode_sessions_in_scope` 在 `limit == 0` 时先 push 后 break 多返回 1 条；`normalize_fs_path` 对已删子路径未对最长存活祖先 canonicalize 且 Windows 盘符根会剥掉尾随 `\`。
- **修复方案**：单轮后台同步按唯一 `cwd` 缓存 git worktree 解析结果；`resolve_main_linked_worktrees` 排除 bare 主项并校验 `entry.path.is_dir()`；`list_opencode_sessions_in_scope` 前置 `limit == 0` 早退；增强 `normalize_fs_path` 支持最长存活祖先规范化与 Windows 盘符根保留。
- **状态**：**已修复**

### P2-11：`maybe_schedule_sync` 用 `pane.cwd` 覆盖工作区根导致分组错位，且 `restoring_agent`/`pending_launch` 误清 `last_seen_ts` 基线
- **关键点**：`src/event/agent_session.rs:247-249, 284-295, 328-331`
- **错误原因**：优先使用 `pane.cwd` 而非 `workspace_cwd_for_pane` 导致窗格 `cd` 进子目录或跨目录时拆桶/混桶，并使 `Lx` 传入漂移目录；重启宽限期内 `continue` 使该分组临时缺席 `grouped`，导致 `last_seen_ts.retain` 误删基线。
- **修复方案**：分组优先取 `workspace_cwd_for_pane(pane_id)`（缺失时回退 `pane.cwd`），`Lx` 传入 `repo_key`；单独收集含 `restoring_agent`/`pending_launch` 的存活键集保留 `last_seen_ts`。
- **状态**：**已修复**

### P2-12：`discover_sessions` 遗漏 `AgentKind::Antigravity` 的跨 linked worktree 发现
- **关键点**：`src/agent_session/discovery.rs:86-95, 427-452, 771-803`、`src/db/external_agents.rs:244-301`
- **错误原因**：`OpenCode`/`Codex`/`Claude` 已支持主仓库纳入 linked worktree 会话，`Antigravity` 仍走单目录精确匹配。
- **修复方案**：新增 `list_agy_sessions_in_scope` 与 `discover_agy_sessions_in_scope` 并在 `discover_sessions` 接入 `resolve_main_linked_worktrees`，保持全部外部 CLI Agent 一致。
- **状态**：**已修复**

---

## P3 — 低危细节、规范卫生与文档同步

### P3-1：`BindWorktreeDialog` 滚动与外部路径显示细节
- **关键点**：`src/app/overlay/bind_worktree.rs:142-146`、`src/app/update/agent_worktree.rs:354-413`
- **错误原因**：顶部继续上滚将 `viewport` 设为 `Some(0)` 触发无意义重绘；异步刷新后未夹取 `viewport` 与同步 `current_path`；仓库外 worktree 仅显示末段目录名易重名。
- **修复方案**：修复 `scroll_viewport` 顶部空滚、刷新同步 `viewport`/`current_path`，仓库外路径使用 `~/` 缩写展示。
- **状态**：**已修复**

### P3-2：`open_bound_agent_worktree` 在 `ws.git` 尚为 `None` 时静默无响应
- **关键点**：`src/app/update/agent_worktree.rs:459-461`
- **错误原因**：冷恢复刚启动未完成首次 git 刷新时右键点 `Open worktree` 因 `ws.git` 为 `None` 直接返回 `false`。
- **修复方案**：`ws.git` 为 `None` 时先检查已打开工作区或继续走 `TrustTrigger::OpenWorktree { root: None, ... }`（或兜底提示/刷新）。
- **状态**：**已修复**

### P3-3：`◆ Usage` 卡片 `Context` 百分比取整与零值规则与底部状态栏不一致
- **关键点**：`src/ui/main_content/lx/history/usage.rs:77-91` vs `src/ui/main_content/lx/status.rs:425-435`
- **错误原因**：卡片使用截断除法且接受 `0`，状态栏使用四舍五入且忽略 `0`。
- **修复方案**：统一使用四舍五入 `(used * 100 + limit / 2) / limit` 与 `used > 0` 判定。
- **状态**：**已修复**

### P3-4：`/usage` 英文文案集中化、草稿保留、加载守卫与表格转义细节
- **关键点**：`src/ui/main_content/lx/history/usage.rs`、`src/ui/text/chat.rs`、`src/app/update/chat/usage.rs:42-51, 162-164`、`src/event/chat/usage.rs:40-53`、`src/ui/markdown_render/table.rs:222-227`
- **错误原因**：`history/usage.rs` 内部分表头/状态标签未收敛至 `src/ui/text/chat.rs`；`usage_command` 在已有斜杠剥离后二次整框 `clear()`、未校验 `loading_session` 且无用 `follow_bottom = true`；DB 写失败提示 `LX_USAGE_EMPTY` 失真；`table::parse_row` 直接 `.split('|')` 未处理 `\|`。
- **修复方案**：将卡片文案迁入 `src/ui/text/chat.rs`（注意控制 `ui/text.rs <= 1000` 行）；移除冗余 `clear()` / 空操作并补充 `block_if_session_loading` 校验与真实错误 toast；`parse_row` 支持 `\|` 转义（或按需转义单元格）。
- **状态**：**已修复**

### P3-5：规范细节：`#[allow]` 注释、`app/` 依赖边界与极矮侧栏边界
- **关键点**：`src/event/cleanup.rs:196`、`src/app/update/agent_worktree.rs:9`、`src/ui/left_panel/agents.rs:117-140`
- **错误原因**：`cleanup.rs:196` 的 `#[allow(clippy::too_many_arguments)]` 缺原因注释；`agent_worktree.rs` 直接调用 `crate::git::canonical_or_raw`（可改为纯路径 helper 减少跨层依赖）；`list_height == 2` 时含 3 行条目滚动空屏（需评估保持或跳过）。
- **修复方案**：补充 `#[allow]` 原因说明；在 `agent_worktree.rs` 内使用本地路径规范化 helper 脱离 `crate::git` 导入；评估极矮高度保护。
- **状态**：**已修复**

### P3-6：`design.md` / `task.md` 文档同步与回归测试补全
- **关键点**：
  - `docs/feature/agent-worktree-binding-cleanup-and-lx-usage/design.md`
  - `docs/feature/agent-worktree-binding-cleanup-and-lx-usage/task.md`
  - `src/event/tests/cleanup.rs`、`src/ui/main_content/lx/history/tests/usage.rs`、`src/app/update/agent_worktree/tests.rs`
- **错误原因**：
  - 后期交互调整（`  └─ wt: <worktree>`、右键 `Copy worktree path`、`Bind worktree · <agent>` 标题与 `(bound)`、`◆ Usage` 单 `├─` + 单 `└─` 多表格压暗 Markdown 布局、`MAX_FINISHED_BTW_SESSIONS = 64`、模块拆分文件清单）已同步到代码与 `tui-design-requirements.md`，但本特性目录下的 `design.md` 与 `task.md` 仍停留在初版描述。
  - 缺少多窗格共享会话关闭、死句柄结算、`AgentWorktreeCwdsSynced` 首条接收、`bind_worktree_scroll_drag` 释放、`◆ Usage` 表格点击命中、以及 `idle`/`interrupted` External 运行等回归测试。
- **修复方案**：
  - 同步更新 `design.md` 与 `task.md`（追加 Phase 5 Review 修复清单）；
  - 随各项 `P0`–`P3` 修复补齐对应单元测试与集成验证。
- **状态**：**已修复**

### P3-7：`title_matches` 对数据库标题过度剥离省略号及 CJK 短截断标题匹配精度
- **关键点**：`src/agent_session/matcher.rs:123-149, 246-258`
- **错误原因**：`discovery.rs` 不会给库内标题追加省略号，对 `s_norm` 剥离 `...` 会导致原始标题以 `...` 结尾时误匹配其他前缀相同的会话；仅以字符数 `>= 12` 判定截断前缀，对按显示宽度截断的短 CJK 标题（如 8–11 个汉字 + `…`）可能漏匹配。
- **修复方案**：仅对 `osc_norm` 剥离截断省略号；检测到截断省略号时同时按字符数或显示列宽 `>= 12` 放行前缀匹配，并在候选排序中优先匹配完整标题与去省略号精确相等的候选。
- **状态**：**已修复**

### P3-8：补充第二轮边界回归测试并同步更新 `design.md` / `task.md`
- **关键点**：
  - `docs/feature/agent-worktree-binding-cleanup-and-lx-usage/{design.md,task.md,review.md}`
  - `src/agent_session/discovery/tests.rs`、`src/agent_session/tests.rs`、`src/event/agent_session/tests.rs`、`src/event/git/tests.rs`、`src/app/update/agent_worktree/tests.rs`
- **错误原因**：第二轮新增能力与上述 `P1-14`–`P3-7` 边界尚未同步至特性设计/任务文档，且缺少对应边界单测覆盖。
- **修复方案**：随各项修复补齐全部边界单元测试，并同步更新 `design.md`、`task.md`（追加 Phase 6）与 `review.md` 状态。
- **状态**：**已修复**
