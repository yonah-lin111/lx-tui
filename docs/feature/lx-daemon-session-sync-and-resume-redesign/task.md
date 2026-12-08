# 多终端共享会话实时进度（本地共享 Daemon）与 `/resume` 全面升级任务清单

> 状态：**已合并至 `dev`（已完成实机验证、3 路代码审查修复与人工验收）**  
> 关联设计文档：`docs/feature/lx-daemon-session-sync-and-resume-redesign/design.md`  
> 硬性纪律：
> - 生产代码单文件严格 **≤ 1000 行**（新增模块单文件目标 300–550 行）；测试镜像被测模块目录拆分，单文件 **≤ 1500 行**；
> - 生产代码零 `unwrap()` / `expect()`，统一 `Result` + `?` 与 `tracing` 日志；
> - TUI 所有用户可见文案一律英文，统一收口 `src/ui/text/chat.rs` 并遵守 `ui::text::tests` 按键符号守卫；
> - 严禁绕过 `app/`→`Effect`→`event/`→`db/`/`daemon/` 单向边界；渲染层只读 `&AppState`。

---

## 0. 需求与 Grill Me 边界确认清单

- [x] **D1**：单二进制内置本地共享后台 Daemon（`127.0.0.1:0` loopback HTTP + SSE + Bearer Token），关闭发起终端不中断进行中对话
- [x] **D2**：Daemon 托管范围限定 `Native` + `Hybrid` 全执行链路；`AiWeb` 与 `OpenClaw Automation` 保留在客户端
- [x] **D3**：多终端/多窗格全对等协同控制（看流、`Esc` 停止、答 `ask`/批审批、发 `steer`/排队，Daemon 侧原子仲裁）
- [x] **D4**：按 `db_path` 哈希隔离每库独立 Daemon；120s 空闲自动退出；版本漂移空闲自动热替、活跃不强杀并 `drain` + toast 提示；提供 `lx daemon status/stop/restart`
- [x] **D5**：后台会话触发审批/`ask` 时，`/resume` 状态槽切为 `!`/`?` + 当前活跃 `lx` 窗格非侵入式窗格内 toast
- [x] **D6**：`/resume` 重构为 `Favorites`/`Recent` 分组 + 单行固定列对齐（去方括号）+ Braille `⠋⠙⠹...` 运行中动画
- [x] **D7**：DB `SCHEMA_VERSION` 升至 v49（`agent_session` 加 `is_favorite` / `favorited_at_ms` 与索引），`^f` 及点击星标列原地切换、不刷新 `updated_at_ms`、跨终端同步

---

## Phase 0：TDD 复现测试与红线文件前置腾挪

### Task 0.1：补齐既有 `/resume` 阻断与布局问题复现测试（红灯）
- **目标文件**：
  - 新增 `src/app/update/chat/tests/resume_non_stopping.rs`（并在 `src/app/update/chat/tests.rs` 注册）
- **改动内容**：
  - 编写复现测试验证当前缺陷：
    1. `resume_while_current_pane_streaming_switches_without_cancelling`（当前 `on_session_loaded_full:363-368` 返回 `false` 会红灯）；
    2. `resume_session_already_streaming_in_other_pane_is_allowed`（当前 `resume_session:224-241` 报 `Session busy` 会红灯）。
- **验证**：运行精确单测确认红灯复现目标缺陷。

### Task 0.2：超限边缘文件前置清理（保 1000 行红线安全余量）
- **目标文件**：
  - `src/db/chat/mod.rs`（当前 998 行）→ 新增 `src/db/chat/favorite.rs`（将 `list_chat_sessions` 迁入并同步承接 v49 收藏查询）
  - `src/app/update/pane.rs`（当前 997 行）→ 将 `OpenClawQueue` 删除处理与 `/resume` 快捷键分发薄封装至 `src/app/update/resume_edit.rs`，释放 ≥ 20 行余量
- **验证**：`wc -l src/db/chat/mod.rs src/app/update/pane.rs` 均 ≤ 980，现有 `cargo test` 通过。

---

## Phase 1：数据库 Schema v49 迁移与收藏持久化层

### Task 1.1：实现 v49 增量迁移与版本推进
- **目标文件**：
  - `src/db/mod.rs`：`SCHEMA_VERSION` `48` → `49`
  - 新增 `src/db/migration/v49_session_favorites.rs`：`migrate_v49_session_favorites()`（`ALTER TABLE agent_session ADD COLUMN is_favorite ...`、`favorited_at_ms`、`CREATE INDEX IF NOT EXISTS idx_agent_session_workspace_fav_recent`、`PRAGMA user_version = 49`）
  - `src/db/migration.rs`：声明 `mod v49_session_favorites;` 并在 `migrate()` 尾部挂载 `if version < 49`
  - 同步检查全仓硬编码 `SCHEMA_VERSION == 48` 的迁移断言测试
- **单元测试**：
  - `src/db/migration/tests.rs` 新增 `v48_upgrades_to_v49_adds_favorite_columns_and_is_idempotent`

### Task 1.2：实现收藏读写与排序查询接口
- **目标文件**：
  - `src/db/chat/favorite.rs`：
    - `SessionSummary` 新增 `pub is_favorite: bool`、`pub favorited_at_ms: Option<i64>`
    - `list_chat_sessions` 改为 `SELECT ... is_favorite, favorited_at_ms ... ORDER BY is_favorite DESC, updated_at_ms DESC, id DESC`
    - 新增 `Database::set_session_favorite(workspace, session_id, target: Option<bool>) -> Result<Option<SessionFavoriteState>>`（显式不修改 `updated_at_ms`）
  - 新增 `src/db/service/chat_favorite.rs`：`Persistence` 暴露收藏读写封装
  - `src/db/service/chat.rs`：`HistoryEntry` 映射补齐 `is_favorite` 与 `favorited_at_ms`
- **单元测试**：
  - 新增 `src/db/chat/favorite/tests.rs`（校验排序、不改 `updated_at_ms`、跨工作区隔离、仅 `source = 'native'` 生效）

---

## Phase 2：本地共享 Daemon 协议、发现、隔离与生命周期底座

### Task 2.1：跨平台脱离终端子进程启动封装
- **目标文件**：
  - `src/platform/process.rs`（及 Unix / Windows `#[cfg(...)]` 分支）
- **改动内容**：
  - 新增 `spawn_detached_daemon(exe: &Path, args: &[OsString]) -> io::Result<u32>`：
    - Unix：`stdin/stdout/stderr = Stdio::null()` + `process_group(0)`（或 `setsid`）脱离控制终端，避免终端 `SIGHUP` 杀掉 Daemon；
    - Windows：`CREATE_NO_WINDOW | DETACHED_PROCESS` 创建独立后台进程。

### Task 2.2：协议类型定义与事件总线
- **目标文件**：
  - `src/lib.rs`：新增 `pub mod daemon;`
  - 新增 `src/daemon/mod.rs`
  - 新增 `src/daemon/protocol.rs`：`ServiceInfo`、`HealthResponse`、`EventEnvelope`、`DaemonEvent`、`SessionRunStatus`、`SessionActivitySummary`、`LiveTurnSnapshot`、`AttentionPrompt`、`AttentionReply`、`ClientTurnEnv` 及各 REST 请求/响应 DTO
  - 新增 `src/daemon/bus.rs`：`EventFeed`（单调 `AtomicU64` 序号、per-client 容量 4096 队列、慢客户端溢出断开）
- **单元测试**：
  - `src/daemon/bus/tests.rs`：验证序号单调递增、多订阅者扇出、慢客户端溢出不阻塞快客户端。

### Task 2.3：按 `db_path` 隔离的发现、防并发双启与版本漂移机制
- **目标文件**：
  - 新增 `src/daemon/discovery.rs`：
    - `daemon_dir_for_db(db_path: &Path) -> PathBuf`（`~/.lx-t[-dev]/daemon/db-<fnv1a64>/`）
    - `binary_fingerprint() -> String`
    - `write_service_info_atomic`（`.tmp` + Unix `0600` + `rename`）
    - `discover_service` / `ensure_daemon`（校验 `/health`、处理版本漂移：空闲热替 vs 活跃发 `drain` 并返回 `version_drift = true`）
  - 新增 `src/cli/daemon.rs`、`src/cli/mod.rs`、`src/main.rs`：
    - 支持 `lx daemon run --db <path>`、`lx daemon status`、`lx daemon stop`、`lx daemon restart`
- **单元测试**：
  - `src/daemon/discovery/tests.rs`：验证按 `db_path` 隔离路径、原子写读 `service.json`、版本指纹比对逻辑。

---

## Phase 3：Daemon 会话协调器、内存中继快照与 HTTP/SSE 服务

### Task 3.1：`LiveTurnBuffer` 与在途中继快照
- **目标文件**：
  - 新增 `src/daemon/live_state.rs`
- **改动内容**：
  - 维护运行中会话的内存投影（`parts` 逐块合并、`tools` 状态更新、`phase_label`、`usage`、`pending_attentions`、`started_at_ms`）；
  - 实现 `to_snapshot(seq: u64) -> LiveTurnSnapshot`，供任意新挂载终端在流式生成中途无丢失还原。

### Task 3.2：`SessionCoordinator` 托管 Native + Hybrid 执行引擎
- **目标文件**：
  - 新增 `src/daemon/coordinator.rs`
  - 新增 `src/daemon/coordinator/engine.rs`
- **改动内容**：
  - 将 `Native`/`Hybrid` 的主轮驱动（复用 `crate::event::chat::host::drive_agent_turn` / `stream_start` 核心装配逻辑）、`ProcessRuntimes`、`EventHooksRuntime`、`McpManager`、`SubagentHandle`、`BtwStreams`、`HybridRuntimeStore` 归口按 `session_id` 管理；
  - 接入 `ClientTurnEnv`（过滤终端私有变量后应用至工具/Hook/MCP 子进程，防 Codex `#64518`）；
  - 统一由 Daemon 在轮次生命周期内持有 `try_lock_session` 跨进程锁；
  - 实现对等原子仲裁 `resolve_attention(session_id, request_id, reply)`、`submit_steer`、`cancel_session`、`toggle_favorite`、`rename_session`、`delete_session`（运行中返回 `409 Session busy`）。
- **关键重构点**：
  - 抽出 `src/event/chat/stream_start.rs` 中与 `AppState`/`PaneId` 解耦的纯上下文装配与流驱动构建函数，供 Daemon 与测试复用，避免复制粘贴两套执行逻辑。

### Task 3.3：Loopback HTTP + SSE 服务器与 120s 空闲监管
- **目标文件**：
  - 新增 `src/daemon/server.rs`
  - 新增 `src/daemon/server/routes.rs`
- **改动内容**：
  - 绑定 `127.0.0.1:0`，生成 32 字节 CSPRNG Bearer Token，持有 `daemon.lock`，原子写出 `service.json`；
  - 实现 §5.1 全部 REST 端点与 `GET /api/events` SSE 推送（首帧 `server.connected` + 15s `: heartbeat\n\n`）；
  - 实现 5s 巡检监管循环：正常空闲 120s 自动退出；收到 `/api/daemon/drain` 后一旦活跃任务归零立即退出；退出前清理 `service.json` 与所有残留子进程。
- **集成测试**：
  - 新增 `src/daemon/tests/server_sse.rs`：模拟双客户端同时订阅 SSE、验证鉴权拒绝、验证 `snapshot_seq` 无竞态水合、验证并发审批原子去重、验证 `drain` 与空闲退出。

---

## Phase 4：TUI 客户端接管、无竞态水合与 `/resume` 不停止对话

### Task 4.1：TUI 侧 `DaemonClient` 与 SSE 后台订阅任务
- **目标文件**：
  - 新增 `src/daemon/client.rs`（REST 调用封装 + 断连自动 `ensure_daemon` follow）
  - 新增 `src/daemon/sse.rs`（45s 空闲看门狗、1s 退避重连、10ms 批合并相邻 `PartDelta`、无竞态 `in_flight_overlays` 重放）
  - `src/event/app_event.rs`：新增 `AppEvent::Daemon(DaemonClientEvent)`
  - 新增 `src/event/daemon.rs`：`run_loop` 启动 Daemon 连接、转发 `Effect`（发消息、停止、steer、审批/ask 回复、加载会话快照、收藏、改名、删除、compact）

### Task 4.2：`AppState` 同步状态与多窗格扇出更新
- **目标文件**：
  - 新增 `src/app/state/daemon.rs`（`DaemonUiState`、`sessions: HashMap<String, SessionActivitySummary>`、`notified_requests: HashSet<String>`、`version_drift: bool`）
  - `src/app/state/mod.rs`：`AppState` 挂载 `pub daemon: DaemonUiState`
  - 新增 `src/app/update/chat/daemon.rs`：
    - 处理 `ServerConnected` / `ActiveSnapshot` / `SessionSnapshotLoaded` / `DaemonEvent`；
    - 按 `session_id` 扇出更新所有挂载该会话的窗格（含正文/思考/工具/loading/usage/审批/提问/结算）；
    - 处理后台会话 `AttentionRaised`：刷新 `/resume` 列表状态槽并向活跃 `lx` 窗格弹去重英文 toast；
    - 同步 `SessionMetadataChanged`（收藏/改名）与 `SessionDeleted` 到所有窗格与打开的 `/resume` 面板。

### Task 4.3：解除 `/resume` 与 `/clear` 停流及运行中切换阻断
- **目标文件**：
  - `src/app/update/chat/session.rs`：
    - 移除 `resume_session` 的跨窗格 `occupied` 拒绝；
    - 改写 `detach_pane_view_for_switch`（清本地视图态、不发 `CancelChatStream`）；
    - 修改 `new_session`（`/clear` / `/new`），对 Native / Hybrid 仅解绑本窗格并复位 `Idle`，绝不发送 `CancelChatStream`，仅显式 `Esc` 中断停止运行中对话；
    - 移除 `on_session_loaded_full` 对本窗格 `request.is_busy()` 的阻断，支持接入 `Option<LiveTurnSnapshot>` 直接还原运行中态；
  - `src/event/chat/mod.rs`：`reap_stale_streams` 仅处理非 Daemon 托管的本地流（`AiWeb`/`OpenClaw`），绝不误杀后台运行的 Native/Hybrid 会话。
- **验证**：Phase 0 的两条复现测试由红转绿；`src/app/update/chat/tests/resume_non_stopping.rs` 覆盖 `/resume` 与 `/clear` 非中断；`src/app/update/chat/tests/daemon_sync.rs` 覆盖多窗格同步、切走切回恢复、后台审批提醒去重。

---

## Phase 5：`/resume` 布局重构、实时 Loading 动画与收藏交互

### Task 5.1：状态层分组排序、原地收藏与键盘路由
- **目标文件**：
  - `src/app/state/lx/slash/history.rs`：
    - `HistoryEntry` 新增 `is_favorite: bool`、`favorited_at_ms: Option<i64>`、`live_status: Option<SessionRunStatus>` 与 `supports_favorite(&self) -> bool` 方法
    - 新增 `sort_and_refilter(&mut self)`（无过滤时 `Favorites` 置顶再 `Recent`，组内按 `updated_at_ms DESC`；有过滤词时按匹配分降序平铺）
    - 新增 `apply_favorite_update(&mut self, session_id: &str, is_favorite: bool, favorited_at_ms: Option<i64>)`（原地更新并保持 `window.active` 锚定在同一 `session_id`）
    - 新增 `sync_live_statuses(&mut self, active: &HashMap<String, SessionActivitySummary>)`
  - `src/input/mod.rs`：`LxInput::ToggleFavorite` 映射 `Ctrl+F`（`'f' | 'F'`）
  - `src/app/update/pane.rs` & `src/app/update/resume_edit.rs`：接入 `toggle_resume_session_favorite` 与 `toggle_resume_session_favorite_at(filtered_index)`

### Task 5.2：文案、样式 Token 与动画定时器扩展
- **目标文件**：
  - `src/ui/text/chat.rs` & `src/ui/text.rs`：新增分组头、Braille 10 帧数组、`!` / `?` / `★` 常量、更新 `LX_HISTORY_PANEL_FOOTER`（严格遵守按键符号规则）与 Daemon toast 英文文案
  - `src/ui/style/lx.rs`：新增 `session_favorite()`、`session_running_spinner()`、`session_attention()`
  - `src/event/mod.rs`：扩展 `spinner_at` 判定，在 `/resume` 打开且存在 `Running` 会话时按 100ms 步进 `loading_frame`

### Task 5.3：重构 `/resume` 固定列渲染与星标列点击命中
- **目标文件**：
  - `src/ui/widgets/command_panel/items.rs`：新增 `CommandItem::SessionRow` 渲染实现（左侧焦点+单状态槽 + 弹性标题 + 右侧仅保留对齐 `★` 与相对时间，移除 `Native` / `Hybrid` 模式标签 + 窄屏平滑降级）
  - 新增 `src/ui/main_content/lx/slash_history.rs`（含内联单元测试）：构建 `HistoryPanelModel`（`Favorites`/`Recent` 分组头复用 `panel_section_header()`）、状态优先级计算、星标列点击几何判断 `HistoryHit`
  - `src/ui/main_content/lx/slash.rs`：将 `SlashPanel::History` 委托给 `slash_history.rs`
  - `src/event/mouse/press/lx.rs`：左键命中 `HistoryHit::ToggleFavorite(idx)` 原地切换收藏不关闭面板；命中 `HistoryHit::SelectSession(idx)` 恢复会话

---

## Phase 6：端到端验证、代码审查与交付门禁

### Task 6.1：静态红线与规范审计
- [x] `wc -l` 逐一核对所有修改与新增生产文件 ≤ 1000 行
- [x] 检索所有新增/修改生产代码确认零 `unwrap()` / `expect()`、零 `println!` / `eprintln!`、零硬编码颜色或中文 UI 文案
- [x] 核对 `SCHEMA_VERSION == 49` 及 `src/db/migration.rs` 幂等与外键检查

### Task 6.2：自动化门禁、实机验证与代码审查修复
- [x] `cargo fmt --check`
- [x] `cargo clippy --all-targets -- -D warnings`
- [x] 精确模块测试（`daemon`、`db::migration::v49`、`db::chat::favorite`、`app::update::chat`、`ui::main_content::lx::slash_history`、`ui::text`、`cli::daemon` 等全绿）
- [x] 实机 CLI + Daemon + 默认模型端到端验证报告：`docs/feature/lx-daemon-session-sync-and-resume-redesign/verification.md`（12/12 PASS）及集成测试 `tests/lx_daemon_sync_and_resume_verify.rs`（3/3 PASS）
- [x] 3 路并行代码审查与 `P0–P2` 修复：`docs/feature/lx-daemon-session-sync-and-resume-redesign/review.md`
- [x] 控制台启动前 Daemon 状态提示（含交互终端 `400ms` 展示）与退出画报摘要 `Daemon` 行自动换行对齐（`ec80956e`、`cb5af324`）

### Task 6.3：人工交互验收清单（用户执行 `cargo run` 验证）
- [ ] 双终端打开同工作区：终端 1 发起长任务，终端 2 `/resume` 见旋转 loading 并进入同会话同步观看实时输出与工具进度
- [ ] 对话进行中使用 `/resume` 切换其他会话不停止原对话，再切回无缝续看进度
- [ ] 后台运行中会话触发沙箱审批/`ask`：`/resume` 变 `!`/`?` 且当前活跃窗格弹英文 toast；在任一终端完成批复后另一终端自动同步收起
- [ ] 关闭发起终端 1 后，终端 2 仍完整同步后续执行直到完成；关闭全部终端 120s 后 `lx daemon status` 确认已自动退出
- [ ] `/resume` 列表展示清晰的 `Favorites` / `Recent` 分组与对齐列；按 `^f` 或点击 `★` 原地切换收藏且跨终端实时同步
