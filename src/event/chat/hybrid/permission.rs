//! Hybrid 外部 ACP Agent 权限审批桥接：按 `SandboxMode` 自动裁决或入队窗格 FIFO 审批条。
//!
//! 独立存放在 `ChatStreams.hybrid.approvals`，与原生 `ChatStreams.approvals` 互不挤占槽位，
//! 并使用 `extperm:<agent_id>:<rpc_id>` 前缀与专属 `RequestKey` 防止主轮结束误清空外部审批。

use std::collections::HashSet;

use tokio::sync::oneshot;

use crate::app::state::{AppState, ApprovalState, ExternalApprovalOption, RequestKey, TaskTab};
use crate::app::toast::{Toast, ToastKind};
use crate::chat::hybrid::{
    AcpPermissionDecision, AcpPermissionOption, AcpPermissionRequest, ExternalAgentStatus,
    ExternalTranscriptItem,
};
use crate::chat::sandbox::{SandboxApprovalDecision, SandboxApprovalKind, SandboxApprovalRequest};
use crate::config::sandbox::{EscalationPolicy, SandboxMode};
use crate::tiling::PaneId;

use super::super::ChatStreams;
use super::{format_external_source, rpc_id_suffix, sync_waiting_interaction};

/// `call_id` 固定前缀，确保与原生工具及 OpenClaw 审批永不冲突。
pub(crate) const EXTERNAL_APPROVAL_PREFIX: &str = "extperm:";

/// 挂起的外部 ACP 权限请求回执（保存在 `HybridRuntimeStore.approvals`）。
pub(crate) struct PendingExternalApproval {
    pub(crate) agent_id: String,
    pub(crate) provider: String,
    pub(crate) tool_kind: String,
    pub(crate) options: Vec<AcpPermissionOption>,
    pub(crate) reply: oneshot::Sender<AcpPermissionDecision>,
}

/// 处理来自 ACP 子进程的 `session/request_permission` 请求；返回 UI 是否有变化。
pub(crate) fn handle_permission_asked(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    agent_id: &str,
    req: AcpPermissionRequest,
    reply: oneshot::Sender<AcpPermissionDecision>,
) -> bool {
    let Some(handle) = streams.hybrid.runs.get(agent_id) else {
        let _ = reply.send(AcpPermissionDecision::Cancelled);
        return false;
    };
    if handle.parent_pane != pane || handle.status != ExternalAgentStatus::Running {
        let _ = reply.send(AcpPermissionDecision::Cancelled);
        return false;
    }
    let Some(sandbox_allow_all) = state.pane_anywhere(pane).map(|p| p.lx.sandbox_allow_all) else {
        let _ = reply.send(AcpPermissionDecision::Cancelled);
        return false;
    };
    let effective_sandbox = state.effective_sandbox_for_pane(pane);
    let provider = handle.provider.clone();
    let handle_title = handle.title.clone();
    let handle_cwd = handle.cwd.clone();
    let parent_session = handle.parent_session.clone();

    // 分支 1：内存态全放行或 `DangerFullAccess` 模式自动批准。
    if sandbox_allow_all || effective_sandbox.mode == SandboxMode::DangerFullAccess {
        let decision = pick_allow_decision(&req.options, true);
        let _ = reply.send(decision);
        return false;
    }

    // 分支 2：`ReadOnly` 仅放行只读工具种类，其余一律自动拒绝并记录提示。
    if effective_sandbox.mode == SandboxMode::ReadOnly {
        if is_readonly_permission_kind(req.tool_kind.as_deref()) {
            let decision = pick_allow_decision(&req.options, false);
            let _ = reply.send(decision);
            return false;
        }
        let decision = pick_reject_decision(&req.options);
        let _ = reply.send(decision);
        if let Some(handle) = streams.hybrid.runs.get_mut(agent_id) {
            handle.transcript.push(ExternalTranscriptItem::Notice {
                text: "Blocked by ReadOnly sandbox mode".to_string(),
            });
            let view = handle.to_run_view();
            crate::app::update::apply_external_run_update(state, pane, &parent_session, view);
            crate::app::update::request_external_cards_refresh(state, pane);
            return true;
        }
        return false;
    }

    // 分支 3：`WorkspaceWrite` 检查会话白名单与提权策略。
    let normalized_kind = normalize_permission_kind(req.tool_kind.as_deref(), &req.tool_title);
    if handle.session_allowed_kinds.contains(&normalized_kind) {
        let decision = pick_allow_decision(&req.options, true);
        let _ = reply.send(decision);
        return false;
    }

    if effective_sandbox.escalation == EscalationPolicy::Never {
        let decision = pick_reject_decision(&req.options);
        let _ = reply.send(decision);
        if let Some(handle) = streams.hybrid.runs.get_mut(agent_id) {
            handle.transcript.push(ExternalTranscriptItem::Notice {
                text: "Blocked by sandbox escalation policy (never)".to_string(),
            });
            let view = handle.to_run_view();
            crate::app::update::apply_external_run_update(state, pane, &parent_session, view);
            crate::app::update::request_external_cards_refresh(state, pane);
            return true;
        }
        return false;
    }

    // 推入窗格底部审批条 FIFO 队列（使用专属 `extperm:` call_id 与外部 agent RequestKey）。
    let call_id = format!(
        "{EXTERNAL_APPROVAL_PREFIX}{agent_id}:{}",
        rpc_id_suffix(&req.rpc_id)
    );
    let command = req
        .command_preview
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| req.tool_title.clone());
    let source = format_external_source(&provider, &handle_title);
    let justification = req
        .description
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| crate::ui::text::LX_EXTERNAL_APPROVAL_TITLE.to_string());
    let request = SandboxApprovalRequest {
        kind: SandboxApprovalKind::Escalation,
        command,
        from_cwd: None,
        cwd: handle_cwd,
        justification,
        prefix_rule: Some(vec![normalized_kind.clone()]),
        additional: None,
        denial_excerpt: None,
        source: Some(source.clone()),
    };
    let approval_key = RequestKey {
        pane,
        session: format!("ext:{agent_id}"),
        generation: 0,
    };
    let options: Vec<ExternalApprovalOption> = req
        .options
        .iter()
        .map(|opt| ExternalApprovalOption {
            option_id: opt.option_id.clone(),
            name: opt.name.clone(),
            kind: opt.kind.clone(),
        })
        .collect();
    let allow_all_shortcut = req
        .options
        .iter()
        .any(|opt| opt.kind.trim().to_ascii_lowercase().starts_with("allow"));
    let approval = ApprovalState::new_external_permission(
        approval_key,
        call_id.clone(),
        request,
        options,
        allow_all_shortcut,
        req.description,
        req.diff_preview,
    );

    if let Some(old) = streams.hybrid.approvals.insert(
        (pane, call_id.clone()),
        PendingExternalApproval {
            agent_id: agent_id.to_string(),
            provider,
            tool_kind: normalized_kind,
            options: req.options,
            reply,
        },
    ) {
        let _ = old.reply.send(AcpPermissionDecision::Cancelled);
    }

    let Some(target_pane) = state.pane_mut_anywhere(pane) else {
        if let Some(pending) = streams.hybrid.approvals.remove(&(pane, call_id)) {
            let _ = pending.reply.send(AcpPermissionDecision::Cancelled);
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

/// 拦截并响应外部 ACP 原生权限选项（`Effect::AnswerExternalApproval`）；非外部权限返回 `false`。
pub(crate) fn try_answer_external_approval_option(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    call_id: &str,
    option_id: &str,
    kind: &str,
) -> bool {
    let Some(pending) = streams
        .hybrid
        .approvals
        .remove(&(pane, call_id.to_string()))
    else {
        return false;
    };

    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        target_pane.lx.approvals.retain(|a| a.call_id != call_id);
    }

    if kind.trim().eq_ignore_ascii_case("allow_always")
        && let Some(handle) = streams.hybrid.runs.get_mut(&pending.agent_id)
    {
        handle
            .session_allowed_kinds
            .insert(pending.tool_kind.clone());
    }

    tracing::info!(
        target: "lx::hybrid::approval",
        pane = pane.raw(),
        agent_id = %pending.agent_id,
        provider = %pending.provider,
        tool_kind = %pending.tool_kind,
        call_id = %call_id,
        option_id = %option_id,
        kind = %kind,
        "external agent native permission option answered"
    );
    let _ = pending
        .reply
        .send(AcpPermissionDecision::Selected(option_id.to_string()));
    sync_waiting_interaction(state, streams, pane, &pending.agent_id);

    if !kind.trim().to_ascii_lowercase().starts_with("reject")
        && state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.sandbox_allow_all)
    {
        drain_allow_all_for_pane(state, streams, pane);
    }

    true
}

/// 拦截并响应外部 ACP 权限审批；非外部权限返回 `false` 交由原生逻辑继续处理。
pub(crate) fn try_answer_external_approval(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    call_id: &str,
    decision: SandboxApprovalDecision,
) -> bool {
    let Some(pending) = streams
        .hybrid
        .approvals
        .remove(&(pane, call_id.to_string()))
    else {
        return false;
    };

    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        target_pane.lx.approvals.retain(|a| a.call_id != call_id);
    }

    let acp_decision = match decision {
        SandboxApprovalDecision::Once => pick_allow_decision(&pending.options, false),
        SandboxApprovalDecision::ForSession => {
            if let Some(handle) = streams.hybrid.runs.get_mut(&pending.agent_id) {
                handle
                    .session_allowed_kinds
                    .insert(pending.tool_kind.clone());
            }
            pick_allow_decision(&pending.options, true)
        }
        SandboxApprovalDecision::Denied => pick_reject_decision(&pending.options),
    };

    tracing::info!(
        target: "lx::hybrid::approval",
        pane = pane.raw(),
        agent_id = %pending.agent_id,
        provider = %pending.provider,
        tool_kind = %pending.tool_kind,
        call_id = %call_id,
        "external agent permission answered"
    );
    let _ = pending.reply.send(acp_decision);
    sync_waiting_interaction(state, streams, pane, &pending.agent_id);

    // 若窗格已开启本会话内存全放行（AllowAllForSession），顺带放行队列中剩余外部审批。
    if decision != SandboxApprovalDecision::Denied
        && state
            .pane_anywhere(pane)
            .is_some_and(|target| target.lx.sandbox_allow_all)
    {
        drain_allow_all_for_pane(state, streams, pane);
    }

    true
}

/// 放行指定窗格队列中剩余的所有 `extperm:*` 外部权限审批（绝不触碰 `exturl:*`）。
fn drain_allow_all_for_pane(state: &mut AppState, streams: &mut ChatStreams, pane: PaneId) {
    let remaining: Vec<String> = streams
        .hybrid
        .approvals
        .keys()
        .filter(|(p, cid)| *p == pane && cid.starts_with(EXTERNAL_APPROVAL_PREFIX))
        .map(|(_, cid)| cid.clone())
        .collect();
    let mut affected_agents = HashSet::new();
    for cid in remaining {
        if let Some(pending) = streams.hybrid.approvals.remove(&(pane, cid.clone())) {
            affected_agents.insert(pending.agent_id);
            let allow = pick_allow_decision(&pending.options, false);
            let _ = pending.reply.send(allow);
        }
        if let Some(target_pane) = state.pane_mut_anywhere(pane) {
            target_pane.lx.approvals.retain(|a| a.call_id != cid);
        }
    }
    for agent_id in affected_agents {
        sync_waiting_interaction(state, streams, pane, &agent_id);
    }
}

/// 取消指定外部实例名下的所有挂起审批，并从窗格审批队列清理对应展示项。
pub(crate) fn cancel_approvals_for_agent(
    state: &mut AppState,
    streams: &mut ChatStreams,
    pane: PaneId,
    agent_id: &str,
) -> bool {
    let prefix = format!("{EXTERNAL_APPROVAL_PREFIX}{agent_id}:");
    let matching: Vec<(PaneId, String)> = streams
        .hybrid
        .approvals
        .iter()
        .filter(|((p, cid), item)| {
            (*p == pane || state.pane_anywhere(*p).is_none())
                && (item.agent_id == agent_id || cid.starts_with(&prefix))
        })
        .map(|(k, _)| k.clone())
        .collect();
    let mut changed = false;
    for key in matching {
        if let Some(pending) = streams.hybrid.approvals.remove(&key) {
            let _ = pending.reply.send(AcpPermissionDecision::Cancelled);
            changed = true;
        }
    }
    if let Some(target_pane) = state.pane_mut_anywhere(pane) {
        let before = target_pane.lx.approvals.len();
        target_pane
            .lx
            .approvals
            .retain(|a| !a.call_id.starts_with(&prefix));
        changed |= target_pane.lx.approvals.len() != before;
    }
    sync_waiting_interaction(state, streams, pane, agent_id);
    changed
}

pub(super) fn is_approval_live(
    state: &AppState,
    streams: &ChatStreams,
    pane: PaneId,
    agent_id: &str,
) -> bool {
    let Some(target_pane) = state.pane_anywhere(pane) else {
        return false;
    };
    let Some(handle) = streams.hybrid.runs.get(agent_id) else {
        return false;
    };
    handle.parent_pane == pane
        && handle.status == ExternalAgentStatus::Running
        && target_pane.lx.chat.session_id.as_deref() == Some(handle.parent_session.as_str())
}

/// 清理孤儿外部审批：目标实例不再运行、或所属窗格/会话已切换时立即回传 `Cancelled` 并移除。
pub(crate) fn sweep_orphan_approvals(state: &mut AppState, streams: &mut ChatStreams) -> bool {
    let mut orphaned_keys: Vec<(PaneId, String)> = Vec::new();
    for ((pane, call_id), pending) in &streams.hybrid.approvals {
        if !is_approval_live(state, streams, *pane, &pending.agent_id) {
            orphaned_keys.push((*pane, call_id.clone()));
        }
    }

    let mut changed = false;
    let mut affected_agents: HashSet<(PaneId, String)> = HashSet::new();
    for key in orphaned_keys {
        if let Some(pending) = streams.hybrid.approvals.remove(&key) {
            affected_agents.insert((key.0, pending.agent_id));
            let _ = pending.reply.send(AcpPermissionDecision::Cancelled);
            changed = true;
        }
    }

    for pane in state.all_pane_ids() {
        let valid_ids: Vec<String> = state
            .pane_anywhere(pane)
            .map(|p| {
                p.lx.approvals
                    .iter()
                    .filter(|a| a.call_id.starts_with(EXTERNAL_APPROVAL_PREFIX))
                    .map(|a| a.call_id.clone())
                    .collect()
            })
            .unwrap_or_default();
        if valid_ids.is_empty() {
            continue;
        }
        let keep_set: Vec<String> = valid_ids
            .into_iter()
            .filter(|cid| {
                streams
                    .hybrid
                    .approvals
                    .get(&(pane, cid.clone()))
                    .is_some_and(|pending| {
                        is_approval_live(state, streams, pane, &pending.agent_id)
                    })
            })
            .collect();
        if let Some(target_pane) = state.pane_mut_anywhere(pane) {
            let before = target_pane.lx.approvals.len();
            target_pane.lx.approvals.retain(|a| {
                !a.call_id.starts_with(EXTERNAL_APPROVAL_PREFIX)
                    || keep_set.iter().any(|k| k == &a.call_id)
            });
            changed |= target_pane.lx.approvals.len() != before;
        }
    }

    for (pane, agent_id) in affected_agents {
        sync_waiting_interaction(state, streams, pane, &agent_id);
    }

    changed
}

/// 判断 ACP 权限请求 `tool_kind` 是否属于只读操作。
pub(crate) fn is_readonly_permission_kind(tool_kind: Option<&str>) -> bool {
    let Some(kind) = tool_kind else {
        return false;
    };
    matches!(
        kind.trim().to_ascii_lowercase().as_str(),
        "read" | "search" | "fetch" | "think"
    )
}

pub(crate) fn normalize_permission_kind(tool_kind: Option<&str>, tool_title: &str) -> String {
    if let Some(kind) = tool_kind
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
    {
        return kind;
    }
    let title = tool_title.trim().to_ascii_lowercase();
    if title.is_empty() {
        "tool".to_string()
    } else {
        title
    }
}

pub(crate) fn pick_allow_decision(
    options: &[AcpPermissionOption],
    prefer_always: bool,
) -> AcpPermissionDecision {
    let preferred_order: [&str; 2] = if prefer_always {
        ["allow_always", "allow_once"]
    } else {
        ["allow_once", "allow_always"]
    };
    for wanted in preferred_order {
        if let Some(opt) = options
            .iter()
            .find(|o| o.kind.trim().eq_ignore_ascii_case(wanted))
        {
            return AcpPermissionDecision::Selected(opt.option_id.clone());
        }
    }
    if let Some(opt) = options
        .iter()
        .find(|o| o.kind.trim().to_ascii_lowercase().starts_with("allow"))
    {
        return AcpPermissionDecision::Selected(opt.option_id.clone());
    }
    AcpPermissionDecision::Cancelled
}

pub(crate) fn pick_reject_decision(options: &[AcpPermissionOption]) -> AcpPermissionDecision {
    for wanted in ["reject_once", "reject_always"] {
        if let Some(opt) = options
            .iter()
            .find(|o| o.kind.trim().eq_ignore_ascii_case(wanted))
        {
            return AcpPermissionDecision::Selected(opt.option_id.clone());
        }
    }
    if let Some(opt) = options
        .iter()
        .find(|o| o.kind.trim().to_ascii_lowercase().starts_with("reject"))
    {
        return AcpPermissionDecision::Selected(opt.option_id.clone());
    }
    AcpPermissionDecision::Cancelled
}
