//! 远程终端连接配置（`config/remote.json`）：支持 IP（含可选端口，默认 22）、用户名、
//! 密码或本机 SSH 私钥路径（含可选口令）认证，以及 TOFU 首次连接自动学习的 SSH 主机公钥 SHA-256 指纹。

use std::collections::HashSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use super::{ConfigError, user_data_root};

/// 默认 SSH 端口。
pub const DEFAULT_SSH_PORT: u16 = 22;

/// 用户名最大字符数。
pub const REMOTE_USERNAME_MAX_CHARS: usize = 128;

/// 密码与私钥口令最大字符数。
pub const REMOTE_PASSWORD_MAX_CHARS: usize = 1024;

/// 私钥文件路径最大字符数。
pub const REMOTE_PRIVATE_KEY_PATH_MAX_CHARS: usize = 1024;

/// 主机 ID 最大字符数。
pub const REMOTE_ID_MAX_CHARS: usize = 64;

/// 自定义名称最大字符数。
pub const REMOTE_NAME_MAX_CHARS: usize = 128;

/// 远程主机 SSH 认证方式（默认 `Password`，兼容存量配置）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteAuthType {
    #[default]
    Password,
    Publickey,
}

impl RemoteAuthType {
    /// 大小写不敏感解析认证方式（支持 `password` / `publickey` / `key`）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "password" => Some(Self::Password),
            "publickey" | "key" => Some(Self::Publickey),
            _ => None,
        }
    }

    /// 序列化与 API 使用的标准小写值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Publickey => "publickey",
        }
    }

    /// TUI 弹窗次行展示标签。
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Publickey => "key",
        }
    }
}

impl<'de> Deserialize<'de> for RemoteAuthType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported auth_type {raw:?} (expected password or publickey)"
            ))
        })
    }
}

/// 远程主机操作系统类型（可选）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteOs {
    Linux,
    Mac,
    Windows,
}

impl RemoteOs {
    /// 大小写不敏感解析操作系统标识（支持 `linux` / `mac` / `macos` / `darwin` / `windows`）。
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "linux" => Some(Self::Linux),
            "mac" | "macos" | "darwin" => Some(Self::Mac),
            "windows" => Some(Self::Windows),
            _ => None,
        }
    }

    /// 序列化与配置使用的标准小写值。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Mac => "mac",
            Self::Windows => "windows",
        }
    }

    /// 界面展示的操作系统名称。
    pub fn label(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Mac => "macOS",
            Self::Windows => "Windows",
        }
    }
}

impl<'de> Deserialize<'de> for RemoteOs {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported os {raw:?} (expected linux, mac, macos, darwin, or windows)"
            ))
        })
    }
}

fn deserialize_optional_remote_os<'de, D>(deserializer: D) -> Result<Option<RemoteOs>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    match raw.as_deref().map(str::trim) {
        None | Some("") => Ok(None),
        Some(value) => RemoteOs::parse(value).map(Some).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unsupported os {value:?} (expected linux, mac, macos, darwin, or windows)"
            ))
        }),
    }
}

/// 解析后的标准 IP 与端口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParsedRemoteAddr {
    pub ip: IpAddr,
    pub port: u16,
}

impl ParsedRemoteAddr {
    /// 转为标准网络套接字地址。
    pub fn socket_addr(self) -> SocketAddr {
        SocketAddr::new(self.ip, self.port)
    }

    /// 规范化主机展示文本：默认 22 端口隐藏端口，非 22 端口显示 `ip:port` 或 `[ipv6]:port`。
    pub fn display_host(self) -> String {
        match (self.ip, self.port) {
            (IpAddr::V4(v4), DEFAULT_SSH_PORT) => v4.to_string(),
            (IpAddr::V4(v4), port) => format!("{v4}:{port}"),
            (IpAddr::V6(v6), DEFAULT_SSH_PORT) => format!("[{v6}]"),
            (IpAddr::V6(v6), port) => format!("[{v6}]:{port}"),
        }
    }

    /// 组合 `user@host`（非 22 端口带 `:port`）。
    pub fn display_target(self, username: &str) -> String {
        format!("{}@{}", username.trim(), self.display_host())
    }
}

/// 单条远程主机配置（支持自定义名称、操作系统、IP、用户名、密码/SSH 私钥认证及 TOFU 指纹）。
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteHostConfig {
    /// 稳定唯一标识（内部引用键，如 `remote-1`）。
    pub id: String,
    /// 用户自定义显示名称（可选，未设置时回退 `user@ip[:port]`）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// 远程主机操作系统（可选）。
    #[serde(
        default,
        deserialize_with = "deserialize_optional_remote_os",
        skip_serializing_if = "Option::is_none"
    )]
    pub os: Option<RemoteOs>,
    /// 用户配置的 IP 或 `IP:port`（支持 IPv4 / IPv6 / `[IPv6]:port`）。
    pub ip: String,
    /// SSH 登录用户名。
    pub username: String,
    /// SSH 认证方式（缺省按 `password` 兼容旧版配置）。
    #[serde(default)]
    pub auth_type: RemoteAuthType,
    /// SSH 登录密码（`password` 模式必填；0600 落盘，Debug 与 GET API 严禁透出明文）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// 本机 SSH 私钥文件路径（`publickey` 模式必填，支持 `~/` 与 `~\` 展开）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub private_key_path: String,
    /// 加密私钥的可选口令（`publickey` 模式可选；0600 落盘，Debug 与 GET API 严禁透出明文）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub passphrase: String,
    /// TOFU 首次连接自动保存的 SSH 服务器公钥 SHA-256 指纹（`SHA256:...`）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_key_fingerprint: Option<String>,
}

/// 自定义 Debug：始终脱敏密码与私钥口令，避免日志或测试失败泄漏凭据。
impl fmt::Debug for RemoteHostConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RemoteHostConfig")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("os", &self.os)
            .field("ip", &self.ip)
            .field("username", &self.username)
            .field("auth_type", &self.auth_type)
            .field("password", &"[REDACTED]")
            .field("private_key_path", &self.private_key_path)
            .field("passphrase", &"[REDACTED]")
            .field("host_key_fingerprint", &self.host_key_fingerprint)
            .finish()
    }
}

impl RemoteHostConfig {
    /// 解析地址与端口。
    pub fn parsed_addr(&self) -> Result<ParsedRemoteAddr, String> {
        parse_remote_ip(&self.ip)
    }

    /// 实际连接地址目标（`user@ip` 或 `user@ip:port`）；无法解析时回退 `user@raw_ip`。
    pub fn target_addr(&self) -> String {
        match self.parsed_addr() {
            Ok(addr) => addr.display_target(&self.username),
            Err(_) => format!("{}@{}", self.username.trim(), self.ip.trim()),
        }
    }

    /// 展示用目标：优先显示自定义名称，未设置时回退 `user@ip[:port]`。
    pub fn display_target(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            name.to_string()
        } else {
            self.target_addr()
        }
    }
}

/// 远程主机配置根对象（对应 `config/remote.json`）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteSettings {
    #[serde(default)]
    pub hosts: Vec<RemoteHostConfig>,
}

impl RemoteSettings {
    /// 按 ID 查找远程主机配置。
    pub fn host(&self, id: &str) -> Option<&RemoteHostConfig> {
        self.hosts.iter().find(|host| host.id == id)
    }

    /// 规范化字段首尾空白（保留密码与私钥口令原样，避免误裁首尾空格）。
    pub fn normalize(&mut self) {
        for host in &mut self.hosts {
            host.id = host.id.trim().to_string();
            host.name = host.name.trim().to_string();
            host.ip = host.ip.trim().to_string();
            host.username = host.username.trim().to_string();
            host.private_key_path = host.private_key_path.trim().to_string();
            if let Some(fp) = host.host_key_fingerprint.as_mut() {
                let trimmed = fp.trim();
                if trimmed.is_empty() {
                    host.host_key_fingerprint = None;
                } else if trimmed.len() != fp.len() {
                    *fp = trimmed.to_string();
                }
            }
        }
    }
}

/// 解析用户输入的 IP 字符串：
/// - `192.168.1.10`         -> `(192.168.1.10, 22)`
/// - `192.168.1.10:2222`    -> `(192.168.1.10, 2222)`
/// - `::1` / `fe80::1`      -> `(::1, 22)`
/// - `[::1]:2222`           -> `(::1, 2222)`
///
/// 拒绝域名、空白、控制字符、端口 `0` 或超范围端口。
pub fn parse_remote_ip(raw: &str) -> Result<ParsedRemoteAddr, String> {
    if raw.chars().any(char::is_control) {
        return Err("IP address must not contain control characters".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("IP address is required".into());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("IP address must not contain whitespace".into());
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ip_part, after)) = rest.split_once(']') else {
            return Err(format!("invalid IPv6 address: {trimmed}"));
        };
        let v6: Ipv6Addr = ip_part
            .parse()
            .map_err(|_| format!("invalid IPv6 address: {trimmed}"))?;
        let port = if after.is_empty() {
            DEFAULT_SSH_PORT
        } else if let Some(port_str) = after.strip_prefix(':') {
            parse_port(port_str)?
        } else {
            return Err(format!("invalid IPv6 port syntax: {trimmed}"));
        };
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V6(v6),
            port,
        });
    }
    if trimmed.matches(':').count() >= 2 {
        let v6: Ipv6Addr = trimmed
            .parse()
            .map_err(|_| format!("invalid IPv6 address: {trimmed}"))?;
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V6(v6),
            port: DEFAULT_SSH_PORT,
        });
    }
    if let Some((ip_part, port_str)) = trimmed.split_once(':') {
        let v4: Ipv4Addr = ip_part
            .parse()
            .map_err(|_| format!("invalid IPv4 address: {trimmed}"))?;
        let port = parse_port(port_str)?;
        return Ok(ParsedRemoteAddr {
            ip: IpAddr::V4(v4),
            port,
        });
    }
    let v4: Ipv4Addr = trimmed
        .parse()
        .map_err(|_| format!("invalid IP address (IPv4 or IPv6 required): {trimmed}"))?;
    Ok(ParsedRemoteAddr {
        ip: IpAddr::V4(v4),
        port: DEFAULT_SSH_PORT,
    })
}

fn parse_port(raw: &str) -> Result<u16, String> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid port number: {raw}"));
    }
    let port: u16 = raw
        .parse()
        .map_err(|_| format!("invalid port number: {raw}"))?;
    if port == 0 {
        return Err("port must be between 1 and 65535".into());
    }
    Ok(port)
}

/// 校验主机 ID：仅允许非空 ASCII 小写字母、数字、`-`、`_`，长度不超过上限。
pub fn is_valid_remote_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= REMOTE_ID_MAX_CHARS
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// 校验私钥路径语法（不访问磁盘）：
/// - 非空、字符数不超过上限、禁控制字符（含 `\0`/`\r`/`\n`）
/// - 必须为绝对路径或以 `~/` / `~\` 开头，且指向文件路径（拒绝目录尾斜杠、`.`/`..`、相对路径或孤立 UNC）
pub fn validate_private_key_path_syntax(raw: &str) -> Result<(), String> {
    if raw.chars().any(char::is_control) {
        return Err("private_key_path must not contain control characters".into());
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("private_key_path is required for publickey auth".into());
    }
    if trimmed.chars().count() > REMOTE_PRIVATE_KEY_PATH_MAX_CHARS {
        return Err(format!(
            "private_key_path exceeds {REMOTE_PRIVATE_KEY_PATH_MAX_CHARS} characters"
        ));
    }
    if trimmed.ends_with('/') || trimmed.ends_with('\\') {
        return Err("private_key_path must point to a key file, not a directory".into());
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return Err("private_key_path must point to a key file".into());
        }
        if has_dot_file_segment(rest) {
            return Err("private_key_path must point to a key file, not a directory".into());
        }
        return Ok(());
    }
    if is_valid_absolute_key_path(trimmed) && !has_dot_file_segment(trimmed) {
        return Ok(());
    }
    Err("private_key_path must be an absolute path or start with ~/".into())
}

fn has_dot_file_segment(path: &str) -> bool {
    matches!(path.rsplit(['/', '\\']).next(), Some("" | "." | ".."))
}

fn is_valid_absolute_key_path(path: &str) -> bool {
    if let Some(unc_rest) = path.strip_prefix("\\\\") {
        // UNC 路径至少包含 `\\server\share\file` 三段非空分量。
        let mut parts = unc_rest.split(['\\', '/']);
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        let leaf = parts.next().unwrap_or("");
        return !server.is_empty() && !share.is_empty() && !leaf.is_empty();
    }
    if Path::new(path).is_absolute() {
        return path.len() > 1;
    }
    let bytes = path.as_bytes();
    bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

/// 将配置中的 `private_key_path` 展开为实际文件系统路径（跨平台支持 `~/` 与 `~\`）。
pub fn expand_private_key_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if let Some(result) = crate::platform::expand_tilde_path(trimmed) {
        return result.map_err(|()| "cannot resolve home directory for private key path".into());
    }
    if let Some(rest) = trimmed.strip_prefix("~\\") {
        let home = crate::platform::home_dir()
            .ok_or_else(|| "cannot resolve home directory for private key path".to_string())?;
        return Ok(home.join(rest.replace('\\', "/")));
    }
    Ok(PathBuf::from(trimmed))
}

/// 校验整份远程主机配置；任何非法字段或重复项返回 `ConfigError::Invalid`。
pub fn validate_remote_settings(settings: &RemoteSettings) -> Result<(), ConfigError> {
    let mut seen_ids = HashSet::new();
    let mut seen_targets = HashSet::new();
    for (idx, host) in settings.hosts.iter().enumerate() {
        let label = format!("host #{}", idx + 1);
        if !is_valid_remote_id(&host.id) {
            return Err(ConfigError::Invalid(format!(
                "{label}: invalid id {:?} (lowercase letters, digits, '-' or '_' only)",
                host.id
            )));
        }
        if !seen_ids.insert(host.id.as_str()) {
            return Err(ConfigError::Invalid(format!(
                "duplicate remote host id: {}",
                host.id
            )));
        }
        let parsed = parse_remote_ip(&host.ip)
            .map_err(|reason| ConfigError::Invalid(format!("{label}: {reason}")))?;
        if host.name.chars().any(char::is_control) {
            return Err(ConfigError::Invalid(format!(
                "{label}: name must not contain control characters"
            )));
        }
        let name = host.name.trim();
        if name.chars().count() > REMOTE_NAME_MAX_CHARS {
            return Err(ConfigError::Invalid(format!(
                "{label}: name exceeds {REMOTE_NAME_MAX_CHARS} characters"
            )));
        }
        let username = host.username.trim();
        if username.is_empty() {
            return Err(ConfigError::Invalid(format!(
                "{label}: username is required"
            )));
        }
        if username.chars().count() > REMOTE_USERNAME_MAX_CHARS {
            return Err(ConfigError::Invalid(format!(
                "{label}: username exceeds {REMOTE_USERNAME_MAX_CHARS} characters"
            )));
        }
        if username
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace())
        {
            return Err(ConfigError::Invalid(format!(
                "{label}: username must not contain whitespace or control characters"
            )));
        }
        match host.auth_type {
            RemoteAuthType::Password => {
                if !host.private_key_path.is_empty() || !host.passphrase.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: private_key_path and passphrase must be empty for password auth"
                    )));
                }
                if host.password.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: password is required"
                    )));
                }
                if host.password.chars().count() > REMOTE_PASSWORD_MAX_CHARS {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: password exceeds {REMOTE_PASSWORD_MAX_CHARS} characters"
                    )));
                }
                if host
                    .password
                    .chars()
                    .any(|ch| matches!(ch, '\0' | '\r' | '\n'))
                {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: password must not contain null or newline characters"
                    )));
                }
            }
            RemoteAuthType::Publickey => {
                if !host.password.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: password must be empty for publickey auth"
                    )));
                }
                validate_private_key_path_syntax(&host.private_key_path)
                    .map_err(|reason| ConfigError::Invalid(format!("{label}: {reason}")))?;
                if host.passphrase.chars().count() > REMOTE_PASSWORD_MAX_CHARS {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: passphrase exceeds {REMOTE_PASSWORD_MAX_CHARS} characters"
                    )));
                }
                if host
                    .passphrase
                    .chars()
                    .any(|ch| matches!(ch, '\0' | '\r' | '\n'))
                {
                    return Err(ConfigError::Invalid(format!(
                        "{label}: passphrase must not contain null or newline characters"
                    )));
                }
            }
        }
        if !seen_targets.insert((parsed, username.to_string())) {
            return Err(ConfigError::Invalid(format!(
                "duplicate remote target: {}",
                parsed.display_target(username)
            )));
        }
        if let Some(fp) = host.host_key_fingerprint.as_deref()
            && (!fp.starts_with("SHA256:")
                || fp.len() <= "SHA256:".len()
                || fp.chars().any(|ch| ch.is_control() || ch.is_whitespace()))
        {
            return Err(ConfigError::Invalid(format!(
                "{label}: invalid host_key_fingerprint"
            )));
        }
    }
    Ok(())
}

/// 进程内 `config/remote.json` 读写锁（避免 Web PUT 与 TOFU 指纹回写并发覆写）。
pub fn remote_config_io_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// `config/remote.json` 默认路径（`~/.lx-t[-dev]/config/remote.json`）。
pub fn remote_config_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?.join("config").join("remote.json"))
}

/// 载入默认路径的 `config/remote.json`；缺失或 HOME 不可用返回默认空列表。
pub fn load_remote() -> Result<RemoteSettings, ConfigError> {
    let path = match remote_config_path() {
        Ok(path) => path,
        Err(ConfigError::HomeMissing) => return Ok(RemoteSettings::default()),
        Err(error) => return Err(error),
    };
    load_remote_or_default(&path)
}

/// 从指定路径载入远程配置；文件不存在返回 `Ok(None)`，损坏或非法返回 `Err`。
pub fn load_remote_from(path: &Path) -> Result<Option<RemoteSettings>, ConfigError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(ConfigError::Io(error)),
    };
    let mut settings: RemoteSettings = serde_json::from_str(&text)
        .map_err(|error| ConfigError::Invalid(format!("malformed json: {error}")))?;
    settings.normalize();
    validate_remote_settings(&settings)?;
    Ok(Some(settings))
}

/// 从指定路径载入远程配置；文件缺失返回空列表，损坏/非法返回 `Err`。
pub fn load_remote_or_default(path: &Path) -> Result<RemoteSettings, ConfigError> {
    Ok(load_remote_from(path)?.unwrap_or_default())
}

/// 校验并以 `0600` 原子保存到指定路径（调用方若需与 TOFU 串行请持有 `remote_config_io_lock()`）。
pub fn save_remote_to(path: &Path, settings: &RemoteSettings) -> Result<(), ConfigError> {
    let mut normalized = settings.clone();
    normalized.normalize();
    validate_remote_settings(&normalized)?;
    let body = serde_json::to_string_pretty(&normalized)
        .map_err(|error| ConfigError::Invalid(format!("serialize failed: {error}")))?;
    super::openclaw::write_private_file_atomic(path, &format!("{body}\n"))
}

/// TOFU 首次学习主机指纹回写结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveLearnedHostKeyOutcome {
    Saved(RemoteSettings),
    AlreadyMatched,
    Conflict { expected: String, observed: String },
    Ignored,
}

/// 在 IO 锁保护下原地回写首次连接学习的 TOFU 主机指纹。
///
/// - 主机已删除或 IP 已修改 -> `Ok(SaveLearnedHostKeyOutcome::Ignored)`
/// - 磁盘已存在相同指纹 -> `Ok(SaveLearnedHostKeyOutcome::AlreadyMatched)`
/// - 磁盘已存在不同指纹（并发 TOFU 冲突） -> `Ok(SaveLearnedHostKeyOutcome::Conflict { .. })`
/// - 磁盘无指纹 -> 落盘并返回 `Ok(SaveLearnedHostKeyOutcome::Saved(settings))`
pub fn save_learned_host_key_at(
    path: &Path,
    host_id: &str,
    expected_addr: ParsedRemoteAddr,
    fingerprint: &str,
) -> Result<SaveLearnedHostKeyOutcome, ConfigError> {
    let normalized_fp = fingerprint.trim();
    let _guard = remote_config_io_lock()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut settings = load_remote_or_default(path)?;
    let Some(host) = settings.hosts.iter_mut().find(|h| h.id == host_id) else {
        return Ok(SaveLearnedHostKeyOutcome::Ignored);
    };
    if host.parsed_addr() != Ok(expected_addr) {
        return Ok(SaveLearnedHostKeyOutcome::Ignored);
    }
    if let Some(existing) = host.host_key_fingerprint.as_deref() {
        if existing == normalized_fp {
            return Ok(SaveLearnedHostKeyOutcome::AlreadyMatched);
        }
        return Ok(SaveLearnedHostKeyOutcome::Conflict {
            expected: existing.to_string(),
            observed: normalized_fp.to_string(),
        });
    }
    host.host_key_fingerprint = Some(normalized_fp.to_string());
    save_remote_to(path, &settings)?;
    Ok(SaveLearnedHostKeyOutcome::Saved(settings))
}

/// 使用默认 `config/remote.json` 路径回写首次连接学习的 TOFU 主机指纹。
pub fn save_learned_host_key(
    host_id: &str,
    expected_addr: ParsedRemoteAddr,
    fingerprint: &str,
) -> Result<SaveLearnedHostKeyOutcome, ConfigError> {
    let path = remote_config_path()?;
    save_learned_host_key_at(&path, host_id, expected_addr, fingerprint)
}

#[cfg(test)]
mod tests;
