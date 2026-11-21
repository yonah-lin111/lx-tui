//! OpenClaw 本机 Ed25519 设备身份持久化（`config/openclaw_device.json`）。
//!
//! 首次连接时自动生成 PKCS#8 Ed25519 密钥对并以 `0600` 原子写入磁盘；
//! 后续复用同一 `device_id` 与私钥进行 OpenClaw `v3` 挑战签名，避免重复配对审批。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{ConfigError, user_data_root, write_private_file_atomic};

const DEVICE_IDENTITY_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredDeviceIdentity {
    version: u32,
    device_id: String,
    public_key: String,
    pkcs8_base64: String,
}

/// 持久化的本机 OpenClaw Ed25519 设备身份。
#[derive(Debug, Clone)]
pub struct OpenClawDeviceIdentity {
    pub device_id: String,
    pub public_key: String,
    keypair: Arc<Ed25519KeyPair>,
}

impl OpenClawDeviceIdentity {
    /// 在内存中生成一组新的 Ed25519 设备身份（不落盘）。
    pub fn generate() -> Result<Self, ConfigError> {
        let rng = SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| {
            ConfigError::Invalid("failed to generate Ed25519 device keypair".into())
        })?;
        Self::from_pkcs8_bytes(pkcs8.as_ref())
    }

    /// 返回底层 Ed25519 密钥对引用，用于签发挑战载荷。
    pub fn keypair(&self) -> &Ed25519KeyPair {
        &self.keypair
    }

    fn from_pkcs8_bytes(pkcs8_bytes: &[u8]) -> Result<Self, ConfigError> {
        let keypair = Ed25519KeyPair::from_pkcs8(pkcs8_bytes).map_err(|_| {
            ConfigError::Invalid("invalid Ed25519 PKCS#8 device private key".into())
        })?;
        let raw_pub = keypair.public_key().as_ref();
        let digest = Sha256::digest(raw_pub);
        let device_id: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        let public_key = URL_SAFE_NO_PAD.encode(raw_pub);
        Ok(Self {
            device_id,
            public_key,
            keypair: Arc::new(keypair),
        })
    }
}

/// 返回用户级 `config/openclaw_device.json` 路径（`~/.lx-t[-dev]/config/openclaw_device.json`）。
pub fn openclaw_device_identity_path() -> Result<PathBuf, ConfigError> {
    Ok(user_data_root()?
        .join("config")
        .join("openclaw_device.json"))
}

/// 加载或创建用户级 OpenClaw 设备身份；HOME 不可用时返回 `Err(ConfigError::HomeMissing)`。
pub fn load_or_create_device_identity() -> Result<OpenClawDeviceIdentity, ConfigError> {
    let path = openclaw_device_identity_path()?;
    load_or_create_device_identity_in(&path)
}

/// 从指定路径加载 OpenClaw 设备身份；文件缺失时生成新密钥对并以 `0600` 原子落盘。
///
/// 文件存在但损坏或私钥格式非法时返回 `Err(ConfigError)`，绝不静默覆盖既有设备身份。
pub fn load_or_create_device_identity_in(
    path: &Path,
) -> Result<OpenClawDeviceIdentity, ConfigError> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let stored: StoredDeviceIdentity = serde_json::from_str(&text)
                .map_err(|error| ConfigError::Invalid(format!("malformed device json: {error}")))?;
            if stored.version != DEVICE_IDENTITY_VERSION {
                return Err(ConfigError::Invalid(format!(
                    "unsupported device identity version: {}",
                    stored.version
                )));
            }
            let pkcs8_bytes = STANDARD
                .decode(stored.pkcs8_base64.trim())
                .map_err(|error| {
                    ConfigError::Invalid(format!("malformed device pkcs8 base64: {error}"))
                })?;
            OpenClawDeviceIdentity::from_pkcs8_bytes(&pkcs8_bytes)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let rng = SystemRandom::new();
            let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| {
                ConfigError::Invalid("failed to generate Ed25519 device keypair".into())
            })?;
            let identity = OpenClawDeviceIdentity::from_pkcs8_bytes(pkcs8.as_ref())?;
            let stored = StoredDeviceIdentity {
                version: DEVICE_IDENTITY_VERSION,
                device_id: identity.device_id.clone(),
                public_key: identity.public_key.clone(),
                pkcs8_base64: STANDARD.encode(pkcs8.as_ref()),
            };
            let body = serde_json::to_string_pretty(&stored)
                .map_err(|err| ConfigError::Invalid(format!("serialize device failed: {err}")))?;
            write_private_file_atomic(path, &format!("{body}\n"))?;
            Ok(identity)
        }
        Err(error) => Err(ConfigError::Io(error)),
    }
}
