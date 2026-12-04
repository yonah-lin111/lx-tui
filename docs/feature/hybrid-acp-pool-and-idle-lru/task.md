# Hybrid 共享 ACP 进程池与全局 Idle LRU 淘汰 — 任务清单 (`task.md`)

- **状态**：已完成并合并至 `dev`（含全量 Code Review P1～P3 修复与回归测试）
- **设计依据**：[`design.md`](design.md) · [`review.md`](review.md)

---

## Phase 1：ACP 客户端多会话分发与租约
- [x] **1.1** `src/chat/hybrid/acp/client/io.rs`：引入 `SessionRouters`（`session_id -> (tx, cancel_tx)`），按 `session_id` 分发流式事件、权限审批与提问，广播 `ProcessExited`，处理 `stdout_closed`、`reaped_exit_code` 与单会话空 `sessionId` 兜底。
- [x] **1.2** `src/chat/hybrid/acp/client.rs`：实现 `register_session`、`unregister_session`、`active_session_count`、`acquire_lease`/`release_lease`/`lease_count`、`mark_pooled`/`is_pooled`、`is_alive`、`close_session_only` 与 `shutdown_lock` 串行化关闭。

## Phase 2：单飞共享 ACP 进程池与生命周期接入
- [x] **2.1** 新增 `src/event/chat/hybrid/pool.rs`：实现 `AcpClientPool`（异步规范化 `pool_key`、per-key 单飞 `acquire`、租约归零自动回收与空槽裁剪、`closed` 退出保护、`drain_all_clients`）。
- [x] **2.2** 更新 `src/event/chat/hybrid/spawn_resume.rs`：`spawn` / `resume` 接入进程池，复用路径 `session/new` 与 `session/load` 均设 10s 超时与自动降级独立进程；修复并发同 `agent_id` `resume` 去重与 `pool_cwd` 一致性。
- [x] **2.3** 更新 `src/event/chat/hybrid/mod.rs`：`shutdown_all_for_exit` 按 `Arc::as_ptr` 去重并行关闭，多会话共享客户端先并行有界 `session/close` 再关进程。

## Phase 3：全局 Idle LRU 淘汰与多窗格同步
- [x] **3.1** 新增 `MAX_IDLE_EXTERNAL_AGENTS = 4`、`ExternalRunHandle::{idle_seq, pool_cwd}` 与 `stream::enforce_idle_cap` / `enforce_idle_cap_with_limit`（带 `protect_id` 防同 tick 自淘汰）。
- [x] **3.2** 在 `handle_turn_finished`、`lifecycle::interrupt`、`handle_resume_ready` 接入 `enforce_idle_cap`，并将状态回投统一走 `broadcast_external_run_update`；完善 `ProcessExited` 结算与 `elicitation` 精准归属。

## Phase 4：Code Review 修复与测试验证
- [x] **4.1** 3 路并行只读 `explore` 全量评审并输出 [`review.md`](review.md)。
- [x] **4.2** 按 `P1` → `P2` → `P3` 完成全部审查项修复，并在 `src/event/chat/hybrid/tests/pool_and_lru.rs` 补充单飞并发、失败降级、共享进程崩溃广播、跨会话全局 LRU 与同 tick 防自淘汰回归测试。
- [x] **4.3** 执行 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 及受影响测试套件全绿验证。
