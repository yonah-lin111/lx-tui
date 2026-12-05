//! 模型 Token 单价（`ModelPricing` / `ModelPricingTier`）、目录计费解析与供应商可读名称解析。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AiSettings, ModelConfig, ProviderConfig, presets};

/// 单个长上下文分档单价（USD / 1,000,000 tokens）。
///
/// 对齐 `opencode-v2` `Model.Cost` 的 `tier: { type: "context", size }`：
/// 当单次请求总输入上下文 `context > context_gt` 时命中该档；
/// 同时命中多档时取 `context_gt` 最大的那一档，未填字段逐项继承基础单价。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingTier {
    /// 上下文 token 阈值（严格大于该值触发本档，如 `200_000`）。
    #[serde(alias = "context_gt")]
    pub context_gt: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_read")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_write")]
    pub cache_write: Option<f64>,
}

impl ModelPricingTier {
    fn has_any(&self) -> bool {
        self.input.is_some()
            || self.output.is_some()
            || self.cache_read.is_some()
            || self.cache_write.is_some()
    }

    fn has_positive(&self) -> bool {
        self.input.unwrap_or(0.0) > 0.0
            || self.output.unwrap_or(0.0) > 0.0
            || self.cache_read.unwrap_or(0.0) > 0.0
            || self.cache_write.unwrap_or(0.0) > 0.0
    }
}

/// 模型 Token 单价（单位：USD / 1,000,000 tokens），支持可选长上下文分档。
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricing {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_read")]
    pub cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", alias = "cache_write")]
    pub cache_write: Option<f64>,
    /// 可选上下文分档单价（如 `>200k`）；为空时不序列化，保持旧配置 JSON 整洁。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tiers: Vec<ModelPricingTier>,
}

impl ModelPricing {
    /// 零单价常量（用于 OAuth 订阅 / 本地推理 / 显式免费模型，与 `None` 未知区分）。
    pub fn zero() -> Self {
        Self {
            input: Some(0.0),
            output: Some(0.0),
            cache_read: Some(0.0),
            cache_write: Some(0.0),
            tiers: Vec::new(),
        }
    }

    /// 是否至少配置了一项有效单价。
    pub fn has_any(&self) -> bool {
        self.input.is_some()
            || self.output.is_some()
            || self.cache_read.is_some()
            || self.cache_write.is_some()
            || self.tiers.iter().any(ModelPricingTier::has_any)
    }

    /// 是否至少有一项大于 0 的正数单价（用于过滤免费/聚合渠道的 0 单价占位）。
    pub fn has_positive(&self) -> bool {
        self.input.unwrap_or(0.0) > 0.0
            || self.output.unwrap_or(0.0) > 0.0
            || self.cache_read.unwrap_or(0.0) > 0.0
            || self.cache_write.unwrap_or(0.0) > 0.0
            || self.tiers.iter().any(ModelPricingTier::has_positive)
    }

    /// 是否显式声明为免费（至少有一项单价且全部基础与分档单价均为 0）。
    pub fn is_explicit_free(&self) -> bool {
        self.has_any() && !self.has_positive()
    }

    /// 按总上下文 token 数（`context_tokens = total_input`）解析生效的基础 4 项单价。
    ///
    /// 对齐 `opencode-v2/packages/core/src/session/usage.ts::calculateCost`：
    /// 选出满足 `context_tokens > tier.context_gt` 且 `tier.context_gt` 最大的分档，
    /// 未填字段逐项继承基础单价。
    pub fn effective_rates(&self, context_tokens: u64) -> (f64, f64, f64, f64) {
        let matched = self
            .tiers
            .iter()
            .filter(|tier| context_tokens > tier.context_gt)
            .max_by_key(|tier| tier.context_gt);
        let pick = |tier_val: Option<f64>, base_val: Option<f64>| -> f64 {
            tier_val
                .or(base_val)
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0)
        };
        match matched {
            Some(tier) => (
                pick(tier.input, self.input),
                pick(tier.output, self.output),
                pick(tier.cache_read, self.cache_read),
                pick(tier.cache_write, self.cache_write),
            ),
            None => (
                pick(None, self.input),
                pick(None, self.output),
                pick(None, self.cache_read),
                pick(None, self.cache_write),
            ),
        }
    }

    /// 服务档倍率缩放（对齐 `opencode-v2/models-dev.ts::modeCost`）：
    /// 仅缩放基础 4 项并按 `1e10` 舍入，上下文分档保持不变。
    pub fn apply_multiplier(&mut self, factor: f64) {
        if !factor.is_finite() || factor < 0.0 {
            return;
        }
        let scale = |slot: &mut Option<f64>| {
            if let Some(val) = *slot {
                *slot = Some((val * factor * 1e10).round() / 1e10);
            }
        };
        scale(&mut self.input);
        scale(&mut self.output);
        scale(&mut self.cache_read);
        scale(&mut self.cache_write);
    }

    /// 从配置 JSON Value（支持 camelCase、snake_case、`tiers`、`context_over_200k`）解析单价。
    pub fn from_json_value(value: &Value) -> Option<Self> {
        let obj = value.as_object()?;
        let non_neg = |key1: &str, key2: &str| -> Option<f64> {
            obj.get(key1)
                .or_else(|| obj.get(key2))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite() && *v >= 0.0)
        };
        let mut tiers_map: BTreeMap<u64, ModelPricingTier> = BTreeMap::new();
        if let Some(over) = obj.get("context_over_200k").and_then(Value::as_object) {
            let tier = parse_flat_tier(200_000, over);
            if tier.has_any() {
                tiers_map.insert(tier.context_gt, tier);
            }
        }
        if let Some(items) = obj.get("tiers").and_then(Value::as_array) {
            for item in items {
                let Some(tier_obj) = item.as_object() else {
                    continue;
                };
                let context_gt = tier_obj
                    .get("contextGt")
                    .or_else(|| tier_obj.get("context_gt"))
                    .and_then(Value::as_u64)
                    .or_else(|| {
                        tier_obj
                            .get("tier")
                            .and_then(Value::as_object)
                            .and_then(|t| t.get("size"))
                            .and_then(Value::as_u64)
                    });
                let Some(context_gt) = context_gt else {
                    continue;
                };
                let tier = parse_flat_tier(context_gt, tier_obj);
                if tier.has_any() {
                    tiers_map.insert(context_gt, tier);
                }
            }
        }
        let pricing = Self {
            input: non_neg("input", "input"),
            output: non_neg("output", "output"),
            cache_read: non_neg("cacheRead", "cache_read"),
            cache_write: non_neg("cacheWrite", "cache_write"),
            tiers: tiers_map.into_values().collect(),
        };
        pricing.has_any().then_some(pricing)
    }

    /// 统一解析 `models.dev` v2 嵌套 `cost.text.*`（含 `overrides` 上下文分档）与 v1 扁平 `cost`。
    pub fn from_catalog_cost(value: &Value) -> Option<Self> {
        if let Some(text) = value.get("text").and_then(Value::as_object) {
            return parse_v2_text_cost(text);
        }
        Self::from_json_value(value)
    }

    /// 转为标准 camelCase JSON Value。
    pub fn to_json_value(&self) -> Option<Value> {
        if !self.has_any() {
            return None;
        }
        serde_json::to_value(self).ok()
    }
}

fn non_neg_f64(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
}

fn parse_flat_tier(context_gt: u64, obj: &serde_json::Map<String, Value>) -> ModelPricingTier {
    let cache = obj.get("cache").and_then(Value::as_object);
    let cache_read = non_neg_f64(obj.get("cacheRead"))
        .or_else(|| non_neg_f64(obj.get("cache_read")))
        .or_else(|| cache.and_then(|c| non_neg_f64(c.get("read"))));
    let cache_write = non_neg_f64(obj.get("cacheWrite"))
        .or_else(|| non_neg_f64(obj.get("cache_write")))
        .or_else(|| cache.and_then(extract_v2_cache_write));
    ModelPricingTier {
        context_gt,
        input: non_neg_f64(obj.get("input")),
        output: non_neg_f64(obj.get("output")),
        cache_read,
        cache_write,
    }
}

fn extract_v2_cache_read(cache: &serde_json::Map<String, Value>) -> Option<f64> {
    let read = cache.get("read")?;
    non_neg_f64(Some(read)).or_else(|| {
        read.as_object()
            .and_then(|obj| non_neg_f64(obj.get("price")))
    })
}

fn parse_ttl_seconds(key: &str) -> Option<u64> {
    let trimmed = key.trim();
    let (num_str, mult) = if let Some(s) = trimmed.strip_suffix('s') {
        (s, 1u64)
    } else if let Some(m) = trimmed.strip_suffix('m') {
        (m, 60u64)
    } else if let Some(h) = trimmed.strip_suffix('h') {
        (h, 3600u64)
    } else if let Some(d) = trimmed.strip_suffix('d') {
        (d, 86_400u64)
    } else {
        return None;
    };
    num_str
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mult))
}

fn extract_v2_cache_write(cache: &serde_json::Map<String, Value>) -> Option<f64> {
    fn first_write(node: Option<&Value>) -> Option<f64> {
        let node = node?;
        if let Some(n) = non_neg_f64(Some(node)) {
            return Some(n);
        }
        if let Some(obj) = node.as_object() {
            if let Some(price) = non_neg_f64(obj.get("price")) {
                return Some(price);
            }
            // 对齐 opencode-v2 `cacheWrite()`：优先取最短 TTL 档位（如 `5m` 优先于 `1h`），
            // 避免 `serde_json::Map`（BTreeMap 字典序）把 `"1h"` 排在 `"5m"` 前面；
            // 同时兼容数值形态与 `{ "price": 3.75 }` 对象形态。
            let mut best_ttl: Option<(u64, f64)> = None;
            let mut fallback: Option<f64> = None;
            for (k, val) in obj {
                let Some(n) = non_neg_f64(Some(val))
                    .or_else(|| val.as_object().and_then(|o| non_neg_f64(o.get("price"))))
                else {
                    continue;
                };
                if let Some(secs) = parse_ttl_seconds(k) {
                    if best_ttl.is_none_or(|(best, _)| secs < best) {
                        best_ttl = Some((secs, n));
                    }
                } else if fallback.is_none() {
                    fallback = Some(n);
                }
            }
            if let Some((_, price)) = best_ttl {
                return Some(price);
            }
            if let Some(price) = fallback {
                return Some(price);
            }
        }
        if let Some(arr) = node.as_array() {
            for item in arr {
                if let Some(n) = first_write(Some(item)) {
                    return Some(n);
                }
            }
        }
        None
    }
    first_write(cache.get("write")).or_else(|| {
        cache
            .get("explicit")
            .and_then(Value::as_object)
            .and_then(|exp| first_write(exp.get("write")))
    })
}

fn json_u64_threshold(value: Option<&Value>) -> Option<u64> {
    let val = value?;
    if let Some(u) = val.as_u64() {
        return Some(u);
    }
    let f = val.as_f64()?;
    if f.is_finite() && f >= 0.0 && f.fract() == 0.0 && f <= u64::MAX as f64 {
        Some(f as u64)
    } else {
        None
    }
}

fn parse_v2_context_gt(when: Option<&Value>) -> Option<u64> {
    let obj = when?.as_object()?;
    if obj.len() != 1 {
        return None;
    }
    let ctx = obj.get("context")?.as_object()?;
    if let Some(gt) = json_u64_threshold(ctx.get("gt")) {
        return Some(gt);
    }
    if let Some(gte) = json_u64_threshold(ctx.get("gte")) {
        return Some(gte.saturating_sub(1));
    }
    None
}

fn parse_v2_text_cost(text: &serde_json::Map<String, Value>) -> Option<ModelPricing> {
    let inp = text.get("input").and_then(Value::as_object);
    let out = text.get("output").and_then(Value::as_object);
    if inp.is_none() && out.is_none() {
        return None;
    }
    let per_token = |side: Option<&serde_json::Map<String, Value>>| -> bool {
        side.and_then(|s| s.get("unit"))
            .and_then(Value::as_str)
            .is_none_or(|unit| unit == "token")
    };
    if !per_token(Some(text)) || !per_token(inp) || !per_token(out) {
        return Some(ModelPricing::zero());
    }
    let base_in = inp.and_then(|m| non_neg_f64(m.get("price")));
    let base_out = out.and_then(|m| non_neg_f64(m.get("price")));
    let cache_obj = inp
        .and_then(|m| m.get("cache"))
        .or_else(|| text.get("cache"))
        .and_then(Value::as_object);
    let base_read = cache_obj.and_then(extract_v2_cache_read);
    let base_write = cache_obj.and_then(extract_v2_cache_write);

    let mut tiers_map: BTreeMap<u64, ModelPricingTier> = BTreeMap::new();
    if let Some(overrides) = inp
        .and_then(|m| m.get("overrides"))
        .and_then(Value::as_array)
    {
        for ov in overrides {
            let Some(ov_obj) = ov.as_object() else {
                continue;
            };
            let Some(gt) = parse_v2_context_gt(ov_obj.get("when")) else {
                continue;
            };
            let entry = tiers_map.entry(gt).or_insert_with(|| ModelPricingTier {
                context_gt: gt,
                ..ModelPricingTier::default()
            });
            if let Some(p) = non_neg_f64(ov_obj.get("price")) {
                entry.input = Some(p);
            }
            if let Some(c) = ov_obj.get("cache").and_then(Value::as_object) {
                if let Some(r) = extract_v2_cache_read(c) {
                    entry.cache_read = Some(r);
                }
                if let Some(w) = extract_v2_cache_write(c) {
                    entry.cache_write = Some(w);
                }
            }
        }
    }
    if let Some(overrides) = out
        .and_then(|m| m.get("overrides"))
        .and_then(Value::as_array)
    {
        for ov in overrides {
            let Some(ov_obj) = ov.as_object() else {
                continue;
            };
            let Some(gt) = parse_v2_context_gt(ov_obj.get("when")) else {
                continue;
            };
            let entry = tiers_map.entry(gt).or_insert_with(|| ModelPricingTier {
                context_gt: gt,
                ..ModelPricingTier::default()
            });
            if let Some(p) = non_neg_f64(ov_obj.get("price")) {
                entry.output = Some(p);
            }
        }
    }
    if let Some(cache) = cache_obj {
        if let Some(read_overrides) = cache
            .get("read")
            .and_then(Value::as_object)
            .and_then(|r| r.get("overrides"))
            .and_then(Value::as_array)
        {
            for ov in read_overrides {
                let Some(ov_obj) = ov.as_object() else {
                    continue;
                };
                let Some(gt) = parse_v2_context_gt(ov_obj.get("when")) else {
                    continue;
                };
                if let Some(p) = non_neg_f64(ov_obj.get("price")) {
                    tiers_map
                        .entry(gt)
                        .or_insert_with(|| ModelPricingTier {
                            context_gt: gt,
                            ..ModelPricingTier::default()
                        })
                        .cache_read = Some(p);
                }
            }
        }
        if let Some(write_overrides) = cache
            .get("write")
            .and_then(Value::as_object)
            .and_then(|w| w.get("overrides"))
            .and_then(Value::as_array)
        {
            for ov in write_overrides {
                let Some(ov_obj) = ov.as_object() else {
                    continue;
                };
                let Some(gt) = parse_v2_context_gt(ov_obj.get("when")) else {
                    continue;
                };
                if let Some(p) = non_neg_f64(ov_obj.get("price")) {
                    tiers_map
                        .entry(gt)
                        .or_insert_with(|| ModelPricingTier {
                            context_gt: gt,
                            ..ModelPricingTier::default()
                        })
                        .cache_write = Some(p);
                }
            }
        }
    }

    let pricing = ModelPricing {
        input: base_in,
        output: base_out,
        cache_read: base_read,
        cache_write: base_write,
        tiers: tiers_map
            .into_values()
            .filter(ModelPricingTier::has_any)
            .collect(),
    };
    pricing.has_any().then_some(pricing)
}

impl ModelConfig {
    /// 解析模型配置的 Token 单价（USD / 1,000,000 tokens）。
    pub fn parsed_pricing(&self) -> Option<ModelPricing> {
        self.pricing
            .as_ref()
            .and_then(ModelPricing::from_json_value)
    }
}

/// 判断 URL 是否指向本机回环推理服务（`localhost` / `127.0.0.1` / `::1`）。
pub fn is_local_base_url(base_url: Option<&str>) -> bool {
    let Some(raw) = base_url.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let rest = raw
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(raw)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = if let Some(bracketed) = rest.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or_default()
    } else {
        rest.split(':').next().unwrap_or_default()
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

/// 判断 URL 是否为 OpenAI ChatGPT / Codex OAuth 订阅端点。
pub fn is_chatgpt_oauth_base_url(base_url: Option<&str>) -> bool {
    base_url.is_some_and(|url| {
        url.to_ascii_lowercase()
            .contains("chatgpt.com/backend-api/codex")
    })
}

/// 无运行时 `AiSettings` 时的内置目录计费解析（同步执行零计费护栏）。
pub fn resolve_billing_pricing_from_catalog(
    provider_id: &str,
    model_id: &str,
    base_url: Option<&str>,
    is_oauth_subscription: bool,
) -> Option<ModelPricing> {
    let provider_id = provider_id.trim();
    let model_id = model_id.trim();
    if model_id.is_empty() {
        return None;
    }
    if provider_id.eq_ignore_ascii_case("openai")
        && (is_oauth_subscription || is_chatgpt_oauth_base_url(base_url))
    {
        return Some(ModelPricing::zero());
    }
    if provider_id.eq_ignore_ascii_case("lmstudio") || is_local_base_url(base_url) {
        return Some(ModelPricing::zero());
    }
    if let Some(exact) = presets::catalog_model_pricing_exact(provider_id, model_id) {
        return Some(exact);
    }
    presets::catalog_model_pricing(provider_id, model_id)
}

/// 判断某供应商条目是否为未修改名称的内置预设（避免将 `anthropic` 重写为 `Anthropic` 造成新老数据分裂）。
fn is_unmodified_preset(key: &str, provider: &ProviderConfig) -> bool {
    presets::find_preset(key)
        .or_else(|| presets::find_preset(&provider.id))
        .is_some_and(|spec| {
            key == spec.id && provider.id == spec.id && provider.name.trim() == spec.name
        })
}

impl AiSettings {
    fn find_provider_entry(&self, provider_id: &str) -> Option<&ProviderConfig> {
        self.providers.get(provider_id).or_else(|| {
            self.providers
                .values()
                .find(|p| p.id == provider_id || p.name.trim() == provider_id)
        })
    }

    /// 按四层计费护栏解析指定供应商与模型的计费单价：
    /// 1. OpenAI ChatGPT / Codex OAuth 订阅 → 强制 `$0`；
    /// 2. 本地推理（`lmstudio` 或 `localhost`/`127.0.0.1`/`::1` 且未显式配正数价）→ 强制 `$0`；
    /// 3. 精确供应商（配置 → 同供应商内置目录）命中显式免费或正数单价 → 立即返回（绝不跨供应商串价）；
    /// 4. 精确供应商完全无单价记录时，再跨供应商兜底查找正数参考价（兼容自定义中转站）。
    pub fn resolve_billing_pricing(
        &self,
        provider_id: &str,
        model_id: &str,
        base_url: Option<&str>,
        is_oauth_subscription: bool,
    ) -> Option<ModelPricing> {
        let provider_id = provider_id.trim();
        let model_id = model_id.trim();
        if model_id.is_empty() {
            return None;
        }
        let provider = self.find_provider_entry(provider_id);
        let effective_base_url = base_url.or_else(|| provider.map(|p| p.options.base_url.as_str()));
        let provider_is_oauth = is_oauth_subscription
            || provider.is_some_and(|p| {
                p.extra
                    .get("lxAuthSource")
                    .and_then(Value::as_str)
                    .is_some_and(|s| s == "oauth")
            });

        // 规则 1：OpenAI ChatGPT / Codex OAuth 订阅强制 $0。
        if provider_id.eq_ignore_ascii_case("openai")
            && (provider_is_oauth || is_chatgpt_oauth_base_url(effective_base_url))
        {
            return Some(ModelPricing::zero());
        }

        let find_in = |models: &BTreeMap<String, ModelConfig>| -> Option<ModelPricing> {
            models
                .get(model_id)
                .and_then(ModelConfig::parsed_pricing)
                .or_else(|| {
                    models
                        .values()
                        .find(|m| m.id == model_id)
                        .and_then(ModelConfig::parsed_pricing)
                })
        };

        // 规则 2：本地推理（lmstudio 或本机回环且未手动配正数价）强制 $0。
        if provider_id.eq_ignore_ascii_case("lmstudio") {
            return Some(ModelPricing::zero());
        }
        if is_local_base_url(effective_base_url) {
            if let Some(explicit) = provider.and_then(|p| find_in(&p.models))
                && explicit.has_positive()
            {
                return Some(explicit);
            }
            return Some(ModelPricing::zero());
        }

        // 规则 3 & 4：精确供应商（运行时配置 → 同供应商内置目录）命中即止，包括显式免费模型。
        if let Some(pricing) = provider.and_then(|p| find_in(&p.models)) {
            return Some(pricing);
        }
        if let Some(pricing) = presets::catalog_model_pricing_exact(provider_id, model_id) {
            return Some(pricing);
        }

        // 规则 5：精确供应商无单价记录时，跨供应商查找正数参考价（兼容自定义中转站）。
        if let Some(pricing) = self
            .providers
            .values()
            .filter_map(|p| find_in(&p.models))
            .find(ModelPricing::has_positive)
        {
            return Some(pricing);
        }
        if let Some(pricing) = self.providers.values().find_map(|p| find_in(&p.models)) {
            return Some(pricing);
        }
        presets::catalog_model_pricing(provider_id, model_id)
    }

    /// 按优先级查询指定供应商与模型的 Token 单价（USD / 1,000,000 tokens）。
    pub fn resolve_model_pricing(&self, provider_id: &str, model_id: &str) -> Option<ModelPricing> {
        self.resolve_billing_pricing(provider_id, model_id, None, false)
    }

    /// 将自定义供应商内部标识（如 `provider-alq374`）解析为可读展示名（`provider.name`）。
    ///
    /// 优先匹配 `self.providers` 的键或 `provider.id`；内置未改名预设保持稳定 ID（如 `anthropic`）。
    pub fn resolve_provider_name(&self, provider_id: &str) -> String {
        let trimmed = provider_id.trim();
        if trimmed.is_empty() {
            return "unknown".to_string();
        }
        if let Some(provider) = self.providers.get(trimmed)
            && !is_unmodified_preset(trimmed, provider)
        {
            let name = provider.name.trim();
            if !name.is_empty() {
                return name.to_string();
            }
        }
        for (key, provider) in &self.providers {
            if provider.id == trimmed && !is_unmodified_preset(key, provider) {
                let name = provider.name.trim();
                if !name.is_empty() {
                    return name.to_string();
                }
            }
        }
        trimmed.to_string()
    }

    /// 返回自定义供应商内部 ID 到可读展示名（`provider.name`）的映射表（仅含名称非空且与 ID 不同的项）。
    pub fn provider_name_map(&self) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for (key, provider) in &self.providers {
            if is_unmodified_preset(key, provider) {
                continue;
            }
            let name = provider.name.trim();
            if !name.is_empty() {
                if key != name {
                    map.insert(key.clone(), name.to_string());
                }
                if provider.id != name {
                    map.insert(provider.id.clone(), name.to_string());
                }
            }
        }
        map
    }
}
