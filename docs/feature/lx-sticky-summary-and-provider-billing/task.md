# lx 消息列表四视图置顶与主流内置供应商计费体系：实施任务清单

> 状态：**Phase 1–7 已完成，正在执行 Phase 8（`review.md` P0–P3 审查修复）**（2026-12-05）。
> 对应设计：`docs/feature/lx-sticky-summary-and-provider-billing/design.md`；审查报告：`docs/feature/lx-sticky-summary-and-provider-billing/review.md`。
> 数据库变更：**无**（`SCHEMA_VERSION` 保持不变）。

---

## 执行阶段总览

| 阶段 | 主题 | 依赖 | 委派策略 |
| --- | --- | --- | --- |
| Phase 1 | 内置供应商精简（223 → 30 家）+ 内嵌快照单价同步 + 死代码清理 | 无 | 主 Agent / `medium-task` |
| Phase 2 | `opencode-v2` 四层计费引擎（分档单价、v2/v1 解析、实报费用提取、零计费护栏与回填） | Phase 1 | `complex-task` / 主 Agent |
| Phase 3 | 会话累计费用实时同步 + `lx` 底部状态栏右侧 `$n.mm` + Web Settings 单价/分档呈现 | Phase 2 | 可并行（Rust 状态栏 + Web Assets） |
| Phase 4 | 四视图统一置顶数据模型、几何与绘制（用户消息 + 展开大折叠） | 无（可与 Phase 1–2 并行规划，按顺序落地） | `complex-task` / 主 Agent |
| Phase 5 | 四视图置顶点击命中、选区对齐、点击收起精准锚定与跳回路由 | Phase 4 | `medium-task` |
| Phase 6 | 专项测试建设、旧测试适配与规范文档同步 | Phase 3, 5 | 并行（测试 + 文档） |
| Phase 7 | 精确校验与全量门禁（`cargo fmt`、`cargo clippy`、`cargo test`、`web_assets`） | Phase 6 | 主 Agent 亲自校验 |

---

## Phase 1：内置供应商精简（223 → 30 家）与内嵌单价同步

### T1.1 编写可复现目录裁剪与单价同步脚本，生成 30 家 `presets_catalog.json`
- **目标文件**：
  - 新增 `scripts/sync_builtin_presets.py`（维护脚本）
  - 修改 `src/config/ai/presets_catalog.json`
- **具体工作**：
  1. 以确认的 30 家白名单（`openai`, `anthropic`, `google`, `xai`, `mistral`, `openrouter`, `github-copilot`, `opencode`, `opencode-go`, `azure`, `groq`, `fireworks-ai`, `togetherai`, `deepseek`, `alibaba`, `alibaba-cn`, `alibaba-coding-plan`, `alibaba-coding-plan-cn`, `zhipuai`, `zhipuai-coding-plan`, `zai`, `moonshotai`, `moonshotai-cn`, `kimi-code-plan-cn`, `minimax`, `minimax-cn`, `volcengine`, `volcengine-coding-plan`, `siliconflow-cn`, `lmstudio`）裁剪原 `presets_catalog.json`；
  2. 从 `/Users/yonah/projects/agent/opencode-v2/packages/core/src/models-dev/snapshot.txt` 提取这 30 家所有保留模型的 v2 `cost`（含基础 `input`/`output`/`cache.read`/`cache.write` 以及 `when.context.{gt,gte}` 上下文分档），写入紧凑字段 `"p": { "i", "o", "r", "w", "t": [{ "g", "i", "o", "r", "w" }] }`；
  3. 对 `lmstudio` 显式写入全 `0` 免费标记，确保离线无歧义；
  4. 校验生成的 JSON 无 `NaN`/负值，30 家供应商全部存在且每家至少保留原默认模型列表。

### T1.2 白名单常量、内嵌单价加载与已移除厂商死代码清理
- **目标文件**：
  - `src/config/ai/presets.rs`（当前 808 行）
  - `src/config/ai/connect.rs`（当前 610 行）
  - `src/config/ai/oauth/browser.rs`
  - `src/config/ai/oauth/mod.rs`
  - `src/settings/service/models/connect.rs`
- **具体工作**：
  1. `presets.rs`：
     - 定义 `pub const BUILTIN_PROVIDER_IDS: &[&str]`（30 项）与 `pub fn is_builtin_provider(id: &str) -> bool`；
     - `RawModel` 新增 `#[serde(default, rename = "p")] pricing: Option<RawPricing>`（`RawPricing` 含 `i`/`o`/`r`/`w`/`t`），在 `build_catalog()` 中转为 `ModelPricing::to_json_value()` 写入 `ModelConfig.pricing`（取代原 `pricing: None`）；
     - 合并磁盘缓存 `merge_provider_models` 时：仅合并 `is_builtin_provider(&provider_id)`；且若缓存模型无 `pricing` 而内嵌模型有 `pricing`，保留内嵌 `pricing`，避免旧损坏缓存冲掉内嵌单价！
     - 删除 `resolve_preset_base_url` 中 `"gitlab"` 及已移除厂商模板变量/别名展开分支（`CLOUDFLARE_*` / `INFOMANIAK_PRODUCT_ID` / `AZURE_COGNITIVE_SERVICES_RESOURCE_NAME` / `SNOWFLAKE_ACCOUNT` / `DATABRICKS_HOST`）。
  2. `connect.rs` & `mod.rs`：
     - `merge_runtime_ai_settings_with_env` 遇到 `connect.json` 中不在 `all_presets()` 的旧记录时，打 `tracing::warn!` 并跳过（不修改用户原磁盘文件、不报错）；
     - `load_ai` / `parse_ai_with_connect` 遇到 `ai.json` 中指向已移除内置预设的悬空 `defaultModel` 时，降级为 `None` 并打 `tracing::warn!`，避免阻塞 Web 设置页、模型刷新与 OAuth 回调；
     - 若连接来源为 `PresetConnectionSource::OAuth` 且 `spec.id == "openai"`，在物化后的模型/供应商元数据上标记 OAuth 订阅来源（供计费零护栏识别）。
  3. `oauth/browser.rs`、`oauth/mod.rs`、`verify.rs`、`settings/service/models/connect.rs`、`assets/i18n_dict.js`：
     - 移除 `"gitlab"`、`"digitalocean"`、`"poe"`、`"google-vertex"` 及 `instanceUrl` 死代码与残留词条；
     - 删除仅由 `digitalocean` 使用的 `assets/oauth_implicit.html`，同步 `docs/standards/html-assets.md` 与 `tests/web_assets/main.rs`。

---

## Phase 2：`opencode-v2` 四层计费引擎落地

### T2.1 扩展 `ModelPricing` 支持上下文分档与 v2/v1 目录解析
- **目标文件**：
  - `src/config/ai/pricing.rs`（当前 175 行，预计增至 ~420 行）
  - `src/config/ai/mod.rs`（重导出 `ModelPricingTier`）
- **具体工作**：
  1. 新增 `ModelPricingTier { context_gt: u64, input, output, cache_read, cache_write }` 与 `ModelPricing.tiers: Vec<ModelPricingTier>`（`#[serde(default, skip_serializing_if = "Vec::is_empty")]`）；
  2. 实现：
     - `ModelPricing::zero() -> Self`
     - `ModelPricing::is_explicit_free(&self) -> bool`
     - `ModelPricing::effective_rates(&self, context_tokens: u64) -> (f64, f64, f64, f64)`（命中最大满足 `context_tokens > tier.context_gt` 的分档，未指定字段继承基础价）
     - `ModelPricing::from_catalog_cost(value: &serde_json::Value) -> Option<Self>`：完整支持 v2 嵌套 `cost.text.{input,output,cache}` + `overrides`（`when.context.{gt,gte}`）+ 非 token 单位归零，以及 v1 扁平 `cost` + `context_over_200k` + `tiers`；
     - `ModelPricing::apply_multiplier(&mut self, factor: f64)`（服务档倍率缩放，按 `1e10` 舍入、分档不缩放）；
  3. 新增 `AiSettings::resolve_billing_pricing(&self, provider_id: &str, model_id: &str, base_url: Option<&str>, is_oauth_subscription: bool) -> Option<ModelPricing>`：
     - 规则 1：OpenAI ChatGPT OAuth（`provider_id == "openai"` 且 `is_oauth_subscription || base_url 含 chatgpt.com/backend-api/codex`）→ `Some(ModelPricing::zero())`；
     - 规则 2：本地推理（`provider_id == "lmstudio"`，或 `base_url` 为 `localhost`/`127.0.0.1`/`::1` 且未手动配正数价）→ `Some(ModelPricing::zero())`；
     - 规则 3：精确供应商（运行时配置 → 同供应商内置目录）命中 `is_explicit_free()` → `Some(ModelPricing::zero())`，截断跨供应商兜底；
     - 规则 4：精确供应商命中正价 → 返回该价；
     - 规则 5：精确供应商无单价记录时，再跨供应商查找正价参考（兼容自定义中转站）。
  4. 同步 `presets::catalog_model_pricing_exact(provider_id, model_id)` 与 `catalog_model_pricing` 适配 `ModelPricing` 非 `Copy` 签名。

### T2.2 修复 `catalog_refresh.rs` 云端目录解析与白名单过滤
- **目标文件**：
  - `src/config/ai/catalog_refresh.rs`（当前 545 行）
- **具体工作**：
  1. `parse_models_dev_catalog` 过滤非白名单供应商（`presets::is_builtin_provider(provider_id)`）；
  2. `parse_pricing` 改为调用 `ModelPricing::from_catalog_cost(...)`，彻底修复 v2 `models.opencode.ai` 单价全丢的 bug；
  3. 刷新缓存判断是否跳过 `If-None-Match` 时：若缓存中存在白名单供应商的模型全部缺失 `pricing`，强制重新拉取以自愈旧缓存。

### T2.3 传输层提取服务端实报费用（`Usage.reported_cost_nano_usd`）
- **目标文件**：
  - `src/db/chat/usage.rs`
  - `src/chat/transport/mod.rs`
  - `src/chat/transport/responses/mod.rs`
  - `src/chat/transport/anthropic/mod.rs`
  - `src/chat/transport/google/mod.rs`
  - `src/chat/usage_recorder.rs`
  - `src/chat/agent_loop/summary.rs`
- **具体工作**：
  1. `Usage` 新增 `pub reported_cost_nano_usd: Option<u64>`（保持 `Copy + PartialEq + Eq`）；
  2. `src/chat/transport/mod.rs` 新增 `pub(crate) fn extract_reported_cost_nano_usd(root: &Value, usage: Option<&Value>) -> Option<u64>`，解析 `usage.cost`（USD）与 `copilot_usage.total_nano_aiu`（`/ 100.0`）；
  3. 在 OpenAI Chat、OpenAI Responses、Anthropic Messages、Google Gemini 四个解码器的 usage 解析路径填入 `reported_cost_nano_usd`；
  4. `usage_recorder::extract_step_usage` 与 `agent_loop/summary.rs::step_usage` 保留非 `None` 的 `reported_cost_nano_usd`；`add_usage` 在累加多步时安全叠加 `reported_cost_nano_usd`（仅当两步均有值或累计需要时）。

### T2.4 升级 `UsageRates::compute_with_reported`、`usage_recorder` 与历史回填
- **目标文件**：
  - `src/db/usage/mod.rs`（当前 571 行）
  - `src/chat/usage_recorder.rs`（当前 284 行）
- **具体工作**：
  1. `UsageRates::compute_with_reported` 实现权威优先级：**服务端实报费用（含 `0`） > 分档目录价计算**；计算上下文 `context_tokens = input.max(cache_read + cache_write)` 调用 `pricing.effective_rates(context_tokens)`，不重复累加 `reasoning`；
  2. `usage_recorder::resolve_runtime_provider_and_pricing` 接收 `request: &ChatRequest`（读取 `request.model.provider`、`request.model.model`、`request.model.base_url` 及 `connect.json` 是否为 OAuth 订阅），调用 `resolve_billing_pricing`；
  3. `record_stream_finish` 改为返回 `Option<f64>`（单步 `total_cost_usd`），并在 `build_usage_log_insert` 中把 `usage.reported_cost_nano_usd` 传入 `UsageRates::compute_with_reported`；
  4. `Database::backfill_usage_costs` 更新为调用 `resolve_billing_pricing` 与 `UsageRates::compute`，使历史未计费流水按新分档与零计费规则准确回填（保留已有非 `NULL` 实报/历史费用不覆写）。

---

## Phase 3：会话累计费用实时同步、状态栏右侧 `$n.mm` 与 Web Settings 单价呈现

### T3.1 DB 会话族费用查询与实时事件流接入
- **目标文件**：
  - `src/db/chat/usage_card.rs`（当前 799 行）
  - `src/chat/events.rs`、`src/chat/client/mod.rs`、`src/chat/agent_loop/`
  - `src/app/state/lx/chat.rs`（当前 943 行）、`src/app/state/lx/chat/usage.rs`
  - `src/app/update/chat/`、`src/event/chat/`、`src/db/service/chat.rs`
- **具体工作**：
  1. `src/db/chat/usage_card.rs` 新增 `Database::session_family_cost_usd(&self, session_id: &str) -> Result<f64>`（复用 `load_subagent_tree` + `load_btw_summary` 与 `usage_log` 汇总）；
  2. `LxChat` 新增 `pub session_cost_usd: f64`、`set_session_cost_usd(f64)`、`add_session_cost_usd(f64)`；`ChatStatus` 新增 `pub session_cost_micro_usd: u64`，在 `LxChat::refresh_status` 中按 `usd_to_micro_usd` 投影；
  3. 实时累加：
     - `ChatDelta` 新增 `StepCost(f64)`（由 `client::run_stream_with_log` 在收到 `record_stream_finish` 返回的 `Some(cost)` 时发出，仅 `cost > 0.0`）；
     - 主对话 / Subagent / BTW / Compact / Recap / Title 收到单步 `StepCost(cost)` 时，即时累加到所属根窗格的 `lx.chat.add_session_cost_usd(cost)` 并 `refresh_status`；
  4. DB 校准：
     - 会话加载 / `/resume` / 切换历史会话时随消息一起载入 `session_family_cost_usd` 写入 `lx.chat.set_session_cost_usd(...)`；
     - `/new` / `reset_session_view` 归零 `session_cost_usd = 0.0`；
     - `/rewind`、`/usage`、模型配置保存触发 `backfill_usage_costs` 后刷新当前会话的 `session_cost_usd`。

### T3.2 TUI 底部状态栏最右侧 `$n.mm` 布局与绘制
- **目标文件**：
  - `src/ui/text/chat.rs`
  - `src/ui/main_content/lx/status.rs`（当前 520 行）
- **具体工作**：
  1. `ui/text/chat.rs` 新增 `pub fn session_cost_label(micro_usd: u64) -> Option<String>`（`0` → `None`、`1..10_000` → `Some("<$0.01")`、`>= 10_000` → `Some(format!("${:.2}", ...))`）；
  2. `status.rs`：
     - `StatusLayout` 新增 `pub cost: Rect`；
     - `layout()` 按设计文档 §4.5.3 降级链布局：有足够宽度时在最右侧 `bar.right() - cost_w` 放置 `cost`（与左段至少空 `GAP = 1` 列），宽度不足时**优先于上下文占用先隐藏 `cost`**，绝不挤压模型名与运行指标；
     - `render_with_openclaw()` 在非 Automation 模式下以 `style::muted()` 绘制 `cost` 文本。

### T3.3 Web Settings 单价与上下文分档呈现
- **目标文件**：
  - `src/settings/service/models/mod.rs`
  - `src/settings/service/models/connect.rs`
  - `assets/settings_models_card.js`
  - `assets/settings_connect.js`
  - `assets/i18n_dict.js`
- **具体工作**：
  1. 后端 `parse_model_pricing` 兼容接收并透传 `tiers` 字段，避免用户在 Settings -> Models 保存基础 4 项单价时丢失 `tiers`；`quick_connect_json` 附带各预设模型的 `pricing`（含 `tiers`）；
  2. `assets/settings_models_card.js`：`normalizePricing` / `serializePricing` 保留 `tiers`；单价区存在 `tiers` 时用纯 `textContent` 渲染只读 badge（如 `>200k tier: $6 / $22.5`）；
  3. `assets/settings_connect.js`：预设模型列表项展示只读价格摘要（`$in / $out` 或 `Free`，有分档追加 `· >200k`），遵守零 `innerHTML` 与零外部资源约束；
  4. `assets/i18n_dict.js` 补齐新增英文文案的简体中文翻译词条。

---

## Phase 4：四视图统一置顶数据模型、几何与绘制（用户消息 + 展开大折叠）

### T4.1 升级 `ExpandedSummaryRange` 与 `tool_summary` 单行置顶段构造
- **目标文件**：
  - `src/ui/main_content/lx/history/snapshot.rs`（当前 785 行）
  - `src/ui/main_content/lx/history/snapshot/steps.rs`（当前 557 行）
  - `src/ui/main_content/lx/history/render.rs`（当前 152 行）
  - `src/ui/main_content/lx/history/tool_summary.rs`（当前 871 行）
- **具体工作**：
  1. `snapshot.rs` 将 `summary_expanded_ranges` 由 `Vec<(usize, usize)>` 升级为 `Vec<ExpandedSummaryRange>`；
  2. `snapshot/steps.rs` 在展开大折叠发射完成后记录完整 `ExpandedSummaryRange`（含 `message_index`, `message_id`, `first_step`, `anchor_step`, `count`, `anchor_call_id`, `header_start`, `body_start`, `body_end`）；
  3. `render.rs::tint_expanded_summary_rows` 适配 `range.body_start..range.body_end`；
  4. `tool_summary.rs` 抽出并导出 `pub(super) fn sticky_single_line_segments(source, message_index, first_step, count, width) -> Vec<Segment>` 与 `pub(super) fn sticky_single_line_cols(...) -> u16`：强制 1 行、以 `« `（运行中支持呼吸色）起头、超宽时优先保留末尾异常后缀（`· N failed` / `interrupted` / `cancelled`）并截断正文补 `…`。

### T4.2 双层置顶几何与两趟防振荡算法（`sticky.rs` & `history.rs`）
- **目标文件**：
  - `src/ui/main_content/lx/history/sticky.rs`（当前 244 行）
  - `src/ui/main_content/lx/history.rs`（当前 527 行）
- **具体工作**：
  1. `sticky.rs` 新增：`MIN_HEIGHT_DOUBLE = 5`、`StickySummaryRow`、`StickyHeaders`、`summary_at`、`sticky_headers(&HistoryView) -> StickyHeaders`、`render_sticky_summary`（透明底、逐格清底防宽字符残留、单行裁切直写 `Buffer`）、`render_sticky_overlay`；
  2. `history.rs`：
     - `HistoryView` 新增 `pub sticky_summary: Option<StickySummaryRow>`；
     - `view_source_inner` 落地 §2.2.3 逐层两趟重判（修正抑制判断使用解析后的 `follow_bottom` 局部变量而非仅读 `source.chat.follow_bottom`）；
     - 统一四视图均走 `allow_sticky = true`（`view_source` / `view_source_ready`）。

### T4.3 四视图统一绘制与视口高度/抑制记忆同步
- **目标文件**：
  - `src/ui/main_content/lx/task/detail.rs`（当前 204 行）
  - `src/ui/main_content/lx/task/agents.rs`、`task/btw.rs`、`task/external.rs`、`task.rs`
  - `src/ui/main_content/lx.rs`（当前 979 行，保持 `< 1000`）
  - `src/app/update/chat/subagent_page.rs`、`btw/mod.rs`、`external_page.rs`（或对应 resolve 入口）
- **具体工作**：
  1. `task/detail.rs::draw` 改为调用 `history::view_source(rect, view.source, cache)`，返回 `DetailDrawResult { total_rows, sticky }`；
  2. `task/agents.rs`、`task/btw.rs`、`task/external.rs` 与 `task.rs` 将 `Option<StickyOverlay>` 透传至 `BuiltPage.sticky`；
  3. `lx.rs::render_with_context` 在 `grid` blit 与 `selection::paint_selection` 后统一调用 `history::render_sticky_overlay(buf, lx, &overlay)`；
  4. Subagent / BTW / External 详情页的每帧 `resolve_*_visible` 同步按 `view.body.height` 更新 `visible`、钳制 `scroll` 并回写 `chat.suppressed_prompt_header = view.suppressed`（与主聊天 `resolve_lx_history` 100% 同口径）。

---

## Phase 5：四视图置顶命中、选区对齐与点击收起/跳回路由

### T5.1 四视图置顶命中与选区/滚动条统一基准
- **目标文件**：
  - `src/ui/main_content/lx/history_hit.rs`（当前 867 行；按需拆出 `history_hit/sticky.rs` 守住 1000 行上限）
  - `src/ui/main_content/lx/selection.rs`（当前 787 行）
- **具体工作**：
  1. `history_hit.rs`：
     - 扩展 `LxChatHit`：`PromptHeader { surface, target_row }`、`SummaryHeader { surface, message_id, anchor_call_id, header_start }`；
     - 抽取 `sticky_hit_for_view(view, source, surface, column, row)`：
       - 先判 `sticky_rect(&view)` → `Some(LxChatHit::PromptHeader { ... })`；
       - 再判 `view.sticky_summary`：落在实际文字列宽内 → `Some(LxChatHit::SummaryHeader { ... })`，落在同行的行尾空白则显式返回 `StickyBlocked` / 消费掉不穿透到下方卡片与代码复制按钮；
     - `chat_hit` 覆盖 `MainChat`、`TaskAgents`、`TaskBtw`、`TaskExternal` 四视图（优先级高于 `task_detail_code_copy_at` 与 `card_target_at`）；
     - `task_agents_card_target_at` / `task_btw_card_target_at` / `task_external_card_target_at` / `task_agents_scrollbar` / `task_btw_scrollbar` 统一改用 `history::view_source_ready` 的 `view.body` 与 `view.scroll`（移除重复手动算 `max`/`top`）。
  2. `selection.rs`：
     - `content_geom` 对 `TaskBtw` / `TaskAgents` / `TaskExternal` 改用 `history::view_source_ready(output_rect, source, cache)` 的 `view.body` 与 `view.scroll`，保证拖选与高亮永不覆盖顶部置顶行。

### T5.2 点击事件路由与精准锚定收起实现
- **目标文件**：
  - 新增 `src/app/update/chat/sticky.rs`（守住 `viewport.rs` 1000 行红线）
  - `src/app/update/chat/mod.rs`、`src/app/update/mod.rs`
  - `src/event/mouse/hit.rs`
  - `src/event/mouse/press/lx.rs`
- **具体工作**：
  1. `src/app/update/chat/sticky.rs` 实现：
     - `pub fn jump_sticky_prompt(state, pane, surface, target_row)`（支持 4 视图跳回置顶用户消息起始行）；
     - `pub fn collapse_sticky_summary(state, pane, surface, message_id, anchor_call_id, header_start) -> bool`（先将对应视图 `follow = false`、`scroll = header_start`、`viewport_top = Some(header_start)`、清 `suppressed_prompt_header`，再调用 `toggle_summary_group`，借 `same_anchor_source` 精准落回折叠后的 `» ...` 行）；
  2. `src/event/mouse/hit.rs` 路由 `LxChatHit::PromptHeader` 与 `LxChatHit::SummaryHeader`；
  3. `src/event/mouse/press/lx.rs` 确保在 Task（Agents / BTW / External）视图下也会先走置顶点击命中，拦截点击并阻止穿透到滚动条、选区或背后卡片。

---

## Phase 6：测试覆盖矩阵与规范文档同步

### T6.1 Part 1（四视图双层置顶）专项测试
- **目标文件**：
  - `src/ui/main_content/lx/history/tests/sticky.rs`（扩展双层置顶几何与绘制用例）
  - `src/ui/main_content/lx/history_hit/tests.rs`（扩展四视图置顶命中、文字列边界与防穿透用例）
  - `src/event/tests/lx_tool_summary.rs` 或新增 `src/event/tests/lx_sticky_summary.rs`（事件级端到端：主聊天 + Agents + BTW + External 点击置顶用户消息跳回、点击置顶大折叠头收起并锚定回原摘要行）
- **核心覆盖场景**：
  1. 折叠态大折叠不置顶；展开态且原 `« ...` 组头尚在视口顶部时（`scroll < body_start`）不重复置顶；滚入正文（`body_start <= scroll < body_end`）后立即钉在用户消息正下方（第 1 行）；
  2. 无置顶用户消息时（如首条即 assistant 工具调用），置顶大折叠自动落第 0 行；
  3. 高度边界：`height == 3` 全不钉、`height == 4` 仅单层、`height >= 5` 双层并存；贴底跟随与阅读态末尾边界零振荡；
  4. 同消息两段展开大折叠切换：离开第一段进入 `edit`/正文时置顶大折叠消失、用户消息保留，进入第二段后切换为第二段；
  5. 超宽单行截断保留 `· N failed` 红字后缀，透明底色不覆盖下方 `Indexed 235` 正文，不进入 `Grid`/选区；
  6. 点击置顶大折叠头直接收起整组并精准停留在折叠后的 `» ...` 行（四视图全测）；
  7. Agents / BTW / External 详情页同样支持置顶用户消息点击跳回 + 置顶大折叠点击收起 + 选区与滚动条自动让位。

### T6.2 Part 2（30 家内置供应商精简）测试适配与回归
- **目标文件**：
  - `src/config/ai/presets_tests.rs`
  - `src/config/ai/connect_tests.rs`
  - `src/config/ai/oauth/tests.rs`
- **核心覆盖场景**：
  1. `all_presets().len() == 30` 且与 `BUILTIN_PROVIDER_IDS` 严格 1:1 匹配；
  2. 每个保留预设的默认模型均携带有效内嵌单价（`lmstudio` 为 0 价，付费主流模型为正价，含分档模型带 `tiers`）；
  3. `connect.json` 含已移除旧预设 ID（如 `"poe"`、`"cloudflare-ai-gateway"`）时加载不崩溃、不删原记录、运行时安全忽略；
  4. `catalog_refresh` 过滤掉非白名单供应商，且旧无价缓存不会冲掉内嵌单价。

### T6.3 Part 3（`opencode-v2` 计费引擎 + 状态栏 `$n.mm` + Web）专项测试
- **目标文件**：
  - `src/config/ai/catalog_refresh_tests.rs`（v2 嵌套 `cost.text.*`、`overrides` 上下文分档、`cache.write` TTL、v1 `context_over_200k` 兼容）
  - `src/config/ai/tests.rs`（`resolve_billing_pricing` 零计费护栏：OpenAI OAuth、`lmstudio`、免费模型不串价）
  - `src/db/usage/tests.rs`（分档边界 `200_000` vs `200_001`、实报 `usage.cost` 含 `0.0` 覆盖目录价、不重复计 `reasoning`、历史 `backfill_usage_costs`）
  - `src/chat/transport/tests.rs`（OpenAI/Responses/Anthropic/Google 提取 `usage.cost` 与 `copilot_usage.total_nano_aiu`）
  - `src/chat/usage_recorder/tests.rs`（端到端单步计费返回与落库一致性）
  - `src/db/chat/usage_card/tests.rs`（`session_family_cost_usd` 主会话 + 递归 Subagent + BTW 口径与 `aggregate_in_conn` 一致）
  - `src/ui/main_content/lx/status/tests.rs`（`0` 隐藏、`< $0.01`、`$1.23` 右对齐、窄屏先丢费用保上下文与模型名、Automation 模式不冲突）
  - `tests/web_assets/main.rs` 与 `src/settings/service/tests.rs`（Web 脚本语法、DOM 契约、单价与分档序列化）。

### T6.4 项目规范文档同步
- **目标文件**：
  - `docs/standards/lx-message-block-display.md`（补充四视图双层置顶规则：置顶用户消息 + 置顶展开大折叠行）
  - `docs/standards/tui-design-requirements.md`（补充底部状态行最右侧会话累计费用 `$n.mm` 与四视图置顶规则）
  - `docs/standards/project-directory-structure.md`（如有新增 `src/app/update/chat/sticky.rs` 等子模块，同步登记）

---

## Phase 7：精确校验与全量门禁

完成实施后按影响范围精确验证，最终执行全量门禁：

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --test web_assets
cargo test
```

> 注：TUI 交互与视觉呈现（四视图双层置顶效果、点击置顶大折叠收起锚定、状态栏最右侧 `$n.mm` 对齐与窄屏降级、Web Settings Quick Connect 单价显示）由用户运行 `cargo run` 最终确认。

---

## Phase 8：审查修订（对应 `review.md` P0–P3）

- [ ] **P0-1**：修复 `src/app/update/chat/btw/events.rs` `on_delta` 在校验 `child_session_id` 归属前向全部窗格累加 `StepCost` 的跨窗格费用污染。
- [ ] **P1-1**：修复 `src/config/ai/mod.rs` `parse_ai_with_connect` 存量悬空 `defaultModel` 硬报错问题，改为降级为 `None` 并记录 `tracing::warn`。
- [ ] **P1-2**：为 `compact.rs`、`title.rs`、`recap.rs`、`subagent/launch.rs`、`btw/run.rs` 补齐 `ChatDelta::StepCost` 转发，防止状态栏实时低估。
- [ ] **P1-3**：在 `SettingsEvent::ModelsChanged` 与 `RewindOutcome::Succeeded` 后重查 `db.session_family_cost_usd` 并同步到存活窗格。
- [ ] **P1-4**：修复 `resolve_task_agents_visible` 与 `resolve_task_btw_visible` 在 `next_scroll`/`should_follow` 更新后重算 `ready_view`，避免 `visible` 与 `suppressed_prompt_header` 错位。
- [ ] **P1-5**：修复 `sticky::put_buffer_line` 宽字符延续格设置 `CellDiffOption::Skip`（`cell.set_skip(true)`）。
- [ ] **P2-1 ~ P2-9**：清理残留厂商死代码与 i18n 词条、补全 Web badge CSS 与 `serializePricing` 逻辑、修复 304 计数与 `merge_discovered_models_for_preset` 单价补全、多窗格同会话费用广播、v2 `from_catalog_cost` 与 `sync_builtin_presets.py` TTL 健壮性、`usage_recorder` 透传 `base_url`、`selection::render_chunk` `TaskBtw` 表面标记、`render_sticky_overlay` Btw/私聊底色与逐字符宽度截断、`ExternalAgentRunView` 保留 `suppressed_prompt_header` 与索引统一。
- [ ] **P3-1 ~ P3-3**：修复忙态重载覆写 `session_cost_usd`、`TaskExternal` 收起锚定钳制与 `TurnSummary` 混步聚合语义，补齐审查缺口单测并复跑精确验证门禁。
