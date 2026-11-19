# Settings Sandbox 脏点误报修复、`lx` 消息列表 `Cmd+C` 复制修复与跨进程磁盘配置重读 — 执行任务清单

> 状态：**已完成并合并到 `dev`**（合并提交 `bcf5124c`，基于 `4533c892` 的 `feature/sandbox-dirty-lx-copy-and-settings-reload` 分支；原 worktree 已移除）
> 日期：2026-11-19
> 设计依据：[design.md](design.md)；审查闭环见 [review.md](review.md)
> 阶段划分：P0（审核与开工门槛）→ P1（Bug 1：Sandbox 脏状态基线修复与 Node 回归测试）→ P2（Bug 2：外层 `lx-tui` `Cmd+C` 白名单转发 + 内层 `lx` `LxInput::Copy` 纯复制拆分）→ P3–P4（影响面复核与校验）→ P5–P6（需求三落地：复刻 Codex `/new` 全量重读 + 聚焦/轮次边界轻量 mtime 增量刷新）→ P7（全面 Code Review、编写 `review.md` 并完成全部 P0–P3 修复与文档同步）。

---

## P0. 审核与开工门槛

- [x] 等待用户审核并确认 [design.md](design.md) 与本 `task.md` 后再开始修改任何代码。
- [x] 严格遵守 `AGENTS.md`、`docs/standards/code-writing-standards.md` 与 `docs/standards/html-assets.md`：
  - 修复 bug 先补复现测试（确认失败），再改生产代码（确认转绿）；
  - 生产代码禁止 `unwrap()` / `expect()`；
  - 所有 TUI 与浏览器用户可见文案保持英文；
  - 保持生产单文件 `< 1000` 行，测试单文件 `< 1500` 行；
  - 绝不修改 Git 状态（不 commit / reset / checkout）。

---

## P1. Bug 1：Settings → Sandbox 打开即误报黄色脏点修复（`assets/`、`tests/web_assets.rs`）

- [x] **P1.1 先补复现回归测试（`tests/web_assets.rs`）**：
  - 新增 `sandbox_dirty_baseline_handles_alphabetical_api_payload` 测试（复用 `node_available()` 门控）。
  - 在 Node.js 沙箱中构造与 `web.html` 一致的最小 Sandbox DOM 桩（`sandbox-mode-host`、`sandbox-escalation-host`、`sandbox-network`、`sandbox-roots`、`sandbox-status`、`sandbox-rules`、`actions-sandbox`）与 `createSelect` / `createActionBar` / `refreshActionBars` / `showToast` 桩，加载 `assets/settings_sandbox.js`。
  - 模拟 `GET /api/sandbox` 与 `PUT /api/sandbox` 返回与 Rust `serde_json::to_value` 相同的字母序 `payload.config`（`{ escalation, mode, network_access, writable_roots }`），其中包含带首尾空格的 `writable_roots` 条目（如 `"  /tmp/work  "`）。
  - 断言：
    1. `await loadSandbox()` 完成后 `sandboxDirty() === false`（打开即干净）；
    2. 修改控件值后 `sandboxDirty() === true`；
    3. 调用 `resetSandbox()` 后 `sandboxDirty() === false` 且控件恢复基线值；
    4. 修改后调用 `await saveSandbox()`（返回字母序 payload）完成后 `sandboxDirty() === false`；
    5. `payload.config` 缺省字段（如 `{}`）时加载后 `sandboxDirty() === false`（兜底不误脏）。
  - 运行 `rtk cargo test --test web_assets sandbox_dirty_baseline` 确认修改前测试复现失败。

- [x] **P1.2 修复前端基线归一化并清理死代码（`assets/settings_sandbox.js`、`assets/settings.js`）**：
  - `assets/settings_sandbox.js`：
    - `renderSandbox()` 中对缺失字段补默认值兜底：`sandboxState.mode || 'workspace-write'`、`sandboxState.escalation || 'ask'`；
    - `loadSandbox()` 中先执行 `renderSandbox()`，再执行 `sandboxBaseline = sandboxValues();`（移除原先 `JSON.parse(JSON.stringify(sandboxState))` 直接拷原始响应的做法）；
    - `saveSandbox()` 中同样先执行 `renderSandbox()`，再执行 `sandboxBaseline = sandboxValues();`；
    - 删除空函数 `function updateSandboxDirtyDots() {}`。
  - `assets/settings.js`：
    - 删除 `refreshActionBars()` 中无用的 `if (typeof updateSandboxDirtyDots === 'function') { updateSandboxDirtyDots(); }` 调用。

- [x] **P1.3 验证 P1**：
  - 运行 `rtk cargo test --test web_assets`，确认语法拼接检查、静态 DOM ID 检查与新增 Sandbox 脏状态回归测试全部通过。

---

## P2. Bug 2：独立 `lx` 消息列表 `Cmd+C` 复制修复（`src/input/`、`src/app/`、`src/event/`）

- [x] **P2.1 先补复现单测（`src/input/encode/tests.rs`、`src/input/tests/mod.rs`、`src/event/tests/focus_and_paste.rs`）**：
  - `src/input/encode/tests.rs`：
    - 新增测试验证 `encode_key_with_super_c(KeyCode::Char('c' | 'C') + SUPER, kitty, true)` 返回 `Some(b"\x1b[99;9u".to_vec())`；
    - 验证 `encode_key_with_super_c(..., kitty, false)` 与 `encode_key(..., kitty)` 仍返回 `None`（保留 `claude` 防护）；
    - 验证 `encode_key_with_super_c(..., TermMode::empty(), true)` 在非 Kitty Legacy 模式下仍返回 `None`（绝不向普通 shell 插入 `c`）。
  - `src/input/tests/mod.rs`：
    - 更新 `cmd('c')` / `cmd('C')` 断言为 `Some(Routed::Lx(LxInput::Copy))`（保持 `ctrl('c')` 为 `Some(Routed::Lx(LxInput::Clear))`）；
    - 新增 `route_for_pane` 测试：焦点在 `Panes`、`pane_lx == false`、Kitty 模式下，`forward_super_c == true` 返回 `Some(Routed::Pane(b"\x1b[99;9u".to_vec()))`，`forward_super_c == false` 返回 `None`。
  - `src/event/tests/focus_and_paste.rs`：
    - 新增端到端回归测试覆盖 6 个核心场景：
      1. 外层终端窗格（`AgentKind::Lx` + Kitty 模式 + 无外层选区）按 `Cmd+C` → 路由放行且不弹外层 toast（`\x1b[99;9u` 字节编码由 `src/input/encode/tests.rs` 与 `src/input/tests/mod.rs` 精确断言）；
      2. 外层终端窗格（`AgentKind::Claude` + Kitty 模式 + 无外层选区）按 `Cmd+C` → 被拦截不发往 PTY；
      3. 外层终端窗格（`AgentKind::Lx` + 有外层 `terminal_selection`）按 `Cmd+C` → 优先复制外层选区并弹终端窗格 toast，不发往 PTY；
      4. 独立 `lx` 窗格（`PaneView::Lx`）消息列表有 `state.lx_selection` 时按 `Cmd+C` → 复制消息文本、在 `pane.lx.toast` 弹出 `Copied` 提示并保留选区高亮；
      5. 独立 `lx` 窗格（`PaneView::Lx`）无选区且输入框有草稿（及审批面板/rewind 选中态打开时）按 `Cmd+C` → **严格无副作用**（输入框草稿保留、审批不被拒绝、rewind 选中态不取消）；
      6. 独立 `lx` 窗格打开 `/resume` 历史面板时按 `Cmd+C` → 正常复制高亮会话 ID（且不清空搜索框）。

- [x] **P2.2 外层 `lx-tui` 白名单放行 `AgentKind::Lx` 的 Kitty `Super+C`（`src/input/encode.rs`、`src/input/mod.rs`、`src/event/input.rs`）**：
  - `src/input/encode.rs`：
    - 新增 `pub fn encode_key_with_super_c(key: KeyEvent, mode: TermMode, allow_super_c: bool) -> Option<Vec<u8>>`；
    - `encode_key(key, mode)` 委托调用 `encode_key_with_super_c(key, mode, false)`；
    - 仅当 `kitty && allow_super_c` 时放行纯 `KeyModifiers::SUPER` + `KeyCode::Char('c' | 'C')`，产出 `\x1b[99;9u`；Legacy 模式下或 `allow_super_c == false` 时继续返回 `None`。
  - `src/input/mod.rs`：
    - 新增 `pub fn route_for_pane(key, mode, focus, overlay, pane_lx, forward_super_c) -> Option<Routed>`，终端分支调用 `encode::encode_key_with_super_c(key, mode, forward_super_c).map(Routed::Pane)`；
    - 原 `pub fn route(...)` 委托调用 `route_for_pane(..., false)`。
  - `src/event/input.rs`：
    - 计算 `forward_super_c`：`!pane_lx && state.active_pane().is_some_and(|pane| pane.agent.as_ref().is_some_and(|agent| agent.kind == crate::detect::AgentKind::Lx))`；
    - `handle_key_event` 调用 `input::route_for_pane(key, mode, state.focus(), overlay, pane_lx, forward_super_c)`；
    - 确认 `copy_terminal_selection(state)` 保持在路由之前，确保外层 `Shift+拖拽` 终端选区始终最高优先。

- [x] **P2.3 内层 `lx` 拆分纯复制命令 `LxInput::Copy`（`src/app/actions.rs`、`src/input/mod.rs`、`src/event/input.rs`、`src/app/update/pane.rs`）**：
  - `src/app/actions.rs`：
    - 在 `enum LxInput` 新增 `Copy` 变体，并更新 `Clear` 注释区分 `Ctrl+C` 与 `Cmd+C`。
  - `src/input/mod.rs`：
    - `lx_input_key` 中 `KeyModifiers::SUPER` 分支将 `KeyCode::Char('c' | 'C')` 改为 `Some(LxInput::Copy)`；`Ctrl+C` 保持 `Some(LxInput::Clear)`。
  - `src/event/input.rs`：
    - `Routed::Lx(command)` 分支新增 `LxInput::Copy` 处理：先尝试 `copy_lx_selection(state, &geometry.rects, cache)`，成功则 `*dirty = true`；否则仅当当前窗格处于未被 `task`/`approvals`/`ask` 遮挡的 `/resume` 历史面板时调用 `update::apply_lx_input(state, command)` 并置 `*dirty = true`；其余情况不做任何动作。
  - `src/app/update/pane.rs`：
    - 在 `apply_lx_input` 顶部（`task` / `approvals` / `ask` / `rewind` 之前）专设 `if command == LxInput::Copy` 守卫：仅当未被遮挡的 `SlashPanel::History(_)` 打开时执行 `super::resume_edit::copy_resume_session_id(state, pane_id)`，其余一律直接 `return`；
    - 在主 `match command` 中将 `LxInput::Cut => {}` 扩为 `LxInput::Copy | LxInput::Cut => {}`，确认 `edits_text(LxInput::Copy) == false`。

---

## P3. 影响面复核与测试完整性检查

- [x] 使用 `grep` 核对全仓是否存在残留旧断言（例如其他测试文件中断言 `Super+C` 产生 `LxInput::Clear` 或断言 `updateSandboxDirtyDots`）。
- [x] 检查所有新增/修改文件的行数，确认生产文件 `< 1000` 行、测试文件 `< 1500` 行，无 `unwrap()` / `expect()` 泄漏到生产代码，无中文可见文案泄漏到 TUI / Web UI。

---

## P4. 精确校验与全量门禁（优先使用 `rtk`）

- [x] 定向测试（受影响模块）：
  - `rtk cargo test --test web_assets`（4 passed）
  - `rtk cargo test --lib input::encode::`（14 passed）
  - `rtk cargo test --lib input::tests::`（74 passed）
  - `rtk cargo test --lib event::tests::focus_and_paste`（24 passed）
  - `rtk cargo test --lib event::tests::lx_view`（16 passed）
  - `rtk cargo test --lib event::tests::terminal`（12 passed）
  - `rtk cargo test --lib event::tests::agent_menu`（22 passed）
  - `rtk cargo test --lib event::standalone::tests::`（11 passed）
  - `rtk cargo test --lib app::update::`（1178 passed）
- [x] 静态检查与格式化门禁：
  - `rtk cargo fmt --check`（通过）
  - `rtk cargo clippy --all-targets -- -D warnings`（0 errors）
- [ ] 提示用户使用 `cargo run` 进行交互式确认：
  1. Settings → Sandbox Tab：无改动时无黄点，改动后亮黄点，Reset/Save 后黄点消失，且其他 Tab 保存不再误触发 `sandbox.json` 重写；
  2. 工作区终端窗格中启动 `lx`：拖选消息列表文本（含 Ask 列表态上方消息流）后 `Cmd+C` 可正常复制并显示窗格内 `Copied` 提示；输入框有草稿且无选区时 `Cmd+C` 不清空草稿；`claude` 窗格按 `Cmd+C` 不误插入 `c`；
  3. 跨进程设置重载：在工作区窗格内运行 `lx`，在浏览器 Settings 修改 Provider Key / 新增 Subagent 角色并保存，切回 `lx` 后确认下一轮请求与 `@` 角色立即生效且保留当前会话手动模型；修改 `defaultModel` / 默认 `Sandbox mode` 后执行 `/new`，确认新会话切换为最新全局默认值。

---

## P5–P6. 需求三落地：Codex 风格 `/new` 全量重读 + 聚焦/轮次边界轻量 mtime 增量刷新

- [x] **P5. 新增 `Effect::ReloadDiskConfig` 与 `DiskConfigWatcher` 核心模块（`src/app/effects.rs`、`src/app/update/chat/session.rs`、`src/db/service.rs`、`src/event/config_reload/`）**：
  - `src/app/effects.rs` & `src/db/service.rs`：新增事件层效应 `Effect::ReloadDiskConfig { pane }`。
  - `src/app/update/chat/session.rs`：Native `new_session` 清空 `target.lx.chat.selection = None`（对齐 Codex `/new` 采用最新 `defaultModel`）并入队 `Effect::ReloadDiskConfig { pane }`（AI Web 仅推 `ResetAiWebSession`）。
  - `src/event/config_reload/mod.rs`：实现纯本地微秒级 `DiskConfigWatcher`（基于 `modified + len` 文件指纹）、`reload_all`（`/new` 无条件全量重读与 `AGENTS.md` 刷新，任意文件 JSON 损坏保留旧值并告警）、`sync_if_changed`（遵循 Codex `session_defaults_only`，保留已有会话模型与 `/permission` 覆盖，不打断在途轮次）、`refresh_pinned_subagent_models`、`mark_synced` 与 `pump_disk_config`。
  - `src/event/config_reload/tests.rs`：新增 10 组单元测试覆盖全量重读、增量 mtime 检测、`connect.json`、损坏配置（含 `skills.json`/`mcp.json`）保留旧态、删除回退默认、`/new` 重置与跳重同步、已打开 `/model` 面板刷新及 AI Web 跳过。
- [x] **P6. 接入事件循环并完成门禁验证（`src/event/standalone.rs`、`src/event/mod.rs`）**：
  - `src/event/standalone.rs`：`run_loop` 初始化 `DiskConfigWatcher`，在 `FocusGained`、非 `/new` 裸 `Enter`、`Tab`/`@`/`/` 分发前及 `process_receiver.recv()` 入口执行轻量增量同步，每帧调用 `pump_disk_config` 处理 `/new` 全量重读与 `BeginChatTurn`/`StartChatStream`/`FinishChatTurn`/`DrainSubagentReports` 轮次边界同步，并在进程内写盘后调用 `mark_synced`。
  - `src/event/mod.rs`：工作区循环同步接入 `pump_disk_config` 与 `mark_synced`（`drain_settings_events`、`initialize_mcp`、`SaveModelChoice`、`ConnectEvent`）。

---

## P7. 全面审查（`review.md`）、P0–P3 修复闭环与文档同步

- [x] **P7.1 多维对抗式审查并输出 [review.md](review.md)**：按 `P0 → P3` 排序记录 15 项可修复问题（P0×1、P1×3、P2×6、P3×5）与 4 项架构边界备案。
- [x] **P7.2 修复 Bug 1 & Bug 2 审查项（`157a8fc`）**：
  - P2-1 / P3-1 / P3-2：`src/event/input.rs` 修复 Ask 列表态上方消息流选区复制、对齐 `/resume` 遮挡守卫、为 `btw`/`agents` 编辑态补充 `preview_selection()`；`src/input/mod.rs` 排除 `Ctrl|Alt` 组合；补充回归单测。
  - P3-4：`assets/settings_sandbox.js` 补 `Array.isArray(writable_roots)` 兜底；`tests/web_assets.rs` 补充空行、失败态与 `PUT` 归一化往返回归断言。
- [x] **P7.3 修复需求三审查项（`ca3fa61`）**：
  - P0-1：移除 UI 事件循环上阻塞网络的 `ensure_connect_oauth_fresh().await`，收口为纯本地微秒级同步路径（OAuth 续期保持在 `stream_start.rs` 后台任务）。
  - P1-1 / P1-2 / P1-3：损坏 `skills.json`/`mcp.json` 预校验保留旧运行态；移除 `reload_models` 自动入队 `RefreshModelsCatalog`；覆盖 `FinishChatTurn`、`DrainSubagentReports` 与 `process_receiver` 队列/steer 升格前同步。
  - P2-2 / P2-3 / P2-4 / P2-5 / P3-3 / P3-5：跳过 `/new`/`/clear` 裸 `Enter` 双重重载；`mark_synced` 抑制进程内写盘重复重载；`reload_all` 补充 `refresh_agents_md`；新增 `ModelPicker::sync_models` 原地刷新已打开 `/model` 面板；`should_sync_before_terminal_event` 纳入 `Tab`/`@`/`/`；AI Web `/new` 跳过 `ReloadDiskConfig`；`apply_models_changed` 无变化不刷全量状态行；补全 10 组单测。
- [x] **P7.4 同步更新文档与最终门禁校验**：
  - 同步更新 `design.md`、`task.md`、`review.md` 与 `docs/standards/project-directory-structure.md`；
  - 最终门禁全绿：`rtk cargo fmt --check`、`rtk cargo clippy --all-targets -- -D warnings`（0 errors）、`rtk cargo test --test web_assets`（4 passed）、`input::encode::`（14 passed）、`input::tests::`（75 passed）、`event::tests::focus_and_paste`（25 passed）、`event::config_reload::`（10 passed）、`event::standalone::tests::`（11 passed）、`app::update::`（1178 passed）、`db::service::resume_tests::`（11 passed）。

---

## P8. 合并到 `dev` 与工作区清理

- [x] 以 `--no-ff` 将 `feature/sandbox-dirty-lx-copy-and-settings-reload` 合并到 `dev`（`bcf5124c`）：`src/app/update/chat/session.rs` 与 `docs/standards/project-directory-structure.md` 自动合并成功，`dev` 侧 `sandbox_allow_all` 继承与 `todo_bar.rs`/`widgets` 文档、本分支 `/new` 清空 `selection`、`Effect::ReloadDiskConfig` 与 `config_reload/` 登记均完整保留。
- [x] 合并后定向回归全绿：`web_assets`（4）、`event::config_reload::`（10）、`event::standalone::tests::`（11）、`event::tests::focus_and_paste`（25）、`input::encode::`（14）、`input::tests::`（76）。
- [x] 移除 `.worktrees/sandbox-dirty-lx-copy-and-settings-reload` 与已合并分支，并删除其隔离开发库。
