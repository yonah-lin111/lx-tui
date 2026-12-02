# 任务清单：侧栏 Remote Workspace（远程工作区）与持久化

> **关联设计文档**：`docs/feature/sidebar-remote-workspace/design.md`
> **状态：已完成**（含自定义主机名称 / OS 扩展及 P0–P3 审查修复）

---

## 实施阶段总览

按依赖自底向上分为 **7 个阶段**，每个阶段完成后均对受影响模块执行精准 `cargo test`；阶段内无文件重叠的子任务可按需并行委派给 `simple-task` / `complex-task`（最大并行 3 个）。

```text
Phase 1 (状态模型 & 文案样式)
   ↓
Phase 2 (SQLite 持久层 & 启动恢复)
   ↓
Phase 3 (新建工作区双 Tab 模态：App + Input + UI + Event)
   ↓
Phase 4 (左侧栏 WS 样式/菜单/History + Agents 空态)
   ↓
Phase 5 (右侧栏 Prompt & Todo Remote 作用域适配)
   ↓
Phase 6 (Event 循环 PTY 拦截、自动 SSH 连接、安全断连 & 热重载)
   ↓
Phase 7 (规范文档同步、全量 Review 与精确校验)
```

---

## Phase 1：核心状态模型、样式 Token 与英文文案

- [x] **1.1 扩展工作区领域模型与逻辑键原语**
  - 文件：`src/app/state/workspace.rs`、`src/app/state.rs`
  - 关键改动：
    - 新增 `REMOTE_WORKSPACE_KEY_PREFIX = "remote://"`、`remote_workspace_key`、`parse_remote_workspace_key`、`is_remote_workspace_key`；
    - 新增 `WorkspaceRemote { host_id, display_target, scope_key, host_available }`；
    - `Workspace` 增加 `pub remote: Option<WorkspaceRemote>`，新增 `Workspace::single_remote`、`is_remote`、`remote_host_id`、`is_remote_available`、`persistence_key`；
    - 更新 `Workspace::repo_key()` 优先返回 `remote.scope_key`；
    - `WorkspaceIdentity` 增加 `pub remote: Option<String>` 并更新 `Workspace::identity()`；
    - 更新 `AppState::to_persisted_active_workspaces()` 使用 `ws.persistence_key()` 并填充 `is_remote`；
    - `AppState` 新增只读查询 `pane_belongs_to_remote_workspace(PaneId)`、`remote_workspace_host_for_pane(PaneId)`、`find_remote_workspace_index(&str)`、`opened_remote_host_ids()`。
  - 单测：`src/app/state/tests.rs` 补充 `remote_workspace_key` 解析、`cwd == None` + `repo_key`/`persistence_key`、`identity()` 单元测试。

- [x] **1.2 扩展 `PaneRemoteStatus` 与 `WorkspaceHistoryEntry`**
  - 文件：`src/app/state/pane.rs`、`src/app/state/workspace_history.rs`
  - 关键改动：
    - `PaneRemoteStatus` 新增 `Disconnected { reason: Option<String> }`；
    - `Pane` 新增 `is_remote_disconnected()`、`has_remote_state()`、`remote_header_target()`；
    - `WorkspaceHistoryEntry` 新增 `pub remote_host_id: Option<String>` 与 `is_remote()`；
    - `WorkspaceHistoryPanel` 更新 `refresh_existence()`（不对 remote 调 `is_dir()`）并新增 `refresh_remote_availability(&mut self, settings: &RemoteSettings)`。
  - 单测：补充 `PaneRemoteStatus::Disconnected` 判定与 `WorkspaceHistoryPanel::refresh_remote_availability` 单元测试。

- [x] **1.3 新增样式 Token 与用户可见英文文案**
  - 文件：`src/ui/style.rs`、`src/ui/text/workspace.rs`、`src/ui/text/remote.rs`、`src/ui/text/mod.rs`、`src/ui/text/tests.rs`
  - 关键改动：
    - `style.rs` 新增 `pub fn workspace_remote() -> Style`（非加粗 `Color::Magenta`）；
    - `text/workspace.rs` 新增 `WORKSPACE_REMOTE_ICON = "◈"`、`NEW_WORKSPACE_TAB_LOCAL = "Local"`、`NEW_WORKSPACE_TAB_REMOTE = "Remote"`、`PROMPT_REMOTE_PREFIX = "remote:"`；
    - `text/remote.rs` 新增 `REMOTE_OPENED_TAG = "(opened)"`、`BUTTON_OPEN = " ↵ open "`、`MENU_RECONNECT_REMOTE = "Reconnect"`、`MENU_COPY_REMOTE_TARGET = "Copy target"`、`PANE_REMOTE_CONNECTING_SUFFIX = " (connecting…)"`、`PANE_REMOTE_DISCONNECTED_SUFFIX = " (disconnected)"`；
    - `text/tests.rs` 增加 `WORKSPACE_REMOTE_ICON.width() == 1` 与新文案非空/英文断言。

---

## Phase 2：SQLite 持久层、活跃列表恢复与安全删除防护

- [x] **2.1 升级 `db/workspace.rs` 与 `db/workspace_active.rs` 支持 `"type" = 'remote'`**
  - 文件：`src/db/workspace.rs`、`src/db/workspace_active.rs`
  - 关键改动：
    - `WorkspaceRecord` 新增 `pub is_remote: bool`；`list_workspaces` 读取 `"type"` 列；
    - 抽取 `workspace_row_type(path)`，替换 6 处硬编码 `'filesystem'`（`workspace.rs` 5 处 + `workspace_active.rs` 1 处），远程行默认 `is_trusted = 1`；
    - `workspace_row_path`、`delete_workspace`、`ensure_workspace_id_in_tx` 对 `is_remote_workspace_key` 走精确串匹配、跳过 `canonicalize`；
    - `list_workspace_history_entries` 对 `record.is_remote` 跳过 `is_dir` 与 `git::list_worktrees`，填入 `remote_host_id`；
    - `PersistedOpenWorkspace` 新增 `pub is_remote: bool`，`load_active_workspaces` 读取 `w."type"`。
  - 单测：`src/db/workspace/tests.rs`（已从 `src/db/workspace.rs` 拆分独立）与 `src/db/workspace_active/tests.rs` 补充远程工作区登记、改名、排序、活跃列表往返、级联删除与本地工作区混排测试。

- [x] **2.2 升级启动恢复、布局持久化与历史删除服务**
  - 文件：`src/db/service/active_workspaces.rs`、`src/db/service/layout.rs`、`src/db/service/workspace.rs`、`src/main.rs`
  - 关键改动：
    - `main.rs` 在调用 `load_workspace_history` / `restore_active_workspaces` 之前先初始化 `state.remote_config = config::remote::load_remote().unwrap_or_default()`；
    - `active_workspaces.rs::restore_active_workspaces` 对远程条目跳过 `is_dir` 与信任门，结合 `state.remote_config` 构造 `Workspace::single_remote`（`pty_active = false`、按 `host_id` 去重、保留自定义名与主机缺失态）；
    - `layout.rs` 全部将 `ws.cwd` 切换为 `ws.persistence_key()`；Remote 布局恢复跳过 `workspace_agent`；
    - `service/workspace.rs`：`workspace_index` 匹配 `persistence_key()`；`DeleteWorkspaceHistory` 对 remote 跳过 `.git` hide 检查且不把仍打开的 remote 写入 `workspace_hidden`。
  - 单测：`src/db/service/active_workspaces/tests.rs`、`src/db/service/layout/tests.rs` 补充：
    - 重启自动恢复已添加的远程工作区（且后台保持 `pty_active = false`）；
    - 主机配置已删除时仍恢复为 `host_available = false` 并保留 Prompt/Todo；
    - 同主机重复记录去重；
    - 远程工作区多 Tab/分屏布局保存与恢复（跳过 Agent）。

---

## Phase 3：新建工作区双 Tab 模态弹窗（`NewWorkspace`）

- [x] **3.1 App 浮层状态与按键路由**
  - 文件：`src/app/overlay/new_workspace.rs`（新增）、`src/app/overlay/mod.rs`、`src/input/mod.rs`
  - 关键改动：
    - 在 `overlay/new_workspace.rs` 实现 `NewWorkspaceTab`、`NewWorkspaceRemoteRow`、`NewWorkspace`（搜索过滤、循环移动、视口滚动、滚动条偏移、配置热刷新）；
    - `Overlay::input` / `input_mut` / `clear_selection` 按 `NewWorkspace.tab` 路由至 `input` 或 `remote_query`；
    - `src/input/mod.rs` 为 `OverlayKind::NewWorkspace` 映射 `Tab`/`BackTab` → `OverlayKey::Tab`、`Up`/`Down` → `OverlayKey::Up`/`Down`。
  - 单测：`src/app/overlay/new_workspace/tests.rs`（或 `src/app/overlay/tests.rs`）、`src/input/tests.rs`。

- [x] **3.2 App 更新逻辑（双 Tab 交互 + Remote Workspace 创建）**
  - 文件：`src/app/update/new_workspace.rs`（新增）、`src/app/update/remote_workspace.rs`（新增）、`src/app/update/dialog.rs`、`src/app/update/mod.rs`
  - 关键改动：
    - `open_new_workspace_dialog` 构造带 `state.remote_config` 与已开主机集合的双 Tab `NewWorkspace`（默认 `Local`）；
    - `apply_new_workspace_key` 处理 `Tab`、空输入 `Left`/`Right` 切 Tab、`Local` 提交流（保持二次确认）与 `Remote` 列表导航/清空/提交；
    - `create_remote_workspace(state, host_id)`：已开则直接 `switch_workspace`（D1）；未开则创建 `Workspace::single_remote`（复用历史自定义名）、推入 `Effect::RecordWorkspace` + `Effect::RestoreWorkspaceLayout`、切换 Prompt & Todo 作用域、退出 History 模式并聚焦主区；
    - `apply_overlay_paste` 仅在 `Local` Tab 启用本地路径规范化，`Remote` Tab 粘贴纯文本进搜索框。
  - 单测：`src/app/update/new_workspace/tests.rs` 覆盖双 Tab 切换、`Local` 二次确认回归、`Remote` 过滤/回车创建/重选防重切换/粘贴与清空。

- [x] **3.3 模态 UI 渲染与鼠标事件路由**
  - 文件：`src/ui/overlay/new_workspace.rs`（新增）、`src/ui/overlay/dialog.rs`、`src/ui/overlay.rs`、`src/event/overlay/new_workspace.rs`（新增）、`src/event/overlay/mod.rs`、`src/event/mouse/{press.rs,press/overlay_scrollbar.rs,drag/overlay.rs,wheel/overlay.rs,hover.rs}`
  - 关键改动：
    - `ui/overlay/new_workspace.rs` 实现 `new_workspace_shell`、`new_workspace_tab_rects`、`new_workspace_tab_at`、`new_workspace_input_rect`、`new_workspace_remote_rows_rect`、`new_workspace_remote_row_at`、`new_workspace_remote_scrollbar`、`new_workspace_button_at`、`render_new_workspace`；
    - Tab 条采用 `modal::render_plain` + `style::right_tab_active()` / `right_tab_hover()` / `muted()` + `│` 分隔；Remote Tab 双行列表显示 `(opened)` 徽标与 `▐` 滚动条；
    - `event/overlay/new_workspace.rs` 处理 Tab 点击、主机行单击选中/双击提交、底部按钮点击与点外关闭；
    - `press.rs` / `overlay_scrollbar.rs` / `drag/overlay.rs` / `wheel/overlay.rs` / `hover.rs` 补全 `NewWorkspace` Remote Tab 滚动条、滚轮与 Tab 悬停支持；
    - `event/overlay/mod.rs::overlay_input_rect` 指向 `new_workspace_input_rect`。
  - 单测：`src/ui/overlay/new_workspace/tests.rs`、`src/event/tests/overlay.rs` 覆盖几何、Tab 点击、双行命中、滚动条排除、双击提交与渲染断言；同步更新 `src/ui/overlay/dialog/tests.rs` 既有测试。

---

## Phase 4：左侧栏 WS 列表样式/菜单/历史与 Agents 强制空态

- [x] **4.1 Active 与 History 列表差异化渲染**
  - 文件：`src/ui/left_panel/mod.rs`、`src/ui/left_panel/history.rs`
  - 关键改动：
    - Active 列表：`workspace.is_remote()` 渲染 `◈ ` + `style::workspace_remote()`（`!is_remote_available()` 时用 `style::error()`），悬停/拖拽保持前景；
    - History 列表：`entry.is_remote()` 渲染 `◈ ` + `style::workspace_remote()`（`!entry.exists` 时用 `style::error()`）。
  - 单测：`src/ui/left_panel/tests/` 新增 `remote.rs` 覆盖 Active/History 的洋红样式、失效标红、激活 `❯`、悬停保留前景与截断对齐。

- [x] **4.2 History 打开/重命名/删除与防误删保护**
  - 文件：`src/app/update/workspace_history/{mod.rs,delete.rs}`、`src/app/update/dialog.rs`、`src/app/update/workspace.rs`
  - 关键改动：
    - `apply_workspace_history` 自动同步远程条目的 `exists` 与 `name_is_manual`；
    - `open_workspace_history_entry` 对 Remote 条目跳过 `is_dir` 与 `CheckTrust`，已开则切过去，未开则调用 `open_remote_workspace_from_history`（主机已删时以失效态打开并弹提示，允许查阅旧 Prompt/Todo）；
    - `delete_missing_workspace_history_entries` 修复 `L51` 仅删除 `!entry.exists` 的失效 Remote，绝不误删有效 Remote；
    - `commit_rename`（`Workspace` 与 `WorkspaceHistory`）、`close_workspace`、`sync_active_order_to_history` 统一通过 `persistence_key()` 同步落库。
  - 单测：`src/app/update/workspace_history/tests.rs` 与 `delete/tests.rs` 补充远程历史打开、重命名、拖拽排序与 `delete_missing` 不误删有效远程回归测试。

- [x] **4.3 左侧 Agents 强制空态与菜单精简**
  - 文件：`src/app/state/compact.rs`、`src/app/state/sidebar_agents.rs`、`src/app/update/menu/{mod.rs,agent.rs}`、`src/event/overlay/mod.rs`
  - 关键改动：
    - `agent_entries_for_workspace` 与 `agent_entry_count` 对 Remote 返回空 / 0；
    - `open_agents_blank_menu` 与右键命中对 Remote 禁止弹出 `New agent`；
    - `open_workspace_menu` 对 Remote 展示 `New terminal / Open prompt / Copy target / Rename / [Close]`，隐藏 worktree 与本地 `Copy path`；
    - `open_pane_menu` 对 Remote 窗格展示 `Split right / Split down / Open prompt / [Reconnect] / Remote terminal / [Disconnect remote] / [Close]`，隐藏本地目录操作；
    - `activate_menu` 实现 `MenuCommand::CopyRemoteTarget` 与 `MenuCommand::ReconnectRemote`。
  - 单测：`src/app/update/tests.rs`（或菜单子测试文件）补充 Remote 工作区菜单、Remote 窗格菜单（连接中/已连接/已断开三态）、Agents 空态及空白右键屏蔽测试。

---

## Phase 5：右侧栏 Prompt 与 Todo 的 Remote 作用域适配

- [x] **5.1 Prompt 面板适配（隔离、隐藏 `[refDir]`、底边框身份）**
  - 文件：`src/ui/right_panel/mod.rs`、`src/ui/right_panel/prompt/{mod.rs,geometry.rs}`、`src/ui/text/workspace.rs`、`src/event/mouse/press.rs`、`src/db/service/workspace.rs`
  - 关键改动：
    - `workspace_identity_spans` 支持 `identity.remote`（未重命名显示 `remote: user@ip`，重命名显示 `alias · remote: user@ip`）；
    - Prompt 工具栏在 `state.prompt_owner().is_remote()` 时隐藏 `[refDir]` 渲染与命中；
    - `ensure_referenced_loaded` 对 remote 键早退；
    - 验证 `open_prompt_for_workspace`、`sync_mention_root`、`swap_display_prompt`、`ensure_tree_loaded` 在 Remote 下零本地扫描且完全隔离持久化。
  - 单测：`src/ui/right_panel/tests.rs` 补充底边框 `remote:` 渲染（默认名/重命名/窄宽降级）与 `[refDir]` 隐藏测试；`src/db/service/tests/prompt_todo.rs` 补充 Remote Prompt 树 CRUD 与本地工作区完全隔离集成测试。

- [x] **5.2 Todo 面板适配（自动跟随、作用域列表、MoveTodo 弹窗）**
  - 文件：`src/app/state/todo/scope.rs`、`src/app/overlay/move_todo.rs`、`src/app/update/todo/{scope.rs,move_dialog.rs}`、`src/ui/right_panel/todo/scope_list.rs`、`src/ui/overlay/move_todo.rs`
  - 关键改动：
    - `TodoScopeRow` 与 `MoveTodoTarget` 新增 `is_remote: bool`；
    - `workspace_scope_label` 对 Remote 返回 `workspace.name`；`todo_scope_label` 对孤儿 `remote://<host_id>` 优先查 `remote_config` 展示 `display_target`；
    - `scope_list.rs` 与 `ui/overlay/move_todo.rs` 为 Remote 作用域行渲染 `◈` 与 `style::workspace_remote()` 视觉区分；
    - `render_todo_bottom` 复用 `WorkspaceIdentity` 展示远程身份。
  - 单测：`src/app/update/todo/scope/tests.rs` 补充切到 Remote workspace 自动切 Todo 作用域、写入/持久化 Todo、关闭后保留历史作用域标签、跨作用域移动 Todo 回归测试。

---

## Phase 6：Event 循环 PTY 拦截、自动 SSH 连接、安全断连与配置热重载

- [x] **6.1 拦截本地 PTY 启动与自动触发 SSH 连接**
  - 文件：`src/event/session.rs`
  - 关键改动：
    - `reconcile_sessions_with_host`：在 `all_active_pty_pane_ids()` 循环内优先检查 `state.remote_workspace_host_for_pane(id)`——**严禁调用 `PtySession::spawn_with_host`**，仅当 `pane.remote.is_none()` 时推入 `Effect::ConnectRemoteHost { pane, host_id }`；
    - `poll_process_cwds`、`poll_active_agents_with_tracker`、`flush_pending_agent_launches_at` 显式跳过 `pane_belongs_to_remote_workspace(id)`。

- [x] **6.2 远程工作区窗格安全断连/失败保护与标题三态渲染**
  - 文件：`src/event/remote.rs`、`src/ui/main_content/panes.rs`
  - 关键改动：
    - `start_remote_connect`：若为远程工作区窗格且主机配置缺失/地址非法，写入 `PaneRemoteStatus::Disconnected { reason }` 而非留 `None`（防死循环重试）；
    - `handle_remote_connect_failed` & TOFU 冲突分支：若为远程工作区窗格且无旧活跃连接，置 `Disconnected { reason }`；
    - `handle_remote_session_exit`：若为远程工作区窗格，kill 会话、保留屏幕最后输出、置 `Disconnected { reason: None }` + Toast，**跳过 `reset_pane_to_local_shell_state` 与 `reconcile_sessions_with_host`**；
    - `disconnect_remote_pane`：若为远程工作区窗格，置 `Disconnected { reason: None }` 并返回 `false`（不触发本地 PTY reconcile）；
    - `ui/main_content/panes.rs`：`pane_display_title` 与顶边框着色区分 `Connected`（青 `SSH `）、`Connecting`（黄 `SSH ` + `(connecting…)`）、`Disconnected`（红 `SSH ` + `(disconnected)`），三种状态均隐藏右上角本地路径。
  - 单测：`src/event/remote/tests.rs`、`src/event/tests/session_launch.rs`、`src/ui/main_content/panes.rs` 补充：
    - Remote 工作区首次激活自动推 `ConnectRemoteHost` 且不 spawn 本地 PTY；
    - 后台 Remote 工作区（`pty_active = false`）不发起连接；
    - 握手失败 / TOFU 冲突 / 远端退出 / 手动断开均落 `Disconnected`、不落本机 shell、不重复重连；
    - `Reconnect` 重新转 `Connecting`；
    - 窗格顶边框三态标题与配色断言。

- [x] **6.3 `remote.json` 配置热重载联动**
  - 文件：`src/event/inventory.rs`、`src/event/config_reload/mod.rs`、`src/event/config_reload/tests_remote.rs`、`src/event/remote.rs`、`src/event/mod.rs`、`src/event/chat/mcp.rs`
  - 关键改动：
    - `SettingsEvent::RemoteChanged`、`DiskConfigWatcher::reload_remote` 与 TOFU `SaveLearnedHostKeyOutcome::Saved` 同步调用 `update::sync_remote_workspaces_with_config(state)`，并刷新打开中的 `Overlay::NewWorkspace` / `Overlay::RemoteConnect` 主机列表（内容未变化时跳过刷新以保留拖拽/双击现场）；
    - `src/event/chat/mcp.rs` 的 `project_roots` / `project_views` 过滤远程工作区；`src/event/mod.rs` 避免与 `main.rs` 重复加载告警。
  - 单测：`src/event/config_reload/tests_remote.rs` 与 `src/event/remote/tests.rs` 补充配置增删改主机后 Active/History/窗格/打开中弹窗实时同步、未变更保留拖拽现场、早退取消旧在途连接测试。

- [x] **6.4 自定义主机名称 / OS 扩展与 P0–P3 审查修复**
  - 文件：`src/config/remote.rs`、`src/settings/service/remote.rs`、`assets/{web.html,settings_remote.js,i18n_dict.js}`、`src/app/overlay/{new_workspace.rs,remote_connect.rs}`、`src/ui/overlay/{new_workspace.rs,remote_connect.rs}`、`src/ui/tooltip.rs` 及 P0–P3 审查修复涉及的 DB / App / Event / UI 文件。
  - 关键改动：
    - `RemoteHostConfig` 新增可选 `name` 与 `os`（`RemoteOs`），分离 `target_addr()` 与 `display_target()`，Web 设置页与弹窗列表同步展示（含 `OS · SSH · port N` 副标题）；`CopyRemoteTarget` 优先复制 `target_addr()`；
    - 修复 `review.md` 中 P0–P3 全部缺陷（`target_addr` 非手动名守卫与 DB 回写、窗格 `display_target` 同步与建连最新值解析、History 远程高亮与防复活、MCP/引用目录/Agent 入口隔离、早退取消在途连接、弹窗高度 `+ 9` 消除多余空行、`tests.rs` 拆分与文档同步）。

---

## Phase 7：规范文档同步、行数核查与全量校验

- [x] **7.1 同步项目设计规范文档**
  - 文件：`docs/standards/tui-design-requirements.md`、`docs/standards/project-directory-structure.md`
  - 内容：补充侧栏 Remote workspace 样式/持久化/双 Tab 新建弹窗/Prompt & Todo 隔离/Agents 空态/安全断连规范，以及新增子模块路径登记。

- [x] **7.2 代码质量与全量验证**
  - 检查所有改动生产文件 ≤ 1000 行、测试文件 ≤ 1500 行、生产代码无 `unwrap()`/`expect()`、所有用户可见文案集中于 `src/ui/text/` 且全英文。
  - 执行精确到全量的校验：
    - `cargo fmt --check`
    - `cargo clippy --all-targets -- -D warnings`
    - `cargo test`
  - 汇报修改摘要与用户 `cargo run` 实机核验项。
