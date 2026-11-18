# 代码与文档评审报告（review.md）

- **评审范围**：分支 `feature/sidebar-git-worktrees-and-agent-persistence`（对比基线 `merge-base dev HEAD` = `750e3a2d`，截至提交 `0c9c228a`），涵盖侧栏 Git 工作区展开切换、Agents/Tab/Pane 布局持久化与懒加载、`OpenWorktree` 移除清理、`design.md`、`task.md` 及项目规范合规性。
- **排序说明**：按严重度由高到低排列（`P0` → `P1` → `P2` → `P3`），每项列出关键点、错误原因与修复方案。
- **当前状态**：**P0–P3 全部条目已修复并合入 `dev`（merge commit `df73eab8`；同步 `dev` `SCHEMA_VERSION = 34` 后本特性迁移顺延至 `v35`；原 worktree `.worktrees/sidebar-git-worktrees-and-agent-persistence`、分支 `feature/sidebar-git-worktrees-and-agent-persistence` 与隔离库 `sidebar-git-worktrees-and-agent-persistence-bf9dac53` 已清理）**：合入后 `cargo fmt -- --check`、`cargo clippy --all-targets -- -D warnings` 全绿；受影响模块 `app::`（1982 passed）、`ui::`（1591 passed, 5 ignored）、`db::`（364 passed）、`event::`（519 passed）、`tiling::`（30 passed）、`input::`（91 passed）与集成测试 `web_assets`（3 passed）、`prompt_panel_interaction`（2 passed）、`terminal_wheel`（5 passed）全部通过；所有改动生产文件行数均 `<= 1000`（`src/event/mod.rs` 994、`src/app/state/lx/chat.rs` 980、`src/app/update/chat/mod.rs` 946、`src/app/update/pane.rs` 926、`src/db/service/chat.rs` 858）。全量 `--tests` 中 `chat::prompt::tests::snapshot_reports_the_sandbox_mode_and_roots`（读取本机 `~/.lx-t-dev/settings.json` 环境配置，与本特性无关）失败 1 项（6136 passed, 1 failed, 6 ignored）。

---

## P0 — 阻断性缺陷（数据丢失 / 会话上下文丢失）

### P0-1：Linked worktree 启动或新开工作区时，首帧懒加载在 `GitRefreshed` 到达前误删已恢复的 `lx-native` 会话
- **关键点**：
  - `src/main.rs`（`run_tui`）
  - `src/event/mod.rs`（`run_loop`、`seed_git_requests`）
  - `src/event/layout.rs`（`pump_lazy_chat_loads`）
  - `src/app/state/workspace.rs`（`Workspace::repo_key`）、`src/app/state.rs`（`AppState::chat_session_key_for_pane`）
  - `src/db/service/chat.rs`（`load_chat_session_into_pane`）
- **错误原因**：
  - `AppState::demo()` 与 `Workspace::single_terminal()` 初始将 `workspace.git` 置为 `None`，依赖后台 `git::pump_git_queries` 回投 `AppEvent::GitRefreshed` 后才填入 `repo_root`。
  - 从 linked worktree 启动或通过 `create_workspace_with_cwd` 打开 linked worktree 时，`restore_workspace_layout` 会恢复 `lx-native` 窗格的 `session_id` 并置 `pending_lazy_load = true`。
  - 进入 `run_loop` 首轮时，`layout::pump_lazy_chat_loads` 在 `GitRefreshed` 尚未抵达前即入队 `Effect::LoadChatSession`。`load_chat_session_into_pane` 调用 `state.chat_session_key_for_pane(pane)` → `workspace.repo_key()`，因 `git` 仍为 `None` 而退回 worktree 自己的 `cwd`（而 `agent_session` 表按主仓库 `repo_root` 建键）。
  - `db.is_native_session(&worktree_cwd, session_id)` 返回 `false`，且 `is_lazy_restore == true`，触发静默回退逻辑 `reset_session_view()` + `mark_pane_layout_dirty`，将已恢复的 `session_id`、`agent_title_override` 与数据库 `workspace_agent` 记录永久清空。
- **修复方案**：
  - 在 `Workspace` 上记录 `git_pending: bool`（由 `request_git_refresh` 对 `git.is_none()` 的工作区置 `true`，`apply_git_refresh` 收到 `Resolved` 或 `Failed` 后清零；已有 `git` 的 `open_worktree_checkout` / `ensure_main_workspace` 保持 `false`）；
  - `layout::pump_lazy_chat_loads` 跳过所属工作区 `ws.git.is_none() && ws.git_pending` 的窗格，等待首次 `GitRefreshed` 落地后再按真实 `repo_root` 触发懒加载（`AppEvent::GitRefreshed` 落地时标记需要重新检查懒加载 / 重绘）。
- **状态**：**已修复**

### P0-2：`pending_lazy_load` / `loading_session` 未在 `try_send` 及会话命令入口拦截，导致丢失历史上下文
- **关键点**：
  - `src/app/update/chat/mod.rs`（`try_send`、`on_turn_committed`）
  - `src/app/update/chat/compact.rs`（`compact_command`）
  - `src/app/update/chat/fork.rs`（`open_fork_panel`）
  - `src/app/update/chat/rewind.rs`（`arm`、`select_latest`）
  - `src/app/update/chat/user_shell.rs`（`submit`）
  - `src/app/update/chat/session.rs`（`on_session_loaded_full`）
- **错误原因**：
  - `web::try_send_ai_web` 检查了 `loading_session`，但 `LxEntry::Native` 的 `try_send` 未拦截 `pending_lazy_load` 与 `loading_session`。
  - 若用户在刚恢复（或未泵出懒加载）的 `lx-native` 窗格直接发送消息，`try_send` 会在 `messages` 为空时直接入队 `BeginChatTurn` 并把请求置忙；`pump_lazy_chat_loads` 随后因 `request.is_busy()` 跳过，导致模型仅收到当前单条输入而丢失全部历史轮次、compact 摘要与策略上下文。
  - 若在 `loading_session == true` 时提交，还会与回投的 `on_session_loaded_full` 发生状态竞争；同理 `/compact` 会带着 `revision = 0` 执行，`/fork` 与 `/rewind` 会因内存 `messages` 尚空而误报无消息可操作。
- **修复方案**：
  - 在 `try_send`、`compact_command`、`open_fork_panel`、`rewind::arm` / `select_latest`、`user_shell::submit` 拦截 `pending_lazy_load || loading_session`：若为 `pending_lazy_load` 则置 `loading_session = true`、`pending_lazy_load = false` 并入队 `Effect::LoadChatSession`（给予窗格内等待提示）；
  - `on_session_loaded_full` 同步复位 `pending_lazy_load = false`，且若此时 `request.is_busy()` 不覆盖在途轮次；`on_turn_committed` 亦清零 `pending_lazy_load`。
- **状态**：**已修复**

---

## P1 — 核心逻辑与状态同步缺陷

### P1-1：`run_loop` 中 `reconcile_sessions` 与 `pump_lazy_chat_loads` 早于 `persistence.pump`（`RestoreWorkspaceLayout`）
- **关键点**：
  - `src/event/mod.rs`（`run_loop`）
  - `src/app/update/worktree.rs`（`ensure_main_workspace`）
- **错误原因**：
  - 动态打开工作区时先创建临时单窗格 `Workspace::single_terminal` 并入队 `Effect::RestoreWorkspaceLayout`。
  - 下一轮 `run_loop` 中 `reconcile_sessions`（L307）先为临时窗格 spawn 一个 PTY，随后 `pump_lazy_chat_loads`（L403）也早于 `persistence.pump`（L404）执行。
  - `RestoreWorkspaceLayout` 在 L404 替换掉 `tabs` 后，临时 PTY 在下一轮即被杀掉（空跑进程），新恢复的可见 `lx-native` 窗格错过本轮懒加载；更严重的是若该帧无其它异步唤醒（如 `ensure_main_workspace` 未调用 `request_git_refresh`），绘制后 `dirty == false` 且 `state.effects` 为空，事件循环会进入 `IDLE_WAIT`（3600s），导致恢复出的终端与 `lx-native` 窗格长时间卡在未拉起/未加载状态。
- **修复方案**：
  - 让 `persistence.pump(state)` 返回或标明是否触发了布局恢复（或将 `RestoreWorkspaceLayout` 效果与 `reconcile_sessions` / `pump_lazy_chat_loads` 协调：在 `persistence.pump` 变更状态后若存在待恢复/新恢复窗格，立即补调 `pump_lazy_chat_loads` 与 `reconcile_sessions`，并置 `dirty = true` 确保新 PTY 与启动延迟调度及时生效）。
- **状态**：**已修复**

### P1-2：存在同 `cwd` 重复工作区副本时，关闭主工作区既不抢救快照还会被空白副本反向覆盖
- **关键点**：
  - `src/app/update/workspace.rs`（`close_workspace`）
  - `src/db/service/layout.rs`（`sync_layouts_filtered`）
- **错误原因**：
  - `close_workspace` 仅用 `has_sibling`（`any(|(i, ws)| i != target && ws.cwd == Some(cwd))`）判定是否保存布局快照，且使用裸路径比较未做 canonicalize。
  - 当同一目录存在主工作区（index 0，含完整标签与 Agent）和副本（index 1，空白）时，关闭 index 0 会因 `has_sibling == true` 放弃保存 index 0；随后 index 1 成为唯一成员，下次标脏或 `shutdown` 时 `sync_layouts_filtered` 会用 index 1 的空白布局覆盖数据库中的原主工作区布局。
- **修复方案**：
  - 按 canonical `cwd` 判定“首个（主）打开实例”（`!state.workspaces[..target].iter().any(|ws| same_canon_cwd)`）：仅当关闭的是**首个主工作区**且其自身布局非未修改的恢复态空白时（即作为主实例关闭）才先推入 `SaveWorkspaceLayoutSnapshot`，而关闭后开的重复副本不覆盖；同时在 `close_workspace` 将 `cwd` 比较升级为 canonical 口径（或入口已保证规范化）。
- **状态**：**已修复**

### P1-3：重复主 checkout / 跨组穿插场景下工作区分组归位、插入与拖拽落点错位
- **关键点**：
  - `src/app/state/workspace.rs`（`workspace_rows`）
  - `src/app/update/worktree.rs`（`open_worktree_checkout`）
  - `src/ui/left_panel/mod.rs`（`workspace_drop_index`）
- **错误原因**：
  - `open_worktree_checkout` 计算 `insert_at` 使用 `rposition(|ws| ws.git.repo_root == repo_root)`，会匹配到排在后面其它工作区之后的独立重复主 checkout（`!is_linked`）。
  - `workspace_drop_index` 的 `UnopenedWorktree` 分支同样直接 `rposition` 匹配 `repo_root`，可能落到组块之外的重复主 checkout。
  - `workspace_rows` 未按 `design.md` §3.2 所述的 `emitted` 方式把同组子项紧跟父项输出，而是沿 `workspaces` 下标顺序扫描并在 `group_last_opened_child` 后附带未打开灰项，导致分组父子之间一旦夹有其它工作区或重复主 checkout 时树结构视觉分裂、连接线跨错行。
- **修复方案**：
  - `workspace_rows` 在输出 `parent` 行时立即按原顺序输出该组全部应显示的 `opened_children` 与 `unopened_rows`，并使用 `emitted` 数组跳过后方已输出的成员；
  - `open_worktree_checkout` 与 `workspace_drop_index` 基于 `state.workspace_block(parent)`（同一 `repo_root` 组父项及其 linked 子项块）定位插入位置与落点，排除独立重复主 checkout。
- **状态**：**已修复**

### P1-4：路径规范化不一致导致重复打开、匹配失效与重复灰项
- **关键点**：
  - `src/app/state/workspace.rs`（`current_workspace_identity`、`workspace_rows`）
  - `src/app/update/worktree.rs`（`open_workspace_for_checkout`、`ensure_main_workspace`、`open_worktree_checkout`）
  - `src/app/update/workspace_history/mod.rs`（`open_new_history_workspace`）
- **错误原因**：
  - `git::query_worktrees` 对 `repo_root` 与 `entry.path` 做 `canonical_or_original`，而 `current_workspace_identity`、`open_new_history_workspace` 与 `open_worktree_checkout` 未在写入 `Workspace` 前规范化路径。
  - `open_workspace_for_checkout` 与 `workspace_rows` 均使用原始 `Path` 相等比较。在 macOS `/var` vs `/private/var` 或符号链接工作目录下，会导致 `ensure_main_workspace` / `open_unopened_worktree` 重复开区及 `already_open` 漏判而重复显示灰项。
- **修复方案**：
  - `current_workspace_identity`、`open_new_history_workspace`、`open_worktree_checkout`、`ensure_main_workspace` 创建 `Workspace` 前统一规范化 `cwd`（`std::fs::canonicalize(&p).unwrap_or(p)`）；
  - `open_workspace_for_checkout`（`update` 层）复用 `same_workspace_path` 判重，保持 `workspace_rows` 纯无 IO 的同时从源头确保路径一致。
- **状态**：**已修复**

### P1-5：点击已删除磁盘目录的过期 `UnopenedWorktree` 缺少存在性校验，且 `open_worktree_checkout` 漏继承手动重命名
- **关键点**：
  - `src/app/update/worktree.rs`（`open_unopened_worktree`、`open_worktree_checkout`）
- **错误原因**：
  - 用户在终端 `git worktree remove` 后、下次 `GitRefreshed` 到来前点击侧栏灰色项，`open_unopened_worktree` 未校验 `target.path.is_dir()`，会为已不存在目录创建坏工作区并写入历史表。
  - `open_worktree_checkout` 创建工作区时未像 `ensure_main_workspace` 那样查询 `workspace_history.entries` 中 `name_is_manual` 的自定义名字，导致已重命名过的 worktree 点击打开后先闪回分支短名。
- **修复方案**：
  - `open_unopened_worktree` 入口检查 `!target.path.is_dir()`：若已不存在则从 `repo_worktrees` 剔除该条目、对主工作区登记 `request_git_refresh` 并弹出全局 `TOAST_DIRECTORY_NOT_FOUND`；
  - `open_worktree_checkout` 同步读取 `workspace_history.entries` 的 `saved_manual` 并设置 `workspace.name_is_manual`。
- **状态**：**已修复**

### P1-6：脏位追踪（`layout_dirty`）遗漏与 `on_session_loaded_full` 状态复位缺失
- **关键点**：
  - `src/app/update/chat/slash.rs`（`finish_model_selection`）
  - `src/app/update/chat/mod.rs`（`sync_session_selection`）
  - `src/db/service/chat.rs`（`Effect::SetChatSessionModel` 同步它窗格）
  - `src/app/update/chat/session.rs`（`on_session_deleted`、`on_session_loaded_full`）
  - `src/app/update/chat/user_shell.rs`（`on_user_shell_begun`）
- **错误原因**：
  - `/model` 切模型、`!cmd` 在空白 `lx` 窗格首次生成 `session_id`、会话删除解绑窗格（`on_session_deleted`）以及同会话它窗格模型同步均改写了持久化字段，但未调用 `mark_pane_layout_dirty`。
  - `on_session_loaded_full` 未复位 `target.lx.chat.pending_lazy_load = false`，若用户在懒加载前通过 `/resume` 切会话，旧 `pending_lazy_load` 残留会触发多余重载。
- **修复方案**：
  - 在上述 4 处变更点补齐 `mark_pane_layout_dirty(state, pane)`；
  - 在 `on_session_loaded_full` 开头复位 `target.lx.chat.pending_lazy_load = false`，且仅当 `!target.lx.chat.request.is_busy()` 时覆盖消息（或拒绝在忙时覆写）。
- **状态**：**已修复**

### P1-7：5 秒 `restoring_agent` 保护窗未纳入 `next_deadline` 且仅轮询激活工作区
- **关键点**：
  - `src/app/update/interaction.rs`（`next_deadline`）
  - `src/event/mod.rs`（`run_loop` 定时检查）
  - `src/event/session.rs`（`poll_active_agents_at`）
- **错误原因**：
  - `next_deadline` 只计算 `pending_launch.at` 而忽略 `pane.restoring_agent` 的 5 秒 `deadline`，且 `agent_check` 仅由 `PaneOutput` 等事件触发。若恢复的 Agent 启动失败退回空闲 shell 且无新输出，幽灵条目与标题会一直滞留侧栏。
  - `poll_active_agents_at` 仅遍历 `state.active_pane_ids()`，非激活工作区（如自动补开的主仓库或 5 秒内切走的工作区）的 `restoring_agent` 不会被到期清理。
- **修复方案**：
  - 将非退出终端窗格中已到期的 `restoring_agent`（及未到期的最小 deadline）纳入 `next_deadline` 唤醒与主循环到期检查；
  - `poll_active_agents_at` 对带 `restoring_agent` 的非激活工作区窗格也一并核查，保证超时 5 秒后必然收敛。
- **状态**：**已修复**

---

## P2 — 边界条件、架构规范与文档同步

### P2-1：启动期 `AGENT_LAUNCH_DELAY` 在异步初始化期间提前消耗；已退出恢复终端窗格残留幽灵 Agent
- **关键点**：
  - `src/main.rs`、`src/db/service/layout.rs`、`src/app/state/pane.rs`、`src/event/session.rs`、`src/app/update/pane.rs`（`mark_pane_exited`）
- **错误原因**：
  - `restore_workspace_layout` 在 PTY 尚未 spawn 时即以当前时刻计算 `pending_launch.at = now + 150ms`；启动期间 `Tui::init`、`SettingsService::start`、`load_models_snapshot` 等耗时可能超过 150ms，导致 `reconcile_sessions` 刚创建 PTY 就被 0ms 写入启动命令。
  - `mark_pane_exited` 置 `pane.exited = true` 后 `poll_active_agents_at` 跳过已退出窗格，恢复期间若进程提前退出会残留 `pane.agent` 与 `restoring_agent`。
- **修复方案**：
  - 区分相对延迟或延迟到 `reconcile_sessions` 为该窗格创建 `PtySession` 时再把 `pending_launch.at` / `restoring_agent` 锚定到 spawn 时刻（至少保证 PTY 创建后保留完整延迟，或记录 `delay: Duration` 由 `reconcile_sessions` 激活）；
  - `mark_pane_exited` 清理 `pane.restoring_agent = None` 并在进程退出时调用 `update_pane_agent(state, id, None)` 清除残留 Agent（若存在变更则标脏）。
- **状态**：**已修复**

### P2-2：`restore_workspace_layout_for_path` 缺少初始未脏守卫；`workspace_agent` / `workspace_tab` 异常数据防御不足
- **关键点**：
  - `src/db/service/layout.rs`（`restore_workspace_layout`、`restore_workspace_layout_for_path`）
  - `src/db/workspace_layout.rs`（`save_workspace_layout`）
- **错误原因**：
  - `restore_workspace_layout_for_path` 仅按第一个匹配路径定位，未校目标工作区仍为初始空白未脏态（`tabs.len() == 1 && !ws.layout_dirty` 且尚未产生用户交互）。
  - 若库中出现 `slot = 'lx'` 的 `lx_entry` 与 `lx_session_id` 前缀（`ai-web-*` vs 原生 ID）错配，`pending_lazy_load` 与 `is_network_effect` 会产生不一致。
  - `save_workspace_layout` 中若 `encode_layout` 失败跳过某 tab，仍会写入该 `tab_position` 对应的 `workspace_pane` / `workspace_agent` 孤儿行。
- **修复方案**：
  - `restore_workspace_layout_for_path` 确认目标工作区未被修改（`!ws.layout_dirty && ws.tabs.len() == 1` 且无活动会话）；
  - `restore_workspace_layout` 校验 `is_ai_web_session(sid) == (pane.lx.entry == LxEntry::AiWeb)`，不匹配则跳过绑定该 `session_id`；
  - `save_workspace_layout` 仅对编码成功的 tab position 写入对应 pane 与 agent 行。
- **状态**：**已修复**

### P2-3：右键点击 `UnopenedWorktree` 残留旧菜单；`GitRefreshed` / `open_unopened_worktree` 后滚动/清理边界不完整
- **关键点**：
  - `src/event/overlay.rs`（`open_right_click_menu`）
  - `src/event/mouse/hit.rs`、`src/event/mod.rs`（`AppEvent::GitRefreshed`）
  - `src/app/update/workspace.rs`（`close_workspace`）、`src/app/update/worktree.rs`（`apply_git_refresh`）
- **错误原因**：
  - `open_right_click_menu` 命中 `workspace_unopened_at` 返回 `true` 但未关闭已有菜单，导致 `handle_mouse_down_right` 误设 `menu_hover = true` 且保留旧菜单。
  - `GitRefreshed` 缩减 `repo_worktrees` 后未夹紧 `workspace_scroll`；关闭主工作区或 `GitRefreshed` 返回非仓库/无 linked worktree 时，`collapsed_groups` / `shown_git_worktrees` / `repo_worktrees` 清理不完整。
- **修复方案**：
  - `open_right_click_menu` 命中 `workspace_unopened_at` 时主动 `update::close_overlay(state)` 并返回 `false`；
  - `AppEvent::GitRefreshed` 后按视图夹紧 `workspace_scroll`（`clamp_workspace_scroll`），并在 `handle_sidebar_press` 打开已打开/已信任 worktree 后确保激活工作区滚入可见区；
  - `close_workspace` 在主工作区关闭且同仓库无其它打开成员时同步清理 `collapsed_groups` 与 `repo_worktrees`；`apply_git_refresh` 在仓库不再含 linked worktree 时同步清理 `shown_git_worktrees` 与 `collapsed_groups`。
- **状态**：**已修复**

### P2-4：违反依赖方向规范与单文件 `<= 1000` 行红线
- **关键点**：
  - `src/db/workspace_layout.rs` ↔ `src/app/state/workspace_layout.rs`
  - `src/db/service/chat.rs`（1017 行）、`src/app/update/pane.rs`（1013 行）、`src/app/state/lx/chat.rs`（1089 行）、`src/app/update/chat/mod.rs`（1147 行）
- **错误原因**：
  - `docs/standards/project-directory-structure.md` 规定 `db -> 仅 rusqlite 与标准库`、`app -> db（仅记录类型转换）`，但当前将 `Persisted*` 放在 `app/state/workspace_layout.rs`，让 `db/workspace_layout.rs` 反向导入 `app` 与 `tiling`。
  - 本次修改使 `src/db/service/chat.rs`（999 → 1017）与 `src/app/update/pane.rs`（1005 → 1013）越过 1000 行上限；`src/app/state/lx/chat.rs`（1085 → 1089）与 `src/app/update/chat/mod.rs`（1146 → 1147）亦在原超限状态上继续增加。
- **修复方案**：
  - 将 `PersistedWorkspaceLayout`、`PersistedTab`、`PersistedPane`、`PersistedAgent`、`PersistedAgentSlot` 与 `PersistedTileNode`/`PersistedTileLayout` 移入 `src/db/workspace_layout.rs`（仅依赖 `rusqlite`、`serde` 与 `std`），`src/app/state/workspace_layout.rs` 负责 `Workspace ↔ PersistedWorkspaceLayout` 与 `TileLayoutSnapshot ↔ PersistedTileLayout` 转换；
  - 按职责拆分子模块，使本特性改动并超限的生产文件（`src/db/service/chat.rs`、`src/app/update/pane.rs`，以及如可行同步拆分 `src/app/state/lx/chat.rs` 与 `src/app/update/chat/mod.rs`）全部回落至 `<= 1000` 行。
- **状态**：**已修复**

### P2-5：标准规范与特性文档未同步 `0c9c228a`（移除 `OpenWorktree`）及代码最新结构
- **关键点**：
  - `docs/standards/tui-design-requirements.md`（L21、L39、L43）
  - `docs/feature/sidebar-git-worktrees-and-agent-persistence/design.md`
  - `docs/feature/sidebar-git-worktrees-and-agent-persistence/task.md`
- **错误原因**：
  - `0c9c228a` 已移除 `OpenWorktree` 菜单项与 `WorktreeOpen` 模态，并将菜单命令拆为 `ShowGitWorktrees` / `HideGitWorktrees`，但 `tui-design-requirements.md` L39 仍整段保留“worktree 对话框”规范，L21/L43 仍残留 `Open 对话框` / `worktree 对话框打开条目`；`design.md` 与 `task.md` 仍记录 `OpenWorktree`、`ToggleGitWorktrees`、旧测试路径与字段名。
- **修复方案**：
  - 同步清理 `docs/standards/tui-design-requirements.md`、更新 `design.md` 与 `task.md` 至最新实现与本次 P0–P3 修复状态。
- **状态**：**已修复**

---

## P3 — 低优先级优化与测试缺口

### P3-1：`TileLayout::from_snapshot` 对 `ratio` 校验不够严谨
- **关键点**：`src/tiling.rs`（`from_snapshot`）
- **错误原因**：非法 `ratio <= 0.0` 或 `>= 1.0` 被静默 `clamp(0.1, 0.9)` 接受，而超宽/超高屏幕合法产生的 `< 0.1` 或 `> 0.9` 比例（如 200 列下 `min_width = 10` 时为 `0.05`）重启后被强行截断。
- **修复方案**：拒绝 `!ratio.is_finite() || *ratio <= 0.0 || *ratio >= 1.0` 的损坏比例并返回 `None`，合法 `(0.0, 1.0)` 比例原样保留。
- **状态**：**已修复**

### P3-2：缓存淘汰、菜单细节与过期注释优化
- **关键点**：
  - `src/db/service/workspace.rs`（`DeleteWorkspaceHistory`）：删除历史工作区后同步 `self.cached_layouts.remove(&canonical_path(&path))`，防止缓存命中跳过后续持久化。
  - `src/app/state/workspace_layout.rs`（L242）：`identify_agent(&launch.command)` 按首词切分以兼容带参数启动命令。
  - `src/app/update/menu.rs`（`open_agent_menu`）：当 Prompt 树已加载且原绑定页已被删除时，将 `bound` 判定为 `false`（显示 `Remove title` 而非 `Unbind recent`）。
  - `src/app/update/menu.rs`（`open_workspace_menu`）：仅对 git 工作区（`workspace.git.is_some()` 或首次未刷新）在打开右键菜单时异步刷新 git 元数据，避免对普通目录频繁派生 `git` 进程。
  - `src/event/mod.rs`（L284）：更新 `git_inflight` 注释为仅服务于 `PromptWorktreeListed`。
- **状态**：**已修复**

### P3-3：补充 P0–P3 专项回归单元测试
- **关键点**：
  - `src/event/tests/layout_persistence.rs`
  - `src/db/service/layout/tests.rs`
  - `src/app/update/worktree/tests.rs`
  - `src/ui/left_panel/tests/git_worktrees.rs`
  - `src/tiling/tests.rs`
- **待补场景**：
  1. linked worktree 带 `git_pending` 启动时 `pump_lazy_chat_loads` 等待 `GitRefreshed` 后再用真实 `repo_root` 加载并保留会话；
  2. `pending_lazy_load` / `loading_session` 期间 `try_send` / `/compact` / `/fork` / `/rewind` / `!shell` 拦截测试；
  3. 动态打开工作区 `RestoreWorkspaceLayout` 后同轮立即可触发懒加载与新 PTY 对齐；
  4. 同 `cwd` 重复工作区关闭主工作区保存快照且副本不覆盖；
  5. 重复主 checkout 共存时 `workspace_rows` 分组归位、`open_worktree_checkout` 插入位置、`workspace_drop_index` 落点与非规范化路径去重；
  6. 点击失效 `UnopenedWorktree` 目录报错与右击关闭旧菜单；
  7. `/model`、`!cmd`、`on_session_deleted` 标脏与 `restoring_agent` 5 秒超时收敛；
  8. `TileLayout::from_snapshot` `ratio <= 0.0 / >= 1.0` 拒绝与极端合法比例保留、`DeleteWorkspaceHistory` 清缓存与 `ai-web` / 原生错配数据防御。
- **状态**：**已修复**
