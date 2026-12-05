//! 跨模块集成验证套件：`fix-sse-max-frame-bytes`（V1–V2）。
//!
//! 通过真实本地 HTTP/1.1 SSE 服务器驱动 `lx_tui::chat::client::run_stream` 全链路，
//! 不与 `src/chat/sse/tests.rs` 单测重复，验证：
//! - V1：Google 协议单帧 > 64 KiB（128 KiB `write` functionCall）与连续多帧 `frame_bytes` 归零；
//! - V2：跨多行 `data:` 累计超 16 MiB（`MAX_FRAME_BYTES`）触发 `frame exceeds size limit` 且不重试。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

use lx_tui::chat::client::run_stream;
use lx_tui::chat::events::{ChatDelta, ChatRequest, ModelItem, RequestPurpose, StopReason};
use lx_tui::db::chat::ModelSnapshot;

fn sample_request() -> ChatRequest {
    ChatRequest {
        turns: Vec::new(),
        items: vec![ModelItem::UserText("write design doc".into())],
        model: ModelSnapshot {
            provider: "google".into(),
            model: "gemini-4-neon".into(),
            variant: None,
        },
        variant_params: None,
        purpose: RequestPurpose::Chat,
        system_prompt: Some("You are lx.".into()),
        tools: Arc::new(Vec::new()),
        cache: Default::default(),
    }
}

async fn read_http_request(socket: &mut tokio::net::TcpStream) {
    let mut buf = vec![0u8; 4096];
    let mut raw = Vec::new();
    let header_end = loop {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let headers = String::from_utf8_lossy(&raw[..header_end]);
    let content_len: usize = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse().ok())
                .flatten()
        })
        .unwrap_or(0);
    let mut remaining = content_len.saturating_sub(raw.len().saturating_sub(header_end));
    while remaining > 0 {
        let n = socket.read(&mut buf).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        remaining = remaining.saturating_sub(n);
    }
}

/// V1：真实 HTTP SSE 流连续下发两帧各 > 128 KiB 的 Google `write` functionCall 载荷，
/// 验证 `run_stream` 无损接收且帧间 `frame_bytes` 正确归零。
#[tokio::test]
async fn verify_v1_http_sse_accepts_multiple_over_64k_google_frames() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");

    let text_a = "DESIGN_ANALYSIS_中文段落".repeat(5_500); // ~150 KiB UTF-8
    let doc_b = "TASK_PART_B_中文内容".repeat(5_500); // ~129 KiB UTF-8
    let frame_1 = serde_json::json!({
        "candidates": [{
            "content": {
                "parts": [{ "text": text_a }],
                "role": "model"
            }
        }]
    })
    .to_string();
    let frame_2 = serde_json::json!({
        "candidates": [{
            "content": {
                "parts": [{
                    "functionCall": {
                        "name": "write",
                        "args": { "path": "task.md", "content": doc_b }
                    }
                }],
                "role": "model"
            },
            "finishReason": "STOP"
        }]
    })
    .to_string();
    assert!(frame_1.len() > 128 * 1024);
    assert!(frame_2.len() > 128 * 1024);

    let sse_body = format!("data: {frame_1}\n\ndata: {frame_2}\n\n");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept");
        read_http_request(&mut socket).await;
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            sse_body.len()
        );
        socket.write_all(head.as_bytes()).await.expect("write head");
        for chunk in sse_body.as_bytes().chunks(8192) {
            socket.write_all(chunk).await.expect("write chunk");
        }
        socket.shutdown().await.expect("shutdown");
    });

    let (_tx, cancel_rx) = watch::channel(false);
    let mut text_out = String::new();
    let mut tool_args = Vec::new();
    let outcome = run_stream(
        "google",
        &format!("http://{addr}/v1beta"),
        Some("test-key"),
        Duration::from_secs(15),
        sample_request(),
        cancel_rx,
        |deltas| {
            for delta in deltas {
                match delta {
                    ChatDelta::Part(part) => text_out.push_str(&part.text),
                    ChatDelta::ToolInputEnded { arguments_json, .. } => {
                        tool_args.push(arguments_json.clone());
                    }
                    _ => {}
                }
            }
        },
    )
    .await;
    server.await.expect("server join");

    assert_eq!(outcome.stop, StopReason::Complete);
    assert_eq!(text_out, text_a, "text frame must arrive losslessly");
    assert_eq!(tool_args.len(), 1, "must receive >128 KiB write call");
    let parsed: serde_json::Value = serde_json::from_str(&tool_args[0]).expect("valid tool json");
    assert_eq!(parsed["path"], "task.md");
    assert_eq!(
        parsed["content"], doc_b,
        "write args must arrive losslessly"
    );
}

/// V2：真实 HTTP SSE 流在单一未闭合事件内发送 > 16 MiB 的多行 `data:`，
/// 验证 `run_stream` 立即以 `frame exceeds size limit` 失败且绝不重试（`connections == 1`）。
#[tokio::test]
async fn verify_v2_http_sse_rejects_over_16m_multi_line_frame_without_retry() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let connections = Arc::new(AtomicUsize::new(0));
    let conn_counter = Arc::clone(&connections);

    let server = tokio::spawn(async move {
        let one_mb_line = format!("data: {}\n", "A".repeat(1024 * 1024));
        while let Ok((mut socket, _)) = listener.accept().await {
            conn_counter.fetch_add(1, Ordering::SeqCst);
            read_http_request(&mut socket).await;
            let head =
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
            let _ = socket.write_all(head.as_bytes()).await;
            // 发送 17 行各 1 MiB 的 data 行（无空行分隔），总计 > 16 MiB 触发 FrameTooLarge。
            for _ in 0..17 {
                if socket.write_all(one_mb_line.as_bytes()).await.is_err() {
                    break;
                }
            }
            let _ = socket.shutdown().await;
        }
    });

    let (_tx, cancel_rx) = watch::channel(false);
    let mut saw_retry = false;
    let outcome = run_stream(
        "google",
        &format!("http://{addr}/v1beta"),
        Some("test-key"),
        Duration::from_secs(15),
        sample_request(),
        cancel_rx,
        |deltas| {
            if deltas
                .iter()
                .any(|delta| matches!(delta, ChatDelta::Retrying { .. }))
            {
                saw_retry = true;
            }
        },
    )
    .await;
    server.abort();

    assert_eq!(
        outcome.stop,
        StopReason::Failed {
            code: "frame exceeds size limit".into(),
        }
    );
    assert!(!saw_retry, "must not emit Retrying for frame size limit");
    assert_eq!(
        connections.load(Ordering::SeqCst),
        1,
        "frame exceeds size limit is non-transient and must not retry"
    );
}
