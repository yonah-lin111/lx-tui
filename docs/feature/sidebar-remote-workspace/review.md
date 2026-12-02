# Code Review：侧栏 Remote Workspace（远程工作区）

> **审查分支**：`feat/sidebar-remote-workspace`（对比 merge-base `b987df9aa5036f2fc76c605efe3024a3b513594a..HEAD`）
> **审查范围**：Config / Web Settings / SQLite 持久层 / App 状态与更新 / Input / UI 渲染 / Event 循环与 SSH 生命周期 / 特性文档
> **结论分级**：P0 × 1（已修复）、P1 × 5（已修复）、P2 × 8（已修复）、P3 × 5（已修复）

---

## P0（严重正确性缺陷）

### P0-1：`apply_workspace_history` 与 `sync_remote_workspaces_with_config` 缺少 `target_addr` 排除与 DB 回写，导致自定义主机名被旧 `@ip` 覆盖并锁死 `name_is_manual`
- **关键点**：
  - `src/app/update/workspace_history/mod.rs:406-427`（`apply_workspace_history`）
  - `src/app/update/remote_workspace.rs:184-233`（`sync_remote_workspaces_with_config`）
  - `src/db/service/active_workspaces.rs:64-78`（`restore_active_workspaces`）
  - `src/main.rs:102-104`
- **错误原因**：
  1. 主机最初未配置自定义 `name` 时，`RecordWorkspace` 将 `user@ip`（`target_addr`）写入 SQLite `workspace.name`。
  2. `active_workspaces.rs:76` 虽添加了 `target_addr.as_deref() != Some(trimmed)` 保护，但启动时 `main.rs:102` 先执行的 `load_workspace_history` → `apply_workspace_history` 仅比对 `entry.name != host.display_target()`，直接把 DB 中的 `user@ip` 误判为 `entry.name_is_manual = true`。随后的 `restore_active_workspaces` 命中 `history_match` 分支短路，绕过第 76 行保护。
  3. 运行期在 Web Settings 给已打开的远程主机添加/修改 `name` 时，`sync_remote_workspaces_with_config` 只更新内存 `Workspace.name`，未同步更新数据库 `workspace.name`；任意触发 `LoadWorkspaceHistory` 时，`apply_workspace_history:419-426` 会把内存里的新名反写回旧的 `user@ip` 并永久置 `ws.name_is_manual = true`。
- **修复状态**：已修复（注：按 `design.md` 3.1 约定保持 `SCHEMA_VERSION = 47` 不改表结构；运行时改名已同步落库，历史离线旧名由 `target_addr()` / `host.id` 排除兜底，仅离线从非空自定义名 A 直接手改磁盘 JSON 为自定义名 B 的极端场景仍以库内旧名作为历史别名）。

---

## P1（高优先级功能/安全边界缺陷）

### P1-1：`sync_remote_workspaces_with_config` 未同步已打开窗格的 `PaneRemoteState.display_target`，且建连成功回投采用握手前快照
- **关键点**：
  - `src/app/update/remote_workspace.rs:184-233`
  - `src/event/remote.rs:556-560`
  - 消费点：`src/ui/main_content/panes.rs:219-250`、`src/event/remote.rs:377-380, 644-647`
- **错误原因**：`PaneRemoteState.display_target` 仅在发起 SSH 连接时快照。配置热更新修改主机 `name`/`ip`/`username` 后，`sync_remote_workspaces_with_config` 未遍历更新任何窗格的 `pane.remote.display_target`（含通过 `Remote terminal` 连接的本地窗格），也未刷新打开中的 `MoveTodo` 弹窗，导致窗格顶边框和断连 Toast 仍显示旧 `@ip`。
- **修复状态**：已修复。

### P1-2：主机配置暂时缺失时 `apply_workspace_history` 强行将 `name_is_manual` 置 `true`，且 `open_remote_workspace_from_history` 缺少空名兜底
- **关键点**：
  - `src/app/update/workspace_history/mod.rs:413-415`
  - `src/app/update/remote_workspace.rs:120-124`
- **错误原因**：主机不在 `remote_config` 时，`apply_workspace_history` 无条件置 `entry.name_is_manual = !entry.name.trim().is_empty()`，导致临时缺失或重加主机后工作区名永久锁死；`open_remote_workspace_from_history` 在主机缺失且 `entry.name` 为空白时未兜底回退 `host_id`。
- **修复状态**：已修复。

### P1-3：`show_workspace_history` 遗漏远程状态刷新，且按 `.cwd` 对齐当前工作区导致远程工作区无法高亮
- **关键点**：`src/app/update/workspace_history/mod.rs:59-72`
- **错误原因**：进入历史视图时仅调用 `refresh_existence()` 未调用 `refresh_remote_availability(&state.remote_config)`；且定位当前激活工作区使用 `active_workspace().cwd.as_deref()`，对 `cwd == None` 的远程工作区恒返回 `None`。
- **修复状态**：已修复。

### P1-4：逻辑键 `remote://<host_id>` 经 `repo_key()` 泄漏至本地引用目录与 MCP 根目录探测
- **关键点**：
  - `src/app/state.rs:832-837`（`referenced_key`）
  - `src/app/update/workspace.rs:681-690`（`close_workspace` 中 `Effect::ReconcileMcpRoots`）
  - `src/event/chat/mcp.rs:60-99`（`project_roots` / `project_views`）
- **错误原因**：`Workspace::repo_key()` 对远程工作区返回 `Some("remote://<host_id>")`，上述本地目录收集与引用目录入口未过滤 `ws.is_remote()`，会将伪路径传入文件系统 API / MCP 根目录列表。
- **修复状态**：已修复。

### P1-5：`create_agent_tab_with_launch_command` 与 `open_new_agent_dialog` 未拦截远程工作区
- **关键点**：
  - `src/app/update/workspace.rs:242-263`
  - `src/app/update/new_agent.rs:15-18`
- **错误原因**：仅 `open_agents_blank_menu` 屏蔽了远程工作区。右侧 Web `/report` 触发 `create_agent_tab_with_launch_command` 仍会在远程工作区新建标签并挂载 `pending_launch`，随后 `flush_pending_agent_launches_at` 跳过执行，造成临时 handoff JSON 文件泄漏与误提示。
- **修复状态**：已修复。

---

## P2（中优先级边界/规范/文档问题）

### P2-1：唯一在开 Remote 工作区从 History 删除后会立刻「复活」，且 `delete_missing` 存在远程校验顺序窗口
- **关键点**：
  - `src/db/service/workspace.rs:241-246`
  - `src/db/workspace.rs:385-404`
  - `src/app/update/workspace_history/delete.rs:46-68`
- **错误原因**：只剩 1 个远程工作区时，`DeleteWorkspaceHistory` 因 `if !is_remote` 跳过写 `workspace_hidden`，且 `list_workspace_history_entries` 在 `is_hidden` 检查前就提前处理了 `record.is_remote`，导致删除后随 `reload_workspace_history` 当帧复活；`delete_missing_workspace_history_entries` 仅依赖过滤前缓存的 `!entry.exists`，过滤后才调用 `refresh_remote_availability`。
- **修复状态**：已修复。

### P2-2：`start_remote_connect` 早期失败未取消旧在途握手，且缺失主机回退把内部 `host_id` 暴露到窗格标题
- **关键点**：`src/event/remote.rs:253-297, 732-753`
- **错误原因**：`Connecting` 态下若再次触发 `ConnectRemoteHost` 且配置缺失或地址非法，早退前未调用 `remote_mgr.cancel(pane)`，旧连接成功仍会通过代号校验；`pane.remote == None` 且主机缺失时优先回退为 `ws_host_id` 而非 `WorkspaceRemote.display_target`。
- **修复状态**：已修复。

### P2-3：启动阶段重复加载 `config/remote.json`，且第二次加载未同步已恢复的工作区/历史
- **关键点**：`src/main.rs:88-91`、`src/event/mod.rs:151-154`
- **错误原因**：`main.rs` 已提前载入 `state.remote_config`，`event::run` 再次覆盖加载不仅在配置异常时重复打 warn 日志，若确认页期间磁盘发生变动还会让 `DiskConfigWatcher` 吞掉差异而未调 `sync_remote_workspaces_with_config`。
- **修复状态**：已修复。

### P2-4：多处 DB 扫描路径仍把 `remote://...` 逻辑键传给 `std::fs::canonicalize`
- **关键点**：
  - `src/db/workspace.rs:70, 275, 504, 584, 650`
  - `src/db/workspace_active.rs:152`
- **错误原因**：全表扫描 SQL 与历史 worktree 构建循环未排除 `"type" = 'remote'` / `is_remote_workspace_key`，存在无效 `canonicalize` syscall，且在当前目录恰好存在同名相对路径时有误匹配风险。
- **修复状态**：已修复。

### P2-5：配置自定义 `name` 后在 `NewWorkspace` / `RemoteConnect` 弹窗中搜索 `user@ip` 无法命中，且未用 Unicode 小写匹配
- **关键点**：
  - `src/app/overlay/new_workspace.rs:147-169`
  - `src/app/overlay/remote_connect.rs:110-135`
- **错误原因**：`display_target` 变为自定义 `name` 后，过滤仅分别比对 `ip` 与 `username`，未组合 `username@ip`；且使用 `to_ascii_lowercase()` 对非 ASCII 自定义名区分大小写。
- **修复状态**：已修复。

### P2-6：远程工作区窗格切到其他主机后断开，右键 `Reconnect` 重连回工作区默认主机而非当前窗格主机
- **关键点**：`src/app/update/menu/mod.rs:462-471`
- **错误原因**：`ReconnectRemote` 固定取 `state.remote_workspace_host_for_pane(pane)`，忽略了窗格自身 `pane.remote.host_id`，与窗格顶边框显示的主机不一致。
- **修复状态**：已修复。

### P2-7：`create_remote_workspace` 查询历史手动名缺少 `parse_remote_workspace_key` 回退且未立即对齐历史顺序
- **关键点**：`src/app/update/remote_workspace.rs:43-52, 72-85`
- **错误原因**：仅按 `entry.remote_host_id` 匹配（遗漏 path 前缀回退），且创建后未调用 `sync_active_order_to_history(state)`，工作区会先落到列表末尾待异步回包后再跳位。
- **修复状态**：已修复。

### P2-8：`src/event/config_reload/tests.rs` 超过 1500 行测试上限，且 `design.md` / `task.md` 滞后于最新实现
- **关键点**：
  - `src/event/config_reload/tests.rs`（1537 行 > 1500 行）
  - `docs/feature/sidebar-remote-workspace/{design.md,task.md}`
- **错误原因**：新增远程重载测试后未按场景拆分子测试文件；设计/任务文档状态头仍为“待审核”，缺少自定义 `name`/`os`、`RemoteConnectDialog`、`CopyRemoteTarget`、`target_addr` 比对及 `db/workspace/tests.rs` 拆分记录，且少数文件清单/配色名称存在漂移。
- **修复状态**：已修复。

---

## P3（低优先级细节与可维护性优化）

### P3-1：`os` 大小写容错在 JS / PUT API / JSON 反序列化间不一致，且 `name` 控制字符校验在 `trim()` 之后
- **关键点**：`src/settings/service/remote.rs:152-158`、`src/config/remote.rs:30-37, 289-299`
- **错误原因**：`PUT /api/remote` 未 `.to_ascii_lowercase()`；手写 `remote.json` 大小写或空串容错不足；`validate_remote_settings` 先 `trim()` 后检查 `is_control()`。
- **修复状态**：已修复。

### P3-2：`restore_active_workspaces` 去重重复 Remote 行时丢弃后项 `is_active`
- **关键点**：`src/db/service/active_workspaces.rs:48-50`
- **错误原因**：若存在重复 `remote://<host_id>` 且第二条为 `is_active = 1`，直接 `continue` 会丢失激活索引。
- **修复状态**：已修复。

### P3-3：`assets/settings_remote.js` 每次输入重建 OS 下拉 DOM；`settings/service/tests/remote.rs` 缺 TOFU 保留显式断言
- **关键点**：`assets/settings_remote.js:260, 437`、`src/settings/service/tests/remote.rs:292-318`
- **错误原因**：输入框 `input` 事件反复调用 `refreshRemoteOsSelect` 触发整套 `.select-option` DOM 重建；`PUT` 改名测试未断言 `host_key_fingerprint` 保留。
- **修复状态**：已修复。

### P3-4：`reload_remote` 未变更时也清空弹窗拖拽现场；TOFU 回写覆盖配置后未同步工作区
- **关键点**：`src/event/config_reload/mod.rs:552-573`、`src/event/remote.rs:491-497`
- **错误原因**：内容未变化时无条件调用 `refresh_remote_hosts` / `refresh_hosts` 清空拖拽状态；TOFU 写回 `updated` 并 `mark_synced` 时若期间磁盘改了 `name`/`os` 会被吞掉。
- **修复状态**：已修复。

### P3-5：`dialog.rs` 死分支、`NewWorkspace` 交互微瑕、`history_entry_label` 兜底与弹窗 1 行冗余空白
- **关键点**：
  - `src/app/update/dialog.rs:229-232, 296-298`（死代码分支）
  - `src/app/overlay/new_workspace.rs:266-276`（`switch_tab` 未清 `tab_hover`）
  - `src/app/update/new_workspace.rs:125-137`（`clear_new_workspace_input` 返回值）
  - `src/app/update/selection/mod.rs:194-213`（`stop_active_selection_drags` 漏清 `remote_scroll_drag`）
  - `src/app/update/todo/scope.rs:663-672`（`history_entry_label` 空名兜底）
  - `src/ui/overlay/new_workspace.rs:52`（高度公式 `+ 10` 导致底部多 1 行空白）
- **修复状态**：已修复。
