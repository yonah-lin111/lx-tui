//! 事件循环与本地共享 Daemon 的桥接层：管理后台 SSE 订阅与 Native/Hybrid 轮次 RPC 路由。

use std::path::PathBuf;

use tokio::sync::{mpsc, watch};

use crate::app::effects::Effect;
use crate::app::state::{AppState, LxEntry};
use crate::daemon::{
    AttentionReply, ClientTurnEnv, DaemonClient, DaemonClientEvent, StartTurnRequest,
    capture_sanitized_client_env, spawn_sse_subscriber,
};
use crate::db::service::Persistence;

use super::AppEvent;

/// TUI 进程持有的 Daemon 连接桥；Drop 时仅停止本客户端 SSE 订阅，绝不停止后台 Daemon。
pub(crate) struct DaemonBridge {
    client: Option<DaemonClient>,
    stop_tx: Option<watch::Sender<bool>>,
}

impl DaemonBridge {
    /// 按持久化服务实际打开的 `db_path` 启动后台 SSE 订阅（无盘测试模式降级为停用）。
    pub fn start(db_path: Option<PathBuf>, sender: mpsc::UnboundedSender<AppEvent>) -> Self {
        let Some(path) = db_path else {
            return Self {
                client: None,
                stop_tx: None,
            };
        };
        let Ok(client) = DaemonClient::new(path) else {
            return Self {
                client: None,
                stop_tx: None,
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
                | Effect::RequestDaemonSessionSnapshot { .. } => true,
                Effect::BeginChatTurn { pane, .. } => {
                    has_client
                        && state.pane_anywhere(*pane).is_some_and(|p| {
                            matches!(p.lx.entry, LxEntry::Native | LxEntry::Hybrid)
                        })
                }
                Effect::CancelChatStream { key }
                | Effect::AnswerApproval { key, .. }
                | Effect::AnswerAsk { key, .. } => {
                    has_client && state.daemon.active_sessions.contains_key(&key.session)
                }
                Effect::SubmitPreview { session_id, .. } => {
                    has_client
                        && (state.daemon.connected
                            || state.daemon.active_sessions.contains_key(session_id))
                }
                Effect::CancelPreview { pane, .. } => {
                    has_client
                        && state
                            .pane_anywhere(*pane)
                            .and_then(|p| p.effective_lx_session_id())
                            .is_some_and(|sid| {
                                state.daemon.connected
                                    || state.daemon.active_sessions.contains_key(sid)
                            })
                }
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
                    ..
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let (entry_mode, sandbox_allow_all, cwd) = state
                        .pane_anywhere(pane)
                        .map(|p| {
                            let mode = if p.lx.entry.is_hybrid() {
                                "hybrid".to_string()
                            } else {
                                "native".to_string()
                            };
                            let cwd = state
                                .session_cwd_for_pane(pane)
                                .unwrap_or_else(|| workspace.clone());
                            (mode, p.lx.sandbox_allow_all, cwd)
                        })
                        .unwrap_or_else(|| ("native".into(), false, workspace.clone()));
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
                            preview_enabled: !state.standalone_lx || state.nested_in_tui,
                            env_vars: capture_sanitized_client_env(),
                        },
                        attachments,
                        subagent_report_json: None,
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
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        if let Err(err) =
                            client.submit_steer(&session_id, Some(steer_id), text).await
                        {
                            tracing::warn!(%err, session = %session_id, "daemon submit_steer failed");
                            let _ =
                                tx.send(AppEvent::Daemon(DaemonClientEvent::SteerSubmitFailed {
                                    pane,
                                    session_id,
                                }));
                        }
                    });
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
                    let tx = sender.clone();
                    tokio::spawn(async move {
                        match client.cancel_steer(&session_id, &steer_id).await {
                            Ok(true) => {}
                            Ok(false) => {
                                let _ = tx.send(AppEvent::Daemon(
                                    DaemonClientEvent::SteerCancelRejected {
                                        pane,
                                        session_id,
                                        recalled_text,
                                    },
                                ));
                            }
                            Err(err) => {
                                tracing::warn!(%err, session = %session_id, steer_id = %steer_id, "daemon cancel_steer failed");
                            }
                        }
                    });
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
                    answers,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let sid = key.session;
                    let joined = answers
                        .values()
                        .flat_map(|v| v.iter().cloned())
                        .collect::<Vec<_>>()
                        .join(", ");
                    let reply = AttentionReply::AskUser {
                        answer: (!joined.is_empty()).then_some(joined),
                        cancelled: false,
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.reply_attention(&sid, &call_id, &reply).await {
                            tracing::warn!(%err, session = %sid, "daemon reply_attention failed");
                        }
                    });
                }
                Effect::SubmitPreview {
                    pane,
                    session_id,
                    call_id,
                    submission,
                } => {
                    let Some(client) = self.client.clone() else {
                        continue;
                    };
                    let session_busy = state.daemon.status_for(&session_id).is_some()
                        || state
                            .pane_anywhere(pane)
                            .is_some_and(|p| p.lx.chat.request.is_busy());
                    if session_busy {
                        if let Some(target) = state.pane_mut_anywhere(pane)
                            && let Some(round) = target
                                .lx
                                .preview
                                .rounds
                                .iter_mut()
                                .find(|r| r.call_id == call_id)
                        {
                            round.submitting = false;
                        }
                        crate::app::update::show_toast_at(
                            state,
                            Some(state.prompt.id()),
                            crate::app::toast::Toast::new(
                                crate::app::toast::ToastKind::Warning,
                                "Session is busy; wait for current turn to finish",
                                Some(state.prompt.id()),
                                std::time::Instant::now(),
                            ),
                        );
                        continue;
                    }
                    let sub_json =
                        serde_json::to_string(&submission).unwrap_or_else(|_| "{}".to_string());
                    let now_ms = if let Some(db) = persistence.database() {
                        match db.lock_preview_submitted(&call_id, &sub_json) {
                            Ok(ts) => ts,
                            Err(err) => {
                                tracing::warn!(%err, call_id, "daemon preview submit rejected by database");
                                let already_locked =
                                    matches!(err, crate::db::DbError::PreviewAlreadyLocked);
                                if let Some(target) = state.pane_mut_anywhere(pane)
                                    && let Some(round) = target
                                        .lx
                                        .preview
                                        .rounds
                                        .iter_mut()
                                        .find(|r| r.call_id == call_id)
                                {
                                    round.submitting = false;
                                }
                                // 若库中已终态（已提交或已作废），立即从库重载以同步本地过期视图态。
                                if already_locked && !session_id.is_empty() {
                                    super::chat::preview::load_session(
                                        state,
                                        persistence,
                                        pane,
                                        &session_id,
                                    );
                                }
                                let msg = if already_locked {
                                    "Preview round is already closed"
                                } else {
                                    "Failed to submit preview round"
                                };
                                crate::app::update::show_toast_at(
                                    state,
                                    Some(state.prompt.id()),
                                    crate::app::toast::Toast::new(
                                        crate::app::toast::ToastKind::Danger,
                                        msg,
                                        Some(state.prompt.id()),
                                        std::time::Instant::now(),
                                    ),
                                );
                                continue;
                            }
                        }
                    } else {
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |d| d.as_millis() as i64)
                    };
                    if let Some(target) = state.pane_mut_anywhere(pane)
                        && let Some(round) = target
                            .lx
                            .preview
                            .rounds
                            .iter_mut()
                            .find(|r| r.call_id == call_id)
                    {
                        round.lock_submitted(
                            submission.answers.clone(),
                            submission.notes.clone(),
                            now_ms,
                        );
                    }
                    let workspace = state
                        .project_root_for_pane(pane)
                        .or_else(|| state.chat_session_key_for_pane(pane))
                        .or_else(|| state.active_workspace().cwd.clone())
                        .unwrap_or_else(|| std::path::PathBuf::from("."));
                    let cwd = state
                        .session_cwd_for_pane(pane)
                        .or_else(|| state.active_workspace().cwd.clone())
                        .unwrap_or_else(|| workspace.clone());
                    let wakeup_prompt =
                        crate::chat::tools::preview::format_wakeup_report(&submission);
                    let (round_title, round_questions) = state
                        .pane_anywhere(pane)
                        .and_then(|p| p.lx.preview.rounds.iter().find(|r| r.call_id == call_id))
                        .map(|r| {
                            let qs = match &r.payload {
                                crate::chat::tools::preview::PreviewPayload::GrillMe(g) => {
                                    Some(g.questions.as_slice())
                                }
                            };
                            (r.title.as_str(), qs)
                        })
                        .unwrap_or(("", None));
                    let report_body = crate::chat::tools::preview::format_report_for_ui(
                        &submission,
                        round_questions,
                    );
                    let report_view = crate::chat::agent::SubagentReportView::preview_report(
                        submission.round_index,
                        round_title,
                        submission.answers.len(),
                        report_body,
                        now_ms,
                    );
                    let report_json = crate::chat::agent::reports_to_json(&[report_view]);
                    let (entry_mode, sandbox_allow_all, model) = state
                        .pane_anywhere(pane)
                        .map(|p| {
                            let mode = if p.lx.entry.is_hybrid() {
                                "hybrid".to_string()
                            } else {
                                "native".to_string()
                            };
                            (
                                mode,
                                p.lx.sandbox_allow_all,
                                p.lx.chat.effective_selection(&state.models),
                            )
                        })
                        .unwrap_or_else(|| ("native".into(), false, None));
                    let wakeup_req = StartTurnRequest {
                        prompt: wakeup_prompt,
                        model,
                        env: ClientTurnEnv {
                            workspace,
                            cwd,
                            entry_mode,
                            sandbox_mode: "default".into(),
                            sandbox_allow_all,
                            preview_enabled: !state.standalone_lx || state.nested_in_tui,
                            env_vars: capture_sanitized_client_env(),
                        },
                        attachments: Vec::new(),
                        subagent_report_json: Some(report_json),
                    };
                    tokio::spawn(async move {
                        if let Err(err) = client.start_turn(Some(&session_id), &wakeup_req).await {
                            tracing::warn!(%err, session = %session_id, "daemon preview wakeup turn failed");
                        }
                    });
                }
                Effect::CancelPreview { pane, call_id } => {
                    if let Some(db) = persistence.database() {
                        let _ = db.mark_preview_cancelled(&call_id);
                    }
                    let mut idle_cancelled: Option<(String, u32, String)> = None;
                    if let Some(target) = state.pane_mut_anywhere(pane)
                        && let Some(round) = target
                            .lx
                            .preview
                            .rounds
                            .iter_mut()
                            .find(|r| r.call_id == call_id)
                    {
                        round.mark_cancelled();
                        if !target.lx.chat.request.is_busy()
                            && let Some(sid) = target.lx.chat.session_id.clone()
                        {
                            idle_cancelled = Some((
                                sid,
                                round.round_index,
                                round.payload.format_name().to_string(),
                            ));
                        }
                    }
                    if let Some((sid, round_index, format)) = idle_cancelled
                        && let Some(xml) = super::chat::format_mid_turn_updates_xml(&[
                            super::chat::MidTurnStateUpdate::PreviewCancelled(format!(
                                "- round={round_index} format={format} status=cancelled note=\"cancelled; do not wait for submission\""
                            )),
                        ])
                    {
                        let _ = super::chat::persist_standalone_context_injection(
                            state,
                            persistence,
                            pane,
                            &sid,
                            &xml,
                        );
                    }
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
                _ => {}
            }
        }
        changed
    }
}

impl Drop for DaemonBridge {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.send(true);
        }
    }
}
