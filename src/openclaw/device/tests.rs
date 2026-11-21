//! OpenClaw Ed25519 v3 设备签名、握手载荷与配对错误解析单元测试。

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde_json::json;

use super::{
    build_device_auth_payload_v3, fingerprint_public_key, sign_connect_challenge,
    sign_connect_challenge_for_identity,
};
use crate::config::openclaw::OpenClawDeviceIdentity;
use crate::openclaw::protocol::{
    CONNECT_SCOPES, WireFrame, build_connect_request_with_device, extract_pairing_error_details,
    parse_hello_ok,
};

#[test]
fn fingerprint_and_v3_payload_match_openclaw_format() {
    let raw_pub = [0xABu8; 32];
    let fp = fingerprint_public_key(&raw_pub);
    assert_eq!(fp.len(), 64);
    assert!(
        fp.chars()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    );

    let payload = build_device_auth_payload_v3(
        &fp,
        "gateway-client",
        "backend",
        "operator",
        &CONNECT_SCOPES,
        1_700_000_000_123,
        "tok-secret",
        "nonce-xyz",
        "  Darwin ",
        " Desktop ",
    );
    let expected = format!(
        "v3|{fp}|gateway-client|backend|operator|operator.admin,operator.read,operator.write,operator.approvals,operator.questions|1700000000123|tok-secret|nonce-xyz|darwin|desktop"
    );
    assert_eq!(payload, expected);
}

#[test]
fn sign_connect_challenge_produces_verifiable_ed25519_signature() {
    let identity = OpenClawDeviceIdentity::generate().expect("generate identity");
    let proof = sign_connect_challenge_for_identity(
        &identity,
        "nonce-42",
        1_700_000_111_222,
        "dev-token-abc",
        &CONNECT_SCOPES,
    );
    assert_eq!(proof.id, identity.device_id);
    assert_eq!(proof.public_key, identity.public_key);
    assert_eq!(proof.nonce, "nonce-42");
    assert_eq!(proof.signed_at, 1_700_000_111_222);

    let decoded_pub = URL_SAFE_NO_PAD
        .decode(&proof.public_key)
        .expect("decode pubkey");
    assert_eq!(decoded_pub.len(), 32);
    assert_eq!(fingerprint_public_key(&decoded_pub), proof.id);

    let decoded_sig = URL_SAFE_NO_PAD
        .decode(&proof.signature)
        .expect("decode signature");
    assert_eq!(decoded_sig.len(), 64);

    let expected_payload = build_device_auth_payload_v3(
        &proof.id,
        "gateway-client",
        "backend",
        "operator",
        &CONNECT_SCOPES,
        1_700_000_111_222,
        "dev-token-abc",
        "nonce-42",
        std::env::consts::OS,
        "desktop",
    );
    let verifier = UnparsedPublicKey::new(&ED25519, &decoded_pub);
    assert!(
        verifier
            .verify(expected_payload.as_bytes(), &decoded_sig)
            .is_ok()
    );

    // 直接使用 keypair 调用 sign_connect_challenge 也应产出一致签名
    let direct = sign_connect_challenge(
        identity.keypair(),
        "nonce-42",
        1_700_000_111_222,
        "dev-token-abc",
        &CONNECT_SCOPES,
    );
    assert_eq!(direct, proof);
}

#[test]
fn connect_request_and_hello_ok_and_pairing_details_encode_and_parse_correctly() {
    let identity = OpenClawDeviceIdentity::generate().expect("generate identity");
    let proof = sign_connect_challenge_for_identity(
        &identity,
        "nonce-1",
        1_700_000_000_000,
        "device-tok-1",
        &CONNECT_SCOPES,
    );

    let frame_with_dev = build_connect_request_with_device(
        "c-1".to_string(),
        Some("shared-tok"),
        Some("device-tok-1"),
        Some(&proof),
    );
    let WireFrame::Request { params, .. } = frame_with_dev else {
        panic!("expected Request");
    };
    let params = params.expect("connect params");
    assert_eq!(params["client"]["deviceFamily"], "desktop");
    assert_eq!(params["client"]["platform"], std::env::consts::OS);
    assert_eq!(params["auth"], json!({ "deviceToken": "device-tok-1" }));
    assert_eq!(params["device"]["id"], identity.device_id);
    assert_eq!(params["device"]["nonce"], "nonce-1");

    let frame_with_shared =
        build_connect_request_with_device("c-2".to_string(), Some("shared-tok"), None, None);
    let WireFrame::Request {
        params: params2, ..
    } = frame_with_shared
    else {
        panic!("expected Request");
    };
    let params2 = params2.expect("connect params");
    assert_eq!(params2["auth"], json!({ "token": "shared-tok" }));
    assert!(params2.get("device").is_none());

    let hello = parse_hello_ok(Some(&json!({
        "server": { "version": "2026.9.3" },
        "auth": {
            "scopes": ["operator.read", "operator.write"],
            "deviceToken": "issued-dev-tok-777"
        }
    })));
    assert_eq!(hello.device_token.as_deref(), Some("issued-dev-tok-777"));

    let (detail_code, request_id) = extract_pairing_error_details(Some(&json!({
        "code": "PAIRING_REQUIRED",
        "requestId": "req-abc-123"
    })));
    assert_eq!(detail_code.as_deref(), Some("PAIRING_REQUIRED"));
    assert_eq!(request_id.as_deref(), Some("req-abc-123"));
}
