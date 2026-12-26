//! 云端 `models.dev` 模型目录同步与已连接供应商的实时模型刷新。
//!
//! 对齐 `opencode-dev/packages/core/src/models-dev.ts`：优先拉取
//! `models.opencode.ai/experimental/v2.0/api.json`，失败时回退 `models.dev/api.json`；
//! 响应带 `ETag` 时缓存到 `config/models_catalog_cache.json`，同时把模型合入进程内
//! 预设目录（[`super::presets::update_catalog_models`]），使后续物化立即使用最新模型。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::connect::{
    connect_path_for_ai_path, load_connect, materialize_preset_provider, save_connect,
};
use super::presets::{default_models_for_preset, find_preset, update_catalog_models};
use super::verify::{
    fetch_provider_models, merge_catalog_for_builtin_preset, merge_discovered_models_for_preset,
    protocol_reasoning_variants, toggle_off_variant_params, variant_params_for_effort,
};
use super::{AiConfigError, ModelConfig, ModelLimit, ProviderTransport, user_data_root};

/// 主目录地址（experimental v2，仅请求聊天/决策/图像模型）。
pub const PRIMARY_CATALOG_URL: &str =
    "https://models.opencode.ai/experimental/v2.0/api.json?type=chat,decision,image";

/// 回退目录地址（models.dev v1 全量目录）。
pub const FALLBACK_CATALOG_URL: &str = "https://models.dev/api.json";

/// 目录响应体上限。
const MAX_CATALOG_BYTES: usize = 32 * 1024 * 1024;

/// 缓存解析版本：解析规则升级（如新增 capabilities.reasoning effort/toggle 解析）时递增，
/// 避免旧缓存配合 304 Not Modified 锁死过期的 variants。
const CATALOG_CACHE_VERSION: u32 = 2;

/// 云端目录缓存路径：`<user_data_root>/config/models_catalog_cache.json`。
pub fn catalog_cache_path() -> Result<PathBuf, AiConfigError> {
    Ok(user_data_root()?
        .join("config")
        .join("models_catalog_cache.json"))
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogCache {
    #[serde(default)]
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    #[serde(default)]
    models: BTreeMap<String, BTreeMap<String, ModelConfig>>,
}

/// 启动时读取磁盘缓存（缺失/损坏/旧版本返回空表，仅保留 30 家内置白名单）。
#[cfg(not(test))]
pub(crate) fn cached_catalog_models() -> BTreeMap<String, BTreeMap<String, ModelConfig>> {
    load_cache()
        .filter(|cache| cache.version == CATALOG_CACHE_VERSION)
        .map(|cache| {
            cache
                .models
                .into_iter()
                .filter(|(provider_id, _)| super::presets::is_builtin_provider(provider_id))
                .collect()
        })
        .unwrap_or_default()
}

fn load_cache() -> Option<CatalogCache> {
    let path = match catalog_cache_path() {
        Ok(path) => path,
        Err(error) => {
            tracing::warn!(error = %error, "model catalog cache path is unavailable");
            return None;
        }
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "model catalog cache is unreadable");
            return None;
        }
    };
    match serde_json::from_str(&text) {
        Ok(cache) => Some(cache),
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "model catalog cache is malformed");
            None
        }
    }
}

fn save_cache(cache: &CatalogCache) -> Result<(), AiConfigError> {
    let body = serde_json::to_string_pretty(cache)
        .map_err(|error| AiConfigError::Invalid(format!("serialize failed: {error}")))?;
    super::save_private_json(&catalog_cache_path()?, &format!("{body}\n"))
}

/// 解析 `models.dev` v2 / v1 JSON 为 `provider_id -> model_id -> ModelConfig`。
///
/// 过滤 `status == "deprecated"` 的模型；提取 `limit.context` / `limit.output`、
/// `modalities`，并在 `capabilities.reasoning`（或 v1 `reasoning`）为 true/对象时
/// 生成 low/medium/high 思考等级。
pub fn parse_models_dev_catalog(
    json_text: &str,
) -> Result<BTreeMap<String, BTreeMap<String, ModelConfig>>, String> {
    let root: Value = serde_json::from_str(json_text)
        .map_err(|error| format!("invalid catalog json: {error}"))?;
    let providers = root
        .as_object()
        .ok_or_else(|| "catalog must be a JSON object".to_string())?;
    let mut out = BTreeMap::new();
    for (provider_key, provider_value) in providers {
        let Some(provider) = provider_value.as_object() else {
            continue;
        };
        let provider_id = provider
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(provider_key);
        if !super::presets::is_builtin_provider(provider_id) {
            continue;
        }
        let Some(models_value) = provider.get("models").and_then(Value::as_object) else {
            continue;
        };
        let mut models = BTreeMap::new();
        for (model_key, model_value) in models_value {
            let Some(model) = model_value.as_object() else {
                continue;
            };
            if model.get("status").and_then(Value::as_str) == Some("deprecated") {
                continue;
            }
            if model
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| kind != "chat")
            {
                continue;
            }
            let id = model
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .unwrap_or(model_key);
            let name = model
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .unwrap_or(id)
                .to_string();
            let transport = model.get("api").and_then(Value::as_object).and_then(|api| {
                api.contains_key("responses")
                    .then_some(super::ModelTransport::OpenaiResponses)
            });
            let (variants, default_variant) =
                reasoning_variants_and_default(provider_id, id, transport, model);
            models.insert(
                id.to_string(),
                ModelConfig {
                    id: id.to_string(),
                    name,
                    transport,
                    limit: parse_limit(model.get("limit")),
                    modalities: parse_modalities(model.get("modalities")),
                    variants,
                    variant: default_variant,
                    pricing: parse_pricing(model.get("cost").or_else(|| model.get("pricing"))),
                    extra: serde_json::Map::new(),
                },
            );
        }
        out.insert(provider_id.to_string(), models);
    }
    Ok(out)
}

fn parse_pricing(value: Option<&Value>) -> Option<Value> {
    value
        .and_then(super::ModelPricing::from_catalog_cost)
        .and_then(|p| p.to_json_value())
}

fn parse_limit(value: Option<&Value>) -> Option<ModelLimit> {
    let limit = value?.as_object()?;
    let context = limit.get("context").and_then(Value::as_u64);
    let output = limit.get("output").and_then(Value::as_u64);
    if context.is_none() && output.is_none() {
        return None;
    }
    Some(ModelLimit {
        context: context.unwrap_or(0),
        output: output.unwrap_or(0),
    })
}

fn parse_modalities(value: Option<&Value>) -> Option<Value> {
    let modalities = value?.as_object()?;
    let input = modalities.get("input").and_then(Value::as_array);
    let output = modalities.get("output").and_then(Value::as_array);
    if input.is_none() && output.is_none() {
        return None;
    }
    let input = normalize_modalities(input);
    let output = normalize_modalities(output);
    Some(json_object(input.as_ref(), output.as_ref()))
}

/// models.dev v2 把图片输入写成 MIME（`image/png` 等）：归一为 `image` 并去重。
fn normalize_modalities(items: Option<&Vec<Value>>) -> Option<Vec<Value>> {
    let items = items?;
    let mut normalized: Vec<Value> = Vec::with_capacity(items.len());
    for item in items {
        let value = match item.as_str() {
            Some(text) if text.starts_with("image/") => Value::String("image".to_string()),
            _ => item.clone(),
        };
        if !normalized.contains(&value) {
            normalized.push(value);
        }
    }
    Some(normalized)
}

fn json_object(input: Option<&Vec<Value>>, output: Option<&Vec<Value>>) -> Value {
    let mut object = serde_json::Map::new();
    if let Some(input) = input {
        object.insert("input".to_string(), Value::Array(input.clone()));
    }
    if let Some(output) = output {
        object.insert("output".to_string(), Value::Array(output.clone()));
    }
    Value::Object(object)
}

#[derive(Debug, Clone, Default)]
struct ReasoningCaps {
    supported: bool,
    toggle: bool,
    efforts: Vec<String>,
    default: Option<String>,
}

fn parse_reasoning_caps(reasoning: Option<&Value>) -> ReasoningCaps {
    match reasoning {
        Some(Value::Bool(true)) => ReasoningCaps {
            supported: true,
            ..ReasoningCaps::default()
        },
        Some(Value::Object(object)) => {
            let supported = object
                .get("supported")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            if !supported {
                return ReasoningCaps::default();
            }
            let toggle = object
                .get("toggle")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let efforts = object
                .get("effort")
                .and_then(Value::as_array)
                .map(|items| {
                    let mut out = Vec::new();
                    for item in items {
                        let Some(value) = item.as_str().map(str::trim).filter(|v| !v.is_empty())
                        else {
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
                default,
            }
        }
        _ => ReasoningCaps::default(),
    }
}

fn reasoning_variants_and_default(
    provider_id: &str,
    model_id: &str,
    transport: Option<super::ModelTransport>,
    model: &serde_json::Map<String, Value>,
) -> (BTreeMap<String, Value>, Option<String>) {
    let reasoning = model
        .get("capabilities")
        .and_then(Value::as_object)
        .and_then(|capabilities| capabilities.get("reasoning"))
        .or_else(|| model.get("reasoning"));
    let caps = parse_reasoning_caps(reasoning);
    if !caps.supported {
        return (BTreeMap::new(), None);
    }
    let variants = if caps.efforts.is_empty() && !caps.toggle {
        protocol_reasoning_variants(provider_id, model_id, transport)
    } else {
        let mut out = BTreeMap::new();
        if caps.toggle
            && let Some(none_params) = toggle_off_variant_params(provider_id, model_id, transport)
        {
            out.insert("none".to_string(), none_params);
        }
        let is_deepseek =
            provider_id == "deepseek" || model_id.to_ascii_lowercase().contains("deepseek");
        let default_efforts: &[&str] = if is_deepseek {
            &["low", "high", "max"]
        } else {
            &["low", "medium", "high"]
        };
        if caps.efforts.is_empty() {
            for level in default_efforts {
                out.insert(
                    (*level).to_string(),
                    variant_params_for_effort(provider_id, model_id, transport, level),
                );
            }
        } else {
            for level in &caps.efforts {
                if level == "none" {
                    if let Some(none_params) =
                        toggle_off_variant_params(provider_id, model_id, transport)
                    {
                        out.insert("none".to_string(), none_params);
                    }
                    continue;
                }
                out.insert(
                    level.clone(),
                    variant_params_for_effort(provider_id, model_id, transport, level),
                );
            }
        }
        out
    };
    let default_variant = caps
        .default
        .filter(|candidate| variants.contains_key(candidate))
        .or_else(|| variants.contains_key("high").then(|| "high".to_string()))
        .or_else(|| variants.keys().next().cloned());
    (variants, default_variant)
}

enum FetchedCatalog {
    NotModified,
    Fetched {
        models: BTreeMap<String, BTreeMap<String, ModelConfig>>,
        etag: Option<String>,
    },
}

/// 拉取云端目录并合入进程内目录；返回本次目录中的模型总数。
pub async fn refresh_models_catalog() -> Result<usize, String> {
    refresh_models_catalog_with_status()
        .await
        .map(|(count, _)| count)
}

/// 拉取云端目录并合入进程内目录；返回 `(模型总数, 目录是否发生实质变化)`。
pub(crate) async fn refresh_models_catalog_with_status() -> Result<(usize, bool), String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| format!("http client init failed: {error}"))?;
    let cache = load_cache();
    let mut last_error = None;
    for url in [PRIMARY_CATALOG_URL, FALLBACK_CATALOG_URL] {
        match fetch_catalog(&client, url, cache.as_ref()).await {
            Ok(FetchedCatalog::NotModified) => {
                let Some(cache) = cache.as_ref() else {
                    last_error = Some("catalog returned 304 without a cache".to_string());
                    continue;
                };
                let filtered: BTreeMap<String, BTreeMap<String, ModelConfig>> = cache
                    .models
                    .iter()
                    .filter(|(provider_id, _)| super::presets::is_builtin_provider(provider_id))
                    .map(|(provider_id, models)| (provider_id.clone(), models.clone()))
                    .collect();
                if filtered.len() != cache.models.len() {
                    let shrunk = CatalogCache {
                        version: CATALOG_CACHE_VERSION,
                        source: cache.source.clone(),
                        etag: cache.etag.clone(),
                        models: filtered.clone(),
                    };
                    if let Err(error) = save_cache(&shrunk) {
                        tracing::warn!(error = %error, "failed to shrink model catalog cache");
                    }
                }
                let count = count_models(&filtered);
                tracing::debug!(count, url, "model catalog 304 not modified");
                return Ok((count, false));
            }
            Ok(FetchedCatalog::Fetched { models, etag }) => {
                let count = count_models(&models);
                let unchanged = cache.as_ref().is_some_and(|existing| {
                    existing.version == CATALOG_CACHE_VERSION && existing.models == models
                });
                let metadata_changed = cache.as_ref().is_none_or(|existing| {
                    existing.etag != etag || existing.source.as_deref() != Some(url)
                });
                let next_cache = CatalogCache {
                    version: CATALOG_CACHE_VERSION,
                    source: Some(url.to_string()),
                    etag,
                    models: models.clone(),
                };
                if unchanged {
                    if metadata_changed && let Err(error) = save_cache(&next_cache) {
                        tracing::warn!(error = %error, "failed to persist rotated model catalog cache metadata");
                    }
                    tracing::debug!(count, url, "model catalog 200 unchanged");
                    return Ok((count, false));
                }
                if let Err(error) = save_cache(&next_cache) {
                    tracing::warn!(error = %error, "failed to persist model catalog cache");
                }
                update_catalog_models(models);
                return Ok((count, true));
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| "model catalog refresh failed".to_string()))
}

async fn fetch_catalog(
    client: &reqwest::Client,
    url: &str,
    cache: Option<&CatalogCache>,
) -> Result<FetchedCatalog, String> {
    let mut request = client.get(url).header("Accept", "application/json");
    if let Some(cache) = cache
        && cache.version == CATALOG_CACHE_VERSION
        && cache.source.as_deref() == Some(url)
        && cache
            .models
            .iter()
            .filter(|(id, _)| super::presets::is_builtin_provider(id))
            .flat_map(|(_, models)| models.values())
            .any(|model| model.pricing.is_some())
        && let Some(etag) = cache.etag.as_deref()
    {
        request = request.header("If-None-Match", etag);
    }
    let response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            "catalog request timed out".to_string()
        } else {
            "catalog request failed".to_string()
        }
    })?;
    if response.status() == reqwest::StatusCode::NOT_MODIFIED {
        return Ok(FetchedCatalog::NotModified);
    }
    let status = response.status();
    if !status.is_success() {
        return Err(format!("catalog fetch failed (HTTP {})", status.as_u16()));
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let text = response
        .text()
        .await
        .map_err(|_| "catalog response could not be read".to_string())?;
    if text.len() > MAX_CATALOG_BYTES {
        return Err("catalog response too large".to_string());
    }
    let models = parse_models_dev_catalog(&text)?;
    if count_models(&models) == 0 {
        return Err("catalog response contained no models".to_string());
    }
    Ok(FetchedCatalog::Fetched { models, etag })
}

fn count_models(models: &BTreeMap<String, BTreeMap<String, ModelConfig>>) -> usize {
    models.values().map(BTreeMap::len).sum()
}

struct RefreshTarget {
    id: String,
    name: String,
    transport: ProviderTransport,
    base_url: String,
    api_key: String,
    custom: bool,
}

/// 刷新已连接供应商的模型列表：先尽力同步云端目录，再逐个调用 `/models`。
///
/// `provider_id` 为 `None` 时刷新 `connect.json` 中全部已连接预设；指定 id 时支持
/// 预设或 `ai.json` 自定义供应商。单个供应商失败不会阻断其它供应商；全部失败
/// 且没有任何模型更新时返回错误。
pub async fn refresh_connected_provider_models(
    ai_path: &Path,
    provider_id: Option<&str>,
) -> Result<usize, String> {
    refresh_connected_provider_models_with_status(ai_path, provider_id)
        .await
        .map(|(count, _)| count)
}

/// 刷新已连接供应商的模型列表，并返回 `(模型总数, 目录或持久化配置是否发生变化)`。
pub async fn refresh_connected_provider_models_with_status(
    ai_path: &Path,
    provider_id: Option<&str>,
) -> Result<(usize, bool), String> {
    #[cfg(not(test))]
    let catalog_changed = match refresh_models_catalog_with_status().await {
        Ok((_, changed)) => changed,
        Err(error) => {
            tracing::warn!(error = %error, "cloud model catalog refresh skipped");
            false
        }
    };
    #[cfg(test)]
    let catalog_changed = false;
    let connect_file = connect_path_for_ai_path(ai_path);
    let connect = load_connect(&connect_file)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let custom = super::connect::load_custom_for_runtime(ai_path)
        .map_err(|error| error.to_string())?
        .unwrap_or_default();
    let targets = collect_refresh_targets(&connect, &custom, provider_id)?;
    let mut total = 0;
    let mut custom_changed = false;
    let mut connect_changed = false;
    let mut refreshed_custom_models: BTreeMap<String, BTreeMap<String, ModelConfig>> =
        BTreeMap::new();
    let mut refreshed_models: BTreeMap<String, BTreeMap<String, ModelConfig>> = BTreeMap::new();
    let mut last_error = None;
    for target in targets {
        match fetch_provider_models(target.transport, &target.base_url, &target.api_key).await {
            Ok(discovered) => {
                if target.custom {
                    let existing = custom
                        .providers
                        .get(&target.id)
                        .map(|provider| provider.models.clone())
                        .unwrap_or_default();
                    let merged = merge_discovered_models_for_preset(
                        &target.id,
                        Some(&existing),
                        &discovered,
                    );
                    total += merged.len();
                    if existing != merged {
                        refreshed_custom_models.insert(target.id.clone(), merged);
                    }
                } else {
                    let existing = connect
                        .providers
                        .get(&target.id)
                        .and_then(|record| record.models.clone());
                    let catalog = default_models_for_preset(&target.id);
                    let merged = merge_catalog_for_builtin_preset(
                        &target.id,
                        target.transport,
                        catalog,
                        existing.as_ref(),
                        &discovered,
                    );
                    total += merged.len();
                    refreshed_models.insert(target.id.clone(), merged);
                }
            }
            Err(error) => {
                if !target.custom {
                    let existing = connect
                        .providers
                        .get(&target.id)
                        .and_then(|record| record.models.clone());
                    let catalog = default_models_for_preset(&target.id);
                    if !catalog.is_empty() {
                        let merged = merge_catalog_for_builtin_preset(
                            &target.id,
                            target.transport,
                            catalog,
                            existing.as_ref(),
                            &[],
                        );
                        refreshed_models.insert(target.id.clone(), merged);
                    }
                }
                last_error = Some(format!("Provider '{}': {error}", target.name));
            }
        }
    }
    // 网络探测期间 ai.json 可能已被 /model 等入口改写（如 recentModels / defaultModel）：
    // 重新加载最新磁盘快照后再合并更新的 provider.models，并顺带为非本地/非 OAuth 自定义供应商补齐缺失计费。
    if !refreshed_custom_models.is_empty() || provider_id.is_none() {
        let mut latest = super::connect::load_custom_for_runtime(ai_path)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        for (provider_id, models) in refreshed_custom_models {
            if let Some(provider) = latest.providers.get_mut(&provider_id)
                && provider.models != models
            {
                provider.models = models;
                custom_changed = true;
            }
        }
        if provider_id.is_none() && backfill_missing_custom_pricing(&mut latest) {
            custom_changed = true;
        }
        if custom_changed {
            super::save_ai(ai_path, &latest).map_err(|error| error.to_string())?;
        }
    }
    // 网络探测期间 connect.json 可能已被其它入口改写：重新加载后再合并写入。
    if !refreshed_models.is_empty() {
        let mut latest = load_connect(&connect_file)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        for (provider_id, models) in refreshed_models {
            if let Some(record) = latest.providers.get_mut(&provider_id)
                && record.models.as_ref() != Some(&models)
            {
                record.models = Some(models);
                connect_changed = true;
            }
        }
        if connect_changed {
            save_connect(&connect_file, &latest).map_err(|error| error.to_string())?;
        }
    }
    if total == 0
        && !(connect_changed || custom_changed)
        && let Some(error) = last_error
    {
        return Err(error);
    }
    if total == 0
        && let Some(error) = last_error
    {
        tracing::warn!(%error, "provider /models probe failed; synced builtin catalog fallback to connect.json");
    }
    Ok((total, catalog_changed || custom_changed || connect_changed))
}

fn collect_refresh_targets(
    connect: &super::connect::ConnectSettings,
    custom: &super::AiSettings,
    provider_id: Option<&str>,
) -> Result<Vec<RefreshTarget>, String> {
    match provider_id {
        Some(id) => {
            if let Some(spec) = find_preset(id) {
                let record = connect.providers.get(id);
                let Some((provider, _enabled)) = materialize_preset_provider(spec, record) else {
                    return Err(format!("provider '{id}' is not connected"));
                };
                let Some(api_key) = provider
                    .options
                    .api_key
                    .filter(|key| !key.trim().is_empty())
                else {
                    return Err(format!("provider '{id}' has no credentials"));
                };
                return Ok(vec![RefreshTarget {
                    id: id.to_string(),
                    name: spec.name.to_string(),
                    transport: spec.transport,
                    base_url: provider.options.base_url,
                    api_key,
                    custom: false,
                }]);
            }
            let Some(provider) = custom.providers.get(id) else {
                return Err(format!("unknown provider '{id}'"));
            };
            let Some(api_key) = provider
                .options
                .api_key
                .clone()
                .filter(|key| !key.trim().is_empty())
            else {
                return Err(format!("provider '{id}' has no credentials"));
            };
            Ok(vec![RefreshTarget {
                id: id.to_string(),
                name: provider.name.clone(),
                transport: provider.kind,
                base_url: provider.options.base_url.clone(),
                api_key,
                custom: true,
            }])
        }
        None => {
            let mut targets = Vec::new();
            for (id, record) in &connect.providers {
                let Some(spec) = find_preset(id) else {
                    continue;
                };
                let Some((provider, enabled)) = materialize_preset_provider(spec, Some(record))
                else {
                    continue;
                };
                if !enabled {
                    continue;
                }
                let Some(api_key) = provider
                    .options
                    .api_key
                    .filter(|key| !key.trim().is_empty())
                else {
                    continue;
                };
                targets.push(RefreshTarget {
                    id: id.clone(),
                    name: spec.name.to_string(),
                    transport: spec.transport,
                    base_url: provider.options.base_url,
                    api_key,
                    custom: false,
                });
            }
            Ok(targets)
        }
    }
}

/// 为 `ai.json` 中非本地、非 OAuth 的自定义供应商补齐缺失的有效模型定价。
///
/// 严格遵守本地推理（`lmstudio` / 回环 `base_url`）与 OAuth 订阅（ChatGPT OAuth / `lxAuthSource == "oauth"`）的 `$0` 护栏，
/// 且绝不覆盖已存在有效定价的模型（空对象 `pricing: {}` 视为缺失并回填）。
pub(crate) fn backfill_missing_custom_pricing(custom: &mut super::AiSettings) -> bool {
    let mut changed = false;
    for (pid, provider) in &mut custom.providers {
        let base_url = Some(provider.options.base_url.as_str());
        let is_oauth = provider
            .extra
            .get("lxAuthSource")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|source| source.eq_ignore_ascii_case("oauth"));
        if pid.eq_ignore_ascii_case("lmstudio")
            || is_oauth
            || super::pricing::is_local_base_url(base_url)
            || super::pricing::is_chatgpt_oauth_base_url(base_url)
        {
            continue;
        }
        let catalog_for_provider = default_models_for_preset(pid);
        for model in provider.models.values_mut() {
            if model.parsed_pricing().is_some() {
                continue;
            }
            let matched = catalog_for_provider
                .get(&model.id)
                .and_then(|m| m.pricing.clone())
                .or_else(|| {
                    super::presets::catalog_model_pricing(pid, &model.id)
                        .and_then(|p| p.to_json_value())
                });
            if let Some(pricing) = matched {
                model.pricing = Some(pricing);
                changed = true;
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests;
