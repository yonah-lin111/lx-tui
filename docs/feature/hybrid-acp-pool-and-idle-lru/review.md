# Code Review 报告 — `hybrid-acp-pool-and-idle-lru` (`review.md`)

- **评审范围**：`git diff dev...HEAD`（ACP 客户端多会话分发与租约、`AcpClientPool` 共享进程池、`spawn_resume` 降级与退出去重回收、全局 `Idle` LRU 淘汰与测试）
- **评审方式**：3 路并行只读 `explore` 子代理分域全量审查
- **优先级说明**：`P0`（阻塞/崩溃/数据损坏）→ `P1`（高优先级：竞态/挂死/自淘汰/进程泄漏）→ `P2`（中优先级：多窗格同步/资源清理/隔离/测试缺口）→ `P3`（低优先级：边界打磨）

---

## P0（阻塞 / 崩溃 / 数据损坏）

无 P0 级问题。

---

## P1（高优先级）

### [P1-1] 子进程 stdout EOF 0–190ms 窗口期内 `is_alive()` 误报存活，且 `request()` 可能永久挂起 / `close_session_only` 干等 800ms
- **位置**：`src/chat/hybrid/acp/client/io.rs:125-169`、`src/chat/hybrid/acp/client.rs:481-499, 623-643`
- **错误原因**：`run_stdout_reader` 读到 EOF 后先调用 `fail_all_pending`，再轮询 `try_wait` 最多 190ms 才将 `exit_emitted` 置 `true` 且未清空 `write_tx`；窗口期内 `is_alive()` 仍为 `true`，导致进程池复用已死进程、`close_session_only` 干等 800ms 超时、以及 `request()` 在 `fail_all_pending` 后插入 `pending` 永久阻塞。
- **修复计划**：增加 `stdout_closed: Arc<AtomicBool>`，EOF 瞬间即置 `true` 并清空 `ctx.write_tx`（先于 `fail_all_pending`）；`is_alive()` 校验 `!stdout_closed && !tx.is_closed()`；`request()` 插入 `pending` 后复查 `stdout_closed`。
- **状态**：已修复

### [P1-2] 共享 `Arc<AcpClient>` 上并发调用 `shutdown()` 缺乏串行化，可能截断优雅关闭或提前返回
- **位置**：`src/chat/hybrid/acp/client.rs:507-582`
- **错误原因**：后台 `release_session` 与退出 `shutdown_all_for_exit` 并发调用 `client.shutdown()` 时，后者可能直接置空 `write_tx` 截断前者的 `session/close`，或在 `reader_tasks` 回收完成前提前返回。
- **修复计划**：为 `AcpClient` 增加 `shutdown_lock: AsyncMutex<()>` 串行化整个 `shutdown()` 过程。
- **状态**：已修复

### [P1-3] `ElicitationAsked` / `PermissionAsked` 缺失 `sessionId` 时在池化客户端上会被无条件自动取消
- **位置**：`src/chat/hybrid/acp/client/io.rs:245-259, 291-308, 334-351`
- **错误原因**：池化客户端的默认 `fallback` 接收端已丢弃；当反向请求未携带 `sessionId` 时 `session_routers.get("")` 未命中，回退 `fallback.send()` 恒失败并直接回传 `Cancel`/`Cancelled`。
- **修复计划**：在 `send_routed_event` / `dispatch_session_event` 中，当 `session_id.is_empty()` 且 `session_routers.len() == 1` 时路由至该唯一已注册会话。
- **状态**：已修复

### [P1-4] `prepare_resumed_acp_session` 复用池化客户端调用 `session_load_with_config` 缺少超时保护
- **位置**：`src/event/chat/hybrid/spawn_resume.rs:616-620`
- **错误原因**：与 `prepare_new_acp_session` 不同，`prepare_resumed_acp_session` 在 `reused == true` 时未对 `session_load_with_config` 施加 10s 超时，若远端不支持多会话并挂起请求，后台任务将永久卡死并占用租约。
- **修复计划**：为 `reused == true` 的 `session_load_with_config` 增加 10s `tokio::time::timeout`，超时自动触发独立进程降级。
- **状态**：已修复

### [P1-5] `AcpClientPool::acquire` 持槽锁跨过 15s `spawn`，退出时 `drain_all_clients` 用 `try_lock` 会漏杀在途进程
- **位置**：`src/event/chat/hybrid/pool.rs:50-63, 121-137`、`src/event/chat/hybrid/mod.rs:563-567`
- **错误原因**：退出时若后台任务正持槽锁执行 `AcpClient::spawn`，`drain_all_clients` 的 `try_lock()` 跳过该槽位，新进程创建后无人收割。
- **修复计划**：为 `AcpClientPool` 增加 `closed: Arc<AtomicBool>`；`drain_all_clients()` 置位 `closed = true`，`acquire` 在 `spawn` 完成后入槽前复检 `closed`，若已关闭立即 `client.shutdown(None).await` 并返回错误。
- **状态**：已修复

### [P1-6] `resume` 回退 `base_cwd` 时 `cwd_path` 与 `handle.cwd` 不一致，触发池槽锁绕过与 `use-after-shutdown` 竞态
- **位置**：`src/event/chat/hybrid/spawn_resume.rs:545-556, 720-762, 806`、`src/event/chat/hybrid/pool.rs:88-117`
- **错误原因**：`acquire` 用回退后的 `cwd_path` 入槽，但释放时传入旧 `record.cwd`，查不到槽位而绕过 `slot.lock().await`，可能并发关闭刚被其他任务复用的共享进程。
- **修复计划**：在 `ResumeReadyPayload` 与 `ExternalRunHandle` 携带实际入池路径 `pool_cwd: PathBuf`，确保 `acquire` 与 `release_session` 使用完全一致的池键。
- **状态**：已修复

### [P1-7] 同一个 `agent_id` 并发 `resume` 缺少去重，后发 `ResumeReady` 会把先发已存活会话直接关闭
- **位置**：`src/event/chat/hybrid/spawn_resume.rs:474-491, 563-570, 737-745`
- **错误原因**：`resume` 未拦截已在 `pending_resumes` 中的同 `agent_id`；第二次 `ResumeReady` 走 `shutdown_prepared_quietly` 会对共享进程上的同一 `acp_session_id` 调用 `close_session_only`，杀死已恢复的会话。
- **修复计划**：`resume` 入口检测 `pending_resumes.contains_key(&record.agent_id)` 返回 `ERR_BUSY`；且 `handle_resume_ready` 命中已存活同客户端同会话时仅释放多余租约而不调用 `close_session_only`。
- **状态**：已修复

### [P1-8] `enforce_idle_cap` 在同时钟 tick / 同毫秒下可能当场淘汰刚刚完成/打断/恢复的句柄
- **位置**：`src/event/chat/hybrid/stream.rs:651`、`spawn_resume.rs:826-830, 870`、`lifecycle.rs:272-273, 312`
- **错误原因**：`handle_resume_ready` 沿用历史 `record.updated_at_ms` 作为 `last_active_at_ms`，当 `Instant::now()` 同 tick 碰撞时会被排在最前当场自淘汰，同时仍回执 `Resumed { status: "idle" }`。
- **修复计划**：为 `ExternalRunHandle` 增加单调递增 `idle_seq: u64`，LRU 按 `(idle_since, idle_seq, agent_id)` 排序，并向 `enforce_idle_cap` 传入 `protect_id: Option<&str>`（`max_idle >= 1` 时保护当前刚转入 `Idle` 的句柄）。
- **状态**：已修复

---

## P2（中优先级）

### [P2-1] `io.rs` EOF 收割子进程后未写回 `reaped_exit_code`，与 `shutdown()` 竞态时丢失退出码
- **位置**：`src/chat/hybrid/acp/client/io.rs:135-144`
- **错误原因**：`try_wait` 收割退出码后只写入局部变量，未同步回写 `ctx.reaped_exit_code`，若并发进入 `shutdown()` 会发出 `exit_code: None`。
- **修复计划**：在 `io.rs` 收割成功时同步写入 `ctx.reaped_exit_code`。
- **状态**：已修复

### [P2-2] `dispatch_elicitation_completed` 无差别广播导致同进程无关兄弟会话污染 transcript
- **位置**：`src/chat/hybrid/acp/client/io.rs:197-216`、`src/event/chat/hybrid/elicitation.rs:233-249`
- **错误原因**：`handle_elicitation_completed` 未校验当前 `agent_id` 是否持有该 `elicitation_id` 即向 transcript 追加授权完成 Notice。
- **修复计划**：`handle_elicitation_completed` 仅在确实匹配并移除了本 `agent_id` 对应的挂起 `url_elicitations` 时才写入 Notice。
- **状态**：已修复

### [P2-3] `close_session_only` 未中止该会话挂起的权限/提问协程，且已多路复用客户端未命中路由仍回退 `fallback`
- **位置**：`src/chat/hybrid/acp/client.rs:488-499`、`src/chat/hybrid/acp/client/io.rs:173-194, 245-259, 312-363`
- **错误原因**：`close_session_only` 未触发单会话取消信号，挂起的权限/提问回复协程不会立即回传 `Cancelled`；且未命中 `session_id` 时仍可能串入 `fallback`。
- **修复计划**：路由项保存 `(tx, watch::Sender<bool>)` 并在 `unregister_session` 时触发取消；`multiplexed` 客户端不再将未命中事件回退到 `fallback`。
- **状态**：已修复

### [P2-4] 非池化 `dedicated` 客户端释放时仍阻塞等待池槽锁、`slots` 空槽永不清理、`pool_key` 同步调 `std::fs::canonicalize`
- **位置**：`src/event/chat/hybrid/pool.rs:48, 88-117, 139-153`
- **错误原因**：非池化客户端按 key 获取池槽锁会被同 key 15s `spawn` 阻塞；清空 `*guard = None` 后未从 `slots` 移除空键；异步任务直接调用同步 `std::fs::canonicalize`。
- **修复计划**：`AcpClient` 增加 `pooled: AtomicBool`，非池化客户端跳过槽锁；空槽无等待者时（`Arc::strong_count == 2`）从 `slots` 删除；`pool_key` 改用 `tokio::fs::canonicalize`。
- **状态**：已修复

### [P2-5] `shutdown_all_for_exit` 对多会话共享客户端跳过 `session/close`
- **位置**：`src/event/chat/hybrid/mod.rs:638-646`
- **错误原因**：`sids.len() > 1` 时只发 `session_cancel` 未发 `session_close`，与单会话行为不一致。
- **修复计划**：多会话共享客户端先发全部 `session_cancel`，再在 800ms 总超时内并发调用所有会话 `session_close`，最后 `client.shutdown(None).await`。
- **状态**：已修复

### [P2-6] 状态回投未广播共享同一会话的其他窗格，及 `ProcessExited` 结算细节问题
- **位置**：`src/event/chat/hybrid/stream.rs:62-86, 340-361`、`src/event/chat/hybrid/lifecycle.rs:310-311`
- **错误原因**：`handle_turn_finished` / `interrupt` / `ProcessExited` 仅更新 `parent_pane`；`ProcessExited` 中历史 `interrupted_by_user` 可能掩盖 `Idle` 后的崩溃，且未对 `Running` 句柄封口 `Thought` / `last_report`。
- **修复计划**：统一通过 `broadcast_external_run_update` 广播；`ProcessExited` 仅在 `Running && interrupted_by_user` 时判为 `Interrupted` 并对 `Running` 句柄封口 `Thought` 与 `last_report`。
- **状态**：已修复

### [P2-7] 并发单飞、降级独立进程、共享进程崩溃广播与跨会话全局 LRU 测试覆盖缺口
- **位置**：`src/event/chat/hybrid/tests/pool_and_lru.rs`
- **错误原因**：当前仅覆盖串行复用与单会话 LRU。
- **修复计划**：补齐并发多路 `spawn` 单飞、复用失败降级独立进程、共享进程崩溃广播全部兄弟会话、以及跨 2 个父会话的全局 Idle LRU 测试。
- **状态**：已修复

---

## P3（低优先级）

### [P3-1] `register_session` 统一 `trim()` 并在 `!is_alive()` 时拒绝注册
- **位置**：`src/chat/hybrid/acp/client.rs:431-444`
- **错误原因**：未做 `trim()` 与存活校验，进程已退出后仍可写入死路由项。
- **修复计划**：对 `session_id` 做 `trim()` 并在 `!self.is_alive()` 或空串时返回 `false` 拒绝注册。
- **状态**：已修复

### [P3-2] `shutdown_all_for_exit` 统计计数覆盖仅存于池中的孤立客户端
- **位置**：`src/event/chat/hybrid/mod.rs:562-567, 667`
- **错误原因**：当 `handles` 为空但 `pool_clients` 非空时返回 `0`。
- **修复计划**：返回 `count.max(sessions_by_client.len())` 准确反映实际回收数量。
- **状态**：已修复
