//! OAuth 纯逻辑测试（不发起网络请求）。

use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;

use super::browser::{browser_authorize_url, parse_query, percent_decode, percent_encode};
use super::{credential_from_token_for, credential_needs_refresh, now_ms, pkce_challenge};

fn callback_params(url: &str) -> BTreeMap<String, String> {
    url.split_once('?')
        .map(|(_, query)| parse_query(query.split('#').next().unwrap_or(query)))
        .unwrap_or_default()
}

#[test]
fn pkce_challenge_matches_rfc_vector() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    assert_eq!(
        pkce_challenge(verifier),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn authorize_url_contains_pkce_and_state() {
    let url = browser_authorize_url(
        "openai",
        "https://auth.openai.com/oauth/authorize",
        "client",
        "openid profile",
        "http://127.0.0.1:1455/auth/callback",
        "state-value",
        "challenge-value",
    );
    let params = callback_params(&url);
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(params.get("state").map(String::as_str), Some("state-value"));
    assert_eq!(
        params.get("redirect_uri").map(String::as_str),
        Some("http://127.0.0.1:1455/auth/callback")
    );
}

#[test]
fn percent_codec_round_trips() {
    let encoded = percent_encode("a b+c/d?e");
    assert_eq!(percent_decode(&encoded), "a b+c/d?e");
}

#[test]
fn credential_from_token_reads_api_key_and_expiry() {
    let value = json!({ "api_key": "sk-test", "api_key_expires_in": 3600 });
    let mut credential =
        credential_from_token_for("opencode", "device", &value).expect("credential");
    assert_eq!(credential.access_token, "sk-test");
    assert!(credential.expires_at_ms.is_some());
    assert!(
        !credential_needs_refresh(&credential, now_ms()),
        "no refresh token"
    );
    credential.refresh_token = Some("refresh".to_string());
    assert!(credential_needs_refresh(&credential, now_ms() + 3_600_000));
}

fn unsigned_jwt(claims: serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
    let payload =
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).expect("serialize JWT claims"));
    format!("{header}.{payload}.signature")
}

#[test]
fn openai_credential_adds_backend_endpoint_and_chatgpt_account() {
    let id_token = unsigned_jwt(json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct_nested"}
    }));
    let value = json!({"access_token": "access", "id_token": id_token});
    let credential =
        credential_from_token_for("openai", "chatgpt-browser", &value).expect("credential");
    assert_eq!(
        credential.metadata.get("apiEndpoint").map(String::as_str),
        Some("https://chatgpt.com/backend-api/codex")
    );
    assert_eq!(
        credential
            .metadata
            .get("chatgptAccountId")
            .map(String::as_str),
        Some("acct_nested")
    );
}

#[test]
fn openai_credential_falls_back_to_organization_id() {
    let access_token = unsigned_jwt(json!({
        "organizations": [{"id": "org_first"}]
    }));
    let value = json!({"access_token": access_token});
    let credential =
        credential_from_token_for("openai", "chatgpt-headless", &value).expect("credential");
    assert_eq!(
        credential
            .metadata
            .get("chatgptAccountId")
            .map(String::as_str),
        Some("org_first")
    );
}

/// Device 流程显式传入 provider_id：OpenAI 专属 claim 触发同样的 metadata。
#[test]
fn credential_from_token_for_extracts_openai_provider_from_jwt_claims() {
    let access_token = unsigned_jwt(json!({
        "https://api.openai.com/auth": {"chatgpt_account_id": "acct_inferred"}
    }));
    let value = json!({"access_token": access_token});
    let credential =
        credential_from_token_for("openai", "chatgpt-headless", &value).expect("credential");
    assert_eq!(
        credential.metadata.get("apiEndpoint").map(String::as_str),
        Some("https://chatgpt.com/backend-api/codex")
    );
    assert_eq!(
        credential
            .metadata
            .get("chatgptAccountId")
            .map(String::as_str),
        Some("acct_inferred")
    );
}

#[test]
fn non_openai_credential_has_no_openai_metadata() {
    let value = json!({"access_token": "access"});
    let credential =
        credential_from_token_for("github-copilot", "device", &value).expect("credential");
    assert!(credential.metadata.is_empty());
}

#[tokio::test]
async fn start_oauth_flow_rejects_unknown_provider_and_method() {
    let answers = BTreeMap::new();
    assert!(
        super::start_oauth_flow("not-a-provider", "device", &answers)
            .await
            .is_err()
    );
    assert!(
        super::start_oauth_flow("opencode", "api-key", &answers)
            .await
            .is_err()
    );
}

#[test]
fn resolve_verification_url_expands_relative_console_paths() {
    let url = super::device::resolve_verification_url(
        "https://opencode.ai/console/auth/device/code",
        "/console/device?user_code=LCBQ-NTRM&client_id=opencode-cli",
    );
    assert_eq!(
        url,
        "https://opencode.ai/console/device?user_code=LCBQ-NTRM&client_id=opencode-cli"
    );

    let full = super::device::resolve_verification_url(
        "https://github.com/login/device/code",
        "https://github.com/login/device",
    );
    assert_eq!(full, "https://github.com/login/device");
}
