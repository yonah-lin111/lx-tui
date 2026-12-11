# Task Plan: Daemon 缺陷修复、lx `/move` 路径树样式与左侧失效工作区删除简化

> **状态**：全部任务已完成并通过定向测试、`cargo fmt` 与 `cargo clippy --all-targets -- -D warnings` 校验。

---

## Phase 1：Daemon 执行流程 8 项缺陷修复

### Task 1.1：`discovery.rs` 跨平台 `home_dir()` 与 `ensure_daemon` 版本漂移竞态修复
- **目标文件**：`src/daemon/discovery.rs`
- **关键改动**：
  1. 新增 `resolve_home_dir() -> io::Result<PathBuf>`，改用 `crate::platform::home_dir()`，替换 `daemon_root_dir`（L40-49）与 `daemon_dir_for_db`（L59-69）中直接读 `std::env::var_os("HOME")` 的实现。
  2. 修改 `ensure_daemon`（L363-385）：当 `!is_busy` 分支调用 `request_shutdown(http, &info, true)` 返回 `Ok(false)`（如竞态遇 `409 Conflict`）时，不再穿透到 `spawn_and_wait_ready`；改为二次 `health_check`，若旧进程仍健康且协议兼容则调用 `request_drain` 并返回 `EnsureOutcome { info, health, version_drift: true, spawned: false }`；协议不兼容则返回错误。
- **单测**：
  - 补充 `ensure_daemon` 竞态回归测试（模拟旧指纹 daemon 拒绝 idle shutdown 时走 drain 且 `spawned == false, version_drift == true`）。

### Task 1.2：`client.rs` 全量 RPC 统一 `invalidate_service()` 与 `sse.rs` `version_drift` 修复
- **目标文件**：`src/daemon/client.rs`、`src/daemon/sse.rs`
- **关键改动**：
  1. 在 `DaemonClient`（`src/daemon/client.rs`）新增私有辅助方法 `send_authed(&self, op: &'static str, req: reqwest::RequestBuilder) -> Result<reqwest::Response, String>`：网络发送错误或收到 `401 Unauthorized` 时统一调用 `self.invalidate_service()`。
  2. 将全部 12 个 RPC 方法（`active_sessions`、`session_snapshot`、`start_turn`、`cancel_session`、`submit_steer`、`cancel_steer`、`list_session_processes`、`control_background`、`reply_attention`、`set_favorite`、`rename_session`、`delete_session`）统一改为经由 `send_authed` 发送。
  3. 修改 `src/daemon/sse.rs:144-147`：当 `client.current_service()` 返回 `Some(existing)` 时，计算 `existing.binary_fingerprint != super::discovery::binary_fingerprint()` 作为 `version_drift`，不再硬编码 `false`。
- **单测**：
  - 在 `src/daemon/client.rs` / `src/daemon/server/tests.rs` 补充测试：非 `active_sessions` 的 RPC（如 `session_snapshot` / `rename_session`）遇到 `401` 或端口不可达后，`client.current_service()` 被清空为 `None`。
  - 补充 `sse.rs` 缓存旧指纹 `ServiceInfo` 时 `Connected { version_drift: true, .. }` 的回归测试。

### Task 1.3：`engine.rs` 无头引擎优雅清理、`EngineHandle` 返回与 `allocate_virtual_pane` 修复
- **目标文件**：`src/event/cleanup.rs`、`src/daemon/coordinator/engine.rs`、`src/daemon/coordinator/engine/tests.rs`
- **关键改动**：
  1. 在 `src/event/cleanup.rs` 新增 `pub(crate) async fn shutdown_headless_engine(state: &mut AppState, chat_streams: &mut ChatStreams, persistence: &mut Persistence)`，复用于 daemon 退出：取消在途流与挂起交互 → `chat::hybrid::shutdown_all_for_exit` → `shutdown_all_runtimes` → `chat::hooks::shutdown_for_exit`（限时） → `mcp::global_manager().shutdown()`（限时） → `persistence.shutdown(state)`。
  2. 在 `src/daemon/coordinator/engine.rs` 定义 `pub struct EngineHandle { pub tx: mpsc::UnboundedSender<EngineCommand>, pub join: std::thread::JoinHandle<()> }`，`spawn_headless_engine` 返回 `Result<EngineHandle, String>`。
  3. `run_engine_loop` 收到 `EngineCommand::Shutdown` 或通道关闭跳出循环后，调用 `crate::event::cleanup::shutdown_headless_engine(&mut state, &mut streams, &mut persistence).await;`。
  4. 修改 `allocate_virtual_pane`（L436-484）返回 `Result<PaneId, CoordinatorError>`：当 `tab.split_pane(root, Direction::Vertical)` 失败时不 `.unwrap_or(root)` 覆写根窗格，改为在目标 workspace 新建独立 `Tab` 取其窗格；若仍不可得返回 `Err(CoordinatorError::Internal(...))`。
  5. 同步更新 `handle_start_turn`（L314）与 `engine/tests.rs` 中对 `allocate_virtual_pane` 的调用。
- **单测**：
  - 补充 `allocate_virtual_pane` 不覆写已有根窗格状态的单元测试。

### Task 1.4：`server.rs` 退出顺序前置摘除、限时 join engine、拿锁短重试与 OS 信号处理
- **目标文件**：`src/daemon/server.rs`、`src/daemon/server/tests.rs`
- **关键改动**：
  1. `start_server`（L71-76）获取 `daemon.lock` 时，若 `try_lock_at_path` 返回 `Ok(None)` 且 `read_service_info(&config.daemon_dir)` 为 `None`（前任正在退出收尾），按 `50ms` 间隔最多重试 `2s`；若期间出现存活 `service.json` 则立即返回 `Ok(None)`。
  2. `start_server` 持有 `engine_handle: Option<EngineHandle>`；跳出主 `select!` 后按以下顺序收尾：
     1. `drop(listener);`
     2. `remove_service_info(&daemon_dir);`
     3. 若有 `engine_handle`，发 `EngineCommand::Shutdown` 并通过 `tokio::time::timeout(Duration::from_secs(8), tokio::task::spawn_blocking(move || handle.join.join()))` 限时等待清理完成；
     4. 最后 `drop(_lock);` 释放 `daemon.lock`。
  3. `run_daemon_server`（L184-198）增加 `wait_for_termination_signal()`（Unix 监听 `SIGTERM` + `SIGINT` + `ctrl_c`，非 Unix 监听 `ctrl_c`），收到信号后发 `shutdown_tx.send(true)` 并等待 `task.await` 完成优雅停机。
- **单测**：
  - 在 `src/daemon/server/tests.rs` 补充测试：关停触发后 `service.json` 被移除且 `start_server` 能在短暂锁竞争窗口后成功接管启动。

---

## Phase 2：lx `/move` 命令面板条目 `└─` 路径显示

### Task 2.1：复用 `@` 面板 `format_tree_path_detail` 并在 `/move` 面板应用
- **目标文件**：`src/ui/mention.rs`、`src/ui/main_content/lx/slash_move.rs`
- **关键改动**：
  1. `src/ui/mention.rs:16`：将 `fn format_tree_path_detail(path: &str, detail_width: usize) -> String` 改为 `pub(crate) fn format_tree_path_detail(...)`。
  2. `src/ui/main_content/lx/slash_move.rs`：
     - 定义 `const MOVE_DETAIL_MARGIN: usize = crate::ui::mention::MENTION_DETAIL_MARGIN - 2;`（值 `5`，对应无图标时的 `lead + marker + scrollbar` 留白）。
     - L66 改为 `let detail_width = usize::from(panel_width).saturating_sub(MOVE_DETAIL_MARGIN).max(1);`。
     - L98 改为 `let detail = crate::ui::mention::format_tree_path_detail(&abbr, detail_width);`。
     - 保持 `CommandItem::Stacked` 中 `icon: None`、`tag`、`detail` 样式（`style::muted()`）与双行命中逻辑不变。
- **单测**：
  - 在 `src/ui/main_content/lx/slash_move.rs` 补充/更新单元测试：
    - 候选条目 `detail` 以 `"└─ "`（`WORKSPACE_TREE_LAST` + 空格）开头；
    - 宽面板显示完整缩写路径 `└─ ~/projects/...`，窄面板（如 20 列）按显示宽度中间省略且总宽不超过 `detail_width`；
    - 极窄面板（如 6 列）不 panic。

---

## Phase 3：左侧 Workspace 历史失效路径删除交互简化

### Task 3.1：菜单行内二次确认直接删除失效项 + TOCTOU/级联防护 + 全局 Toast
- **目标文件**：
  - `src/app/update/menu/mod.rs`
  - `src/app/overlay/mod.rs`
  - `src/app/update/dialog.rs`
  - `src/app/state/workspace_history.rs`
  - `src/ui/overlay/menu.rs`
  - `src/ui/overlay/dialog.rs`
- **关键改动**：
  1. `src/app/update/menu/mod.rs:527-550`：
     - `(Some(MenuCommand::DeleteWorkspaceHistory), OverlayTarget::WorkspaceHistory(entry_index))`：
       - 检查目标条目：若 `!entry.exists` 且实时复检仍不存在（本地 `!entry.path.is_dir()` / 远端 host 缺失）且无磁盘上仍存在的级联 linked worktree，则直接调用 `delete_workspace_history_entry(state, entry_index)`，并调用 `show_toast_at(state, None, Toast::info("Removed missing workspace"))`；
       - 否则（目录实际存在、TOCTOU 复检已恢复、或存在存活级联子 worktree）先刷新存在性并打开 `Overlay::ConfirmClose(WorkspaceHistory(entry_index))` 走原口令确认。
     - `(Some(MenuCommand::DeleteMissingWorkspaces), OverlayTarget::WorkspaceHistory(_) | OverlayTarget::WorkspaceList)`：
       - 刷新存在性与远端可用性后，直接调用 `delete_missing_workspace_history_entries(state)`；
       - 若 `removed > 0`，调用 `show_toast_at(state, None, Toast::info(...))` 显示 `"Removed 1 missing workspace"` / `"Removed {removed} missing workspaces"`。
  2. 清理不再使用的 `OverlayTarget::MissingWorkspaces` 死分支（`src/app/overlay/mod.rs`、`src/app/update/dialog.rs`、`src/app/state/workspace_history.rs`、`src/ui/overlay/menu.rs`、`src/ui/overlay/dialog.rs`）。
  3. 检查 `Toast` 工厂方法名（确认使用 `Toast::default_tone` / `Toast::info` 等现有 API，严格遵守项目 `Toast` 定义）。

### Task 3.2：同步更新左侧 Workspace 历史删除相关单元测试
- **目标文件**：
  - `src/app/update/workspace_history/delete/tests.rs`
  - `src/app/update/tests.rs`
  - `src/app/update/dialog/tests.rs`
  - `src/event/tests/workspace_history.rs`
  - `src/event/tests/focus_and_paste.rs`
  - `src/ui/overlay/dialog/tests.rs`
- **关键改动**：
  1. 更新失效条目单删与 `DeleteMissingWorkspaces` 测试：验证第 1 次点击进入菜单行内确认态，第 2 次点击直接删除（`state.overlay == None`）并产生全局 Toast（`anchor == None`）。
  2. 保留并强化回归测试：
     - 磁盘上**仍存在**的历史工作区点击 `Delete` 第 2 次后**仍然**弹出 `ConfirmClose` 口令弹窗；
     - 失效条目在确认前目录被重新创建（TOCTOU）时自动回退到 `ConfirmClose` 弹窗；
     - 失效主仓库存在存活 linked worktree 时自动回退到 `ConfirmClose` 弹窗；
     - `DeleteMissingWorkspaces` 绝不误删磁盘仍存在的同仓库主目录或子 worktree。

---

## Phase 4：定向验证与收尾检查

1. `rtk cargo fmt --check`
2. `rtk cargo clippy --all-targets -- -D warnings`
3. 定向测试套件：
   - `rtk cargo test daemon::`
   - `rtk cargo test slash_move`
   - `rtk cargo test workspace_history`
   - `rtk cargo test --test lx_daemon_sync_and_resume_verify`
4. 检查 `docs/standards/tui-design-requirements.md`（若左侧失效工作区删除或 `/move` 样式在规范中有对应段落，保持文档一致）。

---

## Phase 5：补充需求（Todo v50 外键级联与格式化工作区删除弹窗）

### Task 5.1：SQLite v50 迁移（`todo.workspace_id` 外键级联 + 孤儿 Todo 迁入全局）
- **目标文件**：`src/db/mod.rs`、`src/db/migration.rs`、`src/db/migration/v50_todo_workspace_fk.rs`、`src/db/migration/v49_session_favorites.rs`、`src/db/todo.rs`、`src/db/workspace_active.rs`、`src/db/service/workspace.rs`
- **关键改动**：
  - `SCHEMA_VERSION` 推进至 `50`，整表重建 `todo` 增加 `workspace_id TEXT REFERENCES workspace(external_id) ON DELETE CASCADE` 与 `idx_todo_workspace_id` 索引。
  - 保留全局 Todo（`workspace_id = NULL`），孤儿工作区 Todo 迁入全局并按日期重排 `position`。
  - `save_todo` / `restore_todos` 写入工作区 Todo 时经 `ensure_workspace_id_in_tx` 解析并绑定 `workspace_id`；删除工作区后同步 `self.load_todos(state)`。
- **状态**：已完成并提交（`f86dc2a0`），补充 `workspace_delete_preview` 聚合单测。

### Task 5.2：工作区删除预览统计与单击直开格式化确认弹窗
- **目标文件**：`src/db/workspace.rs`、`src/db/service/workspace.rs`、`src/app/effects.rs`、`src/app/overlay/mod.rs`、`src/app/update/menu/mod.rs`、`src/app/update/dialog.rs`、`src/event/overlay/mod.rs`、`src/ui/overlay/dialog.rs`、`src/ui/text/workspace.rs` 及对应测试文件
- **关键改动**：
  - 移除 `ConfirmClose.input`、`CONFIRM_DELETE_PHRASE` 与 `"confirm delete"` 口令输入；正常存在工作区在 History 右键点击 `Delete` 1 次即打开确认弹窗并派发 `Effect::LoadWorkspaceDeletePreview`。
  - 弹窗渲染 `Workspaces (N)` 树形列表 + `Data to be deleted`（`Sessions` / `Prompts` / `Todos` 等宽对齐表）+ `[ ↵ delete ]` / `[ esc cancel ]` 按钮，点击或回车直接删除。
- **状态**：已完成并提交（`a67c49c3`）。

### Task 5.3：模态遮罩层实机验收与回退
- **目标文件**：`src/ui/widgets/modal.rs`、`src/ui/widgets/modal/tests.rs`
- **结论**：经实机透明终端验收后恢复原版 `dim_background`（仅 `Modifier::DIM`），已提交（`9091d03d`）。

