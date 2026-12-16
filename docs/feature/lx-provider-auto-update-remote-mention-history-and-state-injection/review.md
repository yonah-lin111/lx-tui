# Code Review — `feat/provider-remote-history-state` vs `dev`

> **审查范围**：分支 `feat/provider-remote-history-state` 相对 `dev` 的全部提交（内置 Provider 自动刷新与推理等级、`@` Remote 引用与 DB v53、Report 提示词历史去污、Preview/Subagent/External 状态注入与 DB v54、`◆ Context injected` 卡片与时间线去重、`RecapRunning` 动画、`<turn_aborted>` 在途工具名清单与 Daemon 实时同步）。  
> **合并状态**：全部 P0–P2 修复已完成验证并合并至 `dev`。  
> **审查方式**：3 路并行只读 `explore` subagent 分域核查（Area 1：AI 目录/Remote/历史；Area 2：状态注入/DB v54/Daemon；Area 3：UI 历史/卡片/缓存/时间线）。  
> **全局规范核查**：生产代码无新增 `unwrap()`/`expect()`；TUI 与模型提示词无中文文案泄漏；`@` Remote 引用、DB v53、Report 提示词历史修复与 `RecapRunning` 动画均未发现缺陷。

---

## P0（高优先级 — 数据一致性与核心链路丢失）

### P0-1：`/rewind` 后未将 `standalone_context_injections` 重载到 `AppState`
- **关键位置**：`src/db/service.rs:37-49`、`src/db/service/chat.rs:182-214`、`src/event/chat/rewind.rs:581-631`、`src/app/update/chat/rewind.rs:645-708`
- **错误原因**：`Database::commit_rewind` 已通过 `delete_context_injections_from_sequence` 清理了 DB 中 `sequence >= target_sequence` 的独立注入记录，但 `RewindView` 缺少 `standalone_context_injections` 字段，`load_rewind_view` 未查询该表，`on_session_reloaded` 也未更新或清空 `target.lx.chat.standalone_context_injections`。导致撤销对话后，已删除的 `◆ Context injected` 卡片继续残留在内存中并干扰去重。
- **修复方案**：在 `RewindView` 新增 `standalone_context_injections`，`load_rewind_view` 同步加载，在 `event/chat/rewind.rs` 与 `on_session_reloaded` 回填到 `target.lx.chat.standalone_context_injections`。

### P0-2：Daemon 模式下轮末（`ChatNetEvent::Finished`）遗漏刷出 `pending_mid_turn_injections` 与 SSE 广播
- **关键位置**：`src/daemon/coordinator/engine.rs:579-648`（对比本地路径 `src/event/chat/mod.rs:1132-1172`）
- **错误原因**：Daemon 无头引擎处理 `ChatNetEvent::Finished` 时直接调用 `update::on_stream_finished` 与 `coordinator.settle_run_with_stats`，未检出本轮 `seen_cancelled_previews` 增量，也未 `drain_mid_turn_state_update_xml` 落盘为独立卡片或广播 `StandaloneContextInjectionUpserted`。下一轮 `stream_start.rs` 会直接 `remove` 队列导致该状态卡片静默丢失。
- **修复方案**：抽出共享的轮末刷出函数，在 `engine.rs` 的 `ChatNetEvent::Finished` 中调用并在落盘后通过 `coordinator.emit_standalone_context_injection(...)` 广播给所有客户端。

### P0-3：`/fork` 未复制 `agent_context_injection` 记录
- **关键位置**：`src/db/chat/fork.rs:268-358`、`src/db/chat/fork/rows.rs`
- **错误原因**：`copy_fork_rows` 复制了消息、parts、tools、attachments、recaps、checkpoints 与各类 switches，但遗漏了 `agent_context_injection`（既未按 `message_ids` 映射复制轮中内联记录，也未按 `sequence < boundary` 复制独立时间线记录）。`/fork` 后的新会话会丢失全部历史 `◆ Context injected` 卡片。
- **修复方案**：在 `src/db/chat/fork/rows.rs` 新增 `copy_context_injections`，在 `copy_fork_rows` 中同步复制边界内的内联与独立记录（分配新 `ctxinj-*` ID）。

---

## P1（中高优先级 — 去重准确性、时间线顺序与并发安全）

### P1-1：混合新旧事件时 `snapshot.rs` 重复渲染已展示事件，且 `StandaloneContextInjection` 未参与去重
- **关键位置**：`src/ui/main_content/lx/history/timeline.rs:165-202`、`src/ui/main_content/lx/history/snapshot.rs:440-448`、`src/ui/main_content/lx/history/context_injection.rs`
- **错误原因**：
  1. 当用户消息 `turn_context` 同时包含「更早轮中/独立卡片已展示过的事件」与「新事件」时，`timeline.rs` 的 `has_unannounced_sections` 返回 `true`，而 `snapshot.rs` 直接调用 `collect_sections(message)` 全量渲染，把已展示过的旧分组/旧行又画了一遍。
  2. `StandaloneContextInjection` 分支未检查 `announced_events`，若同一事件已被前序内联卡片展示过，独立卡片仍会重复出现。
- **修复方案**：在 `context_injection.rs` 提供 `filter_unannounced_sections(raw, &announced)`，逐行过滤已展示过的事件键；`timeline.rs` 与 `snapshot.rs` 共用按时间线累计的 `announced_events`，两者均只渲染真正未展示过的事件行。

### P1-2：`timeline.rs` 连续合并系统条目时 `blocked` 列表遗漏 `next_standalone_inj`
- **关键位置**：`src/ui/main_content/lx/history/timeline.rs:209-365`
- **错误原因**：`Notices`、`ModelSwitch`、`PermissionSwitch`、`CwdSwitch`、`HookGroup` 的连续合并 `blocked` 列表缺少 `next_standalone_inj`。当两条同类系统条目之间按 `sequence` 夹着一条 `StandaloneContextInjection` 时，前后两条会被误合并，导致独立注入卡片被延后到合并组之后，破坏真实时间顺序。
- **修复方案**：在 5 处 `blocked` 数组中补入 `next_standalone_inj`。

### P1-3：Daemon `background.rs` 广播 `StandaloneContextInjectionUpserted` 误读旧 `.last()` 或错绑 `root_pane`
- **关键位置**：`src/daemon/coordinator/engine/background.rs:32-95`
- **错误原因**：`StopExternal` / `StopSubagents` 无条件读取 `bound_pane.unwrap_or(root_pane)` 的 `standalone_context_injections.last()` 并广播：若主轮正在运行，本次操作其实排入了 `pending_mid_turn_injections` 并未写新卡，读 `.last()` 会误重发旧卡片；若 `bound_pane` 为 `None` 且 `root_pane` 绑定了其他会话，还会错读别的会话。
- **修复方案**：仅在目标窗格绑定了同一 `session_id` 且本次操作确实新增/更新了 `standalone_context_injections`（对比调用前后的 `(id, sequence, content)`）时才调用 `coordinator.emit_standalone_context_injection`。

### P1-4：手动刷新与 5 分钟后台刷新存在并发读写文件竞态
- **关键位置**：`src/event/chat/connect.rs:174-212`
- **错误原因**：`tasks.catalog_refreshing` 使用 `AtomicBool`，当后台刷新正在进行时触发手动刷新（`pane.is_some()`），不会阻塞等待而是直接并发启动第二个 `refresh_models` 任务，两者同时读写 `models_catalog_cache.json` 与 `connect.json` 存在覆盖竞态。
- **修复方案**：改用 `Arc<tokio::sync::Mutex<()>>`：后台刷新（`pane.is_none()`）用 `try_lock_owned()` 跳过重叠；手动刷新（`pane.is_some()`）在异步任务内 `lock_owned().await` 严格串行排队。

### P1-5：`connect.json` 在 `/models` 全失败时写入回退目录却返回 `Err`，导致内存与磁盘失步
- **关键位置**：`src/config/ai/catalog_refresh.rs:599-646`
- **错误原因**：内置预设探测 `/models` 失败时，仍合并 `default_models_for_preset` 并落盘 `connect.json`（`connect_changed = true`），但因 `total == 0` 最终返回 `Err(error)`，导致 `connect.rs` 发 `ModelsRefreshFailed` 而不重载内存 `state.models`。
- **修复方案**：当 `total == 0 && (connect_changed || custom_changed)` 时视为基于云端/内置目录完成了回退同步并返回 `Ok((updated_count, true))`（静默记录 `/models` 探测告警日志），保证内存与落盘状态一致。

---

## P2（低优先级 — 防御性边界与缓存效率）

### P2-1：`session.rs::on_session_loaded_full` 未显式清理 `standalone_context_injections`
- **关键位置**：`src/app/update/chat/session.rs:480-545`
- **错误原因**：重置会话展示态时重置了 `messages`/`notices`/`compact` 等字段但未调用 `target.lx.chat.standalone_context_injections.clear()`，直接调用该函数的路径可能跨会话残留旧卡片。
- **修复方案**：在 `on_session_loaded_full` 中显式清空 `target.lx.chat.standalone_context_injections`。

### P2-2：`merge_catalog_for_builtin_preset` 对非目录 `/models` 发现项未保留旧元数据
- **关键位置**：`src/config/ai/verify.rs:139-147`
- **错误原因**：`/models` 返回但不在 `catalog` 中的模型无条件写入 `fallback_model_for_discovered`，忽略了 `previous.get(&item.id)` 中已保存的自定义 `limit`/`pricing`/`variants`。
- **修复方案**：优先保留 `previous.get(&item.id)`（仅补齐缺失 `name`/`transport`），无旧记录时再回退 `fallback_model_for_discovered`。

### P2-3：`200 unchanged` 早退未持久化轮换后的 `etag` / `source`
- **关键位置**：`src/config/ai/catalog_refresh.rs:429-435`
- **错误原因**：当模型内容一致但服务端轮换了 `ETag` 或切换了回退源 `source` 时直接早退未调用 `save_cache`，导致后续刷新持续无法命中 `304`。
- **修复方案**：在 `existing.etag != etag || existing.source.as_deref() != Some(url)` 时仍静默落盘 `next_cache`，同时保持返回 `(count, false)` 不触发无意义的 UI 刷新。

---

## 修复追踪

- [x] P0-1：`/rewind` 重载 `standalone_context_injections`
- [x] P0-2：Daemon `ChatNetEvent::Finished` 轮末刷出独立卡片与广播
- [x] P0-3：`/fork` 复制 `agent_context_injection` 记录（含单测）
- [x] P1-1：`snapshot.rs` 与 `StandaloneContextInjection` 逐行事件去重（含单测）
- [x] P1-2：`timeline.rs` 5 处 `blocked` 补入 `next_standalone_inj`
- [x] P1-3：`background.rs` 广播精确校验本次变更与会话归属
- [x] P1-4：`connect.rs` `Arc<tokio::sync::Mutex<()>>` 串行化手动/后台目录刷新
- [x] P1-5：`catalog_refresh.rs` 回退落盘与内存状态同步一致
- [x] P2-1：`session.rs::on_session_loaded_full` 显式清理 `standalone_context_injections`
- [x] P2-2：`verify.rs::merge_catalog_for_builtin_preset` 保留非目录发现项旧元数据
- [x] P2-3：`catalog_refresh.rs` `200 unchanged` 时持久化更新后的 `etag`/`source`
