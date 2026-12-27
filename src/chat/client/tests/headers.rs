//! OpenCode 会话亲和头与客户端 User-Agent 测试。

use std::time::Duration;

use super::{no_cancel, request, spawn_mock};
use crate::chat::client::headers::{CLIENT_USER_AGENT, apply_provider_headers, is_opencode_target};
use crate::chat::client::{StreamLog, run_stream_with_log};
use crate::chat::events::StopReason;
use crate::chat::transport::TransportRequest;

fn dummy_transport_request() -> TransportRequest {
    TransportRequest {
        url: "https://opencode.ai/inference/go/openai/v1/chat/completions".into(),
        headers: vec![("Authorization".into(), "Bearer secret".into())],
        body: "{}".into(),
        tools_requested: false,
    }
}

fn find_header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

fn find_raw_header<'a>(headers: &'a [String], name: &str) -> Option<&'a str> {
    headers.iter().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

#[test]
fn opencode_target_matches_builtin_providers_and_opencode_hosts_only() {
    assert!(is_opencode_target(
        "opencode-go",
        "http://127.0.0.1:8080/v1"
    ));
    assert!(is_opencode_target("opencode", "http://127.0.0.1:8080/v1"));
    assert!(is_opencode_target("  OpenCode-Go ", "http://localhost/v1"));
    assert!(is_opencode_target(
        "custom",
        "https://opencode.ai/inference/go/openai/v1"
    ));
    assert!(is_opencode_target("custom", "https://api.opencode.ai/v1"));

    // 第三方与伪造域名必须拒绝。
    assert!(!is_opencode_target("openai", "https://api.openai.com/v1"));
    assert!(!is_opencode_target(
        "custom",
        "https://evilopencode.ai/inference/go/openai/v1"
    ));
    assert!(!is_opencode_target(
        "custom",
        "https://opencode.ai.evil.com/v1"
    ));
    assert!(!is_opencode_target("custom", "not-a-valid-url"));
}

#[test]
fn apply_provider_headers_sets_primary_session_affinity_and_client() {
    let mut built = dummy_transport_request();
    let log = StreamLog {
        session_id: Some("ses_main_123".into()),
        ..StreamLog::default()
    };

    apply_provider_headers(
        &mut built,
        "opencode-go",
        "https://opencode.ai/inference/go/openai/v1",
        &log,
        "req_fallback",
    );

    assert_eq!(
        find_header(&built.headers, "x-opencode-session"),
        Some("ses_main_123")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-session-id"),
        Some("ses_main_123")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-parent-session-id"),
        None
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[test]
fn apply_provider_headers_uses_parent_session_as_affinity_for_subagents() {
    let mut built = dummy_transport_request();
    let log = StreamLog {
        session_id: Some("ses_child_456".into()),
        parent_session: Some("ses_parent_123".into()),
        on_usage_committed: None,
        ..StreamLog::default()
    };

    apply_provider_headers(
        &mut built,
        "opencode-go",
        "https://opencode.ai/inference/go/openai/v1",
        &log,
        "req_fallback",
    );

    assert_eq!(
        find_header(&built.headers, "x-opencode-session"),
        Some("ses_parent_123")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-session-id"),
        Some("ses_child_456")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-parent-session-id"),
        Some("ses_parent_123")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[test]
fn apply_provider_headers_falls_back_to_request_id_for_stateless_calls() {
    let mut built = dummy_transport_request();
    let log = StreamLog {
        session_id: Some("   ".into()),
        parent_session: Some("".into()),
        on_usage_committed: None,
        ..StreamLog::default()
    };

    apply_provider_headers(
        &mut built,
        "opencode-go",
        "https://opencode.ai/inference/go/openai/v1",
        &log,
        "req_ephemeral_789",
    );

    assert_eq!(
        find_header(&built.headers, "x-opencode-session"),
        Some("req_ephemeral_789")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-session-id"),
        Some("req_ephemeral_789")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-parent-session-id"),
        None
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[test]
fn apply_provider_headers_is_noop_for_unrelated_providers() {
    let mut built = dummy_transport_request();
    let log = StreamLog {
        session_id: Some("ses_main_123".into()),
        ..StreamLog::default()
    };

    apply_provider_headers(
        &mut built,
        "openai",
        "https://api.openai.com/v1",
        &log,
        "req_fallback",
    );

    assert_eq!(built.headers.len(), 1);
    assert_eq!(find_header(&built.headers, "x-opencode-session"), None);
}

#[test]
fn apply_provider_headers_overwrites_existing_headers_case_insensitively() {
    let mut built = dummy_transport_request();
    built
        .headers
        .push(("X-OpenCode-Session".into(), "stale_session".into()));
    built
        .headers
        .push(("X-OpenCode-Client".into(), "old-client".into()));
    let log = StreamLog {
        session_id: Some("ses_fresh".into()),
        ..StreamLog::default()
    };

    apply_provider_headers(
        &mut built,
        "opencode-go",
        "https://opencode.ai/inference/go/openai/v1",
        &log,
        "req_fallback",
    );

    let session_count = built
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("x-opencode-session"))
        .count();
    let client_count = built
        .headers
        .iter()
        .filter(|(k, _)| k.eq_ignore_ascii_case("x-opencode-client"))
        .count();
    assert_eq!(session_count, 1);
    assert_eq!(client_count, 1);
    assert_eq!(
        find_header(&built.headers, "x-opencode-session"),
        Some("ses_fresh")
    );
    assert_eq!(
        find_header(&built.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[tokio::test]
async fn opencode_go_stateless_stream_sends_ephemeral_session_header() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (base, server) = spawn_mock("200 OK", body).await;
    let (_cancel_sender, cancel) = no_cancel();
    let mut req = request();
    req.model.provider = "opencode-go".into();
    req.model.model = "kimi-k3.1-pro".into();

    let outcome = run_stream_with_log(
        "openai-compatible",
        &format!("{base}/inference/go/openai/v1"),
        Some("test-key"),
        Duration::from_secs(5),
        req,
        &StreamLog::default(),
        cancel,
        |_| {},
    )
    .await;
    let recorded = server.await.expect("server");

    assert_eq!(outcome.stop, StopReason::Complete);
    let session = find_raw_header(&recorded.headers, "x-opencode-session")
        .expect("stateless opencode-go request must include x-opencode-session");
    assert!(!session.trim().is_empty());
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session-id"),
        Some(session)
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-parent-session-id"),
        None
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[tokio::test]
async fn opencode_go_openai_compatible_stream_sends_session_headers_and_user_agent() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (base, server) = spawn_mock("200 OK", body).await;
    let (_cancel_sender, cancel) = no_cancel();
    let mut req = request();
    req.model.provider = "opencode-go".into();
    req.model.model = "kimi-k3.1-pro".into();
    let log = StreamLog {
        kind: "chat",
        session_id: Some("ses_go_main".into()),
        ..StreamLog::default()
    };

    let outcome = run_stream_with_log(
        "openai-compatible",
        &format!("{base}/inference/go/openai/v1"),
        Some("test-key"),
        Duration::from_secs(5),
        req,
        &log,
        cancel,
        |_| {},
    )
    .await;
    let recorded = server.await.expect("server");

    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        find_raw_header(&recorded.headers, "user-agent"),
        Some(CLIENT_USER_AGENT)
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session"),
        Some("ses_go_main")
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session-id"),
        Some("ses_go_main")
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-parent-session-id"),
        None
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[tokio::test]
async fn opencode_go_responses_subagent_sends_parent_session_affinity() {
    let body = concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
    );
    let (base, server) = spawn_mock("200 OK", body).await;
    let (_cancel_sender, cancel) = no_cancel();
    let mut req = request();
    req.model.provider = "opencode-go".into();
    req.model.model = "gpt-6-luna".into();
    let log = StreamLog {
        kind: "subagent",
        session_id: Some("ses_go_child".into()),
        parent_session: Some("ses_go_parent".into()),
        on_usage_committed: None,
        ..StreamLog::default()
    };

    let outcome = run_stream_with_log(
        "openai-responses",
        &format!("{base}/inference/go/openai/v1"),
        Some("test-key"),
        Duration::from_secs(5),
        req,
        &log,
        cancel,
        |_| {},
    )
    .await;
    let recorded = server.await.expect("server");

    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        find_raw_header(&recorded.headers, "user-agent"),
        Some(CLIENT_USER_AGENT)
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session"),
        Some("ses_go_parent")
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session-id"),
        Some("ses_go_child")
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-parent-session-id"),
        Some("ses_go_parent")
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-client"),
        Some("lx-tui")
    );
}

#[tokio::test]
async fn non_opencode_provider_sends_user_agent_without_opencode_headers() {
    let body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (base, server) = spawn_mock("200 OK", body).await;
    let (_cancel_sender, cancel) = no_cancel();
    let mut req = request();
    req.model.provider = "openai".into();
    let log = StreamLog {
        kind: "chat",
        session_id: Some("ses_openai".into()),
        ..StreamLog::default()
    };

    let outcome = run_stream_with_log(
        "openai",
        &format!("{base}/v1"),
        Some("test-key"),
        Duration::from_secs(5),
        req,
        &log,
        cancel,
        |_| {},
    )
    .await;
    let recorded = server.await.expect("server");

    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        find_raw_header(&recorded.headers, "user-agent"),
        Some(CLIENT_USER_AGENT)
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session"),
        None
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-session-id"),
        None
    );
    assert_eq!(
        find_raw_header(&recorded.headers, "x-opencode-client"),
        None
    );
}
