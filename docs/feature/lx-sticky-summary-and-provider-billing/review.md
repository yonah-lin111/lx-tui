# Code Review: lx 四视图统一双层置顶、主流内置供应商精简与 `opencode-v2` 完整计费

> 审查范围：`feat/lx-sticky-summary-and-provider-billing`（`3b8f7ca2..HEAD`）
> 审查方式：三路并行只读 `explore` 子代理对照 `design.md`、`task.md` 与 `AGENTS.md` 逐文件对抗审查
> 状态：**全部 P0–P3 已修复验证并合并至 `dev` 分支**（2026-12-05）

---

## P0（阻断级功能缺陷）

### P0-1：BTW 增量分发在校验归属前向所有窗格累加 `StepCost`，导致跨窗格费用污染
- **位置**：`src/app/update/chat/btw/events.rs:357-369`
- **关键点**：多窗格同时打开不同会话时，BTW 请求产生的费用会污染其他无关会话的底部状态栏费用。
- **错误原因**：`on_delta` 遍历 `for pane in state.all_pane_ids()` 时，在检查当前窗格是否拥有 `child_session_id`（`target.lx.btw.thread_by_child_session_mut(child_session_id)`）**之前**，就无条件执行 `target.lx.chat.add_session_cost_usd(*cost)`；排在目标窗格之前的无关窗格都会被累加该 BTW 费用。
- **修复方案**：先通过 `target.lx.btw.thread_by_child_session_mut(child_session_id)` 确认归属后再累加 `StepCost`，并在归属窗格（以及打开同一主 `session_id` 的所有窗格）同步更新费用与重绘标记。

---

## P1（重要缺陷 / 状态不同步 / 实机显示损坏）

### P1-1：存量 `ai.json` 的 `defaultModel` 指向已移除内置预设时，`load_ai` 硬报错瘫痪 Web 设置页、模型刷新与 OAuth 回调
- **位置**：`src/config/ai/mod.rs:766-803`（连带影响 `settings/service/models/{mod,connect}.rs`、`catalog_refresh.rs:396`、`settings/service/{handlers,home}.rs`）
- **关键点**：老用户升级后若曾把已裁剪的 193 家内置预设设为 `defaultModel`，虽然 TUI 运行时 `load_custom_for_runtime` 做了降级清理，但 Web API 与刷新路径仍全部 500 报错。
- **错误原因**：`parse_ai_with_connect` 仅经 `sanitize_optional_selections_with_connect` 清理悬空的 `title_summary` / `recap_summary`，对悬空 `default_model` 直接返回 `Err(AiConfigError::Invalid)`。
- **修复方案**：在 `load_ai` / `parse_ai_with_connect` 中，若 `default_model` 指向已不在内置白名单且非自定义供应商的悬空引用，按与 `load_custom_for_runtime` 一致的策略静默降级为 `None` 并记 `tracing::warn`（仍保留对显式非法 `PUT` 校验的严格报错）。

### P1-2：Compact / Recap / Title / Subagent & BTW Auto-Compact 全部丢弃 `StepCost`
- **位置**：
  - `src/event/chat/compact.rs:330-339`
  - `src/event/chat/title.rs:233-242`
  - `src/event/chat/recap.rs:163-172`
  - `src/event/chat/subagent/launch.rs:459-476`
  - `src/event/chat/btw/run.rs:283-300`
- **关键点**：上述 5 条请求均写入了 `usage_log`，但未把 `ChatDelta::StepCost` 转发给根窗格，导致状态栏 `$n.mm` 实时低估，直到 `/usage` 或 `/resume` 重查 DB 才跳变。
- **错误原因**：单次文本流回调传入空闭包 `|_| {}`；Subagent 与 BTW 在 `RequestPurpose::CompactSummary` 时整体屏蔽了增量转发。
- **修复方案**：
  - 为 Subagent/BTW 自动压缩单独放行 `ChatDelta::StepCost`（不转发正文/思考增量，仅转发费用增量）；
  - 为 `compact.rs`、`title.rs`、`recap.rs` 转发 `ChatDelta::StepCost` 到事件通道并在主循环累加到对应 `session_id` 窗格。

### P1-3：Web Settings 保存单价触发 `backfill_usage_costs` 及 `/rewind` 成功后未刷新已打开窗格的 `session_cost_usd`
- **位置**：
  - `src/event/inventory.rs:76-92`（`SettingsEvent::ModelsChanged`）
  - `src/event/chat/rewind.rs:515-562`（`RewindOutcome::Succeeded`）
- **关键点**：用户补配单价回填历史费用或 `/rewind` 后，当前存活窗格的底部状态栏费用停留在旧值。
- **错误原因**：两条事件路径未重新查询 `db.session_family_cost_usd` 并刷新对应窗格状态。
- **修复方案**：在 `SettingsEvent::ModelsChanged` 遍历所有绑定 `session_id` 的存活窗格重查 `session_family_cost_usd`；在 `RewindOutcome::Succeeded`（非删除分支）按 `session_id` 重查并刷新所有打开该会话的窗格。

### P1-4：`resolve_task_agents_visible` 与 `resolve_task_btw_visible` 在锚点补偿和 `should_follow` 更新前读取 `ready_view`，导致 `visible` 与 `suppressed_prompt_header` 错位
- **位置**：`src/app/update/chat/viewport.rs:404-455, 568-635`
- **关键点**：Subagent 与 BTW 详情在流式追加、折叠/展开锚点补偿或触发贴底回弹时，若置顶层数发生变化，`visible` 与 `suppressed_prompt_header` 仍停留在补偿前的旧值。
- **错误原因**：两函数均在计算 `should_follow` 和 `next_scroll` 之前读取 `ready_view`，缺少 `resolve_lx_history` 中「`scroll`/`follow` 变化后重算一次 `ready_view`」的步骤。
- **修复方案**：参照 `resolve_lx_history`，在写回 `next_scroll` / `follow` 后，若滚动或跟随状态发生变化，使用最新状态重算 `ready_view` 并回写最终的 `visible` 与 `suppressed_prompt_header`。

### P1-5：`sticky::put_buffer_line` 绘制宽字符（CJK 等 2 列字符）右半格时未设置 `CellDiffOption::Skip`，实机终端损坏宽字符
- **位置**：`src/ui/main_content/lx/history/sticky.rs:359-385`
- **关键点**：置顶用户消息含中文/全角字符或置顶大折叠含中文名称时，实机终端会擦掉宽字符右半边（`TestBackend` 不可见）。
- **错误原因**：对 `offset >= 1` 的宽字符延续格仅调用 `cell.set_char(' ')`，未按同仓库 `task.rs:906-920` / `lx.rs:270-279` 设置 `cell.set_skip(true)`。
- **修复方案**：在 `put_buffer_line` 中对 `offset >= 1` 的延续格设置 `cell.set_skip(true)`。

---

## P2（中等缺陷 / 遗漏清理 / 解析与样式边界）

### P2-1：已移除厂商的 URL/环境变量模板、OAuth 死代码与 i18n 词条仍有残留
- **位置**：
  - `src/config/ai/presets.rs:468-520`（`DATABRICKS_HOST`、`CLOUDFLARE_ACCOUNT_ID`、`CLOUDFLARE_GATEWAY_ID`、`INFOMANIAK_PRODUCT_ID`、`AZURE_COGNITIVE_SERVICES_RESOURCE_NAME`、`SNOWFLAKE_ACCOUNT`）
  - `src/config/ai/oauth/mod.rs:301, 432-442`（GitLab `instanceUrl` 注释与无用 `expand_flow_url`）
  - `src/config/ai/oauth/browser.rs:299-301`（无用 `_provider_id` 参数）
  - `src/config/ai/verify.rs:447`（已移除的 `google-vertex` 分支）
  - `assets/i18n_dict.js:678-719`（已移除厂商的 14+ 条翻译词条）
- **修复方案**：彻底清理上述死代码与冗余词条，同步收紧 `presets.rs` 行数。

### P2-2：Web Settings 单价/分档 badge 缺少 CSS 样式，且 `serializePricing` 在基础 4 项为空时丢弃 `tiers`
- **位置**：`assets/settings_models_card.js:68-96, 256, 329`、`assets/settings.css`
- **错误原因**：`assets/settings.css` 未定义 `.pill` / `.model-pricing-badge` / `.model-pricing-tier-badge`；`serializePricing` 条件写成 `tiers.length > 0 && hasAny`，导致仅有 `tiers` 时返回 `null`。
- **修复方案**：在 `assets/settings.css` 补充简洁一致的 badge 样式；修正 `serializePricing` 为 `if (tiers.length > 0) { out.tiers = tiers; hasAny = true; }`。

### P2-3：`catalog_refresh.rs` 304 计数含非白名单旧缓存；`verify.rs` 合并已存在模型时不补全缺失单价
- **位置**：`src/config/ai/catalog_refresh.rs:285-295`、`src/config/ai/verify.rs:80-100`
- **错误原因**：304 分支直接 `count_models(&cache.models)` 未按 `is_builtin_provider` 过滤；`merge_discovered_models_for_preset` 只补全 `name`/`variants`，未对 `existing.pricing.is_none()` 回填目录单价。
- **修复方案**：304 分支先按 `is_builtin_provider` 过滤旧缓存并写回瘦身；`merge_discovered_models_for_preset` 在 `existing.pricing.is_none()` 时从目录回填单价。

### P2-4：同一会话多窗格同时打开时，`StepCost` 与 `/usage` 仅更新单窗格
- **位置**：`src/app/update/chat/mod.rs:660-662`、`src/app/update/chat/subagent.rs:150-162`、`src/event/chat/usage.rs:39-44`
- **错误原因**：仅更新单个 `key.pane` 或 `find` 到的第一个窗格，同 `session_id` 的其余窗格费用滞后。
- **修复方案**：新增按 `session_id` 广播 `add_session_cost_usd` / `set_session_cost_usd` 的统一辅助函数，覆盖主聊天、Subagent、BTW 与 `/usage`。

### P2-5：`ModelPricing::from_catalog_cost` v2 解析与 `scripts/sync_builtin_presets.py` 存在解析边界缺口
- **位置**：`src/config/ai/pricing.rs:267-410`、`scripts/sync_builtin_presets.py:90-158`
- **错误原因**：
  - `parse_v2_text_cost` 未检查 `text.unit`、要求 `input` 与 `output` 必须同时存在、未扫描 `text.cache.{read,write}.overrides`；
  - `extract_v2_cache_write` 未兼容对象形态 `{ "5m": { "price": 3.75 } }`；
  - `parse_v2_context_gt` 不兼容 JSON 浮点整数 `200000.0`；
  - `sync_builtin_presets.py` 的 `extract_cache_write` 依赖 JSON 键序而非解析 TTL 秒数取最短 TTL。
- **修复方案**：补全 `pricing.rs` v2 解析器与 `sync_builtin_presets.py` 的最短 TTL 解析逻辑并保持双向一致。

### P2-6：`usage_recorder.rs` 回退目录查价时未透传 `request.model.base_url`
- **位置**：`src/chat/usage_recorder.rs:213-256`
- **错误原因**：调用 `resolve_billing_pricing(provider_id, model_id, None, false)` 时未传入 `request.model.base_url.as_deref()`，在 `runtime_settings` 未命中时丢失本地 URL 与 Codex OAuth URL 零计费护栏。
- **修复方案**：将 `request.model.base_url` 透传至 `resolve_runtime_provider_and_pricing` 与 `resolve_billing_pricing`。

### P2-7：`selection::render_chunk` 的 `TaskBtw` 分支漏传 `HistorySurface::Btw` 且调用 `render_source`
- **位置**：`src/ui/main_content/lx/selection.rs:713-728`
- **错误原因**：`list_signature` 将 `source.surface` 纳入缓存指纹，漏传 `HistorySurface::Btw` 导致每次点击/取词/复制都会击穿 `PaneCache` 单快照槽并全量重建快照。
- **修复方案**：补上 `.with_surface(HistorySurface::Btw)` 并改用 `render_source_ready`。

### P2-8：`render_sticky_overlay` 忽略 `TaskBtw` 与 `Subagent` 私聊底色；`truncate_with_ellipsis` 与逐字符写入宽度口径不一致
- **位置**：`src/ui/main_content/lx/history/sticky.rs:277-295, 388-407`
- **错误原因**：置顶用户消息仅判断 `steered`，未对齐 `paint.rs::user_message_bg` 的 `Btw` / `Subagent` 私聊底色；`truncate_with_ellipsis` 用 `UnicodeWidthStr::width` 而 `put_buffer_line` 用逐字符 `ch.width()`，ZWJ emoji 存在截断溢列。
- **修复方案**：将 `HistorySurface` 与私聊标记透传至置顶用户消息渲染以复用 `user_message_bg` 口径；`truncate_with_ellipsis` 统一改用逐字符 `ch.width()`。

### P2-9：`ExternalAgentRunView` 重建 `LxChat` 丢弃 `suppressed_prompt_header`；`resolve_task_external_visible` 索引口径不一致
- **位置**：`src/app/state/lx/hybrid.rs:112-123, 477-490`、`src/app/update/chat/viewport.rs:274, 306`
- **错误原因**：`upsert_run` / `set_transcript` 未保留 `suppressed_prompt_header`；`resolve_task_external_visible` 第 274 行用 `selected_external_index` 而渲染/抑制同步用 `detail_external_index`。
- **修复方案**：在 `upsert_run` / `set_transcript` 保留 `suppressed_prompt_header`；`resolve_task_external_visible` 统一使用 `detail_external_index`。

---

## P3（轻微缺陷 / 边界加固 / 测试与文档同步）

### P3-1：忙态窗格拒绝重载时仍覆写 `session_cost_usd`
- **位置**：`src/db/service/chat_load.rs:173-184`
- **错误原因**：未检查 `update::on_session_loaded_full` 的返回值 `changed`，直接覆写 `session_cost_usd`。
- **修复方案**：仅在 `changed == true` 时写入 `session_cost_usd`。

### P3-2：`TaskExternal` 收起大折叠锚定与 `TurnSummary.billing` 聚合语义加固
- **位置**：`src/app/update/chat/sticky.rs:143-163`、`src/chat/agent_loop/summary.rs:189-195`
- **错误原因**：`TaskExternal` 收起后直接赋值 `external_scroll = header_start` 未做范围钳制；`TurnSummary::add_usage` 仅单步有实报费用时保留 `Some(cost)` 易与全轮 token 产生歧义。
- **修复方案**：`TaskExternal` 收起时按总行数/可见行钳制 `external_scroll` 并清理 `suppressed_prompt_header`；`TurnSummary::add_usage` 仅当合并双方均提供实报费用（或初始空态合并）时保留 `Some(sum)`，混步时置 `None` 避免语义失真。

### P3-3：测试覆盖缺口与 `design.md` / `task.md` 文档漂移
- **位置**：
  - `src/ui/main_content/lx/history_hit/tests.rs:465-525`（补齐 `Agents` / `Btw` / `External` 视图命中与选区对齐测试）
  - `src/config/ai/presets_tests.rs` & `src/config/ai/catalog_refresh_tests.rs`（补齐旧无价缓存不冲掉内嵌单价、跳过 `If-None-Match` 测试）
  - `docs/feature/lx-sticky-summary-and-provider-billing/{design.md,task.md}`（同步状态为已实现并审查修订、统一阶段编号、修正 `presets.rs` 与 `tests/web_assets/main.rs` 路径、同步 `oauth_implicit.html` 已删除结论）
