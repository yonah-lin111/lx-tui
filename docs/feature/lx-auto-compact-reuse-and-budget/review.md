# lx 自动压缩跨轮复用、动态摘要预算、分级阈值与单行卡片 — 代码审查报告

- 审查范围：`fc23d0b1..HEAD`（分支 `feat/lx-auto-compact-reuse-and-budget`，共 11 次提交，42 个文件）
- 审查方式：3 个并行只读 `explore` subagent 分域审查（Design A / Design B&C / Style A 卡片与文档）
- 基线核对：
  - 生产代码增量 diff 中 **0 处** `unwrap()` / `expect()` / `panic!` / `println!` / `eprintln!`；
  - 新增用户可见文案全部为英文，无中文泄漏；
  - `LxCompact::active()` / `LxCompact::rewindable()` 对 `ContextTrimmed` 与非 active `AutoInTurn` 安全跳过，不破坏现有 `/rewind` 与底栏边界；
  - 无新增数据库迁移（`SCHEMA_VERSION` 保持不变）。

---

## P0（阻塞级 — 0 项）

无 P0 缺陷。

---

## P1（高优先级 — 4 项）

### P1-1：Daemon 模式下三类 Style A 卡片与 `context_tokens`/`revision` 缺少实时 SSE 同步
- **关键点**：`src/daemon/protocol.rs`、`src/daemon/coordinator/engine.rs:1152,1345-1360`、`src/app/update/chat/daemon.rs:1148-1154`
- **错误原因**：`DaemonEvent` 未定义自动压缩/轻量清理通知事件；`engine.rs` 处理 `SubagentAutoCompact` 与 `MarkToolsContextCleared` 后仅更新无头状态与 SQLite，未向 SSE 广播。已附着的 TUI 在轮次运行中看不到 `Auto-compacted` / `Context trimmed`，且纯内存态的 `In-turn compacted` 在 Daemon 模式下永远不可见。
- **修复方案**：在 `DaemonEvent` 新增 `CompactNoticeUpdated`（携带 `session_id`、单条 `CompactNoticeSnapshot`、可选 `revision` 与 `clear_context_tokens`），在 `engine.rs` 广播，在 `app/update/chat/daemon.rs` 幂等 `upsert_in_order`、单调推进 `revision` 并清空 `context_tokens`。

### P1-2：`/rewind` 回填检查点时未裁剪已删除轮次的 `ContextTrimmed` / `AutoInTurn` 孤儿卡片
- **关键点**：`src/event/chat/rewind.rs:617-621`、`src/app/update/chat/compact.rs:405-436`
- **错误原因**：`rewind.rs:617` 调用 `set_compact_checkpoints`，该函数会无条件保留所有 `is_derived_or_ephemeral()` 卡片，导致被 `/rewind` 删掉的轮次对应的 `Context trimmed` / `In-turn compacted` 卡片悬空残留在消息列表。
- **修复方案**：`rewind.rs` 改为调用 `set_compact_checkpoints_with_trims(state, other, &view.checkpoints, derive_context_trimmed_views(&view.messages))`，彻底按回退后剩余消息重算。

### P1-3：`find_active_compact_by_operation` 未接入生产核对路径且校验字段不完整
- **关键点**：`src/db/chat/compact.rs:534-548`、`src/event/chat/subagent/settle.rs`
- **错误原因**：`find_active_compact_by_operation` 仅在单测中被调用，且只校验 `session_id`/`kind`/`active`，未校验 `base_checkpoint_id`/`start_sequence`/`end_sequence`/`summary_text`/`model_label`。
- **修复方案**：补齐 `find_active_compact_by_operation` 的完整身份字段校验（`expected_base` / `start_sequence` / `end_sequence` / `summary_text` / `model_label`），并在 `settle.rs` 幂等/重放核对分支接入，确保生产代码无死方法且校验严格一致。

### P1-4：`design.md` 与 `task.md` 状态头及内容滞后
- **关键点**：`docs/feature/lx-auto-compact-reuse-and-budget/design.md:3,19`、`docs/feature/lx-auto-compact-reuse-and-budget/task.md:3,15,219,235-236`
- **错误原因**：状态仍标为“待审核，未实施”，未记录新增的 Style A 单行折叠卡片设计（`Auto-compacted` / `In-turn compacted` / `Context trimmed`）以及桌面 DeepSeek（`deepseek-v4.1-flash`）实机验证数据。
- **修复方案**：更新两份文档的状态头、补充 Style A 卡片架构章节与 DeepSeek 实测数据及本次 Review 修复结论。

---

## P2（中优先级 — 9 项）

### P2-1：`on_compact_finished` 与 `on_compact_reverted` 静默抹除已有 `ContextTrimmed` / `AutoInTurn` 卡片
- **关键点**：`src/app/update/chat/compact.rs:164-170,336-342`
- **错误原因**：两处直接 `target.lx.compact.replace(views)`，未保留已有的派生/临时卡片，手动 `/compact` 或撤销后 `Context trimmed` 会瞬间消失、重载又重现。
- **修复方案**：抽取统一合并辅助函数，在 `on_compact_finished` / `on_compact_reverted` / `set_checkpoints` 中一致保留 `is_derived_or_ephemeral()` 卡片。

### P2-2：`cache_hit_streak` 在空闲超 TTL 后未立即清零
- **关键点**：`src/chat/agent_loop/auto_compact.rs:517-579`
- **错误原因**：`has_hot_cache_protection` 仅在判断时检查 `idle_elapsed_ms < idle_ttl_ms`，未清零 `cache_hit_streak`。若超时后 `idle_micro_compact` 因收益不足返回 `false`，下一步单次高命中就会直接恢复 `streak == 2`，违背 `design.md §7.3`“失效后首个有效样本只能记为 1”。
- **修复方案**：在 `govern_context_before_step` 检测到 `idle_expired` 时立即调用 `context.clear_cache_hit_evidence()`。

### P2-3：强制 `micro_compact` 抢在 `auto_compact_thrashing` 与 `last_failed_compact_tokens` 退避之前执行
- **关键点**：`src/chat/agent_loop/auto_compact.rs:683-730`
- **错误原因**：当 `P` 处于 `[T, H)` 且处于防抖熔断或软失败退避态时，仍先执行 `force_pressure_check = true` 的 `micro_compact`，打碎前缀缓存并清空当前轮 `read` 保护，随后 LLM 压缩却直接退避返回。
- **修复方案**：在非 `forced` 且非 `no_room` 时，将 `thrashing` 与 `last_failed_compact_tokens` 退避提前到强制 `micro_compact` 之前。

### P2-4：`truncate_oversized_unit_bounded` 对超长中文/emoji 单单元执行裸 `out.truncate(end)` 丢弃尾部与省略标记
- **关键点**：`src/chat/agent_loop/auto_compact.rs:1322-1347`
- **错误原因**：`approx_chars = byte_cap / 2` 假设每字符 ≤ 2 字节；遇到 3–4 字节中文/emoji 时结果超 `byte_cap`，回退到 `out.truncate(end)` 会直接切掉后 1/3 尾部与 `[N chars omitted ...]` 标记。
- **修复方案**：当 `out.len() > byte_cap` 时按实际字节比例缩减字符预算重新调用 `truncate_oversized_unit`，仅在 `byte_cap` 连标记都装不下时才兜底截断。

### P2-5：`is_reliable_context_overflow_code` 宽泛子串可能误判输出上限错误
- **关键点**：`src/chat/client/retry.rs:194-207`
- **错误原因**：`"exceeds the maximum number of tokens"` 与 `"token count exceeds the maximum"` 未排除 `max_tokens` / 输出上限语义，且包含内部错误码 `"context_limit_exceeded"`。
- **修复方案**：移除内部码与可能匹配输出上限的宽泛短语，仅保留明确指向输入/上下文窗口超限的供应商错误码与短语（并显式排除 `max_tokens` / `output` 上限报错）。

### P2-6：`settle.rs` 无 DB 时 `InTurn` 的 `ask_async` 清理不对称，且未防旧卡覆盖高 revision 窗格
- **关键点**：`src/event/chat/subagent/settle.rs:562-566,624-636`
- **错误原因**：`InTurn` 无 DB 时本地仍清 `ask_async` 但 `should_clear_async_asks` 为 `false`；窗格 `revision` 已高于 `updated_revision` 时仍盲写 `upsert_in_order`。
- **修复方案**：本地 `ask_async` 清理条件对齐为 `!is_completed_prefix && persisted_db`；仅当 `rev_u64 >= target.lx.chat.revision` 时向窗格写入正式检查点卡片。

### P2-7：`CompactNoticeView::from_record` 对 `0–0` 检查点的归类语义不够明确
- **关键点**：`src/app/state/lx/compact.rs:61-69`
- **错误原因**：仅以 `start_sequence > 0 || end_sequence > 0` 区分 `AutoCompletedPrefix` 与 `AutoInTurn`，若出现覆盖单条 `seq 0` 的正式自动检查点会被误标 `in-turn only`。
- **修复方案**：明确仅对 `record.is_auto() && record.start_sequence == 0 && record.end_sequence == 0 && !record.is_active()` 或子代理无序检查点归类为 `AutoInTurn`（正式 `CompletedPrefix` 至少覆盖一条 user+assistant 即 `end_sequence >= 1`，并在注释与测试中锁定）。

### P2-8：`derive_context_trimmed_views` 未过滤空 `model_output` 且 `MarkToolsContextCleared` 在事件循环同步全量读库
- **关键点**：`src/app/state/lx/compact.rs:263-268`、`src/event/chat/host.rs:680-687`
- **错误原因**：`model_output = Some("")` 会短路 `result_json` 导致估算归零；每次 Micro-Compact 在事件循环同步调用 `db.load_chat_session` 存在长会话卡顿风险。
- **修复方案**：`derive_context_trimmed_views` 对 `model_output` 增加 `.filter(|s| !s.is_empty())`；`host.rs` 改为直接从内存中 `pane.lx.chat.messages` 按 `call_ids` 构造 `ContextTrimmed` 卡片，消除事件循环同步全量读库。

### P2-9：`SystemCard::collapsible_sections` 在 `nodes` 为空时仍注册可点击区域
- **关键点**：`src/ui/main_content/lx/history/system_event.rs:110-145`
- **错误原因**：`let click = (rows > 0).then_some(...)` 未判断 `!nodes.is_empty()`，无展开内容时点击卡片无效但仍触发重算。
- **修复方案**：改为 `let click = (rows > 0 && !nodes.is_empty()).then_some(...)`。

---

## P3（低优先级 — 5 项）

### P3-1：`format_compact_tokens` 在 `999_500..=999_999` 输出 `"1000k"`
- **关键点**：`src/app/state/lx/compact.rs:229-241`
- **修复方案**：`tokens >= 999_500` 直接按 `M` 格式化。

### P3-2：`select_completed_prefix_plan` 对中文滚动摘要字节预留偏小
- **关键点**：`src/chat/agent_loop/auto_compact.rs:1167`
- **修复方案**：将 `MAX_SUMMARY_CHARS * 2` 调整为 `MAX_SUMMARY_CHARS * 4`（最坏 UTF-8 上界）。

### P3-3：`replace_mcp_snapshot` 仅按字节长度判断系统提示变更
- **关键点**：`src/chat/agent_loop/context.rs:767-778`
- **修复方案**：改为比较内容相等性（`prev_prompt.as_deref() != self.request.system_prompt.as_deref()`）。

### P3-4：`AutoCompletedPrefix` / `AutoInTurn` 当 `header_meta == Some("")` 时出现双分隔符
- **关键点**：`src/ui/main_content/lx/history/compact.rs:58-67,84-93`
- **修复方案**：统一 `.filter(|s| !s.is_empty())` 处理。

### P3-5：`settle.rs` 时间戳与 `db/chat/compact.rs` 幂等字段对齐
- **关键点**：`src/event/chat/subagent/settle.rs:644-646`、`src/db/chat/compact.rs:373-379`
- **修复方案**：`settle.rs` 改用 `crate::db::now_ms()`；`commit_completed_prefix_auto_compact` 幂等核对补齐 `existing.model_label == commit.model_label`。

---

## 第二轮 3 路并行代码审查与修复记录（2026-12-28，覆盖 `40fc6f55`–`fb1d4971` 及全分支交互）

### P0（阻断级 — 2 项，均已修复）
- **P0-1：`replay.rs` 并行批次时间戳判定在生产路径为死代码**（`src/event/chat/stream_start.rs`）
  - 原因：`view_map.rs` 置 `started_at_ms = 0` / `completed_at_ms = None`，`backfill_db_history_metadata` 未回填这两个字段。
  - 修复：在 `backfill_db_history_metadata` 回填 `started_at_ms` 与 `completed_at_ms`。
- **P0-2：`FrozenSystemTail` 在 Daemon 跨轮失效且冷启动 MCP 绕过冻结基线**（`src/app/state.rs`、`src/app/state/lx/chat.rs`、`src/event/chat/stream_start.rs`）
  - 原因：Daemon 空闲回收虚拟窗格销毁了窗格内 `frozen_system_tail`；首轮异步 `replace_mcp_snapshot` 改写了线缆 `system_prompt` 却未回写冻结基线，导致 Turn 1→2 缓存击穿。
  - 修复：将 `frozen_system_tails` 上移至 `AppState`（按 `session_id` 索引，64 条上限），首轮冷启动 `replace_mcp_snapshot` 后同步回写 `entry.mcp` 与 `last_announced_mcp`。

### P1（高优先级 — 5 项，均已修复）
- **P1-1：`AutoBeforeWrite` 兄弟重定位在 `begin_tool` 之前修改 `arguments_json`，破坏跨轮缓存**（`src/chat/agent_loop/mod.rs`、`src/chat/agent_loop/tool_batch.rs`）
  - 修复：先以原始参数完成 `begin_tool` 落库与取消检查，再仅对执行副本调用 `relocate_sibling_call_after_auto_switch`。
- **P1-2：`inspect_command` 重定位 JSON 键名错用 `"workdir"`**（`src/chat/agent_loop/cwd_switch.rs`）
  - 修复：拆分 `"inspect_command" => "cwd"`。
- **P1-3：`AutoInTurn` 卡片在轮次结束后重载时瞬时消失**（`src/app/update/chat/session.rs`、`src/app/update/chat/compact.rs`）
  - 修复：仅 `session_changed` 时重置 `compact`；`set_checkpoints_with_trims` 保留同会话非激活 `AutoInTurn` 卡片。
- **P1-4：同窗格切会话可能泄漏 `FrozenSystemTail`**
  - 修复：随 P0-2 按 `session_id` 索引天然隔离。
- **P1-5：`started_at_ms > prev_end` 会误拆同一步内超 4 并发或串行工具批次**（`src/chat/context/replay.rs`）
  - 修复：引入 `INTER_STEP_TOOL_GAP_MS = 250` 区分同一步毫秒级衔接与跨步 LLM RTT。

### P2（中优先级 — 7 项，均已修复）
- **P2-1**：`AutoBeforeWrite` 后缺省 `workdir`/`cwd`/`path` 静默偏移到 `new_cwd` → 执行副本缺省字段注入归一化 `old_cwd`。
- **P2-2**：`change_directory` 无条件清空 `auto_switched_cwd` 且遗漏 `change_directory`/`hybrid_agent`/`local_image` → 仅 `changed: true` 时清零并补齐重定位。
- **P2-3**：`MarkToolsContextCleared` SSE 广播缺子代理与 `ui_changed` 守卫且按时间戳模糊匹配 → 补齐守卫并按精确 ID `trim-{cleared_at_ms}` 匹配（`src/daemon/coordinator/engine.rs`）。
- **P2-4**：过期 `CompactNoticeUpdated` / `settle.rs` 可能复活已回滚检查点 → 严格按 `revision_ok` 丢弃过期更新（`src/app/update/chat/daemon.rs`、`src/event/chat/subagent/settle.rs`）。
- **P2-5**：`seed_known_paths_from_history` 未按 `display_step_indices()` 处理 `auto-cd` 顺序且盲播多目录 → 按显示逻辑序遍历并追踪 `auto_cd_prev_cwd` 与草稿期 `/cd`。
- **P2-6**：空未签名 `text` 分段误拆工具批次 → 仅非空或带签名时冲刷（`src/chat/context/replay.rs`）。
- **P2-7**：`resolve_frozen_system_tail` 漏报回退基线与 `Some→None` 清空 → 统一以 `live != next.last_announced_*` 判定并输出清理提示。

### P3（低优先级 — 5 项，均已修复）
- 窄屏 Style A 折叠卡严格 1 行省略截断（`src/ui/main_content/lx/history/system_event.rs`）；
- `estimate_suffix_plus_worst_summary_tokens` 对齐 `resolve_system_prompt()` 与 `tools_explicitly_disabled`（`src/chat/agent_loop/auto_compact.rs`）；
- `format_compact_tokens` 使用 `saturating_add(50_000)`（`src/app/state/lx/compact.rs`）；
- `clean_lexical_path` 折叠 `.`/`..` 组件（`src/chat/agent_loop/cwd_switch.rs`）；
- `change_directory` 提示词与工具描述补充 `inspect_command(cwd=...)`（`src/chat/prompt.rs`、`src/chat/tools/schema.rs`）。
