//! 模型配置（`config/ai.json`）：类型、校验与原子保存。
//!
//! 与 `settings.json`（布局整数）完全分离；模型配置是 `ai` 节点下的
//! providers/enabled_providers/defaultModel/titleSummary/titleLanguage/streamIdleTimeoutMs/webSearch。
//! 解析用 `serde`/`serde_json`；未知字段往返保留，已知字段严格校验。
//!
//! API Key 只存在于内存快照与 0600 权限的 `ai.json` 中，永不写入日志或错误
//! 消息；唯一出口是只监听回环 `127.0.0.1` 且需 capability token 的设置页 JSON
//! 接口（`GET /api/state`、`GET /api/models/settings`）。内置默认 Key 编译在
//! 二进制内，用户未配置时直接生效。

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

pub mod catalog_refresh;
pub mod connect;
pub mod oauth;
pub mod presets;
pub mod pricing;
pub mod verify;

pub use connect::{
    collect_preset_env_snapshot, disconnect_preset_on_disk, disconnect_preset_on_disk_with_env,
};
pub use oauth::ensure_connect_oauth_fresh;
pub use pricing::{ModelPricing, ModelPricingTier};

/// 默认首字节超时（毫秒），对齐 OpenCode `headerTimeout` / Codex 的 5 分钟。
pub const DEFAULT_FIRST_BYTE_TIMEOUT_MS: u64 = 300_000;

/// 默认流式空闲超时（毫秒），对齐 OpenCode `chunkTimeout` 的 15 分钟（容忍长思考与 Gemini 整块工具参数）。
pub const DEFAULT_STREAM_IDLE_TIMEOUT_MS: u64 = 900_000;

/// 默认内置的 Exa API Key（复制自 lx-agent `ai.webSearch.exaApiKey`）。
pub const DEFAULT_EXA_API_KEY: &str = "515df894-bc88-4bee-a2ff-f20451c63516";

/// 默认内置的 Tavily API Key（复制自 lx-agent `ai.webSearch.tavilyApiKey`）。
pub const DEFAULT_TAVILY_API_KEY: &str =
    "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";

fn default_exa_api_key() -> String {
    DEFAULT_EXA_API_KEY.to_string()
}

fn default_tavily_api_key() -> String {
    DEFAULT_TAVILY_API_KEY.to_string()
}

/// 联网搜索配置（对应 `config/ai.json` 的 `ai.webSearch` 节点，与 lx-agent 同构）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchConfig {
    /// Exa MCP API Key；允许为空字符串（表示用户显式清空，仅走匿名直连或回退 Tavily）。
    #[serde(default = "default_exa_api_key")]
    pub exa_api_key: String,
    /// Tavily Search API Key；允许为空字符串。
    #[serde(default = "default_tavily_api_key")]
    pub tavily_api_key: String,
    /// 未知字段往返保留（保存时不丢弃 lx-agent 的其它节点）。
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            exa_api_key: default_exa_api_key(),
            tavily_api_key: default_tavily_api_key(),
            extra: BTreeMap::new(),
        }
    }
}

impl WebSearchConfig {
    /// 归一化（去除首尾空白）。
    pub fn normalized(&self) -> Self {
        Self {
            exa_api_key: self.exa_api_key.trim().to_string(),
            tavily_api_key: self.tavily_api_key.trim().to_string(),
            extra: self.extra.clone(),
        }
    }
}

/// 供应商传输协议。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderTransport {
    Openai,
    Anthropic,
    Google,
    #[serde(rename = "openai-compatible")]
    OpenaiCompatible,
}

impl ProviderTransport {
    /// 稳定字符串值（存储与展示）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Google => "google",
            Self::OpenaiCompatible => "openai-compatible",
        }
    }

    /// 解析稳定字符串值。
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            "google" => Some(Self::Google),
            "openai-compatible" => Some(Self::OpenaiCompatible),
            _ => None,
        }
    }
}

/// 模型级传输协议：缺省继承 provider type；`openai-responses` 走 Responses API。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelTransport {
    Openai,
    Anthropic,
    Google,
    #[serde(rename = "openai-compatible")]
    OpenaiCompatible,
    #[serde(rename = "openai-responses")]
    OpenaiResponses,
}

impl ModelTransport {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Google => "google",
            Self::OpenaiCompatible => "openai-compatible",
            Self::OpenaiResponses => "openai-responses",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            "google" => Some(Self::Google),
            "openai-compatible" => Some(Self::OpenaiCompatible),
            "openai-responses" => Some(Self::OpenaiResponses),
            _ => None,
        }
    }
}

/// 模型配置（lx-agent `ModelProviderModel` 同语义）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfig {
    pub id: String,
    pub name: String,
    /// 模型级传输协议覆盖；缺省继承 provider type。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transport: Option<ModelTransport>,
    /// 上下文/输出上限；缺失表示未知。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<ModelLimit>,
    /// 模态；仅往返保留，本期运行不使用。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modalities: Option<serde_json::Value>,
    /// 思考等级预设（variant key -> 供应商参数对象）。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variants: BTreeMap<String, serde_json::Value>,
    /// 默认思考等级（必须存在于 variants）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    /// 计价（USD / 百万 token）；仅往返保留。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pricing: Option<serde_json::Value>,
    /// 未知字段往返保留。
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl ModelConfig {
    /// 该模型是否声明支持图像输入（`modalities.input` 包含 `image` 或 `image/*` MIME）。
    pub fn supports_image_input(&self) -> bool {
        self.modalities
            .as_ref()
            .and_then(|m| m.get("input"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|inputs| {
                inputs.iter().any(|value| {
                    value
                        .as_str()
                        .is_some_and(|item| item == "image" || item.starts_with("image/"))
                })
            })
    }
}

/// 模型上下文/输出上限。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelLimit {
    pub context: u64,
    pub output: u64,
}

/// 供应商连接选项。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOptions {
    /// API Key；仅存内存与 0600 权限文件。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// 基础 URL；必须是 http(s) 且带主机。lx-agent 写作 `baseURL`。
    #[serde(rename = "baseURL")]
    pub base_url: String,
}

/// 模型供应商（lx-agent `ModelProvider` 同语义）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: ProviderTransport,
    pub name: String,
    pub options: ProviderOptions,
    #[serde(default)]
    pub models: BTreeMap<String, ModelConfig>,
    /// 未知字段往返保留。
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// 默认模型选择。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub provider: String,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
}

/// 标题生成输出语言（`ai.titleLanguage`；缺省使用 `auto` 自动跟随输入语言）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TitleLanguage {
    /// 自动跟随用户输入正文的自然语言（默认）。
    #[default]
    #[serde(rename = "auto")]
    Auto,
    /// 强制使用简体中文。
    #[serde(rename = "zh-CN", alias = "zh")]
    SimplifiedChinese,
    /// 强制使用英文。
    #[serde(rename = "en")]
    English,
    /// 强制使用繁体中文。
    #[serde(rename = "zh-TW")]
    TraditionalChinese,
    /// 强制使用日文。
    #[serde(rename = "ja")]
    Japanese,
    /// 强制使用韩文。
    #[serde(rename = "ko")]
    Korean,
}

impl TitleLanguage {
    /// 转换为持久化与接口传输的字符串表示。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SimplifiedChinese => "zh-CN",
            Self::Auto => "auto",
            Self::English => "en",
            Self::TraditionalChinese => "zh-TW",
            Self::Japanese => "ja",
            Self::Korean => "ko",
        }
    }

    /// 解析语言编码字符串（未知值返回 `None`）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "zh-CN" | "zh" => Some(Self::SimplifiedChinese),
            "auto" => Some(Self::Auto),
            "en" => Some(Self::English),
            "zh-TW" => Some(Self::TraditionalChinese),
            "ja" => Some(Self::Japanese),
            "ko" => Some(Self::Korean),
            _ => None,
        }
    }
}

fn deserialize_title_language<'de, D>(deserializer: D) -> Result<Option<TitleLanguage>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match TitleLanguage::parse(trimmed) {
        Some(lang) => Ok(Some(lang)),
        None => {
            tracing::warn!(
                title_language = %trimmed,
                "unsupported titleLanguage in ai.json; falling back to auto"
            );
            Ok(None)
        }
    }
}

fn default_true() -> bool {
    true
}

/// `ai.json` 的 `ai` 节点。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiSettings {
    /// 启用的供应商 id 列表（lx-agent 写作 snake_case `enabled_providers`）。
    #[serde(default, rename = "enabled_providers")]
    pub enabled_providers: Vec<String>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderConfig>,
    /// 默认模型选择（lx-agent 写作 camelCase `defaultModel`）。
    #[serde(
        default,
        rename = "defaultModel",
        skip_serializing_if = "Option::is_none"
    )]
    pub default_model: Option<ModelSelection>,
    /// 最近使用的模型（最多 10 条，最近在前；仅用于无窗格选择时的兜底）。
    #[serde(
        default,
        rename = "recentModels",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub recent_models: Vec<ModelSelection>,
    /// 标题生成模型选择（兼容 lx-agent 的 camelCase `titleSummary`）。
    #[serde(
        default,
        rename = "titleSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub title_summary: Option<ModelSelection>,
    /// 是否启用自动 recap（`recapEnabled`，缺省 true）。
    #[serde(default = "default_true", rename = "recapEnabled")]
    pub recap_enabled: bool,
    /// Recap 生成模型选择（`recapSummary`；None 表示回退默认模型/当前会话模型）。
    #[serde(
        default,
        rename = "recapSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub recap_summary: Option<ModelSelection>,
    /// 上下文压缩模型选择（`compactSummary`；None 表示回退默认模型/当前会话模型）。
    #[serde(
        default,
        rename = "compactSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub compact_summary: Option<ModelSelection>,
    /// 详情/AI Web 报告模型选择（`reportSummary`；None 表示回退默认模型/当前会话模型）。
    #[serde(
        default,
        rename = "reportSummary",
        skip_serializing_if = "Option::is_none"
    )]
    pub report_summary: Option<ModelSelection>,
    /// 标题生成输出语言（`titleLanguage`，缺省按 `Auto` 自动跟随输入语言处理）。
    #[serde(
        default,
        rename = "titleLanguage",
        deserialize_with = "deserialize_title_language",
        skip_serializing_if = "Option::is_none"
    )]
    pub title_language: Option<TitleLanguage>,
    /// 流式空闲超时毫秒（lx-agent 写作 camelCase `streamIdleTimeoutMs`）。
    #[serde(
        rename = "streamIdleTimeoutMs",
        skip_serializing_if = "Option::is_none"
    )]
    pub stream_idle_timeout_ms: Option<u64>,
    /// 联网搜索 API Key 配置（`ai.webSearch`）。
    #[serde(default, rename = "webSearch")]
    pub web_search: WebSearchConfig,
    /// 未知字段往返保留。
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// 解析后的 Prompt Cache 策略（供 `chat` 层构造请求缓存选项，避免 `config` 反向依赖 `chat`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptCachePolicy {
    /// 是否发送显式缓存断点（Anthropic `cache_control`）。
    pub explicit_breakpoints: bool,
    /// 是否允许发送 OpenAI `prompt_cache_key`。
    pub send_openai_cache_key: bool,
    /// 是否由配置显式强制在兼容端点发送 `prompt_cache_key`。
    pub force_openai_cache_key: bool,
}

impl AiSettings {
    /// 空配置。
    pub fn empty() -> Self {
        Self {
            enabled_providers: Vec::new(),
            providers: BTreeMap::new(),
            default_model: None,
            recent_models: Vec::new(),
            title_summary: None,
            recap_enabled: true,
            recap_summary: None,
            compact_summary: None,
            report_summary: None,
            title_language: None,
            stream_idle_timeout_ms: None,
            web_search: WebSearchConfig::default(),
            extra: serde_json::Map::new(),
        }
    }

    /// 有效标题生成语言；未显式配置时默认使用 `Auto` 自动跟随用户输入语言。
    pub fn effective_title_language(&self) -> TitleLanguage {
        self.title_language.unwrap_or_default()
    }

    /// 加载容错：当磁盘上的可选选择项（如 `titleSummary`）指向已移除/未启用的供应商或模型时，
    /// 清理悬空引用而不让整份 `ai.json` 失效。
    pub fn sanitize_optional_selections(&mut self) {
        self.sanitize_optional_selections_with_connect(None);
    }

    /// 与 [`Self::sanitize_optional_selections`] 相同，但允许选择指向 `connect.json`
    /// 中已连接的预设供应商。
    pub fn sanitize_optional_selections_with_connect(
        &mut self,
        connect: Option<&connect::ConnectSettings>,
    ) {
        let enabled: std::collections::HashSet<String> = self
            .enabled_providers
            .iter()
            .filter(|id| self.providers.contains_key(*id))
            .cloned()
            .collect();
        sanitize_selection_slot_with_connect(
            "title model",
            &mut self.title_summary,
            &self.providers,
            &enabled,
            connect,
        );
        sanitize_selection_slot_with_connect(
            "recap model",
            &mut self.recap_summary,
            &self.providers,
            &enabled,
            connect,
        );
        sanitize_selection_slot_with_connect(
            "compact model",
            &mut self.compact_summary,
            &self.providers,
            &enabled,
            connect,
        );
        sanitize_selection_slot_with_connect(
            "report model",
            &mut self.report_summary,
            &self.providers,
            &enabled,
            connect,
        );
    }

    /// 有效空闲超时；未配置取默认值。
    pub fn idle_timeout_ms(&self) -> u64 {
        self.stream_idle_timeout_ms
            .filter(|value| *value > 0)
            .unwrap_or(DEFAULT_STREAM_IDLE_TIMEOUT_MS)
    }

    /// 按模型与供应商 `extra`（`promptCache` / `promptCacheKey`）解析 Prompt Cache 策略。
    pub fn prompt_cache_policy(
        &self,
        provider_id: &str,
        model_id: &str,
        transport: &str,
        base_url: &str,
    ) -> PromptCachePolicy {
        let provider = self.providers.get(provider_id);
        let model = provider.and_then(|provider| provider.models.get(model_id));
        let extra_bool = |key: &str| -> Option<bool> {
            model
                .and_then(|model| model.extra.get(key))
                .and_then(serde_json::Value::as_bool)
                .or_else(|| {
                    provider
                        .and_then(|provider| provider.extra.get(key))
                        .and_then(serde_json::Value::as_bool)
                })
        };
        let prompt_cache = extra_bool("promptCache");
        let prompt_cache_key = extra_bool("promptCacheKey");
        let explicit_breakpoints = prompt_cache.unwrap_or(true);
        let (send_openai_cache_key, force_openai_cache_key) =
            if prompt_cache == Some(false) || prompt_cache_key == Some(false) {
                (false, false)
            } else if prompt_cache_key == Some(true) {
                (true, true)
            } else {
                (
                    matches!(transport, "openai" | "openai-responses")
                        && !base_url.contains("chatgpt.com/backend-api"),
                    false,
                )
            };
        PromptCachePolicy {
            explicit_breakpoints,
            send_openai_cache_key,
            force_openai_cache_key,
        }
    }

    /// 校验整体一致性：provider id 匹配、默认选择指向存在且启用的模型、
    /// variant 存在于该模型 variants、base URL 合法。
    pub fn validate(&self) -> Result<(), AiConfigError> {
        self.validate_inner(None)
    }

    /// 与 [`Self::validate`] 相同，但允许默认选择指向 `connect.json` 中已连接的预设模型。
    pub(crate) fn validate_with_connect(
        &self,
        connect: Option<&connect::ConnectSettings>,
    ) -> Result<(), AiConfigError> {
        self.validate_inner(connect)
    }

    fn validate_inner(
        &self,
        connect: Option<&connect::ConnectSettings>,
    ) -> Result<(), AiConfigError> {
        let mut enabled = std::collections::HashSet::new();
        for id in &self.enabled_providers {
            if !self.providers.contains_key(id) {
                return Err(AiConfigError::Invalid(format!(
                    "enabled provider '{id}' is not defined"
                )));
            }
            enabled.insert(id.clone());
        }
        for (key, provider) in &self.providers {
            if provider.id != *key {
                return Err(AiConfigError::Invalid(format!(
                    "provider key '{key}' does not match id '{}'",
                    provider.id
                )));
            }
            validate_base_url(&provider.options.base_url)?;
            for (model_key, model) in &provider.models {
                if model.id != *model_key {
                    return Err(AiConfigError::Invalid(format!(
                        "model key '{model_key}' does not match id '{}'",
                        model.id
                    )));
                }
                if let Some(transport) = model.transport
                    && provider.kind == ProviderTransport::Openai
                    && transport == ModelTransport::OpenaiCompatible
                {
                    return Err(AiConfigError::Invalid(format!(
                        "model '{model_key}' cannot use openai-compatible transport under openai provider"
                    )));
                }
                if let Some(variant) = &model.variant
                    && !model.variants.contains_key(variant)
                {
                    return Err(AiConfigError::Invalid(format!(
                        "model '{model_key}' default variant '{variant}' is not in variants"
                    )));
                }
            }
        }
        if let Some(selection) = &self.default_model {
            validate_selection_with_connect(
                "default model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        if let Some(selection) = &self.title_summary {
            validate_selection_with_connect(
                "title model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        if let Some(selection) = &self.recap_summary {
            validate_selection_with_connect(
                "recap model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        if let Some(selection) = &self.compact_summary {
            validate_selection_with_connect(
                "compact model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        if let Some(selection) = &self.report_summary {
            validate_selection_with_connect(
                "report model",
                selection,
                &self.providers,
                &enabled,
                connect,
            )?;
        }
        Ok(())
    }
}

pub(crate) fn sanitize_selection_slot(
    role: &str,
    slot: &mut Option<ModelSelection>,
    providers: &BTreeMap<String, ProviderConfig>,
    enabled: &std::collections::HashSet<String>,
) {
    sanitize_selection_slot_with_connect(role, slot, providers, enabled, None);
}

fn sanitize_selection_slot_with_connect(
    role: &str,
    slot: &mut Option<ModelSelection>,
    providers: &BTreeMap<String, ProviderConfig>,
    enabled: &std::collections::HashSet<String>,
    connect: Option<&connect::ConnectSettings>,
) {
    let Some(selection) = slot.as_mut() else {
        return;
    };
    let Some(provider) = providers.get(&selection.provider) else {
        if connect.is_some_and(|settings| {
            connect::sanitize_connected_preset_selection(settings, selection)
        }) {
            return;
        }
        tracing::warn!(
            role,
            provider = %selection.provider,
            "dropping dangling model selection on load: provider is not defined or not connected"
        );
        *slot = None;
        return;
    };
    if !enabled.contains(&selection.provider) {
        tracing::warn!(
            role,
            provider = %selection.provider,
            "dropping model selection on load: provider is not enabled"
        );
        *slot = None;
        return;
    }
    let Some(model) = provider.models.get(&selection.model) else {
        tracing::warn!(
            role,
            provider = %selection.provider,
            model = %selection.model,
            "dropping dangling model selection on load: model is not defined"
        );
        *slot = None;
        return;
    };
    if let Some(variant) = &selection.variant
        && !model.variants.contains_key(variant)
    {
        let fallback = model
            .variant
            .clone()
            .filter(|candidate| model.variants.contains_key(candidate));
        tracing::warn!(
            role,
            provider = %selection.provider,
            model = %selection.model,
            variant = %variant,
            fallback = ?fallback,
            "falling back unknown variant on model selection during load"
        );
        selection.variant = fallback;
    }
}

fn validate_selection(
    role: &str,
    selection: &ModelSelection,
    providers: &BTreeMap<String, ProviderConfig>,
    enabled: &std::collections::HashSet<String>,
) -> Result<(), AiConfigError> {
    let Some(provider) = providers.get(&selection.provider) else {
        return Err(AiConfigError::Invalid(format!(
            "{role} provider '{}' is not defined",
            selection.provider
        )));
    };
    if !enabled.contains(&selection.provider) {
        return Err(AiConfigError::Invalid(format!(
            "{role} provider '{}' is not enabled",
            selection.provider
        )));
    };
    let Some(model) = provider.models.get(&selection.model) else {
        return Err(AiConfigError::Invalid(format!(
            "{role} '{}' is not defined on provider '{}'",
            selection.model, selection.provider
        )));
    };
    if let Some(variant) = &selection.variant
        && !model.variants.contains_key(variant)
    {
        return Err(AiConfigError::Invalid(format!(
            "{role} variant '{variant}' is not in model variants"
        )));
    }
    Ok(())
}

fn validate_selection_with_connect(
    role: &str,
    selection: &ModelSelection,
    providers: &BTreeMap<String, ProviderConfig>,
    enabled: &std::collections::HashSet<String>,
    connect: Option<&connect::ConnectSettings>,
) -> Result<(), AiConfigError> {
    if providers.contains_key(&selection.provider) {
        return validate_selection(role, selection, providers, enabled);
    }
    if presets::find_preset(&selection.provider).is_some()
        && let Some(settings) = connect
    {
        return connect::validate_connected_preset_selection(settings, role, selection);
    }
    validate_selection(role, selection, providers, enabled)
}

impl Default for AiSettings {
    fn default() -> Self {
        Self::empty()
    }
}

/// 模型配置错误。
#[derive(Debug)]
pub enum AiConfigError {
    /// HOME 缺失。
    HomeMissing,
    /// IO 错误。
    Io(std::io::Error),
    /// JSON 结构或取值非法。
    Invalid(String),
}

impl fmt::Display for AiConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HomeMissing => write!(formatter, "home directory unavailable"),
            Self::Io(error) => write!(formatter, "io error: {error}"),
            Self::Invalid(message) => write!(formatter, "invalid ai config: {message}"),
        }
    }
}

impl std::error::Error for AiConfigError {}

impl From<std::io::Error> for AiConfigError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<ConfigError> for AiConfigError {
    fn from(error: ConfigError) -> Self {
        match error {
            ConfigError::HomeMissing => Self::HomeMissing,
            ConfigError::Io(io) => Self::Io(io),
            ConfigError::Invalid(message) => Self::Invalid(message),
        }
    }
}

/// `config/ai.json` 路径：开发 `~/.lx-t-dev/config/ai.json`，生产 `~/.lx-t/config/ai.json`。
pub fn ai_config_path() -> Result<PathBuf, AiConfigError> {
    Ok(user_data_root()?.join("config").join("ai.json"))
}

/// 读取并校验模型配置；文件不存在返回 None，损坏返回错误（不静默覆盖）。
pub fn load_ai(path: &Path) -> Result<Option<AiSettings>, AiConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AiConfigError::Io(error)),
    };
    let settings = parse_ai_with_connect(&text, load_connect_for_ai(path).as_ref())?;
    Ok(Some(settings))
}

fn load_connect_for_ai(ai_path: &Path) -> Option<connect::ConnectSettings> {
    let path = connect::connect_path_for_ai_path(ai_path);
    match connect::load_connect(&path) {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(path = %path.display(), error = %error, "ignoring unreadable connect.json");
            None
        }
    }
}

/// 解析并校验 `ai.json` 文本。
pub fn parse_ai(text: &str) -> Result<AiSettings, AiConfigError> {
    let mut settings = parse_ai_root(text)?;
    settings.sanitize_optional_selections();
    settings.validate()?;
    Ok(settings)
}

fn parse_ai_with_connect(
    text: &str,
    connect: Option<&connect::ConnectSettings>,
) -> Result<AiSettings, AiConfigError> {
    let mut settings = parse_ai_root(text)?;
    let enabled: std::collections::HashSet<String> =
        settings.enabled_providers.iter().cloned().collect();
    sanitize_selection_slot_with_connect(
        "default model",
        &mut settings.default_model,
        &settings.providers,
        &enabled,
        connect,
    );
    settings.sanitize_optional_selections_with_connect(connect);
    settings.validate_with_connect(connect)?;
    Ok(settings)
}

fn parse_ai_root(text: &str) -> Result<AiSettings, AiConfigError> {
    #[derive(Deserialize)]
    struct Root {
        ai: AiSettings,
    }
    let root: Root = serde_json::from_str(text)
        .map_err(|error| AiConfigError::Invalid(format!("malformed json: {error}")))?;
    Ok(root.ai)
}

/// 原子保存 `ai.json`：同目录临时文件 + flush + rename；Unix 权限 0600。
///
/// 目录权限交由 `ensure_config_dir`（0700）；保存失败不破坏旧文件。
/// 临时文件名带进程 ID 与进程内原子序号，并发保存互不覆盖。
pub fn save_ai(path: &Path, settings: &AiSettings) -> Result<(), AiConfigError> {
    save_ai_with_connect(path, settings, load_connect_for_ai(path).as_ref())
}

/// 与 [`save_ai`] 相同，但允许显式指定 `connect.json` 内容进行校验。
pub(crate) fn save_ai_with_connect(
    path: &Path,
    settings: &AiSettings,
    connect: Option<&connect::ConnectSettings>,
) -> Result<(), AiConfigError> {
    settings.validate_with_connect(connect)?;
    let mut root = serde_json::Map::new();
    root.insert(
        "ai".to_string(),
        serde_json::to_value(settings)
            .map_err(|error| AiConfigError::Invalid(format!("serialize failed: {error}")))?,
    );
    let body = serde_json::to_string_pretty(&root)
        .map_err(|error| AiConfigError::Invalid(format!("serialize failed: {error}")))?;
    save_private_json(path, &format!("{body}\n"))
}

/// 同目录临时文件原子写（0600 权限），供 `ai.json` 与 `connect.json` 共用。
pub(crate) fn save_private_json(path: &Path, body: &str) -> Result<(), AiConfigError> {
    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    std::fs::write(&temp, body.as_bytes())?;
    crate::platform::restrict_file_permissions(&temp)?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(AiConfigError::Io(error));
    }
    Ok(())
}

/// 进程内临时文件序号：并发保存时避免临时文件互相覆盖。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 创建（或收紧）私有配置目录：Unix 下 0700。
pub fn create_private_dir(dir: &Path) -> Result<(), AiConfigError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir)?;
    }
    crate::platform::restrict_dir_permissions(dir)?;
    Ok(())
}

/// 校验 base URL：http/https 方案、非空主机、无控制字符。
pub fn validate_base_url(url: &str) -> Result<(), AiConfigError> {
    if url.chars().any(|ch| (ch as u32) < 0x20 || ch == '\u{7f}') {
        return Err(AiConfigError::Invalid(
            "base url contains control characters".into(),
        ));
    }
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(AiConfigError::Invalid("base url is empty".into()));
    }
    let (scheme, rest) = trimmed.split_once("://").ok_or_else(|| {
        AiConfigError::Invalid("base url must include a scheme (http/https)".into())
    })?;
    if scheme != "http" && scheme != "https" {
        return Err(AiConfigError::Invalid(format!(
            "unsupported base url scheme '{scheme}'"
        )));
    }
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if host.trim().is_empty() {
        return Err(AiConfigError::Invalid("base url host is empty".into()));
    }
    Ok(())
}

#[cfg(test)]
mod connect_tests;
#[cfg(test)]
mod presets_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod prompt_cache_tests {
    use super::*;

    fn settings_with(
        provider_extra: serde_json::Map<String, serde_json::Value>,
        model_extra: serde_json::Map<String, serde_json::Value>,
    ) -> AiSettings {
        let mut settings = AiSettings::empty();
        let mut models = BTreeMap::new();
        let model = ModelConfig {
            id: "m".into(),
            name: "m".into(),
            transport: None,
            limit: None,
            modalities: None,
            variants: BTreeMap::new(),
            variant: None,
            pricing: None,
            extra: model_extra,
        };
        models.insert("m".into(), model);
        let provider = ProviderConfig {
            id: "p".into(),
            kind: ProviderTransport::OpenaiCompatible,
            name: "P".into(),
            options: ProviderOptions {
                api_key: Some("k".into()),
                base_url: "https://proxy.example/v1".into(),
            },
            models,
            extra: provider_extra,
        };
        settings.providers.insert("p".into(), provider);
        settings
    }

    #[test]
    fn policy_defaults_and_overrides() {
        let empty = AiSettings::empty();
        assert_eq!(
            empty.prompt_cache_policy("p", "m", "openai", "https://api.openai.com/v1"),
            PromptCachePolicy {
                explicit_breakpoints: true,
                send_openai_cache_key: true,
                force_openai_cache_key: false,
            }
        );
        assert_eq!(
            empty.prompt_cache_policy(
                "p",
                "m",
                "openai-responses",
                "https://chatgpt.com/backend-api/codex"
            ),
            PromptCachePolicy {
                explicit_breakpoints: true,
                send_openai_cache_key: false,
                force_openai_cache_key: false,
            }
        );
        let mut p_extra = serde_json::Map::new();
        p_extra.insert("promptCache".into(), serde_json::json!(false));
        let mut m_extra = serde_json::Map::new();
        m_extra.insert("promptCache".into(), serde_json::json!(true));
        m_extra.insert("promptCacheKey".into(), serde_json::json!(true));
        assert_eq!(
            settings_with(p_extra, m_extra).prompt_cache_policy(
                "p",
                "m",
                "openai-compatible",
                "https://proxy.example/v1"
            ),
            PromptCachePolicy {
                explicit_breakpoints: true,
                send_openai_cache_key: true,
                force_openai_cache_key: true,
            }
        );
        let mut off_extra = serde_json::Map::new();
        off_extra.insert("promptCache".into(), serde_json::json!(false));
        off_extra.insert("promptCacheKey".into(), serde_json::json!(true));
        assert_eq!(
            settings_with(off_extra, serde_json::Map::new()).prompt_cache_policy(
                "p",
                "m",
                "openai",
                "https://api.openai.com/v1"
            ),
            PromptCachePolicy {
                explicit_breakpoints: false,
                send_openai_cache_key: false,
                force_openai_cache_key: false,
            }
        );
    }
}
