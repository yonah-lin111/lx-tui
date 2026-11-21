//! OpenClaw 远程设备 Ed25519 挑战签名（严格对齐 OpenClaw 2026.9.3 `v3` 设备鉴权协议）。

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::openclaw::OpenClawDeviceIdentity;

/// `connect` 握手请求参数中的 `device` 签名证明块。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectDeviceProof {
    pub id: String,
    pub public_key: String,
    pub signature: String,
    pub signed_at: i64,
    pub nonce: String,
}

/// 计算 32 字节 Ed25519 公钥的小写十六进制 SHA-256 指纹（OpenClaw `deviceId`）。
pub fn fingerprint_public_key(raw_pub: &[u8]) -> String {
    let digest = Sha256::digest(raw_pub);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 构造严格匹配 OpenClaw `buildDeviceAuthPayloadV3` 的竖线分隔签名明文。
#[allow(clippy::too_many_arguments)] // 严格对应 OpenClaw v3 协议 10 个位置参数，拆结构体反而遮蔽字段顺序
pub fn build_device_auth_payload_v3(
    device_id: &str,
    client_id: &str,
    client_mode: &str,
    role: &str,
    scopes: &[&str],
    signed_at_ms: i64,
    signature_token: &str,
    nonce: &str,
    platform: &str,
    device_family: &str,
) -> String {
    [
        "v3",
        device_id,
        client_id,
        client_mode,
        role,
        &scopes.join(","),
        &signed_at_ms.to_string(),
        signature_token,
        nonce,
        &platform.trim().to_ascii_lowercase(),
        &device_family.trim().to_ascii_lowercase(),
    ]
    .join("|")
}

/// 使用底层 Ed25519 密钥对回签 `connect.challenge` 的 `nonce`。
pub fn sign_connect_challenge(
    keypair: &Ed25519KeyPair,
    nonce: &str,
    signed_at_ms: i64,
    signature_token: &str,
    scopes: &[&str],
) -> ConnectDeviceProof {
    let raw_pub = keypair.public_key().as_ref();
    let device_id = fingerprint_public_key(raw_pub);
    let payload = build_device_auth_payload_v3(
        &device_id,
        "gateway-client",
        "backend",
        "operator",
        scopes,
        signed_at_ms,
        signature_token,
        nonce,
        std::env::consts::OS,
        "desktop",
    );
    let sig = keypair.sign(payload.as_bytes());
    ConnectDeviceProof {
        id: device_id,
        public_key: URL_SAFE_NO_PAD.encode(raw_pub),
        signature: URL_SAFE_NO_PAD.encode(sig.as_ref()),
        signed_at: signed_at_ms,
        nonce: nonce.to_string(),
    }
}

/// 使用持久化设备身份签发 `connect` 设备证明。
pub fn sign_connect_challenge_for_identity(
    identity: &OpenClawDeviceIdentity,
    nonce: &str,
    signed_at_ms: i64,
    signature_token: &str,
    scopes: &[&str],
) -> ConnectDeviceProof {
    sign_connect_challenge(
        identity.keypair(),
        nonce,
        signed_at_ms,
        signature_token,
        scopes,
    )
}

#[cfg(test)]
mod tests;
