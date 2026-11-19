# Sandbox 脏点、独立 `lx` `Cmd+C` 与跨进程磁盘配置重读 — 审查报告（review.md）

> 审查对象：worktree `.worktrees/sandbox-dirty-lx-copy-and-settings-reload`（分支 `feature/sandbox-dirty-lx-copy-and-settings-reload`，基点 `4533c892` → 初审基线 `9fa47cb2` → 修复闭环）
> 审查维度：代码正确性（异步阻塞 / 状态一致性 / 损坏配置容错 / 按键路由与选区边界）、测试隔离与覆盖度、功能文档（`design.md` / `task.md`）与项目规范（`AGENTS.md`、`docs/standards/*.md`）一致性
> 排序规则：按严重级别 `P0 → P3` 降序排列，结尾附非阻断架构边界备案与最终验证结果

---

## 优先级汇总

- **P0（1 项，已全部修复）**：事件循环主路径同步 `.await` OAuth 网络刷新，弱网/离线时可能冻结 TUI。
- **P1（3 项，已全部修复）**：损坏 `mcp.json`/`skills.json` 破坏运行态违背保留旧值契约；`reload_models` 无条件入队 `RefreshModelsCatalog` 引发云端请求与写盘自触发循环；排队消息 / steer 升格 / `DrainSubagentReports` 在配置同步前冻结旧模型。
- **P2（6 项，已全部修复）**：`ask` 列表态过早返回阻断消息流选区复制；`/new` + 裸 `Enter` 连续双重重载；工作区 `SettingsEvent` 与进程内写盘未刷新指纹导致重复重载；`AGENTS.md` / 已打开 `/model` 面板 / `Tab`、`@`、`/` 入口同步缺口；`reload_mcp`/`reload_skills` 忽略 `self.paths`；`design.md`/`task.md`/`project-directory-structure.md` 文档漂移与缺口。
- **P3（5 项，已全部修复）**：`/resume` 与 `task`/`approvals`/`ask` 叠加守卫不一致；`lx_input_key` 未排除 `Ctrl|Alt` 与 `btw`/`agents` 编辑态遗漏 `preview_selection()`；AI Web `/new` 无需 `ReloadDiskConfig` 及 `apply_models_changed` 无变化时无条件刷新全窗格状态；`settings_sandbox.js` 缺少 `Array.isArray` 校验与 `tests/web_assets.rs` 边界用例不足；`config_reload/mod.rs` 注释数字漂移。

**已核验通过的关键不变量**：
- 变更生产文件 0 处 `unwrap()` / `expect()`，0 处 `println!` / `eprintln!`；
- 所有生产文件 `< 1000` 行（最高 `src/app/update/chat/slash.rs` 993 行、`src/event/mod.rs` 989 行），测试文件 `<= 1500` 行（最高 `src/event/tests/focus_and_paste.rs` 1500 行）；
- TUI / Web UI 用户可见文案全英文，无中文文案泄漏；`lx` 复制提示落入 `pane.lx.toast` 不污染全局 `AppState.toast`。

---

## P0（阻断 / 严重冻结）

### P0-1：`DiskConfigWatcher` 在单一 UI 事件循环上同步 `.await` OAuth 网络刷新，弱网或离线时冻结整个 TUI

- **状态**：已修复（`ca3fa61`）
- **关键点**：
  - `src/event/config_reload/mod.rs`（原 `reload_all_async`、`sync_if_changed_async`）
  - `src/config/ai/oauth/mod.rs:270-393, 415`（`ensure_connect_oauth_fresh` 串行刷新各启用供应商，单次 HTTP 超时 `30s`）
  - `src/event/standalone.rs`、`src/event/mod.rs`、`src/event/chat/stream_start.rs:426-427`
- **错误原因**：
  发流路径 `stream_start.rs:426-427` 已在 `tokio::spawn` 后台任务中按需调用 `connect::chat_api_key` 完成 OAuth 续期；但在主事件循环中同步 `.await ensure_connect_oauth_fresh(ai_path)` 会导致任意临期 OAuth 凭据在弱网/离线时按供应商串行卡死键盘、渲染与流式增量（最长 `30s × N`）。
- **修复方案**：
  移除 `DiskConfigWatcher` 对 `ensure_connect_oauth_fresh().await` 的同步等待，删除 `reload_all_async` / `sync_if_changed_async`，将 `pump_disk_config` 收口为纯本地微秒级同步路径；回归测试见 `event::config_reload::tests::pump_disk_config_handles_reload_effect_and_turn_start_sync`。

---

## P1（核心正确性与状态一致性缺陷）

### P1-1：损坏的 `mcp.json` / `skills.json` 会销毁运行中 MCP 服务或清空技能启停配置

- **状态**：已修复（`ca3fa61`）
- **关键点**：
  - `src/event/config_reload/mod.rs`（`reload_skills`、`reload_mcp`）
  - `src/event/chat/mcp.rs:19-28`、`src/event/chat/skills.rs:144-154`
- **错误原因**：
  `reload_mcp` 与 `reload_skills` 未预校验 JSON 解析错误就直接执行 `invalidate_skill_cache()` 与 `prune_mcp_statuses` / `refresh_mcp`，底层把 `Err` 静默折成 `None`，导致运行中 MCP server 被停掉、技能 `disabled/enabled` 覆盖被清空，违背“损坏配置告警并保留旧值”契约。
- **修复方案**：
  在 `reload_mcp` 前先对 `self.paths.user_mcp` 及各项目 `project_mcp_path(root)` 调用 `load_mcp`，任一 `Err` 记录 `tracing::warn!` 并提前返回 `false`；在 `reload_skills` 前先对 `self.paths.skills` 调用 `load_skills`，`Err` 时记录 `tracing::warn!` 且不清空缓存、不重扫；回归测试见 `malformed_skills_and_mcp_json_do_not_clobber_existing_state`。

### P1-2：`reload_models` 每次变更都入队 `Effect::RefreshModelsCatalog`，触发多余云端 HTTP 拉取与写盘自触发循环

- **状态**：已修复（`ca3fa61`）
- **关键点**：
  - `src/event/config_reload/mod.rs`（`reload_models`）
  - `src/event/standalone.rs`、`src/event/chat/connect.rs:164-178`、`src/config/ai/catalog_refresh.rs:372-458`
- **错误原因**：
  任何本地改盘（含其他 `lx` 进程执行 `/model` 写入 `defaultModel`/`recentModels` 或 Settings 保存）均会触发 `reload_models` 入队 `Effect::RefreshModelsCatalog`，向远端目录与各供应商 `/models` 发 HTTP 并写回 `ai.json`/`connect.json`，改写 `mtime` 后再诱发下一轮重载。
- **修复方案**：
  移除 `reload_models` 中对 `Effect::RefreshModelsCatalog` 的无条件入队（与 `SettingsEvent::ModelsChanged` 保持一致）；回归测试见 `pump_disk_config_handles_reload_effect_and_turn_start_sync`。

### P1-3：排队消息、steer 升格与 `DrainSubagentReports` 续轮在 `sync_if_changed` 之前已冻结旧模型

- **状态**：已修复（`ca3fa61`）
- **关键点**：
  - `src/event/config_reload/mod.rs`（`has_turn_start_effect`、`pump_disk_config`）
  - `src/event/standalone.rs`（`process_receiver.recv()` 分支与 `pump_disk_config` 调用顺序）
- **错误原因**：
  1. `process_receiver.recv()` 中的 `drain_queue` 与 `persistence.pump` 中的 `promote_after_finish`（由 `FinishChatTurn` 回执驱动）运行在 `pump_disk_config` 之后，当场读取旧 `state.models`；
  2. `has_turn_start_effect` 漏检 `Effect::DrainSubagentReports { .. }`，使 `apply_subagent_effects` 先按旧 `state.models` 写入 DB 再推 `StartChatStream`。
- **修复方案**：
  1. `has_turn_start_effect` 补充 `Effect::FinishChatTurn { .. } | Effect::DrainSubagentReports { .. }`（确保在 `persistence.pump` 与 `apply_subagent_effects` 之前完成增量同步）；
  2. 在 `standalone.rs` 的 `process_receiver.recv()` 入口 `handle_process_event` 前先执行微秒级 `disk_config.sync_if_changed`；回归测试见 `sync_triggers_on_focus_panel_keys_and_turn_effects_while_skipping_new_enter`。

---

## P2（交互缺口、冗余开销、测试隔离与文档一致性）

### P2-1：`ask` 列表态下 `copy_lx_selection` 过早返回，阻断消息历史与任务页选区复制

- **状态**：已修复（`157a8fc`）
- **关键点**：`src/event/input.rs:491-525`
- **错误原因**：
  `ask` 面板仅拦截 `ask_rect` 内部点击，用户仍可在上方消息流中拖选产生 `state.lx_selection`；但 `copy_lx_selection` 原先在 `ask.editing == false` 时直接 `return false`，连带阻断了任务页与 `state.lx_selection` 的 `Cmd+C`/`Ctrl+C` 复制。
- **修复方案**：
  移除提前返回，仅在 `ask` 列表态分支返回 `None` 屏蔽底层隐藏草稿，继续放行任务页与 `state.lx_selection` 复制；回归测试见 `lx_view_cmd_c_copies_message_selection_during_ask_list_mode_without_leaking_hidden_draft`。

### P2-2：`standalone.rs` 执行 `/new` 按裸 `Enter` 时连续触发两次磁盘配置重载

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/event/config_reload/mod.rs`（`should_sync_before_terminal_event`、`is_focused_lx_new_command`）、`src/event/standalone.rs`
- **错误原因**：
  输入 `/new`（或 `/clear`）按裸 `Enter` 时，先命中事件前 `sync_if_changed`，随后 `new_session` 入队 `Effect::ReloadDiskConfig`，下一帧又执行 `reload_all`，导致连续重载两遍。
- **修复方案**：
  在 `should_sync_before_terminal_event(state, event)` 中检测焦点 `lx` 窗格即将执行 `/new` / `/clear`（或命令面板高亮 `SlashCommand::New`）时跳过事件前增量同步，直接交由 `Effect::ReloadDiskConfig` 执行单次 `reload_all`；回归测试见 `sync_triggers_on_focus_panel_keys_and_turn_effects_while_skipping_new_enter`。

### P2-3：工作区 `drain_settings_events`、`mcp_roots` 变化与进程内写盘未更新 `DiskConfigWatcher` 指纹

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/event/config_reload/mod.rs`（`mark_synced`、`has_save_model_choice`、`is_connect_disk_write`）、`src/event/mod.rs`、`src/event/standalone.rs`
- **错误原因**：
  工作区循环应用 `SettingsEvent`、两套循环因 `mcp_roots` 变化调用 `initialize_mcp`、以及 `SaveModelChoice` / `ConnectEvent` 写盘后未刷新 `disk_config` 指纹，导致下一次同步把自己的写盘误判为外部修改并重复重载。
- **修复方案**：
  新增 `DiskConfigWatcher::mark_synced(&mut self, state: &AppState)` 并在上述四处进程内写盘/同步点后立即刷新指纹；回归测试见 `mark_synced_suppresses_self_write_and_deleted_files_reset_to_defaults`。

### P2-4：`AGENTS.md` 未纳入 `reload_all`、已打开 `/model` 面板未随配置刷新、无 `FocusGained` 终端缺少 `Tab`/`@`/`/` 同步

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/event/config_reload/mod.rs`、`src/app/state/lx/slash.rs`（`ModelPicker::sync_models`）、`src/app/update/chat/slash.rs`（`apply_models_changed`）
- **错误原因**：
  `reload_all` 遗漏 `inventory::refresh_agents_md`；`apply_models_changed` 未同步刷新已打开的 `SlashPanel::Model`；不上报 `FocusGained` 的终端在按 `Tab` / `@` / `/` 打开面板前未同步最新磁盘配置。
- **修复方案**：
  1. `reload_all` 补充 `inventory::refresh_agents_md(state, persistence)`；
  2. 新增 `ModelPicker::sync_models` 并在 `apply_models_changed` 中原地刷新所有处于 `Models` 阶段的 Native `/model` 面板；
  3. `should_sync_before_terminal_event` 纳入无修饰 `Tab`、`Char('@')` 与 `Char('/')`；回归测试见 `open_model_picker_refreshes_on_disk_reload_and_ai_web_new_skips_disk_reload`。

### P2-5：`reload_mcp` 与 `reload_skills` 忽略 `self.paths`，破坏路径注入隔离并留有测试盲区

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/event/config_reload/mod.rs`、`src/event/config_reload/tests.rs`
- **错误原因**：
  `DiskConfigWatcher::with_paths` 注入的 `skills` 与 `user_mcp` 路径未参与解析校验，测试也缺少 `connect.json`、损坏 `skills.json`/`mcp.json` 与删除配置文件回退默认值的覆盖。
- **修复方案**：
  `reload_skills` / `reload_mcp` 严格先按 `self.paths` 校验再执行重载，并在 `tests.rs` 补齐 `connect_json_reload_updates_state_and_malformed_json_preserves_previous`、`malformed_skills_and_mcp_json_do_not_clobber_existing_state` 与 `mark_synced_suppresses_self_write_and_deleted_files_reset_to_defaults`（总计 10 组单测）。

### P2-6：`design.md`、`task.md` 与 `docs/standards/project-directory-structure.md` 未与 P5–P6 实际实现保持同步

- **状态**：已修复（本次文档同步提交）
- **关键点**：`docs/feature/sandbox-dirty-lx-copy-and-settings-reload/{design.md,task.md,review.md}`、`docs/standards/project-directory-structure.md`
- **错误原因**：
  P5–P6 落地后 `design.md` 的 D1、§2 变更文件表、§5 现行状态与落地架构、§6 验证策略仍停留在“仅分析不实现”版本；`task.md` 交互清单缺失需求三；`project-directory-structure.md` 漏登记 `src/event/config_reload/`。
- **修复方案**：
  全面回写 `design.md`、`task.md`、`review.md` 与 `docs/standards/project-directory-structure.md`，确保文档与代码、测试数和提交记录 100% 一致。

---

## P3（次要鲁棒性、边界守卫与代码卫生）

### P3-1：`/resume` 与 `task`/`approvals`/`ask` 叠加时 `copy_lx_selection` 守卫不一致

- **状态**：已修复（`157a8fc`）
- **关键点**：`src/event/input.rs:482-490` vs `src/event/input.rs:301-309`
- **错误原因**：`copy_lx_selection` 仅检查 `SlashPanel::History(_)` 就提前返回 `false`，未补齐 `task.is_none() && approvals.is_empty() && ask.is_none()`，叠加时导致选区复制与会话 ID 复制双双失效。
- **修复方案**：对齐第 482-490 行守卫条件与第 301-309 行完全一致。

### P3-2：`lx_input_key` 的 `SUPER + c/C` 未排除 `CONTROL | ALT`，且 `btw`/`agents` 编辑态遗漏 `preview_selection()`

- **状态**：已修复（`157a8fc`）
- **关键点**：`src/input/mod.rs:235-236`、`src/event/input.rs:497-504`
- **错误原因**：`Cmd+Option+C` / `Ctrl+Cmd+C` 误触发 `LxInput::Copy`；`btw`/`agents` 内联编辑器（`active_editor() -> &Lx`）未优先检查 `preview_selection()`。
- **修复方案**：限定 `KeyCode::Char('c' | 'C') if !ctrl && !alt => Some(LxInput::Copy)`（回归测试 `lx_super_c_with_ctrl_or_alt_does_not_route_to_copy`）；`btw_editing() || agents_editing()` 分支先查 `preview_selection()` 再回退 `selected_text()`。

### P3-3：AI Web 模式 `/new` 无需触发本地 `ReloadDiskConfig`，`apply_models_changed` 无变化时不应无条件刷全量窗格状态

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/app/update/chat/session.rs:104-112`、`src/app/update/chat/slash.rs:534-576`
- **错误原因**：AI Web 不依赖本地 API 配置却触发 `ReloadDiskConfig`；`apply_models_changed` 无变化也调用 `refresh_all_lx_status` 会提前消费后台标签页 `omitted_turns_notice`。
- **修复方案**：`new_session` 仅在 `!reset_ai_web` 时推 `ReloadDiskConfig`（回归测试 `open_model_picker_refreshes_on_disk_reload_and_ai_web_new_skips_disk_reload`）；`apply_models_changed` 仅在 `changed || cleaned` 时刷新状态行。

### P3-4：`settings_sandbox.js` 缺少 `Array.isArray` 校验与 `tests/web_assets.rs` 边界用例不足

- **状态**：已修复（`157a8fc`）
- **关键点**：`assets/settings_sandbox.js:52-54`、`tests/web_assets.rs:224-316`
- **错误原因**：非数组真值 `writable_roots` 会抛出 `TypeError`；Node 回归测试缺少失败态、多空行与 `PUT` 归一化往返断言。
- **修复方案**：增加 `Array.isArray(sandboxState.writable_roots)` 防御，并在 `sandbox_dirty_baseline_handles_alphabetical_api_payload` 补全全部 3 组断言。

### P3-5：`src/event/config_reload/mod.rs:7` 注释数字漂移

- **状态**：已修复（`ca3fa61`）
- **关键点**：`src/event/config_reload/mod.rs:8`
- **错误原因**：注释写“6 次”，实际监控 7 个用户级配置文件及所有已打开项目级 `mcp.json`。
- **修复方案**：已修正模块顶部文档注释。

---

## 记录备案（非本次引入或架构边界，不做越界改动）

1. **Obs-1（`cargo run -- chat` 前台进程探测限制）**：`platform::foreground_process_name` 基于前台进程组组长（`tpgid`），通过 `cargo run -- chat` 在窗格中启动内层 `lx` 时组长为 `cargo` 而非 `lx`/`lx-tui`，不会命中 `AgentKind::Lx` 白名单；直接运行 `lx`、`lx chat`、`./target/debug/lx` 或通过 `New agent` 入口可正常识别。已同步写入 `design.md` §6.1。
2. **Obs-2（输入型模态浮层与侧栏历史搜索 `Cmd+C` 语义）**：`overlay_text_edit_key` 与 `sidebar_history_key` 中 `Super+C` 仍复用 `Clear`，属既有范围外逻辑，后续单独拆分以避免与 `ReferencedFolderMenu` 的 `OverlayKey::Copy` 冲突。
3. **Obs-3（1 秒粗粒度文件系统同长写入理论窗口）**：`FileStamp (modified, len)` 在 1 秒粗精度文件系统上同字节数快速覆写存在理论漏检窗口；APFS/ext4 为纳秒精度，且 `/new` 始终执行无条件 `reload_all` 兜底。
4. **Obs-4（测试文件行数提醒）**：`src/event/tests/focus_and_paste.rs` 当前 1500 行（恰好处于 1500 硬上限，超过 1000 建议软上限），后续若继续新增用例必须按场景拆分独立子文件。

---

## 修复后最终验证结果

- `rtk cargo fmt --check`：通过
- `rtk cargo clippy --all-targets -- -D warnings`：0 errors
- `rtk cargo test --test web_assets`：4 passed
- `rtk cargo test --lib input::encode::`：14 passed
- `rtk cargo test --lib input::tests::`：75 passed
- `rtk cargo test --lib event::tests::focus_and_paste`：25 passed
- `rtk cargo test --lib event::config_reload::`：10 passed
- `rtk cargo test --lib event::standalone::tests::`：11 passed
- `rtk cargo test --lib app::update::`：1178 passed
- `rtk cargo test --lib db::service::resume_tests::`：11 passed

---

## 合并与清理

- **合并提交**：`bcf5124c`（`--no-ff`，`dev` ← `feature/sandbox-dirty-lx-copy-and-settings-reload`）。
- **冲突处理**：`src/app/update/chat/session.rs` 与 `docs/standards/project-directory-structure.md` 自动合并成功；`dev` 侧 `on_session_loaded_full` 的 `sandbox_allow_all` 跨窗格继承与 `todo_bar.rs`/`widgets` 目录登记，与本分支 `new_session` 清空 `selection` + `ReloadDiskConfig`、`config_reload/` 登记并存，无功能丢失。
- **合并后定向回归**：`web_assets` 4 passed、`event::config_reload::` 10 passed、`event::standalone::tests::` 11 passed、`event::tests::focus_and_paste` 25 passed、`input::encode::` 14 passed、`input::tests::` 76 passed；`cargo fmt --check` 通过，`cargo clippy --all-targets -- -D warnings` 0 errors。
- **全量 `cargo test`**：6240 passed / 3 failed，失败项 `event::tests::workspace_history::{double_click_history_row_opens_workspace_and_right_click_missing_cascades_delete,right_click_blank_delete_missing_removes_only_missing_entries,confirm_close_list_scrolls_with_wheel_and_deletes_all_missing}` 依赖宿主仓库现存 linked worktree 扫描，在合并前的功能分支上同样复现，与本功能无关。
- **清理**：合并后移除原 worktree 与分支，并删除其隔离开发库。
