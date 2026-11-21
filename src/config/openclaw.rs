//! OpenClaw Gateway 多主机连接与通知配置（`config/openclaw.json`）。
//!
//! 缺失文件返回默认值，损坏或非法配置返回错误；
//! 保存先校验再创建父目录、经临时文件先收紧至 0600 再原子替换。
//! 仅当目标网关为本机 loopback 地址时才只读探测 `~/.openclaw/openclaw.json`，绝不反向写回。

pub mod device;

pub use device::{
    OpenClawDeviceIdentity, load_or_create_device_identity, load_or_create_device_identity_in,
    openclaw_device_identity_path,
};

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Deserializer, Serialize};

use super::{ConfigError, user_data_root};

/// 进程内临时文件序号，保证并发保存不会互相覆盖。
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
/// 进程级 `openclaw.json` 读改写互斥锁（配置保存与设置服务共用）。
static OPENCLAW_CONFIG_IO_LOCK: std::sync::OnceLock<std::sync::Mutex<()>> =
    std::sync::OnceLock::new();

/// 内置本机 OpenClaw Gateway 固定 ID。
pub const LOCAL_GATEWAY_ID: &str = "local";

/// 本机 OpenClaw Gateway 默认 WebSocket 地址。
pub const DEFAULT_GATEWAY_URL: &str = "ws://127.0.0.1:18789";

/// 本机 OpenClaw Gateway 默认端口。
const DEFAULT_GATEWAY_PORT: u64 = 18789;

/// 单台 OpenClaw Gateway 主机配置项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenClawGatewayProfile {
    /// 稳定短 slug 标识（如 `"local"`、`"lab-mac-mini"`）。
    pub id: String,
    /// 用户可读主机名（如 `"Local"`、`"Lab Mac mini"`）。
    pub name: String,
    /// 是否启用该主机的连接。
    pub enabled: bool,
    /// OpenClaw Gateway WebSocket 地址（`ws://` 或 `wss://`）。
    pub gateway_url: String,
    /// Gateway 共享认证令牌（空串时本机可回退只读探测）。
    pub auth_token: String,
    /// 配对成功后由 Gateway 颁发的持久化设备令牌（优先用于重连）。
    #[serde(default)]
    pub device_token: String,
    /// 该主机的默认对话 Agent ID（空串表示沿用远端默认 Agent）。
    pub default_agent: String,
    /// 是否显式放行空令牌（用于无鉴权局域网网关）。
    #[serde(default)]
    pub allow_empty_token: bool,
}

impl Default for OpenClawGatewayProfile {
    fn default() -> Self {
        Self {
            id: LOCAL_GATEWAY_ID.to_string(),
            name: "Local".to_string(),
            enabled: true,
            gateway_url: DEFAULT_GATEWAY_URL.to_string(),
            auth_token: String::new(),
            device_token: String::new(),
            default_agent: String::new(),
            allow_empty_token: false,
        }
    }
}

impl OpenClawGatewayProfile {
    /// 判断该主机配置的 WebSocket 地址是否指向本机回环。
    pub fn is_loopback(&self) -> bool {
        is_loopback_gateway_url(&self.gateway_url)
    }

    /// 提取供 UI 展示的 `host:port`（去掉 `ws://`/`wss://`、用户信息与路径）。
    pub fn address_display(&self) -> String {
        gateway_address_display(&self.gateway_url)
    }
}

/// `config/openclaw.json` 中的多主机 OpenClaw 客户端配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenClawSettings {
    /// 是否启用 Automation 模式的 OpenClaw 后台连接总开关。
    pub enabled: bool,
    /// 默认主机 ID（新开 Automation 窗格的默认绑定目标）。
    pub default_gateway: String,
    /// 已配置的全部 OpenClaw 主机列表（至少保留 1 台）。
    pub gateways: Vec<OpenClawGatewayProfile>,
    /// 应用失焦时是否发送 OS 桌面通知。
    pub desktop_notifications: bool,
    /// 应用聚焦时是否展示/收纳应用内提醒。
    pub in_app_alerts: bool,
    /// 启动后是否维持常驻后台连接（默认关闭，仅进入 Automation 窗格时自动连接全部启用主机）。
    pub background_connect: bool,
    /// 兼容旧版单机字段（反序列化旧配置或测试结构体字面量升级用，序列化写出时跳过）。
    #[serde(default, skip_serializing)]
    pub gateway_url: String,
    /// 兼容旧版单机字段（序列化写出时跳过）。
    #[serde(default, skip_serializing)]
    pub auth_token: String,
    /// 兼容旧版单机字段（序列化写出时跳过）。
    #[serde(default, skip_serializing)]
    pub default_agent: String,
}

impl Default for OpenClawSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            default_gateway: LOCAL_GATEWAY_ID.to_string(),
            gateways: vec![OpenClawGatewayProfile::default()],
            desktop_notifications: true,
            in_app_alerts: true,
            background_connect: false,
            gateway_url: DEFAULT_GATEWAY_URL.to_string(),
            auth_token: String::new(),
            default_agent: String::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct RawOpenClawSettings {
    enabled: bool,
    default_gateway: String,
    gateways: Option<Vec<OpenClawGatewayProfile>>,
    desktop_notifications: bool,
    in_app_alerts: bool,
    background_connect: bool,
    gateway_url: String,
    auth_token: String,
    default_agent: String,
}

impl Default for RawOpenClawSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            default_gateway: LOCAL_GATEWAY_ID.to_string(),
            gateways: None,
            desktop_notifications: true,
            in_app_alerts: true,
            background_connect: false,
            gateway_url: DEFAULT_GATEWAY_URL.to_string(),
            auth_token: String::new(),
            default_agent: String::new(),
        }
    }
}

impl<'de> Deserialize<'de> for OpenClawSettings {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = RawOpenClawSettings::deserialize(deserializer)?;
        match raw.gateways {
            None => {
                // 旧版单机平面 JSON：无 `gateways` 键时迁入 `local` 主机项。
                let settings = Self {
                    enabled: raw.enabled,
                    default_gateway: raw.default_gateway,
                    gateways: Vec::new(),
                    desktop_notifications: raw.desktop_notifications,
                    in_app_alerts: raw.in_app_alerts,
                    background_connect: raw.background_connect,
                    gateway_url: raw.gateway_url,
                    auth_token: raw.auth_token,
                    default_agent: raw.default_agent,
                };
                Ok(settings.normalize())
            }
            Some(gateways) => {
                let mut settings = Self {
                    enabled: raw.enabled,
                    default_gateway: raw.default_gateway,
                    gateways,
                    desktop_notifications: raw.desktop_notifications,
                    in_app_alerts: raw.in_app_alerts,
                    background_connect: raw.background_connect,
                    gateway_url: raw.gateway_url,
                    auth_token: raw.auth_token,
                    default_agent: raw.default_agent,
                };
                if !settings.gateways.is_empty() {
                    if settings.default_gateway.trim().is_empty()
                        || !settings
                            .gateways
                            .iter()
                            .any(|g| g.id == settings.default_gateway)
                    {
                        settings.default_gateway = settings.gateways[0].id.clone();
                    }
                    settings.sync_legacy_from_default();
                }
                Ok(settings)
            }
        }
    }
}

impl OpenClawSettings {
    /// 归一化多主机配置：旧版单机字段自动迁入 `local` 主机项，保证至少存在 1 条主机配置。
    pub fn normalize(mut self) -> Self {
        if self.gateways.is_empty() {
            let url = if self.gateway_url.is_empty() {
                DEFAULT_GATEWAY_URL.to_string()
            } else {
                self.gateway_url.clone()
            };
            self.gateways.push(OpenClawGatewayProfile {
                id: LOCAL_GATEWAY_ID.to_string(),
                name: "Local".to_string(),
                enabled: true,
                gateway_url: url,
                auth_token: self.auth_token.clone(),
                device_token: String::new(),
                default_agent: self.default_agent.clone(),
                allow_empty_token: false,
            });
        } else if self.has_legacy_override() {
            self.gateways[0].gateway_url = self.gateway_url.clone();
            self.gateways[0].auth_token = self.auth_token.clone();
            self.gateways[0].default_agent = self.default_agent.clone();
        }
        if self.default_gateway.trim().is_empty()
            || !self.gateways.iter().any(|g| g.id == self.default_gateway)
        {
            self.default_gateway = self.gateways[0].id.clone();
        }
        self.sync_legacy_from_default();
        self
    }

    /// 将默认主机的连接字段同步回兼容平面字段，保证尚未升级的只读调用方读取一致。
    pub fn sync_legacy_from_default(&mut self) {
        if let Some(profile) = self.default_profile().cloned() {
            self.gateway_url = profile.gateway_url;
            self.auth_token = profile.auth_token;
            self.default_agent = profile.default_agent;
        }
    }

    /// 返回归一化后的生效主机列表（兼容测试直接改写旧平面字段的构造方式）。
    pub fn effective_gateways(&self) -> Vec<OpenClawGatewayProfile> {
        self.clone().normalize().gateways
    }

    /// 按主机 ID 查找配置项。
    pub fn gateway(&self, id: &str) -> Option<&OpenClawGatewayProfile> {
        self.gateways.iter().find(|g| g.id == id)
    }

    /// 按主机 ID 查找可变配置项。
    pub fn gateway_mut(&mut self, id: &str) -> Option<&mut OpenClawGatewayProfile> {
        self.gateways.iter_mut().find(|g| g.id == id)
    }

    /// 返回当前默认主机配置（若 `default_gateway` 未命中则回退首台主机）。
    pub fn default_profile(&self) -> Option<&OpenClawGatewayProfile> {
        self.gateway(&self.default_gateway)
            .or_else(|| self.gateways.first())
    }

    /// 返回考虑旧平面字段覆盖后的主连接配置。
    pub fn primary_profile(&self) -> OpenClawGatewayProfile {
        self.clone()
            .normalize()
            .default_profile()
            .cloned()
            .unwrap_or_default()
    }

    fn has_legacy_override(&self) -> bool {
        self.gateways.len() == 1
            && self.gateways[0] == OpenClawGatewayProfile::default()
            && (self.gateway_url != DEFAULT_GATEWAY_URL
                || !self.auth_token.is_empty()
                || !self.default_agent.is_empty())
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

/// 本机探测结果别名。
pub type DetectedLocalOpenClaw = LocalOpenClawDetection;

/// 返回用户级 `config/openclaw.json` 路径（`~/.lx-t[-dev]/config/openclaw.json`）。
pub fn openclaw_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("openclaw.json"))
}

/// 返回进程级 `openclaw.json` 读改写互斥锁（配置与设置服务必须共用）。
pub fn openclaw_config_io_lock() -> &'static std::sync::Mutex<()> {
    OPENCLAW_CONFIG_IO_LOCK.get_or_init(|| std::sync::Mutex::new(()))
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

/// 校验并原子保存 OpenClaw 配置到指定路径（先创建 0600 临时文件再替换，消除竞态窗口）。
pub fn save_openclaw_to(path: &Path, settings: &OpenClawSettings) -> Result<(), ConfigError> {
    validate(settings)?;
    let normalized = settings.clone().normalize();
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    write_private_file_atomic(path, &format!("{body}\n"))
}

/// 以 0600 权限原子写入敏感配置文件（供 `openclaw.json` 与 `openclaw_device.json` 共用）。
pub(super) fn write_private_file_atomic(path: &Path, body: &str) -> Result<(), ConfigError> {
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
        let mut file = match crate::platform::create_private_file(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                // 进程号复用等场景下可能残留同名临时文件：清理后独占重建。
                std::fs::remove_file(&temp)?;
                crate::platform::create_private_file(&temp)?
            }
            Err(error) => return Err(error),
        };
        file.write_all(body.as_bytes())?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(error) = write_res {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    if let Err(error) = crate::platform::rename_over(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(ConfigError::Io(error));
    }
    Ok(())
}

/// 校验多主机 OpenClaw 配置：要求非空列表、唯一 slug ID、`ws://`/`wss://` URL、无空白/控制字符。
pub fn validate(settings: &OpenClawSettings) -> Result<(), ConfigError> {
    if settings.gateways.is_empty() {
        return Err(ConfigError::Invalid("gateways must not be empty".into()));
    }
    if has_whitespace_or_control(&settings.default_gateway) {
        return Err(ConfigError::Invalid(
            "default_gateway must not contain whitespace or control characters".into(),
        ));
    }

    let gateways: Vec<OpenClawGatewayProfile> = if settings.has_legacy_override() {
        let mut overridden = settings.gateways.clone();
        overridden[0].gateway_url = settings.gateway_url.clone();
        overridden[0].auth_token = settings.auth_token.clone();
        overridden[0].default_agent = settings.default_agent.clone();
        overridden
    } else {
        settings.gateways.clone()
    };

    let mut seen_ids = HashSet::with_capacity(gateways.len());
    for profile in &gateways {
        validate_gateway_profile(profile)?;
        if !seen_ids.insert(profile.id.as_str()) {
            return Err(ConfigError::Invalid(format!(
                "duplicate gateway id: {}",
                profile.id
            )));
        }
    }

    if !settings.default_gateway.is_empty()
        && settings.default_gateway != LOCAL_GATEWAY_ID
        && !gateways.iter().any(|g| g.id == settings.default_gateway)
    {
        return Err(ConfigError::Invalid(format!(
            "default_gateway '{}' does not match any configured gateway",
            settings.default_gateway
        )));
    }

    Ok(())
}

/// 校验单个 OpenClaw Gateway 主机配置项。
pub fn validate_gateway_profile(profile: &OpenClawGatewayProfile) -> Result<(), ConfigError> {
    if !is_valid_gateway_id(&profile.id) {
        return Err(ConfigError::Invalid(
            "gateway id must be non-empty ASCII alphanumeric, '-' or '_'".into(),
        ));
    }
    if profile.name.chars().any(char::is_control) {
        return Err(ConfigError::Invalid(
            "gateway name must not contain control characters".into(),
        ));
    }
    if profile.name.trim().is_empty() {
        return Err(ConfigError::Invalid(
            "gateway name must not be empty".into(),
        ));
    }
    if has_whitespace_or_control(&profile.gateway_url) {
        return Err(ConfigError::Invalid(
            "gateway_url must not contain whitespace or control characters".into(),
        ));
    }
    validate_gateway_url(&profile.gateway_url)?;

    if has_whitespace_or_control(&profile.auth_token) {
        return Err(ConfigError::Invalid(
            "auth_token must not contain whitespace or control characters".into(),
        ));
    }
    if has_whitespace_or_control(&profile.device_token) {
        return Err(ConfigError::Invalid(
            "device_token must not contain whitespace or control characters".into(),
        ));
    }
    if has_whitespace_or_control(&profile.default_agent) {
        return Err(ConfigError::Invalid(
            "default_agent must not contain whitespace or control characters".into(),
        ));
    }
    Ok(())
}

/// 判断主机 ID 是否为合法非空 slug（ASCII 字母数字、`'-'`、`'_'`）。
pub fn is_valid_gateway_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

/// 去掉 `ws://` / `wss://` 前缀（ASCII 大小写不敏感，按字符边界安全截取）。
pub fn strip_ws_scheme(raw: &str) -> Option<&str> {
    ["ws://", "wss://"].iter().find_map(|prefix| {
        raw.get(..prefix.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            .then(|| &raw[prefix.len()..])
    })
}

/// 唯一真源：判断目标 WebSocket URL 是否指向本机 loopback。
pub fn is_loopback_gateway_url(raw: &str) -> bool {
    let Some(host) = extract_gateway_host(raw) else {
        return false;
    };
    let lower = host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.parse::<std::net::Ipv6Addr>().is_ok_and(|ip| {
            ip.to_ipv4_mapped()
                .map_or(ip.is_loopback(), |v4| v4.is_loopback())
        })
        || lower
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// 提取用于界面展示的 `host:port`（去掉 `ws://` / `wss://`、用户信息与路径）。
pub fn gateway_address_display(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some(rest) = strip_ws_scheme(trimmed) else {
        return trimmed.to_string();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    host_port.to_string()
}

fn extract_gateway_host(raw: &str) -> Option<&str> {
    let rest = strip_ws_scheme(raw.trim())?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (ipv6_host, suffix) = after_bracket.split_once(']')?;
        if !suffix.is_empty() && !suffix.starts_with(':') {
            return None;
        }
        return (!ipv6_host.is_empty()).then_some(ipv6_host);
    }
    if host_port.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some(host_port);
    }
    let host = host_port.split_once(':').map_or(host_port, |(h, _)| h);
    (!host.is_empty()).then_some(host)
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

/// 解析后的单主机 OpenClaw 生效连接参数（支持共享令牌与设备令牌）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedConnectionParams {
    pub gateway_url: String,
    pub auth_token: String,
    pub device_token: String,
    pub used_auto_detect: bool,
    pub allow_empty_token: bool,
}

/// 兼容旧调用方的生效连接参数视图。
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
    match chars.len() {
        0..=11 => Some("••••".to_string()),
        12..=15 => {
            let first2: String = chars.iter().take(2).collect();
            let last2: String = chars[chars.len() - 2..].iter().collect();
            Some(format!("{first2}...{last2}"))
        }
        _ => {
            let first4: String = chars.iter().take(4).collect();
            let last4: String = chars[chars.len() - 4..].iter().collect();
            Some(format!("{first4}...{last4}"))
        }
    }
}

/// 按单个主机配置解析连接参数（自动按是否 loopback 决定是否探测 `~/.openclaw/openclaw.json`）。
pub fn resolve_connection_params_for_gateway(
    profile: &OpenClawGatewayProfile,
) -> Option<ResolvedConnectionParams> {
    let detected = if is_loopback_gateway_url(&profile.gateway_url)
        && profile.auth_token.trim().is_empty()
        && profile.device_token.trim().is_empty()
    {
        detect_local_openclaw()
    } else {
        None
    };
    resolve_connection_params_for_profile(profile, detected.as_ref())
}

/// 基于给定只读探测结果解析单个主机的连接参数；
/// 仅当目标地址为本机 loopback 时才允许回退 `~/.openclaw/openclaw.json`。
pub fn resolve_connection_params_for_profile(
    profile: &OpenClawGatewayProfile,
    detected: Option<&LocalOpenClawDetection>,
) -> Option<ResolvedConnectionParams> {
    let url = profile.gateway_url.trim();
    if validate_gateway_url(url).is_err() {
        return None;
    }

    let auth_token = profile.auth_token.trim().to_string();
    let device_token = profile.device_token.trim().to_string();

    if is_loopback_gateway_url(url)
        && auth_token.is_empty()
        && device_token.is_empty()
        && let Some(local) = detected
    {
        let is_default_url = url == DEFAULT_GATEWAY_URL;
        let is_local_url = url == local.gateway_url;
        let local_none =
            local.auth_mode.as_deref() == Some("none") && (is_default_url || is_local_url);
        if is_default_url {
            let token = local.auth_token.clone().unwrap_or_default();
            let used = !token.is_empty() || local.gateway_url != DEFAULT_GATEWAY_URL || local_none;
            if used {
                return Some(ResolvedConnectionParams {
                    gateway_url: local.gateway_url.clone(),
                    auth_token: token,
                    device_token: String::new(),
                    used_auto_detect: true,
                    allow_empty_token: profile.allow_empty_token || local_none,
                });
            }
        } else if local_none {
            return Some(ResolvedConnectionParams {
                gateway_url: url.to_string(),
                auth_token: String::new(),
                device_token: String::new(),
                used_auto_detect: false,
                allow_empty_token: true,
            });
        }
    }

    if !profile.allow_empty_token && auth_token.is_empty() && device_token.is_empty() {
        return None;
    }

    Some(ResolvedConnectionParams {
        gateway_url: url.to_string(),
        auth_token,
        device_token,
        used_auto_detect: false,
        allow_empty_token: profile.allow_empty_token,
    })
}

/// 解析默认主机的实际连接参数（含本机 `auth.mode == "none"` 空令牌放行判定）。
pub fn resolve_connection_params(settings: &OpenClawSettings) -> EffectiveOpenClawConnection {
    let profile = settings.primary_profile();
    let detected = if is_loopback_gateway_url(&profile.gateway_url)
        && profile.auth_token.trim().is_empty()
        && profile.device_token.trim().is_empty()
    {
        detect_local_openclaw()
    } else {
        None
    };
    resolve_connection_params_with_detection(settings, detected.as_ref())
}

/// 基于给定只读探测结果解析默认主机的实际连接参数。
pub fn resolve_connection_params_with_detection(
    settings: &OpenClawSettings,
    detected: Option<&LocalOpenClawDetection>,
) -> EffectiveOpenClawConnection {
    let profile = settings.primary_profile();
    match resolve_connection_params_for_profile(&profile, detected) {
        Some(resolved) => EffectiveOpenClawConnection {
            gateway_url: resolved.gateway_url,
            auth_token: if !resolved.auth_token.is_empty() {
                resolved.auth_token
            } else {
                resolved.device_token
            },
            used_auto_detect: resolved.used_auto_detect,
            allow_empty_token: resolved.allow_empty_token,
        },
        None => EffectiveOpenClawConnection {
            gateway_url: profile.gateway_url,
            auth_token: profile.auth_token,
            used_auto_detect: false,
            allow_empty_token: profile.allow_empty_token,
        },
    }
}

/// 计算默认主机实际连接参数 `(gateway_url, auth_token, used_auto_detect)`。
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

pub(crate) fn validate_gateway_url(url: &str) -> Result<(), ConfigError> {
    let rest = strip_ws_scheme(url).ok_or_else(|| {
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
