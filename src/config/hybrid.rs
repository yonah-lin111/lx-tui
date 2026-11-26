//! Hybrid 外部 ACP Agent 偏好配置（`config/hybrid.json`）。
//!
//! 记录 lx 侧按外部 provider 覆盖的默认模型（绝不反向写回外部 Agent 自身配置文件）。
//! 缺失文件返回默认值，保存采用临时文件原子替换。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 进程内临时文件序号，避免并发保存互相覆盖。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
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
    Ok(parsed.normalize())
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
    write_file_atomic(path, &format!("{body}\n"))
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
    let mut settings = load_hybrid_from(path).unwrap_or_default();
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

/// 临时文件写入并原子替换目标路径。
fn write_file_atomic(path: &Path, content: &str) -> Result<(), ConfigError> {
    let Some(parent) = path.parent() else {
        return Err(ConfigError::Invalid(
            "hybrid config path missing parent directory".into(),
        ));
    };
    std::fs::create_dir_all(parent)?;
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".hybrid.{}.{seq}.tmp", std::process::id()));
    let mut file = std::fs::File::create(&temp)?;
    if let Err(error) = file
        .write_all(content.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    drop(file);
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(label: &str) -> PathBuf {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir()
            .join(format!(
                "lx-hybrid-cfg-{}-{label}-{seq}",
                std::process::id()
            ))
            .join("hybrid.json")
    }

    #[test]
    fn missing_file_returns_empty_defaults() {
        let path = temp_path("missing");
        let loaded = load_hybrid_from(&path).expect("missing file defaults");
        assert!(loaded.default_models.is_empty());
        assert_eq!(loaded.default_model("opencode"), None);
    }

    #[test]
    fn set_default_model_persists_normalizes_and_overwrites() {
        let path = temp_path("roundtrip");
        let saved = set_default_model_in(&path, "OpenCode", "  provider/gpt-5  ")
            .expect("save first model");
        assert_eq!(saved.default_model("opencode"), Some("provider/gpt-5"));

        let reloaded = load_hybrid_from(&path).expect("reload");
        assert_eq!(reloaded.default_model("OPENCODE"), Some("provider/gpt-5"));

        let updated =
            set_default_model_in(&path, "opencode", "google/gemini-4").expect("overwrite model");
        assert_eq!(updated.default_model("opencode"), Some("google/gemini-4"));

        let reloaded2 = load_hybrid_from(&path).expect("reload2");
        assert_eq!(reloaded2.default_model("opencode"), Some("google/gemini-4"));

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn blank_or_control_model_is_rejected() {
        let path = temp_path("invalid");
        assert!(set_default_model_in(&path, "opencode", "   ").is_err());
        assert!(set_default_model_in(&path, "   ", "provider/model").is_err());
        assert!(set_default_model_in(&path, "opencode", "bad\nmodel").is_err());
    }
}
