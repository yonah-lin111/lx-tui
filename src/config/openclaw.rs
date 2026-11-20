//! OpenClaw Gateway 连接与通知配置（`config/openclaw.json`）。
//!
//! 缺失文件返回默认值，损坏或非法配置返回错误；
//! 保存先校验再创建父目录、经 `write_file_atomic` 原子写入并收紧权限至 0600。
//! 只读探测本机 `~/.openclaw/openclaw.json`，绝不反向写回。

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 进程内临时文件序号，保证并发保存不会互相覆盖。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 本机 OpenClaw Gateway 默认 WebSocket 地址。
pub const DEFAULT_GATEWAY_URL: &str = "ws://127.0.0.1:18789";

/// 本机 OpenClaw Gateway 默认端口。
const DEFAULT_GATEWAY_PORT: u64 = 18789;

/// `config/openclaw.json` 中的 OpenClaw 客户端配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawSettings {
    /// 是否启用 Automation 模式的 OpenClaw 后台连接。
    pub enabled: bool,
    /// OpenClaw Gateway WebSocket 地址。
    pub gateway_url: String,
    /// Gateway 共享认证令牌（空串时可回退本机只读探测）。
    pub auth_token: String,
    /// 默认对话 Agent ID（空串表示沿用 OpenClaw 默认 Agent）。
    pub default_agent: String,
    /// 应用失焦时是否发送 OS 桌面通知。
    pub desktop_notifications: bool,
    /// 应用聚焦时是否展示顶部应用内提醒横幅。
    pub in_app_alerts: bool,
    /// 启动后是否维持常驻后台连接。
    pub background_connect: bool,
}

impl Default for OpenClawSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            gateway_url: DEFAULT_GATEWAY_URL.to_string(),
            auth_token: String::new(),
            default_agent: String::new(),
            desktop_notifications: true,
            in_app_alerts: true,
            background_connect: true,
        }
    }
}

/// 从本机 `~/.openclaw/openclaw.json` 只读探测到的连接与 Agent 信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LocalOpenClawDetection {
    /// 探测到的配置文件路径。
    pub config_path: PathBuf,
    /// 是否检测到有效的本机配置文件。
    pub installed: bool,
    /// 推导出的本机 Gateway WebSocket 地址。
    pub gateway_url: String,
    /// 网关认证模式（如 `"token"` / `"none"`）。
    pub auth_mode: Option<String>,
    /// 网关共享认证令牌（空值按 `None` 处理）。
    pub auth_token: Option<String>,
    /// 探测到的默认 Agent ID。
    pub default_agent: Option<String>,
    /// 已配置的全部 Agent ID 列表。
    pub configured_agents: Vec<String>,
}

/// 返回用户级 `config/openclaw.json` 路径（`~/.lx-t[-dev]/config/openclaw.json`）。
pub fn openclaw_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("openclaw.json"))
}

/// 载入用户 `config/openclaw.json`；文件缺失或 HOME 不可用时返回默认配置。
///
/// 文件存在但 JSON 损坏或字段非法时返回 `Err(ConfigError)`。
pub fn load_openclaw() -> Result<OpenClawSettings, ConfigError> {
    let path = match openclaw_config_path() {
        Ok(path) => path,
        Err(ConfigError::HomeMissing) => return Ok(OpenClawSettings::default()),
        Err(error) => return Err(error),
    };
    load_openclaw_from(&path)
}

/// 从指定路径载入 OpenClaw 配置；文件缺失时返回默认配置。
///
/// 文件存在但 JSON 损坏或校验失败时返回 `Err(ConfigError)`。
pub fn load_openclaw_from(path: &Path) -> Result<OpenClawSettings, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(OpenClawSettings::default());
        }
        Err(error) => return Err(ConfigError::Io(error)),
    };
    let settings: OpenClawSettings = serde_json::from_str(&text)
        .map_err(|error| ConfigError::Invalid(format!("malformed json: {error}")))?;
    validate(&settings)?;
    Ok(settings)
}

/// 校验并原子保存用户 `config/openclaw.json`（Unix 下收紧至 0600）。
pub fn save_openclaw(settings: &OpenClawSettings) -> Result<(), ConfigError> {
    let path = openclaw_config_path()?;
    save_openclaw_to(&path, settings)
}

/// 校验并原子保存 OpenClaw 配置到指定路径（先收紧临时文件至 0600 再替换，消除竞态窗口）。
pub fn save_openclaw_to(path: &Path, settings: &OpenClawSettings) -> Result<(), ConfigError> {
    validate(settings)?;
    let body = serde_json::to_string_pretty(settings)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    let body = format!("{body}\n");
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
        crate::platform::restrict_dir_permissions(parent)?;
    }

    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "openclaw.json".to_string());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_file_name(format!(".{name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    if let Err(error) = crate::platform::restrict_file_permissions(&temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    if let Err(error) = crate::platform::rename_over(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    Ok(())
}

/// 校验 OpenClaw 配置：要求 `ws://`/`wss://`、非空主机名，且 url/token/agent 无空白或控制字符。
pub fn validate(settings: &OpenClawSettings) -> Result<(), ConfigError> {
    if has_whitespace_or_control(&settings.gateway_url) {
        return Err(ConfigError::Invalid(
            "gateway_url must not contain whitespace or control characters".into(),
        ));
    }
    validate_gateway_url(&settings.gateway_url)?;

    if has_whitespace_or_control(&settings.auth_token) {
        return Err(ConfigError::Invalid(
            "auth_token must not contain whitespace or control characters".into(),
        ));
    }
    if has_whitespace_or_control(&settings.default_agent) {
        return Err(ConfigError::Invalid(
            "default_agent must not contain whitespace or control characters".into(),
        ));
    }
    Ok(())
}

/// 只读探测本机 `~/.openclaw/openclaw.json`；缺失或损坏时返回 `None`。
pub fn detect_local_openclaw() -> Option<LocalOpenClawDetection> {
    let home = resolved_home_dir()?;
    let path = home.join(".openclaw").join("openclaw.json");
    detect_local_openclaw_from(&path)
}

/// 从指定路径只读解析 OpenClaw 配置文件；缺失、非对象或 JSON 损坏时返回 `None`。
pub fn detect_local_openclaw_from(path: &Path) -> Option<LocalOpenClawDetection> {
    let raw = std::fs::read_to_string(path).ok()?;
    let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
    if !json.is_object() {
        return None;
    }

    let port = json
        .pointer("/gateway/port")
        .and_then(|value| value.as_u64())
        .filter(|port| (1..=65535).contains(port))
        .unwrap_or(DEFAULT_GATEWAY_PORT);
    let auth_mode = non_empty_trimmed(json.pointer("/gateway/auth/mode"));
    let auth_token = non_empty_trimmed(json.pointer("/gateway/auth/token"));
    let system_default = non_empty_trimmed(json.pointer("/agents/defaults/systemAgent/agentId"));

    let (configured_agents, list_default) = extract_agents(&json);
    let default_agent = system_default.or(list_default);

    Some(LocalOpenClawDetection {
        config_path: path.to_path_buf(),
        installed: true,
        gateway_url: format!("ws://127.0.0.1:{port}"),
        auth_mode,
        auth_token,
        default_agent,
        configured_agents,
    })
}

/// 解析后的 OpenClaw 生效连接参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveOpenClawConnection {
    pub gateway_url: String,
    pub auth_token: String,
    pub used_auto_detect: bool,
    pub allow_empty_token: bool,
}

/// 返回令牌脱敏预览（供设置页展示，不暴露原文）。
pub fn token_preview(token: &str) -> Option<String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() >= 8 {
        let first4: String = chars.iter().take(4).collect();
        let last4: String = chars[chars.len() - 4..].iter().collect();
        Some(format!("{first4}...{last4}"))
    } else {
        Some("••••".to_string())
    }
}

/// 解析实际连接参数（含本机 `auth.mode == "none"` 空令牌放行判定）。
pub fn resolve_connection_params(settings: &OpenClawSettings) -> EffectiveOpenClawConnection {
    if settings.auth_token.is_empty() {
        return resolve_connection_params_with_detection(
            settings,
            detect_local_openclaw().as_ref(),
        );
    }
    EffectiveOpenClawConnection {
        gateway_url: settings.gateway_url.clone(),
        auth_token: settings.auth_token.clone(),
        used_auto_detect: false,
        allow_empty_token: false,
    }
}

/// 基于给定只读探测结果解析实际连接参数。
pub fn resolve_connection_params_with_detection(
    settings: &OpenClawSettings,
    detected: Option<&LocalOpenClawDetection>,
) -> EffectiveOpenClawConnection {
    if settings.auth_token.is_empty()
        && let Some(local) = detected
    {
        let is_default_url = settings.gateway_url == DEFAULT_GATEWAY_URL;
        let is_local_url = settings.gateway_url == local.gateway_url;
        let allow_empty_token =
            local.auth_mode.as_deref() == Some("none") && (is_default_url || is_local_url);
        if is_default_url {
            let token = local.auth_token.clone().unwrap_or_default();
            let used =
                !token.is_empty() || local.gateway_url != DEFAULT_GATEWAY_URL || allow_empty_token;
            if used {
                return EffectiveOpenClawConnection {
                    gateway_url: local.gateway_url.clone(),
                    auth_token: token,
                    used_auto_detect: true,
                    allow_empty_token,
                };
            }
        } else if allow_empty_token {
            return EffectiveOpenClawConnection {
                gateway_url: settings.gateway_url.clone(),
                auth_token: String::new(),
                used_auto_detect: false,
                allow_empty_token: true,
            };
        }
    }
    EffectiveOpenClawConnection {
        gateway_url: settings.gateway_url.clone(),
        auth_token: settings.auth_token.clone(),
        used_auto_detect: false,
        allow_empty_token: false,
    }
}

/// 计算实际连接参数 `(gateway_url, auth_token, used_auto_detect)`。
///
/// 当 `auth_token` 为空且 `gateway_url == DEFAULT_GATEWAY_URL` 时，
/// 只读回退到 `detect_local_openclaw()`。
pub fn effective_connection_params(settings: &OpenClawSettings) -> (String, String, bool) {
    let resolved = resolve_connection_params(settings);
    (
        resolved.gateway_url,
        resolved.auth_token,
        resolved.used_auto_detect,
    )
}

#[cfg(test)]
fn effective_connection_params_with_detection(
    settings: &OpenClawSettings,
    detected: Option<LocalOpenClawDetection>,
) -> (String, String, bool) {
    let resolved = resolve_connection_params_with_detection(settings, detected.as_ref());
    (
        resolved.gateway_url,
        resolved.auth_token,
        resolved.used_auto_detect,
    )
}

fn has_whitespace_or_control(value: &str) -> bool {
    value
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control())
}

fn validate_gateway_url(url: &str) -> Result<(), ConfigError> {
    let rest = url
        .strip_prefix("ws://")
        .or_else(|| url.strip_prefix("wss://"))
        .ok_or_else(|| {
            ConfigError::Invalid("gateway_url must start with ws:// or wss://".into())
        })?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let (host, port_part) = if let Some(after_bracket) = host_port.strip_prefix('[') {
        let Some((ipv6_host, suffix)) = after_bracket.split_once(']') else {
            return Err(ConfigError::Invalid(
                "gateway_url has an unclosed IPv6 host bracket".into(),
            ));
        };
        if suffix.is_empty() {
            (ipv6_host, None)
        } else if let Some(port) = suffix.strip_prefix(':') {
            (ipv6_host, Some(port))
        } else {
            return Err(ConfigError::Invalid(
                "gateway_url has an invalid host".into(),
            ));
        }
    } else if let Some((host, port)) = host_port.split_once(':') {
        (host, Some(port))
    } else {
        (host_port, None)
    };
    if host.is_empty() {
        return Err(ConfigError::Invalid(
            "gateway_url must include a non-empty host".into(),
        ));
    }
    if let Some(port) = port_part
        && (port.is_empty() || port.parse::<u16>().is_err())
    {
        return Err(ConfigError::Invalid(
            "gateway_url has an invalid port".into(),
        ));
    }
    Ok(())
}

fn non_empty_trimmed(value: Option<&serde_json::Value>) -> Option<String> {
    value
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 兼容 OpenClaw 2026.9.3 `agents.list` 数组与旧版 `agents.entries` 对象映射。
fn extract_agents(json: &serde_json::Value) -> (Vec<String>, Option<String>) {
    let mut agents = Vec::new();
    let mut default_agent = None;

    if let Some(list) = json
        .pointer("/agents/list")
        .and_then(|value| value.as_array())
    {
        for item in list {
            let Some(id) = item
                .get("id")
                .and_then(|value| value.as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
            else {
                continue;
            };
            push_unique(&mut agents, id);
            if default_agent.is_none()
                && item.get("default").and_then(|value| value.as_bool()) == Some(true)
            {
                default_agent = Some(id.to_string());
            }
        }
    }

    if let Some(entries) = json
        .pointer("/agents/entries")
        .and_then(|value| value.as_object())
    {
        for (id, entry) in entries {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                continue;
            }
            push_unique(&mut agents, trimmed);
            if default_agent.is_none()
                && entry.get("default").and_then(|value| value.as_bool()) == Some(true)
            {
                default_agent = Some(trimmed.to_string());
            }
        }
    }

    (agents, default_agent)
}

fn push_unique(items: &mut Vec<String>, candidate: &str) {
    if !items.iter().any(|existing| existing == candidate) {
        items.push(candidate.to_string());
    }
}

fn resolved_home_dir() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(home) = crate::platform::test_home_override() {
        return Some(home);
    }
    crate::platform::home_dir()
}

#[cfg(test)]
mod tests;
