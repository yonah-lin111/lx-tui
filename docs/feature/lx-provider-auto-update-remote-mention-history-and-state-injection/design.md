# 内置 Provider 模型自动更新、@ Remote Item、Report 历史污染修复与 Preview/Subagent/External 状态注入设计方案

> **当前状态**：**已实现并合并至 `dev`**（含 Phase 0–6、3 路 Code Review 与 P0–P2 全量修复）  
> **任务目录**：`docs/feature/lx-provider-auto-update-remote-mention-history-and-state-injection/`  
> **关联文档**：[`task.md`](./task.md) · [`review.md`](./review.md)  
> **参考实现**：
> - `/Users/yonah/projects/agent/opencode-v2/packages/core/src/models-dev.ts`
> - `/Users/yonah/projects/agent/opencode-v2/packages/core/src/variant.ts`
> - `/Users/yonah/projects/agent/opencode-v2/packages/core/src/models-dev/snapshot.txt`
> - `/Users/yonah/projects/agent/opencode-v2/packages/core/src/session/instruction-entry.ts`
> - 本仓库 `docs/feature/lx-recap-and-turn-summary/design.md`（Recap 的自动触发与按消息 upsert 语义）
> - 本仓库 `src/chat/context/turn_env.rs`（现有 `<turn_context>` 增量注入机制）
>
> **依据**：用户原始需求 + 3 路 `explore` 只读检索（codegraph / codebase-memory-mcp）+ Grill Me 逐轮确认（Q1–Q14）。

---

## 0. 代码现状核实（含关键路径与行号）

| 模块 | 事实 | 文件与行号 | 影响 |
|---|---|---|---|
| 内置目录 | 30 家内置 provider 的静态目录来自编译期嵌入 JSON，启动时再合并缓存 | `src/config/ai/presets.rs:23-58`、`:366-422`、`:533-613`；`src/config/ai/presets_catalog.json` | 静态目录可兜底离线；缓存覆盖逻辑有缺陷 |
| 云目录刷新 | 主地址 `models.opencode.ai/experimental/v2.0/api.json?type=chat,decision,image`，回退 `models.dev/api.json`；已有 ETag / 304 缓存 | `src/config/ai/catalog_refresh.rs:23-37`、`:100-177`、`:274-329` | 已有基础，不必重写网络层 |
| 刷新触发 | 仅启动时（`event/mod.rs:122-127`、`event/standalone.rs:99-104`）与连接/手动刷新触发，无周期任务 | `src/event/mod.rs`、`src/event/standalone.rs`、`src/event/chat/connect.rs:164-178` | 需要 5 分钟后台定期刷新 |
| 能力解析 | `reasoning_variants()` 只判断 reasoning 开关，丢弃 models.dev v2 的 `effort/toggle/budget/default`，转而调用全协议硬编码 `["low","medium","high"]` | `src/config/ai/catalog_refresh.rs:237-263`；`src/config/ai/verify.rs:404-508` | DeepSeek 自动发现时错误出现 `medium`、丢 `none/max`；Gemini 丢 `xhigh/minimal` |
| 合并覆盖 | `merge_provider_models()` 遇到已有模型时无条件保留旧 `variants` | `src/config/ai/presets.rs:381-422` | 云端新 variants 永远进不来 |
| 持久化锁死 | `refresh_connected_provider_models()` 把 `/models` 结果写回 `connect.json.record.models`；后续以旧 `record.models` 为准，且只在 `variants` 为空时补全；`CatalogCache` 无版本号，`304` 会继续复用旧解析器落盘缓存 | `src/config/ai/catalog_refresh.rs:41-48`、`:337-358`、`:400-487`；`src/config/ai/verify.rs:72-136`；`src/config/ai/connect.rs:251-342` | 已连接用户与旧缓存用户永久卡旧配置 |
| Gemini 协议 | 生成请求时白名单过滤 `thinkingLevel`，排除 `xhigh` | `src/chat/transport/google/mod.rs:89-108` | 即使 variants 有 xhigh 也发不出去 |
| @ 提及枚举 | `MentionTab` 共 6 项；Prompt `PROMPT_ALL` 4 项，Native `ALL` 5 项，Hybrid `HYBRID_ALL` 6 项；`state.docs` 复用 `Prompt` / `MentionState` / `mention_panel_data` | `src/app/prompt/mention/types.rs:25-113`；`src/app/prompt/mention/mod.rs:273-305`；`src/app/state/lx/panels.rs:562-573`；`src/ui/right_panel/docs/mod.rs:18` | 新增 `Remote` 时必须按 `MentionState` 实例隔离 `Prompt` 与 `Docs` |
| @ 引用解析 | `ReferKind` / `MessageAttachmentKind` 均为封闭枚举；显式 `@[refer-*]` 在 `prepare_user_message_with_spans` 解析并落附件；BTW 在 `src/chat/btw.rs:190-235` 解析；Agents 追问经 `runner::send_input` 投递纯文本，不走 `prepare` | `src/app/markdown/refer.rs:8-49`；`src/db/chat/attachment.rs:9-50`；`src/chat/prepare.rs:208-367`；`src/chat/btw.rs:190-235`；`src/event/chat/subagent/snapshot.rs:476-489` | 主会话/BTW 走附件解析，Agents 追问需补充纯文本解析注入函数 |
| @ 注入块 | `user_references` 只负责 file/folder/image/mcp；skill/subagent/external 走各自专用块 | `src/chat/prepare.rs:500-594`；`src/event/chat/stream_start.rs:185-212` | Remote 走独立 `<remote_reference>` 块 |
| 远端配置 | `RemoteHostConfig` 有 id/name/os/ip/username/auth_type/password/private_key_path/passphrase/fingerprint；Debug 会脱敏 | `src/config/remote.rs:179-231` | Remote item 只取静态配置，不判断连接 |
| Report 历史污染 | Preview 提交在 Daemon 服务端走 `try_send → on_turn_committed → record_main_history`；本地 fallback 直接 `Committing` 同样记录 | `src/daemon/coordinator/engine.rs:402-416`；`src/app/update/chat/mod.rs:449-482`；`src/event/chat/preview.rs:259-281`；`src/app/update/chat/daemon.rs:188-190` | 合成 `<preview-result>` 被写进 `prompt_history` |
| 其他 report | Agents/BTW `/report`、Web `/report` 只填输入框；自动汇报走 `begin_report_batch_with_ids`，不写 `prompt_history` | `src/app/update/chat/report_fill.rs`、`src/app/update/chat/detail_report.rs`、`src/event/chat/background_reports.rs` | 只需修 Preview 合成唤醒路径，统一加固合成轮 |
| 历史加载 | 启动时 `Persistence::load_prompt_history` 直接全量载入 SQLite `prompt_history` | `src/db/service.rs:164-189`；`src/db/history.rs:27-49` | 加载时过滤旧 `<preview-result` / `<background-result` |
| 状态摘要 | `runtime_summary` 已有进程/计划/subagent/external 摘要，经 `turn_env::build_turn_context_delta` 差量注入 | `src/event/chat/stream_start.rs:242-305`；`src/chat/context/turn_env.rs:59-89` | 扩展为包含 Preview 与最近终态 |
| 取消过滤 | `known_subagent_lines` 与 `known_external_lines` 直接跳过 `Cancelled`；Preview 完全不在摘要内 | `src/event/chat/subagent/snapshot.rs:41-128`；`src/event/chat/hybrid/snapshot.rs:101-179` | 模型看不到已关闭/取消状态 |
| 绕过取消顺序 | `stream_start.rs` 先构建摘要并 `context::assemble`，后处理 `bypass_cancel` 取消 Preview | `src/event/chat/stream_start.rs:244-305` 与 `:331-344` | 同轮注入看不到“已被新消息作废”，必须提前取消 |
| 事件定时基础 | 已有 `update::tick` + `next_deadline` 统一调度 toast/autosave/recap | `src/app/update/interaction.rs:332-367`、`:425-562` | 周期模型刷新复用该机制，不新增线程 |

---

## 1. 已确认 Grill Me 决策矩阵

| 编号 | 决策主题 | 已确认结论 |
|---|---|---|
| Q1 | DeepSeek 思考等级 | **严格以 models.dev 能力声明为准**：DeepSeek（`deepseek-flash`、`deepseek-v4-pro`）保持 `none / low / high / max`，**不生成 `medium`**；修复自动发现误生成 `low/medium/high` 的问题。 |
| Q2 | 目录权威与持久化覆盖 | 以 `models.opencode.ai v2`（回退 `models.dev/api.json`）为内置 provider 模型清单、thinking variants、limit、modalities、pricing 的唯一权威；启动/连接/定期刷新覆盖内置 provider 旧的自动生成 `record.models` 与旧 variants；保留用户自定义 provider、自定义模型、API key、baseUrl 与当前所选模型（失效时回退默认）。 |
| Q3 | 自动刷新频率与范围 | 保留启动/连接/手动刷新，新增每 **5 分钟**后台定期刷新，带 `ETag` / `If-None-Match`，304 不重算不写盘；失败静默保留内嵌目录/缓存；所有内置 provider（包括仅环境变量生效、未落 `connect.json`）都在内存目录中同步。 |
| Q4 | `@` Remote item 语义 | 仅提供 `config/remote.json` 的**静态主机数据**，**不判断连接状态**，不注入 `remote_cwd`。新增 `Remote` Tab，选中插入 `@[refer-remote](<host_id>)`。 |
| Q5 | 失效/断连处理已取消 | 不判断连接；`remote.json` 主机列表即数据源，选中即提供该主机配置信息。 |
| Q6/Q7 | 注入字段边界（含修正） | 注入 `host_id`、`name`、`os`、`ip`、`username`、`auth_type`、`display_target`，并按用户明确要求**同时注入明文 `password`**；不注入 `private_key_path`、`passphrase`、`host_key_fingerprint`。密码按用户选择（B）随远端附件明文落库进入会话历史并按原样注入；接受该安全风险。 |
| Q8 | Remote Tab 入口范围 | 右侧 Prompt、lx 主输入（Native / Hybrid）、Agents/BTW 追问的 `@` 显示 `Remote` Tab 并支持注入；AI Web 保持仅 `Files`；OpenClaw 不展示该 Tab；Docs 编辑器不开放。 |
| Q9 | Report 历史修复范围 | 对所有**合成唤醒/汇报轮**统一禁止写 `prompt_history`（冻结 `record_history=false`），普通用户发送与 steer 不变。 |
| Q10 | 旧污染记录 | 不新增 DB 迁移；`load_prompt_history` 加载时过滤以 `<preview-result` / `<background-result` 开头的合成文本。 |
| Q11/Q12/Q13 | 状态注入机制与时机 | 参考 Recap 的自动触发 + 按 key upsert/覆盖旧值语义，但**不等 30 分钟**：QA 轮次结束后汇总累积状态；**等待用户发送第二轮时**在下一轮模型请求前自动注入；不主动起新轮唤醒。多次变化合并为一份最新快照，旧内容被覆盖。 |
| Q14 | 注入内容范围 | Preview：所有 `pending` + 最近一轮终态；Subagent/External：当前活跃 + 最近一次终态/用户关闭的 `cancelled` 条目，不无限累积久远历史；不改静态系统提示、不新增 DB 表/迁移。 |

---

## 2. 模块一：内置 Provider 模型与思考等级自动更新

### 2.1 目标与不变量

1. 内置 30 家 provider 的模型清单与 `variants` 以云端目录为准，新模型（如 `gemini-4-neon`）自动出现，旧模型（如 `gemini-4-argon`）的正确的 `minimal/low/medium/high/xhigh` 以能力声明为准。
2. DeepSeek 严格为 `none/low/high/max`（`toggle: true` + `effort: ["low","high","max"]`），绝不生成 `medium`。
3. `connect.json` 中旧的 `record.models` 不再锁死内置供应商；刷新后同时更新内存 `CATALOG`、磁盘缓存、`connect.json`（内置预设已连接记录）与运行时 `state.models.settings`。
4. 用户自定义 provider（`ai.json`）与自定义模型继续保留；云端刷新只更新内置 provider 的目录模型；用户自建模型（不在云端清单中）保留在 `record.models` 中。
5. 离线/请求失败时继续使用编译期内嵌 `presets_catalog.json` + 上次 `models_catalog_cache.json`，不报错弹窗（后台静默），不阻塞启动/聊天。

### 2.2 models.dev v2 能力解析（核心修复）

`src/config/ai/catalog_refresh.rs` 新增结构化能力解析，不再只做布尔判断：

```rust
#[derive(Debug, Clone, Default)]
struct ReasoningCaps {
    supported: bool,
    toggle: bool,
    efforts: Vec<String>,          // 过滤 "default" 与重复项，保持上游顺序
    budget: Option<(u64, u64)>,    // budget.min/max
    default: Option<String>,       // capabilities.reasoning.default.value
}

fn parse_reasoning_caps(reasoning: Option<&Value>) -> ReasoningCaps {
    let Some(object) = reasoning.and_then(Value::as_object) else {
        return ReasoningCaps::default();
    };
    let supported = object.get("supported").and_then(Value::as_bool).unwrap_or(true);
    if !supported {
        return ReasoningCaps::default();
    }
    let toggle = object.get("toggle").and_then(Value::as_bool).unwrap_or(false);
    let efforts = object
        .get("effort")
        .and_then(Value::as_array)
        .map(|items| {
            let mut out = Vec::new();
            for item in items {
                let Some(value) = item.as_str().map(str::trim).filter(|v| !v.is_empty()) else {
                    continue;
                };
                if value == "default" || out.iter().any(|v: &String| v == value) {
                    continue;
                }
                out.push(value.to_string());
            }
            out
        })
        .unwrap_or_default();
    let budget = object.get("budget").and_then(Value::as_object).and_then(|budget| {
        let min = budget.get("min").and_then(Value::as_u64)?;
        let max = budget.get("max").and_then(Value::as_u64)?;
        Some((min, max))
    });
    let default = object
        .get("default")
        .and_then(Value::as_object)
        .and_then(|default| default.get("value"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| *value != "default" && !value.is_empty())
        .map(str::to_string);
    ReasoningCaps {
        supported,
        toggle,
        efforts,
        budget,
        default,
    }
}
```

**能力到 variants 的协议映射**（对齐 `opencode-v2/packages/core/src/variant.ts:13-40,142-154,420-436`）：

| 协议/供应商 | 生成规则 | 关键点 |
|---|---|---|
| Google Gemini（非 legacy `gemini-1*`/`gemini-2*`） | effort 列表优先取 `caps.efforts`，缺省 `["low","medium","high"]`；每项生成 `{ "includeThoughts": true, "thinkingLevel": effort }`；若 `caps.toggle=true` 额外补 `none: { "includeThoughts": false, "thinkingBudget": 0 }` | `gemini-4-neon` 的 `effort` 含 `xhigh`，因此自动生成 `low/medium/high/xhigh`；不得硬编码截断 |
| Google legacy | effort/budget 映射 `thinkingBudget`：minimal 512 / low 2048 / medium 8192 / high 16000 / xhigh 24576 / max 24576 | 保持既有预算行为 |
| DeepSeek / `deepseek` 模型 | `caps.toggle` 生成 `none: { "requestExtra": { "thinking": { "type": "disabled" } } }`；effort 列表取 `caps.efforts`（缺省 `["low","high","max"]`），每项生成 `{ "reasoningEffort": level, "requestExtra": { "thinking": { "type": "enabled" } } }` | **绝不补 `medium`**，并保留 `none/max` |
| OpenAI Responses | effort 列表取 `caps.efforts`（缺省 `["low","medium","high"]`），生成 `{ "reasoningEffort": level, "reasoningSummary": "auto", "include": ["reasoning.encrypted_content"] }` | 保持既有字段 |
| Anthropic | effort 列表（缺省 `low/medium/high`）生成 `{ "effort": level }` | 若有 `budget` 优先 effort，遵循 upstream 形状 |
| Alibaba | effort 列表生成 `{ "reasoningEffort": level, "enableThinking": true }` | 保持既有字段 |
| 其他 OpenAI-compatible | effort 列表生成 `{ "reasoningEffort": level }`；`toggle` 可生成 `none` 关闭项 | 统一兜底 |
| 非 reasoning 模型 | `variants` 为空 | 不生成无效档位 |

同时保留 `protocol_reasoning_variants(provider_id, model_id, transport)` 作为**无能力元数据时的兜底生成器**，但改为供应商感知默认值：

- DeepSeek 默认 `none/low/high/max`（不再 `low/medium/high`）；
- Google 默认 `low/medium/high`；
- 其余默认 `low/medium/high`；
- 仅在 `is_reasoning_model(model_id)` 为真时生成。

新增函数签名（建议放在 `catalog_refresh.rs`，由 `verify.rs` 暴露公共变体构造函数）：

```rust
pub(crate) fn variant_params_for_effort(
    provider_id: &str,
    model_id: &str,
    transport: Option<super::ModelTransport>,
    effort: &str,
) -> Value;
```

Google 传输层 `src/chat/transport/google/mod.rs:89-108` 删除对 `xhigh` 的过滤：

```rust
let level = params
    .get("thinkingLevel")
    .or_else(|| params.get("reasoningEffort"))
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|level| !level.is_empty());
if let Some(level) = level {
    if legacy_tool_media_model(model) {
        if !thinking_config.contains_key("thinkingBudget") {
            let budget = match level {
                "minimal" => 512,
                "low" => 2048,
                "medium" => 8192,
                "high" => 16000,
                "xhigh" => 24576,
                "max" => 24576,
                _ => 16000,
            };
            thinking_config.insert("thinkingBudget".into(), json!(budget));
        }
    } else {
        // 透传 xhigh 等上游新增等级，对齐 opencode-v2 gemini.ts 开放字符串校验。
        thinking_config.insert("thinkingLevel".into(), json!(level));
    }
}
```

> `max` 在非 legacy 模型上也透传（原代码只允许 minimal/low/medium/high，漏 max 与 xhigh）。

### 2.3 覆盖式合并 `merge_provider_models`（`src/config/ai/presets.rs`）

修改 `merge_provider_models`：云端/缓存 incoming 的 `variants`、`limit`、`modalities`、`pricing` 覆盖已有内嵌值，仅保留：

- 已有 `transport`（当 incoming 未声明时）；
- 已有默认 `variant`：仅当 incoming 未声明默认且原默认仍存在于新 variants 时保留；否则回退到 `reasoning.default` 或 `"high"` 或 variants 第一项；不保留已失效的旧默认；
- 现有 `merge_provider_models` 测试断言（旧 variants 保留）需要改写为“云端 variants 覆盖旧值 + transport 保留”。

```rust
if let Some(existing) = target.get(&model_id) {
    if model.transport.is_none() {
        model.transport = existing.transport;
    }
    // 不再用 existing.variants 覆盖 incoming.variants！
    if model.variant.is_none()
        && existing
            .variant
            .as_ref()
            .is_some_and(|variant| model.variants.contains_key(variant))
    {
        model.variant = existing.variant.clone();
    }
    // pricing/limit/modalities 使用 incoming；incoming 缺失时才保留 existing
    if model.pricing.is_none() {
        model.pricing = existing.pricing.clone();
    }
    if model.limit.is_none() {
        model.limit = existing.limit;
    }
    if model.modalities.is_none() {
        model.modalities = existing.modalities.clone();
    }
}
```

并在 `parse_models_dev_catalog` 中把默认 variant 改为优先 `caps.default`（校验存在于 variants），否则 `"high"`，否则 variants 首个 key：

```rust
let default_variant = caps
    .default
    .clone()
    .filter(|candidate| variants.contains_key(candidate))
    .or_else(|| variants.contains_key("high").then(|| "high".to_string()))
    .or_else(|| variants.keys().next().cloned());
```

### 2.4 刷新时不再被 `connect.json.record.models` 锁死

`src/config/ai/catalog_refresh.rs::refresh_connected_provider_models` 调整：

1. 先调用 `refresh_models_catalog()` 拉云端目录并 `update_catalog_models()` 更新内存 `CATALOG`（已有；测试环境 `#[cfg(not(test))]` 注意保持可测）。
2. 对每个内置预设连接记录（`connect.providers` 中 `find_preset(id).is_some()`）：
   - 不再以旧 `record.models` 为底本；
   - `let catalog = default_models_for_preset(&target.id);`（已含云端最新）；
   - 若探测 `/models` 成功，将发现的新模型 ID 补入 catalog；已有模型若 catalog 有则**用 catalog 元数据**（含新 variants），catalog 没有的兜底生成；
   - 合并保留旧 `record.models` 中**云端目录与探测列表都不存在的用户自定义模型**（避免丢用户手加模型）；
   - 写回 `connect.json.record.models = Some(merged)`。
3. 对 `ai.json` 中的自定义 provider（`target.custom == true`）保持原发现逻辑，仅缺失字段补全，不覆盖用户自定义 variants。
4. `materialize_preset_provider_with_env` 与 `load_models_snapshot` 无改变；刷新完成后 `on_models_refreshed` 替换 `state.models.settings` 与 `state.connect` 并 `refresh_all_lx_status`，使 UI/新请求立即使用新模型与等级。

**关于旧 `record.models` 的自定义模型保留规则**：

```rust
pub fn merge_catalog_for_builtin_preset(
    provider_id: &str,
    transport: ProviderTransport,
    catalog: BTreeMap<String, ModelConfig>,
    previous: Option<&BTreeMap<String, ModelConfig>>,
    discovered: &[DiscoveredModel],
) -> BTreeMap<String, ModelConfig> {
    let mut out = catalog;
    // 1. catalog 没有但 /models 发现的模型：按供应商兜底生成默认 variants（DeepSeek 感知）。
    for item in discovered {
        if out.contains_key(&item.id) { continue; }
        out.insert(item.id.clone(), fallback_model_for_discovered(provider_id, transport, item));
    }
    // 2. 保留用户自建（既不在 catalog 也不在 discovered 中）的模型。
    if let Some(previous) = previous {
        for (id, model) in previous {
            if out.contains_key(id) || discovered.iter().any(|d| d.id == *id) { continue; }
            out.insert(id.clone(), model.clone());
        }
    }
    out
}
```

> 说明：旧 `record.models` 中属于 catalog 的模型会被云端最新元数据覆盖（按 Q2 确认）；用户手动修改内置模型 variants 也会被覆盖，属于已确认取舍。`transport` 若 catalog 未声明则从旧模型/预设推断保留。

### 2.5 5 分钟后台定期刷新（复用 `tick` + `next_deadline`）

不新开线程，不改事件循环结构：

1. `AppState`（`src/app/state.rs`）新增瞬态字段：
   ```rust
   /// 下一次后台模型目录刷新到期时刻。
   pub models_catalog_refresh_due: Option<Instant>,
   ```
   `Default` / 构造时初始化为 `None`；启动入队首次 `RefreshModelsCatalog` 后设置 `Some(now + 5min)`，或者由 `tick` 首次读到 `None` 时立即设置（需测试确定性）。建议在 `run_loop` 启动 push 首次刷新时同时写入 `state.models_catalog_refresh_due = Some(Instant::now() + MODELS_CATALOG_REFRESH_INTERVAL)`（工作区与 standalone 两处入口同步）。
2. `src/app/update/chat/connect/mod.rs`（或 `interaction.rs`）新增：
   ```rust
   pub const MODELS_CATALOG_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);

   pub(crate) fn tick_models_catalog_refresh(state: &mut AppState, now: Instant) -> bool {
       let Some(due) = state.models_catalog_refresh_due else { return false; };
       if now < due { return false; }
       state.models_catalog_refresh_due = Some(now + MODELS_CATALOG_REFRESH_INTERVAL);
       state.effects.push(Effect::RefreshModelsCatalog {
           pane: None,
           provider_id: None,
       });
       true
   }
   ```
   接入 `update::tick` 的返回值；`next_deadline` 加入 `state.models_catalog_refresh_due`，这样空闲无事件时事件循环也会按点唤醒。
3. `Effect::RefreshModelsCatalog` 已有静默语义：`pane: None` 失败不弹 Toast（`on_models_refresh_failed`），成功也只更新状态；不会打扰用户。防止并发重复：`RefreshModelsCatalog` 处理目前直接 `tokio::spawn`，可加一个 in-flight `AtomicBool`（`ConnectTasks` 内）避免 5 分钟到期与手动刷新并发写 `connect.json`；写回已有重新加载合并逻辑，仍建议串行化。

### 2.6 缓存版本、ETag 与内容不变去重

现有 `fetch_catalog` 已使用 `ETag` 与 304，但 `CatalogCache` 无解析版本号：若本机已有旧版解析器落盘的 `models_catalog_cache.json`（DeepSeek 含 `medium`、Gemini 缺 `xhigh`），收到 `304` 会继续复用旧缓存直到上游 ETag 变化。补充规则：

- `CatalogCache` 新增 `#[serde(default)] version: u32`，定义 `CATALOG_CACHE_VERSION: u32 = 2`：
  - `cached_catalog_models()` 启动合并时仅接受 `cache.version == CATALOG_CACHE_VERSION` 的缓存，避免旧缓存污染启动目录；
  - `fetch_catalog` 仅在 `cache.version == CATALOG_CACHE_VERSION` 时才附带 `If-None-Match`，版本不匹配时强制全量拉取并用新解析器重写缓存。
- 若 200 且解析后的模型表与当前缓存完全一致，跳过重写缓存文件与重写内存 `CATALOG`。
- **304 与 `connect.json` 同步解耦**：304 只跳过重写 `models_catalog_cache.json` 与内存 `CATALOG`；若已连接的内置预设在 `connect.json` 中的 `record.models` 与最新 `CATALOG` 存在差异（如升级后首次启动），仍需覆盖同步 `connect.json`。仅当 `CATALOG` 或 `connect.json` 实际发生变化时才触发 `ConnectEvent::ModelsRefreshed`（减少无意义 UI 重建）。
- 缓存路径保持 `<user_data_root>/config/models_catalog_cache.json`（`catalog_cache_path()` 已有）。
- 失败时保留内存中已合并的目录与上次有效缓存，后台静默 `tracing::warn!`。

### 2.7 静态维护脚本 `scripts/sync_builtin_presets.py`

同步升级脚本：从 `opencode-v2` 的 `packages/core/src/models-dev/snapshot.txt` 读取 30 家内置 provider 的模型清单、`capabilities.reasoning`（`toggle/effort/budget/default`）与 pricing，按第 2.2 节规则重新生成 `presets_catalog.json` 的 `models[].v` 与 `d`（保留现有白名单与精简字段 `i/n/l/m/v/d/p`）。这样新版本首次安装离线时也自带 `gemini-4-neon`、正确 `xhigh` 与 DeepSeek 档位。

---

## 3. 模块二：`lx` 与 `Prompt` 的 `@` 新增 Remote Item

### 3.1 数据模型与 Tab 入口

1. `src/app/prompt/mention/types.rs`：
   - `MentionTab` 追加 `Remote`；
   - 新增/调整静态列表，保持现有顺序兼容并追加 Remote：
     ```rust
     pub const ALL: [Self; 6] = [Files, RefDir, Skills, Mcp, Subagents, Remote];        // lx Native
     pub const HYBRID_ALL: [Self; 7] = [Files, RefDir, Skills, Mcp, Subagents, External, Remote];
     pub const PROMPT_ALL: [Self; 5] = [Files, RefDir, Skills, Mcp, Remote];           // Prompt + Agents/BTW
     pub const DOCS_ALL: [Self; 4] = [Files, RefDir, Skills, Mcp];                     // Docs 不开放 Remote
     pub const OPENCLAW_ALL: [Self; 4] = [Files, RefDir, Skills, Mcp];                 // Automation 不展示 Remote
     ```
   - 更新 `from_index/from_hybrid_index/from_prompt_index`、`next/prev/next_prompt/prev_prompt` 及新增 `from_docs_index` 等；
   - 新增候选条目类型：
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq)]
     pub struct RemoteMentionEntry {
         pub host_id: String,
         pub name: String,        // display_target()（无 name 时 user@ip[:port]）
         pub detail: String,      // os + target_addr + auth_type 摘要，纯展示
     }
     ```
2. `src/app/state/lx/panels.rs::mention_tabs`：
   - AiWeb → `[Files]`；
   - `LxEntry::Automation`（OpenClaw）→ `OPENCLAW_ALL`；
   - `mention_minimal`（Agents 追问）→ `PROMPT_ALL`；
   - Hybrid → `HYBRID_ALL`；
   - Native → `ALL`。
   - BTW 若走 `Lx` 主编辑器/同一 `mention_tabs` 逻辑，确认走 `ALL`（含 Remote）；实现时核对 `BtwThreadState` 的编辑器构造，确保包含 Remote。
3. **`Prompt` 与 `Docs` 的实例级隔离（关键）**：`state.docs` 复用 `Prompt` 结构、共调 `MentionState::switch_tab` / `set_tab` 及 `ui::right_panel::prompt::panels::mention_panel_data`。因此 `MentionState` 必须持有实例级允许列表（如 `allow_remote: bool` 或 `tabs: &'static [MentionTab]`，默认 `PROMPT_ALL`，`state.docs` 初始化时显式设为 `DOCS_ALL`）：
   - `MentionState::tabs()` 返回该实例的 Tab 切片；
   - `switch_tab` / `set_tab` 仅在 `self.tabs()` 内循环与校验，禁止写死 `next_prompt`/`prev_prompt`；
   - `mention_panel_data(prompt, width)` 读取 `prompt.mention_tabs()` 渲染顶栏 Tab；
   - `src/app/update/docs/editor.rs:372` 的 `MentionTab::from_prompt_index(tab)` 改为 `MentionTab::from_docs_index(tab)`。
4. `src/ui/main_content/lx/mention.rs::tab_label`：`MentionTab::Remote => text::MENTION_TAB_REMOTE`（`"Remote"`）；
   `src/ui/right_panel/prompt/panels.rs::MentionPanelData.tabs` 从定长 `[PanelTab; 4]` 改为 `Vec<PanelTab<'static>>`，由 `prompt.mention_tabs()` 动态生成；`mention_panel_data` 新增 `Remote` 分支渲染 `filtered_remote_hosts()`，空态英文 `"No remote hosts configured"` 或过滤无匹配 `"no matches"`。
5. 文案统一放 `src/ui/text.rs` / `src/ui/text/remote.rs` 英文常量，例如 `MENTION_TAB_REMOTE = "Remote"`、`LX_MENTION_REMOTE_EMPTY = "No remote hosts configured"`。

### 3.2 数据同步（只读 `RemoteSettings` 快照，不查连接）

- `MentionState`（`src/app/prompt/mention/mod.rs`）与 `LxMention`（`src/app/state/lx/mention.rs`）新增 `remote_hosts: Vec<RemoteMentionEntry>` 及 `set_remote_hosts(Vec<RemoteMentionEntry>) -> bool`（返回是否变化并 `refresh_if_active`）；过滤方法 `filtered_remote_hosts()` 按 query 对 `host_id` / `name` / `detail` 做大小写不敏感子串匹配。
- 同步来源：`AppState.remote_config.hosts`（`src/app/state.rs:378`，由启动加载及 `event/mod.rs:158-160` 配置热重载更新）。构建条目：
  ```rust
  fn remote_mention_entries(settings: &RemoteSettings) -> Vec<RemoteMentionEntry> {
      settings.hosts.iter().map(|host| RemoteMentionEntry {
          host_id: host.id.clone(),
          name: host.display_target(),
          detail: format!(
              "{} · {}{}{}",
              host.os.map(RemoteOs::as_str).unwrap_or("unknown"),
              host.target_addr(),
              if matches!(host.auth_type, RemoteAuthType::Password) { " · password" } else { " · publickey" },
              if host.name.trim().is_empty() { String::new() } else { format!(" · {}", host.name) },
          ),
      }).collect()
  }
  ```
- 触发同步位置：
  - 打开/刷新 `@` 面板、切换 Tab、`@` 查询变化时，在 `app/update/editor.rs`（Prompt）与 `app/update/pane.rs` / `panels.rs`（lx）将当前 `state.remote_config` 的派生快照写入对应 editor；`remote_config` 变更事件处也同步已打开编辑器；
  - 纯状态无 IO、不判断 SSH 连接，满足 Q4。

### 3.3 插入格式

- 非 plain（Prompt、lx 主输入、BTW 等）：`format_reference(ReferKind::Remote, Path::new(&host_id))` → **`@[refer-remote](<host_id>) `**。
- `plain=true`（Agents 追问）：为满足“可注入”，Remote 也插入 `@[refer-remote](<host_id>) `（不再退化成纯文本 `@name`），并在 Agents/BTW 路径的上下文装配中同样解析/注入 `<remote_reference>`。
- `ReferKind`（`src/app/markdown/refer.rs`）新增 `Remote`：`as_str -> "remote"`、`parse("remote")`；同步 `src/ui/markdown.rs` token 高亮映射、`src/app/markdown/refer_shortcut.rs` 快捷标签 `"refer-remote"`、删除/选区解析自动生效。
- `src/app/state/lx/mention.rs::confirm` 与 `src/app/prompt/mention/mod.rs::confirm` 增加 `MentionTab::Remote` 分支：取 `filtered_remote_hosts().get(ref_active)`，支持 `plain` 布尔但都返回 marker；`secondary_count()` / `view()` / `switch_tab` / `set_tab` / `force_tab` 全部补齐 `Remote`。
- `src/app/prompt/mention/mod.rs::switch_tab`、`tab_at` 鼠标点击（`ui/right_panel/prompt/editor.rs`、`ui/main_content/lx/mention.rs`）通过 above 列表动态处理。

### 3.4 发送解析与持久化（明文密码落库）

1. `MessageAttachmentKind`（`src/db/chat/attachment.rs`）新增 `Remote`：`as_str -> "remote"`、`parse("remote")`；`serde` snake_case 自动兼容。无需 Schema 迁移（DB `kind` 列为 TEXT，无 CHECK 约束；实现时核对 `migration` 无枚举 CHECK）。
2. `prepare_user_message_with_spans`（`src/chat/prepare.rs:219-366`）新增 `ReferKind::Remote` 分支，并通过新增包装入口（如 `prepare_user_message_with_remote` 或 `PrepareOptions<'a> { remote: Option<&'a RemoteSettings> }`）透传 `&RemoteSettings`，保留原有 4 个便捷函数默认 `remote: None` 以避免波及大量现有调用与测试：
   - 解析 `reference.path.trim()` 为 `host_id`；
   - 从传入的 `RemoteSettings` 静态配置中查找 host（不查连接）；
   - 构造 `RemoteReferenceSnapshot` 并序列化存入附件：
     ```rust
     #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
     pub struct RemoteReferenceSnapshot {
         pub host_id: String,
         pub name: String,
         pub os: Option<String>,
         pub ip: String,
         pub username: String,
         pub auth_type: String,
         pub display_target: String,
         pub password: String, // 用户明确要求注入并明文落库
     }
     ```
   - 落附件：`kind: MessageAttachmentKind::Remote`、`label: host.display_target()`、`source_path: Some(serde_json::to_string(&snapshot)?)`（复用现有 TEXT 列，不新增列/迁移；`mime/width/height: None`），`marker_start/end` 覆盖 `@[refer-remote](...) `；
   - host 不存在时仍保留 marker 文本但与其它 reference 一样跳过附件（不阻止发送），实现时可记 warning；此分支不用连接状态。
3. `src/chat/prepare.rs::render_user_references_block_for_cwd` 中 `MessageAttachmentKind::Remote` `continue`（与 Skill/Subagent/External 一样走专用块，避免重复注入）。
4. 新增专用注入块函数（放 `src/chat/prepare.rs`，提供**附件版**与**纯文本版**两个入口共用渲染器）：
   - `remote_reference_blocks(attachments: &[MessageAttachmentMeta]) -> Vec<String>`：供主会话（`stream_start` / `steer`）与 BTW（`src/chat/btw.rs`）使用；
   - `remote_reference_blocks_from_text(text: &str, remote: &RemoteSettings) -> Vec<String>`：解析文本中的 `@[refer-remote](host_id)` 并查静态配置，供**无附件表**的 Agents 追问（`src/event/chat/subagent/snapshot.rs:476-489` → `src/chat/agent/exec/subagent/context.rs::child_context`）使用。
   - **空密码字段规则**：`password` 仅在非空时输出该行（`password` 认证且配置了密码时原样输出，`publickey` 且密码为空时省略 `password=` 行，避免输出误导性的空密码字段）。
   ```rust
   fn render_remote_reference_xml(snapshot: &RemoteReferenceSnapshot) -> String {
       let mut lines = vec![
           "<remote_reference>".to_string(),
           format!("host_id={}", escape_xml_attr(&snapshot.host_id)),
           format!("name={}", escape_xml_attr(&snapshot.name)),
           format!("os={}", escape_xml_attr(snapshot.os.as_deref().unwrap_or("unknown"))),
           format!("display_target={}", escape_xml_attr(&snapshot.display_target)),
           format!("ip={}", escape_xml_attr(&snapshot.ip)),
           format!("username={}", escape_xml_attr(&snapshot.username)),
           format!("auth_type={}", escape_xml_attr(&snapshot.auth_type)),
       ];
       if !snapshot.password.is_empty() {
           lines.push(format!("password={}", escape_xml_attr(&snapshot.password)));
       }
       lines.push(
           "note=\"Static remote host configuration from remote.json. This reference does not imply an active SSH connection.\""
               .to_string(),
       );
       lines.push("</remote_reference>".to_string());
       lines.join("\n")
   }
   ```
   - 仅当轮注入，不写入 system prompt；遵循 `code-writing-standards.md` 模型可见文本全英文；
   - 调用点精确落位：
     - 主会话：`src/event/chat/stream_start.rs`（`skill_blocks` 附近）调用 `remote_reference_blocks(&draft_attachments)`；
     - Steer：`src/event/chat/steer.rs`（`refs_block` 附近）调用 `remote_reference_blocks`；
     - BTW：`src/chat/btw.rs:190-235`（`BtwContextInput` 透传 `remote: &RemoteSettings`，由 `src/event/chat/btw/run.rs` 传入 `&state.remote_config`），复用 `prepare` + `remote_reference_blocks`；
     - Agents 追问：`src/event/chat/subagent/snapshot.rs:476-489` / `src/chat/agent/exec/subagent/context.rs::child_context` 调用 `remote_reference_blocks_from_text` 注入当前追问轮上下文。
   - 历史消息回放时附件 `label` 已在用户消息下方显示 `@Remote: <display_target>`；`src/ui/main_content/lx/history/paint.rs:733-766` 增加 `MessageAttachmentKind::Remote` 前缀与样式（`USER_REF_REMOTE_PREFIX = "@Remote: "` 之类，英文文案与 style token 统一放 `ui/text`、`ui/style`）；`src/chat/prepare.rs:536-538` skip 分支加入 Remote。
5. AI Web / OpenClaw：`src/chat/prepare/web.rs` 不会遇到 Remote（入口不展示 Remote Tab）；`openclaw/mentions.rs` 无需处理。

> **安全提示（已确认接受）**：按 Q7 选择 B，`password` 会进入模型请求上下文、用户消息附件元数据与 SQLite 会话历史（`source_path` JSON）。`RemoteHostConfig` 的 Debug 仍保持脱敏；不新增任何日志打印密码；会话导出/DB 备份需自行注意。若要改为不落库，可后续仅调整 `source_path` 存储 host_id + 请求时解析，不需要改其他协议。

---

## 4. 模块三：Preview Report 污染输入历史修复

### 4.1 根因链路（复现）

1. Daemon 提交 Preview（`src/event/daemon.rs:443-614`）构造 `StartTurnRequest { prompt: format_wakeup_report(...), subagent_report_json: Some(...) }`。
2. Daemon 服务端 `handle_start_turn`（`src/daemon/coordinator/engine.rs:402-416`）把 `req.prompt` 写入 `target.lx.input` → `update::try_send` → `RequestState::Committing { draft: "<preview-result...>" }` → `guard_begin_turns` → `on_turn_committed` 在 `src/app/update/chat/mod.rs:480-482` 调 `record_main_history` → `Effect::RecordPromptHistory` → SQLite `prompt_history`。
3. Daemon 客户端收到 `TurnSubmitted`（`src/app/update/chat/daemon.rs:188-190`）也调用 `record_main_history`，若请求是合成唤醒同样会写。
4. 本地无 DB/session 的 Preview fallback（`src/event/chat/preview.rs:259-281`）直接设置 `RequestState::Committing`，同样被 `on_turn_committed` 记录。
5. Agents/BTW `/report`、Web `/report` 只调用 `fill_main_input` 填草稿（不写历史）；自动 subagent/external 报告走 `begin_report_batch_with_ids → on_report_batch_committed`（不经过 `on_turn_committed`），经排查不会污染 `prompt_history`。

### 4.2 修复：合成轮冻结 `record_history = false`

1. `RequestState::Committing`（`src/app/state/lx/chat.rs:111-114`）增加字段：
   ```rust
   Committing {
       generation: u64,
       draft: String,
       /// 该轮是否允许在 DB ack 后写入 prompt_history；合成汇报/唤醒轮为 false。
       record_history: bool,
   },
   ```
   更新所有构造/模式匹配（`src/app/update/chat/mod.rs`、`daemon.rs`、`event/chat/preview.rs`、`event/daemon.rs` 等）。
2. `try_send_internal` 普通用户提交传 `record_history: true`；提供内部入口供 Daemon 服务端合成轮使用（保持 `try_send` 公开签名不变）：
   ```rust
   pub fn try_send_synthetic(state: &mut AppState, pane: PaneId) -> bool {
       try_send_inner(state, pane, SubmitKind::SyntheticReport)
   }
   ```
   `handle_start_turn`（`engine.rs:405-409`）改为：
   ```rust
   let submitted = if req.subagent_report_json.is_some() {
       if req.attachments.is_empty() {
           update::try_send_synthetic(state, pane)
       } else {
           update::try_send_synthetic_with_prebuilt_attachments(state, pane, req.attachments.clone())
       }
   } else if req.attachments.is_empty() {
       update::try_send(state, pane)
   } else {
       update::try_send_with_prebuilt_attachments(state, pane, req.attachments.clone())
   };
   ```
   （也可给 `TrySendOptions { record_history: bool }`，实现时选最小改动且不破坏现有调用。）
3. 本地 Preview fallback（`event/chat/preview.rs:264-267`）设置 `record_history: false`。
4. `on_turn_committed` 读取 `record_history`：
   ```rust
   let (frozen_draft, frozen_spans, promoting_steers, record_history) = { ... };
   if record_history && !has_non_inline_attachment(&committed.attachments) {
       crate::app::update::pane::record_main_history(state, &frozen_draft, &frozen_spans);
   }
   ```
5. Daemon 客户端 `TurnSubmitted` 路径（含 SSE 竞态防护）：
   - `StartTurnResponse` 与 `DaemonClientEvent::TurnSubmitted` 显式携带 `record_history: bool`（由服务端 `req.subagent_report_json.is_none()` 得出）；
   - `src/app/update/chat/daemon.rs:158-190` 存在两种合法分支：
     - `RequestState::Committing { record_history: local_allow, .. }`（`was_committing == true`）：仅当 `local_allow && event.record_history` 为真时写入历史；
     - `RequestState::Streaming { .. }`（SSE 先于 HTTP 回执到达，`was_committing == false`）：**必须以 `event.record_history` 为准**，不得无条件调用 `record_main_history`；
   - 全仓库其余 `RequestState::Committing` 构造点（如 `steer.rs:347`、`openclaw.rs:447` 与 20+ 单测）按语义显式填 `record_history: true`（仅合成轮为 `false`）。
6. 旧数据清理：`src/db/service.rs::load_prompt_history` 映射记录时过滤：
   ```rust
   fn is_synthetic_report_history_text(text: &str) -> bool {
       let trimmed = text.trim_start();
       trimmed.starts_with("<preview-result") || trimmed.starts_with("<background-result")
   }
   ```
   过滤后的条目不再 `replace_all` 进内存 `PromptHistory`（保持旧→新顺序与上限）；不新增 DB 迁移（旧行留在 SQLite 但不显示，新轮不再写入）。同时 `PromptHistory::normalized` 可在 `record_entry` 入口加同样防护（双保险）。

---

## 5. 模块四：Preview / Subagent / External 状态自动注入

### 5.1 设计原则（对齐 Recap 的 upsert 合并语义 + 现有 `turn_env` 差量）

- **不主动唤醒**：状态变化只在下一次模型请求装配时进入 `<turn_context><runtime_context>`；用户发送第二轮消息时正好触发。
- **QA 轮次结束后汇总**：每轮 `stream_start` 都按当前 DB/内存状态重建完整 `runtime_summary`，`turn_env::build_turn_context_delta` 与上一轮基线比较，只在变化时下发一份完整最新快照（同 key 新态覆盖旧态，不拼接旧块）。这与 Recap 的按 message upsert 覆盖旧内容语义一致，但不等 30 分钟、不新增定时任务。
- **同一轮内的取消必须先于摘要构建（注意拆分借用块）**：`src/event/chat/stream_start.rs:79-330` 原先长时间持有 `state.pane_anywhere(key.pane)` 不可变借用，而 `bypass_cancel`（`:335`）需要 `&mut AppState` 遍历更新各窗格。实施时必须在 `FrozenModel::resolve` 校验成功后拆分借用：先计算 `bypass_cancel` 并释放不可变借用 → 执行 DB `cancel_pending_previews_by_message` 与内存 `mark_cancelled` → 再借用 `pane` 构建 `runtime_summary` 与 `context::assemble`，保证用户发新消息绕过 Preview 的**同一轮**请求即注入 `status=cancelled`，且模型校验失败提前返回时不会误取消 Preview。
- **不改静态系统提示**（保持 prompt cache），**不新增 DB 表/Schema 迁移**。

### 5.2 注入格式（英文，模型可见）

在 `<runtime_context>` 内现有 `<subagents>` / `<external_agents>` 之外新增 `<previews>`，并在 subagent/external 摘要中保留最近终态：

```xml
<runtime_context>
<previews>
- round=1 format=grill_me status=cancelled note="cancelled by user; do not wait for submission"
</previews>
<subagents>
- path=executor id=agent-1 nickname=Turing role=executor status=cancelled stopped_by_user=true · fix auth
</subagents>
<external_agents>
- id=ext-1 provider=opencode status=cancelled stopped_by_user=true cwd=/repo · task
</external_agents>
</runtime_context>
```

规则：

| 类别 | 保留条目 | 说明 |
|---|---|---|
| Preview | 所有 `pending` 轮次 + 最近一轮终态（`submitted` / `cancelled`，按 `id` 最大者） | DB `list_preview_items` 已有；字段 `round`、`format`、`status`、可选 `note`；pending 标 `awaiting user submission`；submitted 标 `submitted (already returned via <preview-result>)`；cancelled 标 `cancelled; do not wait for submission`。下一轮新 Preview 出现后旧终态被替换；不累积历史。 |
| Subagent | 现有活跃项与 `completed/failed` 维持不变 + 额外保留最近 **1** 条 `cancelled`（优先用户停止，带 `stopped_by_user=true`） | 主会话 `src/event/chat/subagent/snapshot.rs::known_subagent_lines` 不再无条件丢弃 `Cancelled`，而是从 `Cancelled` 条目中选最近 1 条（优先 `streams.user_stopped`，按 `completed_at_ms`/`created_at_ms` 最大）并附 `note="closed; do not resume or send input unless the user asks"`；总条数/字节上限维持 8 条 / 1024B。子 agent 侧 `src/chat/agent/exec/subagent/context.rs:519` 保持不展示 `Cancelled`。 |
| External | 现有活跃项与 `completed/failed/interrupted` 维持不变 + 额外保留最近 **1** 条 `cancelled`/`stopped`（带 `stopped_by_user=true`） | 主会话 `src/event/chat/hybrid/snapshot.rs::known_external_lines` 同上规则；`streams.hybrid.user_stopped` 或 DB 终态投影 `stopped_by_user=true`；上限维持 8 条 / 1024B。 |

具体函数：

- 新增 `src/event/chat/preview/snapshot.rs`（或 `src/event/chat/preview_snapshot.rs`，放 event 层避免 app 访问 DB）：
  ```rust
  pub(crate) fn known_preview_lines(
      database: Option<&Database>,
      session_id: &str,
  ) -> Option<String> {
      let db = database?;
      let records = db.list_preview_items(session_id).ok()?;
      if records.is_empty() { return None; }
      let mut lines: Vec<String> = records
          .iter()
          .filter(|r| r.status == PreviewStatus::Pending)
          .map(preview_line)
          .collect();
      if let Some(last) = records.iter().rev().find(|r| r.status != PreviewStatus::Pending) {
          lines.push(preview_line(last));
      }
      // 限制最多展示 8 条 / 约 512B
      Some(format!("<previews>\n{}\n</previews>", lines.join("\n")))
  }

  fn preview_line(r: &PreviewItemRecord) -> String {
      let note = match r.status {
          PreviewStatus::Pending => "awaiting user submission",
          PreviewStatus::Submitted => "submitted; already returned via <preview-result>",
          PreviewStatus::Cancelled => "cancelled; do not wait for submission",
      };
      format!(
          "- round={} format={} status={} note=\"{}\"",
          r.round_index, r.format, r.status.as_str(), note
      )
  }
  ```
- `stream_start.rs` 在现有 summary 组装处追加：
  ```rust
  if let Some(preview_summary) = super::preview::snapshot::known_preview_lines(
      persistence.database(), &key.session,
  ) {
      append_summary(&mut summary, &preview_summary);
  }
  ```
  `subagent::known_subagent_lines` 与 `hybrid::snapshot::known_external_lines` 更新过滤与保留最近终态逻辑（补 `stopped_by_user` 与 `note`），现有结构有上限保护。
- `build_turn_context_delta` 无需改结构：它已经按整块 `runtime_context` 字符串比较；摘要变化即发新块，旧块在历史里自然被新快照覆盖语义取代（模型看到最新 `<runtime_context>`）；摘要完全清空时沿用 `<runtime_context>none</runtime_context>`。

### 5.3 触发矩阵（何时看到更新）

| 场景 | 何时取消/变更 | 模型何时看到提示 |
|---|---|---|
| 用户发新消息绕过 pending Preview | `stream_start` 在摘要前调用 `cancel_pending_previews_by_message` + 内存 `mark_cancelled` | **同一轮** `<turn_context>` 中 `status=cancelled` |
| 流中 steer 绕过 Preview | `steer.rs` 现有取消逻辑先落库/内存，再装配 steer 上下文 | 同一 steer 请求/下一轮 |
| 发布新 Preview 轮次自动作废旧 pending | `insert_preview_pending` 原子置旧为 cancelled | 后续下一次请求（旧轮 cancelled + 新轮 pending） |
| 启动恢复残留 pending 转 cancelled | `recover_stale_preview_items` 已落库 | 用户下一次发送时的下一轮 |
| 手动取消 Preview（`Effect::CancelPreview`） | DB `mark_preview_cancelled` + 内存 `mark_cancelled` | 用户下一次发送时的下一轮（不主动唤醒） |
| 用户 Stop subagent / 关闭 external | 状态/标记写入内存与 DB（`stopped_by_user` / cancelled） | 下一轮摘要含 `status=cancelled stopped_by_user=true` |
| Preview 提交成功 | 已有 `<preview-result>` 唤醒轮携带答案 | 后续摘要不再报旧 pending，只保留最近 submitted 行 |

### 5.4 与 `turn_env` 的交互注意点

- `runtime_summary` 变化频率只在状态变化时发生，稳定期间不会刷新 prompt cache。
- 若摘要从 Some 变为 None（例如所有状态消失），`build_turn_context_delta` 输出 `<runtime_context>none</runtime_context>`；确保 Preview 最近终态保留策略不会导致每轮抖动（同一字符串重复比较相等即不注入）。
- `decision: 仅在下一轮请求前注入`，不修改 `Effect::CancelPreview` 为唤醒轮，不新增后台定时器。

---

## 6. 测试与验证计划

### 6.1 单元测试（按模块拆分同层 `tests.rs`）

1. **模型目录**：
   - `catalog_refresh`：解析 models.dev v2 DeepSeek（`toggle:true, effort:["low","high","max"]`）→ variants 精确为 `none/low/high/max`，不含 `medium`；解析 Gemini 4 Neon（`effort:["low","medium","high","xhigh"]`）→ 含 `xhigh` 且 `thinkingLevel="xhigh"`；legacy Gemini budget 映射；pricing/limit/modalities 更新。
   - `presets`：`merge_provider_models` 云端 variants 覆盖旧内嵌；transport/合法默认 variant 保留；旧默认失效回退。
   - `verify`：发现模型兜底 DeepSeek 不生成 medium；`merge_catalog_for_builtin_preset` 覆盖旧 record.models 但保留用户自建模型。
   - `transport/google`：`variant_params.thinkingLevel="xhigh"` 正确写入 `generationConfig.thinkingConfig.thinkingLevel`；legacy 模型 budget 映射不越界。
   - 定时刷新：`tick_models_catalog_refresh` 到点推一次 Effect、重置 5 分钟、不重复；`next_deadline` 包含该 deadline；`on_models_refresh_failed(None)` 静默。
2. **Remote item**：
   - `MentionTab` 各列表与循环/索引；Prompt/Lx 过滤、空态、confirm 插入 `@[refer-remote](id) `；OpenClaw/Docs/AI Web 不含 Remote。
   - `prepare`：`@[refer-remote](host_id)` 生成 `MessageAttachmentKind::Remote` 附件，`source_path` JSON 含 `password` 及全部字段、无 `private_key_path/passphrase/fingerprint`；缺失 host 跳过不阻断；`remote_reference_blocks` 英文 XML 转义与去重；`render_user_references_block` 不重复输出 Remote。
   - UI：Prompt 与 lx 面板渲染 Remote Tab/条目；历史 user 消息 `@Remote:` 前缀。
3. **历史污染**：
   - `Committing` `record_history=false` 时 `on_turn_committed` 不调用 `record_main_history`、不产生 Effect；普通发送仍记录。
   - Daemon `handle_start_turn` 带 `subagent_report_json` 不再写历史；本地 preview fallback 不写；`TurnSubmitted` 合成标记不写。
   - `load_prompt_history` 过滤 `<preview-result` / `<background-result`（含前导空白）旧记录；普通历史保留顺序与上限。
4. **状态注入**：
   - `known_preview_lines`：pending + 最近终态（cancelled/submitted）；多条 pending；空无输出；上限。
   - `known_subagent_lines` / `known_external_lines`：cancelled 最近终态保留且带 `stopped_by_user=true`，久远终态不堆积，活跃项仍优先。
   - `stream_start`：用户新消息绕过 pending Preview 时摘要/组装请求包含 `status=cancelled`；同一状态两轮不重复注入；状态变化后仅发一份最新完整 `<runtime_context>`（旧内容覆盖语义）；`<turn_context>` 基线回放测试。

### 6.2 验证命令（实现完成后按影响范围执行）

```bash
rtk cargo fmt
rtk cargo clippy --all-targets -- -D warnings
rtk cargo test --lib
rtk cargo test
```

### 6.3 用户手工 TUI/设置页确认

- 连接内置 provider（含 DeepSeek、Google Gemini 4 Neon）后确认模型列表自动出现/更新，Ctrl+T 思考等级：DeepSeek 无 medium、有 none/low/high/max；Gemini Neon 有 low/medium/high/xhigh；等待/手动刷新不破坏当前选择。
- Prompt/lx 输入 `@` 切到 `Remote`，选择主机插入 `@[refer-remote](host_id) `；发送后检查用户消息卡 `@Remote:` 与模型请求注入 `<remote_reference>`（含 password）；确认 Agents/BTW、AI Web/OpenClaw/Docs 入口差异符合预期。
- 触发 Preview 提交/取消、Subagent/External 停止后，再发送下一轮消息，确认模型理解已取消/已关闭；检查 `↑` 输入历史不再出现 `<preview-result>`。

---

## 7. 文件变更预估（实现阶段参考，遵守单文件 < 1000 行红线）

| 模块 | 文件 | 变更 |
|---|---|---|
| Provider | `src/config/ai/catalog_refresh.rs` | 解析 ReasoningCaps、生成 variants、覆盖合并、刷新写回、去重 |
| Provider | `src/config/ai/presets.rs` | `merge_provider_models` 覆盖策略、默认 variant 校验 |
| Provider | `src/config/ai/verify.rs` | 兜底 variants 供应商感知、`merge_catalog_for_builtin_preset` |
| Provider | `src/chat/transport/google/mod.rs` | 放行 `xhigh`/`max` `thinkingLevel` 与 legacy budget |
| Provider | `src/app/state.rs`、`src/event/mod.rs`、`src/event/standalone.rs`、`src/app/update/interaction.rs`、`src/app/effects.rs`、`src/app/update/chat/connect/events.rs` | 5 分钟定时刷新 deadline/tick/静默状态更新 |
| Provider | `scripts/sync_builtin_presets.py`、`src/config/ai/presets_catalog.json` | 静态兜底目录同步模型与 variants |
| Remote | `src/app/prompt/mention/types.rs`、`src/app/prompt/mention/mod.rs`、`src/app/state/lx/mention.rs`、`src/app/state/lx/panels.rs`、`src/app/update/editor.rs`、`src/app/update/docs/editor.rs`、`src/app/update/pane.rs` | Remote Tab、实例级 Prompt/Docs 隔离、快照同步、过滤与插入 |
| Remote | `src/ui/main_content/lx/mention.rs`、`src/ui/right_panel/prompt/panels.rs`、`src/ui/text.rs`、`src/ui/text/remote.rs`、`src/ui/style/*` | Tab/条目/空态/历史样式 |
| Remote | `src/app/markdown/refer.rs`、`src/app/markdown/refer_shortcut.rs`、`src/ui/markdown.rs`、`src/db/chat/attachment.rs`、`src/chat/prepare.rs`、`src/chat/btw.rs`、`src/event/chat/stream_start.rs`、`src/event/chat/steer.rs`、`src/event/chat/btw/run.rs`、`src/event/chat/subagent/snapshot.rs`、`src/chat/agent/exec/subagent/context.rs`、`src/ui/main_content/lx/history/paint.rs` | Remote 引用语法、附件、XML 注入（附件版 + 纯文本版）、历史渲染 |
| History | `src/app/state/lx/chat.rs`、`src/app/update/chat/mod.rs`、`src/app/update/chat/daemon.rs`、`src/event/chat/preview.rs`、`src/event/daemon.rs`、`src/daemon/coordinator/engine.rs`、`src/daemon/protocol*`、`src/db/service.rs`、`src/app/state/prompt_history.rs` | `record_history` 冻结、合成轮跳过、旧历史过滤 |
| State 注入 | `src/event/chat/preview/snapshot.rs`（新）、`src/event/chat/stream_start.rs`、`src/event/chat/steer.rs`、`src/event/chat/subagent/snapshot.rs`、`src/event/chat/hybrid/snapshot.rs` | `<previews>` 摘要、最近终态保留、取消顺序前移 |

> 实际实施前先逐文件 `wc -l` 核对并在 `task.md` 中记录；超过 1000 行的大文件通过新子模块/辅助函数拆分，不新增顶层模块。

---

## 8. 后续增量演进与最终落地设计（Phase 6 & Review 修复）

在 Phase 1–5 完成后，结合实机测试与多轮 Grill Me 盘问，对数据库迁移、状态注入时机、UI 呈现与 Daemon 实时同步进行了以下收敛与补强：

### 8.1 数据库 Schema 演进（v53 / v54）
- **DB v53（`src/db/migration/v53_remote_attachment.rs`）**：重建 `agent_message_attachment` 表，将 `kind CHECK` 约束扩展至包含 `'remote'`，支持 `@[refer-remote]` 附件完整落库与 `/resume` 恢复。
- **DB v54（`src/db/chat/context_injection.rs`、`src/db/migration/schema/recent.rs`）**：新增 `agent_context_injection` 表，同时支持：
  - **轮中工具边界内联记录**（`message_id = Some, position = Some, sequence = None`）：与 `part`/`tool`/`hook` 共用消息内 `position` 编号空间；
  - **空闲/轮末独立时间线记录**（`message_id = None, position = None, sequence = Some`）：与消息/提示/检查点共用 `sequence` 编号空间，并在下一条用户消息之前自动合并连续多次用户侧变更到同一张卡片。
  - `/rewind` 清理 `sequence >= target_sequence` 并随 `RewindView` 重载；`/fork` 在 `copy_fork_rows` 中同步复制边界内的内联与独立注入记录。

### 8.2 终态注入收紧、轮中/空闲即时落卡与 `<turn_aborted>`
- **终态注入收紧**：`<subagents>` / `<external_agents>` 剔除 Agent 主动 `close` 产生的冗余 `cancelled`，仅保留**全部** `stopped_by_user=true`（修复 `Stop all` 多子任务仅保留 1 条的遗漏）；`<previews>` 剔除已通过 `<preview-result>` 返回的 `submitted`，仅保留 `pending` 与用户取消的 `cancelled`。
- **三态注入与落卡时机**：
  1. **主 Agent 空闲时**：取消 Preview 或手动停止 Subagent/External 立刻落盘并在消息列表末尾显示 `◆ Context injected`（不唤醒模型），连续操作原位合并为 `N updates`；
  2. **主 Agent 工作中（有后续工具）**：在下一工具边界经 `AgentHostRequest::RuntimeStateUpdates` 顺带注入模型上下文，并按 `(assistant_message_id, position)` 落盘展示内联 `◆ Context injected` 卡片（不额外追加采样）；
  3. **主 Agent 工作中（无后续工具、直接输出最终正文）**：在主轮封口瞬间（本地 `event/chat/mod.rs` 与 Daemon `coordinator/engine.rs`）自动将未消费更新刷出为末尾独立卡片并广播 `StandaloneContextInjectionUpserted`。
- **`<turn_aborted>` 在途工具清单**：`format_turn_aborted_marker` 在存在被打断的在途工具时追加 `Interrupted in-flight tools (not completed): ...`（最多 8 个去重工具名，不伪造 `tool_result`）；无在途工具时保持原文不变。

### 8.3 `◆ Context injected` 卡片、时间线去重与 UI 打磨
- **卡片样式**：单行折叠标题（无 `├─`/`└─`、无 `▸`），单项显示 `◆ Context injected · Preview|Subagent|External`，多项显示 `◆ Context injected · N updates`，点击整卡任意行独立展开/收起；UI 仅展示用户侧/异常状态（`stopped_by_user=true`、Preview `pending`/`cancelled`），常规 `running`/`completed` 名册不弹卡片刷屏。
- **跨条目事件去重**：`timeline.rs` 与 `snapshot.rs` 按事件键（`subagent:<id>`、`external:<id>`、`preview:<round>:<status>`）逐行去重，避免轮中内联注入或空闲独立卡片展示过的事件在下一轮用户消息上方重复弹卡或重复渲染旧行。
- **其他打磨**：`@[refer-*]` 全类型差异化高亮色（Remote 珊瑚红 Indexed 204 等）；独立 `lx` 启动加载 `remote.json` 并全入口同步；`parse_ai_with_connect` 启动自愈失效 `default_model`；`RecapRunning` 菱形加载闪烁修复；Daemon 实时同步 `turn_context`、`ContextInjectionAppended` 与 `StandaloneContextInjectionUpserted`。

### 8.4 代码审查与修复记录
- 详见 [`review.md`](./review.md)（3 路并行 `explore` subagent 分域审查，按 P0–P2 列出全部 11 项问题并已完成修复与验证）。
