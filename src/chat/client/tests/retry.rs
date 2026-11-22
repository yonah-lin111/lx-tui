//! 重试闸门、响应头解析与退避抖动测试。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue};

use super::*;
use crate::chat::client::retry::{
    AttemptMeta, MAX_RETRIES, MAX_TIMEOUT_RETRIES, RETRY_AFTER_MAX, RETRY_BASE_DELAY,
    RETRY_MAX_DELAY, compute_retry_delay, is_quota_exhausted, is_transient_code, parse_retry_after,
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
        "frame exceeds size limit",
    ] {
        assert!(!is_transient_code(code), "不应判定为临时故障：{code}");
    }
}

/// `x-should-retry` 与配额耗尽判定优先级正确。
#[test]
fn should_retry_respects_header_override_and_quota_exhaustion() {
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
    // 429 配额耗尽不重试；普通限流可重试。
    assert!(!should_retry_attempt(
        &[],
        &s429,
        &AttemptMeta {
            quota_exhausted: true,
            ..AttemptMeta::default()
        },
        0,
        0
    ));
    assert!(should_retry_attempt(
        &[],
        &s429,
        &AttemptMeta {
            quota_exhausted: false,
            ..AttemptMeta::default()
        },
        0,
        0
    ));
}

/// `MAX_TIMEOUT_RETRIES = 3` 把连续超时限制为最多 3 次重试（共 4 次尝试）。
#[test]
fn timeout_retries_cap_at_three_while_other_transient_errors_allow_ten() {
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
fn quota_exhausted_detects_billing_keywords_on_402_403_429() {
    assert!(is_quota_exhausted(
        429,
        r#"{"error":{"code":"insufficient_quota","message":"You exceeded your current quota"}}"#
    ));
    assert!(is_quota_exhausted(
        402,
        "Your credit balance is too low to access this API."
    ));
    assert!(is_quota_exhausted(403, "billing_hard_limit reached"));
    assert!(is_quota_exhausted(429, "out of credits"));
    assert!(!is_quota_exhausted(429, "rate limit exceeded, slow down"));
    assert!(!is_quota_exhausted(503, "insufficient_quota"));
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
fn compute_retry_delay_stays_within_jitter_bounds_and_respects_server_floor() {
    for attempt in 1u32..=6 {
        let shift = attempt.saturating_sub(1).min(4);
        let base_ms = RETRY_BASE_DELAY
            .saturating_mul(1u32 << shift)
            .min(RETRY_MAX_DELAY)
            .as_millis() as u64;
        let min_ms = base_ms * 800 / 1000;
        let max_ms = base_ms * 1200 / 1000;
        for seed in 0..100u64 {
            let delay = compute_retry_delay(attempt, None, seed * 7919 + u64::from(attempt));
            let ms = delay.as_millis() as u64;
            assert!(
                (min_ms..=max_ms).contains(&ms),
                "attempt={attempt} seed={seed} ms={ms} not in [{min_ms}, {max_ms}]"
            );
        }
    }

    // 服务端 Retry-After 更大时取最大值；超上限时夹到 15 分钟。
    assert_eq!(
        compute_retry_delay(1, Some(Duration::from_secs(30)), 42),
        Duration::from_secs(30)
    );
    assert_eq!(
        compute_retry_delay(1, Some(Duration::from_secs(3600)), 42),
        RETRY_AFTER_MAX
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
