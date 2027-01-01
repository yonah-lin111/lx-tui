//! 事件循环与本地共享 Daemon 的桥接层：管理后台 SSE 订阅与 Native/Hybrid 轮次 RPC 路由。

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};

use tokio::sync::{Notify, mpsc, watch};

use crate::app::effects::Effect;
use crate::app::state::{AppState, LxEntry};
use crate::daemon::{
    AttentionReply, ClientTurnEnv, DaemonClient, DaemonClientEvent, StartTurnRequest,
    capture_sanitized_client_env, spawn_sse_subscriber,
};
use crate::db::service::Persistence;
use crate::tiling::PaneId;

use super::AppEvent;

/// 按会话串行化的 steer HTTP 操作项。
#[derive(Debug, Clone, PartialEq, Eq)]
enum SteerOp {
    Submit {
        pane: PaneId,
        session_id: String,
        steer_id: String,
        text: String,
    },
    Cancel {
        pane: PaneId,
        session_id: String,
        steer_id: String,
        recalled_text: String,
    },
}

/// 将新 steer 操作压入待发队列：若 `Cancel(id)` 遇到尚未发出的同 `id` `Submit(id)`，
/// 直接本地成对消解并返回 `false`（无需任何 HTTP 往返，杜绝快速 Enter -> Esc 竞态 409）。
fn enqueue_and_coalesce_steer_op(pending: &mut VecDeque<SteerOp>, op: SteerOp) -> bool {
    if let SteerOp::Cancel { ref steer_id, .. } = op
        && let Some(pos) = pending.iter().rposition(
            |existing| matches!(existing, SteerOp::Submit { steer_id: id, .. } if id == steer_id),
        )
    {
        pending.remove(pos);
        return false;
    }
    pending.push_back(op);
    true
}

/// 单个会话的串行 steer 队列句柄（短同步锁保护，严禁跨 `.await` 持有）。
struct SessionSteerQueue {
    pending: StdMutex<VecDeque<SteerOp>>,
    notify: Notify,
}

impl SessionSteerQueue {
    fn new() -> Self {
        Self {
            pending: StdMutex::new(VecDeque::new()),
            notify: Notify::new(),
        }
    }

    fn push(&self, op: SteerOp) -> bool {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        enqueue_and_coalesce_steer_op(&mut pending, op)
    }

    fn pop(&self) -> Option<SteerOp> {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pending.pop_front()
    }

    fn is_empty(&self) -> bool {
        self.pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }
}

/// TUI 进程持有的 Daemon 连接桥；Drop 时仅停止本客户端 SSE 订阅，绝不停止后台 Daemon。
pub(crate) struct DaemonBridge {
    client: Option<DaemonClient>,
    stop_tx: Option<watch::Sender<bool>>,
    /// 按 `session_id` 索引的串行 steer 发送队列，保证 `Submit` 与 `Cancel` 严格 FIFO 顺序执行。
    steer_queues: Arc<StdMutex<HashMap<String, Arc<SessionSteerQueue>>>>,
}

impl DaemonBridge {
    /// 按持久化服务实际打开的 `db_path` 启动后台 SSE 订阅（无盘测试模式降级为停用）。
    pub fn start(db_path: Option<PathBuf>, sender: mpsc::UnboundedSender<AppEvent>) -> Self {
        let steer_queues = Arc::new(StdMutex::new(HashMap::new()));
        let Some(path) = db_path else {
            return Self {
                client: None,
                stop_tx: None,
                steer_queues,
            };
        };
        let Ok(client) = DaemonClient::new(path) else {
            return Self {
                client: None,
                stop_tx: None,
                steer_queues,
            };
        };
        let (sub_tx, mut sub_rx) = mpsc::unbounded_channel::<DaemonClientEvent>();
        let (stop_tx, stop_rx) = watch::channel(false);
        let _sse_handle = spawn_sse_subscriber(client.clone(), sub_tx, stop_rx);
        tokio::spawn(async move {
            while let Some(ev) = sub_rx.recv().await {
                if sender.send(AppEvent::Daemon(ev)).is_err() {
                    break;
                }
            }
        });
        Self {
            client: Some(client),
            stop_tx: Some(stop_tx),
            steer_queues,
        }
    }

    /// 将 steer RPC 操作投入对应会话的串行队列；若尚无活跃 worker 则拉起唯一有序 worker。
    fn enqueue_steer_op(
        &self,
        client: DaemonClient,
        sender: mpsc::UnboundedSender<AppEvent>,
        session_id: String,
        op: SteerOp,
    ) {
        let (queue, spawned) = {
            let mut map = self
                .steer_queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(existing) = map.get(&session_id) {
                let queued = existing.push(op);
                (queued.then(|| Arc::clone(existing)), false)
            } else {
                let queue = Arc::new(SessionSteerQueue::new());
                let queued = queue.push(op);
                if queued {
                    map.insert(session_id.clone(), Arc::clone(&queue));
                    (Some(queue), true)
                } else {
                    (None, false)
                }
            }
        };
        let Some(queue) = queue else {
            return;
        };
        if spawned {
            let queues = Arc::clone(&self.steer_queues);
            tokio::spawn(async move {
                run_steer_worker(queue, queues, session_id, move |op| {
                    let client = client.clone();
                    let tx = sender.clone();
                    async move { execute_daemon_steer_op(&client, &tx, op).await }
                })
                .await;
            });
        } else {
            queue.notify.notify_one();
        }
    }

    /// 是否已启用共享 Daemon 客户端桥接。
    pub fn is_enabled(&self) -> bool {
        self.client.is_some()
    }

    /// 泵送归属 Daemon 的效应（必须在 `chat::guard_begin_turns` 与 `persistence.pump` 之前调用）：
    /// - 本地 Native/Hybrid 的 `BeginChatTurn`（无附件）交由共享 Daemon 统一执行并经 SSE 广播到所有终端；
    /// - 对 Daemon 托管中的会话，`CancelChatStream` / `AnswerApproval` / `AnswerAsk` 经 REST 转发；
    /// - `ToggleChatSessionFavorite` 与 `RequestDaemonSessionSnapshot` 经 REST 执行。
    pub fn pump_effects(
        &self,
        state: &mut AppState,
        persistence: &Persistence,
        sender: &mpsc::UnboundedSender<AppEvent>,
    ) -> bool {
        let has_client = self.client.is_some();
        let mut daemon_effects = Vec::new();
        let mut remaining = Vec::with_capacity(state.effects.len());
        for eff in std::mem::take(&mut state.effects) {
            let take = match &eff {
                Effect::ToggleChatSessionFavorite { .. }
                | Effect::RequestDaemonSessionSnapshot { .. }
                | Effect::NotifyDaemonWorkModeSync { .. } => true,
                Effect::BeginChatTurn { pane, .. } => {
                    has_client
                        && state.pane_anywhere(*pane).is_some_and(|p| {
                            matches!(p.lx.entry, LxEntry::Native | LxEntry::Hybrid)
                        })
                }
                Effect::CancelDaemonTurnForTakeBack { .. } => has_client,
                Effect::CancelChatStream { key }
                | Effect::AnswerApproval { key, .. }
                | Effect::AnswerAsk { key, .. }
                | Effect::CancelExternalAsk { key, .. } => {
                    has_client && state.daemon.active_sessions.contains_key(&key.session)
                }
                Effect::AnswerAsyncAsk { pane, .. } => {
                    has_client
                        && state.daemon.connected
                        && state.pane_anywhere(*pane).is_some_and(|p| {
                            matches!(p.lx.entry, LxEntry::Native | LxEntry::Hybrid)
                                && p.lx.chat.session_id.is_some()
                        })
                }
                Effect::DismissAsyncAsk {
                    pane, session_id, ..
                } => {
                    has_client
                        && state.daemon.connected
                        && (session_id.is_some()
                            || state.pane_anywhere(*pane).is_some_and(|p| {
                                matches!(p.lx.entry, LxEntry::Native | LxEntry::Hybrid)
                                    && p.lx.chat.session_id.is_some()
                            }))
                }
                Effect::RequeueAsyncAsk { .. } => has_client && state.daemon.connected,
                Effect::SubmitDaemonSteer { .. } | Effect::CancelDaemonSteer { .. } => has_client,
                Effect::StopExternalAgents { .. }
                | Effect::CancelExternalAgents { .. }
                | Effect::StopSubagentsByUser { .. } => has_client && state.daemon.connected,
                Effect::RenameChatSession { session_id, .. }
                | Effect::DeleteChatSession { session_id, .. } => {
                    has_client
                        && state.daemon.connected
                        && !crate::app::state::is_openclaw_session(session_id)
                        && !crate::event::chat::web::is_ai_web_session(session_id)
                }
                _ => false,
            };
            if take {
                daemon_effects.push(eff);
            } else {
                // 进程停止与 `Ctrl+B` 后台化在本地 `!cmd` 与 Daemon `exec_command` 两边都可能存在：
                // 保留本地执行的同时镜像一份到 Daemon，避免只停到空壳进程管理器。
                if has_client
                    && state.daemon.connected
                    && let Some(client) = self.client.clone()
                {
                    if let Effect::ListSessionProcesses { pane } = &eff
                        && let Some(p) = state.pane_anywhere(*pane)
                        && let Some(session_id) = p.lx.chat.session_id.clone()
                    {
                        let active =
                            p.lx.task
                                .as_ref()
                                .and_then(|page| page.selected().map(|proc| proc.session_id));
                        let pane = *pane;
                        let tx = sender.clone();
                        let list_client = client.clone();
                        tokio::spawn(async move {
                            if let Ok(response) = list_client
                                .list_session_processes(&session_id, active)
                                .await
                            {
                                let _ = tx.send(AppEvent::Daemon(
                                    DaemonClientEvent::SessionProcessesLoaded {
                                        pane,
                                        session_id,
                                        response,
                                    },
                                ));
                            }
                        });
                    }
                    let mirrored = match &eff {
                            Effect::StopSessionProcess {
                                pane,
                                process_session_id,
                            } => state
                                .pane_anywhere(*pane)
                                .and_then(|p| p.lx.chat.session_id.clone())
                                .map(|sid| {
                                    (
                                        sid,
                                        crate::daemon::protocol::BackgroundControlRequest::StopProcess {
                                            process_session_id: *process_session_id,
                                        },
                                    )
                                }),
                            Effect::StopAllSessionProcesses { pane } => state
                                .pane_anywhere(*pane)
                                .and_then(|p| p.lx.chat.session_id.clone())
                                .map(|sid| {
                                    (
                                        sid,
                                        crate::daemon::protocol::BackgroundControlRequest::StopAllProcesses,
                                    )
                                }),
                            Effect::BackgroundRunningShell { pane } => state
                                .pane_anywhere(*pane)
                                .and_then(|p| p.lx.chat.session_id.clone())
                                .map(|sid| {
                                    (
                                        sid,
                                        crate::daemon::protocol::BackgroundControlRequest::BackgroundRunningShell,
                                    )
                                }),
                            _ => None,
                        };
                    if let Some((session_id, req)) = mirrored {
                        tokio::spawn(async move {
                            if let Err(err) = client.control_background(&session_id, req).await {
                                tracing::warn!(%err, session = %session_id, "daemon control_background failed");
                            }
                        });
                    }
                }
                remaining.push(eff);
            }
        }
        state.effects = remaining;
        if daemon_effects.is_empty() {
            return false;
        }
        let mut changed = false;
        for eff in daemon_effects {
            match eff {
                Effect::BeginChatTurn {
                    pane,
                    generation,
                    workspace,
                    session_id,
                    draft,
                    attachments,
                    model,
                    is_prompt_turn,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let Some((entry_mode, sandbox_allow_all, cwd, work_mode)) = state
                        .pane_anywhere(pane)
                        .filter(|p| {
                            session_id
                                .as_deref()
                                .is_none_or(|sid| p.lx.chat.session_id.as_deref() == Some(sid))
                        })
                        .map(|p| {
                            let mode = if p.lx.entry.is_hybrid() {
                                "hybrid".to_string()
                            } else {
                                "native".to_string()
                            };
                            let cwd = state
                                .session_cwd_for_pane(pane)
                                .unwrap_or_else(|| workspace.clone());
                            (mode, p.lx.sandbox_allow_all, cwd, p.lx.work_mode)
                        })
                    else {
                        let _ =
                            sender.send(AppEvent::Daemon(DaemonClientEvent::TurnSubmitFailed {
                                pane,
                                local_generation: generation,
                                error: "source pane unavailable or session binding changed".into(),
                            }));
                        changed = true;
                        continue;
                    };
                    let superseded_build_review_title = state
                        .pane_mut_anywhere(pane)
                        .and_then(|p| p.lx.superseded_build_review_title.take());
                    let cd_project_cwd = if session_id.is_none() {
                        state
                            .cd_project_cwd_for_pane(pane)
                            .map(|p| p.to_string_lossy().into_owned())
                    } else {
                        None
                    };
                    let req = StartTurnRequest {
                        prompt: draft,
                        model: Some(crate::config::ai::ModelSelection {
                            provider: model.provider,
                            model: model.model,
                            variant: model.variant,
                        }),
                        env: ClientTurnEnv {
                            workspace,
                            cwd,
                            entry_mode,
                            sandbox_mode: "default".into(),
                            sandbox_allow_all,
                            work_mode,
                            env_vars: capture_sanitized_client_env(),
                        },
                        attachments,
                        subagent_report_json: None,
                        superseded_build_review_title,
                        is_prompt_turn: Some(is_prompt_turn),
                        cd_project_cwd,
                    };
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        match client.start_turn(session_id.as_deref(), &req).await {
                            Ok(resp) => {
                                let _ =
                                    tx.send(AppEvent::Daemon(DaemonClientEvent::TurnSubmitted {
                                        pane,
                                        local_generation: generation,
                                        session_id: resp.session_id,
                                        daemon_generation: resp.generation,
                                        user_message_id: resp.user_message_id,
                                        user_text: resp.user_text,
                                        user_attachments: resp.user_attachments,
                                        assistant_message_id: resp.assistant_message_id,
                                        assistant_sequence: resp.assistant_sequence,
                                        title: resp.title,
                                        record_history: resp.record_history,
                                        turn_context: resp.turn_context,
                                        model_switch: resp.model_switch.map(Box::new),
                                    }));
                            }
                            Err(error) => {
                                tracing::warn!(%error, "daemon start_turn failed");
                                let _ = tx.send(AppEvent::Daemon(
                                    DaemonClientEvent::TurnSubmitFailed {
                                        pane,
                                        local_generation: generation,
                                        error,
                                    },
                                ));
                            }
                        }
                    });
                }
                Effect::CancelDaemonTurnForTakeBack {
                    pane,
                    session_id,
                    expected_generation,
                    expected_assistant_message_id,
                } => {
                    let Some(client) = self.client.clone() else {
                        let _ = sender.send(super::app_event::AppEvent::Daemon(
                            DaemonClientEvent::TakeBackCancelAck {
                                pane,
                                session_id,
                                expected_generation,
                                accepted: false,
                            },
                        ));
                        continue;
                    };
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        let accepted = match client
                            .cancel_session_if_matches(
                                &session_id,
                                expected_generation,
                                &expected_assistant_message_id,
                            )
                            .await
                        {
                            Ok(ok) => ok,
                            Err(err) => {
                                tracing::warn!(
                                    %err,
                                    session = %session_id,
                                    "daemon cancel_session_if_matches failed"
                                );
                                false
                            }
                        };
                        let _ = tx.send(super::app_event::AppEvent::Daemon(
                            DaemonClientEvent::TakeBackCancelAck {
                                pane,
                                session_id,
                                expected_generation,
                                accepted,
                            },
                        ));
                    });
                }
                Effect::CancelChatStream { key } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let sid = key.session;
                    tokio::spawn(async move {
                        if let Err(err) = client.cancel_session(&sid).await {
                            tracing::warn!(%err, session = %sid, "daemon cancel_session failed");
                        }
                    });
                }
                Effect::SubmitDaemonSteer {
                    pane,
                    session_id,
                    steer_id,
                    text,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    self.enqueue_steer_op(
                        client,
                        sender.clone(),
                        session_id.clone(),
                        SteerOp::Submit {
                            pane,
                            session_id,
                            steer_id,
                            text,
                        },
                    );
                }
                Effect::CancelDaemonSteer {
                    pane,
                    session_id,
                    steer_id,
                    recalled_text,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    self.enqueue_steer_op(
                        client,
                        sender.clone(),
                        session_id.clone(),
                        SteerOp::Cancel {
                            pane,
                            session_id,
                            steer_id,
                            recalled_text,
                        },
                    );
                }
                Effect::StopExternalAgents {
                    session_id,
                    agent_id,
                    ..
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        let req = crate::daemon::protocol::BackgroundControlRequest::StopExternal {
                            agent_id,
                        };
                        if let Err(err) = client.control_background(&session_id, req).await {
                            tracing::warn!(%err, session = %session_id, "daemon stop_external failed");
                        }
                    });
                }
                Effect::CancelExternalAgents {
                    session_id,
                    agent_id,
                    ..
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        let req =
                            crate::daemon::protocol::BackgroundControlRequest::CancelExternal {
                                agent_id,
                            };
                        if let Err(err) = client.control_background(&session_id, req).await {
                            tracing::warn!(%err, session = %session_id, "daemon cancel_external failed");
                        }
                    });
                }
                Effect::StopSubagentsByUser {
                    session_id,
                    agent_id,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        let req =
                            crate::daemon::protocol::BackgroundControlRequest::StopSubagents {
                                agent_id,
                            };
                        if let Err(err) = client.control_background(&session_id, req).await {
                            tracing::warn!(%err, session = %session_id, "daemon stop_subagents failed");
                        }
                    });
                }
                Effect::AnswerApproval {
                    key,
                    call_id,
                    decision,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let sid = key.session;
                    let dec_str = match decision {
                        crate::chat::sandbox::SandboxApprovalDecision::Once => "allow_once",
                        crate::chat::sandbox::SandboxApprovalDecision::ForSession => {
                            "allow_session"
                        }
                        crate::chat::sandbox::SandboxApprovalDecision::Denied => "deny",
                    };
                    let reply = AttentionReply::SandboxApproval {
                        decision: dec_str.to_string(),
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.reply_attention(&sid, &call_id, &reply).await {
                            tracing::warn!(%err, session = %sid, "daemon reply_attention failed");
                        }
                    });
                }
                Effect::AnswerAsk {
                    key,
                    call_id,
                    submission,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let sid = key.session;
                    let joined = submission
                        .answers
                        .values()
                        .flat_map(|v| v.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let reply = AttentionReply::AskUser {
                        answers: submission.answers,
                        answer: (!joined.is_empty()).then_some(joined),
                        notes: submission.notes,
                        overall_note: submission.overall_note,
                        cancelled: false,
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.reply_attention(&sid, &call_id, &reply).await {
                            tracing::warn!(%err, session = %sid, "daemon reply_attention failed");
                        }
                    });
                }
                Effect::CancelExternalAsk { key, call_id } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let sid = key.session;
                    let reply = AttentionReply::AskUser {
                        answers: std::collections::BTreeMap::new(),
                        answer: None,
                        notes: std::collections::BTreeMap::new(),
                        overall_note: None,
                        cancelled: true,
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.reply_attention(&sid, &call_id, &reply).await {
                            tracing::warn!(%err, session = %sid, "daemon cancel external ask failed");
                        }
                    });
                }
                Effect::AnswerAsyncAsk {
                    pane,
                    call_id,
                    questions,
                    submission,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let Some(sid) = state
                        .pane_anywhere(pane)
                        .and_then(|p| p.lx.chat.session_id.clone())
                    else {
                        continue;
                    };
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        let req = crate::daemon::protocol::AsyncAskAnswerRequest {
                            questions: questions.clone(),
                            answers: submission.answers,
                            notes: submission.notes,
                            overall_note: submission.overall_note,
                        };
                        if let Err(err) = client.answer_async_ask(&sid, &call_id, &req).await {
                            tracing::warn!(%err, session = %sid, call_id = %call_id, "daemon answer_async_ask failed");
                            let _ = tx.send(AppEvent::Daemon(
                                DaemonClientEvent::AsyncAskAnswerFailed {
                                    pane,
                                    session_id: sid,
                                    call_id,
                                    questions,
                                },
                            ));
                        }
                    });
                }
                Effect::DismissAsyncAsk {
                    pane,
                    session_id,
                    call_id,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let Some(sid) = session_id.or_else(|| {
                        state
                            .pane_anywhere(pane)
                            .and_then(|p| p.lx.chat.session_id.clone())
                    }) else {
                        continue;
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.dismiss_async_ask(&sid, &call_id).await {
                            tracing::warn!(%err, session = %sid, call_id = %call_id, "daemon dismiss_async_ask failed");
                        }
                    });
                }
                Effect::RequeueAsyncAsk {
                    session_id,
                    call_id,
                    questions,
                    ..
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client
                            .requeue_async_ask(&session_id, &call_id, &questions)
                            .await
                        {
                            tracing::warn!(%err, session = %session_id, call_id = %call_id, "daemon requeue_async_ask failed");
                        }
                    });
                }
                Effect::ToggleChatSessionFavorite {
                    pane,
                    session_id,
                    target,
                } => {
                    let Some(workspace) = state.chat_session_key_for_pane(pane) else {
                        continue;
                    };
                    if let Some(client) = self.client.clone()
                        && state.daemon.connected
                    {
                        let ws = workspace.clone();
                        let sid = session_id.clone();
                        tokio::spawn(async move {
                            if let Err(err) = client.set_favorite(&ws, &sid, target).await {
                                tracing::warn!(%err, session = %sid, "daemon set_favorite failed");
                            }
                        });
                    } else if let Some(fav) =
                        persistence.set_chat_session_favorite(&workspace, &session_id, target)
                    {
                        let _ = fav;
                        changed = true;
                    }
                }
                Effect::RenameChatSession {
                    workspace,
                    session_id,
                    title,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        if let Err(err) =
                            client.rename_session(&workspace, &session_id, title).await
                        {
                            tracing::warn!(%err, session = %session_id, "daemon rename_session failed");
                        }
                    });
                }
                Effect::DeleteChatSession {
                    workspace,
                    session_id,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.delete_session(&workspace, &session_id).await {
                            tracing::warn!(%err, session = %session_id, "daemon delete_session failed");
                        }
                    });
                }
                Effect::RequestDaemonSessionSnapshot { pane, session_id } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        if let Ok(snapshot) = client.session_snapshot(&session_id).await {
                            let _ = tx.send(AppEvent::Daemon(DaemonClientEvent::SessionSnapshot {
                                pane,
                                snapshot: Box::new(snapshot),
                            }));
                        }
                    });
                }
                Effect::NotifyDaemonWorkModeSync { session_id } => {
                    if !state.daemon.connected {
                        continue;
                    }
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.sync_work_mode(&session_id).await {
                            tracing::warn!(%err, session = %session_id, "daemon sync_work_mode failed");
                        }
                    });
                }
                _ => {}
            }
        }
        changed
    }
}

impl DaemonBridge {
    /// 断连或关闭时清空所有尚未发出的 steer 队列，避免旧请求堆积逐条超时。
    pub fn clear_steer_queues(&self) {
        if let Ok(mut map) = self.steer_queues.lock() {
            for queue in map.values() {
                if let Ok(mut pending) = queue.pending.lock() {
                    pending.clear();
                }
                queue.notify.notify_one();
            }
            map.clear();
        }
    }
}

impl Drop for DaemonBridge {
    fn drop(&mut self) {
        self.clear_steer_queues();
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
        }
    }
}

/// 执行单条 Daemon Steer HTTP 请求（`POST /steer` 或 `DELETE /steer/:id`）。
async fn execute_daemon_steer_op(
    client: &DaemonClient,
    tx: &mpsc::UnboundedSender<AppEvent>,
    op: SteerOp,
) {
    match op {
        SteerOp::Submit {
            pane,
            session_id,
            steer_id,
            text,
        } => {
            if let Err(err) = client
                .submit_steer(&session_id, Some(steer_id.clone()), text)
                .await
            {
                tracing::warn!(%err, session = %session_id, steer_id = %steer_id, "daemon submit_steer failed");
                let _ = tx.send(AppEvent::Daemon(DaemonClientEvent::SteerSubmitFailed {
                    pane,
                    session_id,
                    steer_id,
                }));
            }
        }
        SteerOp::Cancel {
            pane,
            session_id,
            steer_id,
            recalled_text,
        } => match client.cancel_steer(&session_id, &steer_id).await {
            Ok(true) => {}
            Ok(false) => {
                let _ = tx.send(AppEvent::Daemon(DaemonClientEvent::SteerCancelRejected {
                    pane,
                    session_id,
                    recalled_text,
                }));
            }
            Err(err) => {
                tracing::warn!(%err, session = %session_id, steer_id = %steer_id, "daemon cancel_steer failed");
                let _ = tx.send(AppEvent::Daemon(DaemonClientEvent::SteerCancelFailed {
                    pane,
                    session_id,
                    steer_id,
                    error: err,
                }));
            }
        },
    }
}

/// 单个会话的串行 steer 执行循环：依次 await 每条操作，队列空闲后从注册表安全回收。
async fn run_steer_worker<F, Fut>(
    queue: Arc<SessionSteerQueue>,
    queues: Arc<StdMutex<HashMap<String, Arc<SessionSteerQueue>>>>,
    session_id: String,
    mut execute: F,
) where
    F: FnMut(SteerOp) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    loop {
        if let Some(op) = queue.pop() {
            execute(op).await;
            continue;
        }
        // 在锁下双检为空后摘除注册，防止摘除瞬间并发入队丢失唤醒。
        let should_exit = {
            let mut map = queues
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if queue.is_empty() {
                if map
                    .get(&session_id)
                    .is_some_and(|cur| Arc::ptr_eq(cur, &queue))
                {
                    map.remove(&session_id);
                }
                true
            } else {
                false
            }
        };
        if should_exit {
            return;
        }
        queue.notify.notified().await;
    }
}

#[cfg(test)]
mod tests;
