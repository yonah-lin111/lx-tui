# Agents Git Worktree 绑定、资源释放修复与 `/usage` 命令 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/agent-worktree-binding-cleanup-and-lx-usage/`
- **关联任务清单**：[`task.md`](task.md)
- **状态**：**第一轮已合入 `dev`，第二轮修复待合入**（原 worktree `.worktrees/agent-worktree-binding-cleanup-and-lx-usage` 已清理；跨 linked worktree 自动绑定与截断 OSC 标题修复位于分支 `fix/agent-worktree-auto-bind`）
- **规范依据**：
  - `AGENTS.md`
  - `docs/standards/project-directory-structure.md`
  - `docs/standards/code-writing-standards.md`
  - `docs/standards/tui-design-requirements.md`

---

## 0. 现状核实、分析结论与文件行数基线

在设计落地前，经 `codegraph` 与 `codebase-memory-mcp` 对目标区域完成全量只读核查，三项需求的现状事实与可行性结论如下。

### 0.1 需求一分析：左侧栏 Agents 支持 Git Worktree 绑定与自动记录

| 核查维度 | 代码现状实测 | 可行性与改造要点 |
|---|---|---|
| **侧栏 Agents 渲染与几何** | `src/ui/left_panel/agents.rs:74-130, 322-454`：当前每条 `AgentListItem` **硬编码固定 2 行**（第 1 行 `❯ ○ lx-native [T2 P1]`；第 2 行 `  └─ title [⇄]`）。`agent_visible_items`（`:164`）、`agent_content_rect`（`:173`）、`agent_item_index_at`（`:213`）、`agent_sync_rects`（`:250`）全部假设 `height / 2` 与 `slot * 2`。 | **可行**：改造成按需 **2 / 3 行混排**——未绑定 worktree 保持 2 行；已绑定则第 2 行连线换 `├─`，第 3 行绘制 `  └─ <worktree>`（复用上方 Workspaces 子项同款青色 `style::workspace_worktree()`）。需将滚动/滚动条/点击/悬停/`[⇄]` 命中升级为按视觉行精确映射。 |
| **Agent 进程与 cwd 跟踪** | `src/event/session.rs:152-171` `poll_process_cwds` 只取 `PtySession::process_id()`（**外层 shell PID**）的 cwd，不取前台 Agent 进程 cwd；`src/platform/process.rs:4-28, 144-158` 已有 `foreground_process_info(child_pid)` 返回 `ForegroundProcess { pid, name, argv }` 及 `process_cwd(pid)`，但 `poll_active_agents` 只用了 `name`/`argv`。 | **可行**：在 `poll_active_agents` 中顺手补采 `platform::process_cwd(fg.pid)` 作为前台 Agent 实时 cwd；同时读取各 CLI 已有会话目录源（`lx` DB `agent_session.cwd`、`opencode.db` `session_v2.directory`、`claude` `~/.claude/sessions/<pid>.json`、`codex` rollout `cwd`）。 |
| **新建 worktree 检测** | `src/git/mod.rs:49-81` 已有只读 `git worktree list --porcelain`；`AppState.repo_worktrees` 仅在打开工作区/菜单/切开关时按需刷新，**没有周期/状态变化刷新**；全仓无拦截外部 CLI（`claude`/`opencode`/`codex`）工具调用的 hook。 | **可行（中等复杂度，需接受保守归属边界）**：在存在活跃 Agent 的仓库内，于 Agent `Working` 低频（如 5s）及 `Working → Idle` 跃迁时触发 `request_git_refresh`，对比 `repo_worktrees` 增量 diff；结合 cwd 匹配与唯一 `Working` 归属自动绑定，歧义时不猜、提供右键 `Bind worktree` / `Unbind worktree` 兜底。 |
| **Agent 持久化** | `workspace_agent`（`src/db/migration/schema/recent.rs:437-514`、`src/db/workspace_layout.rs:84-104`）已持久化 `terminal_agent_kind`、`terminal_command`、`terminal_session_id/title`、`title`、`prompt_item_id/page_id`，但无 worktree 列。 | **可行**：v47 迁移为 `workspace_agent` 增量追加 `worktree_path`、`worktree_branch`、`worktree_manual` 三列；重启后校验目录仍存在则恢复显示，失效则自动清理。 |

### 0.2 需求二分析：关闭 Agent 后资源释放与全应用退出清理现状

调用链：`MenuCommand::CloseAgent` → `close_agent`（`src/app/update/menu/agent.rs:195`）→ `close_terminal_agent`（`:215`）→ `close_pane`（`src/app/update/workspace.rs:693`）或 `close_tab`（`:642`）。

| 资源类别 | 关 Agent / 关窗格现状 | 应用完全退出 (`event/mod.rs:890-931`, `standalone.rs:495-528`) 现状 | 结论 |
|---|---|---|---|
| **终端 PTY & 子进程树** | `reconcile_sessions_with_host` 调 `PtySession::kill`（`src/pty/mod.rs:218`），仅调用 `child.kill()`（Unix 仅对直接子进程 shell 发 `SIGHUP`，**不杀进程组**）；读线程为阻塞 `std::thread`，孙进程持 slave fd 时永久阻塞。 | 依赖 `sessions` 隐式 `Drop`，同样只发 `SIGHUP`，**未整组强杀**，孙进程易成孤儿残留。 | **确认泄漏（高危）** |
| **Subagents 子代理树** | `reap_stale_streams`（`src/event/chat/mod.rs:729-732`）显式跳过 subagent；`close_pane/tab/workspace` 不推 `CancelSubagents`；`stop_all_subagents_for_pane`（`subagent/launch.rs:568`）先查 `pane_anywhere`，窗格已删直接返回 0；`reap_orphan_runtimes` 反过来保住子 agent 的 `ProcessManager`。 | 退出路径**未主动取消** `chat_streams.cancels` 中的主轮与子 agent，仅靠 runtime drop 被动终止。 | **确认泄漏（高危）** |
| **用户本地 `!cmd`（UserShell）** | `close_pane` 不推 `CancelUserShells`；仅靠 `reap_orphan_runtimes` 间接回收，同会话仍有其他持有者时继续跑。 | 退出时随 `runtimes.take` + `manager.shutdown()` 停杀并落库终态。 | **确认缺口（中危）** |
| **AI Web 浏览器子进程** | 关窗由 `reap_stale_streams` → `streams.cancel` 正确 `child.kill().await`。 | 退出路径未显式取消 `chat_streams.cancels`，在途浏览器脚本可能未等 `kill().await` 即退出进程。 | **退出缺口（中危）** |
| **Hybrid / 外部 ACP** | `close_pane/tab/workspace` 均推 `CancelExternalAgents`；`AcpChildGuard::drop` 整组强杀，**完整**。 | 调 `hybrid::shutdown_all_for_exit`，**完整**。 | 已完整（可补旧代会话按 pane 兜底） |
| **项目级 MCP 子进程** | 全局 `McpManager` 键为 `(project_root, server)`；关闭该项目最后一个工作区时**不回收**，存活到退出。 | 调 `global_manager().shutdown()`（3s 超时 + 整组 SIGKILL），**完整**。 | **确认滞留（中危）** |
| **按 `PaneId` 内存缓存 / Map** | ① `AgentSessionTracker`（`src/event/agent_session.rs:36-51`）三个 `HashMap<PaneId, _>` 只清现存窗格、已删窗格永不清理；② `RenderCache::retain_panes` 仅在 `rects_changed` 时调用（`src/event/session.rs:119-129`），关闭非激活 Tab 滞留最多 32MB 缓存；③ `process_snapshot_at`、`subagent_budgets`、`btw.sessions` 无界增长；④ `close_workspace` 未重算 `pending_prompt_titles` 索引；⑤ `BeginChatTurn` 未校验窗格存活。 | 随进程结束释放，但长会话运行期间持续泄漏内存。 | **确认泄漏（中危）** |
| **BTW 支线问答** | 按既有设计，关窗后继续跑完落库（`btw/run.rs:16`），但 `streams.btw.sessions` 无界滞留。 | 退出未取消在途 BTW 流。 | 保持设计 + 修泄漏 + 退出取消 |
| **Hooks `SessionEnd`** | `hooks.reconcile_sessions` 正常清理并触发 `SessionEnd(close)`。 | 退出前未对剩余活跃会话触发有界 `SessionEnd` 清理。 | 退出补充收尾 |

### 0.3 需求三分析：移除底部缓存命中 & `/usage` 命令 + `/rewind`

- **底部缓存命中现状**：`ChatStatus.cache_hit_percent`（`src/app/state/lx/chat.rs:435`）→ `LxChat::conversation_cache_hit_percent()`（`src/app/state/lx/chat/usage.rs:59-92`）→ `status::cache_text()`（`src/ui/main_content/lx/status.rs:549-555`）拼接 `· 70% cached`（`LX_CHAT_CACHE_SUFFIX`）。移除展示非常清晰，且需同步更新 `status/tests.rs` 与 `tests/bottom_bar.rs`。
- **数据可得性**：
  - `usage_log`（`src/db/migration/schema/recent.rs:200-232`，建有 `idx_usage_log_session` 索引）逐请求记录了 `session_id, purpose ('chat'|'subagent'|'compaction'|'title'|'recap'), provider, model, input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, input/output/cache_read/cache_write/total_cost_usd, duration_ms, status`；
  - `agent_subagent`（`legacy.rs:200-219`）通过 `parent_session_id → child_session_id` 构成子树（递归可取全部派生子会话），其 LLM 请求以 `child_session_id` 写入 `usage_log`，工具调用以 `child_session_id` 写入 `agent_tool_call`；
  - `agent_btw_thread` / `agent_btw_batch` / `agent_btw_recipient`（`recent.rs:343-417`）通过 `parent_session_id → child_session_id` 挂载支线问答，且 `src/event/chat/btw/run.rs:256` 已将 `child_session_id` 写入 `StreamLog.session_id`，因此 BTW 的 LLM 消耗也在 `usage_log` 中完整可查；
  - `agent_external_run`（`v39_hybrid_external.rs:5-26`）按 `(workspace_id, parent_session_id)` 持久化了 Hybrid 外部 Agent（`claude` / `codex` / `opencode` 等）的 `provider, model, status, created_at_ms, updated_at_ms, completed_at_ms`；
  - `agent_tool_call` 记录了每个会话每次工具调用的 `name, status, duration_ms`；
  - `agent_rewind_operation` 的 `action` 列无 `CHECK` 约束（`legacy.rs:396` `action TEXT NOT NULL`），可直接新增 `'delete_usage'` 审计动作，无需重建该表！
- **内联系统卡复用**：`SystemCard`（`src/ui/main_content/lx/history/system_event.rs`）与 `/recap`（`src/db/chat/recap.rs`、`src/ui/main_content/lx/history/recap.rs`、`src/app/update/chat/rewind.rs`）已建立完整闭环（DB 持久化表 + 历史流挂载 + 可折叠树体 + `/rewind` 选中删除 + 多窗格同步）。

### 0.4 单文件行数基线与 1000 行红线拆分策略

| 现有文件 | 当前行数 | 风险 | 拆分/控制策略 |
|---|---:|---|---|
| `src/db/migration.rs` | 979 | 极近红线 | 新表与列 DDL 独立放 `src/db/migration/schema/v47_worktree_and_usage.rs`；`migration.rs` 仅新增 ≤15 行入口，并将旧迁移辅助下沉或保持 ≤995 行 |
| `src/app/update/chat/rewind.rs` | 975 | 极近红线 | 拆出 `src/app/update/chat/rewind/usage.rs`（或 `src/app/update/chat/usage.rs`）承接 `/usage` 与 `DeleteUsage` 逻辑，主文件仅保留分派入口 |
| `src/event/mod.rs` | 965 | 极近红线 | 新建 `src/event/cleanup.rs` 统一承载窗格释放与全应用退出清理，**反而缩减** `src/event/mod.rs` 与 `src/event/standalone.rs` 行数 |
| `src/ui/main_content/lx/history/snapshot.rs` | 954 | 极近红线 | 新建 `src/ui/main_content/lx/history/usage.rs` 承接 `◆ Usage` 卡片拼装；`snapshot.rs` 仅追加 ≤20 行挂载调用 |
| `src/event/chat/mod.rs` | 908 | 接近红线 | 新建 `src/event/chat/usage.rs` 承接 `/usage` 命令执行与 `DeleteUsage` 效应处理 |
| `src/db/mod.rs` | 905 | 接近红线 | 新建 `src/db/chat/usage_card.rs` 承接聚合查询、快照落库、加载与撤回删除 |
| `src/event/standalone.rs` | 891 | 接近红线 | 退出清理复用 `src/event/cleanup.rs`，行数下降 |
| `src/app/update/chat/slash.rs` | 872 | 安全 | 仅增加 `SlashCommand::Usage` 1 个分支（+3 行） |
| `src/ui/left_panel/agents.rs` | 454 | 安全 | 可变行高逻辑清晰拆分为 `layout` 辅助函数，控制在 ~620 行内 |

---

## 1. 已确认决策汇总（Grill Me 全部 8 项边界结论）

| 编号 | 决策维度 | 最终确认结论 |
|---|---|---|
| **D1** | **总体交付范围** | 三项全部纳入本次设计与实现，按低耦合顺序分三阶段落地：**Phase 1**（关闭 Agent 资源释放 + 应用完全退出彻底清理）→ **Phase 2**（移除底部缓存命中 + `/usage` 命令与 `/rewind` 撤回）→ **Phase 3**（左侧栏 Agents Git Worktree 绑定、自动记录与 2/3 行混排渲染）。 |
| **D2** | **自动记录新建 Worktree 规则** | 多信号自动探测 + 保守归属 + 手动兜底：① 补采前台进程 cwd（`foreground_process_info().pid → process_cwd`）并复用 `lx`/`opencode`/`claude`/`codex` 会话目录元数据；② 在 Agent `Working` 低频（5s）与 `Working → Idle` 跃迁时刷新 `git worktree list` 做增量 diff；③ 前台/会话目录落入 linked worktree，或新增 worktree 时全仓库恰好仅该 1 个 Agent 处于 `Working`，即自动绑定并持久化；④ 多 Agent 并行歧义时不乱绑，右键菜单提供 `Bind worktree` / `Unbind worktree`。 |
| **D3** | **侧栏 Agents 行高与格式** | 按需 **2 / 3 行混排**：未绑定 worktree 保持原 2 行（`  └─ title [⇄]`）；已绑定展开为 3 行（`  ├─ title [⇄]` + `  └─ wt: <worktree>`），第 3 行前缀 `wt: ` 使用 `style::muted()`、worktree 名使用 `style::workspace_worktree()`（非加粗青色），优先显示去 `worktree/` 前缀的短分支名、游离 HEAD 回退目录名。滚动、滚动条、悬停与点击命中同步升级为支持混合行高。 |
| **D4** | **Worktree 绑定交互与生命周期** | ① 点击 Agent 任意一行（含第 3 行）均保持原行为（切 Tab 并聚焦该窗格），右键菜单额外提供 `Open worktree`（按需打开为独立工作区）与 `Copy worktree path`（复制绑定路径到剪贴板）；② 每次 git 刷新发现绑定路径不存在或已从仓库移除时，自动解绑恢复 2 行；③ 持久化到 `workspace_agent`，重启保留显示但不强改 Agent 启动目录。 |
| **D5** | **关闭 Agent 资源释放边界** | ① PTY 改用 `terminate_process_group` 整组强杀 + 读线程防永久阻塞；② 关窗/关标签/关工作区强制取消所属 Subagent 树与 UserShell，清理 `AgentSessionTracker`、`RenderCache` 与无界 Map；③ 关闭某项目最后一个打开工作区时回收其孤立 MCP 子进程（同项目多工作区共享时不关）；④ BTW 支线问答保持关窗不中断（`btw.sessions` 采用有界保留窗口清理内存泄漏）；⑤ 同步完善**应用完全退出**清理逻辑，覆盖活跃流、Subagents、BTW、AI Web、External ACP、全部 PTY 进程组、全部 `ProcessManager`、Hooks、MCP、Web 服务与 OpenClaw Bridge，杜绝任何残留子进程。 |
| **D6** | **`/usage` 载体与 `/rewind`** | 彻底移除输入框下方状态行 `cached` 片段；`/usage` 对齐 `/recap` 机制，在对话流末尾插入内联系统事件卡 `◆ Usage`（`SystemCard`）并持久化到 SQLite（独立表 `agent_message_usage`，不进模型上下文、不占 sequence）；`/rewind` 参与按 `end_sequence` 排序的最新目标竞争，命中后弹出 `Delete usage` / `Cancel` 撤回删除。 |
| **D7** | **`/usage` 统计口径与明细范围** | 汇总**整棵会话树**数据，必须展示 **Main chat、Subagents、BTW、External（Hybrid ACP）** 四类数据：严格保留**单个 `├─`** 与**单个 `└─`**，两者均采用思考块同款压暗 Markdown 格式（`muted_markdown_lines` / `span_style.patch(style::muted())`）。`├─` 非表格展示常用指标（`Session` / `Context & Cache & Cost` / `Tokens`）；`└─` 按维度拆分为 `### Agents`（有子代理/BTW/External 时显示）、`### By Model`、`### By Scope`、`### Top Tools` 多张独立 Markdown 表格（默认折叠前 5 行，点击展开全部）。所有界面文案一律英文。 |
| **D8** | **`/usage` 入口与边界行为** | 仅 `Native` 与 `Hybrid` 入口开放（`AI Web` / `Automation` 裁剪）；空会话（无 `session_id` 或 0 条已落库消息）在当前 lx 窗格内弹 toast `No usage data in current session yet` 不插空卡；纯本地 DB 聚合、流式生成中允许随时执行；锚定当前最新已落库消息，同消息重复执行原地刷新快照，跨轮执行新增卡片。 |

---

## 2. 模块拆分与文件变更全景图

```text
src/
  pty/
    mod.rs                            [修改] PtySession 保存 child_pid + start_time，kill/drop 整组强杀 + 读线程退出信号
  mcp/
    manager.rs                        [修改] 新增 retain_roots(&[PathBuf])，回收已无打开工作区引用的项目级 MCP 子进程
  db/
    mod.rs                            [修改] SCHEMA_VERSION: 46 -> 47，重导出 usage_card 公共类型
    migration.rs                      [修改] 接入 migrate_v47_worktree_and_usage
    migration/schema/
      v47_worktree_and_usage.rs       [新建] SCHEMA_V47 DDL（agent_message_usage 表 + workspace_agent worktree 列）
    workspace_layout.rs               [修改] PersistedAgent 增加 worktree_path/worktree_branch/worktree_manual 读写
    chat/
      usage_card.rs                   [新建] SessionUsageSnapshot 聚合 SQL（Main/Subagent/BTW/External/Tools）+ agent_message_usage CRUD + delete_usage
    service/
      chat.rs                         [修改] Persistence 暴露 commit_usage_card / load_usage_cards / delete_usage_card / aggregate_session_usage
      layout.rs                       [修改] restore_workspace_layout 恢复 worktree 绑定（校验路径存在）
  app/
    effects.rs & effects/requests.rs  [修改/拆分] 新增 Effect::ReleasePanes / ReconcileMcpRoots / RequestUsageSnapshot / DeleteUsageCard 等
    overlay/
      mod.rs & bind_worktree.rs       [修改/新建] MenuCommand 新增 Bind/Unbind/Open/Copy worktree；新增 Overlay::BindWorktree(BindWorktreeDialog)
    state/
      pane.rs                         [修改] Pane 新增 AgentWorktreeBinding、terminal_agent_worktree、terminal_agent_cwd、terminal_session_cwd
      workspace_layout.rs             [修改] Workspace::to_persisted_layout 序列化 worktree 绑定
      lx/
        chat.rs & chat/usage.rs       [修改] 移除 ChatStatus.cache_hit_percent；LxChat 新增 usage_cards 字段
        usage.rs                      [新建] MessageUsageCardView / LxUsageCards 状态结构
        slash.rs                      [修改] 新增 SlashCommand::Usage（Native/Hybrid 可见）
        rewind.rs                     [修改] RewindAction::DeleteUsage、RewindTargetKind::Usage、RewindPanel::for_usage()
    update/
      workspace.rs                    [修改] close_pane/close_tab/close_workspace 统一推 ReleasePanes + ReconcileMcpRoots，修索引重映射与拖拽清理
      worktree.rs                     [修改] apply_git_refresh 检测新增/消失 worktree 并回调 agent_worktree 同步与失效清理
      agent_worktree.rs               [新建] 自动归属仲裁、手动绑定/解绑弹窗、Open worktree、Copy worktree path、失效清理
      menu/agent.rs                   [修改] 右键菜单接入 Bind / Unbind / Open / Copy worktree path
      chat/
        slash.rs                      [修改] 分派 SlashCommand::Usage -> super::usage::usage_command
        usage.rs                      [新建] /usage 命令触发、回执应用、同会话多窗格同步
        rewind.rs & rewind_system.rs  [修改/拆分] select_latest 纳入最新 Usage 卡片，open_panel / apply_enter 路由 DeleteUsage
        openclaw.rs                   [修改] 移除 cache_hit_percent = None 赋值
  event/
    cleanup.rs                        [新建] 统一窗格释放（Subagents/UserShell/External/Tracker/RenderCache/Maps）+ 应用完全退出全链路清理
    mod.rs                            [修改] 接入 cleanup::handle_release_panes / cleanup::shutdown_for_exit、agent_worktree 同步、usage 事件
    standalone.rs                     [修改] 接入 cleanup::shutdown_for_exit、usage 事件
    session.rs                        [修改] poll_active_agents 补采前台进程 cwd；reconcile_sessions 同步清理 AgentSessionTracker 与 RenderCache；触发低频 git 刷新
    agent_session.rs                  [修改] 新增 retain_panes(&HashSet<PaneId>)；同步回传会话目录给 agent_worktree
    agent_worktree.rs                 [新建] 从 lx/opencode/claude/codex 会话源补采 cwd 并触发归属同步
    chat/
      mod.rs                          [修改] BeginChatTurn 校验窗格存活；清理 process_snapshot_at / subagent_budgets / btw.sessions
      subagent/launch.rs              [修改] 新增 stop_all_subagents_for_session(session_id)（不依赖 pane 存活）
      usage.rs                        [新建] 执行 Effect::RequestUsageSnapshot / Effect::DeleteUsageCard 并回投刷新同会话窗格
      rewind.rs                       [修改] handle_rewind_finished 重载 usage_cards；支持 delete_usage
  ui/
    text.rs & text/chat.rs & text/workspace.rs [修改] 移除 LX_CHAT_CACHE_SUFFIX；新增 /usage 与 worktree 绑定英文文案常量
    left_panel/agents.rs              [修改] 2/3 行混排渲染、视觉行几何映射、滚动条、点击/[⇄]/悬停命中
    overlay/bind_worktree.rs          [新建] 手动 Bind worktree 居中单选弹窗渲染与命中（复用 modal 风格）
    main_content/lx/
      status.rs                       [修改] 移除 cache_hit_percent 槽位与 cache_text() 渲染逻辑
      history/
        usage.rs                      [新建] ◆ Usage SystemCard 排版（单 ├─ 汇总 + 单 └─ 多表格压暗 Markdown）
        snapshot.rs & snapshot/tail.rs [修改/拆分] 在消息流对应位置挂载 Usage 卡片（BlockSource::Usage / CardKind::Usage）
```

---

## 3. Phase 1 详细设计：关闭 Agent 资源释放与全应用退出彻底清理

### 3.1 PTY 进程组强杀与读线程防滞留（`src/pty/mod.rs`）

**根因**：当前 `PtySession` 仅调用 `self.child.kill()`（portable-pty Unix 仅对直接子进程 `pid` 发 `SIGHUP`），既无法终止忽略 `SIGHUP` 或派生孙进程组的子树，也无法确保阻塞在 `reader.read()` 的裸线程及时退出。

**设计**：
1. 在 `PtySession` 中持久化保存 `child_pid: Option<u32>`、`child_start_time: Option<u64>`（由 `crate::platform::process_start_time(pid)` 在 spawn 成功瞬间采集，防 PID 复用误杀）以及 `closed: Arc<AtomicBool>`。
2. `PtySession::kill(&mut self)` 执行三步释放：
   - 置 `self.closed.store(true, Ordering::Release)`，读线程即使后续读到延迟字节也立刻退出不再回投事件；
   - 若持有 `(pid, start_time)` 且校验 `process_start_time(pid) == Some(start_time)`（或组长已退出但 `process_group_has_members(pid)` 仍为真），调用 `crate::platform::terminate_process_group(pid, false)` 先发 `SIGTERM`（非阻塞或极短宽限），随后对仍在存活的进程组升级 `terminate_process_group(pid, true)` 整组 `SIGKILL`；
   - 调用 `let _ = self.child.kill();` 并 `let _ = self.child.try_wait();` 防止产生 zombie（`waitpid(WNOHANG)` 收割）；
   - `Drop for PtySession` 幂等调用 `self.kill()`（通过 `killed: bool` 防止重复发信号）。
3. **关键数据结构与代码骨架**（`src/pty/mod.rs`）：

```rust
pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    child_pid: Option<u32>,
    child_start_time: Option<u64>,
    closed: Arc<AtomicBool>,
    killed: bool,
    size: PtySize,
    token: u64,
}

impl PtySession {
    /// 终止终端会话及其整个进程组，尽量收割直接子进程并标记读线程停投。
    ///
    /// - `graceful_ms > 0`：先发 SIGTERM 等待短暂退出，超时再整组 SIGKILL（用于批量退出）；
    /// - `graceful_ms == 0`：立即整组 SIGKILL（用于同步 Drop / 立即关闭窗格）。
    pub fn terminate(&mut self, force_immediate: bool) {
        if self.killed {
            return;
        }
        self.killed = true;
        self.closed.store(true, Ordering::Release);
        if let Some(pid) = self.child_pid {
            let still_same_leader = self.child_start_time.is_some()
                && crate::platform::process_start_time(pid) == self.child_start_time;
            if still_same_leader || crate::platform::process_group_has_members(pid) {
                if !force_immediate {
                    crate::platform::terminate_process_group(pid, false);
                }
                crate::platform::terminate_process_group(pid, true);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.try_wait();
    }

    pub fn kill(&mut self) {
        self.terminate(false);
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        self.terminate(true);
    }
}
```

> **异步退出的优雅停机**：在 `shutdown_for_exit` 批量关闭全部 PTY 时，先对所有存活 PTY 并行发 `SIGTERM`（`terminate_process_group(pid, false)`），统一等待最多 200ms 轮询 `try_wait()`，200ms 后仍存活的再统一 `terminate_process_group(pid, true)` 整组 `SIGKILL` 并 `try_wait()`。这样既给 `claude`/`opencode`/`lx` 留出优雅 flush 状态的机会，又确保总耗时 ≤ 200ms 且零孤儿进程。

### 3.2 统一窗格/标签/工作区关闭回收路径（`Effect::ReleasePanes` + `src/event/cleanup.rs`）

**根因**：当前 `close_pane` / `close_tab` / `close_workspace` 各自只推了 `CancelExternalAgents`，完全漏掉了 Subagents、UserShell、按 `PaneId` 清理缓存，且 `stop_all_subagents_for_pane` 依赖 `pane_anywhere(pane)` 在删除后必定失效。

**设计**：
1. 在 `src/app/effects.rs` 新增统一效应：

```rust
/// 被关闭窗格的资源释放快照（在 Pane 从 AppState 移除前采集）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleasedPane {
    pub pane: PaneId,
    pub session_id: Option<String>,
    pub workspace_cwd: Option<PathBuf>,
}

pub enum Effect {
    // ... 既有变体 ...
    /// 窗格/标签/工作区关闭后，统一释放后台任务、子代理树、用户命令与内存缓存。
    ReleasePanes(Vec<ReleasedPane>),
    /// 工作区关闭后，按当前仍打开的项目根列表回收孤立 MCP 子进程。
    ReconcileMcpRoots { active_roots: Vec<PathBuf> },
}
```

2. 在 `src/app/update/workspace.rs` 抽出公共收集函数 `collect_released_panes`，供 `close_pane`、`close_tab`、`close_workspace` 三处统一在删除 `Pane` **之前**调用：
   - 推 `Effect::ReleasePanes(released)`（内部已含 `CancelExternalAgents` 语义，或保留双兼容）；
   - `close_workspace` 额外收集所有剩余打开工作区的去重 `project_root`（git 仓库主根优先，回退 `ws.cwd`），推 `Effect::ReconcileMcpRoots { active_roots }`；
   - `close_pane` 补齐清空 `lx_input_drag`、`ask_input_drag`、`task_list_click`（若命中该 `pane`）；
   - `close_workspace` 补齐修正 `state.pending_prompt_titles` 中保存的 `workspace_index`（删除等于被关索引的项，大于被关索引的项 `-1`，消除索引漂移脏写）。

3. 在 `src/event/chat/subagent/launch.rs` 新增不依赖窗格存活的停杀函数：

```rust
/// 按父会话 ID 递归取消整棵运行中的子代理树（用于窗格已从 AppState 移除后的释放）。
///
/// 不查询 `state.pane_anywhere`，直接按 `streams.subagents` 中 `parent_session_id` 链路
/// 找出全部后代 `child_session_id` 并取消其 `streams.cancels`、唤醒挂起 ask/approval、
/// 停止其关联 `ProcessManager` 运行时并落库终态。
pub(crate) fn stop_all_subagents_for_session(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &mut Persistence,
    workspace: &Path,
    root_session_id: &str,
) -> usize
```

   **关键边界**：若同一 `session_id` 同时在另一个尚未关闭的窗格中打开（极少见但存在多窗格复用同一会话场景），`handle_release_panes` 先检查 `state.all_panes()` 是否还有其他存活窗格绑定该 `session_id`；只有当**无其他存活窗格持有该会话**时，才取消该会话的 Subagent 树与释放该会话 `SessionRuntime`！

4. **BTW 策略（按 D5 确认）**：
   - `handle_release_panes` **不取消**在途 BTW 流（保持原设计：关窗后继续跑完落库）；
   - 在 `src/event/chat/btw.rs` 的终态收尾函数里增加有界窗口清理（`MAX_FINISHED_BTW_SESSIONS = 64`）：保留最近终结的条目防迟到事件回落主路径，超出窗口的旧终态条目移除，消除无界增长。

5. **`BeginChatTurn` 防脏写**：
   - 在 `src/event/chat/mod.rs` 的 `guard_begin_turns` 中，处理 `Effect::BeginChatTurn` 前先检查 `state.pane_anywhere(pane).is_some()`，若窗格已关闭则直接丢弃并记一条 `tracing::debug!`，避免向已关闭窗格写入孤立 user 消息。

### 3.3 按 `PaneId` 缓存与无界 Map 彻底清理

1. **`AgentSessionTracker::retain_panes`**（`src/event/agent_session.rs`）：
   ```rust
   pub fn retain_panes(&mut self, live_panes: &HashSet<PaneId>, live_cwds: &HashSet<PathBuf>) {
       self.cached_argv.retain(|pane, _| live_panes.contains(pane));
       self.last_osc_titles.retain(|pane, _| live_panes.contains(pane));
       self.consumed_argv.retain(|pane, _| live_panes.contains(pane));
       self.last_seen_ts.retain(|(cwd, _), _| live_cwds.contains(cwd));
   }
   ```
   在 `reconcile_sessions_with_host` 每次发现已删窗格、以及 `handle_release_panes` 时立即调用。

2. **`RenderCache::retain_panes` 脱离 `rects_changed` 门控**（`src/event/session.rs` + `src/event/cleanup.rs`）：
   - 在 `handle_release_panes` 中立即调用 `cache.retain_panes(&live_panes)`，即使关闭的是**非激活标签页或非激活工作区**的窗格，也能立刻释放其最高 32MB 的历史渲染缓存与 `IncrementalMarkdownState`。

3. **小 Map 周期/终态回收**（`src/event/chat/mod.rs`）：
   - `streams.process_snapshot_at`：在 `reap_orphan_runtimes` 及进程退出事件里清除已不在任何 `SessionRuntime` 中的进程 ID；
   - `streams.subagent_budgets`：在子代理终结或会话释放时移除对应 key。

### 3.4 孤立项目级 MCP 子进程回收（`src/mcp/manager.rs`）

新增 `McpManager::retain_roots(&self, active_roots: &[PathBuf])`：

```rust
/// 停止并移除不在 `active_roots` 中的全部项目级 MCP 连接与快照缓存。
///
/// 同一个 `project_root` 被多个已打开工作区（如主仓库 + linked worktree）共享时，
/// 只要仍有至少一个打开工作区归属于该根，就不会关闭连接。
pub async fn retain_roots(&self, active_roots: &[PathBuf]) {
    let active: HashSet<PathBuf> = active_roots
        .iter()
        .map(|p| crate::git::canonical_or_raw(p))
        .collect();
    let stopped: Vec<Arc<Connection>> = {
        let mut slots = self.slots.lock().await;
        let stale_keys: Vec<(PathBuf, String)> = slots
            .keys()
            .filter(|(root, _)| !active.contains(&crate::git::canonical_or_raw(root)))
            .cloned()
            .collect();
        let mut removed = Vec::new();
        for key in stale_keys {
            if let Some(slot) = slots.remove(&key)
                && let Some(conn) = slot.connection
            {
                removed.push(conn);
            }
        }
        removed
    };
    if let Ok(mut cache) = self.snapshot_cache.lock() {
        cache.retain(|root, _| active.contains(&crate::git::canonical_or_raw(root)));
    }
    if stopped.is_empty() {
        return;
    }
    for conn in &stopped {
        conn.stop();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(800);
    for conn in &stopped {
        while !conn.client.is_closed() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        conn.kill_group();
    }
}
```

事件层在收到 `Effect::ReconcileMcpRoots { active_roots }` 时通过 `tokio::spawn(async move { crate::mcp::global_manager().retain_roots(&active_roots).await; })` 异步回收，完全不阻塞 UI 事件循环。

### 3.5 应用完全退出全链路清理（`src/event/cleanup.rs`）

主 TUI（`src/event/mod.rs`）与独立 lx 模式（`src/event/standalone.rs`）退出时**统一调用** `cleanup::shutdown_for_exit(...)`，按严格依赖顺序执行且每步有界超时，确保退出总耗时受控（正常 < 500ms，最坏情况 < 6s）且绝无残留进程：

| 步骤 | 清理目标 | 具体动作与超时预算 |
|---:|---|---|
| **1** | **活跃 LLM 流 / Subagents / BTW / AI Web** | 遍历 `chat_streams.cancels` 全部 key（含主轮、Subagents、BTW、AI Web），触发 cancel token + 唤醒全部挂起 ask/approval；若存在活跃 AI Web 子进程，等待最多 `1000ms` 让其 `child.kill().await` 与浏览器清理完成。 |
| **2** | **Hybrid / 外部 ACP 子进程** | 调用 `chat::hybrid::shutdown_all_for_exit(&mut chat_streams).await`（内部已含优雅关闭 + 整组 SIGKILL）。 |
| **3** | **全部 PTY 终端进程组**（仅主 TUI 传入 `Some(&mut sessions)`） | 先并行对所有存活 PTY 进程组发 `SIGTERM`，轮询最多 `200ms` 收割已退进程；超时后对其余仍存活进程组整组 `SIGKILL` 并 `try_wait()`，然后 `sessions.clear()` 释放 master/writer fd。 |
| **4** | **全部后台 Shell `ProcessManager`** | 并发（`futures`/多 `tokio::spawn` 并行，而非原代码串行每个 3s！）关闭 `chat_streams.runtimes` 中全部 session runtime，总预算 `3s`；完成后统一落库终态（`persist_terminal_snapshots` + `user_shell::persist_reaped`）。 |
| **5** | **Hooks `SessionEnd`** | 若有尚未结束的 hook 会话，调用 `hooks.shutdown_all_sessions()` 异步派发 `SessionEnd(reason="exit")`，有界等待最多 `500ms`。 |
| **6** | **全局 MCP 子进程** | `timeout(3s, crate::mcp::global_manager().shutdown())`（取消 + 2s 宽限 + 整组 SIGKILL）。 |
| **7** | **Settings Web 回环服务 & OpenClaw Bridge** | `settings_service.shutdown()` + `openclaw_bridge.shutdown()`。 |
| **8** | **数据库与状态落盘** | `persistence.shutdown(state)`（提交未保存 Prompt 草稿与脏布局快照，干净关闭 SQLite 连接；`standalone_lx` 跳过 `active_workspaces` / 布局写回以防覆盖宿主实例）。 |

> **退出终端摘要展示**：`shutdown_for_exit` 统计各阶段实际释放的资源（活跃流、外部 ACP、PTY 会话、后台进程、Hooks 会话与引擎、MCP Server、Settings Web、OpenClaw 客户端、DB 落盘）并生成英文 `ExitCleanupReport` 摘要写入 `state.exit_cleanup_summary`；主入口 `src/main.rs` 在 `tui.restore()?` 退出备用屏并恢复 cooked 终端模式之后将其打印到终端。

> **关键改进点**：原 `src/event/mod.rs:893` 对多个会话的 `runtime.manager().shutdown()` 是**串行循环每个 3s**（开 5 个会话可能卡 15 秒），改为并发关闭 + 统一 3s 总预算后，既彻底消灭残留又显著加快退出速度。

---

## 4. Phase 2 详细设计：移除底部缓存命中 + 可 `/rewind` 的 `/usage` 命令

### 4.1 移除输入框下方状态行的缓存命中显示

清理清单（确保无死代码与 clippy warning）：
1. `src/app/state/lx/chat.rs:435`：从 `ChatStatus` 中移除 `pub cache_hit_percent: Option<u64>`。
2. `src/app/state/lx/chat/usage.rs`：
   - `refresh_status()` 不再计算/填充 `cache_hit_percent`；
   - `conversation_cache_hit_percent()` 若不再被任何生产路径使用则移除（`/usage` 改由 `usage_log` 精确聚合，避免两套口径并存）。
3. `src/app/update/chat/openclaw.rs:82`：移除 `cache_hit_percent = None`。
4. `src/ui/main_content/lx/status.rs`：
   - 从 `StatusLayout` 移除 `cache: Rect`；
   - 从 `layout()` 候选降级链中移除 `cache` 分支（状态行回归：`模型名 · 思考等级 · 上下文占用`）；
   - 移除 `cache_text()` 与 `cache_text_for_test()` 渲染逻辑；
   - 更新模块顶部文档注释。
5. `src/ui/text.rs:383-384`：移除不再使用的 `LX_CHAT_CACHE_SUFFIX`。
6. 测试同步：更新 `src/ui/main_content/lx/status/tests.rs`、`src/ui/main_content/lx/tests/bottom_bar.rs`、`src/ui/main_content/lx/tests/chat_bar_and_history.rs`、`src/app/state/lx/chat/tests.rs`（改为断言底部状态行不再出现 `cached`）。

### 4.2 会话全量用量聚合模型与 SQL（`src/db/chat/usage_card.rs`）

#### 4.2.1 Rust 快照结构（可 JSON 序列化落库，确保历史卡片定格当时快照且支持快速加载）

```rust
/// 单个维度（模型 / 用途 / 范围）的 Token 与花费汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageBreakdownRow {
    pub label: String,
    pub requests: i64,
    pub input_tokens: i64,
    pub fresh_input_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_write_tokens: i64,
    pub output_tokens: i64,
    pub total_cost_usd: Option<f64>,
    pub priced_requests: i64,
    pub duration_ms: i64,
}

/// Top 工具调用统计行。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolUsageRow {
    pub name: String,
    pub total: i64,
    pub failed: i64,
    pub duration_ms: i64,
}

/// Subagents 子代理树统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubagentUsageSummary {
    pub total_agents: i64,
    pub running: i64,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub tool_calls: i64,
    pub failed_tool_calls: i64,
    pub usage: UsageBreakdownRow,
}

/// BTW 支线问答统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BtwUsageSummary {
    pub threads: i64,
    pub batches: i64,
    pub recipients: i64,
    pub failed_recipients: i64,
    pub usage: UsageBreakdownRow,
}

/// External（Hybrid ACP 外部 Agent）运行统计汇总。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalProviderRow {
    pub provider: String,
    pub total: i64,
    pub running: i64,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub duration_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalUsageSummary {
    pub total_runs: i64,
    pub running: i64,
    pub completed: i64,
    pub failed: i64,
    pub cancelled: i64,
    pub duration_ms: i64,
    pub by_provider: Vec<ExternalProviderRow>,
}

/// `/usage` 卡片完整快照数据（写入 `agent_message_usage.payload_json`）。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionUsageSnapshot {
    /// 主会话对话轮数（user/assistant 成对轮次，按 distinct turn_index 统计）。
    pub turns: i64,
    /// 主会话消息总数（user + assistant）。
    pub messages: i64,
    /// 整棵会话树（主会话 + Subagents）工具调用总数与失败数。
    pub total_tool_calls: i64,
    pub failed_tool_calls: i64,
    /// 整棵会话树（Main + Subagents + BTW）累计 LLM 请求、Token、花费与耗时。
    pub total: UsageBreakdownRow,
    /// 主会话当前上下文窗口快照（由 TUI 内存 `ChatStatus` 传入；无则 None）。
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
    /// 主会话本身（不含 Subagents / BTW）消耗。
    pub main: UsageBreakdownRow,
    /// 派生 Subagents 树消耗。
    pub subagents: SubagentUsageSummary,
    /// 派生 BTW 支线消耗。
    pub btw: BtwUsageSummary,
    /// Hybrid External ACP 外部代理运行统计（无本地 API 账单）。
    pub external: ExternalUsageSummary,
    /// 折叠明细：按模型汇总（降序按花费/总 token 排序）。
    pub by_model: Vec<UsageBreakdownRow>,
    /// 折叠明细：按用途汇总（chat / subagent / btw / compaction / recap / title）。
    pub by_scope: Vec<UsageBreakdownRow>,
    /// 折叠明细：Top 8 工具调用分布。
    pub top_tools: Vec<ToolUsageRow>,
}
```

#### 4.2.2 缓存命中率与花费口径（统一与 Web 看板一致）

- **单条/聚合缓存命中率**：
  ```rust
  pub fn cache_hit_percent(input_tokens: i64, cache_read_tokens: i64) -> Option<f64> {
      if input_tokens <= 0 {
          return None;
      }
      let pct = (cache_read_tokens.max(0) as f64 / input_tokens as f64) * 100.0;
      Some(pct.clamp(0.0, 100.0))
  }
  ```
- **Fresh Input**：`fresh_input = (input_tokens - cache_read_tokens - cache_write_tokens).max(0)`（与 `assets/usage_charts.js:107-113` 及 `src/db/usage/mod.rs` 完全一致）。
- **花费展示规则**：
  - `priced_requests == 0` → `unpriced`；
  - `0 < priced_requests < requests` → `$0.1842 (partial)`；
  - `priced_requests == requests` → `$0.1842`（金额 < `$0.01` 显示 4 位小数，≥ `$0.01` 显示 4 位或 ≥ `$1.00` 显示 2 位，清晰无误导）。

#### 4.2.3 关键 SQL 查询逻辑

1. **递归查出整棵 Subagent 子会话树**：
   ```sql
   WITH RECURSIVE sub_tree(child_session_id, status) AS (
       SELECT child_session_id, status
       FROM agent_subagent
       WHERE parent_session_id = ?1
       UNION ALL
       SELECT a.child_session_id, a.status
       FROM agent_subagent a
       JOIN sub_tree t ON a.parent_session_id = t.child_session_id
   )
   SELECT child_session_id, status FROM sub_tree;
   ```
2. **查出本会话关联的 BTW 线程、批次与收件人**：
   ```sql
   SELECT t.child_session_id,
          (SELECT COUNT(*) FROM agent_btw_batch b WHERE b.thread_id = t.external_id) AS batches,
          (SELECT COUNT(*) FROM agent_btw_recipient r
           JOIN agent_btw_batch b ON b.external_id = r.batch_id
           WHERE b.thread_id = t.external_id) AS recipients,
          (SELECT COUNT(*) FROM agent_btw_recipient r
           JOIN agent_btw_batch b ON b.external_id = r.batch_id
           WHERE b.thread_id = t.external_id AND r.status = 'failed') AS failed_recipients
   FROM agent_btw_thread t
   WHERE t.parent_session_id = ?1;
   ```
3. **查出 External（Hybrid ACP）运行记录**：
   ```sql
   SELECT provider, status,
          MAX(0, COALESCE(completed_at_ms, updated_at_ms) - created_at_ms) AS dur_ms
   FROM agent_external_run
   WHERE workspace_id = ?1 AND parent_session_id = ?2;
   ```
4. **批量聚合 `usage_log`**（对 `[main_session_id] ∪ subagent_child_ids ∪ btw_child_ids` 一次性查出按 `(session_id, purpose, model)` 分组的汇总，再在 Rust 内存中精准归类到 `total` / `main` / `subagents.usage` / `btw.usage` / `by_model` / `by_scope`，避免 N+1 查询！）：
   ```sql
   SELECT session_id, purpose, model,
          COUNT(*) AS requests,
          COALESCE(SUM(input_tokens), 0) AS input_tokens,
          COALESCE(SUM(output_tokens), 0) AS output_tokens,
          COALESCE(SUM(cache_read_tokens), 0) AS cache_read_tokens,
          COALESCE(SUM(cache_write_tokens), 0) AS cache_write_tokens,
          SUM(total_cost_usd) AS total_cost_usd,
          SUM(CASE WHEN total_cost_usd IS NOT NULL THEN 1 ELSE 0 END) AS priced_requests,
          COALESCE(SUM(COALESCE(duration_ms, 0)), 0) AS duration_ms
   FROM usage_log
   WHERE session_id IN (?1, ?2, ...)
   GROUP BY session_id, purpose, model;
   ```
5. **批量聚合 `agent_tool_call`**（对 `[main_session_id] ∪ subagent_child_ids` 分组）：
   ```sql
   SELECT session_id, name,
          COUNT(*) AS total,
          SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS failed,
          COALESCE(SUM(COALESCE(duration_ms, 0)), 0) AS duration_ms
   FROM agent_tool_call
   WHERE session_id IN (?1, ?2, ...)
   GROUP BY session_id, name;
   ```
6. **在聚合前顺带检查一次 `pricing`**：若存在无单价但当前配置已有单价的历史记录，可选直接以落库记录为准（不写库，保证 `/usage` 聚合只读且极快 < 2ms）。

### 4.3 `◆ Usage` 系统事件卡排版与渲染（`src/ui/main_content/lx/history/usage.rs`）

复用 `SystemCard::new_with_preview(width, header, fixed, content, expanded, USAGE_PREVIEW_ROWS)`（`USAGE_PREVIEW_ROWS = 5`），视觉对齐 `◆ Recap` / `◆ Model switched`，全部文案英文，且树与折叠明细统一采用思考块同款压暗 Markdown 渲染（`super::tool::muted_markdown_lines`）：

```text
◆ Usage · 16:42 · $0.4218
  ├─ Session 8 turns · 34 tools (2 failed) · 22 reqs · 1m 48s
  │  Context 42.5k / 200k (21%) · Cache 75.3% hit · Cost $0.4218
  │  Tokens 312.4k total · in 284.1k (58.2k fresh, 214.0k cached, 11.9k write) · out 28.3k
  └─ By Model
     ┌─────────────────┬──────┬────────┬───────┬─────────┐
     │ Model           │ Reqs │ Tokens │ Cache │ Cost    │
     ...
     … N more lines
```

**细节规则**：
1. **标题行（`header`）**：`◆ Usage · <HH:MM> · <cost>`。
2. **唯一 `├─` 块（`fixed`，无表格，压暗 Markdown）**：
   - 第 1 行：`**Session** \`<N>\` turns · \`<M>\` tools[( (<F> failed))] · \`<R>\` reqs · \`<dur>\``
   - 第 2 行：`**Context** \`<used>\` / \`<limit>\` (\`<pct>%\`) · **Cache** \`<pct>%\` hit · **Cost** \`<cost>\``（无上下文时省略 Context 段）
   - 第 3 行：`**Tokens** \`<total>\` total · in \`<in>\` (\`<fresh>\` fresh, \`<cr>\` cached, \`<cw>\` write) · out \`<out>\``
3. **唯一 `└─` 块（`content`，多张独立 Markdown 表格，压暗 Markdown，默认预览前 5 行）**：
   - `### Agents`（当存在 Subagents / BTW / External 时显示）：`| Agent | Count | Activity | Usage |`
   - `### By Model`：`| Model | Reqs | Tokens | Cache | Cost |`
   - `### By Scope`：`| Scope | Reqs | Tokens | Cost |`（含 Main chat / Subagents / BTW / Compaction / Recap / Title 及 External 各 provider 运行状态明细）
   - `### Top Tools`：`| Tool | Calls | Failed | Duration |`
   - 若以上四张表格均为空且 `inner_width >= 21`，回退为 `| Metric | Value |` 提示 `No detailed usage records yet`；窄窗格（`inner_width < 21`）降级为紧凑无边框列表避免表格撕裂。
4. **点击折叠 & 缓存签名**：
   - `BlockSource::Usage { message_index: usize }`、`CardKind::Usage`、`CardTarget::Usage { message_id: String }`；
   - 复用 `LxChat::detail_expanded`（key `(message_id, "usage", CardSection::Body)`）记录展开态；
   - `src/ui/main_content/lx/history/cache/block_signature.rs` 与 `signature.rs` 纳入 `SessionUsageSnapshot` 全字段与展开态哈希，保证刷新/展开/撤回立即触发渲染缓存失效。

### 4.4 `/usage` 命令执行与 `/rewind` 撤回全链路

1. **命令注册**（`src/app/state/lx/slash.rs`）：
   - `SlashCommand::Usage` 加入 `ALL`（位于 `Recap` 之后）；不加入 `AI_WEB_ALL` / `RIGHT_WEB_ALL` / OpenClaw 列表；
   - `name()` = `"usage"`，`aliases()` = `&["cost", "stats"]`，`description()` = `text::LX_USAGE_COMMAND_DESC`（`"Show current session usage & cost"`）。
2. **命令触发**（`src/app/update/chat/usage.rs`）：
   - 校验当前 `PaneView::Lx` 且 `entry` 为 `LxEntry::Native | LxEntry::Hybrid`；
   - 取 `session_id` 与当前消息列表中最新一条已落库消息的 `(message_id, turn_index, sequence)`；
   - 若无 `session_id` 或没有任何已落库消息，调用 `show_lx_toast(state, pane, Toast::info(text::LX_USAGE_EMPTY))`（`"No usage data in current session yet"`）直接返回；
   - 入队 `Effect::RequestUsageSnapshot { pane, workspace, session_id, message_id, end_turn, end_sequence, context_tokens, context_limit }`（不阻塞、流式生成中同样允许）。
3. **事件层执行**（`src/event/chat/usage.rs`）：
   - `persistence.commit_usage_card(...)` 在单事务中先执行 `aggregate_session_usage`，再 UPSERT 写入 `agent_message_usage`（按 `message_id UNIQUE` 更新，不占 sequence、不递增 revision，与 `commit_recap` 完全同语义）；
   - 回投更新所有绑定同一 `session_id` 的窗格 `lx.usage_cards.insert(card)`，并滚到底部（若当前锚定在底部）。
4. **`/rewind` 撤回集成**（`src/app/state/lx/rewind.rs` + `src/app/update/chat/rewind.rs` + `src/event/chat/rewind.rs`）：
   - `RewindAction` 新增 `DeleteUsage`（显示文案 `"Delete usage"`）；
   - `RewindTargetKind` 新增 `Usage`；
   - `RewindPanel::for_usage()` 构造两项动作 `[RewindAction::DeleteUsage, RewindAction::Cancel]`；
   - `select_latest()` 在 `Turn / Compact / ModelSwitch / Recap / Usage` 五类中按 `sequence`（同 `sequence` 时按 `created_at_ms` 较新者优先，避免同一条消息同时挂了 Recap 和 Usage 时顺序不确定！）取最新目标；
   - 用户确认 `DeleteUsage` → 推 `Effect::DeleteUsageCard(UsageDeleteRequest)` → `persistence.delete_usage_card(...)` 校验 `expected_revision`、删除 `agent_message_usage` 行、递增 `agent_session.revision`、写 `agent_rewind_operation(action = 'delete_usage', phase = 'committed')` → 重新加载并同步所有同会话窗格 `usage_cards` → 窗格内弹 toast `text::LX_USAGE_REWOUND`（`"Usage card removed"`）。
   - 加载会话（`load_chat_session_into_pane`）与普通轮次 `/rewind` 重载时，同步调用 `load_usage_cards` 恢复卡片（且普通轮次删除消息时，外键 `ON DELETE CASCADE` 自动级联删除挂在该消息上的 usage 卡片！）。

---

## 5. Phase 3 详细设计：左侧栏 Agents Git Worktree 绑定与自动记录

### 5.1 数据模型与持久化

1. **内存结构**（`src/app/state/pane.rs`）：

```rust
/// 绑定到侧栏终端 Agent 的 Git Worktree 记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWorktreeBinding {
    /// 规范化后的 worktree 目录绝对路径（canonicalized）。
    pub path: PathBuf,
    /// 展示用分支短名（原始分支名，不含 `refs/heads/`；游离 HEAD 为 None）。
    pub branch: Option<String>,
    /// true 表示用户手动绑定（自动探测不会覆盖手动绑定，除非该路径已被删除）。
    pub manual: bool,
}

impl AgentWorktreeBinding {
    /// 侧栏第 3 行显示名称：优先去 `worktree/` 前缀的短分支名，游离 HEAD 回退目录末段名。
    pub fn display_name(&self) -> String {
        if let Some(branch) = self.branch.as_deref().filter(|b| !b.is_empty()) {
            return branch.strip_prefix("worktree/").unwrap_or(branch).to_string();
        }
        self.path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.path.display().to_string())
    }
}
```

   在 `Pane` 上新增三个字段：
   - `pub terminal_agent_worktree: Option<(AgentKind, AgentWorktreeBinding)>`（持久化绑定，随 `workspace_agent` 落库与恢复）；
   - `pub terminal_agent_cwd: Option<PathBuf>`（纯内存，实时前台 Agent 进程 `process_cwd(pid)` 最新值）；
   - `pub terminal_session_cwd: Option<PathBuf>`（纯内存，后台从各 CLI 会话源补采的目录；与 `terminal_agent_cwd` 拆分防 1.5s 乒乓覆写，并在会话切换/解绑/退出/快重启/原地重开时同步清空）。
   - `SidebarAgentEntry` 保持 `Copy` 不变；`AgentListItem`（`src/ui/left_panel/agents.rs`）新增 `pub worktree: Option<String>`。

2. **持久化**（`src/db/workspace_layout.rs` + `src/app/state/workspace_layout.rs`）：
   - `PersistedAgent` 新增 `worktree_path: Option<String>`、`worktree_branch: Option<String>`、`worktree_manual: bool`；
   - `Workspace::to_persisted_layout()` 同步序列化 `pane.terminal_agent_worktree`；
   - `restore_workspace_layout()` 恢复时仅当 `Path::new(&path).is_dir()` 才写入 `pane.terminal_agent_worktree`（目录已删则静默丢弃不挂幽灵标签），且**不改变** `PendingAgentLaunch` 启动目录（按 D4）。

### 5.2 多信号自动探测与保守归属算法（`src/event/agent_worktree.rs` + `src/app/update/agent_worktree.rs`）

#### 5.2.1 信号采集（全后台/非阻塞）

| 信号源 | 采集时机与路径 | 说明 |
|---|---|---|
| **前台进程 cwd** | `src/event/session.rs` `poll_active_agents_with_tracker` | 拿到 `ForegroundProcess { pid, .. }` 后调用 `platform::process_cwd(pid)`，写入 `pane.terminal_agent_cwd` |
| **外层 Shell cwd** | 已有 `poll_process_cwds` | 写入 `pane.cwd`（若 Agent 退回 shell 或由 shell `cd` 进入 worktree） |
| **各 CLI 会话源目录** | `src/event/agent_worktree.rs`（复用 `agent_session` 1.5s 周期） | 按 `kind` 采集已绑定会话的最新工作目录：<br>• `Lx`：查 lx DB `agent_session.cwd`（若非空）<br>• `OpenCode`：查只读 `~/.local/share/opencode/opencode.db` `session_v2.directory`（含 `session` v1 回退）<br>• `Claude`：读 `~/.claude/sessions/<pid>.json` 的 `cwd` 字段<br>• `Codex`：读已匹配 rollout jsonl 的 `cwd` 字段 |
| **主仓库跨 linked worktree 外部会话发现** | `src/agent_session/discovery.rs` + `src/db/external_agents.rs` + `src/event/agent_session.rs` | • **主 checkout 扩展、子 worktree 隔离**：非 bare 主仓库发现外部 CLI（OpenCode / Codex / Claude / Antigravity）会话时，同时纳入同仓库存活 linked worktree 及其子目录（含 Claude 子目录 `.jsonl` 按 `cwd` 校验），自动追踪与手动 `Bind session` 共用口径；子 worktree 工作区保持自身目录独立隔离。<br>• **防跨区抢占与单轮 git 缓存**：后台同步按唯一目录缓存 `resolve_git_worktree_scope`，优先调度 linked worktree 分组并同步 `claimed_by_kind`，且主仓库自动同步排除已被同 `kind` 独立子工作区占用的 linked worktree。<br>• **截断 OSC 标题匹配**（`src/agent_session/matcher.rs`）：Level 2 仅对 `osc_norm` 剥离尾部省略号（`…` / `...`）并支持 CJK 显示列宽 `>= 12` 前缀匹配，避免 OpenCode 超 40 字符截断标题断链。 |
| **周期 / 跃迁 / 新 worktree 信号 Git 刷新** | `src/event/git.rs` + `src/app/update/agent_worktree.rs` | • 已打开 git 仓库按 **5s** 周期及 `Working → Idle` / `FocusGained` / 切工作区（1s 去抖）触发 `request_git_refresh`；<br>• `apply_agent_cwd_signal` 收到偏离当前 checkout（排除 `repo_root` 及无 `.git` 边界的普通子目录）且尚未命中缓存的信号时立即触发 `request_git_refresh`；<br>• `GitRefreshMonitor::pump_requests_with` 在目标 `repo_root` 已处于既有在途刷新时将外部请求登记进 `pending_urgent`，待在途完成后立刻补刷不丢事件。 |

#### 5.2.2 路径归位与自动归属仲裁规则（严格确定性）

定义路径匹配纯函数 `match_linked_worktree(candidate: &Path, repo_root: &Path, entries: &[git::WorktreeEntry]) -> Option<&git::WorktreeEntry>`：
- 将 `candidate` 与 `repo_root` 均 canonicalize；
- 在 `entries` 中筛选 `!entry.is_bare && entry.path != canonical_repo_root`（只匹配 **linked worktree**，主 checkout 本身不触发绑定）；
- 若 `canonical_candidate.starts_with(&entry.path)`（取最长前缀匹配，兼容在 worktree 子目录内运行），返回该 `WorktreeEntry`。

当 `apply_git_refresh(state, refresh)` 收到某 `repo_root` 的最新 `entries` 时：
1. **计算增量 diff**：
   - `prev_paths`: 旧 `state.repo_worktrees[repo_root]` 中的所有 linked worktree 路径集合；
   - `curr_paths`: 新 `entries` 中的所有 linked worktree 路径集合；
   - `added`: `curr_paths \ prev_paths`（本次新发现的 worktree）；
   - `removed`: `prev_paths \ curr_paths`（已从仓库删除/prune 的 worktree）。
2. **失效自动清理（按 D4）**：
   - 遍历属于该 `repo_root` 的所有工作区窗格，若某窗格的 `terminal_agent_worktree` 路径在 `removed` 中，或者 `!path.is_dir()`，清除该绑定并置 `workspace.layout_dirty = true`。
   - 若绑定仍在 `entries` 中，同步刷新其 `branch`（用户在 worktree 内切换分支后侧栏第 3 行同步更新！）。
3. **规则 A — 强信号目录命中（所有信号源）**：
   - 对每个工作区中运行中且种类一致、非 `manual` 锁定的 Agent，依次检查 `[terminal_agent_cwd, terminal_session_cwd, extra, pane.cwd]`（实时前台进程 cwd 优先于静态会话元数据 cwd，防 1.5s 乒乓覆写）；
   - 当 `repo_root` 在磁盘上真实存在时，规则 A/B 均过滤掉 `!entry.path.is_dir()` 的已删除未 prune 条目，防止步骤 1 清理后在同帧重绑；
   - 若命中某 linked worktree（且该 worktree 不等于当前工作区自身的 `checkout_path`），直接更新绑定 `manual = false` 并标 `layout_dirty = true`；
   - 仅在从旧会话切换到不同 `session_id`、解绑会话或进程快重启时清除非手动（`!manual`）自动绑定；首次 `None -> Some` 补齐会话绑定时保留规则 B/前台 cwd 既有绑定并清空 `terminal_session_cwd` 以触发新会话目录补采。
4. **规则 B — 新增 worktree 唯一 `Working` 归属**：
   - 对 `added` 中的每一个存活新建 worktree，若尚未被规则 A 命中任何 Agent：
   - 统计同仓库**所有**工作区（含 linked worktree 工作区与已绑定 Agent）中当前处于 `AgentState::Working` 或最近 **10s** 内刚结束 `Working` 的活跃总人数作严格歧义守卫；
   - 仅当全仓库活跃工作 Agent 总数 **恰好等于 1**，且该唯一 Agent 位于主仓库工作区且未绑定时，自动将该新建 worktree 绑定到它并标 `layout_dirty = true`；
   - 若候选集合为 0 或 ≥ 2（多 Agent 并行歧义），**保持未绑定、绝不瞎猜**（并发场景依赖规则 A 强信号精确归属）。

> **为什么避免在 linked worktree 工作区重复显示自身**：如果左侧栏上方已经切进了子工作区 `fix-auth`，里面所有 Agent 天然就在 `fix-auth` 里；只有当 Agent 在主仓库工作区新建/切入 worktree，或从子工作区又另建/切入另一个 worktree，或用户手动 `Bind worktree` 时，第 3 行才显示 `└─ <worktree>`，信息零冗余。

### 5.3 右键菜单与手动绑定弹窗（`src/app/update/menu/agent.rs` + `src/ui/overlay/bind_worktree.rs`）

1. **Agents 条目右键菜单扩充**（遵循 `tui-design-requirements.md` 分组顺序与行内二次确认）：
   - 原有：`New agent` / `Restart` / `Bind session` / `[Unbind session]` / `Edit title` / `[Sync prompt]` / `[Remove title]` / `Close`
   - 在 `Bind session` / `Unbind session` 之后加入：
     - `Bind worktree`（当前工作区为 git 仓库时显示，打开弹窗前顺带触发 `request_git_refresh`）
     - `Unbind worktree`（当前 Agent 已有 worktree 绑定时显示，**行内二次确认** `Confirm unbind worktree`）
     - `Open worktree`（当前 Agent 已有 worktree 绑定时显示，复用 `open_unopened_worktree` / 切到已打开 worktree 逻辑，走 `TrustTrigger::OpenWorktree` 校验）
     - `Copy worktree path`（当前 Agent 已有 worktree 绑定时显示，复制绑定路径到剪贴板并全局提示）
2. **手动 `Bind worktree` 居中单选弹窗**（`Overlay::BindWorktree(BindWorktreeDialog)`，`src/app/overlay/bind_worktree.rs` + `src/ui/overlay/bind_worktree.rs`）：
   - 样式完全对齐 `NewAgentDialog` / `BindSessionDialog`（直角边框、透明底、标题 `Bind worktree · <agent>`、顶部单行搜索框 `search worktrees`、`─` 分割线、列表项第 1 行含分支名与右对齐强调色 `(bound)` 标记、第 2 行展示相对路径或 `~/` 缩写路径、右缘滚动条 `▐`、呼吸空行、底部胶囊按钮 ` ↵ bind ` / ` esc cancel `，初选自动高亮当前已绑定 worktree）；
   - 列表数据源：`state.repo_worktrees[repo_root]` 中的全部非 bare linked worktree（空时显示 `No linked git worktrees found` 且 `bind` 按钮置灰禁用）；
   - 确认后写入 `pane.terminal_agent_worktree = Some((kind, AgentWorktreeBinding { path, branch, manual: true }))`，标 `layout_dirty = true`，关闭弹窗后在左侧栏按全局 toast 规范弹出 `Worktree bound`（`anchor: None`，符合 `AGENTS.md` 左侧栏无独立容器槽规则）。

### 5.4 左侧栏 Agents 2 / 3 行混排渲染与几何重构（`src/ui/left_panel/agents.rs`）

#### 5.4.1 精确视觉格式

**未绑定 worktree（保持原 2 行）**：
```text
❯ ○ lx-native              [T2 P1]
  └─ fix sidebar layout        [⇄]
```

**已绑定 worktree（展开为 3 行，严格对齐需求格式）**：
```text
❯ ○ lx-native              [T2 P1]
  ├─ fix sidebar layout        [⇄]
  └─ wt: feat/agent-worktree
```

- 第 2 行前缀：未绑定用 `text::agent::TREE_LEAF`（`"  └─ "`）；已绑定用 `text::agent::TREE_BRANCH`（`"  ├─ "`，同样 5 列宽度，与第 3 行 `"  └─ "` 垂直对齐）。
- 第 3 行：`Span::styled("  └─ ", style::muted().patch(highlight))` + `Span::styled("wt: ", style::muted().patch(highlight))` + `Span::styled(clipped_worktree, highlight.patch(style::workspace_worktree()))` + 右侧空格补齐（确保整行 hover 反显完整覆盖 3 行）。

#### 5.4.2 可变行高几何引擎（关键代码）

**核心变更**：原 `state.agent_scroll` 按“条目索引”计数，混排 2/3 行时如果仍按条目索引给 `ratatui::widgets::List`，底部可能出现半截 1 行的残缺条目；改为**按视觉行（row）精确定位，且保证只渲染完整放得下的条目（或以条目为滚轮步进、以条目视觉行累计精确计算视口）**：

```rust
/// 单条 Agent 占用的视觉行数：无 worktree 绑定占 2 行，有绑定占 3 行。
#[inline]
pub fn agent_item_height(has_worktree: bool) -> usize {
    if has_worktree { 3 } else { 2 }
}

/// 可见窗口内的一条 Agent 布局切片（相对 list 内容区顶部 y 的行偏移）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VisibleAgentSlot {
    /// 在 `agent_items(state)` 中的条目下标。
    pub index: usize,
    /// 相对 `list.y` 的起始行偏移。
    pub y_offset: u16,
    /// 该条目占用的行数（2 或 3）。
    pub height: u16,
}

/// 计算从 `state.agent_scroll`（条目下标）开始，能在 `list_height` 内完整放下的所有条目。
///
/// 不变式：
/// 1. 绝不渲染残缺条目（剩余行数 < 下一条高度时停止，底部留空不命中）；
/// 2. 至少保留对滚动边界的稳定计算：`max_agent_scroll` 找到最靠后的起始条目，
///    使从该条目起到末尾的总行高 <= `list_height`。
pub fn visible_agent_slots(
    heights: &[usize],
    scroll_item: usize,
    list_height: usize,
) -> Vec<VisibleAgentSlot> {
    let mut slots = Vec::new();
    if heights.is_empty() || list_height < 2 {
        return slots;
    }
    let start = scroll_item.min(heights.len().saturating_sub(1));
    let mut used = 0usize;
    for (index, &h) in heights.iter().enumerate().skip(start) {
        if used + h > list_height {
            break;
        }
        slots.push(VisibleAgentSlot {
            index,
            y_offset: u16::try_from(used).unwrap_or(u16::MAX),
            height: u16::try_from(h).unwrap_or(u16::MAX),
        });
        used += h;
    }
    slots
}

/// 计算允许的最大条目滚动起点（保证末项可完整露底且不留大片多余空白）。
pub fn max_agent_scroll(heights: &[usize], list_height: usize) -> usize {
    if heights.is_empty() || list_height < 2 {
        return 0;
    }
    let mut suffix = 0usize;
    let mut start = heights.len();
    for (index, &h) in heights.iter().enumerate().rev() {
        if suffix + h > list_height {
            break;
        }
        suffix += h;
        start = index;
    }
    // 极端情况：单条高度本身 > list_height 时钳在最后一条之前的安全位置。
    start.min(heights.len().saturating_sub(1))
}
```

基于 `visible_agent_slots`：
- **渲染**：直接从 `slots` 对应的条目构建 `ListItem`（偏移恒为 0，因为切片已从 `scroll_item` 起截断，绝不会切出半截条目！）；
- **条目命中 `agent_item_index_at`**：找到满足 `rel_row >= slot.y_offset && rel_row < slot.y_offset + slot.height` 的 `slot.index`；2 行条目的 0/1 行与 3 行条目的 0/1/2 行全部精确命中同一条目，底部留白不命中；
- **`[⇄]` 命中 `agent_sync_rects`**：恒位于 `list.y + slot.y_offset + 1`（无论是 2 行还是 3 行，标题与 `[⇄]` 始终在条目的第 2 行！）；
- **滚动条**：`total = heights.iter().sum()`，`visible = slots.iter().map(|s| usize::from(s.height)).sum()`，`offset = heights[..start].iter().sum()`，当 `total > list_height` 时显示，滑块比例精确反映视觉高度。
- **向下兼容**：当全部条目都没有 worktree 绑定时（`heights` 全为 2），`visible_agent_slots` 与原 `height / 2` 的每一像素行为 **100% 等价**！

---

## 6. 数据库迁移统一规划（`SCHEMA_VERSION`: 46 → 47）与回滚方案

### 6.1 为什么合并为单一 v47

当前 `src/db/mod.rs:43` 为 `SCHEMA_VERSION = 46`。本次只有两处纯增量 DDL（新建 `agent_message_usage` 表 + `workspace_agent` 追加 3 个可空/带默认值列），不涉及任何旧表重建（无需关闭外键或 `DROP TABLE`），合并进单一幂等事务 `migrate_v47_worktree_and_usage` 最干净、零数据丢失风险。

### 6.2 `src/db/migration/schema/v47_worktree_and_usage.rs` DDL

```sql
-- 1. /usage 内联卡片持久化表（语义对齐 agent_message_recap）
CREATE TABLE IF NOT EXISTS agent_message_usage (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    external_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES agent_session(external_id) ON DELETE CASCADE,
    message_id TEXT NOT NULL UNIQUE REFERENCES agent_message(external_id) ON DELETE CASCADE,
    payload_json TEXT NOT NULL,
    end_turn INTEGER NOT NULL CHECK (end_turn >= 0),
    end_sequence INTEGER NOT NULL CHECK (end_sequence >= 0),
    created_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_agent_message_usage_session
    ON agent_message_usage(session_id, created_at_ms ASC, id ASC);
```

`workspace_agent` 列变更（在 `migrate_v47_worktree_and_usage` 中逐列 `column_exists` 幂等判断后执行）：
```sql
ALTER TABLE workspace_agent ADD COLUMN worktree_path TEXT;
ALTER TABLE workspace_agent ADD COLUMN worktree_branch TEXT;
ALTER TABLE workspace_agent ADD COLUMN worktree_manual INTEGER NOT NULL DEFAULT 0;
```

### 6.3 迁移验证与回滚

- 合并前检查 `src/db/mod.rs` 的 `SCHEMA_VERSION` 仍为 46（若被其他分支占用则顺延至 48）。
- 单元测试覆盖：`v46 → v47` 升级、重复打开幂等性、删除消息时 `agent_message_usage` 外键级联删除、删除工作区时 `workspace_agent` 级联删除、`PRAGMA integrity_check` 与外键零违例。
- 真实开发库迁移前，按项目 `AGENTS.md` 备份 `~/.lx-t-dev/db/lx.db` 至 `~/.lx-t-dev/db/lx.db.v46.bak`。

---

## 7. 风险矩阵、不变量与验证方案

### 7.1 风险与缓解

| 风险 | 影响 | 缓解措施 |
|---|---|---|
| **PTY 进程组强杀误杀复用 PID** | 杀错无关进程 | 仅在 `process_start_time(pid) == child_start_time` 或 `process_group_has_members(pid)` 成立时才发组信号；无 `start_time` 时退回 `child.kill()`。 |
| **孤立 MCP 回收与刚打开同仓库 worktree 竞态** | 误关正在使用的 MCP | `active_roots` 统一按 `repo_root`（canonicalized）去重计算，且仅当旧工作区已从 `state.workspaces` 移除后才生成列表。 |
| **`/usage` 卡片与 `/recap` 挂在同一条消息上时 `/rewind` 选错顺序** | 撤销了早一条卡片 | `select_latest()` 在 `sequence` 相同时按 `created_at_ms` 倒序比较，后生成的卡片优先被 `/rewind` 命中。 |
| **外部 CLI worktree 路径规范化差异（macOS `/tmp` vs `/private/tmp`）** | 匹配失败或误判失效 | 所有 worktree 路径入库前与比较前统一走 `canonicalize`（已删尾段回退规范化最长存活祖先并保留 Windows 盘符根 `\`）。 |
| **新建 worktree 落在 5s 缓存空窗或撞上在途 git 刷新** | 自动绑定延迟或漏触发 | `apply_agent_cwd_signal` 对有效偏离目录立即 `request_git_refresh`，且 `GitRefreshMonitor::pump_requests_with` 对既有在途键转入 `pending_urgent` 待完成后补刷。 |
| **主仓库汇总 linked worktree 会话时与已打开子工作区发生 Level 3 抢占** | 跨工作区会话串号 | 单轮后台同步先解析并缓存 `resolve_git_worktree_scope`，子工作区优先匹配、同步 `claimed_by_kind`，且主仓库排除已被同 `kind` 子工作区占用的 worktree 目录。 |
| **生产代码突破 1000 行上限** | 违反项目红线 | 严守 §0.4 拆分规划，实施完后执行 `wc -l` 核验每个改动文件 ≤ 1000 行。 |

### 7.2 关键不变量

1. **TUI 纯英文可见文案**：所有新提示词、菜单项、弹窗标题、toast、卡片文案全部英文且集中定义在 `src/ui/text.rs` / `src/ui/text/workspace.rs`。
2. **`ui/` 纯只读、`app/` 无 IO**：git 探测、DB 聚合、进程组清理全部在 `src/event/` 与 `src/db/` 中执行。
3. **工具与系统卡折叠风格统一**：`◆ Usage` 折叠明细区走 `muted_markdown_lines`，不恢复为 `style::text()`。
4. **lx toast 归属**：`/usage` 空会话与撤回反馈走 `show_lx_toast`（显示在 lx 窗格内）；`BindWorktree` 弹窗（由左侧栏打开）关闭后走 `show_toast_at(..., None, ...)` 全局顶中显示。
5. **终端退出恢复顺序不动**：`src/tui/` 的关闭鼠标 → drain → 离备用屏 → `disable_raw_mode` 顺序保持原样并跑通 `tui::tests`。

### 7.3 分阶段精确验证

每个阶段完成后执行受影响模块的精确 `cargo test <module>`，全部完成后执行全量检查：
```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
TUI 视觉效果（2/3 行混排、`◆ Usage` 卡片折叠/展开、`Bind worktree` 弹窗）由用户通过 `cargo run` 最终确认。
