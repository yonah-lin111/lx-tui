//! 重试闸门、响应头解析与退避抖动测试。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue};

use super::*;
use crate::chat::client::retry::{
    AttemptMeta, CONNECTION_RETRY_BASE_DELAY, CONNECTION_RETRY_MAX_DELAY, MAX_RETRIES,
    MAX_TIMEOUT_RETRIES, RETRY_AFTER_MAX, RETRY_BASE_DELAY, RETRY_MAX_DELAY, compute_retry_delay,
    effective_max_attempts, has_produced_output, is_terminal_error, is_terminal_http_error,
    is_transient_code, needs_fresh_client, parse_retry_after, parse_retry_after_from_body,
    parse_should_retry, should_retry_attempt,
};

fn headers_with(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        let name = reqwest::header::HeaderName::from_bytes(name.as_bytes()).expect("header name");
        let val = HeaderValue::from_str(value).expect("header value");
        map.insert(name, val);
    }
    map
}

// ------------------------------------------------------------------ 重试规则单测

/// 首字节超时默认封顶 300s；用户调小 `idle_timeout` 时同步缩小。
#[test]
fn first_byte_timeout_caps_at_300s_and_honors_smaller_idle_timeout() {
    assert_eq!(
        effective_first_byte_timeout(Duration::from_secs(900)),
        Duration::from_secs(300)
    );
    assert_eq!(
        effective_first_byte_timeout(Duration::from_secs(1200)),
        Duration::from_secs(300)
    );
    assert_eq!(
        effective_first_byte_timeout(Duration::from_secs(5)),
        Duration::from_secs(5)
    );
}

/// 零增量 + 临时故障：可重试。
#[test]
fn can_retry_requires_no_delta_and_transient_error() {
    let reason = StopReason::Failed {
        code: "http 503".into(),
    };
    assert!(should_retry_attempt(
        &[],
        &reason,
        &AttemptMeta::default(),
        0,
        0
    ));
}

/// 任何工具输入事件（Started/Delta/Ended）都会永久关闭重试。
#[test]
fn can_retry_is_closed_by_any_tool_input_event() {
    let reason = StopReason::Failed {
        code: "http 503".into(),
    };
    for delta in [
        ChatDelta::ToolInputStarted {
            call_id: "c".into(),
            name: "read".into(),
            ordinal: 0,
        },
        ChatDelta::ToolInputDelta {
            call_id: "c".into(),
            chunk: "{".into(),
        },
        ChatDelta::ToolInputEnded {
            call_id: "c".into(),
            arguments_json: "{}".into(),
            provider_metadata_json: None,
        },
    ] {
        assert!(
            !should_retry_attempt(
                std::slice::from_ref(&delta),
                &reason,
                &AttemptMeta::default(),
                0,
                0
            ),
            "工具输入后不得重试：{delta:?}"
        );
    }
}

/// 已产出正文、思考内容或响应终态同样不重试（避免重复内容）。
#[test]
fn can_retry_is_closed_by_content_or_response_finished() {
    let reason = StopReason::Failed {
        code: "timeout".into(),
    };
    assert!(!should_retry_attempt(
        &[ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Text,
            text: "x".into(),
            metadata: None,
        })],
        &reason,
        &AttemptMeta::default(),
        0,
        0
    ));
    assert!(!should_retry_attempt(
        &[ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Reasoning,
            text: "think".into(),
            metadata: None,
        })],
        &reason,
        &AttemptMeta::default(),
        0,
        0
    ));
    assert!(!should_retry_attempt(
        &[ChatDelta::ResponseFinished {
            stop: crate::chat::events::ModelStepStop::Final
        }],
        &reason,
        &AttemptMeta::default(),
        0,
        0
    ));
    // 零输出断流可重试；一旦已有正文/思考/工具输入则不可重试。
    let eof_reason = StopReason::Failed {
        code: "stream ended without completion".into(),
    };
    assert!(should_retry_attempt(
        &[],
        &eof_reason,
        &AttemptMeta::default(),
        0,
        0
    ));
    assert!(!should_retry_attempt(
        &[ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Text,
            text: "partial".into(),
            metadata: None,
        })],
        &eof_reason,
        &AttemptMeta::default(),
        0,
        0
    ));
}

/// 非临时故障（4xx 能力错误）不重试。
#[test]
fn non_transient_error_is_not_retried() {
    assert!(!should_retry_attempt(
        &[],
        &StopReason::Failed {
            code: format!(
                "{} · http 400",
                crate::chat::transport::tools::TOOLS_UNSUPPORTED_CODE
            ),
        },
        &AttemptMeta::default(),
        0,
        0
    ));
    assert!(!should_retry_attempt(
        &[],
        &StopReason::Cancelled,
        &AttemptMeta::default(),
        0,
        0
    ));
}

/// `is_transient_code` 覆盖 408/409/429/5xx、断流与底层读取中断。
#[test]
fn is_transient_code_covers_extended_transient_failures() {
    for code in [
        "timeout",
        "connection failed",
        "stream ended without completion",
        "request failed: error reading a body from connection",
        "http 408",
        "http 409 · lock contention",
        "http 429 · rate limit exceeded",
        "http 500",
        "http 503 · unavailable",
        "http 529 · overloaded",
    ] {
        assert!(is_transient_code(code), "应判定为临时故障：{code}");
    }
    for code in [
        "http 400 · bad request",
        "http 401 · unauthorized",
        "http 403 · forbidden",
        "http 404 · not found",
        "http 501",
        "http 501 · not implemented",
        "frame exceeds size limit",
    ] {
        assert!(!is_transient_code(code), "不应判定为临时故障：{code}");
    }
}

/// `x-should-retry` 与终结错误判定优先级正确。
#[test]
fn should_retry_respects_header_override_and_terminal_error() {
    let s503 = StopReason::Failed {
        code: "http 503".into(),
    };
    let s400 = StopReason::Failed {
        code: "http 400".into(),
    };
    let s429 = StopReason::Failed {
        code: "http 429".into(),
    };

    // `x-should-retry: false` 阻止 503 重试。
    assert!(!should_retry_attempt(
        &[],
        &s503,
        &AttemptMeta {
            should_retry_header: Some(false),
            ..AttemptMeta::default()
        },
        0,
        0
    ));
    // `x-should-retry: true` 覆盖非临时错误。
    assert!(should_retry_attempt(
        &[],
        &s400,
        &AttemptMeta {
            should_retry_header: Some(true),
            ..AttemptMeta::default()
        },
        0,
        0
    ));
    // 429 终结错误不重试；普通限流可重试。
    assert!(!should_retry_attempt(
        &[],
        &s429,
        &AttemptMeta {
            terminal_error: true,
            ..AttemptMeta::default()
        },
        0,
        0
    ));
    // 带细分传输原因后缀的超时码同样受 MAX_TIMEOUT_RETRIES（3 次）约束。
    let classified_timeout = StopReason::Failed {
        code: "timeout · tls handshake failed".into(),
    };
    assert!(should_retry_attempt(
        &[],
        &classified_timeout,
        &AttemptMeta::default(),
        1,
        2
    ));
    assert!(!should_retry_attempt(
        &[],
        &classified_timeout,
        &AttemptMeta::default(),
        3,
        3
    ));
    assert_eq!(
        effective_max_attempts("timeout · tls handshake failed", 1, 1),
        MAX_TIMEOUT_RETRIES
    );
    assert!(should_retry_attempt(
        &[],
        &s429,
        &AttemptMeta {
            terminal_error: false,
            ..AttemptMeta::default()
        },
        0,
        0
    ));
    // `Retrying` 纯状态通知不关闭重试闸门。
    assert!(!has_produced_output(&[ChatDelta::Retrying {
        attempt: 1,
        max_attempts: 5,
        code: "http 503".into(),
        delay_ms: 200,
    }]));
    assert!(should_retry_attempt(
        &[ChatDelta::Retrying {
            attempt: 1,
            max_attempts: 5,
            code: "http 503".into(),
            delay_ms: 200,
        }],
        &s503,
        &AttemptMeta::default(),
        1,
        0
    ));
    // 一旦已发出协议确认的工具调用，即使显式 `x-should-retry: true` 或瞬时超时也不得透明重试。
    assert!(!should_retry_attempt(
        &[],
        &classified_timeout,
        &AttemptMeta {
            should_retry_header: Some(true),
            confirmed_tool_call: true,
            ..AttemptMeta::default()
        },
        0,
        0
    ));
}

/// `MAX_TIMEOUT_RETRIES = 3` 把连续超时限制为最多 3 次重试，常规临时错误上限对齐 Codex 为 5 次。
#[test]
fn timeout_retries_cap_at_three_while_other_transient_errors_allow_five() {
    assert_eq!(MAX_RETRIES, 5);
    assert_eq!(effective_max_attempts("timeout", 1, 1), MAX_TIMEOUT_RETRIES);
    assert_eq!(effective_max_attempts("http 503", 1, 0), MAX_RETRIES);
    assert!(needs_fresh_client("connection failed"));
    assert!(needs_fresh_client("request failed: broken pipe"));
    assert!(!needs_fresh_client("http 503"));

    let timeout = StopReason::Failed {
        code: "timeout".into(),
    };
    let s503 = StopReason::Failed {
        code: "http 503".into(),
    };
    let force_retry = AttemptMeta {
        should_retry_header: Some(true),
        ..AttemptMeta::default()
    };

    assert!(should_retry_attempt(
        &[],
        &timeout,
        &AttemptMeta::default(),
        0,
        0
    ));
    assert!(should_retry_attempt(
        &[],
        &timeout,
        &AttemptMeta::default(),
        2,
        2
    ));
    assert!(!should_retry_attempt(&[], &timeout, &force_retry, 3, 3));
    assert!(!should_retry_attempt(
        &[],
        &timeout,
        &AttemptMeta::default(),
        3,
        MAX_TIMEOUT_RETRIES
    ));

    assert!(should_retry_attempt(
        &[],
        &s503,
        &AttemptMeta::default(),
        MAX_RETRIES - 1,
        0
    ));
    assert!(!should_retry_attempt(
        &[],
        &s503,
        &AttemptMeta::default(),
        MAX_RETRIES,
        0
    ));
}

#[test]
fn terminal_error_detects_billing_and_codex_semantic_keywords() {
    assert!(is_terminal_error(
        429,
        r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#
    ));
    assert!(is_terminal_error(
        402,
        "Your credit balance is too low to access this API."
    ));
    assert!(is_terminal_error(403, "billing_hard_limit reached"));
    assert!(is_terminal_error(429, "out of credits"));
    assert!(is_terminal_error(503, "insufficient_quota"));
    assert!(!is_terminal_error(429, "rate limit exceeded, slow down"));
    assert!(!is_terminal_error(400, "insufficient_quota"));

    // Codex non-retryable semantic errors even if wrapped in 429/5xx.
    for detail in [
        "context_length_exceeded",
        "This model's maximum context length is 128000 tokens",
        "context window exceeded",
        "prompt is too long",
        "exceeds the maximum number of tokens",
        "content_policy_violation",
        "violates our content policy",
        "Rejected by content policy",
        "blocked by content policy",
        "invalid_api_key",
        "authentication_error",
        "model_not_found",
        "model does not exist",
        "The model `gpt-99` does not exist",
        "the model foo does not exist",
    ] {
        assert!(is_terminal_error(429, detail), "429 detail={detail}");
        assert!(is_terminal_error(500, detail), "500 detail={detail}");
    }
    assert!(!is_terminal_error(500, "Resource does not exist"));
    assert!(!is_terminal_error(
        503,
        "503 worker pod does not exist for model gpt-5"
    ));
    assert!(!is_terminal_error(
        503,
        "503 content policy check service temporarily unavailable"
    ));
}

#[test]
fn parse_should_retry_handles_whitespace_and_case() {
    assert_eq!(
        parse_should_retry(&headers_with(&[("x-should-retry", " TRUE ")])),
        Some(true)
    );
    assert_eq!(
        parse_should_retry(&headers_with(&[("x-should-retry", "False")])),
        Some(false)
    );
    assert_eq!(
        parse_should_retry(&headers_with(&[("x-should-retry", "maybe")])),
        None
    );
    assert_eq!(parse_should_retry(&HeaderMap::new()), None);
}

#[test]
fn parse_retry_after_prefers_ms_and_handles_seconds() {
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let headers = headers_with(&[("retry-after-ms", "1200.2"), ("retry-after", "30")]);
    assert_eq!(
        parse_retry_after(&headers, now),
        Some(Duration::from_millis(1201))
    );

    // `retry-after-ms` 非法时回退到 `retry-after`。
    let fallback = headers_with(&[("retry-after-ms", "-5"), ("retry-after", "2.5")]);
    assert_eq!(
        parse_retry_after(&fallback, now),
        Some(Duration::from_secs_f64(2.5))
    );

    let int_secs = headers_with(&[("retry-after", "7")]);
    assert_eq!(
        parse_retry_after(&int_secs, now),
        Some(Duration::from_secs(7))
    );
}

#[test]
fn parse_retry_after_handles_imf_fixdate_leap_years_past_and_invalid() {
    // 2024-02-28 23:59:50 GMT -> 2024-02-29 00:00:10 GMT 相差 20s（闰年 2 月 29 日）。
    // 1970..2024: 54 years, leap years 1972..=2020 = 13 leap days -> 54*365+13 = 19723 days to 2024-01-01.
    // Jan has 31 days; Feb 28 is day index 27 -> 19723 + 31 + 27 = 19781 days.
    let feb28_end = UNIX_EPOCH + Duration::from_secs(19_781 * 86_400 + 23 * 3_600 + 59 * 60 + 50);
    let leap = headers_with(&[("retry-after", "Thu, 29 Feb 2024 00:00:10 GMT")]);
    assert_eq!(
        parse_retry_after(&leap, feb28_end),
        Some(Duration::from_secs(20))
    );

    // 过去日期饱和为 0s。
    let past = headers_with(&[("retry-after", "Sun, 06 Nov 1994 08:49:37 GMT")]);
    assert_eq!(parse_retry_after(&past, feb28_end), Some(Duration::ZERO));

    // 平年 2 月 29 日、越界时间、非 GMT 或乱码返回 None。
    for bad in [
        "Wed, 29 Feb 2023 00:00:00 GMT",
        "Sun, 06 Nov 1994 25:00:00 GMT",
        "Sun, 06 Nov 1994 08:49:37 UTC",
        "not-a-date",
        "-1",
        "NaN",
    ] {
        let headers = headers_with(&[("retry-after", bad)]);
        assert_eq!(parse_retry_after(&headers, feb28_end), None, "bad={bad}");
    }
}

#[test]
fn parse_retry_after_caps_values_at_fifteen_minutes() {
    let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let ms_huge = headers_with(&[("retry-after-ms", "999999999")]);
    assert_eq!(parse_retry_after(&ms_huge, now), Some(RETRY_AFTER_MAX));

    let secs_huge = headers_with(&[("retry-after", "999999")]);
    assert_eq!(parse_retry_after(&secs_huge, now), Some(RETRY_AFTER_MAX));

    let far_future = headers_with(&[("retry-after", "Wed, 01 Jan 2098 00:00:00 GMT")]);
    assert_eq!(parse_retry_after(&far_future, now), Some(RETRY_AFTER_MAX));
}

#[test]
fn parse_retry_after_from_body_extracts_gemini_delay_and_caps() {
    let gemini_json = r#"{"error":{"code":429,"details":[{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"38s"}]}}"#;
    assert_eq!(
        parse_retry_after_from_body(gemini_json),
        Some(Duration::from_secs(38))
    );

    let prose = r#"{"error":{"message":"Quota exceeded. Please retry in 12.5s."}}"#;
    assert_eq!(
        parse_retry_after_from_body(prose),
        Some(Duration::from_secs_f64(12.5))
    );

    let ms_body = r#"{"retryDelay":"750ms"}"#;
    assert_eq!(
        parse_retry_after_from_body(ms_body),
        Some(Duration::from_millis(750))
    );

    let huge = r#"{"retryDelay":"999999s"}"#;
    assert_eq!(parse_retry_after_from_body(huge), Some(RETRY_AFTER_MAX));
    assert_eq!(parse_retry_after_from_body("no hint here"), None);
}

#[test]
fn compute_retry_delay_stays_within_jitter_bounds_and_respects_server_advice() {
    assert_eq!(RETRY_BASE_DELAY, Duration::from_millis(200));
    assert_eq!(CONNECTION_RETRY_BASE_DELAY, Duration::from_secs(2));
    assert_eq!(CONNECTION_RETRY_MAX_DELAY, Duration::from_secs(30));

    // 常规错误：200ms -> 400ms -> 800ms -> 1.6s -> 3.2s，±10% 抖动 [0.9, 1.1]。
    for attempt in 1u32..=5 {
        let shift = attempt.saturating_sub(1).min(4);
        let base_ms = RETRY_BASE_DELAY
            .saturating_mul(1u32 << shift)
            .min(RETRY_MAX_DELAY)
            .as_millis() as u64;
        let min_ms = base_ms * 900 / 1000;
        let max_ms = base_ms * 1100 / 1000;
        for seed in 0..100u64 {
            let delay =
                compute_retry_delay(attempt, "http 503", None, seed * 7919 + u64::from(attempt));
            let ms = delay.as_millis() as u64;
            assert!(
                (min_ms..=max_ms).contains(&ms),
                "attempt={attempt} seed={seed} ms={ms} not in [{min_ms}, {max_ms}]"
            );
        }
    }

    // 断连/传输失败：2s -> 4s -> 8s -> 16s -> 30s，±10% 抖动 [0.9, 1.1]。
    for code in ["connection failed", "request failed: connection reset"] {
        for attempt in 1u32..=5 {
            let shift = attempt.saturating_sub(1).min(4);
            let base_ms = CONNECTION_RETRY_BASE_DELAY
                .saturating_mul(1u32 << shift)
                .min(CONNECTION_RETRY_MAX_DELAY)
                .as_millis() as u64;
            let min_ms = base_ms * 900 / 1000;
            let max_ms = base_ms * 1100 / 1000;
            for seed in 0..50u64 {
                let delay =
                    compute_retry_delay(attempt, code, None, seed * 7919 + u64::from(attempt));
                let ms = delay.as_millis() as u64;
                assert!(
                    (min_ms..=max_ms).contains(&ms),
                    "code={code} attempt={attempt} seed={seed} ms={ms} not in [{min_ms}, {max_ms}]"
                );
            }
        }
    }

    // Codex 服务端建议规则：有 Retry-After 直接遵循（哪怕比本地退避更短），超上限时夹到 15 分钟。
    assert_eq!(
        compute_retry_delay(1, "connection failed", Some(Duration::from_millis(100)), 42),
        Duration::from_millis(100)
    );
    assert_eq!(
        compute_retry_delay(1, "http 429", Some(Duration::from_secs(30)), 42),
        Duration::from_secs(30)
    );
    assert_eq!(
        compute_retry_delay(1, "http 429", Some(Duration::from_secs(3600)), 42),
        RETRY_AFTER_MAX
    );

    // Retry-After: 0 或过期 HTTP-date 回退到本地抖动退避，不以 0ms 狂刷。
    let zero_delay = compute_retry_delay(1, "http 429", Some(Duration::ZERO), 42);
    assert!(
        (Duration::from_millis(180)..=Duration::from_millis(220)).contains(&zero_delay),
        "Retry-After: 0 应回退到本地退避：{zero_delay:?}"
    );
}

#[tokio::test]
async fn request_error_code_strips_url_and_query_key() {
    let error = reqwest::Client::new()
        .post("http://[::1]:0/v1beta/models/gemini:streamGenerateContent?alt=sse&key=secret-g-key")
        .send()
        .await
        .expect_err("invalid port fails");
    let code = request_error_code(error);
    assert!(!code.contains("secret-g-key"), "{code}");
    assert!(!code.contains("streamGenerateContent"), "{code}");
}

#[tokio::test]
async fn pre_cancelled_receiver_aborts_before_network_call() {
    let (_tx, rx) = watch::channel(true);
    let outcome = run_stream_with_log(
        "anthropic",
        "http://127.0.0.1:9/v1",
        Some("sk-test"),
        Duration::from_secs(1),
        request(),
        &StreamLog::default(),
        rx,
        |_| {},
    )
    .await;
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_eq!(
        outcome
            .deltas
            .iter()
            .filter(|delta| matches!(delta, ChatDelta::Finished { .. }))
            .count(),
        1
    );
}

// ------------------------------------------------------------------ 端到端 mock HTTP 测试

/// 读完 HTTP 请求头，返回每个请求依次给出的预制原始 HTTP 响应。
async fn spawn_scripted_http(responses: Vec<String>) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let served = Arc::new(AtomicUsize::new(0));
    let counter = served.clone();
    tokio::spawn(async move {
        for raw in responses {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let read = stream.read(&mut chunk).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(raw.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    (format!("http://127.0.0.1:{port}"), served)
}

#[tokio::test]
async fn http_x_should_retry_false_stops_503_immediately() {
    let resp = "HTTP/1.1 503 Service Unavailable\r\nx-should-retry: false\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
    let (base, served) = spawn_scripted_http(vec![resp.clone(), resp]).await;
    let (_tx, rx) = no_cancel();
    let outcome = run_stream(
        "openai-compatible",
        &base,
        Some("k"),
        Duration::from_secs(5),
        request(),
        rx,
        |_| {},
    )
    .await;
    assert!(matches!(outcome.stop, StopReason::Failed { .. }));
    assert_eq!(
        served.load(Ordering::SeqCst),
        1,
        "x-should-retry: false 禁止重试"
    );
}

#[tokio::test]
async fn http_429_quota_exhausted_does_not_retry() {
    let body =
        r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#;
    let resp = format!(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let (base, served) = spawn_scripted_http(vec![resp.clone(), resp]).await;
    let (_tx, rx) = no_cancel();
    let outcome = run_stream(
        "openai-compatible",
        &base,
        Some("k"),
        Duration::from_secs(5),
        request(),
        rx,
        |_| {},
    )
    .await;
    assert!(matches!(&outcome.stop, StopReason::Failed { code } if code.starts_with("http 429")));
    assert_eq!(served.load(Ordering::SeqCst), 1, "配额耗尽不得重试");
}

#[tokio::test]
async fn http_retry_after_ms_delays_and_retries_429_rate_limit() {
    let err_body = r#"{"error":{"message":"rate limit exceeded"}}"#;
    let first = format!(
        "HTTP/1.1 429 Too Many Requests\r\nretry-after-ms: 2600\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        err_body.len(),
        err_body
    );
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let second = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (base, served) = spawn_scripted_http(vec![first, second]).await;
    let (_tx, rx) = no_cancel();
    let started = std::time::Instant::now();
    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            request(),
            rx,
            |_| {},
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(served.load(Ordering::SeqCst), 2);
    assert!(
        started.elapsed() >= Duration::from_millis(2500),
        "应遵守服务端 retry-after-ms=2600ms：{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn http_slow_error_body_aborts_within_short_timeout() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = [0_u8; 4096];
        let _ = stream.read(&mut buf).await;
        // 声称有 1024 字节错误体并禁止重试，但只发头和部分正文后挂起。
        let _ = stream
            .write_all(
                b"HTTP/1.1 500 Internal Server Error\r\nx-should-retry: false\r\nContent-Length: 1024\r\nConnection: close\r\n\r\npartial",
            )
            .await;
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    let (_tx, rx) = no_cancel();
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        run_stream(
            "openai-compatible",
            &format!("http://127.0.0.1:{port}"),
            Some("k"),
            Duration::from_millis(120),
            request(),
            rx,
            |_| {},
        ),
    )
    .await
    .expect("错误体读取应在短超时内脱出");
    server.abort();
    assert!(
        matches!(&outcome.stop, StopReason::Failed { code } if code == "http 500"),
        "错误体超时后仍返回状态码：{:?}",
        outcome.stop
    );
}

#[tokio::test]
async fn http_first_byte_timeout_respects_small_idle_timeout() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let served = Arc::new(AtomicUsize::new(0));
    let counter = served.clone();
    let server = tokio::spawn(async move {
        let mut sockets = Vec::new();
        for _ in 0..=MAX_TIMEOUT_RETRIES {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0_u8; 4096];
            let _ = stream.read(&mut buf).await;
            counter.fetch_add(1, Ordering::SeqCst);
            // 读完请求后保持连接静默，不发任何响应头（触发 TTFB 超时）。
            sockets.push(stream);
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
        drop(sockets);
    });
    let (_tx, rx) = no_cancel();
    let mut emitted = Vec::new();
    let outcome = tokio::time::timeout(
        Duration::from_secs(6),
        run_stream(
            "openai-compatible",
            &format!("http://127.0.0.1:{port}"),
            Some("k"),
            Duration::from_millis(150),
            request(),
            rx,
            |deltas| emitted.extend_from_slice(deltas),
        ),
    )
    .await
    .expect("TTFB 应受小 idle_timeout(150ms) 控制而非被 60s 兜底夹死");
    server.abort();
    assert_eq!(
        outcome.stop,
        StopReason::Failed {
            code: "timeout".into()
        }
    );
    assert_eq!(served.load(Ordering::SeqCst), 4, "1 次首试 + 3 次超时重试");
    let retrying: Vec<(u32, u32, String)> = emitted
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Retrying {
                attempt,
                max_attempts,
                code,
                ..
            } => Some((*attempt, *max_attempts, code.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        retrying,
        vec![
            (1, MAX_TIMEOUT_RETRIES, "timeout".into()),
            (2, MAX_TIMEOUT_RETRIES, "timeout".into()),
            (3, MAX_TIMEOUT_RETRIES, "timeout".into()),
        ]
    );
    assert!(
        !outcome
            .deltas
            .iter()
            .any(|delta| matches!(delta, ChatDelta::Retrying { .. })),
        "Retrying 不得进入 outcome.deltas"
    );
}

#[tokio::test]
async fn http_retry_emits_retrying_delta_without_polluting_outcome_deltas() {
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (base, served) = spawn_flaky_mock(2, ok_body).await;
    let (_tx, rx) = no_cancel();
    let mut emitted = Vec::new();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            request(),
            rx,
            |deltas| emitted.extend_from_slice(deltas),
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(served.load(Ordering::SeqCst), 3);

    let retrying: Vec<(u32, u32, String, u64)> = emitted
        .iter()
        .filter_map(|delta| match delta {
            ChatDelta::Retrying {
                attempt,
                max_attempts,
                code,
                delay_ms,
            } => Some((*attempt, *max_attempts, code.clone(), *delay_ms)),
            _ => None,
        })
        .collect();
    assert_eq!(retrying.len(), 2);
    assert_eq!(retrying[0].0, 1);
    assert_eq!(retrying[0].1, MAX_RETRIES);
    assert_eq!(retrying[0].2, "http 503");
    assert!(retrying[0].3 > 0);
    assert_eq!(retrying[1].0, 2);
    assert_eq!(retrying[1].1, MAX_RETRIES);
    assert_eq!(retrying[1].2, "http 503");
    assert!(retrying[1].3 > 0);

    assert!(
        !outcome
            .deltas
            .iter()
            .any(|delta| matches!(delta, ChatDelta::Retrying { .. })),
        "Retrying 通知不得污染最终 outcome.deltas"
    );
}

fn simulate_retry_counters(codes: &[&str]) -> Vec<(u32, u32, String)> {
    let mut attempt = 0u32;
    let mut timeout_retries = 0u32;
    let mut emitted = Vec::new();
    for &code in codes {
        let reason = StopReason::Failed {
            code: code.to_string(),
        };
        if !should_retry_attempt(
            &[],
            &reason,
            &AttemptMeta::default(),
            attempt,
            timeout_retries,
        ) {
            break;
        }
        if code == "timeout" {
            timeout_retries += 1;
        }
        attempt += 1;
        let max_attempts = effective_max_attempts(code, attempt, timeout_retries);
        emitted.push((attempt, max_attempts, code.to_string()));
    }
    emitted
}

#[test]
fn mixed_failure_counters_remain_monotonic_and_accurate() {
    assert_eq!(
        simulate_retry_counters(&["timeout", "timeout", "timeout", "timeout"]),
        vec![
            (1, 3, "timeout".into()),
            (2, 3, "timeout".into()),
            (3, 3, "timeout".into()),
        ]
    );
    assert_eq!(
        simulate_retry_counters(&[
            "http 503", "timeout", "timeout", "timeout", "http 503", "http 503"
        ]),
        vec![
            (1, 5, "http 503".into()),
            (2, 4, "timeout".into()),
            (3, 4, "timeout".into()),
            (4, 4, "timeout".into()),
            (5, 5, "http 503".into()),
        ]
    );
    assert_eq!(
        simulate_retry_counters(&[
            "http 503", "http 503", "http 503", "http 503", "timeout", "timeout"
        ]),
        vec![
            (1, 5, "http 503".into()),
            (2, 5, "http 503".into()),
            (3, 5, "http 503".into()),
            (4, 5, "http 503".into()),
            (5, 5, "timeout".into()),
        ]
    );
}

#[test]
fn usage_only_delta_does_not_block_retry() {
    let usage_only = [ChatDelta::Usage(crate::db::chat::Usage {
        input: Some(10),
        output: Some(0),
        ..Default::default()
    })];
    assert!(!has_produced_output(&usage_only));
    let empty_text = [ChatDelta::Part(crate::chat::events::PartDelta {
        kind: PartKind::Text,
        text: String::new(),
        metadata: None,
    })];
    assert!(!has_produced_output(&empty_text));
    assert!(should_retry_attempt(
        &usage_only,
        &StopReason::Failed {
            code: "stream ended without completion".into(),
        },
        &AttemptMeta::default(),
        0,
        0,
    ));
}

#[tokio::test]
async fn http_usage_only_stream_eof_retries_without_leaking_stale_usage() {
    let stale_body =
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":999,\"completion_tokens\":0}}\n\n";
    let first = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        stale_body.len(),
        stale_body
    );
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":3}}\n\n",
        "data: [DONE]\n\n",
    );
    let second = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (base, served) = spawn_scripted_http(vec![first, second]).await;
    let (_tx, rx) = no_cancel();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            request(),
            rx,
            |_| {},
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(served.load(Ordering::SeqCst), 2);
    assert!(
        !outcome
            .deltas
            .iter()
            .any(|delta| matches!(delta, ChatDelta::Usage(u) if u.input == Some(999))),
        "失败尝试的 usage 不得泄漏进最终结果"
    );
}

#[tokio::test]
async fn http_409_with_tools_retries_and_501_without_tools_does_not_retry() {
    let err_409 =
        "HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string();
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let ok_200 = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (base, served) = spawn_scripted_http(vec![err_409, ok_200]).await;
    let mut req = request();
    req.tools = std::sync::Arc::new(vec![crate::chat::tools::ToolDecl {
        name: "read".into(),
        description: "Read a file".into(),
        parameters: serde_json::json!({"type": "object", "properties": {}}),
    }]);
    let (_tx, rx) = no_cancel();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            req,
            rx,
            |_| {},
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(
        served.load(Ordering::SeqCst),
        2,
        "409 即使带 tools 也应重试"
    );

    let err_501 = "HTTP/1.1 501 Not Implemented\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        .to_string();
    let (base, served) = spawn_scripted_http(vec![err_501.clone(), err_501]).await;
    let (_tx, rx) = no_cancel();
    let mut compact_req = request();
    compact_req.purpose = crate::chat::events::RequestPurpose::CompactSummary;
    let outcome = run_stream(
        "openai-compatible",
        &base,
        Some("k"),
        Duration::from_secs(5),
        compact_req,
        rx,
        |_| {},
    )
    .await;
    assert!(
        matches!(&outcome.stop, StopReason::Failed { code } if code == "http 501"),
        "unexpected stop: {:?}",
        outcome.stop
    );
    assert_eq!(
        served.load(Ordering::SeqCst),
        1,
        "501 为永久不支持，不得重试"
    );
}

#[test]
fn gemini_429_rate_limit_and_retry_after_are_retryable_while_hard_billing_is_terminal() {
    let gemini_rpm = r#"{
        "error": {
            "code": 429,
            "message": "You exceeded your current quota, please check your plan and billing details. For more information on this error, head to: https://ai.google.dev/gemini-api/docs/rate-limits.\n* Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, limit: 15\nPlease retry in 12.5s.",
            "status": "RESOURCE_EXHAUSTED",
            "details": [
                {"@type": "type.googleapis.com/google.rpc.QuotaFailure", "violations": [{"quotaId": "GenerateRequestsPerMinutePerProjectPerModel-FreeTier"}]},
                {"@type": "type.googleapis.com/google.rpc.RetryInfo", "retryDelay": "12s"}
            ]
        }
    }"#;
    assert!(!is_terminal_error(429, gemini_rpm));

    for transient in [
        "You exceeded your current quota; tokens per minute limit reached",
        "Quota exceeded: rate limit exceeded, please retry",
        "You exceeded your current quota. Please retry in 5s.",
        r#"{"error":{"message":"Quota exceeded","retryDelay":"4s"}}"#,
        "Quota exceeded on generativelanguage.googleapis.com",
    ] {
        assert!(
            !is_terminal_error(429, transient),
            "429 transient rate limit must be retryable: {transient}"
        );
    }

    // Without rate-limit hints, Retry-After header on 429 still makes soft quota retryable.
    assert!(is_terminal_http_error(
        429,
        "You exceeded your current quota, please check your plan.",
        false
    ));
    assert!(!is_terminal_http_error(
        429,
        "You exceeded your current quota, please check your plan.",
        true
    ));

    // Genuine hard billing / credit exhaustion & 402/403 quota remain terminal even with Retry-After or hints.
    for hard in [
        (429, "insufficient_quota: billing limit", true),
        (429, "billing_hard_limit reached per minute", true),
        (429, "credit balance is too low", true),
        (429, "out of credits; retry in 10s", true),
        (402, "You exceeded your current quota per minute", true),
        (403, "quota_exceeded rate limit", true),
    ] {
        assert!(
            is_terminal_http_error(hard.0, hard.1, hard.2),
            "hard exhaustion must remain terminal: {hard:?}"
        );
    }
}

#[tokio::test]
async fn http_429_gemini_rate_limit_and_retry_after_quota_retry_end_to_end() {
    let gemini_body = r#"{"error":{"code":429,"message":"You exceeded your current quota, please check your plan and billing details. * Quota exceeded for metric: generativelanguage.googleapis.com/tokens_per_minute. Please retry in 0.2s.","status":"RESOURCE_EXHAUSTED","details":[{"retryDelay":"1s"}]}}"#;
    let first = format!(
        "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        gemini_body.len(),
        gemini_body
    );
    let soft_body = r#"{"error":{"message":"You exceeded your current quota"}}"#;
    let second = format!(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0.05\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        soft_body.len(),
        soft_body
    );
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let third = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (base, served) = spawn_scripted_http(vec![first, second, third]).await;
    let (_tx, rx) = no_cancel();
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            request(),
            rx,
            |_| {},
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(served.load(Ordering::SeqCst), 3);
}

#[tokio::test]
async fn stream_retry_429_then_gateway_500_then_success() {
    let first_body = r#"{"error":{"message":"rate limited temporarily"}}"#;
    let first = format!(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0.02\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        first_body.len(),
        first_body
    );
    // 脱敏合成的流内网关 500 帧：成功建立 HTTP 200 SSE 后仅收到 error.message。
    let second_body = "data: {\"error\":{\"message\":\"upstream-gw — [500]: Internal Server Error (request_id: req-demo-0001) (HTTP 500)\"}}\n\n";
    let second = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        second_body.len(),
        second_body
    );
    let ok_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"recovered\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let third = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        ok_body.len(),
        ok_body
    );
    let (base, served) = spawn_scripted_http(vec![first, second, third]).await;
    let (_tx, rx) = no_cancel();
    let mut retrying_count = 0usize;
    let mut subagent_req = request();
    subagent_req.purpose =
        crate::chat::events::RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer);
    let outcome = tokio::time::timeout(
        Duration::from_secs(5),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            subagent_req,
            rx,
            |batch| {
                for delta in batch {
                    if matches!(delta, ChatDelta::Retrying { .. }) {
                        retrying_count += 1;
                    }
                }
            },
        ),
    )
    .await
    .expect("completes within timeout");
    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(served.load(Ordering::SeqCst), 3);
    assert_eq!(retrying_count, 2);
    let finished_count = outcome
        .deltas
        .iter()
        .filter(|d| matches!(d, ChatDelta::Finished { .. }))
        .count();
    assert_eq!(finished_count, 1);
}

#[test]
fn stream_failure_classification_and_veto_matrix() {
    use crate::chat::client::retry::should_retry_attempt_for_purpose;
    use crate::chat::events::RequestPurpose;
    use crate::chat::transport::StreamFailure;

    let transient_meta = AttemptMeta {
        stream_failure: Some(StreamFailure::Transient { status: 500 }),
        ..AttemptMeta::default()
    };
    let fail = StopReason::Failed {
        code: "api error: transient".into(),
    };

    // 1. 允许的用途：Chat / HybridChat / Subagent / SubagentFinalSummary
    for purpose in [
        RequestPurpose::Chat,
        RequestPurpose::HybridChat,
        RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        RequestPurpose::SubagentFinalSummary,
    ] {
        assert!(
            should_retry_attempt_for_purpose(&[], &fail, &transient_meta, 0, 0, purpose),
            "purpose {purpose:?} should allow in-stream transient retry"
        );
    }

    // 2. 非目标用途：ExecTurn / Btw / CompactSummary / Report 一律不获得新增重试资格
    for purpose in [
        RequestPurpose::ExecTurn,
        RequestPurpose::Btw,
        RequestPurpose::CompactSummary,
        RequestPurpose::Report,
    ] {
        assert!(
            !should_retry_attempt_for_purpose(&[], &fail, &transient_meta, 0, 0, purpose),
            "purpose {purpose:?} must not retry in-stream errors"
        );
    }

    // 3. x-should-retry=false 否决；x-should-retry=true 不能把 Unknown 升级为可试
    let veto_header = AttemptMeta {
        should_retry_header: Some(false),
        ..transient_meta.clone()
    };
    assert!(!should_retry_attempt_for_purpose(
        &[],
        &fail,
        &veto_header,
        0,
        0,
        RequestPurpose::Chat
    ));
    let unknown_with_true = AttemptMeta {
        should_retry_header: Some(true),
        stream_failure: Some(StreamFailure::Unknown),
        ..AttemptMeta::default()
    };
    assert!(!should_retry_attempt_for_purpose(
        &[],
        &fail,
        &unknown_with_true,
        0,
        0,
        RequestPurpose::Chat
    ));

    // 4. 未闭合工具输入、非零用量、费用、签名、已产出内容均关闭流内重试
    let open_tool_meta = AttemptMeta {
        open_tool_input: true,
        ..transient_meta.clone()
    };
    assert!(!should_retry_attempt_for_purpose(
        &[],
        &fail,
        &open_tool_meta,
        0,
        0,
        RequestPurpose::Chat
    ));
    let exposed_cases: Vec<ChatDelta> = vec![
        ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Text,
            text: "hi".into(),
            metadata: None,
        }),
        ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Reasoning,
            text: "hmm".into(),
            metadata: None,
        }),
        ChatDelta::Part(crate::chat::events::PartDelta {
            kind: PartKind::Reasoning,
            text: String::new(),
            metadata: Some(serde_json::json!({"signature": "sig"})),
        }),
        ChatDelta::ReasoningEnded { item_id: None },
        ChatDelta::ToolInputStarted {
            call_id: "c1".into(),
            name: "read".into(),
            ordinal: 0,
        },
        ChatDelta::ToolInputDelta {
            call_id: "c1".into(),
            chunk: "{".into(),
        },
        ChatDelta::ToolInputEnded {
            call_id: "c1".into(),
            arguments_json: "{}".into(),
            provider_metadata_json: None,
        },
        ChatDelta::ResponseFinished {
            stop: crate::chat::events::ModelStepStop::Final,
        },
        ChatDelta::Usage(crate::db::chat::Usage {
            input: Some(12),
            ..Default::default()
        }),
        ChatDelta::StepCost(0.001),
        ChatDelta::Finished {
            reason: StopReason::Complete,
        },
    ];
    for delta in exposed_cases {
        assert!(
            !should_retry_attempt_for_purpose(
                std::slice::from_ref(&delta),
                &fail,
                &transient_meta,
                0,
                0,
                RequestPurpose::Chat
            ),
            "exposed state must block in-stream retry: {delta:?}"
        );
    }

    // 5. 单独的失败 Finished 不算已暴露成功产出
    let failed_finished = ChatDelta::Finished {
        reason: fail.clone(),
    };
    assert!(should_retry_attempt_for_purpose(
        &[failed_finished],
        &fail,
        &transient_meta,
        0,
        0,
        RequestPurpose::Chat
    ));
}

#[tokio::test]
async fn stream_failure_five_transports_chat_and_subagent_matrix() {
    use crate::chat::events::RequestPurpose;

    fn http_sse(body: &str) -> String {
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    }

    let ok_openai = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );
    let ok_responses = concat!(
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
    );
    let ok_anthropic = concat!(
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    );
    let ok_google = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}]}\n\n";

    // (transport, transient_sse, terminal_sse, ok_sse)
    let cases = vec![
        (
            "openai",
            "data: {\"error\":{\"status\":503,\"message\":\"upstream busy\"}}\n\n",
            "data: {\"error\":{\"type\":\"invalid_api_key\",\"message\":\"bad key [500] (HTTP 500)\"}}\n\n",
            ok_openai,
        ),
        (
            "openai-compatible",
            // 无末尾空行：测试 EOF flush 路径
            "data: {\"error\":{\"message\":\"gw — [502]: Bad Gateway (HTTP 502)\"}}",
            "data: {\"error\":{\"message\":\"gw — [403]: Forbidden (HTTP 500)\"}}\n\n",
            ok_openai,
        ),
        (
            "openai-responses",
            // response.failed 出口
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"server_error\",\"message\":\"temporary failure\"}}}\n\n",
            "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"context_length_exceeded\",\"message\":\"too long (HTTP 500)\"}}}\n\n",
            ok_responses,
        ),
        (
            "openai-responses",
            // type=error 出口
            "data: {\"type\":\"error\",\"error\":{\"type\":\"server_error\",\"message\":\"upstream error\"}}\n\n",
            "data: {\"type\":\"error\",\"message\":\"500 tokens limit reached\"}\n\n",
            ok_responses,
        ),
        (
            "anthropic",
            "data: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
            // 普通 api_error 无额外证据不补试
            "data: {\"type\":\"error\",\"error\":{\"type\":\"api_error\",\"message\":\"internal error\"}}\n\n",
            ok_anthropic,
        ),
        (
            "google",
            "data: {\"error\":{\"code\":503,\"status\":\"UNAVAILABLE\",\"message\":\"The service is currently unavailable.\"}}\n\n",
            // 无速率限制线索的 RESOURCE_EXHAUSTED 不自动重发
            "data: {\"error\":{\"code\":429,\"status\":\"RESOURCE_EXHAUSTED\",\"message\":\"Quota exhausted.\"}}\n\n",
            ok_google,
        ),
    ];

    for (transport, transient_sse, terminal_sse, ok_sse) in cases {
        for purpose in [
            RequestPurpose::Chat,
            RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer),
        ] {
            // 1. 临时错误 -> 重试 1 次成功
            let (base, served) =
                spawn_scripted_http(vec![http_sse(transient_sse), http_sse(ok_sse)]).await;
            let (_tx, rx) = no_cancel();
            let mut req = request();
            req.purpose = purpose;
            let outcome = tokio::time::timeout(
                Duration::from_secs(5),
                run_stream(
                    transport,
                    &base,
                    Some("k"),
                    Duration::from_secs(5),
                    req,
                    rx,
                    |_| {},
                ),
            )
            .await
            .expect("completes within timeout");
            assert_eq!(
                outcome.stop,
                StopReason::Complete,
                "transport={transport} purpose={purpose:?} transient should recover"
            );
            assert_eq!(
                served.load(Ordering::SeqCst),
                2,
                "transport={transport} purpose={purpose:?} should send exactly 2 requests"
            );

            // 2. 终结/未知错误 -> 只发送 1 次
            let (base, served) =
                spawn_scripted_http(vec![http_sse(terminal_sse), http_sse(ok_sse)]).await;
            let (_tx, rx) = no_cancel();
            let mut req = request();
            req.purpose = purpose;
            let outcome = tokio::time::timeout(
                Duration::from_secs(5),
                run_stream(
                    transport,
                    &base,
                    Some("k"),
                    Duration::from_secs(5),
                    req,
                    rx,
                    |_| {},
                ),
            )
            .await
            .expect("completes within timeout");
            assert!(
                matches!(outcome.stop, StopReason::Failed { .. }),
                "transport={transport} purpose={purpose:?} terminal should fail"
            );
            assert_eq!(
                served.load(Ordering::SeqCst),
                1,
                "transport={transport} purpose={purpose:?} terminal must not retry"
            );
        }
    }
}

#[tokio::test]
async fn stream_failure_non_target_purpose_and_budget_cap_and_responses_linger() {
    use crate::chat::events::RequestPurpose;

    let transient_sse = "data: {\"error\":{\"status\":503,\"message\":\"busy\"}}\n\n";
    let transient_http = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        transient_sse.len(),
        transient_sse
    );

    // 1. ExecTurn / Btw / CompactSummary / Report 不重试流内错误
    for purpose in [
        RequestPurpose::ExecTurn,
        RequestPurpose::Btw,
        RequestPurpose::CompactSummary,
        RequestPurpose::Report,
    ] {
        let (base, served) =
            spawn_scripted_http(vec![transient_http.clone(), transient_http.clone()]).await;
        let (_tx, rx) = no_cancel();
        let mut req = request();
        req.purpose = purpose;
        let outcome = run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            req,
            rx,
            |_| {},
        )
        .await;
        assert!(matches!(outcome.stop, StopReason::Failed { .. }));
        assert_eq!(
            served.load(Ordering::SeqCst),
            1,
            "non-target purpose {purpose:?} must not retry in-stream failure"
        );
    }

    // 2. 持续流内 503 最多发送 6 次（首次 + 5 次重试），仅 1 个最终 Finished
    let (base, served) = spawn_scripted_http(vec![transient_http; 8]).await;
    let (_tx, rx) = no_cancel();
    let mut retrying_count = 0usize;
    let mut sub_req = request();
    sub_req.purpose = RequestPurpose::SubagentFinalSummary;
    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            sub_req,
            rx,
            |batch| {
                for d in batch {
                    if matches!(d, ChatDelta::Retrying { .. }) {
                        retrying_count += 1;
                    }
                }
            },
        ),
    )
    .await
    .expect("completes within timeout");
    assert!(matches!(outcome.stop, StopReason::Failed { .. }));
    assert_eq!(served.load(Ordering::SeqCst), 6);
    assert_eq!(retrying_count, 5);
    assert_eq!(
        outcome
            .deltas
            .iter()
            .filter(|d| matches!(d, ChatDelta::Finished { .. }))
            .count(),
        1
    );

    // 3. Responses `response.failed` 后连接挂起：立即结束本次尝试，不覆写成 timeout
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let linger_handle = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = [0_u8; 4096];
        let _ = stream.read(&mut buf).await;
        let frame = "data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"code\":\"invalid_request_error\",\"message\":\"bad param\"}}}\n\n";
        let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
        let _ = stream.write_all(headers.as_bytes()).await;
        let _ = stream
            .write_all(format!("{:X}\r\n{}\r\n", frame.len(), frame).as_bytes())
            .await;
        let _ = stream.flush().await;
        // 故意挂起超过 idle_timeout，验证客户端提前返回且不等待超时。
        tokio::time::sleep(Duration::from_secs(3)).await;
    });
    let (_tx, rx) = no_cancel();
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        run_stream(
            "openai-responses",
            &format!("http://127.0.0.1:{port}"),
            Some("k"),
            Duration::from_millis(250),
            request(),
            rx,
            |_| {},
        ),
    )
    .await
    .expect("returns immediately without hitting idle timeout");
    linger_handle.abort();
    assert_eq!(
        outcome.stop,
        StopReason::Failed {
            code: "bad param".into()
        }
    );
    assert_eq!(
        outcome
            .deltas
            .iter()
            .filter(|d| matches!(d, ChatDelta::Finished { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn subagent_stream_retry_cancels_cleanly_during_backoff() {
    let transient_sse =
        "data: {\"error\":{\"status\":503,\"message\":\"temporarily unavailable\"}}\n\n";
    let transient_http = format!(
        "HTTP/1.1 200 OK\r\nRetry-After: 5\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        transient_sse.len(),
        transient_sse
    );
    let (base, served) = spawn_scripted_http(vec![transient_http.clone(), transient_http]).await;
    let (tx, rx) = watch::channel(false);
    let mut sub_req = request();
    sub_req.purpose =
        crate::chat::events::RequestPurpose::Subagent(crate::chat::agent::AgentRole::Explorer);
    let outcome = tokio::time::timeout(
        Duration::from_secs(2),
        run_stream(
            "openai-compatible",
            &base,
            Some("k"),
            Duration::from_secs(5),
            sub_req,
            rx,
            |batch| {
                if batch
                    .iter()
                    .any(|d| matches!(d, ChatDelta::Retrying { .. }))
                {
                    let _ = tx.send(true);
                }
            },
        ),
    )
    .await
    .expect("cancels immediately during backoff");
    assert_eq!(outcome.stop, StopReason::Cancelled);
    assert_eq!(served.load(Ordering::SeqCst), 1);
}
