# 多终端共享会话实时进度（本地共享 Daemon）与 `/resume` 全面升级设计文档

> 状态：**已合并至 `dev`（已完成实机 CLI + Daemon 端到端验证与 3 路代码审查修复）**  
> 关联任务清单：`docs/feature/lx-daemon-session-sync-and-resume-redesign/task.md`  
> 日期：2026-12-08  
> 数据库 Schema：`SCHEMA_VERSION` `48` → `49`（新增 `agent_session` 收藏列与复合索引，无整表重建）  
> 参考架构：`/Users/yonah/projects/agent/opencode-v2`（`packages/core/src/bus.ts`、`packages/server/src/event-feed.ts`、`packages/cli-rs/crates/service`、`packages/cli-rs/crates/store`、`packages/cli-rs/crates/tui/src/dialogs/session_list.rs`）

---

## 1. 背景、现状代码核验与目标边界

### 1.1 现状问题与代码实证

经 `codegraph` 与 `codebase-memory-mcp` 检索核实，当前 `lx-tui` 存在以下五类结构性瓶颈：

| 痛点 | 代码实证位置 | 根因说明 |
| --- | --- | --- |
| **多终端无法同步同一会话的实时执行进度** | `src/app/state/lx/chat.rs:310-314`、`src/event/chat/mod.rs:109-177`、`src/db/chat/mod.rs:848-899` | 执行流由 TUI 进程内 `ChatStreams` 独占持有，归属键 `RequestKey { pane, session, generation }` 强绑单窗格；流式 `text`/`reasoning` 仅在 `finish()` 时经 `replace_parts` 写库，跨进程仅有 SQLite WAL + `try_lock_session` 互斥锁，无事件扇出机制。 |
| **`/resume` 无法在对话进行中无损切换** | `src/app/update/chat/session.rs:224-241`、`src/app/update/chat/session.rs:363-368`、`src/event/chat/mod.rs:778-809` | 1）其他窗格占用同一 `session_id` 时 `resume_session` 直接返回 `LX_CHAT_SESSION_BUSY`；2）当前窗格正在流式生成时 `on_session_loaded_full` 遇到 `request.is_busy()` 直接返回 `false` 静默阻断切换（且可能残留 `loading_session = true`）；3）即便强行替换窗格状态，`reap_stale_streams` 也会将解绑后的主轮当作过期流直接取消。 |
| **`/resume` 列表无运行中 Loading 指示** | `src/app/state/lx/slash/history.rs:7-15,90-104`、`src/db/service/chat.rs:619-655` | `HistoryEntry` 仅包含静态字段（`status: "active" \| "closed"`），仅在打开 `/resume` 时拉取一次 SQLite，无跨终端/后台活跃运行状态，面板打开期间也不刷新、无动画。 |
| **`/resume` 条目布局杂乱** | `src/app/state/lx/slash/history.rs:38-45`、`src/ui/main_content/lx/slash.rs:106-140`、`src/ui/widgets/command_panel/items.rs:208-277` | `tag_label()` 输出 `[Native] [5m ago]` 双层方括号；因时间文案长度不一（`just now` / `5m ago` / `2026-11-28`），`[Native]`/`[Hybrid]` 沿每行左右漂移；扁平无分组、无状态/星标固定槽位。 |
| **`/resume` 缺少收藏功能** | `src/db/migration/schema/recent.rs:301-323`、`src/app/update/pane.rs:494-505` | `agent_session` 表无收藏列与索引，面板无快捷收藏与置顶分组能力。 |

### 1.2 目标与非目标

- **本次目标**：
  1. 在单二进制内引入按 `db_path` 隔离的**本地共享后台 Daemon（HTTP + SSE）**，托管全部 `Native` 与 `Hybrid` 会话执行引擎，实现同进程多窗格与跨 OS 终端实时同步同一会话的流式输出、思考块、工具进度、loading 阶段、用量、子 Agent 与待办审批/提问；关闭发起终端后正在进行的对话继续在 Daemon 中完成。
  2. 实现 `/resume` 切换会话**永不停止原对话**，支持随时切回无缝挂载实时进度；后台运行中的会话遇到沙箱审批或 `ask` 提问时，在 `/resume` 状态槽显示 `!`/`?` 并向当前活跃 `lx` 窗格弹出非侵入式窗格内 toast。
  3. 重构 `/resume` 列表为 **`Favorites` / `Recent` 分组 + 单行固定列对齐 + 实时 Braille 运行中 loading 动画**，移除 `[Native] [5m ago]` 方括号漂移。
  4. 新增 `/resume` 收藏功能（SQLite v49 持久化、`^f` 快捷键与鼠标点击星标列原地切换、跨终端实时同步、不刷新 `updated_at_ms`）。
- **明确非目标（不纳入本阶段）**：
  - `AiWeb`（浏览器网页桥接）与 `OpenClaw Automation`（远端 Gateway）暂不迁入本地 Daemon，保持现有客户端模式且不破坏其既有交互与 `/resume` 路径；收藏功能仅开放给本地 `Native`/`Hybrid` 会话。
  - 不做公网/局域网暴露，Daemon 严格只监听 `127.0.0.1:0` loopback 并强制随机 Bearer Token 鉴权。
  - 不引入新的重量级 Web 框架（如 `axum`/`hyper`），直接复用项目已有的 `tokio::net::TcpListener`、`reqwest`、`serde_json`、`ring`，避免膨胀编译依赖。

---

## 2. Grill Me 已确认决策汇总表

| 编号 | 主题 | 决策项 | 确认结论 | 关键约束与不变量 |
| --- | --- | --- | --- | --- |
| **D1** | 底层架构 | 多终端实时同步架构 | **方案 C：单二进制内置本地共享后台 Daemon（HTTP + SSE）** | 对齐 `opencode-v2` / Codex；关闭发起终端不中断进行中轮次；TUI 变为瘦客户端订阅者 + RPC 提交者。 |
| **D2** | 托管范围 | Daemon 接管的会话模式 | **仅接管 `Native` + `Hybrid`** | 覆盖主轮、工具、子 Agent、BTW、Compact、ProcessManager、Pending Ask/Approval、Hooks/MCP；`AiWeb` 与 `OpenClaw` 留客户端。 |
| **D3** | 并发交互 | 多终端同开运行中会话的权限 | **全对等协同控制** | 任意挂载终端均可看流、按 `Esc` 停止、答 `ask`/批审批、发 `steer`/排队；Daemon 按 `request_id`/`session_id` 原子仲裁并广播收起/同步。 |
| **D4** | 生命周期 | 隔离、空闲回收与版本升级 | **按 `db_path` 隔离；空闲 120s 自动退出；版本变更“空闲热替、活跃不强杀”** | 每库独立 `service.json` + `daemon.lock`；`0 连接 ∧ 0 活跃轮次 ∧ 0 存活后台进程` 持续 120s 退出；提供 `lx daemon status/stop/restart`。 |
| **D5** | 后台交互 | 后台会话阻塞在审批/`ask` 时的提醒 | **`/resume` 显示 `!`/`?` + 活跃 `lx` 窗格非侵入式 toast** | 不抢焦点、不打断输入；切回该会话立即呈现审批/提问栏；toast 走 `pane.lx.toast` 且纯英文。 |
| **D6** | 列表重构 | `/resume` 分组、固定列与 Loading | **`Favorites`/`Recent` 分组 + 单行固定列对齐 + Braille `⠋⠙⠹...` 动画** | 无过滤展示分组头（复用 `/model` 风格），搜索时平铺按分排序；去方括号；状态优先级 `!` > `?` > Braille > `●` > 空白。 |
| **D7** | 收藏功能 | 持久化模型、范围与快捷键 | **DB v49 在 `agent_session` 加 `is_favorite` / `favorited_at_ms` + `^f` 原地切换** | 仅本地 `Native`/`Hybrid`；切换不改 `updated_at_ms`；支持 `^f` 与点击星标列切换且不关闭面板；跨终端经 SSE 实时同步。 |

---

## 3. 总体架构、模块拆分与 1000 行红线预算

### 3.1 总体数据流架构

```text
+-----------------------------------+     +-----------------------------------+
|  Terminal 1 (lx-tui / lx / lxc)   |     |  Terminal 2 (lx-tui / lx / lxc)   |
|  - Pane A (Session S1)            |     |  - Pane X (Session S1)            |
|  - Pane B (Session S2)            |     |  - /resume panel (live spinner)   |
|  - AppState (pure state)          |     |  - AppState (pure state)          |
|  - DaemonClient (HTTP + SSE)      |     |  - DaemonClient (HTTP + SSE)      |
+-----------------+-----------------+     +-----------------+-----------------+
                  |  127.0.0.1:<port> (Bearer Token)        |
                  |  REST RPC + GET /api/events (SSE)       |
                  +-------------------+---------------------+
                                      v
+-----------------------------------------------------------------------------+
|  Shared Local Daemon (`lx-tui daemon run --db <path>`) [1 per db_path hash] |
|                                                                             |
|  +-----------------------+     +-----------------------------------------+  |
|  | HTTP + SSE Server     |---->| EventFeed (broadcast fan-out, cap 4096) |  |
|  | (tokio TcpListener)   |     | + 15s `: heartbeat` keepalive           |  |
|  +-----------+-----------+     +--------------------+--------------------+  |
|              |                                      ^                       |
|              v                                      | publish(DaemonEvent)  |
|  +--------------------------------------------------+--------------------+  |
|  | SessionCoordinator (session_id 独占协调，解耦 PaneId)                 |  |
|  | - ActiveRunMap: HashMap<SessionId, ActiveSessionRun>                  |  |
|  |   * LiveTurnBuffer (in-flight parts / tools / loading / usage)        |  |
|  |   * PendingAttentionMap (request_id -> Ask / ApproveSandbox oneshot)  |  |
|  |   * CancelWatch (watch::Sender<bool>)                                 |  |
|  |   * ClientTurnEnv snapshot (防 Codex #64518 env 污染)                 |  |
|  | - ProcessRuntimes (按 session_id 持有 ProcessManager)                 |  |
|  | - EventHooksRuntime / McpManager / Subagents / BtwStreams / Hybrid    |  |
|  +----------------------------------+------------------------------------+  |
|                                     |                                       |
|                                     v                                       |
|  +-----------------------------------------------------------------------+  |
|  | SQLite WAL (`lx.db`, SCHEMA_VERSION = 49, BEGIN IMMEDIATE)            |  |
|  | + Session FileGuard (`try_lock_session`, Daemon 统一持有活跃会话锁)   |  |
|  +-----------------------------------------------------------------------+  |
+-----------------------------------------------------------------------------+
```

### 3.2 新增模块目录结构（严格遵守 `project-directory-structure.md`）

1. **新顶层模块 `src/daemon/`**（由 `src/lib.rs` 导出 `pub mod daemon;`，仅通过 `src/daemon/mod.rs` 对外 `pub use`）：
   - `src/daemon/mod.rs`（~120 行）：对外 API 导出与常量定义（协议版本、空闲超时、心跳间隔）。
   - `src/daemon/protocol.rs`（~420 行）：全部 HTTP 请求/响应 DTO、`DaemonEvent`、`LiveTurnSnapshot`、`SessionActivitySummary`、`AttentionPrompt`、`ClientTurnEnv`（纯数据结构 + `serde`，零 IO，方便 `app` 或 `event` 共享类型）。
   - `src/daemon/discovery.rs`（~320 行）：按 `db_path` 哈希定位 `service.json` 与 `daemon.lock`、进程存活探测、`binary_fingerprint()` 计算、`discover()` / `ensure_daemon()`（双启互斥 + 版本漂移判断）。
   - `src/daemon/bus.rs`（~260 行）：单调 `event_seq: AtomicU64`、`EventFeed`（对齐 `opencode-v2/packages/server/src/event-feed.ts`，per-client `mpsc::Sender` 容量 4096，溢出立即断连触发客户端重连水合）。
   - `src/daemon/live_state.rs`（~420 行）：`LiveTurnBuffer`（在途 assistant 消息的实时 `parts`/`tools`/`loading`/`usage`/`subagents` 内存投影），供新挂载终端拉取 `GET /api/sessions/:id/snapshot` 零丢失还原中途中继流。
   - `src/daemon/coordinator.rs`（~836 行）+ `src/daemon/coordinator/engine.rs`（~635 行）：按 `session_id` 编排 Native/Hybrid 轮次驱动、工具回调、原子仲裁 `ask`/沙箱审批、`steer` 注入、改名/删除/收藏写库与事件广播。
   - `src/daemon/server.rs`（~480 行）+ `src/daemon/server/routes.rs`（~420 行）：基于 `tokio::net::TcpListener`（`127.0.0.1:0`）的轻量 HTTP/1.1 + SSE 服务器、Bearer Token 校验、15s `: heartbeat\n\n` 心跳、活跃连接计数与 120s 空闲退出的监管循环。
   - `src/daemon/client.rs`（~420 行）：TUI 侧 `DaemonClient`（基于 `reqwest`，支持自动 follow 重连、鉴权 header、RPC 封装）。
   - `src/daemon/sse.rs`（~320 行）：TUI 侧后台 SSE 订阅任务（45s 空闲看门狗、1s 退避重连、10ms 批次合并相邻 `PartDelta`、`server.connected` 触发无竞态水合）。
2. **CLI 子命令**：`src/cli/daemon.rs`（~180 行），暴露 `lx daemon run --db <path>`（内部拉起）、`lx daemon status`、`lx daemon stop`、`lx daemon restart`。
3. **DB v49 迁移与收藏查询**：
   - `src/db/migration/v49_session_favorites.rs`（~60 行）
   - `src/db/chat/favorite.rs`（~120 行）
   - `src/db/service/chat_favorite.rs`（~90 行）
4. **App 状态与更新子模块**（保持 `app/` 纯状态零 IO）：
   - `src/app/state/daemon.rs`（~200 行）：`DaemonUiState`（连接状态、版本漂移标志、全局 `sessions: HashMap<String, SessionLiveMeta>`、待提醒队列）。
   - `src/app/update/chat/daemon.rs`（~420 行）：将 `DaemonEvent` 扇出到所有绑定对应 `session_id` 的窗格 + 更新打开中的 `/resume` 列表 + 后台 `AttentionRaised` 触发窗格内 toast。
5. **Event 桥接层**：
   - `src/event/daemon.rs`（~380 行）：在 `run_loop` 中启动/维护 `DaemonClient` 与 SSE 任务，将 `Effect` 中涉及 Native/Hybrid 的会话动作转发给 Daemon RPC，并把 `AppEvent::Daemon(...)` 投递给 `app::update::chat::daemon`。
6. **UI 重构子模块**：
   - `src/ui/main_content/lx/slash_history.rs`（~360 行）：`/resume` 分组视图构建（`Favorites` / `Recent`）、单行固定列布局、Braille 旋转帧、状态优先级、`★` 星标列几何计算与点击命中区。

### 3.3 既有修改文件 1000 行红线预算表（`wc -l` 实测）

| 文件路径 | 当前行数 | 预计净增量 | 变更职责与超限管控策略 |
| --- | ---: | ---: | --- |
| `src/lib.rs` | 27 | +1 | 导出 `pub mod daemon;` |
| `src/main.rs` | 236 | +15 | 分发 `CliAction::Daemon(...)` |
| `src/cli/mod.rs` | 291 | +25 | 注册 `daemon` 子命令到 `CliAction` |
| `src/db/mod.rs` | 911 | +2 | `SCHEMA_VERSION = 49` |
| `src/db/migration.rs` | **987** | **+5** | **红线管控**：仅引入 `mod v49_session_favorites;` 并在 `migrate()` 尾部追加 3 行 `if version < 49 { self.migrate_v49_session_favorites()?; }`（总计 ≤ 992 行） |
| `src/db/chat/mod.rs` | **998** | **-40** | **红线管控**：将 `list_chat_sessions` 与新增 `toggle_session_favorite` 拆出至 `src/db/chat/favorite.rs`（`mod.rs` 降至 ~958 行，`SessionSummary` 加 `is_favorite` / `favorited_at_ms`） |
| `src/db/service/chat.rs` | **962** | **+4** | **红线管控**：收藏服务入口放新文件 `src/db/service/chat_favorite.rs`，仅在 `chat.rs` 补 `HistoryEntry` 映射字段 |
| `src/app/state/lx/chat.rs` | **949** | **+10** | **红线管控**：Daemon 同步状态放 `src/app/state/daemon.rs`；`LxChat` 仅增 `attached_generation: Option<u64>` 与清理 helper |
| `src/app/state/lx/slash/history.rs` | 265 | +95 | `HistoryEntry` 增 `is_favorite`/`favorited_at_ms`/`live_status`；`HistoryPanel` 增分组排序与原地收藏重排方法 |
| `src/app/update/pane.rs` | **997** | **+3** | **红线管控**：在 `SlashPanel::History` 分支中加 3 行 `LxInput::ToggleFavorite => { super::resume_edit::toggle_resume_session_favorite(state, pane_id); return; }`（总计 1000 行内；同时将已有 `OpenClawQueue` 8 行块顺手提成 helper 留足 15 行余量） |
| `src/app/update/chat/mod.rs` | **964** | **+6** | **红线管控**：仅声明 `pub mod daemon;` 与将 `try_send` 路由到 Daemon RPC Effect，逻辑全部在 `chat/daemon.rs` |
| `src/app/update/chat/session.rs` | 638 | +50 | 解锁运行中 `/resume` 切换（去跨窗格 busy 阻断与本窗格 `is_busy()` 阻断）、支持挂载 Daemon `LiveTurnSnapshot` |
| `src/app/update/resume_edit.rs` | 380 | +70 | 实现 `toggle_resume_session_favorite` 与点击星标回调 |
| `src/event/mod.rs` | 858 | +35 | 接入 `event/daemon.rs` 初始化、`AppEvent::Daemon` 分派、扩展 `spinner_at` 涵盖打开的 `/resume` 活跃条目 |
| `src/event/app_event.rs` | 246 | +18 | 增加 `AppEvent::Daemon(DaemonClientEvent)` 变体 |
| `src/event/chat/mod.rs` | **969** | **-15** | **红线管控**：仅收窄 `reap_stale_streams` 排除 Daemon 托管会话，不在此文件新增逻辑 |
| `src/input/mod.rs` | 746 | +8 | `lx_input_key` 中增加 `(true, false, KeyCode::Char('f' \| 'F')) => Some(LxInput::ToggleFavorite)` |
| `src/ui/text.rs` | **996** | **+2** | **红线管控**：全部新增文案常量放 `src/ui/text/chat.rs`（`pub use chat::*;` 已存在，仅修改 `LX_HISTORY_PANEL_FOOTER` 一行），绝不超 1000 行 |
| `src/ui/style/lx.rs` | 579 | +28 | 新增 `session_favorite()`、`session_running_spinner()`、`session_attention()` 等 token |
| `src/ui/main_content/lx/slash.rs` | 893 | -25 | 将 `SlashPanel::History` 渲染与命中委托给新文件 `slash_history.rs` |
| `src/ui/widgets/command_panel/items.rs` | 494 | +90 | 新增 `CommandItem::SessionRow` 变体，支持固定状态槽、星标槽、弹性标题、无括号固定宽模式/时间列 |

---

## 4. Daemon 发现、隔离、鉴权与生命周期（D1, D4）

### 4.1 按 `db_path` 隔离的运行时目录与文件契约

`lx-tui` 存在生产库（`~/.lx-t/db/lx.db`）、开发库（`~/.lx-t-dev/db/lx.db`）、linked worktree 隔离库（`~/.lx-t-dev/db/worktrees/<name>-<hash>/lx.db`）以及嵌套窗格继承库（`LX_TUI_HOST_DB`）。Daemon 实例必须与数据库路径 **1:1 严格绑定**：

```text
~/.lx-t[-dev]/daemon/db-<fnv1a64(canonical_db_path)>/
├── daemon.lock     # OS advisory file lock（复用 crate::platform::lock::FileGuard），Daemon 存活期间独占持有
└── service.json    # 原子写入（写 .tmp + 权限 0600 + rename），对外发布连接信息
```

```rust
// src/daemon/protocol.rs
pub const DAEMON_PROTOCOL_VERSION: u32 = 1;
pub const DAEMON_IDLE_TIMEOUT_SECS: u64 = 120;
pub const SSE_HEARTBEAT_INTERVAL_SECS: u64 = 15;
pub const SSE_CLIENT_IDLE_TIMEOUT_SECS: u64 = 45;
pub const SSE_SUBSCRIBER_CAPACITY: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub pid: u32,
    pub port: u16,
    /// 32 字节 CSPRNG (ring::rand::SystemRandom) 编码为 64 位十六进制，所有请求必带 `Authorization: Bearer <token>`。
    pub token: String,
    pub db_path: String,
    /// 二进制指纹：`<pkg_version>-<exe_len>-<exe_mtime_ns>`（开发期 `cargo run` 重编译必然变化）。
    pub binary_fingerprint: String,
    pub protocol_version: u32,
    pub started_at_ms: i64,
}
```

### 4.2 `discover` / `ensure_daemon` 与版本漂移热替流程

1. **发现与健康检查**：
   - 读 `service.json` → 请求 `GET http://127.0.0.1:<port>/health`（带 Bearer Token，500ms 短超时）。
   - 返回 `HealthResponse { protocol_version, binary_fingerprint, active_turns, active_processes, connected_clients }`：
     - **指纹一致且协议兼容**：直接复用该 Daemon。
     - **指纹不一致（二进制已升级/重编译）**：
       - 若 `active_turns == 0 && active_processes == 0`：发送 `POST /api/daemon/shutdown`（带 `only_if_idle: true`），等待旧进程释放 `daemon.lock`（上限 2s），再按当前二进制拉起新 Daemon。
       - 若 `active_turns > 0 || active_processes > 0` 且 `protocol_version == DAEMON_PROTOCOL_VERSION`：**不强杀旧 Daemon**，兼容连接并在客户端记录 `DaemonUiState.version_drift = true`，弹出非侵入式提示（`"Running on previous daemon version until active tasks finish"`），同时给旧 Daemon 发送 `POST /api/daemon/drain`（标记“待全部活跃任务与后台进程结束后立即退出，不再等 120s”）。
       - 若 `protocol_version != DAEMON_PROTOCOL_VERSION` 且仍有活跃任务：拒绝静默破坏，返回明确错误提示用户执行 `lx daemon restart` 或等待任务结束。
2. **双启防竞态（多终端同时启动）**：
   - 启动前先拉起子进程 `lx-tui daemon run --db <canonical_db_path>`（脱离当前控制终端与标准输入输出：`stdin/stdout/stderr = null`，Unix 使用 `setsid` / `process_group(0)`，Windows 使用 `CREATE_NO_WINDOW | DETACHED_PROCESS`，统一封装在 `src/platform/process.rs`）。
   - 子进程启动后立即尝试非阻塞获取 `daemon.lock`；若获取失败说明另一个并发子进程已胜出，直接以退出码 0 退出。
   - 客户端在 3s 窗口内按 50ms 轮询 `service.json` + `/health` 就绪后建立连接。

### 4.3 空闲 120s 自动退出与环境变量防污染（规避 Codex `#64518`）

- **空闲监管循环**（`src/daemon/server.rs` 每 5s 巡检）：
  ```rust
  let is_idle = active_sse_clients == 0
      && coordinator.active_turn_count() == 0
      && coordinator.alive_process_count() == 0
      && coordinator.active_subagent_count() == 0;
  // 若已收到 drain 标记（版本升级等待退出），一旦 active_turn_count == 0 && alive_process_count == 0 立即优雅退出。
  ```
- **彻底规避 Codex `#64518` 环境变量污染**：
  - 每次客户端提交 `POST /api/sessions/:id/turns`、`POST /api/sessions/:id/user-shell` 或 `POST /api/sessions/:id/compact` 时，显式附带 `ClientTurnEnv`：
    ```rust
    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct ClientTurnEnv {
        pub workspace: PathBuf,
        pub cwd: PathBuf,
        pub sandbox_mode: SandboxMode,
        pub sandbox_allow_all: bool,
        /// 仅透传必要且非终端绑定的工作环境（PATH、VIRTUAL_ENV、CONDA_PREFIX、RUSTUP_TOOLCHAIN、代理变量等），
        /// 显式剔除 TMUX_PANE / TERM_SESSION_ID / WEZTERM_PANE / KITTY_WINDOW_ID / LX_TUI_PANE 等终端私有变量。
        pub env_vars: BTreeMap<String, String>,
    }
    ```
  - Daemon 执行 Shell 工具、Hooks 与按项目根隔离的 Stdio MCP 时，均以该会话当轮的 `ClientTurnEnv` 构造子进程环境，绝不污染其他终端。

---

## 5. Daemon HTTP + SSE 协议、事件总线与无竞态水合（D1, D2, D3）

### 5.1 REST API 端点一览

全部端点强制校验 `Authorization: Bearer <token>` 与 `Content-Type: application/json`（SSE 为 `text/event-stream`）：

| 方法与路径 | 用途 | 原子性/幂等保障 |
| --- | --- | --- |
| `GET /health` | 健康检查、版本指纹、活跃计数 | 只读 |
| `GET /api/events` | 全局 SSE 事件流（首帧必发 `server.connected`，每 15s 发 `: heartbeat\n\n`） | 单调 `event_seq`，队列满 4096 主动断开触发重连 |
| `GET /api/sessions/active` | 返回全部运行中/待审批/待提问的会话状态表 `{ seq, sessions: [...] }` | 快照携带当刻 `event_seq` |
| `GET /api/sessions/:id/snapshot?workspace=...` | 返回某会话完整水合包：DB 历史消息 + notices + revision + 内存中在途 `LiveTurnSnapshot` + pending `AttentionPrompt` | 若会话空闲，`live` 为 `None`；若运行中，返回完整未落库增量 |
| `POST /api/sessions/:id/turns` | 发起新一轮（`:id` 为 `"new"` 时同事务新建会话） | 按 `session_id` 串行互斥；已有活跃轮次返回 `409 Conflict`（引导走 `/steer`） |
| `POST /api/sessions/:id/cancel` | 显式停止指定会话的当前活跃轮次（任意挂载终端按 `Esc` 调用） | 幂等；已空闲返回 `200 { cancelled: false }` |
| `POST /api/sessions/:id/steer` | 向运行中会话注入引导/排队消息 | 仅在活跃轮次存在时接受，广播 `SteerAccepted` |
| `POST /api/sessions/:id/ask/:request_id/reply` | 提交 `ask` 用户回答 | 按 `request_id` 原子 `remove()`；先到者胜出并广播 `AttentionResolved`，后到者返回 `200 { already_resolved: true }` |
| `POST /api/sessions/:id/approval/:request_id/reply` | 提交沙箱权限审批决定（AllowOnce / AllowSession / Deny） | 同上按 `request_id` 原子幂等仲裁 |
| `POST /api/sessions/:id/favorite` | 切换或设置收藏状态（`{ workspace, is_favorite: Option<bool> }`） | 写 SQLite v49（不改 `updated_at_ms`）并广播 `SessionMetadataChanged` |
| `POST /api/sessions/:id/rename` | 重命名会话（不改 `updated_at_ms`） | 写 SQLite 并广播 `SessionMetadataChanged` |
| `DELETE /api/sessions/:id?workspace=...` | 删除会话 | 若目标会话正在运行返回 `409 Session busy`；成功后广播 `SessionDeleted` |
| `POST /api/sessions/:id/compact` | 手动触发上下文压缩 | 广播 `CompactStarted` / `CompactFinished` |
| `POST /api/daemon/drain` / `POST /api/daemon/shutdown` | 版本热替降载 / 优雅关闭（支持 `only_if_idle: true`） | `only_if_idle` 下若有活跃任务返回 `409 Busy` |

### 5.2 核心事件协议（`DaemonEvent`）与内存中继快照（`LiveTurnSnapshot`）

```rust
// src/daemon/protocol.rs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventEnvelope {
    /// Daemon 进程内严格单调递增序号，用于水合去重（丢弃 seq <= snapshot_seq 的旧帧）。
    pub seq: u64,
    pub timestamp_ms: i64,
    pub event: DaemonEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionRunStatus {
    Running,
    NeedsApproval,
    NeedsInput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionActivitySummary {
    pub session_id: String,
    pub workspace: String,
    pub title: String,
    pub status: SessionRunStatus,
    pub generation: u64,
    pub started_at_ms: i64,
    /// 当前活跃轮次的阶段标签（供挂载终端即时显示 loading 文案）。
    pub phase_label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DaemonEvent {
    ServerConnected {
        daemon_pid: u32,
        binary_fingerprint: String,
        current_seq: u64,
    },
    SessionExecutionStarted {
        session_id: String,
        workspace: String,
        title: String,
        generation: u64,
        user_message: ChatMessageSnapshot,
        assistant_message_id: String,
        assistant_sequence: i64,
        model: ModelSelection,
        started_at_ms: i64,
    },
    PartDelta {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        position: i64,
        kind: PartKind,
        delta: String,
        completed_at_ms: Option<i64>,
    },
    ToolUpdated {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        tool: ToolCallViewSnapshot,
    },
    LoadingPhaseUpdated {
        session_id: String,
        generation: u64,
        phase_label: String,
        output_tokens: u64,
    },
    AttentionRaised {
        session_id: String,
        workspace: String,
        title: String,
        request_id: String,
        prompt: AttentionPrompt,
    },
    AttentionResolved {
        session_id: String,
        request_id: String,
    },
    SteerAccepted {
        session_id: String,
        generation: u64,
        text: String,
    },
    SessionExecutionSettled {
        session_id: String,
        generation: u64,
        assistant_message_id: String,
        outcome: TurnOutcomeSnapshot,
        usage: Usage,
        cost_usd: Option<f64>,
        revision: i64,
    },
    SessionMetadataChanged {
        session_id: String,
        workspace: String,
        title: Option<String>,
        is_favorite: Option<bool>,
        favorited_at_ms: Option<Option<i64>>,
        updated_at_ms: Option<i64>,
    },
    SessionDeleted {
        session_id: String,
        workspace: String,
    },
    SubagentUpdated {
        parent_session_id: String,
        child_session_id: String,
    },
}
```

### 5.3 无竞态水合协议（对齐 `opencode-v2` `complete_active`）

当终端 B 在终端 A 的流式输出中途启动、或断线重连、或经 `/resume` 切入运行中会话 S 时，采用**「先建 SSE 缓冲 → 再拉带 `snapshot_seq` 的快照 → 最后按 `seq > snapshot_seq` 重放增量」**三步法：

```rust
// src/daemon/sse.rs — 客户端水合核心逻辑
// 1. 收到 ServerConnected：重置本地 buffer，派发异步拉取 GET /api/sessions/active
//    同时为当前进程内所有已绑定 Native/Hybrid session 的窗格拉取 GET /api/sessions/:id/snapshot。
// 2. HTTP 快照在途期间到达的 SSE 帧，暂存在 `in_flight_overlays: Vec<EventEnvelope>`。
// 3. HTTP 快照返回 `(snapshot_seq, payload)`：
//    - 先用 `payload` 原子覆盖对应会话视图（含 LiveTurnBuffer 正在流出的半截 text/reasoning/tools/pending attention）；
//    - 再依次应用 `in_flight_overlays` 中所有 `env.seq > snapshot_seq` 的事件并清空缓冲；
//    - 此后所有后续 SSE 帧直接实时投递，10ms 批次合并同 `(session_id, position, kind)` 的连续 `PartDelta` 以降低 UI 重绘频率。
```

### 5.4 Daemon 侧 `LiveTurnBuffer` 与对等仲裁实现要点

```rust
// src/daemon/live_state.rs
pub struct LiveTurnBuffer {
    pub session_id: String,
    pub workspace: PathBuf,
    pub generation: u64,
    pub assistant_message_id: String,
    pub assistant_sequence: i64,
    pub started_at_ms: i64,
    pub phase_label: String,
    pub parts: Vec<LivePart>,
    pub tools: Vec<ToolCallViewSnapshot>,
    pub usage: Usage,
    /// 当前阻塞等待人工介入的请求（同一时间最多 1 个主轮 ask/approval，子 Agent 审批可按 request_id 并存）。
    pub pending_attentions: BTreeMap<String, AttentionPrompt>,
}

// src/daemon/coordinator/attention.rs — 全对等原子仲裁
pub enum ResolveResult {
    Applied,
    AlreadyResolved,
    SessionNotRunning,
}

impl SessionCoordinator {
    pub fn resolve_attention(
        &mut self,
        session_id: &str,
        request_id: &str,
        reply: AttentionReply,
    ) -> ResolveResult {
        let Some(run) = self.active.get_mut(session_id) else {
            return ResolveResult::SessionNotRunning;
        };
        // 从 pending_senders 原子 remove：保证多终端同时点击审批/提交回答时仅第一个生效
        let Some(tx) = run.attention_senders.remove(request_id) else {
            return ResolveResult::AlreadyResolved;
        };
        run.live.pending_attentions.remove(request_id);
        let _ = tx.send(reply);
        self.bus.publish(DaemonEvent::AttentionResolved {
            session_id: session_id.to_string(),
            request_id: request_id.to_string(),
        });
        ResolveResult::Applied
    }
}
```

---

## 6. `/resume` 不停止对话与后台阻塞提醒（D2, D3, D5）

### 6.1 彻底解耦窗格视图（`PaneId`）与执行轮次（`session_id`）

| 维度 | 改造前 | 改造后 |
| --- | --- | --- |
| 执行所有权 | `ChatStreams` 在 TUI 进程按 `RequestKey { pane, session, generation }` 持有 | `Daemon::SessionCoordinator` 按 `session_id` 持有，与客户端 `PaneId` 完全无关 |
| 窗格切换（`/resume`） | `resume_session` 拒绝他窗格 busy 会话；`on_session_loaded_full` 遇到本窗格 `is_busy()` 直接 `return false` | 窗格仅卸载旧会话视图并加载目标会话快照（`GET /api/sessions/:id/snapshot`）；若目标会话运行中，立即挂载为 `Streaming` 接收实时流；原会话在 Daemon 继续执行不受任何影响 |
| 窗格关闭 / 退出 TUI | `reap_stale_streams` 立即取消旧流并杀进程 | 客户端断开 SSE，Daemon 内原会话与 `ProcessManager` 继续运行直到自然完成 |
| 停止对话 | 混用“切走/关闭触发被动取消”与“用户主动按 `Esc`” | **只有显式停止动作**（`Esc` 停止、`/stop`）才向 Daemon 发送 `POST /api/sessions/:id/cancel` |

### 6.2 关键代码改动对比

```rust
// src/app/update/chat/session.rs — 改造后的 resume_session（Native / Hybrid 分支）
// 1. 删除原先 L224-241 的跨窗格 `occupied` 拒绝逻辑（允许任意多窗格同时打开并协同操控同一运行中会话）。
// 2. 删除原先 L363-368 的 `if target.lx.chat.request.is_busy() { return false; }` 阻断。
// 3. 切换前仅清理本窗格的未发送临时 UI 态（slash / 悬停 / 选区 / 未提交 steer 草稿提示），绝不发 CancelChatStream：
pub fn detach_pane_view_for_switch(state: &mut AppState, pane: PaneId, next_session_id: &str) {
    let session_changed = state
        .pane_anywhere(pane)
        .is_some_and(|p| p.lx.chat.session_id.as_deref() != Some(next_session_id));
    if session_changed {
        super::steer::discard_for_session_change(state, pane);
    }
    if let Some(target) = state.pane_mut_anywhere(pane) {
        target.lx.slash = None;
        target.lx.web_report = None;
        target.lx.chat.loading_session = true;
        // 清理旧会话在本窗格的本地挂载态（不发取消请求给 Daemon）
        target.lx.chat.pending_ask = None;
        target.lx.chat.pending_approval = None;
        target.lx.chat.request = RequestState::Idle;
    }
}
```

### 6.3 后台会话需要审批/`ask` 时的提醒链路（D5）

当客户端收到 `DaemonEvent::AttentionRaised { session_id, title, request_id, prompt, .. }`：
1. 更新 `state.daemon.sessions.get_mut(&session_id)` 的状态为 `NeedsApproval`（沙箱审批）或 `NeedsInput`（`ask` 提问），同时刷新所有处于打开态的 `SlashPanel::History` 条目运行态（无需关闭重开 `/resume`）。
2. 遍历 `state.all_lx_pane_ids()`：
   - **已挂载该 `session_id` 的所有窗格**：直接填充 `pane.lx.chat.pending_approval` 或 `pane.lx.chat.pending_ask`，渲染对应的内联审批/提问交互栏。
   - **没有任何聚焦中的窗格挂载该 `session_id`（即该会话正在后台运行）**：
     - 定位当前活跃的 `lx` 窗格（优先当前焦点窗格若为 `lx`，否则当前工作区活跃 tab 的首个 `lx` 窗格），调用 `show_lx_toast(state, active_lx_pane, ToastLevel::Warning, msg)`（若当前焦点是终端窗格且无可见 `lx` 窗格则按规范退回 `show_toast_at`），文案统一纯英文：
       - 审批：`Session "<truncated_title>" needs approval`
       - 提问：`Session "<truncated_title>" needs input`
     - 同一个 `request_id` 在客户端去重（`state.daemon.notified_requests: HashSet<String>`），避免重连水合时重复弹 toast。
3. 当收到 `DaemonEvent::AttentionResolved { session_id, request_id }`：
   - 所有挂载该会话的窗格立即清除对应 `pending_approval` / `pending_ask`；
   - `state.daemon.sessions` 将该会话状态从 `NeedsApproval`/`NeedsInput` 恢复为 `Running`（若无其他挂起请求），`/resume` 列表同步由 `!`/`?` 切回旋转 Braille 动画。

---

## 7. 数据库 v49 迁移与收藏功能设计（D7）

### 7.1 Schema v49 迁移（只增列与索引，无整表重建，幂等安全）

- `src/db/mod.rs`：`pub const SCHEMA_VERSION: i64 = 49;`
- 新文件 `src/db/migration/v49_session_favorites.rs`：

```rust
//! v49 迁移：为 `agent_session` 新增收藏状态列（`is_favorite`、`favorited_at_ms`）与置顶排序索引。

use super::{Database, Result, column_exists, ensure_no_foreign_key_violation};

impl Database {
    /// v49：增量添加会话收藏二元列并建立 `(workspace_id, archived, is_favorite DESC, updated_at_ms DESC, id DESC)` 索引。
    pub(super) fn migrate_v49_session_favorites(&mut self) -> Result<()> {
        let transaction = self.write_transaction()?;
        if !column_exists(&transaction, "agent_session", "is_favorite")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session
                 ADD COLUMN is_favorite INTEGER NOT NULL DEFAULT 0
                 CHECK (is_favorite IN (0, 1));",
            )?;
        }
        if !column_exists(&transaction, "agent_session", "favorited_at_ms")? {
            transaction.execute_batch(
                "ALTER TABLE agent_session
                 ADD COLUMN favorited_at_ms INTEGER;",
            )?;
        }
        transaction.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_agent_session_workspace_fav_recent
             ON agent_session(workspace_id, archived, is_favorite DESC, updated_at_ms DESC, id DESC);",
        )?;
        ensure_no_foreign_key_violation(&transaction)?;
        transaction.pragma_update(None, "user_version", 49)?;
        transaction.commit()?;
        Ok(())
    }
}
```

### 7.2 收藏持久化与列表查询（`src/db/chat/favorite.rs`）

- **切换收藏绝不刷新 `updated_at_ms`**（遵循项目规范与改名同口径）：
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionFavoriteState {
    pub is_favorite: bool,
    pub favorited_at_ms: Option<i64>,
}

impl Database {
    /// 切换（`target == None`）或显式设置会话收藏状态；不刷新 `updated_at_ms`。
    pub fn set_session_favorite(
        &self,
        workspace: &Path,
        session_id: &str,
        target: Option<bool>,
    ) -> Result<Option<SessionFavoriteState>> {
        let Some(ws_ext) = self.workspace_external_id(workspace)? else {
            return Ok(None);
        };
        let tx = self.write_transaction()?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT is_favorite FROM agent_session
                 WHERE external_id = ?1 AND workspace_id = ?2 AND source = 'native'",
                params![session_id, ws_ext],
                |row| row.get(0),
            )
            .optional()?;
        let Some(cur) = current else {
            return Ok(None);
        };
        let next = target.unwrap_or(cur == 0);
        let fav_at = next.then(now_ms);
        tx.execute(
            "UPDATE agent_session
             SET is_favorite = ?1, favorited_at_ms = ?2
             WHERE external_id = ?3 AND workspace_id = ?4",
            params![i64::from(next), fav_at, session_id, ws_ext],
        )?;
        tx.commit()?;
        Ok(Some(SessionFavoriteState {
            is_favorite: next,
            favorited_at_ms: fav_at,
        }))
    }
}
```
- **`list_chat_sessions` 排序更新**：
  `ORDER BY is_favorite DESC, updated_at_ms DESC, id DESC`
  确保收藏会话总优先进入首页（`SESSION_PAGE_SIZE = 50`）而不会被 50 条之后的普通历史淹没，且 `Favorites` 与 `Recent` 组内均按 `updated_at_ms DESC` 自然有序。

### 7.3 收藏交互与多终端同步

- **快捷键**：`src/input/mod.rs` 在 `lx_input_key` 增加 `(true, false, KeyCode::Char('f' | 'F')) => Some(LxInput::ToggleFavorite)`（已核验全局与 `lx` 均无冲突，规避 `Ctrl+S` 在终端 XON/XOFF 下被吞的问题）。
- **原地切换不关面板**：在 `SlashPanel::History` 打开时按 `^f`（或鼠标左键点击条目行内星标槽 `★` 列）：
  1. 仅对本地 `Native`/`Hybrid` 条目生效（若在 `AiWeb`/`OpenClaw` 列表误按 `^f`，静默忽略或给轻量提示，不报错）。
  2. 乐观更新本窗格 `HistoryPanel` 中对应条目的 `is_favorite`，重新分组排序并**保持高亮停留在同一 `session_id` 上**（方便用户误按时再按一次 `^f` 撤销），面板保持打开、过滤词不清空。
  3. 发送 `Effect::ToggleChatSessionFavorite { pane, session_id, target: !cur }` → 经 Daemon `POST /api/sessions/:id/favorite` 写库 → Daemon 广播 `SessionMetadataChanged` → 所有已打开 `/resume` 的终端与窗格实时同步星标与分组位置。

---

## 8. `/resume` 列表布局重构与实时 Loading 动画（D6）

### 8.1 前后视觉对照与窄屏降级

**改造前（杂乱、无状态、无收藏、双括号漂移）**：
```text
── Resume ──────────────────────────────────────────────────────────────
❯ Fix auth token refresh                             [Hybrid] [2m ago]
  Refactor database migration                        [Native] [1d ago]
  Run deployment checks                            [Native] [just now]
  Old session title                              [Native] [2026-11-28]

↑↓ select · ↵ open · ^c copy · ⇧↵ edit · esc close
```

**改造后（宽屏完整版：分组头 + 左侧单状态槽 + 右侧仅显示收藏星标与相对时间，移除 `Native` / `Hybrid` 标签）**：
```text
── Resume ──────────────────────────────────────────────────────────────
  Favorites
❯ ⠋ Fix auth token refresh                                    ★   2m ago
    Refactor database migration                               ★   1d ago
  Recent
    ! Run deployment checks                                     just now
    ? Plan schema migration                                       4m ago
    ● Current active session                                     15m ago
      Old session title                                       2026-11-28

↑↓ select · ↵ open · ^f fav · ^c copy · ⇧↵ edit · esc close
```

**窄屏降级规则（保证标题永不被挤成空串）**：
- 记行宽 `W = inner.width`，固定左侧列宽 `LEFT = 焦点(2) + 状态槽(2) = 4`。
- 固定右侧列宽：星标列（`1` 列，仅本地支持收藏会话显示）、时间列 `TIME_W = 10`（右对齐，最宽 `2026-11-28` = 10 字符），列间间隔 `GAP = 2`，最小标题宽 `MIN_TITLE_W = 8`：
  1. 若 `W >= LEFT + MIN_TITLE_W + GAP + 1 + GAP + TIME_W`（即 `W >= 27`）：**完整展示**（标题 + 右侧对齐 `★` + `TIME`）。
  2. 否则若 `W >= LEFT + MIN_TITLE_W + GAP + 1`（即 `W >= 15`）：**隐藏时间列**，保留标题 + 右侧 `★`。
  3. 否则：**隐藏星标列与时间列**，全部剩余宽度给标题（与原版窄窗格保标题原则一致）。

### 8.2 固定列字形、样式 Token 与单宽安全校验

> 遵循 `docs/standards/tui-design-requirements.md`：所有字符必须为单宽、非 PUA 字符；样式与文案必须收口至 `ui/style/lx.rs` 与 `ui/text/chat.rs`。

| 槽位 | 字形常量（`src/ui/text/chat.rs`） | `unicode-width` 宽度 | 样式 Token（`src/ui/style/lx.rs`） | 显示条件与优先级 |
| --- | --- | :---: | --- | --- |
| 焦点列（2 列） | `CURRENT_ITEM_MARKER` (`"❯"`) + `" "` | 1 + 1 | 高亮行 `style::text()`；非高亮留 2 空格 | 仅键盘/悬停焦点行显示 `❯ ` |
| 状态槽（2 列） | `SESSION_ATTENTION_APPROVAL` (`"!"`) | 1 + 1 | `style::session_attention()`（Yellow + BOLD） | 优先级 1：待沙箱审批 |
| 状态槽（2 列） | `SESSION_ATTENTION_INPUT` (`"?"`) | 1 + 1 | `style::session_attention()`（Yellow + BOLD） | 优先级 2：待回答 `ask` |
| 状态槽（2 列） | `SESSION_RUNNING_FRAMES`: `["⠋","⠙","⠹","⠸","⠼","⠴","⠦","⠧","⠇","⠏"]` | 1 + 1 | `style::session_running_spinner()`（`Indexed(208)` 橙黄，与工具运行态同色系） | 优先级 3：Daemon 报告 `Running`（按 `loading_frame % 10` 每 100ms 旋转） |
| 状态槽（2 列） | `AGENT_STATUS_DOT` (`"●"`) | 1 + 1 | `style::accent()`（Cyan + BOLD） | 优先级 4：当前窗格已绑定且空闲 |
| 状态槽（2 列） | `"  "` | 2 | — | 默认空闲且非当前会话 |
| 标题列 | `entry.title` | 弹性 | 当前已绑定 `style::accent()`；其余 `style::text()` | 超宽用 `text::truncate_to_width` 截断 |
| 右侧星标列（1 列） | `SESSION_FAVORITE_STAR` (`"★"`)（注：`unicode-width 0.2` 下 `width() == 1`；单元测试加 `assert_eq!("★".width(), 1)` 硬守卫） | 1 | `style::session_favorite()`（Yellow / Gold，兼容明暗终端） | 已收藏显示 `★`，未收藏留 1 空格（纵向严格对齐，与 `session_row_star_hit_range` 同源命中） |
| 右侧时间列（10 列） | `just now` / `5m ago` / `2026-11-28`（右对齐补至 10 宽） | 10 | `style::muted()` | 窄于 27 列自动隐藏；不再展示 `Native` / `Hybrid` 模式标签 |

### 8.3 分组模型与 `CommandItem::SessionRow` 关键代码骨架

```rust
// src/ui/widgets/command_panel.rs — 专用结构化行变体（不破坏已有 Inline / Stacked）
pub enum CommandItem<'a> {
    Inline {
        label: &'a str,
        preview: &'a str,
        tag: &'a str,
    },
    Stacked { /* 保持原样 */ },
    SessionRow {
        status_glyph: &'a str,
        status_style: Style,
        show_favorite_slot: bool,
        is_favorite: bool,
        label: &'a str,
        time: &'a str,
    },
}

// src/ui/main_content/lx/slash_history.rs — 双向映射与星标命中检测
pub(super) struct HistoryPanelModel {
    rows: Vec<OwnedHistoryRow>, // 含分组头（disabled = true）与会话行
    pub disabled: Vec<bool>,
    pub vis_to_filtered: Vec<Option<usize>>,
    pub filtered_to_vis: Vec<usize>,
    pub pin_first_header: bool,
    pub show_favorite_slot: bool,
}

/// 判断鼠标点击坐标是否落在 `/resume` 某条会话的右侧星标列（与 `session_row_star_hit_range` 同源）
pub(crate) enum HistoryHit {
    ToggleFavorite(usize), // filtered 下标
    SelectSession(usize),  // filtered 下标
}
```

### 8.4 文案常量清单（全部英文，收口于 `src/ui/text/chat.rs` 与 `src/ui/text.rs`）

- `LX_HISTORY_SECTION_FAVORITES = "Favorites"`
- `LX_HISTORY_SECTION_RECENT = "Recent"`
- `LX_HISTORY_PANEL_FOOTER = "↑↓ select · ↵ open · ^f fav · ^c copy · ⇧↵ edit · esc close"`（严格符合 `ui::text::tests` 禁止 `ctrl`/`shift`/`enter` 全拼的正则断言）
- `LX_HISTORY_PANEL_FOOTER_REMOTE = "↑↓ select · ↵ open · ^c copy · ⇧↵ edit · esc close"`（AiWeb 远端会话隐藏 `^f fav`）
- `LX_DAEMON_VERSION_DRIFT_TOAST = "Connected to previous daemon version; will upgrade when active tasks finish"`
- `daemon_attention_approval_toast(title)` / `daemon_attention_input_toast(title)`（窗格内英文提醒构造器）

### 8.5 `/clear`（`/new`）非中断策略、控制台启动/退出汇报与验收索引

- `/clear`（别名 `/new`）在 Native / Hybrid 会话流式输出期间执行时，与 `/resume` 一致仅解绑当前窗格视图并复位 `RequestState::Idle`，绝不发送 `CancelChatStream` / `CancelChatCommit`；只有显式 `Esc` 中断才会停止 Daemon 中运行中的轮次。
- **控制台启动与退出汇报**：
  - 启动进入 TUI 前（`src/main.rs::announce_daemon_startup`）同步探测/按需拉起同库 Daemon 并在控制台打印一行英文状态（区分首次拉起 `started`、复用运行中 Daemon `connected to running daemon`、版本漂移与本地降级），交互终端下短暂停留 `400ms` 再进入备用屏；
  - 退出 TUI 恢复终端后，在画报摘要 `Released` 行下方统一 10 列对齐渲染 `Daemon` 状态行（`src/ui/exit_summary.rs`），超宽时按 ` · ` 项自动对齐换行，不出现省略号截断。
- 端到端实机验证报告见 `docs/feature/lx-daemon-session-sync-and-resume-redesign/verification.md`（12/12 PASS）及集成测试 `tests/lx_daemon_sync_and_resume_verify.rs`，代码审查与修复清单见 `docs/feature/lx-daemon-session-sync-and-resume-redesign/review.md`。
- `LX_HISTORY_PANEL_FOOTER_REMOTE = "↑↓ select · ↵ open · ^c copy · ⇧↵ edit · esc close"`（远端 `AiWeb`/`OpenClaw` 不展示 `^f fav`）
- `LX_DAEMON_ATTENTION_APPROVAL_TOAST = "Session \"{title}\" needs approval"`
- `LX_DAEMON_ATTENTION_INPUT_TOAST = "Session \"{title}\" needs input"`
- `LX_DAEMON_VERSION_DRIFT_TOAST = "Connected to previous daemon version; will upgrade when active tasks finish"`
- `LX_DAEMON_RECONNECTING_HINT = "Reconnecting to session daemon…"`

### 8.5 动画定时器节能守卫（`src/event/mod.rs`）

```rust
fn any_lx_loading_animation_active(state: &AppState) -> bool {
    state.all_lx_pane_ids().into_iter().any(|pane_id| {
        let Some(pane) = state.pane_anywhere(pane_id) else {
            return false;
        };
        if pane.lx.chat.request.is_busy() || pane.lx.chat.compact.is_running() {
            return true;
        }
        // `/resume` 面板打开且可见列表中存在正在运行中的会话时，激活 100ms 动画帧推进
        matches!(
            pane.lx.slash.as_deref(),
            Some(SlashPanel::History(panel))
                if panel.entries.iter().any(|e| e.live_status == Some(SessionRunStatus::Running))
        )
    })
}
```
无流式会话且 `/resume` 无运行中条目时，`spinner_at` 保持 `None`，CPU 零空转。

---

## 9. 失败模式、边界条件与回滚方案矩阵

| 场景 / 失败模式 | 预期行为 | 保障机制 |
| --- | --- | --- |
| **两个终端同时冷启动，同时尝试拉起 Daemon** | 仅启动 1 个 Daemon，另一并发子进程静默退出，双终端连向同一端口 | `daemon.lock` 独占 OS 文件锁 + 客户端 3s 退避轮询 `service.json` + `/health` |
| **Daemon 意外崩溃 / 被 `kill -9`** | 客户端 45s 空闲看门狗或 EOF 立即感知，自动重新 `ensure_daemon()` 拉起新实例；新 Daemon 启动时调用既有 `recover_startup` 将上次异常中断的 `streaming` 消息标为 `interrupted`，客户端重新水合不卡死 | `sse.rs` 自动退避重连 + 既有 `recover_interrupted_streams` |
| **慢客户端 SSE 缓冲区满（>4096 帧）** | Daemon 主动关闭该慢连接，不阻塞其他终端；慢客户端自动重连并经 `GET /api/sessions/:id/snapshot` 一次性追平全量状态 | `EventFeed` 有界 `try_send` + 无竞态 `snapshot_seq` 水合 |
| **两终端毫秒级同时审批或回答同一个 `ask`** | 先到达 Daemon 的请求生效并继续执行，后到达的返回 `already_resolved: true`，双端均收到 `AttentionResolved` 并收起交互栏，不重复执行工具 | `SessionCoordinator::resolve_attention` 对 `oneshot::Sender` 原子 `remove()` |
| **两终端同时对同一空闲会话发消息** | Daemon 按 `session_id` 串行校验，先到者开启新轮次并广播 `SessionExecutionStarted`，后到者收到 `409` 后自动转为 `steer` 或提示，绝不并发开启双流 | `SessionCoordinator` 内存锁 + `try_lock_session` |
| **开发期 `cargo run` 编译出新二进制，旧 Daemon 有活跃任务** | 不强杀旧 Daemon，客户端兼容连接并弹 toast 提示，向旧 Daemon 发 `/api/daemon/drain`，旧任务跑完立刻退出释放锁，下次自动切新版 | `binary_fingerprint` + `protocol_version` 双重比对 + `drain` 标志 |
| **用户在 `/resume` 删除正在后台运行的会话** | Daemon 校验 `active.contains_key(session_id)` 返回 `409 Session busy`，客户端在模态/窗格内按 Toast 归属规范提示拒绝，防止删库破坏在途轮次 | Daemon 侧与前端双校验 |
| **用户在运行中会话按 `/resume` 切走再切回** | 切走不发 `cancel`；切回调用 `GET /api/sessions/:id/snapshot` 完整还原历史 + 在途 `LiveTurnBuffer`（含已输出文本、思考块、运行中工具卡片、loading 耗时与 pending 审批），继续无缝接收 SSE 增量 | `LiveTurnBuffer` + `snapshot_seq` 去重重放 |
| **切换收藏时恰好列表正在搜索过滤** | 更新 `entries[i].is_favorite`，保留 `filter` 与重新计算的高亮项（跟随同一 `session_id`），面板不关闭 | `HistoryPanel::apply_favorite_update` 保持 `session_id` 焦点锚定 |
| **Windows 平台兼容** | Loopback `127.0.0.1:0` + `CREATE_NO_WINDOW \| DETACHED_PROCESS` 脱离终端；无 Unix Domain Socket 兼容坑 | OS 专属启动逻辑收口于 `src/platform/process.rs` 并按 `#[cfg(...)]` 门控 |
| **DB v49 迁移异常或回滚** | 迁移包在单事务 `BEGIN IMMEDIATE` 中，任何失败自动整体回滚维持 v48；真实开发库升级前保留 `~/.lx-t-dev/db/lx.db.v48.bak` 备份；因只增 2 列 + 1 索引，旧二进制不兼容时可用备份秒级回滚 | 事务原子性 + `column_exists` 幂等守卫 |

---

## 10. 测试与验证计划

### 10.1 单元测试与集成测试矩阵（严格遵循被测模块目录层级）

1. **DB 层（`src/db/migration/tests.rs` & `src/db/chat/favorite/tests.rs`）**：
   - `v48_upgrades_to_v49_adds_favorite_columns_and_index`（含重复打开幂等性、外键检查）。
   - `toggle_favorite_preserves_updated_at_ms_and_sorts_favorites_first`。
   - `list_chat_sessions_returns_favorites_before_recent_within_page_limit`。
2. **Daemon 协议、总线与生命周期（`src/daemon/tests/`）**：
   - `discovery_lock_prevents_duplicate_daemon_spawn`（并发 `ensure_daemon` 仅活 1 实例）。
   - `version_drift_hot_swaps_idle_daemon_and_drains_busy_daemon`。
   - `idle_timeout_exits_only_when_zero_clients_turns_and_processes`。
   - `sse_fanout_delivers_deltas_to_two_clients_and_disconnects_slow_subscriber`。
   - `hydration_replays_only_events_after_snapshot_seq_without_duplication`。
   - `concurrent_attention_reply_is_atomic_first_wins`。
   - `client_turn_env_strips_terminal_private_vars`。
3. **App 状态机（`src/app/update/chat/tests/daemon_sync.rs` & `src/app/update/chat/tests/resume_non_stopping.rs`）**：
   - `resume_while_streaming_does_not_emit_cancel_and_mounts_target_session`。
   - `resume_back_to_running_session_restores_live_buffer_and_pending_attention`。
   - `background_attention_raises_pane_toast_once_and_updates_resume_status`。
   - `two_panes_on_same_session_receive_identical_deltas_and_clear_approval_together`。
   - `ctrl_f_toggles_favorite_in_place_without_closing_resume_panel`。
4. **UI 布局、宽度与文案守卫（`src/ui/main_content/lx/slash_history/tests.rs` & `src/ui/text/tests.rs`）**：
   - `star_and_spinner_glyphs_are_single_width_non_pua`。
   - `resume_layout_groups_favorites_and_recent_and_aligns_columns_without_brackets`。
   - `resume_layout_degrades_gracefully_at_narrow_widths`（验证 `w=60` / `w=30` / `w=22`）。
   - `status_slot_priority_approval_over_input_over_running_over_current`。
   - `star_column_hit_test_separates_favorite_toggle_from_row_select`。
   - 既有 `ui::text::tests` 校验新 footer 不含违规按键全拼与中文泄漏。

### 10.2 交付前门禁校验

- 行数红线审计：所有改动与新增生产文件 `wc -l ≤ 1000`，测试文件 `≤ 1500`。
- 零 `unwrap()` / `expect()` 审计（生产代码）。
- `cargo fmt --check`
- `cargo clippy --all-targets -- -D warnings`
- 精确测试先行 + 全量 `cargo test`
- 人工交互验收（`cargo run`）：
  1. 终端 1 发起长任务，终端 2 打开同工作区 `/resume` 看到橙黄 Braille 旋转动画并进入同一会话实时看流；
  2. 终端 1 使用 `/resume` 切到其他会话，原会话继续在后台跑且终端 2 持续流畅输出；
  3. 后台会话触发沙箱审批或 `ask` 时，`/resume` 变 `!`/`?` 且活跃窗格弹英文 toast，任一终端批复后另一终端自动收起；
  4. 关闭终端 1，终端 2 仍完整接收后续输出直到结束；
  5. `/resume` 展示清晰的 `Favorites` / `Recent` 固定对齐列，按 `^f` 与点击 `★` 跨双终端秒级同步收藏。
