//! Hybrid 外部 ACP Agent 提问（`elicitation/create` Form/URL 与 `elicitation/complete`）事件层桥接。
//!
//! 独立存放在 `ChatStreams.hybrid.elicitations` 与 `ChatStreams.hybrid.url_elicitations`，
//! - Form 模式入队 `pane.lx` 的 Ask FIFO 队列（`extask:<agent_id>:<rpc_id>`），
//!   作答后经 `ParsedElicitationForm::encode_answers` 编码回传 `accept` + `content`；
//! - URL 模式校验后入队 `pane.lx.approvals`（`exturl:<agent_id>:<rpc_id>`），
//!   确认打开时推入 `Effect::OpenBrowser` 并回传 `accept`（`Accept { content: None }`）；
//! - 非 `External` 后台标签页停留时不抢占焦点，仅在窗格内弹英文 toast 提醒。

use std::collections::HashSet;

use tokio::sync::oneshot;

use crate::app::effects::Effect;
use crate::app::state::{
    AppState, ApprovalState, AskState, ExternalApprovalKind, ExternalUrlDecision, Lx, RequestKey,
    TaskTab,
};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hybrid::acp::{
    AcpElicitationDecision, AcpElicitationMode, AcpElicitationRequest, ParsedElicitationForm,
};
use crate::chat::hybrid::{ExternalAgentStatus, ExternalTranscriptItem};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
use crate::chat::tools::AskAnswers;
use crate::tiling::PaneId;

use super::super::ChatStreams;
use super::{format_external_source, permission, rpc_id_suffix, sync_waiting_interaction};

/// 外部 Form 提问 `call_id` 固定前缀。
pub(crate) const EXTERNAL_ASK_PREFIX: &str = "extask:";
/// 外部 URL 授权确认 `call_id` 固定前缀。
pub(crate) const EXTERNAL_URL_PREFIX: &str = "exturl:";

/// 挂起的外部 ACP `mode: "form"` 提问回执。
pub(crate) struct PendingExternalElicitation {
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) form: ParsedElicitationForm,
    pub(crate) reply: oneshot::Sender<AcpElicitationDecision>,
}

/// 挂起的外部 ACP `mode: "url"` 确认回执。
pub(crate) struct PendingExternalUrl {
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) elicitation_id: String,
    pub(crate) url: String,
    pub(crate) reply: oneshot::Sender<AcpElicitationDecision>,
}

/// 处理来自 ACP 子进程的 `elicitation/create` 请求；返回 UI 是否有变化。
pub(crate) fn handle_elicitation_asked(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    agent_id: &str,
    req: AcpElicitationRequest,
    reply: oneshot::Sender<AcpElicitationDecision>,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get(agent_id) else {
        let _ = reply.send(AcpElicitationDecision::Cancel);
        return false;
    };
    if handle.parent_pane != pane
        || handle.status != ExternalAgentStatus::Running
        || state.pane_anywhere(pane).is_none()
    {
        let _ = reply.send(AcpElicitationDecision::Cancel);
        return false;
    }

    let provider = handle.provider.clone();
    let title = handle.title.clone();
    let handle_cwd = handle.cwd.clone();
    let source = format_external_source(&provider, &title);
    let rpc_suffix = rpc_id_suffix(&req.rpc_id);

    match req.mode {
        AcpElicitationMode::Form { form, .. } => {
            let call_id = format!("{EXTERNAL_ASK_PREFIX}{agent_id}:{rpc_suffix}");
            let ask_key = RequestKey {
                pane,
                session: format!("ext:{agent_id}"),
                generation: 0,
            };
            let mut ask = AskState::new(ask_key, call_id.clone(), form.questions.clone())
                .with_required(form.required.clone())
                .with_source(source.clone());

            if let Some(old) = streams.hybrid.elicitations.insert(
                (pane, call_id.clone()),
                PendingExternalElicitation {
                    agent_id: agent_id.to_string(),
                    provider,
                    form,
                    reply,
                },
            ) {
                let _ = old.reply.send(AcpElicitationDecision::Cancel);
            }

            let Some(target_pane) = state.pane_mut_anywhere(pane) else {
                if let Some(pending) = streams.hybrid.elicitations.remove(&(pane, call_id)) {
                    let _ = pending.reply.send(AcpElicitationDecision::Cancel);
                }
                return false;
            };

            let editor_width = target_pane
                .lx
                .input_width()
                .saturating_add(crate::tiling::LX_INPUT_PREFIX)
                .saturating_add(crate::tiling::LX_INPUT_SCROLLBAR)
                .saturating_sub(crate::tiling::LX_ASK_EDITOR_INSET)
                .max(1);
            ask.resize_editor(editor_width, crate::tiling::LX_ASK_EDITOR_ROWS);
            if matches!(
                target_pane.lx.slash,
                Some(crate::app::state::SlashPanel::Stop(_))
            ) {
                target_pane.lx.slash = None;
            }
            remove_ask_by_call_id(&mut target_pane.lx, &call_id);
            let notify_bg = target_pane
                .lx
                .task
                .as_ref()
                .is_some_and(|t| t.tab != TaskTab::External);
            target_pane.lx.push_ask(ask);

            sync_waiting_interaction(state, streams, pane, agent_id);
            if notify_bg {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        crate::ui::text::lx_external_needs_answer(&source),
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
            }
            true
        }
        AcpElicitationMode::Url {
            elicitation_id,
            url,
            host,
            message,
        } => {
            let call_id = format!("{EXTERNAL_URL_PREFIX}{agent_id}:{rpc_suffix}");
            let approval_key = RequestKey {
                pane,
                session: format!("ext:{agent_id}"),
                generation: 0,
            };
            let justification = if message.trim().is_empty() {
                crate::ui::text::LX_EXTERNAL_URL_TITLE.to_string()
            } else {
                message.clone()
            };
            let request = SandboxApprovalRequest {
                kind: SandboxApprovalKind::Escalation,
                command: url.clone(),
                from_cwd: None,
                cwd: handle_cwd,
                justification,
                prefix_rule: None,
                additional: None,
                denial_excerpt: None,
                source: Some(source.clone()),
            };
            let approval = ApprovalState::new_external_url(
                approval_key,
                call_id.clone(),
                request,
                elicitation_id.clone(),
                host,
                url.clone(),
                message,
            );

            if let Some(old) = streams.hybrid.url_elicitations.insert(
                (pane, call_id.clone()),
                PendingExternalUrl {
                    agent_id: agent_id.to_string(),
                    provider,
                    elicitation_id,
                    url,
                    reply,
                },
            ) {
                let _ = old.reply.send(AcpElicitationDecision::Cancel);
            }

            let Some(target_pane) = state.pane_mut_anywhere(pane) else {
                if let Some(pending) = streams.hybrid.url_elicitations.remove(&(pane, call_id)) {
                    let _ = pending.reply.send(AcpElicitationDecision::Cancel);
                }
                return false;
            };

            let notify_bg = target_pane
                .lx
                .task
                .as_ref()
                .is_some_and(|t| t.tab != TaskTab::External);
            target_pane.lx.approvals.retain(|a| a.call_id != call_id);
            target_pane.lx.approvals.push_back(approval);

            sync_waiting_interaction(state, streams, pane, agent_id);
            if notify_bg {
                crate::app::update::show_lx_toast(
                    state,
                    pane,
                    Toast::new(
                        ToastKind::Warning,
                        crate::ui::text::lx_external_needs_approval(&source),
                        Some(pane),
                        std::time::Instant::now(),
                    ),
                );
            }
            true
        }
    }
}

/// 处理来自 ACP 子进程的 `elicitation/complete` 通知；清理同 `elicitation_id` 残余挂起 URL 确认并刷新视图。
pub(crate) fn handle_elicitation_completed(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    agent_id: &str,
    elicitation_id: &str,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get_mut(agent_id) else {
        return false;
    };
    if handle.parent_pane != pane {
        return false;
    }
    handle.transcript.push(ExternalTranscriptItem::Notice {
        text: format!("External authorization completed ({elicitation_id})"),
    });
    let parent_session = handle.parent_session.clone();

    let stale_keys: Vec<(PaneId, String)> = streams
        .hybrid
        .url_elicitations
        .iter()
        .filter(|((p, _), item)| {
            (*p == pane || state.pane_anywhere(*p).is_none())
                && item.agent_id == agent_id
                && item.elicitation_id == elicitation_id
        })
        .map(|(k, _)| k.clone())
        .collect();
    let mut stale_call_ids = Vec::with_capacity(stale_keys.len());
    for key in stale_keys {
        if let Some(pending) = streams.hybrid.url_elicitations.remove(&key) {
            stale_call_ids.push(key.1);
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
        }
    }
    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        let prefix = format!("{EXTERNAL_URL_PREFIX}{agent_id}:");
        target_pane.lx.approvals.retain(|a| {
            let is_stale_url = a.call_id.starts_with(&prefix)
                && matches!(
                    &a.external,
                    Some(ExternalApprovalKind::Url {
                        elicitation_id: eid,
                        ..
                    }) if eid == elicitation_id
                );
            !is_stale_url && !stale_call_ids.iter().any(|cid| cid == &a.call_id)
        });
    }

    if !sync_waiting_interaction(state, streams, pane, agent_id)
        && let Some(handle) = streams.hybrid.runs.get(agent_id)
    {
        let view = handle.to_run_view();
        crate::app::update::apply_external_run_update(state, pane, &parent_session, view);
        crate::app::update::request_external_cards_refresh(state, pane);
    }
    true
}

/// 拦截并回答外部 Form 提问；非外部 `call_id` 返回 `false`。
pub(crate) fn try_answer_external_ask(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    call_id: &str,
    answers: &AskAnswers,
) -> bool {
    let Some(pending) = streams
        .hybrid
        .elicitations
        .remove(&(pane, call_id.to_string()))
    else {
        return false;
    };
    let content = pending.form.encode_answers(answers);
    tracing::info!(
        target: "lx::hybrid::elicitation",
        pane = pane.raw(),
        agent_id = %pending.agent_id,
        provider = %pending.provider,
        call_id = %call_id,
        "external form elicitation answered"
    );
    let _ = pending.reply.send(AcpElicitationDecision::Accept {
        content: Some(content),
    });
    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        remove_ask_by_call_id(&mut target_pane.lx, call_id);
    }
    sync_waiting_interaction(state, streams, pane, &pending.agent_id);
    true
}

/// 按 `(pane, call_id)` 取消外部 Form 提问并回传 `Cancel`。
pub(crate) fn try_cancel_external_ask(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    call_id: &str,
) -> bool {
    let Some(pending) = streams
        .hybrid
        .elicitations
        .remove(&(pane, call_id.to_string()))
    else {
        return false;
    };
    let _ = pending.reply.send(AcpElicitationDecision::Cancel);
    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        remove_ask_by_call_id(&mut target_pane.lx, call_id);
    }
    sync_waiting_interaction(state, streams, pane, &pending.agent_id);
    true
}

/// 按 `RequestKey`（如 `ext:<agent_id>`）取消匹配的外部 Form 提问。
#[allow(dead_code)]
pub(crate) fn try_cancel_external_ask_by_key(
    state: &mut AppState,
    streams: &mut ChatStreams,
    key: &RequestKey,
) -> bool {
    let mut call_ids: Vec<String> = state
        .pane_anywhere(key.pane)
        .map(|target| {
            let mut ids = Vec::new();
            if let Some(ask) = target.lx.ask.as_ref()
                && ask.key == *key
                && ask.call_id.starts_with(EXTERNAL_ASK_PREFIX)
            {
                ids.push(ask.call_id.clone());
            }
            for ask in &target.lx.ask_queue {
                if ask.key == *key && ask.call_id.starts_with(EXTERNAL_ASK_PREFIX) {
                    ids.push(ask.call_id.clone());
                }
            }
            ids
        })
        .unwrap_or_default();

    if call_ids.is_empty()
        && let Some(agent_id) = key.session.strip_prefix("ext:")
    {
        call_ids = streams
            .hybrid
            .elicitations
            .iter()
            .filter(|((pane, _), pending)| *pane == key.pane && pending.agent_id == agent_id)
            .map(|((_, cid), _)| cid.clone())
            .collect();
    }

    let mut changed = false;
    for call_id in call_ids {
        changed |= try_cancel_external_ask(state, streams, key.pane, &call_id);
    }
    changed
}

/// 响应外部 URL 确认（`Accept` 打开浏览器并回 `accept`；`Decline`/`Cancel` 原样回传）。
pub(crate) fn try_answer_external_url(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    call_id: &str,
    decision: ExternalUrlDecision,
) -> bool {
    let Some(pending) = streams
        .hybrid
        .url_elicitations
        .remove(&(pane, call_id.to_string()))
    else {
        return false;
    };
    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        target_pane.lx.approvals.retain(|a| a.call_id != call_id);
    }
    tracing::info!(
        target: "lx::hybrid::elicitation",
        pane = pane.raw(),
        agent_id = %pending.agent_id,
        provider = %pending.provider,
        elicitation_id = %pending.elicitation_id,
        call_id = %call_id,
        ?decision,
        "external url elicitation answered"
    );
    match decision {
        ExternalUrlDecision::Accept => {
            state.effects.push(Effect::OpenBrowser { url: pending.url });
            let _ = pending
                .reply
                .send(AcpElicitationDecision::Accept { content: None });
        }
        ExternalUrlDecision::Decline => {
            let _ = pending.reply.send(AcpElicitationDecision::Decline);
        }
        ExternalUrlDecision::Cancel => {
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
        }
    }
    sync_waiting_interaction(state, streams, pane, &pending.agent_id);
    true
}

/// 取消指定外部实例名下的所有挂起 Form/URL 提问，并清理 UI 队列。
pub(crate) fn cancel_elicitations_for_agent(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    agent_id: &str,
) -> bool {
    let ask_prefix = format!("{EXTERNAL_ASK_PREFIX}{agent_id}:");
    let url_prefix = format!("{EXTERNAL_URL_PREFIX}{agent_id}:");

    let ask_keys: Vec<(PaneId, String)> = streams
        .hybrid
        .elicitations
        .iter()
        .filter(|((p, cid), item)| {
            (*p == pane || state.pane_anywhere(*p).is_none())
                && (item.agent_id == agent_id || cid.starts_with(&ask_prefix))
        })
        .map(|(k, _)| k.clone())
        .collect();
    let url_keys: Vec<(PaneId, String)> = streams
        .hybrid
        .url_elicitations
        .iter()
        .filter(|((p, cid), item)| {
            (*p == pane || state.pane_anywhere(*p).is_none())
                && (item.agent_id == agent_id || cid.starts_with(&url_prefix))
        })
        .map(|(k, _)| k.clone())
        .collect();

    let mut changed = false;
    for key in ask_keys {
        if let Some(pending) = streams.hybrid.elicitations.remove(&key) {
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
            changed = true;
        }
    }
    for key in url_keys {
        if let Some(pending) = streams.hybrid.url_elicitations.remove(&key) {
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
            changed = true;
        }
    }

    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        if !target_pane.lx.remove_asks_by_prefix(&ask_prefix).is_empty() {
            changed = true;
        }
        let before = target_pane.lx.approvals.len();
        target_pane
            .lx
            .approvals
            .retain(|a| !a.call_id.starts_with(&url_prefix));
        changed |= target_pane.lx.approvals.len() != before;
    }

    sync_waiting_interaction(state, streams, pane, agent_id);
    changed
}

/// 清理孤儿外部提问（Form + URL）：目标实例不再运行或窗格/会话已切换时回传 `Cancel` 并摘除。
pub(crate) fn sweep_orphan_elicitations(state: &mut AppState, streams: &mut ChatStreams) -> bool {
    let mut orphaned_asks: Vec<(PaneId, String)> = Vec::new();
    for ((pane, call_id), pending) in &streams.hybrid.elicitations {
        if !permission::is_approval_live(state, streams, *pane, &pending.agent_id) {
            orphaned_asks.push((*pane, call_id.clone()));
        }
    }

    let mut orphaned_urls: Vec<(PaneId, String)> = Vec::new();
    for ((pane, call_id), pending) in &streams.hybrid.url_elicitations {
        if !permission::is_approval_live(state, streams, *pane, &pending.agent_id) {
            orphaned_urls.push((*pane, call_id.clone()));
        }
    }

    let mut changed = false;
    let mut affected_agents: HashSet<(PaneId, String)> = HashSet::new();

    for key in orphaned_asks {
        if let Some(pending) = streams.hybrid.elicitations.remove(&key) {
            affected_agents.insert((key.0, pending.agent_id));
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
            changed = true;
        }
    }
    for key in orphaned_urls {
        if let Some(pending) = streams.hybrid.url_elicitations.remove(&key) {
            affected_agents.insert((key.0, pending.agent_id));
            let _ = pending.reply.send(AcpElicitationDecision::Cancel);
            changed = true;
        }
    }

    for pane in state.all_pane_ids() {
        let stale_ask_ids: Vec<String> = state
            .pane_anywhere(pane)
            .map(|p| {
                let mut ids = Vec::new();
                if let Some(ask) = p.lx.ask.as_ref()
                    && ask.call_id.starts_with(EXTERNAL_ASK_PREFIX)
                    && !streams
                        .hybrid
                        .elicitations
                        .get(&(pane, ask.call_id.clone()))
                        .is_some_and(|pending| {
                            permission::is_approval_live(state, streams, pane, &pending.agent_id)
                        })
                {
                    ids.push(ask.call_id.clone());
                }
                for ask in &p.lx.ask_queue {
                    if ask.call_id.starts_with(EXTERNAL_ASK_PREFIX)
                        && !streams
                            .hybrid
                            .elicitations
                            .get(&(pane, ask.call_id.clone()))
                            .is_some_and(|pending| {
                                permission::is_approval_live(
                                    state,
                                    streams,
                                    pane,
                                    &pending.agent_id,
                                )
                            })
                    {
                        ids.push(ask.call_id.clone());
                    }
                }
                ids
            })
            .unwrap_or_default();

        let keep_url_ids: Vec<String> = state
            .pane_anywhere(pane)
            .map(|p| {
                p.lx.approvals
                    .iter()
                    .filter(|a| a.call_id.starts_with(EXTERNAL_URL_PREFIX))
                    .filter(|a| {
                        streams
                            .hybrid
                            .url_elicitations
                            .get(&(pane, a.call_id.clone()))
                            .is_some_and(|pending| {
                                permission::is_approval_live(
                                    state,
                                    streams,
                                    pane,
                                    &pending.agent_id,
                                )
                            })
                    })
                    .map(|a| a.call_id.clone())
                    .collect()
            })
            .unwrap_or_default();

        if let Some(target_pane) = state.pane_mut_anywhere(pane) {
            for cid in stale_ask_ids {
                changed |= remove_ask_by_call_id(&mut target_pane.lx, &cid);
            }
            let before = target_pane.lx.approvals.len();
            target_pane.lx.approvals.retain(|a| {
                !a.call_id.starts_with(EXTERNAL_URL_PREFIX)
                    || keep_url_ids.iter().any(|k| k == &a.call_id)
            });
            changed |= target_pane.lx.approvals.len() != before;
        }
    }

    for (pane, agent_id) in affected_agents {
        sync_waiting_interaction(state, streams, pane, &agent_id);
    }

    changed
}

/// 按精确 `call_id` 从 `Lx` 活动槽或 FIFO 队列摘除提问（避免短前缀误删）。
fn remove_ask_by_call_id(lx: &mut Lx, call_id: &str) -> bool {
    let mut removed = false;
    while lx.ask.as_ref().is_some_and(|ask| ask.call_id == call_id) {
        if lx.pop_active_ask().is_some() {
            removed = true;
        } else {
            break;
        }
    }
    let before = lx.ask_queue.len();
    lx.ask_queue.retain(|ask| ask.call_id != call_id);
    removed || lx.ask_queue.len() != before
}
