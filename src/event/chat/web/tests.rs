//! 本地流监听器的回环协议与鉴权边界测试。

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::spawn_stream_listener;

/// 向监听器发送一次 HTTP POST，返回完整响应文本。
async fn post(url: &str, path: &str, body: &str) -> std::io::Result<String> {
    let authority = url
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/').map(|(authority, _)| authority))
        .expect("http url with port");
    let mut stream = tokio::net::TcpStream::connect(authority).await?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
}

fn token_path(url: &str) -> String {
    let rest = url.strip_prefix("http://").expect("http url");
    let (_, path) = rest.split_once('/').expect("token path");
    format!("/{path}")
}

#[tokio::test]
async fn stream_listener_rejects_unknown_token_and_accepts_protocol_frames() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let url = spawn_stream_listener(tx).await.expect("listener url").0;
    let path = token_path(&url);

    let response = post(
        &url,
        "/wrong-token",
        "{\"event\":\"text\",\"delta\":\"injected\"}",
    )
    .await
    .expect("404 response");
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    assert!(rx.try_recv().is_err(), "未知 token 不得注入事件");

    let response = post(
        &url,
        &path,
        "{\"event\":\"text\",\"delta\":\"hello\"}\n{\"event\":\"done\"}",
    )
    .await
    .expect("200 response");
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert_eq!(
        rx.recv().await.as_deref(),
        Some("{\"event\":\"text\",\"delta\":\"hello\"}")
    );
    assert_eq!(rx.recv().await.as_deref(), Some("{\"event\":\"done\"}"));
}

#[tokio::test]
async fn stream_listener_closes_oversized_body_without_emitting() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let url = spawn_stream_listener(tx).await.expect("listener url").0;
    let path = token_path(&url);
    let response = post(&url, &path, &"x".repeat(1024 * 1024 + 1))
        .await
        .unwrap_or_default();
    // 超限连接被直接关闭，不会回 200，也不产生事件。
    assert!(
        response.is_empty() || !response.starts_with("HTTP/1.1 200"),
        "{response}"
    );
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn pending_stop_blocks_wait_until_released_and_honors_cancel() {
    use crate::app::state::AiWebSite;
    use std::time::Duration;
    use tokio::sync::watch;

    // 1. 登记 DeepSeek 在途 stop 后，同站点等待会阻塞，其它站点立即放行。
    let stop_tx = super::runner::register_pending_stop_for_test(AiWebSite::Deepseek);
    let (_other_cancel_tx, mut other_cancel_rx) = watch::channel(false);
    assert!(
        super::runner::wait_pending_stop(AiWebSite::Gemini, &mut other_cancel_rx).await,
        "不同站点的 stop 不应阻塞 Gemini"
    );

    let (_cancel_tx, mut cancel_rx) = watch::channel(false);
    let waiter = tokio::spawn(async move {
        super::runner::wait_pending_stop(AiWebSite::Deepseek, &mut cancel_rx).await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter.is_finished(), "stop 完成前应持续等待");
    let _ = stop_tx.send(true);
    let waited = tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("release timeout")
        .expect("join waiter");
    assert!(waited, "stop 完成后应返回 true 继续发送");

    // 2. 等待期间如果本轮请求被取消，必须立刻中断并返回 false。
    let _stop_tx2 = super::runner::register_pending_stop_for_test(AiWebSite::Grok);
    let (cancel_tx2, mut cancel_rx2) = watch::channel(false);
    let waiter2 = tokio::spawn(async move {
        super::runner::wait_pending_stop(AiWebSite::Grok, &mut cancel_rx2).await
    });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(!waiter2.is_finished());
    let _ = cancel_tx2.send(true);
    let cancelled = tokio::time::timeout(Duration::from_secs(1), waiter2)
        .await
        .expect("cancel timeout")
        .expect("join waiter2");
    assert!(!cancelled, "等待期间取消必须立即返回 false");
}

#[test]
fn deepseek_stop_and_rewind_driver_contracts() {
    use crate::app::state::AiWebSite;
    use crate::chat::web::{ScriptParams, script_source};

    let stop_src = script_source(
        AiWebSite::Deepseek,
        ScriptParams {
            action: "stop",
            ..Default::default()
        },
    );
    let stop_fn_start = stop_src
        .find("async function stopDeepSeekGeneration")
        .expect("stopDeepSeekGeneration helper");
    let stop_fn_end = stop_src[stop_fn_start..]
        .find("async function ensureDeepSeekIdle")
        .expect("end of stopDeepSeekGeneration");
    let stop_fn_body = &stop_src[stop_fn_start..stop_fn_start + stop_fn_end];
    assert!(
        !stop_fn_body.contains(".ds-button--primary:not(.ds-button--disabled)"),
        "DeepSeek stop 不得回退点击空闲态发送按钮"
    );
    assert!(stop_fn_body.contains("__reactProps"));

    let chat_src = script_source(
        AiWebSite::Deepseek,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            edit_user_index: Some(1),
            ..Default::default()
        },
    );
    assert!(chat_src.contains("await ensureDeepSeekIdle()"));
    assert!(chat_src.contains("await waitDeepSeekHistoryReady(EDIT_INDEX + 1)"));
    assert!(
        !chat_src.contains("DeepSeek /rewind target turn not found"),
        "DeepSeek missing_turn 必须回退普通发送，不再直接报错卡死"
    );
}

#[test]
fn all_web_drivers_ensure_idle_before_submit() {
    use crate::app::state::AiWebSite;
    use crate::chat::web::{ScriptParams, script_source};

    let gemini_src = script_source(
        AiWebSite::Gemini,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            edit_user_index: Some(0),
            ..Default::default()
        },
    );
    assert!(gemini_src.contains("await ensureGeminiIdle()"));
    assert!(gemini_src.contains("await waitGeminiHistoryReady(EDIT_INDEX + 1)"));

    let grok_src = script_source(
        AiWebSite::Grok,
        ScriptParams {
            action: "chat",
            prompt: Some("retry"),
            ..Default::default()
        },
    );
    assert!(grok_src.contains("await ensureGrokIdle()"));
}

#[tokio::test]
async fn web_report_without_local_model_emits_no_model_error() {
    use crate::app::effects::Effect;
    use crate::app::state::{AiWebSite, AppState};
    use crate::chat::compact::WebReportTranscript;
    use crate::event::AppEvent;

    let mut state = AppState::demo();
    state.models = crate::app::state::ModelsSnapshot::default();
    let pane = state.active_pane_ids()[0];
    let mut streams = crate::event::chat::ChatStreams::default();
    let (tx, mut rx) = mpsc::unbounded_channel();

    let effect = Effect::GenerateWebReport {
        pane,
        operation_id: "web-report-1".into(),
        site: AiWebSite::Deepseek,
        session_title: Some("News".into()),
        note: String::new(),
        transcript: WebReportTranscript {
            transcript: "User:\nhi\n\nAssistant:\nhello\n\n".into(),
            start_sequence: 0,
            end_sequence: 1,
            message_count: 2,
            omitted_turns: 0,
        },
    };
    assert!(super::is_ai_web_effect(&state, &effect));
    assert!(super::apply_effect(&mut state, &mut streams, &tx, effect));

    match rx.recv().await {
        Some(AppEvent::AiWeb(super::AiWebEvent::ReportFinished {
            pane: got_pane,
            operation_id,
            result: Err(message),
        })) => {
            assert_eq!(got_pane, pane);
            assert_eq!(operation_id, "web-report-1");
            assert_eq!(message, crate::ui::text::LX_CHAT_NO_MODEL);
        }
        other => panic!("unexpected event: {other:?}"),
    }
}
