//! OpenClaw 活跃 WS 会话事件循环：Bootstrap 预热、心跳保活与超时清理。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use serde_json::json;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::config::openclaw::OpenClawSettings;
use crate::openclaw::events::{OpenClawEvent, OpenClawRpcResult, parse_gateway_event};
use crate::openclaw::protocol::{
    GatewayPolicy, OpenClawAgentInfo, OpenClawCronJob, OpenClawDisconnectReason, OpenClawModelInfo,
    OpenClawSessionRow, OpenClawTaskRow, WireFrame,
};

use super::rpc::{
    dispatch_rpc_command, handle_rpc_response, next_id, pending_attempt_id, pending_pane,
    pending_session_key, send_mention_catalog_rpcs, send_wire_req,
};
use super::{OpenClawCommand, OpenClawWsStream};

pub(super) const DEFAULT_RPC_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const LONG_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const WS_CLOSE_TIMEOUT: Duration = Duration::from_millis(500);

pub(super) enum SessionExit {
    ReconnectImmediate,
    Disconnected(OpenClawDisconnectReason),
    Shutdown,
}

pub(super) struct PendingRpc {
    pub op: &'static str,
    pub kind: PendingKind,
    pub sent_at: Instant,
    pub timeout: Duration,
}

pub(super) enum PendingKind {
    Bootstrap(BootstrapSlot),
    SkillsStatus {
        agent_id: String,
    },
    ConfigGetMcp,
    ToolsCatalogMcp {
        agent_id: String,
    },
    SessionCreate {
        pane: Option<crate::tiling::PaneId>,
        attempt_id: u64,
    },
    SessionsList {
        pane: Option<crate::tiling::PaneId>,
    },
    History {
        pane: Option<crate::tiling::PaneId>,
        session_key: String,
        silent: bool,
    },
    SessionPatch {
        pane: Option<crate::tiling::PaneId>,
        key: String,
        label: Option<String>,
        model: Option<String>,
    },
    SessionDelete {
        pane: Option<crate::tiling::PaneId>,
        key: String,
    },
    SessionReset {
        key: String,
    },
    SessionCompact {
        key: String,
    },
    SessionRewind {
        key: String,
        entry_id: String,
    },
    SessionFork {
        pane: Option<crate::tiling::PaneId>,
        source_key: String,
    },
    ChatSend {
        session_key: String,
    },
    ChatAbort {
        session_key: String,
    },
    TasksList,
    CronList,
    CronRuns {
        job_id: String,
    },
    TaskMutate {
        task_id: String,
        action: &'static str,
    },
    CronMutate {
        job_id: String,
        action: &'static str,
    },
    ApprovalResolve {
        id: String,
    },
    QuestionResolve {
        id: String,
    },
}

#[derive(Debug, Clone, Copy)]
pub(super) enum BootstrapSlot {
    SessionsSubscribe,
    Agents,
    Models,
    Tasks,
    Cron,
}

#[derive(Default)]
pub(super) struct BootstrapState {
    pub pending: usize,
    pub emitted: bool,
    pub agents: Vec<OpenClawAgentInfo>,
    pub models: Vec<OpenClawModelInfo>,
    pub sessions: Vec<OpenClawSessionRow>,
    pub tasks: Vec<OpenClawTaskRow>,
    pub cron_jobs: Vec<OpenClawCronJob>,
}

impl BootstrapState {
    pub(super) fn maybe_emit(&mut self, event_tx: &mpsc::UnboundedSender<OpenClawEvent>) {
        if !self.emitted && self.pending == 0 {
            self.emitted = true;
            let _ = event_tx.send(OpenClawEvent::CatalogLoaded {
                agents: std::mem::take(&mut self.agents),
                models: std::mem::take(&mut self.models),
                sessions: std::mem::take(&mut self.sessions),
                tasks: std::mem::take(&mut self.tasks),
                cron_jobs: std::mem::take(&mut self.cron_jobs),
            });
        }
    }
}

pub(super) async fn run_active_session(
    ws: OpenClawWsStream,
    settings: &mut OpenClawSettings,
    policy: &GatewayPolicy,
    cmd_rx: &mut mpsc::UnboundedReceiver<OpenClawCommand>,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) -> SessionExit {
    let (mut ws_tx, mut ws_rx) = ws.split();
    let mut seq_id: u64 = 1;
    let mut pending: HashMap<String, PendingRpc> = HashMap::new();
    let mut bootstrap = BootstrapState::default();
    let mut last_rx = Instant::now();
    let mut last_tx = Instant::now();

    send_bootstrap_rpcs(
        &mut ws_tx,
        &mut seq_id,
        &mut pending,
        &mut bootstrap,
        settings,
    )
    .await;

    let tick_ms = policy.tick_interval_ms.max(1_000);
    let stall_timeout = Duration::from_millis(tick_ms.saturating_mul(5) / 2);
    let ping_interval = Duration::from_millis(tick_ms);
    let mut ticker = tokio::time::interval(Duration::from_secs(1));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            frame = ws_rx.next() => {
                match frame {
                    Some(Ok(Message::Text(text))) => {
                        last_rx = Instant::now();
                        handle_incoming_text(&text, &mut pending, &mut bootstrap, event_tx);
                    }
                    Some(Ok(Message::Ping(data))) => {
                        last_rx = Instant::now();
                        let _ = ws_tx.send(Message::Pong(data)).await;
                        last_tx = Instant::now();
                    }
                    Some(Ok(Message::Pong(_))) | Some(Ok(Message::Binary(_))) => {
                        last_rx = Instant::now();
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let detail = frame
                            .map(|f| f.reason.to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| "Gateway closed connection".to_string());
                        drain_pending_on_exit(&mut pending, event_tx, &detail);
                        return SessionExit::Disconnected(OpenClawDisconnectReason::NetworkError { detail });
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => {
                        let detail = error.to_string();
                        drain_pending_on_exit(&mut pending, event_tx, &detail);
                        return SessionExit::Disconnected(OpenClawDisconnectReason::NetworkError {
                            detail,
                        });
                    }
                    None => {
                        let detail = "Gateway stream ended".to_string();
                        drain_pending_on_exit(&mut pending, event_tx, &detail);
                        return SessionExit::Disconnected(OpenClawDisconnectReason::NetworkError {
                            detail,
                        });
                    }
                }
            }
            cmd = cmd_rx.recv() => {
                let Some(cmd) = cmd else {
                    let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws_tx.close()).await;
                    return SessionExit::Shutdown;
                };
                match cmd {
                    OpenClawCommand::Reconfigure(next) => {
                        *settings = next;
                        drain_pending_on_exit(&mut pending, event_tx, "OpenClaw client reconfigured");
                        let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws_tx.close()).await;
                        return SessionExit::ReconnectImmediate;
                    }
                    OpenClawCommand::ReconnectNow => {
                        drain_pending_on_exit(&mut pending, event_tx, "Reconnecting to Gateway");
                        let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws_tx.close()).await;
                        return SessionExit::ReconnectImmediate;
                    }
                    OpenClawCommand::Shutdown => {
                        let _ = tokio::time::timeout(WS_CLOSE_TIMEOUT, ws_tx.close()).await;
                        return SessionExit::Shutdown;
                    }
                    rpc_cmd => {
                        last_tx = Instant::now();
                        dispatch_rpc_command(
                            &mut ws_tx,
                            &mut seq_id,
                            &mut pending,
                            rpc_cmd,
                            event_tx,
                        )
                        .await;
                    }
                }
            }
            _ = ticker.tick() => {
                let now = Instant::now();
                if now.duration_since(last_rx) > stall_timeout {
                    tracing::warn!("openclaw gateway heartbeat stalled; reconnecting");
                    let detail = "Gateway heartbeat timed out".to_string();
                    drain_pending_on_exit(&mut pending, event_tx, &detail);
                    return SessionExit::Disconnected(OpenClawDisconnectReason::NetworkError {
                        detail,
                    });
                }
                if now.duration_since(last_tx) >= ping_interval {
                    if ws_tx.send(Message::Ping(Vec::new().into())).await.is_err() {
                        let detail = "Failed to send WebSocket ping".to_string();
                        drain_pending_on_exit(&mut pending, event_tx, &detail);
                        return SessionExit::Disconnected(OpenClawDisconnectReason::NetworkError {
                            detail,
                        });
                    }
                    last_tx = now;
                }
                expire_pending_rpcs(now, &mut pending, &mut bootstrap, event_tx);
            }
        }
    }
}

async fn send_bootstrap_rpcs<S>(
    ws_tx: &mut S,
    seq_id: &mut u64,
    pending: &mut HashMap<String, PendingRpc>,
    bootstrap: &mut BootstrapState,
    settings: &OpenClawSettings,
) where
    S: futures::Sink<Message> + Unpin,
{
    let specs = [
        (
            "sessions.subscribe",
            json!({
                "limit": 60,
                "includeDerivedTitles": true,
                "includeLastMessage": true
            }),
            BootstrapSlot::SessionsSubscribe,
        ),
        ("agents.list", json!({}), BootstrapSlot::Agents),
        (
            "models.list",
            json!({ "view": "configured" }),
            BootstrapSlot::Models,
        ),
        ("tasks.list", json!({ "limit": 100 }), BootstrapSlot::Tasks),
        ("cron.list", json!({}), BootstrapSlot::Cron),
    ];

    for (method, params, slot) in specs {
        let id = next_id(seq_id);
        if send_wire_req(ws_tx, &id, method, Some(params))
            .await
            .is_ok()
        {
            bootstrap.pending += 1;
            pending.insert(
                id,
                PendingRpc {
                    op: method,
                    kind: PendingKind::Bootstrap(slot),
                    sent_at: Instant::now(),
                    timeout: DEFAULT_RPC_TIMEOUT,
                },
            );
        }
    }

    // 异步拉取 Skills 与 MCP 引用目录，不阻塞 Bootstrap CatalogLoaded 完成
    send_mention_catalog_rpcs(ws_tx, seq_id, pending, Some(&settings.default_agent)).await;
}

fn handle_incoming_text(
    text: &str,
    pending: &mut HashMap<String, PendingRpc>,
    bootstrap: &mut BootstrapState,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) {
    let Ok(frame) = serde_json::from_str::<WireFrame>(text) else {
        tracing::debug!("ignoring unparseable openclaw frame");
        return;
    };
    match frame {
        WireFrame::Event { event, payload, .. } => {
            if let Some(ev) = parse_gateway_event(&event, payload.as_ref()) {
                let _ = event_tx.send(ev);
            }
        }
        WireFrame::Response {
            id,
            ok,
            payload,
            error,
        } => {
            let Some(entry) = pending.remove(&id) else {
                return;
            };
            handle_rpc_response(entry, ok, payload.as_ref(), error, bootstrap, event_tx);
        }
        WireFrame::Request { .. } => {}
    }
}

fn expire_pending_rpcs(
    now: Instant,
    pending: &mut HashMap<String, PendingRpc>,
    bootstrap: &mut BootstrapState,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) {
    let expired_ids: Vec<String> = pending
        .iter()
        .filter(|(_, entry)| now.duration_since(entry.sent_at) >= entry.timeout)
        .map(|(id, _)| id.clone())
        .collect();

    for id in expired_ids {
        if let Some(entry) = pending.remove(&id) {
            if let PendingKind::Bootstrap(_) = entry.kind {
                tracing::warn!(op = entry.op, "openclaw bootstrap RPC timed out");
                bootstrap.pending = bootstrap.pending.saturating_sub(1);
                bootstrap.maybe_emit(event_tx);
                continue;
            }
            if matches!(
                entry.kind,
                PendingKind::SkillsStatus { .. }
                    | PendingKind::ConfigGetMcp
                    | PendingKind::ToolsCatalogMcp { .. }
            ) {
                tracing::debug!(op = entry.op, "openclaw mention catalog RPC timed out");
                continue;
            }
            let pane = pending_pane(&entry.kind);
            let session_key = pending_session_key(&entry.kind);
            let attempt_id = pending_attempt_id(&entry.kind);
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
                pane,
                op: entry.op.to_string(),
                session_key,
                attempt_id,
                message: format!("{} timed out", entry.op),
            }));
        }
    }
}

/// 会话退出或重连前排空在途 RPC，避免上层窗格永久卡在加载/提交状态。
fn drain_pending_on_exit(
    pending: &mut HashMap<String, PendingRpc>,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
    reason: &str,
) {
    for (_, entry) in pending.drain() {
        if matches!(
            entry.kind,
            PendingKind::Bootstrap(_)
                | PendingKind::SkillsStatus { .. }
                | PendingKind::ConfigGetMcp
                | PendingKind::ToolsCatalogMcp { .. }
        ) {
            continue;
        }
        let pane = pending_pane(&entry.kind);
        let session_key = pending_session_key(&entry.kind);
        let attempt_id = pending_attempt_id(&entry.kind);
        let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane,
            op: entry.op.to_string(),
            session_key,
            attempt_id,
            message: format!("{} aborted: {reason}", entry.op),
        }));
    }
}
