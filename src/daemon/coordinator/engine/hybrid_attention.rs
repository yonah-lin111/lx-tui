//! Daemon 无头引擎的外部 ACP Agent 权限审批与交互提问桥接。
//!
//! 防止外部 ACP Agent 在 Daemon 无头虚拟窗格中触发 `PermissionAsked` / `ElicitationAsked` 时
//! 仅写入无头窗格队列而无 TUI 客户端可见导致死锁：
//! - 优先按 `SandboxMode` / `sandbox_allow_all` / 会话白名单自动裁决；
//! - 需人工确认且父会话当前在 `SessionCoordinator` 处于活跃态时，经 `raise_attention` 广播给所有客户端；
//! - 若父会话已不在活跃态或表单无法经单问协议表示，立即安全回绝并向 `transcript` 写入英文提示，绝不永久挂死。

use crate::app::state::AppState;
use crate::chat::hybrid::acp::{
    AcpElicitationDecision, AcpElicitationMode, AcpElicitationRequest, AcpPermissionDecision,
    AcpPermissionRequest,
};
use crate::chat::hybrid::{AcpEvent, ExternalAgentStatus, ExternalTranscriptItem};
use crate::config::sandbox::{EscalationPolicy, SandboxMode};
use crate::daemon::coordinator::SessionCoordinator;
use crate::daemon::protocol::{AttentionPrompt, AttentionReply};
use crate::db::service::Persistence;
use crate::event::chat::ChatStreams;
use crate::event::chat::hybrid::permission::{
    EXTERNAL_APPROVAL_PREFIX, is_readonly_permission_kind, normalize_permission_kind,
    pick_allow_decision, pick_reject_decision,
};
use crate::event::chat::hybrid::{HybridAcpEvent, rpc_id_suffix};
use crate::tiling::PaneId;

/// 截获 Daemon 无头模式下需要桥接的外部交互事件；已处理返回 `None`，其余原样返回交回标准流处理。
pub(super) fn intercept_daemon_interaction(
    state: &mut AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    coordinator: &SessionCoordinator,
    event: HybridAcpEvent,
) -> Option<HybridAcpEvent> {
    match event {
        HybridAcpEvent::StreamEvent {
            pane,
            parent_session,
            agent_id,
            event: AcpEvent::PermissionAsked { request, reply },
        } => {
            handle_daemon_permission(
                state,
                streams,
                persistence,
                coordinator,
                pane,
                &parent_session,
                &agent_id,
                request,
                reply,
            );
            None
        }
        HybridAcpEvent::StreamEvent {
            pane,
            parent_session,
            agent_id,
            event: AcpEvent::ElicitationAsked { request, reply },
        } => {
            handle_daemon_elicitation(
                streams,
                persistence,
                coordinator,
                pane,
                &parent_session,
                &agent_id,
                request,
                reply,
            );
            None
        }
        other => Some(other),
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_daemon_permission(
    state: &AppState,
    streams: &mut ChatStreams,
    persistence: &Persistence,
    coordinator: &SessionCoordinator,
    pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    req: AcpPermissionRequest,
    reply: tokio::sync::oneshot::Sender<AcpPermissionDecision>,
) {
    let Some((provider, title, cwd, session_allowed)) =
        streams.hybrid.runs.get(agent_id).and_then(|h| {
            (h.parent_pane == pane && h.status == ExternalAgentStatus::Running).then(|| {
                let kind = normalize_permission_kind(req.tool_kind.as_deref(), &req.tool_title);
                (
                    h.provider.clone(),
                    h.title.clone(),
                    h.cwd.clone(),
                    h.session_allowed_kinds.contains(&kind),
                )
            })
        })
    else {
        let _ = reply.send(AcpPermissionDecision::Cancelled);
        return;
    };

    let Some(sandbox_allow_all) = state.pane_anywhere(pane).map(|p| p.lx.sandbox_allow_all) else {
        let _ = reply.send(AcpPermissionDecision::Cancelled);
        return;
    };
    let effective_sandbox = state.effective_sandbox_for_pane(pane);

    if sandbox_allow_all || effective_sandbox.mode == SandboxMode::DangerFullAccess {
        let _ = reply.send(pick_allow_decision(&req.options, true));
        return;
    }
    if effective_sandbox.mode == SandboxMode::ReadOnly {
        if is_readonly_permission_kind(req.tool_kind.as_deref()) {
            let _ = reply.send(pick_allow_decision(&req.options, false));
        } else {
            let _ = reply.send(pick_reject_decision(&req.options));
            push_notice_and_notify(
                streams,
                persistence,
                coordinator,
                parent_session,
                agent_id,
                "Blocked by ReadOnly sandbox mode".to_string(),
            );
        }
        return;
    }
    if session_allowed {
        let _ = reply.send(pick_allow_decision(&req.options, true));
        return;
    }
    if effective_sandbox.escalation == EscalationPolicy::Never {
        let _ = reply.send(pick_reject_decision(&req.options));
        push_notice_and_notify(
            streams,
            persistence,
            coordinator,
            parent_session,
            agent_id,
            "Blocked by sandbox escalation policy (never)".to_string(),
        );
        return;
    }

    let call_id = format!(
        "{EXTERNAL_APPROVAL_PREFIX}{agent_id}:{}",
        rpc_id_suffix(&req.rpc_id)
    );
    let command_preview = req
        .command_preview
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| req.tool_title.clone());
    let reason = req
        .description
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("External agent ({provider}: {title}) requested permission"));
    let prompt = AttentionPrompt::SandboxApproval {
        command_preview,
        reason,
        cwd,
    };

    if let Some(rx) = coordinator.raise_attention(parent_session, call_id, prompt) {
        let options = req.options;
        tokio::spawn(async move {
            let decision = match rx.await {
                Ok(AttentionReply::SandboxApproval { decision }) => match decision.as_str() {
                    "allow_once" => pick_allow_decision(&options, false),
                    "allow_session" => pick_allow_decision(&options, true),
                    _ => pick_reject_decision(&options),
                },
                _ => pick_reject_decision(&options),
            };
            let _ = reply.send(decision);
        });
    } else {
        // 父会话当前不在活跃运行态，无法挂接客户端审批条；立即安全拒绝，杜绝 ACP 挂死。
        let _ = reply.send(pick_reject_decision(&req.options));
        push_notice_and_notify(
            streams,
            persistence,
            coordinator,
            parent_session,
            agent_id,
            format!(
                "Permission request \"{}\" declined automatically (parent session is idle in background daemon)",
                req.tool_title
            ),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_daemon_elicitation(
    streams: &mut ChatStreams,
    persistence: &Persistence,
    coordinator: &SessionCoordinator,
    pane: PaneId,
    parent_session: &str,
    agent_id: &str,
    req: AcpElicitationRequest,
    reply: tokio::sync::oneshot::Sender<AcpElicitationDecision>,
) {
    let active = streams
        .hybrid
        .runs
        .get(agent_id)
        .is_some_and(|h| h.parent_pane == pane && h.status == ExternalAgentStatus::Running);
    if !active {
        let _ = reply.send(AcpElicitationDecision::Cancel);
        return;
    }

    let call_id = format!(
        "{}{agent_id}:{}",
        crate::event::chat::hybrid::elicitation::EXTERNAL_ASK_PREFIX,
        rpc_id_suffix(&req.rpc_id)
    );
    let fallback_message = match req.mode {
        AcpElicitationMode::Form { message, form, .. } => {
            if !form.questions.is_empty() {
                let first = form.questions.first();
                let source = streams
                    .hybrid
                    .runs
                    .get(agent_id)
                    .map(|h| format!("{} · {}", h.provider, h.title));
                let prompt = AttentionPrompt::AskUser {
                    question: first.map(|q| q.question.clone()).unwrap_or_default(),
                    options: first
                        .map(|q| q.options.iter().map(|o| o.label.clone()).collect())
                        .unwrap_or_default(),
                    allow_custom: true,
                    questions: form.questions.clone(),
                    required: form.required.clone(),
                    source,
                };
                let first_id = first.map(|q| q.id.clone()).unwrap_or_else(|| "q1".into());
                if let Some(rx) = coordinator.raise_attention(parent_session, call_id, prompt) {
                    tokio::spawn(async move {
                        let decision = match rx.await {
                            Ok(AttentionReply::AskUser {
                                answers,
                                answer,
                                cancelled: false,
                                ..
                            }) => {
                                let map = if !answers.is_empty() {
                                    answers
                                } else if let Some(ans) = answer {
                                    let mut fallback = std::collections::BTreeMap::new();
                                    fallback.insert(first_id, vec![ans]);
                                    fallback
                                } else {
                                    std::collections::BTreeMap::new()
                                };
                                if map.is_empty() {
                                    AcpElicitationDecision::Cancel
                                } else {
                                    AcpElicitationDecision::Accept {
                                        content: Some(form.encode_answers(&map)),
                                    }
                                }
                            }
                            _ => AcpElicitationDecision::Cancel,
                        };
                        let _ = reply.send(decision);
                    });
                    return;
                }
            }
            message
        }
        AcpElicitationMode::Url { message, .. } => message,
    };

    // 无法经交互式 AskUser 协议桥接（URL 授权 / 非单选表单 / 父会话空闲），立即回绝并记录提示，杜绝死锁。
    let _ = reply.send(AcpElicitationDecision::Decline);
    push_notice_and_notify(
        streams,
        persistence,
        coordinator,
        parent_session,
        agent_id,
        format!(
            "Interactive elicitation declined automatically in background daemon: {fallback_message}"
        ),
    );
}

fn push_notice_and_notify(
    streams: &mut ChatStreams,
    persistence: &Persistence,
    coordinator: &SessionCoordinator,
    parent_session: &str,
    agent_id: &str,
    text: String,
) {
    if let Some(handle) = streams.hybrid.runs.get_mut(agent_id) {
        handle
            .transcript
            .push(ExternalTranscriptItem::Notice { text });
    }
    let _ = crate::event::chat::hybrid::settle::maybe_flush_live_transcript(
        streams,
        persistence,
        agent_id,
        true,
    );
    coordinator.emit_external_agent_updated(parent_session, agent_id);
}
