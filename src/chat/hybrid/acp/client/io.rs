//! ACP 子进程后台 stdio 读写与事件回推循环。

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{Mutex as AsyncMutex, mpsc, oneshot, watch};

use super::super::elicitation::{self, AcpElicitationDecision, encode_elicitation_decision};
use super::super::protocol::{
    self, IncomingMessage, encode_permission_outcome, encode_response_error,
};
use super::super::{AcpEvent, AcpPermissionDecision};

/// stderr 环形尾部最多保留的行数。
const MAX_STDERR_TAIL_LINES: usize = 24;
/// 单行 stderr 保留上限。
const MAX_STDERR_LINE_CHARS: usize = 512;

pub(super) type PendingMap = Arc<StdMutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;
pub(super) type SharedWriteTx = Arc<StdMutex<Option<mpsc::UnboundedSender<String>>>>;
pub(super) type SharedStderrTail = Arc<StdMutex<VecDeque<String>>>;
/// 多会话复用时的 `acp_session_id -> event_tx` 路由表。
pub(super) type SessionRouters = Arc<StdMutex<HashMap<String, mpsc::UnboundedSender<AcpEvent>>>>;

pub(super) struct StdoutReaderCtx {
    pub(super) stdout: ChildStdout,
    pub(super) write_tx: SharedWriteTx,
    pub(super) pending: PendingMap,
    pub(super) event_tx: mpsc::UnboundedSender<AcpEvent>,
    pub(super) session_routers: SessionRouters,
    pub(super) shutdown_rx: watch::Receiver<bool>,
    pub(super) child: Arc<AsyncMutex<Option<Child>>>,
    pub(super) guard_pid: Arc<AtomicU32>,
    pub(super) exit_emitted: Arc<AtomicBool>,
    pub(super) reaped_exit_code: Arc<StdMutex<Option<Option<i32>>>>,
    pub(super) stderr_tail: SharedStderrTail,
}

pub(super) async fn run_writer(mut stdin: ChildStdin, mut rx: mpsc::UnboundedReceiver<String>) {
    while let Some(line) = rx.recv().await {
        if stdin.write_all(line.as_bytes()).await.is_err() {
            break;
        }
        if !line.ends_with('\n') && stdin.write_all(b"\n").await.is_err() {
            break;
        }
        if stdin.flush().await.is_err() {
            break;
        }
    }
    let _ = stdin.shutdown().await;
    drop(stdin);
}

pub(super) async fn run_stderr_reader(stderr: ChildStderr, tail: SharedStderrTail) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        tracing::debug!(target: "lx::hybrid::stderr", line = %line, "acp stderr");
        let clipped = clip_stderr_line(&line);
        if !clipped.is_empty()
            && let Ok(mut buf) = tail.lock()
        {
            if buf.len() >= MAX_STDERR_TAIL_LINES {
                buf.pop_front();
            }
            buf.push_back(clipped);
        }
    }
}

pub(super) async fn run_stdout_reader(ctx: StdoutReaderCtx) {
    let mut lines = BufReader::new(ctx.stdout).lines();
    while let Ok(Some(raw)) = lines.next_line().await {
        let trimmed = raw.trim_end_matches(['\r', '\n']);
        if trimmed.trim().is_empty() {
            continue;
        }
        match protocol::parse_incoming_line(trimmed) {
            Ok(IncomingMessage::Response { id, result }) => {
                let waiter = ctx.pending.lock().ok().and_then(|mut map| map.remove(&id));
                if let Some(tx) = waiter {
                    let _ = tx.send(result);
                }
            }
            Ok(IncomingMessage::Notification { method, params }) => {
                if method == "session/update" {
                    if let Some(event) = protocol::parse_session_update(&params) {
                        dispatch_session_event(&ctx.session_routers, &ctx.event_tx, event);
                    }
                } else if matches!(
                    method.as_str(),
                    "elicitation/complete" | "session/complete_elicitation"
                ) && let Some(elicitation_id) =
                    elicitation::parse_elicitation_complete(&params)
                {
                    dispatch_elicitation_completed(
                        &ctx.session_routers,
                        &ctx.event_tx,
                        elicitation_id,
                    );
                }
            }
            Ok(IncomingMessage::Request { id, method, params }) => {
                handle_agent_request(
                    &ctx.write_tx,
                    &ctx.session_routers,
                    &ctx.event_tx,
                    &ctx.shutdown_rx,
                    id,
                    &method,
                    &params,
                );
            }
            Err(err) => {
                tracing::warn!(target: "lx::hybrid::acp", error = %err, "ignoring malformed ACP stdout line");
            }
        }
    }

    // stdout EOF：立即结束全部尚未完成的请求，防止调用方无限挂起。
    fail_all_pending(&ctx.pending, "ACP process closed stdout");

    // 若进程自主退出且尚未被 `shutdown` 接管，短轮询 `try_wait` 收割退出码而不阻塞 `shutdown` 锁。
    let mut exit_code = ctx.reaped_exit_code.lock().ok().and_then(|slot| *slot);
    if exit_code.is_none() {
        for attempt in 0..20 {
            if *ctx.shutdown_rx.borrow() {
                break;
            }
            {
                let mut guard = ctx.child.lock().await;
                if let Some(child_ref) = guard.as_mut() {
                    match child_ref.try_wait() {
                        Ok(Some(status)) => {
                            exit_code = Some(status.code());
                            *guard = None;
                            ctx.guard_pid.store(0, Ordering::Release);
                            break;
                        }
                        Ok(None) => {}
                        Err(_) => break,
                    }
                } else {
                    exit_code = ctx.reaped_exit_code.lock().ok().and_then(|slot| *slot);
                    break;
                }
            }
            if attempt < 19 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    // 若 `shutdown` 正在接管收割，则由 `shutdown` 在拿到最终退出码后统一发送 `ProcessExited`，
    // 避免此处抢先发出 `exit_code: None`。
    if !*ctx.shutdown_rx.borrow() && !ctx.exit_emitted.swap(true, Ordering::AcqRel) {
        let stderr_tail = read_stderr_tail(&ctx.stderr_tail);
        dispatch_process_exited(
            &ctx.session_routers,
            &ctx.event_tx,
            exit_code.flatten(),
            stderr_tail,
        );
    }
}

/// 将带 `session_id` 的流式事件优先投递至对应会话路由，未注册时回退单会话默认通道。
fn dispatch_session_event(
    routers: &SessionRouters,
    fallback: &mpsc::UnboundedSender<AcpEvent>,
    event: AcpEvent,
) {
    let session_id = match &event {
        AcpEvent::ThoughtChunk { session_id, .. }
        | AcpEvent::TextChunk { session_id, .. }
        | AcpEvent::ToolCallStart { session_id, .. }
        | AcpEvent::ToolCallUpdate { session_id, .. }
        | AcpEvent::RetryNotice { session_id, .. }
        | AcpEvent::ModelConfigUpdated { session_id, .. } => Some(session_id.as_str()),
        _ => None,
    };
    if let Some(sid) = session_id
        && let Some(tx) = routers.lock().ok().and_then(|map| map.get(sid).cloned())
    {
        let _ = tx.send(event);
        return;
    }
    let _ = fallback.send(event);
}

/// 将 `ElicitationCompleted` 广播给所有已注册会话（未注册时回退默认通道）。
fn dispatch_elicitation_completed(
    routers: &SessionRouters,
    fallback: &mpsc::UnboundedSender<AcpEvent>,
    elicitation_id: String,
) {
    let targets: Vec<_> = routers
        .lock()
        .ok()
        .map(|map| map.values().cloned().collect())
        .unwrap_or_default();
    if targets.is_empty() {
        let _ = fallback.send(AcpEvent::ElicitationCompleted { elicitation_id });
        return;
    }
    for tx in targets {
        let _ = tx.send(AcpEvent::ElicitationCompleted {
            elicitation_id: elicitation_id.clone(),
        });
    }
}

/// 将 `ProcessExited` 广播给所有已注册会话并清空路由表（未注册时回退默认通道）。
pub(super) fn dispatch_process_exited(
    routers: &SessionRouters,
    fallback: &mpsc::UnboundedSender<AcpEvent>,
    exit_code: Option<i32>,
    stderr_tail: Option<String>,
) {
    let targets: Vec<_> = routers
        .lock()
        .ok()
        .map(|mut map| map.drain().map(|(_, tx)| tx).collect())
        .unwrap_or_default();
    if targets.is_empty() {
        let _ = fallback.send(AcpEvent::ProcessExited {
            exit_code,
            stderr_tail,
        });
        return;
    }
    for tx in targets {
        let _ = tx.send(AcpEvent::ProcessExited {
            exit_code,
            stderr_tail: stderr_tail.clone(),
        });
    }
}

fn send_routed_event(
    routers: &SessionRouters,
    fallback: &mpsc::UnboundedSender<AcpEvent>,
    session_id: &str,
    event: AcpEvent,
) -> bool {
    if let Some(tx) = routers
        .lock()
        .ok()
        .and_then(|map| map.get(session_id).cloned())
    {
        return tx.send(event).is_ok();
    }
    fallback.send(event).is_ok()
}

pub(super) fn fail_all_pending(pending: &PendingMap, reason: &str) {
    let waiters: Vec<_> = pending
        .lock()
        .ok()
        .map(|mut map| map.drain().map(|(_, tx)| tx).collect())
        .unwrap_or_default();
    for tx in waiters {
        let _ = tx.send(Err(reason.to_string()));
    }
}

pub(super) fn read_stderr_tail(tail: &SharedStderrTail) -> Option<String> {
    let buf = tail.lock().ok()?;
    if buf.is_empty() {
        return None;
    }
    Some(buf.iter().cloned().collect::<Vec<_>>().join(" | "))
}

fn handle_agent_request(
    write_tx: &SharedWriteTx,
    session_routers: &SessionRouters,
    event_tx: &mpsc::UnboundedSender<AcpEvent>,
    shutdown_rx: &watch::Receiver<bool>,
    id: Value,
    method: &str,
    params: &Value,
) {
    match method {
        "session/request_permission" => {
            let request = protocol::parse_permission_request(id.clone(), params);
            let session_id = request.session_id.clone();
            let (reply_tx, reply_rx) = oneshot::channel();
            if !send_routed_event(
                session_routers,
                event_tx,
                &session_id,
                AcpEvent::PermissionAsked {
                    request,
                    reply: reply_tx,
                },
            ) {
                if let Ok(line) = encode_permission_outcome(&id, &AcpPermissionDecision::Cancelled)
                {
                    send_shared_line(write_tx, line);
                }
                return;
            }

            let write_tx = Arc::clone(write_tx);
            let mut shutdown_rx = shutdown_rx.clone();
            tokio::spawn(async move {
                let decision = tokio::select! {
                    res = reply_rx => res.unwrap_or(AcpPermissionDecision::Cancelled),
                    _ = shutdown_rx.wait_for(|v| *v) => AcpPermissionDecision::Cancelled,
                };
                if let Ok(line) = encode_permission_outcome(&id, &decision) {
                    send_shared_line(&write_tx, line);
                }
            });
        }
        "elicitation/create" | "session/create_elicitation" => {
            let request = match elicitation::parse_elicitation_request(id.clone(), params) {
                Ok(req) => req,
                Err(msg) => {
                    if let Ok(err_line) =
                        encode_response_error(&id, -32602, &format!("Invalid params: {msg}"))
                    {
                        send_shared_line(write_tx, err_line);
                    }
                    return;
                }
            };
            let session_id = request.session_id.clone().unwrap_or_default();

            let (reply_tx, reply_rx) = oneshot::channel();
            if !send_routed_event(
                session_routers,
                event_tx,
                &session_id,
                AcpEvent::ElicitationAsked {
                    request,
                    reply: reply_tx,
                },
            ) {
                if let Ok(line) = encode_elicitation_decision(&id, &AcpElicitationDecision::Cancel)
                {
                    send_shared_line(write_tx, line);
                }
                return;
            }

            let write_tx = Arc::clone(write_tx);
            let mut shutdown_rx = shutdown_rx.clone();
            tokio::spawn(async move {
                let decision = tokio::select! {
                    res = reply_rx => res.unwrap_or(AcpElicitationDecision::Cancel),
                    _ = shutdown_rx.wait_for(|v| *v) => AcpElicitationDecision::Cancel,
                };
                if let Ok(line) = encode_elicitation_decision(&id, &decision) {
                    send_shared_line(&write_tx, line);
                }
            });
        }
        _ => {
            if let Ok(err_line) =
                encode_response_error(&id, -32601, &format!("Method not found: {method}"))
            {
                send_shared_line(write_tx, err_line);
            }
        }
    }
}

fn send_shared_line(write_tx: &SharedWriteTx, line: String) {
    if let Ok(guard) = write_tx.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(line);
    }
}

fn clip_stderr_line(line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= MAX_STDERR_LINE_CHARS {
        return trimmed.to_string();
    }
    let end = trimmed
        .char_indices()
        .nth(MAX_STDERR_LINE_CHARS)
        .map_or(trimmed.len(), |(idx, _)| idx);
    trimmed[..end].to_string()
}
