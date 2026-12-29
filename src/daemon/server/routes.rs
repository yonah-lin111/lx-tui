//! Daemon HTTP/1.1 路由解析、Bearer Token 校验与 SSE 流推送实现。

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

use super::ServerContext;
use crate::daemon::coordinator::ResolveAttentionResult;
use crate::daemon::protocol::{
    AsyncAskAnswerRequest, AttentionReply, BackgroundControlRequest, FavoriteRequest,
    RenameRequest, ShutdownRequest, StartTurnRequest, SteerRequest,
};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(10);

struct ParsedRequest {
    method: String,
    path: String,
    query: HashMap<String, String>,
    auth_header: Option<String>,
    body: Vec<u8>,
}

struct JsonResponse {
    status: u16,
    body: String,
    trigger_shutdown: bool,
}

impl JsonResponse {
    fn ok<T: serde::Serialize>(val: &T) -> Self {
        Self {
            status: 200,
            body: serde_json::to_string(val).unwrap_or_else(|_| "{}".into()),
            trigger_shutdown: false,
        }
    }

    fn err(status: u16, msg: &str) -> Self {
        Self {
            status,
            body: serde_json::json!({ "error": msg }).to_string(),
            trigger_shutdown: false,
        }
    }
}

/// 处理单条 loopback TCP 连接（REST 一次性响应或 SSE 长连接）。
pub(super) async fn handle_connection(
    mut stream: TcpStream,
    ctx: Arc<ServerContext>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> std::io::Result<()> {
    let req = match tokio::time::timeout(READ_TIMEOUT, read_http_request(&mut stream)).await {
        Ok(Ok(Some(req))) => req,
        Ok(Ok(None)) => {
            return write_json(&mut stream, JsonResponse::err(400, "bad request")).await;
        }
        Ok(Err(err)) => return Err(err),
        Err(_) => return Ok(()),
    };

    // 强制 Bearer Token 鉴权（全端点生效）。
    let expected = format!("Bearer {}", ctx.token);
    if req.auth_header.as_deref() != Some(expected.as_str()) {
        return write_json(&mut stream, JsonResponse::err(401, "unauthorized")).await;
    }

    // SSE 订阅端点：转入长连接事件流。
    if req.method == "GET" && req.path == "/api/events" {
        return serve_sse(&mut stream, &ctx, &mut shutdown_rx).await;
    }

    let resp = dispatch_rest(&req, &ctx).await;
    let trigger_shutdown = resp.trigger_shutdown;
    let res = write_json(&mut stream, resp).await;
    if trigger_shutdown {
        let _ = ctx.shutdown_tx.send(true);
    }
    res
}

async fn serve_sse(
    stream: &mut TcpStream,
    ctx: &ServerContext,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> std::io::Result<()> {
    let (mut sub, connected_frame) = ctx
        .coordinator
        .bus()
        .subscribe(std::process::id(), ctx.coordinator.binary_fingerprint());

    let header = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\n\r\n";
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(connected_frame.as_bytes()).await?;
    stream.flush().await?;

    let mut heartbeat = tokio::time::interval(ctx.heartbeat_interval);
    // 跳过 0ms 立即触发的首个 tick。
    heartbeat.tick().await;

    loop {
        tokio::select! {
            frame = sub.recv() => {
                let Some(frame) = frame else {
                    break;
                };
                if stream.write_all(frame.as_bytes()).await.is_err() {
                    break;
                }
                if stream.flush().await.is_err() {
                    break;
                }
            }
            _ = heartbeat.tick() => {
                if stream.write_all(b": heartbeat\n\n").await.is_err() {
                    break;
                }
                if stream.flush().await.is_err() {
                    break;
                }
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

async fn dispatch_rest(req: &ParsedRequest, ctx: &ServerContext) -> JsonResponse {
    let segments: Vec<&str> = req
        .path
        .trim_matches('/')
        .split('/')
        .filter(|s| !s.is_empty())
        .collect();

    match (req.method.as_str(), segments.as_slice()) {
        ("GET", ["health"]) => JsonResponse::ok(&ctx.coordinator.health()),
        ("GET", ["api", "sessions", "active"]) => {
            JsonResponse::ok(&ctx.coordinator.active_sessions())
        }
        ("GET", ["api", "sessions", sid, "snapshot"]) => {
            JsonResponse::ok(&ctx.coordinator.session_snapshot(sid))
        }
        ("POST", ["api", "sessions", sid, "turns"]) => {
            let payload: StartTurnRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            let target = (*sid != "new").then(|| (*sid).to_string());
            match ctx.coordinator.dispatch_start_turn(target, payload).await {
                Ok(resp) => JsonResponse::ok(&resp),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", sid, "cancel"]) => {
            let cancelled = ctx.coordinator.cancel_session(sid);
            JsonResponse::ok(&serde_json::json!({ "cancelled": cancelled }))
        }
        ("POST", ["api", "sessions", sid, "cancel-turn"]) => {
            #[derive(serde::Deserialize)]
            struct CancelTurnPayload {
                expected_generation: u64,
                expected_assistant_message_id: String,
            }
            let payload: CancelTurnPayload = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            let cancelled = ctx.coordinator.cancel_session_if_matches(
                sid,
                payload.expected_generation,
                &payload.expected_assistant_message_id,
            );
            JsonResponse::ok(&serde_json::json!({ "cancelled": cancelled }))
        }
        ("POST", ["api", "sessions", sid, "steer"]) => {
            let payload: SteerRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            match ctx
                .coordinator
                .submit_steer(sid, payload.steer_id, payload.text)
            {
                Ok(seq) => JsonResponse::ok(&serde_json::json!({ "accepted": true, "seq": seq })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("DELETE", ["api", "sessions", sid, "steer", steer_id]) => {
            match ctx
                .coordinator
                .cancel_steer(sid, steer_id.to_string())
                .await
            {
                Ok(true) => JsonResponse::ok(&serde_json::json!({ "cancelled": true })),
                Ok(false) => JsonResponse::err(409, "steer already delivered"),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("GET", ["api", "sessions", sid, "processes"]) => {
            let active = req.query.get("active").and_then(|v| v.parse::<u64>().ok());
            match ctx.coordinator.list_session_processes(sid, active).await {
                Ok(resp) => JsonResponse::ok(&resp),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", sid, "background", "control"]) => {
            let payload: BackgroundControlRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            let dispatched = ctx.coordinator.control_background(sid, payload);
            JsonResponse::ok(&serde_json::json!({ "dispatched": dispatched }))
        }
        ("POST", ["api", "sessions", sid, "work-mode", "sync"]) => {
            match ctx.coordinator.sync_work_mode_from_db(sid) {
                Ok(()) => JsonResponse::ok(&serde_json::json!({ "synced": true })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", _, "preview", _, "reply"]) => {
            JsonResponse::err(410, "preview tab and tool are no longer supported")
        }
        ("POST", ["api", "sessions", sid, "ask-async", call_id, "answer"]) => {
            let payload: AsyncAskAnswerRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            match ctx
                .coordinator
                .answer_async_ask(sid, call_id, payload)
                .await
            {
                Ok(()) => JsonResponse::ok(&serde_json::json!({ "accepted": true })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", sid, "ask-async", call_id, "dismiss"]) => {
            match ctx.coordinator.dismiss_async_ask(sid, call_id).await {
                Ok(()) => JsonResponse::ok(&serde_json::json!({ "dismissed": true })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", sid, "ask-async", call_id, "requeue"]) => {
            let payload: crate::daemon::protocol::AsyncAskRequeueRequest =
                match serde_json::from_slice(&req.body) {
                    Ok(p) => p,
                    Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
                };
            ctx.coordinator
                .requeue_async_ask(sid, call_id.to_string(), payload.questions);
            JsonResponse::ok(&serde_json::json!({ "requeued": true }))
        }
        ("POST", ["api", "sessions", sid, "ask" | "approval", req_id, "reply"]) => {
            let payload: AttentionReply = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            match ctx.coordinator.resolve_attention(sid, req_id, payload) {
                ResolveAttentionResult::Applied => JsonResponse::ok(&serde_json::json!({
                    "applied": true,
                    "already_resolved": false,
                })),
                ResolveAttentionResult::AlreadyResolved => JsonResponse::ok(&serde_json::json!({
                    "applied": false,
                    "already_resolved": true,
                })),
                ResolveAttentionResult::SessionNotRunning => {
                    JsonResponse::err(404, "session is not running")
                }
            }
        }
        ("POST", ["api", "sessions", sid, "favorite"]) => {
            let payload: FavoriteRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            match ctx.coordinator.set_favorite(
                Path::new(&payload.workspace),
                sid,
                payload.is_favorite,
            ) {
                Ok(resp) => JsonResponse::ok(&resp),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "sessions", sid, "rename"]) => {
            let payload: RenameRequest = match serde_json::from_slice(&req.body) {
                Ok(p) => p,
                Err(e) => return JsonResponse::err(400, &format!("invalid body: {e}")),
            };
            match ctx
                .coordinator
                .rename_session(Path::new(&payload.workspace), sid, &payload.title)
            {
                Ok(seq) => JsonResponse::ok(&serde_json::json!({ "renamed": true, "seq": seq })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("DELETE", ["api", "sessions", sid]) => {
            let Some(workspace) = req.query.get("workspace") else {
                return JsonResponse::err(400, "missing workspace query parameter");
            };
            match ctx.coordinator.delete_session(Path::new(workspace), sid) {
                Ok(seq) => JsonResponse::ok(&serde_json::json!({ "deleted": true, "seq": seq })),
                Err(e) => JsonResponse::err(e.status_code(), e.message()),
            }
        }
        ("POST", ["api", "daemon", "drain"]) => {
            ctx.coordinator.mark_draining();
            JsonResponse::ok(&serde_json::json!({ "draining": true }))
        }
        ("POST", ["api", "daemon", "shutdown"]) => {
            let payload: ShutdownRequest = if req.body.is_empty() {
                ShutdownRequest::default()
            } else {
                match serde_json::from_slice(&req.body) {
                    Ok(v) => v,
                    Err(e) => return JsonResponse::err(400, &format!("invalid json: {e}")),
                }
            };
            if payload.only_if_idle && !ctx.coordinator.is_work_idle() {
                return JsonResponse::err(409, "daemon has active tasks");
            }
            let mut resp = JsonResponse::ok(&serde_json::json!({ "shutting_down": true }));
            resp.trigger_shutdown = true;
            resp
        }
        _ => JsonResponse::err(404, "not found"),
    }
}

async fn read_http_request(stream: &mut TcpStream) -> std::io::Result<Option<ParsedRequest>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > MAX_HEADER_BYTES {
            return Ok(None);
        }
    };

    let (method, path, query, content_length, auth_header) = {
        let Some(header_str) = std::str::from_utf8(&buf[..header_end]).ok() else {
            return Ok(None);
        };
        let mut lines = header_str.split("\r\n");
        let Some(req_line) = lines.next() else {
            return Ok(None);
        };
        let mut parts = req_line.split_whitespace();
        let (Some(method), Some(raw_target)) = (parts.next(), parts.next()) else {
            return Ok(None);
        };

        let mut content_length: usize = 0;
        let mut auth_header = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    let Ok(parsed) = v.trim().parse::<usize>() else {
                        return Ok(None);
                    };
                    content_length = parsed;
                } else if k.eq_ignore_ascii_case("authorization") {
                    auth_header = Some(v.trim().to_string());
                }
            }
        }
        let (path, query) = split_path_query(raw_target);
        (method.to_string(), path, query, content_length, auth_header)
    };
    if content_length > MAX_BODY_BYTES {
        return Ok(None);
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_length {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = buf[body_start..body_start + content_length].to_vec();

    Ok(Some(ParsedRequest {
        method,
        path,
        query,
        auth_header,
        body,
    }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn split_path_query(target: &str) -> (String, HashMap<String, String>) {
    let mut query = HashMap::new();
    let Some((path, raw_q)) = target.split_once('?') else {
        return (target.to_string(), query);
    };
    for pair in raw_q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            query.insert(percent_decode(k), percent_decode(v));
        }
    }
    (path.to_string(), query)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

async fn write_json(stream: &mut TcpStream, resp: JsonResponse) -> std::io::Result<()> {
    let status_phrase = match resp.status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Internal Server Error",
    };
    let wire = format!(
        "HTTP/1.1 {} {status_phrase}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{}",
        resp.status,
        resp.body.len(),
        resp.body,
    );
    stream.write_all(wire.as_bytes()).await?;
    stream.shutdown().await
}
