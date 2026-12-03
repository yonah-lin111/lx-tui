# Agents Git Worktree 绑定、资源释放修复与 `/usage` 命令 — 执行任务清单 (`task.md`)

- **特性目录**：`docs/feature/agent-worktree-binding-cleanup-and-lx-usage/`
- **设计文档**：[`design.md`](design.md)
- **状态**：**Phase 1–6 已全部完成并合入 `dev`**（`.worktrees/agent-worktree-binding-cleanup-and-lx-usage` 与 `.worktrees/fix-agent-worktree-auto-bind`、对应分支及隔离库均已清理）
- **硬性红线**：
  - 生产代码单文件行数严格 `<= 1000`（重点守住 `migration.rs`、`rewind.rs`、`event/mod.rs`、`snapshot.rs`、`event/chat/mod.rs`、`db/mod.rs`）；
  - 测试文件严格按被测模块下沉，单文件建议 `<= 1000`、上限 `<= 1500`；
  - 生产代码严禁 `unwrap()` / `expect()`；禁止 `println!` / `eprintln!`；
  - TUI 所有用户可见文案一律英文且集中定义在 `src/ui/text/`；样式统一从 `src/ui/style.rs` 取用；
  - 未获明确授权禁止执行修改 Git 状态的命令。

---

## 阶段 0：方案设计与审核（当前阶段）

- [x] 通过 `codegraph` 与 `codebase-memory-mcp` 核查三个需求涉及的全部源码、依赖与文件行数基线
- [x] 完成 `grill-me` 8 轮逐项边界盘问并锁定全部决策（D1–D8）
- [x] 编写详细 [`design.md`](design.md) 与 [`task.md`](task.md)
- [x] **等待用户审核并确认本设计与任务清单**

---

## Phase 1：关闭 Agent 资源释放与全应用退出彻底清理

### 1.1 PTY 进程组强杀与读线程防滞留
- [x] 修改 `src/pty/mod.rs`：
  - `PtySession` 记录 `child_pid: Option<u32>`、`child_start_time: Option<u64>`、`closed: Arc<AtomicBool>`、`killed: bool`；
  - spawn 成功时采集 `platform::process_start_time(pid)`；读线程每次循环检查 `closed` 提前退出；
  - 实现 `PtySession::terminate(&mut self, force_immediate: bool)`：校验 `(pid, start_time)` 或 `process_group_has_members(pid)` 后调 `platform::terminate_process_group`，并 `child.kill()` + `child.try_wait()` 收割；
  - `Drop for PtySession` 幂等调用 `self.terminate(true)`；新增辅助 `send_group_sigterm(&self)` / `try_reap(&mut self) -> bool` 供批量优雅退出使用。
- [x] 在 `src/pty/tests.rs` 补充测试：spawn 带后台孙进程（如 `sleep`）的 shell，验证 `terminate` 后整个进程组均被终止且无僵尸进程。

### 1.2 孤立项目级 MCP 子进程按打开工作区引用回收
- [x] 修改 `src/mcp/manager.rs`：
  - 新增 `McpManager::retain_roots(&self, active_roots: &[PathBuf])`：按 canonical `project_root` 保留仍有打开工作区引用的连接，停止并整组强杀孤立根的 MCP server，同步清理 `snapshot_cache`。
- [x] 在 `src/mcp/` 测试中补充 `retain_roots` 单测（共享同仓库根不误杀、最后一个工作区关闭后清理槽位与快照缓存）。

### 1.3 统一窗格关闭效应与 Subagent / 缓存 / Map 回收
- [x] 修改 `src/app/effects.rs`：新增 `ReleasedPane`、`Effect::ReleasePanes(Vec<ReleasedPane>)`、`Effect::ReconcileMcpRoots { active_roots: Vec<PathBuf> }`。
- [x] 修改 `src/app/update/workspace.rs`：
  - 新增 `collect_released_panes` 辅助函数；
  - `close_pane`、`close_tab`、`close_workspace` 在删除窗格前收集 `ReleasedPane` 并统一推 `Effect::ReleasePanes`；
  - `close_pane` 补清 `lx_input_drag`、`ask_input_drag`、`task_list_click`；
  - `close_workspace` 同步重算 `pending_prompt_titles` 索引，并推 `Effect::ReconcileMcpRoots`（汇总剩余打开工作区的去重项目根）。
- [x] 修改 `src/event/chat/subagent/launch.rs`：新增 `stop_all_subagents_for_session`（不依赖 `pane_anywhere`，递归按 `parent_session_id` 停杀整棵运行中子代理树并清理运行时）。
- [x] 修改 `src/event/agent_session.rs`：新增 `AgentSessionTracker::retain_panes(&mut self, live_panes: &HashSet<PaneId>, live_cwds: &HashSet<PathBuf>)`。
- [x] 修改 `src/event/chat/mod.rs` 与 `src/event/chat/btw.rs`：
  - `guard_begin_turns` 在提交 `Effect::BeginChatTurn` 前校验 `state.pane_anywhere(pane).is_some()`；
  - 进程退出/运行时回收时清理 `streams.process_snapshot_at` 与 `streams.subagent_budgets`；
  - BTW 线程全部 recipient 终结时清理 `streams.btw.sessions` 防止无界增长（不中断关窗后的在途 BTW）。
- [x] 修改 `src/event/session.rs`：`reconcile_sessions_with_host` 清理已关闭 PTY 时同步返回是否移除以便调用 `tracker.retain_panes` 与 `cache.retain_panes`。

### 1.4 统一清理编排与应用完全退出全链路收尾
- [x] 新建 `src/event/cleanup.rs`（≤ 400 行）：
  - `handle_release_panes(...)`：对每条 `ReleasedPane` 执行——无其他存活窗格共享同一会话时取消主轮流/AI Web、递归停杀 Subagent 树、取消 UserShell、取消 External ACP；立即执行 `tracker.retain_panes` 与 `cache.retain_panes`；
  - `handle_reconcile_mcp_roots(active_roots)`：后台 `tokio::spawn` 调 `global_manager().retain_roots(&active_roots)`；
  - `shutdown_for_exit(...)`：主 TUI 与独立 lx 共享的 8 步全量退出收尾（取消全部活跃流含主轮/Subagent/BTW/AI Web → 关闭全部 Hybrid ACP → 批量优雅 SIGTERM + 200ms 后整组 SIGKILL 全部 PTY → 并发有界 3s 停杀全部 `ProcessManager` 并落库终态 → 有界 500ms 触发剩余 `SessionEnd` hooks → 3s 关闭全部 MCP → 关 Settings Web 服务与 OpenClaw Bridge → `persistence.shutdown`）。
- [x] 修改 `src/event/mod.rs` 与 `src/event/standalone.rs`：
  - 接入 `cleanup::apply_cleanup_effects` / `cleanup::apply_standalone_cleanup_effects` 与 `cleanup::shutdown_for_exit`（同步精简原退出代码，保持两文件均 < 950 行）。
- [x] 补充测试（`src/event/tests/cleanup.rs`）：
  - 关闭含运行中 Subagent 的窗格/标签/工作区后，确认子代理树与后台进程被取消；
  - 关闭后台标签页窗格后，`RenderCache` 与 `AgentSessionTracker` 立即移除该 `PaneId`；
  - 关闭已关闭窗格的迟到 `Effect::BeginChatTurn` 被拦截；
  - `close_workspace` 后 `pending_prompt_titles` 索引不漂移、`ReconcileMcpRoots` 携带正确去重项目根。
- [x] 阶段验证：`cargo test pty mcp event::tests::cleanup event::tests::agent_menu`。

---

## Phase 2：移除底部缓存命中 + 可 `/rewind` 的 `/usage` 命令

### 2.1 数据库 Schema 统一升级至 v47（兼容 Phase 2 & Phase 3）
- [x] 新建 `src/db/migration/schema/v47_worktree_and_usage.rs`：定义 `SCHEMA_V47_MESSAGE_USAGE`（`agent_message_usage` 表及索引）。
- [x] 修改 `src/db/mod.rs`：`SCHEMA_VERSION` 由 `46` 升至 `47`。
- [x] 修改 `src/db/migration.rs`：新增幂等迁移 `migrate_v47_worktree_and_usage`（建 `agent_message_usage` 表 + 为 `workspace_agent` 幂等追加 `worktree_path`、`worktree_branch`、`worktree_manual` 三列 + 外键校验 + `user_version = 47`），确保 `migration.rs <= 1000` 行。
- [x] 在 `src/db/migration/tests/v47_worktree_and_usage.rs` 补充 v46 → v47 升级、幂等重开与级联删除测试。

### 2.2 移除输入框下方状态行缓存命中显示
- [x] 修改 `src/app/state/lx/chat.rs`、`src/app/state/lx/chat/usage.rs`、`src/app/update/chat/openclaw.rs`：移除 `ChatStatus.cache_hit_percent` 及相关刷新赋值。
- [x] 修改 `src/ui/main_content/lx/status.rs`、`src/ui/main_content/lx/status/openclaw.rs` 与 `src/ui/text.rs`：移除 `StatusLayout.cache`、`cache_text()`、`LX_CHAT_CACHE_SUFFIX` 及布局降级链中的 cache 槽位。
- [x] 同步更新 `src/ui/main_content/lx/status/tests.rs`、`src/ui/main_content/lx/tests/bottom_bar.rs`、`src/ui/main_content/lx/tests/chat_bar_and_history.rs`、`src/app/state/lx/chat/tests.rs`。

### 2.3 会话全量用量聚合与 `agent_message_usage` DB 层
- [x] 新建 `src/db/chat/usage_card.rs`（≤ 550 行）：
  - 定义 `UsageBreakdownRow`、`ToolUsageRow`、`SubagentUsageSummary`、`BtwUsageSummary`、`ExternalProviderRow`、`ExternalUsageSummary`、`SessionUsageSnapshot`、`MessageUsageCard`；
  - 实现 `Database::aggregate_session_usage(workspace, session_id, context_tokens, context_limit)`：
    - 查 `agent_message`（turns / messages）；
    - 递归查 `agent_subagent` 子树（各状态计数 + `child_session_id` 列表）；
    - 查 `agent_btw_thread` / `agent_btw_batch` / `agent_btw_recipient`（线程/批次/收件人计数 + `child_session_id` 列表）；
    - 查 `agent_external_run`（总数、按 provider 与状态分组、累计耗时）；
    - 批量聚合 `usage_log`（Main + Subagents + BTW，按 `session_id, purpose, model` 分组并归纳 `total / main / subagents / btw / by_model / by_scope`）；
    - 批量聚合 `agent_tool_call`（Main + Subagents，汇总总数、失败数、Top 8 工具）；
  - 实现 `commit_usage_card`（UPSERT `agent_message_usage`）、`load_usage_cards`、`delete_usage_card`（校验 `expected_revision` + 递增 revision + 写 `agent_rewind_operation(action = 'delete_usage')`）。
- [x] 修改 `src/db/service/chat.rs`、`src/db/service.rs` 与 `src/db/chat/mod.rs`：暴露 `Persistence` 读写封装与公共类型导出。
- [x] 新建 `src/db/chat/usage_card/tests.rs`：覆盖 Main + 嵌套 Subagents + BTW + External + 无定价/部分定价 + 同消息 UPSERT + `delete_usage_card` 乐观锁与级联删除。

### 2.4 `/usage` 状态、命令分派与 `/rewind` 集成
- [x] 新建 `src/app/state/lx/usage.rs`：定义 `MessageUsageCardView`、`LxUsageCards`。
- [x] 修改 `src/app/state/lx/chat.rs` / `src/app/state/lx.rs`：挂入 `usage_cards: LxUsageCards`，并在会话切换/复位路径中重置。
- [x] 修改 `src/app/state/lx/slash.rs` 与 `src/ui/text.rs`：新增 `SlashCommand::Usage`（仅 `ALL`，别名 `cost`/`stats`，英文描述 `LX_USAGE_COMMAND_DESC`）及卡片/toast 英文文案常量。
- [x] 修改 `src/app/state/lx/rewind.rs`：新增 `RewindAction::DeleteUsage`、`RewindTargetKind::Usage`、`RewindPanel::for_usage()`。
- [x] 修改 `src/app/effects.rs`：新增 `UsageSnapshotRequest`、`UsageDeleteRequest`、`Effect::RequestUsageSnapshot`、`Effect::DeleteUsageCard`。
- [x] 新建 `src/app/update/chat/usage.rs`（并拆出 `src/app/update/chat/rewind_system.rs` 控制 `rewind.rs <= 1000` 行）：实现 `usage_command`、`apply_usage_card`、`set_message_usage_cards`、`toggle_usage_card`、`select_usage`、`apply_usage_enter`。
- [x] 修改 `src/app/update/chat/slash.rs`：分派 `SlashCommand::Usage => super::usage::usage_command(state, pane)`。
- [x] 修改 `src/app/update/chat/rewind.rs`：
  - `select_latest()` 纳入最新 `usage_cards`（按 `end_sequence` 排序，同 `sequence` 按 `created_at_ms` 优先最新）；
  - `open_panel` 构造 `RewindPanel::for_usage()`；`apply_enter` 分派 `DeleteUsage`。
- [x] 新建 `src/event/chat/usage.rs` 并接入 `src/event/mod.rs` / `src/event/standalone.rs` / `src/event/chat/rewind.rs` / `src/db/service/chat_load.rs`：
  - 处理 `Effect::RequestUsageSnapshot` 与 `Effect::DeleteUsageCard`；
  - 会话加载与普通 `/rewind` 重载时同步恢复 `usage_cards`。

### 2.5 `◆ Usage` 系统事件卡渲染与点击交互
- [x] 新建 `src/ui/main_content/lx/history/usage.rs`（≤ 300 行）：
  - 实现 `build(card: &MessageUsageCardView, width: u16, expanded: bool) -> SystemCard`（`USAGE_PREVIEW_ROWS = 5`）；
  - 严格保留单个 `├─` 与单个 `└─`，统一走 `super::tool::muted_markdown_lines`（思考块同款压暗 Markdown）；
  - `├─` 非表格展示常用指标（`Session` / `Context & Cache & Cost` / `Tokens`）；
  - `└─` 拆分为 `### Agents` / `### By Model` / `### By Scope` / `### Top Tools` 多张独立 Markdown 表格。
- [x] 修改 `src/ui/main_content/lx/history/snapshot.rs`、`cards.rs`、`cache/block_signature.rs`、`cache/signature.rs`、`source.rs`、`paint.rs`、`anchor.rs`、`slash.rs` 与鼠标点击路径：
  - 挂载 `BlockSource::Usage { message_index }` / `CardKind::Usage` / `CardTarget::Usage { message_id }`；
  - 点击折叠区切换 `lx.chat.toggle_section(&message_id, "usage", CardSection::Body)`。
- [x] 补充测试（`src/ui/main_content/lx/history/tests/usage.rs` + `src/app/update/chat/tests/usage.rs`）：
  - 常显区与展开区排版、无 Subagent/BTW/External 时隐藏 Agents 行、三者同时存在时完整渲染；
  - AI Web / Automation 裁剪 `/usage`；空会话弹窗格内 toast；
  - `/rewind` 命中 `◆ Usage` 弹出 `Delete usage` / `Cancel` 并成功删除，同消息同时有 Recap 与 Usage 时按 `created_at_ms` 撤回最新一张。
- [x] 阶段验证：`cargo test usage rewind status bottom_bar`。

---

## Phase 3：左侧栏 Agents Git Worktree 绑定、自动记录与 2/3 行混排渲染

### 3.1 状态与持久化接入
- [x] 修改 `src/app/state/pane.rs`：新增 `AgentWorktreeBinding { path, branch, manual }` 及 `display_name()`；`Pane` 新增 `terminal_agent_worktree: Option<(AgentKind, AgentWorktreeBinding)>`、`terminal_agent_cwd: Option<PathBuf>` 及 getter/setter。
- [x] 修改 `src/db/workspace_layout.rs`、`src/app/state/workspace_layout.rs`、`src/db/service/layout.rs`：
  - `PersistedAgent` 读写 `worktree_path` / `worktree_branch` / `worktree_manual`；
  - 启动/打开工作区恢复时校验目录存在性，不存在则丢弃，保留原启动目录不强切。
- [x] 在 `src/db/workspace_layout/tests.rs` 与 `src/db/service/layout/tests.rs` 补充 worktree 字段往返持久化与目录缺失忽略测试。

### 3.2 多信号自动探测与保守归属引擎
- [x] 新建 `src/app/update/agent_worktree.rs`（≤ 450 行）：
  - `match_linked_worktree(candidate, repo_root, entries)`（canonical 路径前缀匹配，排除主 checkout 与 bare）；
  - `sync_agent_worktrees_on_git_refresh(state, repo_root, prev_entries, next_entries)`：失效自动清理、分支名热更新、规则 A 强信号目录命中、规则 B 新增 worktree 唯一 `Working`（含 10s 刚切回 `Idle`）归属、歧义不乱绑；
  - `apply_agent_cwd_signal(state, pane, kind, cwd)`：实时 cwd 变更触发强信号绑定。
- [x] 修改 `src/app/update/worktree.rs`：`apply_git_refresh` 在覆写 `state.repo_worktrees` 前留存 `prev_entries`，更新后调用 `agent_worktree::sync_agent_worktrees_on_git_refresh`。
- [x] 新建 `src/event/agent_worktree.rs`（≤ 300 行）：
  - 从各 CLI 已有会话源补采 cwd（`lx` DB `agent_session.cwd`、`opencode.db` `session_v2.directory`、`claude` `~/.claude/sessions/<pid>.json`、`codex` rollout `cwd`），在后台线程池执行并回投主循环；
  - 管理低频 5s（`Working` 态）及 `Working → Idle` 跃迁（1s 去抖）自动 `request_git_refresh` 调度。
- [x] 修改 `src/event/session.rs`：`poll_active_agents_with_tracker` 在取得 `ForegroundProcess` 后补采 `platform::process_cwd(fg.pid)` 写入 `pane.terminal_agent_cwd` 并触发 `apply_agent_cwd_signal`；接入低频 git 刷新调度。

### 3.3 右键菜单与手动 `Bind worktree` 弹窗
- [x] 修改 `src/app/overlay/mod.rs`、`src/app/overlay/bind_worktree.rs`、`src/app/update/menu/agent.rs`、`src/ui/overlay/menu.rs`、`src/ui/text/workspace.rs`：
  - 新增 `MenuCommand::BindAgentWorktree`、`MenuCommand::UnbindAgentWorktree`（行内二次确认 `Confirm unbind worktree`）、`MenuCommand::OpenAgentWorktree`、`MenuCommand::CopyAgentWorktreePath`；
  - 新增 `Overlay::BindWorktree(BindWorktreeDialog)` 及英文文案常量。
- [x] 新建 `src/ui/overlay/bind_worktree.rs`（371 行，≤ 1000 行）并接入 `src/ui/overlay.rs`、`src/event/overlay/mod.rs`、`src/event/overlay/bind_worktree.rs`、`src/event/mouse/`：实现弹窗渲染、搜索过滤、滚动条、点击/键盘确认与关闭。

### 3.4 左侧栏 Agents 2 / 3 行混排渲染与命中重构
- [x] 修改 `src/ui/left_panel/agents.rs`：
  - `AgentListItem` 新增 `worktree: Option<String>`；
  - 实现 `agent_item_height`、`VisibleAgentSlot`、`visible_agent_slots`、`agents_list_height`；
  - 渲染逻辑：无 worktree 渲染 2 行（`  └─ title [⇄]`），有 worktree 渲染 3 行（`  ├─ title [⇄]` + `  └─ wt: <worktree>`，第 3 行前缀 `wt: ` 压暗 + worktree 名青色 `style::workspace_worktree()`，hover 整块 3 行反显）；
  - 重构 `agent_scrollbar_for`、`agent_item_index_at`、`agent_sync_rects` 全部基于 `visible_agent_slots`。
- [x] 修改 `src/app/update/workspace_list.rs`（与 `src/event/mod.rs`、`src/event/mouse/`）：`max_agent_scroll`、`clamp_agent_scroll`、`scroll_agent_list`、`set_agent_scroll_by_row` 对接混合行高边界。
- [x] 同步更新现有测试并新建 `src/ui/left_panel/tests/agent_worktrees.rs` + `src/app/update/agent_worktree/tests.rs`：
  - 2 行 / 3 行混排渲染、连线符切换（`└─` ↔ `├─` + `└─`）、青色样式与 3 行整块 hover；
  - 混合行高下的滚动条、滚轮上限、底部不足一整条留空不命中、`[⇄]` 恒在第 2 行命中、点击第 3 行聚焦窗格；
  - 自动探测（前台 cwd 命中、唯一 Working 新增归属、多 Agent 歧义不乱绑、manual 不被自动覆盖、worktree 删除后自动解绑回 2 行）。
- [x] 阶段验证：`cargo test ui::left_panel app::update::agent_worktree event::tests::mouse_click event::tests::agent_menu`。

---

## Phase 4：文档同步、行数体检与全量验收

- [x] 同步更新 `docs/standards/tui-design-requirements.md`（侧栏 Agents 2/3 行混排与右键菜单、移除底部缓存命中、新增 `/usage` 命令与 `Bind worktree` 弹窗描述）
- [x] 核查全部改动生产文件行数 `<= 1000`、新增/修改测试文件行数 `<= 1500`
- [x] 执行全量验收命令：
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`（7473 通过；36 个失败均属 `dev` 基线 `7cba7c74` 既有问题：`v45` 重复添加 `message_id` 列导致旧版本迁移测试失败 35 个 + `flow::two_calls_in_one_response_run_serially_in_ordinal_order` 1 个）
- [x] 提醒用户运行 `cargo run` 交互验收 UI 样式与行为

---

## Phase 5：`review.md` 评审缺陷修复（P0 → P3）

- [x] **P0-1**：修复 `src/event/mod.rs` `recv()` 首条消息路径漏处理 `AppEvent::AgentWorktreeCwdsSynced`
- [x] **P0-2**：移除 `close_workspace`/`close_tab`/`close_pane` 冗余 `Effect::CancelExternalAgents`，并在 `cleanup::release_panes` 补齐共享会话下 `streams.hybrid.runs` 重锚定
- [x] **P0-3**：修复 `PtySession::terminate` / `shutdown_all_ptys` 在 `reaped` 后 PID 复用误杀及 Windows `is_own_group` 跳过强杀问题
- [x] **P0-4**：修复 `stop_all_subagents_for_session` 死句柄未结算、`parent.session` 内存传递遍历、ask/hybrid wait 唤醒与 `settle.rs` `was_closed` 守卫
- [x] **P1-1**：修复 `Pane::retained_terminal_agent()` 遗漏 `terminal_agent_worktree` 并统一各保留/清理路径
- [x] **P1-2**：补全 `bind_worktree_scroll_drag` 在 `mouse_up`/`mouse_down`/退出/选区/紧凑切换的清理路径
- [x] **P1-3**：修复 Worktree 规则 B 跨工作区及已绑定 Agent 并行歧义守卫
- [x] **P1-4**：拆分 `Pane::terminal_session_cwd` 与 `terminal_agent_cwd` 防 1.5s 乒乓覆写，并补齐 `expected_pid`/`expected_session_id` 校验
- [x] **P1-5**：修复 `◆ Usage` 挂接 `user_shell`/`reports` 消息渲染丢失、`usage_command` 跳过旧报告行及 `HistorySource::has_history` 漏判
- [x] **P1-6**：修复 `◆ Usage` 表格行/表框在 `press_content_hit` 被 `in_table` 拦截导致无法点击展开/折叠
- [x] **P1-7**：为 `load_subagent_tree` 递归 CTE 增加深度上限防环保护
- [x] **P1-8**：补全 `load_external_summary` 对 `idle`/`interrupted` 状态的统计展示
- [x] **P1-9**：`/rewind` 选中态高亮区分 `RewindTargetKind`，消除同消息 `◆ Recap` 与 `◆ Usage` 共振高亮
- [x] **P1-10**：完善 `PtySession` `SIGTERM` 宽限、消除同步关闭僵尸进程与 `spawn_with_host` 失败泄漏
- [x] **P1-11**：加固 `McpManager::retain_roots` 代次防竞态、`starting` 组杀、路径变化根收缩同步与规范化键
- [x] **P1-12**：清理 `UserShell` `process_snapshot_at`、Subagent 终态/会话释放残余状态及工作区清单缓存
- [x] **P1-13**：修复 `hooks::shutdown_for_exit` 遗漏缓存引擎及 500ms 超时截断 `engine.shutdown()`
- [x] **P2-1 ~ P2-8**：修复 1s 去抖丢事件与后台 `Working` 轮询、`restart_terminal_agent` 清理、跨工作区 `ws_changed` 隔离、工作区索引重映射与交互状态清理、事件循环早退清理、`usage_block_signature` 全字段哈希、`usage_card.rs` 分批查询/逐行 `fresh_input`/BTW 工具统计、以及窄窗格 `< 21` 降级列表
- [x] **P3-1 ~ P3-6**：修复 `BindWorktreeDialog` 滚动与外部路径显示、`ws.git == None` 时 `Open worktree` 兜底、Context 取整对齐、`/usage` 英文文案集中化与加载守卫/草稿保留、`#[allow]` 注释与跨层依赖卫生、文档与回归测试补全
- [x] **全量验证**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块测试（757 passed）与 `review.md` 状态标绿
- [x] **跨 worktree `lx` 隔离加固**：`sync_active_workspaces` 跳过 `state.standalone_lx` 防嵌套/独立 `lx` 覆写宿主工作区；`platform::process` 补充 `pid == 0` / `pgid == 0` 守卫防广播进程组信号
- [x] **完全退出终端资源释放摘要**：`shutdown_for_exit` 返回 `ExitCleanupReport` 并写入 `state.exit_cleanup_summary`，`src/main.rs` 在 `tui.restore()?` 恢复终端后打印释放的资源明细

---

## Phase 6：跨 linked worktree 自动绑定失效与第二轮 `review.md` 修复（`fix/agent-worktree-auto-bind`）

- [x] **核心根因修复（`98ce6bc9`）**：
  - 主 checkout 外部会话发现（OpenCode / Codex / Claude）统一纳入同仓库 linked worktree（自动追踪与手动 `Bind session` 共用口径），子 worktree 保持独立隔离；
  - `src/agent_session/matcher.rs` 修复 OpenCode 超 40 字符截断 OSC 标题（尾部 `…` / `...`）导致 Level 2 绑定失效；
  - `src/event/agent_session.rs` 优先调度 linked worktree 同步分组并传播 `claimed_by_kind`；
  - `src/app/update/agent_worktree.rs` 对未命中缓存的新 worktree `cwd` 信号触发即时 `request_git_refresh`，维持规则 B 严格防错绑守卫。
- [x] **P1-14**：修复 `is_same_or_under_normalized_path` 空 `base` 越界匹配任意绝对路径，并过滤规范化空串
- [x] **P1-15**：补齐 `discover_claude_sessions_in_scope` 对 linked worktree 子目录 `.jsonl` 的扫描与 `cwd` 精确校验
- [x] **P1-16**：单轮后台同步基于 `resolve_git_worktree_scope` 缓存精确判定 `is_linked`（修复冷启动 `ws.git == None` 排序）并排除同 `kind` 已打开子 worktree 目录以杜绝跨区 Level 3 抢占
- [x] **P1-17**：在会话切换/解绑/退出/快重启/原地重开全路径统一清理 `terminal_session_cwd`，并在换绑/解绑会话时清理非手动自动 worktree 绑定（首次 `None -> Some` 保留规则 B 绑定）
- [x] **P1-18**：`GitRefreshMonitor::pump_requests_with` 对既有在途 `repo_root` 的外部刷新请求登记 `pending_urgent` 防止静默丢刷
- [x] **P1-19**：`match_linked_worktree` 与规则 B 在 `repo_root` 存在时过滤 `!entry.path.is_dir()` 的已删未 prune 条目，杜绝步骤 1 清理后同帧重绑
- [x] **P2-9 ~ P2-12**：`apply_agent_cwd_signal` 补齐窗格存在性与 `pane.agent.kind` 守卫及普通子目录/`repo_root` 过滤；单轮同步缓存 git worktree 解析、排除 bare/prunable 条目、修复 `limit == 0` 越界与已删尾段祖先规范化；修正 `maybe_schedule_sync` 工作区分组与重启宽限期 `last_seen_ts` 保留；补齐 `Antigravity` 跨 linked worktree 会话发现
- [x] **P3-7 ~ P3-8**：`title_matches` 仅剥离 `osc_norm` 省略号并支持 CJK 显示列宽截断与精确层级排序；补全全部边界单元测试并同步更新 `design.md` / `task.md` / `review.md`
- [x] **验证与提交**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块测试（79 passed）全绿，已标绿 `review.md` 并提交代码
