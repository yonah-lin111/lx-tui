# Design: Daemon 缺陷修复、lx `/move` 路径树样式与左侧失效工作区删除简化

## 1. 背景与已确认边界（Grill-Me 决策记录）

本次任务包含 3 个独立但高价值的稳定性与交互改进项，所有边界已通过 `grill-me` 逐轮确认：

| 决策项 | 已确认边界 | 排除范围 |
| :--- | :--- | :--- |
| **1. Daemon 缺陷修复范围** | 一次性修复 `src/daemon/` 排查出的全部 8 项缺陷（Engine 优雅清理与线程等待、OS 信号处理、Client 全量 RPC `invalidate_service`、SSE `version_drift` 动态比对、Windows `home_dir()`、`ensure_daemon` 版本漂移竞态、`server.rs` 退出窗口竞态、`allocate_virtual_pane` 防覆盖根窗格）。 | 不更改 HTTP/SSE 协议版本号，不改变 `service.json` 磁盘格式。 |
| **2. 左侧 WS 失效路径删除交互** | 仅针对 History 列表右键菜单：单条失效项 `Delete` 与批量 `Delete missing` 改为**菜单行内二次确认（点两次即删除，跳过 `ConfirmClose` 弹窗与 `"confirm delete"` 口令输入）**；删除后弹出全局 Toast（`anchor: None`）。路径仍存在的正常历史工作区维持原 `ConfirmClose` 弹窗 + `"confirm delete"` 保护。 | 不在 Active 列表增加磁盘存在性检测；不在 History 搜索框抢占 `Delete` / `Backspace` 快捷键。 |
| **3. lx `/move` 面板 `└─` 路径显示** | 第 2 行改为复用 `@` 面板的 `└─ <缩写路径>`（`WORKSPACE_TREE_LAST` + 中间省略 + `style::muted()`），第 1 行**保持 `icon: None`**，让 `└─ ` 左缘直接与工作区名称对齐，并补齐 `detail_width` 边距预留。 | 不为 `/move` 新增图标，不改变 `[git: <branch>]` 标签、排序/过滤或鼠标命中逻辑。 |

---

## 2. 模块一：Daemon 执行流程检查与 8 项缺陷修复

### 2.1 执行主干回顾

```text
CLI / TUI 启动
  └─ ensure_daemon(http, db_path)                        [src/daemon/discovery.rs:340]
       ├─ 命中 service.json + GET /health
       │    ├─ 指纹 & 协议匹配 ─────────────────────────► 复用返回
       │    ├─ 空闲旧版本 ──► POST /api/daemon/shutdown ─► wait_for_exit ─► spawn_and_wait_ready
       │    └─ 忙碌兼容旧版本 ──► POST /api/daemon/drain ─► 返回 version_drift=true
       └─ 未运行 ──► spawn_and_wait_ready() ──► `lx-tui daemon run --db <path>`
                        └─ run_daemon_server()           [src/daemon/server.rs:184]
                             └─ start_server()           [src/daemon/server.rs:68]
                                  ├─ try_lock_at_path(daemon.lock)
                                  ├─ TcpListener::bind(127.0.0.1:0)
                                  ├─ spawn_headless_engine() [src/daemon/coordinator/engine.rs:62]
                                  ├─ write_service_info_atomic(service.json)
                                  └─ tokio::select! (accept / shutdown_rx / 5s supervisor_tick)
```

---

### 2.2 缺陷逐项根因与修复设计

#### Bug 1：`EngineCommand::Shutdown` 跳过子进程/MCP/持久化清理，且 `server.rs` 丢弃 engine 线程 `JoinHandle`

- **现网问题**：
  - `src/daemon/coordinator/engine.rs:62-81` 中 `spawn_headless_engine` 仅返回 `mpsc::UnboundedSender<EngineCommand>`，丢弃了 `std::thread::JoinHandle<()>`。
  - `src/daemon/coordinator/engine.rs:124` 收到 `Some(EngineCommand::Shutdown) | None` 后直接 `break`，未释放 `streams.runtimes`（后台 `ProcessManager` shell 进程组）、`streams.hybrid`（外部 ACP 子进程）、`streams.hooks`、`crate::mcp::global_manager()` 以及 `persistence`。
  - 对比 TUI 正常退出路径 `src/event/cleanup.rs:327-389`，所有这些资源都必须有序关停并刷盘，否则 daemon 退出会遗留孤儿 shell / ACP / MCP 子进程及未落库状态。

- **修复设计**：
  1. 在 `src/daemon/coordinator/engine.rs` 新增 `EngineHandle` 结构体（替代裸 `Sender`）：
     ```rust
     pub struct EngineHandle {
         pub tx: mpsc::UnboundedSender<EngineCommand>,
         pub join: std::thread::JoinHandle<()>,
     }
     ```
     `spawn_headless_engine(...) -> Result<EngineHandle, String>` 返回 `EngineHandle`；`server.rs` 调用 `coordinator.attach_engine(handle.tx.clone())` 并持有 `handle`。
  2. 将 `src/event/cleanup.rs:492` 的 `shutdown_all_runtimes` 提升为 `pub(crate)`（或在 `cleanup.rs` 提供 `pub(crate) async fn shutdown_headless_engine(state: &mut AppState, chat_streams: &mut ChatStreams, persistence: &mut Persistence)`，复用于 daemon engine 退出，避免复制清理代码）：
     ```rust
     pub(crate) async fn shutdown_headless_engine(
         state: &mut AppState,
         chat_streams: &mut ChatStreams,
         persistence: &mut Persistence,
     ) {
         // 1. 取消全部在途 LLM 流并唤醒挂起交互（ask / approval / hybrid wait）
         for key in chat_streams.cancel_keys() {
             chat_streams.cancel_stream(&key);
             let _ = chat::ask::cancel(state, chat_streams, &key);
             let _ = chat::approval::cancel(state, chat_streams, &key);
             chat::hybrid::wait::cancel_waits_for_key(chat_streams, &key);
         }
         // 2. 并行回收外部 ACP 子进程（含 2.5s 超时与整组 SIGKILL 兜底）并回写 DB 终态
         let _ = chat::hybrid::shutdown_all_for_exit(chat_streams, Some(persistence)).await;
         // 3. 并发停杀全部会话后台 Shell ProcessManager（3s 总预算）并落库终态
         let _ = shutdown_all_runtimes(chat_streams, persistence).await;
         // 4. 触发 SessionEnd(exit) Hook 并关闭异步 Hook 池（HOOKS_EXIT_BUDGET）
         let _ = tokio::time::timeout(
             HOOKS_EXIT_BUDGET,
             chat::hooks::shutdown_for_exit(chat_streams),
         )
         .await;
         // 5. 关闭项目级 MCP 子进程（3s 预算）
         let _ = tokio::time::timeout(
             Duration::from_secs(3),
             crate::mcp::global_manager().shutdown(),
         )
         .await;
         // 6. 刷盘并关闭持久化连接
         persistence.shutdown(state);
     }
     ```
  3. 在 `run_engine_loop` 跳出主 `loop` 后立即调用 `crate::event::cleanup::shutdown_headless_engine(&mut state, &mut streams, &mut persistence).await;`。
  4. 在 `server.rs` 退出阶段通过 `tokio::task::spawn_blocking` 等待 `handle.join.join()`，外层套限时超时（如 `Duration::from_secs(8)`），防止异常阻塞导致 daemon 永久卡死。

---

#### Bug 2：`run_daemon_server` 缺少 `SIGTERM` / `SIGINT` 信号处理

- **现网问题**：
  - `src/daemon/server.rs:184-198` 直接 `let _ = running.task.await;`，未监听操作系统终止信号。
  - 进程收到 `SIGTERM` 或 `SIGINT` 时会被内核直接杀掉，跳过 `EngineCommand::Shutdown` 与 `remove_service_info(&daemon_dir)`，留下孤儿进程与脏 `service.json`。

- **修复设计**：
  - 在 `run_daemon_server` 中通过 `tokio::select!` 同时等待 `running.task` 与 OS 终止信号：
    ```rust
    async fn wait_for_termination_signal() {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{SignalKind, signal};
            let mut sigterm = signal(SignalKind::terminate()).ok();
            let mut sigint = signal(SignalKind::interrupt()).ok();
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = async {
                    if let Some(ref mut s) = sigterm {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
                _ = async {
                    if let Some(ref mut s) = sigint {
                        s.recv().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                } => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    }
    ```
  - `run_daemon_server` 主体：
    ```rust
    let RunningServer {
        info,
        shutdown_tx,
        mut task,
        ..
    } = running;
    tracing::info!(
        pid = info.pid,
        port = info.port,
        db = %db_path.display(),
        "lx daemon listening"
    );
    tokio::select! {
        _ = &mut task => {}
        _ = wait_for_termination_signal() => {
            tracing::info!(pid = info.pid, "lx daemon received termination signal; shutting down");
            let _ = shutdown_tx.send(true);
            let _ = task.await;
        }
    }
    Ok(())
    ```
  - 这样信号到来后复用了完全相同的优雅停机路径（先摘除 `service.json` → 清理 engine 子进程 → 释放 `daemon.lock`）。

---

#### Bug 3：`DaemonClient` 其余 11 个 RPC 在网络错误或 `401` 时未调用 `invalidate_service()`

- **现网问题**：
  - `src/daemon/client.rs:85-106` 只有 `active_sessions` 在 `.send().await` 失败或状态码为 `401 UNAUTHORIZED` 时调用 `self.invalidate_service()`。
  - 其余 11 个方法（`session_snapshot`、`start_turn`、`cancel_session`、`submit_steer`、`cancel_steer`、`list_session_processes`、`control_background`、`reply_attention`、`set_favorite`、`rename_session`、`delete_session`）均直接 `.map_err(...)` / `parse_json_response(resp)`，若 daemon 重启换端口或轮换 Bearer token，客户端会一直用过期的 `self.current` 反复失败，直到 SSE 通道触发重连。

- **修复设计**：
  - 在 `DaemonClient` 内抽一个私有发送辅助方法 `send_authed`，所有 12 个 RPC 统一经由该方法发出请求：
    ```rust
    async fn send_authed(
        &self,
        op: &'static str,
        req: reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, String> {
        let resp = match req.timeout(RPC_TIMEOUT).send().await {
            Ok(resp) => resp,
            Err(err) => {
                self.invalidate_service();
                return Err(format!("{op} failed: {err}"));
            }
        };
        if resp.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.invalidate_service();
            return Err(format!("{op} rejected with 401 unauthorized"));
        }
        Ok(resp)
    }
    ```
  - 这样既消除重复样板代码，又保证任意 RPC 遇到连接拒绝/超时/`401` 都立刻失效缓存，下一次调用自动重新发现或拉起新 daemon。

---

#### Bug 4：`sse.rs` 命中 `client.current_service()` 缓存时 `version_drift` 硬编码为 `false`

- **现网问题**：
  - `src/daemon/sse.rs:144-147`：
    ```rust
    let (info, version_drift) = match client.current_service() {
        Some(existing) => (existing, false),
        None => match client.ensure_connected().await { ... }
    };
    ```
  - 若 `client` 在 `spawn_sse_subscriber` 之前已通过 `with_service` 或其他 RPC 缓存了旧版本 daemon 的 `ServiceInfo`，`version_drift` 会被硬编码为 `false`，导致 UI 漏报版本漂移提示。

- **修复设计**：
  - 动态比对 `existing.binary_fingerprint != crate::daemon::discovery::binary_fingerprint()`：
    ```rust
    let (info, version_drift) = match client.current_service() {
        Some(existing) => {
            let drift = existing.binary_fingerprint != super::discovery::binary_fingerprint();
            (existing, drift)
        }
        None => match client.ensure_connected().await {
            Ok(outcome) => (outcome.info, outcome.version_drift),
            Err(err) => { ... }
        },
    };
    ```

---

#### Bug 5：`discovery.rs` 直接读取 `HOME` 环境变量而非 `crate::platform::home_dir()`

- **现网问题**：
  - `src/daemon/discovery.rs:40-49`（`daemon_root_dir`）与 `59-69`（`daemon_dir_for_db`）直接调用 `std::env::var_os("HOME")`。
  - Windows 下通常只设 `USERPROFILE` 而无 `HOME`，导致 daemon 发现和拉起直接报错 `"home directory unavailable"`（而 `src/db/paths.rs:28` 已正确使用 `crate::platform::home_dir()`）。

- **修复设计**：
  - 统一改用 `crate::platform::home_dir()`：
    ```rust
    fn resolve_home_dir() -> io::Result<PathBuf> {
        crate::platform::home_dir()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "home directory unavailable"))
    }
    ```
  - `daemon_root_dir` 与 `daemon_dir_for_db` 均调用 `resolve_home_dir()?`。

---

#### Bug 6：`ensure_daemon` 版本漂移关停竞态（`409 Conflict` 未回退到 `drain`）

- **现网问题**：
  - `src/daemon/discovery.rs:363-385`：
    ```rust
    if !is_busy {
        if request_shutdown(http, &info, true).await.unwrap_or(false) {
            wait_for_exit(info.pid, SHUTDOWN_WAIT_TIMEOUT).await;
        }
    } else if health.protocol_version == DAEMON_PROTOCOL_VERSION { ... }
    ...
    spawn_and_wait_ready(http, db_path, &dir).await
    ```
  - 若 `health_check` 返回 `!is_busy`，但在紧接着的 `request_shutdown(http, &info, true)` 之前恰好有新轮次启动，服务端返回 `409 Conflict` → `request_shutdown` 返回 `Ok(false)`。
  - 当前代码直接穿透到第 385 行 `spawn_and_wait_ready`，拉起一个必然拿不到 `daemon.lock` 而退出的多余进程，且轮询到旧忙碌 daemon 的 `service.json` 后误报 `spawned: true` 且未发 `drain`。

- **修复设计**：
  - 显式处理 `request_shutdown(http, &info, true)` 返回 `Ok(false)`（或 `Err` 后进程仍存活健康）的分支：
    ```rust
    if !is_busy {
        let stopped = request_shutdown(http, &info, true).await.unwrap_or(false);
        if stopped {
            wait_for_exit(info.pid, SHUTDOWN_WAIT_TIMEOUT).await;
        } else if let Ok(latest_health) = health_check(http, &info).await
            && latest_health.ok
        {
            if latest_health.protocol_version == DAEMON_PROTOCOL_VERSION {
                let _ = request_drain(http, &info).await;
                return Ok(EnsureOutcome {
                    info,
                    health: latest_health,
                    version_drift: true,
                    spawned: false,
                });
            }
            return Err(format!(
                "incompatible daemon protocol v{} is busy with {} active turn(s); wait for completion or run 'lx daemon restart'",
                latest_health.protocol_version, latest_health.active_turns
            ));
        }
    }
    ```
  - 若 `request_shutdown` 返回 `false` 且旧进程仍在健康服务，则按兼容协议走 `request_drain` 并返回 `version_drift: true, spawned: false`；若旧进程已不可达（刚自行退出），则正常进入 `spawn_and_wait_ready`。

---

#### Bug 7：退出窗口竞态（停收连接后 `service.json` 与 `daemon.lock` 残留过久）

- **现网问题**：
  - `src/daemon/server.rs:169-173`：
    ```rust
    if let Some(tx) = engine_tx {
        let _ = tx.send(engine::EngineCommand::Shutdown);
    }
    remove_service_info(&daemon_dir);
    ```
  - 跳出 `select!` 后 `listener` 停止 `accept`，但 `service.json` 直到最后才删除，且一旦我们补上 Bug 1 的 engine 清理等待（最长数秒），`service.json` 和 `daemon.lock` 会在整个清理窗口内持续存在。
  - 期间若新客户端发起 `ensure_daemon`，会读到已停服的 `service.json` → `health_check` 失败 → 拉起新 daemon → 新 daemon 执行非阻塞 `try_lock_at_path` 立刻失败返回 `Ok(None)` 退出 → 客户端在 `spawn_and_wait_ready` 中白白等满 3s 超时。

- **修复设计**：
  1. **服务端退出顺序前置摘除**：跳出 `select!` 循环后，**立刻**执行：
     - `drop(listener);`（立即关闭监听端口，拒绝新连接）；
     - `remove_service_info(&daemon_dir);`（立即摘除 `service.json`，避免新客户端探测旧端口）；
     - 随后再发送 `EngineCommand::Shutdown` 并限时 join engine 线程，最后 drop `_lock` 释放 `daemon.lock`。
  2. **`start_server` 短暂重试拿锁（处理极窄退出窗口）**：
     - 在 `start_server` 获取 `daemon.lock` 时，若首次 `try_lock_at_path` 返回 `Ok(None)` **且当前目录没有可探测的存活 `service.json`**（说明前任 daemon 正在退出收尾而非正常提供服务），则在最多 `2s` 内按 `50ms` 间隔短重试获取 `daemon.lock`；若期间发现新的存活 `service.json`（说明另一并发启动者已胜出）则立即返回 `Ok(None)` 静默退出。
     - 这样彻底闭合了“前任 daemon 正在收尾清理子进程，新 daemon 同时拉起”的竞态窗口。

---

#### Bug 8：`allocate_virtual_pane` 在 `split_pane` 失败时 `.unwrap_or(root)` 覆盖根窗格

- **现网问题**：
  - `src/daemon/coordinator/engine.rs:476-483`：
    ```rust
    let pane = tab
        .split_pane(root, ratatui::layout::Direction::Vertical)
        .unwrap_or(root);
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.view = crate::app::state::PaneView::Lx;
        target.lx.set_project_root(Some(req.env.workspace.clone()));
    }
    ```
  - 若 `split_pane` 失败（例如树异常或找不到 `root`），回退到 `root` 会直接覆写 `root` 窗格的 `view`、`project_root` 及正在运行的其他会话状态，造成多会话串扰。

- **修复设计**：
  - 将 `allocate_virtual_pane` 返回类型改为 `Result<PaneId, CoordinatorError>`：
    - 当 `tab.split_pane(root, ...)` 返回 `Some(pane)` 时使用新 `pane`；
    - 返回 `None` 时不覆写 `root`，改为在该 workspace 新增一个独立 `Tab::single_terminal()`（或直接返回 `Err(CoordinatorError::Internal("failed to allocate virtual pane for session".into()))`）。
    - 推荐：若 `split_pane` 返回 `None`，兜底在当前 workspace `push` 一个新 `Tab` 取其唯一窗格（天然隔离且绝不覆写已有会话）；若仍无法获取则 `Err(CoordinatorError::Internal(...))`，在 `handle_start_turn` 中 `?` 向上返回。
  - 同时检查 `src/daemon/coordinator/engine/tests.rs` 中对 `allocate_virtual_pane` 的调用点并同步适配 `Result`。

---

## 3. 模块二：lx `/move` 命令面板添加 `└─` 路径显示

### 3.1 现状与 `@` 面板对比

| 维度 | `@` 提及面板（`src/ui/mention.rs`） | `/move` 面板现状（`src/ui/main_content/lx/slash_move.rs`） | `/move` 目标改造 |
| :--- | :--- | :--- | :--- |
| `CommandItem` | `Stacked { icon: Some(...), detail, tag: "" }` | `Stacked { icon: None, detail, tag: "[git: ...]" }` | 保持 `icon: None`、`tag` 不变 |
| `detail` 格式 | `format_tree_path_detail(path, detail_width)` → `"└─ " + ellipsize_middle(path, body_width)` | `ellipsize_middle(&abbr, detail_width)`（无 `└─ `） | 复用 `mention::format_tree_path_detail(&abbr, detail_width)` |
| `detail` 样式 | `style::muted()`（由 `command_panel/items.rs:314` 统一渲染） | `style::muted()` | 保持 `style::muted()` |
| `detail_width` 留白 | `width.saturating_sub(MENTION_DETAIL_MARGIN)`（`7` = `lead(1) + marker(2) + icon(2) + scrollbar/margin(2)`） | `panel_width.saturating_sub(4).max(1)` | `panel_width.saturating_sub(MOVE_DETAIL_MARGIN).max(1)`，其中 `MOVE_DETAIL_MARGIN = 5`（因 `icon: None` 比 `@` 少 2 列图标缩进：`7 - 2 = 5`，精确覆盖 `lead + marker + scrollbar`） |
| 高度与点击命中 | 2 行（`detail` 非空），点击第 1/2 行均命中该项 | 候选恒为 2 行，经 `vis_to_filtered` 映射 | 完全不变（`detail` 仍非空，恒占 2 行） |

### 3.2 关键代码设计

1. **`src/ui/mention.rs:15-20`**：将 `format_tree_path_detail` 提升为 `pub(crate)`，并在文档注释中注明供 `@` 面板与 `/move` 面板共同复用：
   ```rust
   /// 为路径类明细加 `└─ ` 前缀并按中间省略截断（供 `@` 与 `/move` 面板复用）。
   pub(crate) fn format_tree_path_detail(path: &str, detail_width: usize) -> String {
       let prefix = format!("{} ", text::WORKSPACE_TREE_LAST);
       let body_width = detail_width.saturating_sub(prefix.width());
       format!("{prefix}{}", text::ellipsize_middle(path, body_width))
   }
   ```
   - 注意边界：极窄宽度下 `detail_width <= 3` 时 `body_width == 0`，`ellipsize_middle(path, 0)` 返回 `""`，不会 panic 也不会越界。

2. **`src/ui/main_content/lx/slash_move.rs:66, 97-98`**：
   ```rust
   /// 路径明细相对面板宽度的留白：与 `@` 面板 `MENTION_DETAIL_MARGIN (7)` 对齐，
   /// 扣除无图标少占的 2 列后为 5（`lead + marker + scrollbar` 余量）。
   const MOVE_DETAIL_MARGIN: usize = crate::ui::mention::MENTION_DETAIL_MARGIN - 2;
   ```
   在 `MovePanelModel::build` 中：
   ```rust
   let detail_width = usize::from(panel_width)
       .saturating_sub(MOVE_DETAIL_MARGIN)
       .max(1);
   ```
   在 `push_candidate` 中：
   ```rust
   let abbr = abbreviate_home(&c.target_path);
   let detail = crate::ui::mention::format_tree_path_detail(&abbr, detail_width);
   ```

3. **视觉效果**：
   ```text
   ❯ lx-tui (current)                              [git: dev]
     └─ ~/projects/agent/lx-tui
     other-repo                                   [git: main]
     └─ ~/projects/…/other-repo
   ```
   第 2 行由 `command_panel/items.rs:311` 计算 `detail_indent = lead + marker + stacked_detail_indent(None)`，与第 1 行工作区名称左缘严格对齐。

---

## 4. 模块三：左侧 Workspace 历史失效路径删除交互简化

### 4.1 现状交互 vs 目标交互

- **现状（5 步，含输入 14 字符）**：
  1. History 列表右键失效条目（或空白区）
  2. 点击 `Delete` / `Delete missing` → 行内变为 `Confirm delete` / `Confirm delete missing`
  3. 再次点击 → 关闭菜单，打开 `Overlay::ConfirmClose` 模态弹窗
  4. 手动输入 `"confirm delete"`
  5. 点击 `[Confirm]` 或按 `Enter`

- **目标（2 步，与 `CloseWorkspace` / `CloseAgent` 一致）**：
  1. History 列表右键失效条目（或空白区）
  2. 第 1 次点击 `Delete` / `Delete missing` → 菜单行内切换为 `Confirm delete` / `Confirm delete missing`（深红底白字 `style::menu_confirm()`）
  3. 第 2 次点击 → **立即执行删除**，关闭菜单，并弹出全局 Toast（`anchor: None`，符合 `AGENTS.md` 中“左侧栏无独立容器槽，Toast 走全局 `anchor: None`”规范）。
  - **路径仍存在的正常历史工作区**：第 2 次点击 `Confirm delete` 后**保持原行为**，打开 `Overlay::ConfirmClose(WorkspaceHistory(entry_index))` 要求输入 `"confirm delete"`。

### 4.2 关键边界与 TOCTOU 防护

1. **单条失效项的 TOCTOU 复检**：
   - 用户打开右键菜单时条目为 `!entry.exists`，但在第 2 次点击确认的瞬间，该目录可能已在磁盘上被重新创建（或远程 host 已恢复）。
   - 因此在 `activate_menu` 处理 `(Some(MenuCommand::DeleteWorkspaceHistory), OverlayTarget::WorkspaceHistory(entry_index))` 时：
     - 先实时复检该条目当前是否仍失效：
       - 远程条目：`entry.host_id().is_none_or(|id| state.remote_config.host(id).is_none())`
       - 本地条目：`!entry.path.is_dir()`
     - **仅当 `!entry.exists` 且实时复检仍不存在**时，跳过 `ConfirmClose` 弹窗，直接调用 `delete_workspace_history_entry(state, entry_index)` 并弹出全局 Toast `"Removed missing workspace"`。
     - 若目录已恢复存在：先刷新 `exists = true`，回退到 `Overlay::ConfirmClose(WorkspaceHistory(entry_index))` 走原口令保护，绝不误删真实存在的目录。

2. **单条失效主仓库的级联保护**：
   - 需注意：`delete_workspace_history_entry(state, entry_index)` 会对主仓库级联删除同仓库的 `linked worktree`。
   - 如果一条**已失效**的主仓库下面挂着**磁盘上仍然存在**的 linked worktree，直接静默级联删掉仍存在的 linked worktree 会破坏保护原则！
   - 检查 `cascade_linked_worktree_indices(entry_index)`：
     - 若存在任一磁盘上仍存在的级联子 worktree，则**不得**跳过 `ConfirmClose` 弹窗（或仅当该失效项无任何仍存在的级联子项时才允许直删）。
     - 这个防护非常简单且关键：
       ```rust
       let has_existing_cascade = state
           .workspace_history
           .cascade_linked_worktree_indices(entry_index)
           .into_iter()
           .any(|idx| {
               state.workspace_history.entries.get(idx).is_some_and(|child| {
                   if child.is_remote() {
                       child.host_id().is_some_and(|id| state.remote_config.host(id).is_some())
                   } else {
                       child.path.is_dir()
                   }
               })
           });
       ```
       只有 `!still_exists && !has_existing_cascade` 时才直删；否则回退 `ConfirmClose` 弹窗。

3. **批量 `Delete missing`（`MenuCommand::DeleteMissingWorkspaces`）**：
   - 在 `activate_menu`（`src/app/update/menu/mod.rs:537-550`）中，第 2 次点击确认后：
     ```rust
     (
         Some(MenuCommand::DeleteMissingWorkspaces),
         OverlayTarget::WorkspaceHistory(_) | OverlayTarget::WorkspaceList,
     ) => {
         state.workspace_history.refresh_existence();
         state
             .workspace_history
             .refresh_remote_availability(&state.remote_config);
         let removed =
             crate::app::update::workspace_history::delete_missing_workspace_history_entries(state);
         if removed > 0 {
             let message = if removed == 1 {
                 "Removed 1 missing workspace".to_string()
             } else {
                 format!("Removed {removed} missing workspaces")
             };
             crate::app::update::show_toast_at(
                 state,
                 None,
                 crate::app::state::Toast::info(message),
             );
         }
     }
     ```
   - `delete_missing_workspace_history_entries` 本身已有严格的只删 `!exists && !is_dir()`（绝不连带删存在父/子 worktree）逻辑，复用即安全。

4. **Toast 构造与文案规范**：
   - 全英文文案（遵守 `AGENTS.md`）：
     - 单条失效项删除：`"Removed missing workspace"`
     - 批量失效项删除：`"Removed 1 missing workspace"` / `"Removed {N} missing workspaces"`
   - 统一经 `show_toast_at(state, None, ...)` 写入全局 `AppState.toast`（`anchor: None`），因左侧栏无独立容器槽。

5. **`OverlayTarget::MissingWorkspaces` 清理判断**：
   - 删除流程改直删后，`OverlayTarget::MissingWorkspaces` 在生产代码中将不再有任何构造点（唯一构造点是 `src/app/update/menu/mod.rs:547`）。
   - 遵循极简与清理死代码原则：若确认无其他生产引用，同步移除 `OverlayTarget::MissingWorkspaces` 及其在 `dialog.rs` / `menu.rs` / `workspace_history.rs` 中的死分支，并更新对应单元测试；若 `target_delete_entries` 仅保留 `WorkspaceHistory(idx)` 分支，代码更简洁清晰。

---

## 5. 风险与验证计划

### 5.1 潜在风险
1. **Daemon 停机耗时**：`shutdown_headless_engine` 串行清理 ACP / Shell / Hooks / MCP 最坏累加可能达数秒；通过在 `server.rs` 中先 `drop(listener)` + `remove_service_info`，并给 `join` 设 8s 封顶，保证对新客户端零阻塞且不挂死。
2. **History 既有测试变更**：`src/app/update/workspace_history/delete/tests.rs`、`src/app/update/tests.rs`、`src/event/tests/workspace_history.rs` 等存在断言“点击 `DeleteMissingWorkspaces` 第二次打开 `ConfirmClose(MissingWorkspaces)`”的旧测试，需按新交互同步更新，并保留对**存在路径**仍弹出 `ConfirmClose` 的回归断言。
3. **`/move` 极窄宽度截断**：需补充单测验证窄宽度（如 10 列、20 列）下 `format_tree_path_detail` 与 `MovePanelModel::build` 不越界、不 panic 且始终带 `└─ ` 前缀。

### 5.2 验证命令（实现完成后执行）
- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- 定向单元测试与集成测试：
  - `cargo test daemon::`
  - `cargo test slash_move`
  - `cargo test workspace_history`
  - `cargo test --test lx_daemon_sync_and_resume_verify`

---

## 6. 补充需求设计（Phase 5：Todo 外键级联 v50 与格式化工作区删除确认弹窗）

### 6.1 补充决策记录（Grill-Me）

| 决策项 | 已确认结论 |
| :--- | :--- |
| **Todo 外键级联** | 推进 `SCHEMA_VERSION` 至 **v50**：重建 `todo` 表新增 `workspace_id TEXT REFERENCES workspace(external_id) ON DELETE CASCADE`，全局 Todo（`workspace_key = ''`）对应 `workspace_id = NULL`，工作区 Todo 写入时通过 `ensure_workspace_id_in_tx` 对齐 `workspace_prompt` 绑定外键；删除工作区后同步 `load_todos(state)`。 |
| **孤儿 Todo 迁移** | v49 → v50 重建 `todo` 表时，老库中 `workspace_key` 非空但在 `workspace` 表中已无匹配行的孤儿 Todo 迁入全局作用域（`workspace_key = ''`, `workspace_id = NULL`）并按 `entry_date` 重排全局 `position`，保障外键完整性且不静默丢失历史待办。 |
| **正常存在工作区删除流** | History 列表右键点击 `Delete` **1 次点击直接打开删除确认弹窗**（去除菜单内重复行内确认与弹窗内 `"confirm delete"` 口令输入），点击 `[ ↵ delete ]` 或按 `Enter` 直接执行删除；已失效路径仍维持菜单行内 2 击直删 + 全局 Toast。 |
| **弹窗格式化布局与数据预览** | 新增 `Database::workspace_delete_preview` 与 `Effect::LoadWorkspaceDeletePreview`，打开弹窗同帧聚合目标工作区（含级联 linked worktree）下的 `Sessions`（主会话 `source = 'native'`）、`Prompts`（条目 + 文件夹）与 `Todos`（外键绑定数，不含全局）。弹窗采用两段式格式化排版：`Workspaces (N)` 树形可滚动列表 + `Data to be deleted` 等宽对齐统计表 + `[ ↵ delete ]` / `[ esc cancel ]` 按钮。 |
| **模态遮罩层** | 实机透明终端验收后，恢复 `src/ui/widgets/modal.rs` 原版 `dim_background`（仅叠加 `Modifier::DIM`，保持原生透明背景与壁纸透出）。 |

