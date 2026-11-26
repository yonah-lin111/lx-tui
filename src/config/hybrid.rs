//! Hybrid 外部 ACP Agent 偏好配置（`config/hybrid.json`）。
//!
//! 记录 lx 侧按外部 provider 覆盖的默认模型（绝不反向写回外部 Agent 自身配置文件）。
//! 缺失文件返回默认值，保存采用临时文件原子替换。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 进程级 `hybrid.json` 读改写互斥锁。
static HYBRID_CONFIG_IO_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
    std::sync::OnceLock::new();

/// Hybrid 外部 Agent 本地持久化配置。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HybridSettings {
    /// 按外部 provider ID（小写归一，如 `"opencode"`）保存的默认模型覆写。
    #[serde(rename = "defaultModels")]
    pub default_models: BTreeMap<String, String>,
}

impl HybridSettings {
    /// 归一化 provider 键（去空白并小写）与模型值（去空白，丢弃空条目）。
    pub fn normalize(self) -> Self {
        let mut normalized = BTreeMap::new();
        for (provider, model) in self.default_models {
            let key = provider.trim().to_ascii_lowercase();
            let value = model.trim().to_string();
            if !key.is_empty() && !value.is_empty() {
                normalized.insert(key, value);
            }
        }
        Self {
            default_models: normalized,
        }
    }

    /// 读取指定 provider 的默认模型（ASCII 大小写不敏感）。
    pub fn default_model(&self, provider: &str) -> Option<&str> {
        let key = provider.trim().to_ascii_lowercase();
        self.default_models.get(&key).map(String::as_str)
    }
}

/// 配置文件路径：`~/.lx-t[-dev]/config/hybrid.json`。
pub fn hybrid_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("hybrid.json"))
}

/// 从默认路径读取配置；文件不存在时返回默认值。
pub fn load_hybrid() -> Result<HybridSettings, ConfigError> {
    let path = hybrid_config_path()?;
    load_hybrid_from(&path)
}

/// 从指定路径读取配置；文件不存在时返回默认值。
pub fn load_hybrid_from(path: &Path) -> Result<HybridSettings, ConfigError> {
    let content = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(HybridSettings::default());
        }
        Err(error) => return Err(ConfigError::Io(error)),
    };
    let parsed: HybridSettings = serde_json::from_str(&content)
        .map_err(|error| ConfigError::Invalid(format!("malformed hybrid.json: {error}")))?;
    let normalized = parsed.normalize();
    validate(&normalized)?;
    Ok(normalized)
}

/// 保存到默认路径。
pub fn save_hybrid(settings: &HybridSettings) -> Result<(), ConfigError> {
    let path = hybrid_config_path()?;
    save_hybrid_to(&path, settings)
}

/// 校验并原子保存到指定路径。
pub fn save_hybrid_to(path: &Path, settings: &HybridSettings) -> Result<(), ConfigError> {
    validate(settings)?;
    let normalized = settings.clone().normalize();
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize hybrid.json failed: {error}")))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    crate::platform::write_file_atomic(path, format!("{body}\n").as_bytes())?;
    Ok(())
}

/// 更新并持久化单个外部 provider 的默认模型（加锁读改写）。
pub fn set_default_model(provider: &str, model: &str) -> Result<HybridSettings, ConfigError> {
    let path = hybrid_config_path()?;
    set_default_model_in(&path, provider, model)
}

/// 更新并持久化单个外部 provider 的默认模型到指定路径（便于单测隔离）。
pub fn set_default_model_in(
    path: &Path,
    provider: &str,
    model: &str,
) -> Result<HybridSettings, ConfigError> {
    let key = provider.trim().to_ascii_lowercase();
    let value = model.trim().to_string();
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(ConfigError::Invalid(
            "hybrid provider id must be non-empty without control characters".into(),
        ));
    }
    if value.is_empty() || value.chars().any(char::is_control) {
        return Err(ConfigError::Invalid(
            "hybrid default model must be non-empty without control characters".into(),
        ));
    }
    let _guard = HYBRID_CONFIG_IO_LOCK
        .get_or_init(|| std::sync::Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut settings = load_hybrid_from(path)?;
    settings.default_models.insert(key, value);
    save_hybrid_to(path, &settings)?;
    Ok(settings)
}

/// 校验配置内容不含控制字符。
pub fn validate(settings: &HybridSettings) -> Result<(), ConfigError> {
    for (provider, model) in &settings.default_models {
        if provider.trim().is_empty() || provider.chars().any(char::is_control) {
            return Err(ConfigError::Invalid(
                "hybrid provider id must be non-empty without control characters".into(),
            ));
        }
        if model.trim().is_empty() || model.chars().any(char::is_control) {
            return Err(ConfigError::Invalid(
                "hybrid default model must be non-empty without control characters".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
