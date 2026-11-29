//! 沙箱审批命令面板的按键与鼠标路由：只做状态迁移并登记效应，不碰 IO。
//!
//! 交互对齐 `/model` / `/rewind`：
//! - `↑`/`↓` 循环高亮选项，`Enter`/`Tab`/鼠标点击确认当前选中动作；
//! - `Esc` 一律等价拒绝；
//! - 同步保留 `y`/`r`/`a`/`A`/`n` 单键快捷动作（`A` 为纯内存态放行本会话所有审批）；审批打开期间拦截普通字符输入。

use crate::app::actions::LxInput;
use crate::app::effects::Effect;
use crate::app::state::{
    AppState, ApprovalAction, ApprovalState, ExternalApprovalKind, ExternalUrlDecision, RequestKey,
};
use crate::chat::sandbox::{SandboxApprovalDecision, SandboxApprovalKind};
use crate::tiling::PaneId;

/// 审批命令面板接管按键；返回是否产生状态变化。
pub fn apply_input(state: &mut AppState, pane: PaneId, command: LxInput) -> bool {
    let Some(front) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.approvals.front())
        .cloned()
    else {
        return false;
    };
    match command {
        LxInput::Up => state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.approvals.front_mut())
            .is_some_and(|item| item.move_active(-1)),
        LxInput::Down => state
            .pane_mut_anywhere(pane)
            .and_then(|target| target.lx.approvals.front_mut())
            .is_some_and(|item| item.move_active(1)),
        LxInput::Enter | LxInput::Tab => commit_action(state, pane, front.active_action()),
        LxInput::Escape | LxInput::Char('n') => commit_action(state, pane, front.deny_action()),
        LxInput::Clear => {
            if !commit_action(state, pane, front.deny_action()) {
                return false;
            }
            let matches_active_stream = state.pane_anywhere(pane).is_some_and(|target| {
                matches!(
                    &target.lx.chat.request,
                    crate::app::state::RequestState::Streaming { key, .. } if *key == front.key
                )
            });
            if matches_active_stream {
                super::stop_stream(state, pane);
            }
            true
        }
        LxInput::Char('y')
            if front.external.is_none()
                && matches!(
                    front.request.kind,
                    SandboxApprovalKind::Escalation
                        | SandboxApprovalKind::Rule
                        | SandboxApprovalKind::ChangeDirectory
                ) =>
        {
            commit_decision(state, pane, SandboxApprovalDecision::Once)
        }
        LxInput::Char('r')
            if front.external.is_none() && front.request.kind == SandboxApprovalKind::Retry =>
        {
            commit_decision(state, pane, SandboxApprovalDecision::Once)
        }
        LxInput::Char('a')
            if front.external.is_none() && front.request.can_approve_for_session() =>
        {
            commit_decision(state, pane, SandboxApprovalDecision::ForSession)
        }
        LxInput::Char('A')
            if front.external.is_none()
                || matches!(
                    front.external,
                    Some(ExternalApprovalKind::Permission {
                        allow_all_shortcut: true,
                        ..
                    })
                ) =>
        {
            commit_allow_all(state, pane)
        }
        _ => false,
    }
}

/// 鼠标悬停审批命令面板条目：只移动高亮、不改变窗口滚动。
pub fn hover_approval(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    state
        .pane_mut_anywhere(pane)
        .and_then(|target| target.lx.approvals.front_mut())
        .is_some_and(|item| item.set_active(index))
}

/// 鼠标点击审批命令面板条目：直接采纳该条目对应动作。
pub fn select_approval(state: &mut AppState, pane: PaneId, index: usize) -> bool {
    let Some(action) = state
        .pane_anywhere(pane)
        .and_then(|target| target.lx.approvals.front())
        .and_then(|front| front.action_at(index))
    else {
        return false;
    };
    commit_action(state, pane, action)
}

fn commit_action(state: &mut AppState, pane: PaneId, action: ApprovalAction) -> bool {
    match action {
        ApprovalAction::Decision(decision) => commit_decision(state, pane, decision),
        ApprovalAction::AllowAllForSession => commit_allow_all(state, pane),
        ApprovalAction::ExternalOption { option_id, kind } => {
            commit_external_option(state, pane, option_id, kind)
        }
        ApprovalAction::ExternalUrl(decision) => commit_external_url(state, pane, decision),
    }
}

/// 外部 ACP 原生权限选项：原样回传 `option_id`，具体记账（`allow_always` 白名单、
/// 内存态全放行连坐）由事件层在收到效应后完成。
fn commit_external_option(
    state: &mut AppState,
    pane: PaneId,
    option_id: String,
    kind: String,
) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(front) = target.lx.approvals.pop_front() else {
        return false;
    };
    state.effects.push(Effect::AnswerExternalApproval {
        key: front.key,
        call_id: front.call_id,
        option_id,
        kind,
    });
    true
}

/// 外部 ACP `mode: "url"` 确认结果回传。
fn commit_external_url(state: &mut AppState, pane: PaneId, decision: ExternalUrlDecision) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(front) = target.lx.approvals.pop_front() else {
        return false;
    };
    state.effects.push(Effect::AnswerExternalUrl {
        key: front.key,
        call_id: front.call_id,
        decision,
    });
    true
}

fn commit_decision(state: &mut AppState, pane: PaneId, decision: SandboxApprovalDecision) -> bool {
    let Some(target) = state.pane_mut_anywhere(pane) else {
        return false;
    };
    let Some(front) = target.lx.approvals.pop_front() else {
        return false;
    };
    let (RequestKey { .. }, call_id) = (front.key.clone(), front.call_id.clone());
    let gateway_id = target.lx.openclaw.selected_gateway.clone();
    if let Some(openclaw_id) = target.lx.openclaw.pending_approval_map.remove(&call_id) {
        super::openclaw::resolve_openclaw_approval(state, &gateway_id, openclaw_id, decision);
        return true;
    }
    state.effects.push(Effect::AnswerApproval {
        key: front.key,
        call_id,
        decision,
    });
    true
}

/// 单条审批的「放行一次」回执：外部原生项选其自带的 `allow_*` 选项，本地面板回 `Once`。
fn push_allow_once(state: &mut AppState, item: ApprovalState) {
    if let Some(ExternalApprovalKind::Permission { options, .. }) = &item.external
        && let Some(option) = options
            .iter()
            .find(|option| option.kind.trim().to_ascii_lowercase().starts_with("allow"))
    {
        state.effects.push(Effect::AnswerExternalApproval {
            key: item.key,
            call_id: item.call_id,
            option_id: option.option_id.clone(),
            kind: option.kind.clone(),
        });
        return;
    }
    state.effects.push(Effect::AnswerApproval {
        key: item.key,
        call_id: item.call_id,
        decision: SandboxApprovalDecision::Once,
    });
}

/// 启用本会话纯内存态自动放行：清空当前队列并全部以 `Once` 回执（绝不落库/写规则文件），
/// 同步同会话其他 `lx` 窗格开关并在当前窗格内弹出轻提示。
///
/// 外部 ACP 原生权限项改用其自带的 `allow_*` 选项回执；`mode: "url"` 确认项与
/// 未开启 `allow_all_shortcut` 的外部权限项需要用户逐个明确同意，保留在队列里不被连坐。
fn commit_allow_all(state: &mut AppState, pane: PaneId) -> bool {
    let (drained, session_id, gateway_id, openclaw_ids) = {
        let Some(target) = state.pane_mut_anywhere(pane) else {
            return false;
        };
        if target.lx.approvals.is_empty() {
            return false;
        }
        let all = std::mem::take(&mut target.lx.approvals);
        let mut drained = Vec::new();
        for item in all {
            let keep = matches!(
                item.external,
                Some(ExternalApprovalKind::Url { .. })
                    | Some(ExternalApprovalKind::Permission {
                        allow_all_shortcut: false,
                        ..
                    })
            );
            if keep {
                target.lx.approvals.push_back(item);
            } else {
                drained.push(item);
            }
        }
        if drained.is_empty() {
            return false;
        }
        target.lx.sandbox_allow_all = true;
        let mut oc_ids = Vec::with_capacity(drained.len());
        for item in &drained {
            oc_ids.push(
                target
                    .lx
                    .openclaw
                    .pending_approval_map
                    .remove(&item.call_id),
            );
        }
        let sid = target.lx.chat.session_id.clone();
        let gw = target.lx.openclaw.selected_gateway.clone();
        (drained, sid, gw, oc_ids)
    };
    for (item, oc_id) in drained.into_iter().zip(openclaw_ids) {
        if let Some(id) = oc_id {
            super::openclaw::resolve_openclaw_approval(
                state,
                &gateway_id,
                id,
                SandboxApprovalDecision::Once,
            );
        } else {
            push_allow_once(state, item);
        }
    }
    if let Some(sid) = session_id.as_deref() {
        for other_id in state.all_pane_ids() {
            if other_id == pane {
                continue;
            }
            if let Some(other) = state.pane_mut_anywhere(other_id)
                && other.lx.chat.session_id.as_deref() == Some(sid)
            {
                other.lx.sandbox_allow_all = true;
            }
        }
    }
    super::super::show_lx_toast(
        state,
        pane,
        crate::app::toast::Toast::new(
            crate::app::toast::ToastKind::Default,
            crate::ui::text::LX_APPROVAL_ALLOW_ALL_TOAST,
            Some(pane),
            std::time::Instant::now(),
        ),
    );
    true
}
