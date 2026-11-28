//! OpenClaw Gateway 审批与交互提问事件处理（按 `gateway_id` 与会话路由到目标 `Automation` 窗格）。

use crate::app::state::{
    AppState, ApprovalState, AskState, LxEntry, PaneView, RequestKey, format_openclaw_session_id,
};
use crate::chat::sandbox::{SandboxApprovalKind, SandboxApprovalRequest};
use crate::chat::tools::ask::{AskOption, AskQuestion};
use crate::openclaw::{OpenClawApprovalRequest, OpenClawQuestionRequest};
use crate::tiling::PaneId;

use super::events::panes_for_session;
use super::resolved_gateway_id;

fn resolve_request_pane(
    state: &AppState,
    gateway_id: &str,
    session_key: Option<&str>,
) -> Option<PaneId> {
    if let Some(sk) = session_key.map(str::trim).filter(|s| !s.is_empty()) {
        return panes_for_session(state, gateway_id, sk).into_iter().next();
    }
    let active = state.active_tab().layout.focus();
    state
        .pane_anywhere(active)
        .filter(|p| {
            p.view == PaneView::Lx
                && p.lx.entry == LxEntry::Automation
                && resolved_gateway_id(state, &p.lx) == gateway_id
        })
        .map(|_| active)
}

pub(super) fn on_approval_requested(
    state: &mut AppState,
    gateway_id: &str,
    req: OpenClawApprovalRequest,
) -> bool {
    let target_pane = resolve_request_pane(state, gateway_id, req.session_key.as_deref());
    let Some(pane) = target_pane else {
        return false;
    };
    let generation = super::super::loading::next_generation(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let session_id = req
        .session_key
        .as_deref()
        .map(|key| format_openclaw_session_id(gateway_id, key))
        .or_else(|| target.lx.chat.session_id.clone())
        .unwrap_or_else(|| format_openclaw_session_id(gateway_id, "main"));
    let call_id = format!("oc-approval-{}", req.id);
    target
        .lx
        .openclaw
        .pending_approval_map
        .insert(call_id.clone(), req.id);
    let approval = ApprovalState::new(
        RequestKey {
            pane,
            session: session_id,
            generation,
        },
        call_id,
        SandboxApprovalRequest {
            kind: SandboxApprovalKind::Rule,
            command: req.command,
            from_cwd: None,
            cwd: req.cwd.unwrap_or_default(),
            justification: req.reason.unwrap_or_default(),
            prefix_rule: None,
            additional: None,
            denial_excerpt: None,
            source: req.agent_id,
        },
    );
    target.lx.approvals.push_back(approval);
    true
}

pub(super) fn on_approval_resolved(
    state: &mut AppState,
    gateway_id: &str,
    openclaw_id: &str,
) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let same_gateway = state
            .pane_anywhere(pane)
            .is_some_and(|t| resolved_gateway_id(state, &t.lx) == gateway_id);
        if !same_gateway {
            continue;
        }
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        let matching_keys: Vec<String> = target
            .lx
            .openclaw
            .pending_approval_map
            .iter()
            .filter(|(_, v)| v.as_str() == openclaw_id)
            .map(|(k, _)| k.clone())
            .collect();
        if !matching_keys.is_empty() {
            for k in &matching_keys {
                target.lx.openclaw.pending_approval_map.remove(k);
            }
            target
                .lx
                .approvals
                .retain(|item| !matching_keys.contains(&item.call_id));
            changed = true;
        }
    }
    changed
}

pub(super) fn on_question_requested(
    state: &mut AppState,
    gateway_id: &str,
    req: OpenClawQuestionRequest,
) -> bool {
    let target_pane = resolve_request_pane(state, gateway_id, req.session_key.as_deref());
    let Some(pane) = target_pane else {
        return false;
    };
    let generation = super::super::loading::next_generation(state, pane);
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let session_id = req
        .session_key
        .as_deref()
        .map(|key| format_openclaw_session_id(gateway_id, key))
        .or_else(|| target.lx.chat.session_id.clone())
        .unwrap_or_else(|| format_openclaw_session_id(gateway_id, "main"));
    let questions: Vec<AskQuestion> = req
        .questions
        .into_iter()
        .map(|item| AskQuestion {
            id: item.id,
            header: item.header,
            question: item.question,
            multi_select: item.multi_select,
            options: item
                .options
                .into_iter()
                .map(|o| AskOption {
                    label: o.label,
                    description: o.description,
                    preview: None,
                })
                .collect(),
        })
        .collect();
    if questions.is_empty() {
        return false;
    }
    target.lx.openclaw.pending_question_id = Some(req.id.clone());
    target.lx.ask = Some(AskState::new(
        RequestKey {
            pane,
            session: session_id,
            generation,
        },
        req.id,
        questions,
    ));
    true
}

pub(super) fn on_question_resolved(
    state: &mut AppState,
    gateway_id: &str,
    openclaw_id: &str,
) -> bool {
    let mut changed = false;
    for pane in state.all_pane_ids() {
        let same_gateway = state
            .pane_anywhere(pane)
            .is_some_and(|t| resolved_gateway_id(state, &t.lx) == gateway_id);
        if !same_gateway {
            continue;
        }
        let Some(target) = state.pane_mut_anywhere(pane) else {
            continue;
        };
        if target.lx.openclaw.pending_question_id.as_deref() == Some(openclaw_id) {
            target.lx.openclaw.pending_question_id = None;
            if target
                .lx
                .ask
                .as_ref()
                .is_some_and(|ask| ask.call_id == openclaw_id)
            {
                target.lx.ask = None;
            }
            changed = true;
        }
    }
    changed
}
