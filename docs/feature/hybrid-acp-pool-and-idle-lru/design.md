# Hybrid 共享 ACP 进程池与全局 Idle LRU 淘汰 — 详细设计 (`design.md`)

- **特性目录**：`docs/feature/hybrid-acp-pool-and-idle-lru/`
- **关联文档**：[`task.md`](task.md) · [`review.md`](review.md)
- **目标范围**：`src/chat/hybrid/acp/`、`src/event/chat/hybrid/`
- **当前状态**：**已完成并合并至 `dev`（含全量 Code Review P1～P3 修复）**

---

## 1. 背景与目标

在多 Hybrid 会话并发委派同类外部 Agent（例如 2 个 Hybrid 各开 4 个 `claude` / `codex` / `opencode` / `agy`）时，原有 1 实例 = 1 独立 ACP 子进程的架构会同时常驻 8+ 个外部进程（及对应 MCP 子进程副本），内存开销可达 1～6+ GB。同时 `MAX_CONCURRENT_EXTERNAL_AGENTS = 4` 仅限制单会话 `Running` 数，不限制跨会话 `Idle` 驻留总量。

本特性引入两项内存治理优化：
1. **同 `(provider, canonical_cwd)` 共享 ACP 进程池（多路复用）**：同类外部 Agent 在同一工作目录下复用同一个 ACP 子进程，通过 `acp_session_id` 路由事件，将 8 个同类实例从 8 个进程降为 1 个进程（内存与 MCP 副本下降 70%–85%）。
2. **全局 `Idle` 数量上限 LRU 淘汰（`MAX_IDLE_EXTERNAL_AGENTS = 4`）**：全进程最多保留 4 个 `Idle` 外部实例，超出时按最久未用顺序自动关闭落库 `completed`（冻结 `completed_at_ms = last_active_at_ms`），后续需要时仍可通过 `resume` 恢复。

---

## 2. 架构设计

### 2.1 ACP 客户端多会话分发与租约（`src/chat/hybrid/acp/client{, /io}.rs`）
- **会话事件路由表**：`session_routers: Arc<Mutex<HashMap<String, SessionRoute>>>`，每条路由持有 `(event_tx, session_cancel_tx: watch::Sender<bool>)`：
  - 带 `session_id` 的流式事件、`PermissionAsked`、`ElicitationAsked` 按 `session_id` 精准投递；当 `session_id` 为空且 `session_routers.len() == 1` 时兜底投递给唯一活跃会话；
  - 进入多路复用模式（`multiplexed: AtomicBool`）后，不再将未命中会话的事件错误串入 `fallback`；
  - `ProcessExited` 广播至该进程全部已注册会话；`unregister_session` / `close_session_only` 立即触发该会话的 `session_cancel_tx`，避免挂起的权限/提问协程阻塞 `session/close`。
- **存活状态与防挂死**：
  - 增加 `stdout_closed: Arc<AtomicBool>`：EOF 后立即置 `true` 并清空 `write_tx`（先于 `fail_all_pending`），并在 `try_wait` 收割退出码时同步写回 `reaped_exit_code`；
  - `is_alive()` 同时校验 `!stdout_closed && !exit_emitted && !shutdown_tx && write_tx_open`；
  - `request()` 插入 `pending` 后二次校验 `stdout_closed`，杜绝 EOF 窗口期永久阻塞；
  - `shutdown()` 由 `shutdown_lock: AsyncMutex<()>` 串行化，防止多方并发关闭截断优雅退出流程。
- **进程池租约与单会话关闭**：
  - `acquire_lease()` / `release_lease()` / `lease_count()` 与 `pooled: AtomicBool`；
  - `close_session_only(session_id)` 仅注销单会话路由、发 `session/cancel` 与 800ms 有界 `session/close`，不终止共享子进程。

### 2.2 单飞共享进程池（`src/event/chat/hybrid/pool.rs`）
- `AcpClientPool` 以 `(provider_lowercase, tokio::fs::canonicalize(cwd))` 为键维护 per-key `AsyncMutex<Option<Arc<AcpClient>>>`：
  - **并发单飞**：同 `(provider, cwd)` 并发 `spawn`/`resume` 串行等待首个 `initialize` 完成后直接复用 `Arc<AcpClient>` 并累加租约；
  - **自动降级**：复用客户端上执行 `session/new` 或 `session/load` 均设 10s 超时，超时或返回错误时释放租约并自动降级为独立 `AcpClient::spawn`；
  - **零竞态回收与防泄漏**：`release_lease_and_maybe_shutdown` 仅对 `is_pooled()` 客户端加槽锁，当 `remaining == 0 && active_session_count() == 0` 时清空槽位并在无其他等待者（`Arc::strong_count == 2`）时从 `slots` 移除空槽，再于锁外关闭底层进程；
  - **退出保护**：`drain_all_clients()` 置 `closed = true`，在途 `acquire` 完成后见 `closed` 立即 `shutdown(None)`；`shutdown_all_for_exit` 按 `Arc::as_ptr` 去重，对多会话共享客户端先并发 `session/cancel` + 800ms 有界 `session/close` 再关闭进程。

### 2.3 全局 `Idle` LRU 淘汰（`src/event/chat/hybrid/{mod.rs, stream.rs, lifecycle.rs, spawn_resume.rs}`）
- 常量 `MAX_IDLE_EXTERNAL_AGENTS: usize = 4`。
- `ExternalRunHandle` 增加单调递增 `idle_seq: u64`（每次进入 `Idle` 或幂等 `resume` 时经 `streams.hybrid.alloc_seq()` 赋值）与 `pool_cwd: PathBuf`（确保 `resume` 回退 `base_cwd` 时池键一致）。
- `enforce_idle_cap(state, streams, persistence, protect_id)` 在 `handle_turn_finished`、`lifecycle::interrupt`、`handle_resume_ready` 后执行：
  - 按 `(idle_since, idle_seq, agent_id)` 升序淘汰超额的最旧 `Idle` 实例（当 `max_idle >= 1` 时保护 `protect_id` 永不自淘汰）；
  - 通过 `finalize_removed_handle_at` 落库 `completed`（冻结在 `last_active_at_ms`）、经 `broadcast_external_run_update` 刷新同会话全部窗格，并调用 `pool.release_session` 释放会话或整进程。
