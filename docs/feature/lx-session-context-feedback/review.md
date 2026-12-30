# `lx-session-context-feedback` 代码与文档审查报告

审查基线：`4db4a764` → 当前工作区（`feat/lx-session-context-feedback`，含已提交 P1–P6 与未提交补充改动）。
审查方式：3 个只读 `explorer` subagent 分维度并行审查 + 主会话源码逐项复核（已剔除误报）。

## 总览

| 级别 | 数量 | 摘要 |
|---|---|---|
| P0 | 0 | 无阻断级缺陷（生产代码无 `unwrap()`/`expect()`、`ui/` 无写状态或 IO、无隐私数据泄漏、测试均在外部文件） |
| P1 | 2 | 200 流错误路径丢失否决头/协议错误被 `x-should-retry: true` 误升级；`Automation`/`AiWeb` 状态刷新残留上下文 Tooltip |
| P2 | 5 | 重载/`/rewind` 估算映射同步缺口；旧会话压缩反推估算被 `refresh_status` 冒充实测 `Input`；daemon `ContextUsageUpdated` 缺 `generation` 过滤；`status_context_rect` 缺显式 `uses_local_chat()` 门控；同 `batch_id` 冲突锚点未拦截 |
| P3 | 2 | 检查点排序与等价比较键不一致；`design.md`/`task.md` 滞后于补充需求实现 |

---

## P0（阻断级）

无。

---

## P1（高优先级）

### P1.1 200 流建立后的错误路径丢失 `x-should-retry: false` / `Retry-After`，且协议解码错误可能被 `x-should-retry: true` 误升级

- **关键点**：`src/chat/client/mod.rs:724-763, 827-926`、`src/chat/client/retry.rs:75-91`
- **错误原因**：
  1. 200 流建立后虽然已把响应头 `x-should-retry` / `Retry-After` 提取到 `stream_base_meta`，但读流失败（`740`）、空闲超时（`761`）、未闭合工具输入（`900`）与 EOF 无完成信号（`926`）均直接返回 `AttemptMeta::default()`，导致服务端显式 `x-should-retry: false` 否决与 `Retry-After` 退避提示全部丢失。
  2. `decode_frame` 返回非错误帧协议错误（如畸形 JSON，此时 `decoder.stream_failure() == None`）时，仍调用 `collect_stream_meta` 透传了 `stream_base_meta.should_retry_header`；在 `retry.rs:85-87` 落入 `if let Some(explicit) = meta.should_retry_header { return explicit; }`，使 200 响应携带 `x-should-retry: true` 时将原本不可重试的协议错误误升级为可重试，违背“200 响应头仅作否决/退避，不得单独升级未知或协议错误”的原则。
- **修复方向**：
  - 构造 `stream_base_meta` 时只保留否决头 `should_retry_header: (should_retry == Some(false)).then_some(false)` 与 `retry_after`（不再让 200 响应头的 `true` 升级任何流内未知/协议错误）。
  - 读流失败、空闲超时、未闭合工具输入与 EOF 无完成信号路径统一透传 `stream_base_meta`（`open_tool_input` 按实际状态设置）。

### P1.2 切换至 `Automation` 或 `AiWeb` 时未清理残留的 `LxContext` Tooltip

- **关键点**：`src/app/update/chat/loading.rs:25-54`
- **错误原因**：
  1. `refresh_lx_status` 在 `is_automation` 分支直接 `return`，跳过末尾 `clear_pane_context_tooltip(state, pane)`。
  2. 非 Automation 路径在 `web::apply_ai_web_status` 清空 `input_tokens` **之前**（第 38 行）采样 `context_hidden`，导致切到 `AiWeb` 时 `context_hidden` 为 `false`，未及时清理悬停状态。
- **修复方向**：
  - `Automation` 分支调用 `super::clear_pane_context_tooltip(state, pane)` 后再返回。
  - 将 `context_hidden = target.lx.chat.status.input_tokens.is_none()` 移至 `web::apply_ai_web_status` 之后采样。

---

## P2（中优先级）

### P2.1 会话重载与 `/rewind` 对 `message_context_estimates` 同步存在双向缺口

- **关键点**：`src/app/update/chat/session.rs:640-647`、`src/app/update/chat/rewind.rs:647-686`
- **错误原因**：
  1. `session.rs` 全量用 DB 消息的 `context_input_estimate` 覆盖 `message_context_estimates`。若轮次进行中触发 reconcile，当前正在流式输出的 assistant 尚未落库（DB 中为 `NULL`），内存估算会被清空，导致封口时落库为 `NULL`。
  2. `rewind.rs` 的 `on_session_reloaded` 替换 `messages` 后未按剩余消息重建 `message_context_estimates`，也未清理 `pending_step_estimate` 与旧 `context_usage`，导致被撤销消息的估算残留并在后续重算中串用。
- **修复方向**：
  - `session.rs` 重建映射时，若存在在途 streaming assistant 且 DB 行尚未带估算，保留其内存估算。
  - `rewind.rs` 按剩余 `messages` 重建 `message_context_estimates`，并清空 `pending_step_estimate` 与旧 `context_usage` 后再执行 `recompute_context_tokens`。

### P2.2 旧会话压缩后反推基线被 `refresh_status` 冒充为实测 `Input`

- **关键点**：`src/app/state/lx/chat/usage.rs:170-182, 361-368`、`src/app/state/lx/chat.rs`
- **错误原因**：
  旧消息无 `context_input_estimate_json` 时，压缩后反推基线分支将 `context_tokens = Some(total)` 且 `context_usage = ContextUsageView::default()`；但 `refresh_status` 见到 `context_tokens.is_some()` 且 `context_usage` 无实测/估算时，自动合成 `ContextUsageView { input: Some(total), output: None, estimate: None }`，使 Tooltip 将反推估算显示为 `Input: 18.9k` 冒充服务端实测，违背设计 §5.1“未知不冒充实测”。
- **修复方向**：
  - `LxChat` 记录 `context_is_estimated: bool`（压缩后估算置 `true`，实测 usage 或边界后真实消息置 `false`）。
  - `refresh_status` 在 `context_is_estimated == true` 时保留 `self.context_usage`（`input: None, output: None`），Tooltip 展示 `Context` 总量与 `Input: — · Output: —`，不冒充实测。

### P2.3 Daemon `ContextUsageUpdated` 忽略 `generation` 校验

- **关键点**：`src/app/update/chat/daemon.rs:941-965`
- **错误原因**：
  处理 `DaemonEvent::ContextUsageUpdated` 时直接用 `..` 忽略了事件中的 `generation`，未与窗格当前活跃 `RequestState` 的 `generation` 比较，乱序/迟到的旧 generation 事件可能覆盖新轮次的上下文占用与估算。
- **修复方向**：
  - 对绑定到 `session_id` 的每个窗格，若当前 `request` 持有更高 `generation`（`current_gen > event_generation`），跳过更新。

### P2.4 `status_context_rect` 缺少显式 `uses_local_chat()` 门控

- **关键点**：`src/ui/main_content/lx/status.rs:560-577`
- **错误原因**：
  仅排除 `LxEntry::Automation`、`lx.task` 与 session ID 前缀，未直接拦截 `LxEntry::AiWeb`（间接依赖 `apply_ai_web_status` 清空 `input_tokens`）。
- **修复方向**：
  - 入口条件增加 `!lx.entry.uses_local_chat()` 直接返回 `None`。

### P2.5 `derive_context_trimmed_views` 未校验同 `batch_id` 锚点一致性

- **关键点**：`src/app/state/lx/compact.rs:317-335`
- **错误原因**：
  按 `batch_id` 分组时仅更新最早时间并追加工具，未校验同批多行的 `assistant_id / before_position / ordinal / left_call_id` 是否一致；损坏或误写的跨批行会被静默合并到首个锚点。
- **修复方向**：
  - 合并同 `batch_id` 时若检测到锚点字段不一致，标记该批冲突并整批丢弃（不静默沿用损坏锚点）。

---

## P3（低优先级）

### P3.1 检查点列表排序键与 `LxCompact::replace` 不一致

- **关键点**：`src/app/update/chat/compact.rs:409-415, 468-475` vs `src/app/state/lx/compact.rs`
- **错误原因**：
  `merge_with_preserved_ephemeral` 与 `set_checkpoints_with_trims` 仅按 `(sequence, created_at_ms, id)` 排序，而 `LxCompact::replace` 按 `(sequence, trim_anchor.before_position, trim_anchor.ordinal, created_at_ms, id)` 排序；同 `sequence` 存在多个锚定 trim 时，`target.lx.compact.checkpoints == views` 恒为 `false`，触发多余重算与脏标记。
- **修复方向**：
  - 暴露 `LxCompact::sort_notices(&mut Vec<CompactNoticeView>)`，上述两处在比较前统一调用。

### P3.2 Feature 文档滞后于补充需求与修复

- **关键点**：`docs/feature/lx-session-context-feedback/{design.md,task.md}`
- **错误原因**：
  近期补充实现的四项能力（Tooltip 主会话累计缓存命中率 & 四类压缩次数、`/compact` 后上下文估算与旧会话基线反推、`ResponseFinished` 后尾帧 `Usage` 估算绑定、以及本次 Review P1–P3 修复）尚未回填到 `design.md` 与 `task.md`。
- **修复方向**：
  - 同步更新 `design.md`（状态、§3 交互示意、§5.2/§5.3 语义与降级链）与 `task.md`（补充需求与 Review 修复清单）。

---

## 复核剔除项（非 Bug，已记录避免误改）

- `infer_legacy_baseline_tokens` 扣除首条 assistant 的 `Tool` 步骤：`agent_message.input_tokens` 记录的是该轮**最后一次** LLM 请求的实测输入，多步工具轮次中该输入确实包含本轮已执行的工具调用与工具结果；因此扣除 `first` 的 `Tool` 步骤符合真实请求构成，不构成缺陷。
- `compaction_counts` 包含临时态 `AutoInTurn`：经用户确认四类细分（`Trimmed / Auto / In-turn / Manual`），并在文档与回复中显式注明 `In-turn` 未持久化。
