# 左侧 Agents 会话隔离、lx `/cd` 与 `@` 面板解耦、统一 Git 自动刷新与编辑区下划线去斜体：实施任务清单

> 状态：**已完成 Phase 1–7（含 `review.md` P0–P3 全部修复，待用户确认是否合并至 `dev`）**
> 对应设计：`docs/feature/agent-session-git-refresh-cd-mention-and-md-underscore/design.md`
> 执行原则：用户审核确认后按 Phase 推进；互不耦合的 Phase/任务并行委派 subagent（最大并行 3 个，按复杂度选用 `simple-task` / `complex-task`）；每个子任务先补复现/契约测试再改实现；每 Phase 做受影响模块精确校验，最后全量运行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings`、`cargo test`。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
| --- | --- | --- | --- |
| Phase 1 | 需求四：编辑区 Markdown 移除 `_…_` 斜体与 `__…__` 粗体 | 无 | `simple-task`（可与 Phase 2、Phase 3 并行） |
| Phase 2 | 需求一：左侧 Agents 新建会话串号修复（`lx` + 外部 CLI Agent） | 无 | `complex-task`（可与 Phase 1、Phase 3 并行） |
| Phase 3 | 需求二：`lx` Agent 自切目录与 `/cd` 对 `@` 面板及发送引用解耦 | 无 | `complex-task`（可与 Phase 1、Phase 2 并行） |
| Phase 4 | 需求三：抽取统一 `GitRefreshMonitor` + 广播式 `apply_git_refresh`（含清理 `PromptWorktreeListed` 与 `AgentWorktreeMonitor` git 重复逻辑） | Phase 2（共享 `event/mod.rs` 与 `event/dispatch.rs`，串行合并避免冲突） | `complex-task` |
| Phase 5 | 规范文档同步、全量校验门禁与回归收尾 | Phase 1–4 | 主 Agent 执行 |
| Phase 6 | 补充需求五 & 六：Agent 退出清理、退出保留态 `exited` 脱敏与菜单收敛（D5 / D6） | Phase 5 | 主 Agent 执行（已完成） |
| Phase 7 | 代码审查（`review.md`）P0–P3 缺陷修复、文档同步与最终校验 | Phase 6 | 3 路 `complex-task` 并行修复 + 主 Agent 校验 |

> 说明：Phase 1 / 2 / 3 触及的文件集合基本无重叠（仅 `src/event/mod.rs` / `src/event/dispatch.rs` 留在 Phase 4 集中整理），可在确认后第一批并行启动 3 个 subagent 推进 Phase 1、2、3，完成后立即执行 Phase 4，最后 Phase 5 收尾。

---

## Phase 1：编辑区 Markdown 移除 `_…_` 与 `__…__`（需求四）

### T1.1 调整 `src/ui/markdown.rs` 行内强调规则
- **目标文件**：`src/ui/markdown.rs`
- **具体修改**：
  1. `strong_delimiter(rest: &str)`：移除 `else if rest.starts_with("__") { Some("__") }` 分支，仅保留 `"**"`。
  2. `emphasis_delimiter(rest: &str)`：移除 `'_'` 判定，仅保留单个 `'*'`（且排除 `"**"`）。
  3. 确认 `is_rule` 保持不变（`---` / `***` / `___` 水平线不受影响）。
  4. 确认 `src/ui/markdown_render/inline.rs` 不做任何改动。

### T1.2 更新与补充单元测试
- **目标文件**：
  - `src/ui/markdown/tests.rs`
  - 检查并同步 `src/ui/main_content/lx/input/tests.rs`、`src/ui/right_panel/prompt/` 下如有断言 `_…_` / `__…__` 高亮的测试
- **新增/更新断言**：
  1. `kinds("_i_")` 为空、`kinds("file_version in read_versions")` 为空、`kinds("text_with_underscores")` 为空；
  2. `kinds("__bold__")` 为空、`kinds("compare __init__ and __main__")` 为空；
  3. `kinds("*i*")` 仍产出 `[Marker("*"), Emphasis("i"), Marker("*")]`；
  4. `kinds("**b**")` 仍产出 `[Marker("**"), Strong("b"), Marker("**")]`；
  5. `kinds("___")` 仍产出 `[Marker("___")]`（水平线保留）；
  6. 在 `lx` 输入框与 `prompt` 渲染层测试中验证 `file_version in read_versions` 全部字符保持普通正文样式（不含 `Modifier::ITALIC`）。
- **精确校验**：`cargo test --lib ui::markdown`、`cargo test --lib ui::main_content::lx::input`、`cargo test --lib ui::right_panel::prompt`

---

## Phase 2：左侧 Agents 新建会话串号修复（需求一）

### T2.1 收紧 `src/agent_session/matcher.rs` 纯函数匹配契约
- **目标文件**：`src/agent_session/matcher.rs`
- **具体修改**：
  1. `PaneProbeInput` 新增 `pub was_working_since_sync: bool`。
  2. `match_workspace_sessions` 增加入参 `pre_claimed: &HashSet<String>`，初始化 `claimed_sessions = pre_claimed.clone()`。
  3. Level 2（OSC 标题匹配）跳过 `pane.kind == AgentKind::Lx`。
  4. Level 3（活跃时间增量）：
     - 若组内全部为 `AgentKind::Lx`，直接返回 `updates`（绝不走启发式）。
     - 过滤 `unresolved` 时排除 `AgentKind::Lx`、`resolved_panes` 与 `manual`。
     - 取消“空闲 `unassigned` 覆盖 `working`”和“空闲 `focused` / `panes.len() == 1` 兜底”逻辑：
       - `working_now = unresolved.filter(is_working)`；
       - `working_now.len() > 1` → 并发歧义，不绑定且不消费 `last_seen_activity_ts`；
       - `working_now.len() == 1` → 绑定 `working_now[0]`；
       - `working_now.is_empty()` → 看 `active_recent = unresolved.filter(was_working_since_sync)`：仅当 `active_recent.len() == 1` 时绑定，0 个或 >1 个均不绑定且推进 `last_seen_activity_ts`。
     - `newest` 严格跳过 `claimed_sessions` 中已被其他窗格占用的会话。

### T2.2 改造 `src/event/agent_session.rs` 与 `src/event/session.rs`
- **目标文件**：
  - `src/event/agent_session.rs`
  - `src/event/session.rs`
- **具体修改**：
  1. `AgentSessionTracker` 新增 `recently_working: HashSet<PaneId>` 及方法 `mark_working(&mut self, pane_id: PaneId)`；在 `clear_pane` 与 `retain_panes` 中同步清理。
  2. `src/event/session.rs::poll_active_agents_with_tracker`：当检测到运行中窗格 `snap.state == AgentState::Working` 时调用 `tracker.mark_working(id)`。
  3. `src/event/agent_session.rs::maybe_schedule_sync`：
     - 遍历全部工作区的所有窗格（含运行中、`restoring_agent`、`pending_launch`、已退出保留态），按 `(norm_cwd, kind)` 预收集所有已绑定的 `session_id` 到 `pre_claimed`。
     - 对 `AgentKind::Lx`：仅在 `bound_session(Lx).is_none()` 且存在未消费的 `--session` 启动 `argv` 时入组（其余跳过，纯空白新建 `lx` 不进后台匹配）。
     - 对外部 CLI Agent：若当前 `snap.state == AgentState::Working` 调用 `tracker.mark_working(pane_id)`；构造 `PaneProbeInput` 时传入 `was_working_since_sync: tracker.recently_working.contains(&pane_id)`；发起后台同步时清空本轮已入组窗格的 `recently_working`（若仍 `Working` 下一拍会继续置位）。
     - 将对应 `(norm_cwd, kind)` 的 `pre_claimed` 传入 `match_workspace_sessions`。

### T2.3 补充复现与回归测试
- **目标文件**：
  - `src/agent_session/tests.rs`
  - `src/event/tests/agent_menu.rs`（或 `src/event/agent_session.rs` 内测）
- **核心测试用例**：
  1. **复现截图场景**：同工作区 `T1`（`lx` 已绑定 `S1` 且 `Working`）+ 新建 `T2`（`lx` 未绑定、空闲、聚焦），`S1` 活跃时间戳递增 → `T2` 保持未绑定，绝不复用 `S1`。
  2. **空白 `lx` 不走 OSC 标题或时间增量**：即使有旧 `lx` 会话活跃或标题偶然一致，空白 `lx` 不绑定；仅 `OSC 777;lx-session` 或 `--session` `argv` 才绑定。
  3. **外部 Agent 空闲新窗格不抢占**：`T1`（`codex`/`opencode` 正在 `Working` 或刚切新会话）+ 新建 `T2`（未绑定、空闲、聚焦）→ 活跃会话只归属 `T1`，绝不落到 `T2`。
  4. **外部 Agent 单一空闲新窗格不吸走外部会话**：工作区仅有 1 个刚新建的空闲 `codex`/`opencode` 窗格，外部终端更新了同目录旧会话 → 新窗格因从未 `Working` 保持未绑定。
  5. **外部 Agent 短轮次（`<1.5s` `Working → Idle`）仍可绑定**：窗格 `was_working_since_sync == true` 且唯一时，可正常归属其新会话。
  6. **已退出保留窗格的会话受 `pre_claimed` 保护**：已退出保留态窗格绑定着 `S1`，新建同类型窗格绝不复用 `S1`。
- **精确校验**：`cargo test --lib agent_session`、`cargo test --lib event::tests::agent_menu`

---

## Phase 3：`lx` Agent 自切目录与 `/cd` 对 `@` 面板解耦（需求二）

### T3.1 扩展 `LxCwdSwitch` 状态与 `@` 根解析
- **目标文件**：
  - `src/app/state/lx/cwd_switch.rs`
  - `src/app/update/pane/popups.rs`
  - `src/ui/main_content/lx.rs`
- **具体修改**：
  1. `LxCwdSwitch` 新增 `pub mention_cwd: Option<PathBuf>`、`pub startup_cwd: Option<PathBuf>`、`pub fn latest_user_switch_cwd(records: &[CwdSwitchRecord]) -> Option<PathBuf>`；`EMPTY` 与 `reset()` 同步维护。
  2. `lx_mention_root_for_pane` 对 `PaneView::Lx` 改为读取 `pane.lx.cwd_switch.mention_cwd`（不再读取 `active_cwd`）。
  3. `sync_lx_mention_root` 同步更新 `pane.lx.cwd_switch.startup_cwd = state.web_reference_root_for_pane(id)`。
  4. `src/ui/main_content/lx.rs::draw_local_input_top_labels` 改为 `lx.cwd_switch.active_cwd.as_deref().or(lx.cwd_switch.startup_cwd.as_deref()).or_else(|| lx.mention().root())`，防止 Agent 切回启动目录时顶边误显 `mention_cwd`。

### T3.2 区分工具切换与手动 `/cd` 的状态更新、发送解析与生命周期恢复
- **目标文件**：
  - `src/app/update/chat/cwd_switch.rs`
  - `src/app/update/chat/mod.rs`
  - `src/app/update/chat/steer.rs`
  - `src/app/update/chat/slash.rs`
  - `src/event/chat/cwd_switch.rs`
  - `src/db/cwd_switch.rs`（核查 `from_cwd == to_cwd` 落库条件）
  - `src/db/service/chat_load.rs`
  - `src/event/chat/rewind.rs`（或调用 `sync_session_cwd_after_rewind` 的全部位置）
  - `src/event/chat/stream_start.rs`
- **具体修改**：
  1. `apply_session_cwd_switched` 新增 `update_mention: bool`：
     - `event/chat/cwd_switch.rs::commit_tool_move` 传 `false`（仅更新 `active_cwd`，不动 `mention_cwd`）；
     - `event/chat/cwd_switch.rs::finish_manual_cd` 传 `true`（同时更新 `active_cwd` 与 `mention_cwd`）。
  2. `try_send` 与 `steer::try_submit`：`prepare_user_message` 的 `reference_root` 改用 `lx_mention_root_for_pane(state, pane)`（回退 `workspace`）。
  3. `try_submit_cd_command`：空 `/cd` 重置条件改为 `active_cwd.is_some() || mention_cwd.is_some()`。
  4. `finish_manual_cd`：
     - 仅当 `paths_same(&target, &actual_current) && paths_same(&target, &actual_mention)` 时返回 `"Already in ..."`；
     - 若 Agent 已在 `/B` 而用户 `/cd /B`：更新 `mention_cwd` 为 `/B`，并在 `session_id` 存在时确保落库一条 `CwdSwitchSource::User` 记录（若 `db::cwd_switch::record_cwd_switch` 因 `from == to` 跳过写行，按 `source == User` 传入 `from_cwd = actual_mention` 或显式允许写入，使 `/resume` 能正确还原 `mention_cwd`）。
  5. `chat_load.rs::load_chat_session_into_pane` 与 `rewind` 调用点：
     - 用 `LxCwdSwitch::latest_user_switch_cwd(&cwd_switches)` 推算持久化 `mention_cwd`，在 IO 层校验 `.is_dir()` 并规范化，传给状态层（`app/` 保持零 IO）。
  6. `stream_start.rs::validate_pane_active_cwd`：
     - `active_cwd` 失效回退时传 `update_mention = false`；另行检查 `mention_cwd` 若 `!dir.is_dir()` 则清为 `None`。

### T3.3 更新与补充测试
- **目标文件**：
  - `src/app/state/lx/cwd_switch/tests.rs`
  - `src/app/update/chat/tests/cwd_switch.rs`
  - `src/event/chat/tests/cwd_switch/mod.rs`
  - `src/event/chat/tests/cwd_switch_lifecycle.rs`
  - `src/db/service/resume_tests.rs`
- **核心测试用例**：
  1. Agent 调用 `change_directory("/B")` 后：`active_cwd == Some(/B)`、`session_cwd_for_pane == /B`，但 `mention_cwd == None`、`lx_mention_root_for_pane == /A`（启动目录），输入框 `@` 候选保持 `/A`。
  2. 上述状态下用户在输入框发送 `@file_in_a.rs`：`prepare_user_message` 按 `/A` 解析文件附件，同时 Agent turn 的执行 `cwd` 仍是 `/B`。
  3. 用户手动 `/cd /B` 后：`active_cwd == Some(/B)` 且 `mention_cwd == Some(/B)`，`@` 面板切换到 `/B`（包含“Agent 先切 `/B`，用户再 `/cd /B`”的场景，不被 `"Already in"` 拦掉）。
  4. 用户先 `/cd /B`，后 Agent `change_directory(/A)` 回到启动目录：`active_cwd == None`，顶边显示 `/A`（非 `/B`），`@` 面板保持 `/B`；随后用户空 `/cd` 重置回 `/A`。
  5. `/resume` 与 `/rewind` 在包含混合 `User` / `Tool` 切换记录的会话上，准确恢复 `active_cwd`（最新目录）与 `mention_cwd`（最近一次 `User` `/cd` 目录）。
- **精确校验**：`cargo test --lib cwd_switch`、`cargo test --lib resume_tests`

---

## Phase 4：统一 Git 自动刷新管线（需求三）

### T4.1 在 `src/event/git.rs` 实现统一的 `GitRefreshMonitor`
- **目标文件**：
  - `src/event/git.rs`
  - 新增 `src/event/git/tests.rs`（或同层测试模块，若需拆分目录则迁为 `src/event/git/{mod.rs, tests.rs}`）
- **具体修改**：
  1. 实现 `GitRefreshMonitor`：
     - `GIT_AUTO_REFRESH_INTERVAL = Duration::from_secs(5)`（所有已识别 git 仓库按 `repo_root` 去重每 5s 自动刷新）；
     - `GIT_EVENT_DEBOUNCE = Duration::from_secs(1)`（`Working → Idle`、`FocusGained`、切换工作区、展开 worktree、右键菜单、`/gitWorkTree` 触发即时刷新，带 1s 去抖不丢事件）；
     - `inflight: HashSet<PathBuf>` 严格单飞行防并发堆积 + `GitRefreshGuard` Drop 守卫防 panic 泄漏；
     - `on_focus_gained(state, now)`：所有 git 仓库走 1s 去抖即时刷新 + 非 git 工作区补发一次探测（发现 `git init`）；
     - `next_deadline(state)`：返回最早的 5s 周期到期或 1s 去抖补发到期时刻；
     - `tick_and_pump(state, sender, now)`：检测 `Working → Idle` 与激活工作区切换、排入到期周期/补发任务、消费 `state.git_requests` 并在 `spawn_blocking` 执行 `resolve_workspace_git`；
     - `finish_refresh(query_key, result)`：回收 `inflight`。
  2. 为 `AppEvent::GitRefreshed` 增加 `query_key: PathBuf`（或由 `cwd` + `resolved.repo_root` 双键释放，确保与入队键严格一致）。

### T4.2 升级 `src/app/update/worktree.rs::apply_git_refresh` 全链路广播
- **目标文件**：`src/app/update/worktree.rs`
- **具体修改**：
  1. `GitRefresh::Resolved` 落地时：
     - 更新 `state.repo_worktrees[repo_root]`；
     - 对所有已打开工作区：
       - `ws.cwd == Some(cwd)` 直接应用 `resolved.checkout`；
       - 同仓库的其他已打开兄弟工作区（`ws.git.repo_root == repo_root`）：在 `resolved.worktrees` 中按 `same_checkout_path(&entry.path, &ws_git.checkout_path)` 精确匹配对应 entry，同步更新其 `branch`、`main_branch`、`is_linked`（避免只刷主仓库时 linked worktree 分支名过时，同时保证左侧 Workspaces 与右侧 Prompt 底栏实时一致）。
     - 若 `super::prompt_panel_active(state)` 且 `prompt_owner().git.repo_root == repo_root`：将 `worktree_candidates(next_entries)` 写入 `state.prompt.apply_worktree_entries(...)` 并在变化时 `rebuild_worktree_entries()`。
     - 保留既有 `ensure_main_workspace`、`sync_agent_worktrees_on_git_refresh`、`refresh_bind_worktree_dialog`、`todo` scope 同步。
  2. `GitRefresh::Failed` 落地时：保留退避重试逻辑；若当前 `prompt_owner().git.repo_root == cwd` 且 `prompt.worktree_loading()`，调用 `state.prompt.worktree_failed()`。

### T4.3 清理重复路径与事件循环接入
- **目标文件**：
  - `src/event/agent_worktree.rs`（移除 `last_git_refresh_at`、`pending_transition_at`、`was_working`、`maybe_schedule_git_refresh`，专注 `session_cwd_sync`）
  - `src/event/commands.rs`（简化 `pump_prompt_worktree`：先读 `state.repo_worktrees` 缓存立即填充，再调 `update::request_git_refresh(state, &repo)`）
  - `src/event/mod.rs`（实例化 `git_refresh_monitor: git::GitRefreshMonitor`；接入 `next_deadline`、`tick_and_pump`、`on_focus_gained`、`finish_refresh`；删除 `git_inflight` 与 `AppEvent::PromptWorktreeListed`；**严查总行数 ≤ 1000**）
  - `src/event/dispatch.rs`（移除 `git_inflight` 参数与 `PromptWorktreeListed` 分支）
  - `src/event/standalone.rs`（核查 `AppEvent::GitRefreshed` 字段对齐）

### T4.4 单元测试与回归测试
- **目标文件**：
  - `src/event/git/tests.rs`（或 `src/event/git.rs` 测试子模块）
  - `src/app/update/worktree/tests.rs`
  - `src/event/tests/git_worktrees.rs`
  - `src/event/tests/todo.rs`（更新原测试 `worktree_candidates_do_not_resurrect_mention_panel_on_todo` 改用 `GitRefreshed`）
- **核心测试用例**：
  1. 空闲态（无 `Working` Agent）每 5s 自动为已打开 git 仓库发起刷新，同一仓库多个已打开 worktree 严格去重为 1 次查询。
  2. 单飞行保护：在途期间 5s 到点或事件触发不重复 spawn；回投或 Drop 守卫后恢复可调度。
  3. `Working → Idle` 1s 去抖不丢事件（迁移自原 `agent_worktree` 单测）。
  4. `FocusGained` 对 git 仓库走 1s 去抖即时刷新，并对非 git 工作区触发一次复查。
  5. `apply_git_refresh` 刷新主仓库时，同仓库已打开的 linked worktree 的 `branch`/`main_branch` 同步更新（Prompt 底栏同步更新）。
  6. `apply_git_refresh` 自动同步右侧 Prompt 的 `worktree_candidates`（且 Todo 页激活时不复活 Prompt 提及面板）。
- **精确校验**：`cargo test --lib event::git`、`cargo test --lib event::agent_worktree`、`cargo test --lib app::update::worktree`、`cargo test --lib event::tests::git_worktrees`、`cargo test --lib event::tests::todo`

---

## Phase 5：文档同步与全量校验收尾

### T5.1 同步规范文档
- **目标文件**：
  - `docs/standards/tui-design-requirements.md`（同步说明：编辑区仅 `*…*`/`**…**` 高亮；git 元数据统一 5s 自动刷新 + 事件 1s 去抖；`lx` `@` 面板仅跟随 `/cd`；`Agents` 空白新建会话不复用旧会话）
  - 更新 `docs/feature/agent-session-git-refresh-cd-mention-and-md-underscore/design.md` 与 `task.md` 状态

### T5.2 全量校验门禁
```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```
- 核查所有修改的 `.rs` 生产文件行数 ≤ 1000、无新增 `unwrap()`/`expect()`、无新增 `println!`/`eprintln!`、无中文文案泄漏到 TUI 用户界面。

---

## Phase 6：Agent 退出清理与退出保留态脱敏（D5 / D6，已完成）

### T6.1 Agent 退出回到 shell 时清空会话绑定与残留标题（`3bec1998`）
- `src/app/update/pane/runtime.rs`：`update_pane_agent(..., None)` 清空 `terminal_agent_session` 与 `terminal.lx_session_id()`；无手动标题/Prompt 或 worktree 绑定时直接从左侧 `Agents` 移除，仅 worktree 绑定时第二行显示 `(no title)`。
- 同步测试与规范文档：`src/ui/left_panel/tests/agents_lifecycle.rs`、`src/app/update/bind_session/tests.rs`、`src/event/tests/agent_menu.rs`。

### T6.2 退出保留态身份脱敏与菜单收敛（`064f84cd`）
- `src/ui/text/workspace.rs`、`src/ui/left_panel/agents.rs`：新增 `AGENT_EXITED_LABEL = "exited"`，已退出保留项第一行压暗显示 `exited`。
- `src/app/update/pane/runtime.rs`、`src/db/service/layout.rs`：退出及恢复无会话退出项时清空 `terminal_agent_command = None`。
- `src/app/update/menu/agent.rs`：隐藏 `Restart` 与 `Bind session` 并添加运行态守卫。

---

## Phase 7：代码审查（`review.md`）P0–P3 修复与文档收尾

### T7.1 Agents 会话隔离与退出生命周期修复（P0-2、P0-3、P1-1、P1-2、P1-3、P2-1、P2-2、P3-2）
- 修复 `Lx --session` `consumed_argv` 登记、退出重开 `lx` 300ms 内 `OSC 777` 抢跑、Level 3 并发消歧与 `recently_working` 清理时机、手动 `worktree` 迁移、菜单/弹窗标题脱敏与旧库退出项清理、空闲外部 Agent 标题刷新、全局 `pre_claimed` 简化与 `pid_changed`/Level 2 排序细节。

### T7.2 `lx` `/cd` 与 `@` 面板解耦修复（P0-1、P1-4、P2-3、P3-3）
- 修复 `mention_root != active_cwd` 时 `<user_references>` 相对路径展开为绝对路径、草稿/零消息 `/cd` 的 `/resume`/`/rewind` 恢复、`startup_cwd` 优先级统一、`/btw` `@` 引用重定位及失效 `mention_cwd` 发送前容错回退。

### T7.3 统一 Git 自动刷新管线修复（P1-5、P1-6、P1-7、P2-4、P3-1）
- 修复 `finish_refresh` 误删并发 `repo_root` 锁、`apply_git_refresh` 按 `query_key` 失败回退与 `ws.git == None` 兄弟初始化、展开 worktree/非 git 右键触发、`next_deadline` 守卫、`pump_prompt_worktree` 空缓存保护、`query_key_for_cwd` 匹配 `checkout_path`、周期刷新避让 `git_retry` 与稳定工作区切换标识。

### T7.4 文档与最终门禁（P2-5）
- 同步 `design.md`、`task.md`、`review.md` 与 `docs/standards/tui-design-requirements.md`，运行 `cargo fmt`、`cargo clippy --all-targets -- -D warnings` 及全部受影响测试套件。
