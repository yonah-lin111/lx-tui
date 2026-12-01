# 主区域窗格远程终端（SSH Console）— 执行任务

> 状态：**已实现并完成 Code Review 全部 P0–P3 修复与自动化校验（工作区分支 `feat/pane-remote-terminal`，待用户人工实测并确认是否合并）**
> 设计依据：[design.md](design.md) · [review.md](review.md)
> 执行红线：
> - 生产代码禁止 `unwrap()` / `expect()`；错误统一 `Result` + `?` 向上传播；
> - 单生产文件严格控制在 1000 行以内（新增逻辑按职责建独立子模块）；
> - TUI 用户可见文案全部英文并收敛到 `src/ui/text/remote.rs`；Web 控制台默认英文并同步补齐 `assets/i18n_dict.js` 中文映射；
> - 密码绝不出现在日志、Debug 输出与 GET API 响应中；配置文件 `remote.json` 使用 `0600` 原子写入；
> - 关闭远程连接、关闭窗格/标签/工作区及退出 `lx-tui` 全路径必须彻底释放 SSH 连接与 Tokio 任务。

---

## P0. 基线核对与依赖引入

- [x] 用户审核确认 [design.md](design.md) 与本任务清单。
- [x] 在 `Cargo.toml` 添加 `russh = { version = "0.63", default-features = false, features = ["ring", "flate2", "rsa"] }`（按实际 crates.io 兼容版本锁定并确认不与既有 `ring` 冲突）。
- [x] 执行 `cargo check --lib` 验证依赖解析与编译基线通过。

---

## P1. 配置层（`src/config/remote.rs`）

- [x] 新建 `src/config/remote.rs`，在 `src/config/mod.rs` 注册并按需导出。
  - [x] 定义 `DEFAULT_SSH_PORT = 22`、`ParsedRemoteAddr`、`RemoteHostConfig`（含自定义脱敏 `Debug`）、`RemoteSettings`。
  - [x] 实现 `parse_remote_ip(&str) -> Result<ParsedRemoteAddr, String>`：支持 IPv4、`IPv4:port`、IPv6、`[IPv6]:port`，拒绝域名、空白、控制字符、端口 `0` 或越界。
  - [x] 实现 `validate_remote_settings(&RemoteSettings)`：校验 ID 格式与唯一性、IP/端口、用户名、密码非空无控制符、`(ParsedRemoteAddr, username)` 去重、可选 `host_key_fingerprint` 格式。
  - [x] 实现路径解析 `remote_config_path()`（`~/.lx-t[-dev]/config/remote.json`）、IO 锁 `remote_config_io_lock()`、`load_remote_from` / `load_remote_or_default`、`save_remote_to`（复用 `super::openclaw::write_private_file_atomic` 保持 `0600` 原子写）。
  - [x] 实现 TOFU 指纹原地安全回写 `save_learned_host_key_at(path, host_id, expected_addr, fingerprint)`（持锁 RMW，若主机已被删除或改 IP 则静默跳过）。
- [x] 新建单元测试 `src/config/remote/tests.rs`：
  - [x] IPv4 / IPv6 / 带端口 / 非法格式 / 域名 / 端口 0 解析覆盖；
  - [x] 重复 `(addr, username)`、空密码、非法 ID 校验拒绝；
  - [x] `Debug` 输出不含明文密码断言；
  - [x] 原子读写往返与 Unix `0600` 权限断言；
  - [x] TOFU 回写命中、已删主机跳过、改 IP 后跳过断言。

---

## P2. 内置纯 Rust SSH 客户端（`src/remote/`）

- [x] 新建 `src/remote/mod.rs` 与 `src/remote/client.rs`，并在 `src/lib.rs` 注册 `pub mod remote;`。
  - [x] 定义 `RemoteConnectTarget`（自定义脱敏 `Debug`）、`RemoteConnectError`（`Timeout` / `Unreachable` / `HostKeyMismatch { expected, observed }` / `AuthFailed` / `Protocol`）、`RemoteConnectOutcome`、`RemoteSshSession`。
  - [x] 实现 `SshClientHandler::check_server_key`（TOFU：无预期指纹则记录并放行；有预期指纹则精确比对，不一致记录 mismatch 并返回 `Ok(false)` 在发送密码前中止握手）。
  - [x] 实现 `authenticate_with_password_fallback`：先 `authenticate_password`，若服务端拒绝且返回 `MethodKind::KeyboardInteractive`（覆盖 macOS PAM 默认配置）则自动完成 `keyboard-interactive` 问答（上限 4 轮）。
  - [x] 实现 `connect_ssh`：配置 `nodelay: true`、`inactivity_timeout: None`、`keepalive_interval: Some(30s)`、`keepalive_max: 3`；受 10s `tokio::time::timeout` 保护完成建连 → 认证 → `channel_open_session` → `request_pty("xterm-256color", cols, rows, 0, 0, &[])` → `request_shell(true)`。
  - [x] 实现双向 `tokio::select!` I/O 泵：处理 `RemoteCommand::{Write, Resize, Disconnect}` 与 `ChannelMsg::{Data, ExtendedData, ExitStatus, Eof, Close}`；退出时执行带 300ms 超时的 `channel.close()` + `handle.disconnect()`，仅非主动关闭时回调 `PtyEvent::Exited`。
  - [x] 实现 `RemoteSshSession::{token, write, resize, kill, shutdown}` 与 `Drop`（兜底置位 `closed` + `abort()`，彻底防止任务/连接泄漏）。
- [x] 新建单元测试 `src/remote/tests.rs`：
  - [x] `RemoteConnectTarget` 的 `Debug` 脱敏断言；
  - [x] TOFU 状态机（首次学习 / 匹配放行 / 不匹配拦截）；
  - [x] `RemoteSshSession::resize` 同尺寸去重、`write` 在关闭后返回 `BrokenPipe`、`kill` / `shutdown` / `Drop` 正确中止后台任务断言。

---

## P3. 应用状态、浮层模型与更新层（`src/app/`）

- [x] 状态扩展：
  - [x] `src/app/state.rs`：`AppState` 新增 `pub remote_config: RemoteSettings` 并默认初始化。
  - [x] `src/app/state/pane.rs`：新增 `PaneRemoteStatus`、`PaneRemoteState` 与 `Pane.remote: Option<PaneRemoteState>` 及只读辅助方法（不写入任何 DB 持久化路径）。
  - [x] `src/app/effects.rs`：新增 `Effect::ConnectRemoteHost { pane: PaneId, host_id: String }` 与 `Effect::DisconnectRemoteHost { pane: PaneId }`。
- [x] 浮层与菜单模型：
  - [x] `src/app/overlay/remote_connect.rs`（新文件）：实现 `RemoteHostRow` 与 `RemoteConnectDialog`（`filtered_indices`、`selected_host`、`normalize_selection`、`move_selection`、`select`、`clear_query`、`scroll_viewport`、`set_viewport`、`double_click` 状态、内建 `scroll_drag`）。
  - [x] `src/app/overlay/mod.rs`：注册 `mod remote_connect; pub use remote_connect::*;`，向 `OverlayKind`、`Overlay`、`Overlay::kind`、`Overlay::input` / `input_mut`、`Overlay::clear_selection` 增加 `RemoteConnect`；向 `MenuCommand` 增加 `RemoteTerminal` 与 `DisconnectRemote`（后者进入 `requires_confirm()`）。
- [x] 菜单与弹窗更新逻辑：
  - [x] `src/app/update/menu/mod.rs`：
    - [x] `open_pane_menu` 按分组规范在 `OpenPrompt` 后追加 `RemoteTerminal`，有远程态时追加 `DisconnectRemote`，处于远程连接态时隐藏 `SwitchToWorkspaceCwd` / `SyncWorkspaceToTerminalCwd` / `CopyPath`。
    - [x] `activate_menu` 处理 `(RemoteTerminal, Pane)` → `open_remote_connect_dialog`，处理 `(DisconnectRemote, Pane)` → 推入 `Effect::DisconnectRemoteHost { pane }`。
  - [x] `src/app/update/remote_connect.rs`（新文件）并在 `src/app/update.rs` 导出：
    - [x] 实现 `open_remote_connect_dialog`、`apply_remote_connect_key`、`commit_remote_connect`、`set_remote_connect_selection`、`clear_remote_connect_query`、`scroll_remote_connect`、`set_remote_connect_viewport`、`remote_connect_double_click`。
  - [x] `src/app/update/dialog.rs`：`apply_overlay_key` 与 `apply_overlay_paste` 增加 `Overlay::RemoteConnect` 分派与粘贴后 `normalize_selection()`。
  - [x] `src/input/mod.rs`：`overlay_key` 增加 `OverlayKind::RemoteConnect` 键位路由。
- [x] 单元测试：
  - [x] `src/app/update/remote_connect/tests.rs`：搜索过滤、空列表、无匹配、上下切换、清空搜索、回车/双击提交、目标窗格失效保护；
  - [x] 补充 `src/app/update/tests.rs`：本地窗格右键菜单含 `RemoteTerminal` 且不含 `DisconnectRemote`；远程态窗格含 `DisconnectRemote`（行内二次确认）且隐藏本地路径三项。

---

## P4. UI 文案与渲染层（`src/ui/`）

- [x] 新建 `src/ui/text/remote.rs` 并在 `src/ui/text.rs` 注册导出：集中全部英文菜单项、弹窗标题/占位/按钮/空态/标签与 Toast 文案。
- [x] `src/ui/overlay/menu.rs`：`menu_labels` 补充 `MenuCommand::RemoteTerminal` 与 `MenuCommand::DisconnectRemote`（含 `confirming` 文案）。
- [x] 新建 `src/ui/overlay/remote_connect.rs` 并在 `src/ui/overlay.rs` 注册与分派渲染：
  - [x] 实现 `RemoteConnectButton::{Connect, Clear, Cancel}`、`remote_connect_shell`、`remote_connect_max_rows`、`remote_connect_visible_start`、`remote_connect_search_rect`、`remote_connect_scrollbar`、`remote_connect_row_at`、`remote_connect_button_at` 与 `render_remote_connect`。
  - [x] 视觉严格对齐 `AgentTitleDialog`（宽 56、高 9–17、顶部 `render_input`、`── remote hosts ──` 紧凑分割线、最多 5 条双行主机列表、`(connected)` 标记、溢出右侧 `▐` 滚动条、底部 3 枚胶囊按钮、无可选时 `connect` 置灰、极小屏防重叠）。
- [x] `src/ui/main_content/panes.rs`：
  - [x] 远程连接态窗格顶部标题显示 `SSH <display_target>`（带 OSC 标题时为 `SSH <display_target> · <osc>`），前缀使用强调色便于与本地终端区分；
  - [x] 远程连接态跳过本地 Agent 路径绘制。
- [x] 单元测试：
  - [x] `src/ui/overlay/remote_connect/tests.rs`：几何高度夹取、双行命中、滚动条命中与避让、按钮命中、空态与无匹配渲染、极窄/极矮屏安全降级；
  - [x] 补充 `src/ui/main_content/panes.rs` 测试：远程窗格顶部标题展示与超宽截断。

---

## P5. 事件循环、会话替换、键鼠路由与资源清理（`src/event/`）

- [x] 新建 `src/event/remote.rs` 并在 `src/event/mod.rs` 注册：
  - [x] 定义 `PaneSession::{Local(PtySession), Remote(RemoteSshSession)}`（提供 `token` / `write` / `resize` / `process_id` / `is_remote` / `kill`）。
  - [x] 实现 `RemoteConnectManager`（管理按 `PaneId` 追踪的在途 `(connect_id, JoinHandle)`，提供 `alloc_id` / `insert_with_id` / `take_if_matching` / `cancel` / `prune_to_live_panes` / `abort_all`）。
  - [x] 实现 `apply_remote_effects`、`handle_remote_connected`（含 TOFU 指纹回写与旧会话释放、清屏、`Terminal::new` 与尺寸对齐）、`handle_remote_connect_failed`、`handle_remote_session_exit`（释放远程会话、清理 `pane.remote`、重置 `Terminal`、弹 Toast 并调用 `reconcile_sessions_with_host` 恢复本地 shell）。
- [x] 贯穿 `PaneSession` 与清理链路：
  - [x] `src/event/mod.rs`：`sessions` 类型切为 `HashMap<PaneId, PaneSession>`；启动加载 `remote_config`；`AppEvent` 拆出 `src/event/app_event.rs` 并新增 `RemoteConnected` / `RemoteConnectFailed`；实例化 `RemoteConnectManager`；退出调用清理。
  - [x] `src/event/session.rs`、`src/event/dispatch.rs`、`src/event/input.rs`、`src/event/layout.rs`、`src/event/mouse/`：签名适配 `&mut HashMap<PaneId, PaneSession>`（远端 `PaneExit` 分流至 `handle_remote_session_exit`；`reconcile_sessions_with_host` 同步裁剪 `remote_mgr`）。
  - [x] `src/event/cleanup.rs`：`shutdown_for_exit` 先 `remote_mgr.abort_all()`，再在 `shutdown_all_ptys` 中并发优雅关闭全部 `PaneSession::Remote`（300ms 宽限超时 `abort()`）与本地 `PtySession`（SIGTERM→200ms→SIGKILL）并清空表。
- [x] 浮层键鼠路由：
  - [x] 新建 `src/event/overlay/remote_connect.rs` 并在 `src/event/overlay/mod.rs` 分派（单击选中、双击连接、按钮点击、点外部关闭、`overlay_input_rect` 文本选区支持）。
  - [x] `src/event/mouse/press/overlay_scrollbar.rs`、`src/event/mouse/drag/overlay.rs`、`src/event/mouse/wheel/overlay.rs` 补齐 `Overlay::RemoteConnect` 滚动条点击/拖拽与滚轮支持。
- [x] 配置热重载与 Settings 事件：
  - [x] `src/event/config_reload/mod.rs`：`ConfigPaths`、`ReloadReport`、`DiskConfigWatcher` 增加 `remote` 路径与 `reload_remote`（损坏保留旧值）。
  - [x] `src/event/inventory.rs`：`drain_settings_events` 处理 `SettingsEvent::RemoteChanged`。
- [x] 单元测试：
  - [x] `src/event/remote/tests.rs`：连接失败保留本地终端、连接成功替换会话并清屏、过期 `connect_id` 自动 `kill()` 丢弃、关闭窗格/退出时中止在途任务与释放远程会话、远程退出自动恢复本地 shell；
  - [x] 补充 `src/event/config_reload/tests.rs` 与 `src/event/inventory/tests.rs` 覆盖 `remote.json` 热重载与损坏保护。

---

## P6. Web 设置服务与浏览器前端（`src/settings/service/` + `assets/`）

- [x] 后端 API：
  - [x] `src/settings/service.rs`：`SettingsEvent` 新增 `RemoteChanged(Box<RemoteSettings>)`；`ServiceState` 新增 `remote_path(&self) -> PathBuf`（支持测试隔离 `user_root`）。
  - [x] 新建 `src/settings/service/remote.rs`：实现 `GET /api/remote`（严格脱敏、无明文密码）与 `PUT /api/remote`（持写锁、同 IP 留空继承旧密码、改 IP 强制重填密码并清指纹、`reset_host_key` 支持、校验 400、落盘并广播 `RemoteChanged`）。
  - [x] `src/settings/service/handlers.rs`：注册 `/api/remote` 路由。
  - [x] `src/settings/service/page.rs`：静态资源白名单新增 `"/settings_remote.js"`。
- [x] 浏览器前端（对齐 `Prompt` 主从分栏布局）：
  - [x] `assets/web.html`：Settings 侧栏新增 `#tab-remote`、主区新增 `#view-remote`（顶部 `.commands-toolbar` + `.models-grid` 左列表 `#remote-hosts-list` / `+ Add Host` + 可拖拽 `#remote-resizer` + 右侧 `.editor-card` 空态/编辑区；严格仅 IP / Username / Password 3 个输入字段 + 已有指纹时的只读摘要与 `Reset Host Key` 按钮）、底部按序引入 `/settings_remote.js`。
  - [x] `assets/settings.js`：`TAB_KEYS` 追加 `'remote'`，`initSettingsView` 注册 `remote-resizer`，`showTab` 增加切走隐藏密码与切入懒加载 `loadRemote(false)`，`refreshSettingsI18n` 增加 `renderRemoteView()`。
  - [x] 新建 `assets/settings_remote.js`：主从列表渲染（无 `innerHTML`，`clearSegmentList` 保留 Glass 胶囊）、增删改草稿、`actionBars.remote` 脏态批量保存/重置、`:22`/IPv6 归一化、密码显隐切换、`Reset Host Key`、`Reload` 脏态确认与错误 Toast。
  - [x] `assets/settings.css` / `assets/theme.css`：补齐 Default 与 Glass 兼容样式及窄屏响应式滚动（`settings.css` 严禁出现 `--glass-*` 令牌）。
  - [x] `assets/i18n_dict.js`：补全全部新增英文文案的简体中文翻译（无死键、无重复键、占位符对齐）。
- [x] 契约与服务测试：
  - [x] 新建 `src/settings/service/tests/remote.rs` 并在 `src/settings/service/tests.rs` 注册：覆盖 GET 脱敏、PUT 校验/继承密码/改 IP 拒继承并清指纹/`reset_host_key`/403 token 与跨源拦截/`RemoteChanged` 广播。
  - [x] 更新 `src/settings/service/tests/page.rs`：断言 `GET /settings_remote.js` 返回 200 且不含 `innerHTML`。
  - [x] 更新 `tests/web_assets/main.rs`：`SCRIPTS` 同序追加 `"settings_remote.js"`；新增 `tests/web_assets/remote.rs`（DOM ID 契约、严格 3 个输入字段、无外部 URL、Node VM 模拟 GET/脏态/编辑/保存/重置/密码占位往返）。

---

## P7. 全量校验与人工实测验收

- [x] 执行 `cargo fmt --check`（零差异）。
- [x] 执行 `cargo clippy --all-targets -- -D warnings`，确保零警告。
- [x] 执行受影响测试与集成契约测试：
  - [x] `cargo test --lib config::remote`（6 passed）
  - [x] `cargo test --lib remote::`（27 passed）
  - [x] `cargo test --lib remote_connect`（12 passed）
  - [x] `cargo test --lib event::remote`（4 passed）
  - [x] `cargo test --lib event::config_reload`（18 passed）
  - [x] `cargo test --lib event::inventory`（7 passed）
  - [x] `cargo test --lib settings::service`（105 passed）
  - [x] `cargo test --lib ui::main_content::panes`（12 passed）
  - [x] `cargo test --test web_assets`（16 passed）
  - [x] `cargo test --test web_i18n`（3 passed）
- [x] 执行全量 `cargo test`（修复了 1 处既有菜单顺序测试断言 `menus_follow_new_open_switch_rename_close_order`；其余失败均为 `dev` 基线既有 DB 迁移与 `event::chat::tests::flow` 用例，与本功能改动无关）。
- [ ] 待用户运行 `cargo run` 进行交互式实测确认并决定是否合并：
  1. 在 Web 设置页 `Settings -> Remote` 添加/编辑/删除远程主机（验证仅 IP/用户/密码三字段、默认/玻璃双主题与中英切换）；
  2. 在主区域窗格右键点击 `Remote terminal`，验证搜索过滤、键盘上下/回车、鼠标单击选中/双击连接、滚轮/滚动条；
  3. 实测连接 Linux / macOS / Windows 目标主机（密码登录、输入/颜色/vim/窗口 resize、`exit` 自动恢复本地 shell、右键 `Disconnect remote`、TOFU 指纹记录与重置、关闭窗格与退出 `lx-tui` 资源释放）。

---

## P8. Code Review 缺陷修复（见 `review.md`）

- [x] **P0 修复**：
  - [x] P0-1：`run_io_pump` 启动闸门 + `RemoteSshSession::start()`（`sessions.insert` 与 `resize` 后放行，消除首屏丢帧与秒退僵尸态）。
  - [x] P0-2：`run_io_pump` 拆分并发读写半部（`channel.split()`），消除大文本粘贴/并发刷屏双向有界队列死锁。
  - [x] P0-3：`PUT /api/remote` 预填既有 ID 且新主机严禁继承被删旧主机的密码与 TOFU 指纹。
- [x] **P1 修复**：
  - [x] P1-1：`open_interactive_shell` 显式等待 `pty-req` / `shell` 的 `ChannelMsg::Success`/`Failure` 回执并缓存早到输出。
  - [x] P1-2：远端窗格跳过本地 Agent 轮询与延迟启动、`handle_remote_connected` 清空残留本地态、`RestartPanePty` 清理 `pane.remote` 并取消在途连接。
  - [x] P1-3：`switch_to_workspace_cwd` / `SyncWorkspaceToTerminalCwd` / `CopyPath` 复检 `!is_remote_connected()`，异步连接/退出时关闭过期窗格菜单。
  - [x] P1-4：`ReleasePanes` 与主循环完整裁剪 `remote_mgr`，`handle_remote_connect_failed` 守卫已关窗格防降级全局 Toast。
  - [x] P1-5：远端会话退出时取消该窗格挂起的切换连接 `remote_mgr.cancel(pane)`。
  - [x] P1-6：`AbortableStream` 封装 `TcpStream` 防止 KEX 超时/取消泄漏 `russh` 内部任务与 TCP 套接字。
  - [x] P1-7：Web `saveRemote()` 补齐 `'ok'` Toast 与 `.catch()` 错误 Toast。
  - [x] P1-8：Web `renderRemoteHostsList()` 改用 `clearSegmentList` 保留 Glass `.seg-pill` 并纳入 `tests/web_assets/glass.rs`。
- [x] **P2 修复**：
  - [x] P2-1：收紧 `authenticate_with_password_fallback`（不重复试错、拒绝 `echo: true`/2FA 误送密码、认证断连映射 `AuthFailed`）。
  - [x] P2-2：补齐 `scroll_drag` 清理、极小屏点击关闭、`PaneKind/PaneView::Terminal` 校验及 `RemoteConnectDialog::refresh_hosts` 热重载刷新。
  - [x] P2-3：移除 `PutRemoteRequest.hosts` 的 `#[serde(default)]` 防 `{}` 误清空。
  - [x] P2-4：补齐窄屏 `.models-grid` 滚动、`:22`/IPv6 归一化、`remoteBaseline === null` 保护与 `Reload` 按 `id` 保持编辑项。
  - [x] P2-5：同步更新 `design.md` 与 `task.md`。
- [x] **P3 修复**：
  - [x] P3-1：TOFU 首连会话内锁定公钥（Rekey 校验）及双窗格并发首连冲突（`SaveLearnedHostKeyOutcome::Conflict`）拦截。
  - [x] P3-2：`visible == 0` 滚轮守卫、滚动条轨道高度钳制、`(connected)` 标签青色强调。
  - [x] P3-3：移除 `PutRemoteHostRequest` 的 `Debug` 派生、补 `.warn` 样式与 `aria-current="true"`、清理 3 条死翻译键及 Glass 指纹圆角。
- [x] 复验通过：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 与全部受影响单测/集成契约测试全绿（`config::remote` 6、`remote::` 42、`remote_connect` 23、`event::remote` 12、`event::config_reload` 18、`event::inventory` 7、`settings::service` 107、`ui::main_content::panes` 12、`web_assets` 16、`web_i18n` 3）。
