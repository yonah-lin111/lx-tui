//! OpenClaw Gateway RPC 请求发送、响应解码与断连报错分派。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use futures::SinkExt;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

use crate::openclaw::events::{OpenClawEvent, OpenClawRpcResult};
use crate::openclaw::protocol::{
    RpcError, WireFrame, first_str, parse_agents_list, parse_chat_history, parse_cron_list,
    parse_cron_runs, parse_mcp_servers_from_config, parse_mcp_servers_from_tools_catalog,
    parse_models_list, parse_session_row, parse_sessions_list, parse_skills_status,
    parse_tasks_list,
};

use super::OpenClawCommand;
use super::session::{
    BootstrapSlot, BootstrapState, DEFAULT_RPC_TIMEOUT, LONG_RPC_TIMEOUT, PendingKind, PendingRpc,
};

pub(super) async fn dispatch_rpc_command<S>(
    ws_tx: &mut S,
    seq_id: &mut u64,
    pending: &mut HashMap<String, PendingRpc>,
    cmd: OpenClawCommand,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) where
    S: futures::Sink<Message> + Unpin,
{
    match cmd {
        OpenClawCommand::SendChat {
            session_key,
            agent_id,
            message,
            attachments,
            queue_mode,
            idempotency_key,
        } => {
            let id = next_id(seq_id);
            let idem_key = idempotency_key
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| generate_idempotency_key(&id));
            let mut params = json!({
                "sessionKey": session_key,
                "message": message,
                "idempotencyKey": idem_key,
            });
            if let Some(map) = params.as_object_mut() {
                if let Some(aid) = agent_id.filter(|s| !s.trim().is_empty()) {
                    map.insert("agentId".into(), json!(aid));
                }
                if !attachments.is_empty()
                    && let Ok(val) = serde_json::to_value(&attachments)
                {
                    map.insert("attachments".into(), val);
                }
                if let Some(mode) = queue_mode.filter(|s| !s.trim().is_empty()) {
                    map.insert("queueMode".into(), json!(mode));
                }
            }
            send_tracked(
                ws_tx,
                id,
                "chat.send",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::ChatSend { session_key },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::AbortChat {
            session_key,
            run_id,
        } => {
            let mut params = json!({ "sessionKey": session_key });
            if let (Some(map), Some(rid)) = (params.as_object_mut(), run_id) {
                map.insert("runId".into(), json!(rid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "chat.abort",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::ChatAbort { session_key },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::LoadHistory {
            pane,
            session_key,
            agent_id,
            limit,
            silent,
        } => {
            let mut params = json!({
                "sessionKey": session_key,
                "limit": limit.unwrap_or(80),
                "maxBytes": 262_144
            });
            if let (Some(map), Some(aid)) = (
                params.as_object_mut(),
                agent_id.filter(|s| !s.trim().is_empty()),
            ) {
                map.insert("agentId".into(), json!(aid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "chat.history",
                Some(params),
                LONG_RPC_TIMEOUT,
                PendingKind::History {
                    pane,
                    session_key,
                    silent,
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ListSessions { pane, agent_id } => {
            let mut params = json!({
                "limit": 60,
                "includeDerivedTitles": true,
                "includeLastMessage": true
            });
            if let (Some(map), Some(aid)) = (
                params.as_object_mut(),
                agent_id.filter(|s| !s.trim().is_empty()),
            ) {
                map.insert("agentId".into(), json!(aid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.list",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::SessionsList { pane },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::CreateSession {
            pane,
            agent_id,
            attempt_id,
        } => {
            let mut params = json!({});
            if let (Some(map), Some(aid)) = (
                params.as_object_mut(),
                agent_id.filter(|s| !s.trim().is_empty()),
            ) {
                map.insert("agentId".into(), json!(aid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.create",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::SessionCreate { pane, attempt_id },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::PatchSession {
            pane,
            key,
            label,
            model,
        } => {
            let mut params = json!({ "key": key });
            if let Some(map) = params.as_object_mut() {
                if let Some(ref l) = label {
                    map.insert("label".into(), json!(l));
                }
                if let Some(ref m) = model {
                    map.insert("model".into(), json!(m));
                }
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.patch",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::SessionPatch {
                    pane,
                    key,
                    label,
                    model,
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::DeleteSession { pane, key } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.delete",
                Some(json!({ "key": key, "deleteTranscript": true })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::SessionDelete { pane, key },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ResetSession { key, agent_id } => {
            let mut params = json!({ "key": key, "reason": "reset" });
            if let (Some(map), Some(aid)) = (
                params.as_object_mut(),
                agent_id.filter(|s| !s.trim().is_empty()),
            ) {
                map.insert("agentId".into(), json!(aid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.reset",
                Some(params),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::SessionReset { key },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::CompactSession { key } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.compact",
                Some(json!({ "key": key })),
                LONG_RPC_TIMEOUT,
                PendingKind::SessionCompact { key },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::RewindSession {
            key,
            agent_id,
            entry_id,
        } => {
            let mut params = json!({ "sessionKey": key, "entryId": entry_id });
            if let (Some(map), Some(aid)) = (
                params.as_object_mut(),
                agent_id.filter(|s| !s.trim().is_empty()),
            ) {
                map.insert("agentId".into(), json!(aid));
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.rewind",
                Some(params),
                LONG_RPC_TIMEOUT,
                PendingKind::SessionRewind { key, entry_id },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ForkSession {
            pane,
            key,
            agent_id,
            entry_id,
        } => {
            let mut params = json!({ "sessionKey": key });
            if let Some(map) = params.as_object_mut() {
                if let Some(aid) = agent_id.filter(|s| !s.trim().is_empty()) {
                    map.insert("agentId".into(), json!(aid));
                }
                if let Some(eid) = entry_id.filter(|s| !s.trim().is_empty()) {
                    map.insert("entryId".into(), json!(eid));
                }
            }
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "sessions.fork",
                Some(params),
                LONG_RPC_TIMEOUT,
                PendingKind::SessionFork {
                    pane,
                    source_key: key,
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::RefreshMentionCatalog { agent_id } => {
            send_mention_catalog_rpcs(ws_tx, seq_id, pending, agent_id.as_deref()).await;
        }
        OpenClawCommand::RefreshTasksAndCron => {
            let id1 = next_id(seq_id);
            send_tracked(
                ws_tx,
                id1,
                "tasks.list",
                Some(json!({ "limit": 100 })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::TasksList,
                pending,
                event_tx,
            )
            .await;
            let id2 = next_id(seq_id);
            send_tracked(
                ws_tx,
                id2,
                "cron.list",
                Some(json!({})),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::CronList,
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::LoadCronRuns { job_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "cron.runs",
                Some(json!({ "id": job_id, "limit": 20 })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::CronRuns { job_id },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::CancelTask { task_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "tasks.cancel",
                Some(json!({ "taskId": task_id })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::TaskMutate {
                    task_id,
                    action: "cancel",
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::RetryTask { task_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "tasks.retry",
                Some(json!({ "taskIds": [task_id] })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::TaskMutate {
                    task_id,
                    action: "retry",
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::DismissTask { task_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "tasks.dismiss",
                Some(json!({ "taskIds": [task_id] })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::TaskMutate {
                    task_id,
                    action: "dismiss",
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::RunCronNow { job_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "cron.run",
                Some(json!({ "id": job_id, "mode": "force" })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::CronMutate {
                    job_id,
                    action: "run",
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ToggleCron { job_id, enabled } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "cron.update",
                Some(json!({ "id": job_id, "patch": { "enabled": enabled } })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::CronMutate {
                    job_id,
                    action: if enabled { "enable" } else { "disable" },
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::RemoveCron { job_id } => {
            let id = next_id(seq_id);
            send_tracked(
                ws_tx,
                id,
                "cron.remove",
                Some(json!({ "id": job_id })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::CronMutate {
                    job_id,
                    action: "remove",
                },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ResolveApproval { id, decision } => {
            let req_id = next_id(seq_id);
            send_tracked(
                ws_tx,
                req_id,
                "exec.approval.resolve",
                Some(json!({ "id": id, "decision": decision })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::ApprovalResolve { id },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::ResolveQuestion { id, answers } => {
            let req_id = next_id(seq_id);
            send_tracked(
                ws_tx,
                req_id,
                "question.resolve",
                Some(json!({ "id": id, "answers": answers })),
                DEFAULT_RPC_TIMEOUT,
                PendingKind::QuestionResolve { id },
                pending,
                event_tx,
            )
            .await;
        }
        OpenClawCommand::Reconfigure(_)
        | OpenClawCommand::ReconnectNow
        | OpenClawCommand::Shutdown => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_tracked<S>(
    ws_tx: &mut S,
    id: String,
    method: &'static str,
    params: Option<Value>,
    timeout: Duration,
    kind: PendingKind,
    pending: &mut HashMap<String, PendingRpc>,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) where
    S: futures::Sink<Message> + Unpin,
{
    if send_wire_req(ws_tx, &id, method, params).await.is_err() {
        let pane = pending_pane(&kind);
        let session_key = pending_session_key(&kind);
        let attempt_id = pending_attempt_id(&kind);
        let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane,
            op: method.to_string(),
            session_key,
            attempt_id,
            message: format!("Failed to send {method} request"),
        }));
        return;
    }
    pending.insert(
        id,
        PendingRpc {
            op: method,
            kind,
            sent_at: Instant::now(),
            timeout,
        },
    );
}

pub(super) async fn send_mention_catalog_rpcs<S>(
    ws_tx: &mut S,
    seq_id: &mut u64,
    pending: &mut HashMap<String, PendingRpc>,
    agent_id: Option<&str>,
) where
    S: futures::Sink<Message> + Unpin,
{
    let resolved_agent = agent_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    let agent_params = if resolved_agent.is_empty() {
        json!({})
    } else {
        json!({ "agentId": resolved_agent })
    };

    let specs = [
        (
            "skills.status",
            agent_params.clone(),
            PendingKind::SkillsStatus {
                agent_id: resolved_agent.clone(),
            },
        ),
        ("config.get", json!({}), PendingKind::ConfigGetMcp),
        (
            "tools.catalog",
            agent_params,
            PendingKind::ToolsCatalogMcp {
                agent_id: resolved_agent,
            },
        ),
    ];

    for (method, params, kind) in specs {
        let id = next_id(seq_id);
        if send_wire_req(ws_tx, &id, method, Some(params))
            .await
            .is_ok()
        {
            pending.insert(
                id,
                PendingRpc {
                    op: method,
                    kind,
                    sent_at: Instant::now(),
                    timeout: DEFAULT_RPC_TIMEOUT,
                },
            );
        } else {
            tracing::debug!(op = method, "failed to send openclaw mention catalog RPC");
        }
    }
}

pub(super) async fn send_wire_req<S>(
    ws_tx: &mut S,
    id: &str,
    method: &str,
    params: Option<Value>,
) -> Result<(), ()>
where
    S: futures::Sink<Message> + Unpin,
{
    let frame = WireFrame::Request {
        id: id.to_string(),
        method: method.to_string(),
        params,
    };
    let json = serde_json::to_string(&frame).map_err(|_| ())?;
    ws_tx.send(Message::Text(json.into())).await.map_err(|_| ())
}

pub(super) fn handle_rpc_response(
    entry: PendingRpc,
    ok: bool,
    payload: Option<&Value>,
    error: Option<RpcError>,
    bootstrap: &mut BootstrapState,
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
) {
    if !ok {
        let message = error
            .as_ref()
            .map(|e| e.message.clone())
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| format!("{} failed", entry.op));

        if let PendingKind::Bootstrap(_) = entry.kind {
            tracing::warn!(op = entry.op, %message, "openclaw bootstrap RPC failed");
            bootstrap.pending = bootstrap.pending.saturating_sub(1);
            bootstrap.maybe_emit(event_tx);
            return;
        }
        if matches!(
            entry.kind,
            PendingKind::SkillsStatus { .. }
                | PendingKind::ConfigGetMcp
                | PendingKind::ToolsCatalogMcp { .. }
        ) {
            tracing::debug!(op = entry.op, %message, "openclaw mention catalog RPC failed");
            return;
        }
        let pane = pending_pane(&entry.kind);
        let session_key = pending_session_key(&entry.kind);
        let attempt_id = pending_attempt_id(&entry.kind);
        let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
            pane,
            op: entry.op.to_string(),
            session_key,
            attempt_id,
            message,
        }));
        return;
    }

    match entry.kind {
        PendingKind::Bootstrap(slot) => {
            match slot {
                BootstrapSlot::SessionsSubscribe => {
                    bootstrap.sessions = parse_sessions_list(payload);
                }
                BootstrapSlot::Agents => {
                    bootstrap.agents = parse_agents_list(payload);
                }
                BootstrapSlot::Models => {
                    bootstrap.models = parse_models_list(payload);
                }
                BootstrapSlot::Tasks => {
                    bootstrap.tasks = parse_tasks_list(payload);
                }
                BootstrapSlot::Cron => {
                    bootstrap.cron_jobs = parse_cron_list(payload);
                }
            }
            bootstrap.pending = bootstrap.pending.saturating_sub(1);
            bootstrap.maybe_emit(event_tx);
        }
        PendingKind::SkillsStatus { agent_id } => {
            let _ = event_tx.send(OpenClawEvent::SkillsLoaded {
                agent_id,
                skills: parse_skills_status(payload),
            });
        }
        PendingKind::ConfigGetMcp => {
            let _ = event_tx.send(OpenClawEvent::McpServersLoaded {
                agent_id: None,
                from_config: true,
                servers: parse_mcp_servers_from_config(payload),
            });
        }
        PendingKind::ToolsCatalogMcp { agent_id } => {
            let _ = event_tx.send(OpenClawEvent::McpServersLoaded {
                agent_id: Some(agent_id),
                from_config: false,
                servers: parse_mcp_servers_from_tools_catalog(payload),
            });
        }
        PendingKind::SessionCreate { pane, attempt_id } => {
            let session = payload
                .and_then(|p| p.get("session").or(Some(p)))
                .and_then(parse_session_row);
            let key = session
                .as_ref()
                .map(|s| s.key.clone())
                .or_else(|| payload.and_then(|p| first_str(p, &["key", "sessionKey"])))
                .unwrap_or_default();
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionCreated {
                    pane,
                    key,
                    session,
                    attempt_id,
                },
            ));
        }
        PendingKind::SessionsList { pane } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionsListed {
                    pane,
                    sessions: parse_sessions_list(payload),
                },
            ));
        }
        PendingKind::History {
            pane,
            session_key,
            silent,
        } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::HistoryLoaded {
                pane,
                silent,
                page: parse_chat_history(&session_key, payload),
            }));
        }
        PendingKind::SessionPatch {
            pane: _,
            key,
            label,
            model,
        } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionPatched { key, label, model },
            ));
        }
        PendingKind::SessionDelete { pane: _, key } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionDeleted { key },
            ));
        }
        PendingKind::SessionReset { key } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::SessionReset {
                key,
            }));
        }
        PendingKind::SessionCompact { key } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionCompacted { key },
            ));
        }
        PendingKind::SessionRewind { key, entry_id } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::SessionRewound { key, entry_id },
            ));
        }
        PendingKind::SessionFork { pane, source_key } => {
            let new_key = payload
                .and_then(|p| {
                    first_str(p, &["key", "sessionKey", "forkedSessionKey"]).or_else(|| {
                        p.get("session")
                            .and_then(|s| first_str(s, &["key", "sessionKey"]))
                    })
                })
                .unwrap_or_default();
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::SessionForked {
                pane,
                source_key,
                new_key,
            }));
        }
        PendingKind::ChatSend { session_key } => {
            let run_id = payload.and_then(|p| first_str(p, &["runId", "id"]));
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::SendAccepted {
                session_key,
                run_id,
            }));
        }
        PendingKind::ChatAbort { session_key } => {
            let run_id = payload.and_then(|p| first_str(p, &["runId", "id"]));
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::Aborted {
                session_key,
                run_id,
            }));
        }
        PendingKind::TasksList => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::TasksLoaded {
                tasks: parse_tasks_list(payload),
            }));
        }
        PendingKind::CronList => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::CronJobsLoaded {
                    jobs: parse_cron_list(payload),
                },
            ));
        }
        PendingKind::CronRuns { job_id } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::CronRunsLoaded {
                    job_id,
                    runs: parse_cron_runs(payload),
                },
            ));
        }
        PendingKind::TaskMutate { task_id, action } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::TaskMutated {
                task_id,
                action: action.to_string(),
            }));
        }
        PendingKind::CronMutate { job_id, action } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::CronMutated {
                job_id,
                action: action.to_string(),
            }));
        }
        PendingKind::ApprovalResolve { id } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::ApprovalResolved { id },
            ));
        }
        PendingKind::QuestionResolve { id } => {
            let _ = event_tx.send(OpenClawEvent::RpcResult(
                OpenClawRpcResult::QuestionResolved { id },
            ));
        }
    }
}

pub(super) fn emit_disconnected_rpc_error(
    event_tx: &mpsc::UnboundedSender<OpenClawEvent>,
    cmd: OpenClawCommand,
) {
    let (op, pane, session_key, attempt_id) = match cmd {
        OpenClawCommand::SendChat { session_key, .. } => {
            ("chat.send", None, Some(session_key), None)
        }
        OpenClawCommand::AbortChat { session_key, .. } => {
            ("chat.abort", None, Some(session_key), None)
        }
        OpenClawCommand::LoadHistory {
            pane, session_key, ..
        } => ("chat.history", pane, Some(session_key), None),
        OpenClawCommand::ListSessions { pane, .. } => ("sessions.list", pane, None, None),
        OpenClawCommand::CreateSession {
            pane, attempt_id, ..
        } => ("sessions.create", pane, None, Some(attempt_id)),
        OpenClawCommand::PatchSession { pane, key, .. } => {
            ("sessions.patch", pane, Some(key), None)
        }
        OpenClawCommand::DeleteSession { pane, key } => ("sessions.delete", pane, Some(key), None),
        OpenClawCommand::ResetSession { key, .. } => ("sessions.reset", None, Some(key), None),
        OpenClawCommand::CompactSession { key } => ("sessions.compact", None, Some(key), None),
        OpenClawCommand::RewindSession { key, .. } => ("sessions.rewind", None, Some(key), None),
        OpenClawCommand::ForkSession { pane, key, .. } => ("sessions.fork", pane, Some(key), None),
        OpenClawCommand::RefreshTasksAndCron => ("tasks.list", None, None, None),
        OpenClawCommand::LoadCronRuns { .. } => ("cron.runs", None, None, None),
        OpenClawCommand::CancelTask { .. } => ("tasks.cancel", None, None, None),
        OpenClawCommand::RetryTask { .. } => ("tasks.retry", None, None, None),
        OpenClawCommand::DismissTask { .. } => ("tasks.dismiss", None, None, None),
        OpenClawCommand::RunCronNow { .. } => ("cron.run", None, None, None),
        OpenClawCommand::ToggleCron { .. } => ("cron.update", None, None, None),
        OpenClawCommand::RemoveCron { .. } => ("cron.remove", None, None, None),
        OpenClawCommand::ResolveApproval { .. } => ("exec.approval.resolve", None, None, None),
        OpenClawCommand::ResolveQuestion { .. } => ("question.resolve", None, None, None),
        OpenClawCommand::RefreshMentionCatalog { .. }
        | OpenClawCommand::Reconfigure(_)
        | OpenClawCommand::ReconnectNow
        | OpenClawCommand::Shutdown => return,
    };
    let _ = event_tx.send(OpenClawEvent::RpcResult(OpenClawRpcResult::RpcFailed {
        pane,
        op: op.to_string(),
        session_key,
        attempt_id,
        message: "Not connected to OpenClaw Gateway".to_string(),
    }));
}

pub(super) fn pending_pane(kind: &PendingKind) -> Option<crate::tiling::PaneId> {
    match kind {
        PendingKind::SessionCreate { pane, .. }
        | PendingKind::SessionsList { pane }
        | PendingKind::History { pane, .. }
        | PendingKind::SessionFork { pane, .. }
        | PendingKind::SessionPatch { pane, .. }
        | PendingKind::SessionDelete { pane, .. } => *pane,
        _ => None,
    }
}

pub(super) fn pending_attempt_id(kind: &PendingKind) -> Option<u64> {
    match kind {
        PendingKind::SessionCreate { attempt_id, .. } => Some(*attempt_id),
        _ => None,
    }
}

pub(super) fn pending_session_key(kind: &PendingKind) -> Option<String> {
    match kind {
        PendingKind::History { session_key, .. }
        | PendingKind::ChatSend { session_key }
        | PendingKind::ChatAbort { session_key } => Some(session_key.clone()),
        PendingKind::SessionPatch { pane: _, key, .. }
        | PendingKind::SessionDelete { pane: _, key }
        | PendingKind::SessionReset { key }
        | PendingKind::SessionCompact { key }
        | PendingKind::SessionRewind { key, .. } => Some(key.clone()),
        PendingKind::SessionFork { source_key, .. } => Some(source_key.clone()),
        _ => None,
    }
}

pub(super) fn next_id(seq_id: &mut u64) -> String {
    let id = *seq_id;
    *seq_id = seq_id.saturating_add(1);
    format!("lx-{id}")
}

fn generate_idempotency_key(rpc_id: &str) -> String {
    let mut rnd = [0u8; 8];
    let _ = crate::platform::fill_random_bytes(&mut rnd);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{rpc_id}-{nanos:x}-{:016x}", u64::from_le_bytes(rnd))
}
