# 侧栏 Agents 绑定/标题刷新与后台 External 任务面板修复设计

## 1. 背景与问题清单

本次任务包含 4 个独立但均围绕“左侧 Agents 生命周期同步”与“后台任务面板 External 交互”的缺陷修复：

1. **Bug 1（侧栏 Agents 退出重开后 `recent` 绑定串联）**：左侧 `Agents` 条目退出回到 shell（保留 `exited` 占位）后，在同一窗格重新打开其他有对话的 Agent 时，之前关闭/退出条目的 `recent` 绑定（`AgentTitleOverride.prompt`）及自定义标题被无条件继承到新打开的 Agent 条目中。
2. **Bug 2（外部 CLI Agent 新建会话后侧栏 `title` 残留）**：`opencode`、`codex`、`claude`、`agy` 等外部 Agent 在运行中执行 `/new` / `/clear` 开启新会话且尚无标题时，左侧 `Agents` 条目依然显示上一会话的旧标题，未兼容无 `title`（显示 `(no title)`）的状态。
3. **Bug 3（后台任务面板 `External` 展开工具大折叠后自动隐藏 + 视口锚定对齐）**：在后台任务面板 `TaskTab::External` 详情区点击展开工具大折叠（`ToolSummary`）后，下一次后台列表回投会清空全部折叠状态导致大折叠自动收起；同时缺少主 `lx` / `Agents` / `Btw` 已具备的块级视口锚定补偿。
4. **Bug 4（主消息列表点击 `external` 工具卡片打开了 `subagent` 后台管理）**：在 `lx` 主消息列表中点击 `hybrid_agent` 工具卡片内的外部 Agent 链接行时，错误打开了 `TaskTab::Agents`（子代理页签）而非 `TaskTab::External`（外部 Agent 页签）。

---

## 2. 已确认的边界决策（Grill Me 收口）

| 编号 | 决策项 | 确认结论 |
| --- | --- | --- |
| D1 | 窗格 Agent 退出后再启动新 Agent 时旧 `terminal_agent_title` 处理 | **彻底清空整条 `terminal_agent_title`**（包含 `recent` 绑定与纯文本自定义标题），同时保留退出态（`exited`）在侧栏的既有占位可见性；仅在应用重启恢复/原地 `RestartAgent` 场景继续保留 |
| D2 | 同一运行中 Agent 内部切会话（`/new`、`/resume`、`Bind session`）时 `terminal_agent_title` 处理 | **保留不变**：仅在退出重开（`was_exited`）或切换 Agent 种类（`kind_changed`）时自动清空，避免用户在同窗格内 `/new` 继续同一 Prompt 任务时误拆 `recent` 绑定 |
| D3 | 外部 Agent 的 OSC 标题从具体会话标题回落到默认品牌/空标题时的会话处理 | **直接解绑 `terminal_agent_session = None`**（对齐 `lx` 收到 `OSC 777;lx-session;none` 的语义），侧栏立即回退 `(no title)`，且 `Restart`/重启工作区不会误拉回旧会话；待新会话发消息后再自动绑定 |
| D4 | `TaskTab::External` 折叠体验对齐范围 | **状态迁移 + 块级视口锚定一并补齐**：`apply_external_runs_loaded` 迁移 5 项折叠/视图状态与 `available_models`，同时在 `resolve_task_external_visible` 中补齐与主 `lx` / `Agents` / `Btw` 一致的 `anchor_before` / `anchor_row` 块级视口锚定补偿 |

---

## 3. 详细根因与技术方案

### 3.1 Bug 1：侧栏 Agents 退出重开后 `recent` 绑定串联

#### 根因分析
- 左侧 `Agents` 条目的 `recent` 绑定存储在 `Pane::terminal_agent_title: Option<(AgentKind, AgentTitleOverride)>`（`src/app/state/pane.rs:179`），其中 `AgentTitleOverride { text: String, prompt: Option<AgentPromptRef> }`（`src/app/state/pane.rs:55-69`）。
- 侧栏右键 `Close`（`src/app/update/menu/agent.rs:284` `close_terminal_agent`）会直接销毁 `Pane`，不会跨窗格残留。
- 实际触发串联的路径是窗格内 Agent 退出回到 shell 后，再在同一窗格启动新 Agent / 打开其他有对话的 Agent：
  1. 退出时 `update_pane_agent(state, id, None)`（`src/app/update/pane/runtime.rs:229-271`）清空了 `terminal_agent_session` 与 `terminal_agent_command`，但保留了 `terminal_agent_title` 并置 `pane.terminal_agent_exited = true`。
  2. 新 Agent 启动时 `update_pane_agent(state, id, Some(next))`（`src/app/update/pane/runtime.rs:278-280`）无条件执行：
     ```rust
     if let Some((_, existing_title)) = pane.terminal_agent_title.take() {
         pane.terminal_agent_title = Some((next.kind, existing_title));
     }
     ```
     即使 `was_exited == true`（从已退出态重新启动）或 `kind_changed == true`（跨种类替换），旧的 `terminal_agent_title`（含 `prompt: Some(AgentPromptRef)` 的 `recent` 绑定）也会被强行挂载到新 Agent 上。

#### 关键修改设计
1. **修改 `src/app/update/pane/runtime.rs` 的 `update_pane_agent`（`Some(next)` 分支）**：
   - 当 `was_exited` 为真，或 `previous_kind` 与 `next.kind` 不同，或已有 `terminal_agent_title` 的 `AgentKind` 与 `next.kind` 不同时，清空 `pane.terminal_agent_title = None`，并记录 `title_cleared = true`。
   - 正常持续运行（同 `kind` 且 `!was_exited`）、应用重启恢复（`restore_workspace_layout` 在 `src/db/service/layout.rs:210-215` 已预设 `terminal_agent_exited = false` 且 `pane.agent = Some(kind)`）以及 `RestartAgent`（保持运行态同 `kind`）均不触发清空，完整保留原有绑定。
   - 若清空了 `terminal_agent_title`，定位窗格所属 `workspace_idx` 并调用 `super::super::clear_pending_agent_title_sync_if_unbound(state, workspace_idx)`，避免残留无效的 300ms Prompt 标题防抖同步定时器。
2. **补齐 `src/event/session.rs` 的 `apply_polled_pane_agent` 同类 Agent 快重启路径（Review P1-1）**：
   - 300ms 轮询间隔内退出并立即启动同类 Agent（`pid_replaced && prev_same_kind` 且 `!keep_matching_lx_session`）不会经过 `snapshot == None` 中间态，需在该分支同步清空 `target.terminal_agent_title.take()`，并在释放借用后调用 `clear_pending_agent_title_sync_if_unbound(state, workspace_idx)` 与 `close_agent_overlays_for_pane(state, id)`。

#### 关键代码（目标实现）
```rust
// src/app/update/pane/runtime.rs — update_pane_agent Some(next) 分支
let should_clear_title = was_exited
    || previous_kind.is_some_and(|prev| prev != next.kind)
    || pane
        .terminal_agent_title
        .as_ref()
        .is_some_and(|(title_kind, _)| *title_kind != next.kind);
let mut title_cleared = false;
if should_clear_title {
    title_cleared = pane.terminal_agent_title.take().is_some();
} else if let Some((_, existing_title)) = pane.terminal_agent_title.take() {
    pane.terminal_agent_title = Some((next.kind, existing_title));
}
```
在释放 `pane` 可变借用后（`identity_changed` 处理前）：
```rust
if title_cleared
    && let Some(workspace_idx) = state
        .workspaces
        .iter()
        .position(|ws| ws.tabs.iter().any(|tab| tab.pane(id).is_some()))
{
    super::super::clear_pending_agent_title_sync_if_unbound(state, workspace_idx);
}
```

#### 既有测试兼容性
- `src/app/state/pane/tests.rs:204` 的 `update_pane_agent_preserves_override_across_kind_change` 原本断言跨种类保留旧标题，与新边界 D1/D2 相反；需更新为断言**跨种类切换与退出后重开均清空 `terminal_agent_title`（含 `recent` 绑定）**，并保留 `update_pane_agent_retains_override_on_exit_and_clears_without_override` 与 `update_pane_agent_keeps_override_for_same_kind`。

---

### 3.2 Bug 2：外部 CLI Agent 新建会话后侧栏 `title` 残留，兼容无 `title`

#### 根因分析
UI 与状态层已完整支持 `AgentSessionBinding.title == None`（`src/ui/left_panel/agents.rs:449-457` 会回退渲染 muted `"(no title)"`）。旧标题残留由会话同步层的 3 个缺陷叠加造成：

1. **缺陷 A（新 `session_id` 尚无标题时错误继承旧标题）**：
   - `src/agent_session/matcher.rs:206`（Level 1 Claude PID）与 `matcher.rs:232`（Level 1 argv）：
     ```rust
     let title = lookup_title(sessions, pid_session).or_else(|| pane.current_title.clone());
     ```
     当 Claude PID 文件已切到新 `session_id` 且新会话在 `sessions` 中尚无标题（`None`）时，`.or_else(|| pane.current_title.clone())` 直接把上一个会话的旧标题写入了新会话！
2. **缺陷 B（OSC 标题回落到默认/空标题时无解绑通道）**：
   - 当用户在 `opencode` / `codex` / `claude` / `agy` 内执行 `/new` 或 `/clear` 时，终端 OSC 标题从具体会话名（如 `"OC | Fix auth"` / `"✳ Fix auth"` / `"Codex - Fix auth"`）回落为默认品牌标题（`"OpenCode"` / `"Claude Code"` / `"Codex"` / `"Antigravity"`）或空串。
   - `normalize_osc_title`（`src/agent_session/matcher.rs:42-113`）将其规范化为 `None`。
   - `match_workspace_sessions` Level 2（`matcher.rs:250-256`）直接 `continue`，且 `SessionBindingUpdate` 只有绑定/更新语义，**没有解绑（`unbind`）指令**，导致旧 `session_id` 与旧 `title` 永久滞留，直到用户发新消息并触发 Level 2/3。
3. **缺陷 C（同会话与跨会话标题更新语义区分）**：
   - **换会话（`session_id` 变化）**：新会话允许 `title: None`，绝对不能继承旧 `current_title`（Level 1/2/3 与 `sync_pane_agent_session` 的 `else` 分支均直接写入 `clean_title`）；
   - **同会话（`session_id` 不变）**：保留既有契约（`activate_restarts_when_not_in_shell_and_sync_preserves_manual_and_title`），即同会话传入 `title: None` 时不覆写原标题，避免会话跌出发现窗口或仅传 ID 时误清标题；外部 Agent `/new` 清空标题通过“跨会话 `title: None`”与“OSC 重置解绑”两条路径覆盖。

#### 关键修改设计

1. **在 `PaneProbeInput` 增加 `osc_reset_to_default: bool`（`src/agent_session/matcher.rs`）**：
   - 在 `src/event/agent_session.rs` 的 `maybe_schedule_sync`（L338-342）处，`AgentSessionTracker` 已经维护了 `last_osc_titles: HashMap<PaneId, Option<String>>`。
   - 比较本次 `osc_title` 与上次 `prev_osc_title` 经 `normalize_osc_title(snap.kind, ...)` 规范化后的结果：
     ```rust
     let prev_osc_norm = tracker
         .last_osc_titles
         .get(&pane_id)
         .and_then(|opt| opt.as_deref())
         .and_then(|t| normalize_osc_title(snap.kind, t));
     let next_osc_norm = osc_title
         .as_deref()
         .and_then(|t| normalize_osc_title(snap.kind, t));
     let osc_reset_to_default = snap.kind != AgentKind::Lx
         && prev_osc_norm.is_some()
         && next_osc_norm.is_none();
     ```
   - **关键保护（边沿触发）**：因为 `maybe_schedule_sync` 可能在 `inflight_sync == true` 时提前返回，或者一帧里 OSC 刚变化但还没调度，所以应把“待消费的 OSC 重置标记”记录在 `AgentSessionTracker::pending_osc_reset: HashSet<PaneId>` 中：
     - 观测到 `prev_osc_norm.is_some() && next_osc_norm.is_none()` 时插入 `pending_osc_reset.insert(pane_id)`；
     - 观测到 `next_osc_norm.is_some()` 时移除 `pending_osc_reset.remove(&pane_id)`；
     - 实际发起同步（构建 `PaneProbeInput`）时读取并消费 `tracker.pending_osc_reset.remove(&pane_id)` 写入 `input.osc_reset_to_default`；
     - `clear_pane` / `retain_panes` 同步清理 `pending_osc_reset`。
   - 这样保证：
     - 从未设置过具体 OSC 标题的窗格（例如一开始就是 `"Codex"`）绝不会误触发解绑；
     - 手动 `Bind session` 后只要 OSC 没从具体标题回落到默认标题，不会被误解绑；
     - 即使在 `inflight_sync` 期间发生 `/new`，重置边沿也不会丢失！

2. **扩展 `SessionBindingUpdate` 支持解绑（`src/agent_session/matcher.rs`）**：
   - 将 `session_id: String` 改为 `session_id: Option<String>`（`Some(id)` 表示绑定/更新，`None` 表示解绑当前会话，使侧栏回退 `(no title)`）。
   - `normalize_osc_title` 中 Claude 的 Braille spinner 前缀剥离扩展为 `'⠁'..='⣿'`，避免前段 spinner 帧（如 `'⠁'`）逃逸归一化（Review P3-1）。
   - **Level 1（Claude PID / argv）**：
     - 当 `session_changed`（`pane.current_session_id.as_deref() != Some(pid_session.as_str())`）时，**严禁**回退 `pane.current_title`：`title = lookup_title(sessions, pid_session)`（新会话无标题即为 `None`）。
     - 当同 `session_id` 时保留 `.or_else(|| pane.current_title.clone())`，避免未在发现窗口命中时误清旧标题。
     - argv 分支同理：若 `argv_id` 与 `pane.current_session_id` 不同，不继承 `pane.current_title`。
   - **Level 2（OSC 标题匹配与重置解绑）**：
     - 若 `osc_norm` 为 `None` 且 `pane.osc_reset_to_default` 为真且 `pane.current_session_id.is_some()`：
       - 标记 `resolved_panes.insert(pane.pane_id)`（不再进入 Level 2.5，也不把旧会话加入 `claimed_sessions`）；
       - 产出解绑更新：`SessionBindingUpdate { pane_id, kind, session_id: None, title: None, expected_pid: pane.pid, mark_argv_consumed: None }`。
       - 注意：若 Level 1 已解析（如 Claude PID 文件已更新为新 `session_id`），`resolved_panes` 已包含该窗格，不会走 Level 2 误解绑新 PID 会话！
   - **Level 2.5 / Level 3**：统一产出 `session_id: Some(...)`；Level 3 切换至新 `newest.id` 时直接写入 `newest.title.clone()`（允许 `None`）。

3. **更新 `apply_sync_updates` 与 `bind_session.rs`**：
   - `src/event/agent_session.rs`:
     - `group_pre_claimed` 仅对 `Some(sid)` 插入；
     - `apply_sync_updates`：
       - `Some(session_id)` → 保持 `pane.terminal_agent_pid == update.expected_pid` 校验并调用 `update::sync_pane_agent_session`；
       - `None`（解绑）→ 当 `update.expected_pid` 为 `None` 或与 `pane.terminal_agent_pid` 一致时均放行（防止在途首次探测到 PID 导致解绑边沿丢失，Review P2-1），调用 `update::clear_pane_agent_session_from_sync(state, pane_id, kind)`（清空 `pane.terminal_agent_session = None`、`pane.terminal_session_cwd = None`，若存在非手动 `terminal_agent_worktree` 一并清空，并 `mark_pane_layout_dirty`）。
   - `src/app/update/bind_session.rs`：
     - 保持 `sync_pane_agent_session` 既有契约（换会话允许 `title: None`，同会话 `None` 保留原标题）；
     - 新增 `pub fn clear_pane_agent_session_from_sync(state: &mut AppState, pane_id: PaneId, kind: AgentKind) -> bool`。

---

### 3.3 Bug 3：后台任务面板 `External` 展开工具大折叠自动隐藏 + 视口锚定对齐

#### 根因分析
1. **自动收起主因**：
   - 点击 `External` 详情区中的工具大折叠（`CardTarget::ToolSummary`）经 `toggle_external_card`（`src/app/update/chat/hybrid_page.rs:138`）调用 `run.chat.toggle_summary_group(&message_id, &anchor_call_id)`，将展开记录写入 `run.chat.detail_expanded`。
   - 随后只要发生 `DaemonEvent::ExternalAgentUpdated`（`src/app/update/chat/daemon.rs:908`）或 `open_external_page`（`hybrid_page.rs:33`），就会触发 `Effect::LoadExternalAgents` → `handle_load_external_agents`（`src/event/chat/hybrid/sync.rs:19`）重建全新的 `ExternalAgentRunView`（内部的 `LxChat::new()` 折叠表全为空）。
   - 回投到 `apply_external_runs_loaded`（`src/app/update/chat/hybrid.rs:184`）时直接整表覆盖：
     ```rust
     target.lx.external_agents.runs = runs;
     ```
     **没有**像 `ExternalAgentsState::upsert_run`（`src/app/state/lx/hybrid.rs:494-508`）那样按 `agent_id` 从旧 `run` 迁回折叠状态与 `available_models`，导致用户刚展开的大折叠与思考/工具卡片全部被瞬间清空收起。
2. **全量后台管理面板审计结论**：
   - `TaskTab::Agents`（`src/app/update/chat/subagent.rs:333-407, 450-478`）：`set_subagent_list` 只同步元数据不重建 `run.chat`，`on_subagent_loaded` 只原地替换 `run.chat.messages`，保留 `detail_expanded` / `thinking_toggled` / `expanded_user_messages`，且具备完整块级视口锚定。**无此问题。**
   - `TaskTab::Btw`（`src/app/update/chat/btw/events.rs:126`）：`on_thread_loaded` 有 `if thread.loaded { return false; }` 守卫，且具备完整块级视口锚定。**无此问题。**
   - `TaskTab::Processes` 与 OpenClaw `/tasks`、`/notices`：不使用 `LxChat` / `ToolSummary`。**不涉及。**
3. **块级视口锚定差距**：
   - `resolve_task_external_visible`（`src/app/update/chat/viewport_task.rs:48-119`）缺少 `anchor_before` / `anchor_row` 补偿，展开或收起靠近视口底部的大折叠时无法像主 `lx`、`Agents`、`Btw` 那样按块级锚点稳住阅读行。

#### 关键修改设计

1. **在 `ExternalAgentsState` 抽取公共迁移方法并用于 `replace_runs`（`src/app/state/lx/hybrid.rs`）**：
   - 抽取私有辅助函数 `preserve_run_view_state(existing: &mut ExternalAgentRunView, next: &mut ExternalAgentRunView)`，复用于 `upsert_run` 与新增的 `replace_runs(&mut self, runs: Vec<ExternalAgentRunView>)`：
     ```rust
     fn preserve_run_view_state(
         existing: &mut ExternalAgentRunView,
         next: &mut ExternalAgentRunView,
     ) {
         if next.available_models.is_empty() && !existing.available_models.is_empty() {
             next.available_models = std::mem::take(&mut existing.available_models);
         }
         next.chat.detail_expanded = std::mem::take(&mut existing.chat.detail_expanded);
         next.chat.thinking_toggled = std::mem::take(&mut existing.chat.thinking_toggled);
         next.chat.expanded_user_messages =
             std::mem::take(&mut existing.chat.expanded_user_messages);
         next.chat.suppressed_prompt_header = existing.chat.suppressed_prompt_header.take();
         next.chat.report_expand_steps = std::mem::take(&mut existing.chat.report_expand_steps);
     }

     pub fn replace_runs(&mut self, mut runs: Vec<ExternalAgentRunView>) {
         let mut existing_by_id: std::collections::HashMap<String, ExternalAgentRunView> =
             std::mem::take(&mut self.runs)
                 .into_iter()
                 .map(|run| (run.agent_id.clone(), run))
                 .collect();
         for run in &mut runs {
             if let Some(mut existing) = existing_by_id.remove(&run.agent_id) {
                 preserve_run_view_state(&mut existing, run);
             }
         }
         self.runs = runs;
         self.cards_dirty = true;
     }
     ```
   - 在 `apply_external_runs_loaded`（`src/app/update/chat/hybrid.rs:184`）改为调用 `target.lx.external_agents.replace_runs(runs);`。

2. **补齐 `TaskTab::External` 块级视口锚定（对齐 `Agents` / `Btw`）**：
   - 在 `src/ui/main_content/lx/task/external.rs` 中复用已有的 `detail::anchor_before` / `detail::anchor_row` 新增两个薄封装：
     - `pub(crate) fn anchor_before(rect: Rect, lx: &Lx, cache: &mut PaneCache, scroll: usize) -> Option<history::HistoryAnchor>`
     - `pub(crate) fn anchor_row(rect: Rect, lx: &Lx, cache: &mut PaneCache, anchor: &history::HistoryAnchor) -> Option<usize>`
   - 在 `src/app/state/lx/task.rs` 的 `TaskPage` 新增 `pub external_rows_dirty: bool`（默认 `false`）：
     - 在 `toggle_external_card`（`hybrid_page.rs`）、`collapse_sticky_summary` 的 `TaskExternal` 分支（`sticky.rs`，Review P1-2）、`apply_external_runs_loaded` / `apply_external_run_update` / `select_task_external` / `sync_external_window_active` 切实例（`hybrid.rs`，Review P2-3）、`open_external_page` 导致内容变化时置 `page.external_rows_dirty = true`；其中 `sync_external_window_active` 在 `selected_id` 变更时同步重置 `external_scroll = 0; external_follow = true;`。
   - 在 `src/app/update/chat/viewport_task.rs` 的 `resolve_task_external_visible` 中对齐 `resolve_task_btw_visible` / `resolve_task_agents_visible`：
     1. 重算前：当 `!page.external_follow && (page.external_rows_dirty || page.external_total_rows == 0)` 时，先调用 `external::anchor_before(output, &target.lx, cache.pane(*pane), page.external_scroll)` 捕获当前阅读锚点；
     2. 调用 `external::detail_rows` 与 `external::ready_view` 重算新总行数 `total` 与可视行数 `visible`；
     3. 计算 `should_follow = page.external_follow || total <= visible.saturating_add(1)`；非跟随时若捕获了 `anchor`，调用 `external::anchor_row` 获取新行号并按 `delta = new_row as isize - anchor.row as isize` 补偿 `external_scroll`；
     4. 复位 `page.external_rows_dirty = false`；若 `prev_follow != should_follow || prev_scroll != next_scroll`，再用最新状态二次调用 `external::ready_view` 校准 `external_visible`、`external_scroll` 与 `suppressed_prompt_header`（Review P2-2）。

---

### 3.4 Bug 4：消息列表点击 `external` 工具卡片错误打开 `subagent` 后台管理

#### 根因分析
- `src/ui/main_content/lx/history/tool.rs:689-703` 的 `agent_links_with_group` 同时匹配了 `Subagent` 和 `Hybrid`：
  ```rust
  pub(super) fn agent_links_with_group(
      call: &ToolCallView,
      width: u16,
      in_group: bool,
  ) -> Vec<(usize, String)> {
      match call.detail.as_deref() {
          Some(crate::app::state::ToolDetailView::Subagent(_)) => {
              subagent::agent_links_with_group(call, width, in_group)
          }
          Some(crate::app::state::ToolDetailView::Hybrid(view)) => {
              hybrid::external_agent_links_with_group(call, view, width, in_group)
          }
          _ => Vec::new(),
      }
  }
  ```
- 而 `src/ui/main_content/lx/history/snapshot/steps.rs` 在合并组（L446-465）与独立卡片（L494-512）中，**先**遍历 `tool::body_agent_links` / `tool::agent_links`（两者均委托 `agent_links_with_group`）把结果登记为 `CardKind::AgentLink { agent_id }`（点击打开 `TaskTab::Agents`），**后**遍历 `tool::external_agent_links_with_group` 把同一行登记为 `CardKind::ExternalAgentLink { agent_id }`（点击打开 `TaskTab::External`）。
- 命中检测取第一条匹配的 `CardRegion`，因此所有 `hybrid_agent` 卡片的链接行都被前面的 `CardKind::AgentLink` 抢先命中，永远落到 `open_agent_page`（子代理页签）！

#### 关键修改设计
- 在 `src/ui/main_content/lx/history/tool.rs:689-703` 中，从 `agent_links_with_group` 移除 `Some(ToolDetailView::Hybrid(view))` 分支，使其**只返回 `ToolDetailView::Subagent` 的链接**；`ToolDetailView::Hybrid` 唯一由 `external_agent_links_with_group` 返回并登记为 `CardKind::ExternalAgentLink`。
- 检查 `tool::agent_links_with_group` 的所有调用方（经 codegraph 验证仅 `tool::agent_links` 与 `group::body_agent_links`，均专用于 `CardKind::AgentLink`），无其他副作用。

#### 关键代码（目标实现）
```rust
// src/ui/main_content/lx/history/tool.rs
pub(super) fn agent_links_with_group(
    call: &ToolCallView,
    width: u16,
    in_group: bool,
) -> Vec<(usize, String)> {
    match call.detail.as_deref() {
        Some(crate::app::state::ToolDetailView::Subagent(_)) => {
            subagent::agent_links_with_group(call, width, in_group)
        }
        _ => Vec::new(),
    }
}
```

---

## 4. 风险与回滚点

1. **Bug 1（`update_pane_agent`）**：需核对 `restore_workspace_layout` 与 `restart_terminal_agent` 路径在恢复/重启时 `was_exited == false` 且 `previous_kind == Some(next.kind)`，确保不会误清正常重启或应用重载后的 `recent` 绑定。
2. **Bug 2（外部 Agent OSC 重置解绑）**：严格使用“具体标题 → 默认/空标题”的边沿触发（`prev_osc_norm.is_some() && next_osc_norm.is_none()`），确保不依赖 OSC 标题的 Agent 或从未设置过标题的窗格不会误解绑；已知边界限制：若窗格从 DB 恢复后在 `/new` 前从未设置过具体 OSC 标题（始终为默认标题），或 Claude 执行 `/new` 后 PID 文件尚未刷新，则需等待新会话落盘/PID 切换后通过 Level 1/Level 3 切换。
3. **Bug 3（`External` 折叠迁移与锚定）**：`replace_runs` 与 `upsert_run` 共用同一份 `preserve_run_view_state`，避免后续新增折叠字段时两处不同步；锚定逻辑复用 `detail::anchor_before` / `detail::anchor_row`，与 `Agents` / `Btw` 保持同一套缓存口径。
4. **Bug 4（`agent_links_with_group`）**：改动极小且单一，回归测试同时覆盖独立 `hybrid_agent` 卡片与合并组内的 `hybrid_agent` 卡片。

---

## 5. 验证策略

- **单元测试（按模块下沉）**：
  - `src/app/state/pane/tests.rs` & `src/app/update/pane/runtime_tests.rs`：覆盖 Bug 1（退出重开清空 `recent` 绑定、跨种类清空、同运行中 Agent 切会话保留、应用恢复保留）。
  - `src/agent_session/matcher/tests.rs` & `src/event/agent_session/tests.rs` & `src/app/update/bind_session/tests.rs`：覆盖 Bug 2（Claude PID 切新无标题会话不继承旧标题、OpenCode/Codex/Claude/Agy OSC 从具体标题回落默认标题触发解绑、从未有过 OSC 标题不误解绑、`inflight_sync` 期间边沿不丢失、同会话标题变为 `None` 正确清空但未在列表命中时不误清）。
  - `src/app/update/chat/tests/hybrid.rs` & `src/ui/main_content/lx/task/tests/`：覆盖 Bug 3（`apply_external_runs_loaded` 保留 `ToolSummary` 大折叠 / `thinking_toggled` / `expanded_user_messages` / `available_models`、以及展开/收起大折叠时 `resolve_task_external_visible` 块级视口锚定补偿）。
  - `src/ui/main_content/lx/history/tests/cards.rs`：覆盖 Bug 4（独立与合并组内 `hybrid_agent` 卡片点击返回 `CardTarget::OpenExternalAgent`，绝不返回 `CardTarget::OpenAgent`，点击后打开 `TaskTab::External` 并定位到对应 `agent_id`）。
- **静态与编译校验**：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、受影响模块及全量 `cargo test`。
