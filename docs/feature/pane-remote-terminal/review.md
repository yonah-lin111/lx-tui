# Pane 远程终端功能 Code Review 报告

> 分支：`feat/pane-remote-terminal`（评审基线：`cc064b69`，已全量修复并合并至 `dev`）  
> 评审范围：配置与持久化（`src/config/remote.rs`）、SSH 客户端（`src/remote/`）、事件与会话生命周期（`src/event/`）、TUI 状态/输入/渲染（`src/app/`、`src/input/`、`src/ui/`）、Web 设置 API 与前端（`src/settings/service/remote.rs`、`assets/`、`tests/web_assets/`）及特性文档。  
> 排序规则：按严重程度从 **P0（严重）** 到 **P3（低危）** 排序，包含关键点、错误原因与修复方案。

---

## P0（严重：死锁、僵尸会话、凭据与 TOFU 安全绕过）

### P0-1：`run_io_pump` 早于 `RemoteConnected` 启动，导致首屏输出丢失及远端秒退形成僵尸会话
- **关键点**：`src/remote/client.rs`（`connect_ssh_inner`）、`src/event/remote.rs`（`handle_remote_connected` / `handle_remote_session_exit`）
- **错误原因**：`connect_ssh_inner` 在返回 `RemoteConnectOutcome` 之前就 `tokio::spawn(run_io_pump(...))`，随后后台任务才发送 `AppEvent::RemoteConnected`。多线程 Tokio 下，泵任务可抢先将 `PaneOutput`（MOTD/提示符/ConPTY 首屏）甚至 `PaneExit`（`nologin`/瞬断）写入 FIFO `mpsc`；主循环消费时 `sessions[pane]` 尚未切换（token 不匹配），导致首屏被静默丢弃；若 `PaneExit` 抢先被丢弃，随后 `RemoteConnected` 会把泵已退出的 `RemoteSshSession` 写入 `sessions`，窗格永久卡死在 `Connected` 僵尸态。
- **修复方案**：为 `run_io_pump` 增加 `tokio::sync::oneshot` 启动闸门与 `RemoteSshSession::start()`；仅在 `handle_remote_connected` 完成 `sessions.insert(pane, PaneSession::Remote(...))` 与初始 `resize` 后触发启动，并由 `RemoteSshSession` 持有启动发送端（Drop 时自动释放）。

### P0-2：`run_io_pump` 在单 `tokio::select!` 内阻塞等待 `channel.data().await`，存在有界通道双向死锁
- **关键点**：`src/remote/client.rs`（`run_io_pump`）
- **错误原因**：`run_io_pump` 在 `cmd_rx.recv()` 分支内同步 `.await` 完 `channel.data(&bytes[..]).await`，期间完全不轮询 `channel.wait()`。在 `russh 0.63.3` 中出站发送缓冲容量为 10、入站 `Channel` 缓冲容量为 100，且 `Session::run` 收到远端数据时阻塞等待 `chan.send().await`。大段粘贴或在远端持续刷屏时输入会填满双向队列，造成彻底死锁，连 `Disconnect`/`Resize` 都无法响应。
- **修复方案**：通过 `channel.split()` 拆分独立读/写半部（或并发任务），读侧持续消费 `read_half.wait()`，写侧并发处理 `RemoteCommand::{Write, Resize, Disconnect}`；任一侧退出或收到 `Disconnect` 时通过取消信号协同收尾并发送唯一一次 `PaneExit`。

### P0-3：`PUT /api/remote` 同批次删除并新增主机时复用旧 ID，静默继承已删主机的密码与 TOFU 公钥指纹
- **关键点**：`src/settings/service/remote.rs`（`merge_put_hosts`、`allocate_host_id`）
- **错误原因**：`used_ids` 仅收集本次 `submitted` 中的 ID，未包含磁盘上的 `existing.hosts`；当用户删除 `remote-1` 并新增一台主机（`id: ""`）时，`allocate_host_id` 立刻复用 `remote-1`，随后 `existing_by_id.get("remote-1")` 将新主机误判为正在编辑被删旧主机。这导致：
  1. 删后重加同 IP 主机时，旧 TOFU 公钥指纹被静默复活（违背 D6）；
  2. 删旧加新且留空密码时，新账号绕过必填校验并静默继承被删主机的明文密码；
  3. 复用旧 ID 还会与 TUI 已连接旧 `remote-1` 的窗格发生标识冲突。
- **修复方案**：`used_ids` 同时预填充 `existing.hosts` 的所有 ID；记录 `let is_new = raw_id.is_empty()`，新建主机严禁查 `existing_by_id` 继承密码或指纹。

---

## P1（高危：功能正确性、安全隔离与资源泄漏）

### P1-1：`open_interactive_shell` 未等待服务端对 `pty-req` / `shell` 的 `Success`/`Failure` 回执
- **关键点**：`src/remote/client.rs`（`open_interactive_shell`）
- **错误原因**：`russh` 的 `request_pty(true, ...)` 与 `request_shell(true)` 仅将消息入队即返回 `Ok(())`，不等待 `SSH_MSG_CHANNEL_SUCCESS`/`FAILURE`，而 `run_io_pump` 将 `ChannelMsg::Failure` 静默忽略。连接 `PermitTTY no` 或 ConPTY 分配失败的主机时，会误报连接成功并杀掉用户原本地 shell。
- **修复方案**：在 `request_pty(true, ...)` 与 `request_shell(true)` 后分别等待 `ChannelMsg::Success`（缓存期间可能提前到达的 `Data`/`ExtendedData` 交由泵启动后立即转发）；收到 `Failure`/`Eof`/`Close`/`None` 时直接返回 `RemoteConnectError::Protocol`。

### P1-2：远程窗格与本地 Agent 轮询 / `RestartPanePty` 冲突，可触发远端命令注入与本地/远端状态脑裂
- **关键点**：`src/event/session.rs`（`poll_active_agents_with_tracker`、`flush_pending_agent_launches_at`、`apply_pty_effects_with_tracker`）、`src/event/remote.rs`（`handle_remote_connected`、`disconnect_remote_pane`）
- **错误原因**：
  1. `handle_remote_connected` 未清理 `pending_launch`、残留本地 Agent 元数据（`terminal_agent_*` / `restoring_agent`）及终端选区/滚动拖拽；
  2. 远程输出触发 300ms 轮询时，`PaneSession::Remote::process_id()` 返回 `None`，`is_idle_shell_process(None)` 返回 `true`，把 `pane.terminal_in_shell` 改写回 `true`，点击侧栏保留的 Agent 条目会把本地 resume 命令直接打进远端 SSH；
  3. `Effect::RestartPanePty` 杀掉远程会话并拉起本地 PTY，却未清空 `pane.remote` 也未取消 `remote_mgr`，造成“底层是本地 shell、UI 与菜单仍显示 SSH 远程态”的状态脑裂。
- **修复方案**：
  - `poll_active_agents_with_tracker` 与 `flush_pending_agent_launches_at` 跳过远程窗格；
  - `handle_remote_connected` 完整清空本地 Agent 残留态、待启动命令与选区拖拽；
  - `apply_pty_effects_with_tracker` 处理 `RestartPanePty` 时同步 `remote_mgr.cancel(pane)` 并置 `pane.remote = None`；
  - `disconnect_remote_pane` 在 `!was_remote_session` 路径下兜底清理残留 `pane.remote = None`。

### P1-3：`Connecting` 期间打开的窗格右键菜单在异步连上后未失效，可将本地 `cd` 写入远端 SSH
- **关键点**：`src/app/update/menu/mod.rs`、`src/app/update/workspace.rs`（`switch_to_workspace_cwd`）、`src/event/remote.rs`（`handle_remote_connected` / `handle_remote_session_exit`）
- **错误原因**：握手期间菜单仍展示 `SwitchToWorkspaceCwd` / `SyncWorkspaceToTerminalCwd` / `CopyPath`。若菜单处于打开或二次确认态时后台连上，菜单不会被关闭且执行动作前未复检 `!pane.is_remote_connected()`，点击确认会把本地路径 `cd` 命令写入远端 SSH。
- **修复方案**：在 `switch_to_workspace_cwd` 及 `activate_menu` 的 `SyncWorkspaceToTerminalCwd`/`CopyPath` 分支补齐 `!pane.is_remote_connected()` 校验；在 `handle_remote_connected` 与 `handle_remote_session_exit` 中关闭指向该窗格的过期 `Overlay::Menu`。

### P1-4：关闭窗格/工作区时在途 SSH 任务漏裁剪，且迟到的 `RemoteConnectFailed` 弹出全局幻影 Toast
- **关键点**：`src/event/mod.rs`、`src/event/cleanup.rs`、`src/event/remote.rs`（`handle_remote_connect_failed`）
- **错误原因**：`remote_mgr.prune_to_live_panes` 仅挂在主循环顶部 `reconcile_sessions_with_host` 返回 `true` 时执行；若同帧内 `layout::pump` 或其他路径先移除了 `sessions` 条目，或窗格从未入 `sessions`，则 `prune_to_live_panes` 永不触发。此外 `handle_remote_connect_failed` 缺少 `state.pane_anywhere(pane).is_none()` 守卫，导致已关闭窗格的失败提示降级为全屏顶部居中全局 Toast。
- **修复方案**：在 `cleanup::apply_cleanup_effects` 消费 `ReleasePanes` 时同步 `remote_mgr.cancel(item.pane)`，并在主循环 `!remote_mgr.is_empty()` 时按活窗格裁剪；在 `handle_remote_connect_failed` 入口补充 `state.pane_anywhere(pane).is_none()` 早退。

### P1-5：远程主机 A 切换至 B 期间若 A 断线，在途连接 B 被孤立且无法取消
- **关键点**：`src/event/remote.rs`（`handle_remote_session_exit`）
- **错误原因**：已连 A 时发起切连 B，`pane.remote` 维持 `Connected(A)` 而 B 留在 `remote_mgr`。若 B 建连前 A 断线，`handle_remote_session_exit` 把窗格重置为本地 shell（`pane.remote = None`），却未取消 `remote_mgr` 中的 B；菜单隐藏了 `Disconnect remote` 导致无法取消，数秒后 B 连上会突然劫持本地 shell。
- **修复方案**：向 `handle_remote_session_exit` 传入 `remote_mgr`，在远端会话退出回到本地 shell 时同步执行 `remote_mgr.cancel(pane)`。

### P1-6：KEX 握手阶段超时或取消时，`russh` 内部 `Session::run` 任务与 TCP 套接字泄漏
- **关键点**：`src/remote/client.rs`（`connect_ssh_inner`）
- **错误原因**：`russh::client::connect_stream` 在内部 `tokio::spawn(session.run(...))` 且不保留取消联动；超时或 `abort()` 丢弃外层 future 时，处于 `kex.active()` 阶段的 `Session::run` 不会轮询 outbound receiver、keepalive 尚未激活且 `inactivity_timeout: None`，导致后台任务与 TCP socket 泄漏。
- **修复方案**：为 `TcpStream` 包一层支持取消唤醒的 `AbortableStream` 传给 `connect_stream`；握手未完成前若外层 future 被 drop，drop guard 立即置取消标志并唤醒 `poll_read`/`poll_write` 返回 `BrokenPipe`，促使 `Session::run` 立刻退出并释放套接字。

### P1-7：Web `saveRemote()` 缺少 `.catch()` 错误提示，服务端校验失败被静默吞掉
- **关键点**：`assets/settings_remote.js`（`saveRemote`）
- **错误原因**：`settings.js` 的 `saveAllDirty().catch(() => {})` 依赖各视图的 `save*()` 自行弹出错误 Toast 并重新抛出；`saveRemote()` 未捕获错误，导致任意 400/500 校验失败只显示红点而无任何原因说明，同时成功 Toast 漏传 `'ok'` 级别。
- **修复方案**：成功时调用 `showToast(t('Remote hosts saved'), 'ok')`，追加 `.catch((error) => { showToast(..., 'error'); throw error; })`，并在 `tests/web_assets/remote.rs` 补全断言。

### P1-8：Glass 主题下 `renderRemoteHostsList()` 直接调用 `replaceChildren()` 销毁 `.seg-pill`
- **关键点**：`assets/settings_remote.js`（`renderRemoteHostsList`）、`tests/web_assets/glass.rs`
- **错误原因**：`#remote-hosts-list` 复用 `.command-list`（已注册进 `SEGMENT_GROUPS`），Glass 主题下选中背景完全由 `.seg-pill` 绘制；每次点击或按键重绘调用 `replaceChildren()` 会销毁 `.seg-pill`，破坏弹簧滑动动效。
- **修复方案**：改用 `clearSegmentList(listEl)`（无该函数时退回 `replaceChildren()`），并将 `"settings_remote.js"` 纳入 `tests/web_assets/glass.rs` 静态回归检查。

---

## P2（中等：协议细节、边界交互、Web 健壮性与文档同步）

### P2-1：`authenticate_with_password_fallback` 会在错误密码时重复试错或向 2FA 误发密码
- **关键点**：`src/remote/client.rs`（`authenticate_with_password_fallback`）
- **错误原因**：回退条件未检查 `partial_success == false` 与 `!remaining_methods.contains(&MethodKind::Password)`；且 `InfoRequest` 无视 `prompt.echo` 与空提示无条件回填密码，认证阶段 `RecvError` 也被归类为 `Protocol` 而非 `AuthFailed`。
- **修复方案**：仅在 `partial_success == false` 且 `remaining_methods` 含 `KeyboardInteractive` 不含 `Password` 时回退；空提示回 `""`，仅对首个非空 `!prompt.echo` 提示发送一次密码（拒绝 `echo: true` 与多轮重复索密）；认证阶段 `RecvError`/`Disconnect` 映射为 `AuthFailed`。

### P2-2：`RemoteConnectDialog` 交互与热重载 4 处边界缺口
- **关键点**：`src/event/mouse/press.rs`、`src/event/overlay/remote_connect.rs`、`src/app/update/menu/mod.rs`、`src/app/update/remote_connect.rs`、`src/event/inventory.rs`、`src/event/config_reload/mod.rs`
- **错误原因**：
  1. `handle_mouse_down_left` 未重置 `Overlay::RemoteConnect(dialog).scroll_drag = None`（拖出窗口松手后会残留拖拽态）；
  2. 极小终端下 `remote_connect_shell` 返回 `None` 时未关闭浮层；
  3. `RemoteTerminal` 入口与连接链路未校验 `pane.kind == PaneKind::Terminal && pane.view == PaneView::Terminal`；
  4. `SettingsEvent::RemoteChanged` 与磁盘热重载 `reload_remote` 未同步刷新已打开的 `RemoteConnectDialog` 主机列表。
- **修复方案**：逐一补齐上述 4 处守卫与 `RemoteConnectDialog::refresh_hosts`。

### P2-3：`PUT /api/remote` 请求体缺失 `hosts` 字段（如 `{}`）会静默清空全部远程主机
- **关键点**：`src/settings/service/remote.rs`（`PutRemoteRequest`）
- **错误原因**：`PutRemoteRequest.hosts` 标注了 `#[serde(default)]`，传 `{}` 或拼错字段名会被解析为空列表直接覆盖 `remote.json`。
- **修复方案**：移除 `PutRemoteRequest.hosts` 的 `#[serde(default)]`，缺字段返回 `400 Bad Request`。

### P2-4：Web `Settings -> Remote` 窄屏滚动、`:22`/IPv6 归一化、初始加载态保护与 Reload 编辑定位
- **关键点**：`assets/settings.css`、`assets/settings_remote.js`
- **错误原因**：
  1. `@media (max-width: 900px)` 下 `.models-grid` 未覆写 `grid-template-rows: max-content max-content; align-content: start; overflow-y: auto;`，窄屏无法滚动编辑表单；
  2. `ipChanged` 用原始字符串比对，与后端 `:22`/IPv6 归一化语义不一致，且 IP 变更后列表仍显示过期 `Host key trusted` 标签；
  3. 首次加载未完成/失败（`remoteBaseline === null`）时仍允许点 `Add Host`，导致 `Save` 永久禁用且 `Reload` 无提示丢草稿；
  4. `applyRemoteServerPayload` 按旧数组下标保留 `remoteEditingIndex`，外部删除主机后会静默切到另一台主机。
- **修复方案**：补齐窄屏 CSS 规则；实现 `normalizeRemoteAddrKey` 并同步隐藏变更 IP 后的列表指纹标签；`remoteBaseline === null` 时禁用新增按钮并弹出加载失败 Toast；`applyRemoteServerPayload` 改为按 `host.id` 重新匹配编辑项。

### P2-5：特性文档 `design.md` 与 `task.md` 与实际实现存在漂移
- **关键点**：`docs/feature/pane-remote-terminal/design.md`、`docs/feature/pane-remote-terminal/task.md`
- **错误原因**：`cc064b69` 将 Web Remote 视图重构为对齐 Prompt 的主从分栏布局后，文档仍停留在旧卡片布局描述，且存在少量符号名漂移（`src/event/app_event.rs`、`shutdown_all_ptys`、`load_remote_or_default`/`save_remote_to`）。
- **修复方案**：同步更新 `design.md` 与 `task.md`，确保与最终实现及本次评审修复完全一致。

---

## P3（低危：纵深安全、视觉细节与代码整洁）

### P3-1：TOFU 首连会话内 Rekey 未锁定首次公钥，且双窗格并发首连不同公钥未被拦截
- **关键点**：`src/remote/client.rs`（`HostKeyState`）、`src/config/remote.rs`（`save_learned_host_key_at`）、`src/event/remote.rs`（`handle_remote_connected`）
- **错误原因**：`HostKeyState` 首连后保持 `expected = None`，后续 SSH rekey 不校验公钥变更；两窗格并发首次 TOFU 连同一主机时，后完成者若拿到不同公钥，`save_learned_host_key_at` 返回 `Ok(None)` 被忽略。
- **修复方案**：`HostKeyState` 首连观测后回填 `expected = Some(observed)` 并记录 `learned = true`；`save_learned_host_key_at` 发现磁盘已有不同指纹时返回明确冲突结果，由 `handle_remote_connected` 杀掉会话并弹出 `HostKeyMismatch` 危险提示。

### P3-2：TUI 弹窗视觉与矮屏滚动条边界细节
- **关键点**：`src/app/overlay/remote_connect.rs`、`src/ui/overlay/remote_connect.rs`
- **错误原因**：`visible == 0` 时滚轮会写入无效视口偏移；偶数矮屏下滚动条轨道多伸出 1 行空白；`(connected)` 标签 `style::accent().patch(highlight)` 的青色被选中白字覆盖。
- **修复方案**：`scroll_viewport`/`set_viewport` 增加 `if visible == 0 { return false; }`；滚动条轨道高度钳制为 `(visible * 2).min(area.height)`；改为 `highlight.patch(style::accent())`。

### P3-3：Web 与 DTO 细节清理
- **关键点**：`src/settings/service/remote.rs`、`assets/settings_remote.js`、`assets/i18n_dict.js`、`assets/theme.css`
- **错误原因**：`PutRemoteHostRequest` 派生了 `Debug`（含明文密码）；`remoteWarning` 未标 `.warn` 样式与 Toast；选中列表项缺 `aria-current="true"`；`i18n_dict.js` 残留 3 条旧卡片死键；Glass 主题下 `#remote-host-key-fp` 圆角风格与同类代码标签不一致。
- **修复方案**：移除 `PutRemoteHostRequest` 的 `Debug` 派生；补 `.warn` 样式、警告 Toast 与 `aria-current="true"`；清理 3 条无用翻译键；将 `#remote-host-key-fp` 加入 `assets/theme.css` 对应圆角规则。

---

## 修复闭环与验证

- 全部 **19 项（P0 × 3、P1 × 8、P2 × 5、P3 × 3）** 已完成修复并补充回归单测/契约测试；
- 校验通过：`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`（0 错误），受影响测试全绿（`config::remote` 6、`remote::` 42、`remote_connect` 23、`event::remote` 12、`event::config_reload` 18、`event::inventory` 7、`settings::service` 107、`ui::main_content::panes` 12、`web_assets` 16、`web_i18n` 3）；
- 所有修改后的生产代码文件均严格 ≤ 1000 行且无 `unwrap()`/`expect()`。
