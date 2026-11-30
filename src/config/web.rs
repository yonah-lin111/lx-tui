//! AI Web 三站点提示词注入配置（`~/.lx-t[-dev]/config/web.json`）。
//!
//! 分别维护 `DeepSeek`、`Gemini`、`Grok` 三个站点的启用开关（默认均为 `true`）
//! 与首轮注入的提示词正文；保存走 0600 临时文件 + 原子替换，并提供进程内 RMW 互斥锁。

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 单份 Web 注入提示词的字符上限（防止误贴超大文本卡死浏览器输入框）。
pub const AI_WEB_PROMPT_MAX_CHARS: usize = 32_768;

/// 闭合 XML 标记（大小写不敏感校验，禁止出现在提示词正文中以确保 `/resume` 剥离无歧义）。
const FORBIDDEN_CLOSE_TAG: &str = "</system_prompt>";

/// AI Web 配置层站点标识（与 `app::state::AiWebSite` 一一对应，保持 `config` 层不反向依赖 `app`）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum AiWebSiteId {
    #[default]
    Deepseek,
    Gemini,
    Grok,
}

impl AiWebSiteId {
    /// 全部支持站点的固定顺序。
    pub const ALL: [Self; 3] = [Self::Deepseek, Self::Gemini, Self::Grok];

    /// 配置字段键名。
    pub const fn key(self) -> &'static str {
        match self {
            Self::Deepseek => "deepseek",
            Self::Gemini => "gemini",
            Self::Grok => "grok",
        }
    }
}

fn default_true() -> bool {
    true
}

/// 单个 AI Web 站点的提示词注入配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWebSitePromptConfig {
    /// 是否默认开启提示词注入（三个站点默认均为 true）。
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 注入提示词正文（为空或仅空白时视为未配置，不注入 XML）。
    #[serde(default)]
    pub prompt: String,
}

impl Default for AiWebSitePromptConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            prompt: String::new(),
        }
    }
}

/// 三个 AI Web 站点的独立提示词注入配置（持久化至 `config/web.json`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiWebPromptsConfig {
    #[serde(default)]
    pub deepseek: AiWebSitePromptConfig,
    #[serde(default)]
    pub gemini: AiWebSitePromptConfig,
    #[serde(default)]
    pub grok: AiWebSitePromptConfig,
}

impl AiWebPromptsConfig {
    /// 按站点读取只读配置。
    pub fn site(&self, site: impl Into<AiWebSiteId>) -> &AiWebSitePromptConfig {
        match site.into() {
            AiWebSiteId::Deepseek => &self.deepseek,
            AiWebSiteId::Gemini => &self.gemini,
            AiWebSiteId::Grok => &self.grok,
        }
    }

    /// 按站点读取可变配置。
    pub fn site_mut(&mut self, site: impl Into<AiWebSiteId>) -> &mut AiWebSitePromptConfig {
        match site.into() {
            AiWebSiteId::Deepseek => &mut self.deepseek,
            AiWebSiteId::Gemini => &mut self.gemini,
            AiWebSiteId::Grok => &mut self.grok,
        }
    }

    /// 指定站点是否配置了非空提示词。
    pub fn has_prompt(&self, site: impl Into<AiWebSiteId>) -> bool {
        !self.site(site).prompt.trim().is_empty()
    }

    /// 若指定站点已配置非空提示词且开关开启，返回去除首尾空白后的注入正文；否则返回 `None`。
    pub fn active_prompt(&self, site: impl Into<AiWebSiteId>) -> Option<&str> {
        let cfg = self.site(site);
        if !cfg.enabled {
            return None;
        }
        let trimmed = cfg.prompt.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    /// 归一化换行符（`\r\n` / `\r` → `\n`）。
    pub fn normalize(&mut self) {
        for site in AiWebSiteId::ALL {
            let prompt = &mut self.site_mut(site).prompt;
            if prompt.contains('\r') {
                *prompt = prompt.replace("\r\n", "\n").replace('\r', "\n");
            }
        }
    }

    /// 校验所有站点的提示词：禁止闭合标签、非法控制字符与超长文本。
    pub fn validate(&self) -> Result<(), ConfigError> {
        for site in AiWebSiteId::ALL {
            let name = site.key();
            let prompt = &self.site(site).prompt;
            if prompt.chars().count() > AI_WEB_PROMPT_MAX_CHARS {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt exceeds max length of {AI_WEB_PROMPT_MAX_CHARS} characters"
                )));
            }
            if prompt
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
            {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt contains unsupported control characters"
                )));
            }
            if prompt.to_ascii_lowercase().contains(FORBIDDEN_CLOSE_TAG) {
                return Err(ConfigError::Invalid(format!(
                    "{name}.prompt must not contain {FORBIDDEN_CLOSE_TAG}"
                )));
            }
        }
        Ok(())
    }
}

/// 进程内 `config/web.json` 读写锁（避免 Web 服务与 TUI `Shift+Tab` 并发写盘互相覆盖）。
pub fn ai_web_config_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// `config/web.json` 默认路径（`~/.lx-t[-dev]/config/web.json`）。
pub fn ai_web_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("web.json"))
}

/// 载入默认路径的 `config/web.json`；文件缺失或 HOME 不可用时返回默认配置。
///
/// 文件存在但 JSON 损坏或校验失败时返回 `Err(ConfigError)`。
pub fn load_ai_web_prompts() -> Result<AiWebPromptsConfig, ConfigError> {
    let path = match ai_web_config_path() {
        Ok(path) => path,
        Err(ConfigError::HomeMissing) => return Ok(AiWebPromptsConfig::default()),
        Err(error) => return Err(error),
    };
    load_ai_web_prompts_or_default(&path)
}

/// 从指定路径载入 AI Web 提示词配置；文件不存在返回 `Ok(None)`。
pub fn load_ai_web_prompts_from(path: &Path) -> Result<Option<AiWebPromptsConfig>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ConfigError::Io(error)),
    };
    let mut config: AiWebPromptsConfig = serde_json::from_str(&text)
        .map_err(|error| ConfigError::Invalid(format!("malformed json: {error}")))?;
    config.normalize();
    config.validate()?;
    Ok(Some(config))
}

/// 从指定路径载入 AI Web 提示词配置；文件缺失返回三站点均开启的默认配置，损坏/非法返回 `Err`。
pub fn load_ai_web_prompts_or_default(path: &Path) -> Result<AiWebPromptsConfig, ConfigError> {
    Ok(load_ai_web_prompts_from(path)?.unwrap_or_default())
}

/// 校验并原子保存默认路径的 `config/web.json`。
pub fn save_ai_web_prompts(config: &AiWebPromptsConfig) -> Result<(), ConfigError> {
    let path = ai_web_config_path()?;
    save_ai_web_prompts_to(&path, config)
}

/// 校验并原子保存 AI Web 提示词配置到指定路径（0600 临时文件 + 原子替换）。
pub fn save_ai_web_prompts_to(path: &Path, config: &AiWebPromptsConfig) -> Result<(), ConfigError> {
    let mut normalized = config.clone();
    normalized.normalize();
    normalized.validate()?;
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    super::openclaw::write_private_file_atomic(path, &format!("{body}\n"))
}

/// 仅更新单个站点的 `enabled` 开关（持锁 RMW，保留其它站点及最新磁盘提示词文本）。
pub fn update_ai_web_prompt_enabled_at(
    path: &Path,
    site: impl Into<AiWebSiteId>,
    enabled: bool,
) -> Result<AiWebPromptsConfig, ConfigError> {
    let _guard = ai_web_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cfg = load_ai_web_prompts_or_default(path)?;
    cfg.site_mut(site).enabled = enabled;
    save_ai_web_prompts_to(path, &cfg)?;
    Ok(cfg)
}

#[cfg(test)]
mod tests;
