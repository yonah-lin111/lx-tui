//! 运行时配置模型、默认值、校验与 `settings.json` 持久化。
//!
//! 数据根与数据库一致：生产 `~/.lx-t/`，开发 `~/.lx-t-dev/`；
//! 缺失字段取默认值，未知键忽略，非法已知值由 `validate` 拒绝并返回错误。

pub mod ai;
pub mod files_favorites;
pub mod hooks;
pub mod hybrid;
pub mod mcp;
pub mod openclaw;
pub mod paste;
pub mod plan_mode;
pub mod remote;
pub mod sandbox;
pub mod skills;
pub mod subagents;
pub mod todo;
pub mod web;

pub use openclaw::{
    DEFAULT_GATEWAY_URL, LocalOpenClawDetection, OpenClawSettings, detect_local_openclaw,
    detect_local_openclaw_from, effective_connection_params, load_openclaw, load_openclaw_from,
    openclaw_config_path, save_openclaw, save_openclaw_to, validate as validate_openclaw,
};

use std::fmt;
use std::path::{Path, PathBuf};

/// 数据库只读借用的数据根推导与开发环境判定；避免复制两份约定。
use crate::db::{database_dir, is_dev_environment};

/// 运行时配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// 侧栏展开宽度（列）。
    pub sidebar_width: u16,
    /// 侧栏展开最小宽度（列，对齐 herdr 默认下限）。
    pub sidebar_min_width: u16,
    /// 侧栏展开最大宽度（列，herdr 默认上限再放大）。
    pub sidebar_max_width: u16,
    /// 低于等于该宽度进入紧凑单列布局（固定默认 160，不从 `settings.json` 持久化读取）。
    pub narrow_width: u16,
    /// 最小可用宽度。
    pub min_width: u16,
    /// 最小可用高度。
    pub min_height: u16,
    /// 窗格最小宽度（含边框列）。
    pub min_pane_width: u16,
    /// 窗格最小高度（含边框行）。
    pub min_pane_height: u16,
    /// AI Web 原图下载保存目录（空串代表默认桌面 `~/Desktop`）。
    pub image_download_dir: String,
    /// 日志级别：trace/debug/info/warn/error/off。
    pub log_level: String,
    /// 是否记录原始请求/响应 payload（默认关闭）。
    pub log_payload: bool,
    /// Web 控制台主题：`default`（黑白灰）或 `glass`（iOS 液态玻璃）。
    pub web_theme: String,
    /// Web 控制台界面语言：`en`（英文，默认）或 `zh`（简体中文）。
    pub web_language: String,
    /// 粘贴文本触发粘贴面板的最小逻辑行数（默认 5，范围 1..=99）。
    pub paste_line_threshold: usize,
    /// 自定义粘贴/选区右键折叠菜单项。
    pub paste_custom_items: Vec<paste::CustomPasteItem>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            sidebar_width: 24,
            sidebar_min_width: 18,
            sidebar_max_width: 40,
            narrow_width: 160,
            min_width: 40,
            min_height: 10,
            min_pane_width: 10,
            min_pane_height: 3,
            image_download_dir: String::new(),
            log_level: "info".into(),
            log_payload: false,
            web_theme: "default".into(),
            web_language: "en".into(),
            paste_line_threshold: paste::DEFAULT_PASTE_LINE_THRESHOLD,
            paste_custom_items: Vec::new(),
        }
    }
}

impl Config {
    /// 校验宽度关系；非法组合返回 `ConfigError::Invalid`。
    ///
    /// 侧栏最小值不得大于最大值，展开宽度必须落在闭区间内，各下限不小于 1。
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.sidebar_min_width < 1 || self.sidebar_min_width > self.sidebar_max_width {
            return Err(ConfigError::Invalid(
                "sidebar_min_width must be >= 1 and <= sidebar_max_width".into(),
            ));
        }
        if self.sidebar_width < self.sidebar_min_width
            || self.sidebar_width > self.sidebar_max_width
        {
            return Err(ConfigError::Invalid(
                "sidebar_width must be within sidebar_min_width..=sidebar_max_width".into(),
            ));
        }
        if self.min_width < 1 || self.min_height < 1 {
            return Err(ConfigError::Invalid(
                "min_width and min_height must be >= 1".into(),
            ));
        }
        if self.min_pane_width < 1 || self.min_pane_height < 1 {
            return Err(ConfigError::Invalid(
                "min_pane_width and min_pane_height must be >= 1".into(),
            ));
        }
        if self.narrow_width < 1 {
            return Err(ConfigError::Invalid("narrow_width must be >= 1".into()));
        }
        if self.image_download_dir.chars().any(char::is_control) {
            return Err(ConfigError::Invalid(
                "image_download_dir must not contain control characters".into(),
            ));
        }
        if !matches!(
            self.log_level.trim().to_ascii_lowercase().as_str(),
            "trace" | "debug" | "info" | "warn" | "error" | "off"
        ) {
            return Err(ConfigError::Invalid(
                "log_level must be one of trace|debug|info|warn|error|off".into(),
            ));
        }
        if !matches!(self.web_theme.as_str(), "default" | "glass") {
            return Err(ConfigError::Invalid(
                "web_theme must be one of default|glass".into(),
            ));
        }
        if !matches!(self.web_language.as_str(), "en" | "zh") {
            return Err(ConfigError::Invalid(format!(
                "invalid web_language {:?}: expected \"en\" or \"zh\"",
                self.web_language
            )));
        }
        paste::validate_paste_config(self.paste_line_threshold, &self.paste_custom_items)
            .map_err(ConfigError::Invalid)?;
        Ok(())
    }

    /// 提取注入 `AppState` 的粘贴配置只读快照。
    pub fn paste_config(&self) -> paste::PasteConfig {
        paste::PasteConfig {
            line_threshold: self.paste_line_threshold,
            custom_items: self.paste_custom_items.clone(),
        }
    }

    /// 解析原图下载保存目录：未配置（空串）时默认 `~/Desktop`，支持 `~`、`~/...`
    /// 与 Windows `~\...` 展开（统一走跨平台家目录解析）。
    pub fn resolved_image_download_dir(&self) -> Result<PathBuf, ConfigError> {
        let trimmed = self.image_download_dir.trim();
        if trimmed.is_empty() {
            let home = crate::platform::home_dir().ok_or(ConfigError::HomeMissing)?;
            return Ok(home.join("Desktop"));
        }
        match crate::platform::expand_tilde_path(trimmed) {
            Some(Ok(path)) => Ok(path),
            Some(Err(())) => Err(ConfigError::HomeMissing),
            None => Ok(PathBuf::from(trimmed)),
        }
    }

    /// 序列化为 `settings.json` 文本（缩进两空格，键序固定）。
    pub fn to_json(&self) -> String {
        let custom_items =
            serde_json::to_string(&self.paste_custom_items).unwrap_or_else(|_| "[]".into());
        format!(
            concat!(
                "{{\n",
                "  \"sidebar_width\": {},\n",
                "  \"sidebar_min_width\": {},\n",
                "  \"sidebar_max_width\": {},\n",
                "  \"min_width\": {},\n",
                "  \"min_height\": {},\n",
                "  \"min_pane_width\": {},\n",
                "  \"min_pane_height\": {},\n",
                "  \"image_download_dir\": {},\n",
                "  \"log_level\": {},\n",
                "  \"log_payload\": {},\n",
                "  \"web_theme\": {},\n",
                "  \"web_language\": {},\n",
                "  \"paste_line_threshold\": {},\n",
                "  \"paste_custom_items\": {}\n",
                "}}\n"
            ),
            self.sidebar_width,
            self.sidebar_min_width,
            self.sidebar_max_width,
            self.min_width,
            self.min_height,
            self.min_pane_width,
            self.min_pane_height,
            escape_json_string(&self.image_download_dir),
            escape_json_string(&self.log_level),
            self.log_payload,
            escape_json_string(&self.web_theme),
            escape_json_string(&self.web_language),
            self.paste_line_threshold,
            custom_items,
        )
    }

    /// 从 `settings.json` 文本解析；缺失字段取默认，未知键忽略，非法值报错。
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let parsed: serde_json::Value = serde_json::from_str(text)
            .map_err(|error| ConfigError::Invalid(format!("malformed json: {error}")))?;
        let Some(map) = parsed.as_object() else {
            return Err(ConfigError::Invalid(
                "malformed json: expected top-level object".into(),
            ));
        };
        let mut config = Self::default();
        for (key, value) in map {
            match key.as_str() {
                "image_download_dir" => match value {
                    serde_json::Value::String(dir) => {
                        config.image_download_dir = dir.trim().to_string();
                    }
                    // 手写/旧版设置页可能写 `null`：按未配置处理（默认桌面）。
                    serde_json::Value::Null => {
                        config.image_download_dir = String::new();
                    }
                    _ => {
                        return Err(ConfigError::Invalid(
                            "image_download_dir must be a string".into(),
                        ));
                    }
                },
                "log_level" => match value {
                    serde_json::Value::String(level) => {
                        config.log_level = level.trim().to_ascii_lowercase();
                    }
                    serde_json::Value::Null => {}
                    _ => {
                        return Err(ConfigError::Invalid("log_level must be a string".into()));
                    }
                },
                "log_payload" => {
                    if value.is_null() {
                        continue;
                    }
                    config.log_payload = json_bool(value).ok_or_else(|| {
                        ConfigError::Invalid("log_payload must be a boolean".into())
                    })?;
                }
                "web_theme" => match value {
                    serde_json::Value::String(theme) => {
                        config.web_theme = theme.trim().to_ascii_lowercase();
                    }
                    serde_json::Value::Null => {}
                    _ => {
                        return Err(ConfigError::Invalid("web_theme must be a string".into()));
                    }
                },
                "web_language" => match value {
                    serde_json::Value::String(text) => {
                        config.web_language = text.trim().to_ascii_lowercase();
                    }
                    serde_json::Value::Null => {}
                    _ => {
                        return Err(ConfigError::Invalid("web_language must be a string".into()));
                    }
                },
                "paste_line_threshold" => {
                    if value.is_null() {
                        continue;
                    }
                    let threshold = value
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or_else(|| {
                            ConfigError::Invalid(
                                "paste_line_threshold must be an integer 1..=99".into(),
                            )
                        })?;
                    config.paste_line_threshold = threshold;
                }
                "paste_custom_items" => {
                    if value.is_null() {
                        continue;
                    }
                    let items: Vec<paste::CustomPasteItem> = serde_json::from_value(value.clone())
                        .map_err(|error| {
                            ConfigError::Invalid(format!("paste_custom_items invalid: {error}"))
                        })?;
                    config.paste_custom_items = paste::normalize_custom_paste_items(items);
                }
                "sidebar_width" | "sidebar_min_width" | "sidebar_max_width" | "min_width"
                | "min_height" | "min_pane_width" | "min_pane_height" => {
                    let parsed_u16 = json_u16(value).ok_or_else(|| {
                        ConfigError::Invalid(format!("{key} must be an integer 0..65535"))
                    })?;
                    match key.as_str() {
                        "sidebar_width" => config.sidebar_width = parsed_u16,
                        "sidebar_min_width" => config.sidebar_min_width = parsed_u16,
                        "sidebar_max_width" => config.sidebar_max_width = parsed_u16,
                        "min_width" => config.min_width = parsed_u16,
                        "min_height" => config.min_height = parsed_u16,
                        "min_pane_width" => config.min_pane_width = parsed_u16,
                        "min_pane_height" => config.min_pane_height = parsed_u16,
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        config.validate()?;
        Ok(config)
    }
}

/// 配置错误。
#[derive(Debug)]
pub enum ConfigError {
    /// HOME 缺失，无法定位 settings.json。
    HomeMissing,
    /// IO 错误。
    Io(std::io::Error),
    /// JSON 结构或取值非法。
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HomeMissing => write!(formatter, "home directory unavailable"),
            Self::Io(error) => write!(formatter, "io error: {error}"),
            Self::Invalid(message) => write!(formatter, "invalid settings: {message}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

/// 用户数据根：生产 `~/.lx-t`，开发 `~/.lx-t-dev`；与数据库同根。
pub fn user_data_root() -> Result<PathBuf, ConfigError> {
    let db_dir = database_dir(is_dev_environment()).map_err(|_| ConfigError::HomeMissing)?;
    db_dir
        .parent()
        .map(Path::to_path_buf)
        .ok_or(ConfigError::HomeMissing)
}

/// 用户级 settings.json 路径。
pub fn settings_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("settings.json"))
}

/// 载入用户 settings.json；文件缺失或 HOME 不可用时返回默认配置。
pub fn load_settings() -> Result<Config, ConfigError> {
    let path = match settings_path() {
        Ok(path) => path,
        Err(_) => return Ok(Config::default()),
    };
    load_or_default(&path)
}

/// 保存用户 settings.json；先校验再原子写入。
pub fn save_settings(config: &Config) -> Result<(), ConfigError> {
    save(&settings_path()?, config)
}

/// 载入用户 settings.json；文件缺失或 HOME 不可用时返回默认配置。
///
/// 文件存在但内容非法时保留错误：调用方据此显示可见的加载告警并回退默认值。
pub fn load_or_default(path: &Path) -> Result<Config, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Config::from_json(&text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(error) => Err(ConfigError::Io(error)),
    }
}

/// 原子保存 settings.json：同目录临时文件写完重命名，失败清理临时文件。
pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    config.validate()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = temp_path(path);
    std::fs::write(&temp, config.to_json())?;
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    Ok(())
}

/// 同目录临时文件名：`settings.json.tmp.<pid>`（写入后立即重命名，不跨目录）。
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings.json".into());
    path.with_file_name(format!("{name}.tmp.{}", std::process::id()))
}

/// `serde_json::Value` 到 u16 的严格转换；非整数或越界返回 None。
fn json_u16(value: &serde_json::Value) -> Option<u16> {
    value.as_u64().and_then(|n| u16::try_from(n).ok())
}

/// 布尔解析：接受 JSON bool，也兼容手写的 0/1。
fn json_bool(value: &serde_json::Value) -> Option<bool> {
    match value {
        serde_json::Value::Bool(value) => Some(*value),
        serde_json::Value::Number(num) => match num.as_u64() {
            Some(0) => Some(false),
            Some(1) => Some(true),
            _ => None,
        },
        _ => None,
    }
}

fn escape_json_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

#[cfg(test)]
mod tests;
