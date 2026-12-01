# 代码审查报告：Agents 会话隔离与退出态、lx `/cd` 与 `@` 解耦、统一 Git 刷新、编辑区下划线

> 审查基线：`dev..HEAD`（分支 `feat/agent-session-git-refresh-cd-mention-and-md-underscore`，覆盖提交 `cedaffc3`–`064f84cd`；全部 P0–P3 问题已修复并随分支合并至 `dev`）
> 审查日期：2026-12-01
> 审查范围：D1（Agents 会话隔离）、D2（`lx` `/cd` 与 `@` 面板解耦）、D3（统一 Git 自动刷新管线）、D4（编辑区下划线去斜体/粗体）、D5/D6（Agent 退出清理、`exited` 脱敏与菜单收敛）、文档与工程规范合规性
> 严重度分级：`P0`（核心契约破坏 / 静默读错文件 / 会话强拉回或丢绑）→ `P1`（并发边界 / 状态卡死 / 持久化或绑定丢失）→ `P2`（脱敏遗漏 / 体验不一致 / 防御缺口 / 文档滞后）→ `P3`（细节优化与维护性）

---

## 问题总览

| 编号 | 级别 | 模块 | 关键点摘要 | 状态 |
| --- | --- | --- | --- | --- |
| P0-1 | **P0** | `lx` (D2) | `mention_root != active_cwd` 时，`<user_references>` 仍输出相对路径，模型在 `active_cwd` 下读错文件或 `NotFound` | 已修复 |
| P0-2 | **P0** | Agents (D1) | `Lx` 带 `--session` 启动后未登记 `consumed_argv`，执行 `/new` 或 `Unbind session` 后被后台同步强拉回旧会话 | 已修复 |
| P0-3 | **P0** | Agents (D5/D6) | 退出保留态重开 `lx` 时，早于 300ms 轮询到达的 `OSC 777;lx-session` 被 `was_exited` 误删 | 已修复 |
| P1-1 | **P1** | Agents (D1) | Level 3 仲裁仅看 `working_now.len() == 1`，忽略同期 `was_working_since_sync` 窗格，并发场景仍可能串号 | 已修复 |
| P1-2 | **P1** | Agents (D1) | `recently_working` 在派发同步前无条件清空，同步在途 `Working → Idle` 或落盘延迟会永久吞掉时间戳漏绑 | 已修复 |
| P1-3 | **P1** | Agents (D5/D6) | 退出保留态上的手动 `worktree` 绑定在启动新/同类 Agent 时被无条件清空；退出丢弃跨类 worktree 时可能残留空 `exited` 标志 | 已修复 |
| P1-4 | **P1** | `lx` (D2) | 草稿态 / 零消息会话执行 `/cd` 后未写 `agent_cwd_switch`，经 `/resume` 或 `/rewind` 丢失 `mention_cwd` | 已修复 |
| P1-5 | **P1** | Git (D3) | `finish_refresh` 在 `repo_root != query_key` 时误删并发任务的 `inflight` 锁，破坏单飞行保护 | 已修复 |
| P1-6 | **P1** | Git (D3) | `apply_git_refresh` 的 `Failed` 分支未按 `query_key` 匹配，兄弟 worktree 失败导致 Prompt `/gitWorkTree` 永久卡在 `loading…` | 已修复 |
| P1-7 | **P1** | Git (D3) | `apply_git_refresh` 跳过 `ws.git == None` 的兄弟工作区，叠加单飞行去重导致新开主仓库永久卡在 `git_pending = true` | 已修复 |
| P2-1 | **P2** | Agents (D6) | 退出保留项在右键菜单标题与 `Bind worktree` 弹窗标题仍暴露旧 Agent 名；落库仍合成伪命令；旧库退出项带 `session_id` 仍可被左键隐式拉起 | 已修复 |
| P2-2 | **P2** | Agents (D1) | 已绑定外部 CLI Agent 回到 `Idle` 后异步生成的会话标题不再刷新；`pre_claimed` 按 `(norm_cwd, kind)` 分桶在 cwd 漂移时可能漏防串号 | 已修复 |
| P2-3 | **P2** | `lx` (D2) | `startup_cwd` 取 `web_reference_root_for_pane` 与 `session_cwd_for_pane` 优先级不一致；`/btw` 在 `mention_root != active_cwd` 时未重定位 `@` 引用 | 已修复 |
| P2-4 | **P2** | Git (D3) | `toggle_workspace_group` 展开未刷新、非 git 工作区右键未复查、`next_deadline` 缺 `ws.cwd.is_some()` 守卫、`pump_prompt_worktree` 空缓存闪现、`query_key_for_cwd` 未匹配 `checkout_path` | 已修复 |
| P2-5 | **P2** | Docs | `design.md` 与 `task.md` 滞后于 D5/D6 及实际变更矩阵；`tui-design-requirements.md` 存在内部表述矛盾 | 已修复 |
| P3-1 | **P3** | Git (D3) | 5s 周期刷新未避让 `state.git_retry` 退避期；`last_active_workspace` 仅比对 `usize` 下标 | 已修复 |
| P3-2 | **P3** | Agents (D1/D6) | 300ms 内同种类快重启 `pid_changed` 未清旧会话；Level 2 排序 `b_exact` 高于 `b_available`；`AgentListItem::exited` 注释过时 | 已修复 |
| P3-3 | **P3** | `lx` (D2) | `mention_cwd` 磁盘删除后 `try_send`/`steer` 早于 `validate_pane_active_cwd` 执行，未自动清理失效 `mention_cwd` | 已修复 |

---

## P0 级问题详情

### P0-1：`mention_root != active_cwd` 时，`<user_references>` 仍输出相对路径导致模型读错文件或 `NotFound`
- **涉及位置**：`src/chat/prepare.rs:281-326, 405-457`、`src/event/chat/stream_start.rs:169-173`、`src/event/chat/steer.rs:247`
- **关键点**：D2 将 `prepare_user_message` 的文件校验根切换为 `lx_mention_root_for_pane`（例如 `/A`），而模型执行工具的工作目录仍是 `session_cwd_for_pane`（例如 `/C`）。但对文本文件与目录附件，`source_path` 保存的是未展开的相对路径（如 `src/main.rs`），`render_user_references_block` 直接将该相对路径作为 XML `target` 发给模型。
- **错误原因**：
  1. `prepare.rs:281` 按 `reference_root`（`/A`）验证文件存在，图片附件写入绝对路径，但 `Folder` / `File` 附件写入原始相对 `token_text`。
  2. 模型运行时 `cwd = /C`，看到 `<reference kind="file" target="src/main.rs" note="metadata only; use read to inspect" />` 后调用 `read("src/main.rs")`，结果要么 `NotFound`，要么静默读到 `/C/src/main.rs` 同名错文件，直接违背 D2 “所见即所得”契约。
- **修复方案**：保留 `att.source_path` 供 UI 芯片渲染；为 `render_user_references_block`（或在 `stream_start.rs` / `event/chat/steer.rs` 调用处）传入 `reference_root` 与 `active_cwd`，当两者不同且 `target` 为相对路径时，按 `reference_root.join(target)` 展开为绝对路径写入 `<reference target="..."/>`。

### P0-2：`Lx` 带 `--session` 启动后未登记 `consumed_argv`，`/new` 或 `Unbind session` 会被后台同步立刻强拉回旧会话
- **涉及位置**：`src/event/agent_session.rs:253-265`
- **关键点**：`maybe_schedule_sync` 在 `snap.kind == AgentKind::Lx && pane.bound_session(AgentKind::Lx).is_some()` 时直接 `continue`，导致从未将进程 `argv` 中的 `--session <id>` 写入 `tracker.consumed_argv`。
- **错误原因**：
  1. 通过重启恢复、`Restart`、`Bind session` 或手动 `lx chat --session <id>` 启动的窗格，启动瞬间即已有 `bound_session == Some(<id>)`，因此一直走 `continue` 跳过 `consumed_argv` 登记。
  2. 当用户在同一 `lx` 进程内执行 `/new`（发 `OSC 777;lx-session;none` 清空绑定）或点击 `Unbind session` 后，下一拍 `maybe_schedule_sync` 发现 `bound_session == None` 而 `argv` 仍含未消费的 `--session <id>`，立即触发 Level 1 同步把旧会话强绑回新空白窗格。
- **修复方案**：在 `src/event/agent_session.rs` 命中 `pane.bound_session(AgentKind::Lx).is_some()` `continue` 前，若存在 `pid` 且 `parse_session_from_argv(AgentKind::Lx, &argv)` 返回 `Some(sid)`，立即写入 `tracker.consumed_argv.insert(pane_id, (pid, sid))`。

### P0-3：退出保留态重开 `lx` 时，早于 300ms 轮询到达的 `OSC 777;lx-session` 会被 `was_exited` 误删
- **涉及位置**：`src/app/update/pane/runtime.rs:29-43, 186-219`
- **关键点**：退出保留态窗格在 `poll_active_agents`（300ms 周期）尚未探测到新 `lx` 前，若先收到 `OSC 777;lx-session;<id>`，`feed_pane` 会提前写入 `terminal_agent_session`；300ms 后 `update_pane_agent(..., Some(Lx))` 因 `was_exited == true` 将 `terminal_agent_session` 与 `terminal.lx_session_id` 一并清空。
- **错误原因**：
  1. 独立 `lx` 对相同 `session_id` 去重不再重发 OSC，清空后该会话绑定永久丢失。
  2. 且在 50–300ms 窗口内 `terminal_agent_exited == true && terminal_agent_session.is_some()` 同时成立，若此时左键点击侧栏条目会误判为休眠唤醒并向新启动的 `lx` 再次写入命令。
- **修复方案**：
  1. `feed_pane` 仅在 `pane.agent.as_ref().is_some_and(|s| s.kind == AgentKind::Lx)` 时直接写 `pane.terminal_agent_session`（探测前仅由 `pane.terminal.lx_session_id` 缓冲）；
  2. `update_pane_agent(..., Some(next))` 在 `next.kind == AgentKind::Lx` 时不调用 `pane.terminal.clear_lx_session_id()`（上次退出时已清空，此时非空必属新进程），由后续回填逻辑完成首次绑定。

---

## P1 级问题详情

### P1-1：Level 3 归属仲裁忽略同期 `was_working_since_sync` 窗格，并发场景下仍可能串号
- **涉及位置**：`src/agent_session/matcher.rs:310-330`
- **关键点**：`working_now.len() == 1` 直接选中该窗格，未检查同期刚结束工作（`is_working == false && was_working_since_sync == true`）的其他未解析窗格。
- **错误原因**：窗格 A 刚在 1.5s 周期内完成轮次写出 `S_A`，窗格 B 刚进入 `Working` 尚未落盘；此时 `working_now = [B]`，算法忽略了同周期内同样活跃的 A，将 `S_A` 错绑给 B。
- **修复方案**：统一计算 `active_in_window = unresolved.filter(|p| p.is_working || p.was_working_since_sync)`；仅当 `active_in_window.len() == 1` 时允许归属；当 `active_in_window.len() > 1` 时，若 `!working_now.is_empty()` 则保留 `last_seen_activity_ts` 待后续消歧，否则推进时间戳但不绑定。

### P1-2：`recently_working` 在派发同步前无条件清空，同步在途 `Working → Idle` 或落盘延迟会永久吞掉时间戳漏绑
- **涉及位置**：`src/event/agent_session.rs:221-223, 265-267, 321-324`、`src/event/session.rs:274-276`
- **关键点**：`maybe_schedule_sync` 在派发 `spawn_blocking` 前就移除了所有 `scheduled_panes` 的 `recently_working` 标记。
- **错误原因**：若该轮读盘尚未看到新会话落盘，且后台读盘期间窗格转入 `Idle`（下次 `poll_active_agents` 不再置位 `mark_working`），则下一轮读到 `max_ts > prev_ts` 时该窗格已呈现 `is_working == false && was_working_since_sync == false`，Level 3 拒绝绑定并推进 `last_seen_activity_ts`，导致会话永久漏绑。
- **修复方案**：派发同步时仅对 `!input.is_working` 的窗格移除 `recently_working`；同时在 `poll_active_agents_with_tracker` 观测到 `Working → Idle` 跃迁时补记一次 `tracker.mark_working(id)`，保证 `Working → Idle` 后至少有一轮完整同步可见该活跃标记。

### P1-3：退出保留态上的手动 `worktree` 绑定在启动新/同类 Agent 时被无条件清空
- **涉及位置**：`src/app/update/pane/runtime.rs:156-161, 195-202`
- **关键点**：`update_pane_agent(..., Some(next))` 迁移了 `terminal_agent_title`，却在 `was_exited` 或跨种类切换时无条件清空 `terminal_agent_worktree`，未区分 `manual == true`。
- **错误原因**：D5/D6 允许用户在 `exited` 项上保留或手动 `Bind worktree`，但重新在该窗格启动 `lx` 或 `codex` 时手动 worktree 被静默删除；此外退出路径第 161 行若因 `wt_kind != retained_kind` 丢弃了 worktree 且无 title，仍无条件设 `terminal_agent_exited = true`。
- **修复方案**：当 `wt_binding.manual` 为 `true` 时随 `terminal_agent_title` 一并迁移为 `Some((next.kind, wt_binding))`，仅自动探测绑定在退出重开/跨类切换时清空；退出路径改为 `pane.terminal_agent_exited = pane.has_retained_agent_metadata(Some(retained_kind))`。

### P1-4：草稿态 / 零消息会话执行 `/cd` 后，经 `/resume` 或 `/rewind` 丢失 `mention_cwd`
- **涉及位置**：`src/db/service/chat.rs:557-569`、`src/db/cwd_switch.rs:186-194`、`src/db/service/chat_load.rs:266-277`、`src/event/chat/rewind.rs:564-575`
- **关键点**：草稿态（`session_id == None`）或零消息会话执行 `/cd /B` 只更新 `agent_session.cwd = /B`，不会向 `agent_cwd_switch` 写行；`/resume` 与 `/rewind` 仅查 `latest_user_switch_cwd(&cwd_switches)`，导致重载后 `mention_cwd` 退回启动目录。
- **错误原因**：零消息阶段 `record_cwd_switch` 跳过插行，首条消息创建会话时也只调用 `set_session_cwd`，因此后续仅存在 `[]` 或 `[Tool(/B -> /C)]`，`latest_user_switch_cwd` 返回 `None`。
- **修复方案**：保持零 DB 迁移，在 `LxCwdSwitch` 提供统一的持久化 `mention_cwd` 推算方法供 `chat_load.rs` 与 `rewind.rs` 共用：优先取 `latest_user_switch_cwd(&cwd_switches)`；若为 `None`，当 `cwd_switches.is_empty()` 时回退 `effective_cwd`（零消息 `/cd` 只能来自用户），否则若首条记录 `source != User` 时回退 `cwd_switches[0].from_cwd`（经 IO 层校验 `is_dir()` 并相对 `startup_cwd` 归一化）。

### P1-5：`finish_refresh` 在 `repo_root != query_key` 时误删并发任务的 `inflight` 锁
- **涉及位置**：`src/event/git.rs:150-156`（及 `src/event/git/tests.rs:239-256`）
- **关键点**：`finish_refresh` 移除 `query_key` 后又额外执行了 `self.inflight.remove(repo_root)`。
- **错误原因**：`inflight` 的插入键与 `GitRefreshGuard` 回传键严格一致为 `query_key`。当主仓库任务（`query_key = /repo`）与未解析 linked worktree 任务（`query_key = /repo/.worktrees/feat`）并发在途时，后者先完成会误删前者的 `/repo` 锁，导致 `/repo` 可被重复并发派发。
- **修复方案**：删除 `self.inflight.remove(repo_root);`，仅移除 `query_key`，并更新对应单测验证并发锁不受影响。

### P1-6：`apply_git_refresh` 的 `Failed` 分支未按 `query_key` 匹配，兄弟 worktree 失败导致 Prompt `/gitWorkTree` 永久卡在 `loading…`
- **涉及位置**：`src/app/update/worktree.rs:150-158`、`src/event/dispatch.rs:44-46`、`src/event/standalone.rs`、`src/app/prompt/mention.rs:448-450`
- **关键点**：`GitRefreshMonitor` 按 `query_key`（仓库根）去重，但 `dispatch.rs` 丢弃了 `query_key`，`apply_git_refresh` 的 `Failed` 分支只比对 `cwd`，导致同仓库兄弟工作区失败时无法通知 `state.prompt`；且已有缓存时 `worktree_loading()` 为 `false`，`worktree_pending` 不会被复位。
- **错误原因**：`ws1` 刷新失败回投 `cwd = /repo/.worktrees/feat`，而 `prompt_owner` 为 `ws0`（`/repo`）或 `ws2`，路径不相等导致 `worktree_failed()` 不被调用，`worktree_pending` 永久卡在 `true`。
- **修复方案**：将 `query_key: &Path` 传入 `apply_git_refresh`，在 `Failed` 分支同时匹配 `query_key` 与 `cwd`；并在 `PromptState` / `MentionState` 上支持失败时无论 `worktree_candidates` 是否为空都复位 `worktree_pending`（无缓存时标记 `worktree_failed`，有缓存时保留缓存并清 pending）。

### P1-7：`apply_git_refresh` 跳过 `ws.git == None` 的兄弟工作区，导致新开主仓库永久卡在 `git_pending = true`
- **涉及位置**：`src/app/update/worktree.rs:189-207`、`src/event/git.rs:306-309, 360-369`
- **关键点**：当已打开 linked worktree 正在跑 `/repo` 刷新时，新打开 `ws1`（`cwd = /repo`, `git = None`）的请求会被单飞行去重丢弃；随后 linked worktree 的 `Resolved` 回投时，`worktree.rs:202` 因 `ws1.git == None` 直接 `continue`。
- **错误原因**：`ws1.git` 保持 `None` 且 `ws1.git_pending` 保持 `true`，又因 `ws1.git == None` 不会参与 5s 周期轮询。
- **修复方案**：在 `apply_git_refresh` 的兄弟工作区循环中，当 `workspace.git.is_none()` 时，用 `workspace.cwd` 在 `entries` 中按 `same_checkout_path(&entry.path, ws_cwd)` 匹配对应条目，命中则直接初始化 `workspace.git`、置 `workspace.git_pending = false`，并同步 `first_linked`。

---

## P2 级问题详情

### P2-1：退出保留项脱敏遗漏（菜单/弹窗标题）、落库伪命令与旧库退出项隐式重拉
- **涉及位置**：`src/ui/overlay/menu.rs:111-116`、`src/ui/overlay/bind_worktree.rs:179-184`、`src/app/state/workspace_layout.rs:206-221, 250`、`src/db/service/layout.rs:175-185`
- **关键点**：
  1. 右键菜单标题与 `Bind worktree` 弹窗标题对已退出保留项仍显示旧 Agent 名；
  2. `workspace_layout.rs` 落库时仍回退合成 `launch_names(kind)[0]` 写入 `terminal_command`；
  3. 旧 SQLite 数据库中残留 `terminal_agent_exited = 1 && terminal_session_id IS NOT NULL` 的记录恢复后，界面显示 `exited` 但左键单击仍会触发 `activate_agent_item` 隐式重拉旧 Agent。
- **错误原因**：D6 修改覆盖了侧栏列表项与菜单命令，未同步覆盖两处弹窗标题、落库命令合成及旧库恢复清理。
- **修复方案**：`menu.rs` 与 `bind_worktree.rs` 对退出态显示 `text::AGENT_EXITED_LABEL`；`workspace_layout.rs` 对退出保留项直接落库 `terminal_command: None`；`db/service/layout.rs` 恢复 `terminal_agent_exited` 时统一清空 `terminal_agent_session` 与 `terminal_agent_command`（无 title/worktree 则不保留）。

### P2-2：外部 CLI Agent `Idle` 后异步标题不再刷新；`pre_claimed` 按 cwd 分桶存在漂移风险
- **涉及位置**：`src/agent_session/matcher.rs:286-360`、`src/event/agent_session.rs:172-211, 347-350`
- **关键点**：
  1. Level 3 拦截空闲窗格与 `manual` 窗格的同时，连带阻断了已绑定 `current_session_id` 窗格的纯标题刷新；
  2. `pre_claimed` 按 `(norm_cwd, kind)` 分桶，当已绑定窗格 shell `cd` 漂移或冷启动 `ws.git == None` 时，可能对兄弟窗格不可见。
- **错误原因**：标题刷新耦合在 Level 3 归属分支内；各 Agent 的 `session_id` 在同 `AgentKind` 内本身全局唯一，无需按 cwd 分桶。
- **修复方案**：在 `match_workspace_sessions` 的 Level 2 与 Level 3 之间增加“已绑定精确 ID 纯标题刷新”阶段（不改变 `session_id`，零串号风险）；将 `pre_claimed` 简化为 `HashMap<AgentKind, HashSet<String>>`。

### P2-3：`startup_cwd` 优先级与本地会话不一致；`/btw` 在 `mention_root != active_cwd` 时未重定位 `@` 引用
- **涉及位置**：`src/app/update/pane/popups.rs:39`、`src/chat/btw.rs`、`src/event/chat/btw.rs`
- **关键点**：
  1. `sync_lx_mention_root` 用 `web_reference_root_for_pane`（`pane.cwd` 优先）填 `startup_cwd`，而 `session_cwd_for_pane` / `standalone_local_cwd` 以 `workspace_cwd_for_pane` 优先；
  2. `/btw` 输入框的 `@` 面板按 `mention_root` 补全相对路径，但 `/btw` 在 `active_cwd` 下执行且未附带重定位后的 `<user_references>`。
- **修复方案**：`startup_cwd` 改为 `state.workspace_cwd_for_pane(id).or_else(|| state.web_reference_root_for_pane(id))`；为 `/btw` 提交在 `mention_root != active_cwd` 时解析 `@` 文件/目录并附带绝对路径 `<user_references>`。

### P2-4：Git 刷新触发源与防御性边界缺口（5 处小修）
- **涉及位置**：`src/app/update/worktree.rs:557-584`、`src/app/update/menu/mod.rs:86-101`、`src/event/git.rs:110-124, 360-369`、`src/event/commands.rs:162-167`
- **关键点**：
  1. `toggle_workspace_group` 展开分组未触发 `request_git_refresh`；
  2. `open_workspace_menu` 非 git 工作区右键未触发 `request_git_refresh` 复查 `git init`；
  3. `next_deadline` 未检查 `ws.cwd.is_some()`，与 `collect_open_git_repos` 不对称，极端情况下可致忙轮询；
  4. `pump_prompt_worktree` 在缓存为空列表时提前清 `worktree_pending`，闪现 `"no worktrees found"`；
  5. `query_key_for_cwd` 未匹配 `git.checkout_path`。
- **修复方案**：逐一补齐上述 5 处守卫与触发调用。

### P2-5：特性文档与规范文档滞后及内部矛盾
- **涉及位置**：`docs/feature/agent-session-git-refresh-cd-mention-and-md-underscore/{design.md,task.md}`、`docs/standards/tui-design-requirements.md`
- **关键点**：`design.md` 标题/导语/章节/变更矩阵未补全 D5/D6 且 3.3.3 骨架与代码有差异；`task.md` 缺少 Phase 6（D5/D6）及本次 Review 修复阶段；`tui-design-requirements.md` 同一段落对 Agents 菜单项与点击退出项存在自相矛盾表述。
- **修复方案**：同步更新 `design.md`、`task.md` 与 `docs/standards/tui-design-requirements.md`，确保与代码实现 100% 一致。

---

## P3 级问题详情

### P3-1：Git 刷新退避协同与工作区切换稳定标识
- **涉及位置**：`src/event/git.rs:234-246, 280-293`
- **关键点**：5s 周期刷新未避让处于 `state.git_retry` 退避期内的仓库；`last_active_workspace` 用 `usize` 下标对比在工作区增删重排时会漏检或误触发。
- **修复方案**：周期派发跳过尚未到期的 `state.git_retry` 仓库；改用激活工作区根窗格 `Option<PaneId>` 追踪切换。

### P3-2：Agents 300ms 同类快重启、Level 2 排序与过时注释
- **涉及位置**：`src/event/session.rs:255-277`、`src/agent_session/matcher.rs:243-254`、`src/ui/left_panel/agents.rs:83`
- **关键点**：`pid_changed` 时未清理上一进程残留的 `terminal_agent_session` 与 `lx_session_id`；Level 2 排序 `b_exact` 优先于 `b_available`；`AgentListItem::exited` 注释仍写保留原 Agent 名。
- **修复方案**：`pid_changed` 时清理旧会话绑定（非 `manual` 或退出重开场景）；Level 2 排序改为 `b_available` 优先于 `b_exact`；修正注释。

### P3-3：`mention_cwd` 磁盘删除后在 `try_send` / `steer` 阶段的容错回退
- **涉及位置**：`src/app/update/chat/mod.rs:338-347`、`src/app/update/chat/steer.rs:73-102`、`src/chat/prepare.rs`
- **关键点**：`mention_cwd` 被外部删除后，`try_send` / `steer::try_submit` 早于 `start_stream::validate_pane_active_cwd` 执行，若 `reference_root` 不存在则直接报错无法走到自动清理。
- **修复方案**：若 `lx_mention_root_for_pane` 与 `workspace` 不同且在 `prepare_user_message` 入口处 `reference_root` 不存在，事件层或发送前容错回退（保持 `app/` 无直接文件系统 IO，由 `prepare_user_message` 统一处理或允许传入 fallback root）。

---

## 已核查确认无缺陷项

- **D4（编辑区下划线去斜体/粗体）**：`src/ui/markdown.rs` 已彻底移除 `_…_` 与 `__…__`，保留 `*…*`、`**…**` 与 `___` 水平线，且未改动 `src/ui/markdown_render/`。
- **工程规范红线**：本次修改的全部生产 `.rs` 文件均 ≤ 1000 行，测试文件均 ≤ 1500 行；新增生产代码 0 处 `unwrap()` / `expect()` / `println!` / `eprintln!`，无中文用户可见文案泄漏。
- **应用退出保存顺序**：`cleanup.rs` 先退出主循环再停 PTY 并落库，运行中 Agent 不会在应用退出时被误标为退出态。
